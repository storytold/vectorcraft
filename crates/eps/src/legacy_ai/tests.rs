//! Legacy `.ai` files (version 7) written, then read back as File › Open reads them.

use std::sync::Arc;

use craft_geom::{Affine, AnchorKind, FillRule, PathData, Point, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, MidpointCurve, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, ImageBlob, ImageObject, Node, NodeKind};

use super::*;

mod brushes;

/// A node of `doc` filled `fill` (and stroked `stroke` 2 pt wide), path `path`.
fn shape(doc: &mut Document, path: PathData, fill: Paint, stroke: Paint) -> Node {
    Node::path(doc.alloc_id(), path, Appearance::basic(fill, stroke, 2.0))
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// A 200 × 100 document: a layer `Back` holding a group of a red square (stroked blue) and a
/// locked one, a compound ring, a clipping group and a gradient square; a hidden layer `Front`
/// holding an ellipse and a 2 × 1 image.
fn sample() -> Document {
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let back = doc.add_layer(Some("Back"));
    let front = doc.add_layer(Some("Front"));
    let a = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let mut b = shape(&mut doc, shapes::rectangle(Rect::new(50.0, 10.0, 80.0, 40.0)), Paint::solid(Color::gray(0.5)), Paint::None);
    b.locked = true;
    let group = Node::group(doc.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    doc.insert(Some(back), usize::MAX, group).unwrap();
    let outer = shape(&mut doc, shapes::rectangle(Rect::new(100.0, 10.0, 140.0, 50.0)), Paint::None, Paint::None);
    let inner = shape(&mut doc, shapes::rectangle(Rect::new(110.0, 20.0, 130.0, 40.0)), Paint::None, Paint::None);
    let mut ring = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: FillRule::EvenOdd });
    ring.appearance = Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), Paint::None, 0.0).into();
    doc.insert(Some(back), usize::MAX, ring).unwrap();
    let clip = Node::new(
        doc.alloc_id(),
        NodeKind::Path {
            path: shapes::rectangle(Rect::new(160.0, 20.0, 180.0, 40.0)),
            rule: FillRule::NonZero,
            live: None,
            clipping: true,
            guide: false,
        },
    );
    let clipped = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 10.0, 190.0, 50.0)), Paint::solid(Color::gray(0.25)), Paint::None);
    let window = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
    doc.insert(Some(back), usize::MAX, window).unwrap();
    let g = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 0.0))],
    );
    let shaded = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 60.0, 50.0, 90.0)), Paint::Gradient(Box::new(GradientPaint::new(g))), Paint::None);
    doc.insert(Some(back), usize::MAX, shaded).unwrap();
    let ellipse = shape(&mut doc, shapes::ellipse(Rect::new(100.0, 60.0, 160.0, 90.0)), red(), Paint::None);
    doc.insert(Some(front), usize::MAX, ellipse).unwrap();
    let mut png = vec![];
    let img = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let im = ImageObject {
        key,
        width: 2,
        height: 1,
        xf: Affine::new([10.0, 0.0, 0.0, 10.0, 170.0, 70.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let im = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
    doc.insert(Some(front), usize::MAX, im).unwrap();
    if let Some(l) = doc.layers.get_mut(1) {
        Arc::make_mut(l).visible = false;
    }
    doc
}

fn write(doc: &Document) -> LegacyAiOutput {
    write_with(doc, LegacyAiOptions::default())
}

/// Three steps between a clipping group with a red member and a blue path. The first is the clipping
/// group with the path's fill as its own, which covers its red member in print as on the canvas
/// ([`write`] runs the file).
#[test]
fn a_step_that_is_a_group_with_a_fill_of_its_own_is_painted() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut doc = Document::new(200.0, 100.0);
    let left = Rect::new(10.0, 10.0, 30.0, 30.0);
    let clip = shape(&mut doc, shapes::rectangle(left), Paint::None, Paint::None);
    let member = shape(&mut doc, shapes::rectangle(left), red(), Paint::None);
    let mut window = Node::group(doc.alloc_id(), vec![clip.into(), member.into()]);
    window.set_clips(true);
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let last = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), blue, Paint::None);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec });
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, blend).unwrap();
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{:?}", out.warnings);
}

/// A placed file whose baked art makes more objects than an expansion may is written as the file has
/// it, with a warning.
#[test]
fn a_placed_file_whose_baked_art_does_not_fit_is_written_as_the_file_has_it() {
    use vectorcraft_doc::NodeId;
    let squares = |fill: Paint, n| {
        let look = Appearance::basic(fill, Paint::None, 0.0);
        let square = Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), look));
        Node::group(NodeId(0), vec![square; n])
    };
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("squares.vectorcraft"),
        key: "legacy-ai-baked-too-large".into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let key = p.key.clone();
    let blob = ImageBlob::new("application/json", vec![48]);
    let read = (Document::new(100.0, 100.0), squares(red(), 1), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
    let mut d = Document::new(100.0, 100.0);
    d.images.insert(key.clone(), blob);
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(p)))).unwrap();
    let own = d.with_placed_art().into_owned();
    let mut baked = own.clone();
    baked.bake_placed_art(&key, squares(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 200));
    let written = |d: &Document, room| {
        vectorcraft_doc::live::with_generation_budget(room, || {
            let mut w = Writer::new(d, Affine::IDENTITY, &LegacyAiOptions::default());
            assert!(w.layer(&d.layers[0]));
            (w.body, w.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED))
        })
    };
    let (plain, warned) = written(&own, 1_000);
    assert!(!warned);
    let (all, warned) = written(&baked, 1_000);
    assert!(all.len() > plain.len() && !warned);
    assert_eq!(written(&baked, 150), (plain, true));
}

/// The format has no conic gradient: a conic fill, and a conic stroke (written as its filled
/// outline), are solid wedges clipped to the shape, with a warning, and print as the canvas
/// draws them ([`write`] runs the file).
#[test]
fn conic_gradients_are_written_as_wedges_clipped_to_the_shape() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Conic, stops));
    g.geom = Some(vectorcraft_color::GradientGeom {
        start: craft_geom::Point::new(100.0, 50.0),
        end: craft_geom::Point::new(140.0, 30.0),
        aspect: -0.7,
        focal: None,
    });
    let conic = Paint::Gradient(Box::new(g));
    for (fill, stroke) in [(conic.clone(), Paint::None), (Paint::None, conic)] {
        let mut doc = Document::new(200.0, 100.0);
        let n = shape(&mut doc, shapes::ellipse(Rect::new(20.0, 10.0, 180.0, 90.0)), fill.clone(), stroke.clone());
        let l = doc.layers[0].id;
        doc.insert(Some(l), 0, n).unwrap();
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == CONIC), "{:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(!text.contains("%AI5_BeginGradient"), "no gradient stands in");
        assert!(text.matches("\nf\n").count() >= CONIC_WEDGES, "a wedge a degree");
    }
}

/// The format's gradients pad past their ends: a linear gradient that repeats or reflects is
/// written with its stops repeated across the shape (a definition of its own, not named after the
/// swatch), and a conic one as wedges that repeat with the stops (which print as the canvas
/// draws them), with a warning.
#[test]
fn spread_gradients_are_written_with_their_stops_repeated() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let linear = |spread| {
        let mut g = GradientPaint::new(Gradient { spread, repeats: 3, ..Gradient::new(GradientKind::Linear, stops.clone()) });
        // Across the shape: three runs.
        g.geom = Some(GradientGeom { start: craft_geom::Point::new(20.0, 50.0), end: craft_geom::Point::new(180.0, 50.0), aspect: 1.0, focal: None });
        g.swatch = Some("Bands".into());
        Paint::Gradient(Box::new(g))
    };
    for (spread, colors) in [
        (GradientSpread::Repeat, ["0 0 1", "1 0 0", "0 0 1", "1 0 0", "0 0 1", "1 0 0"]),
        (GradientSpread::Reflect, ["0 0 1", "1 0 0", "1 0 0", "0 0 1", "0 0 1", "1 0 0"]),
    ] {
        let mut doc = Document::new(200.0, 100.0);
        let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), linear(spread), Paint::None);
        let l = doc.layers[0].id;
        doc.insert(Some(l), 0, n).unwrap();
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == SPREAD), "{:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(text.contains("(Gradient) 0 6 Bd") && !text.contains("(Bands)"), "{text}");
        // A linear definition lists its stops from the last to the first, each RGB stop as
        // `c m y k r g b 2 …`.
        let def = text.split("(Gradient) 0 6 Bd\n[\n").nth(1).unwrap();
        for (line, rgb) in def.lines().take(6).zip(colors) {
            assert!(line.contains(&format!(" {rgb} 2 ")), "{spread:?}: {line} lacks {rgb}\n{def}");
        }
    }
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Reflect, repeats: 3, ..Gradient::new(GradientKind::Conic, stops) });
    g.geom = Some(GradientGeom { start: craft_geom::Point::new(100.0, 50.0), end: craft_geom::Point::new(140.0, 30.0), aspect: 1.0, focal: None });
    let mut doc = Document::new(200.0, 100.0);
    let n = shape(&mut doc, shapes::ellipse(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let text = String::from_utf8_lossy(&write(&doc).bytes).into_owned();
    assert!(text.matches("\nf\n").count() >= 3 * CONIC_WEDGES, "a wedge a degree for each run");
}

/// A gradient repeated more times than the reader keeps stops for is written with no more stops
/// than it reads, with a warning, so it opens with every stop that was written.
#[test]
fn many_repeats_are_written_within_the_stops_the_reader_reads() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    // A run of 0.4 pt across a shape 160 pt wide: 400 runs.
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, repeats: 100, ..Gradient::new(GradientKind::Linear, stops) });
    g.geom = Some(GradientGeom { start: craft_geom::Point::new(20.0, 50.0), end: craft_geom::Point::new(60.0, 50.0), aspect: 1.0, focal: None });
    let mut doc = Document::new(200.0, 100.0);
    let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == SPREAD_CAPPED), "{:?}", out.warnings);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    let def = text.split("%AI5_BeginGradient: (Gradient)\n").nth(1).and_then(|d| d.split("%AI5_EndGradient").next()).unwrap();
    let written = def.matches(" %_Bs\n").count();
    assert!((2..=crate::import::MAX_GRADIENT_STOPS).contains(&written), "{written} stops");
    let read = crate::import(&out.bytes).unwrap().document;
    let mut stops = None;
    read.walk(|n| {
        if let (None, Paint::Gradient(g)) = (&stops, n.appearance.fill_paint()) {
            stops = Some(g.gradient.stops.len());
        }
    });
    assert_eq!(stops, Some(written), "every stop written is read");
}

/// The format's gradients mix their stops' colors directly: a gradient mixed around the hue wheel
/// is written with the colors on its way around the wheel as stops, no more than the reader
/// reads, with a warning, and opens with the colors it had.
#[test]
fn hue_wheel_gradients_are_written_with_the_stops_on_their_curve() {
    use vectorcraft_color::GradientMethod;
    for (method, middle) in [(GradientMethod::HueCounterclockwise, [0.0, 1.0, 0.0]), (GradientMethod::HueClockwise, [1.0, 0.0, 1.0])] {
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let g = GradientPaint::new(Gradient { method, ..Gradient::new(GradientKind::Linear, stops) });
        let want = g.gradient.clone();
        let mut doc = Document::new(200.0, 100.0);
        let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
        let l = doc.layers[0].id;
        doc.insert(Some(l), 0, n).unwrap();
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == HUE_STOPS), "{method:?}: {:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes).into_owned();
        let def = text.split("%AI5_BeginGradient: (Gradient)\n").nth(1).and_then(|d| d.split("%AI5_EndGradient").next()).unwrap();
        let written = def.matches(" %_Bs\n").count();
        // The two ends and each sixth of the wheel between them, where the way turns in RGB.
        assert!((3..=crate::import::MAX_GRADIENT_STOPS).contains(&written), "{method:?}: {written} stops");
        let read = crate::import(&out.bytes).unwrap().document;
        let mut back = None;
        read.walk(|n| {
            if let (None, Paint::Gradient(g)) = (&back, n.appearance.fill_paint()) {
                back = Some(g.gradient.clone());
            }
        });
        let back = back.unwrap();
        assert!(back.method.is_classic(), "{method:?}");
        let mid = back.sample(0.5).0.to_rgb();
        assert!(mid.iter().zip(middle).all(|(a, b)| (a - b).abs() < 0.03), "{method:?}: the middle is {mid:?}");
        for k in 0..=100 {
            let t = k as f32 / 100.0;
            let (a, b) = (want.sample(t).0.to_rgb(), back.sample(t).0.to_rgb());
            assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.03), "{method:?} at {t}: {a:?} vs {b:?}");
        }
    }
}

/// The written definition of the gradient named `name` in `text`, and how many stops it holds.
fn definition<'a>(text: &'a str, name: &str) -> (&'a str, usize) {
    let def = text.split(&format!("%AI5_BeginGradient: ({name})\n")).nth(1).and_then(|d| d.split("%AI5_EndGradient").next()).unwrap();
    (def, def.matches(" %_Bs\n").count())
}

/// The format's gradients mix their stops' colors directly: a Perceptual gradient is written in
/// process colors with the colors on its curve as stops, no more than the reader reads, in a
/// definition of its own rather than its swatch's, with a warning, and opens with the colors it
/// had. A Classic gradient keeps its own stops and gives no warning.
#[test]
fn perceptual_gradients_are_written_with_the_stops_on_their_curve() {
    use vectorcraft_color::{GradientMethod, Swatch};
    let mut doc = Document::new(200.0, 100.0);
    for (name, color) in [("Night", Color::cmyk(1.0, 1.0, 0.0, 0.0)), ("Sun", Color::cmyk(0.0, 0.0, 1.0, 0.0))] {
        doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let stop = |offset: f32, color: Color, swatch: &str| GradientStop { swatch: Some(swatch.into()), ..GradientStop::new(offset, color) };
    let stops = vec![stop(0.0, Color::cmyk(1.0, 1.0, 0.0, 0.0), "Night"), stop(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0), "Sun")];
    let mut g = GradientPaint::new(Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Linear, stops) });
    g.swatch = Some("Dusk".into());
    let want = g.gradient.clone();
    // The same stops mixed directly stray from the Perceptual curve, so a file holding only the
    // two stops would not open with the colors it had.
    let classic = Gradient { method: GradientMethod::Classic, ..want.clone() };
    assert!(
        (0..=100).any(|k| {
            let t = k as f32 / 100.0;
            want.sample(t).0.to_rgb().iter().zip(classic.sample(t).0.to_rgb()).any(|(a, b)| (a - b).abs() > 0.05)
        }),
        "the methods mix alike"
    );
    let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == PERCEPTUAL_STOPS), "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w == HUE_STOPS), "{:?}", out.warnings);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    assert!(!text.contains("(Dusk)"), "the curve is not the swatch's gradient");
    assert!(!text.contains("(Night)") && !text.contains("(Sun)"), "the stops are process colors: {text}");
    let (_, written) = definition(&text, "Gradient");
    assert!((3..=crate::import::MAX_GRADIENT_STOPS).contains(&written), "{written} stops");
    let read = crate::import(&out.bytes).unwrap().document;
    let mut back = None;
    read.walk(|n| {
        if let (None, Paint::Gradient(g)) = (&back, n.appearance.fill_paint()) {
            back = Some(g.gradient.clone());
        }
    });
    let back = back.unwrap();
    assert!(back.method.is_classic());
    assert_eq!(back.stops.len(), written, "every stop written is read");
    assert!(back.stops.iter().all(|s| s.swatch.is_none()), "{:?}", back.stops);
    for k in 0..=100 {
        let t = k as f32 / 100.0;
        let (a, b) = (want.sample(t).0.to_rgb(), back.sample(t).0.to_rgb());
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.03), "at {t}: {a:?} vs {b:?}");
    }

    // Classic: its own two stops, its spot colors and its swatch's name, without the warning.
    let mut doc = Document::new(200.0, 100.0);
    doc.swatches.push(Swatch { name: "Night".into(), paint: Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0)), global: true, spot: true });
    let mut g = GradientPaint::new(classic);
    g.swatch = Some("Dusk".into());
    let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == PERCEPTUAL_STOPS), "{:?}", out.warnings);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    assert_eq!(definition(&text, "Dusk").1, 2);
    assert!(text.contains("%%DocumentCustomColors: (Night)"), "{text}");
}

/// A gradient stop that mixes a spot ink with process inks is written in process colors as it
/// looks, with a warning, in the definition named after the gradient's swatch; the stop of the spot
/// ink alone beside it keeps its link, and the colors between them are the same.
#[test]
fn stops_that_mix_a_spot_ink_with_process_inks_are_written_as_they_look() {
    let ink = Color::cmyk(0.0, 0.6, 1.0, 0.0);
    let mut doc = Document::new(200.0, 100.0);
    doc.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
    let mixed = GradientStop {
        swatch: Some("Ink".into()),
        tint: 0.5,
        plates: Some([0.0, 0.0, 0.0, 0.4]),
        ..GradientStop::new(0.0, Color::cmyk(0.0, 0.3, 0.5, 0.4))
    };
    let plain = GradientStop { swatch: Some("Ink".into()), ..GradientStop::new(1.0, ink) };
    let want = Gradient::new(GradientKind::Linear, vec![mixed, plain]);
    let g = GradientPaint { swatch: Some("Dusk".into()), ..GradientPaint::new(want.clone()) };
    let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let out = write(&doc);
    assert_eq!(out.warnings.iter().filter(|w| *w == STOP_MIXES).count(), 1, "{:?}", out.warnings);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    let (def, written) = definition(&text, "Dusk");
    assert_eq!((written, def.matches("(Ink)").count()), (2, 1), "{def}");
    let read = crate::import(&out.bytes).unwrap().document;
    let Paint::Gradient(back) = children(&read.layers[0])[0].appearance.fill_paint() else { panic!("no gradient") };
    let links: Vec<Option<&str>> = back.gradient.stops.iter().map(|s| s.swatch.as_deref()).collect();
    assert_eq!(links, [None, Some("Ink")]);
    for k in 0..=100 {
        let t = k as f32 / 100.0;
        let (a, b) = (want.sample(t).0.to_rgb(), back.gradient.sample(t).0.to_rgb());
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).abs() < 0.03, "at {t}: {a:?} vs {b:?}");
        }
    }
}

/// The wedges of a conic gradient between two spot inks, one of them mixed with process inks, have
/// the colors of the two inks printed over each other, not of a plain mix of the two stops.
#[test]
fn conic_wedges_show_two_spot_inks_printed_over_each_other() {
    let first = Color::cmyk(0.8, 0.0, 0.2, 0.0);
    let second = Color::cmyk(0.0, 0.7, 0.6, 0.0);
    let mixed = Color::cmyk(0.8, 0.0, 0.2, 0.3);
    let g = Gradient::new(
        GradientKind::Conic,
        vec![
            GradientStop { swatch: Some("First".into()), plates: Some([0.0, 0.0, 0.0, 0.3]), ..GradientStop::new(0.0, mixed) },
            GradientStop { swatch: Some("Second".into()), ..GradientStop::new(1.0, second) },
        ],
    );
    let plain = Gradient::new(GradientKind::Conic, vec![GradientStop::new(0.0, mixed), GradientStop::new(1.0, second)]);
    for mode in [ColorMode::Cmyk, ColorMode::Rgb] {
        let mut doc = Document::new(200.0, 100.0);
        doc.color_mode = mode;
        for (name, color) in [("First", first), ("Second", second)] {
            doc.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        }
        let shown = vectorcraft_doc::inks::shown_gradient(&doc, &g).unwrap();
        let wedges = |gradient| {
            let mut doc = doc.clone();
            let fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 10.0, 180.0, 90.0)), fill, Paint::None);
            let l = doc.layers[0].id;
            doc.insert(Some(l), 0, n).unwrap();
            let out = write(&doc);
            assert!(out.warnings.iter().any(|w| w == CONIC), "{mode:?}: {:?}", out.warnings);
            let text = String::from_utf8_lossy(&out.bytes);
            let (_, art) = text.split_once("%%EndSetup\n").unwrap();
            let (_, clipped) = art.split_once("\nq\n").unwrap();
            let (wedges, _) = clipped.split_once("\nQ\n").unwrap();
            assert!(wedges.contains("\nf\n"), "{mode:?}");
            wedges.to_owned()
        };
        let linked_wedges = wedges(g.clone());
        let shown_wedges = wedges(shown);
        let plain_wedges = wedges(plain.clone());
        assert_eq!(linked_wedges, shown_wedges, "{mode:?}");
        assert_ne!(linked_wedges, plain_wedges, "{mode:?}");
    }
}

/// A radial gradient repeated out from a center far from the shape is written with its ramp points
/// (percent) to five decimals, so its runs keep their places hundreds of runs out.
#[test]
fn far_runs_keep_their_places() {
    use vectorcraft_color::{GradientGeom, GradientSpread};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, ..Gradient::new(GradientKind::Radial, stops) });
    // Runs 0.25 pt apart, the shape 480 runs and more from the center.
    let c = craft_geom::Point::new(-100.0, 50.0);
    g.geom = Some(GradientGeom { start: c, end: c + craft_geom::Vec2::new(0.25, 0.0), aspect: 1.0, focal: None });
    let bounds = Rect::new(20.0, 10.0, 180.0, 90.0);
    let padded = g.gradient.padded_within(&g.geom.unwrap(), bounds, crate::import::MAX_GRADIENT_STOPS).unwrap();
    let mut doc = Document::new(200.0, 100.0);
    let n = shape(&mut doc, shapes::rectangle(bounds), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let text = String::from_utf8_lossy(&write(&doc).bytes).into_owned();
    let def = text.split("%AI5_BeginGradient: (Gradient)\n").nth(1).and_then(|d| d.split("%AI5_EndGradient").next()).unwrap();
    let ramps: Vec<f64> = def.lines().filter_map(|l| l.strip_suffix(" %_Bs")).map(|l| l.rsplit(' ').next().unwrap().parse().unwrap()).collect();
    assert_eq!(ramps.len(), padded.gradient.stops.len());
    for (ramp, stop) in ramps.iter().zip(&padded.gradient.stops) {
        assert!((ramp / 100.0 - f64::from(stop.offset)).abs() < 2e-7, "{ramp} for {}", stop.offset);
    }
}

/// The format has no diamond gradient: a diamond fill, and a diamond stroke (written as its filled
/// outline), are four path objects clipped to the shape, each a linear gradient over a quadrant
/// of the diamond's frame, with a warning; the definition is not named after the swatch.
#[test]
fn diamond_gradients_are_written_as_four_linear_gradients_clipped_to_the_shape() {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Diamond, stops));
    g.geom = Some(vectorcraft_color::GradientGeom {
        start: craft_geom::Point::new(100.0, 50.0),
        end: craft_geom::Point::new(140.0, 30.0),
        aspect: 0.7,
        focal: None,
    });
    g.swatch = Some("Gem".into());
    let diamond = Paint::Gradient(Box::new(g));
    for (fill, stroke) in [(diamond.clone(), Paint::None), (Paint::None, diamond)] {
        let mut doc = Document::new(200.0, 100.0);
        let n = shape(&mut doc, shapes::ellipse(Rect::new(20.0, 10.0, 180.0, 90.0)), fill.clone(), stroke.clone());
        let l = doc.layers[0].id;
        doc.insert(Some(l), 0, n).unwrap();
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == DIAMOND), "{:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes);
        assert_eq!(text.matches("%AI5_BeginGradient: (Gradient)").count(), 1, "one linear definition: {text}");
        assert!(!text.contains("(Gem)"), "not named after the swatch");
        assert_eq!(text.matches(" Bg\n").count(), 4, "a gradient a quadrant");
    }
}

/// A diamond gradient that repeats is four linear gradients over the quadrants of its frame, each
/// with its stops repeated out to the shape's edge, with a warning.
#[test]
fn a_spread_diamond_repeats_in_each_quadrant() {
    use vectorcraft_color::GradientSpread;
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let mut g = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, repeats: 3, ..Gradient::new(GradientKind::Diamond, stops) });
    g.geom = Some(vectorcraft_color::GradientGeom {
        start: craft_geom::Point::new(100.0, 50.0),
        end: craft_geom::Point::new(140.0, 30.0),
        aspect: 0.7,
        focal: None,
    });
    let mut doc = Document::new(200.0, 100.0);
    let n = shape(&mut doc, shapes::ellipse(Rect::new(20.0, 10.0, 180.0, 90.0)), Paint::Gradient(Box::new(g)), Paint::None);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == DIAMOND) && out.warnings.iter().any(|w| w == SPREAD), "{:?}", out.warnings);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    assert_eq!(text.matches(" Bg\n").count(), 4, "a gradient a quadrant");
    let defs: Vec<usize> =
        text.split("%AI5_BeginGradient: ").skip(1).map(|d| d.split("%AI5_EndGradient").next().unwrap_or("").matches(" %_Bs\n").count()).collect();
    assert!(!defs.is_empty() && defs.iter().all(|&n| n >= 6), "stops in each definition: {defs:?}");
}

/// `doc` written with options `o`. Every file the tests write is also run as a PostScript program
/// ([`prints_as`]) and must draw what `doc` draws.
fn write_with(doc: &Document, o: LegacyAiOptions) -> LegacyAiOutput {
    let o = LegacyAiOptions { title: "Sample".into(), created: Some(0), ..o };
    let out = export_legacy_ai(doc, &o).unwrap();
    prints_as(&out.bytes, doc, &o);
    out
}

/// `doc` as the prolog prints the file written from it with options `o`: without its layers that
/// don't print, its type as its glyphs' outlines where the writer writes them (all type with
/// [`LegacyAiOptions::outline_text`], else the type text strings can't hold) and left out where it
/// writes text objects, its
/// hidden objects shown when `o` writes them visible, its see-through objects, fills and strokes in
/// full, its gradient fills and strokes painted in their first stop's color, and the colorized images
/// of a CMYK document in the inks of their color.
fn as_printed(doc: &Document, o: &LegacyAiOptions) -> Document {
    // A run's glyphs, laid out, with its ruby's and its underline and strikethrough bars, as one
    // path with the run's fill and stroke (the renderer draws no type), over its colour bitmap glyphs as
    // images (their pixels added to `images`) and its COLR glyphs as their layers.
    fn outlined(t: &vectorcraft_doc::TextObject, images: &mut std::collections::BTreeMap<String, ImageBlob>) -> Node {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let bars = vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), t);
        let mut nodes: Vec<Arc<Node>> = vec![];
        for (i, run) in t.runs.iter().enumerate() {
            for g in layout.glyphs.iter().filter(|g| g.run == i) {
                if let Some((image, to_text)) = g.placed_image() {
                    let key = image.blob.content_key();
                    images.insert(key.clone(), image.blob.clone());
                    let im = ImageObject {
                        key,
                        width: image.width,
                        height: image.height,
                        xf: t.xf * to_text,
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    nodes.push(Arc::new(Node::new(vectorcraft_doc::NodeId(0), NodeKind::Image(Box::new(im)))));
                }
                // COLR glyphs: their layers.
                nodes.extend(g.placed_colour(t.xf).map(Arc::new));
            }
            let mut bp = kurbo::BezPath::new();
            for g in layout.glyphs.iter().chain(&layout.ruby).filter(|g| g.run == i) {
                bp.extend(g.outline.iter());
            }
            for (_, bar) in bars.iter().filter(|(r, _)| *r == i) {
                bp.extend(bar.iter());
            }
            let path = PathData::from_bezpath(&bp).transformed(t.xf);
            // The run's fill and stroke with their opacity, which `plain` then makes full unless it is 0.
            let mut ap = run.style.appearance();
            if let Some(stroke) = ap.stroke_mut() {
                stroke.width *= t.xf.determinant().abs().sqrt();
            }
            nodes.push(Arc::new(Node::path(vectorcraft_doc::NodeId(0), path, ap)));
        }
        Node::group(vectorcraft_doc::NodeId(0), nodes)
    }
    fn plain(doc: &Document, nodes: &mut Vec<Arc<Node>>, o: &LegacyAiOptions, images: &mut std::collections::BTreeMap<String, ImageBlob>) {
        // Type written as a text object prints its type path's fill and stroke alone.
        nodes.retain(|n| match &n.kind {
            NodeKind::Text(t) => o.outline_text || !writable(doc, t) || n.type_path_shape().is_some(),
            NodeKind::Layer { printable, .. } => *printable,
            _ => true,
        });
        for n in nodes {
            if let NodeKind::Text(t) = &n.kind {
                let frame = n.type_path_shape().map(Arc::new);
                *n = Arc::new(match (o.outline_text || !writable(doc, t), frame) {
                    (true, Some(frame)) => Node::group(vectorcraft_doc::NodeId(0), vec![frame, Arc::new(outlined(t, images))]),
                    (true, None) => outlined(t, images),
                    (false, frame) => frame.map_or_else(|| outlined(t, images), |f| (*f).clone()),
                });
            }
            let n = Arc::make_mut(n);
            if o.hidden == HiddenObjects::Visible && !matches!(n.kind, NodeKind::Layer { .. }) {
                n.visible = true;
            }
            // The writer warns about an opacity and paints what isn't clear in full.
            let solid = |opacity: &mut f32| {
                if *opacity > 0.0 {
                    *opacity = 1.0;
                }
            };
            solid(&mut n.opacity);
            // A CMYK document draws a colorized image in the inks of its color. The page can open in RGB, where the
            // color itself would be drawn.
            if doc.color_mode == ColorMode::Cmyk
                && let Some(paint) = &mut n.extras_mut().colorize
                && let Some(color) = paint.color()
            {
                **paint = Paint::solid(color.separated());
            }
            for item in &mut n.appearance.items {
                let paint = match item {
                    AppearanceItem::Fill(f) => {
                        solid(&mut f.opacity);
                        &mut f.paint
                    }
                    AppearanceItem::Stroke(s) => {
                        solid(&mut s.opacity);
                        &mut s.paint
                    }
                };
                // Conic gradients are written as wedges, which print.
                if let Paint::Gradient(g) = paint
                    && g.gradient.kind != GradientKind::Conic
                {
                    *paint = g.gradient.stops.first().map_or(Paint::None, |s| Paint::solid(s.color));
                }
            }
            if let Some(c) = n.children_mut() {
                plain(doc, c, o, images);
            }
        }
    }
    let mut d = doc.clone();
    let mut images = std::mem::take(&mut d.images);
    plain(doc, &mut d.layers, o, &mut images);
    d.images = images;
    d
}

/// The legacy `.ai` `bytes` run as a PostScript program (VectorCraft's PostScript reader, with the
/// file's prolog) draws as `doc`, written with options `o` (its first artboard the file's), prints
/// ([`as_printed`]): the same art in the same places, in the same colours. Both are drawn in the
/// color mode the program's page opens in, since a CMYK document draws its colors as inks.
fn prints_as(bytes: &[u8], doc: &Document, o: &LegacyAiOptions) {
    let text = String::from_utf8_lossy(bytes);
    let nums = |key: &str| -> Vec<f64> {
        let line = text.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("no {key}"));
        line.split_whitespace().map(|v| v.parse().unwrap()).collect()
    };
    // The art's box (the page the program draws on) and the artboard's top, in art space (y up).
    let [llx, lly, urx, ury] = nums("%%HiResBoundingBox:")[..] else { panic!() };
    let top = nums("%AI3_TileBox:")[3];
    let board = doc.artboards[0].rect;
    let there = Rect::new(board.x0 + llx, board.y0 + top - ury, board.x0 + urx, board.y0 + top - lly);
    let scale = 300.0 / (urx - llx).max(ury - lly).max(1.0);
    // Both the program and the expected artwork keep full black-and-white mask pixels hard.
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), skip_templates: true, ..Default::default() };
    let render = |d: &Document, r: Rect| vectorcraft_render::Renderer::new().render_region_with(d, r, scale, &opts);
    let mut printed = as_printed(doc, o);
    let drew = match crate::import_with(bytes, false) {
        Ok(page) => {
            assert!(!page.preview, "read as its program");
            printed.color_mode = page.document.color_mode;
            render(&page.document, Rect::new(0.0, 0.0, urx - llx, ury - lly))
        }
        // A page that marks nothing (type alone): blank.
        Err(e) if e.contains("draws nothing") => render(&Document::new(1.0, 1.0), Rect::new(0.0, 0.0, urx - llx, ury - lly)),
        Err(e) => panic!("the file doesn't run as PostScript: {e}"),
    };
    let want = render(&printed, there);
    assert_eq!((drew.width, drew.height), (want.width, want.height));
    let differ = drew
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(want.pixels.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(*b).any(|(x, y)| x.abs_diff(*y) > 48))
        .count();
    let share = differ as f64 / f64::from(want.width * want.height).max(1.0);
    assert!(share < 0.002, "the program draws {:.2}% of the page differently", share * 100.0);
}

fn children(n: &Node) -> &[Arc<Node>] {
    n.children().map_or(&[][..], Vec::as_slice)
}

#[test]
fn writes_the_documented_operators() {
    let out = write(&sample());
    let text = String::from_utf8(out.bytes).unwrap();
    for needle in [
        "%!PS-Adobe-3.0\n",
        "%AI5_FileFormat 3\n",
        "%%CreationDate: (1/1/1970) (00:00)\n",
        "%AI5_ArtSize: 200 100",
        "%AI3_TemplateBox: 100 50 100 50",
        "%AI5_NumLayers: 2",
        "(Back) Ln",
        "(Front) Ln",
        "%AI5_BeginGradient: (Gradient)",
        "\nu\n",
        "\n*u\n",
        "\nq\n",
        "\n1 A\n",
        "XI\n",
        "%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\nend\n%%EOF\n",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    // The prolog is the writer's own procedure set, named in the header, in the dictionary the
    // setup begins; it defines the page trailer's `annotatepage` (§3).
    let prolog = text.split("%%BeginProlog\n").nth(1).and_then(|t| t.split("%%EndProlog\n").next()).unwrap();
    assert!(prolog.starts_with(&format!("%%BeginResource: procset {PROCSET}\n/VCLegacy ")), "{prolog}");
    assert!(prolog.ends_with("end\n%%EndResource\n") && prolog.contains("\n/annotatepage {} bd\n"), "{prolog}");
    assert!(text.contains(&format!("%%DocumentSuppliedResources: procset {PROCSET}\n")), "{text}");
    // The hidden layer is written hidden: visible 0.
    assert!(text.contains("%AI5_BeginLayer\n0 1 1 1 0 0 1 "), "{text}");
    // Art space is y up from the artboard's bottom-left: the red square (10..40 down from the top)
    // is 60..90 up. Its corners are corner points (upper case, AI7 spec §5.3.2); its fill RGB
    // (`r g b Xa`, §5.4.1).
    assert!(text.contains("1 0 0 Xa\n"), "{text}");
    assert!(text.contains("10 90 m\n40 90 L\n40 60 L\n10 60 L\n10 90 L\nb\n"), "{text}");
    // The ellipse's points are smooth (lower case).
    assert!(text.contains(" c\n") && !text.contains(" C\n"), "{text}");
    // The clipping path: closed by `h`, then `W n` (§5.6.2).
    assert!(text.contains(" L\nh\nW\nn\n"), "{text}");
    // Gradients: counted (`Bn`), each stop's operands before `%_Bs` (§3.5).
    assert!(text.contains("%%BeginSetup\nVCLegacy begin\n1 Bn\n%AI5_BeginGradient: (Gradient)\n(Gradient) 0 2 Bd\n[\n"), "{text}");
    assert!(text.contains(" 2 50 100 %_Bs\n") && !text.contains("Np\n"), "{text}");
    assert!(text.contains("1 0 0 1 0 0 Bg\nf\n0 BB\n"), "{text}");
    // The image: operands and `XI` on a line, its samples on comment lines (§8).
    assert!(text.contains("] 0 0 2 1 2 1 8 3 0 0 0 0 XI\n%FF00000000FF\n%AI5_EndRaster\n"), "{text}");
}

/// An image's matrix (§8) is an art-space matrix applied to its pixels with their rows running
/// downwards, `(u, -v)`: a rotated image is written with the matrix the reader and other apps
/// place it by, prints where it is, and reads back where it was (#2269).
#[test]
fn a_rotated_image_keeps_its_place() {
    let mut doc = Document::new(200.0, 100.0);
    let img = craft_image_codecs::Image::from_raw(
        2,
        1,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        vec![255, 0, 0, 255, 0, 0, 255, 255],
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    // Turned 90° clockwise on the page: the pixel rows run down, the next row is to the left.
    let xf = Affine::new([0.0, 10.0, -10.0, 0.0, 100.0, 40.0]);
    let im = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject { key, width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None })),
    );
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    doc.insert(Some(layer), usize::MAX, im).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    // In art space (y up) the rows run down, (0, -10) a pixel, and the next row is to the left,
    // (-10, 0): [a b] = (0, -10) and [c d] = (10, 0), as the matrix takes (u, -v).
    let line = text.lines().find(|l| l.ends_with(" XI")).unwrap();
    let m: Vec<f64> = line.trim_start_matches('[').split(']').next().unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
    assert_eq!(m[..4], [0.0, -10.0, 10.0, 0.0], "{line}");
    let read = crate::import(&out.bytes).unwrap().document;
    let mut found = None;
    read.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            found = Some(im.xf);
        }
    });
    let back = found.unwrap();
    // test-lint: allow all-unguarded an affine transform has 6 coefficients
    assert!(back.as_coeffs().iter().zip(xf.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-6), "{back:?}");
}

/// A 16 × 16 RGB image of `doc` filling `r`.
fn picture(doc: &mut Document, r: Rect) -> Node {
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(16, 16, |u, v| image::Rgba([(u * 16) as u8, (v * 16) as u8, 128, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let xf = Affine::new([r.width() / 16.0, 0.0, 0.0, r.height() / 16.0, r.x0, r.y0]);
    Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject { key, width: 16, height: 16, xf, link: None, placement: Default::default(), pixels: None })),
    )
}

#[test]
fn deeply_nested_symbol_art_is_left_out_with_a_warning() {
    for (depth, left_out) in [(MAX_NEST, false), (MAX_NEST + 1, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
        for i in 0..depth {
            let name = format!("S{i}");
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
        }
        doc.insert(doc.default_layer(), usize::MAX, art).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == DEEP_ART), left_out, "{:?}", out.warnings);
        let text = String::from_utf8(out.bytes).unwrap();
        assert_eq!(text.matches("\nf\n").count(), usize::from(!left_out));
    }
}

/// A distorted image as deep as the writer goes, the art of the innermost of 8 nested symbols, is
/// written as one image at the placement nearest its corners, with a warning, not left out.
#[test]
fn a_distorted_image_nested_as_deep_as_the_limit_is_written_as_its_nearest_placement() {
    let mut doc = Document::new(200.0, 100.0);
    let mut art = picture(&mut doc, Rect::new(10.0, 10.0, 90.0, 90.0));
    let mut placed = art.clone();
    art.set_image_corners([(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| craft_geom::Point::new(x, y))).unwrap();
    let near = vectorcraft_doc::image_quad::nearest_affine(&art).unwrap();
    let NodeKind::Image(im) = &mut placed.kind else { panic!("an image") };
    im.xf = near;
    let nested = |mut art: Node| {
        let mut doc = doc.clone();
        for i in 0..8 {
            let name = format!("S{i}");
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
        }
        doc.insert(doc.default_layer(), usize::MAX, art).unwrap();
        doc
    };
    let o = LegacyAiOptions { title: "Sample".into(), created: Some(0), ..Default::default() };
    let out = export_legacy_ai(&nested(art), &o).unwrap();
    // The file draws the undistorted image at that placement, not the distorted one.
    prints_as(&out.bytes, &nested(placed), &o);
    assert!(out.warnings.iter().any(|w| w == DEEP_DISTORTED), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes).unwrap();
    assert_eq!(text.lines().filter(|l| l.ends_with(" XI")).count(), 1, "the one image");
}

/// A distorted image on a layer, which the format has no form for, is written as the pieces it is
/// drawn as, with a warning.
#[test]
fn a_distorted_image_on_a_layer_is_written_as_its_pieces() {
    let mut doc = Document::new(200.0, 100.0);
    let mut art = picture(&mut doc, Rect::new(10.0, 10.0, 90.0, 90.0));
    art.set_image_corners([(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| craft_geom::Point::new(x, y))).unwrap();
    doc.insert(doc.default_layer(), usize::MAX, art).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == LIVE), "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w == DEEP_DISTORTED), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes).unwrap();
    assert!(text.lines().filter(|l| l.ends_with(" XI")).count() > 1, "the pieces, not one image");
}

/// A layer `Below` holding a clipping group (a circle clipping an image, as in #2692), a group
/// holding an image and an image; a layer `Above` holding an orange square. Without `images`,
/// `Below` is empty.
fn images_below_a_square(images: bool) -> Document {
    let mut doc = Document::new(400.0, 200.0);
    doc.layers.clear();
    let below = doc.add_layer(Some("Below"));
    let above = doc.add_layer(Some("Above"));
    if images {
        let clip = Node::new(
            doc.alloc_id(),
            NodeKind::Path {
                path: shapes::ellipse(Rect::new(30.0, 30.0, 170.0, 170.0)),
                rule: FillRule::NonZero,
                live: None,
                clipping: true,
                guide: false,
            },
        );
        let clipped = picture(&mut doc, Rect::new(20.0, 20.0, 180.0, 180.0));
        let window = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
        doc.insert(Some(below), usize::MAX, window).unwrap();
        let grouped = picture(&mut doc, Rect::new(200.0, 20.0, 240.0, 60.0));
        let group = Node::group(doc.alloc_id(), vec![Arc::new(grouped)]);
        doc.insert(Some(below), usize::MAX, group).unwrap();
        let loose = picture(&mut doc, Rect::new(250.0, 20.0, 290.0, 60.0));
        doc.insert(Some(below), usize::MAX, loose).unwrap();
    }
    let orange = Paint::solid(Color::rgb(247.0 / 255.0, 148.0 / 255.0, 29.0 / 255.0));
    let square = shape(&mut doc, shapes::rectangle(Rect::new(220.0, 100.0, 380.0, 180.0)), orange, Paint::None);
    doc.insert(Some(above), usize::MAX, square).unwrap();
    doc
}

/// Each image the file holds (§8.4): the lines from `%AI5_File:` to the line after
/// `%AI5_EndRaster`.
fn rasters(text: &str) -> Vec<Vec<&str>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = vec![];
    for (i, l) in lines.iter().enumerate() {
        if *l == "%AI5_File:" {
            let end = lines[i..].iter().position(|l| *l == "%AI5_EndRaster").map(|n| i + n).unwrap();
            out.push(lines[i..=(end + 1).min(lines.len() - 1)].to_vec());
        }
    }
    out
}

/// Every image, in a clipping group, a group or neither, is written as §8.1's syntax and §8.4's
/// examples write one: `%AI5_File:`, `%AI5_BeginRaster`, the matrix with a space inside each
/// bracket and the operands on the `XI` line, the samples in hex on comment lines of 60 digits,
/// `%AI5_EndRaster`. A line `F`, which the examples do not show, follows each image. The art
/// after the images is written as it is without them, and the file reads back with its layers,
/// clipping group, images and square (#2692, #2830).
#[test]
fn images_are_written_in_the_form_the_specification_shows() {
    let out = write(&images_below_a_square(true));
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 3, "{text}");
    for lines in &images {
        let [file, begin, xi, data @ .., end, paint] = lines.as_slice() else { panic!("{lines:?}") };
        assert_eq!((*file, *begin, *end, *paint), ("%AI5_File:", "%AI5_BeginRaster", "%AI5_EndRaster", "F"));
        let matrix = xi.strip_prefix("[ ").and_then(|l| l.strip_suffix(" ] 0 0 16 16 16 16 8 3 0 0 0 0 XI")).unwrap_or_else(|| panic!("{xi}"));
        assert_eq!(matrix.split(' ').filter(|v| v.parse::<f64>().is_ok()).count(), 6, "{xi}");
        let digits: Vec<&str> = data.iter().map(|l| l.strip_prefix('%').unwrap_or_else(|| panic!("{l}"))).collect();
        let (last, full) = digits.split_last().unwrap();
        assert!(full.iter().all(|d| d.len() == 60) && (1..=60).contains(&last.len()), "{digits:?}");
        assert!(digits.iter().all(|d| d.bytes().all(|b| b.is_ascii_hexdigit())), "{digits:?}");
        assert_eq!(digits.concat().len(), 16 * 16 * 3 * 2);
    }
    // The clipping group: `q`, the clipping path painted `h W n` (§5.6.2), the image, `Q`; the
    // group: `u`, the image, `U`; the loose image, then the layer's end.
    assert!(text.contains("\nh\nW\nn\n%AI5_File:\n") && text.contains("\n%AI5_EndRaster\nF\nQ\n"), "{text}");
    assert!(text.contains("\nu\n%AI5_File:\n") && text.contains("\n%AI5_EndRaster\nF\nU\n"), "{text}");
    assert!(text.contains("\n%AI5_EndRaster\nF\nLB\n"), "{text}");
    let layer = |t: &str| -> String {
        let at = t.find("(Above) Ln\n").unwrap();
        t[at..].split("%AI5_EndLayer--").next().unwrap().to_string()
    };
    let alone = String::from_utf8(write(&images_below_a_square(false)).bytes).unwrap();
    assert_eq!(layer(&text), layer(&alone));
    let doc = crate::import(&out.bytes).unwrap().document;
    let names: Vec<_> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["Below", "Above"]);
    let below = children(&doc.layers[0]);
    assert_eq!(below.len(), 3, "{below:#?}");
    let NodeKind::Group { children: window, clip: true } = &below[0].kind else { panic!("{:?}", below[0].kind) };
    assert_eq!(window.len(), 2, "{window:#?}");
    assert!(matches!(window[0].kind, NodeKind::Path { clipping: true, .. }) && matches!(window[1].kind, NodeKind::Image(_)), "{window:#?}");
    assert!(
        matches!(&below[1].kind, NodeKind::Group { children, clip: false } if children.len() == 1 && matches!(children[0].kind, NodeKind::Image(_)))
    );
    assert!(matches!(below[2].kind, NodeKind::Image(_)));
    let above = children(&doc.layers[1]);
    assert_eq!(above.len(), 1);
    let rgb = above[0].appearance.fill_paint().color().map(|c| c.to_rgb()).unwrap();
    assert!(rgb.iter().zip([247.0, 148.0, 29.0]).all(|(c, want)| (c * 255.0 - want).abs() < 0.1), "{rgb:?}");
}

/// A marked clipping path above the art it clips is written before that art, as one below it is.
#[test]
fn a_clipping_path_above_its_art_is_written_the_same() {
    let below = images_below_a_square(true);
    let mut above = below.clone();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(children(&above.layers[0])[0].clipping_path_index(), Some(1));
    let written = |doc: &Document| String::from_utf8(write(doc).bytes).unwrap();
    assert!(written(&below).contains("\nh\nW\nn\n%AI5_File:\n"));
    assert_eq!(written(&above), written(&below));
}

/// The art of a clip group is every member but the marked clipping path, wherever that lies.
#[test]
fn the_art_of_a_clip_group_leaves_out_its_marked_path() {
    let below = images_below_a_square(true);
    let mut above = below.clone();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    let art = |doc: &Document| super::art_children(&children(&doc.layers[0])[0]).map(|c| c.id).collect::<Vec<_>>();
    let clipped = children(&below.layers[0])[0].children().unwrap()[1].id;
    assert_eq!((art(&below), art(&above)), (vec![clipped], vec![clipped]));
}

/// An image's samples are written as upper-case hex on `%` comment lines (§8.1, §8.4) of 60
/// digits, the last line shorter, each line ending with a newline: no samples write no line, and
/// samples that fill their last line exactly write no empty `%` line after it.
#[test]
fn image_samples_are_written_as_hex_lines() {
    let hex = |samples: &[u8]| {
        let mut s = String::new();
        super::writer::Writer::push_hex(&mut s, samples);
        s
    };
    let mut samples = vec![0x00, 0x09, 0x0A, 0xAF, 0xFF];
    samples.extend(0x10..=0x29);
    assert_eq!(hex(&samples), "%00090AAFFF101112131415161718191A1B1C1D1E1F202122232425262728\n%29\n");
    assert_eq!(hex(&samples[..30]), "%00090AAFFF101112131415161718191A1B1C1D1E1F202122232425262728\n");
    assert_eq!(hex(&samples[..29]), "%00090AAFFF101112131415161718191A1B1C1D1E1F2021222324252627\n");
    assert_eq!(hex(&[0xAB]), "%AB\n");
    assert_eq!(hex(&[]), "");
    // Appended after what is already written.
    let mut s = String::from("0 0 1 1 1 1 8 3 0 0 0 0 XI\n");
    super::writer::Writer::push_hex(&mut s, &[0xC0, 0xFF, 0xEE]);
    assert_eq!(s, "0 0 1 1 1 1 8 3 0 0 0 0 XI\n%C0FFEE\n");
}

/// The hex lines are the same as formatting each sample with `{:02X}` and breaking the digits
/// into lines of [`HEX_LINE`], for every length up to three lines and one more sample, and for
/// every byte value.
#[test]
fn image_hex_matches_formatted_samples() {
    let formatted = |samples: &[u8]| {
        let digits: String = samples.iter().map(|c| format!("{c:02X}")).collect();
        let lines: Vec<String> = digits.as_bytes().chunks(HEX_LINE).map(|l| format!("%{}\n", std::str::from_utf8(l).unwrap())).collect();
        lines.concat()
    };
    let all: Vec<u8> = (0..=255u8).cycle().skip(7).take(3 * HEX_LINE / 2 + 1).collect();
    for n in 0..=all.len() {
        let mut s = String::new();
        super::writer::Writer::push_hex(&mut s, &all[..n]);
        assert_eq!(s, formatted(&all[..n]), "{n} samples");
    }
    let every: Vec<u8> = (0..=255u8).collect();
    let mut s = String::new();
    super::writer::Writer::push_hex(&mut s, &every);
    assert_eq!(s, formatted(&every));
}

/// The pieces of an image cut into a raster mesh warp (as Object › Expand leaves a Warp on an
/// image) are written as the image whole once, then each as the part of it that its triangle shows,
/// and the file draws as the document does ([`write`] runs it).
#[test]
fn the_pieces_of_a_warped_image_are_written_as_the_parts_they_show() {
    // GUARDS: each of a warped image's 200 pieces was written with all of the image's samples.
    let mut doc = Document::new(200.0, 160.0);
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage =
            (image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([(x * 4) as u8, (y * 4) as u8, ((x * 7 + y * 13) % 256) as u8, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let im = ImageObject {
        key,
        width: 64,
        height: 64,
        xf: Affine::new([2.0, 0.0, 0.0, 2.0, 20.0, 10.0]),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let bend = |p: craft_geom::Point| craft_geom::Point::new(p.x, p.y + 12.0 * ((p.x - 20.0) / 128.0 * std::f64::consts::PI).sin());
    let warped = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &bend, 10, false, false);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, warped).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 200);
    let digits = |lines: &Vec<&str>| {
        lines.iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).map(str::len).sum::<usize>()
    };
    let whole = 64 * 64 * 3 * 2;
    assert_eq!(digits(&images[0]), whole, "the first piece holds the whole image");
    // Each piece holds its cell (two triangles share one) and 2 pixels more around it.
    let total: usize = images.iter().map(digits).sum();
    assert!(total < 10 * whole, "{total} digits of samples for an image of {whole}");
}

/// An image whose data is empty is left out with the note for empty or too large images, and an
/// image whose data can't be decoded is left out with the decode note.
#[test]
fn empty_images_get_the_size_note_and_undecodable_ones_the_decode_note() {
    let notes = |bytes: Vec<u8>| {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers.clear();
        let layer = doc.add_layer(Some("Images"));
        let blob = ImageBlob::new("image/png", bytes);
        let key = blob.content_key();
        doc.images.insert(key.clone(), blob);
        let im = ImageObject { key, width: 4, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let node = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
        doc.insert(Some(layer), usize::MAX, node).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(rasters(&String::from_utf8(out.bytes).unwrap()).is_empty());
        out.warnings
    };
    assert_eq!(notes(vec![]), [LARGE_IMAGE]);
    assert_eq!(notes(b"not an image".to_vec()), [UNDECODED]);
}

/// A gray image of `doc`, `w` × `h` pixels of `gray`, colorized `paint`, placed 10 pt a pixel
/// at (`x`, `y`).
fn colorized_image(doc: &mut Document, (w, h): (u32, u32), gray: Vec<u8>, paint: &Paint, (x, y): (f64, f64)) -> Node {
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_raw(w, h, gray).unwrap()).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let xf = Affine::new([10.0, 0.0, 0.0, 10.0, x, y]);
    let im = ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(paint.clone()));
    n
}

/// A colorized image whose pixels are black or white is written as a 1-bit image mask
/// (ImageMask 1) after its color as the fill: its black pixels are 0 bits, which take the color, and its
/// white pixels 1 bits, which are clear. It prints in its color over the square behind it and
/// reads back colorized with that color and with the same clear pixels. A colorized image with
/// gray pixels is written with its color in its pixels, over white, with the note for
/// transparent pixels.
#[test]
fn colorized_images_keep_their_color() {
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    let square = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 45.0, 30.0)), red(), Paint::None);
    doc.insert(Some(layer), usize::MAX, square).unwrap();
    let paint = Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0));
    // 1 0 0 1 0 1 1 0 / 0 1 1 0 1 0 0 1 in black (1) and white (0).
    let mask: Vec<u8> = "1001011001101001".bytes().map(|b| if b == b'1' { 0 } else { 255 }).collect();
    let bitmap = colorized_image(&mut doc, (8, 2), mask.clone(), &paint, (10.0, 10.0));
    doc.insert(Some(layer), usize::MAX, bitmap).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1, "{text}");
    let [_, _, xi, data @ .., _, _] = images[0].as_slice() else { panic!("{:?}", images[0]) };
    assert!(xi.ends_with(" ] 0 0 8 2 8 2 1 1 0 0 0 1 XI"), "{xi}");
    // Each row is a byte: the black pixels are 0 bits.
    assert_eq!(data, &["%6996"], "{text}");
    let at = text.find("%AI5_File:\n").unwrap();
    // Its color, and its fill overprint off.
    assert!(text[..at].ends_with("0 0.5 1 0 k\n0 O\n"), "{text}");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let read = crate::import(&out.bytes).unwrap().document;
    let mut found = vec![];
    read.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            found.push((read.image_blob(im).and_then(ImageBlob::coverage), n.extras().colorize.as_deref().cloned()));
        }
    });
    let want: Vec<u8> = mask.iter().map(|&v| 255 - v).collect();
    assert_eq!(found, [(Some((8, 2, want)), Some(paint.clone()))]);

    // Gray pixels: the color at each pixel's strength, over white.
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    let tint = colorized_image(&mut doc, (2, 1), vec![0, 128], &Paint::solid(Color::rgb(1.0, 0.0, 0.0)), (10.0, 10.0));
    doc.insert(Some(layer), usize::MAX, tint).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    let images = rasters(&text);
    let [_, _, xi, data @ .., _, _] = images[0].as_slice() else { panic!("{:?}", images[0]) };
    assert!(xi.ends_with(" ] 0 0 2 1 2 1 8 3 0 0 0 0 XI"), "{xi}");
    assert_eq!(data, &["%FF0000FF8080"], "{text}");
    assert_eq!(out.warnings, [IMAGE_ALPHA]);
}

/// A colorized image mask takes the fill overprint in force: its own `O`, or without one the
/// last `O` before it, as it takes the fill color.
#[test]
fn a_colorized_image_mask_takes_the_fill_overprint_in_force() {
    let opened = |square_overprints: bool, image_overprints: bool, drop_own: bool| {
        let mut doc = Document::new(200.0, 100.0);
        doc.layers.clear();
        let layer = doc.add_layer(Some("Art"));
        let mut square = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 45.0, 30.0)), red(), Paint::None);
        if let Some(f) = square.appearance.fill_mut() {
            f.overprint = square_overprints;
        }
        doc.insert(Some(layer), usize::MAX, square).unwrap();
        let paint = Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0));
        let mask: Vec<u8> = "1001011001101001".bytes().map(|b| if b == b'1' { 0 } else { 255 }).collect();
        let mut bitmap = colorized_image(&mut doc, (8, 2), mask, &paint, (10.0, 10.0));
        bitmap.extras_mut().colorize_overprint = image_overprints;
        doc.insert(Some(layer), usize::MAX, bitmap).unwrap();
        let mut text = String::from_utf8(write(&doc).bytes).unwrap();
        if drop_own {
            let own = format!("0 0.5 1 0 k\n{} O\n", u8::from(image_overprints));
            assert!(text.contains(&own), "{text}");
            text = text.replace(&own, "0 0.5 1 0 k\n");
        }
        let read = crate::import(text.as_bytes()).unwrap().document;
        let mut found = vec![];
        read.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                found.push(n.colorize_overprints());
            }
        });
        found
    };
    assert_eq!(opened(false, true, false), [true]);
    assert_eq!(opened(true, false, false), [false]);
    assert_eq!(opened(true, false, true), [true], "the square's overprint stays in force");
    assert_eq!(opened(false, true, true), [false], "and so does the square's knockout");
}

/// The pieces of a colorized warped image work out the image's coverage once, and an image with
/// other data works out its own: a black and white image's pieces are written as image masks
/// in its color, and a gray image's pieces with its color in their pixels.
#[test]
fn the_pieces_of_a_colorized_warped_image_work_out_its_coverage_once() {
    // GUARDS: each piece of a colorized warped image decoded the image again for its coverage.
    let mut doc = Document::new(400.0, 200.0);
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    let paint = Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0));
    let checks: Vec<u8> = (0..16 * 16).map(|i| if (i % 16 + i / 16) % 2 == 0 { 0 } else { 255 }).collect();
    let ramp: Vec<u8> = (0..16 * 16).map(|i| (i % 16 * 16) as u8).collect();
    for (gray, x) in [(checks, 10.0), (ramp, 210.0)] {
        let photo = colorized_image(&mut doc, (16, 16), gray, &paint, (x, 10.0));
        let NodeKind::Image(im) = &photo.kind else { panic!("{:?}", photo.kind) };
        let bend = move |p: craft_geom::Point| craft_geom::Point::new(p.x, p.y + 8.0 * ((p.x - x) / 160.0 * std::f64::consts::PI).sin());
        let warped = vectorcraft_doc::live::mesh_warp_image(&photo, im, &bend, 4, false, false);
        doc.insert(Some(layer), usize::MAX, warped).unwrap();
    }
    super::writer::COVERAGE_RUNS.with(|n| n.set(0));
    let out = write(&doc);
    assert_eq!(super::writer::COVERAGE_RUNS.with(std::cell::Cell::get), 2, "once for each image");
    let text = String::from_utf8(out.bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 64, "32 pieces of each image");
    let xi = |piece: &Vec<&str>| piece.iter().find(|l| l.ends_with(" XI")).map(|l| l.to_string()).unwrap_or_default();
    assert!(images[..32].iter().all(|p| xi(p).ends_with(" 1 1 0 0 0 1 XI")), "{:?}", images[..32].iter().map(xi).collect::<Vec<_>>());
    assert!(images[32..].iter().all(|p| xi(p).ends_with(" 8 3 0 0 0 0 XI")), "{:?}", images[32..].iter().map(xi).collect::<Vec<_>>());
    // The first piece holds the whole image: each row of 16 pixels in two bytes, its black pixels 0 bits.
    assert!(xi(&images[0]).ends_with(" ] 0 0 16 16 16 16 1 1 0 0 0 1 XI"), "{}", xi(&images[0]));
    let data: Vec<&str> = images[0].iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    assert_eq!(data.concat(), "5555AAAA".repeat(8));
    assert_eq!(out.warnings, [IMAGE_ALPHA]);
}

/// An image mask is only for a colorized image the writer draws as the document does: not one
/// with an opacity mask turned on, and not one with more pixels than the writer writes.
#[test]
fn image_masks_are_for_images_the_writer_draws_as_they_are() {
    let mut doc = Document::new(200.0, 100.0);
    let paint = Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0));
    let mut n = colorized_image(&mut doc, (2, 1), vec![0, 255], &paint, (10.0, 10.0));
    assert!(writes_image_mask(&doc, &n));
    let art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::gray(1.0)), Paint::None);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
    assert!(!writes_image_mask(&doc, &n));
    if let Some(m) = n.extras_mut().mask.as_mut() {
        m.disabled = true;
    }
    assert!(writes_image_mask(&doc, &n));
    let big = colorized_image(&mut doc, (8193, 8193), vec![255; 8193 * 8193], &paint, (10.0, 10.0));
    assert!(!writes_image_mask(&doc, &big));
}

/// An opaque colorized image of black and white pixels is no image mask: it is written with its
/// color over white in its pixels, which is how it draws, so no transparency warning comes with it.
#[test]
fn an_opaque_colorized_image_is_written_over_white() {
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    let paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let mut n = colorized_image(&mut doc, (2, 1), vec![0, 255], &paint, (10.0, 10.0));
    n.extras_mut().colorize_opaque = true;
    assert!(!writes_image_mask(&doc, &n));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1);
    let xi = images[0].iter().find(|l| l.ends_with(" XI")).copied().unwrap_or_default();
    assert!(xi.ends_with(" 0 0 2 1 2 1 8 3 0 0 0 0 XI"), "{xi}");
    let data: Vec<&str> = images[0].iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    assert_eq!(data.concat(), "FF0000FFFFFF");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

/// An opaque colorized image in a CMYK color writes a midtone as the color at that tint, its inks
/// scaled before the conversion to RGB, and paper for its white pixel.
#[test]
fn an_opaque_cmyk_image_tints_inks_before_rgb_conversion() {
    let mut doc = Document::new(200.0, 100.0);
    let color = Color::cmyk(0.5, 0.0, 0.0, 0.5);
    let mut n = colorized_image(&mut doc, (2, 1), vec![128, 255], &Paint::solid(color), (10.0, 10.0));
    n.extras_mut().colorize_opaque = true;
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, n).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1);
    let hex: String = images[0].iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    let samples: Vec<u8> =
        hex.as_bytes().as_chunks::<2>().0.iter().map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap()).collect();
    let expected = color.tinted(127.0 / 255.0).to_rgb().map(|v| (v * 255.0).round() as u8);
    assert_eq!(samples.len(), 6);
    let close = (0..3).all(|c| samples[c].abs_diff(expected[c]) <= 1);
    assert!(close, "{samples:?}, expected {expected:?}");
    assert_eq!(samples[3..], [255; 3]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

fn raster_samples(lines: &[&str]) -> Vec<u8> {
    let hex: String =
        lines.iter().filter_map(|l| l.strip_prefix('%')).filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    assert!(rest.is_empty());
    pairs.iter().map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap()).collect()
}

/// The canvas of a CMYK document draws the Gray, RGB or Lab color of a colorized image in the inks it
/// separates into, and the pixels have the color of those inks, tinted or, where the image is
/// partly clear, thinned over the paper.
#[test]
fn a_colorized_image_of_a_cmyk_document_has_the_color_of_its_inks() {
    for color in [Color::gray(0.5), Color::rgb(0.0, 0.0, 1.0), Color::lab(50.0, 60.0, 40.0)] {
        for opaque in [false, true] {
            let mut doc = Document::new_with_mode(200.0, 100.0, ColorMode::Cmyk);
            let mut n = colorized_image(&mut doc, (3, 1), vec![0, 128, 255], &Paint::solid(color), (10.0, 10.0));
            n.extras_mut().colorize_opaque = opaque;
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, n).unwrap();
            let text = String::from_utf8(write(&doc).bytes).unwrap();
            let images = rasters(&text);
            assert_eq!(images.len(), 1, "{color:?}, opaque {opaque}");
            let samples = raster_samples(&images[0]);
            let shown = |c: Color| c.separated().to_rgb().map(|v| v.clamp(0.0, 1.0) * 255.0);
            let half = 127.0 / 255.0;
            // A tint of the color, or half of its inks on the paper.
            let middle = shown(if opaque { color.tinted(half) } else { color.separated().tinted(half) });
            let expected: Vec<f32> = shown(color).into_iter().chain(middle).chain([255.0; 3]).collect();
            assert_eq!(samples.len(), expected.len());
            let close = samples.iter().zip(&expected).all(|(s, e)| (f32::from(*s) - e).abs() <= 2.0);
            assert!(close, "{color:?}, opaque {opaque}: {samples:?}, expected {expected:?}");
        }
    }
}

#[test]
fn a_partly_clear_pixel_of_an_opaque_colorized_image_scales_the_tints_inks() {
    let gray = 64_u8;
    let alpha = 128_u8;
    let img = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgba, vec![gray, gray, gray, alpha]).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    let mut doc = Document::new_with_mode(200.0, 100.0, ColorMode::Cmyk);
    let color = Color::rgb(0.0, 0.0, 1.0);
    let mut n = colorized_image(&mut doc, (1, 1), vec![gray], &Paint::solid(color), (10.0, 10.0));
    n.extras_mut().colorize_opaque = true;
    let NodeKind::Image(im) = &n.kind else { panic!("{:?}", n.kind) };
    doc.images.insert(im.key.clone(), ImageBlob::new("image/png", png));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, n).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1);
    let samples = raster_samples(&images[0]);
    assert_eq!(samples.len(), 3);

    let inks = color.tinted(f32::from(255 - gray) / 255.0).separated();
    let opacity = f32::from(alpha) / 255.0;
    let [r, g, b, _] = inks.tinted(opacity).to_rgba8(1.0);
    let expected = [r, g, b];
    let [r, g, b, _] = inks.to_rgba8(1.0);
    let rgb_mix = [r, g, b].map(|v| (f32::from(v) * opacity + 255.0 * (1.0 - opacity)).round() as u8);
    let error = |pixel: &[u8]| (0..3).map(|i| pixel[i].abs_diff(expected[i])).max().unwrap();
    let tolerance = 2;
    assert!(error(&rgb_mix) > tolerance, "RGB mix {rgb_mix:?} and scaled inks {expected:?} are too close");
    assert!(error(&samples) <= tolerance, "{samples:?}, expected {expected:?}");
}

/// An opaque colorized image takes its tints from the colors its profile shows its numbers in: the
/// ProPhoto RGB gray 109, sRGB 128, gives a tint of 127 of 255. A pixel half transparent shows that
/// tint half over paper.
#[test]
fn an_opaque_colorized_image_is_tinted_by_the_colors_its_profile_gives() {
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).unwrap().to_vec();
    let pixels = vec![109, 109, 109, 255, 109, 109, 109, 128];
    let img = craft_image_codecs::Image::from_u8(2, 1, craft_image_codecs::ChannelLayout::Rgba, pixels).unwrap().with_icc(Some(icc));
    let encode = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &encode).unwrap();
    let mut doc = Document::new(200.0, 100.0);
    let color = Color::rgb(1.0, 0.0, 0.0);
    let mut n = colorized_image(&mut doc, (2, 1), vec![0; 2], &Paint::solid(color), (10.0, 10.0));
    n.extras_mut().colorize_opaque = true;
    let NodeKind::Image(im) = &n.kind else { panic!("{:?}", n.kind) };
    doc.images.insert(im.key.clone(), ImageBlob::new("image/png", png));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, n).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1);
    let hex: String = images[0].iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    let samples: Vec<u8> =
        hex.as_bytes().as_chunks::<2>().0.iter().map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap()).collect();
    let tint = color.tinted(127.0 / 255.0).to_rgb().map(|v| (v * 255.0).round());
    let over = tint.map(|v| (v * 128.0 + 255.0 * 127.0) / 255.0);
    let expected: Vec<u8> = tint.into_iter().chain(over).map(|v| v.round() as u8).collect();
    assert_eq!(samples.len(), 6);
    assert!(samples.iter().zip(&expected).all(|(s, e)| s.abs_diff(*e) <= 1), "{samples:?}, expected {expected:?}");
}

/// An opaque colorized image in a spot color is written in RGB, so the export warns that the
/// spot color is left out.
#[test]
fn an_opaque_colorized_image_in_a_spot_color_warns_that_the_ink_is_left_out() {
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let layer = doc.add_layer(Some("Art"));
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    doc.swatches.push(vectorcraft_color::Swatch { name: "Spot Red".into(), paint: Paint::solid(red), global: true, spot: true });
    let paint = Paint::Solid { color: red, swatch: Some("Spot Red".into()), tint: 1.0 };
    let mut n = colorized_image(&mut doc, (2, 1), vec![0, 255], &paint, (10.0, 10.0));
    n.extras_mut().colorize_opaque = true;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    assert_eq!(out.warnings, [IMAGE_INK]);
}

#[test]
fn a_gradient_fill_and_its_stroke_are_one_object() {
    let mut doc = Document::new(100.0, 100.0);
    let g = Gradient::new(
        GradientKind::Radial,
        vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0))],
    );
    let mut paint = GradientPaint::new(g);
    paint.geom = Some(vectorcraft_color::GradientGeom {
        start: craft_geom::Point::new(30.0, 30.0),
        end: craft_geom::Point::new(50.0, 30.0),
        aspect: 1.0,
        focal: Some(craft_geom::Point::new(35.0, 30.0)),
    });
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), Paint::Gradient(Box::new(paint)), red());
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    // `2 BB` strokes the filled path (§3.5.3); the highlight is a quarter of the radius out (§3.5.5).
    assert!(text.contains("Bb\n5 0 0 0.25 Bh\n1 (Gradient) 30 70 0 20 1 0 0 1 0 0 Bg\nf\n2 BB\n"), "{text}");
    let doc = crate::import(text.as_bytes()).unwrap().document;
    let n = &children(&doc.layers[0])[0];
    let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("{:?}", n.appearance) };
    assert_eq!(g.gradient.kind, GradientKind::Radial);
    assert_eq!(n.appearance.stroke_paint().color(), Some(Color::rgb(1.0, 0.0, 0.0)));
}

/// An RGB gradient stop's CMYK equivalent is the one of its RGB values as written (to four
/// decimals), so the reopened file writes the same stops.
#[test]
fn rgb_stops_are_written_again_unchanged() {
    let mut doc = Document::new(100.0, 100.0);
    let rgb = |i: u16| {
        let v = |s: f32| (f32::from(i) * s + 0.123_456_7).fract();
        Color::rgb(v(0.137_911_3), v(0.271_828_2), v(0.314_159_3))
    };
    let stops = (0..12u16).map(|i| GradientStop::new(f32::from(i) / 11.0, rgb(i))).collect();
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), paint, Paint::None);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let stops = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap().lines().filter(|l| l.ends_with("%_Bs")).map(String::from).collect::<Vec<_>>();
    let first = write(&doc).bytes;
    let again = write(&crate::import(&first).unwrap().document).bytes;
    let (first, again) = (stops(first), stops(again));
    assert_eq!(first.len(), 12, "{first:?}");
    assert_eq!(again, first);
}

/// With a working RGB space other than sRGB, a Lab fill and a freeform gradient's average color
/// are written as RGB values in the working RGB space, so they read back as RGB colors that show as
/// the colors they were written for.
#[test]
fn a_lab_fill_reads_back_as_the_same_color_in_a_wide_gamut_working_space() {
    const CHILD: &str = "VECTORCRAFT_TEST_LEGACY_AI_WIDE_GAMUT_LAB";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: exercise this profile in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "legacy_ai::tests::a_lab_fill_reads_back_as_the_same_color_in_a_wide_gamut_working_space", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated color profile test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    use vectorcraft_color::cms;
    cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    assert!(!cms::active().rgb_is_srgb());
    let lab = Color::lab(60.0, 20.0, -30.0);
    let mut doc = Document::new(100.0, 100.0);
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), Paint::solid(lab), Paint::None);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    // A freeform gradient is written as the average of its stops' display colors.
    let (a, b) = (Color::rgb(0.9, 0.2, 0.1), Color::lab(50.0, -40.0, -20.0));
    let stops = vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)];
    let free = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, stops))));
    let n = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 10.0, 90.0, 50.0)), free, Paint::None);
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let average = {
        let (a, b) = (a.to_rgb(), b.to_rgb());
        [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0)
    };
    // Written without [`write`]'s printed comparison, which paints a gradient in its first stop's
    // color and not in the average color the writer writes for a freeform gradient.
    let back = crate::import(&export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap().bytes).unwrap().document;
    let mut read = vec![];
    back.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            read.push(n.appearance.fill_paint());
        }
    });
    let [Paint::Solid { color: got @ Color::Rgb { .. }, .. }, Paint::Solid { color: avg @ Color::Rgb { .. }, .. }] = read.as_slice() else {
        panic!("two RGB fills: {read:?}")
    };
    for (got, w, what) in [(got, lab.to_rgb(), "Lab fill"), (avg, average, "freeform gradient's average")] {
        let g = got.to_rgb();
        // test-lint: allow all-unguarded g and w are [f32; 3]
        assert!(g.iter().zip(w).all(|(a, b)| (a - b).abs() < 2e-3), "{what} {got:?} shows as {g:?}, not {w:?}");
    }
}

/// A gradient from white to #1b2a6b, the colors of #2687's circle, placed at `geom` (None: fitted
/// to the object).
fn white_to_navy(kind: GradientKind, geom: Option<vectorcraft_color::GradientGeom>) -> Paint {
    let navy = Color::rgb(27.0 / 255.0, 42.0 / 255.0, 107.0 / 255.0);
    let g = Gradient::new(kind, vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)), GradientStop::new(1.0, navy)]);
    Paint::Gradient(Box::new(GradientPaint { geom, ..GradientPaint::new(g) }))
}

/// A 400 × 400 document: #2687's radial circle (center 100, 100, radius 80) and linear square;
/// below them a radial square in a group, a radial compound ring, a clipping group whose clipping
/// path and member are radial, a square stroked radial, and a radial square whose elliptical
/// gradient has its focal point 30 pt above the center, past its 20 pt radius.
fn radials() -> Document {
    let mut doc = Document::new(400.0, 400.0);
    let layer = doc.layers[0].id;
    let radial = || white_to_navy(GradientKind::Radial, None);
    let circle = shape(&mut doc, shapes::ellipse(Rect::new(20.0, 20.0, 180.0, 180.0)), radial(), Paint::None);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(220.0, 20.0, 380.0, 180.0)), white_to_navy(GradientKind::Linear, None), Paint::None);
    let member = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 220.0, 60.0, 260.0)), radial(), Paint::None);
    let group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
    let outer = shape(&mut doc, shapes::rectangle(Rect::new(80.0, 220.0, 120.0, 260.0)), Paint::None, Paint::None);
    let inner = shape(&mut doc, shapes::rectangle(Rect::new(90.0, 230.0, 110.0, 250.0)), Paint::None, Paint::None);
    let mut ring = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: FillRule::EvenOdd });
    ring.appearance = Appearance::basic(radial(), Paint::None, 0.0).into();
    let mut clip = Node::new(
        doc.alloc_id(),
        NodeKind::Path {
            path: shapes::rectangle(Rect::new(140.0, 220.0, 180.0, 260.0)),
            rule: FillRule::NonZero,
            live: None,
            clipping: true,
            guide: false,
        },
    );
    clip.appearance = Appearance::basic(radial(), Paint::None, 0.0).into();
    let clipped = shape(&mut doc, shapes::rectangle(Rect::new(130.0, 210.0, 190.0, 270.0)), radial(), Paint::None);
    let window = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
    let stroked = shape(&mut doc, shapes::rectangle(Rect::new(200.0, 220.0, 240.0, 260.0)), Paint::None, radial());
    let geom = vectorcraft_color::GradientGeom {
        start: craft_geom::Point::new(300.0, 240.0),
        end: craft_geom::Point::new(320.0, 240.0),
        aspect: 2.0,
        focal: Some(craft_geom::Point::new(300.0, 210.0)),
    };
    let off_center =
        shape(&mut doc, shapes::rectangle(Rect::new(260.0, 220.0, 340.0, 260.0)), white_to_navy(GradientKind::Radial, Some(geom)), Paint::None);
    for n in [circle, square, group, ring, window, stroked, off_center] {
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    doc
}

/// Every radial gradient instance has its highlight `Bh` (§3.5.5): `0 0 0 0 Bh` when it is at the
/// center (§3.5.6), on fills, strokes, in groups, compound paths and clipping groups, and an
/// off-center one within the gradient's circle. Linear instances have none. VectorCraft reads
/// back one linear and at least seven radial gradients, each with its stops, and the circle, the
/// square and the off-center square in their place.
#[test]
fn radial_gradients_have_their_highlight() {
    let out = write(&radials());
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    // One definition for the radial gradient, one for the linear one (§3.5.2).
    assert!(text.contains("2 Bn\n%AI5_BeginGradient: (Gradient)\n(Gradient) 1 2 Bd\n[\n"), "{text}");
    assert!(text.contains("%AI5_BeginGradient: (Gradient 2)\n(Gradient 2) 0 2 Bd\n[\n"), "{text}");
    // Each instance, `Bb` to `BB`.
    let instances: Vec<&str> = text.split("Bb\n").skip(1).filter_map(|t| t.split_inclusive("BB\n").next()).collect();
    let radial: Vec<&str> = instances.iter().copied().filter(|i| i.contains(" (Gradient) ")).collect();
    let linear: Vec<&str> = instances.iter().copied().filter(|i| i.contains(" (Gradient 2) ")).collect();
    assert_eq!((radial.len() + linear.len(), linear.len()), (instances.len(), 1), "{instances:#?}");
    assert!(radial.len() >= 8, "{radial:#?}");
    for i in &radial {
        let bh = i.lines().next().unwrap_or_default();
        assert!(bh.ends_with(" Bh") && bh.split_whitespace().count() == 5, "{i}");
    }
    assert!(!linear[0].contains("Bh"), "{}", linear[0]);
    for needle in [
        // #2687's circle and square.
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 100 300 0 80 1 0 0 1 0 0 Bg\nf\n0 BB\n",
        "\nBb\n1 (Gradient 2) 220 300 0 160 1 0 0 1 0 0 Bg\nf\n0 BB\n",
        // In a group.
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 40 160 0 20 1 0 0 1 0 0 Bg\nf\n0 BB\nU\n",
        // Both subpaths of the compound ring (§5.3.5).
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 100 160 0 20 1 0 0 1 0 0 Bg\nf\n0 BB\n90 170 m\n",
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 100 160 0 20 1 0 0 1 0 0 Bg\nf\n0 BB\n*U\n",
        // The clipping path's fill and the clipped square (§5.6.2).
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 160 160 0 20 1 0 0 1 0 0 Bg\nf\n0 BB\n",
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 160 160 0 30 1 0 0 1 0 0 Bg\nf\n0 BB\nQ\n",
        // The stroke, written as its outline filled.
        "\nBb\n0 0 0 0 Bh\n1 (Gradient) 220 160 0 21 1 0 0 1 0 0 Bg\nf\n0 BB\n",
        // The focal point 30 pt up, 1.5 radii out: written on the circle, straight up.
        "\nBb\n0 20 90 1 Bh\n1 (Gradient) 300 160 0 20 1 0 0 1 0 0 Bg\nf\n0 BB\n",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    for expected in [STROKES, ELLIPTICAL] {
        assert!(out.warnings.iter().any(|w| w == expected), "{expected} not in {:?}", out.warnings);
    }
    // Read back: every gradient keeps its stops, the document holds the linear square and at
    // least seven radial gradients, and the circle, the square and the off-center square keep
    // their place.
    let doc = crate::import(&out.bytes).unwrap().document;
    let mut found = vec![];
    doc.walk(|n| {
        for i in &n.appearance.items {
            if let AppearanceItem::Fill(f) = i
                && let Paint::Gradient(g) = &f.paint
            {
                found.push((**g).clone());
            }
        }
    });
    let kinds = |k: GradientKind| found.iter().filter(|g| g.gradient.kind == k).count();
    // Seven radial objects (a compound path's members carry its fill too) and the linear square.
    assert!(kinds(GradientKind::Radial) >= 7 && kinds(GradientKind::Linear) == 1, "{found:#?}");
    let near = |a: craft_geom::Point, x: f64, y: f64| (a.x - x).abs() < 1e-3 && (a.y - y).abs() < 1e-3;
    for g in &found {
        let [white, navy] = g.gradient.stops.as_slice() else { panic!("{g:?}") };
        assert_eq!((white.offset, navy.offset, white.color), (0.0, 1.0, Color::rgb(1.0, 1.0, 1.0)), "{g:?}");
        let rgb = navy.color.to_rgb();
        assert!([27.0, 42.0, 107.0].iter().zip(rgb).all(|(want, got)| (want / 255.0 - got).abs() < 1e-3), "{rgb:?}");
    }
    let placed = |x: f64, y: f64| found.iter().filter_map(|g| g.geom.map(|m| (g.gradient.kind, m))).find(|(_, m)| near(m.start, x, y));
    let Some((GradientKind::Radial, circle)) = placed(100.0, 100.0) else { panic!("{found:#?}") };
    assert!(near(circle.end, 180.0, 100.0) && circle.focal.is_none(), "{circle:?}");
    let Some((GradientKind::Linear, square)) = placed(220.0, 100.0) else { panic!("{found:#?}") };
    assert!(near(square.end, 380.0, 100.0), "{square:?}");
    let Some((GradientKind::Radial, off)) = placed(300.0, 240.0) else { panic!("{found:#?}") };
    assert!(near(off.end, 320.0, 240.0) && off.focal.is_some_and(|f| near(f, 300.0, 220.0)), "{off:?}");
}

/// The format mixes on a smooth curve through a midpoint, so a Straight one off center is written as
/// a stop of its own and opens with the colors it had.
#[test]
fn a_straight_midpoint_is_written_as_a_stop() {
    let first = GradientStop { midpoint: 0.7, ..GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)) };
    let want = Gradient::new(GradientKind::Linear, vec![first, GradientStop::new(1.0, Color::rgb(0.0, 0.0, 0.0))]);
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let paint = Paint::Gradient(Box::new(GradientPaint::new(want.clone())));
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), paint, Paint::None);
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let back = crate::import(&write(&doc).bytes).unwrap().document;
    let Paint::Gradient(g) = children(&back.layers[0])[0].appearance.fill_paint() else { panic!("no gradient") };
    let got: Vec<_> = g.gradient.stops.iter().map(|s| ((s.offset * 100.0).round() as i32, s.midpoint)).collect();
    assert_eq!((g.gradient.midpoints, got), (MidpointCurve::Straight, vec![(0, 0.5), (70, 0.5), (100, 0.5)]));
    let (a, b) = (want.sample(0.35).0.to_rgb()[0], g.gradient.sample(0.35).0.to_rgb()[0]);
    assert!((a - b).abs() < 0.01, "{a} is not {b}");
}

/// A radial gradient's stops are listed from the first to the last, as §3.5.2's radial definition
/// lists them (10, then 100), and a linear gradient's stops are listed from the last to the first
/// (§1.4.3). Each stop keeps its color and its midpoint to the next stop. The reference app read a
/// radial gradient's stops listed from the last as one color (two stops) or inverted (three
/// stops), reported on #2807. Both gradients read back with their stops.
#[test]
fn radial_gradient_stops_are_listed_from_the_first() {
    let white = Color::rgb(1.0, 1.0, 1.0);
    let red = Color::rgb(1.0, 0.0, 0.0);
    let navy = Color::rgb(27.0 / 255.0, 42.0 / 255.0, 107.0 / 255.0);
    let stop = |offset: f32, color: Color, midpoint: f32| GradientStop { midpoint, ..GradientStop::new(offset, color) };
    let stops = vec![stop(0.0, white, 0.3), stop(0.3, red, 0.7), stop(1.0, navy, 0.5)];
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    for (kind, x) in [(GradientKind::Radial, 10.0), (GradientKind::Linear, 110.0)] {
        // Smooth, as the format draws a midpoint.
        let gradient = Gradient { midpoints: MidpointCurve::Smooth, ..Gradient::new(kind, stops.clone()) };
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let n = shape(&mut doc, shapes::rectangle(Rect::new(x, 10.0, x + 80.0, 90.0)), paint, Paint::None);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    // Each `%_Bs` line of a definition: its RGB color (`c m y k r g b 2`), midpoint and ramp point.
    let listed = |head: &str| -> Vec<([f64; 3], f64, f64)> {
        let def = text.split(head).nth(1).and_then(|t| t.split("BD\n").next()).unwrap_or_else(|| panic!("no {head:?} in\n{text}"));
        def.lines()
            .map(|l| {
                let n: Vec<f64> = l.trim_end_matches(" %_Bs").split_whitespace().map(|v| v.parse().unwrap()).collect();
                let [_, _, _, _, r, g, b, style, mid, ramp] = n.as_slice() else { panic!("{l}") };
                assert_eq!(*style, 2.0, "{l}");
                ([*r, *g, *b], *mid, *ramp)
            })
            .collect()
    };
    let rgb = |c: Color| c.to_rgb().map(f64::from);
    let first_first = [(rgb(white), 30.0, 0.0), (rgb(red), 70.0, 30.0), (rgb(navy), 50.0, 100.0)];
    let mut last_first = first_first;
    last_first.reverse();
    let same = |got: &[([f64; 3], f64, f64)], want: &[([f64; 3], f64, f64)]| {
        got.len() == want.len()
            && got.iter().zip(want).all(|((c, m, r), (wc, wm, wr))| {
                c.iter().zip(wc).all(|(a, b)| (a - b).abs() < 1e-3) && (m - wm).abs() < 1e-3 && (r - wr).abs() < 1e-3
            })
    };
    let radial = listed("(Gradient) 1 3 Bd\n[\n");
    assert!(same(&radial, &first_first), "{radial:?}\n{text}");
    let linear = listed("(Gradient 2) 0 3 Bd\n[\n");
    assert!(same(&linear, &last_first), "{linear:?}\n{text}");
    // Read back: both gradients, each stop at its offset with its color and midpoint.
    let doc = crate::import(&out.bytes).unwrap().document;
    let read: Vec<_> = children(&doc.layers[0])
        .iter()
        .filter_map(|n| if let Paint::Gradient(g) = n.appearance.fill_paint() { Some(g.gradient.clone()) } else { None })
        .collect();
    assert_eq!(read.iter().map(|g| g.kind).collect::<Vec<_>>(), [GradientKind::Radial, GradientKind::Linear], "{read:#?}");
    for g in &read {
        let got: Vec<_> = g.stops.iter().map(|s| (rgb(s.color), f64::from(s.midpoint) * 100.0, f64::from(s.offset) * 100.0)).collect();
        assert!(same(&got, &first_first), "{g:#?}");
    }
}

#[test]
fn reads_back_with_layers_groups_and_paths() {
    let out = write(&sample());
    let imported = crate::import(&out.bytes).unwrap();
    let doc = imported.document.clone();
    let names: Vec<_> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["Back", "Front"], "{:?}", imported.warnings);
    assert!(doc.layers[0].visible);
    assert!(!doc.layers[1].visible);
    let back = children(&doc.layers[0]);
    assert_eq!(back.len(), 4, "{back:#?}");
    // The group of two squares, the second locked.
    let NodeKind::Group { children: pair, clip: false } = &back[0].kind else { panic!("{:?}", back[0].kind) };
    assert_eq!(pair.len(), 2);
    assert!(!pair[0].locked && pair[1].locked);
    let a = &pair[0];
    assert_eq!(a.appearance.fill_paint().color(), Some(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(a.appearance.stroke_paint().color(), Some(Color::rgb(0.0, 0.0, 1.0)));
    // Four corners: the start point written again to close it isn't a fifth.
    let sq = a.path_data().unwrap();
    assert!(sq.subpaths[0].closed && sq.subpaths[0].anchors.len() == 4, "{sq:?}");
    assert!(sq.subpaths[0].anchors.iter().all(|p| p.kind == AnchorKind::Corner), "{sq:?}");
    let bounds = a.visual_bounds().unwrap();
    assert!((bounds.x0 - 9.0).abs() < 0.01 && (bounds.y0 - 9.0).abs() < 0.01, "{bounds:?}");
    // The ring: a compound path, even-odd.
    assert!(matches!(&back[1].kind, NodeKind::Compound { children, rule: FillRule::EvenOdd } if children.len() == 2), "{:?}", back[1].kind);
    // The clipping group: its clipping path first.
    let NodeKind::Group { children: window, clip: true } = &back[2].kind else { panic!("{:?}", back[2].kind) };
    assert!(matches!(window[0].kind, NodeKind::Path { clipping: true, .. }));
    // The gradient square.
    let Paint::Gradient(g) = back[3].appearance.fill_paint() else { panic!("{:?}", back[3].appearance) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(g.gradient.stops.len(), 2);
    assert_eq!(g.gradient.stops[0].color, Color::rgb(1.0, 1.0, 1.0));
    // The hidden layer: the ellipse with smooth points, and the image.
    let front = children(&doc.layers[1]);
    assert_eq!(front.len(), 2, "{:?} {:?}", front.iter().map(|n| &n.kind).collect::<Vec<_>>(), imported.warnings);
    let path = front[0].path_data().unwrap();
    assert_eq!(path.subpaths.len(), 1);
    assert!(path.subpaths[0].closed);
    assert!(path.subpaths[0].anchors.iter().all(|a| a.kind == AnchorKind::Smooth), "{path:?}");
    assert_eq!(path.subpaths[0].anchors.len(), 4, "{path:?}");
    let NodeKind::Image(im) = &front[1].kind else { panic!("{:?}", front[1].kind) };
    assert_eq!((im.width, im.height), (2, 1));
    let b = front[1].visual_bounds().unwrap();
    assert!((b.x0 - 170.0).abs() < 0.01 && (b.y0 - 70.0).abs() < 0.01 && (b.x1 - 190.0).abs() < 0.01, "{b:?}");
}

#[test]
fn spot_colours_are_custom_colours() {
    let mut doc = Document::new(100.0, 100.0);
    doc.swatches.push(vectorcraft_color::Swatch {
        name: "Spot Test".into(),
        paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)),
        global: true,
        spot: true,
    });
    let fill = Paint::Solid { color: Color::cmyk(0.0, 0.25, 0.5, 0.0), swatch: Some("Spot Test".into()), tint: 0.5 };
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), fill, Paint::None);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert!(text.contains("%%DocumentCustomColors: (Spot Test)"), "{text}");
    assert!(text.contains("0 0.5 1 0 (Spot Test) 0.5 x"), "{text}");
    let doc = crate::import(&out.bytes).unwrap().document;
    let n = &children(&doc.layers[0])[0];
    let Paint::Solid { swatch, tint, .. } = n.appearance.fill_paint() else { panic!() };
    assert_eq!(swatch.as_deref(), Some("Spot Test"));
    assert!((tint - 0.5).abs() < 1e-6);
}

/// A spot color defined in RGB is an RGB custom color in an RGB document (`Xx` and `XX`, the stop
/// color style 4 and `%%RGBCustomColor`), beside one defined in CMYK. The file opens with the
/// swatch's RGB values, and its program paints a tint of them mixed toward white.
#[test]
fn a_spot_color_defined_in_rgb_is_written_in_rgb() {
    let (ink, plate) = (Color::rgb(0.2, 0.4, 0.8), Color::cmyk(0.0, 0.5, 1.0, 0.0));
    let mut doc = Document::new(200.0, 100.0);
    for (name, color) in [("Ink", ink), ("Plate", plate)] {
        doc.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let solid = |name: &str, color: Color, tint: f32| Paint::Solid { color: color.tinted(tint), swatch: Some(name.into()), tint };
    let mut first = GradientStop::new(0.0, ink);
    first.swatch = Some("Ink".into());
    let blend = GradientPaint::new(Gradient::new(GradientKind::Linear, vec![first, GradientStop::new(1.0, Color::rgb(1.0, 1.0, 1.0))]));
    let layer = doc.layers[0].id;
    for (i, (fill, stroke)) in [
        (solid("Ink", ink, 0.5), Paint::None),
        (Paint::None, solid("Ink", ink, 1.0)),
        (solid("Plate", plate, 1.0), Paint::None),
        (Paint::Gradient(Box::new(blend)), Paint::None),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 10.0 + 45.0 * i as f64;
        let n = shape(&mut doc, shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0)), fill, stroke);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    for needle in [
        "%%DocumentCustomColors: (Ink)\n%%+ (Plate)\n%%CMYKCustomColor: 0 0.5 1 0 (Plate)\n%%RGBCustomColor: 0.2 0.4 0.8 (Ink)\n",
        "\n0.2 0.4 0.8 (Ink) 0.5 1 Xx\n",
        "\n0.2 0.4 0.8 (Ink) 0 1 XX\n",
        "\n0 0.5 1 0 (Plate) 0 x\n",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    // The stop has the ink's CMYK equivalent before its RGB values: ten values, then the style.
    let stop = text.lines().find(|l| l.ends_with("%_Bs") && l.contains("(Ink)")).unwrap();
    assert!(stop.ends_with(" 0.2 0.4 0.8 (Ink) 0 1 4 50 0 %_Bs"), "{stop}");
    assert_eq!(stop.split_whitespace().count(), 14, "{stop}");

    let read = crate::import(&out.bytes).unwrap().document;
    assert_eq!(read.swatch("Ink").map(|s| (s.spot, s.paint.clone())), Some((true, Paint::solid(ink))));
    assert_eq!(read.swatch("Plate").map(|s| (s.spot, s.paint.clone())), Some((true, Paint::solid(plate))));
    let art = children(&read.layers[0]);
    let Paint::Solid { color, swatch, tint } = art[0].appearance.fill_paint() else { panic!("{:?}", art[0].appearance) };
    assert_eq!((color, swatch.as_deref(), tint), (ink.tinted(0.5), Some("Ink"), 0.5));
    let Paint::Gradient(g) = art[3].appearance.fill_paint() else { panic!("{:?}", art[3].appearance) };
    let stop = g.gradient.stops.first().unwrap();
    assert_eq!((stop.color, stop.swatch.as_deref()), (ink, Some("Ink")));

    // Run as its program, which has no swatches.
    let page = crate::import_with(&out.bytes, false).unwrap().document;
    let (mut fills, mut strokes) = (vec![], vec![]);
    page.walk(|n| {
        fills.extend(n.appearance.fill_paint().color());
        strokes.extend(n.appearance.stroke_paint().color());
    });
    for (painted, want) in [(fills, [0.6, 0.7, 0.9]), (strokes, [0.2, 0.4, 0.8])] {
        let near = |c: &Color| matches!(*c, Color::Rgb { r, g, b } if [r, g, b].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3));
        assert!(painted.iter().any(near), "no {want:?} in {painted:?}");
    }
}

/// A spot color is written in RGB only where a plain fill of its color is, in an RGB document: a
/// Lab one while the document's spot colors use Lab values, with the fill's RGB values. It is a
/// CMYK custom color when they use CMYK values, when it is gray, and in a CMYK document.
#[test]
fn a_spot_color_is_written_in_rgb_as_a_plain_fill_is() {
    let lab = Color::lab(60.0, 20.0, -30.0);
    let rgb = Color::rgb(0.2, 0.4, 0.8);
    let written = |color: Color, mode: ColorMode, use_lab: bool| {
        let mut doc = Document::new(100.0, 100.0);
        (doc.color_mode, doc.spot_use_lab) = (mode, use_lab);
        doc.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true });
        let w = super::writer::Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        let encoding::Ink::Spot { full, .. } = w.ink(&Paint::Solid { color, swatch: Some("Ink".into()), tint: 1.0 }) else {
            panic!("a spot color: {color:?}")
        };
        (full, w.ink(&Paint::solid(color)))
    };
    for color in [rgb, lab] {
        let (full, plain) = written(color, ColorMode::Rgb, true);
        let encoding::Ink::Rgb(cmyk, rgb) = plain else { panic!("{plain:?}") };
        assert_eq!(full, encoding::SpotColor { cmyk, rgb: Some(rgb) });
    }
    for (color, mode, use_lab) in [(lab, ColorMode::Rgb, false), (Color::gray(0.5), ColorMode::Rgb, true), (rgb, ColorMode::Cmyk, true)] {
        let (full, _) = written(color, mode, use_lab);
        assert_eq!(full.rgb, None, "{color:?} in {mode:?}, Lab values {use_lab}");
        assert!(full.cmyk.iter().any(|v| *v > 0.0), "{full:?}");
    }
}

/// A document with a spot color swatch for each of `spots`, a square filled with each at half
/// tint, and a square whose linear gradient fill (the first spot color to white) names the
/// gradient swatch `gradient` (the document holds no such swatch; the writer reads only the
/// fill's name).
fn spots_and_gradient(spots: &[&str], gradient: &str) -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    for (i, name) in spots.iter().enumerate() {
        let c = i as f32 * 0.5;
        doc.swatches.push(vectorcraft_color::Swatch {
            name: (*name).into(),
            paint: Paint::solid(Color::cmyk(c, 0.5, 1.0, 0.0)),
            global: true,
            spot: true,
        });
        let fill = Paint::Solid { color: Color::cmyk(c / 2.0, 0.25, 0.5, 0.0), swatch: Some((*name).into()), tint: 0.5 };
        let x = 10.0 + 40.0 * i as f64;
        let n = shape(&mut doc, shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0)), fill, Paint::None);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let mut first = GradientStop::new(0.0, Color::cmyk(0.0, 0.5, 1.0, 0.0));
    first.swatch = Some(spots[0].into());
    let g = Gradient::new(GradientKind::Linear, vec![first, GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]);
    let mut paint = GradientPaint::new(g);
    paint.swatch = Some(gradient.into());
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 50.0, 50.0, 90.0)), Paint::Gradient(Box::new(paint)), Paint::None);
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    doc
}

/// `doc` written with the title `title`, and run as a PostScript program ([`prints_as`]).
fn write_titled(doc: &Document, title: &str) -> LegacyAiOutput {
    let o = LegacyAiOptions { title: title.into(), created: Some(0), ..LegacyAiOptions::default() };
    let out = export_legacy_ai(doc, &o).unwrap();
    prints_as(&out.bytes, doc, &o);
    out
}

/// The spot colors and gradients of the objects of `doc`'s first layer, in paint order: each
/// solid fill's swatch, and each gradient fill's swatch with its first stop's.
fn inks(doc: &Document) -> Vec<Option<String>> {
    let mut out = vec![];
    for n in children(&doc.layers[0]) {
        match n.appearance.fill_paint() {
            Paint::Solid { swatch, .. } => out.push(swatch.clone()),
            Paint::Gradient(g) => {
                out.push(g.swatch.clone());
                out.push(g.gradient.stops.first().and_then(|s| s.swatch.clone()));
            }
            _ => {}
        }
    }
    out
}

/// The title, spot color names and gradient names are written in Windows-1252, as layer names
/// are: é is 351 (octal) in the header's custom colors, each `x`, the gradient's definition, its
/// stops and `Bg`. The spot color and gradient names read back as they were.
#[test]
fn spot_gradient_and_title_names_are_written_in_windows_1252() {
    let doc = spots_and_gradient(&["Caf\u{e9}"], "D\u{e9}grad\u{e9}");
    let out = write_titled(&doc, "R\u{e9}sum\u{e9}");
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    for needle in [
        "%%Title: (R\\351sum\\351)\n",
        "%%DocumentCustomColors: (Caf\\351)\n",
        "%%CMYKCustomColor: 0 0.5 1 0 (Caf\\351)\n",
        "0 0.5 1 0 (Caf\\351) 0.5 x\n",
        "%AI5_BeginGradient: (D\\351grad\\351)\n(D\\351grad\\351) 0 2 Bd\n",
        "0 0.5 1 0 (Caf\\351) 0 3 50 0 %_Bs\n",
        "1 (D\\351grad\\351) ",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    assert!(!text.contains("\\303"), "{text}");
    assert!(!out.warnings.iter().any(|w| w == TITLE_AND_COLOR_NAMES), "{:?}", out.warnings);
    let read = crate::import(&out.bytes).unwrap().document;
    let names = inks(&read);
    let want = ["Caf\u{e9}", "D\u{e9}grad\u{e9}", "Caf\u{e9}"].map(|n| Some(n.to_string()));
    assert_eq!(names, want);
}

/// A title or spot color name past the end of its header line goes on in `%%+` lines.
#[test]
fn long_titles_and_spot_color_names_go_on_in_header_lines_of_255_characters() {
    let long = |start: &str| format!("{start}{}end", " Caf\u{e9} (R&D) \\".repeat(40));
    let name = long("Ink");
    let out = write_titled(&spots_and_gradient(&[name.as_str()], "Blend"), &long("Title"));
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    let (header, _) = text.split_once("%%EndComments\n").unwrap();
    let past: Vec<&str> = header.lines().filter(|l| l.len() > 255).collect();
    assert_eq!(past, Vec::<&str>::new());
    let whole = header.replace("\n%%+ ", "");
    let written = |start: &str| format!("({start}{}end)\n", r" Caf\351 \(R&D\) \\".repeat(40));
    for (key, start) in [("%%Title: ", "Title"), ("%%DocumentCustomColors: ", "Ink"), ("%%CMYKCustomColor: 0 0.5 1 0 ", "Ink")] {
        assert!(whole.contains(&format!("{key}{}", written(start))), "missing {key} in\n{header}");
    }
    let read = crate::import(&out.bytes).unwrap().document;
    assert_eq!(inks(&read), [name.as_str(), "Blend", name.as_str()].map(|n| Some(n.to_string())));
}

/// A character Windows-1252 can't hold is written as `?`, with one warning for all of these
/// names. Names that become the same are numbered, so the header, each `x` and each `Bg` still
/// tell the colors and gradients apart.
#[test]
fn names_outside_windows_1252_are_replaced_and_kept_apart() {
    // 赤 and 青 (spot colors), 渐变 and グラ (gradients), 日本 (the title).
    let mut doc = spots_and_gradient(&["\u{8d64}", "\u{9752}"], "\u{6e10}\u{53d8}");
    let g = Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))],
    );
    let mut paint = GradientPaint::new(g);
    paint.swatch = Some("\u{30b0}\u{30e9}".into());
    let n = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 50.0, 100.0, 90.0)), Paint::Gradient(Box::new(paint)), Paint::None);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write_titled(&doc, "\u{65e5}\u{672c}");
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    for needle in [
        "%%Title: (??)\n",
        "%%DocumentCustomColors: (?)\n%%+ (? 2)\n",
        "%%CMYKCustomColor: 0 0.5 1 0 (?)\n%%+ 0.5 0.5 1 0 (? 2)\n",
        "0 0.5 1 0 (?) 0.5 x\n",
        "0.5 0.5 1 0 (? 2) 0.5 x\n",
        "(??) 0 2 Bd\n",
        "(?? 2) 0 2 Bd\n",
        "0 0.5 1 0 (?) 0 3 50 0 %_Bs\n",
        "1 (??) ",
        "1 (?? 2) ",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    assert_eq!(out.warnings.iter().filter(|w| *w == TITLE_AND_COLOR_NAMES).count(), 1, "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w == LAYER_NAME), "{:?}", out.warnings);
    let read = crate::import(&out.bytes).unwrap().document;
    let want = [Some("?"), Some("? 2"), Some("??"), Some("?"), Some("?? 2"), None].map(|n| n.map(String::from));
    assert_eq!(inks(&read), want);
}

/// `doc` written with [`Numbered::take`](super::writer::Numbered::take) numbering names by its
/// counters (`scanned` false) or by searching the names given for each number it tries.
fn export_numbering(doc: &Document, scanned: bool) -> LegacyAiOutput {
    let o = LegacyAiOptions { created: Some(0), ..LegacyAiOptions::default() };
    super::writer::SCANNED_NAMES.with(|s| s.set(scanned));
    let out = export_legacy_ai(doc, &o);
    super::writer::SCANNED_NAMES.with(|s| s.set(false));
    out.unwrap()
}

/// A linear gradient from `color` to white, named `swatch`.
fn gradient_from(color: Color, swatch: Option<&str>) -> Paint {
    let g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, color), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 0.0))]);
    let mut paint = GradientPaint::new(g);
    paint.swatch = swatch.map(String::from);
    Paint::Gradient(Box::new(paint))
}

/// A name the counters give is the first free `name 2`, `name 3`… for every order of names, those
/// already numbered (`Sky 2`, `Gradient 2 2`) and the empty name included.
#[test]
fn numbered_names_are_the_first_free_number() {
    let bases = ["Gradient", "Gradient 2", "Gradient 3", "Gradient 2 2", "Sky", "Sky 2", "Sky 4", "?", "? 2", ""];
    let mut seed = 7u32;
    let order: Vec<&str> = (0..3000)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            bases[(seed >> 16) as usize % bases.len()]
        })
        .collect();
    let names = |scanned: bool| {
        super::writer::SCANNED_NAMES.with(|s| s.set(scanned));
        let mut numbered = super::writer::Numbered::default();
        let names: Vec<String> = order.iter().map(|b| numbered.take((*b).to_string())).collect();
        super::writer::SCANNED_NAMES.with(|s| s.set(false));
        names
    };
    let (counted, scanned) = (names(false), names(true));
    for (i, (c, s)) in counted.iter().zip(&scanned).enumerate() {
        assert_eq!(c, s, "name {i}, {:?}", order[i]);
    }
    let given: std::collections::HashSet<&String> = counted.iter().collect();
    assert_eq!(given.len(), counted.len(), "every name is given once");
}

/// Gradient definitions and spot colors whose names collide are numbered as the file has always
/// numbered them: a gradient's swatch name or `Gradient`, then the first free number, with equal
/// gradients sharing a definition. The whole file is the same either way.
#[test]
fn colliding_gradient_and_spot_names_are_numbered_as_before() {
    let mut doc = spots_and_gradient(&["\u{8d64}", "?", "\u{9752}", "? 2"], "Gradient 3");
    let layer = doc.layers[0].id;
    let swatches = [None, None, Some("Gradient"), None, Some("\u{6e10}"), Some("?"), None, Some("Gradient 2"), Some("")];
    for (i, swatch) in swatches.into_iter().enumerate() {
        let c = i as f32 / 10.0;
        for repeat in 0..2 {
            let x = 10.0 + 15.0 * i as f64;
            let r = Rect::new(x, 60.0 + 15.0 * f64::from(repeat), x + 10.0, 70.0 + 15.0 * f64::from(repeat));
            let n = shape(&mut doc, shapes::rectangle(r), gradient_from(Color::cmyk(c, 1.0 - c, 0.5, 0.0), swatch), Paint::None);
            doc.insert(Some(layer), usize::MAX, n).unwrap();
        }
    }
    let out = export_numbering(&doc, false);
    let before = export_numbering(&doc, true);
    let text = String::from_utf8(out.bytes).unwrap();
    assert_eq!(text, String::from_utf8(before.bytes).unwrap());
    assert_eq!(out.warnings, before.warnings);
    let defined: Vec<&str> = text.lines().filter_map(|l| l.strip_suffix(" 0 2 Bd")).collect();
    let want = [
        "(Gradient 3)",
        "(Gradient)",
        "(Gradient 2)",
        "(Gradient 4)",
        "(Gradient 5)",
        "(?)",
        "(? 2)",
        "(Gradient 6)",
        "(Gradient 2 2)",
        "(Gradient 7)",
    ];
    assert_eq!(defined, want);
    for name in want {
        assert_eq!(text.matches(&format!("1 {name} ")).count(), if name == "(Gradient 3)" { 1 } else { 2 }, "{name}");
    }
    assert!(text.contains("%%DocumentCustomColors: (?)\n%%+ (? 2)\n%%+ (? 3)\n%%+ (? 2 2)\n"), "{text}");
}

/// `doc` written with its gradient definitions found by comparing each in turn (`scanned`) or
/// through their index.
fn export_scanned(doc: &Document, scanned: bool) -> LegacyAiOutput {
    let o = LegacyAiOptions { created: Some(0), ..LegacyAiOptions::default() };
    super::writer::SCANNED_DEFINITIONS.with(|s| s.set(scanned));
    let out = export_legacy_ai(doc, &o);
    super::writer::SCANNED_DEFINITIONS.with(|s| s.set(false));
    out.unwrap()
}

/// A document of rectangles filled with gradients: one with a gradient swatch `Sky` of its own;
/// `distinct` with gradients of their own; `reused` with one of `ramps` others in turn; one with a
/// gradient swatch `Dawn` whose gradient is the first of those `ramps`; two whose gradients differ
/// only in the sign of a zero offset; and two with the same gradient, whose midpoint is not a
/// number.
fn many_gradients(distinct: u16, reused: u16, ramps: u16) -> Document {
    let mut doc = Document::new(1000.0, 1000.0);
    let layer = doc.layers[0].id;
    let shade = |i: u16, n: u16| f32::from(i) / f32::from(n.max(1));
    let mut paints = vec![gradient_from(Color::rgb(0.1, 0.2, 0.3), Some("Sky"))];
    for i in 0..distinct {
        paints.push(gradient_from(Color::rgb(shade(i, distinct), 0.5, 0.0), None));
    }
    for i in 0..reused {
        paints.push(gradient_from(Color::cmyk(0.0, shade(i % ramps.max(1), ramps), 0.5, 0.0), None));
    }
    paints.push(gradient_from(Color::cmyk(0.0, 0.0, 0.5, 0.0), Some("Dawn")));
    let stops = |offset: f32, midpoint: f32| {
        let mut first = GradientStop::new(offset, Color::rgb(0.2, 0.3, 0.4));
        first.midpoint = midpoint;
        let g = Gradient::new(GradientKind::Linear, vec![first, GradientStop::new(1.0, Color::BLACK)]);
        Paint::Gradient(Box::new(GradientPaint::new(g)))
    };
    paints.extend([stops(0.0, 0.5), stops(-0.0, 0.5), stops(0.0, f32::NAN), stops(0.0, f32::NAN)]);
    for (i, paint) in (0u16..).zip(paints) {
        let (x, y) = (f64::from(i % 40) * 25.0, f64::from(i / 40 % 40) * 25.0);
        let n = shape(&mut doc, shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)), paint, Paint::None);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    doc
}

/// Gradient definitions found through their index are those found by comparing each in turn: the
/// file is the same, byte for byte, with the same warnings. An earlier definition of the same
/// gradient serves a gradient swatch of another name; gradients that differ only in the sign of a
/// zero share a definition; a gradient that is not equal to itself is defined each time.
#[test]
fn indexed_gradient_definitions_write_the_same_file() {
    let doc = many_gradients(300, 300, 7);
    let (indexed, scanned) = (export_scanned(&doc, false), export_scanned(&doc, true));
    let differ = indexed.bytes.iter().zip(&scanned.bytes).position(|(a, b)| a != b);
    assert!(indexed.bytes == scanned.bytes, "the files differ from byte {differ:?} ({} and {} bytes)", indexed.bytes.len(), scanned.bytes.len());
    assert_eq!(indexed.warnings, scanned.warnings);
    assert_eq!(indexed.setting_notes, scanned.setting_notes);
    let text = String::from_utf8(indexed.bytes).unwrap();
    let defined: Vec<&str> = text.lines().filter_map(|l| l.strip_suffix(" 0 2 Bd")).collect();
    // `Sky`, 300 of their own, 7 reused, 1 for both signs of zero and 2 for the gradient that
    // is not a number.
    assert_eq!(defined.len(), 1 + 300 + 7 + 1 + 2, "{defined:?}");
    assert_eq!(defined.first(), Some(&"(Sky)"));
    assert!(!defined.contains(&"(Dawn)"), "{defined:?}");
}

/// A gradient is matched with the definitions of the same gradient, not with each definition:
/// 1,000 gradients of their own and 1,000 of 10 others take a comparison or so each, where
/// comparing each definition in turn takes hundreds of thousands.
#[test]
fn legacy_gradient_definitions_are_found_without_comparing_each() {
    let doc = many_gradients(1000, 1000, 10);
    let comparisons = |scanned: bool| {
        super::writer::GRADIENT_COMPARISONS.with(|c| c.set(0));
        export_scanned(&doc, scanned);
        super::writer::GRADIENT_COMPARISONS.with(std::cell::Cell::get)
    };
    let (indexed, scanned) = (comparisons(false), comparisons(true));
    assert!(indexed <= 2 * 2006, "{indexed} comparisons through the index");
    assert!(scanned > 100 * indexed, "{scanned} comparisons scanning, {indexed} through the index");
}

/// The time to write 5,000 rectangles with gradients of their own and 5,000 with 50 others, with
/// the definitions found by comparing each in turn and through their index: the median of 7 runs
/// of each, alternating, with the files compared. Run with
/// `cargo test --release -p vectorcraft-eps --lib -- --ignored --nocapture legacy_gradient_definitions_timing`.
#[test]
#[ignore = "timing"]
fn legacy_gradient_definitions_timing() {
    let doc = many_gradients(5000, 5000, 50);
    let mut times = [vec![], vec![]];
    let mut files: [Option<Vec<u8>>; 2] = [None, None];
    let mut how = "";
    for _ in 0..7 {
        for (k, scanned) in [true, false].into_iter().enumerate() {
            let (start, h) = thread_time();
            let out = export_scanned(&doc, scanned);
            times[k].push(thread_time().0.saturating_sub(start));
            how = h;
            files[k].get_or_insert(out.bytes);
        }
    }
    assert_eq!(files[0], files[1]);
    for t in &mut times {
        t.sort();
    }
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    println!("10,006 gradient fills, median of 7 runs ({how}):");
    println!("| definitions found | median (ms) | runs (ms) |");
    println!("|---|---:|---|");
    for (k, label) in ["comparing each in turn", "through the index"].into_iter().enumerate() {
        let runs: Vec<String> = times[k].iter().map(|d| format!("{:.1}", ms(*d))).collect();
        println!("| {label} | {:.1} | {} |", ms(times[k][3]), runs.join(", "));
    }
}

/// The time this thread has run, and how it was measured.
fn thread_time() -> (std::time::Duration, &'static str) {
    if let Some(ns) = std::fs::read_to_string("/proc/thread-self/schedstat").ok().and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok()) {
        return (std::time::Duration::from_nanos(ns), "thread CPU time");
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    (START.get_or_init(std::time::Instant::now).elapsed(), "wall-clock time")
}

/// The time to write 1,500 objects that each have a gradient of their own and no swatch name,
/// with a few named ones that collide, numbering names by counters and by searching the names
/// given: the median of 7 runs of each, alternating, with the files compared. Run with
/// `cargo test --release -p vectorcraft-eps --lib -- --ignored --nocapture many_unnamed_gradients`.
#[test]
#[ignore = "timing"]
fn many_unnamed_gradients_are_named_quickly() {
    let mut doc = Document::new(1000.0, 1000.0);
    let layer = doc.layers[0].id;
    let count = 1500u16;
    for i in 0..count + 4 {
        let swatch = match i {
            0 => Some("Gradient 3"),
            1 => Some("Gradient"),
            2 | 3 => Some("Sky"),
            _ => None,
        };
        let t = f32::from(i) / f32::from(count + 4);
        let (x, y) = (f64::from(i % 40) * 25.0, f64::from(i / 40) * 25.0);
        let paint = gradient_from(Color::rgb(t, 1.0 - t, (t * 7.0).fract()), swatch);
        let n = shape(&mut doc, shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)), paint, Paint::None);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let mut times = [vec![], vec![]];
    let mut files: [Option<Vec<u8>>; 2] = [None, None];
    let mut how = "";
    for _ in 0..7 {
        for (k, scanned) in [false, true].into_iter().enumerate() {
            let (start, h) = thread_time();
            let out = export_numbering(&doc, scanned);
            times[k].push(thread_time().0.saturating_sub(start));
            how = h;
            let defs = String::from_utf8_lossy(&out.bytes).lines().filter(|l| l.ends_with(" Bd")).count();
            assert_eq!(defs, usize::from(count) + 4);
            files[k].get_or_insert(out.bytes);
        }
    }
    assert_eq!(files[0], files[1]);
    for t in &mut times {
        t.sort();
    }
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    println!("{} gradient definitions, median of 7 runs ({how}):", count + 4);
    println!("| naming | median (ms) | runs (ms) |");
    println!("|---|---:|---|");
    for (k, label) in ["counters", "search of the names given"].into_iter().enumerate() {
        let runs: Vec<String> = times[k].iter().map(|d| format!("{:.1}", ms(*d))).collect();
        println!("| {label} | {:.1} | {} |", ms(times[k][3]), runs.join(", "));
    }
}

/// #6502: the legacy writer gives Yellow, Magenta and Cyan (presets 4, 5 and 6) the file's
/// indexes 6, 4 and 5, and they open as the same presets.
#[test]
fn layer_presets_are_written_with_the_files_colour_index() {
    let mut doc = Document::new(100.0, 100.0);
    doc.layers.clear();
    for i in 3..8u8 {
        let id = doc.alloc_id();
        doc.layers.push(Arc::new(Node::layer(id, &format!("P{i}"), vectorcraft_doc::LayerColor::Preset(i))));
    }
    let out = write(&doc);
    let text = String::from_utf8_lossy(&out.bytes).replace("\r\n", "\n");
    for (i, index) in [(3, 3), (4, 6), (5, 4), (6, 5), (7, 7)] {
        let [r, g, b] = vectorcraft_doc::LAYER_COLORS[i].1;
        let want = format!(" 0 {index} {r} {g} {b} Lb\n(P{i}) Ln\n");
        assert!(text.contains(&want), "missing {want:?} in\n{text}");
    }
    let read = crate::import(&out.bytes).unwrap().document;
    let colors: Vec<_> = read
        .layers
        .iter()
        .filter_map(|l| match l.kind {
            NodeKind::Layer { color, .. } => Some(color),
            _ => None,
        })
        .collect();
    assert_eq!(colors, (3..8u8).map(vectorcraft_doc::LayerColor::Preset).collect::<Vec<_>>());
}

#[test]
fn losses_are_warned() {
    let mut doc = sample();
    // A sublayer, a hidden object, a named object, type and half opacity.
    let back = doc.layers[0].id;
    let sub = Node::layer(doc.alloc_id(), "Sub", vectorcraft_doc::LayerColor::Preset(2));
    let sub = doc.insert(Some(back), usize::MAX, sub).unwrap();
    let mut hidden = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None);
    hidden.visible = false;
    doc.insert(Some(sub), usize::MAX, hidden).unwrap();
    let mut named = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None);
    named.name = Some("Named".into());
    named.opacity = 0.5;
    doc.insert(Some(sub), usize::MAX, named).unwrap();
    let w = write(&doc).warnings;
    for expected in [SUBLAYERS, HIDDEN_LAYER, NAMES, TRANSPARENCY] {
        assert!(w.iter().any(|x| x == expected), "{expected} not in {w:?}");
    }
    // The sublayer is a group in its layer.
    let doc = crate::import(&write(&doc).bytes).unwrap().document;
    let last = children(&doc.layers[0]).last().unwrap();
    assert!(matches!(&last.kind, NodeKind::Group { children, .. } if children.len() == 1), "{:?}", last.kind);
}

/// Fills, strokes, objects and layers at opacity 0 draw nothing, and the format has no opacity:
/// none of them is painted (a path's own fill and stroke, an object in a group, the opaque art of
/// a group at opacity 0, a layer's art), the opaque square beside them is, and the file prints as
/// the canvas draws the document ([`write`] runs it).
#[test]
fn art_at_opacity_0_is_not_painted() {
    let green = || Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let square = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
    let mut items = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 10.0, 90.0, 40.0)), green(), green());
    for item in &mut items.appearance.items {
        match item {
            AppearanceItem::Fill(f) => f.opacity = 0.0,
            AppearanceItem::Stroke(s) => s.opacity = 0.0,
        }
    }
    let mut object = shape(&mut doc, shapes::rectangle(Rect::new(110.0, 10.0, 140.0, 40.0)), green(), Paint::None);
    object.opacity = 0.0;
    let group = Node::group(doc.alloc_id(), vec![Arc::new(object)]);
    let opaque = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 50.0, 40.0, 80.0)), green(), Paint::None);
    let mut clear_group = Node::group(doc.alloc_id(), vec![Arc::new(opaque)]);
    clear_group.opacity = 0.0;
    for n in [square, items, group, clear_group] {
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let clear = doc.add_layer(Some("Clear"));
    let on_clear = shape(&mut doc, shapes::rectangle(Rect::new(160.0, 10.0, 190.0, 40.0)), green(), Paint::None);
    doc.insert(Some(clear), usize::MAX, on_clear).unwrap();
    if let Some(l) = doc.layers.iter_mut().find(|l| l.id == clear) {
        Arc::make_mut(l).opacity = 0.0;
    }
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    assert!(text.contains("1 0 0 Xa\n"), "the opaque square is painted: {text}");
    assert!(!text.contains("0 1 0 Xa") && !text.contains("0 1 0 XA"), "nothing at opacity 0 is painted: {text}");
}

/// The transparency of a layer with art to write gives the warning that an object's gives, and that
/// of a layer without art, or at opacity 0, does not.
#[test]
fn the_transparency_of_a_layer_is_warned_about() {
    let warned = |doc: &Document| write(doc).warnings.iter().any(|w| w == TRANSPARENCY);
    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    Arc::make_mut(&mut doc.layers[0]).opacity = 0.5;
    assert!(!warned(&doc), "nothing on the layer");
    let square = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
    doc.insert(Some(layer), usize::MAX, square).unwrap();
    assert!(warned(&doc), "opacity");
    Arc::make_mut(&mut doc.layers[0]).opacity = 0.0;
    assert!(!warned(&doc), "opacity 0");
    let l = Arc::make_mut(&mut doc.layers[0]);
    (l.opacity, l.blend) = (1.0, vectorcraft_color::BlendMode::Multiply);
    assert!(warned(&doc), "blending mode");

    let l = Arc::make_mut(&mut doc.layers[0]);
    (l.opacity, l.blend) = (0.5, vectorcraft_color::BlendMode::Normal);
    Arc::make_mut(&mut l.children_mut().unwrap()[0]).visible = false;
    for (hidden, expected) in [(HiddenObjects::Omit, false), (HiddenObjects::Layer, true)] {
        let out = write_with(&doc, LegacyAiOptions { hidden, ..LegacyAiOptions::default() });
        assert_eq!(out.warnings.iter().any(|w| w == TRANSPARENCY), expected, "{hidden:?}");
    }
}

/// A paint that isn't a color is written as a color, not black: a gradient as its stops' average
/// color, a pattern and a gradient without stops as a middle gray.
#[test]
fn paints_that_are_not_colors_are_written_as_their_nearest_colors() {
    let doc = Document::new(100.0, 100.0);
    let w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
    let gradient = |stops| w.ink(&Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))));
    let purple = gradient(vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))]);
    assert!(
        matches!(purple, encoding::Ink::Rgb(_, [r, g, b]) if (r - 0.5).abs() < 0.01 && g < 0.01 && (b - 0.5).abs() < 0.01),
        "red and blue stops average to purple: {purple:?}"
    );
    assert_eq!(gradient(vec![]), encoding::Ink::Gray(0.5));
    assert_eq!(w.ink(&Paint::Pattern { pattern: "none".into(), xf: Affine::IDENTITY }), encoding::Ink::Gray(0.5));
}

#[test]
fn several_fills_and_odd_strokes_become_objects() {
    let mut doc = Document::new(100.0, 100.0);
    let mut n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), red(), Paint::solid(Color::gray(1.0)));
    let mut a = (*n.appearance).clone();
    if let Some(AppearanceItem::Stroke(s)) = a.items.iter_mut().find(|i| !i.is_fill()) {
        s.align = vectorcraft_doc::StrokeAlign::Inside;
    }
    n.appearance = a.into();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w.contains("filled outlines")), "{:?}", out.warnings);
    let doc = crate::import(&out.bytes).unwrap().document;
    let n = &children(&doc.layers[0])[0];
    // The fill, then the stroke's outline filled.
    assert!(matches!(&n.kind, NodeKind::Group { children, .. } if children.len() == 2), "{:?}", n.kind);
}

#[test]
fn art_stays_put_on_an_artboard_a_fraction_of_a_point_tall() {
    let mut doc = Document::new(100.0, 364.252);
    let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 20.0, 30.0, 40.0)), red(), Paint::None);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    // The artboard's top is on a whole point (365); the template box's centre is the artboard's.
    assert!(text.contains("%AI3_TemplateBox: 50 182.874 50 182.874\n"), "{text}");
    assert!(text.contains("10 345 m\n"), "{text}");
    let doc = crate::import(text.as_bytes()).unwrap().document;
    let b = children(&doc.layers[0])[0].visual_bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-3 && (b.y0 - 20.0).abs() < 1e-3 && (b.y1 - 40.0).abs() < 1e-3, "{b:?}");
}

/// The file prints as the document with every layer shown: run as a PostScript program
/// ([`write_with`] checks it), its paths, fills, strokes, compound path, clipping group and image
/// draw where and as the document has them (its gradient filled with its first stop's colour, as
/// the prolog fills gradients). Read for its layers, it is read from its program, which has the
/// gradient.
#[test]
fn prints_as_the_document() {
    let mut doc = sample();
    if let Some(l) = doc.layers.get_mut(1) {
        Arc::make_mut(l).visible = true;
    }
    let out = write(&doc);
    let read = crate::import(&out.bytes).unwrap().document;
    let mut gradients = 0;
    read.walk(|n| {
        gradients += n.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Gradient(_)))).count()
    });
    assert_eq!((read.layers.len(), gradients), (2, 1));
}

/// With Don't Fill Open Paths on, a path of an open and a closed subpath prints with the fill of the
/// closed one alone ([`write_with`] checks it), and its stroke goes along both.
#[test]
fn a_path_of_open_and_closed_subpaths_fills_only_the_closed_ones() {
    use craft_geom::{Point, SubPath};
    let corner = SubPath::polyline(&[Point::new(110.0, 10.0), Point::new(190.0, 10.0), Point::new(190.0, 90.0)], false);
    let square = [(10.0, 10.0), (60.0, 10.0), (60.0, 60.0), (10.0, 60.0)].map(|(x, y)| Point::new(x, y));
    let mixed = PathData::new(vec![SubPath::polyline(&square, true), corner]);
    for stroke in [Paint::None, Paint::solid(Color::BLACK)] {
        let mut doc = Document::new(200.0, 100.0);
        doc.setup.dont_fill_open_paths = true;
        let n = shape(&mut doc, mixed.clone(), red(), stroke.clone());
        let l = doc.layers[0].id;
        doc.insert(Some(l), 0, n).unwrap();
        let out = write(&doc);
        let (mut filled, mut open) = (vec![], 0);
        crate::import(&out.bytes).unwrap().document.walk(|n| {
            let Some(path) = n.path_data() else { return };
            open += path.subpaths.iter().filter(|sp| !sp.closed).count();
            if n.appearance.items.iter().any(|i| i.is_fill() && !i.paint().is_none()) {
                let b = path.bounds().unwrap();
                filled.push((b.width().round(), b.height().round()));
            }
        });
        // The open one is there without a stroke too.
        assert_eq!((filled, open), (vec![(50.0, 50.0)], 1), "{stroke:?}");
    }
}

#[test]
fn needs_an_artboard() {
    let mut doc = Document::new(100.0, 100.0);
    doc.artboards.clear();
    assert!(export_legacy_ai(&doc, &LegacyAiOptions::default()).is_err());
}

/// Every text object of `doc`'s layers, in paint order.
fn texts(doc: &Document) -> Vec<(Node, vectorcraft_doc::TextObject)> {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push((n.clone(), (**t).clone()));
        }
    });
    out
}

fn style(size: f64, fill: Paint) -> vectorcraft_doc::CharStyle {
    vectorcraft_doc::CharStyle { size, fill, ..vectorcraft_doc::CharStyle::default() }
}

/// A document of point type (two paragraphs, the second centred, accented letters and a euro
/// sign), area type in a 100 × 50 frame and type on a path starting a quarter of the way along.
fn typed() -> Document {
    use vectorcraft_doc::{Justify, ParaStyle, TextKind, TextObject, TextRun};
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let mut point = TextObject::point(craft_geom::Point::new(20.0, 40.0), "Héllo €5\nWorld", style(18.0, red()));
    point.runs.push(TextRun::new(" again", style(12.0, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)))));
    point.set_paragraph_styles(vec![ParaStyle::default(), ParaStyle { justify: Justify::Center, ..ParaStyle::default() }]);
    let mut area = TextObject::point(craft_geom::Point::ZERO, "Area type flows in its frame", style(10.0, Paint::solid(Color::BLACK)));
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
    area.xf = Affine::translate((20.0, 80.0));
    let mut on_path = TextObject::point(craft_geom::Point::ZERO, "Along a path", style(12.0, Paint::solid(Color::gray(0.5))));
    let mut line = PathData::new(vec![]);
    line.subpaths.push(craft_geom::SubPath::polyline(&[(150.0, 150.0).into(), (250.0, 150.0).into(), (250.0, 190.0).into()], false));
    on_path.kind = TextKind::OnPath { path: line, start: 0.25, end: None };
    on_path.xf = Affine::IDENTITY;
    for t in [point, area, on_path] {
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    doc
}

#[test]
fn type_is_written_as_text_objects() {
    let out = write(&typed());
    let text = String::from_utf8(out.bytes).unwrap();
    for needle in [
        "%%DocumentFonts: ",
        "%%IncludeFont: ",
        "\nTE\n",
        "%AI3_BeginEncoding: _",
        "0 To\n1 0 0 1 20 160 0 Tp\nTP\n",
        "1 To\n",
        "2 To\n",
        " Tf\n",
        "TO\n",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    // Windows-1252: é is 351 (octal), the euro sign 200, the paragraph ends with `\r`.
    assert!(text.contains("(H\\351llo \\2005\\r) Tx\n"), "{text}");
    // The second paragraph centred.
    assert!(text.contains("1 Ta\n"), "{text}");
    // The area's frame in art space, painted with nothing.
    assert!(text.contains("20 120 m\n"), "{text}");
    assert!(!out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
}

/// Type whose font isn't available is written under that font's name, not the name of the fallback
/// font that draws it. A family name without ASCII letters takes the fallback font's name.
#[test]
fn type_in_an_unavailable_font_names_that_font() {
    let drawn = vectorcraft_text::FontDb::global().face("Nonexistent Sans Probe", "Bold").expect("a fallback font").postscript_name();
    for (family, name) in [("Nonexistent Sans Probe", "NonexistentSansProbe-Bold"), ("不在書体", drawn.as_str())] {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("type") };
        (t.runs[0].style.font_family, t.runs[0].style.font_style) = (family.into(), "Bold".into());
        let text = String::from_utf8(write(&doc).bytes).unwrap();
        assert!(text.contains(&format!("\n/_{name} 18 ")), "{family}: {text}");
        // The bundled fallback font is TrueType; the font that isn't available takes the file's encoding.
        assert_eq!(text.contains(&format!("\n[/_{name}/{name} 0 0 1 TZ\n")), name != drawn, "{family}: {text}");
    }
}

/// Accented Latin type in a font with a Chinese font's name that isn't installed is written in the
/// file's encoding (`useDefault` 1), and reopens as the same characters, not as GBK.
#[test]
fn latin_type_in_an_unavailable_chinese_font_reopens_unchanged() {
    let text = String::from_utf8(write(&typed_in("SimSun Unavailable Probe", "ÖÐÎÄ", |_| ())).bytes).unwrap();
    assert!(text.contains("/_SimSunUnavailableProbe") && text.contains(" 0 0 1 TZ\n"), "{text}");
    assert!(text.contains("(\\326\\320\\316\\304) Tx\n"), "{text}");
    let back = crate::import(text.as_bytes()).unwrap().document;
    assert_eq!(texts(&back).iter().map(|(_, t)| t.plain_text()).collect::<Vec<_>>(), ["ÖÐÎÄ"]);
}

/// A legacy `.ai` text object names a font, not a setting of its variation axes: type with
/// Variable Font settings is written in the font's style, with the warning that they are left out.
#[test]
fn variable_font_settings_are_warned_as_left_out() {
    let mut doc = typed();
    assert!(!write(&doc).warnings.iter().any(|w| w == TYPE_ATTRIBUTES));
    let id = texts(&doc)[0].0.id;
    if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].style.font_axes.insert("wght".into(), 650.0);
    }
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    assert!(String::from_utf8(out.bytes).unwrap().contains("(H\\351llo \\2005\\r) Tx\n"), "still written as text");
}

/// Give the type path of text object `id` of `doc` the fills and strokes `ap`.
fn paint_type_path(doc: &mut Document, id: vectorcraft_doc::NodeId, ap: Appearance) {
    match doc.node_mut(id).map(|n| &mut n.kind) {
        Some(NodeKind::Text(t)) => t.type_path_paint = Some(Box::new(ap)),
        _ => panic!("no type {id:?}"),
    }
}

/// The RGB of solid paint `p`, or None.
fn rgb_of(p: &Paint) -> Option<[f32; 3]> {
    match p {
        Paint::Solid { color, .. } => Some(color.to_rgb()),
        _ => None,
    }
}

/// A type path's solid fill and plain stroke paint the frame or path of its text object (`f`, `s`,
/// `b`, or `F`, `S`, `B` on an open path): read back, area type and type on a path keep them, the
/// file prints them behind the characters ([`write`]), and point type has none.
#[test]
fn a_type_path_keeps_its_fill_and_stroke() {
    let mut doc = typed();
    let ids: Vec<_> = texts(&doc).iter().map(|(n, _)| n.id).collect();
    let (yellow, blue) = (Color::rgb(1.0, 0.9, 0.0), Color::rgb(0.0, 0.0, 1.0));
    paint_type_path(&mut doc, ids[1], Appearance::basic(Paint::solid(yellow), Paint::solid(blue), 2.0));
    let stroke_only =
        Appearance { items: vec![AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(blue), 3.0))], ..Appearance::default() };
    paint_type_path(&mut doc, ids[2], stroke_only);
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert!(text.contains("\nb\nTP\n"), "the area's closed frame is filled and stroked: {text}");
    assert!(text.contains("\nS\nTP\n"), "the open path is stroked: {text}");
    let back = crate::import(&out.bytes).unwrap().document;
    let read = texts(&back);
    assert_eq!(read.len(), 3);
    assert!(read[0].1.type_path_appearance().is_none(), "point type has no type path");
    let area = read[1].1.type_path_appearance().unwrap_or_else(|| panic!("the area's frame lost its paint"));
    let near = |a: Option<[f32; 3]>, b: Color| a.is_some_and(|a| a.iter().zip(b.to_rgb()).all(|(x, y)| (x - y).abs() < 2e-3));
    assert!(near(rgb_of(&area.fill_paint()), yellow), "{area:?}");
    assert!(near(rgb_of(&area.stroke_paint()), blue), "{area:?}");
    assert!((area.stroke_width() - 2.0).abs() < 1e-6, "{area:?}");
    let path = read[2].1.type_path_appearance().unwrap_or_else(|| panic!("the path lost its paint"));
    assert!(path.fill().is_none(), "{path:?}");
    assert!(near(rgb_of(&path.stroke_paint()), blue) && (path.stroke_width() - 3.0).abs() < 1e-6, "{path:?}");
}

/// A solid fill on a two-contour area frame survives as a separate compound path behind the type.
#[test]
fn a_compound_area_frame_keeps_both_painted_contours() {
    let mut doc = typed();
    let area = texts(&doc)[1].0.id;
    let Some(NodeKind::Text(t)) = doc.node_mut(area).map(|n| &mut n.kind) else { panic!("area type is missing") };
    let TextKind::Area { frame } = &mut t.kind else { panic!("expected area type") };
    frame.subpaths.extend(shapes::rectangle(Rect::new(120.0, 0.0, 160.0, 50.0)).subpaths);
    paint_type_path(&mut doc, area, Appearance::basic(red(), Paint::None, 0.0));
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let back = crate::import(&out.bytes).unwrap().document;
    let read = texts(&back);
    let TextKind::Area { frame } = &read[1].1.kind else { panic!("expected area type after import") };
    assert_eq!(frame.subpaths.len(), 1, "the text object still uses its first contour as its frame");
    assert!(read[1].1.type_path_appearance().is_none(), "paint belongs to the separate compound path");
    let mut painted_contours = 0;
    back.walk(|n| {
        if let NodeKind::Compound { children, .. } = &n.kind
            && !n.appearance.fill_paint().is_none()
        {
            painted_contours += children.iter().filter_map(|c| c.path_data()).map(|p| p.subpaths.len()).sum::<usize>();
            let [r, g, b] = n.appearance.fill_paint().color().expect("solid frame fill").to_rgb();
            assert!(r > g && r > b, "the compound path keeps its red fill");
        }
    });
    assert_eq!(painted_contours, 2, "both frame contours are painted after export and import");
}

/// A two-contour area frame whose only stroke has no width draws nothing, so no path is written
/// for it beside the type.
#[test]
fn a_compound_area_frame_without_drawable_paint_writes_no_path() {
    let mut doc = typed();
    let area = texts(&doc)[1].0.id;
    let Some(NodeKind::Text(t)) = doc.node_mut(area).map(|n| &mut n.kind) else { panic!("area type is missing") };
    let TextKind::Area { frame } = &mut t.kind else { panic!("expected area type") };
    frame.subpaths.extend(shapes::rectangle(Rect::new(120.0, 0.0, 160.0, 50.0)).subpaths);
    paint_type_path(&mut doc, area, Appearance::basic(Paint::None, red(), 0.0));
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let back = crate::import(&out.bytes).unwrap().document;
    let mut shapes = 0;
    back.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            shapes += 1;
        }
    });
    assert_eq!(shapes, 0, "only the type objects come back");
    assert_eq!(texts(&back).len(), texts(&doc).len());
}

/// A zero-width frame stroke stays absent after export and import, with or without a fill.
#[test]
fn zero_width_type_path_strokes_do_not_become_hairlines() {
    let mut doc = typed();
    let ids: Vec<_> = texts(&doc).iter().map(|(n, _)| n.id).collect();
    paint_type_path(&mut doc, ids[1], Appearance::basic(red(), Paint::solid(Color::BLACK), 0.0));
    paint_type_path(&mut doc, ids[2], Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0));
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let back = crate::import(&out.bytes).unwrap().document;
    let read = texts(&back);
    let area = read[1].1.type_path_appearance().expect("the frame keeps its fill");
    assert!(!area.fill_paint().is_none());
    assert!(area.stroke_paint().is_none(), "a zero-width stroke must not become a hairline");
    assert!(read[2].1.type_path_appearance().is_none(), "the unfilled path has no visible paint");
}

/// Attaching painted type to perspective suppresses both inline and separate frame paint,
/// including when the characters are exported as outlines.
#[test]
fn perspective_type_does_not_export_its_stored_frame_paint() {
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))));
    for fill in [red(), gradient] {
        for outline_text in [false, true] {
            let mut doc = typed();
            let ids: Vec<_> = texts(&doc).iter().skip(1).map(|(n, _)| n.id).collect();
            for &id in &ids {
                doc.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            }
            let opts = LegacyAiOptions { outline_text, ..LegacyAiOptions::default() };
            let before = export_legacy_ai(&doc, &opts).unwrap();
            for &id in &ids {
                paint_type_path(&mut doc, id, Appearance::basic(fill.clone(), Paint::solid(Color::BLACK), 2.0));
                assert!(doc.node(id).unwrap().type_path_shape().is_none());
            }
            let after = export_legacy_ai(&doc, &opts).unwrap();
            let before = crate::import(&before.bytes).unwrap().document;
            let after = crate::import(&after.bytes).unwrap().document;
            let paths = |doc: &Document| {
                let mut count = 0;
                doc.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Path { .. })));
                count
            };
            assert_eq!(paths(&after), paths(&before), "stored frame paint must not add an unprojected path");
            let read = texts(&after);
            assert_eq!(read.len(), if outline_text { 0 } else { ids.len() + 1 }, "the type is written as text unless outlined");
            assert!(read.iter().all(|(_, t)| t.type_path_appearance().is_none()), "no inline frame paint");
        }
    }
}

/// A type path's fill that a text object's frame can't hold (a gradient) is written as a path
/// object of its own behind the text object, which prints it ([`write`]).
#[test]
fn a_type_path_gradient_is_written_as_a_path_behind_the_type() {
    let mut doc = typed();
    let area = texts(&doc)[1].0.id;
    let g = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::rgb(0.0, 0.6, 0.0)), GradientStop::new(1.0, Color::WHITE)]);
    let fill = Paint::Gradient(Box::new(GradientPaint::new(g)));
    paint_type_path(&mut doc, area, Appearance::basic(fill, Paint::None, 0.0));
    let paths = |d: &Document| {
        let mut n = 0;
        d.walk(|c| n += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        n
    };
    let back = crate::import(&write(&doc).bytes).unwrap().document;
    assert_eq!(paths(&back), paths(&doc) + 1, "the frame's own path");
    assert!(texts(&back)[1].1.type_path_appearance().is_none(), "the text object's frame is painted with nothing");
}

/// Hidden rows, row opacity, blend modes, row effects, and stack effects require a separate
/// fallback path; none may become inline frame paint on the exported text object.
#[test]
fn type_path_appearance_guards_use_a_separate_fallback_path() {
    for guard in ["hidden", "opacity", "blend", "row effect", "stack effect"] {
        let mut doc = typed();
        let area = texts(&doc)[1].0.id;
        let mut ap = Appearance::basic(red(), Paint::None, 0.0);
        let effect = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true };
        match guard {
            "hidden" => ap.fill_mut().unwrap().visible = false,
            "opacity" => ap.fill_mut().unwrap().opacity = 0.4,
            "blend" => ap.fill_mut().unwrap().blend = BlendMode::Multiply,
            "row effect" => ap.fill_mut().unwrap().effects.push(effect),
            "stack effect" => ap.effects.push(effect),
            _ => panic!("unknown guard {guard}"),
        }
        paint_type_path(&mut doc, area, ap);
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let text = String::from_utf8_lossy(&out.bytes);
        assert!(text.contains("\nn\nTP\n"), "{guard}: the frame has no inline paint");
        assert!(!text.contains("\nf\nTP\n"), "{guard}: no inline frame fill");
        let back = crate::import(&out.bytes).unwrap().document;
        assert!(texts(&back)[1].1.type_path_appearance().is_none(), "{guard}");
        let mut paths = Vec::new();
        back.walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                paths.push(n.appearance.fill_paint());
            }
        });
        assert_eq!(paths.len(), 1, "{guard}: the fallback writes a separate path");
        assert_eq!(paths[0].is_none(), guard == "hidden", "{guard}: hidden paint stays absent");
        if matches!(guard, "opacity" | "blend") {
            assert!(out.warnings.iter().any(|w| w == TRANSPARENCY), "{guard}: {:?}", out.warnings);
        }
    }
}

/// A legacy `.ai` text object has no Insert Aki (§15.4): type with Insert Aki Left or Right is
/// written as text with the warning that it is left out. Written as outlines, the glyphs keep the
/// space it adds, and nothing is reported.
#[test]
fn insert_aki_is_warned_as_left_out_of_text() {
    for (left, right) in [(250.0, 0.0), (0.0, 125.0)] {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            t.runs[0].style.aki_left = left;
            t.runs[0].style.aki_right = right;
        }
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{left} {right}: {:?}", out.warnings);
        assert!(String::from_utf8(out.bytes).unwrap().contains("(H\\351llo \\2005\\r) Tx\n"), "still written as text");
    }
    let width = |aki: f64| {
        let mut st = style(20.0, red());
        st.aki_left = aki;
        st.aki_right = aki;
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 40.0), "HH", st);
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let out = write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
        assert!(!out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
        let back = crate::import(&out.bytes).unwrap().document;
        children(&children(&back.layers[0])[0])[0].visual_bounds().unwrap().width()
    };
    // Between the two H's: 0.5 em after the first and 0.5 em before the second, 20 pt.
    let (plain, spaced) = (width(0.0), width(500.0));
    assert!((spaced - plain - 20.0).abs() < 0.05, "{plain} {spaced}");
}

/// Standard Vertical Roman Alignment is written as `TV` and Tate-chu-yoko in horizontal type as a
/// Kumi block recorded for later use, `TY` (§15.3.4). A text object with the alignment mark on
/// some characters also writes `1 TV` before characters without it that come first. The marks read
/// back on the same characters, and a block closes before its text object ends. Type with neither
/// mark has neither operator. A file with the mark as `1 Tv`, as VectorCraft wrote it before, still
/// opens as horizontal type with the mark.
#[test]
fn vertical_roman_and_tate_chu_yoko_are_written_and_read_back() {
    use vectorcraft_doc::{TextObject, TextRun};
    let plain = style(12.0, Paint::solid(Color::BLACK));
    let roman = vectorcraft_doc::CharStyle { standard_vertical_roman: true, ..plain.clone() };
    let tcy = vectorcraft_doc::CharStyle { tate_chu_yoko: true, ..plain.clone() };
    let both = vectorcraft_doc::CharStyle { tate_chu_yoko: true, standard_vertical_roman: true, ..plain.clone() };
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let mut marked = TextObject::point(craft_geom::Point::new(20.0, 40.0), "A", plain.clone());
    for (text, st) in [("12", &tcy), ("b", &roman), ("c", &both), ("34", &tcy)] {
        marked.runs.push(TextRun::new(text, st.clone()));
    }
    let next = TextObject::point(craft_geom::Point::new(20.0, 80.0), "D", plain.clone());
    for t in [marked, next] {
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!((text.matches("1 TY\n").count(), text.matches("0 TY\n").count()), (2, 2), "{text}");
    assert_eq!((text.matches("0 TV\n").count(), text.matches("1 TV\n").count()), (1, 2), "{text}");
    assert!(text.find("1 TV\n").unwrap() < text.find("(A) Tx\n").unwrap(), "{text}");
    assert!(!text.contains(" Tv\n"), "{text}");
    // The last block ends before its text object does.
    assert!(text.contains("(34) Tx\n0 TY\nTO\n"), "{text}");
    let read = texts(&crate::import(&out.bytes).unwrap().document);
    let flags = |t: &TextObject| -> Vec<(String, bool, bool)> {
        let mut out: Vec<(String, bool, bool)> = vec![];
        for r in &t.runs {
            let key = (r.style.tate_chu_yoko, r.style.standard_vertical_roman);
            match out.last_mut() {
                Some(last) if (last.1, last.2) == key => last.0.push_str(&r.text),
                _ => out.push((r.text.clone(), key.0, key.1)),
            }
        }
        out
    };
    let s = |x: &str| x.to_string();
    let marks = [(s("A"), false, false), (s("12"), true, false), (s("b"), false, true), (s("c"), true, true), (s("34"), true, false)];
    assert_eq!(flags(&read[0].1), marks);
    assert_eq!(flags(&read[1].1), [(s("D"), false, false)]);
    let before = text.replacen("1 TV\n", "", 1).replace("0 TV\n", "1 Tv\n").replace("1 TV\n", "0 Tv\n").replace("/TV {pop} bd", "/Tv {pop} bd");
    // The procedure set's name in the header is enough to know such a file by.
    let no_creator = before.replace("%%Creator: VectorCraft ", "%%Creator: other ");
    assert_ne!(no_creator, before);
    for file in [&before, &no_creator] {
        let read = texts(&crate::import(file.as_bytes()).unwrap().document);
        assert_eq!((flags(&read[0].1).as_slice(), read[0].1.vertical, read[1].1.vertical), (&marks[..], false, false));
        assert_eq!(flags(&read[1].1), [(s("D"), false, false)], "the text after the marked one");
    }

    // Type with neither mark has neither operator.
    let text = String::from_utf8(write(&typed()).bytes).unwrap();
    assert!(!text.contains(" TV\n") && !text.contains(" TY\n"), "{text}");
}

/// A legacy `.ai` text path holds the path and where the type starts on it, and no Align to Path
/// or end bracket: type on a path with either is written as text, with the warning that they are
/// left out. An end bracket at the end of an open path, or once around a closed one, is kept. A
/// path with a second subpath is written with its first one only, with the same warning.
#[test]
fn type_on_a_path_alignment_and_end_bracket_are_warned_as_left_out() {
    use vectorcraft_doc::{PathAlign, TextKind, TextObject};
    let along = |closed: bool| {
        let pts = [(150.0, 150.0).into(), (250.0, 150.0).into(), (250.0, 190.0).into()];
        PathData::new(vec![craft_geom::SubPath::polyline(&pts, closed)])
    };
    let warned = |edit: &dyn Fn(&mut TextObject)| {
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Along", style(12.0, Paint::solid(Color::BLACK)));
        t.kind = TextKind::OnPath { path: along(false), start: 0.25, end: None };
        t.xf = Affine::IDENTITY;
        edit(&mut t);
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let out = write(&doc);
        assert!(String::from_utf8(out.bytes).unwrap().contains("(Along) Tx\n"), "still written as text");
        out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES)
    };
    assert!(!warned(&|_| {}));
    for align in [PathAlign::Ascender, PathAlign::Descender, PathAlign::Center] {
        assert!(warned(&|t| t.path_align = align), "{align:?}");
    }
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: along(false), start: 0.25, end: Some(0.6) }));
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: along(true), start: 0.25, end: Some(0.9) }));
    assert!(!warned(&|t| t.kind = TextKind::OnPath { path: along(false), start: 0.25, end: Some(1.0) }));
    assert!(!warned(&|t| t.kind = TextKind::OnPath { path: along(true), start: 0.1, end: Some(0.1) }));
    assert!(!warned(&|t| t.kind = TextKind::OnPath { path: along(true), start: 0.7, end: None }));
    // A closed path's span that wraps past the path's start and stops short of a full turn.
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: along(true), start: 0.7, end: Some(0.5) }));
    // An open path's end bracket before its start bracket.
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: along(false), start: 0.5, end: Some(0.3) }));
    // Type that starts before its open path: the text path holds a start on the path only.
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: along(false), start: -0.25, end: None }));
    assert!(!warned(&|t| t.kind = TextKind::OnPath { path: along(false), start: 0.0, end: None }));
    // It is written starting at the path's start: the same text object as a start of 0.
    let written = |start: f64| {
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Along", style(12.0, Paint::solid(Color::BLACK)));
        t.kind = TextKind::OnPath { path: along(false), start, end: None };
        t.xf = Affine::IDENTITY;
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        write(&doc).bytes
    };
    assert_eq!(written(-0.25), written(0.0));
    assert_ne!(written(0.25), written(0.0));
    let two = |first_closed: bool| {
        let mut path = along(first_closed);
        let pts = [(150.0, 100.0).into(), (250.0, 100.0).into()];
        path.subpaths.push(craft_geom::SubPath::polyline(&pts, false));
        path
    };
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: two(true), start: 0.25, end: None }));
    assert!(warned(&|t| t.kind = TextKind::OnPath { path: two(false), start: 0.25, end: None }));
}

/// Optical kerning, Optical Margin Alignment, System Layout, fractional widths off and an area
/// type frame with a second subpath are not held by a legacy `.ai` text object: type with any of
/// them is written as text, with the warning that they are left out. Manual kerning is held
/// (`Tk`), with no warning.
#[test]
fn optical_kerning_margins_widths_and_extra_frames_are_warned_as_left_out() {
    use vectorcraft_doc::{TextKind, TextObject};
    let warned = |edit: &dyn Fn(&mut TextObject)| {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            edit(t);
        }
        let out = write(&doc);
        assert!(String::from_utf8(out.bytes).unwrap().contains(") Tx\n"), "still written as text");
        out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES)
    };
    assert!(!warned(&|_| {}));
    assert!(!warned(&|t| t.runs[0].style.kerning = Some(0.0)));
    assert!(!warned(&|t| t.runs[0].style.kerning = Some(50.0)));
    assert!(!warned(&|t| t.runs[0].style.kerning_before = 50.0));
    assert!(warned(&|t| t.runs[0].style.optical_kerning = true));
    assert!(warned(&|t| t.optical_margin = true));
    assert!(warned(&|t| t.system_layout = true));
    assert!(warned(&|t| t.fractional_widths = false));
    let square = |x: f64| {
        let pts = [(x, 10.0).into(), (x + 80.0, 10.0).into(), (x + 80.0, 90.0).into(), (x, 90.0).into()];
        craft_geom::SubPath::polyline(&pts, true)
    };
    assert!(!warned(&|t| t.kind = TextKind::Area { frame: PathData::new(vec![square(10.0)]) }));
    assert!(warned(&|t| t.kind = TextKind::Area { frame: PathData::new(vec![square(10.0), square(120.0)]) }));
}

/// Manual kerning is written as `0 value Tk` after each character that has it, the space before a
/// paragraph's first character as `Tk` before it, and a soft hyphen as a discretionary hyphen
/// (`T+`, §15.4.6.1 and §15.4.10.1); each reads back on the same characters.
#[test]
fn manual_kerning_and_soft_hyphens_are_written_and_read_back() {
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};
    let plain = style(12.0, Paint::solid(Color::BLACK));
    let kerned = CharStyle { kerning: Some(-80.0), ..plain.clone() };
    let before = CharStyle { kerning_before: 40.0, ..plain.clone() };
    let mut t = TextObject::point(craft_geom::Point::new(20.0, 40.0), "AV", kerned.clone());
    for (text, st) in [("A co\u{ad}op\n", &plain), ("W", &before), ("ord", &plain), ("d\u{ad}", &kerned)] {
        t.runs.push(TextRun::new(text, st.clone()));
    }
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert!(text.contains("(A) Tx\n0 -80 Tk\n(V) Tx\n0 -80 Tk\n"), "{text}");
    assert!(text.contains("(A co) Tx\nT+\n(op\\r) Tx\n"), "{text}");
    assert!(text.contains("0 40 Tk\n(W) Tx\n"), "{text}");
    // A soft hyphen with manual kerning keeps it too.
    assert!(text.contains("(d) Tx\n0 -80 Tk\nT+\n0 -80 Tk\n"), "{text}");
    let read = texts(&crate::import(&out.bytes).unwrap().document);
    let runs: Vec<(String, Option<f64>, f64)> = read[0].1.runs.iter().map(|r| (r.text.clone(), r.style.kerning, r.style.kerning_before)).collect();
    let s = |x: &str| x.to_string();
    assert_eq!(
        runs,
        [
            (s("AV"), Some(-80.0), 0.0),
            (s("A co\u{ad}op\n"), None, 0.0),
            (s("W"), None, 40.0),
            (s("ord"), None, 0.0),
            (s("d\u{ad}"), Some(-80.0), 0.0)
        ]
    );
}

/// Manual kerning of 0 is written as `0 0 Tk` and reads back as manual kerning, not as the
/// automatic kerning of a pair with no `Tk`.
#[test]
fn manual_kerning_of_zero_is_written_and_read_back() {
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};
    let plain = style(12.0, Paint::solid(Color::BLACK));
    let zero = CharStyle { kerning: Some(0.0), ..plain.clone() };
    let mut t = TextObject::point(craft_geom::Point::new(20.0, 40.0), "AV", zero);
    t.runs.push(TextRun::new("To", plain));
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert!(text.contains("(A) Tx\n0 0 Tk\n(V) Tx\n0 0 Tk\n"), "{text}");
    let read = texts(&crate::import(&out.bytes).unwrap().document);
    let runs: Vec<(String, Option<f64>)> = read[0].1.runs.iter().map(|r| (r.text.clone(), r.style.kerning)).collect();
    assert_eq!(runs, [("AV".to_string(), Some(0.0)), ("To".to_string(), None)]);
}

/// Type whose font size measures the cap height is written at the em size it is drawn at, with
/// no warning: 14 pt measuring a 0.7 em cap height reads back as 20 pt type.
#[test]
fn a_font_height_reference_is_written_as_the_size_drawn() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut doc = typed();
    let id = texts(&doc)[0].0.id;
    if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
        let st = &mut t.runs[0].style;
        (st.font_family, st.size) = (HEIGHT_FAMILY.into(), 14.0);
        st.font_height_reference = vectorcraft_doc::FontHeightReference::CapHeight;
    }
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES || w == TYPE), "{:?}", out.warnings);
    let imported = crate::import(&out.bytes).unwrap();
    let size = texts(&imported.document)[0].1.runs[0].style.size;
    assert!((size - 20.0).abs() < 1e-6, "{size}");
}

/// Type on a path with Dynamic Text is written at the sizes it is drawn at, with a warning that
/// the setting itself is not written; without Dynamic Text there is no warning.
#[test]
fn dynamic_text_is_written_at_its_drawn_sizes_with_a_warning() {
    let mut doc = typed();
    assert!(!write(&doc).warnings.iter().any(|w| w == DYNAMIC_TEXT));
    let id = texts(&doc).into_iter().find(|(_, t)| matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. })).unwrap().0.id;
    let mut drawn = 0.0;
    if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].style.size = 4.0;
        t.dynamic_text = true;
        drawn = 4.0 * vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).fit_scale;
    }
    assert!(drawn > 4.0, "{drawn}");
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == DYNAMIC_TEXT), "{:?}", out.warnings);
    let imported = crate::import(&out.bytes).unwrap();
    let (_, back) = texts(&imported.document).into_iter().find(|(_, t)| t.runs.iter().any(|r| r.text.contains("path"))).unwrap();
    assert!(!back.dynamic_text);
    assert!((back.runs[0].style.size - drawn).abs() < 1e-3, "{} vs {drawn}", back.runs[0].style.size);
    // Type written as outlines loses the setting too, and says so.
    if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].text.push('\u{2192}');
    }
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == TYPE) && out.warnings.iter().any(|w| w == DYNAMIC_TEXT), "{:?}", out.warnings);
    let out = write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
    assert!(out.warnings.iter().any(|w| w == DYNAMIC_TEXT), "{:?}", out.warnings);
}

/// Dynamic Text fits type whose size measures the cap height at the size the Character panel
/// shows: 1,000 pt measuring a 0.7 em cap height on a long path grows to the 1,296 pt limit and is
/// written at the em size drawn there, as text and as outlines.
#[test]
fn dynamic_text_with_a_font_height_reference_is_written_at_its_drawn_size() {
    use vectorcraft_doc::{TextKind, TextObject};
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    let db = vectorcraft_text::FontDb::global();
    db.add_font(height_font(true).unwrap());
    let mut t = TextObject::point(craft_geom::Point::ZERO, "HE", style(1000.0, red()));
    let st = &mut t.runs[0].style;
    st.font_family = HEIGHT_FAMILY.into();
    st.font_height_reference = vectorcraft_doc::FontHeightReference::CapHeight;
    let mut line = PathData::new(vec![]);
    line.subpaths.push(craft_geom::SubPath::polyline(&[(0.0, 2000.0).into(), (100_000.0, 2000.0).into()], false));
    t.kind = TextKind::OnPath { path: line, start: 0.0, end: None };
    t.xf = Affine::IDENTITY;
    t.dynamic_text = true;
    let lay = vectorcraft_text::layout(db, &t);
    assert!((lay.fit_scale - 1.296).abs() < 1e-9, "{}", lay.fit_scale);
    let em = 1296.0 / 0.7;
    let mut glyphs = kurbo::BezPath::new();
    for g in &lay.glyphs {
        glyphs.extend(g.outline.iter());
    }
    let want = glyphs.bounding_box();
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let back = crate::import(&write(&doc).bytes).unwrap().document;
    let size = texts(&back)[0].1.runs[0].style.size;
    assert!((size - em).abs() < 1e-3, "{size} vs {em}");
    let back = crate::import(&write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() }).bytes).unwrap().document;
    let b = children(&children(&back.layers[0])[0])[0].visual_bounds().unwrap();
    assert!((b.height() - want.height()).abs() < 0.05 && (b.width() - want.width()).abs() < 0.05, "{b:?}, laid out at {want:?}");
}

/// Characters with Auto leading are written with their paragraph's Auto Leading share of the
/// size: 18 pt type in paragraphs at 150% is written with 27 pt leading.
#[test]
fn auto_leading_is_written_at_the_paragraphs_share() {
    let mut doc = typed();
    let id = texts(&doc)[0].0.id;
    if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
        t.edit_paras(None, |p| p.justification.auto_leading = 150.0);
    }
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    assert!(text.contains("\n27 0 Tl\n"), "{text}");
}

/// A legacy `.ai` paragraph has no list: type with a bulleted or numbered list is written as its
/// text, with the warning that the bullets and numbers are left out.
#[test]
fn bulleted_and_numbered_lists_are_warned_as_left_out() {
    use vectorcraft_doc::text::{Bullet, NumberStyle, ParaList};
    for list in [ParaList::bulleted(Bullet::Square), ParaList::numbered(NumberStyle::UpperRoman)] {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        if let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            t.para.list = Some(list);
            t.normalize_paras();
        }
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES && w.contains("bulleted and numbered lists")), "{list:?}: {:?}", out.warnings);
        assert!(String::from_utf8(out.bytes).unwrap().contains("(H\\351llo \\2005\\r) Tx\n"), "still written as text");
    }
}

/// A closed path whose anchors' kinds differ from what their handles suggest: a corner with
/// handles in line, a smooth point with handles that aren't, a smooth point without handles and a
/// corner.
fn mixed_kinds() -> craft_geom::SubPath {
    use craft_geom::{Anchor, Point, SubPath};
    let at = |p: (f64, f64), h_in: (f64, f64), h_out: (f64, f64), kind| Anchor {
        p: Point::from(p),
        h_in: Point::from(h_in),
        h_out: Point::from(h_out),
        kind,
    };
    SubPath::new(
        vec![
            at((10.0, 10.0), (0.0, 10.0), (20.0, 10.0), AnchorKind::Corner),
            at((40.0, 40.0), (40.0, 30.0), (50.0, 50.0), AnchorKind::Smooth),
            at((70.0, 10.0), (70.0, 10.0), (70.0, 10.0), AnchorKind::Smooth),
            at((90.0, 10.0), (90.0, 10.0), (90.0, 10.0), AnchorKind::Corner),
        ],
        true,
    )
}

/// The case of each segment operator written reads back as the kind of the anchor it ends on,
/// the first anchor's from the segment back to it.
#[test]
fn anchor_kinds_read_back() {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let n = shape(&mut doc, PathData::new(vec![mixed_kinds()]), red(), Paint::None);
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let read = crate::import(&write(&doc).bytes).unwrap().document;
    let path = children(&read.layers[0])[0].path_data().unwrap();
    let want: Vec<_> = mixed_kinds().anchors.iter().map(|a| a.kind).collect();
    assert_eq!(path.subpaths[0].anchors.iter().map(|a| a.kind).collect::<Vec<_>>(), want, "{path:?}");
    let points: Vec<_> = path.subpaths[0].anchors.iter().map(|a| (a.p, a.h_in, a.h_out)).collect();
    let wrote: Vec<_> = mixed_kinds().anchors.iter().map(|a| (a.p, a.h_in, a.h_out)).collect();
    assert_eq!(points, wrote);
}

/// An area's frame and the path type runs along keep their anchors' kinds too.
#[test]
fn text_paths_keep_their_anchor_kinds() {
    use vectorcraft_doc::{TextKind, TextObject};
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let mut area = TextObject::point(craft_geom::Point::ZERO, "Area", style(10.0, Paint::solid(Color::BLACK)));
    area.kind = TextKind::Area { frame: PathData::new(vec![mixed_kinds()]) };
    let mut along = mixed_kinds();
    along.closed = false;
    let mut on_path = TextObject::point(craft_geom::Point::ZERO, "Along", style(10.0, Paint::solid(Color::BLACK)));
    on_path.kind = TextKind::OnPath { path: PathData::new(vec![along.clone()]), start: 0.0, end: None };
    for t in [area, on_path] {
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let imported = crate::import(&write(&doc).bytes).unwrap();
    let found = texts(&imported.document);
    assert_eq!(found.len(), 2, "{:?}", imported.warnings);
    let kinds = |p: &PathData| p.subpaths[0].anchors.iter().map(|a| a.kind).collect::<Vec<_>>();
    let TextKind::Area { frame } = &found[0].1.kind else { panic!("{:?}", found[0].1.kind) };
    // The frame's anchors after its first, which its handles decide.
    assert_eq!(kinds(frame).get(1..4), kinds(&PathData::new(vec![mixed_kinds()])).get(1..4), "{frame:?}");
    let TextKind::OnPath { path, .. } = &found[1].1.kind else { panic!("{:?}", found[1].1.kind) };
    assert_eq!(kinds(path).get(1..), kinds(&PathData::new(vec![along])).get(1..), "{path:?}");
}

#[test]
fn type_reads_back_as_text() {
    use vectorcraft_doc::{Justify, TextKind};
    let imported = crate::import(&write(&typed()).bytes).unwrap();
    let found = texts(&imported.document);
    assert_eq!(found.len(), 3, "{:?}", imported.warnings);
    let squeeze = |s: &str| s.replace(' ', "");
    // Point type: the characters, paragraphs, sizes, colours and place.
    let (_, point) = &found[0];
    assert!(matches!(point.kind, TextKind::Point));
    assert_eq!(point.plain_text(), "Héllo €5\nWorld again");
    assert_eq!(point.runs.len(), 2, "{:?}", point.runs);
    let first = &point.runs[0].style;
    assert_eq!(squeeze(&first.font_family), "SourceSans3", "{first:?}");
    assert!((first.size - 18.0).abs() < 1e-6 && first.leading.is_none(), "{first:?}");
    assert_eq!(first.fill.color(), Some(Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(point.runs[1].style.fill.color(), Some(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    assert!((point.runs[1].style.size - 12.0).abs() < 1e-6);
    assert_eq!(point.para_at(0).justify, Justify::Left);
    assert_eq!(point.para_at(1).justify, Justify::Center);
    let origin = point.xf * craft_geom::Point::ZERO;
    assert!((origin.x - 20.0).abs() < 1e-3 && (origin.y - 40.0).abs() < 1e-3, "{:?}", point.xf);
    // Area type: its frame where it was.
    let (_, area) = &found[1];
    let TextKind::Area { frame } = &area.kind else { panic!("{:?}", area.kind) };
    let b = frame.transformed(area.xf).to_bezpath().bounding_box();
    assert!((b.x0 - 20.0).abs() < 1e-3 && (b.y0 - 80.0).abs() < 1e-3 && (b.x1 - 120.0).abs() < 1e-3 && (b.y1 - 130.0).abs() < 1e-3, "{b:?}");
    assert_eq!(area.plain_text(), "Area type flows in its frame");
    // Type on a path: its path and where along it the type starts.
    let (_, along) = &found[2];
    let TextKind::OnPath { path, start, .. } = &along.kind else { panic!("{:?}", along.kind) };
    assert!((start - 0.25).abs() < 1e-2, "{start}");
    let b = path.transformed(along.xf).to_bezpath().bounding_box();
    assert!((b.x0 - 150.0).abs() < 1e-3 && (b.y1 - 190.0).abs() < 1e-3, "{b:?}");
}

/// Area type that Shrink Text to Fit scales down is written at the sizes, leading and baseline
/// shifts it draws at, so it reads back fitting its frame.
#[test]
fn shrunk_area_type_is_written_at_the_size_it_draws_at() {
    use vectorcraft_doc::{TextKind, TextObject, TextRun};
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let mut area = TextObject::point(craft_geom::Point::ZERO, "Area type that is too long ", style(14.0, Paint::solid(Color::BLACK)));
    let raised = vectorcraft_doc::CharStyle { baseline_shift: 3.0, leading: Some(20.0), ..style(14.0, red()) };
    area.runs.push(TextRun::new("for its frame shrinks", raised));
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 40.0)) };
    area.area.fit = vectorcraft_doc::AreaFit::ShrinkText { min_percent: 10.0 };
    area.xf = Affine::translate((20.0, 80.0));
    let fit = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &area).fit_scale;
    assert!(fit < 0.9, "the text is shrunk to fit: {fit}");
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(area)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let imported = crate::import(&write(&doc).bytes).unwrap();
    let found = texts(&imported.document);
    let (_, back) = found.first().expect("the area type reads back");
    let sizes: Vec<(f64, f64, Option<f64>)> = back.runs.iter().map(|r| (r.style.size, r.style.baseline_shift, r.style.leading)).collect();
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!((sizes[0].0 - 14.0 * fit).abs() < 1e-3 && (sizes[1].0 - 14.0 * fit).abs() < 1e-3, "{sizes:?} at {fit}");
    assert!((sizes[1].1 - 3.0 * fit).abs() < 1e-3, "{sizes:?} at {fit}");
    assert!(sizes[1].2.is_some_and(|l| (l - 20.0 * fit).abs() < 1e-3), "{sizes:?} at {fit}");
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), back).overflow, "it fits its frame as written");
}

#[test]
fn type_8_bit_text_cant_hold_and_type_asked_for_as_outlines_are_outlines() {
    use vectorcraft_doc::TextObject;
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let t = TextObject::point(craft_geom::Point::new(10.0, 50.0), "Ωmega 日本", style(12.0, red()));
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
    assert!(!String::from_utf8_lossy(&out.bytes).contains(" To\n"));
    // Type that could be text, asked for as outlines.
    let out = write_with(&typed(), LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
    let text = String::from_utf8(out.bytes).unwrap();
    assert!(!text.contains(" To\n") && !text.contains("%%DocumentFonts"), "{text}");
    assert!(!out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
}

/// The format has no opacity for characters or outlines, and a warning names what is lost.
#[test]
fn character_opacity_warns_for_live_and_outlined_legacy_type() {
    for stroke in [false, true] {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("text") };
        let style = &mut t.runs[0].style;
        if stroke {
            style.stroke = red();
            style.stroke_width = 2.0;
            style.stroke_opacity = 0.5;
        } else {
            style.fill_opacity = 0.5;
        }
        let live = write(&doc);
        assert!(live.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{:?}", live.warnings);
        let outline = write_with(&doc, LegacyAiOptions { outline_text: true, ..Default::default() });
        assert!(outline.warnings.iter().any(|w| w == TRANSPARENCY), "{:?}", outline.warnings);
    }
}

/// A zero-opacity character fill or stroke must not be painted by the legacy text object's
/// rendering mode, even when it has a color.
#[test]
fn zero_opacity_characters_are_not_painted_by_legacy_type() {
    for (fill_opacity, stroke_opacity, mode) in [(0.0, 1.0, 1), (1.0, 0.0, 0), (0.0, 0.0, 3)] {
        let mut doc = typed();
        let id = texts(&doc)[0].0.id;
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("text") };
        let st = &mut t.runs[0].style;
        st.fill_opacity = fill_opacity;
        st.stroke = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        st.stroke_width = 2.0;
        st.stroke_opacity = stroke_opacity;
        let live = write(&doc);
        let text = String::from_utf8_lossy(&live.bytes);
        let run = text.split_once("0 To\n").unwrap().1;
        let first_mode = run.lines().find(|line| line.ends_with(" Tr"));
        assert_eq!(first_mode, Some(format!("{mode} Tr").as_str()));
    }
}

/// A document with point type `t` in font family `family`.
fn typed_in(family: &str, text: &str, change: impl FnOnce(&mut vectorcraft_doc::TextObject)) -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let st = vectorcraft_doc::CharStyle { font_family: family.into(), ..style(12.0, red()) };
    let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 50.0), text, st);
    change(&mut t);
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    doc
}

/// A forced line break (U+2028) doesn't turn type into outlines: it is the byte 0x03 in its
/// paragraph, in Latin and Japanese type, and reads back as the break.
#[test]
fn a_forced_line_break_is_written_as_text_and_reads_back() {
    for (family, text, needle) in [("MissingSans", "One\u{2028}Two", "(One\\003Two) Tx\n"), ("Missingmincho", "日本\u{2028}key", "(\\003) Tx\n")] {
        let out = write(&typed_in(family, text, |_| ()));
        assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
        let file = String::from_utf8(out.bytes.clone()).unwrap();
        assert!(file.contains(needle), "missing {needle:?} in\n{file}");
        let back = texts(&crate::import(&out.bytes).unwrap().document);
        assert_eq!(back.iter().map(|(_, t)| t.plain_text()).collect::<Vec<_>>(), [text], "{family}");
    }
}

/// The space before a line's first character is written before it after a forced line break too,
/// whether the break is inside a run or ends it, and reads back there. Manual kerning on the
/// characters around the break doesn't turn into that space.
#[test]
fn the_space_before_a_line_after_a_forced_break_is_written_and_read_back() {
    use vectorcraft_doc::TextRun;
    let read = |doc: &Document| {
        let out = write(doc);
        assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
        let file = String::from_utf8(out.bytes.clone()).unwrap();
        let back = texts(&crate::import(&out.bytes).unwrap().document);
        let runs: Vec<(String, f64)> = back[0].1.runs.iter().map(|r| (r.text.clone(), r.style.kerning_before)).collect();
        (file, runs)
    };
    let s = |x: &str| x.to_string();

    // The break inside one run.
    let (file, runs) = read(&typed_in("MissingSans", "One\u{2028}Two", |t| t.runs[0].style.kerning_before = 40.0));
    assert!(file.contains("0 40 Tk\n(One\\003) Tx\n0 40 Tk\n(Two) Tx\n"), "{file}");
    assert_eq!(runs, [(s("O"), 40.0), (s("ne\u{2028}"), 0.0), (s("T"), 40.0), (s("wo"), 0.0)]);

    // The break at the end of a run.
    let (file, runs) = read(&typed_in("MissingSans", "A\u{2028}", |t| {
        let mut st = t.runs[0].style.clone();
        st.kerning_before = 250.0;
        t.runs.push(TextRun::new("B", st));
    }));
    assert!(file.contains("0 250 Tk\n(B) Tx\n"), "{file}");
    assert_eq!(runs, [(s("A\u{2028}"), 0.0), (s("B"), 250.0)]);

    // Manual kerning, and no space before either line.
    let (_, runs) = read(&typed_in("MissingSans", "A\u{2028}B", |t| t.runs[0].style.kerning = Some(-80.0)));
    assert!(runs.iter().all(|(_, before)| *before == 0.0), "{runs:?}");
    assert_eq!(runs.iter().map(|(text, _)| text.as_str()).collect::<String>(), "A\u{2028}B");
}

/// The art of `doc` with its type written as outlines: the file from its setup on.
fn outlined_art(doc: &Document) -> String {
    let o = LegacyAiOptions { outline_text: true, created: Some(0), ..LegacyAiOptions::default() };
    let text = String::from_utf8(export_legacy_ai(doc, &o).unwrap().bytes).unwrap();
    text.split_once("%%BeginSetup\n").unwrap().1.to_string()
}

/// Type of two runs under a quarter turn that doubles its size, written as outlines, is written as
/// a group of its glyphs' paths with the type's paints placed by the same transform: a pattern, a
/// gradient fitted across both runs, a gradient placed in the type's space, and a dashed stroke.
#[test]
fn outlined_type_takes_its_paints_through_its_transform() {
    let xf = Affine::new([0.0, 2.0, -2.0, 0.0, 120.0, 20.0]);
    let own = Affine::translate((3.0, 1.0));
    let striped = |xf: Affine| Paint::Pattern { pattern: "Stripes".into(), xf };
    let placed = vectorcraft_color::GradientGeom { start: (0.0, -10.0).into(), end: (20.0, -10.0).into(), aspect: 1.0, focal: None };
    for fill in [striped(own), white_to_navy(GradientKind::Linear, None), white_to_navy(GradientKind::Linear, Some(placed))] {
        let mut st = style(20.0, fill.clone());
        st.stroke = red();
        st.stroke_width = 1.0;
        st.stroke_dash = Some(vectorcraft_doc::Dash { pattern: vec![3.0, 2.0], offset: 1.0, align_corners: false });
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "HH", st.clone());
        t.runs.push(vectorcraft_doc::TextRun::new("E", vectorcraft_doc::CharStyle { overprint_fill: true, ..st.clone() }));
        t.xf = xf;
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);

        let mut doc = Document::new(200.0, 200.0);
        let bar = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 8.0)), red(), Paint::None);
        let mut stripes = vectorcraft_doc::PatternDef::new("Stripes", vec![Arc::new(bar)]);
        stripes.tile = Rect::new(0.0, 0.0, 8.0, 8.0);
        doc.patterns.push(stripes);
        let mut paths = doc.clone();

        let paint = match &fill {
            Paint::Gradient(g) => {
                let geom = g.resolve(layout.bounds);
                let geom = vectorcraft_color::GradientGeom { start: xf * geom.start, end: xf * geom.end, ..geom };
                Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..(**g).clone() }))
            }
            _ => striped(xf * own),
        };
        let mut stroke = vectorcraft_doc::StrokeLayer::new(red(), 2.0);
        stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![6.0, 4.0], offset: 2.0, align_corners: false });
        let glyphs = (0..2).map(|run| {
            let mut bp = kurbo::BezPath::new();
            for g in layout.glyphs.iter().filter(|g| g.run == run) {
                bp.extend(g.outline.iter());
            }
            assert!(!bp.elements().is_empty(), "run {run} has ink");
            let mut n = Node::path(vectorcraft_doc::NodeId(0), PathData::from_bezpath(&bp).transformed(xf), Appearance::default());
            let fill = vectorcraft_doc::FillLayer { overprint: run == 1, ..vectorcraft_doc::FillLayer::new(paint.clone()) };
            n.appearance =
                Appearance { items: vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke.clone())], ..Default::default() }.into();
            Arc::new(n)
        });
        let group = Node::group(paths.alloc_id(), glyphs.collect());
        let layer = paths.layers[0].id;
        paths.insert(Some(layer), usize::MAX, group).unwrap();

        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        assert_eq!(outlined_art(&doc), outlined_art(&paths), "{fill:?}");
    }
}

/// A character stroke under a transform that widens the type three times is as thick as the canvas
/// draws it in each direction: a filled path over the run's fill, or alone for a run without a fill.
#[test]
fn a_stretched_character_stroke_is_written_as_its_outline() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let xf = Affine::translate((20.0, 60.0)) * Affine::scale_non_uniform(3.0, 1.0);
    for fill in [red(), Paint::None] {
        let mut st = style(20.0, fill.clone());
        st.stroke = Paint::solid(blue);
        st.stroke_width = 2.0;
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "HH", st);
        t.xf = xf;
        let mut glyphs = kurbo::BezPath::new();
        for g in &vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).glyphs {
            glyphs.extend(g.outline.iter());
        }
        // Half the weight past the glyphs on every side in the type's space, then stretched.
        let half = t.runs[0].style.stroke_width / 2.0;
        let want = xf.transform_rect_bbox(PathData::from_bezpath(&glyphs).to_bezpath().bounding_box().inflate(half, half));

        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() }).unwrap();
        assert!(out.warnings.iter().any(|w| w == STROKES), "{:?}", out.warnings);

        let back = crate::import(&out.bytes).unwrap().document;
        let runs = children(&children(&back.layers[0])[0]);
        let colors: Vec<_> = runs.iter().map(|n| n.appearance.fill_paint().color()).collect();
        let expected: Vec<_> = fill.color().into_iter().chain([blue]).map(Some).collect();
        assert_eq!(colors, expected);
        assert!(runs.iter().all(|n| n.appearance.stroke_paint().is_none()), "no plain line");
        let drawn = runs.last().unwrap().visual_bounds().unwrap();
        for (got, want) in [(drawn.x0, want.x0), (drawn.y0, want.y0), (drawn.x1, want.x1), (drawn.y1, want.y1)] {
            assert!((got - want).abs() < 0.05, "{drawn:?} {want}");
        }
    }
}

/// A character stroke whose outline fails under a transform that widens the type four times stays a
/// stroke, its weight scaled by the transform's mean, with a warning. Its alignment would need an
/// outline, so the file has it as a line centered on the path over the fill. A stroke that is
/// outlined does not give that warning.
#[test]
fn a_character_stroke_too_complex_to_outline_stays_a_stroke() {
    let doc = Document::new(100.0, 100.0);
    let mut st = style(20.0, red());
    st.stroke = Paint::solid(Color::BLACK);
    st.stroke_width = 4.0;
    st.stroke_align = vectorcraft_doc::StrokeAlign::Inside;
    st.stroke_dash = Some(vectorcraft_doc::Dash { pattern: vec![20.0, 1_000_000.0], ..Default::default() });
    let triangle: [craft_geom::Point; 3] = [(0.0, 0.0).into(), (100.0, 0.0).into(), (0.0, 100.0).into()];
    // The triangle repeated on itself has too many overlapping edges to keep its stroke inside.
    for (times, outlined) in [(1, true), (1024, false)] {
        let path = PathData::single(craft_geom::SubPath::polyline(&triangle.repeat(times), true));
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        let xf = Affine::scale_non_uniform(4.0, 1.0);
        let paths = w.run_paths(path.clone(), &st, bounds, xf);
        assert_eq!(paths.len(), if outlined { 2 } else { 1 });
        let stroke = paths[0].appearance.stroke().map(|s| (s.width, s.align));
        assert_eq!(stroke, (!outlined).then_some((2.0 * st.stroke_width, vectorcraft_doc::StrokeAlign::Center)));

        w.run_art(path, &st, bounds, xf);
        assert_eq!(w.warnings, [if outlined { STROKES } else { TYPE_STROKES }]);
        let painted = |op: &str| w.body.lines().filter(|l| *l == op).count();
        assert_eq!(painted("b"), usize::from(!outlined), "one path, filled and stroked:\n{}", w.body);
        assert_eq!(painted("f") > 0, outlined, "filled paths");
    }
}

/// A character stroke whose dashes are too thin to outline in the type's space stays a stroke, with
/// its dashes scaled by the transform's mean, instead of being left out. A gradient on it, which a
/// line can't have, is written as the average of its colors, with the warning about transparency
/// for a stop that isn't opaque, and a dash pattern longer than the format holds as a solid line.
#[test]
fn a_character_stroke_too_thin_to_outline_stays_a_stroke() {
    let doc = Document::new(100.0, 100.0);
    let faded = GradientStop { opacity: 0.5, ..GradientStop::new(1.0, Color::BLACK) };
    let fade = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), faded]);
    let fade = Paint::Gradient(Box::new(GradientPaint::new(fade)));
    let even = vec![1.0, 1.0];
    let long = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    for (paint, pattern, line, dashes, warnings) in [
        (red(), even.clone(), red(), Some(vec![2.0, 2.0]), vec![TYPE_STROKES]),
        (fade, even, Paint::solid(Color::BLACK), Some(vec![2.0, 2.0]), vec![TYPE_STROKES, TRANSPARENCY]),
        (red(), long, red(), None, vec![TYPE_STROKES]),
    ] {
        let mut st = style(20.0, Paint::None);
        st.stroke = paint;
        st.stroke_width = 0.001;
        st.stroke_dash = Some(vectorcraft_doc::Dash { pattern, ..Default::default() });
        let bounds = Rect::new(0.0, 0.0, 1000.0, 100.0);
        let xf = Affine::scale_non_uniform(4.0, 1.0);
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        let paths = w.run_paths(shapes::rectangle(bounds), &st, bounds, xf);
        let [path] = paths.as_slice() else { panic!("{} paths", paths.len()) };
        let stroke = path.appearance.stroke().unwrap();
        assert_eq!(stroke.paint, line);
        assert_eq!(stroke.width, 2.0 * st.stroke_width);
        assert_eq!(stroke.dash.as_ref().map(|d| d.pattern.clone()), dashes);

        w.run_art(shapes::rectangle(bounds), &st, bounds, xf);
        assert_eq!(w.warnings, warnings);
        assert_eq!(w.body.lines().filter(|l| *l == "s").count(), 1, "one stroked path:\n{}", w.body);
    }
}

/// A character stroke whose dashes all miss the glyph is left out without a warning, as on the
/// canvas: the 40 points around the square lie in the 42-point gap. The square stretched to a
/// quarter of its height would be long enough for a dash of the evenly scaled pattern.
#[test]
fn a_character_stroke_whose_dashes_miss_the_glyph_is_left_out() {
    let doc = Document::new(100.0, 100.0);
    let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
    let mut st = style(20.0, red());
    st.stroke = Paint::solid(Color::BLACK);
    st.stroke_width = 1.0;
    // With no offset the first dash is on the square, and the stroke is outlined.
    for (offset, drawn) in [(2.0, false), (0.0, true)] {
        st.stroke_dash = Some(vectorcraft_doc::Dash { pattern: vec![1.0, 42.0], offset, align_corners: false });
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        w.run_art(shapes::rectangle(bounds), &st, bounds, Affine::scale_non_uniform(1.0, 0.25));
        assert_eq!(w.warnings, if drawn { vec![STROKES] } else { vec![] }, "offset {offset}");
        assert_eq!(w.body.lines().filter(|l| *l == "f").count(), if drawn { 2 } else { 1 }, "the filled paths:\n{}", w.body);
    }
}

/// Horizontal Japanese type is written as text in its font's Japanese form (`name-83pv-RKSJ-H`,
/// specification §15.4.12), with é, which that encoding lacks, in the font's Windows-1252 form;
/// it reads back as one run with its characters and paragraphs. 鍵 reads back with the
/// variation selector that names the form of the glyph its code stands for, and is written the same
/// with it.
#[test]
fn japanese_type_is_written_as_text_and_reads_back() {
    let plain = typed_in("Missingmincho", "日本 key 鍵\nCafé", |_| ());
    let out = write(&plain);
    assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    for needle in [
        "%%DocumentFonts: Missingmincho-83pv-RKSJ-H\n%%+ Missingmincho\n",
        "%%IncludeFont: Missingmincho-83pv-RKSJ-H\n",
        "%AI3_BeginEncoding: _Missingmincho-83pv-RKSJ-H Missingmincho-83pv-RKSJ-H\n\
         [/_Missingmincho-83pv-RKSJ-H/Missingmincho-83pv-RKSJ-H 0 1 0 TZ\n%AI3_EndEncoding AdobeType\n",
        "(\\223\\372\\226{ key \\214\\256\\r) Tx\n",
        "(Caf) Tx\n/_Missingmincho 12 9 3 Tf\n(\\351) Tx\n",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    let imported = crate::import(&out.bytes).unwrap().document;
    let back = texts(&imported);
    assert_eq!(back.len(), 1);
    assert_eq!((back[0].1.plain_text().as_str(), back[0].1.paragraph_count()), ("日本 key 鍵\u{e0100}\nCafé", 2));
    let again = String::from_utf8(write(&imported).bytes).unwrap();
    assert!(again.contains("(\\223\\372\\226{ key \\214\\256\\r) Tx\n"), "{again}");
    assert_eq!(back[0].1.runs.len(), 1, "one font: {:?}", back[0].1.runs);
    assert_eq!(back[0].1.runs[0].style.font_family, "Missingmincho");
}

/// Manual kerning stays with each character of Japanese type, across the switch to the font's
/// Windows-1252 form, and a kanji and its variation selector stay in one run.
#[test]
fn japanese_type_keeps_its_manual_kerning() {
    let kerned = typed_in("Missingmincho", "鍵é本鍵", |t| (t.runs[0].style.kerning, t.runs[0].style.kerning_before) = (Some(40.0), 20.0));
    let imported = crate::import(&write(&kerned).bytes).unwrap().document;
    let runs: Vec<_> = texts(&imported)[0].1.runs.iter().map(|r| (r.text.clone(), r.style.kerning, r.style.kerning_before)).collect();
    assert_eq!(runs, [("鍵\u{e0100}".to_string(), Some(40.0), 20.0), ("é本鍵\u{e0100}".to_string(), Some(40.0), 0.0)]);
    assert!(!write(&imported).warnings.iter().any(|w| w == TYPE), "written as text again");
}

/// A run split by kerning shares the missing font's Japanese encoding.
#[test]
fn japanese_type_with_greek_keeps_its_manual_kerning() {
    let doc = typed_in("Missingmincho", "日Ω", |t| t.runs[0].style.kerning_before = 20.0);
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
    let imported = crate::import(&out.bytes).unwrap().document;
    let runs: Vec<_> = texts(&imported)[0].1.runs.iter().map(|r| (r.text.clone(), r.style.kerning_before)).collect();
    assert_eq!(runs, [("日".to_string(), 20.0), ("Ω".to_string(), 0.0)]);
    let again = write(&imported);
    assert!(!again.warnings.iter().any(|w| w == TYPE), "{:?}", again.warnings);
    assert_eq!(texts(&crate::import(&again.bytes).unwrap().document)[0].1.plain_text(), "日Ω");
}

/// Half-width kana, a tab, a yen sign and the characters ASCII codes stand for in the Japanese
/// encoding read back from area type, whose `|` is in the font's Windows-1252 form.
#[test]
fn japanese_area_type_keeps_its_one_byte_characters() {
    let doc = typed_in("Missingmincho", "ｱｲｳ\t¥100 ~|\\ …日本", |t| {
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 40.0)) };
    });
    let out = write(&doc);
    let text = String::from_utf8_lossy(&out.bytes);
    assert!(
        text.contains(concat!(
            "(\\261\\262\\263\\t\\\\100 ~) Tx\n",
            "/_Missingmincho 12 9 3 Tf\n",
            "(|) Tx\n",
            "/_Missingmincho-83pv-RKSJ-H 12 9 3 Tf\n",
            "(\\200 \\201c\\223\\372\\226{) Tx\n",
        )),
        "{text}"
    );
    let back = texts(&crate::import(&out.bytes).unwrap().document);
    assert!(matches!(back[0].1.kind, TextKind::Area { .. }));
    assert_eq!(back[0].1.plain_text(), "ｱｲｳ\t¥100 ~|\\ …日本");
}

/// Latin type in a font that isn't installed names that font, not the one it is drawn in.
#[test]
fn type_in_a_missing_font_names_that_font() {
    let text = String::from_utf8(write(&typed_in("Missing Sans", "Latin", |_| ())).bytes).unwrap();
    for needle in ["%%DocumentFonts: MissingSans\n", "\n/_MissingSans 12 9 3 Tf\n", "(Latin) Tx\n"] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
}

/// The PostScript name a file gives a font that isn't installed stays the same through a save, a
/// reopen and another save, also when the family and style read from it don't give it back
/// (`MissingkeptPS`, `Missingkept-Regular`).
#[test]
fn a_missing_font_keeps_its_postscript_name_through_a_reopen() {
    let latin = |doc: &Document| String::from_utf8(write(doc).bytes).unwrap();
    for (family, ps, kept) in [
        ("MissingkeptPS", "MissingkeptPS", true),
        ("Missingkept", "Missingkept", false),
        ("Missingkept", "Missingkept-Regular", true),
        ("Missingkept", "Missingkept-BoldMT", true),
    ] {
        for text in ["日本", "Latin"] {
            let doc = typed_in(family, text, |t| t.runs[0].style.font_postscript = (family != ps).then(|| ps.into()));
            let names = if text == "日本" { format!("%%DocumentFonts: {ps}-83pv-RKSJ-H\n") } else { format!("%%DocumentFonts: {ps}\n") };
            let first = latin(&doc);
            assert!(first.contains(&names), "missing {names:?} in\n{first}");
            let back = crate::import(first.as_bytes()).unwrap().document;
            let style = &texts(&back)[0].1.runs[0].style;
            assert_eq!((style.font_family.as_str(), style.font_postscript.as_deref()), ("Missingkept", kept.then_some(ps)), "{ps}");
            let again = latin(&back);
            assert!(again.contains(&names), "missing {names:?} in\n{again}");
        }
    }
}

/// Type that keeps the name of a font that isn't installed, in the family and style of another
/// font that is, names its own font, and its Japanese characters stay text when that other font
/// lacks them. A kept name that the file can't name a font by, or that Variable Font settings
/// replace, gives the installed font's name.
#[test]
fn a_kept_postscript_name_is_written_instead_of_the_installed_fonts() {
    use vectorcraft_text::test_fonts::named_copy;
    let family = "Keptlegacy Sans";
    assert_eq!(vectorcraft_text::FontDb::global().add_font(named_copy(false, (family, "Regular", "1.0", "KeptlegacySansRegular")).unwrap()), 1);
    let named = |kept: &str, text: &str, axes: bool| {
        let doc = typed_in(family, text, |t| {
            t.runs[0].style.font_postscript = Some(kept.into());
            if axes {
                t.runs[0].style.font_axes.insert("wght".into(), 700.0);
            }
        });
        let text = String::from_utf8(write(&doc).bytes).unwrap();
        text.lines().find_map(|l| l.strip_prefix("%%DocumentFonts: ")).map(str::to_string)
    };
    assert_eq!(named("KeptlegacySans-Regular", "Latin", false).as_deref(), Some("KeptlegacySans-Regular"));
    assert_eq!(named("KeptlegacySans-Regular", "日本", false).as_deref(), Some("KeptlegacySans-Regular-83pv-RKSJ-H"));
    // 127 characters are the longest PostScript name: 114 with the `_` and `-83pv-RKSJ-H` written round it.
    assert_eq!(named(&"K".repeat(114), "Latin", false), Some("K".repeat(114)));
    let long = "K".repeat(115);
    for (kept, axes) in [("Keptlegacy (Sans)", false), (&*long, false), ("KeptlegacySans-83pv-RKSJ-H", false), ("KeptlegacySans-Regular", true)] {
        assert_eq!(named(kept, "Latin", axes).as_deref(), Some("KeptlegacySansRegular"), "{kept}");
    }
}

/// An installed Japanese font is written by its own name for the characters it has.
#[test]
fn japanese_type_in_an_installed_font_reads_back_in_it() {
    use vectorcraft_text::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(repeat_mark_font().unwrap());
    let out = write(&typed_in(REPEAT_MARK_FAMILY, "時々", |_| ()));
    assert!(!out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert!(text.contains("%%DocumentFonts: RepeattestSans-Regular-83pv-RKSJ-H\n"), "{text}");
    assert!(text.contains(" 0 1 0 TZ\n%AI3_EndEncoding TrueType\n"), "{text}");
    let back = texts(&crate::import(&out.bytes).unwrap().document);
    assert_eq!(back[0].1.plain_text(), "時々");
    assert_eq!(back[0].1.runs[0].style.font_family, REPEAT_MARK_FAMILY);
    // 日 has no glyph in the font.
    let out = write(&typed_in(REPEAT_MARK_FAMILY, "時日", |_| ()));
    assert!(out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
    assert!(!String::from_utf8_lossy(&out.bytes).contains(" To\n"));
}

/// Type stays outlines, with the warning, when the Japanese encoding lacks a character (髙) or the
/// form a variation selector asks for (日 and U+E0100), when the encoding has the characters but
/// the font isn't Japanese (Greek in a font that has it, or in one that isn't installed; 々 in a
/// font without kana), and when the type is vertical.
#[test]
fn type_the_japanese_encoding_cant_hold_is_outlines() {
    use vectorcraft_text::test_fonts::{RARE_REPEAT_MARK_FAMILY, rare_repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(rare_repeat_mark_font().unwrap());
    let latin = vectorcraft_doc::CharStyle::default().font_family;
    for (family, text, vertical) in [
        ("Missingmincho", "髙橋", false),
        ("Missingmincho", "日\u{e0100}本", false),
        (&latin, "Ωmega", false),
        ("Missingmincho", "Ωmega", false),
        (RARE_REPEAT_MARK_FAMILY, "々", false),
        ("Missingmincho", "日本", true),
    ] {
        let doc = typed_in(family, text, |t| t.vertical = vertical);
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(out.warnings.iter().any(|w| w == TYPE), "{text} in {family}: {:?}", out.warnings);
        assert!(!String::from_utf8_lossy(&out.bytes).contains(" To\n"), "{text} in {family}");
    }
}

/// Mojikumi and Proportional Metrics give the warning that they are left out when the type is
/// Japanese, and not when it is Latin, where they show nothing. Tsume and an East Asian glyph form
/// change Latin type too, and give it in either.
#[test]
fn japanese_type_settings_are_warned_as_left_out() {
    use vectorcraft_doc::{Burasagari, CharAlign, GlyphChoice, Kinsoku, KinsokuShoriType, LeadingModel, ParaStyle};
    let warned = |doc: &Document| write(doc).warnings.iter().any(|w| w == TYPE_ATTRIBUTES);
    let mojikumi = vectorcraft_doc::ParaStyle { mojikumi: vectorcraft_doc::Mojikumi::YakumonoHankaku, ..vectorcraft_doc::ParaStyle::default() };
    assert!(warned(&typed_in("Missingmincho", "日本", |t| t.runs[0].style.proportional_metrics = true)));
    assert!(warned(&typed_in("Missingmincho", "日本", |t| t.set_paragraph_styles(vec![mojikumi.clone()]))));
    assert!(!warned(&typed_in("Missingmincho", "Latin", |t| t.set_paragraph_styles(vec![mojikumi.clone()]))));
    assert!(warned(&typed_in("Missingmincho", "Latin", |t| t.runs[0].style.tsume = 50.0)));
    assert!(warned(&typed_in("Missingmincho", "日本", |t| t.runs[0].style.glyph_form = vectorcraft_doc::GlyphForm::Traditional)));
    assert!(warned(&typed_in("Missingmincho", "日本", |t| t.runs[0].style.char_align = CharAlign::EmBoxCenter)));
    assert!(warned(&typed_in("Missingmincho", "日本", |t| {
        t.runs[0].style.glyph_alternate = Some(GlyphChoice { ch: '日', gid: 42, font: "Missingmincho".into(), version: "1".into() });
    })));
    for para in [
        ParaStyle { leading_model: LeadingModel::EmBoxTop, ..ParaStyle::default() },
        ParaStyle { mojikumi_before_roman: Some(25), ..ParaStyle::default() },
        ParaStyle { kinsoku: Kinsoku::None, ..ParaStyle::default() },
        ParaStyle { kinsoku_type: KinsokuShoriType::PushInFirst, ..ParaStyle::default() },
        ParaStyle { bunri_kinshi: true, ..ParaStyle::default() },
        ParaStyle { burasagari: Burasagari::Standard, ..ParaStyle::default() },
    ] {
        assert!(warned(&typed_in("Missingmincho", "日本", |t| t.set_paragraph_styles(vec![para]))));
    }
    // `Tg` holds these.
    for para in
        [ParaStyle { burasagari: Burasagari::Forced, ..ParaStyle::default() }, ParaStyle { kurikaeshi_moji_shori: true, ..ParaStyle::default() }]
    {
        assert!(!warned(&typed_in("Missingmincho", "日本", |t| t.set_paragraph_styles(vec![para]))));
    }
}

/// A frame of threaded type is a text object of its own in the file, which shows what the frame shows: the
/// paragraph that goes on from the frame before has no first-line indent, and a repeat mark that starts the frame
/// and is drawn as the character before it is written as that character.
#[test]
fn a_frame_of_a_thread_is_written_with_what_it_shows() {
    use vectorcraft_doc::{TextKind, TextObject};
    use vectorcraft_text::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(repeat_mark_font().unwrap());
    let opened = |family: &str, text: &str, change: &dyn Fn(&mut TextObject)| {
        let out = write(&typed_in(family, text, change));
        assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{text}: {:?}", out.warnings);
        texts(&crate::import(&out.bytes).unwrap().document).remove(0).1
    };
    let indents = |continues: bool| {
        let t = opened("MissingSans", "The quick brown fox jumps over the lazy dog.\nSecond", &|t| {
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 90.0)) };
            t.xf = Affine::IDENTITY;
            t.set_paragraph_styles(vec![ParaStyle { first_line_indent: 30.0, left_indent: 6.0, ..ParaStyle::default() }; 2]);
            t.first_para_continues = continues;
        });
        t.paragraph_styles().iter().map(|p| (p.first_line_indent, p.left_indent)).collect::<Vec<_>>()
    };
    assert_eq!(indents(true), [(0.0, 6.0), (30.0, 6.0)]);
    assert_eq!(indents(false), [(30.0, 6.0); 2], "a story of its own");
    let marked = |text: &str, continues: bool, on: bool| {
        let t = opened(REPEAT_MARK_FAMILY, text, &|t| {
            t.first_para_lead = Some('時');
            t.first_para_continues = continues;
            t.para.kurikaeshi_moji_shori = on;
        });
        t.plain_text()
    };
    assert_eq!(marked("々あ", true, true), "時あ");
    assert_eq!(marked("々あ", true, false), "々あ", "the mark is drawn as it is");
    assert_eq!(marked("々あ", false, true), "々あ", "a paragraph of its own");
    assert_eq!(marked("時々", true, true), "時々", "the character before the mark is in the frame");
}

/// The outlines of a frame of threaded type are those of the frame, not of the type that a text object holds in
/// its place: a rule that keeps 時 from the end of a line doesn't hold for a repeat mark that is drawn as 時.
#[test]
fn an_outlined_frame_of_a_thread_keeps_its_lines() {
    use vectorcraft_text::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    vectorcraft_text::FontDb::global().add_font(repeat_mark_font().unwrap());
    let set = vectorcraft_doc::KinsokuSet { name: "Custom".into(), cannot_start: vec!['あ'], cannot_end: vec!['時'], ..Default::default() };
    let set = Arc::new(set);
    let outlined = |text: &str, continues: bool| {
        let doc = typed_in(REPEAT_MARK_FAMILY, text, |t| {
            // Four of the characters fit in a line, and five do not.
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 90.0)) };
            t.xf = Affine::IDENTITY;
            t.para.kinsoku_set = Some(set.clone());
            t.para.kurikaeshi_moji_shori = true;
            t.first_para_continues = continues;
            t.first_para_lead = continues.then_some('時');
        });
        let o = LegacyAiOptions { outline_text: true, created: Some(0), ..LegacyAiOptions::default() };
        String::from_utf8(write_with(&doc, o).bytes).unwrap()
    };
    assert_eq!(outlined("々すあああ", true), outlined("時\u{2028}すあああ", false));
}

/// A paragraph's Burasagari and Kurikaeshi Moji Shori.
type Bound = (vectorcraft_doc::Burasagari, bool);

/// The lines of a file's `Tg` operators, in order.
fn bind_repeat_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes).lines().filter(|l| l.ends_with(" Tg")).map(str::to_string).collect()
}

/// The settings of each paragraph of each text object of a file.
fn read_bind_repeat(bytes: &[u8]) -> Vec<Vec<Bound>> {
    let read = texts(&crate::import(bytes).unwrap().document);
    read.iter().map(|(_, t)| t.paragraph_styles().iter().map(|p| (p.burasagari, p.kurikaeshi_moji_shori)).collect()).collect()
}

/// [`para_type`] of paragraphs with these settings.
fn bound_type(objects: &[(&str, &[Bound])]) -> Document {
    let style = |&(burasagari, repeat): &Bound| ParaStyle { burasagari, kurikaeshi_moji_shori: repeat, ..ParaStyle::default() };
    let objects: Vec<_> = objects.iter().map(|(text, paras)| (*text, paras.iter().map(style).collect())).collect();
    para_type(&objects)
}

/// A document of type in a font that isn't installed: point type, area type and type on a path in
/// turn, one object for each text, with the attributes of its paragraphs.
fn para_type(objects: &[(&str, Vec<ParaStyle>)]) -> Document {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};
    let mut doc = Document::new(300.0, 300.0);
    let layer = doc.layers[0].id;
    for (i, (text, paras)) in objects.iter().enumerate() {
        let st = CharStyle { font_family: "Missingmincho".into(), ..style(12.0, red()) };
        let y = 20.0 + 40.0 * i as f64;
        let mut t = TextObject::point(craft_geom::Point::new(20.0, y), text, st);
        match i % 3 {
            1 => {
                t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 40.0)) };
                t.xf = Affine::translate((20.0, y));
            }
            2 => {
                let mut line = PathData::new(vec![]);
                line.subpaths.push(craft_geom::SubPath::polyline(&[(20.0, y).into(), (250.0, y).into()], false));
                t.kind = TextKind::OnPath { path: line, start: 0.0, end: None };
                t.xf = Affine::IDENTITY;
            }
            _ => {}
        }
        t.set_paragraph_styles(paras.clone());
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
    }
    doc
}

/// Each paragraph's Force burasagari and Kurikaeshi Moji Shori are written as `Tg`'s binding
/// punctuation (1) and repeat character (2) (§15.3.4), in point type, area type and type on a path,
/// Latin type included, and read back. The operator lasts into later paragraphs and text objects:
/// it is written where the value changes, 0 sets it back, and type with neither has none.
#[test]
fn binding_punctuation_and_the_repeat_character_are_written_and_read_back() {
    use vectorcraft_doc::Burasagari::{Forced, None as Off};
    let objects: [(&str, &[Bound]); 6] = [
        ("日本\n東京", &[(Forced, false), (Off, true)]),
        ("日本\n東京", &[(Forced, true), (Forced, true)]),
        ("日本", &[(Off, false)]),
        ("Latin", &[(Forced, false)]),
        ("日本\n\n東京", &[(Off, false), (Off, true), (Forced, false)]),
        ("日本", &[(Off, false)]),
    ];
    let out = write(&bound_type(&objects));
    assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    assert_eq!(bind_repeat_lines(&out.bytes), ["1 Tg", "2 Tg", "3 Tg", "0 Tg", "1 Tg", "0 Tg", "2 Tg", "1 Tg", "0 Tg"]);
    // With the paragraph's other attributes, before its characters.
    let text = String::from_utf8_lossy(&out.bytes);
    assert!(text.contains("0 Ta\n0 0 0 Ti\n1 Tg\n0 Tr\n"), "{text}");
    let want: Vec<Vec<_>> = objects.iter().map(|(_, paras)| paras.to_vec()).collect();
    assert_eq!(read_bind_repeat(&out.bytes), want);

    // Type with neither.
    assert_eq!(bind_repeat_lines(&write(&typed()).bytes), Vec::<String>::new());
}

/// An empty last paragraph, which has no characters, keeps its own settings, also after another
/// empty one, and the next text object starts from them. Its alignment, indents and space before
/// it are kept too.
#[test]
fn an_empty_last_paragraph_keeps_its_attributes() {
    use vectorcraft_doc::Burasagari::{Forced, None as Off};
    use vectorcraft_doc::{Justify, ParaStyle};
    let objects: [(&str, &[Bound]); 4] = [
        ("日本\n", &[(Forced, false), (Off, false)]),
        ("Latin\n", &[(Off, false), (Forced, true)]),
        ("日本", &[(Forced, true)]),
        ("日本\n\n", &[(Off, true), (Off, false), (Forced, false)]),
    ];
    let out = write(&bound_type(&objects));
    assert_eq!(bind_repeat_lines(&out.bytes), ["1 Tg", "0 Tg", "3 Tg", "2 Tg", "0 Tg", "1 Tg"]);
    let want: Vec<Vec<_>> = objects.iter().map(|(_, paras)| paras.to_vec()).collect();
    assert_eq!(read_bind_repeat(&out.bytes), want);

    let last = ParaStyle { justify: Justify::Center, left_indent: 4.0, space_before: 6.0, ..ParaStyle::default() };
    let first = ParaStyle { justify: Justify::Right, ..ParaStyle::default() };
    let doc = typed_in("Missingmincho", "日本\n", |t| t.set_paragraph_styles(vec![first, last]));
    let read = texts(&crate::import(&write(&doc).bytes).unwrap().document);
    let kept: Vec<_> = read[0].1.paragraph_styles().iter().map(|p| (p.justify, p.left_indent, p.space_before)).collect();
    assert_eq!(kept, [(Justify::Right, 0.0, 0.0), (Justify::Center, 4.0, 6.0)]);
}

/// `Tg` has no value for Regular burasagari: it is written without binding punctuation, not as the
/// value before it, and with the repeat character of its paragraph. The warning that it is left out
/// is for Japanese type only.
#[test]
fn regular_burasagari_is_written_without_binding_punctuation() {
    use vectorcraft_doc::Burasagari::{Forced, None as Off, Standard};
    let out = write(&bound_type(&[("日本\n東京\n大阪", &[(Forced, false), (Standard, false), (Standard, true)])]));
    assert!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES && w.contains("Regular burasagari")), "{:?}", out.warnings);
    assert_eq!(bind_repeat_lines(&out.bytes), ["1 Tg", "0 Tg", "2 Tg"]);
    assert_eq!(read_bind_repeat(&out.bytes), [[(Forced, false), (Off, false), (Off, true)]]);

    let out = write(&bound_type(&[("Latin", &[(Standard, false)])]));
    assert!(!out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    assert_eq!(bind_repeat_lines(&out.bytes), Vec::<String>::new());
}

/// The lines of a file that end with one of the operators of spacing, hanging quotations,
/// hyphenation, tab stops and languages, in order.
fn setting_lines(bytes: &[u8]) -> Vec<String> {
    let set = |l: &&str| matches!(l.split(' ').next_back(), Some("TC" | "TW" | "Tq" | "Th" | "Xb" | "Xe" | "XB" | "XL"));
    String::from_utf8_lossy(bytes).lines().filter(set).map(str::to_string).collect()
}

/// A paragraph's letter and word spacing, Roman Hanging Punctuation, hyphenation (on, letters after
/// the first and before the last, hyphen limit) and tab stops.
type Settings = ([f64; 3], [f64; 3], bool, (bool, u32, u32, u32), Vec<vectorcraft_doc::TabStop>);

fn settings(p: &ParaStyle) -> Settings {
    let (j, h) = (&p.justification, &p.hyphenation);
    let hyphens = (p.hyphenate, h.after_first, h.before_last, h.hyphen_limit);
    (j.letter_spacing, j.word_spacing, p.roman_hanging, hyphens, p.tabs.clone())
}

fn tab(position: f64, align: vectorcraft_doc::TabAlign) -> vectorcraft_doc::TabStop {
    vectorcraft_doc::TabStop { position, align, leader: String::new(), align_on: '.' }
}

/// A paragraph hyphenated with these letters after the first and before the last and this limit.
fn hyphenated(after_first: u32, before_last: u32, hyphen_limit: u32) -> ParaStyle {
    let mut p = ParaStyle { hyphenate: true, ..ParaStyle::default() };
    (p.hyphenation.after_first, p.hyphenation.before_last, p.hyphenation.hyphen_limit) = (after_first, before_last, hyphen_limit);
    p
}

/// Each paragraph's letter spacing (`TC`), word spacing (`TW`), Roman Hanging Punctuation (`Tq`),
/// hyphenation (`Th`) and tab stops (`Xb`, `Xe`, `XB`) are written and read back, in point type, area
/// type and type on a path. The operators last into later paragraphs and text objects: each is
/// written where its value changes, its default sets it back, and type with the defaults has none.
#[test]
fn paragraph_settings_are_written_and_read_back() {
    use vectorcraft_doc::TabAlign::{Center, Decimal, Left, Right};
    let plain = ParaStyle::default;
    let mut spaced = plain();
    spaced.justification.letter_spacing = [-5.0, 2.5, 10.0];
    spaced.justification.word_spacing = [70.0, 90.5, 150.0];
    let stops = ParaStyle { tabs: vec![tab(36.0, Left), tab(72.5, Center), tab(108.0, Right), tab(144.0, Decimal)], ..plain() };
    let hanging = ParaStyle { roman_hanging: true, ..plain() };
    let objects = [
        ("One\nTwo", vec![spaced, plain()]),
        ("a\tb\nThree", vec![stops, hanging]),
        ("Hyphenated", vec![hyphenated(4, 2, 3)]),
        ("No limit\nPlain", vec![hyphenated(4, 2, 0), plain()]),
        ("Last\n", vec![plain(), ParaStyle { tabs: vec![tab(0.0, Left)], ..plain() }]),
        ("Plain", vec![plain()]),
    ];
    let out = write(&para_type(&objects));
    assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
    let want = [
        "-5 2.5 10 TC",
        "70 90.5 150 TW",
        "0 0 0 TC",
        "80 100 133 TW",
        "36 4 Xb",
        "0 0 1 36 Xe",
        "0 0 2 72.5 Xe",
        "0 0 3 108 Xe",
        "0 0 4 144 Xe",
        "XB",
        "1 Tq",
        "36 0 Xb",
        "XB",
        "0 Tq",
        "1 1 4 2 3 Th",
        "1 0 4 2 0 Th",
        "0 0 3 3 0 Th",
        "36 1 Xb",
        "0 0 1 0 Xe",
        "XB",
        "36 0 Xb",
        "XB",
    ];
    assert_eq!(setting_lines(&out.bytes), want);
    // With the paragraph's other attributes, before its characters.
    let text = String::from_utf8_lossy(&out.bytes);
    assert!(text.contains("0 Ta\n0 0 0 Ti\n-5 2.5 10 TC\n70 90.5 150 TW\n0 Tr\n"), "{text}");

    let want: Vec<Vec<Settings>> = objects.iter().map(|(_, paras)| paras.iter().map(settings).collect()).collect();
    let read = texts(&crate::import(&out.bytes).unwrap().document);
    let got: Vec<Vec<Settings>> = read.iter().map(|(_, t)| t.paragraph_styles().iter().map(settings).collect()).collect();
    assert_eq!(got, want);

    assert_eq!(setting_lines(&write(&typed()).bytes), Vec::<String>::new());
}

/// The language of characters is written as the number `XL` has for it, where it changes and 0 for
/// the default one, in a line that starts with `%_`, and read back. U.S. English named by its tag is
/// the default. A language without a number is written as the default, with the warning.
#[test]
fn the_hyphenation_language_is_written_and_read_back() {
    use vectorcraft_doc::TextRun;
    let in_languages = |tags: &[Option<&str>]| {
        typed_in("Missingmincho", "", |t| {
            let base = t.runs.first().map_or_else(|| style(12.0, red()), |r| r.style.clone());
            let run = |tag: &Option<&str>| TextRun::new("word ", CharStyle { language: tag.map(str::to_string), ..base.clone() });
            t.runs = tags.iter().map(run).collect();
        })
    };
    let warned = |out: &LegacyAiOutput| out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES);
    let read = |out: &LegacyAiOutput| -> Vec<Option<String>> {
        let doc = crate::import(&out.bytes).unwrap().document;
        texts(&doc)[0].1.runs.iter().map(|r| r.style.language.clone()).collect()
    };

    let tags = ["en-GB", "fr", "de", "es", "nl", "it", "sv", "nb", "fi", "da", "hu"].map(Some);
    let out = write(&in_languages(&tags));
    assert!(!warned(&out), "{:?}", out.warnings);
    assert_eq!(
        setting_lines(&out.bytes),
        ["%_ 1 XL", "%_ 2 XL", "%_ 3 XL", "%_ 4 XL", "%_ 5 XL", "%_ 6 XL", "%_ 7 XL", "%_ 8 XL", "%_ 9 XL", "%_ 10 XL", "%_ 11 XL"]
    );
    assert_eq!(read(&out), tags.map(|t| t.map(str::to_string)));

    let out = write(&in_languages(&[Some("en-US"), Some("DE"), None]));
    assert!(!warned(&out), "{:?}", out.warnings);
    assert_eq!(setting_lines(&out.bytes), ["%_ 3 XL", "%_ 0 XL"]);
    assert_eq!(read(&out), [None, Some("de".to_string()), None]);

    let out = write(&in_languages(&[Some("fr"), Some("ja")]));
    assert!(warned(&out), "{:?}", out.warnings);
    assert_eq!(setting_lines(&out.bytes), ["%_ 2 XL", "%_ 0 XL"]);
    assert_eq!(read(&out), [Some("fr".to_string()), None]);

    // The language lasts into the next text object, which sets its own.
    let mut doc = in_languages(&[Some("de")]);
    let layer = doc.layers[0].id;
    let mut next = texts(&doc)[0].0.clone();
    next.id = doc.alloc_id();
    if let NodeKind::Text(t) = &mut next.kind {
        t.runs[0].style.language = None;
    }
    doc.insert(Some(layer), usize::MAX, next).unwrap();
    assert_eq!(setting_lines(&write(&doc).bytes), ["%_ 3 XL", "%_ 0 XL"]);
}

/// What the operators of paragraph settings can't hold gives the warning that it is left out: a value
/// outside its range is written as the default, not as the value before it, and a tab stop without
/// its leader or its own decimal character. A setting that changes nothing gives none.
#[test]
fn paragraph_settings_that_do_not_fit_are_left_out_with_a_warning() {
    use vectorcraft_doc::TabAlign::{Decimal, Left};
    use vectorcraft_doc::{Justify, SingleWordJustify, TabStop};
    let save = |text: &str, p: &ParaStyle| {
        let out = write(&typed_in("Missingmincho", text, |t| t.set_all_paras(p.clone())));
        (out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), setting_lines(&out.bytes))
    };
    let none = Vec::<String>::new();
    let changed = |change: &dyn Fn(&mut ParaStyle)| {
        let mut p = ParaStyle::default();
        change(&mut p);
        p
    };
    for (p, want) in [
        (changed(&|p| p.justification.letter_spacing = [0.0, 0.0, 501.0]), vec![]),
        (changed(&|p| p.justification.word_spacing = [120.0, 100.0, 133.0]), vec![]),
        (changed(&|p| p.justification.word_spacing = [80.0, 100.0, 1001.0]), vec![]),
        (changed(&|p| p.justification.glyph_scaling = [90.0, 100.0, 110.0]), vec![]),
        (hyphenated(16, 2, 26), vec!["1 0 3 2 0 Th"]),
        (changed(&|p| (p.hyphenate, p.hyphenation.zone) = (true, 36.0)), vec!["1 0 3 3 0 Th"]),
        (changed(&|p| p.tabs = vec![TabStop { leader: ".".into(), ..tab(36.0, Left) }]), vec!["36 1 Xb", "0 0 1 36 Xe", "XB"]),
        (changed(&|p| p.tabs = vec![TabStop { align_on: ',', ..tab(36.0, Decimal) }]), vec!["36 1 Xb", "0 0 4 36 Xe", "XB"]),
        (changed(&|p| p.tabs = vec![tab(36.0, Left), tab(100_001.0, Left), tab(-1.0, Left)]), vec!["36 1 Xb", "0 0 1 36 Xe", "XB"]),
        (changed(&|p| p.tabs = vec![tab(36.0, Left), tab(36.0, Decimal)]), vec!["36 1 Xb", "0 0 1 36 Xe", "XB"]),
        (changed(&|p| p.tabs = vec![tab(100.0, Left), tab(50.0, Left)]), vec!["36 2 Xb", "0 0 1 50 Xe", "0 0 1 100 Xe", "XB"]),
        (changed(&|p| p.default_tab_interval = Some(20.0)), vec![]),
        (changed(&|p| (p.justify, p.justification.single_word) = (Justify::JustifyAll, SingleWordJustify::AlignLeft)), vec![]),
    ] {
        let (warned, lines) = save("a\tb", &p);
        assert!(warned, "{p:?}");
        assert_eq!(lines, want, "{p:?}");
    }

    // Hyphenation options of a paragraph that isn't hyphenated, Single Word Justification of one that
    // isn't justified and the default tab stops of type without a tab change nothing.
    for p in [
        changed(&|p| p.hyphenation.zone = 36.0),
        changed(&|p| p.hyphenation.after_first = 16),
        changed(&|p| p.justification.single_word = SingleWordJustify::AlignLeft),
        changed(&|p| p.default_tab_interval = Some(20.0)),
    ] {
        assert_eq!(save("ab", &p), (false, none.clone()), "{p:?}");
    }

    // The default tab stops of a paragraph without a tab change nothing in type with a tab in another
    // paragraph, also where the text is in several runs. Those of the paragraph with the tab do.
    let interval = changed(&|p| p.default_tab_interval = Some(20.0));
    for (texts, styles, want) in [
        (["plain", "\nx\ty"], [interval.clone(), ParaStyle::default()], false),
        (["plain\n", "x\ty"], [ParaStyle::default(), interval.clone()], true),
        (["x\ty\n", "plain"], [ParaStyle::default(), interval.clone()], false),
        (["x\ty", "\nplain"], [interval, ParaStyle::default()], true),
    ] {
        let out = write(&typed_in("Missingmincho", texts[0], |t| {
            let style = t.runs[0].style.clone();
            t.runs.push(vectorcraft_doc::TextRun::new(texts[1], style));
            t.set_paragraph_styles(styles.to_vec());
        }));
        assert_eq!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), want, "{texts:?} {styles:?}");
    }

    // After a paragraph with a value, one whose value is out of range has the default.
    let wide = |v: f64| changed(&|p| p.justification.letter_spacing = [v; 3]);
    let out = write(&typed_in("Missingmincho", "One\nTwo", |t| t.set_paragraph_styles(vec![wide(10.0), wide(600.0)])));
    assert_eq!(setting_lines(&out.bytes), ["10 10 10 TC", "0 0 0 TC"]);
}

/// Area type with Dynamic Text (Block) on is written with the word spacing it is drawn with, its word
/// gap, in place of its paragraphs' own, with the warning that Dynamic Text itself is lost.
#[test]
fn the_word_gap_of_block_type_is_written_as_its_word_spacing() {
    use vectorcraft_doc::TextKind;
    let mut own = ParaStyle::default();
    own.justification.word_spacing = [260.0, 270.0, 280.0];
    let doc = typed_in("Missingmincho", "One two\nthree four", |t| {
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 150.0, 40.0)) };
        t.set_paragraph_styles(vec![ParaStyle::default(), own]);
        (t.dynamic_text, t.area.word_gap) = (true, 250.0);
    });
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == DYNAMIC_TEXT), "{:?}", out.warnings);
    assert_eq!(setting_lines(&out.bytes), ["80 250 250 TW", "250 250 280 TW"]);
}

/// A paragraph's first 1,024 tab stops, the most the reader reads in one definition, are written, the
/// later ones with the warning.
#[test]
fn a_tab_definition_has_at_most_the_stops_the_reader_reads() {
    let save = |count: usize| {
        let tabs = (1..=count).map(|i| tab(i as f64, vectorcraft_doc::TabAlign::Left)).collect();
        write(&typed_in("Missingmincho", "a\tb", |t| t.set_all_paras(ParaStyle { tabs, ..ParaStyle::default() })))
    };
    for (count, warned) in [(1024, false), (1025, true)] {
        let out = save(count);
        assert_eq!(out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), warned, "{count}");
        let read = texts(&crate::import(&out.bytes).unwrap().document);
        let tabs = &read[0].1.para_at(0).tabs;
        assert_eq!((tabs.len(), tabs.last().map(|t| t.position)), (1024, Some(1024.0)), "{count}");
    }
}

/// Paragraphs that differ in the file and have more tab stops together than the reader keeps in one text
/// object are saved with a warning: the last one opens with the default stops in place of all of its own.
/// Paragraphs that are the same in the file share theirs and lose none, also when they differ in the
/// document. The last stored attributes are those of the paragraphs after them, and count for each.
#[test]
fn more_tab_stops_than_the_reader_keeps_in_a_text_object_are_saved_with_the_warning() {
    use vectorcraft_doc::Justify;
    let tabs: Vec<_> = (1..=1024).map(|i| tab(i as f64, vectorcraft_doc::TabAlign::Left)).collect();
    // Every other paragraph has the alignment and left indent `others`.
    let save = |count: usize, stored: usize, others: (Justify, f64)| {
        let para = |i: usize| {
            let (justify, left_indent) = if i % 2 == 1 { others } else { (Justify::Left, 10_000.0) };
            ParaStyle { tabs: tabs.clone(), justify, left_indent, ..ParaStyle::default() }
        };
        write(&typed_in("Missingmincho", &vec!["a"; count].join("\n"), |t| t.paras = (0..stored).map(para).collect()))
    };
    for (count, stored, others, last) in [
        (1024, 1024, (Justify::Center, 10_000.0), 1024),
        (1025, 1025, (Justify::Center, 10_000.0), 0),
        (1025, 1025, (Justify::Left, 9_999.0), 0),
        (1025, 2, (Justify::Center, 10_000.0), 0),
        (1025, 1025, (Justify::Left, 10_000.0), 1024),
        (1025, 1025, (Justify::Auto, 10_000.0), 1024),
        // The reader keeps indents to 10,000 pt.
        (1025, 1025, (Justify::Left, 10_001.0), 1024),
    ] {
        let what = format!("{count} paragraphs, {stored} stored, {others:?}");
        let out = save(count, stored, others);
        assert_eq!(out.warnings.iter().any(|w| w == STORY_TABS), last == 0, "{what}");
        assert!(!out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{what}");
        let read = texts(&crate::import(&out.bytes).unwrap().document);
        assert_eq!(read[0].1.para_at(count - 1).tabs.len(), last, "{what}");
    }
}

/// A legacy `.ai` text object has no character rotation: point type and area type with a rotated
/// character between ordinary ones (turned either way, shifted off the baseline and scaled) are
/// written as their outlines, with the warning, and read back as paths where the laid-out glyphs
/// are, the rotated character turned. A full turn writes text.
#[test]
fn type_with_rotated_characters_is_outlines_that_keep_the_rotation() {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject, TextRun};
    let typed = |turn: f64, area: bool| {
        let mut t = TextObject::point(craft_geom::Point::new(20.0, 80.0), "HE", style(30.0, red()));
        let turned = CharStyle { rotation: turn, baseline_shift: 4.0, h_scale: 120.0, v_scale: 80.0, ..style(30.0, red()) };
        t.runs.push(TextRun::new("L", turned));
        t.runs.push(TextRun::new("TH", style(30.0, red())));
        if area {
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)) };
            t.xf = Affine::translate((20.0, 40.0));
        }
        t
    };
    // Each run's laid-out glyphs' box, in the document.
    let boxes = |t: &TextObject| -> Vec<kurbo::Rect> {
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        (0..t.runs.len())
            .map(|i| {
                let mut bp = kurbo::BezPath::new();
                for g in lay.glyphs.iter().filter(|g| g.run == i) {
                    bp.extend(g.outline.iter());
                }
                bp.apply_affine(t.xf);
                bp.bounding_box()
            })
            .collect()
    };
    let near = |a: kurbo::Rect, b: kurbo::Rect| (a.x0 - b.x0).abs().max((a.y0 - b.y0).abs()).max((a.x1 - b.x1).abs()).max((a.y1 - b.y1).abs());
    for (turn, area) in [(30.0, false), (-45.0, true)] {
        let t = typed(turn, area);
        assert!(rotated(&t));
        let want = boxes(&t);
        let unturned = boxes(&typed(0.0, area));
        assert!(near(want[1], unturned[1]) > 1.0, "the turn moves the glyph: {:?} {:?}", want[1], unturned[1]);
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let out = write(&doc);
        assert!(out.warnings.iter().any(|w| w == ROTATED_TYPE), "{:?}", out.warnings);
        assert!(!out.warnings.iter().any(|w| w == TYPE || w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
        assert!(!String::from_utf8_lossy(&out.bytes).contains(" To\n"), "not a text object");
        let back = crate::import(&out.bytes).unwrap().document;
        assert!(texts(&back).is_empty(), "no type reads back");
        let parts = children(&children(&back.layers[0])[0]);
        assert_eq!(parts.len(), 3, "one compound path for each run");
        for (i, part) in parts.iter().enumerate() {
            let b = part.visual_bounds().unwrap();
            assert!(near(b, want[i]) < 0.05, "run {i} at {turn}°: {b:?}, laid out at {:?}", want[i]);
        }
    }
    // A full turn draws the character upright: text.
    let mut doc = Document::new(300.0, 200.0);
    let layer = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(typed(360.0, false))));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write(&doc);
    assert!(String::from_utf8_lossy(&out.bytes).contains(" To\n"), "a text object");
    assert!(!out.warnings.iter().any(|w| w == ROTATED_TYPE), "{:?}", out.warnings);
}

/// Ruby (furigana), which a text object can't hold, makes type 8-bit text could hold outlines,
/// with the reading's glyphs among them, where the canvas draws them (the file prints as the
/// document draws).
#[test]
fn type_with_ruby_is_outlines_with_the_reading() {
    use vectorcraft_doc::{RubySpan, TextObject};
    let typed = |ruby: bool| {
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let mut t = TextObject::point(craft_geom::Point::new(10.0, 60.0), "AB", style(30.0, red()));
        if ruby {
            t.ruby = vec![RubySpan::new(0, 2, "xyz")];
        }
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let reading = lay.ruby.iter().flat_map(|g| g.outline.elements()).filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        (doc, reading)
    };
    let moves = |text: &str| text.lines().filter(|l| l.ends_with(" m")).count();
    let (doc, reading) = typed(true);
    assert!(reading >= 3, "the reading has ink: {reading}");
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == TYPE), "{:?}", out.warnings);
    let with_ruby = String::from_utf8(out.bytes).unwrap();
    assert!(!with_ruby.contains(" To\n"), "not a text object");
    let plain = String::from_utf8(write_with(&typed(false).0, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() }).bytes).unwrap();
    assert_eq!(moves(&with_ruby), moves(&plain) + reading, "the reading's contours are written");
}

/// Type written as outlines, with [`LegacyAiOptions::outline_text`] or because its characters are
/// rotated, keeps the underline and strikethrough of its runs in each run's paint, and doesn't warn
/// that they are left out.
#[test]
fn type_as_outlines_keeps_its_underline_and_strikethrough() {
    use vectorcraft_doc::{CharStyle, TextObject, TextRun};
    let blue = || Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    for (outline_text, rotation) in [(true, 0.0), (false, 20.0)] {
        // Wide spaces: the middle of a bar is clear of the letters.
        let mut t = TextObject::point(craft_geom::Point::new(10.0, 60.0), "I     I", CharStyle { underline: true, rotation, ..style(30.0, red()) });
        t.runs.push(TextRun::new("I     I", CharStyle { strikethrough: true, rotation, ..style(30.0, blue()) }));
        let middles = crate::tests::bar_middles(&t);
        assert_eq!(middles.len(), 2, "an underline and a strikethrough");
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let out = write_with(&doc, LegacyAiOptions { outline_text, ..LegacyAiOptions::default() });
        assert!(!String::from_utf8_lossy(&out.bytes).contains(" To\n"), "not a text object");
        assert!(!out.warnings.iter().any(|w| w == TYPE_ATTRIBUTES), "{:?}", out.warnings);
        let img = vectorcraft_testkit::raster::render_region(&crate::import(&out.bytes).unwrap().document, Rect::new(0.0, 0.0, 200.0, 100.0), 4.0);
        for (p, paint) in middles.iter().zip([[255, 0, 0, 255], [0, 0, 255, 255]]) {
            vectorcraft_testkit::raster::assert_pixel(&img, (p.x * 4.0) as u32, (p.y * 4.0) as u32, paint, 24);
        }
    }
}

/// A layer `Art` holding a group of a shown square and a hidden one; a hidden layer `Off` holding
/// a hidden square.
fn with_hidden() -> Document {
    let mut doc = Document::new(200.0, 100.0);
    doc.layers.clear();
    let art = doc.add_layer(Some("Art"));
    let off = doc.add_layer(Some("Off"));
    let shown = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
    let mut hidden = shape(&mut doc, shapes::rectangle(Rect::new(50.0, 10.0, 80.0, 40.0)), red(), Paint::None);
    hidden.visible = false;
    hidden.locked = true;
    let group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(hidden)]);
    doc.insert(Some(art), usize::MAX, group).unwrap();
    let mut also = shape(&mut doc, shapes::rectangle(Rect::new(100.0, 10.0, 140.0, 40.0)), red(), Paint::None);
    also.visible = false;
    doc.insert(Some(off), usize::MAX, also).unwrap();
    if let Some(l) = doc.layers.get_mut(1) {
        Arc::make_mut(l).visible = false;
    }
    doc
}

/// A hidden sublayer with nothing in it adds no hidden layer and no warning.
#[test]
fn an_empty_hidden_sublayer_needs_no_hidden_layer() {
    let mut doc = sample();
    let mut sub = Node::layer(doc.alloc_id(), "Empty", vectorcraft_doc::LayerColor::Preset(2));
    sub.visible = false;
    let holder = doc.layers[0].id;
    let layers = write(&doc);
    doc.insert(Some(holder), usize::MAX, sub).unwrap();
    let out = write(&doc);
    assert_eq!(out.warnings, layers.warnings);
    let count = |bytes: &[u8]| crate::import(bytes).unwrap().document.layers.len();
    assert_eq!(count(&out.bytes), count(&layers.bytes));
}

#[test]
fn hidden_objects_go_to_a_hidden_layer_above_their_own() {
    let out = write(&with_hidden());
    assert!(out.warnings.iter().any(|w| w == HIDDEN_LAYER), "{:?}", out.warnings);
    let doc = crate::import(&out.bytes).unwrap().document;
    let names: Vec<_> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["Art", "Art (hidden)", "Off"]);
    assert!(doc.layers[0].visible && !doc.layers[1].visible && !doc.layers[2].visible);
    // The group keeps the shown square; the hidden one, still locked, is in the hidden layer.
    let group = &children(&doc.layers[0])[0];
    assert_eq!(children(group).len(), 1);
    let moved = children(&doc.layers[1]);
    assert_eq!(moved.len(), 1);
    assert!(moved[0].locked);
    let b = moved[0].visual_bounds().unwrap();
    assert!((b.x0 - 50.0).abs() < 0.01, "{b:?}");
    // In a hidden layer, hidden objects stay where they are.
    assert_eq!(children(&doc.layers[2]).len(), 1);
}

#[test]
fn hidden_objects_can_be_left_out_or_shown() {
    let out = write_with(&with_hidden(), LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() });
    assert!(out.setting_notes.iter().any(|w| w == HIDDEN), "{:?}", out.setting_notes);
    let doc = crate::import(&out.bytes).unwrap().document;
    assert_eq!(doc.layers.len(), 2);
    assert_eq!(children(&children(&doc.layers[0])[0]).len(), 1);
    let out = write_with(&with_hidden(), LegacyAiOptions { hidden: HiddenObjects::Visible, ..LegacyAiOptions::default() });
    assert!(out.setting_notes.iter().any(|w| w == HIDDEN_SHOWN), "{:?}", out.setting_notes);
    let doc = crate::import(&out.bytes).unwrap().document;
    assert_eq!(doc.layers.len(), 2);
    let pair = children(&children(&doc.layers[0])[0]);
    assert_eq!(pair.len(), 2);
    assert!(pair.iter().all(|n| n.visible));
}

#[test]
fn layer_names_outside_latin_1_are_replaced_and_warned() {
    let layered = |name: &str| {
        let mut doc = Document::new(100.0, 100.0);
        doc.layers.clear();
        let layer = doc.add_layer(Some(name));
        let n = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        // A hidden object, so the layer also gets a hidden layer named after it.
        let mut hidden = shape(&mut doc, shapes::rectangle(Rect::new(50.0, 10.0, 80.0, 40.0)), red(), Paint::None);
        hidden.visible = false;
        doc.insert(Some(layer), usize::MAX, hidden).unwrap();
        write(&doc)
    };
    let out = layered("\u{b808}\u{c774}\u{c5b4} 1 Caf\u{e9}");
    let text = String::from_utf8_lossy(&out.bytes);
    assert!(text.contains("(??? 1 Caf\\351) Ln"), "{text}");
    assert!(text.contains("(??? 1 Caf\\351 \\(hidden\\)) Ln"), "{text}");
    assert!(out.warnings.iter().any(|w| w == LAYER_NAME), "{:?}", out.warnings);
    // A name Latin-1 can hold is written as it is, with no warning.
    assert!(!layered("Caf\u{e9}").warnings.iter().any(|w| w == LAYER_NAME));
}

/// Type written as outlines writes its colour bitmap glyphs (emoji) as images where they sit.
#[test]
fn colour_bitmap_glyphs_of_outlined_type_are_images() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let mut doc = Document::new(200.0, 100.0);
    let st = CharStyle { font_family: colour_bitmap_family(false).into(), size: 32.0, ..CharStyle::default() };
    // Cyrillic, which 8-bit text can't hold: the type is written as outlines.
    let t = TextObject::point(craft_geom::Point::new(20.0, 60.0), &format!("{COLOUR_CHAR}\u{416}"), st);
    let l = doc.layers[0].id;
    let id = doc.alloc_id();
    doc.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    let images = rasters(&text);
    assert_eq!(images.len(), 1, "{text}");
    assert!(images[0][2].ends_with(" ] 0 0 16 16 16 16 8 3 0 0 0 0 XI"), "{:?}", images[0]);
}

#[test]
fn colr_glyphs_of_outlined_type_are_vector_art() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut doc = Document::new(200.0, 100.0);
    let st = CharStyle { font_family: colr_family(false).into(), size: 32.0, ..CharStyle::default() };
    // Cyrillic, which 8-bit text can't hold: the type is written as outlines.
    let t = TextObject::point(craft_geom::Point::new(20.0, 60.0), &format!("{COLOUR_CHAR}\u{416}"), st);
    let l = doc.layers[0].id;
    let id = doc.alloc_id();
    doc.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    assert!(rasters(&text).is_empty(), "no images: {text}");
    assert!(text.contains("1 0 0 Xa"), "the red layer: {text}");
}

/// A gradient without a set position on type written as outlines runs across the type's bounds, as
/// on the canvas, not across an underline that reaches past them under trailing spaces.
#[test]
fn an_underline_does_not_stretch_the_gradient_of_outlined_type() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let across = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let t = TextObject::point(craft_geom::Point::new(20.0, 70.0), "I        ", CharStyle { underline: true, ..style(60.0, across) });
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    // The middle of the letter, clear of the underline.
    let stem = t.xf * kurbo::Shape::bounding_box(&layout.glyphs[0].outline).center();
    let mut doc = Document::new(200.0, 100.0);
    let layer = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    let out = write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
    let read = crate::import(&out.bytes).unwrap().document;
    let at = |d: &Document| {
        vectorcraft_testkit::raster::render_region(d, Rect::new(0.0, 0.0, 200.0, 100.0), 4.0).pixel((stem.x * 4.0) as u32, (stem.y * 4.0) as u32)
    };
    let (canvas, file) = (at(&doc), at(&read));
    assert!(canvas[0] > 60 && canvas[2] > 60, "both colors mix in the middle of the letter: {canvas:?}");
    assert!(vectorcraft_testkit::raster::channel_diff(canvas, file) < 24, "canvas {canvas:?}, file {file:?}");
}

/// The strikethrough of type written as outlines is drawn over its color bitmap glyphs, as the
/// canvas draws it.
#[test]
fn a_strikethrough_is_written_over_color_glyphs() {
    use vectorcraft_doc::{CharStyle, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let st = CharStyle { font_family: colour_bitmap_family(false).into(), strikethrough: true, ..style(60.0, blue) };
    let t = TextObject::point(craft_geom::Point::new(20.0, 70.0), &COLOUR_CHAR.to_string(), st);
    let middles = crate::tests::bar_middles(&t);
    assert_eq!(middles.len(), 1, "a strikethrough");
    let mut doc = Document::new(200.0, 100.0);
    let l = doc.layers[0].id;
    let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(Some(l), 0, n).unwrap();
    let out = write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
    let area = Rect::new(0.0, 0.0, 200.0, 100.0);
    let read = crate::import(&out.bytes).unwrap().document;
    let (x, y) = ((middles[0].x * 4.0) as u32, (middles[0].y * 4.0) as u32);
    for (name, d) in [("canvas", &doc), ("file", &read)] {
        let img = vectorcraft_testkit::raster::render_region(d, area, 4.0);
        assert!(img.count(|p| p == [255, 0, 0, 255]) > 1000, "{name}: the red bitmap shows");
        assert!(
            vectorcraft_testkit::raster::channel_diff(img.pixel(x, y), [0, 0, 255, 255]) < 24,
            "{name}: the bar is over it: {:?}",
            img.pixel(x, y)
        );
    }
}

/// An instance stained blue by its fill writes its symbol's red art in blue, as the canvas draws it.
#[test]
fn a_stained_instance_is_written_in_its_stained_color() {
    let mut doc = Document::new(200.0, 100.0);
    let art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), red(), Paint::None);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((50.0, 30.0)) });
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, n).unwrap();
    let text = String::from_utf8(write(&doc).bytes).unwrap();
    assert!(text.contains("0 0 1 Xa") && !text.contains("1 0 0 Xa"), "{text}");
}

/// A graph whose records read back whole is written with them (§17), and opens again as the same
/// live graph: its table, type and settings, its series' groups tagged in order, without a warning
/// about graphs.
#[test]
fn graphs_are_written_with_their_records_and_open_live() {
    use crate::ai_graph::sample;
    for (what, doc) in sample::kept() {
        let out = write(&doc);
        assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{what}: {:?}", out.warnings);
        let text = String::from_utf8(out.bytes.clone()).unwrap();
        assert_eq!((text.matches("%_Gs\n").count(), text.matches("%_GS\n").count()), (1, 1), "{what}: {text}");
        let read = crate::import(&out.bytes).unwrap();
        let written = sample::graphs(&doc);
        let graphs = sample::graphs(&read.document);
        assert_eq!(graphs.len(), 1, "{what}: {:?}", read.warnings);
        assert!(sample::same(&written[0].0, &graphs[0].0), "{what}: {:#?}\n{:#?}", written[0].0, graphs[0].0);
        assert_eq!(graphs[0].1, written[0].1, "{what}: the members and their series");
        assert_eq!(sample::designs(&read.document), sample::designs(&doc), "{what}: the graph designs");
        assert_eq!(read.document.patterns.len(), 0, "{what}: a design is no pattern");
    }
}

/// A graph whose series have no fill, a line in a color of its own beside marks without a stroke, or bands that aren't
/// painted as their marks opens live, and keeps that paint.
#[test]
fn a_graph_keeps_the_paint_that_only_its_drawn_series_show() {
    use crate::ai_graph::sample;
    for (what, doc, want) in sample::painted_in_art() {
        let out = write(&doc);
        assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{what}: {:?}", out.warnings);
        let read = crate::import(&out.bytes).unwrap();
        let graphs = sample::graphs(&read.document);
        assert_eq!(graphs.len(), 1, "{what}: {:?}", read.warnings);
        assert_eq!(graphs[0].0.series_paints[0], want, "{what}");
    }
}

/// The paint a graph keeps for a series is in its records too: with the art drawn as the graph draws it by default,
/// the file opens with that paint, for each kind of series, and the graph is written with it again.
#[test]
fn a_series_paint_opens_from_a_graphs_records_alone() {
    use crate::ai_graph::sample;
    let mut checked = vec![];
    for (what, doc) in sample::painted_kinds() {
        let out = write(&doc);
        assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{what}: {:?}", out.warnings);
        let read = crate::import(&out.bytes).unwrap();
        let graphs = sample::graphs(&read.document);
        assert_eq!(graphs.len(), 1, "{what}: {:?}", read.warnings);
        let mut want = sample::by_hand();
        if what == "filled lines" {
            // The outline of a band is the graph's own, so an empty stroke is none.
            want[1].stroke = None;
        }
        assert_eq!(graphs[0].0.series_paints, want, "{what}");
        let customs = |bytes: &[u8]| {
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            text.split_once("%_2 Gt\n").and_then(|(_, rest)| rest.split_once("%_GT\n")).map(|(customs, _)| customs.to_string())
        };
        let first = customs(&out.bytes);
        assert!(first.is_some(), "{what}: customizations");
        assert_eq!(customs(&write(&read.document).bytes), first, "{what}: written again");
        checked.push(what);
    }
    assert_eq!(checked, ["column", "stacked column", "area", "pie", "line", "filled lines", "scatter"]);
}

/// A design two graphs use is defined once in the setup, before the art, and a design no graph uses
/// isn't written. The definition names the design, gives its frame with y up, and holds each object as
/// its colors and its path.
#[test]
fn a_graph_design_is_defined_once_in_the_setup() {
    use crate::ai_graph::sample;
    let (_, mut doc) = sample::kept().into_iter().find(|(what, _)| *what == "vertically scaled columns").unwrap();
    let again = Node::clone(&children(&doc.layers[0])[0]);
    let again = doc.reid(&again);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, again).unwrap();
    doc.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Unused".into(), art: doc.graph_designs[0].art.clone() });
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{:?}", out.warnings);
    let text = String::from_utf8(out.bytes.clone()).unwrap();
    assert_eq!(text.matches("%AI3_BeginPattern: ").count(), 1, "{text}");
    let (setup, art) = text.split_once("%%EndSetup").unwrap();
    assert_eq!(art.matches(" 6 17 0 GD\n").count(), 4, "two series of two graphs");
    let definition = setup.split_once("%AI3_BeginPattern: ").unwrap().1;
    // The design's frame is 40 50 60 80, y down: 20 × 30 pt.
    let tile: Vec<f64> = definition
        .lines()
        .nth(1)
        .and_then(|l| l.strip_suffix(" ["))
        .map(|l| l.split(' ').rev().take(4).map(|v| v.parse().unwrap()).collect())
        .unwrap();
    assert_eq!((tile[1] - tile[3], tile[0] - tile[2]), (20.0, 30.0), "{definition}");
    assert_eq!((definition.matches(" @\n").count(), definition.matches(" &\n").count()), (4, 4), "{definition}");
    let read = crate::import(&out.bytes).unwrap();
    assert_eq!(sample::graphs(&read.document).len(), 2, "{:?}", read.warnings);
    assert_eq!(sample::designs(&read.document), sample::designs(&doc)[..1]);
    // The writer counts a copy's objects as the reader does, so both have one limit.
    let written = |doc: &Document| crate::ai_graph::Designs::new(doc).art(&doc.graph_designs[0].name).map(|art| art.objects());
    assert_eq!(written(&doc), Some(read.document.graph_designs[0].art.count()));
    // A group of paths as the frame: they come back beside the rest, with a rectangle as their frame.
    let mut part = |r: Rect| Arc::new(Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::basic(red(), Paint::None, 0.0)));
    let (left, right, tail) = (part(Rect::new(0.0, 0.0, 5.0, 20.0)), part(Rect::new(5.0, 0.0, 10.0, 20.0)), part(Rect::new(4.0, 20.0, 6.0, 24.0)));
    let frame = Arc::new(Node::group(doc.alloc_id(), vec![left, right]));
    let art = Node::group(doc.alloc_id(), vec![frame, tail]);
    doc.graph_designs[0].art = Arc::new(art);
    let read = crate::import(&write(&doc).bytes).unwrap();
    let kept = &read.document.graph_designs[0].art;
    assert_eq!((written(&doc), kept.count()), (Some(5), 5));
    assert_eq!(vectorcraft_doc::GraphDesign::frame(kept).map(|r| (r.width(), r.height())), Some((10.0, 20.0)));
}

/// A graph with a series filled with a gradient of opaque stops opens live with it, read from the art, and the save says
/// that the records don't have it.
#[test]
fn a_graph_with_a_gradient_on_a_series_opens_live_with_it() {
    use crate::ai_graph::sample;
    use vectorcraft_doc::GraphKind;
    let stops = || vec![GradientStop::new(0.0, Color::rgb(1.0, 1.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.1, 0.2, 0.8))];
    for (kind, ramp) in [(GraphKind::Column, GradientKind::Linear), (GraphKind::Column, GradientKind::Radial), (GraphKind::Pie, GradientKind::Linear)]
    {
        let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(ramp, stops()))));
        let doc = sample::inked(kind, &fill, false);
        let out = write(&doc);
        assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{kind:?}, {ramp:?}: {:?}", out.warnings);
        assert_eq!(out.warnings.iter().filter(|w| *w == SERIES_PAINT).count(), 1, "{kind:?}, {ramp:?}: {:?}", out.warnings);
        let graphs = sample::graphs(&crate::import(&out.bytes).unwrap().document);
        assert_eq!(graphs.len(), 1, "{kind:?}, {ramp:?}");
        let slots = &graphs[0].0.series_paints;
        let Some(Paint::Gradient(g)) = &slots[0].fill else { panic!("{kind:?}, {ramp:?}: {:?}", slots[0]) };
        assert_eq!((g.gradient.kind, g.gradient.stops.len(), g.geom, g.angle), (ramp, 2, None, 0.0), "{kind:?}");
        assert!(!matches!(slots[1].fill, Some(Paint::Gradient(_))), "{kind:?}, {ramp:?}: {:?}", slots[1]);
    }
}

/// The paint of the pattern `Dots`, moved by 3, 4.
fn dots() -> Paint {
    Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((3.0, 4.0)) }
}

/// Whether `p` is [`dots`], placed to a thousandth of a point.
fn is_dots(p: Option<&Paint>) -> bool {
    let Some(Paint::Pattern { pattern, xf }) = p else { return false };
    let want = Affine::translate((3.0, 4.0)).as_coeffs();
    pattern == "Dots" && xf.as_coeffs().iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// `doc` with the pattern `Dots`: a tile 10 points square with the red rectangle `dot`.
fn dotted(mut doc: Document, dot: Rect) -> Document {
    let dot = Node::path(doc.alloc_id(), shapes::rectangle(dot), Appearance::basic(red(), Paint::None, 0.0));
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(dot)]) });
    doc
}

/// A graph with a series filled or stroked with a pattern opens live with it, beside a series in a solid color. The
/// setup defines the pattern once, with its tile and art, and the save says how a PostScript device prints it.
#[test]
fn a_graph_with_a_pattern_on_a_series_opens_live_with_it() {
    use crate::ai_graph::sample;
    use vectorcraft_doc::GraphKind;
    let dot = Rect::new(0.0, 0.0, 4.0, 4.0);
    for (kind, stroke) in [(GraphKind::Column, false), (GraphKind::Column, true), (GraphKind::Pie, false), (GraphKind::Line, false)] {
        let doc = dotted(sample::inked(kind, &dots(), stroke), dot);
        // Not [`write`]: the canvas draws the pattern, not the color that stands in for it.
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(!out.warnings.iter().any(|w| w == GRAPHS || w == SERIES_PAINT), "{kind:?}, {stroke}: {:?}", out.warnings);
        assert_eq!(out.warnings.iter().filter(|w| *w == SERIES_PATTERNS).count(), 1, "{kind:?}, {stroke}: {:?}", out.warnings);
        let text = String::from_utf8(out.bytes.clone()).unwrap();
        let (setup, _) = text.split_once("%%EndSetup").unwrap();
        assert_eq!((text.matches("%AI3_BeginPattern: (Dots)").count(), setup.matches("(Dots) 0 0 10 10 [").count()), (1, 1), "{kind:?}: {text}");
        let read = crate::import(&out.bytes).unwrap().document;
        let graphs = sample::graphs(&read);
        assert_eq!(graphs.len(), 1, "{kind:?}, {stroke}");
        assert!(sample::same(&sample::graphs(&doc)[0].0, &graphs[0].0), "{kind:?}, {stroke}: {:#?}", graphs[0].0);
        let slots = &graphs[0].0.series_paints;
        let of = |s: usize| if stroke { slots[s].stroke.as_ref() } else { slots[s].fill.as_ref() };
        assert!(is_dots(of(0)), "{kind:?}, {stroke}: {:?}", slots[0]);
        assert!(!matches!(of(1), Some(Paint::Pattern { .. })), "{kind:?}, {stroke}: {:?}", slots[1]);
        // The dot is in the upper left corner of the tile, as it was.
        let [def] = &read.patterns[..] else { panic!("{kind:?}, {stroke}: one pattern: {:?}", read.patterns) };
        assert_eq!((def.name.as_str(), def.tile.width(), def.tile.height(), def.art.len()), ("Dots", 10.0, 10.0, 1), "{kind:?}");
        let place = def.art[0].geometric_bounds().unwrap() - def.tile.origin().to_vec2();
        assert_eq!((place, def.art[0].appearance.fill().map(|f| f.paint.color())), (dot, Some(red().color())), "{kind:?}");
    }
}

/// A pattern definition of the format holds the art within its tile, so a graph with a series filled with a pattern
/// whose art reaches past the tile is written as its art, without the definition. So is one whose tile is wider than
/// the coordinates the reader takes.
#[test]
fn a_graph_with_a_pattern_no_definition_holds_is_written_as_art() {
    use crate::ai_graph::sample;
    let column = || sample::inked(vectorcraft_doc::GraphKind::Column, &dots(), false);
    let past = dotted(column(), Rect::new(8.0, 0.0, 12.0, 4.0));
    let mut wide = dotted(column(), Rect::new(0.0, 0.0, 4.0, 4.0));
    wide.patterns[0].tile.x1 = crate::import::MAX_AI_ART_COORD + 1.0;
    for (what, doc) in [("art past the tile", past), ("a wide tile", wide)] {
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(out.warnings.iter().any(|w| w == GRAPHS), "{what}: {:?}", out.warnings);
        assert!(!out.warnings.iter().any(|w| w == SERIES_PATTERNS), "{what}: {:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes);
        assert_eq!((text.contains("%_Gs"), text.contains("%AI3_BeginPattern")), (false, false), "{what}");
    }
}

/// A color given to a series that is drawn with a design is in the records, though none of its copies shows it: the
/// graph opens with the design and that color.
#[test]
fn a_series_paint_under_a_design_opens_with_the_graph() {
    use crate::ai_graph::sample;
    // The copies are red.
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let slot = vectorcraft_doc::SeriesPaint { fill: Some(green), stroke: Some(red()), stroke_width: Some(2.0), ..Default::default() };
    for case in ["vertically scaled columns", "markers"] {
        let (_, mut doc) = sample::kept().into_iter().find(|(what, _)| *what == case).unwrap();
        let graph = Arc::make_mut(&mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0]);
        let mut kept = slot.clone();
        if case == "markers" {
            // The lines that join the markers show the stroke.
            (kept.stroke, kept.stroke_width) = (None, None);
        }
        graph.extras_mut().graph.as_mut().unwrap().series_paints = vec![kept.clone()];
        let out = write(&doc);
        assert!(!out.warnings.iter().any(|w| w == SERIES_PAINT || w == GRAPHS), "{case}: {:?}", out.warnings);
        let read = crate::import(&out.bytes).unwrap().document;
        let graphs = sample::graphs(&read);
        assert_eq!(graphs.len(), 1, "{case}");
        let written = &sample::graphs(&doc)[0].0;
        assert_eq!((&graphs[0].0.series_columns, &graphs[0].0.series_markers), (&written.series_columns, &written.series_markers), "{case}");
        let read = &graphs[0].0.series_paints[0];
        assert_eq!((&read.fill, read.fill_overprint), (&kept.fill, false), "{case}");
        if case != "markers" {
            assert_eq!((&read.stroke, read.stroke_width), (&kept.stroke, kept.stroke_width), "{case}");
        }
    }
}

/// The reader reads 4,096 pattern definitions: a graph whose design would be one more is written as its
/// art, with the warning.
#[test]
fn a_graph_design_past_the_readers_pattern_count_is_written_as_art() {
    let (_, doc) = crate::ai_graph::sample::kept().into_iter().find(|(what, _)| *what == "vertically scaled columns").unwrap();
    for (defined, live) in [(crate::import::MAX_PATTERNS - 1, true), (crate::import::MAX_PATTERNS, false)] {
        let mut w = Writer::new(&doc, Affine::FLIP_Y, &LegacyAiOptions::default());
        w.design_definitions = (0..defined).map(|i| (format!("Design {i}"), String::new())).collect();
        assert!(w.layer(&doc.layers[0]), "{defined}");
        assert_eq!((w.body.contains("%_Gs"), !w.warnings.iter().any(|w| w == GRAPHS)), (live, live), "{defined}: {:?}", w.warnings);
        assert_eq!(w.design_definitions.len(), crate::import::MAX_PATTERNS, "{defined}");
    }
}

/// The format has no opacity: painted axis lines in a see-through group read back solid, so the graph keeps
/// its records, with the warning about transparency.
#[test]
fn a_graph_with_painted_axis_lines_in_a_see_through_group_opens_live() {
    use crate::ai_graph::sample;
    let doc = sample::faded_axes();
    let out = write(&doc);
    assert!(out.warnings.iter().any(|w| w == TRANSPARENCY), "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{:?}", out.warnings);
    let graphs = sample::graphs(&crate::import(&out.bytes).unwrap().document);
    assert_eq!(graphs.len(), 1);
    assert!(sample::same(&sample::graphs(&doc)[0].0, &graphs[0].0));
}

/// The reader counts a graph design's definition towards the objects it reads. With room for all of them
/// the graph is written with its records; with one fewer it is written as all of its art, with the
/// warning and without the definition.
#[test]
fn a_graph_design_past_the_readers_object_limit_is_written_as_art() {
    let (_, doc) = crate::ai_graph::sample::kept().into_iter().find(|(what, _)| *what == "vertically scaled columns").unwrap();
    let o = LegacyAiOptions::default();
    let all = export_legacy_ai(&doc, &o).unwrap();
    let read = crate::import::objects_read(&all.bytes).unwrap();
    for (max, live) in [(read, true), (read - 1, false)] {
        let out = export_within(&doc, &o, max).unwrap();
        let text = String::from_utf8_lossy(&out.bytes).into_owned();
        assert_eq!(!out.warnings.iter().any(|w| w == GRAPHS), live, "{max}: {:?}", out.warnings);
        assert_eq!((text.contains("%_Gs"), text.contains("%AI3_BeginPattern")), (live, live), "{max}");
        assert!(crate::import::objects_read(&out.bytes).unwrap() <= max, "{max}");
        let opened = crate::import(&out.bytes).unwrap();
        assert_eq!(crate::ai_graph::sample::graphs(&opened.document).len(), usize::from(live), "{max}");
        let paths = |d: &Document| {
            let mut count = 0;
            d.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Path { .. })));
            count
        };
        assert_eq!(paths(&opened.document), paths(&doc), "{max}: the graph's art is kept");
    }
}

/// The empty stroke of a series whose copies of its marker design no line joins is not left out: the file
/// opens with it.
#[test]
fn an_empty_line_between_marker_designs_is_kept() {
    use crate::ai_graph::sample;
    let (_, mut doc) = sample::kept().into_iter().find(|(what, _)| *what == "markers").unwrap();
    let graph = Arc::make_mut(&mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0]);
    for series in graph.children_mut().unwrap().iter_mut().filter(|c| c.extras().series_index.is_some()) {
        Arc::make_mut(series).children_mut().unwrap().retain(|c| matches!(c.kind, NodeKind::Group { .. }));
    }
    // East has values next to one another, and West has none.
    let written = vec![vectorcraft_doc::SeriesPaint { stroke: Some(Paint::None), ..Default::default() }, Default::default()];
    if let Some(spec) = graph.extras_mut().graph.as_mut() {
        spec.connect_points = true;
        spec.series_paints = written.clone();
    }
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == SERIES_PAINT || w == GRAPHS), "{:?}", out.warnings);
    let read = sample::graphs(&crate::import(&out.bytes).unwrap().document);
    assert_eq!(read[0].0.series_paints, written);
}

/// A graph written as its art, because a string of its design's definition would be too long, takes none
/// of the copies a file's graphs may draw: a graph after it is still written live.
#[test]
fn a_graph_written_as_its_art_takes_no_copies() {
    let out = write(&crate::ai_graph::sample::refused_before_a_kept_graph());
    assert_eq!(String::from_utf8_lossy(&out.bytes).matches("%_Gs").count(), 1, "{:?}", out.warnings);
}

/// A graph inside a group is written with its records too, and opens on its own group.
#[test]
fn a_graph_in_a_group_is_written_with_its_records() {
    use crate::ai_graph::sample;
    let mut doc = Document::new(400.0, 300.0);
    let graph = sample::graph(&mut doc, sample::spec(vectorcraft_doc::GraphKind::Column));
    let frame = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), red(), Paint::None);
    let outer = Node::group(doc.alloc_id(), vec![Arc::new(frame), Arc::new(graph)]);
    let l = doc.layers[0].id;
    doc.insert(Some(l), 0, outer).unwrap();
    let out = write(&doc);
    assert!(!out.warnings.iter().any(|w| w == GRAPHS), "{:?}", out.warnings);
    let read = crate::import(&out.bytes).unwrap();
    let graphs = sample::graphs(&read.document);
    assert_eq!(graphs.len(), 1, "{:?}", read.warnings);
    assert!(sample::same(&sample::graphs(&doc)[0].0, &graphs[0].0));
    let layer = children(&read.document.layers[0]);
    assert!(layer[0].extras().graph.is_none() && layer[0].children().is_some_and(|c| c.len() == 2), "{layer:#?}");
}

/// A graph whose records wouldn't read back as it is is written as its art, without records, with
/// the warning, and opens as that art.
#[test]
fn graphs_the_records_cant_keep_are_written_as_their_art() {
    use crate::ai_graph::sample;
    for (what, doc) in sample::unkept() {
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(out.warnings.iter().any(|w| w == GRAPHS), "{what}: {:?}", out.warnings);
        let text = String::from_utf8_lossy(&out.bytes).into_owned();
        assert!(!text.contains("%_Gs") && !text.contains(" Go\n") && !text.contains("%_GS"), "{what}: {text}");
        let read = crate::import(&out.bytes).unwrap();
        assert!(sample::graphs(&read.document).is_empty(), "{what}");
        let paths = |d: &Document| {
            let mut count = 0;
            d.walk(|n| count += usize::from(matches!(n.kind, NodeKind::Path { .. })));
            count
        };
        assert_eq!(paths(&read.document), paths(&doc), "{what}: the graph's art is kept");
    }
}

/// A colorized image mask run as the program that prints it (as a PostScript printer, or a file
/// placed in another, reads it) comes in colorized as it went out: the program paints it with
/// `imagemask` in its color, and the PostScript reader brings that in as a grayscale image
/// colorized by the color, with the overprint, not as an RGBA image in the color's display RGB.
/// The program paints a spot color in its CMYK equivalent (`x`), as it fills a path in one, so
/// that is the color that comes in.
#[test]
fn a_colorized_image_mask_run_as_its_program_keeps_its_color() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.5, 1.0, 0.0), swatch: Some("Spot Test".into()), tint: 1.0 };
    for (paint, overprint) in [(Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)), false), (spot.clone(), true)] {
        let mut doc = Document::new(200.0, 100.0);
        doc.layers.clear();
        doc.swatches.push(vectorcraft_color::Swatch {
            name: "Spot Test".into(),
            paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)),
            global: true,
            spot: true,
        });
        let layer = doc.add_layer(Some("Art"));
        let mask: Vec<u8> = "1001011001101001".bytes().map(|b| if b == b'1' { 0 } else { 255 }).collect();
        let mut bitmap = colorized_image(&mut doc, (8, 2), mask.clone(), &paint, (10.0, 10.0));
        bitmap.extras_mut().colorize_overprint = overprint;
        doc.insert(Some(layer), usize::MAX, bitmap).unwrap();
        let out = write(&doc);
        let page = crate::import_with(&out.bytes, false).unwrap();
        assert!(!page.preview && page.warnings.is_empty(), "{:?}", page.warnings);
        let mut found = vec![];
        page.document.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((
                    page.document.image_blob(im).and_then(ImageBlob::gray_source).is_some(),
                    n.extras().colorize.as_deref().cloned(),
                    n.colorize_overprints(),
                ));
            }
        });
        assert_eq!(found, [(true, Some(Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0))), overprint)]);
    }
}

/// An earlier even-odd path cannot change the fill rule of an inline painted type frame.
#[test]
fn type_path_review_inline_fill_resets_inherited_rule() {
    let mut doc = typed();
    let area = texts(&doc)[1].0.id;
    paint_type_path(&mut doc, area, Appearance::basic(red(), Paint::None, 0.0));
    let layer = doc.layers[0].id;
    let mut earlier = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(red(), Paint::None, 0.0));
    let NodeKind::Path { rule, .. } = &mut earlier.kind else { panic!("the preceding artwork is a path") };
    *rule = FillRule::EvenOdd;
    doc.insert(Some(layer), 0, earlier).unwrap();
    let output = String::from_utf8(write(&doc).bytes).unwrap();
    let frame = output.split("1 To\n").nth(1).unwrap().split("TP\n").next().unwrap();
    assert!(output.contains("1 XR"));
    assert!(frame.contains("0 XR"), "{frame}");
    assert!(frame.contains("\nf\n"));
}

/// Direct legacy export expands frame geometry effects and leaves editable type unpainted once.
#[test]
fn type_path_review_legacy_export_expands_frame_effects() {
    let mut doc = typed();
    let area = texts(&doc)[1].0.id;
    let original = doc.node(area).unwrap().type_path_shape();
    assert!(original.is_none());
    let mut ap = Appearance::basic(red(), Paint::None, 0.0);
    ap.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 12}), visible: true });
    paint_type_path(&mut doc, area, ap);
    let frame = doc.node(area).unwrap().type_path_shape().unwrap().geometric_bounds().unwrap();
    let back = crate::import(&write(&doc).bytes).unwrap().document;
    let mut red_bounds = None;
    for layer in &back.layers {
        layer.walk(&mut |n| {
            if n.path_data().is_some() && rgb_of(&n.appearance.fill_paint()) == Some([1.0, 0.0, 0.0]) {
                red_bounds = craft_geom::union_opt(red_bounds, n.geometric_bounds());
            }
        });
    }
    assert!(red_bounds.unwrap().width() > frame.width());
    assert!(texts(&back)[1].1.type_path_paint.is_none());
}

/// Source alpha is scanned once per warped source, including after a failed source.
#[test]
fn opaque_warped_images_cache_alpha_and_reset_for_the_next_source() {
    // GUARDS: each opaque warped piece rescanned all source pixels for transparency.
    let mut doc = Document::new(400.0, 200.0);
    let layer = doc.layers[0].id;
    let paint = Paint::solid(Color::gray(1.0));
    for (index, alpha) in [255, 96, 255].into_iter().enumerate() {
        let mut photo = colorized_image(&mut doc, (16, 16), vec![0; 256], &paint, (10.0, 10.0));
        photo.extras_mut().colorize_opaque = true;
        if let NodeKind::Image(im) = &mut photo.kind {
            im.key = format!("source-{index}");
        }
        let NodeKind::Image(im) = &photo.kind else { panic!("image") };
        let mut png = vec![];
        image::GrayAlphaImage::from_raw(16, 16, [0, alpha].repeat(256))
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        doc.images.insert(im.key.clone(), ImageBlob::png(png));
        let warped = vectorcraft_doc::live::mesh_warp_image(&photo, im, &|p| p, 4, false, false);
        doc.insert(Some(layer), usize::MAX, warped).unwrap();
        if alpha == 96 {
            let broken = colorized_image(&mut doc, (2, 1), vec![0, 255], &paint, (200.0, 10.0));
            let NodeKind::Image(im) = &broken.kind else { panic!("image") };
            doc.images.insert(im.key.clone(), ImageBlob::png(vec![1, 2, 3]));
            doc.insert(Some(layer), usize::MAX, broken).unwrap();
        }
    }
    super::writer::ALPHA_RUNS.with(|n| n.set(0));
    let out = write(&doc);
    assert_eq!(super::writer::ALPHA_RUNS.with(std::cell::Cell::get), 3, "one scan per consecutive source");
    assert_eq!(out.warnings, [IMAGE_ALPHA, UNDECODED], "the broken source is reported and later sources still export");
    assert!(rasters(std::str::from_utf8(&out.bytes).unwrap()).len() > 3, "each source has multiple pieces");
}

/// Flattening an opaque tint over white matches explicit RGB pixels of that tint and alpha.
#[test]
fn opaque_tint_alpha_flattens_after_rgb_conversion() {
    // GUARDS: multiplying darkness by alpha before conversion changes nonlinear tint colors.
    let color = Color::cmyk(0.5, 0.0, 0.0, 0.5);
    let samples = |doc: &Document| {
        let text = String::from_utf8(write(doc).bytes).unwrap();
        let images = rasters(&text);
        assert_eq!(images.len(), 1);
        let hex: String = images[0].iter().filter_map(|l| l.strip_prefix('%')).filter(|l| l.bytes().all(|b| b.is_ascii_hexdigit())).collect();
        hex.as_bytes().as_chunks::<2>().0.iter().map(|s| u8::from_str_radix(std::str::from_utf8(s).unwrap(), 16).unwrap()).collect::<Vec<_>>()
    };
    for alpha in [0, 96, 255] {
        let mut doc = Document::new(200.0, 100.0);
        let mut node = colorized_image(&mut doc, (2, 1), vec![0, 128], &Paint::solid(color), (10.0, 10.0));
        let NodeKind::Image(im) = &node.kind else { panic!("image") };
        let key = im.key.clone();
        let mut png = Vec::new();
        image::GrayAlphaImage::from_raw(2, 1, vec![0, alpha, 128, alpha])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        doc.images.insert(key.clone(), ImageBlob::png(png));
        node.extras_mut().colorize_opaque = true;
        let id = node.id;
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let actual = samples(&doc);
        let rgba: Vec<_> = [255u8, 127]
            .into_iter()
            .flat_map(|dark| {
                let [r, g, b] = color.tinted(f32::from(dark) / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                [r, g, b, alpha]
            })
            .collect();
        let mut png = Vec::new();
        image::RgbaImage::from_raw(2, 1, rgba).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        doc.images.insert(key, ImageBlob::png(png));
        doc.node_mut(id).unwrap().extras_mut().colorize = None;
        let expected = samples(&doc);
        assert_eq!(actual.len(), 6);
        assert_eq!(actual, expected, "alpha {alpha}: tint pixels must flatten like explicit color pixels");
    }
}

/// The strokes of a frame whose effects are applied stay strokes and keep their overprint.
#[test]
fn review6_baked_frame_preserves_printing() {
    for overprint in [false, true] {
        let mut doc = typed();
        let id = texts(&doc)[1].0.id;
        let mut ap = Appearance::basic(Paint::None, red(), 3.0);
        ap.stroke_mut().unwrap().overprint = overprint;
        ap.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true });
        paint_type_path(&mut doc, id, ap);
        doc.node_mut(id).unwrap().locked = true;
        let out = write_with(&doc, LegacyAiOptions { outline_text: true, ..LegacyAiOptions::default() });
        let text = String::from_utf8(out.bytes).unwrap();
        assert!(text.contains(&format!("\n{} R\n", u8::from(overprint))), "the frame's stroke keeps its overprint");
    }
}

/// Fallback frame artwork preserves the effective lock before the following editable text.
#[test]
fn review6_baked_frame_preserves_lock() {
    for locked in [false, true] {
        let mut doc = typed();
        let id = texts(&doc)[1].0.id;
        let mut ap = Appearance::basic(red(), Paint::None, 0.0);
        ap.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true });
        paint_type_path(&mut doc, id, ap);
        doc.node_mut(id).unwrap().locked = locked;
        let back = crate::import(&write(&doc).bytes).unwrap().document;
        assert_eq!(texts(&back)[1].0.locked, locked);
    }
}

/// A pattern fill or stroke that needs more tiles than a fill places is written as the shape filled
/// with its art's color, with a warning, instead of as an empty clipping group.
#[test]
fn a_pattern_of_too_many_tiles_is_written_as_one_color() {
    let tiled = Paint::Pattern { pattern: "Dots".into(), xf: Affine::scale(1e-3) };
    // The brush isn't in the document, so its stroke is a plain red line.
    let cases = [(tiled.clone(), Paint::None, None), (Paint::None, tiled.clone(), None), (tiled, Paint::None, Some("Missing"))];
    for (fill, stroke, brush) in cases {
        let mut doc = Document::new(200.0, 100.0);
        let (inside, line) = if brush.is_some() { (Paint::None, red()) } else { (red(), Paint::None) };
        let mut dot = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), inside, line);
        dot.appearance.items.iter_mut().for_each(|i| {
            if let vectorcraft_doc::AppearanceItem::Stroke(s) = i {
                s.brush = brush.map(Into::into);
            }
        });
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(dot)]));
        let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), fill, stroke);
        doc.insert(doc.default_layer(), 0, n).unwrap();
        // Not [`write`]: the canvas draws the pattern, not the color that stands in for it.
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(out.warnings.iter().any(|w| w == crate::scene::PATTERN_TILES), "{:?}", out.warnings);
        let back = crate::import(&out.bytes).unwrap().document;
        let mut fills = vec![];
        back.walk(|n| {
            if matches!(n.kind, NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. }) {
                fills.extend(n.appearance.fill().and_then(|f| f.paint.color()));
            }
        });
        assert!(!fills.is_empty() && fills.iter().all(|c| *c == Color::rgb(1.0, 0.0, 0.0)), "{fills:?}");
    }
}

/// A pattern fill whose tiles hold more objects and points than the file has left is written as the
/// shape filled with its art's color, with a warning, and one that just fits keeps its tiles. The
/// fills in the tiles take from the same room as their tiles are written.
#[test]
fn a_pattern_with_too_much_in_its_tiles_is_written_as_one_color() {
    let run = |nested: bool, limit: usize| {
        let mut doc = Document::new(200.0, 100.0);
        let named = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let dot = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None);
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(dot)]));
        let square = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), if nested { named("Dots") } else { red() }, Paint::None);
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Squares", vec![Arc::new(square)]));
        let n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), named("Squares"), Paint::None);
        doc.insert(doc.default_layer(), 0, n).unwrap();
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        w.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
        assert!(doc.layers.iter().any(|l| w.layer(l)));
        (w.body.lines().filter(|l| *l == "f").count(), w.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED))
    };
    // Thirty-six tiles of a square: the tile, the object and its four points.
    assert_eq!(run(false, 216), (36, false));
    assert_eq!(run(false, 215), (1, true));
    // Each of the thirty-six tiles holds four more tiles of a square.
    assert_eq!(run(true, 216 + 36 * 24), (36 * 4, false));
    assert_eq!(run(true, 216 + 10 * 24), (10 * 4 + 26, true), "the first ten squares keep their tiles");
    assert_eq!(run(true, 215), (1, true));
}

/// A line in a pattern's tile with more dashes and gaps than a file can list is written as a shape for
/// each dash, and they count toward what the tiles may hold. Dashes that repeat a short list don't.
#[test]
fn dashes_a_file_cannot_list_count_toward_the_tiles_limit() {
    let page = Rect::new(20.0, 20.0, 80.0, 80.0);
    // Eight dashes and gaps in 5 points: about seven dashes along the 8 points of the line.
    for (dashes, shapes_cut) in [(vec![1.0, 0.5, 0.75, 0.5, 0.5, 0.5, 0.75, 0.5], 7), (vec![1.0; 8], 0)] {
        let mut doc = Document::new(200.0, 100.0);
        let mut line = shape(&mut doc, shapes::line(Point::new(1.0, 5.0), Point::new(9.0, 5.0)), Paint::None, red());
        line.appearance.stroke_mut().unwrap().dash = Some(vectorcraft_doc::Dash { pattern: dashes, offset: 0.0, align_corners: false });
        let def =
            vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..vectorcraft_doc::PatternDef::new("Lines", vec![Arc::new(line)]) };
        // The tile, the line, its two points and four for each shape.
        let room = def.offsets_placed(Affine::IDENTITY, page).len() * (4 + 4 * shapes_cut);
        doc.patterns.push(def);
        let lines = Paint::Pattern { pattern: "Lines".into(), xf: Affine::IDENTITY };
        let n = shape(&mut doc, shapes::rectangle(page), lines, Paint::None);
        doc.insert(doc.default_layer(), 0, n).unwrap();
        let flat = |limit: usize| {
            let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
            w.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
            assert!(doc.layers.iter().any(|l| w.layer(l)));
            w.warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED)
        };
        assert_eq!([flat(room), flat(room - 1)], [false, true], "{shapes_cut} shapes a line");
    }
}

/// Type in a pattern's tile counts by its text where a text object holds it, and with the outlines it
/// is written as where a turned character keeps it from being one. A frame of threaded type that starts with
/// a repeat mark is written with the character the mark is drawn as, and so as outlines where the Japanese
/// encoding lacks that character (髙).
#[test]
fn type_written_as_outlines_counts_toward_the_tiles_limit() {
    use vectorcraft_doc::{CharStyle, TextObject};
    let family = "Tiletest Mincho";
    let font = vectorcraft_text::test_fonts::one_glyph_font(family, "TiletestMincho-Regular", "々髙橋ア").unwrap();
    vectorcraft_text::FontDb::global().add_font(font);
    let typed = |text: &str, style: CharStyle| TextObject::point(Point::new(1.0, 9.0), text, CharStyle { fill: red(), ..style });
    let turned = |rotation: f64| typed("gab", CharStyle { rotation, ..Default::default() });
    let repeated = |lead: char| {
        let mut frame = typed("々ア", CharStyle { font_family: family.into(), ..Default::default() });
        frame.para.kurikaeshi_moji_shori = true;
        (frame.first_para_continues, frame.first_para_lead) = (true, Some(lead));
        frame
    };
    let rows = [("level", turned(0.0), false), ("turned", turned(30.0), true), ("as 橋", repeated('橋'), false), ("as 髙", repeated('髙'), true)];
    for (what, text, as_outlines) in rows {
        let mut doc = Document::new(200.0, 100.0);
        // The tile, the type and the bytes of its text.
        let size = 2 + text.plain_text().len();
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let def =
            vectorcraft_doc::PatternDef { tile: Rect::new(0.0, 0.0, 30.0, 30.0), ..vectorcraft_doc::PatternDef::new("Type", vec![Arc::new(text)]) };
        let page = Rect::new(20.0, 20.0, 80.0, 80.0);
        let room = def.offsets_placed(Affine::IDENTITY, page).len() * size;
        doc.patterns.push(def);
        let n = shape(&mut doc, shapes::rectangle(page), Paint::Pattern { pattern: "Type".into(), xf: Affine::IDENTITY }, Paint::None);
        doc.insert(doc.default_layer(), 0, n).unwrap();
        // Whether the tiles hold more than `limit`, and whether the type in them is written as outlines.
        let written = |limit: usize| {
            let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
            w.tile_work = vectorcraft_effects::TileWork::with_limit(limit);
            assert!(doc.layers.iter().any(|l| w.layer(l)));
            let warned = |what: &str| w.warnings.iter().any(|w| w == what);
            (warned(vectorcraft_effects::TILES_TOO_DETAILED), warned(TYPE) || warned(ROTATED_TYPE))
        };
        assert_eq!((written(room).0, written(100 * room)), (as_outlines, (false, as_outlines)), "{what}");
    }
}

/// The symbols and pattern tiles that a placed document's art uses are in that document, and the file
/// holds them as their art.
#[test]
fn a_placed_documents_symbols_and_tiles_are_written() {
    use vectorcraft_doc::placed_document::{PlacedDocument, prime};
    let frame = Rect::new(0.0, 0.0, 200.0, 100.0);
    let mut linked = Document::new(200.0, 100.0);
    let cyan = shape(&mut linked, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None);
    linked.patterns.push(vectorcraft_doc::PatternDef::new("Cyan", vec![Arc::new(cyan)]));
    let disc = shape(&mut linked, shapes::rectangle(Rect::new(120.0, 20.0, 180.0, 80.0)), red(), Paint::None);
    linked.symbols.push(vectorcraft_doc::Symbol { name: "Red".into(), art: Arc::new(disc), dynamic: false });
    let tiled =
        shape(&mut linked, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), vectorcraft_doc::pattern::pattern_paint("Cyan"), Paint::None);
    let shown = Node::new(linked.alloc_id(), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Affine::IDENTITY });
    let art = Node::group(linked.alloc_id(), vec![Arc::new(tiled), Arc::new(shown)]);
    let placed = PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("tiles.vectorcraft"),
        key: "legacy-ai-tiles-and-symbols".into(),
        bounding: false,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![48]);
    prime(&placed, blob.bytes.clone(), (linked, art, frame));
    let mut d = Document::new(200.0, 100.0);
    d.images.insert(placed.key.clone(), blob);
    let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    d.insert(d.default_layer(), 0, node).unwrap();
    let mut fills = vec![];
    crate::import(&write(&d).bytes).unwrap().document.walk(|n| {
        if matches!(n.kind, NodeKind::Path { clipping: false, .. })
            && let Some(color) = n.appearance.fill().and_then(|f| f.paint.color())
            && !fills.contains(&color)
        {
            fills.push(color);
        }
    });
    assert_eq!(fills, [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0)], "the tiles, then the symbol");
}

/// The first and last columns of `doc`, 200 × 100, that are red halfway down.
fn red_columns(doc: &Document) -> Option<(u32, u32)> {
    let img = vectorcraft_testkit::raster::render_region(doc, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0);
    let red: Vec<u32> = (0..200).filter(|&x| vectorcraft_testkit::raster::channel_diff(img.pixel(x, 50), [255, 0, 0, 255]) < 24).collect();
    Some((*red.first()?, *red.last()?))
}

/// A 200 by 100 pt rectangle filled with a new pattern `name` that has `art` in a tile of that size.
fn tiled(doc: &mut Document, name: &str, art: Node) -> Node {
    let page = Rect::new(0.0, 0.0, 200.0, 100.0);
    doc.patterns.push(vectorcraft_doc::PatternDef { tile: page, ..vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]) });
    shape(doc, shapes::rectangle(page), vectorcraft_doc::pattern::pattern_paint(name), Paint::None)
}

/// A visible effect.
fn effect(id: &str, params: serde_json::Value) -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: id.into(), params, visible: true }
}

/// A Repeater that fills a square 70 points wide, 15 points from the left, with red copies side by
/// side. With `distorted`, the boundary's Transform effect moves them 40 points to the right.
fn repeater(doc: &mut Document, distorted: bool) -> Node {
    let boundary = shape(doc, shapes::rectangle(Rect::new(15.0, 15.0, 85.0, 85.0)), Paint::None, Paint::None);
    let dot = shape(doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(dot)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.space_x, grid.space_y) = (0.0, 0.0);
    grid.distorted = distorted;
    let effects = vec![effect("distort.transform", serde_json::json!({"moveH": 40}))];
    grid.boundary_distortion = distorted.then(|| Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
    Node::new(doc.alloc_id(), NodeKind::Repeat(spec))
}

/// A distorted Repeater's copies are written where its boundary's effects put them, in every layer the
/// file holds and in a symbol. The layers keep how they show and print, and the file still says that
/// live objects are written as their art.
#[test]
fn a_distorted_repeater_is_written_with_its_distortion() {
    for place in ["a layer", "a template layer", "a template sublayer", "a hidden layer", "a symbol", "a layer in a symbol"] {
        let file = |distorted: bool| {
            let mut doc = Document::new(200.0, 100.0);
            let mut art = repeater(&mut doc, distorted);
            let mut layer = doc.layers[0].id;
            if place == "a template sublayer" {
                let sublayer = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
                let id = sublayer.id;
                doc.insert(Some(layer), 0, sublayer).unwrap();
                layer = id;
            }
            if place == "a layer in a symbol" {
                let mut template = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
                if let NodeKind::Layer { template, children, .. } = &mut template.kind {
                    (*template, *children) = (true, vec![Arc::new(art)]);
                }
                art = Node::group(doc.alloc_id(), vec![Arc::new(template)]);
            }
            if place.ends_with("a symbol") {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copies".into(), art: Arc::new(art) });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Copies".into(), xf: Affine::IDENTITY });
            }
            // Hidden itself too: a hidden layer is written with its hidden objects, also when others are left out.
            art.visible = place != "a hidden layer";
            doc.insert(Some(layer), 0, art).unwrap();
            let holder = doc.node_mut(layer).unwrap();
            holder.visible = place != "a hidden layer";
            if let NodeKind::Layer { template, .. } = &mut holder.kind {
                *template = place.contains("template");
            }
            export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap()
        };
        let (plain, moved) = (file(false), file(true));
        let columns = |out: &LegacyAiOutput| {
            let mut read = crate::import(&out.bytes).unwrap().document;
            for layer in &mut read.layers {
                let layer = Arc::make_mut(layer);
                layer.visible = true;
                if let NodeKind::Layer { template, .. } = &mut layer.kind {
                    *template = false;
                }
            }
            red_columns(&read)
        };
        let (left, right) = columns(&plain).unwrap();
        assert_eq!(columns(&moved), Some((left + 40, right + 40)), "{place}");
        let layers = |out: &LegacyAiOutput| -> Vec<String> {
            String::from_utf8_lossy(&out.bytes).lines().filter(|l| l.ends_with(" Lb")).map(str::to_owned).collect()
        };
        assert_eq!(layers(&moved), layers(&plain), "{place}");
        for out in [&plain, &moved] {
            assert!(out.warnings.iter().any(|w| w == LIVE), "{place}: {:?}", out.warnings);
            assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED), "{place}: {:?}", out.warnings);
        }
    }
}

/// Crop Marks on an undistorted Repeater's boundary preserve its exported copies.
#[test]
fn a_repeater_boundary_with_crop_marks_keeps_its_copies() {
    let exported_columns = |marked| {
        let mut doc = Document::new(200.0, 100.0);
        let mut art = repeater(&mut doc, false);
        let boundary = Arc::make_mut(art.children_mut().unwrap().last_mut().unwrap());
        boundary.appearance = Appearance::default_art().into();
        if marked {
            boundary.appearance.effects.push(effect("cropMarks", serde_json::json!({})));
        }
        doc.insert(doc.default_layer(), 0, art).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        red_columns(&crate::import(&out.bytes).unwrap().document)
    };
    let plain = exported_columns(false);
    assert!(plain.is_some());
    assert_eq!(exported_columns(true), plain);
}

/// Template copies of an unnamed symbol instance survive baking its definition.
#[test]
fn a_template_repeater_keeps_copies_of_an_unnamed_symbol_instance() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};

    for in_symbol in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let mut tile = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        tile.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 20})));
        doc.symbols.push(Symbol { name: "Tile".into(), art: Arc::new(tile), dynamic: false });
        let source = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile".into(), xf: Affine::IDENTITY });
        let boundary = shape(&mut doc, shapes::rectangle(Rect::new(15.0, 15.0, 85.0, 85.0)), Paint::None, Paint::None);
        let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.geometry = RepeaterGeometry::Template;
        grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 10.0, 10.0) }]).map(Box::new);
        assert!(spec.instances(Some(&doc)) > 1);

        let mut art = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        if in_symbol {
            doc.symbols.push(Symbol { name: "Copies".into(), art: Arc::new(art), dynamic: false });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Copies".into(), xf: Affine::IDENTITY });
        }
        doc.insert(doc.default_layer(), 0, art).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let back = crate::import(&out.bytes).unwrap().document;
        assert!(red_columns(&back).is_some_and(|(left, right)| right - left > 20), "in a symbol: {in_symbol}");
    }
}

/// The smallest allowance that `fits`, up to that of a few Repeaters.
fn least_room(fits: impl Fn(usize) -> bool) -> usize {
    let (mut short, mut room) = (0, 1 << 15);
    assert!(!fits(short) && fits(room));
    while room - short > 1 {
        let middle = usize::midpoint(short, room);
        *(if fits(middle) { &mut room } else { &mut short }) = middle;
    }
    room
}

/// A hidden distorted Repeater that the file leaves out takes nothing from what the shown one may
/// generate, also when hidden art elsewhere is written. A Repeater in a group or layer at 0% opacity
/// also takes nothing. A Repeater that the file holds uses the allowance.
#[test]
fn a_repeater_left_out_takes_nothing_from_the_allowance() {
    // `hidden`: the hidden-object setting and where the Repeater below the shown one is.
    // `None` without it.
    let kept = |hidden: Option<(HiddenObjects, &str)>, limit: usize| {
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let off = doc.add_layer(Some("Off"));
        doc.node_mut(off).unwrap().visible = false;
        if let Some((_, place)) = hidden {
            let mut below = repeater(&mut doc, true);
            below.visible = false;
            if place == "a group with an effect" {
                below = Node::group(doc.alloc_id(), vec![Arc::new(below)]);
                let mut off = effect("distort.transform", serde_json::json!({"moveH": 5}));
                off.visible = false;
                below.appearance.effects.push(off);
            }
            if place == "a symbol" {
                let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(below)]));
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Hidden copies".into(), art });
                below = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Hidden copies".into(), xf: Affine::IDENTITY });
            }
            if place == "a group at 0% opacity" {
                below.visible = true;
                below = Node::group(doc.alloc_id(), vec![Arc::new(below)]);
                below.opacity = 0.0;
            }
            let parent = if place == "a layer at 0% opacity" {
                below.visible = true;
                let transparent = doc.add_layer(Some("Transparent"));
                doc.node_mut(transparent).unwrap().opacity = 0.0;
                transparent
            } else {
                layer
            };
            doc.insert(Some(parent), usize::MAX, below).unwrap();
        }
        let shown = repeater(&mut doc, true);
        doc.insert(Some(layer), usize::MAX, shown).unwrap();
        let options = LegacyAiOptions { hidden: hidden.map_or(HiddenObjects::Omit, |(to, _)| to), ..LegacyAiOptions::default() };
        let out = vectorcraft_effects::with_repeater_allowance(limit, || export_legacy_ai(&doc, &options)).unwrap();
        !out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED)
    };
    let room = least_room(|limit| kept(None, limit));
    for place in ["a layer", "a group with an effect", "a symbol"] {
        assert!(kept(Some((HiddenObjects::Omit, place)), room), "the hidden Repeater is left out of {place}");
        assert!(!kept(Some((HiddenObjects::Layer, place)), room), "the file holds both, one in {place}");
    }
    assert!(kept(Some((HiddenObjects::Layer, "a group at 0% opacity")), room));
    assert!(kept(Some((HiddenObjects::Layer, "a layer at 0% opacity")), room));
}

/// A symbol root at 0% opacity leaves the Repeater allowance available for visible art.
#[test]
fn a_transparent_symbol_root_takes_nothing_from_the_repeater_allowance() {
    let fits = |with_symbol, limit| {
        let mut doc = Document::new(200.0, 100.0);
        if with_symbol {
            let copies = repeater(&mut doc, true);
            let mut root = Node::group(doc.alloc_id(), vec![Arc::new(copies)]);
            root.opacity = 0.0;
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Transparent".into(), art: Arc::new(root) });
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Transparent".into(), xf: Affine::IDENTITY });
            doc.insert(doc.default_layer(), 0, instance).unwrap();
        }
        let copies = repeater(&mut doc, true);
        doc.insert(doc.default_layer(), usize::MAX, copies).unwrap();
        let out = vectorcraft_effects::with_repeater_allowance(limit, || export_legacy_ai(&doc, &LegacyAiOptions::default())).unwrap();
        !out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED)
    };
    let room = least_room(|limit| fits(false, limit));
    assert!(fits(true, room));
}

/// A group with its own fill keeps the member geometry it can paint.
#[test]
fn a_painted_group_keeps_its_zero_opacity_member() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let mut member = shape(&mut doc, square, red(), Paint::None);
    member.opacity = 0.0;
    member.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
    group.appearance.set_fill(red());
    assert!(without_unwritten_bakes(&group, false, &doc.symbol_boxes().quick()).is_none());
}

/// An instance can make a transparent symbol member visible before its effect is baked.
#[test]
fn an_opacity_override_keeps_a_symbol_members_paint() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let mut member = shape(&mut doc, square, red(), Paint::None);
    member.opacity = 0.0;
    member.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
    let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(member)]));
    doc.symbols.push(Symbol { dynamic: true, name: "Mark".into(), art });
    let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    instance.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(1.0), ..Default::default() }];
    doc.insert(doc.default_layer(), 0, instance).unwrap();

    let baked = bake_written(&doc, HiddenObjects::Layer).doc.unwrap();
    let mut painted = false;
    baked.layers[0].walk(&mut |n| {
        painted |= n.opacity > 0.0 && matches!(n.kind, NodeKind::Path { .. }) && n.appearance.items.iter().any(vectorcraft_effects::paints);
    });
    assert!(painted);
}

/// Type with an effect is laid out by all of the art of a symbol in it, also when the file leaves out
/// the hidden objects of that symbol.
#[test]
fn hidden_objects_left_out_do_not_move_the_type_after_an_inline_graphic() {
    let width = |wide: bool, hidden: HiddenObjects| {
        let mut doc = Document::new(400.0, 100.0);
        let mut art = vec![Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None))];
        if wide {
            let mut far = shape(&mut doc, shapes::rectangle(Rect::new(50.0, 0.0, 60.0, 10.0)), red(), Paint::None);
            far.visible = false;
            art.push(Arc::new(far));
        }
        let art = Arc::new(Node::group(doc.alloc_id(), art));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art });
        let style = vectorcraft_doc::CharStyle { size: 20.0, fill: red(), ..Default::default() };
        let mut t = vectorcraft_doc::TextObject::point(Point::new(20.0, 50.0), "O", style.clone());
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Mark"), style.clone()));
        t.runs.push(vectorcraft_doc::TextRun::new("O", style));
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        text.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        doc.insert(doc.default_layer(), 0, text).unwrap();
        doc.resolve_inline_art();
        let baked = bake_written(&doc, hidden).doc.unwrap();
        baked.layers[0].visual_bounds().unwrap().width()
    };
    let shown = width(true, HiddenObjects::Layer);
    assert!(shown > width(false, HiddenObjects::Layer) + 1.0, "the hidden object widens the graphic: {shown}");
    assert!((width(true, HiddenObjects::Omit) - shown).abs() < 1e-6);
}

/// A distorted Repeater in a group whose clipping path has no outline is not in the file, so it takes
/// nothing from what the shown one may generate. With a clipping path that has one, it does.
#[test]
fn a_repeater_clipped_away_takes_nothing_from_the_allowance() {
    // `below`: whether the clipping path of the group below the shown Repeater has an outline, and
    // whether that group is in a symbol's art. `None` without the group.
    let kept = |below: Option<(bool, bool)>, limit: usize| {
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        if let Some((outlined, in_symbol)) = below {
            let mut clip = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::None, Paint::None);
            if !outlined {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(clip) });
                clip = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            }
            let clipped = repeater(&mut doc, true);
            let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
            if in_symbol {
                let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(group)]));
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped copies".into(), art });
                group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped copies".into(), xf: Affine::IDENTITY });
            }
            doc.insert(Some(layer), usize::MAX, group).unwrap();
        }
        let shown = repeater(&mut doc, true);
        doc.insert(Some(layer), usize::MAX, shown).unwrap();
        let out = vectorcraft_effects::with_repeater_allowance(limit, || export_legacy_ai(&doc, &LegacyAiOptions::default())).unwrap();
        !out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED)
    };
    let room = least_room(|limit| kept(None, limit));
    for in_symbol in [false, true] {
        assert!(kept(Some((false, in_symbol)), room), "the file holds one, in a symbol: {in_symbol}");
        assert!(!kept(Some((true, in_symbol)), room), "the file holds both, in a symbol: {in_symbol}");
    }
}

/// A Repeater draws no symbol from its boundary, which is only used as a path or compound path. One that
/// it repeats is drawn.
#[test]
fn a_symbol_in_an_unused_boundary_is_not_shown() {
    let mut doc = Document::new(100.0, 100.0);
    let art = Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None));
    for name in ["Repeated", "Boundary"] {
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: art.clone() });
    }
    let [repeated, boundary] = ["Repeated", "Boundary"]
        .map(|name| Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })));
    let spec = vectorcraft_doc::RepeatSpec::repeater(vec![repeated], boundary);
    let root = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(spec)));
    assert_eq!(symbols_shown(&doc, vec![&root], Some(false)), HashSet::from(["Repeated".to_owned()]));
}

/// The art of an opacity mask uses no allowance, as the file does not hold it. A mask that is on still
/// triggers a warning.
#[test]
fn a_repeater_symbol_in_an_opacity_mask_takes_nothing_from_the_shown_ones() {
    let mut doc = Document::new(100.0, 100.0);
    let art = Arc::new(repeater(&mut doc, true));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copies".into(), art });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Copies".into(), xf: Affine::IDENTITY });
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let member = shape(&mut doc, square, red(), Paint::None);
    for disabled in [false, true] {
        let mut mask = vectorcraft_doc::OpacityMask::new(instance.clone(), false);
        mask.disabled = disabled;
        let mut member = member.clone();
        member.extras_mut().mask = Some(Box::new(mask));
        let mut group = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(member)]));
        empty_masks(&mut group);
        let left = children(&group)[0].extras().mask.as_ref().unwrap();
        assert_eq!((left.disabled, left.art.count()), (disabled, 1), "the mask stays, without its art");
    }
    // Vector Halftone samples the masks of the objects in its group.
    let halftone = |doc: &mut Document, n: Node| {
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(n)]);
        group.appearance.effects.push(effect("addon.color.halftone", serde_json::json!({})));
        Arc::new(group)
    };
    let mut masked = member.clone();
    let mask = Node::group(doc.alloc_id(), vec![Arc::new(member.clone())]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false)));
    let mut group = halftone(&mut doc, masked);
    empty_masks(&mut group);
    assert_eq!(children(&group)[0].extras().mask.as_ref().unwrap().art.count(), 2, "the mask that the effect samples");
    // The effect also samples the symbols that such a mask or a pattern tile shows, but not its own mask.
    let mut masked = member.clone();
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(instance.clone(), false)));
    let mut tiled = member.clone();
    tiled.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::None, 0.0).into();
    let mut own = Node::clone(&halftone(&mut doc, member.clone()));
    own.extras_mut().mask = masked.extras().mask.clone();
    let [in_mask, in_tile] = [&masked, &tiled].map(|n| Node::clone(&halftone(&mut doc, n.clone())));
    for (what, n, want) in [
        ("no Vector Halftone", masked, false),
        ("the mask of a member", in_mask, true),
        ("a pattern tile", in_tile, true),
        ("the mask of the object with the effect", own, false),
    ] {
        let mut doc = doc.clone();
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Tiles", vec![Arc::new(instance.clone())]));
        doc.insert(doc.default_layer(), 0, n).unwrap();
        assert_eq!(symbols_sampled(&doc).contains("Copies"), want, "{what}");
    }
    let shown = repeater(&mut doc, true);
    // Also in a group whose effect can use its members, and in a symbol that such a group shows.
    for place in ["the layer", "a blurred group", "a symbol in a blurred group"] {
        let file = |masked: bool, limit| {
            let mut doc = doc.clone();
            let mut member = member.clone();
            if masked {
                member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(instance.clone(), false)));
            }
            if place == "a symbol in a blurred group" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(member) });
                member = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Masked".into(), xf: Affine::IDENTITY });
            }
            if place != "the layer" {
                member = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
                member.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2})));
            }
            doc.insert(doc.default_layer(), 0, member).unwrap();
            doc.insert(doc.default_layer(), 1, shown.clone()).unwrap();
            vectorcraft_effects::with_repeater_allowance(limit, || export_legacy_ai(&doc, &LegacyAiOptions::default())).unwrap()
        };
        let fits = |out: &LegacyAiOutput| !out.warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED);
        let room = least_room(|limit| fits(&file(false, limit)));
        let masked = file(true, room);
        assert!(fits(&masked), "in {place}");
        assert!(masked.warnings.iter().any(|w| w == TRANSPARENCY), "in {place}");
    }
}

/// Art that a symbol's clipping path hides at the size of the symbol is written for an instance whose
/// size gives that path an outline: two bars that an effect moves apart overlap at twice the size. The note on
/// the art is reported when the art is written.
#[test]
fn a_clipping_path_with_an_outline_only_in_a_scaled_instance_shows_its_art() {
    let columns = |scale: f64| {
        let mut doc = Document::new(200.0, 100.0);
        let bar = |doc: &mut Document, x: f64| shape(doc, shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 100.0)), Paint::None, Paint::None);
        let still = bar(&mut doc, 50.0);
        let mut moved = bar(&mut doc, 10.0);
        moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 80})));
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(still), Arc::new(moved)]);
        clip.extras_mut().clip_intersect = true;
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red(), Paint::None);
        art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 1})));
        art.edit_attrs(|a| a.note = "Cut twice".into());
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(group)]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art });
        let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::scale_non_uniform(scale, 1.0) });
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        (red_columns(&crate::import(&out.bytes).unwrap().document), out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES))
    };
    assert_eq!(columns(1.0), (None, false), "the bars are apart");
    assert_eq!(columns(2.0), (Some((100, 119)), true), "the bars overlap");
}

/// A Pathfinder effect takes in the art that a clipping path without an outline hides, in its group and in
/// the art of a symbol there. A note on that art is reported.
#[test]
fn a_pathfinder_effect_takes_in_art_that_a_clipping_path_hides() {
    for in_symbol in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let mark = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::None, Paint::None);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let clip = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut clipped = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 20.0, 40.0, 80.0)), red(), Paint::None);
        clipped.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10})));
        clipped.edit_attrs(|a| a.note = "Cut twice".into());
        let mut below = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true });
        if in_symbol {
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(below)]));
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art });
            below = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
        }
        let above = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 20.0, 90.0, 80.0)), red(), Paint::None);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(above)]);
        group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((20, 89)), "in a symbol: {in_symbol}");
        assert!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), "in a symbol: {in_symbol}: {:?}", out.warnings);
    }
}

/// Clipped members survive until template cleanup restores the outline of a compound shape.
#[test]
fn clipped_members_survive_template_cleanup() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let first = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut last = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0)), red(), Paint::None);
    last.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Intersect;
    let mut template = Node::layer(doc.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
    let NodeKind::Layer { template: is_template, children, .. } = &mut template.kind else { panic!("expected a layer") };
    *is_template = true;
    children.push(Arc::new(shape(&mut doc, square.clone(), red(), Paint::None)));
    let mut member = shape(&mut doc, square, red(), Paint::None);
    member.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
    let template = Arc::new(template);
    let mut sketched = Sketched::default();
    for in_symbol in [false, true] {
        let child = if in_symbol {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketch".into(), art: template.clone() });
            sketched.names.insert("Sketch".into());
            sketched.only.insert("Sketch".into(), vec![true]);
            Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketch".into(), xf: Affine::IDENTITY }))
        } else {
            template.clone()
        };
        let nested = Node::group(doc.alloc_id(), vec![child]);
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(first.clone()), Arc::new(nested), Arc::new(last.clone())]);
        clip.extras_mut().compound_shape = true;
        assert!(vectorcraft_effects::clip_outline(&clip).is_none());
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member.clone())], clip: true });
        for scales in [false, true] {
            assert!(without_unwritten_bakes(&group, scales, &doc.symbol_boxes().quick()).is_none(), "template in a symbol: {in_symbol}");
        }
        let mut group = Arc::new(group);
        clear_templates(&mut group, &sketched, false, LeftOut::from_file(false), &mut HashSet::new(), &mut || doc.alloc_id());
        assert!(vectorcraft_effects::clip_outline(&group.children().unwrap()[0]).is_some(), "template in a symbol: {in_symbol}");
    }
}

/// `doc` with the objects that have a red fill hidden.
fn without_red(doc: &Document) -> Document {
    fn hide(n: &mut Arc<Node>) {
        let n = Arc::make_mut(n);
        if matches!(n.appearance.fill_paint(), Paint::Solid { color, .. } if color == Color::rgb(1.0, 0.0, 0.0)) {
            n.visible = false;
        }
        n.children_mut().into_iter().flatten().for_each(hide);
    }
    let mut doc = doc.clone();
    doc.layers.iter_mut().for_each(hide);
    doc
}

/// A Pathfinder effect of a group leaves the hidden objects in it where `hiddenObjects` puts them: in
/// a hidden layer, visible in their places, or left out with a note. In a hidden layer they stay.
#[test]
fn a_pathfinder_effect_keeps_the_hidden_objects_in_its_group() {
    let modes = [HiddenObjects::Layer, HiddenObjects::Visible, HiddenObjects::Omit];
    for (hidden, place) in modes.into_iter().flat_map(|mode| ["a layer", "a hidden layer", "a symbol", "a tile"].map(|place| (mode, place))) {
        for (on_top, nested) in [(false, false), (true, false), (false, true), (true, true)] {
            let what = format!("{hidden:?}, {place}, on top: {on_top}, in a clipping group: {nested}");
            let mut doc = Document::new(200.0, 100.0);
            let layer = doc.layers[0].id;
            let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
            let mut below = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 20.0, 100.0, 80.0)), blue, Paint::None);
            below.visible = false;
            if nested {
                let clip = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 95.0, 100.0)), Paint::None, Paint::None);
                below = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(below)], clip: true });
            }
            let mut art = vec![Arc::new(below)];
            for (left, right) in [(20.0, 50.0), (40.0, 80.0)] {
                art.push(Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(left, 20.0, right, 80.0)), red(), Paint::None)));
            }
            if on_top && nested {
                // The united shape takes its look from the front object, so a square stays in front of the
                // clipping group, whose path has no paint.
                art.swap(0, 1);
            } else if on_top {
                art.reverse();
            }
            let mut group = Node::group(doc.alloc_id(), art);
            group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
            if place == "a symbol" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "United".into(), art: Arc::new(group) });
                group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
            } else if place == "a tile" {
                group = tiled(&mut doc, "United", group);
            }
            doc.insert(Some(layer), 0, group).unwrap();
            let in_hidden = place == "a hidden layer";
            doc.node_mut(layer).unwrap().visible = !in_hidden;
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
            assert!(!out.warnings.iter().any(|w| w == HIDDEN), "{what}: {:?}", out.warnings);
            let left_out = hidden == HiddenObjects::Omit && !in_hidden;
            assert_eq!(out.setting_notes.iter().any(|w| w == HIDDEN), left_out, "{what}: {:?}", out.setting_notes);
            let mut back = crate::import(&out.bytes).unwrap().document;
            let colored = |doc: &Document, x: u32, color: [u8; 4]| {
                let drawn = vectorcraft_testkit::raster::render_region(doc, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).pixel(x, 50);
                vectorcraft_testkit::raster::channel_diff(drawn, color) < 24
            };
            let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
            assert_eq!(colored(&back, 30, red), !in_hidden, "{what}: the united squares");
            // The clipping path of the group takes part in the operation, so the united shape can cover all
            // that the group shows.
            let alone = without_red(&back);
            assert_eq!(colored(&alone, 90, blue), hidden == HiddenObjects::Visible && !in_hidden, "{what}: the hidden square shows");
            for layer in &mut back.layers {
                Arc::make_mut(layer).visible = true;
            }
            let alone = without_red(&back);
            assert_eq!(colored(&alone, 90, blue), !left_out, "{what}: the file holds the hidden square");
            assert_eq!(colored(&alone, 97, blue), !left_out && !nested, "{what}: its clipping path");
            // In its place, or in a hidden layer above.
            let covers = !left_out && (on_top || (hidden == HiddenObjects::Layer && !in_hidden));
            assert_eq!(colored(&back, 70, blue), covers, "{what}: the hidden square covers the others");
        }
    }
}

/// A hidden rasterized operand stays inside its Pathfinder group when the export omits it.
#[test]
fn omitted_pathfinder_members_stay_in_the_operation_before_expansion() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let shown = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut off = shape(&mut doc, square, red(), Paint::None);
    off.visible = false;
    off.appearance.effects.push(effect("rasterize", serde_json::json!({})));
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
    group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    doc.insert(doc.default_layer(), 0, group).unwrap();
    let layer = doc.layers[0].clone();

    assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Omit), (false, true));
    assert!(Arc::ptr_eq(&doc.layers[0], &layer));
}

/// A Pathfinder group with a template layer in it stays as it is before the expansion. A hidden object
/// beside that layer is reported, and one in the layer is not.
#[test]
fn hidden_objects_in_a_template_layer_are_not_reported_before_expansion() {
    for in_template in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let shown = shape(&mut doc, square.clone(), red(), Paint::None);
        let mut inside = shape(&mut doc, square.clone(), red(), Paint::None);
        inside.visible = !in_template;
        let mut beside = shape(&mut doc, square, red(), Paint::None);
        beside.visible = in_template;
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(inside)]);
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(beside), Arc::new(sketch)]);
        group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        doc.insert(doc.default_layer(), 0, group).unwrap();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Layer), (!in_template, false), "in the template layer: {in_template}");
    }
}

/// A nested template keeps its hidden Pathfinder member beside its own operation.
#[test]
fn a_protected_pathfinder_group_prepares_its_nested_template() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
    off.visible = false;
    let off_id = off.id;
    let shown = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
    let sketch_id = sketch.id;
    let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
    (*template, *children) = (true, vec![Arc::new(off), Arc::new(shown)]);
    sketch.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    let nested = Node::group(doc.alloc_id(), vec![Arc::new(sketch)]);
    let nested_id = nested.id;
    let beside = Arc::new(shape(&mut doc, square, red(), Paint::None));
    let mut outer = Node::group(doc.alloc_id(), vec![beside.clone(), Arc::new(nested)]);
    outer.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    let outer_id = doc.insert(doc.default_layer(), 0, outer).unwrap();

    assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Visible), (false, false));
    let outer = &doc.layers[0].children().unwrap()[0];
    assert_eq!(outer.id, outer_id);
    assert!(vectorcraft_effects::cuts_members(outer));
    let [sibling, nested] = outer.children().unwrap().as_slice() else { panic!("expected the original members") };
    assert!(Arc::ptr_eq(sibling, &beside));
    assert_eq!(nested.id, nested_id);
    let holder = &nested.children().unwrap()[0];
    assert!(holder.is_template());
    let [hidden, art] = holder.children().unwrap().as_slice() else { panic!("expected hidden art beside the operation") };
    assert_eq!(hidden.id, off_id);
    assert!(!hidden.visible);
    assert_eq!(art.id, sketch_id);
    assert!(vectorcraft_effects::cuts_members(art));
}

/// Bitmaps, guides, empty paths and zero-opacity members leave a hidden member below the Pathfinder result.
#[test]
fn non_drawing_members_do_not_count_as_shown() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let mut transparent = shape(&mut doc, square.clone(), red(), Paint::None);
    transparent.opacity = 0.0;
    let nested = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut transparent_group = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
    transparent_group.opacity = 0.0;
    let mut guide = shape(&mut doc, square.clone(), red(), Paint::None);
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("expected a path") };
    *is_guide = true;
    let empty = shape(&mut doc, PathData::new(vec![]), red(), Paint::None);
    let bitmap = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "source".into(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
    off.visible = false;
    let off_id = off.id;
    let shown = shape(&mut doc, square, red(), Paint::None);
    let mut group = Node::group(
        doc.alloc_id(),
        vec![Arc::new(transparent), Arc::new(transparent_group), Arc::new(guide), Arc::new(empty), Arc::new(bitmap), Arc::new(off), Arc::new(shown)],
    );
    group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    let group_id = doc.insert(doc.default_layer(), 0, group).unwrap();

    keep_hidden_members(&mut doc, HiddenObjects::Visible);
    let holder = &doc.layers[0].children().unwrap()[0];
    let children = holder.children().unwrap();
    assert_eq!(children[0].id, off_id);
    assert_eq!(children[1].id, group_id);
}

/// Report hidden operands lost when a symbol instance expands as art.
#[test]
fn hidden_members_in_expanding_symbol_instances_are_reported() {
    for (on_instance, on_fill, on_group, cuts, adjusts, expands) in [
        (false, false, false, false, false, false),
        (true, false, false, false, false, true),
        (false, true, false, false, false, true),
        (false, false, true, false, false, false),
        (false, false, true, true, false, true),
        (false, false, false, false, true, true),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let shown = shape(&mut doc, square.clone(), red(), Paint::None);
        let mut off = shape(&mut doc, square, red(), Paint::None);
        off.visible = false;
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
        art.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        let art = Arc::new(art);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: art.clone() });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let transform = effect("distort.transform", serde_json::json!({"moveH": 10}));
        if on_instance {
            instance.appearance.effects.push(transform.clone());
        }
        if on_fill {
            instance.appearance.set_fill(red());
            instance.appearance.fill_mut().unwrap().effects.push(transform.clone());
        }
        if adjusts {
            instance.appearance.effects.push(effect("adjust.hueSaturation", serde_json::json!({"hue": 90})));
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
        if on_group {
            group.appearance.effects.push(transform);
        }
        if cuts {
            group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        }
        doc.insert(doc.default_layer(), 0, group).unwrap();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Visible), (expands, false));
        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Omit), (false, expands));
        Arc::make_mut(&mut doc.layers[0]).visible = false;
        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Omit), (expands, false));
        assert!(Arc::ptr_eq(&doc.symbols[0].art, &art));
    }
}

/// An Offset Path or a color adjustment of a group expands a symbol instance without effects in a group
/// inside it, so the hidden operand in its symbol is reported as lost. A Transform keeps the instance.
#[test]
fn hidden_members_in_instances_that_the_effects_around_them_expand_are_reported() {
    for (id, params, lost) in [
        ("path.offsetPath", serde_json::json!({"offset": 2}), true),
        ("adjust.hueSaturation", serde_json::json!({"hue": 90}), true),
        ("distort.transform", serde_json::json!({"moveH": 10}), false),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let shown = shape(&mut doc, square.clone(), red(), Paint::None);
        let mut off = shape(&mut doc, square, red(), Paint::None);
        off.visible = false;
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
        art.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let inner = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
        let mut around = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
        around.appearance.effects.push(effect(id, params));
        doc.insert(doc.default_layer(), 0, around).unwrap();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Visible), (lost, false), "{id}");
    }
}

/// Pathfinder reports hidden symbol art consumed in a layer or in another symbol.
#[test]
fn hidden_art_in_a_symbol_used_as_a_pathfinder_operand_is_reported() {
    for nested in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let shown = shape(&mut doc, square.clone(), red(), Paint::None);
        let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
        off.visible = false;
        let art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let other = shape(&mut doc, square, red(), Paint::None);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(instance), Arc::new(other)]);
        group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        if nested {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "United".into(), art: Arc::new(group) });
            group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
        }
        doc.insert(doc.default_layer(), 0, group).unwrap();

        for (hidden, warned, noted) in [(HiddenObjects::Layer, true, false), (HiddenObjects::Omit, false, true)] {
            if !nested {
                assert_eq!(keep_hidden_members(&mut doc.clone(), hidden), (warned, noted));
            }
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
            assert_eq!(out.warnings.iter().filter(|w| *w == HIDDEN).count(), usize::from(warned));
            assert_eq!(out.setting_notes.iter().filter(|w| *w == HIDDEN).count(), usize::from(noted));
        }
    }
}

/// A group of a red square and, to its right, a hidden blue one of 13 pt, with the effect `id`. The renderer
/// makes the dots of a Vector Halftone, as in the app.
fn with_hidden_square(doc: &mut Document, id: &str) -> Node {
    use vectorcraft_effects::addons::halftone;
    halftone::set_art(vectorcraft_render::addons::halftone::art);
    let shown = shape(doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), red(), Paint::None);
    let mut off = shape(doc, shapes::rectangle(Rect::new(110.0, 20.0, 123.0, 33.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None);
    off.visible = false;
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
    let params = if id == halftone::HALFTONE { serde_json::json!({"frequency": 10.0}) } else { serde_json::json!({}) };
    group.appearance.effects.push(effect(id, params));
    group
}

/// The hidden object in a group that a 3D effect or a Vector Halftone draws as other art is written beside that
/// art, in a layer as in the tile of a pattern. In a repeat, and in a symbol that an instance changes, it is
/// left out with a warning.
#[test]
fn hidden_objects_in_a_solid_or_a_halftone_are_kept_or_reported() {
    for id in ["threeD.extrude", vectorcraft_effects::addons::halftone::HALFTONE] {
        for (place, kept) in [("a layer", true), ("a tile", true), ("a repeat", false), ("a changed symbol", false)] {
            let mut doc = Document::new(200.0, 100.0);
            let mut art = with_hidden_square(&mut doc, id);
            if place == "a tile" {
                art = tiled(&mut doc, "Tile", art);
            } else if place == "a repeat" {
                let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(art)], 5.0, 5.0);
                art = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            } else if place == "a changed symbol" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Solid".into(), art: Arc::new(art) });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Solid".into(), xf: Affine::IDENTITY });
                let fill = Some(Paint::solid(Color::BLACK));
                art.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill, ..Default::default() }];
            }
            doc.insert(doc.default_layer(), 0, art).unwrap();

            let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == HIDDEN), !kept, "{id} in {place}: {:?}", out.warnings);
            let back = crate::import(&out.bytes).unwrap().document;
            let small = |b: Rect| (b.width() - 13.0).abs() < 0.01 && (b.height() - 13.0).abs() < 0.01;
            let mut found = false;
            for art in back.layers.iter().chain(back.patterns.iter().flat_map(|p| &p.art)) {
                art.walk(&mut |n| found |= n.path_data().is_some() && n.geometric_bounds().is_some_and(small));
            }
            assert_eq!(found, kept, "{id} in {place}");
        }
    }
}

/// What a live object makes its art from stays as it is, so the hidden objects that an effect there leaves out
/// are reported before the expansion. A raster effect leaves them out there only where an effect around the
/// live object makes plain art of it.
#[test]
fn hidden_objects_lost_in_a_live_object_are_reported_before_expansion() {
    const BLUR: &str = "blur.gaussian";
    const ZIG_ZAG: &str = "distort.zigZag";
    for (inside, around, lost) in [
        ("pathfinder.add", None, true),
        ("threeD.extrude", None, true),
        (BLUR, None, false),
        (BLUR, Some(ZIG_ZAG), true),
        (ZIG_ZAG, Some(ZIG_ZAG), false),
        (ZIG_ZAG, Some(BLUR), true),
    ] {
        let mut doc = Document::new(200.0, 100.0);
        let source = with_hidden_square(&mut doc, inside);
        let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0);
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(repeat)]);
        group.appearance.effects.extend(around.map(|id| effect(id, serde_json::json!({}))));
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let layers = doc.layers.clone();
        for (hidden, reported) in [(HiddenObjects::Layer, (lost, false)), (HiddenObjects::Omit, (false, lost))] {
            assert_eq!(keep_hidden_members(&mut doc, hidden), reported, "{inside} in a repeat, {around:?} around it");
            assert_eq!(doc.layers, layers, "{inside} in a repeat, {around:?} around it");
        }
    }
}

/// Art that takes the place of a symbol instance keeps its hidden objects beside the image that a blur makes of
/// the others, as a layer does. Those of an instance in it that a blur makes an image of are reported.
#[test]
fn art_in_place_of_an_instance_keeps_its_hidden_objects() {
    const BLUR: &str = "blur.gaussian";
    let mut doc = Document::new(200.0, 100.0);
    let mut left = vectorcraft_effects::MAX_LOOKED_AT;
    let group = with_hidden_square(&mut doc, BLUR);
    let (id, off) = (group.id, group.children().unwrap()[1].id);
    let mut art = Arc::new(group);
    let index = doc.symbol_boxes().index();
    assert!(keep_hidden_in(&mut doc, &mut art, true, &mut left, &index));
    assert_eq!(art.id, id, "left as it is where the file leaves out hidden objects");
    assert!(!keep_hidden_in(&mut doc, &mut art, false, &mut left, &index));
    let [blurred, hidden] = art.children().unwrap().as_slice() else { panic!("a group of two: {art:?}") };
    assert_eq!((blurred.id, hidden.id, hidden.visible), (id, off, false));
    assert!(doc.peek_next_id() > art.id.0, "the document gives no id twice");

    for (id, lost) in [(BLUR, true), ("stylize.dropShadow", false)] {
        let panel = Arc::new(with_hidden_square(&mut doc, "distort.zigZag"));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: id.into(), art: panel });
        let index = doc.symbol_boxes().index();
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: id.into(), xf: Affine::IDENTITY });
        instance.appearance.effects.push(effect(id, serde_json::json!({})));
        let mut art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(instance)]));
        for omit in [false, true] {
            assert_eq!(keep_hidden_in(&mut doc, &mut art, omit, &mut left, &index), lost, "{id} on an instance, left out: {omit}");
        }
    }
}

/// A 3D effect leaves a group flat that holds an instance of a missing symbol, so the hidden object in it stays
/// in its place.
#[test]
fn hidden_objects_stay_in_a_group_that_a_3d_effect_leaves_flat() {
    for (symbol, flat) in [("Missing", true), ("Dot", false)] {
        let mut doc = Document::new(200.0, 100.0);
        let dot = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let mut group = with_hidden_square(&mut doc, "threeD.extrude");
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        group.children_mut().unwrap().push(Arc::new(instance));
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let layers = doc.layers.clone();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Visible), (false, false), "{symbol}");
        assert_eq!(doc.layers == layers, flat, "{symbol}");
    }
}

/// The 3D effect of a layer takes the art beside a template sublayer, whatever that sublayer holds, and the hidden
/// object there is reported. What an ordinary sublayer holds can leave the layer flat, with the object in it.
#[test]
fn a_3d_effect_reports_hidden_objects_beside_a_template_sublayer() {
    for is_template in [true, false] {
        let mut doc = Document::new(200.0, 100.0);
        let mut group = with_hidden_square(&mut doc, "threeD.extrude");
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY });
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            *template = is_template;
            children.push(Arc::new(instance));
        }
        let mut children = std::mem::take(group.children_mut().unwrap());
        children.push(Arc::new(sketch));
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.appearance = group.appearance;
        *layer.children_mut().unwrap() = children;

        for (hidden, reported) in [(HiddenObjects::Layer, (is_template, false)), (HiddenObjects::Omit, (false, is_template))] {
            assert_eq!(keep_hidden_members(&mut doc, hidden), reported, "a template: {is_template}, hidden objects: {hidden:?}");
        }
    }
}

/// The effects of a layer leave its template sublayers out, so the hidden objects in the symbols and live objects
/// of those are not reported as lost.
#[test]
fn hidden_objects_in_the_symbols_and_repeats_of_a_template_sublayer_are_not_reported() {
    for (is_template, repeats) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let (around, object) = if repeats {
            let source = Arc::new(with_hidden_square(&mut doc, "blur.gaussian"));
            ("distort.zigZag", NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![source], 5.0, 5.0)))
        } else {
            let art = Arc::new(with_hidden_square(&mut doc, "distort.zigZag"));
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art });
            ("blur.gaussian", NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY })
        };
        let object = Node::new(doc.alloc_id(), object);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (is_template, vec![Arc::new(object)]);
        }
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.appearance.effects.push(effect(around, serde_json::json!({})));
        layer.children_mut().unwrap().push(Arc::new(sketch));

        for (hidden, reported) in [(HiddenObjects::Layer, (!is_template, false)), (HiddenObjects::Omit, (false, !is_template))] {
            assert_eq!(keep_hidden_members(&mut doc, hidden), reported, "a template: {is_template}, a repeat: {repeats}");
        }
    }
}

/// A blur on a symbol instance leaves out the instances in template sublayers of its art.
#[test]
fn hidden_objects_in_nested_symbols_on_template_sublayers_are_not_reported() {
    for is_template in [true, false] {
        let mut doc = Document::new(200.0, 100.0);
        let inner = Arc::new(with_hidden_square(&mut doc, "distort.zigZag"));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Inner".into(), art: inner });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (is_template, vec![Arc::new(instance)]);
        }
        let square = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red(), Paint::None);
        let outer = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(sketch)]);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
        instance.appearance.effects.push(effect("blur.gaussian", serde_json::json!({})));
        doc.insert(doc.default_layer(), 0, instance).unwrap();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Layer), (!is_template, false), "a template: {is_template}");
    }
}

/// An effect in a template sublayer of a blurred layer is applied by itself, so the hidden object that it leaves
/// out is reported where the file leaves out hidden objects.
#[test]
fn hidden_objects_omitted_by_a_blur_in_a_template_sublayer_are_reported() {
    for inner_blur in [true, false] {
        let mut doc = Document::new(200.0, 100.0);
        let mut group = with_hidden_square(&mut doc, "blur.gaussian");
        if !inner_blur {
            group.appearance.effects.clear();
        }
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(group)]);
        }
        let layer = Arc::make_mut(&mut doc.layers[0]);
        layer.appearance.effects.push(effect("blur.gaussian", serde_json::json!({})));
        layer.children_mut().unwrap().push(Arc::new(sketch));

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Omit), (false, inner_blur), "inner blur: {inner_blur}");
    }
}

/// The fill of a group in a blurred one paints the shapes in it that have no paint or 0% opacity. A hidden object
/// over that fill stays over the image, and one that the fill covers stays under it.
#[test]
fn hidden_objects_keep_their_side_of_the_fill_of_a_group() {
    let places = [(true, true, true), (false, true, false), (false, false, true)];
    let cases = ["unpainted path", "clear path", "clear mesh"].into_iter().flat_map(|member| places.map(|place| (member, place)));
    for (member, (fill_below, in_filled, over)) in cases {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let mut bare = match member {
            "clear mesh" => {
                let at = |u, v| Point::new(20.0 + 60.0 * u, 20.0 + 60.0 * v);
                let mesh = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &at, &|_, _| Color::BLACK);
                Node::new(doc.alloc_id(), NodeKind::Mesh(mesh))
            }
            "clear path" => shape(&mut doc, square.clone(), red(), Paint::None),
            _ => shape(&mut doc, square.clone(), Paint::None, Paint::None),
        };
        bare.opacity = if member == "unpainted path" { 1.0 } else { 0.0 };
        let mut off = shape(&mut doc, square, red(), Paint::None);
        off.visible = false;
        let (mut inside, mut beside) = (vec![Arc::new(bare)], vec![]);
        (if in_filled { &mut inside } else { &mut beside }).push(Arc::new(off));
        let mut filled = Node::group(doc.alloc_id(), inside);
        filled.appearance.set_fill(red());
        filled.appearance.set_contents_at(usize::from(fill_below));
        beside.insert(0, Arc::new(filled));
        let mut group = Node::group(doc.alloc_id(), beside);
        group.appearance.effects.push(effect("blur.gaussian", serde_json::json!({})));
        let id = doc.insert(doc.default_layer(), 0, group).unwrap();

        keep_hidden_members(&mut doc, HiddenObjects::Layer);
        let holder = &doc.layers[0].children().unwrap()[0];
        let image = holder.children().unwrap().iter().position(|c| c.id == id);
        assert_eq!(image, Some(usize::from(!over)), "{member}, fill below the contents: {fill_below}, hidden in that group: {in_filled}");
    }
}

/// The hidden object after a group with a fill that paints nothing goes under the image.
#[test]
fn hidden_objects_after_a_group_fill_that_paints_nothing_stay_below_the_image() {
    for case in ["transparent fill", "empty group", "unpainted symbol"] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let (member, fill) = match case {
            "empty group" => (Node::group(doc.alloc_id(), vec![]), red()),
            "unpainted symbol" => {
                let art = Arc::new(shape(&mut doc, square.clone(), Paint::None, Paint::None));
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art });
                (Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY }), red())
            }
            _ => {
                let bare = shape(&mut doc, square.clone(), Paint::None, Paint::None);
                let stops = [0.0, 1.0].map(|offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) });
                let gradient = Gradient::new(GradientKind::Linear, stops.to_vec());
                (bare, Paint::Gradient(Box::new(GradientPaint::new(gradient))))
            }
        };
        let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
        off.visible = false;
        let hidden_id = off.id;
        let shown = shape(&mut doc, square, red(), Paint::None);
        let mut filled = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
        filled.appearance.set_fill(fill);
        filled.appearance.set_contents_at(1);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(filled), Arc::new(off), Arc::new(shown)]);
        group.appearance.effects.push(effect("blur.gaussian", serde_json::json!({})));
        let id = doc.insert(doc.default_layer(), 0, group).unwrap();

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Layer), (false, false), "{case}");
        let holder = &doc.layers[0].children().unwrap()[0];
        let [hidden, blurred] = holder.children().unwrap().as_slice() else { panic!("a group of two: {holder:?}") };
        assert_eq!((hidden.id, hidden.visible, blurred.id), (hidden_id, false, id), "{case}");
    }
}

/// A layer or group of `members` with `effects`.
fn dressed(doc: &mut Document, layer: bool, members: Vec<Node>, effects: Vec<vectorcraft_doc::Effect>) -> Node {
    let id = doc.alloc_id();
    let mut n = if layer { Node::layer(id, "Layer", vectorcraft_doc::LayerColor::Preset(0)) } else { Node::group(id, vec![]) };
    *n.children_mut().unwrap() = members.into_iter().map(Arc::new).collect();
    n.appearance.effects = effects;
    n
}

/// Put `n`, a layer or group, in `doc`, which is empty but for a layer.
fn place_dressed(doc: &mut Document, n: Node) {
    if n.is_layer() {
        doc.layers = vec![Arc::new(n)];
    } else {
        doc.insert(doc.default_layer(), 0, n).unwrap();
    }
}

/// An unpainted square with its corners at `from` and `to`, or a guide of its outline.
fn bare_square(doc: &mut Document, from: f64, to: f64, as_guide: bool) -> Node {
    let mut path = shape(doc, shapes::rectangle(Rect::new(from, from, to, to)), Paint::None, Paint::None);
    if let NodeKind::Path { guide, .. } = &mut path.kind {
        *guide = as_guide;
    }
    path
}

/// The pixels of an image of `doc`, 100 by 100.
fn image_pixels(doc: &Document) -> Vec<u8> {
    let options = vectorcraft_render::RenderOptions { background: None, skip_templates: true, ..Default::default() };
    vectorcraft_render::Renderer::for_pictures().render_region_with(doc, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &options).pixels
}

/// What the effects of a group or sublayer in a blurred one draw where its members have no paint counts as shown, as
/// it does in an image of the two (`draws`): a hidden object after it goes over the image. One in it stays under
/// its Crop Marks and over its white background. An effect that draws nothing there leaves it under. The image stays
/// the same without the hidden objects, which the effects are measured with.
#[test]
fn hidden_objects_keep_their_side_of_what_the_effects_of_a_group_draw() {
    let marks = |visible| vectorcraft_doc::Effect { visible, ..effect("cropMarks", serde_json::json!({})) };
    let white = || effect("rasterize", serde_json::json!({"background": "white"}));
    for layers in [false, true] {
        for (drawing, held, within, draws, over) in [
            (marks(true), "a path", false, true, true),
            (marks(true), "a path", true, true, false),
            (marks(true), "a guide", false, true, true),
            (marks(true), "nothing", false, false, false),
            (marks(true), "nothing", true, true, false),
            (marks(true), "an empty white group", false, false, false),
            (marks(false), "a path", false, false, false),
            (white(), "a path", false, true, true),
            (white(), "a path", true, true, true),
            (white(), "a guide", false, false, false),
            (white(), "nothing", false, false, false),
            (white(), "nothing", true, true, true),
            (effect("stylize.dropShadow", serde_json::json!({})), "a path", false, false, false),
        ] {
            let what = format!("{drawing:?} around {held}, a hidden object in it: {within}, layers: {layers}");
            let mut doc = Document::new(100.0, 100.0);
            let mut inside = match held {
                "nothing" => vec![],
                "an empty white group" => vec![dressed(&mut doc, false, vec![], vec![white()])],
                _ => vec![bare_square(&mut doc, 30.0, 70.0, held == "a guide")],
            };
            let mut off = bare_square(&mut doc, 20.0, 80.0, false);
            off.visible = false;
            let mut beside = vec![];
            (if within { &mut inside } else { &mut beside }).push(off);
            beside.insert(0, dressed(&mut doc, layers, inside, vec![drawing]));
            let outer = dressed(&mut doc, layers, beside, vec![effect("blur.gaussian", serde_json::json!({}))]);
            let id = outer.id;
            place_dressed(&mut doc, outer);
            let pixels = image_pixels(&doc);
            assert_eq!(pixels.iter().any(|&p| p != 0), draws, "{what}");

            assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Layer), (false, false), "{what}");
            assert!(image_pixels(&doc) == pixels, "{what}");
            let mut image = None;
            doc.layers[0].walk(&mut |n| image = image.or(n.children().and_then(|members| members.iter().position(|c| c.id == id))));
            assert_eq!(image, Some(usize::from(!over)), "{what}");
        }
    }
}

/// The Crop Marks of a blurred layer or group go around its hidden objects too, with their strokes. They stay there in
/// the image when the hidden objects are kept beside it. A Transform effect of a layer is measured without them, and
/// that of a group with them, but without their strokes.
#[test]
fn effects_of_a_blurred_layer_or_group_stay_measured_as_with_its_hidden_objects() {
    for layers in [false, true] {
        for e in [effect("cropMarks", serde_json::json!({})), effect("distort.transform", serde_json::json!({"scaleH": 50.0}))] {
            let [bare, stroked] = [0.0, 10.0].map(|width| {
                let what = format!("{e:?}, layers: {layers}, stroke: {width}");
                let mut doc = Document::new(100.0, 100.0);
                let small = shape(&mut doc, shapes::rectangle(Rect::new(30.0, 30.0, 40.0, 40.0)), red(), Paint::None);
                let mut off = bare_square(&mut doc, 20.0, 80.0, false);
                off.visible = false;
                if width > 0.0 {
                    off.appearance = Appearance::basic(Paint::None, red(), width).into();
                }
                let outer = dressed(&mut doc, layers, vec![small, off], vec![e.clone(), effect("blur.gaussian", serde_json::json!({}))]);
                place_dressed(&mut doc, outer);
                let pixels = image_pixels(&doc);
                assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Layer), (false, false), "{what}");
                assert!(image_pixels(&doc) == pixels, "{what}");
                pixels
            });
            assert_eq!(bare != stroked, e.id == "cropMarks", "{e:?}, layers: {layers}");
        }
    }
}

/// One limit holds for all that a file looks at to find what its blurred groups show, also to find the size of
/// a white background. What is past it counts as shown, so a hidden object after it goes over the image.
#[test]
fn what_blurred_groups_show_is_looked_for_within_one_limit() {
    // Four unpainted squares, or a group on white that only holds a guide, which is looked at twice.
    for (white, mut left) in [(false, 4), (true, 3)] {
        let mut doc = Document::new(100.0, 100.0);
        for _ in 0..2 {
            let mut members: Vec<_> = (0..if white { 1 } else { 4 }).map(|_| bare_square(&mut doc, 20.0, 80.0, white)).collect();
            if white {
                members = vec![dressed(&mut doc, false, members, vec![effect("rasterize", serde_json::json!({"background": "white"}))])];
            }
            let mut off = bare_square(&mut doc, 20.0, 80.0, false);
            off.visible = false;
            members.push(off);
            let group = dressed(&mut doc, false, members, vec![effect("blur.gaussian", serde_json::json!({}))]);
            place_dressed(&mut doc, group);
        }
        let source = doc.clone();
        let mut layer = source.layers[0].clone();
        let mut shows = Shows { doc: &source, boxes: &source.symbol_boxes(), left: &mut left };
        keep_hidden(&mut shows, &mut layer, &mut HashSet::new(), &mut || doc.alloc_id(), Applied::expanded(&source));

        let hidden_first: Vec<_> = layer.children().unwrap().iter().map(|holder| !holder.children().unwrap()[0].visible).collect();
        assert_eq!(hidden_first, [true, false], "on white: {white}");
    }
}

/// A copied clipping path keeps its outline with randomized Transform effects.
#[test]
fn a_hidden_pathfinder_member_keeps_the_randomized_clip_outline() {
    for grouped in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
        let mut clip = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        clip.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 20, "random": true})));
        if grouped {
            clip = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
            clip.extras_mut().clip_intersect = true;
            clip.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 20, "random": true})));
        }
        let outline = vectorcraft_effects::clip_outline(&clip).unwrap();
        let clip = Arc::new(clip);
        let parent = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![clip.clone()], clip: true });
        let mut off = shape(&mut doc, square, red(), Paint::None);
        off.visible = false;

        let recovered = hidden_group(&parent, vec![Arc::new(off)], &mut || doc.alloc_id()).unwrap();
        let copied = &recovered.children().unwrap()[0];
        assert_ne!(copied.id, clip.id);
        assert_eq!(vectorcraft_effects::clip_outline(copied), Some(outline), "grouped: {grouped}");
        if grouped {
            assert!(Arc::ptr_eq(&copied.children().unwrap()[0], &clip.children().unwrap()[0]));
        }
    }
}

/// A hidden group keeps its text clip and live effect while clearing character and frame paint.
#[test]
fn a_hidden_group_keeps_the_effect_on_its_text_clip() {
    let mut doc = Document::new(100.0, 100.0);
    let mut painted = style(24.0, red());
    painted.stroke = Paint::solid(Color::BLACK);
    painted.stroke_width = 2.0;
    let mut text = TextObject::point(craft_geom::Point::ZERO, "H", painted.clone());
    text.runs.push(TextRun::new("I", painted));
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)) };
    text.type_path_paint = Some(Box::new(Appearance::basic(red(), Paint::solid(Color::BLACK), 2.0)));
    let mut clip = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    clip.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10})));
    assert!(clip.clip_paint().background.is_some());
    let outline = vectorcraft_effects::clip_outline(&clip).unwrap();
    let clip = Arc::new(clip);
    let parent = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![clip.clone()], clip: true });
    let mut member = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), red(), Paint::None);
    member.visible = false;

    let hidden = hidden_group(&parent, vec![Arc::new(member)], &mut || doc.alloc_id()).unwrap();
    let copied = &hidden.children().unwrap()[0];
    let NodeKind::Text(text) = &copied.kind else { panic!("expected a text clip") };
    assert!(!text.runs.is_empty(), "the text keeps its characters");
    assert!(text.runs.iter().all(|run| run.style.fill.is_none() && run.style.stroke.is_none()));
    assert!(text.type_path_paint.is_none());
    assert_eq!(copied.appearance.effects, clip.appearance.effects);
    assert_eq!(vectorcraft_effects::clip_outline(copied), Some(outline));
}

/// A hidden object that a Pathfinder effect would take in is reported when its group clips by painted
/// type without glyphs, which gives the copy beside the operation nothing to clip by.
#[test]
fn a_hidden_member_without_a_clip_outline_to_copy_is_reported() {
    for place in ["the layer", "a symbol", "a symbol that nothing shows"] {
        for with_hidden in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let square = shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
            let text = TextObject::point(craft_geom::Point::ZERO, "", style(24.0, red()));
            let mut clip = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            clip.appearance = Appearance::basic(red(), Paint::None, 0.0).into();
            clip.appearance.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 10})));
            assert!(vectorcraft_effects::clip_outline(&clip).is_none() && can_gain_outline(&clip, true));
            let mut member = shape(&mut doc, square.clone(), red(), Paint::None);
            member.visible = !with_hidden;
            let clipped = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
            let shown = shape(&mut doc, square, red(), Paint::None);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clipped), Arc::new(shown.clone())]);
            group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
            if place != "the layer" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "United".into(), art: Arc::new(group) });
                group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
            }
            if place == "a symbol that nothing shows" {
                group = shown;
            }
            doc.insert(doc.default_layer(), 0, group).unwrap();
            let lost = with_hidden && place != "a symbol that nothing shows";
            for (hidden, warned) in [(HiddenObjects::Layer, true), (HiddenObjects::Omit, false)] {
                let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
                let what = format!("{place}, hidden: {with_hidden}, {hidden:?}: {:?}, {:?}", out.warnings, out.setting_notes);
                assert_eq!(out.warnings.iter().any(|w| w == HIDDEN), lost && warned, "{what}");
                assert_eq!(out.setting_notes.iter().any(|w| w == HIDDEN), lost && !warned, "{what}");
            }
        }
    }
}

/// A hidden object below shown art in a nested group stays below what the Pathfinder effect makes.
#[test]
fn a_hidden_member_below_shown_art_in_its_subgroup_stays_below() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let mut off = shape(&mut doc, square.clone(), blue, Paint::None);
    off.visible = false;
    let shown = shape(&mut doc, square, red(), Paint::None);
    let nested = Node::group(doc.alloc_id(), vec![Arc::new(off), Arc::new(shown)]);
    let other = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 20.0, 90.0, 80.0)), red(), Paint::None);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(nested), Arc::new(other)]);
    group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    doc.insert(doc.default_layer(), 0, group).unwrap();

    let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Visible, ..LegacyAiOptions::default() }).unwrap();
    let back = crate::import(&out.bytes).unwrap().document;
    let drawn = vectorcraft_testkit::raster::render_region(&back, Rect::new(0.0, 0.0, 100.0, 100.0), 1.0).pixel(50, 50);
    assert!(vectorcraft_testkit::raster::channel_diff(drawn, [255, 0, 0, 255]) < 24, "{drawn:?}");
}

/// Hidden Shaper and Image Trace sources stay inside their Pathfinder members.
#[test]
fn pathfinder_leaves_hidden_sources_in_place() {
    let mut doc = Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
    off.visible = false;
    let sources = Node::group(doc.alloc_id(), vec![Arc::new(off)]);
    let face = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut shaper = Node::group(doc.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
    shaper.extras_mut().shaper = Some(Box::default());
    let mut bitmap = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "source".into(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    bitmap.visible = false;
    let traced_path = shape(&mut doc, square, red(), Paint::None);
    let mut trace = Node::group(doc.alloc_id(), vec![Arc::new(bitmap), Arc::new(traced_path)]);
    trace.extras_mut().trace = Some(Box::new(serde_json::json!({})));
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shaper), Arc::new(trace)]);
    group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    let group = doc.insert(doc.default_layer(), 0, group).unwrap();

    keep_hidden_members(&mut doc, HiddenObjects::Visible);
    assert_eq!(doc.layers[0].children().unwrap()[0].id, group);
}

/// A template layer keeps hidden art beside its Pathfinder operation, with or without a clipping path.
#[test]
fn a_template_layer_keeps_its_hidden_pathfinder_members() {
    for clipping in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let mut off = shape(&mut doc, square.clone(), red(), Paint::None);
        off.visible = false;
        let off_id = off.id;
        let shown = shape(&mut doc, square.clone(), red(), Paint::None);
        let mut members = vec![Arc::new(off), Arc::new(shown)];
        if clipping {
            members.insert(0, Arc::new(shape(&mut doc, square, Paint::None, Paint::None)));
        }
        let layer = Arc::make_mut(&mut doc.layers[0]);
        let layer_id = layer.id;
        let NodeKind::Layer { template, children, clip, .. } = &mut layer.kind else { panic!("a layer") };
        (*template, *children, *clip) = (true, members, clipping);
        layer.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));

        assert_eq!(keep_hidden_members(&mut doc, HiddenObjects::Visible), (false, false));
        let holder = &doc.layers[0];
        assert!(holder.is_template());
        assert!(!holder.clips());
        let [hidden, art] = holder.children().unwrap().as_slice() else { panic!("hidden art and the Pathfinder operation") };
        assert!(!hidden.visible);
        let off = if clipping {
            assert!(hidden.clips());
            &hidden.children().unwrap()[1]
        } else {
            hidden
        };
        assert_eq!(off.id, off_id);
        assert!(!off.visible);
        assert_eq!(art.id, layer_id);
        assert_eq!(art.clips(), clipping);
        assert!(!art.is_template());
        assert!(vectorcraft_effects::cuts_members(art));
    }
}

/// A hidden path without paint survives Pathfinder export preparation once, with its bounds preserved.
#[test]
fn pathfinder_keeps_unpainted_hidden_paths_without_copying_their_stand_ins() {
    let mut doc = Document::new(100.0, 100.0);
    let mut off = shape(&mut doc, shapes::rectangle(Rect::new(70.0, 20.0, 90.0, 80.0)), Paint::None, Paint::None);
    off.visible = false;
    let off_id = off.id;
    let shown = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 80.0)), red(), Paint::None);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(off)]);
    group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    let bounds = group.geometric_bounds();
    let group = doc.insert(doc.default_layer(), 0, group).unwrap();

    for _ in 0..2 {
        keep_hidden_members(&mut doc, HiddenObjects::Layer);
        let art = doc.node(group).unwrap();
        let stand_in = &art.children().unwrap()[1];
        assert_ne!(stand_in.id, off_id);
        assert_eq!(stand_in.opacity, 0.0);
        assert_eq!(art.geometric_bounds(), bounds);
        assert_eq!(doc.layers[0].children().unwrap()[0].children().unwrap().len(), 2);
        assert_eq!(doc.node(off_id).unwrap().geometric_bounds(), stand_in.geometric_bounds());
    }
}

/// The hidden objects that a Pathfinder effect takes out of the art of a symbol with 9-slice guides are
/// reported, including when the effect belongs to a template layer.
#[test]
fn hidden_members_lost_in_a_nine_slice_symbol_are_reported() {
    for is_template in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        let mut off = shape(&mut doc, shapes::rectangle(Rect::new(100.0, 20.0, 140.0, 80.0)), red(), Paint::None);
        off.visible = false;
        let mut layer = Node::layer(doc.alloc_id(), "United", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
            (*template, *children) = (is_template, vec![Arc::new(square), Arc::new(off)]);
        }
        layer.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(layer)]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art });
        doc.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale_non_uniform(2.0, 1.0) });
        doc.insert(doc.default_layer(), 0, shown).unwrap();

        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(out.warnings.iter().any(|w| w == HIDDEN), "template: {is_template}: {:?}", out.warnings);
    }
}

/// Where the art beside a template layer keeps a Pathfinder effect in a symbol with 9-slice guides, only
/// the hidden objects of that art are reported.
#[test]
fn a_split_pathfinder_in_a_nine_slice_symbol_reports_only_hidden_members_outside_the_template() {
    for hidden_outside in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let mut square = |x| shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 80.0)), red(), Paint::None);
        let shown = square(20.0);
        let mut outside = square(60.0);
        outside.visible = !hidden_outside;
        let mut inside = square(100.0);
        inside.visible = false;
        let mut layer = Node::layer(doc.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
            (*template, *children) = (true, vec![Arc::new(inside)]);
        }
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(outside), Arc::new(layer)]);
        art.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        doc.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale_non_uniform(2.0, 1.0) });
        doc.insert(doc.default_layer(), 0, shown).unwrap();

        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == HIDDEN), hidden_outside, "{:?}", out.warnings);
    }
}

/// The hidden objects that a Pathfinder effect takes out of the art of a symbol are reported when an
/// instance changes objects in that art, which are found by their places.
#[test]
fn hidden_objects_lost_in_a_changed_symbol_are_reported() {
    let mut doc = Document::new(200.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    let mut off = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 20.0, 100.0, 80.0)), red(), Paint::None);
    off.visible = false;
    let mut art = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(off)]);
    art.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "United".into(), art: Arc::new(art) });
    let mut shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    shown.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(blue), ..Default::default() }];
    doc.insert(doc.default_layer(), 0, shown).unwrap();
    for (hidden, warned, noted) in [(HiddenObjects::Layer, true, false), (HiddenObjects::Omit, false, true)] {
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == HIDDEN), warned, "{hidden:?}: {:?}", out.warnings);
        assert_eq!(out.setting_notes.iter().any(|w| w == HIDDEN), noted, "{hidden:?}: {:?}", out.setting_notes);
    }
}

/// The hidden distorted Repeater of a symbol that a hidden layer shows too is written in that layer only.
/// The instance in a visible layer leaves it out, so it takes nothing from what the others may generate.
#[test]
fn a_repeater_left_out_of_one_instance_takes_nothing_from_the_allowance() {
    let file = |in_visible: bool, limit: usize| {
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let off = doc.add_layer(Some("Off"));
        doc.node_mut(off).unwrap().visible = false;
        let mut below = repeater(&mut doc, true);
        below.visible = false;
        let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(below)]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Hidden copies".into(), art });
        for holder in std::iter::once(off).chain(in_visible.then_some(layer)) {
            let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Hidden copies".into(), xf: Affine::IDENTITY });
            doc.insert(Some(holder), usize::MAX, shown).unwrap();
        }
        let shown = repeater(&mut doc, true);
        doc.insert(Some(layer), usize::MAX, shown).unwrap();
        let options = LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() };
        vectorcraft_effects::with_repeater_allowance(limit, || export_legacy_ai(&doc, &options)).unwrap()
    };
    let kept = |in_visible: bool, limit: usize| !file(in_visible, limit).warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED);
    // With room for the Repeater in the hidden layer and the shown one.
    let room = least_room(|limit| kept(false, limit));
    assert!(kept(true, room), "the visible instance takes nothing");
    let paths = |in_visible: bool| {
        let mut paths = 0;
        crate::import(&file(in_visible, room).bytes).unwrap().document.walk(|n| paths += usize::from(n.path_data().is_some()));
        paths
    };
    assert_eq!(paths(true), paths(false), "the hidden layer still holds the hidden Repeater, and the visible one does not");
}

/// A hidden object in the art of a symbol with 9-slice guides still sets where the guides cut that art
/// when the file leaves the object out, also when it is an instance of a symbol with hidden art of its own.
#[test]
fn a_hidden_object_left_out_keeps_the_nine_slice_guides_in_place() {
    for (hidden, nested) in [(HiddenObjects::Omit, false), (HiddenObjects::Omit, true), (HiddenObjects::Layer, false)] {
        let mut doc = Document::new(200.0, 100.0);
        let mut mark = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 40.0, 20.0, 60.0)), red(), Paint::None);
        mark.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10})));
        let mut frame = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red(), Paint::None);
        frame.visible = false;
        if nested {
            let dot = shape(&mut doc, shapes::rectangle(Rect::new(40.0, 40.0, 50.0, 50.0)), red(), Paint::None);
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(frame), Arc::new(dot)]));
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Framed".into(), art });
            frame = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Framed".into(), xf: Affine::IDENTITY });
            frame.visible = false;
        }
        let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(frame), Arc::new(mark)]));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art });
        doc.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(2.0, 1.0);
        let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
        // The mark is left of the guide at 25 points, where the art keeps its size.
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((15, 29)), "{hidden:?}, nested: {nested}");
    }
}

/// A live effect in a symbol's art is written applied, as the instance shows it, also when the art's
/// own root is hidden, which instances do not follow.
#[test]
fn an_effect_in_a_symbols_art_is_written_applied() {
    for visible in [true, false] {
        let mut doc = Document::new(200.0, 100.0);
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        art.visible = visible;
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
        let shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let back = crate::import(&write(&doc).bytes).unwrap().document;
        assert_eq!(red_columns(&back), Some((60, 119)), "visible root: {visible}");
    }
}

/// The art of a pattern's tile is written with its effects applied and with the fill that a group in it
/// has of its own, as is the art of a symbol in the tile. That holds also when only a hidden layer under a
/// visible one shows the pattern and hidden objects are left out. The symbol is reported as written as its
/// art.
#[test]
fn a_tiles_art_is_written_with_its_effects_and_the_fills_of_its_groups() {
    for case in ["effect", "group fill", "symbol"] {
        for in_hidden in [false, true] {
            let mut doc = Document::new(200.0, 100.0);
            let mut art = if case == "group fill" {
                let square = shape(&mut doc, shapes::rectangle(Rect::new(60.0, 20.0, 120.0, 80.0)), Paint::None, Paint::None);
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(square)]);
                group.appearance.set_fill(red());
                group
            } else {
                let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
                square.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
                square
            };
            if case == "symbol" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(art) });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
            }
            let filled = tiled(&mut doc, "Tile", art);
            doc.insert(doc.default_layer(), 0, filled).unwrap();
            if in_hidden {
                Arc::make_mut(&mut doc.layers[0]).visible = false;
                doc.add_layer(Some("Shown"));
            }
            let out = write_with(&doc, LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() });
            assert_eq!(out.warnings.iter().any(|w| w == LIVE), case == "symbol", "{case}, hidden: {in_hidden}: {:?}", out.warnings);
            let mut back = crate::import(&out.bytes).unwrap().document;
            back.layers.iter_mut().for_each(|l| Arc::make_mut(l).visible = true);
            assert_eq!(red_columns(&back), Some((60, 119)), "{case}, hidden: {in_hidden}");
        }
    }
}

/// A symbol in the tile of a pattern that another pattern's tile shows is reported as written as its art.
#[test]
fn a_symbol_in_a_nested_tile_is_reported() {
    let mut doc = Document::new(200.0, 100.0);
    let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    square.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(square) });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
    let inner = tiled(&mut doc, "Inner", instance);
    let outer = tiled(&mut doc, "Outer", inner);
    doc.insert(doc.default_layer(), 0, outer).unwrap();
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    assert!(out.warnings.iter().any(|w| w == LIVE), "{:?}", out.warnings);
    assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((60, 119)));
}

/// A symbol in the tile of a pattern that paints only the art of a brush is reported as written as its art.
/// It is not where another brush's art is stroked with that brush or painted with a tile that is, as a brush
/// draws the first as a plain stroke and leaves the second out. A stroke at 0% opacity draws no brush art.
#[test]
fn a_symbol_in_a_tile_of_brush_art_is_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    for (brush, opacity, reported) in [("Inner", 1.0, true), ("Outer", 1.0, false), ("Papered", 1.0, false), ("Inner", 0.0, false)] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let mut moved = shape(&mut doc, square.clone(), red(), Paint::None);
        moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(moved) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
        let inked = tiled(&mut doc, "Inked", instance);
        let mut drawn = |brush: &str| {
            let mut line = shape(&mut doc, square.clone(), Paint::None, red());
            line.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            line
        };
        let (within, lined, mut stroked) = (drawn("Inner"), drawn("Inner"), drawn(brush));
        stroked.appearance.stroke_mut().unwrap().opacity = opacity;
        let papered = tiled(&mut doc, "Lined", lined);
        let stamp = |name: &str, art: Node| Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        vectorcraft_brush::store(&mut doc, &[stamp("Inner", inked), stamp("Outer", within), stamp("Papered", papered)]);
        doc.insert(doc.default_layer(), 0, stroked).unwrap();
        assert_eq!(writes_live_objects(&doc, HiddenObjects::Layer), reported, "{brush} at {opacity}");
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == LIVE), reported, "{brush} at {opacity}: {:?}", out.warnings);
    }
}

/// A symbol in the tile of a pattern that fills a clipping path counts as written, and one in a tile that no
/// path is filled with does not. The tile of a hidden clipping path counts only when hidden objects are written.
#[test]
fn a_symbol_in_the_tile_of_a_clipping_path_counts_as_written() {
    use HiddenObjects::{Layer, Omit};
    for (painted, visible, hidden, written) in
        [(false, true, Layer, false), (true, true, Layer, true), (true, true, Omit, true), (true, false, Layer, true), (true, false, Omit, false)]
    {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let [mark, member] = [(); 2].map(|()| Arc::new(shape(&mut doc, square.clone(), red(), Paint::None)));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: mark });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut clip = tiled(&mut doc, "Tile", instance);
        if !painted {
            clip.appearance.set_fill(Paint::None);
        }
        clip.visible = visible;
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), member], clip: true });
        doc.insert(doc.default_layer(), 0, group).unwrap();
        assert_eq!(writes_live_objects(&doc, hidden), written, "painted: {painted}, visible: {visible}, hidden objects: {hidden:?}");
    }
}

/// The steps of a blend can show a key that is hidden or at 0% opacity, so the pattern of one counts as
/// shown. In a group that of such an object does not.
#[test]
fn the_pattern_of_an_unseen_blend_key_counts_as_shown() {
    for (in_blend, hidden) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let dot = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        let mut key = tiled(&mut doc, "Tile", dot);
        if hidden {
            key.visible = false;
        } else {
            key.opacity = 0.0;
        }
        let last = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), red(), Paint::None);
        let children = vec![Arc::new(key), Arc::new(last)];
        let kind = if in_blend { NodeKind::Blend { children, spec: Box::default() } } else { NodeKind::Group { children, clip: false } };
        let root = Arc::new(Node::new(doc.alloc_id(), kind));
        let shown = Shown::by(&doc, vec![&root], true);
        assert_eq!(shown.patterns.contains("Tile"), in_blend, "in a blend: {in_blend}, hidden: {hidden}");
    }
}

/// A symbol at 0% opacity in a tile is not placed when the effects in the tile are applied, so its art takes
/// nothing from the limits on expanded objects.
#[test]
fn a_transparent_symbol_in_a_tile_is_not_expanded() {
    for opacity in [0.0, 1.0] {
        let mut doc = Document::new(200.0, 100.0);
        let [mut mark, mut beside] = [(); 2].map(|()| shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None));
        for moved in [&mut mark, &mut beside] {
            moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        }
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        instance.opacity = opacity;
        let art = Node::group(doc.alloc_id(), vec![Arc::new(beside), Arc::new(instance)]);
        let filled = tiled(&mut doc, "Tile", art);
        doc.insert(doc.default_layer(), 0, filled).unwrap();
        let baked = bake_written(&doc, HiddenObjects::Layer).doc.unwrap();
        let mut squares = 0;
        let count = &mut |n: &Node| squares += usize::from(matches!(n.kind, NodeKind::Path { .. }) && !n.appearance.fill_paint().is_none());
        baked.patterns.iter().flat_map(|p| &p.art).for_each(|art| art.walk(count));
        assert_eq!(squares, if opacity > 0.0 { 2 } else { 1 }, "opacity {opacity}");
    }
}

/// A symbol in a tile, and a fill that a template layer keeps a group in the tile from having, are reported
/// when a fill with the pattern is drawn, and not when it is turned off, at 0% opacity or on a stroke
/// without a width.
#[test]
fn the_art_of_a_tile_is_reported_only_when_the_tile_is_drawn() {
    for case in ["drawn", "turned off", "at 0% opacity", "a stroke 0 pt wide"] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let [marked, still] = [(); 2].map(|()| Arc::new(shape(&mut doc, square.clone(), red(), Paint::None)));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Marked".into(), art: marked });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Marked".into(), xf: Affine::IDENTITY });
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![still]);
        }
        let clip = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        let mut filled = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(sketch)], clip: true });
        filled.appearance = Appearance::basic(red(), red(), 2.0).into();
        filled.appearance.set_contents_at(1);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(instance), Arc::new(filled)]);
        let mut shown = tiled(&mut doc, "Tile", art);
        if case == "a stroke 0 pt wide" {
            shown.appearance = Appearance::basic(Paint::None, vectorcraft_doc::pattern::pattern_paint("Tile"), 0.0).into();
        }
        for item in &mut shown.appearance.items {
            if let AppearanceItem::Fill(fill) = item {
                fill.visible = case != "turned off";
                fill.opacity = if case == "at 0% opacity" { 0.0 } else { 1.0 };
            }
        }
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let mut moved = shape(&mut doc, square, red(), Paint::None);
        moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.insert(doc.default_layer(), 0, moved).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        for report in [LIVE, TEMPLATE_BETWEEN] {
            assert_eq!(out.warnings.iter().any(|w| w == report), case == "drawn", "{case}: {:?}", out.warnings);
        }
    }
}

/// With hidden objects left out, those in a tile and in a symbol in a tile are written when a hidden layer
/// shows the pattern. Those in a tile that only a visible layer shows are left out before the effects in the
/// tile are applied, also when the document has a hidden layer.
#[test]
fn hidden_objects_in_a_tile_are_written_only_for_a_hidden_layer() {
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let is_blue = |n: &Node| matches!(n.appearance.fill_paint(), Paint::Solid { color, .. } if color == blue);
    for in_symbol in [false, true] {
        for in_hidden in [false, true] {
            let what = format!("in a symbol: {in_symbol}, in a hidden layer: {in_hidden}");
            let mut doc = Document::new(200.0, 100.0);
            let mut moved = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
            moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
            let mut off = shape(&mut doc, shapes::rectangle(Rect::new(140.0, 20.0, 180.0, 80.0)), Paint::solid(blue), Paint::None);
            off.visible = false;
            let mut art = Node::group(doc.alloc_id(), vec![Arc::new(moved), Arc::new(off)]);
            if in_symbol {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Marked".into(), art: Arc::new(art) });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Marked".into(), xf: Affine::IDENTITY });
            }
            let filled = tiled(&mut doc, "Tile", art);
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, filled).unwrap();
            doc.add_layer(Some("Other"));
            for l in &mut doc.layers {
                let hide = (l.id == layer) == in_hidden;
                Arc::make_mut(l).visible = !hide;
            }
            let baked = bake_written(&doc, HiddenObjects::Omit).doc.unwrap();
            let mut in_tile = false;
            baked.patterns.iter().flat_map(|p| &p.art).for_each(|art| art.walk(&mut |n| in_tile |= is_blue(n)));
            assert_eq!(in_tile, in_hidden, "the tile, {what}");
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
            assert_eq!(crate::import(&out.bytes).unwrap().document.any_node(is_blue), in_hidden, "the file, {what}");
        }
    }
}

/// The patterns in the art of a brush and of an inline graphic in type count among those that a layer
/// shows, and so do the graphic's symbol and a symbol in the tile of such a pattern.
#[test]
fn the_tiles_of_brushes_and_inline_graphics_are_found() {
    let mut doc = Document::new(200.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let [dot, inked] = [(); 2].map(|()| shape(&mut doc, square.clone(), red(), Paint::None));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
    let stamp = vectorcraft_brush::Scatter { art: tiled(&mut doc, "Inked", inked), ..Default::default() };
    vectorcraft_brush::store(&mut doc, &[vectorcraft_brush::Brush { name: "Stamp".into(), kind: vectorcraft_brush::BrushKind::Scatter(stamp) }]);
    let mut stroked = shape(&mut doc, square, Paint::None, red());
    stroked.appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
    doc.insert(doc.default_layer(), 0, stroked).unwrap();
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
    let mark = tiled(&mut doc, "Set", instance);
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    let style = vectorcraft_doc::CharStyle::default();
    let mut t = vectorcraft_doc::TextObject::point(Point::new(20.0, 50.0), "O", style.clone());
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Mark"), style));
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
    doc.insert(doc.default_layer(), 0, text).unwrap();
    let shown = Shown::beyond_objects(&doc, doc.layers.iter().map(|l| &**l).collect());
    assert_eq!(shown.patterns, HashSet::from(["Inked".to_owned(), "Set".to_owned()]));
    assert_eq!(shown.symbols, HashSet::from(["Dot".to_owned(), "Mark".to_owned()]));
}

/// A type object that is one inline graphic showing `symbol` 40 points high, on a baseline at 70 points.
fn marked(doc: &mut Document, symbol: &str) -> Node {
    let style = vectorcraft_doc::CharStyle { size: 40.0, ..Default::default() };
    let mut t = vectorcraft_doc::TextObject::point(Point::new(20.0, 70.0), "", style.clone());
    t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(symbol), style)];
    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))
}

/// The symbols shown in type are in the file as their art, where the type places them and with a warning,
/// on a layer and in the tile of a pattern.
#[test]
fn the_symbols_in_type_are_written_as_their_art() {
    for in_tile in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), red(), Paint::None);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(square) });
        let mut text = marked(&mut doc, "Mark");
        if in_tile {
            text = tiled(&mut doc, "Tile", text);
        }
        doc.insert(doc.default_layer(), 0, text).unwrap();
        doc.resolve_inline_art();
        let drawn = red_columns(&doc);
        assert!(drawn.is_some(), "in a tile: {in_tile}");
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), drawn, "in a tile: {in_tile}");
        assert!(out.warnings.iter().any(|w| w == LIVE), "in a tile: {in_tile}: {:?}", out.warnings);
    }
}

/// The steps of a blend in a symbol that type shows are written with the fills that their groups have of
/// their own: the first step, a clipping group with the last key's red fill, covers its blue member.
#[test]
fn the_group_fills_of_blend_steps_in_type_are_written() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut doc = Document::new(200.0, 100.0);
    let left = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let clip = shape(&mut doc, left.clone(), Paint::None, Paint::None);
    let member = shape(&mut doc, left, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None);
    let mut window = Node::group(doc.alloc_id(), vec![clip.into(), member.into()]);
    window.set_clips(true);
    let last = shape(&mut doc, shapes::rectangle(Rect::new(100.0, 0.0, 120.0, 20.0)), red(), Paint::None);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![window.into(), last.into()], spec });
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(blend) });
    let text = marked(&mut doc, "Mark");
    doc.insert(doc.default_layer(), 0, text).unwrap();
    doc.resolve_inline_art();
    let drawn = red_columns(&doc);
    assert!(drawn.is_some());
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), drawn);
    assert!(!out.warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{:?}", out.warnings);
}

/// The patterns that only the art of a brush or of an inline graphic paints with count as shown. Those in
/// the art of a brush that only another brush's art is stroked with do not, as that stroke is drawn plain. A
/// graphic's symbols count also when the root of its art is hidden. Nothing counts through type or a stroke
/// that is hidden or at 0% opacity.
#[test]
fn art_in_brushes_and_inline_graphics_counts_as_shown() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    for (case, brush) in [("shown", "Inner"), ("shown", "Outer"), ("hidden", "Inner"), ("at 0% opacity", "Inner")] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let [first, second] = [(); 2].map(|()| shape(&mut doc, square.clone(), red(), Paint::None));
        let inked = tiled(&mut doc, "Inked", first);
        let mut set = tiled(&mut doc, "Set", second);
        set.visible = false;
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(set) });
        let stamp = |name: &str, art: Node| Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
        let mut drawn = |brush: &str| {
            let mut line = shape(&mut doc, square.clone(), Paint::None, red());
            line.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            line
        };
        let (within, mut stroked) = (drawn("Inner"), drawn(brush));
        vectorcraft_brush::store(&mut doc, &[stamp("Inner", inked), stamp("Outer", within)]);
        let mut text = marked(&mut doc, "Mark");
        for n in [&mut stroked, &mut text] {
            n.visible = case != "hidden";
            n.opacity = if case == "at 0% opacity" { 0.0 } else { 1.0 };
        }
        let root = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(stroked), Arc::new(text)]));
        let shown = Shown::by(&doc, vec![&root], true);
        assert_eq!(shown.patterns.contains("Inked"), case == "shown" && brush == "Inner", "{brush}, {case}");
        assert_eq!(shown.patterns.contains("Set"), case == "shown", "{brush}, {case}");
        assert_eq!(shown.symbols.contains("Mark"), case == "shown", "{brush}, {case}");
    }
}

/// The symbol that a hidden or transparent key of a blend shows counts as shown, as the blend's steps can
/// show it. In a group that of such an object does not.
#[test]
fn the_symbol_of_an_unseen_blend_key_counts_as_shown() {
    for (in_blend, hidden) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let dot = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let mut key = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        if hidden {
            key.visible = false;
        } else {
            key.opacity = 0.0;
        }
        let last = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), red(), Paint::None);
        let children = vec![Arc::new(key), Arc::new(last)];
        let kind = if in_blend { NodeKind::Blend { children, spec: Box::default() } } else { NodeKind::Group { children, clip: false } };
        let root = Arc::new(Node::new(doc.alloc_id(), kind));
        let shown = Shown::by(&doc, vec![&root], true);
        assert_eq!(shown.symbols.contains("Dot"), in_blend, "in a blend: {in_blend}, hidden: {hidden}");
    }
}

/// A symbol in the tile of a pattern that fills the pieces of a clipping path counts as written. A clipping
/// path of pieces with solid fills has none.
#[test]
fn a_symbol_in_the_tile_of_clipping_pieces_counts_as_written() {
    for painted in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let [mark, member] = [(); 2].map(|()| Arc::new(shape(&mut doc, square.clone(), red(), Paint::None)));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: mark });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut piece = tiled(&mut doc, "Tile", instance);
        if !painted {
            piece.appearance.set_fill(red());
        }
        let other = shape(&mut doc, square, red(), Paint::None);
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(piece), Arc::new(other)]);
        clip.extras_mut().clip_pieces = true;
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), member], clip: true });
        doc.insert(doc.default_layer(), 0, group).unwrap();
        assert_eq!(writes_live_objects(&doc, HiddenObjects::Layer), painted, "painted: {painted}");
    }
}

/// The template layers in a tile's art and in its symbols stay in place under an effect, as a layer's do,
/// and the art beside them moves.
#[test]
fn an_effect_in_a_tile_leaves_a_template_layer_in_place() {
    for in_symbol in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let [square, still] = [(20.0, 50.0), (150.0, 160.0)]
            .map(|(left, right)| Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(left, 20.0, right, 80.0)), red(), Paint::None)));
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![still]);
        }
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(sketch), square]);
        if in_symbol {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(art) });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
        }
        art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        let filled = tiled(&mut doc, "Tile", art);
        doc.insert(doc.default_layer(), 0, filled).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((60, 159)), "in a symbol: {in_symbol}");
    }
}

/// An effect still on a layer or symbol instance does not take in the art of the template layer in it,
/// and neither does a compound shape that holds the instance.
#[test]
fn an_effect_leaves_the_template_layer_in_its_object_in_place() {
    for (in_symbol, compound) in [(false, false), (true, false), (true, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(square)]);
        }
        let moved = effect("distort.transform", serde_json::json!({"moveH": 40}));
        if in_symbol {
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(sketch)]));
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art });
            let mut shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
            shown.appearance.effects.push(moved);
            if compound {
                shown = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
                shown.extras_mut().compound_shape = true;
                // An effect beside the instance, so that the document is baked.
                let mut other = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), red(), Paint::None);
                other.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 9})));
                doc.insert(doc.default_layer(), 0, other).unwrap();
            }
            doc.insert(doc.default_layer(), 0, shown).unwrap();
        } else {
            doc.insert(doc.default_layer(), 0, sketch).unwrap();
            Arc::make_mut(&mut doc.layers[0]).appearance.effects.push(moved);
        }
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((20, 79)), "in a symbol: {in_symbol}, compound: {compound}");
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "no other art loses the effect: {:?}", out.warnings);
    }
}

/// An effect on a layer, group or symbol instance moves the art beside a template layer in it, and the
/// template layer stays in place, below or above that art as before.
#[test]
fn an_effect_moves_the_art_beside_a_template_layer() {
    for place in ["a layer", "a group in a symbol", "an instance", "a group with an instance"] {
        for on_top in [false, true] {
            let mut doc = Document::new(200.0, 100.0);
            let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
            let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 80.0)), red(), Paint::None);
            let still = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 20.0, 160.0, 80.0)), red(), Paint::None);
            // Where the effect puts the square.
            let crossing = shape(&mut doc, shapes::rectangle(Rect::new(70.0, 0.0, 80.0, 30.0)), blue, Paint::None);
            let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
            if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
                (*template, *children) = (true, vec![Arc::new(still), Arc::new(crossing)]);
            }
            let mut art = vec![Arc::new(sketch), Arc::new(square)];
            if on_top {
                art.reverse();
            }
            let moved = effect("distort.transform", serde_json::json!({"moveH": 40}));
            if place == "a layer" {
                let layer = Arc::make_mut(&mut doc.layers[0]);
                *layer.children_mut().unwrap() = art;
                layer.appearance.effects.push(moved);
            } else {
                let mut group = Node::group(doc.alloc_id(), art);
                if place == "a group in a symbol" {
                    group.appearance.effects.push(moved.clone());
                }
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(group) });
                let mut shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
                if place == "a group with an instance" {
                    shown = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
                }
                if place != "a group in a symbol" {
                    shown.appearance.effects.push(moved);
                }
                doc.insert(doc.default_layer(), 0, shown).unwrap();
            }
            let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
            let back = crate::import(&out.bytes).unwrap().document;
            assert_eq!(red_columns(&back), Some((60, 159)), "{place}, template on top: {on_top}");
            assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{place}, template on top: {on_top}: {:?}", out.warnings);
            let drawn = vectorcraft_testkit::raster::render_region(&back, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).pixel(75, 25);
            let front = if on_top { [0, 0, 255, 255] } else { [255, 0, 0, 255] };
            assert!(vectorcraft_testkit::raster::channel_diff(drawn, front) < 24, "{place}, template on top: {on_top}: {drawn:?}");
        }
    }
}

/// A hidden symbol member omitted above a template layer leaves the effect on visible art below it, also
/// when the template layer itself is hidden and left out, and when a hidden layer shows the symbol in a tile.
#[test]
fn an_omitted_symbol_member_does_not_split_art_across_a_template() {
    for (hidden_sketch, in_hidden_tile) in [(false, false), (true, false), (false, true)] {
        let mut doc = Document::new(200.0, 100.0);
        let [below, mut above] = [20.0, 150.0].map(|x| shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let still = shape(&mut doc, shapes::rectangle(Rect::new(110.0, 20.0, 140.0, 80.0)), blue, Paint::None);
        above.visible = false;
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
        (*template, *children) = (true, vec![Arc::new(still)]);
        sketch.visible = !hidden_sketch;
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(sketch), Arc::new(above)]);
        art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
        doc.insert(doc.default_layer(), 0, instance.clone()).unwrap();
        if in_hidden_tile {
            let filled = tiled(&mut doc, "Tile", instance);
            let other = doc.add_layer(Some("Other"));
            doc.insert(Some(other), 0, filled).unwrap();
            doc.node_mut(other).unwrap().visible = false;
        }

        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        let back = crate::import(&out.bytes).unwrap().document;
        let what = format!("a hidden template layer: {hidden_sketch}, in a tile in a hidden layer: {in_hidden_tile}");
        assert_eq!(red_columns(&back), Some((60, 89)), "{what}");
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{what}");
    }
}

/// The hidden template layer that is left out of a symbol is not between the objects of a group below and
/// above the instance, with or without other art in the symbol, so the group's effect moves them.
#[test]
fn an_omitted_template_layer_in_a_symbol_is_not_between_art() {
    for with_art in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let [below, in_symbol, above] =
            [10.0, 45.0, 90.0].map(|x| shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None));
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        let still = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 20.0, 180.0, 80.0)), red(), Paint::None);
        let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
        (*template, *children) = (true, vec![Arc::new(still)]);
        sketch.visible = false;
        let mut art = vec![Arc::new(sketch)];
        if with_art {
            art.push(Arc::new(in_symbol));
        }
        let mut art = Node::group(doc.alloc_id(), art);
        art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(art) });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(instance), Arc::new(above)]);
        group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.insert(doc.default_layer(), 0, group).unwrap();

        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        let back = crate::import(&out.bytes).unwrap().document;
        assert_eq!(red_columns(&back), Some((50, 159)), "art in the symbol: {with_art}");
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "art in the symbol: {with_art}");
    }
}

/// Art on both sides of a template layer keeps its order around it, without the effect on them, so
/// that the art below does not cover the template layer.
#[test]
fn art_on_both_sides_of_a_template_layer_keeps_its_order() {
    let mut doc = Document::new(200.0, 100.0);
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    let page = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), green, Paint::None);
    let still = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    let over = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None);
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
    if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
        (*template, *children) = (true, vec![Arc::new(still)]);
    }
    let layer = Arc::make_mut(&mut doc.layers[0]);
    *layer.children_mut().unwrap() = vec![Arc::new(page), Arc::new(sketch), Arc::new(over)];
    layer.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let back = crate::import(&out.bytes).unwrap().document;
    assert_eq!(red_columns(&back), Some((20, 79)), "the template layer shows over the page");
    let drawn = vectorcraft_testkit::raster::render_region(&back, Rect::new(0.0, 0.0, 200.0, 100.0), 1.0).pixel(25, 25);
    assert!(vectorcraft_testkit::raster::channel_diff(drawn, [0, 0, 255, 255]) < 24, "the square above it: {drawn:?}");
    assert!(out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "the effect left out: {:?}", out.warnings);
}

/// A template layer with a red square from 150 to 160 points from the left.
fn sketch_layer(doc: &mut Document) -> Node {
    let still = shape(doc, shapes::rectangle(Rect::new(150.0, 20.0, 160.0, 80.0)), red(), Paint::None);
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
    if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
        (*template, *children) = (true, vec![Arc::new(still)]);
    }
    sketch
}

/// A blur that a group on the layers, in a symbol or in a tile loses because its art is on both sides of a
/// template layer is reported with the other raster effects left out. A hidden blur is not.
#[test]
fn a_raster_effect_lost_to_a_template_layer_is_reported() {
    for (place, visible) in ["a layer", "a symbol", "a tile"].into_iter().flat_map(|place| [(place, true), (place, false)]) {
        let mut doc = Document::new(200.0, 100.0);
        let [below, above] = [20.0, 100.0].map(|x| shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None));
        let sketch = sketch_layer(&mut doc);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(sketch), Arc::new(above)]);
        let blur = effect("blur.gaussian", serde_json::json!({"radius": 2}));
        group.appearance.effects.push(vectorcraft_doc::Effect { visible, ..blur });
        // An effect to apply in each place makes the export prepare the art there.
        let mut moved = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        let mut shown = Node::group(doc.alloc_id(), vec![Arc::new(moved), Arc::new(group)]);
        if place == "a symbol" {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Blurred".into(), art: Arc::new(shown) });
            shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Blurred".into(), xf: Affine::IDENTITY });
        } else if place == "a tile" {
            shown = tiled(&mut doc, "Tile", shown);
        }
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), visible, "{place}, visible: {visible}: {:?}", out.warnings);
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{place}, visible: {visible}: {:?}", out.warnings);
    }
}

/// A layer, sublayer or group whose only painted object is hidden has no shadow on the canvas. Where the file
/// shows that object, the shadow it is written without is reported. Hidden objects without paint, and those on a
/// layer of their own or left out, give no warning.
#[test]
fn the_shadow_of_hidden_objects_that_are_written_as_shown_is_reported() {
    for (hidden, painted, reported) in [
        (HiddenObjects::Visible, true, true),
        (HiddenObjects::Visible, false, false),
        (HiddenObjects::Layer, true, false),
        (HiddenObjects::Omit, true, false),
    ] {
        for place in ["a layer", "a sublayer", "a group"] {
            let mut doc = Document::new(200.0, 100.0);
            let fill = if painted { red() } else { Paint::None };
            let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 50.0)), fill, Paint::None);
            square.visible = false;
            let shadow = effect("stylize.dropShadow", serde_json::json!({}));
            let inner = match place {
                "a layer" => {
                    Arc::make_mut(&mut doc.layers[0]).appearance.effects.push(shadow);
                    square
                }
                _ => {
                    let mut holder = if place == "a group" {
                        Node::group(doc.alloc_id(), vec![])
                    } else {
                        Node::layer(doc.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(2))
                    };
                    holder.children_mut().unwrap().push(Arc::new(square));
                    holder.appearance.effects.push(shadow);
                    holder
                }
            };
            doc.insert(doc.default_layer(), 0, inner).unwrap();
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == RASTER_FX), reported, "{place}, {hidden:?}, painted: {painted}: {:?}", out.warnings);
        }
    }
}

/// An instance with a color of its own in the tile of a pattern that nothing is painted with does not keep the
/// art of its symbol from coming apart from a template layer, so the effect in the symbol moves that art. In a
/// tile that is drawn, such an instance does.
#[test]
fn a_changed_instance_in_an_unused_tile_does_not_keep_a_symbol_whole() {
    for drawn in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 80.0)), red(), Paint::None);
        let sketch = sketch_layer(&mut doc);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(sketch), Arc::new(square)]);
        group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Sketched".into(), art: Arc::new(group) });
        let [shown, mut changed] =
            [(); 2].map(|()| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY }));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        changed.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![1], fill: Some(blue), ..Default::default() }];
        let filled = tiled(&mut doc, "Tile", changed);
        doc.insert(doc.default_layer(), 0, shown).unwrap();
        if drawn {
            doc.insert(doc.default_layer(), 0, filled).unwrap();
        }
        assert_eq!(overridden_symbols(&doc).contains("Sketched"), drawn, "the tile is drawn: {drawn}");
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), drawn, "the tile is drawn: {drawn}: {:?}", out.warnings);
        if !drawn {
            assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((60, 159)));
        }
    }
}

/// A compound path whose paths are all hidden still paints, and Crop Marks go around hidden members, so
/// both count as art where hidden objects are left out. A plain group of hidden objects does not, and
/// neither does one whose only effect is off.
#[test]
fn a_compound_path_of_hidden_paths_counts_as_art() {
    let mut doc = Document::new(100.0, 100.0);
    let mut part = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    part.visible = false;
    let part = Arc::new(part);
    let compound = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![part.clone()], rule: FillRule::EvenOdd });
    let group = Node::group(doc.alloc_id(), vec![part]);
    let mut marked = group.clone();
    marked.appearance.effects.push(effect("cropMarks", serde_json::json!({})));
    let mut off = group.clone();
    off.appearance.effects.push(vectorcraft_doc::Effect { visible: false, ..effect("distort.transform", serde_json::json!({"moveH": 5})) });
    for (what, n, want) in [
        ("a compound path", compound, vec![false]),
        ("a group with Crop Marks", marked, vec![false]),
        ("a plain group", group, vec![]),
        ("a group whose effect is off", off, vec![]),
    ] {
        let mut runs = vec![];
        add_runs(&n, &Sketched::default(), LeftOut::from_file(true), &mut runs);
        assert_eq!(runs, want, "{what}");
    }
}

/// An object at 0% opacity is not in the file, so it does not count as art. Crop Marks go around it and
/// a Pathfinder effect takes it in, so there it counts, and it does in a clipping path too.
#[test]
fn an_object_at_no_opacity_counts_as_art_only_where_it_shapes_some() {
    let mut doc = Document::new(100.0, 100.0);
    let mut clear = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    clear.opacity = 0.0;
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
    let NodeKind::Layer { template, .. } = &mut sketch.kind else { panic!("expected a layer") };
    *template = true;
    let group = Node::group(doc.alloc_id(), vec![Arc::new(sketch), Arc::new(clear)]);
    let with = |id: &str| {
        let mut group = group.clone();
        group.appearance.effects.push(effect(id, serde_json::json!({})));
        group
    };
    let from_file = LeftOut::from_file(false);
    for (what, n, left_out, want) in [
        ("a plain group", group.clone(), from_file, vec![true]),
        ("a group with a Transform effect", with("distort.transform"), from_file, vec![true]),
        ("a group with Crop Marks", with("cropMarks"), from_file, vec![true, false]),
        ("a group with a Pathfinder effect", with("pathfinder.add"), from_file, vec![true, false]),
        ("a group with Trap", with("pathfinder.trap"), from_file, vec![true, false]),
        ("a group in a clipping path", group.clone(), LeftOut::default(), vec![true, false]),
    ] {
        let mut runs = vec![];
        add_runs(&n, &Sketched::default(), left_out, &mut runs);
        assert_eq!(runs, want, "{what}");
    }
}

/// An object or a template layer at 0% opacity does not keep the shown art of a layer, a group or a
/// symbol from coming apart from the template layer, so the effect around them moves that art.
#[test]
fn art_at_no_opacity_does_not_split_art_across_a_template() {
    for (place, clear_sketch) in ["a layer", "a group", "a symbol"].into_iter().flat_map(|place| [(place, false), (place, true)]) {
        let mut doc = Document::new(200.0, 100.0);
        let [below, mut above] = [20.0, 100.0].map(|x| shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let still = shape(&mut doc, shapes::rectangle(Rect::new(180.0, 20.0, 190.0, 80.0)), blue, Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
        (*template, *children) = (true, vec![Arc::new(still)]);
        (if clear_sketch { &mut sketch } else { &mut above }).opacity = 0.0;
        let art = vec![Arc::new(below), Arc::new(sketch), Arc::new(above)];
        let moved = effect("distort.transform", serde_json::json!({"moveH": 40}));
        if place == "a layer" {
            let layer = Arc::make_mut(&mut doc.layers[0]);
            *layer.children_mut().unwrap() = art;
            layer.appearance.effects.push(moved);
        } else {
            let mut group = Node::group(doc.alloc_id(), art);
            group.appearance.effects.push(moved);
            if place == "a symbol" {
                doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(group) });
                group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
            }
            doc.insert(doc.default_layer(), 0, group).unwrap();
        }
        let what = format!("{place}, a template layer at 0% opacity: {clear_sketch}");
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let back = crate::import(&out.bytes).unwrap().document;
        assert_eq!(red_columns(&back), Some((60, if clear_sketch { 169 } else { 89 })), "{what}");
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{what}: {:?}", out.warnings);
    }
}

/// Crop Marks around the hidden member of a group stay in the file beside a template layer in the group,
/// though the member is left out. So do those of an instance of a symbol with a member at 0% opacity.
#[test]
fn crop_marks_around_an_omitted_member_stay_beside_a_template_layer() {
    let paths = |marks: bool, in_symbol: bool| {
        let mut doc = Document::new(200.0, 100.0);
        let [mut off, still] = [80.0, 100.0].map(|x| shape(&mut doc, shapes::rectangle(Rect::new(x, 40.0, x + 10.0, 60.0)), red(), Paint::None));
        (off.visible, off.opacity) = if in_symbol { (true, 0.0) } else { (false, 1.0) };
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
        (*template, *children) = (true, vec![Arc::new(still)]);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(sketch), Arc::new(off)]);
        if in_symbol {
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(group) });
            group = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
        }
        if marks {
            group.appearance.effects.push(effect("cropMarks", serde_json::json!({})));
        }
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        let mut paths = 0;
        crate::import(&out.bytes).unwrap().document.walk(|n| paths += usize::from(n.path_data().is_some()));
        paths
    };
    for in_symbol in [false, true] {
        assert!(paths(true, in_symbol) > paths(false, in_symbol), "in a symbol: {in_symbol}");
    }
}

/// A template between parts of a clipping path causes a warning when an effect on its outline is lost.
#[test]
fn a_template_inside_the_clipping_outline_reports_lost_geometry() {
    for geometry in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let below = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        let still = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        let above = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(still)]);
        }
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(sketch), Arc::new(above)]);
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        clip.appearance = Appearance::basic(blue, Paint::None, 0.0).into();
        if geometry {
            clip.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        }
        let shown = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 100.0, 90.0)), red(), Paint::None);
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
        doc.insert(doc.default_layer(), 0, group).unwrap();

        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), geometry, "{:?}", out.warnings);
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((20, 79)), "geometry: {geometry}");
    }
}

/// The file holds no art of a symbol that only a clipping path shows, so nothing of it is reported.
#[test]
fn a_symbol_used_only_to_clip_has_no_template_loss_warning() {
    let mut doc = Document::new(200.0, 100.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    let below = shape(&mut doc, square.clone(), red(), Paint::None);
    let still = shape(&mut doc, square.clone(), red(), Paint::None);
    let above = shape(&mut doc, square.clone(), red(), Paint::None);
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
    if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
        (*template, *children) = (true, vec![Arc::new(still)]);
    }
    let mut art = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(sketch), Arc::new(above)]);
    art.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clip".into(), art: Arc::new(art) });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Clip".into(), xf: Affine::IDENTITY });
    let shown = shape(&mut doc, square, red(), Paint::None);
    let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(instance), Arc::new(shown)], clip: true });
    doc.insert(doc.default_layer(), 0, group).unwrap();

    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{:?}", out.warnings);
}

/// The fill and stroke of a clipping group draw around the template layer in it, also without other art
/// there, so leaving them out is reported.
#[test]
fn paint_left_out_of_a_clipping_group_with_a_template_layer_is_reported() {
    for painted in [false, true] {
        let mut doc = Document::new(200.0, 100.0);
        let clip = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Paint::None, Paint::None);
        let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(square)]);
        }
        let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(sketch)], clip: true });
        if painted {
            // A fill below the contents and a stroke above them.
            let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
            group.appearance = Appearance::basic(blue.clone(), blue, 2.0).into();
            group.appearance.set_contents_at(1);
        }
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), painted, "{:?}", out.warnings);
    }
}

/// A clipping path of two stroked squares paints over a template layer that it clips while the squares
/// overlap. Apart they show no stroke, and the template layer is all that the group draws.
#[test]
fn strokes_of_clipping_pieces_apart_do_not_cover_a_template_layer() {
    for (second, parts) in [(30.0, vec![false, true, false]), (120.0, vec![true])] {
        let mut doc = Document::new(200.0, 100.0);
        let square = |x: f64| shapes::rectangle(Rect::new(x, 10.0, x + 40.0, 50.0));
        let pieces = [10.0, second].map(|x| Arc::new(shape(&mut doc, square(x), Paint::None, red())));
        let mut clip = Node::group(doc.alloc_id(), pieces.to_vec());
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        let member = shape(&mut doc, square(20.0), red(), Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
        if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
            (*template, *children) = (true, vec![Arc::new(member)]);
        }
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(sketch)], clip: true });
        let mut runs = vec![];
        add_runs(&group, &Sketched::default(), LeftOut::default(), &mut runs);
        assert_eq!(runs, parts, "second square from {second}");
    }
}

/// A template inside the clipping path can cause the clipping group's own appearance to be lost, also when
/// hidden objects are left out.
#[test]
fn a_template_in_the_clipping_path_reports_lost_group_appearance() {
    for painted in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let outline = shape(&mut doc, square.clone(), Paint::None, Paint::None);
        let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { template, children, .. } = &mut sketch.kind else { panic!("expected a layer") };
        (*template, *children) = (true, vec![Arc::new(outline)]);
        let clip = Node::group(doc.alloc_id(), vec![Arc::new(sketch)]);
        let member = shape(&mut doc, square, red(), Paint::None);
        let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        if painted {
            group.appearance = Appearance::basic(red(), red(), 2.0).into();
        }
        doc.insert(doc.default_layer(), 0, group).unwrap();

        for hidden in [HiddenObjects::Layer, HiddenObjects::Omit] {
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), painted, "{hidden:?}: {:?}", out.warnings);
        }
    }
}

/// The effect of a template layer applies to its art, except for a template layer in it, so nothing is
/// reported.
#[test]
fn an_effect_of_a_template_layer_itself_is_kept() {
    let mut doc = Document::new(200.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
    if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
        (*template, *children) = (true, vec![Arc::new(square)]);
    }
    sketch.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
    let id = sketch.id;
    doc.insert(doc.default_layer(), 0, sketch).unwrap();
    let check = |doc: &Document, last: u32| {
        let out = export_legacy_ai(doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(red_columns(&crate::import(&out.bytes).unwrap().document), Some((60, last)));
        assert!(!out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN), "{:?}", out.warnings);
    };
    check(&doc, 119);
    // Another template layer in it stays in place, above the square.
    let still = shape(&mut doc, shapes::rectangle(Rect::new(150.0, 20.0, 160.0, 80.0)), red(), Paint::None);
    let mut inner = Node::layer(doc.alloc_id(), "Inner sketch", vectorcraft_doc::LayerColor::Preset(3));
    if let NodeKind::Layer { template, children, .. } = &mut inner.kind {
        (*template, *children) = (true, vec![Arc::new(still)]);
    }
    doc.insert(Some(id), usize::MAX, inner).unwrap();
    check(&doc, 159);
}

/// The effect of a symbol's art or of an instance that a template layer in the art keeps from being
/// applied is reported when the file holds the instance. Pathfinder effects on an instance are inactive.
#[test]
fn an_effect_left_out_of_a_symbol_is_reported_only_when_the_file_holds_it() {
    for (on_instance, effect_id) in [(false, "distort.transform"), (true, "distort.transform"), (true, "pathfinder.add")] {
        for (visible, hidden, reported) in
            [(true, HiddenObjects::Omit, true), (false, HiddenObjects::Omit, false), (false, HiddenObjects::Layer, true)]
        {
            let mut doc = Document::new(200.0, 100.0);
            let [below, still, above] =
                [20.0, 60.0, 100.0].map(|x| Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None)));
            let mut sketch = Node::layer(doc.alloc_id(), "Sketch", vectorcraft_doc::LayerColor::Preset(2));
            if let NodeKind::Layer { template, children, .. } = &mut sketch.kind {
                (*template, *children) = (true, vec![still]);
            }
            let mut art = Node::group(doc.alloc_id(), vec![below, Arc::new(sketch), above]);
            let effect = effect(effect_id, serde_json::json!({"moveH": 5}));
            let mut shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sketched".into(), xf: Affine::IDENTITY });
            shown.visible = visible;
            (if on_instance { &mut shown } else { &mut art }).appearance.effects.push(effect);
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Sketched".into(), art: Arc::new(art) });
            doc.insert(doc.default_layer(), 0, shown).unwrap();
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
            let warned = out.warnings.iter().any(|w| w == TEMPLATE_BETWEEN);
            assert_eq!(
                warned,
                reported && effect_id != "pathfinder.add",
                "{effect_id} on the instance: {on_instance}, visible: {visible}, {hidden:?}: {:?}",
                out.warnings
            );
        }
    }
}

/// A layer with Crop Marks is still written as a layer, which holds its art and the marks.
#[test]
fn a_layer_with_crop_marks_stays_a_layer() {
    let mut doc = Document::new(200.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    doc.insert(doc.default_layer(), 0, square).unwrap();
    let layer = Arc::make_mut(&mut doc.layers[0]);
    layer.name = Some("Cut".into());
    layer.appearance.effects.push(effect("cropMarks", serde_json::json!({})));
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    let mut back = crate::import(&out.bytes).unwrap().document;
    assert_eq!(back.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect::<Vec<_>>(), ["Cut"]);
    // The eight marks in process inks make the read document a CMYK one, which shows red in inks.
    back.color_mode = ColorMode::Rgb;
    assert_eq!(red_columns(&back), Some((20, 79)), "the layer's art");
    let mut paths = 0;
    back.walk(|n| paths += usize::from(n.path_data().is_some()));
    assert!(paths > 1, "the marks beside the square");
}

/// A symbol instance that the file leaves out, beside art whose effect is applied, is not reported as
/// written as its art. One that goes to a hidden layer is.
#[test]
fn a_live_object_is_reported_only_when_the_file_holds_it() {
    let mut doc = Document::new(200.0, 100.0);
    let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
    let mark = square.clone();
    square.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
    doc.insert(doc.default_layer(), 0, square).unwrap();
    doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
    let mut shown = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    shown.visible = false;
    doc.insert(doc.default_layer(), 0, shown).unwrap();
    for (hidden, reported) in [(HiddenObjects::Omit, false), (HiddenObjects::Layer, true)] {
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == LIVE), reported, "{hidden:?}: {:?}", out.warnings);
    }
}

/// A symbol instance that is the clipping path of a group is not written as art, and it has no outline
/// to clip by, so the file holds none of the clipped art either. No live object is reported then.
#[test]
fn a_live_object_that_clips_or_is_clipped_away_is_not_reported() {
    for (instance_clips, instance_clipped, reported) in [(true, false, false), (true, true, false), (false, true, true)] {
        let mut doc = Document::new(200.0, 100.0);
        // An effect beside the group, so that the document is baked.
        let mut square = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None);
        let mark = square.clone();
        square.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 40})));
        doc.insert(doc.default_layer(), 0, square).unwrap();
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let members = [instance_clips, instance_clipped].map(|instance| {
            Arc::new(if instance {
                Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })
            } else {
                shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), red(), Paint::None)
            })
        });
        let clipped = Node::new(doc.alloc_id(), NodeKind::Group { children: members.to_vec(), clip: true });
        doc.insert(doc.default_layer(), 0, clipped).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let live = out.warnings.iter().any(|w| w == LIVE);
        assert_eq!(live, reported, "clipping path: {instance_clips}, clipped: {instance_clipped}: {:?}", out.warnings);
    }
}

/// A foreign legacy file is checked against its printed page. Both process and spot
/// image masks keep their editable color and layer, and the spot ink keeps its swatch.
#[test]
fn a_colorized_image_mask_from_another_app_comes_in_from_its_layers() {
    let spot = Paint::Solid { color: Color::cmyk(0.0, 0.5, 1.0, 0.0), swatch: Some("Spot Test".into()), tint: 1.0 };
    for paint in [Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)), spot.clone()] {
        let mut doc = Document::new(200.0, 100.0);
        doc.layers.clear();
        if paint == spot {
            doc.swatches.push(vectorcraft_color::Swatch {
                name: "Spot Test".into(),
                paint: Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)),
                global: true,
                spot: true,
            });
        }
        let layer = doc.add_layer(Some("Art"));
        let mask: Vec<u8> = "1001011001101001".bytes().map(|b| if b == b'1' { 0 } else { 255 }).collect();
        let bitmap = colorized_image(&mut doc, (8, 2), mask, &paint, (10.0, 10.0));
        doc.insert(Some(layer), usize::MAX, bitmap).unwrap();
        let text = String::from_utf8(write(&doc).bytes).unwrap();
        let own = format!("%%DocumentSuppliedResources: procset {PROCSET}\n");
        assert!(text.contains(&own), "{text}");
        let read = crate::import(text.replace(&own, "").as_bytes()).unwrap();
        assert!(read.warnings.is_empty(), "{:?}", read.warnings);
        assert_eq!(read.document.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect::<Vec<_>>(), ["Art"]);
        let mut found = vec![];
        read.document.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                found.push((read.document.image_blob(im).and_then(ImageBlob::gray_source).is_some(), n.extras().colorize.as_deref().cloned()));
            }
        });
        if paint == spot {
            let swatch = read.document.swatch("Spot Test").unwrap();
            assert!(swatch.spot && swatch.global);
            assert_eq!(swatch.paint, Paint::solid(Color::cmyk(0.0, 0.5, 1.0, 0.0)));
        }
        assert_eq!(found, [(true, Some(paint))]);
    }
}

#[test]
fn oversized_sliced_symbol_reports_the_omitted_instance() {
    use vectorcraft_doc::{OpacityMask, Symbol, SymbolNineSlice};

    let mut doc = Document::new(200.0, 100.0);
    let leaf = Arc::new(shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), red(), Paint::None));
    let inner = Arc::new(Node::group(doc.alloc_id(), vec![leaf; 1_500]));
    let mask = OpacityMask::new(Node::group(doc.alloc_id(), vec![inner; 1_500]), true);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), gradient, Paint::None);
    art.extras_mut().mask = Some(Box::new(mask));
    doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    doc.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));
    let xf = Affine::scale_non_uniform(2.0, 1.5);
    assert!(doc.place_symbol_art("S", &doc.symbols[0].art, xf).is_none());
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
    doc.insert(doc.default_layer(), usize::MAX, instance).unwrap();
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    assert!(out.warnings.iter().any(|w| w == crate::scene::SYMBOLS_LEFT_OUT));
    assert!(!out.warnings.iter().any(|w| w == DEEP_ART));
    assert_eq!(String::from_utf8(out.bytes).unwrap().matches("\nf\n").count(), 0);
}

/// Symbols in symbols are written until the file's symbol instances hold the most objects they may.
/// Each instance past that is left out, with one warning. One that does not fit takes nothing from what
/// a later, smaller one has left, which keeps the color a Repeater sampled for it.
#[test]
fn symbols_in_symbols_past_the_object_limit_are_left_out_with_a_warning() {
    use vectorcraft_doc::{MAX_SYMBOL_NODES, Symbol};

    let mut doc = Document::new(200.0, 100.0);
    let instance =
        |doc: &mut Document, symbol: &str| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let square = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None);
    doc.symbols.push(Symbol { dynamic: false, name: "S0".into(), art: Arc::new(square) });
    for (name, below) in [("S1", "S0"), ("S2", "S1")] {
        let children = (0..10).map(|_| Arc::new(instance(&mut doc, below))).collect();
        let art = Node::group(doc.alloc_id(), children);
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    let fan = instance(&mut doc, "S2");
    let mut recolored = instance(&mut doc, "S0");
    recolored.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
    for n in [fan, recolored] {
        doc.insert(doc.default_layer(), usize::MAX, n).unwrap();
    }
    let run = |used: u64| {
        let mut w = Writer::new(&doc, Affine::IDENTITY, &LegacyAiOptions::default());
        w.symbol_nodes = used;
        assert!(doc.layers.iter().any(|l| w.layer(l)));
        let fills = w.body.lines().filter(|l| *l == "f").count();
        (fills, w.warnings.iter().any(|w| w == crate::scene::SYMBOLS_LEFT_OUT), w.body)
    };
    // The groups of `S2` and its ten `S1` hold 11 objects each, and each square is one.
    let all = 11 + 10 * 11 + 10 * 10 + 1;
    let whole = run(0);
    assert_eq!((whole.0, whole.1), (101, false), "{}", whole.2);
    assert_eq!(run(MAX_SYMBOL_NODES - all), whole);
    // One object short, the recolored square is left out. With 30, the first `S1` and eight of its
    // squares fit. With 20, no `S1` fits, and the recolored square does.
    for (left, squares) in [(all - 1, 100), (30, 8), (20, 1)] {
        let (fills, warned, body) = run(MAX_SYMBOL_NODES - left);
        assert_eq!((fills, warned), (squares, true), "room for {left}: {body}");
        assert_eq!(body.contains("0 1 0 Xa"), left == 20, "room for {left}: {body}");
    }
}

/// A CMYK image has the colors a fill of its inks has.
#[test]
fn cmyk_images_have_the_colors_the_canvas_shows() {
    let mut doc = Document::new(100.0, 100.0);
    let inks = vectorcraft_doc::cmyk::Inks::new(1, 1, vec![204, 51, 0, 26]).unwrap();
    doc.images.insert("pic".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    let im = ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, n).unwrap();
    vectorcraft_color::cms::with_active(Arc::new(vectorcraft_color::cms::Cms::default()), || {
        let file = String::from_utf8(write(&doc).bytes).unwrap();
        let hex = file.split(" XI\n%").nth(1).and_then(|s| s.lines().next()).expect("an image");
        let got: Vec<u8> = (0..3).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
        let fill = Color::cmyk(0.8, 0.2, 0.0, 26.0 / 255.0).to_rgba8(1.0);
        assert_eq!(got.len(), 3);
        assert!(got.iter().zip(fill).all(|(a, b)| a.abs_diff(b) <= 2), "{got:?}, not {fill:?}");
    });
}

/// The notes of objects are left out with one warning, and their paths are still copied to the
/// clipboard. An object without any data gives no warning.
#[test]
fn the_data_of_objects_is_left_out_with_one_warning() {
    for noted in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        for x in [10.0, 50.0] {
            let mut n = shape(&mut doc, shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), red(), Paint::None);
            if noted {
                n.edit_attrs(|a| a.note = "Cut twice".into());
            }
            doc.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let warnings = out.warnings.iter().filter(|w| *w == NOT_IN_LEGACY_FILES).count();
        assert_eq!(warnings, usize::from(noted), "with notes: {noted}");
        let written = out.bytes.clone();
        assert_eq!(out.into_clipboard_paths(), Some(written), "with notes: {noted}");
    }
}

/// Data gives a warning only where the file holds its object: in the art of a symbol that shows, not of one
/// that no object shows, and in a hidden object unless those are left out.
#[test]
fn data_of_objects_that_the_file_does_not_hold_gives_no_warning() {
    let warned = |hides: bool, shows: bool, hidden: HiddenObjects| {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut noted = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red(), Paint::None);
        noted.edit_attrs(|a| a.note = "Cut twice".into());
        doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(noted) });
        let plain = shape(&mut doc, shapes::rectangle(Rect::new(50.0, 10.0, 70.0, 30.0)), red(), Paint::None);
        doc.insert(Some(layer), usize::MAX, plain).unwrap();
        if shows {
            let mut mark = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            mark.visible = !hides;
            doc.insert(Some(layer), usize::MAX, mark).unwrap();
        }
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden, ..LegacyAiOptions::default() }).unwrap();
        out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES)
    };
    assert!(!warned(false, false, HiddenObjects::Layer), "a symbol without an instance");
    assert!(warned(false, true, HiddenObjects::Omit), "a symbol with an instance that shows");
    assert!(warned(true, true, HiddenObjects::Layer), "a hidden instance on a layer of its own");
    assert!(!warned(true, true, HiddenObjects::Omit), "a hidden instance that is left out");
}

/// The file has the outlines of the members of a compound path and of a clipping path also where they are hidden
/// or clear, so data on them gives the warning. The members are not painted themselves, so data in their
/// patterns gives none.
#[test]
fn data_of_hidden_members_and_clipping_paths_gives_a_warning() {
    type Change = fn(&mut Node);
    let hide: Change = |n| n.visible = false;
    let clear: Change = |n| n.opacity = 0.0;
    let patterned: Change = |n| n.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Dots"), Paint::None, 0.0).into();
    let note: Change = |n| n.edit_attrs(|a| a.note = "Cut twice".into());
    let changes: [(&str, bool, Change, [bool; 3]); _] = [
        ("shown", true, |_| {}, [true; 3]),
        ("hidden", true, hide, [true, true, false]),
        ("clear", true, clear, [true, true, false]),
        ("hidden and without a note", false, hide, [false; 3]),
        ("with a noted pattern", false, patterned, [false, true, true]),
    ];
    for (what, noted, change, found) in changes {
        for (holder, found) in ["a compound path", "a clipping group", "a group"].into_iter().zip(found) {
            let mut doc = noted_resources();
            let mut inner = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red(), Paint::None);
            change(&mut inner);
            if noted {
                note(&mut inner);
            }
            inner.set_clipping_path(holder == "a clipping group");
            let other = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 50.0, 50.0)), red(), Paint::None);
            let children = vec![Arc::new(inner), Arc::new(other)];
            let kind = match holder {
                "a compound path" => NodeKind::Compound { children, rule: FillRule::EvenOdd },
                _ => NodeKind::Group { children, clip: holder == "a clipping group" },
            };
            let mut n = Node::new(doc.alloc_id(), kind);
            if holder == "a compound path" {
                n.appearance = Appearance::basic(red(), Paint::None, 0.0).into();
            }
            doc.insert(doc.default_layer(), 0, n).unwrap();
            let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
            assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), found, "a path {what} in {holder}");
        }
    }
}

/// A hidden clipping path that is a group clips by its visible members, at any depth, and by all paths of a
/// compound path in it. Data on those objects gives the warning. Data on a hidden member, on a guide and on the
/// art that a clip group in it clips gives none, because the file does not have their outlines.
#[test]
fn data_in_a_hidden_clipping_group_gives_a_warning_where_it_shapes_the_clip() {
    type Make = fn(&mut Document, Node, Node) -> Node;
    fn group(doc: &mut Document, children: Vec<Node>) -> Node {
        Node::group(doc.alloc_id(), children.into_iter().map(Arc::new).collect())
    }
    fn hidden(mut n: Node) -> Node {
        n.visible = false;
        n
    }
    // Each makes the clipping path of an object with a note and one without.
    let cases: [(&str, bool, Make); _] = [
        ("a member", true, |doc, noted, plain| group(doc, vec![noted, plain])),
        ("a hidden member", false, |doc, noted, plain| group(doc, vec![hidden(noted), plain])),
        ("a clear member", true, |doc, mut noted, plain| {
            noted.opacity = 0.0;
            group(doc, vec![noted, plain])
        }),
        ("a member of a group in it", true, |doc, noted, plain| {
            let inner = group(doc, vec![noted]);
            group(doc, vec![inner, plain])
        }),
        ("a member of a hidden group in it", false, |doc, noted, plain| {
            let inner = group(doc, vec![noted]);
            group(doc, vec![hidden(inner), plain])
        }),
        ("a hidden path of a compound path in it", true, |doc, noted, plain| {
            let children = vec![Arc::new(hidden(noted)), Arc::new(plain)];
            let compound = Node::new(doc.alloc_id(), NodeKind::Compound { children, rule: FillRule::EvenOdd });
            group(doc, vec![compound])
        }),
        ("the hidden clipping path of a clip group in it", true, |doc, noted, plain| {
            let mut inner = group(doc, vec![hidden(noted), plain]);
            inner.set_clips(true);
            group(doc, vec![inner])
        }),
        ("the clipped art of a clip group in it", false, |doc, noted, plain| {
            let mut inner = group(doc, vec![plain, noted]);
            inner.set_clips(true);
            group(doc, vec![inner])
        }),
        ("a key of a blend in it", true, |doc, noted, plain| {
            let children = vec![Arc::new(noted), Arc::new(plain)];
            let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::default() });
            group(doc, vec![blend])
        }),
        ("a guide in it", false, |doc, mut noted, plain| {
            if let NodeKind::Path { guide, .. } = &mut noted.kind {
                *guide = true;
            }
            group(doc, vec![noted, plain])
        }),
    ];
    for (what, found, make) in cases {
        let mut doc = Document::new(100.0, 100.0);
        let mut noted = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red(), Paint::None);
        noted.edit_attrs(|a| a.note = "Cut twice".into());
        let plain = shape(&mut doc, shapes::rectangle(Rect::new(40.0, 10.0, 60.0, 30.0)), red(), Paint::None);
        let clip = hidden(make(&mut doc, noted, plain));
        let art = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 70.0, 50.0)), red(), Paint::None);
        let mut n = group(&mut doc, vec![clip, art]);
        n.set_clips(true);
        doc.insert(doc.default_layer(), 0, n).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), found, "{what}: {:?}", out.warnings);
    }
}

/// A clipping group or layer whose clipping path has no outline hides the objects it clips, so the file does not
/// have them and data on them gives no warning. The frame of its type is still painted, so data on the type does.
/// Where the outline comes from strokes that a symbol instance scales, each instance counts with its own scale.
#[test]
fn data_of_objects_that_a_clip_without_an_outline_hides_gives_no_warning() {
    for layer in [false, true] {
        for (what, guide, framed, noted, warned) in [
            ("a path", false, false, "art", true),
            ("a guide", true, false, "art", false),
            ("type without characters in a painted frame", false, true, "art", false),
            ("type without characters in a painted frame", false, true, "clip", true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let frame = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
            let mut clip = if framed {
                let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
                text.kind = vectorcraft_doc::TextKind::Area { frame };
                text.type_path_paint = Some(Box::new(Appearance::basic(red(), Paint::None, 0.0)));
                Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
            } else {
                shape(&mut doc, frame, Paint::None, Paint::None)
            };
            if let NodeKind::Path { guide: is_guide, .. } = &mut clip.kind {
                *is_guide = guide;
            }
            clip.set_clipping_path(true);
            assert_eq!(super::hides_clipped(&clip), what != "a path", "{what}");
            let mut art = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 50.0, 50.0)), red(), Paint::None);
            (if noted == "art" { &mut art } else { &mut clip }).edit_attrs(|a| a.note = "Cut twice".into());
            let children = vec![Arc::new(clip), Arc::new(art)];
            if layer {
                let holder = Arc::make_mut(&mut doc.layers[0]);
                *holder.children_mut().unwrap() = children;
                holder.set_clips(true);
            } else {
                let group = Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true });
                doc.insert(doc.default_layer(), 0, group).unwrap();
            }
            let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
            assert_eq!(
                out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES),
                warned,
                "{what}, a layer: {layer}, the {noted} has a note: {:?}",
                out.warnings
            );
            // The square that is clipped reaches past the frame.
            let image = vectorcraft_testkit::raster::render_region(&crate::import(&out.bytes).unwrap().document, doc.artboards[0].rect, 1.0);
            let red_at = |x, y| vectorcraft_testkit::raster::channel_diff(image.pixel(x, y), [255, 0, 0, 255]) < 24;
            assert_eq!((red_at(20, 20), red_at(40, 40)), (!guide, false), "{what}, a layer: {layer}");
        }
    }
    // Two bars that their outlined strokes widen overlap at four times the stroke width. With more scales than are
    // looked at, the clipped art counts as shown.
    let narrow = |count: usize| (1..=count).map(|k| 1.0 - k as f64 / 1000.0).collect::<Vec<_>>();
    for changed in [false, true] {
        for (scales, warned) in [
            (vec![1.0], false),
            (vec![4.0], true),
            (vec![1.0, 4.0], true),
            (vec![4.0, 1.0], true),
            (narrow(MAX_STROKE_SCALES), false),
            (narrow(MAX_STROKE_SCALES + 1), true),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let bars = [10.0, 40.0].map(|x| {
                let mut bar = shape(&mut doc, shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 50.0)), Paint::None, red());
                bar.appearance.stroke_mut().unwrap().width = 10.0;
                bar.appearance.effects.push(effect("path.outlineStroke", serde_json::json!({})));
                Arc::new(bar)
            });
            let mut clip = Node::group(doc.alloc_id(), bars.to_vec());
            clip.extras_mut().clip_intersect = true;
            let mut art = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 90.0, 90.0)), red(), Paint::None);
            art.edit_attrs(|a| a.note = "Cut twice".into());
            let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(group)]));
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Bars".into(), art, dynamic: true });
            for &scale in &scales {
                let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Bars".into(), xf: Affine::IDENTITY });
                n.scale_art_strokes(scale);
                let change = changed.then(|| vectorcraft_doc::SymbolOverride { path: vec![0, 1], opacity: Some(0.5), ..Default::default() });
                n.extras_mut().symbol_overrides.extend(change);
                doc.insert(doc.default_layer(), 0, n).unwrap();
            }
            let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
            let found = out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES);
            assert_eq!(found, warned, "strokes scaled by {scales:?}, changed: {changed}: {:?}", out.warnings);
        }
    }
}

/// The file has the Crop Marks and strokes of a clipping path without an outline, so data on that path, or on the
/// pieces of it that they belong to, gives the warning. Data on a path or piece that the file has nothing of gives
/// none, and neither does data on the art that the path hides.
#[test]
fn data_of_a_clip_without_an_outline_gives_a_warning_where_its_marks_or_strokes_show() {
    type Make = fn(&mut Document) -> Node;
    fn noted(mut n: Node) -> Node {
        n.edit_attrs(|a| a.note = "Cut twice".into());
        n
    }
    fn marked(mut n: Node) -> Node {
        n.appearance.effects.push(effect("cropMarks", serde_json::json!({})));
        n
    }
    fn type_of(doc: &mut Document, text: &str, stroke: Paint) -> Node {
        let style = CharStyle { stroke, stroke_width: 2.0, ..CharStyle::default() };
        let mut text = TextObject::point(Point::ZERO, text, style);
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)) };
        Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
    }
    fn square(doc: &mut Document, x: f64) -> Node {
        shape(doc, shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), Paint::None, red())
    }
    fn line(doc: &mut Document, y: f64) -> Node {
        shape(doc, shapes::line(Point::new(10.0, y), Point::new(30.0, y)), Paint::None, red())
    }
    fn pieces(doc: &mut Document, members: Vec<Node>, overlap: bool) -> Node {
        let mut group = Node::group(doc.alloc_id(), members.into_iter().map(Arc::new).collect());
        group.extras_mut().clip_pieces = true;
        group.extras_mut().clip_intersect = overlap;
        group
    }
    // Each makes the clipping path. Then: whether the file has something of it, and whether the warning is given.
    let cases: [(&str, Make, bool, bool); _] = [
        ("empty type with marks", |doc| noted(marked(type_of(doc, "", Paint::None))), true, true),
        ("empty type", |doc| noted(type_of(doc, "", Paint::None)), false, false),
        ("empty type with a stroke", |doc| noted(type_of(doc, "", red())), false, false),
        ("a space with a stroke", |doc| noted(type_of(doc, " ", red())), true, true),
        (
            "a space with a stroke and a fill of a pattern with a note",
            |doc| {
                let mut n = type_of(doc, " ", red());
                if let NodeKind::Text(t) = &mut n.kind {
                    t.runs[0].style.fill = vectorcraft_doc::pattern::pattern_paint("Dots");
                }
                n
            },
            true,
            false,
        ),
        (
            "a group with marks around empty type",
            |doc| {
                let text = type_of(doc, "", Paint::None);
                noted(marked(pieces(doc, vec![text], false)))
            },
            true,
            true,
        ),
        (
            "a piece with marks beside one that it does not overlap",
            |doc| {
                let members = vec![noted(marked(square(doc, 10.0))), square(doc, 40.0)];
                pieces(doc, members, true)
            },
            true,
            true,
        ),
        (
            "a piece that one with marks does not overlap",
            |doc| {
                let members = vec![marked(square(doc, 10.0)), noted(square(doc, 40.0))];
                pieces(doc, members, true)
            },
            true,
            false,
        ),
        (
            "a stroked line in a group of two",
            |doc| {
                let members = vec![noted(line(doc, 10.0)), line(doc, 20.0)];
                pieces(doc, members, false)
            },
            true,
            true,
        ),
        ("empty type with marks that hides art with a note", |doc| marked(type_of(doc, "", Paint::None)), true, false),
    ];
    for (what, make, written, warned) in cases {
        let mut doc = noted_resources();
        let mut clip = make(&mut doc);
        clip.set_clipping_path(true);
        assert!(super::hides_clipped(&clip), "{what}");
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(5.0, 5.0, 50.0, 50.0)), red(), Paint::None);
        if what.ends_with("hides art with a note") {
            art = noted(art);
        }
        let group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), warned, "{what}: {:?}", out.warnings);
        let mut paths = 0;
        for layer in &crate::import(&out.bytes).unwrap().document.layers {
            layer.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        }
        // A text object starts with `To`.
        let texts = out.bytes.windows(4).filter(|w| w == b" To\n").count();
        assert_eq!(paths + texts > 0, written, "{what}: {paths} paths and {texts} text objects in the file");
    }
}

/// A Pathfinder effect takes in the outlines of objects at 0% opacity, so data on one gives a warning there,
/// also when a symbol instance makes the object clear. The paint of such an object does not show, so data in its
/// pattern gives none, and neither does data on a clear object that is hidden or without such an effect, nor on an
/// image in a clear group, which the effect leaves out. Crop Marks go around all of these objects, so data on each
/// of them gives a warning there.
#[test]
fn data_of_a_clear_object_gives_a_warning_where_a_pathfinder_effect_or_crop_marks_take_it_in() {
    let (merge, marks) = (Some("pathfinder.subtract"), Some("cropMarks"));
    for holder in ["none", "none, hidden", "a group that holds an image", "an instance that makes it clear", "a clear instance"] {
        for (used_by, tiled) in [(merge, false), (merge, true), (marks, false), (marks, true), (None, false)] {
            let mut doc = noted_resources();
            let back = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), red(), Paint::None);
            let fill = if tiled { vectorcraft_doc::pattern::pattern_paint("Dots") } else { red() };
            let mut front = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), fill, Paint::None);
            if !tiled {
                front.edit_attrs(|a| a.note = "Cut twice".into());
            }
            let (hidden, image) = (holder == "none, hidden", holder == "a group that holds an image");
            if hidden || holder == "none" {
                (front.opacity, front.visible) = (0.0, !hidden);
            } else if image {
                let xf = Affine::translate((20.0, 20.0));
                let im = ImageObject { key: "front".into(), width: 20, height: 20, xf, link: None, placement: Default::default(), pixels: None };
                front.kind = NodeKind::Image(Box::new(im));
                front = Node::group(doc.alloc_id(), vec![Arc::new(front)]);
                front.opacity = 0.0;
            } else {
                let art = Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(front)]));
                doc.symbols.push(Symbol { name: "Front".into(), art, dynamic: true });
                front = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Front".into(), xf: Affine::IDENTITY });
                if holder == "a clear instance" {
                    front.opacity = 0.0;
                } else {
                    let clear = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(0.0), ..Default::default() };
                    front.extras_mut().symbol_overrides.push(clear);
                }
            }
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(back), Arc::new(front)]);
            group.appearance.effects.extend(used_by.map(|id| effect(id, serde_json::json!({}))));
            let taken_in = used_by == marks || (used_by == merge && !hidden && !image);
            assert_eq!(data_warned(doc, group), taken_in && !tiled, "holder: {holder}, used by: {used_by:?}, tiled: {tiled}");
        }
    }
}

/// Crop Marks go around a hidden member of a group that the file leaves out, so data on it gives a warning there. Its
/// paint is not in the file, so data in its pattern gives none. The marks of a clipping group go around its clipping
/// path, so data on a hidden object that the path clips gives none either, also where the group is clear.
#[test]
fn data_of_a_hidden_object_gives_a_warning_where_crop_marks_go_around_it() {
    for (marked, tiled, clips, warned) in [
        (true, false, None, true),
        (true, true, None, false),
        (false, false, None, false),
        (true, false, Some(1.0), false),
        (true, false, Some(0.0), false),
    ] {
        let mut doc = noted_resources();
        let shown = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), red(), Paint::None);
        let fill = if tiled { vectorcraft_doc::pattern::pattern_paint("Dots") } else { red() };
        let mut hidden = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 90.0, 40.0)), fill, Paint::None);
        // In a clear clipping group, the object in it hides with the group.
        hidden.visible = clips == Some(0.0);
        if !tiled {
            hidden.edit_attrs(|a| a.note = "Cut twice".into());
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(hidden)]);
        if let Some(opacity) = clips {
            // The first member clips.
            group.set_clips(true);
            group.opacity = opacity;
            group = Node::group(doc.alloc_id(), vec![Arc::new(group)]);
        }
        group.appearance.effects.extend(marked.then(|| effect("cropMarks", serde_json::json!({}))));
        doc.insert(doc.default_layer(), 0, group).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), warned, "marked: {marked}, tiled: {tiled}, clips: {clips:?}");
    }
}

/// The file has no ruler guides, so data on them gives no warning, on a layer or on a sublayer.
#[test]
fn data_of_ruler_guides_gives_no_warning() {
    for nested in [false, true] {
        let mut doc = Document::new(100.0, 100.0);
        let ruler = NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None };
        let mut guide = Node::new(doc.alloc_id(), ruler);
        guide.edit_attrs(|a| a.note = "Cut twice".into());
        let square = shape(&mut doc, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red(), Paint::None);
        let mut children = vec![Arc::new(square), Arc::new(guide)];
        if nested {
            let mut sublayer = Node::layer(doc.alloc_id(), "Guides", vectorcraft_doc::LayerColor::Preset(2));
            *sublayer.children_mut().unwrap() = children;
            children = vec![Arc::new(sublayer)];
        }
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = children;
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert!(!out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), "in a sublayer: {nested}, {:?}", out.warnings);
    }
}

/// A document whose pattern Dots, brush Ribbon and symbol Mark hold an object with a note, with an Art brush
/// Plain, a Calligraphic brush Nib and a dynamic symbol Badge, a red square, that have none.
fn noted_resources() -> Document {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic};
    let mut doc = Document::new(100.0, 100.0);
    let square = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
    let mut noted = square.clone();
    noted.edit_attrs(|a| a.note = "Cut twice".into());
    doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(noted.clone())]));
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(noted.clone()), dynamic: false });
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(square.clone()), dynamic: true });
    let ribbon = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art: noted, ..ArtBrush::default() }) };
    let plain = Brush { name: "Plain".into(), kind: BrushKind::Art(ArtBrush { art: square, ..ArtBrush::default() }) };
    let nib = Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(Calligraphic::default()) };
    vectorcraft_brush::store(&mut doc, &[ribbon, plain, nib]);
    doc
}

/// Does the file of `doc` with `n` on its layer give the warning about the data of objects?
fn data_warned(mut doc: Document, n: Node) -> bool {
    doc.insert(doc.default_layer(), 0, n).unwrap();
    let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
    out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES)
}

/// Data in a symbol gives a warning where the symbol is a graphic in type that an effect reshapes, and data in a
/// pattern's tile where an instance changes the fill of its symbol's art to the pattern.
#[test]
fn data_in_the_symbols_of_type_and_the_patterns_of_instances_gives_a_warning() {
    for (symbol, data) in [("Mark", true), ("Badge", false)] {
        let mut doc = noted_resources();
        let mut text = vectorcraft_doc::TextObject::point(Point::new(20.0, 40.0), "A", vectorcraft_doc::CharStyle::default());
        text.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(symbol), vectorcraft_doc::CharStyle::default()));
        let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        assert_eq!(data_warned(doc, n), data, "{symbol} in type");
    }
    for (fill, data) in [(vectorcraft_doc::pattern::pattern_paint("Dots"), true), (red(), false)] {
        let mut doc = noted_resources();
        let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::translate((20.0, 20.0)) });
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill: Some(fill), ..Default::default() });
        assert_eq!(data_warned(doc, n), data, "an instance that changes the fill");
    }
}

/// Data in a symbol gives a warning where an instance shows its object. An instance that hides the object by its
/// opacity gives none, in either order beside one that shows it, and neither does a pattern that such an instance
/// gives the object.
#[test]
fn data_in_a_symbol_gives_a_warning_where_the_changes_of_an_instance_show_it() {
    let opacity = |opacity: f32| vectorcraft_doc::SymbolOverride { opacity: Some(opacity), ..Default::default() };
    let patterned = vectorcraft_doc::SymbolOverride { fill: Some(vectorcraft_doc::pattern::pattern_paint("Dots")), ..opacity(0.0) };
    for (what, symbol, stored, instances, warned) in [
        ("hidden", "Mark", 1.0, vec![Some(opacity(0.0))], false),
        ("hidden, then shown", "Mark", 1.0, vec![Some(opacity(0.0)), None], true),
        ("shown, then hidden", "Mark", 1.0, vec![None, Some(opacity(0.0))], true),
        ("half opaque beside a hidden one", "Mark", 1.0, vec![Some(opacity(0.0)), Some(opacity(0.5))], true),
        ("clear in the symbol", "Mark", 0.0, vec![None], false),
        ("clear in the symbol and shown", "Mark", 0.0, vec![Some(opacity(1.0))], true),
        ("hidden with a pattern", "Badge", 1.0, vec![Some(patterned)], false),
    ] {
        let mut doc = noted_resources();
        for s in doc.symbols.iter_mut().filter(|s| s.name == symbol) {
            // The symbol's root is the group that holds its object.
            let mut art = Node::clone(&s.art);
            art.opacity = stored;
            (s.art, s.dynamic) = (Arc::new(Node::group(vectorcraft_doc::NodeId(900), vec![Arc::new(art)])), true);
        }
        for change in instances {
            let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            let change = change.map(|change| vectorcraft_doc::SymbolOverride { path: vec![0], ..change });
            n.extras_mut().symbol_overrides.extend(change);
            doc.insert(doc.default_layer(), 0, n).unwrap();
        }
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), warned, "{what}: {:?}", out.warnings);
    }
}

/// Clipping type without paint in a symbol leaves out its inline graphic. An instance that fills the type has
/// the graphic written, so data in it gives a warning.
#[test]
fn data_in_the_graphic_of_clipping_type_gives_a_warning_where_an_instance_fills_the_type() {
    for filled in [false, true] {
        let mut doc = noted_resources();
        let style = CharStyle { size: 20.0, fill: Paint::None, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "O", style.clone());
        t.runs.push(TextRun::inline(vectorcraft_doc::InlineArt::new("Mark"), style));
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        text.set_clipping_path(true);
        let clipped = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red(), Paint::None);
        let art = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(text), Arc::new(clipped)], clip: true });
        doc.symbols.push(Symbol { name: "Lettered".into(), art: Arc::new(art), dynamic: true });
        let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Lettered".into(), xf: Affine::IDENTITY });
        let fill = filled.then(|| vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(red()), ..Default::default() });
        n.extras_mut().symbol_overrides.extend(fill);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(n)]);
        group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        doc.resolve_inline_art();
        assert_eq!(data_warned(doc, group), filled, "filled by the instance: {filled}");
    }
}

/// Data in the tile of a pattern and in the art of a brush gives a warning where a fill or stroke that shows
/// draws with them.
#[test]
fn data_in_the_tile_or_the_brush_that_an_object_draws_with_gives_a_warning() {
    use vectorcraft_doc::pattern::pattern_paint;
    type Change = fn(&mut Appearance);
    // A stroke of the pattern with the brush `name`.
    fn brushed(a: &mut Appearance, name: &str) {
        *a = Appearance::basic(Paint::None, pattern_paint("Dots"), 2.0);
        a.stroke_mut().unwrap().brush = Some(name.into());
    }
    let warned = |paint: Change| {
        let mut doc = noted_resources();
        let mut n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), red(), red());
        paint(&mut n.appearance);
        data_warned(doc, n)
    };
    let cases: [(&str, bool, Change); _] = [
        ("plain colors", false, |_| {}),
        ("a hidden pattern stroke", false, |a| {
            *a = Appearance::basic(red(), pattern_paint("Dots"), 2.0);
            a.stroke_mut().unwrap().visible = false;
        }),
        ("a brush", true, |a| a.stroke_mut().unwrap().brush = Some("Ribbon".into())),
        ("a brush without art", false, |a| a.stroke_mut().unwrap().brush = Some("Nib".into())),
        ("a brush without art and a pattern", true, |a| brushed(a, "Nib")),
        ("a brush that the document doesn't have", false, |a| a.stroke_mut().unwrap().brush = Some("Missing".into())),
        ("a brush that the document doesn't have and a pattern", true, |a| brushed(a, "Missing")),
        ("a brush whose art has no data, in place of a pattern", false, |a| brushed(a, "Plain")),
        // The stroke is drawn without a brush, though the document has one of that name.
        ("a brush of a missing placed file", false, |a| {
            let stroke = a.stroke_mut().unwrap();
            stroke.brush = Some("Ribbon".into());
            stroke.brush_placement = Some("legacy-ai-missing-brushes".into());
        }),
    ];
    for (what, data, paint) in cases {
        assert_eq!(warned(paint), data, "{what}");
    }
}

/// A stroke with a brush of a placed file draws neither its own paint nor the document's brush of the same name,
/// so data in those gives no warning. Data in the art of the placed file's brush does.
#[test]
fn only_data_in_the_placed_files_brush_gives_a_warning_where_a_stroke_draws_it() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
    for (file_brush_noted, from_file, data) in [(false, true, false), (true, true, true), (false, false, true)] {
        let mut source = noted_resources();
        if !file_brush_noted {
            let art = shape(&mut source, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
            vectorcraft_brush::store(&mut source, &[Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) }]);
        }
        let mut doc = noted_resources();
        let key = format!("legacy-ai-placed-ribbon-{file_brush_noted}-{from_file}");
        crate::brush_samples::place(&mut doc, source, vec![], &key);
        let mut look = Appearance::basic(Paint::None, vectorcraft_doc::pattern::pattern_paint("Dots"), 2.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.brush = Some("Ribbon".into());
        stroke.brush_placement = from_file.then(|| key.as_str().into());
        let n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        assert_eq!(data_warned(doc, n), data, "the file's brush has data: {file_brush_noted}, the stroke draws it: {from_file}");
    }
}

/// A brush draws its art also when the root of the art is hidden, without the other hidden objects in it.
#[test]
fn data_in_the_hidden_root_of_a_brushs_art_gives_a_warning() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
    for (what, in_group, data) in [("the root", false, true), ("an object in it", true, false)] {
        let mut doc = Document::new(100.0, 100.0);
        let mut art = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
        art.edit_attrs(|a| a.note = "Cut twice".into());
        art.visible = false;
        if in_group {
            let shown = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None);
            art = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(art)]);
        }
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art, ..ArtBrush::default() }) }]);
        let mut n = shape(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Paint::None, red());
        n.appearance.stroke_mut().unwrap().brush = Some("Ribbon".into());
        doc.insert(doc.default_layer(), 0, n).unwrap();
        let out = export_legacy_ai(&doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), data, "{what} is hidden: {:?}", out.warnings);
    }
}

/// Data in a tile of a Pattern brush gives a warning only where a stroke can draw the tile: a closed path has no
/// start tile, and its corners turn one way. A reflected symbol turns them the other way, so both corner tiles
/// count there.
#[test]
fn data_in_a_tile_of_a_brush_gives_a_warning_where_the_path_draws_it() {
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    // A document with a brush whose tile `noted`, by its number, has a note.
    let with_tiles = |noted: usize| {
        let mut doc = Document::new(100.0, 100.0);
        let mut tile = |number: usize| {
            let mut n = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), red(), Paint::None);
            if number == noted {
                n.edit_attrs(|a| a.note = "Cut twice".into());
            }
            n
        };
        let (side, outer, inner, start) = (tile(0), tile(1), tile(2), tile(3));
        let tiles = PatternBrush { side, outer_corner: Some(outer), inner_corner: Some(inner), start: Some(start), ..PatternBrush::default() };
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Tiles".into(), kind: BrushKind::Pattern(tiles) }]);
        doc
    };
    let stroked = |doc: &mut Document, path: PathData| {
        let mut n = shape(doc, path, Paint::None, red());
        n.appearance.stroke_mut().unwrap().brush = Some("Tiles".into());
        n
    };
    let closed = || shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
    let open = || shapes::line(Point::new(10.0, 80.0), Point::new(90.0, 80.0));
    for (what, paths, data) in [
        ("a closed path", vec![closed()], false),
        ("an open path", vec![open()], true),
        ("an open path below a closed one", vec![open(), closed()], true),
        ("an open path above a closed one", vec![closed(), open()], true),
    ] {
        let mut doc = with_tiles(3);
        let paths = paths.into_iter().map(|path| Arc::new(stroked(&mut doc, path))).collect();
        let group = Node::group(doc.alloc_id(), paths);
        assert_eq!(data_warned(doc, group), data, "a note in the start tile, {what}");
    }
    let corners_warned = |place: Option<Affine>| {
        let warned = |noted: usize| {
            let mut doc = with_tiles(noted);
            let mut n = stroked(&mut doc, closed());
            if let Some(xf) = place {
                doc.symbols.push(vectorcraft_doc::Symbol { name: "Frame".into(), art: Arc::new(n), dynamic: false });
                n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Frame".into(), xf });
            }
            data_warned(doc, n)
        };
        [1, 2].into_iter().filter(|noted| warned(*noted)).count()
    };
    let reflected = Affine::translate((80.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0);
    for (what, place, tiles) in [
        ("on the layer", None, 1),
        ("in a turned symbol", Some(Affine::translate((70.0, 0.0)) * craft_geom::rotate_deg(30.0)), 1),
        ("in a reflected symbol", Some(reflected), 2),
    ] {
        assert_eq!(corners_warned(place), tiles, "the corner tiles of a closed path {what}");
    }
}

/// A symbol that shows is written also when the root of its art is hidden, without the other hidden objects
/// in it. The tile of a pattern is written where a fill, a stroke or characters show the pattern, also from
/// another pattern's tile, without the hidden objects in it.
#[test]
fn data_in_the_art_of_shown_symbols_and_patterns_gives_a_warning() {
    use vectorcraft_doc::pattern::pattern_paint;

    let noted = |doc: &mut Document, visible: bool| {
        let mut n = shape(doc, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None);
        n.edit_attrs(|a| a.note = "Cut twice".into());
        n.visible = visible;
        Arc::new(n)
    };
    let warned = |doc: &Document| {
        let out = export_legacy_ai(doc, &LegacyAiOptions { hidden: HiddenObjects::Omit, ..LegacyAiOptions::default() }).unwrap();
        out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES)
    };
    for (what, in_group, found) in [("the root", false, true), ("an object in it", true, false)] {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let hidden = noted(&mut doc, false);
        let art = if in_group { Arc::new(Node::group(doc.alloc_id(), vec![hidden])) } else { hidden };
        doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art });
        let mark = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        doc.insert(Some(layer), usize::MAX, mark).unwrap();
        assert_eq!(warned(&doc), found, "{what} of the symbol's art is hidden");
    }
    let square = || shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
    for (what, fill, stroke, visible, found) in [
        ("a fill", pattern_paint("Marks"), Paint::None, true, true),
        ("a stroke", Paint::None, pattern_paint("Marks"), true, true),
        ("a fill, through another pattern", pattern_paint("Outer"), Paint::None, true, true),
        ("a fill, with the object hidden", pattern_paint("Marks"), Paint::None, false, false),
        ("no paint", red(), Paint::None, true, false),
    ] {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let inner = noted(&mut doc, visible);
        let outer = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), pattern_paint("Marks"), Paint::None);
        for (name, art) in [("Marks", inner), ("Outer", Arc::new(outer))] {
            doc.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![art]) });
        }
        let n = shape(&mut doc, square(), fill, stroke);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        assert_eq!(warned(&doc), found, "the pattern with a note as {what}");
    }
    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    let art = noted(&mut doc, true);
    doc.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![art]));
    let style = CharStyle { size: 20.0, fill: pattern_paint("Marks"), ..CharStyle::default() };
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 50.0), "Hi", style))));
    doc.insert(Some(layer), usize::MAX, text).unwrap();
    assert!(warned(&doc), "the pattern with a note on characters");
}

/// The art of an inline graphic is written with the outlines of the type that shows it, also where an effect
/// reshapes them, but not for type that only clips or where it doesn't fit in the type's frame. Data in that art
/// gives a warning where it is written.
#[test]
fn data_in_an_inline_graphic_gives_a_warning_where_its_art_is_written() {
    let moved = || effect("distort.transform", serde_json::json!({"moveH": 5}));
    // The frame has room for the letter on its first line, and none for a second line.
    let small = || vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 30.0)) };
    // The clipping type with its paint, and whether it is marked as the clipping path.
    for (what, on_type, on_group, clip, frame, written) in [
        ("type", false, false, None, None, true),
        ("type with an effect", true, false, None, None, true),
        ("type in a group with an effect", false, true, None, None, true),
        ("type in a frame that is too small", false, false, None, Some(small()), false),
        ("type that clips and paints", false, false, Some((red(), true)), None, true),
        ("type that only clips", false, false, Some((Paint::None, true)), None, false),
        ("type that only clips, as the first object", false, false, Some((Paint::None, false)), None, false),
    ] {
        let mut doc = Document::new(400.0, 100.0);
        let mut mark = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None);
        mark.edit_attrs(|a| a.note = "Cut twice".into());
        doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
        let (clips, marked) = (clip.is_some(), clip.as_ref().is_some_and(|(_, marked)| *marked));
        let style = CharStyle { size: 20.0, fill: clip.map_or_else(red, |(paint, _)| paint), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 50.0), "O", style.clone());
        t.kind = frame.unwrap_or(t.kind);
        t.runs.push(TextRun::inline(vectorcraft_doc::InlineArt::new("Mark"), style));
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        text.appearance.effects.extend(on_type.then(moved));
        text.set_clipping_path(marked);
        let clipped = shape(&mut doc, shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 100.0)), red(), Paint::None);
        let children = vec![Arc::new(text), Arc::new(clipped)];
        let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children, clip: clips });
        group.appearance.effects.extend(on_group.then(moved));
        doc.insert(doc.default_layer(), 0, group).unwrap();
        doc.resolve_inline_art();
        let out = export_legacy_ai(&doc, &LegacyAiOptions::default()).unwrap();
        let mut blue = false;
        crate::import(&out.bytes).unwrap().document.walk(|n| {
            let color = n.appearance.fill().and_then(|f| f.paint.color());
            blue |= color.is_some_and(|c| c.to_rgba8(1.0)[2] > c.to_rgba8(1.0)[0]);
        });
        assert_eq!(blue, written, "the graphic is in the file, in {what}");
        assert_eq!(out.warnings.iter().any(|w| w == NOT_IN_LEGACY_FILES), written, "in {what}: {:?}", out.warnings);
    }
}
