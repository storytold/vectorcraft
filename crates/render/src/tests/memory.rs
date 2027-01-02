//! What renderers keep between frames: decoded images shared by all of them, image mips, symbol
//! art placed for instances and inline graphics, stroke outlines, raster effects made again when
//! what they read changes, and caches swept by every kind of render. Each test holds [`fonts_steady`]:
//! fonts added while it runs would make its renderers lay type out again.

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};

use crate::blobs::blob_key;
use crate::tests_fontchange::fonts_steady;
use crate::*;

#[test]
fn geometry_from_measurement_only_frames_releases_old_node_versions() {
    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let path = Node::path(
        id,
        craft_geom::shapes::rectangle(Rect::new(5.0, 10.0, 25.0, 30.0)),
        vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(layer), 0, path).unwrap();
    let oldest = Arc::downgrade(&doc.layers[0].children().unwrap()[0]);
    let mut renderer = Renderer::new();
    let opts = RenderOptions::default();
    for _ in 0..12 {
        let mut next = doc.clone();
        next.node_mut(id).unwrap().transform(Affine::translate((1.0, 0.0)), false);
        assert!(matches!(renderer.changed(&doc, &next, &opts), Changed::Area(_)));
        renderer.finish_measurement_only();
        doc = next;
    }
    assert!(oldest.upgrade().is_none(), "obsolete measured nodes must be released without a full draw");
}

/// Rectangle `r` filled with `color`, with no stroke.
fn filled_rect(d: &mut Document, r: Rect, color: Color) -> Node {
    Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0))
}

/// Each frame of a moving clipped Repeater of 1,600 copies asks about each copy, a new group, while
/// none of them blends with the art below. The frame looks once at the answers kept from earlier
/// frames, not once for each new group. It draws what a new renderer draws, also after the source
/// starts to blend, when the first copy settles the answer for them all.
#[test]
fn a_moved_repeater_looks_at_the_kept_blend_answers_once_a_frame() {
    let _fonts = fonts_steady();
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    let below = filled_rect(&mut d, Rect::new(0.0, 0.0, 200.0, 100.0), Color::rgb(0.2, 0.6, 0.9));
    d.insert(Some(l), usize::MAX, below).unwrap();
    let source = filled_rect(&mut d, Rect::new(0.0, 0.0, 3.0, 3.0), Color::rgb(0.9, 0.3, 0.1));
    let boundary = filled_rect(&mut d, Rect::new(10.0, 10.0, 170.0, 170.0), Color::WHITE);
    let mut spec = vectorcraft_doc::RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (3.0, 3.0, 1.0, 1.0);
    assert!(grid.clipped, "a Repeater clips its copies by default");
    let copies = spec.instances(Some(&d));
    assert!(copies >= 1600, "{copies} copies");
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Repeat(spec))).unwrap();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    for step in 0..6 {
        let (kept, swept) = (r.blends.len(), r.blends_swept);
        let drawn = r.render(&d, 200, 200, Affine::IDENTITY, &opts).pixels;
        assert!(drawn == Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts).pixels, "step {step}");
        if step <= 3 {
            let stamp = r.stamp;
            let asked = r.blends.values().filter(|e| e.2 == stamp).count();
            assert!(asked >= copies, "step {step}: asked about {asked} groups for {copies} copies");
        }
        let looked_at = r.blends_swept - swept;
        assert!(looked_at <= kept, "step {step}: looked {looked_at} times at {kept} answers");
        let n = d.node_mut(id).unwrap();
        n.transform(Affine::translate((2.0, 1.0)), false);
        if step == 3
            && let NodeKind::Repeat(spec) = &mut n.kind
        {
            Arc::make_mut(&mut spec.source[0]).blend = vectorcraft_color::BlendMode::Multiply;
        }
    }
}

/// A group in a clip group, moved in each frame: the frames let go of the versions they no longer
/// draw. A frame that is started and never ended lets go of the answers kept for them too.
#[test]
fn kept_blend_answers_release_old_group_versions() {
    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let clip = filled_rect(&mut d, Rect::new(10.0, 10.0, 90.0, 90.0), Color::WHITE);
    let art = filled_rect(&mut d, Rect::new(20.0, 20.0, 40.0, 40.0), Color::BLACK);
    let inner = d.alloc_id();
    let members = vec![Arc::new(clip), Arc::new(Node::group(inner, vec![Arc::new(art)]))];
    let oldest = Arc::downgrade(&members[1]);
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
    d.insert(Some(l), 0, clipped).unwrap();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(r.blends.values().any(|(n, ..)| n.id == inner), "the frame keeps the group's answer");
    for _ in 0..6 {
        // A new version of the group each time, as an edit makes with the last one in the history.
        let mut next = d.clone();
        next.node_mut(inner).unwrap().transform(Affine::translate((1.0, 0.0)), false);
        d = next;
        r.render(&d, 100, 100, Affine::IDENTITY, &opts);
    }
    assert!(oldest.upgrade().is_none(), "nothing keeps the version the first frame drew");
    assert!(!r.blends.is_empty(), "the versions the last frames drew stay");
    for _ in 0..4 {
        r.begin_frame();
    }
    assert!(r.blends.is_empty(), "frames that never end let go of answers they do not use");
}

/// The canvas finishes a measurement in every frame that waits for another renderer's frame, also
/// when it measured nothing (a zoom or a pan). Those frames keep the paths this renderer drew, so
/// its next frame, the next step of a pan, does not build them all again.
#[test]
fn finishing_without_a_measurement_keeps_the_drawn_paths() {
    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let path = Node::path(
        id,
        craft_geom::shapes::rectangle(Rect::new(5.0, 10.0, 25.0, 30.0)),
        vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(layer), 0, path).unwrap();
    let drawn = Arc::as_ptr(&doc.layers[0].children().unwrap()[0]) as usize;
    let mut renderer = Renderer::new();
    renderer.render(&doc, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert!(renderer.geom.contains_key(&drawn), "the frame keeps the path it drew");
    for _ in 0..8 {
        renderer.finish_measurement_only();
    }
    assert!(renderer.geom.contains_key(&drawn), "frames that measured nothing keep the drawn path");
}

/// Comparing a document with itself measures nothing, so the frames that follow keep the paths
/// this renderer drew.
#[test]
fn an_unchanged_document_keeps_the_drawn_paths() {
    let mut doc = Document::new(100.0, 100.0);
    let layer = doc.layers[0].id;
    let id = doc.alloc_id();
    let path = Node::path(
        id,
        craft_geom::shapes::rectangle(Rect::new(5.0, 10.0, 25.0, 30.0)),
        vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    doc.insert(Some(layer), 0, path).unwrap();
    let drawn = Arc::as_ptr(&doc.layers[0].children().unwrap()[0]) as usize;
    let mut renderer = Renderer::new();
    let opts = RenderOptions::default();
    renderer.render(&doc, 100, 100, Affine::IDENTITY, &opts);
    for _ in 0..4 {
        assert!(matches!(renderer.changed(&doc, &doc, &opts), Changed::Nothing));
        renderer.finish_measurement_only();
    }
    assert!(renderer.geom.contains_key(&drawn), "frames that measured nothing keep the drawn path");
}

/// A `w`×`h` PNG whose pixels depend on `seed` (each test its own image: the store is shared by
/// the tests running alongside).
fn png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let v = (x * 7 + y * 13) as u8;
        image::Rgba([v ^ seed, v.wrapping_mul(3), seed, 255])
    });
    let mut out = vec![];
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// A document showing `bytes` as image `key` of `w`×`h` pixels, one point a pixel.
fn doc_with_image(key: &str, bytes: Vec<u8>, w: u32, h: u32) -> Document {
    let mut d = Document::new(w as f64, h as f64);
    d.images.insert(key.into(), ImageBlob::new("image/png", bytes));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    let im = ImageObject { key: key.into(), width: w, height: h, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

#[test]
fn renderers_share_one_decode_of_an_image() {
    let _fonts = fonts_steady();
    let bytes = png(16, 16, 101);
    let a = doc_with_image("img", bytes.clone(), 16, 16);
    // Another document holding the same image under another key (its own copy of the bytes).
    let b = doc_with_image("photo", bytes, 16, 16);
    let (mut r1, mut r2) = (Renderer::new(), Renderer::new());
    let (k1, p1) = r1.image_pixmap(&a, "img", None, false, false, true).unwrap();
    let (k2, p2) = r2.image_pixmap(&b, "photo", None, false, false, true).unwrap();
    assert_eq!(k1, k2);
    assert!(Arc::ptr_eq(&p1, &p2), "decoded once for both renderers");
    // Drawing goes through the store too: the pixels stay the ones decoded.
    let _ = r2.render(&b, 16, 16, Affine::IDENTITY, &RenderOptions::default());
    assert!(Arc::ptr_eq(&r1.image_pixmap(&b, "photo", None, false, false, true).unwrap().1, &p1));
    // A document using the same key for other pixels gets its own.
    let c = doc_with_image("img", png(16, 16, 102), 16, 16);
    let (k3, p3) = r1.image_pixmap(&c, "img", None, false, false, true).unwrap();
    assert!(k3 != k1 && !Arc::ptr_eq(&p3, &p1));
    assert!(
        r1.render(&c, 16, 16, Affine::IDENTITY, &RenderOptions::default()).pixels
            != r1.render(&a, 16, 16, Affine::IDENTITY, &RenderOptions::default()).pixels
    );
}

/// Thumbnails and single-node renders end their frame as full renders do: entries of nodes no
/// longer drawn are dropped, with the nodes they kept alive.
#[test]
fn node_renders_sweep_stale_cache_entries() {
    let _fonts = fonts_steady();
    let mut d = Document::new(10.0, 10.0);
    let id = d.alloc_id();
    let square = |x: f64| {
        let p = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 5.0, 5.0));
        Arc::new(Node::path(id, p, vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0)))
    };
    let first = square(0.0);
    let mut r = Renderer::new();
    r.render_node(&d, &first, 10, 10, Affine::IDENTITY).unwrap();
    assert!(Arc::strong_count(&first) > 1, "cached while drawn");
    for i in 0..1100 {
        let n = square(i as f64);
        if i % 2 == 0 {
            r.render_node(&d, &n, 10, 10, Affine::IDENTITY).unwrap();
        } else {
            // A thumbnail of a group caches its member's geometry.
            r.render_node_thumbnail(&d, &Node::group(id, vec![n]), 16, None).unwrap();
        }
    }
    assert_eq!(Arc::strong_count(&first), 1, "swept: the renderer no longer keeps the node");
    assert!(r.geom.len() <= 1025, "{} geometry entries", r.geom.len());
}

#[test]
fn flat_layer_culling_preserves_pan_reentry_and_releases_old_geometry() {
    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 100.0);
    let layer = d.layers[0].id;
    let shapes: Vec<_> = (0..2_050)
        .map(|i| {
            let x = if i < 2 { 5.0 + f64::from(i) * 6.0 } else { 205.0 + f64::from(i % 16) * 4.0 };
            let y = 5.0 + f64::from(i % 16) * 4.0;
            let path = craft_geom::shapes::rectangle(Rect::new(x, y, x + 7.0, y + 7.0));
            let paint = Paint::solid(if i % 2 == 0 { Color::BLACK } else { Color::rgb(0.4, 0.6, 0.8) });
            Arc::new(Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0)))
        })
        .collect();
    let first = shapes[0].id;
    let offscreen = Arc::as_ptr(&shapes[2]) as usize;
    d.children_mut(Some(layer)).unwrap().extend(shapes);
    let old_layer = Arc::downgrade(&d.layers[0]);

    let opts = RenderOptions::default();
    // A hidden ID with no node exercises the old traversal without changing what is drawn.
    let mut fallback = opts.clone();
    fallback.hidden.insert(d.alloc_id());
    let mut compact = Renderer::new();
    let mut ordinary = Renderer::new();
    let compare = |compact: &mut Renderer, ordinary: &mut Renderer, doc: &Document, view: Affine| {
        let actual = compact.render(doc, 100, 100, view, &opts);
        let expected = ordinary.render(doc, 100, 100, view, &fallback);
        assert!(actual.pixels == expected.pixels);
        assert_eq!((compact.stats.drawn, compact.stats.culled), (ordinary.stats.drawn, ordinary.stats.culled));
        actual.pixels
    };
    let original = compare(&mut compact, &mut ordinary, &d, Affine::IDENTITY);
    for _ in 0..5 {
        compare(&mut compact, &mut ordinary, &d, Affine::IDENTITY);
    }
    assert!(!compact.geom.contains_key(&offscreen) && ordinary.geom.contains_key(&offscreen));

    let panned = compare(&mut compact, &mut ordinary, &d, Affine::translate((-200.0, 0.0)));
    assert!(panned != original && compact.geom.contains_key(&offscreen));
    for _ in 0..6 {
        compare(&mut compact, &mut ordinary, &d, Affine::translate((-600.0, 0.0)));
    }
    assert!(!compact.geom.contains_key(&offscreen));
    assert!(compare(&mut compact, &mut ordinary, &d, Affine::IDENTITY) == original);

    let mut edited = d.clone();
    edited.node_mut(first).unwrap().visible = false;
    assert!(compare(&mut compact, &mut ordinary, &edited, Affine::IDENTITY) != original);
    assert!(compact.flat_layer_bounds.as_ref().is_some_and(|entry| entry.children.is_none()));
    assert!(compare(&mut compact, &mut ordinary, &d, Affine::IDENTITY) == original);
    assert!(
        compact.flat_layer_bounds.as_ref().is_some_and(|entry| entry.children.is_some()),
        "undo restores compact bounds even when the old parent geometry is still warm"
    );
    assert!(compare(&mut compact, &mut ordinary, &edited, Affine::IDENTITY) != original);
    drop(ordinary);
    drop(d);
    for _ in 0..5 {
        compact.render(&edited, 100, 100, Affine::IDENTITY, &opts);
    }
    assert!(old_layer.upgrade().is_none());
}

/// With `image_mips` off (the default; exports) an image draws from its full pixels whatever the
/// store holds; on, a reduced image draws from a box-filtered half (quarter…) instead, and at
/// more than half size from the full pixels as before.
#[test]
fn image_mips_are_opt_in_and_change_nothing_off() {
    let _fonts = fonts_steady();
    let d = doc_with_image("img", png(64, 64, 103), 64, 64);
    let (off, on) = (RenderOptions::default(), RenderOptions { image_mips: true, ..Default::default() });
    let quarter = Affine::scale(0.25);
    let cold = Renderer::new().render(&d, 16, 16, quarter, &off);
    // Mips made by another renderer don't change what this one draws with them off.
    let mipped = Renderer::new().render(&d, 16, 16, quarter, &on);
    let mut warm = Renderer::new();
    assert!(warm.render(&d, 16, 16, quarter, &off).pixels == cold.pixels);
    assert!(warm.render(&d, 16, 16, quarter, &off).pixels == cold.pixels, "warm");
    // On, the quarter-size image samples the quarter-size mip: close to the full pixels' average
    // but not the same pixels.
    assert!(mipped.pixels != cold.pixels);
    let (key, _) = warm.image_pixmap(&d, "img", None, false, false, true).unwrap();
    let mip = images::store().peek(&images::ImageKey { mip: 2, ..key }).expect("quarter mip kept");
    assert_eq!((mip.width(), mip.height()), (16, 16));
    // Above half size, mips on draw the full pixels.
    let near = Affine::scale(0.75);
    assert!(Renderer::new().render(&d, 48, 48, near, &on).pixels == Renderer::new().render(&d, 48, 48, near, &off).pixels);
}

/// #2820: with mips on, an image drawn at a quarter of its size draws its kept mip in later frames
/// without its full pixels. Those go first when the store is over budget (only the mip is marked
/// used), and were decoded again in every frame: dragging one of 20 large photos took seconds a
/// frame.
#[test]
fn kept_mips_draw_without_decoding_the_full_pixels_again() {
    let _fonts = fonts_steady();
    let d = doc_with_image("img", png(64, 64, 104), 64, 64);
    let on = RenderOptions { image_mips: true, ..Default::default() };
    let quarter = Affine::scale(0.25);
    let mut r = Renderer::new();
    let _ = r.render(&d, 32, 16, quarter, &on);
    let full = r.image_pixmap(&d, "img", None, false, false, false).unwrap().0;
    images::store().remove(&full);
    // The image dragged 4 pt (a device pixel) right.
    let mut moved = d.clone();
    let id = moved.layers[0].children().unwrap()[0].id;
    moved.node_mut(id).unwrap().transform(Affine::translate((4.0, 0.0)), false);
    let frame = r.render(&moved, 32, 16, quarter, &on);
    assert!(images::store().peek(&full).is_none(), "the full pixels were decoded again");
    assert!(frame.pixels == Renderer::new().render(&moved, 32, 16, quarter, &on).pixels);
}

/// With `kept_images_only` (the canvas's low-resolution fill), an image the store holds no pixels
/// of draws as a light gray box and is not decoded. Once decoded, it draws from the pixels the
/// store holds: the full pixels, when the mip for its size is not kept, and that mip is not made.
#[test]
fn kept_images_only_draw_from_the_store_without_decoding() {
    let _fonts = fonts_steady();
    let d = doc_with_image("img", png(64, 64, 105), 64, 64);
    let kept = RenderOptions { kept_images_only: true, image_mips: true, ..Default::default() };
    let quarter = Affine::scale(0.25);
    let full = blob_key(&d.images["img"]).0;
    let mut r = Renderer::new();
    let boxed = r.render(&d, 16, 16, quarter, &kept);
    assert!(images::store().peek(&full).is_none(), "not decoded");
    assert_eq!(boxed.pixels.as_chunks::<4>().0.len(), 16 * 16);
    assert!(boxed.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 40), "a light box where the image is");
    // A frame at full size decodes the full pixels and makes no mip.
    let _ = Renderer::new().render(&d, 64, 64, Affine::IDENTITY, &RenderOptions { image_mips: true, ..Default::default() });
    let quarter_mip = images::ImageKey { mip: 2, ..full.clone() };
    assert!(images::store().peek(&full).is_some() && images::store().peek(&quarter_mip).is_none());
    let drawn = r.render(&d, 16, 16, quarter, &kept);
    assert!(images::store().peek(&quarter_mip).is_none(), "no mip made");
    assert!(drawn.pixels == Renderer::new().render(&d, 16, 16, quarter, &RenderOptions::default()).pixels, "the full pixels, drawn small");
}

/// With `kept_images_only`, a blur on an image the store holds no pixels of blurs the light gray
/// box. Once the image is decoded, the same renderer blurs the image's pixels and does not draw
/// the blurred box again from its raster cache.
#[test]
fn kept_images_only_make_effect_rasters_again_once_the_image_is_decoded() {
    let _fonts = fonts_steady();
    let mut d = Document::new(64.0, 64.0);
    d.images.insert("img".into(), ImageBlob::new("image/png", png(64, 64, 107)));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    let im = ImageObject { key: "img".into(), width: 64, height: 64, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(id, NodeKind::Image(Box::new(im)));
    n.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2.0})));
    d.insert(Some(layer), 0, n).unwrap();
    let kept = RenderOptions { kept_images_only: true, image_mips: true, dragging: true, ..Default::default() };
    let quarter = Affine::scale(0.25);
    let full = blob_key(&d.images["img"]).0;
    let mut r = Renderer::new();
    let boxed = r.render(&d, 16, 16, quarter, &kept);
    assert!(images::store().peek(&full).is_none(), "not decoded");
    let _ = Renderer::new().render(&d, 64, 64, Affine::IDENTITY, &RenderOptions { image_mips: true, ..Default::default() });
    let drawn = r.render(&d, 16, 16, quarter, &kept);
    assert!(drawn.pixels != boxed.pixels, "the image's pixels, not the box");
    assert!(drawn.pixels == Renderer::new().render(&d, 16, 16, quarter, &kept).pixels, "as a new renderer draws it");
}

/// With `kept_images_only`, an image still to be decoded draws as a light gray box, not crossed
/// with `mark_undecoded_images`. An image the store notes as undecodable is not tried again and
/// draws without that box: as it draws with the option off,
/// nothing, or the crossed box with `mark_undecoded_images`. A blur on such an image, cached while
/// the image was still to be decoded, is made again once the image is noted.
#[test]
fn kept_images_only_leave_out_an_image_noted_as_undecodable() {
    let _fonts = fonts_steady();
    let mut cut = png(64, 64, 109);
    cut.truncate(cut.len() / 2);
    let d = doc_with_image("cut", cut.clone(), 64, 64);
    let mut blurred = Document::new(64.0, 64.0);
    blurred.images.insert("cut".into(), ImageBlob::new("image/png", cut));
    let (id, layer) = (blurred.alloc_id(), blurred.layers[0].id);
    let im = ImageObject { key: "cut".into(), width: 64, height: 64, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(id, NodeKind::Image(Box::new(im)));
    n.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2.0})));
    blurred.insert(Some(layer), 0, n).unwrap();
    let kept = RenderOptions { kept_images_only: true, image_mips: true, dragging: true, ..Default::default() };
    let marked = RenderOptions { mark_undecoded_images: true, ..kept.clone() };
    let quarter = Affine::scale(0.25);
    let attempts = || crate::paint::DECODE_ATTEMPTS.with(std::cell::Cell::get);
    let tried = attempts();
    let (mut r, mut rb) = (Renderer::new(), Renderer::new());
    let boxed = r.render(&d, 16, 16, quarter, &kept);
    assert!(boxed.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 40), "a light box while it is still to be decoded");
    assert!(r.render(&d, 16, 16, quarter, &marked).pixels == boxed.pixels, "with mark_undecoded_images too, and not crossed");
    let blurred_box = rb.render(&blurred, 16, 16, quarter, &kept);
    assert!(blurred_box.pixels.iter().any(|&b| b > 0), "the blurred box");
    assert_eq!(attempts(), tried, "not tried");
    // The frame for the view tries it once and notes it.
    let _ = Renderer::new().render(&d, 64, 64, Affine::IDENTITY, &RenderOptions { image_mips: true, ..Default::default() });
    let tried = attempts();
    assert!(rb.render(&blurred, 16, 16, quarter, &kept).pixels.iter().all(|&b| b == 0), "no blurred box from the raster cache");
    assert!(r.render(&d, 16, 16, quarter, &kept).pixels.iter().all(|&b| b == 0), "no box");
    let off = RenderOptions { mark_undecoded_images: true, image_mips: true, dragging: true, ..Default::default() };
    let crossed = Renderer::new().render(&d, 16, 16, quarter, &off);
    assert!(crossed.pixels != boxed.pixels, "the crossed box is not the light box");
    assert!(r.render(&d, 16, 16, quarter, &marked).pixels == crossed.pixels, "the crossed box, as with the option off");
    assert_eq!(attempts(), tried, "not tried again");
}

/// A document of `n` point type objects reading `word`, in rows.
fn text_doc(n: usize, word: &str) -> Document {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    for i in 0..n {
        let at = craft_geom::Point::new(10.0 + (i % 8) as f64 * 48.0, 30.0 + (i / 8) as f64 * 30.0);
        let style = CharStyle { size: 18.0, ..Default::default() };
        let mut t = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(at, word, style))));
        t.id = d.alloc_id();
        d.insert(Some(l), 0, t).unwrap();
    }
    d
}

/// The cache keys of `d`'s type objects (their nodes' addresses).
fn text_keys(d: &Document) -> Vec<usize> {
    let mut keys = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            keys.push(n as *const Node as usize);
        }
    });
    keys
}

/// More type than the glyph cache's budget holds: the entries kept stay from frame to frame (the
/// rest is laid out again), where emptying the cache when full laid out every object every frame.
#[test]
fn type_over_the_text_budget_keeps_its_entries_between_frames() {
    let _fonts = fonts_steady();
    let d = text_doc(40, "Type");
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    let want = r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels;
    assert_eq!(r.texts.len(), 40);
    let all = r.texts.bytes();
    let mut r = Renderer::new();
    r.texts = FrameCache::new(all / 2, 1024);
    let keys = text_keys(&d);
    let kept = |r: &Renderer| keys.iter().filter(|k| r.texts.contains_key(*k)).copied().collect::<Vec<_>>();
    assert_eq!(r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels, want);
    let first = kept(&r);
    assert!(!first.is_empty() && first.len() < 40 && r.texts.bytes() <= all / 2, "{} entries, {} bytes", first.len(), r.texts.bytes());
    for _ in 0..3 {
        assert_eq!(r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels, want);
        assert_eq!(kept(&r), first, "the same entries stay");
    }
    // Other type: its entries replace the earlier frames' ones, within the budget.
    let e = text_doc(40, "Other");
    r.render(&e, 400, 400, Affine::IDENTITY, &opts);
    assert!(kept(&r).is_empty(), "entries of earlier frames went first");
    assert!(!r.texts.is_empty() && r.texts.bytes() <= all / 2);
}

/// Type no longer drawn leaves the glyph cache after a few frames, and its bytes with it.
#[test]
fn swept_type_entries_give_back_their_bytes() {
    let _fonts = fonts_steady();
    let d = text_doc(12, "Swept");
    let mut r = Renderer::new();
    r.texts = FrameCache::new(lru::TEXT_BUDGET, 0);
    r.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
    let full = r.texts.bytes();
    assert!(full > 0 && r.texts.len() == 12);
    let empty = Document::new(10.0, 10.0);
    for _ in 0..5 {
        r.render(&empty, 10, 10, Affine::IDENTITY, &RenderOptions::default());
    }
    assert_eq!((r.texts.len(), r.texts.bytes()), (0, 0));
}

/// [`text_doc`] of three type objects reading `word`: one at 80% opacity, one in Multiply and one
/// with a drop shadow.
fn faded_text_doc(word: &str) -> Document {
    let mut d = text_doc(3, word);
    let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    d.node_mut(ids[0]).unwrap().opacity = 0.8;
    d.node_mut(ids[1]).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    d.node_mut(ids[2]).unwrap().appearance.effects.push(drop_shadow());
    d
}

/// The glyph geometry `r` keeps for each type object of `d`: under its node, or under the art
/// drawn for it when it has effects.
fn kept_glyphs(r: &mut Renderer, d: &Document) -> Vec<Option<Arc<TextGeom>>> {
    let stamp = r.stamp;
    text_keys(d)
        .into_iter()
        .map(|k| {
            let k = r.fx_arts.get(&k, stamp).map_or(k, |e| Arc::as_ptr(&e.1) as usize);
            r.texts.get(&k, stamp).map(|(_, g)| g.clone())
        })
        .collect()
}

/// `f`'s result from a run during which the fonts and the hyphenation exceptions did not change:
/// other tests change them, and the renderer lays all type out again when they change.
fn fonts_unchanged<T>(mut f: impl FnMut() -> T) -> T {
    loop {
        let inputs = vectorcraft_text::layout_inputs();
        let t = f();
        if vectorcraft_text::layout_inputs() == inputs {
            return t;
        }
    }
}

/// Type at 80% opacity, in Multiply and with a drop shadow keeps its glyph geometry between
/// frames, as opaque type does: the second frame draws the geometry the first laid out. Frames
/// that snap type to pixels keep none, and neither does type art that the effect-art cache has no
/// room for.
#[test]
fn translucent_blended_and_shadowed_type_keeps_its_glyph_geometry_between_frames() {
    let d = faded_text_doc("Kept");
    let opts = RenderOptions::default();
    let (first, kept, entries, second, again) = fonts_unchanged(|| {
        let mut r = Renderer::new();
        let first = r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels;
        let (kept, entries) = (kept_glyphs(&mut r, &d), r.texts.len());
        let second = r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels;
        (first, kept, entries, second, kept_glyphs(&mut r, &d))
    });
    assert!(kept.iter().all(Option::is_some) && entries == 3, "{entries} entries");
    assert!(second == first);
    let same = kept.iter().zip(&again).all(|pair| matches!(pair, (Some(a), Some(b)) if Arc::ptr_eq(a, b)));
    assert!(same, "the second frame draws the geometry the first laid out");
    // Type anti-aliasing snaps the glyphs to pixels.
    let mut r = Renderer::new();
    r.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions { anti_alias: AntiAlias::Type, ..Default::default() });
    assert!(r.texts.is_empty());
    // With no room for effect art, the shadowed type's art is made in every frame.
    let frames = fonts_unchanged(|| {
        let mut r = Renderer::new();
        r.fx_arts = FrameCache::new(0, 0);
        (0..2).map(|_| (r.render(&d, 400, 400, Affine::IDENTITY, &opts).pixels == first, r.texts.len())).collect::<Vec<_>>()
    });
    assert_eq!(frames, [(true, 2), (true, 2)]);
}

/// Editing the text of type at 80% opacity, in Multiply or with a drop shadow lays it out again:
/// the next frame draws what a new renderer draws.
#[test]
fn edited_translucent_blended_and_shadowed_type_draws_as_new() {
    for i in 0..3 {
        let mut d = faded_text_doc("Kept");
        let id = d.layers[0].children().unwrap()[i].id;
        let opts = RenderOptions::default();
        draws_as_new(&mut d, &opts, &opts, |d| {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                t.runs[0].text = "Edit".into();
            }
        });
    }
}

/// Type showing an inline graphic, at 80% opacity, in Multiply, with a drop shadow and opaque:
/// when the symbol's art changes size and the document's inline graphics are not resolved again,
/// the next frame lays the type out with the new size, as a new renderer does.
#[test]
fn type_with_an_inline_graphic_draws_its_symbols_new_size() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    for i in 0..4 {
        let mut d = Document::new(200.0, 100.0);
        let art = symbol_art(&mut d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let style = CharStyle { size: 24.0, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new("S"), style.clone()));
        t.runs.push(TextRun::new("B", style));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        match i {
            0 => n.opacity = 0.8,
            1 => n.blend = vectorcraft_color::BlendMode::Multiply,
            2 => n.appearance.effects.push(drop_shadow()),
            _ => {}
        }
        let mut d = with_art(d, vec![n]);
        d.resolve_inline_art();
        // `S` becomes a wide red bar: the inline graphic grows, and the type after it moves.
        edit_draws_as_new(d, |d| {
            let bar = craft_geom::shapes::rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
            let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            d.symbols[0].art = Arc::new(Node::path(d.alloc_id(), bar, red));
        });
    }
}

/// Type with a Warp effect or in perspective, showing an inline graphic whose symbol holds a
/// stretched instance of another: when the art of either symbol changes color, or the inner symbol
/// gets 9-slice guides, the next frame draws the change, as a new renderer does.
#[test]
fn reshaped_type_draws_its_inline_graphics_new_art() {
    for warped in [true, false] {
        for edited in 0..3 {
            reshaped_inline_edit(warped, edited);
        }
    }
}

/// [`reshaped_type_draws_its_inline_graphics_new_art`] with a Warp effect or in perspective, and
/// edit `edited`: 0 recolors the inner symbol, 1 the outer one, 2 gives the inner one guides.
fn reshaped_inline_edit(warped: bool, edited: usize) {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    let square = |d: &mut Document, x: f64, rgb: (f32, f32, f32)| {
        let fill = Paint::solid(Color::rgb(rgb.0, rgb.1, rgb.2));
        let square = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0));
        Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0))
    };
    // An ellipse, which 9-slice guides draw in another shape when the instance stretches it.
    let oval = |d: &mut Document, rgb: (f32, f32, f32)| {
        let fill = Paint::solid(Color::rgb(rgb.0, rgb.1, rgb.2));
        let oval = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 20.0));
        Node::path(d.alloc_id(), oval, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0))
    };
    let inner = oval(&mut d, (0.0, 0.0, 1.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(inner) });
    let outer = |d: &mut Document, rgb| {
        let xf = Affine::scale_non_uniform(4.0, 1.0);
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf });
        // Over the left end of the stretched instance, nearest the letters: with the Warp the art
        // farther right bends out of the frame.
        let over = square(d, 0.0, rgb);
        Node::group(d.alloc_id(), vec![Arc::new(inner), Arc::new(over)])
    };
    let art = outer(&mut d, (0.0, 0.0, 1.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(art) });
    let style = CharStyle { size: 40.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(20.0, 70.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("Outer"), style));
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    if warped {
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
    } else {
        let mut plane = vectorcraft_doc::PerspectiveAttachment::new("right", 0.0);
        plane.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(plane));
    }
    let mut d = with_art(d, vec![n]);
    d.resolve_inline_art();
    edit_draws_as_new(d, |d| {
        let red = (1.0, 0.0, 0.0);
        match edited {
            0 => d.symbols[0].art = Arc::new(oval(d, red)),
            1 => d.symbols[1].art = Arc::new(outer(d, red)),
            _ => d.set_symbol_nine_slice("Inner", vectorcraft_doc::SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25)),
        }
    });
}

/// Giving the second name guides changes how its instance draws even when both names share art.
#[test]
fn reshaped_type_updates_guides_for_symbols_that_share_art() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};

    let _fonts = fonts_steady();
    let mut d = Document::new(200.0, 100.0);
    let oval = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 20.0));
    let blue = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let art = Arc::new(Node::path(d.alloc_id(), oval, blue));
    let mut members = Vec::new();
    for (name, x) in [("First", 0.0), ("Second", 45.0)] {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: art.clone(), dynamic: false });
        let xf = Affine::translate((x, 0.0)) * Affine::scale_non_uniform(4.0, 1.0);
        members.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf })));
    }
    let holder = Arc::new(Node::group(d.alloc_id(), members));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Holder".into(), art: holder, dynamic: false });
    let style = CharStyle { size: 40.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(20.0, 70.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("Holder"), style));
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
    let mut d = with_art(d, vec![n]);
    d.resolve_inline_art();
    assert!(Arc::ptr_eq(&d.symbols[0].art, &d.symbols[1].art));
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    draws_as_new(&mut d, &opts, &opts, |d| {
        d.set_symbol_nine_slice("Second", Some(vectorcraft_doc::SymbolNineSlice::default()));
    });
}

/// A symbol's art inside the 20 × 20 square around the origin: a group of a square filled blue
/// with a 2 pt black stroke and a black line.
fn symbol_art(d: &mut Document) -> Node {
    use vectorcraft_doc::Appearance;
    let square = craft_geom::shapes::rectangle(Rect::new(-8.0, -8.0, 8.0, 8.0));
    let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::solid(Color::BLACK), 2.0));
    let line = craft_geom::shapes::line((-8.0, 4.0).into(), (8.0, 4.0).into());
    let line = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.5));
    Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(line)])
}

/// Three instances of symbol `S` ([`symbol_art`]): two in a row, the second stained red, and a
/// third turned and scaled by 1.5.
fn symbol_doc() -> Document {
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let l = d.layers[0].id;
    let xfs = [
        Affine::translate((30.0, 30.0)),
        Affine::translate((80.0, 30.0)),
        Affine::translate((140.0, 60.0)) * Affine::rotate(0.5) * Affine::scale(1.5),
    ];
    for (i, xf) in xfs.into_iter().enumerate() {
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        if i == 1 {
            inst.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        }
        d.insert(Some(l), i, inst).unwrap();
    }
    d
}

/// The addresses of the nodes `r` keeps geometry for that are not the own nodes of any version
/// of the document drawn (`docs`): the symbol art it placed for instances and inline graphics.
fn placed_copies(r: &Renderer, docs: &[&Document]) -> std::collections::BTreeSet<usize> {
    let mut own = std::collections::HashSet::new();
    for d in docs {
        d.walk(|n| {
            own.insert(n as *const Node as usize);
        });
    }
    r.geom.values().map(|e| Arc::as_ptr(&e.node) as usize).filter(|p| !own.contains(p)).collect()
}

/// A second frame of an unchanged document draws the symbol art placed for its instances in the
/// first: it copies no art, and the geometry kept for the art's paths is used again. The renderer
/// holds the symbol's art itself only weakly.
#[test]
fn symbol_instances_keep_their_placed_art_between_frames() {
    let _fonts = fonts_steady();
    let d = symbol_doc();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let placed = placed_copies(&r, &[&d]);
    assert_eq!(placed.len(), 6, "the square and the line of three instances");
    assert!(r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == first);
    assert_eq!(placed_copies(&r, &[&d]), placed, "the second frame draws the art the first placed");
    assert_eq!(Arc::strong_count(&d.symbols[0].art), 1, "only the document holds the symbol's art");
}

/// The art placed through 9-slice guides that `r` keeps and that its last frame used.
fn sliced_copies(r: &Renderer) -> Vec<Arc<Node>> {
    r.placed_arts.used_in(r.stamp).filter(|e| e.slice.is_some()).filter_map(|e| e.placed.clone()).collect()
}

/// A second frame of an unchanged document draws the art placed through a symbol's 9-slice guides
/// for its scaled instance in the first, and the geometry kept for that art's paths is used again.
/// Moving a guide places the art again.
#[test]
fn nine_slice_instances_keep_their_placed_art_between_frames() {
    let _fonts = fonts_steady();
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let l = d.layers[0].id;
    let xf = Affine::translate((100.0, 50.0)) * Affine::scale_non_uniform(4.0, 2.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "S".into(), xf })).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let kept = sliced_copies(&r);
    assert_eq!(kept.len(), 1, "the instance's sliced art is kept");
    let geometry = placed_copies(&r, &[&d]);
    assert!(r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == first);
    let again = sliced_copies(&r);
    assert!(again.len() == 1 && Arc::ptr_eq(&again[0], &kept[0]), "the second frame draws the art the first placed");
    assert_eq!(placed_copies(&r, &[&d]), geometry, "and uses the geometry kept for it");
    assert_eq!(Arc::strong_count(&d.symbols[0].art), 1, "only the document holds the symbol's art");
    let mut moved = d.clone();
    moved.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice { left: 0.1, top: 0.1, right: 0.1, bottom: 0.1 }));
    let want = Renderer::new().render(&moved, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert!(want != first, "the moved guides draw the art differently");
    assert!(r.render(&moved, 200, 100, Affine::IDENTITY, &opts).pixels == want, "the moved guides place the art again");
    let placed = sliced_copies(&r);
    assert!(placed.len() == 1 && !Arc::ptr_eq(&placed[0], &kept[0]), "under the moved guides");
}

/// The enlarged instances of a 9-slice symbol whose art shows another symbol share the measurements of
/// both symbols and the index of the symbols' names in a frame, however many instances there are. That
/// holds for the first frame of a renderer and for the next one.
#[test]
fn nine_slice_instances_of_a_frame_share_the_measurements_of_their_symbol() {
    let _fonts = fonts_steady();
    let work = |instances: u32| {
        let mut d = Document::new(200.0, 100.0);
        let dot = symbol_art(&mut d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let mut art = vec![Arc::new(symbol_art(&mut d))];
        art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::scale(0.5) })));
        let art = Node::group(d.alloc_id(), art);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let l = d.layers[0].id;
        for i in 0..instances {
            // Each has a size of its own, so each has placed art of its own.
            let xf = Affine::translate((100.0, 50.0)) * Affine::scale_non_uniform(2.0 + f64::from(i) / 100.0, 2.0);
            let id = d.alloc_id();
            d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "S".into(), xf })).unwrap();
        }
        let mut r = Renderer::new();
        [(); 2].map(|()| {
            let before = (vectorcraft_doc::art_boxes_measured(), vectorcraft_doc::symbols_read());
            r.render(&d, 200, 100, Affine::IDENTITY, &RenderOptions::default());
            let sliced = r.placed_arts.used_in(r.stamp).filter(|e| e.slice.is_some()).count();
            assert_eq!(sliced, instances as usize, "each instance is placed by its own cells");
            [vectorcraft_doc::art_boxes_measured() - before.0, vectorcraft_doc::symbols_read() - before.1]
        })
    };
    let ([first, next], [many_first, many_next]) = (work(1), work(40));
    assert!(first[0] >= 2, "the first frame measures both symbols: {first:?}");
    for (one, many) in [(first, many_first), (next, many_next)] {
        let [boxes, names] = [0, 1].map(|i| many[i].saturating_sub(one[i]));
        assert!(boxes < 10 && names < 10, "39 more instances measured {boxes} more art boxes and read {names} more names");
    }
}

/// The art of a scaled 9-slice instance is a bar across the guides, painted with pattern `Tile`: it
/// is placed as one piece while the tile holds a symbol instance, and in clip groups for the cells
/// while it does not. After a frame, the next one draws as a new renderer does when the tile gains
/// or loses the instance, and when `Tile` swaps names with a pattern that differs in it. A frame
/// that changes no pattern draws the art kept from the one before.
#[test]
fn nine_slice_instances_follow_the_symbols_in_their_pattern_tiles() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    // A green square, with an instance of `Dot` (a blue square) over it when `dotted`.
    let tile = |d: &mut Document, dotted: bool| {
        let mut art = vec![Arc::new(filled(d, rectangle(Rect::new(-6.0, -6.0, 6.0, 6.0)), Paint::solid(Color::rgb(0.0, 0.6, 0.0)), vec![]))];
        if dotted {
            art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY })));
        }
        art
    };
    let doc = |dotted: bool| {
        let mut d = Document::new(200.0, 100.0);
        let dot = filled(&mut d, rectangle(Rect::new(-3.0, -3.0, 3.0, 3.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), vec![]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        for (name, dotted) in [("Tile", dotted), ("Spare", !dotted)] {
            let mut def = PatternDef::new(name, tile(&mut d, dotted));
            def.tile = Rect::new(-6.0, -6.0, 6.0, 6.0);
            d.patterns.push(def);
        }
        let bar = filled(&mut d, rectangle(Rect::new(-40.0, -10.0, 40.0, 10.0)), pattern_paint("Tile"), vec![]);
        let art = Node::group(d.alloc_id(), vec![Arc::new(bar)]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice::default()));
        // The cells place the bar between x = 20 and x = 180. As one piece it takes the center
        // cell's scale, 3, and reaches past both sides of the page.
        let xf = Affine::translate((100.0, 50.0)) * Affine::scale_non_uniform(2.0, 1.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "S".into(), xf })).unwrap();
        d
    };
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for dotted in [false, true] {
        let edit_art = |d: &mut Document| {
            let art = tile(d, !dotted);
            d.pattern_mut("Tile").unwrap().art = art;
        };
        let swap_names = |d: &mut Document| {
            d.patterns[0].name = "Spare".into();
            d.patterns[1].name = "Tile".into();
        };
        for edit in [&edit_art as &dyn Fn(&mut Document), &swap_names] {
            let mut d = doc(dotted);
            let mut r = draws_as_new(&mut d, &opts, &opts, edit);
            let kept = sliced_copies(&r);
            assert_eq!(kept.len(), 1, "the instance's sliced art is kept");
            let one_piece = matches!(kept[0].children().unwrap()[0].kind, NodeKind::Path { .. });
            assert_eq!(one_piece, !dotted, "one piece only with an instance in the tile");
            r.render(&d, 200, 100, Affine::IDENTITY, &opts);
            let again = sliced_copies(&r);
            assert!(again.len() == 1 && Arc::ptr_eq(&again[0], &kept[0]), "the next frame draws the art kept from this one");
        }
    }
}

/// A scaled 9-slice instance of a dynamic symbol with appearance changes of its own draws them
/// after a frame without them: its sliced art is not taken from the art kept for the same symbol
/// and transform.
#[test]
fn nine_slice_instances_with_their_own_changes_are_placed_again() {
    let _fonts = fonts_steady();
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "S".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let l = d.layers[0].id;
    let xf = Affine::translate((100.0, 50.0)) * Affine::scale_non_uniform(4.0, 2.0);
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "S".into(), xf })).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut changed = d.clone();
    let red = vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))), ..Default::default() };
    changed.node_mut(id).unwrap().extras_mut().symbol_overrides = vec![red];
    let want = Renderer::new().render(&changed, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert!(want != first, "the change draws the art differently");
    assert!(r.render(&changed, 200, 100, Affine::IDENTITY, &opts).pixels == want, "the change is drawn");
}

/// The stroke outlines and the gradient slices of strokes that `r` keeps and that its last frame made
/// or used.
fn stroke_outlines(r: &Renderer) -> (Vec<Arc<BezPath>>, Vec<Slices>) {
    let outlines = r.strokes.values().filter(|e| e.stamp == r.stamp).map(|e| e.outline.clone()).collect();
    (outlines, r.stroke_slices.values().filter(|e| e.stamp == r.stamp).map(|e| e.slices.clone()).collect())
}

/// How many of the outlines and of the slices in `before` (see [`stroke_outlines`]) the last frame of
/// `r` used again.
fn used_again(r: &Renderer, before: &(Vec<Arc<BezPath>>, Vec<Slices>)) -> (usize, usize) {
    fn again<T>(was: &[Arc<T>], now: &[Arc<T>]) -> usize {
        was.iter().filter(|a| now.iter().any(|b| Arc::ptr_eq(a, b))).count()
    }
    let (outlines, slices) = stroke_outlines(r);
    (again(&before.0, &outlines), again(&before.1, &slices))
}

/// Copies can share the original's appearance: three copies of [`symbol_art`] made as
/// `edit.duplicate` makes them, and a wave whose stroke has a gradient along it with a copy made as
/// the Layers panel's Duplicate Selection makes it. Each object keeps its own stroke outlines and
/// gradient slices from frame to frame, a copy moved gets new ones while the others keep theirs,
/// and each frame draws what a new renderer draws.
#[test]
fn copies_sharing_an_appearance_keep_their_own_stroke_outlines() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::{Appearance, StrokeGradientMode};
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    let l = d.layers[0].id;
    let mut copies = vec![];
    for x in [30.0, 80.0, 130.0] {
        let mut copy = d.reid(&art);
        copy.transform(Affine::translate((x, 30.0)), true);
        copies.push(d.insert(Some(l), usize::MAX, copy).unwrap());
    }
    let mut st = StrokeLayer::new(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), 6.0);
    st.gradient_mode = StrokeGradientMode::Along;
    let mut wave = BezPath::new();
    wave.move_to((20.0, 75.0));
    wave.curve_to((60.0, 55.0), (100.0, 95.0), (180.0, 75.0));
    let ap = Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() };
    let wave = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&wave), ap);
    let duplicate = d.reid(&wave);
    d.insert(Some(l), usize::MAX, wave).unwrap();
    d.insert(Some(l), usize::MAX, duplicate).unwrap();
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer, d: &Document| r.render(d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    frame(&mut r, &d);
    let before = stroke_outlines(&r);
    assert_eq!((before.0.len(), before.1.len()), (8, 2), "the strokes of three copies and two waves, and the waves' slices");
    assert!(frame(&mut r, &d) == frame(&mut Renderer::new(), &d));
    assert_eq!(used_again(&r, &before), (8, 2), "the second frame draws the outlines the first made");
    // The first copy moves 5 pt right.
    if let Some(n) = d.node_mut(copies[0]) {
        n.transform(Affine::translate((5.0, 0.0)), true);
    }
    assert!(frame(&mut r, &d) == frame(&mut Renderer::new(), &d));
    assert_eq!(used_again(&r, &before), (6, 2), "the other copies and the waves keep theirs");
}

/// The art placed for unstained symbol instances shares its appearance with the symbol's art (the
/// first and the third instance of [`symbol_doc`]). Each instance keeps its own stroke outlines from
/// frame to frame, and the second frame draws what a new renderer draws.
#[test]
fn symbol_instances_keep_their_own_stroke_outlines_between_frames() {
    let _fonts = fonts_steady();
    let d = symbol_doc();
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer| r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    frame(&mut r);
    let before = stroke_outlines(&r);
    assert_eq!(before.0.len(), 6, "the square's and the line's strokes of three instances");
    assert!(frame(&mut r) == frame(&mut Renderer::new()));
    assert_eq!(used_again(&r, &before), (6, 0), "the second frame draws the outlines the first made");
}

/// The same art fills the same square in two documents: twice its size in the type, or twice its
/// size in symbol space at its natural size. Its strokes are twice as wide only in the first, and a
/// renderer that kept the art placed for one draws the other as a new renderer does.
#[test]
fn inline_art_kept_for_one_stroke_weight_is_not_drawn_for_another() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut enlarged = Document::new(100.0, 100.0);
    let art = symbol_art(&mut enlarged);
    enlarged.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    // `symbol_art` is 18 pt high.
    let style = CharStyle { size: 36.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(30.0, 60.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("S"), style)];
    let (layer, id) = (enlarged.layers[0].id, enlarged.alloc_id());
    enlarged.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let mut natural = enlarged.clone();
    natural.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "S": [40.0, 40.0] }));
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer, d: &Document| r.render(d, 100, 100, Affine::IDENTITY, &opts).pixels;
    let mut kept = Renderer::new();
    let first = frame(&mut kept, &enlarged);
    let second = frame(&mut kept, &natural);
    assert!(first != second, "the strokes have different weights");
    assert!(second == frame(&mut Renderer::new(), &natural));
}

/// The art of symbol `I` ([`symbol_art`] with an image over it) is placed again in every frame.
/// The copies placed for its three unstained instances and for an inline graphic at the art's own
/// size replace each other's stroke outlines: the renderer keeps one outline for each of the art's
/// two strokes. Two copies of [`symbol_art`] made as `edit.duplicate` makes them and two instances
/// of symbol `S` ([`symbol_art`]), drawn after those, keep their own outlines. With no room in the
/// placed-art cache, `S`'s art is placed again in every frame as well, and its copies keep one
/// outline for each stroke. Each frame draws what a new renderer draws.
#[test]
fn art_placed_again_in_every_frame_keeps_one_outline_per_stroke() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    d.images.insert("dot".into(), ImageBlob::new("image/png", png(4, 4, 108)));
    let mut art = symbol_art(&mut d);
    let im = ImageObject {
        key: "dot".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((-2.0, -2.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    if let Some(c) = art.children_mut() {
        c.push(Arc::new(image));
    }
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "I".into(), art: Arc::new(art) });
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let l = d.layers[0].id;
    let instance = |d: &mut Document, symbol: &str, x: f64, y: f64| {
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((x, y)) })).unwrap();
    };
    for x in [25.0, 65.0, 105.0] {
        instance(&mut d, "I", x, 25.0);
    }
    // Type as tall as `I`'s art shows the inline graphic at scale 1.
    let size = d.symbol_art_bounds("I").map_or(0.0, |b| b.height());
    let style = CharStyle { size, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(140.0, 32.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("I"), style));
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let art = symbol_art(&mut d);
    for x in [105.0, 145.0] {
        let mut copy = d.reid(&art);
        copy.transform(Affine::translate((x, 72.0)), true);
        d.insert(Some(l), usize::MAX, copy).unwrap();
    }
    for x in [25.0, 65.0] {
        instance(&mut d, "S", x, 72.0);
    }
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer| r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let counts = |r: &Renderer| (r.strokes.len(), r.stroke_slices.len());
    let mut r = Renderer::new();
    let mut full = Renderer::new();
    full.placed_arts = FrameCache::new(0, 0);
    let mut before = (vec![], vec![]);
    for n in 1..=4 {
        let want = frame(&mut Renderer::new());
        assert!(frame(&mut r) == want && frame(&mut full) == want, "frame {n}");
        // Two outlines for the art placed for `I`, two for each copy and two for each instance of
        // `S`; with no room in the cache, two for the art placed for `S`.
        assert_eq!((counts(&r), counts(&full)), ((10, 0), (8, 0)), "frame {n}");
        if n == 1 {
            before = stroke_outlines(&r);
        }
    }
    assert_eq!(used_again(&r, &before), (8, 0), "the instances of `S` and the copies keep theirs");
}

/// The document holds a Grid Repeat of [`symbol_art`] (nine groups) and a group with a Transform
/// effect around two copies of [`symbol_art`] made as `edit.duplicate` makes them. With no room in
/// the caches of evaluated live objects and of effect art, the repeat is evaluated again and the
/// group's art is made again in every frame. Their copies then replace each other's stroke
/// outlines: the renderer keeps two outlines for the repeat and two for the copies. With room, each
/// copy keeps its own. Each frame draws what a new renderer draws.
#[test]
fn art_evaluated_again_in_every_frame_keeps_one_outline_per_stroke() {
    let _fonts = fonts_steady();
    let mut d = Document::new(200.0, 100.0);
    let l = d.layers[0].id;
    let mut source = symbol_art(&mut d);
    source.transform(Affine::translate((20.0, 20.0)), true);
    let repeat = vectorcraft_doc::pattern::RepeatSpec::grid(vec![Arc::new(source)], 4.0, 4.0);
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Repeat(repeat))).unwrap();
    let art = symbol_art(&mut d);
    let mut copies = vec![];
    for x in [130.0, 170.0] {
        let mut copy = d.reid(&art);
        copy.transform(Affine::translate((x, 30.0)), true);
        copies.push(Arc::new(copy));
    }
    let mut moved = Node::group(d.alloc_id(), copies);
    moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 30.0})));
    d.insert(Some(l), usize::MAX, moved).unwrap();
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer| r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    let mut full = Renderer::new();
    full.live = live::LiveCache::with_budget(0);
    full.fx_arts = FrameCache::new(0, 0);
    for n in 1..=4 {
        let want = frame(&mut Renderer::new());
        assert!(frame(&mut r) == want && frame(&mut full) == want, "frame {n}");
        // Two outlines for each of the nine repeated groups and each copy; with no room in the
        // caches, two for the repeat and two for the copies.
        assert_eq!((r.strokes.len(), full.strokes.len()), (22, 4), "frame {n}");
    }
}

/// The instances of a symbol, the copies of a repeat and a path of the document keep their own
/// brush art, and a brushed path gets new brush art each time its brush changes. A frame of the
/// unchanged document draws the stroke outlines and gradient slices that the frame before it made
/// for the squares' strokes, and each frame draws what a new renderer draws, with or without room
/// in the brush cache.
#[test]
fn strokes_of_brush_art_draw_as_a_new_renderer_does() {
    let _fonts = fonts_steady();
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{Appearance, StrokeGradientMode};
    let mut d = Document::new(200.0, 140.0);
    // Brush `Squares` scatters 8 × 8 squares stroked 2 pt with a gradient along the stroke and
    // 0.5 pt in black over it, with a spacing of `spacing` percent of the square's width.
    let squares = |d: &mut Document, spacing: f64| {
        let mut st = StrokeLayer::new(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), 2.0);
        st.gradient_mode = StrokeGradientMode::Along;
        let black = StrokeLayer::new(Paint::solid(Color::BLACK), 0.5);
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0));
        let strokes = Appearance { items: vec![AppearanceItem::Stroke(st), AppearanceItem::Stroke(black)], ..Default::default() };
        let art = Node::path(NodeId(0), square, strokes);
        let mut lib = vectorcraft_brush::library(d);
        lib.retain(|b| b.name != "Squares");
        lib.push(Brush { name: "Squares".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (spacing, spacing), ..Default::default() }) });
        vectorcraft_brush::store(d, &lib);
    };
    // A wave around `at`, brushed with `Squares`.
    let wave = |d: &mut Document, at: (f64, f64)| {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        if let Some(s) = ap.stroke_mut() {
            s.brush = Some("Squares".into());
        }
        let (x, y) = at;
        let mut wave = BezPath::new();
        wave.move_to((x - 40.0, y));
        wave.curve_to((x - 15.0, y - 20.0), (x + 15.0, y + 20.0), (x + 40.0, y));
        Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&wave), ap)
    };
    // Three instances show symbol `B`, a group of a wave. A fourth wave is a path of the document,
    // and a Mirror repeat draws a fifth wave and its reflection.
    let art = Node::group(d.alloc_id(), vec![Arc::new(wave(&mut d, (0.0, 0.0)))]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "B".into(), art: Arc::new(art) });
    let l = d.layers[0].id;
    for at in [(50.0, 30.0), (150.0, 30.0), (50.0, 70.0)] {
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "B".into(), xf: Affine::translate(at) })).unwrap();
    }
    let path = wave(&mut d, (150.0, 70.0));
    d.insert(Some(l), usize::MAX, path).unwrap();
    let source = wave(&mut d, (50.0, 110.0));
    let mirror = vectorcraft_doc::pattern::RepeatSpec::mirror(vec![Arc::new(source)], 90.0, 10.0);
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Repeat(mirror))).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let mut full = Renderer::new();
    full.brushes.entries = FrameCache::new(0, 0);
    let mut before = (vec![], vec![]);
    // Six frames of the same document, then a frame after each change of the brush's spacing.
    for (frame, spacing) in [150.0, 150.0, 150.0, 150.0, 150.0, 150.0, 120.0, 150.0, 90.0, 150.0, 120.0, 135.0].into_iter().enumerate() {
        squares(&mut d, spacing);
        let want = Renderer::new().render(&d, 200, 140, Affine::IDENTITY, &opts).pixels;
        assert!(r.render(&d, 200, 140, Affine::IDENTITY, &opts).pixels == want, "frame {frame}");
        assert!(full.render(&d, 200, 140, Affine::IDENTITY, &opts).pixels == want, "no room, frame {frame}");
        if frame == 4 {
            before = stroke_outlines(&r);
            assert!(!before.0.is_empty() && !before.1.is_empty(), "the squares' strokes keep outlines and slices");
        } else if frame == 5 {
            assert_eq!(used_again(&r, &before), (before.0.len(), before.1.len()), "the sixth frame draws those the fifth used");
        }
    }
}

/// A line 24 × 12 pt around the origin, stroked 1 pt in black with the 10 pt. Oval brush.
fn brushed_line(d: &mut Document) -> Node {
    let mut ap = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    if let Some(s) = ap.stroke_mut() {
        s.brush = Some("10 pt. Oval".into());
    }
    Node::path(d.alloc_id(), craft_geom::shapes::line((-12.0, -6.0).into(), (12.0, 6.0).into()), ap)
}

/// Copies of [`brushed_line`] that share an id: three instances of symbol `Line` (the line), two
/// of symbol `Held` (a group holding the line), type showing `Line` as two inline graphics, and a
/// Grid Repeat of the line (nine copies).
fn brushed_copies_doc() -> Document {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    let line = brushed_line(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Line".into(), art: Arc::new(line) });
    let line = brushed_line(&mut d);
    let held = Node::group(d.alloc_id(), vec![Arc::new(line)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Held".into(), art: Arc::new(held) });
    let l = d.layers[0].id;
    for (symbol, at) in [("Line", (20.0, 15.0)), ("Line", (60.0, 15.0)), ("Line", (100.0, 15.0)), ("Held", (20.0, 45.0)), ("Held", (60.0, 45.0))] {
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate(at) })).unwrap();
    }
    let style = CharStyle { size: 24.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(10.0, 85.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("Line"), style.clone()));
    t.runs.push(TextRun::new("B", style.clone()));
    t.runs.push(TextRun::inline(InlineArt::new("Line"), style));
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let mut source = brushed_line(&mut d);
    source.transform(Affine::translate((140.0, 20.0)), true);
    let grid = vectorcraft_doc::pattern::RepeatSpec::grid(vec![Arc::new(source)], 4.0, 4.0);
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Repeat(grid))).unwrap();
    d
}

/// The copies of [`brushed_copies_doc`] keep their own brush art: the second frame makes none,
/// and draws what the first drew and what a new renderer draws. With no room in the brush cache,
/// every frame makes the brush art of each copy again and draws the same.
#[test]
fn brushed_copies_keep_their_own_brush_art_between_frames() {
    let _fonts = fonts_steady();
    let d = brushed_copies_doc();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let made = r.brushes.made;
    assert_eq!(made, 16, "the first frame makes brush art for each of the 16 copies");
    let second = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert_eq!(r.brushes.made, made, "the second frame makes none");
    assert!(second == first, "the second frame draws the same");
    assert!(second == Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels, "a new renderer draws the same");
    let mut full = Renderer::new();
    full.brushes.entries = FrameCache::new(0, 0);
    for n in 1..=2 {
        assert!(full.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == first, "no room, frame {n}: the same pixels");
        assert_eq!(full.brushes.made, 16 * n, "no room, frame {n}: the brush art of each copy is made again");
    }
}

/// After a frame of [`brushed_copies_doc`], the next frame draws an edit of `Line`'s art (the line
/// turns), of the brush (its nib grows to 20 pt) and of the stroke of `Held`'s line (red instead
/// of black) as a new renderer draws it.
#[test]
fn brush_art_of_copies_draws_symbol_brush_and_stroke_edits() {
    let _fonts = fonts_steady();
    edit_draws_as_new(brushed_copies_doc(), |d| {
        let mut line = brushed_line(d);
        if let NodeKind::Path { path, .. } = &mut line.kind {
            *path = craft_geom::shapes::line((-12.0, 6.0).into(), (12.0, -6.0).into());
        }
        d.symbols[0].art = Arc::new(line);
    });
    edit_draws_as_new(brushed_copies_doc(), |d| {
        let mut lib = vectorcraft_brush::library(d);
        if let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "10 pt. Oval").map(|b| &mut b.kind) {
            c.size = 20.0;
        }
        vectorcraft_brush::store(d, &lib);
    });
    edit_draws_as_new(brushed_copies_doc(), |d| {
        let mut held = (*d.symbols[1].art).clone();
        if let Some([line]) = held.children_mut().map(Vec::as_mut_slice)
            && let Some(st) = Arc::make_mut(line).appearance.stroke_mut()
        {
            st.paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        }
        d.symbols[1].art = Arc::new(held);
    });
}

/// A path stroked with scatter brush `Dots`, whose art is an instance of symbol `Dot` (a blue
/// square) and a square painted with pattern `Fill` (a green square). After a frame, the next one
/// draws as a new renderer does when the art of `Dot` or `Fill` starts or stops drawing a brushed
/// stroke, which decides whether the brush art shows that instance or that pattern.
#[test]
fn brush_art_draws_edits_of_the_symbols_and_patterns_it_shows() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::{line, rectangle};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let square = |d: &mut Document, paint: Paint| filled(d, rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), paint, vec![]);
    // A square painted `paint`, with a brushed line beside it when `brushed`.
    let art = |d: &mut Document, paint: Paint, brushed: bool| {
        let mut members = vec![Arc::new(square(d, paint))];
        if brushed {
            members.push(Arc::new(brushed_line(d)));
        }
        Node::group(d.alloc_id(), members)
    };
    let doc = |dot_brushed: bool, fill_brushed: bool| {
        let mut d = Document::new(200.0, 100.0);
        let dot = art(&mut d, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), dot_brushed);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let fill = art(&mut d, Paint::solid(Color::rgb(0.0, 0.6, 0.0)), fill_brushed);
        let mut def = PatternDef::new("Fill", vec![Arc::new(fill)]);
        def.tile = Rect::new(-6.0, -6.0, 6.0, 6.0);
        d.patterns.push(def);
        let id = d.alloc_id();
        let instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((0.0, -8.0)) });
        let mut painted = square(&mut d, pattern_paint("Fill"));
        painted.transform(Affine::translate((0.0, 8.0)), true);
        let scatter = Node::group(d.alloc_id(), vec![Arc::new(instance), Arc::new(painted)]);
        let mut lib = vectorcraft_brush::library(&d);
        // The default library has its own `Dots`, which a stroke would draw with first.
        lib.retain(|b| b.name != "Dots");
        lib.push(Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: scatter, spacing: (150.0, 150.0), ..Default::default() }) });
        vectorcraft_brush::store(&mut d, &lib);
        let mut ap = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        if let Some(s) = ap.stroke_mut() {
            s.brush = Some("Dots".into());
        }
        let path = Node::path(d.alloc_id(), line((20.0, 50.0).into(), (180.0, 50.0).into()), ap);
        let l = d.layers[0].id;
        d.insert(Some(l), usize::MAX, path).unwrap();
        d
    };
    for brushed in [false, true] {
        edit_draws_as_new(doc(brushed, false), |d| {
            let dot = art(d, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), !brushed);
            d.symbols[0].art = Arc::new(dot);
        });
        edit_draws_as_new(doc(false, brushed), |d| {
            let fill = art(d, Paint::solid(Color::rgb(0.0, 0.6, 0.0)), !brushed);
            if let Some(def) = d.pattern_mut("Fill") {
                def.art = vec![Arc::new(fill)];
            }
        });
    }
}

/// As above, with symbols `Dot` (a blue square) and `Other` (a red square with a brushed line),
/// and patterns `Fill` (a green square) and `Spare` (a red square with a brushed line). After a
/// frame, the next one draws as a new renderer does when two symbols or two patterns swap names,
/// their art left as it is: the brush art's instance of `Dot` or its square painted with `Fill`
/// then shows art that draws a brushed stroke.
#[test]
fn brush_art_draws_renamed_symbols_and_patterns_it_shows() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::{line, rectangle};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let square = |d: &mut Document, paint: Paint| filled(d, rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), paint, vec![]);
    let art = |d: &mut Document, paint: Paint, brushed: bool| {
        let mut members = vec![Arc::new(square(d, paint))];
        if brushed {
            members.push(Arc::new(brushed_line(d)));
        }
        Node::group(d.alloc_id(), members)
    };
    let doc = || {
        let mut d = Document::new(200.0, 100.0);
        for (name, paint, brushed) in
            [("Dot", Paint::solid(Color::rgb(0.0, 0.0, 1.0)), false), ("Other", Paint::solid(Color::rgb(1.0, 0.0, 0.0)), true)]
        {
            let a = art(&mut d, paint, brushed);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(a) });
        }
        for (name, paint, brushed) in
            [("Fill", Paint::solid(Color::rgb(0.0, 0.6, 0.0)), false), ("Spare", Paint::solid(Color::rgb(1.0, 0.0, 0.0)), true)]
        {
            let a = art(&mut d, paint, brushed);
            let mut def = PatternDef::new(name, vec![Arc::new(a)]);
            def.tile = Rect::new(-6.0, -6.0, 6.0, 6.0);
            d.patterns.push(def);
        }
        let id = d.alloc_id();
        let instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((0.0, -8.0)) });
        let mut painted = square(&mut d, pattern_paint("Fill"));
        painted.transform(Affine::translate((0.0, 8.0)), true);
        let scatter = Node::group(d.alloc_id(), vec![Arc::new(instance), Arc::new(painted)]);
        let mut lib = vectorcraft_brush::library(&d);
        // The default library has its own `Dots`, which a stroke would draw with first.
        lib.retain(|b| b.name != "Dots");
        lib.push(Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: scatter, spacing: (150.0, 150.0), ..Default::default() }) });
        vectorcraft_brush::store(&mut d, &lib);
        let mut ap = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        if let Some(s) = ap.stroke_mut() {
            s.brush = Some("Dots".into());
        }
        let path = Node::path(d.alloc_id(), line((20.0, 50.0).into(), (180.0, 50.0).into()), ap);
        let l = d.layers[0].id;
        d.insert(Some(l), usize::MAX, path).unwrap();
        d
    };
    edit_draws_as_new(doc(), |d| {
        d.symbols[0].name = "Other".into();
        d.symbols[1].name = "Dot".into();
    });
    edit_draws_as_new(doc(), |d| {
        d.patterns[0].name = "Spare".into();
        d.patterns[1].name = "Fill".into();
    });
}

/// A path of the document and an instance of symbol `Wave` (a group holding another path) are
/// stroked with scatter brush `Bent`, whose art is an arc envelope around a green band: the second
/// frame evaluates none of the envelopes in their brush art again, and draws what the first drew
/// and what a new renderer draws.
#[test]
fn live_objects_in_brush_art_keep_their_evaluations_between_frames() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::{line, rectangle};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut d = Document::new(200.0, 100.0);
    let band = filled(&mut d, rectangle(Rect::new(-4.0, -3.0, 4.0, 3.0)), Paint::solid(Color::rgb(0.0, 0.5, 0.0)), vec![]);
    let art = arc_envelope(&mut d, vec![band], false);
    let mut lib = vectorcraft_brush::library(&d);
    lib.push(Brush { name: "Bent".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (150.0, 150.0), ..Default::default() }) });
    vectorcraft_brush::store(&mut d, &lib);
    let bent = |d: &mut Document, from: (f64, f64), to: (f64, f64)| {
        let mut ap = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        if let Some(s) = ap.stroke_mut() {
            s.brush = Some("Bent".into());
        }
        Node::path(d.alloc_id(), line(from.into(), to.into()), ap)
    };
    let held = bent(&mut d, (-60.0, 0.0), (60.0, 0.0));
    let held = Node::group(d.alloc_id(), vec![Arc::new(held)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wave".into(), art: Arc::new(held) });
    let path = bent(&mut d, (20.0, 25.0), (180.0, 25.0));
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, path).unwrap();
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Wave".into(), xf: Affine::translate((100.0, 70.0)) })).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let evaluated = r.live.evaluated;
    assert!(evaluated >= 2, "the first frame evaluates the envelopes of both paths' brush art: {evaluated}");
    let second = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert_eq!(r.live.evaluated, evaluated, "the second frame evaluates none of them again");
    assert!(second == first, "the second frame draws the same");
    assert!(second == Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels, "a new renderer draws the same");
}

/// Moving an instance places its art again, and editing a symbol's art places the art of its
/// instances again: the other instances keep theirs, and each frame draws what a new renderer
/// draws.
#[test]
fn editing_an_instance_or_a_symbol_places_only_its_art_again() {
    let _fonts = fonts_steady();
    let mut d = symbol_doc();
    // Symbol `T` is a green square, and one instance of it stands below the others.
    let green = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), green);
    let t = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "T".into(), art: Arc::new(t) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "T".into(), xf: Affine::translate((30.0, 80.0)) })).unwrap();
    let opts = RenderOptions::default();
    let frame = |r: &mut Renderer, d: &Document| r.render(d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    frame(&mut r, &d);
    let before = placed_copies(&r, &[&d]);
    assert_eq!(before.len(), 7);
    // The first instance of `S` moves 5 pt right.
    let unmoved = d.clone();
    let first = d.layers[0].children().unwrap()[1].id;
    if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(first).map(|n| &mut n.kind) {
        *xf = Affine::translate((5.0, 0.0)) * *xf;
    }
    assert!(frame(&mut r, &d) == frame(&mut Renderer::new(), &d));
    let moved = placed_copies(&r, &[&unmoved, &d]);
    assert!(before.is_subset(&moved) && moved.len() == before.len() + 2, "{} copies, then {}", before.len(), moved.len());
    // `S`'s square is repainted red: its instances show it, and `T`'s instance keeps its art.
    let mut art = (*d.symbols[0].art).clone();
    if let Some(square) = art.children_mut().and_then(|c| c.first_mut()) {
        Arc::make_mut(square).appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    }
    d.symbols[0].art = Arc::new(art);
    let red = frame(&mut r, &d);
    assert!(red == frame(&mut Renderer::new(), &d));
    let img = Rendered { width: 200, height: 100, pixels: red };
    assert_eq!(img.pixel(140, 60), [255, 0, 0, 255], "the turned instance's square");
    let edited = placed_copies(&r, &[&unmoved, &d]);
    assert!(moved.is_subset(&edited) && edited.len() == moved.len() + 6, "{} copies, then {}", moved.len(), edited.len());
}

/// A symbol whose art, kept between frames, lies outside the 20 × 20 square around the origin:
/// each frame culls the instance by the art the symbol holds then and draws what a new renderer
/// draws. When the symbol holds earlier art again, the renderer draws the art it placed for it
/// then.
#[test]
fn instances_of_art_outside_the_square_follow_their_symbols_art() {
    let _fonts = fonts_steady();
    /// A blue square in a group, 20 × 20 from (x, 0).
    fn square_at(d: &mut Document, x: f64) -> Arc<Node> {
        let blue = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), blue);
        Arc::new(Node::group(d.alloc_id(), vec![Arc::new(square)]))
    }
    let mut d = Document::new(200.0, 100.0);
    // The instance moves the art by (-160, 40): the square from x 100 lies left of the view, and
    // the one from x 200 lies from (40, 40) to (60, 60), in it. The 20 × 20 square around the
    // origin lies from (-170, 30) to (-150, 50), left of the view.
    let (off, on) = (square_at(&mut d, 100.0), square_at(&mut d, 200.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: off.clone() });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::translate((-160.0, 40.0)) })).unwrap();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    let mut placed = vec![];
    for art in [&off, &on, &off, &on] {
        d.symbols[0].art = art.clone();
        let frame = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
        assert!(frame.pixels == Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels);
        assert_eq!(frame.pixel(50, 50) == [0, 0, 255, 255], Arc::ptr_eq(art, &on), "{:?}", frame.pixel(50, 50));
        placed.push(placed_copies(&r, &[&d]));
    }
    assert!(!placed[1].is_empty() && placed[3] == placed[1], "the fourth frame draws the art placed in the second");
}

/// Draws `d` (200 × 100 points, on white), applies `edit` and draws it again with the same
/// renderer: the frame changed, a new renderer draws the same, and only the document holds the
/// symbols' art.
#[track_caller]
fn edit_draws_as_new(mut d: Document, edit: impl FnOnce(&mut Document)) {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let _warm = draws_as_new(&mut d, &opts, &opts, edit);
    assert!(d.symbols.iter().all(|s| Arc::strong_count(&s.art) == 1), "only the document holds the symbols' art");
}

/// Draws `d` (200 × 100 points) with `before`, applies `edit` and draws it with `after` and the
/// same renderer, which it returns: the frame changed, and a new renderer draws the same.
#[track_caller]
fn draws_as_new(d: &mut Document, before: &RenderOptions, after: &RenderOptions, edit: impl FnOnce(&mut Document)) -> Renderer {
    let mut r = Renderer::new();
    let first = r.render(d, 200, 100, Affine::IDENTITY, before).pixels;
    edit(d);
    let second = r.render(d, 200, 100, Affine::IDENTITY, after).pixels;
    assert!(second != first, "the edit changes the frame");
    assert!(second == Renderer::new().render(d, 200, 100, Affine::IDENTITY, after).pixels, "a new renderer draws the same");
    r
}

/// Gives the calligraphic brush "3 pt. Round" of `d` another size.
fn resize_round_brush(d: &mut Document, size: f64) {
    let mut lib = vectorcraft_brush::library(d);
    let round = lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap();
    let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut round.kind else { panic!("a calligraphic brush") };
    c.size = size;
    vectorcraft_brush::store(d, &lib);
}

/// `d` with symbol `Holder` (a group of `members`) shown by one instance at (100, 50).
fn holder_doc(mut d: Document, members: Vec<Node>) -> Document {
    let holder = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Holder".into(), xf: Affine::translate((100.0, 50.0)) })).unwrap();
    d
}

/// Symbol art that shows another symbol (type with an inline graphic of it, an instance of it with
/// a Transform effect) is placed again in every frame: when that symbol's art changes, the next
/// frame draws what a new renderer draws.
#[test]
fn art_showing_another_symbol_draws_its_edits() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let style = CharStyle { size: 24.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(-60.0, 10.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("S"), style.clone()));
    t.runs.push(TextRun::new("B", style));
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let mut moved = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((40.0, 0.0)) });
    moved.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 4.0}),
        visible: true,
    });
    let d = holder_doc(d, vec![text, moved]);
    // `S` becomes a wide red bar: the inline graphic grows, and the type after it moves.
    edit_draws_as_new(d, |d| {
        let bar = craft_geom::shapes::rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        d.symbols[0].art = Arc::new(Node::path(d.alloc_id(), bar, red));
    });
}

/// Symbol art with raster effects is placed again in every frame: when a pattern under a blur or
/// the document's raster resolution under De-Interlace changes, the next frame draws what a new
/// renderer draws.
#[test]
fn art_with_raster_effects_draws_pattern_and_resolution_edits() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let effect = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = Document::new(200.0, 100.0);
    d.raster_effects_ppi = 72.0;
    // Pattern `Checks` is a red 10 × 10 square in a 20 × 20 tile.
    let tile = |c: Color| {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        vec![Arc::new(Node::path(NodeId(900), square, vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0)))]
    };
    let mut def = PatternDef::new("Checks", tile(Color::rgb(1.0, 0.0, 0.0)));
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let band = craft_geom::shapes::rectangle(Rect::new(-90.0, -45.0, -20.0, -25.0));
    let mut blurred = Node::path(d.alloc_id(), band, vectorcraft_doc::Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    blurred.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 2.0})));
    // The path holds ten bars, 1 pt high and 2 pt apart.
    let mut bars = craft_geom::shapes::rectangle(Rect::new(20.0, -40.0, 90.0, -39.0));
    for k in 1..10 {
        let y = -40.0 + 2.0 * k as f64;
        bars.subpaths.extend(craft_geom::shapes::rectangle(Rect::new(20.0, y, 90.0, y + 1.0)).subpaths);
    }
    let mut striped = Node::path(d.alloc_id(), bars, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    striped.appearance.effects.push(effect("video.deinterlace", serde_json::json!({})));
    let d = holder_doc(d, vec![blurred, striped]);
    edit_draws_as_new(d, |d| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.art = tile(Color::rgb(0.0, 0.0, 1.0));
        }
        d.raster_effects_ppi = 24.0;
    });
}

/// Symbol art with a live object (an envelope that distorts a pattern fill) is kept between
/// frames: when the pattern's tile type changes, the next frame draws what a new renderer draws.
#[test]
fn art_with_live_objects_draws_pattern_layout_edits() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::live::EnvelopeOptions;
    use vectorcraft_doc::pattern::{PatternDef, TileType, pattern_paint};
    let mut d = Document::new(200.0, 100.0);
    // Pattern `Checks` is a red 10 × 10 square in a 20 × 20 tile.
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let mut def = PatternDef::new("Checks", vec![Arc::new(Node::path(NodeId(900), square, red))]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let band = craft_geom::shapes::rectangle(Rect::new(-80.0, -40.0, 80.0, 40.0));
    let filled = Node::path(d.alloc_id(), band, vectorcraft_doc::Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
    let envelope = Node::new(
        d.alloc_id(),
        NodeKind::Envelope {
            content: vec![Arc::new(filled)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options,
            frame: Box::new(Affine::IDENTITY),
        },
    );
    let d = holder_doc(d, vec![envelope]);
    edit_draws_as_new(d, |d| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.tile_type = TileType::BrickByRow { offset: 0.5 };
        }
    });
}

/// Instances of four symbols whose art shows a live object (a group holding an envelope, an
/// envelope, a blend and a grid repeat), and an inline graphic of the envelope's symbol: the second
/// frame draws the evaluations the first made, and draws what a new renderer draws.
#[test]
fn live_objects_in_symbol_art_keep_their_evaluations_between_frames() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    let band = |d: &mut Document| filled(d, rectangle(Rect::new(-15.0, -8.0, 15.0, 8.0)), Paint::solid(Color::rgb(0.0, 0.5, 0.0)), vec![]);
    let b = band(&mut d);
    let bent = arc_envelope(&mut d, vec![b], false);
    let bent = Node::group(d.alloc_id(), vec![Arc::new(bent)]);
    let b = band(&mut d);
    let envelope = arc_envelope(&mut d, vec![b], false);
    let square = |d: &mut Document, x: f64, c: Color| Arc::new(filled(d, rectangle(Rect::new(x, -4.0, x + 8.0, 4.0)), Paint::solid(c), vec![]));
    let ends = vec![square(&mut d, -16.0, Color::rgb(1.0, 0.0, 0.0)), square(&mut d, 8.0, Color::rgb(0.0, 0.0, 1.0))];
    let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(4), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: ends, spec: Box::new(spec) });
    let source = symbol_art(&mut d);
    let grid = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::pattern::RepeatSpec::grid(vec![Arc::new(source)], 4.0, 4.0)));
    let l = d.layers[0].id;
    for (name, art, at) in
        [("Bent", bent, (40.0, 25.0)), ("Envelope", envelope, (100.0, 25.0)), ("Blend", blend, (160.0, 25.0)), ("Grid", grid, (20.0, 60.0))]
    {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        let id = d.alloc_id();
        d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate(at) })).unwrap();
    }
    let style = CharStyle { size: 24.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(120.0, 85.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("Envelope"), style));
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let evaluated = r.live.evaluated;
    assert!(evaluated >= 5, "the first frame evaluates the four live objects and the inline graphic's envelope: {evaluated}");
    let second = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert_eq!(r.live.evaluated, evaluated, "the second frame evaluates none of them again");
    assert!(second == first, "the second frame draws the same");
    assert!(second == Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels, "a new renderer draws the same");
}

/// A rectangle whose opacity mask is an envelope, drawn in Preview, and an envelope in a clip
/// group, drawn in Outline view: the second frame of each draws the evaluation the first made, and
/// draws what a new renderer draws.
#[test]
fn live_mask_art_and_live_clip_group_members_keep_their_evaluations_between_frames() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    let mut d = Document::new(200.0, 100.0);
    let white = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Paint::solid(Color::WHITE), vec![]);
    let mask = arc_envelope(&mut d, vec![white], false);
    let mut masked = filled(&mut d, rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Paint::solid(Color::BLACK), vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let clip = filled(&mut d, rectangle(Rect::new(110.0, 10.0, 190.0, 90.0)), Paint::None, vec![]);
    let band = filled(&mut d, rectangle(Rect::new(100.0, 30.0, 200.0, 70.0)), Paint::solid(Color::rgb(0.0, 0.5, 0.0)), vec![]);
    let bent = arc_envelope(&mut d, vec![band], false);
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(bent)], clip: true });
    let d = with_art(d, vec![masked, clipped]);
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let outline = RenderOptions { outline: true, ..preview.clone() };
    for (view, opts) in [("Preview", &preview), ("Outline", &outline)] {
        let mut r = Renderer::new();
        let first = r.render(&d, 200, 100, Affine::IDENTITY, opts).pixels;
        let evaluated = r.live.evaluated;
        assert!(evaluated >= 1, "{view}: the first frame evaluates the envelope: {evaluated}");
        let second = r.render(&d, 200, 100, Affine::IDENTITY, opts).pixels;
        assert_eq!(r.live.evaluated, evaluated, "{view}: the second frame evaluates nothing again");
        assert!(second == first, "{view}: the second frame draws the same");
        assert!(second == Renderer::new().render(&d, 200, 100, Affine::IDENTITY, opts).pixels, "{view}: a new renderer draws the same");
    }
}

/// Symbol art that is an envelope, or a group holding one, bends a band filled with pattern `Dots`
/// (an instance of `S` at half size in each 20 × 20 tile). After two frames of its instance, the
/// next frame draws an edit of `S`'s art (a red bar) and a change of `Dots` to bricks as a new
/// renderer draws them.
#[test]
fn live_objects_in_symbol_art_draw_symbol_and_pattern_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, TileType, pattern_paint};
    for grouped in [false, true] {
        for bricks in [false, true] {
            let mut d = Document::new(200.0, 100.0);
            let art = symbol_art(&mut d);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
            let xf = Affine::translate((10.0, 10.0)) * Affine::scale(0.5);
            let dot = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
            let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
            dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            d.patterns.push(dots);
            let band = filled(&mut d, rectangle(Rect::new(-80.0, -30.0, 80.0, 30.0)), pattern_paint("Dots"), vec![]);
            let envelope = arc_envelope(&mut d, vec![band], true);
            let art = if grouped { Node::group(d.alloc_id(), vec![Arc::new(envelope)]) } else { envelope };
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bent".into(), art: Arc::new(art) });
            let (l, id) = (d.layers[0].id, d.alloc_id());
            d.insert(Some(l), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Bent".into(), xf: Affine::translate((100.0, 50.0)) })).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let mut r = Renderer::new();
            r.render(&d, 200, 100, Affine::IDENTITY, &opts);
            let before = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
            if bricks {
                if let Some(def) = d.pattern_mut("Dots") {
                    def.tile_type = TileType::BrickByRow { offset: 0.5 };
                }
            } else {
                let bar = rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
                let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
                d.symbols[0].art = Arc::new(Node::path(d.alloc_id(), bar, red));
            }
            let after = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
            assert!(after != before, "grouped {grouped}, bricks {bricks}: the edit changes the frame");
            let fresh = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
            assert!(after == fresh, "grouped {grouped}, bricks {bricks}: a new renderer draws the same");
        }
    }
}

/// An envelope of `d` bending `content` with an arc warp (30%); with `patterns`, Distort
/// Appearance and Distort Pattern Fills are on, and the tiles of its pattern fills bend with it.
fn arc_envelope(d: &mut Document, content: Vec<Node>, patterns: bool) -> Node {
    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance: patterns, distort_pattern_fills: patterns, ..Default::default() };
    let content = content.into_iter().map(Arc::new).collect();
    Node::new(
        d.alloc_id(),
        NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::new(Affine::IDENTITY) },
    )
}

/// An envelope that bends the tiles of its pattern fills is evaluated again when a pattern it tiles
/// changes its tile type or its overlap, as Pattern Options sets them: a band filled with the
/// pattern, and type whose characters are filled with it.
#[test]
fn live_objects_draw_pattern_layout_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{Overlap, PatternDef, TileType, pattern_paint};
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let bricks = |d: &mut Document| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.tile_type = TileType::BrickByRow { offset: 0.5 };
        }
    };
    let mut d = Document::new(200.0, 100.0);
    d.patterns.push(checks(Color::rgb(1.0, 0.0, 0.0)));
    let band = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), pattern_paint("Checks"), vec![]);
    let envelope = arc_envelope(&mut d, vec![band], true);
    edit_draws_as_new(with_art(d, vec![envelope]), bricks);
    // Pattern `Halves` is a 30 × 10 bar, red on the left and blue on the right, in a 20 × 20 tile:
    // each tile's bar reaches into the next tile, and the bar drawn in front depends on the overlap.
    let mut d = Document::new(200.0, 100.0);
    let half = |x: f64, c: Color| {
        let paint = vectorcraft_doc::Appearance::basic(Paint::solid(c), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(900), rectangle(Rect::new(x, 0.0, x + 15.0, 10.0)), paint))
    };
    let mut halves = PatternDef::new("Halves", vec![half(0.0, Color::rgb(1.0, 0.0, 0.0)), half(15.0, Color::rgb(0.0, 0.0, 1.0))]);
    halves.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(halves);
    let band = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), pattern_paint("Halves"), vec![]);
    let envelope = arc_envelope(&mut d, vec![band], true);
    edit_draws_as_new(with_art(d, vec![envelope]), |d| {
        if let Some(def) = d.pattern_mut("Halves") {
            def.overlap = Overlap { right_in_front: true, bottom_in_front: true };
        }
    });
    // Type whose characters are filled with `Checks`.
    let mut d = Document::new(200.0, 100.0);
    d.patterns.push(checks(Color::rgb(1.0, 0.0, 0.0)));
    let style = CharStyle { size: 90.0, fill: pattern_paint("Checks"), ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 80.0), "HHH", style))));
    let envelope = arc_envelope(&mut d, vec![text], true);
    edit_draws_as_new(with_art(d, vec![envelope]), bricks);
}

/// An envelope is evaluated again when a symbol or a pattern changes that it shows through other
/// art: a symbol shown in the art of the symbol it bends, a symbol that is the opacity mask of the
/// object it bends, and, with the tiles of its pattern fills bending with it, a pattern filling
/// the art of the symbol it bends and a symbol in the art of a pattern it tiles.
#[test]
fn live_objects_draw_symbol_and_pattern_art_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, TileType, pattern_paint};
    // Symbol `S` ([`symbol_art`]) becomes a wide red bar.
    let with_s = || {
        let mut d = Document::new(200.0, 100.0);
        let art = symbol_art(&mut d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        d
    };
    let red_bar = |d: &mut Document| {
        let bar = rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let s = d.symbols.iter().position(|s| s.name == "S").unwrap();
        d.symbols[s].art = Arc::new(Node::path(d.alloc_id(), bar, red));
    };
    let instance = |d: &mut Document, symbol: &str, xf: Affine| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
    // An instance of symbol `A`, whose art shows `S`.
    let mut d = with_s();
    let shown = instance(&mut d, "S", Affine::IDENTITY);
    let a = Node::group(d.alloc_id(), vec![Arc::new(shown)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "A".into(), art: Arc::new(a) });
    let a = instance(&mut d, "A", Affine::translate((100.0, 50.0)) * Affine::scale(2.0));
    let envelope = arc_envelope(&mut d, vec![a], false);
    edit_draws_as_new(with_art(d, vec![envelope]), red_bar);
    // A black rectangle whose opacity mask is an instance of `S`.
    let mut d = with_s();
    let mask = instance(&mut d, "S", Affine::translate((100.0, 50.0)) * Affine::scale(3.0));
    let mut masked = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), Paint::solid(Color::BLACK), vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let envelope = arc_envelope(&mut d, vec![masked], false);
    edit_draws_as_new(with_art(d, vec![envelope]), red_bar);
    // An instance of symbol `Banded`, a band filled with `Checks`, whose tile type turns to bricks.
    let mut d = Document::new(200.0, 100.0);
    d.patterns.push(checks(Color::rgb(1.0, 0.0, 0.0)));
    let band = filled(&mut d, rectangle(Rect::new(-80.0, -30.0, 80.0, 30.0)), pattern_paint("Checks"), vec![]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Banded".into(), art: Arc::new(band) });
    let banded = instance(&mut d, "Banded", Affine::translate((100.0, 50.0)));
    let envelope = arc_envelope(&mut d, vec![banded], true);
    edit_draws_as_new(with_art(d, vec![envelope]), |d| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.tile_type = TileType::BrickByRow { offset: 0.5 };
        }
    });
    // A band filled with pattern `Dots`, whose art is an instance of `S` at half size.
    let mut d = with_s();
    let dot = instance(&mut d, "S", Affine::translate((10.0, 10.0)) * Affine::scale(0.5));
    let mut dots = PatternDef::new("Dots", vec![Arc::new(dot)]);
    dots.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(dots);
    let band = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), pattern_paint("Dots"), vec![]);
    let envelope = arc_envelope(&mut d, vec![band], true);
    edit_draws_as_new(with_art(d, vec![envelope]), red_bar);
}

/// Symbol `S` ([`symbol_art`]) at twice its size: bent by an envelope on the page at (50, 50), as
/// the opacity mask of a black square at (350, 50) and in a clip group at (450, 50); not bent, in a
/// group with a drop shadow at (150, 50); and an instance at (250, 50), at twice its size, of
/// symbol `Bent`, whose art is an envelope bending a copy of `S`'s art.
fn symbol_in_live_and_effect_art() -> Document {
    use craft_geom::shapes::rectangle;
    let mut d = Document::new(500.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let bent = |d: &mut Document, x: f64| {
        let xf = Affine::translate((x, 50.0)) * Affine::scale(2.0);
        let s = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        arc_envelope(d, vec![s], false)
    };
    let envelope = bent(&mut d, 50.0);
    let xf = Affine::translate((150.0, 50.0)) * Affine::scale(2.0);
    let shadowed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(shadowed)]);
    group.appearance.effects.push(drop_shadow());
    let copy = symbol_art(&mut d);
    let art = arc_envelope(&mut d, vec![copy], false);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Bent".into(), art: Arc::new(art) });
    let xf = Affine::translate((250.0, 50.0)) * Affine::scale(2.0);
    let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Bent".into(), xf });
    let mask = bent(&mut d, 350.0);
    let mut masked = filled(&mut d, rectangle(Rect::new(310.0, 10.0, 390.0, 90.0)), Paint::solid(Color::BLACK), vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    let clip = filled(&mut d, rectangle(Rect::new(410.0, 10.0, 490.0, 90.0)), Paint::None, vec![]);
    let member = bent(&mut d, 450.0);
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    with_art(d, vec![envelope, group, symbol, masked, clipped])
}

/// A renderer draws [`symbol_in_live_and_effect_art`] a second time, in Preview and in Outline
/// view, from what it kept, without walking any of its envelopes or its group with a drop shadow
/// again.
#[test]
fn unchanged_live_objects_and_effect_art_are_not_walked_again() {
    let _fonts = fonts_steady();
    let d = symbol_in_live_and_effect_art();
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let outline = RenderOptions { outline: true, ..preview.clone() };
    for (view, opts) in [("Preview", &preview), ("Outline", &outline)] {
        let mut r = Renderer::new();
        let first = r.render(&d, 500, 100, Affine::IDENTITY, opts).pixels;
        let walked = r.live.walked;
        assert!(walked >= 3, "{view}: the first frame walks the envelopes: {walked}");
        let second = r.render(&d, 500, 100, Affine::IDENTITY, opts).pixels;
        assert_eq!(r.live.walked, walked, "{view}: the second frame walks nothing again");
        assert!(second == first, "{view}: the second frame draws the same");
    }
}

/// A thumbnail of an envelope around a symbol instance evaluates a copy of the envelope that the
/// live cache does not keep, without walking it for the symbols it shows.
#[test]
fn live_objects_evaluated_without_the_cache_are_not_walked() {
    let _fonts = fonts_steady();
    let d = symbol_in_live_and_effect_art();
    let envelope = d.layers[0].children().unwrap()[0].clone();
    let mut r = Renderer::new();
    r.render_node_thumbnail(&d, &envelope, 32, None).unwrap();
    assert!(r.live.evaluated >= 1, "the thumbnail evaluates the envelope");
    assert_eq!(r.live.walked, 0, "the thumbnail walks nothing");
}

/// After two frames of [`symbol_in_live_and_effect_art`], the second drawn from what the renderer
/// kept, an edit of `S`'s art draws in Preview and in Outline view as a new renderer draws it.
#[test]
fn live_objects_and_effect_art_kept_without_a_walk_draw_symbol_edits() {
    let _fonts = fonts_steady();
    let preview = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let outline = RenderOptions { outline: true, ..preview.clone() };
    for (view, opts) in [("Preview", &preview), ("Outline", &outline)] {
        let mut d = symbol_in_live_and_effect_art();
        let mut r = Renderer::new();
        r.render(&d, 500, 100, Affine::IDENTITY, opts);
        let before = r.render(&d, 500, 100, Affine::IDENTITY, opts).pixels;
        // `S` becomes a wide red bar.
        let bar = craft_geom::shapes::rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        d.symbols[0].art = Arc::new(Node::path(d.alloc_id(), bar, red));
        let after = r.render(&d, 500, 100, Affine::IDENTITY, opts).pixels;
        assert!(after != before, "{view}: the edit changes the frame");
        let fresh = Renderer::new().render(&d, 500, 100, Affine::IDENTITY, opts).pixels;
        assert!(after == fresh, "{view}: a new renderer draws the same");
    }
}

/// Installs live-effect plug-in `id`, replacing one with the same id: its effect draws `shape` in
/// place of the geometry it is given.
fn install_shape(id: &str, shape: &craft_geom::PathData) {
    use vectorcraft_plugins::wat as tpl;
    let output = serde_json::json!({"objects": [{"path": shape}]}).to_string();
    let module = wat::parse_str(tpl::returning(&tpl::manifest(id, "effect", "{}"), &output)).unwrap();
    vectorcraft_plugins::registry::install_bytes(&module).unwrap();
}

/// The triangle with corners (`x`, `y`), (`x` + `size`, `y`) and (`x` + `size` / 2, `y` + `size` / 2).
fn triangle(x: f64, y: f64, size: f64) -> craft_geom::PathData {
    use craft_geom::{PathData, Point, SubPath};
    let corners = [Point::new(x, y), Point::new(x + size, y), Point::new(x + size / 2.0, y + size / 2.0)];
    PathData::single(SubPath::polyline(&corners, true))
}

/// Draws `d` with live-effect plug-in `id` drawing `before` (`None`: not installed), installs the
/// plug-in drawing `after` (`None`: removes it) and draws `d` again, as [`edit_draws_as_new`] does.
#[track_caller]
fn plugin_change_draws_as_new(d: Document, id: &str, before: Option<craft_geom::PathData>, after: Option<craft_geom::PathData>) {
    match &before {
        Some(shape) => install_shape(id, shape),
        None => {
            vectorcraft_plugins::registry::remove(id);
        }
    }
    edit_draws_as_new(d, |_| match &after {
        Some(shape) => install_shape(id, shape),
        None => assert!(vectorcraft_plugins::registry::remove(id), "the plug-in was installed"),
    });
}

/// What plug-in effects draw follows the plug-ins installed. In the next frame, a square with a
/// plug-in effect is drawn as the plug-in installed again with another shape draws it, and as it
/// is without the plug-in after the plug-in is removed; after the plug-in is installed again, so
/// are the square with a drop shadow, the square blurred, and an instance of a symbol whose art, a
/// group kept between frames, holds the square. A square left of the view, alone and in a group,
/// is drawn where a plug-in installed for the first time draws it, in the view, and so is an
/// instance left of the view whose symbol's art holds the square, when the plug-in installed again
/// draws a shape that reaches the view.
#[test]
fn objects_with_plugin_effects_follow_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    const ID: &str = "test.render.objects";
    let (small, big) = (Some(triangle(30.0, 40.0, 30.0)), Some(triangle(30.0, 40.0, 120.0)));
    // A black square of `d` from (`x`, `y`), 40 × 40, with the plug-in effect and `more` effects.
    let square = |d: &mut Document, x: f64, y: f64, more: Vec<vectorcraft_doc::Effect>| {
        let effects = std::iter::once(effect(&format!("plugin.{ID}"), serde_json::json!({}))).chain(more).collect();
        filled(d, rectangle(Rect::new(x, y, x + 40.0, y + 40.0)), Paint::solid(Color::BLACK), effects)
    };
    let alone = |x: f64, more: Vec<vectorcraft_doc::Effect>| {
        let mut d = Document::new(200.0, 100.0);
        let n = square(&mut d, x, 30.0, more);
        with_art(d, vec![n])
    };
    plugin_change_draws_as_new(alone(20.0, vec![]), ID, small.clone(), big.clone());
    plugin_change_draws_as_new(alone(20.0, vec![]), ID, small.clone(), None);
    plugin_change_draws_as_new(alone(20.0, vec![drop_shadow()]), ID, small.clone(), big.clone());
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 1.0}));
    plugin_change_draws_as_new(alone(20.0, vec![blur]), ID, small.clone(), big.clone());
    // A clip group whose clipping path, the square, has the plug-in effect: it clips a red
    // rectangle over the whole view by the shape the plug-in draws.
    let mut d = Document::new(200.0, 100.0);
    let mut clip = square(&mut d, 20.0, 30.0, vec![]);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let red = filled(&mut d, rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(red)], clip: true });
    plugin_change_draws_as_new(with_art(d, vec![group]), ID, small.clone(), big.clone());
    // An instance of symbol `Shaped`, a group of the square around the origin.
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, -20.0, -20.0, vec![]);
    let art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shaped".into(), xf: Affine::translate((100.0, 50.0)) });
    plugin_change_draws_as_new(with_art(d, vec![instance]), ID, small.clone(), big);
    // Left of the view, the square is culled until the plug-in draws it in the view.
    plugin_change_draws_as_new(alone(-100.0, vec![]), ID, None, small.clone());
    let mut d = Document::new(200.0, 100.0);
    let n = square(&mut d, -100.0, 30.0, vec![]);
    let group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    plugin_change_draws_as_new(with_art(d, vec![group]), ID, None, small);
    // The instance's box lies from (-50, 30) to (-10, 70). Its cull bounds grow by how far the
    // effects in the art paint past the art, which the plug-in's first shape does not.
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, -20.0, -20.0, vec![]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shaped".into(), xf: Affine::translate((-30.0, 50.0)) });
    plugin_change_draws_as_new(with_art(d, vec![instance]), ID, Some(triangle(-15.0, -15.0, 10.0)), Some(triangle(0.0, 0.0, 150.0)));
}

/// A brushed line left of the view is drawn where a plug-in installed for the first time draws the brush art
/// with its effect: in the view.
#[test]
fn a_brushed_line_out_of_the_view_follows_the_plugin_in_its_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let _fonts = fonts_steady();
    const ID: &str = "test.render.brushart";
    let mut d = Document::new(200.0, 100.0);
    let dot = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = filled(&mut d, dot, Paint::solid(Color::BLACK), vec![effect(&format!("plugin.{ID}"), serde_json::json!({}))]);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let line = craft_geom::shapes::line(craft_geom::Point::new(-60.0, 20.0), craft_geom::Point::new(-60.0, 80.0));
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Dots".into());
    let line = Node::path(d.alloc_id(), line, look);
    plugin_change_draws_as_new(with_art(d, vec![line]), ID, None, Some(triangle(0.0, 0.0, 150.0)));
}

/// Installing a plug-in between two frames leaves the path a renderer keeps for a plain square and
/// the art it keeps for a group with a Transform effect: the second frame draws them from what was
/// kept.
#[test]
fn installing_a_plugin_keeps_what_is_kept_for_other_objects() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    let mut d = Document::new(200.0, 100.0);
    let square = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 60.0, 70.0)), Paint::solid(Color::BLACK), vec![]);
    let inner = filled(&mut d, rectangle(Rect::new(120.0, 30.0, 160.0, 70.0)), Paint::solid(Color::BLACK), vec![]);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    group.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10.0})));
    let d = with_art(d, vec![square, group]);
    let [square, group] = [0, 1].map(|i| d.layers[0].children().unwrap()[i].clone());
    let kept = |r: &mut Renderer| {
        let path = r.geom.get(&(Arc::as_ptr(&square) as usize)).and_then(|e| e.path.clone()).unwrap();
        let art = r.fx_arts.get(&(Arc::as_ptr(&group) as usize), r.stamp).map(|e| e.1.clone()).unwrap();
        (path, art)
    };
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&d, 200, 100, Affine::IDENTITY, &opts);
    let before = kept(&mut r);
    install_shape("test.render.other", &triangle(0.0, 0.0, 10.0));
    r.render(&d, 200, 100, Affine::IDENTITY, &opts);
    let after = kept(&mut r);
    assert!(Arc::ptr_eq(&before.0, &after.0), "the square's path is kept");
    assert!(Arc::ptr_eq(&before.1, &after.1), "the group's art is kept");
}

/// The image of a Rasterize effect around a guide that the view hides follows the plug-ins installed: in
/// the next frame it holds the larger shape that the plug-in installed again draws.
#[test]
fn a_rasterize_image_beside_a_hidden_guide_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    const ID: &str = "test.render.guided";
    let mut d = Document::new(200.0, 100.0);
    let plugin = effect(&format!("plugin.{ID}"), serde_json::json!({}));
    let square = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 60.0, 70.0)), Paint::solid(Color::BLACK), vec![plugin]);
    let mut guide = filled(&mut d, rectangle(Rect::new(180.0, 10.0, 190.0, 20.0)), Paint::solid(Color::BLACK), vec![]);
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
    *is_guide = true;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(guide)]);
    group.appearance.effects.push(effect("rasterize", serde_json::json!({"background": "white"})));
    let d = with_art(d, vec![group]);
    let opts = RenderOptions { background: None, hide_guides: true, ..Default::default() };
    let mut r = Renderer::new();
    install_shape(ID, &triangle(30.0, 40.0, 30.0));
    let drawn = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
    assert_eq!(drawn.pixel(90, 45)[3], 0, "the image ends at x 60");
    install_shape(ID, &triangle(30.0, 40.0, 120.0));
    let drawn = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
    assert_eq!(drawn.pixel(90, 45)[3], 255, "the image holds the larger triangle");
}

/// The art drawn for an object's effects follows the plug-ins installed: in the next frame, a group
/// with a plug-in effect, the same group feathered (Feather clips to the art's outline), a feathered
/// group with an instance of a symbol whose art has a plug-in effect, a group with a Transform effect
/// holding a square with a plug-in effect, an instance of symbol `S` ([`symbol_art`]) and type, each
/// with a plug-in effect, are drawn as the plug-in installed again with another shape draws them.
#[test]
fn effect_art_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    const ID: &str = "test.render.art";
    let plugin = || effect(&format!("plugin.{ID}"), serde_json::json!({}));
    let (small, big) = (Some(triangle(30.0, 40.0, 30.0)), Some(triangle(30.0, 40.0, 120.0)));
    // A group of a black square, with the plug-in effect and `more` effects.
    let group = |more: Vec<vectorcraft_doc::Effect>| {
        let mut d = Document::new(200.0, 100.0);
        let square = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 60.0, 70.0)), Paint::solid(Color::BLACK), vec![]);
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        group.appearance.effects = std::iter::once(plugin()).chain(more).collect();
        with_art(d, vec![group])
    };
    plugin_change_draws_as_new(group(vec![]), ID, small.clone(), big.clone());
    let feather = effect("stylize.feather", serde_json::json!({"radius": 2.0}));
    plugin_change_draws_as_new(group(vec![feather.clone()]), ID, small.clone(), big.clone());
    // A feathered group that shows the square with the plug-in effect through a symbol instance.
    let mut d = Document::new(200.0, 100.0);
    let square = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 60.0, 70.0)), Paint::solid(Color::BLACK), vec![plugin()]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(square) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    let mut feathered = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    feathered.appearance.effects.push(feather);
    plugin_change_draws_as_new(with_art(d, vec![feathered]), ID, small.clone(), big.clone());
    // A group with a Transform effect holding a square with the plug-in effect: the group's art
    // holds what the plug-in draws for the square.
    let mut d = Document::new(200.0, 100.0);
    let square = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 60.0, 70.0)), Paint::solid(Color::BLACK), vec![plugin()]);
    let mut moved = Node::group(d.alloc_id(), vec![Arc::new(square)]);
    moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10.0})));
    plugin_change_draws_as_new(with_art(d, vec![moved]), ID, small.clone(), big.clone());
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((100.0, 50.0)) });
    instance.appearance.effects.push(plugin());
    plugin_change_draws_as_new(with_art(d, vec![instance]), ID, small.clone(), big.clone());
    let mut d = Document::new(200.0, 100.0);
    let style = CharStyle { size: 30.0, ..Default::default() };
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 60.0), "Hamburg", style))));
    text.appearance.effects.push(plugin());
    plugin_change_draws_as_new(with_art(d, vec![text]), ID, small, big);
}

/// Live objects follow the plug-ins installed: in the next frame, an envelope that distorts the
/// appearance of a band with a plug-in effect, the same envelope without Distort Appearance, an
/// envelope that distorts the appearance of an instance of a symbol whose art has a plug-in effect,
/// and a blend of two squares with a plug-in effect are drawn as the plug-in installed again with
/// another shape draws them.
#[test]
fn live_objects_follow_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    const ID: &str = "test.render.live";
    let plugin = || effect(&format!("plugin.{ID}"), serde_json::json!({}));
    let (small, big) = (Some(triangle(30.0, 40.0, 30.0)), Some(triangle(30.0, 40.0, 120.0)));
    let black = |d: &mut Document, r: Rect| filled(d, rectangle(r), Paint::solid(Color::BLACK), vec![plugin()]);
    let mut d = Document::new(200.0, 100.0);
    let band = black(&mut d, Rect::new(20.0, 30.0, 180.0, 70.0));
    let envelope = arc_envelope(&mut d, vec![band], true);
    plugin_change_draws_as_new(with_art(d, vec![envelope]), ID, small.clone(), big.clone());
    let mut d = Document::new(200.0, 100.0);
    let band = black(&mut d, Rect::new(20.0, 30.0, 180.0, 70.0));
    let envelope = arc_envelope(&mut d, vec![band], false);
    plugin_change_draws_as_new(with_art(d, vec![envelope]), ID, small.clone(), big.clone());
    // Symbol `Shaped` is a square with the plug-in effect.
    let mut d = Document::new(200.0, 100.0);
    let art = black(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shaped".into(), xf: Affine::translate((100.0, 50.0)) });
    let envelope = arc_envelope(&mut d, vec![instance], true);
    plugin_change_draws_as_new(with_art(d, vec![envelope]), ID, small.clone(), big.clone());
    let mut d = Document::new(200.0, 100.0);
    let keys = [Rect::new(20.0, 30.0, 40.0, 50.0), Rect::new(140.0, 30.0, 160.0, 50.0)].map(|r| Arc::new(black(&mut d, r)));
    let spec = vectorcraft_doc::live::BlendSpec { spacing: vectorcraft_doc::live::BlendSpacing::Steps(3), ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
    plugin_change_draws_as_new(with_art(d, vec![blend]), ID, small, big);
}

/// A placed document of `d` under file key `key`, placed by `xf`: a 40 × 20 artboard holding a
/// black 20 × 20 square at its top left with live-effect plug-in `id` as its effect. The file's
/// read is kept ([`vectorcraft_doc::placed_document::prime`]), so it is drawn without a loader.
fn placed_with_plugin(d: &mut Document, key: &str, id: &str, xf: Affine) -> Node {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{ImageBlob, LinkInfo, NodeId, PlacedDocument};
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    let p = PlacedDocument {
        link: LinkInfo::new("/art/card.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 40.0,
        height: 20.0,
        xf,
        placement: Default::default(),
    };
    let mut inner = Document::new(40.0, 20.0);
    inner.layers.clear();
    let mut square = Node::path(
        NodeId(1),
        rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    square.appearance.effects.push(effect(&format!("plugin.{id}"), serde_json::json!({})));
    let art = Node::group(NodeId(0), vec![Arc::new(square)]);
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (inner, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
    d.images.insert(key.into(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
}

/// The shapes the plug-in of the placed-document tests draws first and after it is installed
/// again. The plug-in draws the same shape wherever its input is: the big triangle reaches over
/// the whole view, for art evaluated in the view's coordinates as well as for art drawn in the
/// placed document's.
fn placed_plugin_shapes() -> (Option<craft_geom::PathData>, Option<craft_geom::PathData>) {
    (Some(triangle(0.0, 0.0, 10.0)), Some(triangle(0.0, 0.0, 300.0)))
}

/// The 40 × 20 placed document's place in the view of the placed-document tests, from (60, 30) to
/// (140, 70).
fn placed_card() -> Affine {
    Affine::translate((60.0, 30.0)) * Affine::scale(2.0)
}

/// An envelope that distorts the appearance of a placed document whose art has a plug-in effect is
/// drawn in the next frame as the plug-in installed again with another shape draws it, and as it
/// is without the plug-in after the plug-in is removed.
#[test]
fn an_envelope_around_a_placed_document_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    const ID: &str = "test.render.live-placed-envelope";
    let (small, big) = placed_plugin_shapes();
    let enveloped = |key: &str| {
        let mut d = Document::new(200.0, 100.0);
        let placed = placed_with_plugin(&mut d, key, ID, placed_card());
        let envelope = arc_envelope(&mut d, vec![placed], true);
        with_art(d, vec![envelope])
    };
    plugin_change_draws_as_new(enveloped("live-placed-envelope"), ID, small.clone(), big);
    plugin_change_draws_as_new(enveloped("live-placed-envelope-removed"), ID, small, None);
}

/// An envelope that distorts the appearance of an instance of a symbol whose art is a placed
/// document with a plug-in effect is drawn in the next frame as the plug-in installed again with
/// another shape draws it.
#[test]
fn an_envelope_around_a_symbol_of_a_placed_document_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    const ID: &str = "test.render.live-placed-symbol";
    let (small, big) = placed_plugin_shapes();
    // Symbol `Card` is the placed document around the origin.
    let mut d = Document::new(200.0, 100.0);
    let art = placed_with_plugin(&mut d, "live-placed-symbol", ID, Affine::translate((-40.0, -20.0)) * Affine::scale(2.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::translate((100.0, 50.0)) });
    let envelope = arc_envelope(&mut d, vec![instance], true);
    plugin_change_draws_as_new(with_art(d, vec![envelope]), ID, small, big);
}

/// An envelope that bends the tiles of a pattern whose art is a placed document with a plug-in
/// effect is drawn in the next frame as the plug-in installed again with another shape draws it.
#[test]
fn an_envelope_around_a_pattern_of_a_placed_document_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    const ID: &str = "test.render.live-placed-pattern";
    let (small, big) = placed_plugin_shapes();
    // Pattern `Cards` tiles the placed document 40 × 20 in a 50 × 30 tile; a band is filled with it.
    let mut d = Document::new(200.0, 100.0);
    let art = placed_with_plugin(&mut d, "live-placed-pattern", ID, Affine::IDENTITY);
    let mut def = PatternDef::new("Cards", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 50.0, 30.0);
    d.patterns.push(def);
    let band = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), pattern_paint("Cards"), vec![]);
    let envelope = arc_envelope(&mut d, vec![band], true);
    plugin_change_draws_as_new(with_art(d, vec![envelope]), ID, small, big);
}

/// The art drawn for a group with a Transform effect around a placed document whose art has a
/// plug-in effect is drawn in the next frame as the plug-in installed again with another shape
/// draws it.
#[test]
fn effect_art_around_a_placed_document_follows_the_plugins_installed() {
    let _fonts = fonts_steady();
    const ID: &str = "test.render.live-placed-moved";
    let (small, big) = placed_plugin_shapes();
    let mut d = Document::new(200.0, 100.0);
    let placed = placed_with_plugin(&mut d, "live-placed-moved", ID, placed_card());
    let mut moved = Node::group(d.alloc_id(), vec![Arc::new(placed)]);
    moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 10.0})));
    plugin_change_draws_as_new(with_art(d, vec![moved]), ID, small, big);
}

/// Pattern tiles and the rasters of raster effects follow the plug-ins installed when the art of a
/// pattern or of a symbol has a plug-in effect: in the next frame, a band filled with such a
/// pattern, the band with a drop shadow, and a group with a drop shadow around an instance of such
/// a symbol are drawn as the plug-in installed again with another shape draws them.
#[test]
fn pattern_and_symbol_art_with_plugin_effects_follow_the_plugins_installed() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    const ID: &str = "test.render.tiles";
    let plugin = || effect(&format!("plugin.{ID}"), serde_json::json!({}));
    // Pattern `Shaped` is a 10 × 10 square with the plug-in effect in a 20 × 20 tile, inside which
    // the plug-in draws; a band of `d` is filled with it.
    let band = |d: &mut Document, effects: Vec<vectorcraft_doc::Effect>| {
        let square = filled(d, rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::BLACK), vec![plugin()]);
        let mut def = PatternDef::new("Shaped", vec![Arc::new(square)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        filled(d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), pattern_paint("Shaped"), effects)
    };
    let (small, big) = (Some(triangle(0.0, 0.0, 10.0)), Some(triangle(0.0, 0.0, 20.0)));
    let mut d = Document::new(200.0, 100.0);
    let n = band(&mut d, vec![]);
    plugin_change_draws_as_new(with_art(d, vec![n]), ID, small.clone(), big.clone());
    let mut d = Document::new(200.0, 100.0);
    let n = band(&mut d, vec![drop_shadow()]);
    plugin_change_draws_as_new(with_art(d, vec![n]), ID, small, big);
    // Symbol `Shaped` is a square around the origin with the plug-in effect, which draws inside
    // the instance's box, from (80, 30) to (120, 70).
    let mut d = Document::new(200.0, 100.0);
    let art = filled(&mut d, rectangle(Rect::new(-20.0, -20.0, 20.0, 20.0)), Paint::solid(Color::BLACK), vec![plugin()]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shaped".into(), xf: Affine::translate((100.0, 50.0)) });
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    group.appearance.effects.push(drop_shadow());
    plugin_change_draws_as_new(with_art(d, vec![group]), ID, Some(triangle(82.0, 32.0, 10.0)), Some(triangle(82.0, 32.0, 30.0)));
}

/// A document draws plug-in effects ([`draws_plugin_effects`]) when an object in its layers, in a
/// symbol's or a pattern's art, or in a brush's art has a visible plug-in effect, and not when its
/// objects have no effect, another effect or a hidden plug-in effect.
#[test]
fn a_document_draws_plugin_effects_where_any_of_its_art_has_one() {
    use craft_geom::shapes::rectangle;
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
    let plugin = || effect("plugin.test.render.draws", serde_json::json!({}));
    let square = |d: &mut Document, effects: Vec<vectorcraft_doc::Effect>| {
        filled(d, rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::BLACK), effects)
    };
    let mut cases: Vec<(&str, Document, bool)> = vec![];
    for (name, effects, draws) in [
        ("no effect", vec![], false),
        ("another effect", vec![drop_shadow()], false),
        ("hidden plug-in effect", vec![vectorcraft_doc::Effect { visible: false, ..plugin() }], false),
        ("plug-in effect", vec![plugin()], true),
    ] {
        let mut d = Document::new(200.0, 100.0);
        let n = square(&mut d, effects);
        cases.push((name, with_art(d, vec![n]), draws));
    }
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, vec![plugin()]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shaped".into(), art: Arc::new(art) });
    cases.push(("symbol art", d, true));
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, vec![plugin()]);
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Shaped", vec![Arc::new(art)]));
    cases.push(("pattern art", d, true));
    let mut d = Document::new(200.0, 100.0);
    let art = square(&mut d, vec![plugin()]);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Shaped".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
    cases.push(("brush art", d, true));
    // A placed document's file can have plug-in effects, wherever the document shows it.
    for (name, d) in placed_documents_in_art() {
        cases.push((name, d, true));
    }
    let wrong: Vec<&str> = cases.iter().filter(|(_, d, draws)| draws_plugin_effects(d) != *draws).map(|(name, ..)| *name).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A document draws type ([`crate::node_checks::draws_type`]) when an object in its layers holds
/// type or a placed document, whose file can hold type, also in a group, in an opacity mask, in a
/// symbol's or a pattern's art, or in a brush's art; not when it holds only paths.
#[test]
fn a_document_draws_type_where_any_of_its_art_holds_type_or_a_placed_document() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let mut cases: Vec<(&str, Document, bool)> = placed_documents_in_art().into_iter().map(|(name, d)| (name, d, true)).collect();
    let mut d = Document::new(200.0, 100.0);
    let n = filled(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::BLACK), vec![]);
    cases.push(("a path", with_art(d, vec![n]), false));
    let mut d = Document::new(200.0, 100.0);
    let t = TextObject::point(craft_geom::Point::new(2.0, 14.0), "Hamburg", CharStyle::default());
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    cases.push(("type", with_art(d, vec![n]), true));
    let wrong: Vec<&str> = cases.iter().filter(|(_, d, draws)| crate::node_checks::draws_type(d) != *draws).map(|(name, ..)| *name).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Documents whose only art beyond a plain path is a placed document: in a layer, in a group, in an
/// opacity mask, and in a symbol's, a pattern's and a brush's art.
fn placed_documents_in_art() -> Vec<(&'static str, Document)> {
    use craft_geom::shapes::rectangle;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let placed = |d: &mut Document| {
        let p = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/card.vectorcraft"),
            key: "card".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
    };
    let square = |d: &mut Document| filled(d, rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Paint::solid(Color::BLACK), vec![]);
    let mut out = vec![];
    let mut d = Document::new(200.0, 100.0);
    let n = placed(&mut d);
    out.push(("placed document", with_art(d, vec![n])));
    let mut d = Document::new(200.0, 100.0);
    let n = placed(&mut d);
    let g = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    out.push(("placed document in a group", with_art(d, vec![g])));
    let mut d = Document::new(200.0, 100.0);
    let mut n = square(&mut d);
    let mask = placed(&mut d);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    out.push(("placed document in an opacity mask", with_art(d, vec![n])));
    let mut d = Document::new(200.0, 100.0);
    let art = placed(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Card".into(), art: Arc::new(art) });
    let n = square(&mut d);
    out.push(("placed document in symbol art", with_art(d, vec![n])));
    let mut d = Document::new(200.0, 100.0);
    let art = placed(&mut d);
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Cards", vec![Arc::new(art)]));
    let n = square(&mut d);
    out.push(("placed document in pattern art", with_art(d, vec![n])));
    let mut d = Document::new(200.0, 100.0);
    let art = placed(&mut d);
    vectorcraft_brush::store(&mut d, &[Brush { name: "Cards".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let n = square(&mut d);
    out.push(("placed document in brush art", with_art(d, vec![n])));
    out
}

fn effect(id: &str, params: serde_json::Value) -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: id.into(), params, visible: true }
}

/// A drop shadow 4 pt right and down, blurred 1 pt, at full opacity.
fn drop_shadow() -> vectorcraft_doc::Effect {
    effect("stylize.dropShadow", serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100}))
}

/// A path of `d` filled with `fill` (no stroke), with `effects`.
fn filled(d: &mut Document, shape: craft_geom::PathData, fill: Paint, effects: Vec<vectorcraft_doc::Effect>) -> Node {
    let mut n = Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0));
    n.appearance.effects = effects;
    n
}

/// `d` with `art` added to its first layer, bottom first.
fn with_art(mut d: Document, art: Vec<Node>) -> Document {
    let l = d.layers[0].id;
    for n in art {
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

/// Pattern `Checks`: a 10 × 10 square of `color` in a 20 × 20 tile.
fn checks(color: Color) -> vectorcraft_doc::pattern::PatternDef {
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let art = Node::path(NodeId(900), square, vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    let mut def = vectorcraft_doc::pattern::PatternDef::new("Checks", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    def
}

/// Raster effects on a document's own objects are made again when a pattern they paint with
/// changes: its art (as Done Editing Pattern writes it) under a blur, and its tile type (as
/// Pattern Options sets it) under a blur and a drop shadow.
#[test]
fn rasters_draw_pattern_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{TileType, pattern_paint};
    let doc = || {
        let mut d = Document::new(200.0, 100.0);
        d.patterns.push(checks(Color::rgb(1.0, 0.0, 0.0)));
        let blur = effect("blur.gaussian", serde_json::json!({"radius": 2.0}));
        let blurred = filled(&mut d, rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), pattern_paint("Checks"), vec![blur]);
        let shadowed = filled(&mut d, rectangle(Rect::new(110.0, 10.0, 180.0, 80.0)), pattern_paint("Checks"), vec![drop_shadow()]);
        with_art(d, vec![blurred, shadowed])
    };
    edit_draws_as_new(doc(), |d| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.art = checks(Color::rgb(0.0, 0.0, 1.0)).art;
        }
    });
    edit_draws_as_new(doc(), |d| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.tile_type = TileType::BrickByRow { offset: 0.5 };
        }
    });
}

/// #1723: a pattern's tile is drawn again when what its art shows changes while the art itself
/// doesn't: a symbol an instance in it shows, another pattern it is painted with, or a brush it is
/// stroked with. So is a raster effect on an object painted with such a pattern.
#[test]
fn pattern_tiles_draw_edits_to_what_their_art_shows() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let tile = |name: &str, art: Node| {
        let mut def = PatternDef::new(name, vec![Arc::new(art)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        def
    };
    // Pattern `Stamps` shows symbol `S`; pattern `Outer` is a square painted with pattern `Checks`.
    let doc = |pattern: &str, effects: Vec<vectorcraft_doc::Effect>| {
        let mut d = Document::new(200.0, 100.0);
        let art = symbol_art(&mut d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((10.0, 10.0)) });
        d.patterns.push(tile("Stamps", shown));
        d.patterns.push(checks(Color::rgb(1.0, 0.0, 0.0)));
        let square = filled(&mut d, rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), pattern_paint("Checks"), vec![]);
        d.patterns.push(tile("Outer", square));
        let painted = filled(&mut d, rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)), pattern_paint(pattern), effects);
        with_art(d, vec![painted])
    };
    let new_symbol = |d: &mut Document| {
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let bar = Node::path(d.alloc_id(), rectangle(Rect::new(-8.0, -2.0, 8.0, 2.0)), red);
        d.symbols[0].art = Arc::new(bar);
    };
    let new_checks = |d: &mut Document| {
        if let Some(def) = d.pattern_mut("Checks") {
            def.art = checks(Color::rgb(0.0, 0.0, 1.0)).art;
        }
    };
    let blur = || vec![effect("blur.gaussian", serde_json::json!({"radius": 2.0}))];
    edit_draws_as_new(doc("Stamps", vec![]), new_symbol);
    edit_draws_as_new(doc("Stamps", blur()), new_symbol);
    edit_draws_as_new(doc("Outer", vec![]), new_checks);
    edit_draws_as_new(doc("Outer", blur()), new_checks);
    // Pattern `Brushed` is a line stroked with a calligraphic brush; the brush gets wider.
    let mut d = Document::new(200.0, 100.0);
    let mut stroke = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let brushed = Node::path(d.alloc_id(), craft_geom::shapes::line((2.0, 10.0).into(), (18.0, 10.0).into()), stroke);
    d.patterns.push(tile("Brushed", brushed));
    let painted = filled(&mut d, rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)), pattern_paint("Brushed"), vec![]);
    edit_draws_as_new(with_art(d, vec![painted]), |d| resize_round_brush(d, 12.0));
}

/// Raster effects are made again when a symbol shown inside another symbol changes (a group's drop
/// shadow around an instance of the other symbol), when a brush definition changes (a brushed
/// stroke's drop shadow), and when an image's pixels change under the same key, as when a linked
/// file is read again (a blur).
#[test]
fn rasters_draw_symbol_brush_and_image_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::{line, rectangle};
    // A group of an instance of symbol `A`, whose art shows symbol `S`, and a green square.
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    let a = Node::group(d.alloc_id(), vec![Arc::new(shown)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "A".into(), art: Arc::new(a) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "A".into(), xf: Affine::translate((50.0, 50.0)) });
    let green = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(0.0, 0.8, 0.0)), Paint::None, 0.0);
    let square = Node::path(d.alloc_id(), rectangle(Rect::new(120.0, 30.0, 160.0, 70.0)), green);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance), Arc::new(square)]);
    group.appearance.effects.push(drop_shadow());
    edit_draws_as_new(with_art(d, vec![group]), |d| {
        let bar = rectangle(Rect::new(-20.0, -4.0, 20.0, 4.0));
        let red = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let s = d.symbols.iter().position(|s| s.name == "S").unwrap();
        d.symbols[s].art = Arc::new(Node::path(d.alloc_id(), bar, red));
    });
    // A line stroked with a calligraphic brush, with a drop shadow; the brush gets wider.
    let mut d = Document::new(200.0, 100.0);
    let mut stroke = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let mut brushed = Node::path(d.alloc_id(), line((20.0, 50.0).into(), (180.0, 50.0).into()), stroke);
    brushed.appearance.effects.push(drop_shadow());
    edit_draws_as_new(with_art(d, vec![brushed]), |d| resize_round_brush(d, 20.0));
    // A 16 × 16 image drawn 80 × 80, blurred.
    edit_draws_as_new(blurred_image_doc("swapped", 104), |d| {
        d.images.insert("swapped".into(), ImageBlob::new("image/png", png(16, 16, 105)));
    });
}

/// A document showing a 16 × 16 image (`key`, pixels from `seed`) drawn 80 × 80 at (20, 10), under
/// a 1 pt Gaussian Blur.
fn blurred_image_doc(key: &str, seed: u8) -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.images.insert(key.into(), ImageBlob::new("image/png", png(16, 16, seed)));
    let xf = Affine::translate((20.0, 10.0)) * Affine::scale(5.0);
    let im = ImageObject { key: key.into(), width: 16, height: 16, xf, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    with_art(d, vec![n])
}

/// Type in a family no font has, 30 pt at (10, 60), with effect `fx`.
fn missing_font_type(d: &mut Document, fx: vectorcraft_doc::Effect) -> Node {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let style = CharStyle { size: 30.0, font_family: "No Such Family".into(), ..Default::default() };
    let mut t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 60.0), "Hamburg", style))));
    t.appearance.effects.push(fx);
    t
}

/// Raster effects are made again when a document or layer setting they read changes: the raster
/// resolution under De-Interlace, Page Knockout Group around a blurred group of translucent
/// objects, the Highlight Substituted Fonts and Highlight Alternate Glyphs preferences under a
/// blur, and the layer's Dim Images under an image's blur.
#[test]
fn rasters_draw_document_and_layer_setting_edits() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    // The path holds ten bars, 1 pt high and 2 pt apart.
    let mut d = Document::new(200.0, 100.0);
    d.raster_effects_ppi = 72.0;
    let mut bars = rectangle(Rect::new(20.0, 20.0, 180.0, 21.0));
    for k in 1..10 {
        let y = 20.0 + 2.0 * k as f64;
        bars.subpaths.extend(rectangle(Rect::new(20.0, y, 180.0, y + 1.0)).subpaths);
    }
    let striped = filled(&mut d, bars, Paint::solid(Color::BLACK), vec![effect("video.deinterlace", serde_json::json!({}))]);
    edit_draws_as_new(with_art(d, vec![striped]), |d| d.raster_effects_ppi = 24.0);
    // A blurred group of two overlapping squares at 50% opacity.
    let mut d = Document::new(200.0, 100.0);
    let mut squares = vec![];
    for (x, color) in [(40.0, Color::rgb(1.0, 0.0, 0.0)), (80.0, Color::rgb(0.0, 0.0, 1.0))] {
        let mut n = filled(&mut d, rectangle(Rect::new(x, 20.0, x + 60.0, 80.0)), Paint::solid(color), vec![]);
        n.opacity = 0.5;
        squares.push(Arc::new(n));
    }
    let mut group = Node::group(d.alloc_id(), squares);
    group.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    edit_draws_as_new(with_art(d, vec![group]), |d| d.page_knockout = true);
    // Blurred type in a missing family, with the substitution highlights on screen.
    let mut d = Document::new(200.0, 100.0);
    let blurred = missing_font_type(&mut d, effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    let mut d = with_art(d, vec![blurred]);
    let highlights = RenderOptions { background: Some([255, 255, 255, 255]), highlight_substitutions: true, ..Default::default() };
    let unhighlighted = RenderOptions { highlight_substituted_fonts: false, ..highlights.clone() };
    // The first lookup of the missing family catalogs the installed fonts, which changes the font
    // generation: a frame drawn first does that.
    Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &highlights);
    // Preferences › Type › Highlight Substituted Fonts turned on between two frames.
    draws_as_new(&mut d, &unhighlighted, &highlights, |_| {});
    // Blurred type with a ligature, with Highlight Alternate Glyphs turned on between two frames.
    let mut d = Document::new(200.0, 100.0);
    let mut ligature = missing_font_type(&mut d, effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    if let NodeKind::Text(t) = &mut ligature.kind {
        **t = vectorcraft_doc::text::TextObject::point(
            craft_geom::Point::new(10.0, 60.0),
            "fi",
            vectorcraft_doc::text::CharStyle { size: 48.0, font_family: "Source Serif 4".into(), ..Default::default() },
        );
    }
    let mut d = with_art(d, vec![ligature]);
    let alternates = RenderOptions { highlight_alternate_glyphs: true, ..highlights.clone() };
    Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &highlights);
    draws_as_new(&mut d, &highlights, &alternates, |_| {});
    // The layer of a blurred image dims its images to 50%.
    edit_draws_as_new(blurred_image_doc("dimmed", 106), |d| {
        if let NodeKind::Layer { dim_images, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
            *dim_images = Some(50);
        }
    });
}

/// Raster effects are made again when a view option their content is drawn with changes: Pixel
/// Preview's hard-edged images under a blur, Anti-aliased Artwork off under a blur, Overprint
/// Preview for overprinting characters in a blurred group, and isolation mode for a group inside a
/// blurred group, entered and left.
#[test]
fn rasters_follow_the_view_options() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::{ellipse, rectangle};
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let on_white = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let unchanged = |_: &mut Document| {};
    draws_as_new(&mut blurred_image_doc("pixels", 107), &on_white, &RenderOptions { smooth_images: false, ..on_white.clone() }, unchanged);
    let mut d = Document::new(200.0, 100.0);
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 0.5}));
    let oval = filled(&mut d, ellipse(Rect::new(30.0, 10.0, 170.0, 90.0)), Paint::solid(Color::BLACK), vec![blur]);
    let hard = RenderOptions { anti_alias: AntiAlias::None, ..on_white.clone() };
    draws_as_new(&mut with_art(d, vec![oval]), &on_white, &hard, unchanged);
    // A blurred group of a red rectangle and cyan type whose characters overprint.
    let mut d = Document::new(200.0, 100.0);
    let red = filled(&mut d, rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]);
    let style = CharStyle { size: 50.0, fill: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), overprint_fill: true, ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(text)]);
    group.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    let overprints = RenderOptions { overprint_preview: true, ..on_white.clone() };
    draws_as_new(&mut with_art(d, vec![group]), &on_white, &overprints, unchanged);
    // A blurred group of a red square and a group holding a blue square: isolating the inner group
    // dims the red square.
    let mut d = Document::new(200.0, 100.0);
    let red = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]);
    let blue = filled(&mut d, rectangle(Rect::new(110.0, 20.0, 170.0, 80.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), vec![]);
    let inner = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
    let isolated = RenderOptions { isolated: Some(inner.id), ..on_white.clone() };
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(inner)]);
    outer.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    let mut d = with_art(d, vec![outer]);
    draws_as_new(&mut d, &on_white, &isolated, unchanged);
    draws_as_new(&mut d, &isolated, &on_white, unchanged);
}

/// Overprinting white characters over red in Overprint Preview: paper white knocks out while
/// Discard White Overprint is on and vanishes into the red when it is turned off; a white spot ink
/// overprints with it on. In Separations Preview paper white characters knock the plate out too.
#[test]
fn overprinting_white_characters_follow_discard_white_overprint() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let typed = || {
        let mut d = Document::new(200.0, 100.0);
        d.swatches.push(vectorcraft_color::Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
        let red = filled(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]);
        let style = CharStyle { size: 50.0, fill: Paint::solid(white), overprint_fill: true, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))));
        with_art(d, vec![red, text])
    };
    let overprints = RenderOptions { overprint_preview: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    draws_as_new(&mut typed(), &overprints, &overprints, |d| d.setup.discard_white_overprint = false);
    draws_as_new(&mut typed(), &overprints, &overprints, |d| {
        let text = d.layers[0].children().unwrap()[1].id;
        if let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) {
            t.runs.iter_mut().for_each(|r| r.style.fill = Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 1.0 });
        }
    });
    // Knocking out shows the white of the characters; overprinting leaves only the red.
    let whites = |d: &Document, opts: &RenderOptions| {
        Renderer::new().render(d, 200, 100, Affine::IDENTITY, opts).pixels.chunks(4).filter(|p| p[0] > 250 && p[1] > 250 && p[2] > 250).count()
    };
    let mut d = typed();
    assert!(whites(&d, &overprints) > 0, "paper white knocks out");
    d.setup.discard_white_overprint = false;
    assert_eq!(whites(&d, &overprints), 0, "with the option off it overprints");
    let mut d = typed();
    let text = d.layers[0].children().unwrap()[1].id;
    if let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) {
        t.runs.iter_mut().for_each(|r| r.style.fill = Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 1.0 });
    }
    assert_eq!(whites(&d, &overprints), 0, "a white spot ink overprints");
    // Separations Preview: paper white characters over cyan knock the Cyan plate out.
    let mut d = Document::new(200.0, 100.0);
    let cyan =
        filled(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), vec![]);
    let style = CharStyle { size: 50.0, fill: Paint::solid(white), overprint_fill: true, ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))));
    let mut d = with_art(d, vec![cyan, text]);
    let seps = RenderOptions { background: Some([255, 255, 255, 255]), ..proof_views(&["Cyan"]).1 };
    assert!(whites(&d, &seps) > 0, "paper white knocks the Cyan plate out");
    d.setup.discard_white_overprint = false;
    assert_eq!(whites(&d, &seps), 0, "with the option off the cyan shows through");
    // Magenta characters over cyan, with only the Cyan plate shown: they put none of it down, so
    // the cyan shows through them, as if they were not there.
    let magenta = |with_text: bool| {
        let mut d = Document::new(200.0, 100.0);
        let cyan =
            filled(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), vec![]);
        let style = CharStyle { size: 50.0, fill: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), overprint_fill: true, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))));
        let d = with_art(d, if with_text { vec![cyan, text] } else { vec![cyan] });
        Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &proof_views(&["Cyan"]).1).pixels
    };
    assert!(magenta(true) == magenta(false), "the characters leave the cyan plate as it is");
}

/// An instance that recolors overprinting characters or an overprinting square of its symbol, over cyan: a
/// paper white knocks the cyan out and magenta leaves it, in Overprint Preview and on the Cyan plate,
/// whatever the symbol's own color. A frame after the instance's color, the symbol's art or Discard White
/// Overprint changes draws what a new renderer draws.
#[test]
fn recolored_instances_follow_edits_in_the_proof_previews() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::SymbolOverride;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let [white, magenta] = [(0.0, 0.0), (0.0, 1.0)].map(|(c, m)| Paint::solid(Color::cmyk(c, m, 0.0, 0.0)));
    let recolor = |d: &mut Document, paint: &Paint| {
        let id = d.layers[0].children().unwrap()[1].id;
        let change = SymbolOverride { path: vec![], fill: Some(paint.clone()), ..Default::default() };
        d.node_mut(id).unwrap().extras_mut().symbol_overrides = vec![change];
    };
    let page = |typed: bool, own: &Paint, given: &Paint| {
        let mut d = Document::new(200.0, 100.0);
        let cyan = filled(&mut d, rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), vec![]);
        let art = if typed {
            let style = CharStyle { size: 50.0, fill: own.clone(), overprint_fill: true, ..Default::default() };
            Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))))
        } else {
            let mut square = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), own.clone(), vec![]);
            square.appearance.fill_mut().unwrap().overprint = true;
            square
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(art) });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        let mut d = with_art(d, vec![cyan, instance]);
        recolor(&mut d, given);
        d
    };
    let background = Some([255, 255, 255, 255]);
    let (overprint, cyan_plate) = proof_views(&["Cyan"]);
    for opts in [RenderOptions { background, ..overprint }, RenderOptions { background, ..cyan_plate }] {
        let knocks_out = |d: &Document| {
            let pixels = Renderer::new().render(d, 200, 100, Affine::IDENTITY, &opts).pixels;
            pixels.chunks(4).any(|p| p[..3].iter().all(|c| *c > 250))
        };
        for typed in [true, false] {
            for (own, given, out) in [(&white, &magenta, false), (&magenta, &white, true)] {
                let mut d = page(typed, own, given);
                assert_eq!(knocks_out(&d), out, "type {typed}: {own:?} given {given:?}");
                let back = own.clone();
                draws_as_new(&mut d, &opts, &opts, |d| recolor(d, &back));
            }
            let mut d = page(typed, &magenta, &white);
            draws_as_new(&mut d, &opts, &opts, |d| Arc::make_mut(&mut d.symbols[0].art).transform(Affine::translate((15.0, 5.0)), false));
            draws_as_new(&mut d, &opts, &opts, |d| d.setup.discard_white_overprint = false);
        }
    }
}

/// A document for the proof previews: a cyan square, a magenta circle over it whose black stroke
/// overprints, a white square over the cyan one that overprints, a blurred rectangle in spot color
/// `Spot`, and an instance of symbol `S`, a group holding a yellow square.
fn proof_doc() -> Document {
    use craft_geom::shapes::{ellipse, rectangle};
    let mut d = Document::new(200.0, 100.0);
    let orange = Color::cmyk(0.0, 0.6, 1.0, 0.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Spot".into(), paint: Paint::solid(orange), global: true, spot: true });
    let cyan = filled(&mut d, rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), vec![]);
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let ring = vectorcraft_doc::Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), black, 4.0);
    let mut circle = Node::path(d.alloc_id(), ellipse(Rect::new(40.0, 20.0, 100.0, 80.0)), ring);
    circle.appearance.stroke_mut().unwrap().overprint = true;
    let mut white = filled(&mut d, rectangle(Rect::new(20.0, 30.0, 40.0, 50.0)), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), vec![]);
    white.appearance.fill_mut().unwrap().overprint = true;
    let spot = Paint::Solid { color: orange, swatch: Some("Spot".into()), tint: 1.0 };
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 1.0}));
    let spot = filled(&mut d, rectangle(Rect::new(110.0, 10.0, 150.0, 50.0)), spot, vec![blur]);
    let yellow = filled(&mut d, rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), vec![]);
    let art = Node::group(d.alloc_id(), vec![Arc::new(yellow)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((175.0, 75.0)) });
    with_art(d, vec![cyan, circle, white, spot, instance])
}

/// Overprint Preview, and Separations Preview showing `plates`, which turns Overprint Preview on
/// too (as the canvas draws them).
fn proof_views(plates: &[&str]) -> (RenderOptions, RenderOptions) {
    let overprint = RenderOptions { overprint_preview: true, ..Default::default() };
    let proof = proof::ProofSetup { separations: Some(plates.iter().map(|p| p.to_string()).collect()), ..Default::default() };
    (overprint.clone(), RenderOptions { proof: Some(proof), ..overprint })
}

/// [`proof_views`] with every plate of [`proof_doc`].
fn every_plate() -> (RenderOptions, RenderOptions) {
    proof_views(&["Cyan", "Magenta", "Yellow", "Black", "Spot"])
}

/// With Overprint Preview or Separations Preview on, a second frame of an unchanged document draws
/// the art the first prepared for the preview: it makes no geometry entries. After an object
/// moves, a frame makes them for the object and its layer only. A frame drawn with neither preview
/// lets go of the art, and each frame drawn with a preview draws what a new renderer draws.
#[test]
fn proof_previews_keep_their_art_between_frames() {
    let _fonts = fonts_steady();
    let d = proof_doc();
    let (overprint, separations) = every_plate();
    let frame = |r: &mut Renderer, d: &Document, opts: &RenderOptions| r.render(d, 200, 100, Affine::IDENTITY, opts).pixels;
    let geometry = |r: &Renderer| r.geom.keys().copied().collect::<std::collections::HashSet<_>>();
    for opts in [&overprint, &separations] {
        let mut r = Renderer::new();
        let first = frame(&mut r, &d, opts);
        let kept = geometry(&r);
        assert!(frame(&mut r, &d, opts) == first);
        assert_eq!(geometry(&r), kept, "the second frame makes no geometry entries");
        // The cyan square moves 5 pt right.
        let mut moved = d.clone();
        let square = moved.layers[0].children().unwrap()[0].id;
        moved.node_mut(square).unwrap().transform(Affine::translate((5.0, 0.0)), false);
        assert!(frame(&mut r, &moved, opts) == frame(&mut Renderer::new(), &moved, opts));
        assert_eq!(geometry(&r).difference(&kept).count(), 2, "the square and its layer");
        frame(&mut r, &moved, &RenderOptions::default());
        assert!(r.proof_art.is_none(), "drawn without the previews, the renderer keeps no art for them");
    }
}

/// With Overprint Preview or Separations Preview on, a renderer draws what a new renderer draws
/// after a change to the art or to what the previews read: an object recolored, Discard White
/// Overprint turned off, an overprinting white's swatch made a spot color, a symbol's art
/// recolored (its instance shows the plates of the new art), the spot color redefined, a spot color in a color group redefined, the Spot Colors option set
/// to CMYK values, a plate hidden, Simulate Paper Color, another proof profile, and one preview
/// after the other.
#[test]
fn proof_previews_draw_changes_as_a_new_renderer_does() {
    let _fonts = fonts_steady();
    let (overprint, separations) = every_plate();
    let unchanged = |_: &mut Document| {};
    let recolor_square = |d: &mut Document| {
        let square = d.layers[0].children().unwrap()[0].id;
        d.node_mut(square).unwrap().appearance.set_fill(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
    };
    let recolor_symbol = |d: &mut Document| {
        let mut art = (*d.symbols[0].art).clone();
        if let Some(square) = art.children_mut().and_then(|c| c.first_mut()) {
            Arc::make_mut(square).appearance.set_fill(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        }
        d.symbols[0].art = Arc::new(art);
    };
    for opts in [&overprint, &separations] {
        draws_as_new(&mut proof_doc(), opts, opts, recolor_square);
        draws_as_new(&mut proof_doc(), opts, opts, |d| d.setup.discard_white_overprint = false);
        // The overprinting white square's swatch becomes a spot color, a white ink.
        let mut linked = proof_doc();
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        linked.swatches.push(vectorcraft_color::Swatch { name: "White Ink".into(), paint: Paint::solid(white), global: true, spot: false });
        let square = linked.layers[0].children().unwrap()[2].id;
        if let Some(f) = linked.node_mut(square).unwrap().appearance.fill_mut() {
            f.paint = Paint::Solid { color: white, swatch: Some("White Ink".into()), tint: 1.0 };
        }
        draws_as_new(&mut linked, opts, opts, |d| {
            if let Some(s) = d.swatch_mut("White Ink") {
                s.spot = true;
            }
        });
    }
    draws_as_new(&mut proof_doc(), &separations, &separations, recolor_symbol);
    draws_as_new(&mut proof_doc(), &separations, &separations, |d| {
        if let Some(s) = d.swatch_mut("Spot") {
            s.paint = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        }
    });
    // A square in spot color `Lab Spot`, defined in Lab in a color group, on its own plate.
    let lab_doc = || {
        let mut d = proof_doc();
        // Outside the press gamut, so its CMYK alternate looks different from the Lab colour.
        let lab = Color::lab(50.0, 90.0, 70.0);
        let swatch = vectorcraft_color::Swatch { name: "Lab Spot".into(), paint: Paint::solid(lab), global: true, spot: true };
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Lab".into(), swatches: vec![swatch] });
        let fill = Paint::Solid { color: lab, swatch: Some("Lab Spot".into()), tint: 1.0 };
        let square = filled(&mut d, craft_geom::shapes::rectangle(Rect::new(115.0, 60.0, 155.0, 95.0)), fill, vec![]);
        with_art(d, vec![square])
    };
    let lab_plate = proof_views(&["Cyan", "Magenta", "Yellow", "Black", "Lab Spot"]).1;
    draws_as_new(&mut lab_doc(), &lab_plate, &lab_plate, |d| {
        if let Some(s) = d.swatch_mut("Lab Spot") {
            s.paint = Paint::solid(Color::lab(70.0, -40.0, 30.0));
        }
    });
    draws_as_new(&mut lab_doc(), &lab_plate, &lab_plate, |d| d.spot_use_lab = false);
    let hidden = proof_views(&["Magenta", "Yellow", "Black", "Spot"]).1;
    draws_as_new(&mut proof_doc(), &separations, &hidden, unchanged);
    let with = |f: fn(&mut proof::ProofSetup)| {
        let mut opts = separations.clone();
        if let Some(p) = &mut opts.proof {
            f(p);
        }
        opts
    };
    draws_as_new(&mut proof_doc(), &separations, &with(|p| p.simulate_paper = true), unchanged);
    let device = with(|p| p.target = proof::ProofTarget::Cmyk(vectorcraft_color::cms::DEVICE_CMYK.into()));
    draws_as_new(&mut proof_doc(), &separations, &device, unchanged);
    let cyan = proof_views(&["Cyan"]).1;
    draws_as_new(&mut proof_doc(), &overprint, &cyan, unchanged);
    draws_as_new(&mut proof_doc(), &cyan, &overprint, unchanged);
    // On the Yellow plate the instance is solid while its art is yellow, and blank once it is cyan.
    let yellow = proof_views(&["Yellow"]).1;
    let mut d = proof_doc();
    let mut r = Renderer::new();
    let instance = |r: &mut Renderer, d: &Document| {
        let pixels = r.render(d, 200, 100, Affine::IDENTITY, &yellow).pixels;
        Rendered { width: 200, height: 100, pixels }.pixel(175, 75)
    };
    assert_eq!(instance(&mut r, &d), [0, 0, 0, 255]);
    recolor_symbol(&mut d);
    assert_eq!(instance(&mut r, &d), [255, 255, 255, 255]);
}

/// A thumbnail of an object under a filter that treats color channels apart (Color Halftone) is
/// made again when the document's color mode changes. RGB documents screen three ink planes.
/// CMYK documents screen four ink planes.
#[test]
fn filtered_thumbnails_follow_the_color_mode() {
    let _fonts = fonts_steady();
    use craft_geom::shapes::rectangle;
    let mut d = Document::new(200.0, 100.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let halftone = effect("pixelate.colorHalftone", serde_json::json!({"maxRadius": 4}));
    let gray = filled(&mut d, rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), Paint::solid(Color::rgb(0.5, 0.5, 0.5)), vec![halftone]);
    let id = gray.id;
    let mut d = with_art(d, vec![gray]);
    let mut r = Renderer::new();
    let before = r.render_thumbnail(&d, id, 128).unwrap().pixels;
    d.color_mode = vectorcraft_doc::ColorMode::Rgb;
    let after = r.render_thumbnail(&d, id, 128).unwrap().pixels;
    assert!(after != before, "the color mode changes the thumbnail");
    assert!(after == Renderer::new().render_thumbnail(&d, id, 128).unwrap().pixels, "a new renderer draws the same");
}

/// Symbol instances draw what groups of their art, stained and placed, draw: in every frame, when
/// two instances placed alike are stained differently, when the art is a single path, and with a
/// cache too small for all of the art. Art no longer drawn leaves the cache after a few frames.
#[test]
fn symbol_instances_draw_as_groups_of_their_placed_art() {
    let _fonts = fonts_steady();
    let mut d = symbol_doc();
    let l = d.layers[0].id;
    // An instance placed like the first one lies over it, stained green.
    let mut over = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((30.0, 30.0)) });
    over.appearance.set_fill(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    d.insert(Some(l), 1, over).unwrap();
    // Symbol `U` is a single path, a circle with a black stroke.
    let circle = craft_geom::shapes::ellipse(Rect::new(-6.0, -6.0, 6.0, 6.0));
    let ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.8, 0.0)), Paint::solid(Color::BLACK), 1.0);
    let circle = Node::path(d.alloc_id(), circle, ap);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "U".into(), art: Arc::new(circle) });
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "U".into(), xf: Affine::translate((175.0, 25.0)) })).unwrap();
    // `groups` holds the same art in place of the instances: groups, and the circle as a path.
    let mut groups = d.clone();
    let placed = d.layers[0].children().unwrap().iter().map(|c| match &c.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            let sym = d.symbols.iter().find(|s| s.name == *symbol).unwrap();
            let mut art = instance_art(&sym.art, c);
            art.transform(*xf, false);
            Arc::new(art)
        }
        _ => c.clone(),
    });
    *groups.children_mut(Some(l)).unwrap() = placed.collect();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let want = Renderer::new().render(&groups, 200, 100, Affine::IDENTITY, &opts).pixels;
    let mut r = Renderer::new();
    r.placed_arts = FrameCache::new(lru::PLACED_ART_BUDGET, 0);
    for frame in 0..3 {
        assert!(r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == want, "frame {frame}");
    }
    // A cache that holds half the bytes of that art keeps what fits and places the rest every frame.
    let all = r.placed_arts.bytes();
    let mut small = Renderer::new();
    small.placed_arts = FrameCache::new(all / 2, 0);
    for frame in 0..3 {
        assert!(small.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == want, "frame {frame} over the budget");
        assert!(!small.placed_arts.is_empty() && small.placed_arts.bytes() <= all / 2, "{} of {all} bytes", small.placed_arts.bytes());
    }
    let empty = Document::new(10.0, 10.0);
    for _ in 0..5 {
        r.render(&empty, 10, 10, Affine::IDENTITY, &opts);
    }
    assert_eq!((r.placed_arts.len(), r.placed_arts.bytes()), (0, 0));
}

/// Inline graphics in type draw the art placed for them in an earlier frame, as instances do.
#[test]
fn inline_graphics_keep_their_placed_art_between_frames() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(200.0, 100.0);
    let art = symbol_art(&mut d);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let style = CharStyle { size: 24.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", style.clone());
    t.runs.push(TextRun::inline(InlineArt::new("S"), style.clone()));
    t.runs.push(TextRun::new("B", style));
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    let first = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    let placed = placed_copies(&r, &[&d]);
    assert_eq!(placed.len(), 2, "the square and the line of the inline graphic");
    assert!(r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels == first);
    assert_eq!(placed_copies(&r, &[&d]), placed, "the second frame draws the art the first placed");
}

/// Each run draws exactly the outlines it drew when kept as a path of its own: its glyphs and
/// decorations in layout order (the whole text's path is kept once, the runs as spans of it).
#[test]
fn text_runs_draw_their_own_glyphs_from_the_shared_outlines() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, TextObject, TextRun};
    let plain = CharStyle { size: 24.0, ..Default::default() };
    let under = CharStyle { underline: true, ..plain.clone() };
    let mut t = TextObject::point(craft_geom::Point::new(10.0, 40.0), "Ab", plain.clone());
    t.runs.push(TextRun::new("cd", under));
    t.runs.push(TextRun::new("ef", plain));
    let g = text_geom(&t);
    let db = vectorcraft_text::FontDb::global();
    let layout = vectorcraft_text::layout(db, &t);
    let mut want = vec![BezPath::new(); t.runs.len()];
    for gl in &layout.glyphs {
        want[gl.run].extend(gl.outline.iter());
    }
    for (run, bar) in vectorcraft_text::decorations(&layout, db, &t) {
        want[run].extend(bar.iter());
    }
    for (i, w) in want.iter().enumerate() {
        assert_eq!(g.run(i).elements(), w.elements(), "run {i}");
    }
    assert!(g.run(7).elements().is_empty());
}

/// Drawing type finds each run's outlines and color glyphs without going through those of every
/// other run: type of four times the runs reads about four times the items, where going through
/// them all for each run would read 16 times as many. Color glyphs draw the same in many runs as
/// in one.
#[test]
fn type_in_many_runs_is_drawn_without_searching_every_item_for_each() {
    use vectorcraft_doc::text::{CharStyle, TextObject, TextRun};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font, colr_family, colr_font};
    let _adding = crate::tests_fontchange::adding_fonts();
    let db = vectorcraft_text::FontDb::global();
    db.add_font(colr_font(false).unwrap());
    db.add_font(colour_bitmap_font(false).unwrap());
    let plain = CharStyle { size: 6.0, ..Default::default() };
    let stroked = CharStyle { stroke: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), stroke_width: 0.5, ..plain.clone() };
    let colr = CharStyle { font_family: colr_family(false).into(), ..plain.clone() };
    let bitmap = CharStyle { font_family: colour_bitmap_family(false).into(), ..plain.clone() };
    let draw = |text: &str, style: &CharStyle, chars: usize, runs: usize, opts: &RenderOptions| {
        let mut t = TextObject::point(craft_geom::Point::new(5.0, 20.0), "", style.clone());
        // Stroked type also has its paints grouped, which looks up each run's outlines.
        t.anti_alias = if style.has_stroke() { TypeAntiAlias::Crisp } else { TypeAntiAlias::Sharp };
        t.runs = (0..runs).map(|_| TextRun::new(text.repeat(chars / runs), style.clone())).collect();
        let mut d = Document::new(400.0, 40.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(d.default_layer(), 0, n).unwrap();
        let before = text_geom::run_item_reads();
        let pixels = Renderer::new().render(&d, 400, 40, Affine::IDENTITY, opts).pixels;
        (text_geom::run_item_reads() - before, pixels)
    };
    let screen = RenderOptions::default();
    let cyan = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let plate = RenderOptions { proof: Some(cyan), color_single_plate: true, ..Default::default() };
    let emoji = COLOUR_CHAR.to_string();
    for (name, text, style, opts) in [
        ("filled", "n", &plain, &screen),
        ("stroked", "n", &stroked, &screen),
        ("COLR glyphs", &emoji, &colr, &screen),
        ("COLR glyphs on a plate", &emoji, &colr, &plate),
        ("bitmap glyphs", &emoji, &bitmap, &screen),
    ] {
        let (few, drawn) = draw(text, style, 64, 64, opts);
        let (many, _) = draw(text, style, 256, 256, opts);
        assert!(few >= 64, "{name}: each run's items are looked up: {few}");
        assert!(many < 8 * few, "{name}: {few} reads in 64 runs, {many} in 256");
        if text == emoji {
            let blank = draw(" ", style, 64, 1, opts).1;
            assert!(drawn != blank, "{name}: the glyphs draw");
            assert!(drawn == draw(text, style, 64, 1, opts).1, "{name}: the same in 64 runs as in one");
        }
    }
}

/// A compound path is drawn from the path the renderer keeps for it, as a plain path is: the next
/// frame draws the same path, and draws what a new renderer draws.
/// Once the compound path changes (each frame of a drag makes a new one), the entries of the old
/// one, which keep it alive, go after a few frames, however few entries the renderer holds.
#[test]
fn compound_paths_draw_from_kept_paths_and_let_old_ones_go() {
    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    let members: Vec<Arc<Node>> = (0..30)
        .map(|i| {
            let x = f64::from(i % 6) * 15.0;
            let y = f64::from(i / 6) * 15.0;
            let p = craft_geom::shapes::ellipse(Rect::new(x, y, x + 10.0, y + 10.0));
            Arc::new(Node::path(d.alloc_id(), p, vectorcraft_doc::Appearance::default()))
        })
        .collect();
    let id = d.alloc_id();
    let mut compound = Node::new(id, NodeKind::Compound { children: members, rule: craft_geom::FillRule::EvenOdd });
    compound.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    d.insert(Some(layer), 0, compound).unwrap();
    let opts = RenderOptions::default();
    let kept = |r: &Renderer, d: &Document| {
        let n = d.layers[0].children().unwrap()[0].clone();
        r.geom.get(&(Arc::as_ptr(&n) as usize)).and_then(|e| e.path.clone())
    };
    let mut r = Renderer::new();
    let first = r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels;
    let path = kept(&r, &d).expect("the compound path's path is kept");
    assert!(r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixels == first);
    assert!(kept(&r, &d).is_some_and(|p| Arc::ptr_eq(&p, &path)), "the second frame draws the kept path");
    assert!(first == Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixels);
    // Moved: a new compound path (and layer) in each frame.
    let old = d.layers[0].children().unwrap()[0].clone();
    let mut moved = d.clone();
    for _ in 0..5 {
        moved.node_mut(id).unwrap().transform(Affine::translate((1.0, 0.0)), false);
        r.render(&moved, 100, 100, Affine::IDENTITY, &opts);
    }
    drop(d);
    assert!(r.geom.len() < 1024);
    assert_eq!(Arc::strong_count(&old), 1, "the renderer no longer keeps the compound path drawn before the move");
}

/// A `w`×`h` CMYK document showing `blob` as image `key` of `w`×`h` pixels, one point a pixel.
fn cmyk_doc_with(key: &str, blob: ImageBlob, w: u32, h: u32) -> Document {
    let mut d = Document::new_with_mode(w as f64, h as f64, vectorcraft_doc::ColorMode::Cmyk);
    d.images.insert(key.into(), blob);
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    let im = ImageObject { key: key.into(), width: w, height: h, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

/// #4155: an image drawn reduced on the ink planes is separated from the mip it draws, never at
/// its full size. Separating a 141-megapixel image for each plane before shrinking it took
/// seconds a frame, and its full-size planes overflowed the store, so every frame did it again.
#[test]
fn a_reduced_image_is_separated_from_its_mip_not_its_full_pixels() {
    let _fonts = fonts_steady();
    let d = cmyk_doc_with("img", ImageBlob::new("image/png", png(64, 64, 111)), 64, 64);
    let on = RenderOptions { image_mips: true, ..Default::default() };
    let _ = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 64.0, 64.0), 0.25, &on);
    let full = blob_key(&d.images["img"]).0;
    let quarter = images::ImageKey { mip: 2, ..full.clone() };
    let s = images::store();
    for plane in [Ink::Cmy, Ink::K] {
        assert!(s.peek(&ink::ink_key(&full, plane)).is_none(), "the {plane:?} plane was made at full size");
        let made = s.peek(&ink::ink_key(&quarter, plane)).unwrap_or_else(|| panic!("no {plane:?} plane of the quarter mip"));
        assert_eq!((made.width(), made.height()), (16, 16));
    }
}

/// A CMYK image drawn reduced paints its own inks, averaged, as at full size: not its displayed
/// colours separated again, which would change how much of its dark is black ink.
#[test]
fn a_reduced_cmyk_image_paints_its_own_inks() {
    let _fonts = fonts_steady();
    // Inks a separation of their displayed colour would not give back: rich in black.
    let ink = [0u8, 102, 255, 140];
    let blob = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks::new(8, 8, ink.repeat(64)).unwrap()).unwrap();
    let d = cmyk_doc_with("inks", blob, 8, 8);
    let on = RenderOptions { image_mips: true, ..Default::default() };
    let inks = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 8.0, 8.0), 0.25, &on);
    assert_eq!(inks.len(), 2 * 2 * 4, "2 × 2 pixels of four inks");
    for px in inks.as_chunks::<4>().0 {
        // test-lint: allow all-unguarded a pixel is always four inks
        assert!(px.iter().zip(ink).all(|(a, b)| a.abs_diff(b) <= 1), "{px:?} vs {ink:?}");
    }
}

/// On the ink planes, a reduced image shows the average of its pixels as they show at full size:
/// 1-pixel black and white lines show as the mid grey they make. Separating the full pixels and
/// averaging the planes made that grey a dark brown, 44 levels off.
#[test]
fn a_reduced_image_on_the_ink_planes_shows_its_average() {
    let _fonts = fonts_steady();
    let lines = image::RgbaImage::from_fn(64, 64, |x, _| image::Rgba(if x % 2 == 0 { [0, 0, 0, 255] } else { [255; 4] }));
    let mut bytes = vec![];
    {
        let __dyn: image::DynamicImage = lines.into();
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
            .map(|__b| bytes.extend_from_slice(&__b))
    }
    .unwrap();
    let mut d = cmyk_doc_with("lines", ImageBlob::new("image/png", bytes), 64, 64);
    // A CMYK document draws on its ink planes; a translucent shape lies beside the image.
    let shape = craft_geom::shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0));
    let mut veil = Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0));
    veil.opacity = 0.5;
    let layer = d.layers[0].id;
    d.insert(Some(layer), 1, veil).unwrap();
    let full = Renderer::new().render(&d, 64, 64, Affine::IDENTITY, &RenderOptions::default()).pixels;
    let on = RenderOptions { image_mips: true, ..Default::default() };
    let reduced = Renderer::new().render(&d, 16, 16, Affine::scale(0.25), &on).pixels;
    for (i, px) in reduced.as_chunks::<4>().0.iter().enumerate() {
        let (bx, by) = (i % 16 * 4, i / 16 * 4);
        let block = |c: usize| (0..16).map(|j| u32::from(full[((by + j / 4) * 64 + bx + j % 4) * 4 + c])).sum::<u32>().div_ceil(16) as u8;
        let want = [block(0), block(1), block(2)];
        let diffs: Vec<u8> = px.iter().zip(want).map(|(a, b)| a.abs_diff(b)).collect();
        assert_eq!(diffs.len(), 3, "pixel {i}: {px:?}, the full frame averages {want:?}");
        assert!(diffs.iter().all(|&g| g <= 2), "pixel {i}: {px:?}, the full frame averages {want:?}");
    }
}

/// A `w`×`h` PNG with a different colour in every pixel, so a pixel drawn from the wrong place
/// shows; its pixels depend on `seed` (each test its own image: the store is shared).
fn varied_png(w: u32, h: u32, seed: u8) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 5 + y) as u8, (x / 3 + y * 7) as u8, (x ^ y) as u8 ^ seed, 255]));
    let mut out = vec![];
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// #4155: an image drawn larger than a tile with its colours made again (here separated into ink
/// planes) has them made only for the tiles in view. Zoomed in on a 141-megapixel photo, the whole
/// photo was separated for every view, taking seconds each time.
#[test]
fn a_zoomed_in_image_is_separated_only_where_it_shows() {
    let _fonts = fonts_steady();
    let (w, h) = (2 * images::TILE + 100, 40);
    let d = cmyk_doc_with("wide", ImageBlob::new("image/png", varied_png(w, h, 1)), w, h);
    let on = RenderOptions { image_mips: true, ..Default::default() };
    let _ = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 300.0, 40.0), 1.0, &on);
    let full = blob_key(&d.images["wide"]).0;
    let s = images::store();
    for plane in [Ink::Cmy, Ink::K] {
        assert!(s.peek(&ink::ink_key(&full, plane)).is_none(), "the whole {plane:?} plane was made");
        let tile = |col: u16| ink::ink_key(&images::ImageKey { tile: Some((col, 0)), ..full.clone() }, plane);
        assert!(s.peek(&tile(0)).is_some(), "the {plane:?} plane of the tile in view was made");
        assert!(s.peek(&tile(1)).is_none() && s.peek(&tile(2)).is_none(), "tiles out of view were made");
    }
}

/// A CMYK image without the memory for its inks isn't drawn in the colors of its RGB pixels: it is
/// left out, counts as one there was no room for, and is drawn once there is memory for them.
#[test]
fn a_cmyk_image_without_the_memory_for_its_inks_is_left_out_until_there_is() {
    let _fonts = fonts_steady();
    let inks = vectorcraft_doc::cmyk::Inks::new(8, 8, [204, 13, 7, 51].repeat(64)).unwrap();
    let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
    let d = cmyk_doc_with("inks", blob.clone(), 8, 8);
    let middle = || Renderer::new().render_region(&d, Rect::new(0.0, 0.0, 8.0, 8.0), 1.0, false).pixel(4, 4);
    let before = decode_failures();
    assert_eq!(vectorcraft_doc::cmyk::with_image_room(1, middle)[3], 0, "nothing is drawn");
    let failed = DecodeFailures::since(before);
    assert!(failed.no_room_for(&blob), "{failed:?}");
    let before = decode_failures();
    let shown = middle();
    assert_eq!((shown[3], decode_failures()), (255, before));
    assert!(shown[0] < shown[2], "cyan ink: {shown:?}");
}

/// The ink planes, darkened pixels and separation previews of a CMYK image are left out without the
/// memory for its inks, not separated again from its display pixels, and made once there is memory.
#[test]
fn planes_of_a_cmyk_image_are_left_out_without_the_memory_for_its_inks() {
    let inks = vectorcraft_doc::cmyk::Inks::new(8, 8, [0, 11, 5, 102].repeat(64)).unwrap();
    let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
    let (key, pm) = crate::blobs::blob_pixmap(&blob, false).unwrap();
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let lut = proof::plate_lut(&RenderOptions { proof: Some(proof), ..Default::default() }, &Document::new(8.0, 8.0)).unwrap();
    let plane = |ink| ink::ink_image(&key, &pm, ink, Some(&blob), false).map(|(_, pm)| pm);
    let plate = || proof::plate_image(&lut, &key, &pm, Some(&blob), false).map(|(_, pm)| pm);
    let darker = Ink::Display.darkened(0.25);
    let before = decode_failures();
    vectorcraft_doc::cmyk::with_image_room(1, || {
        assert!(plane(Ink::Cmy).is_none() && plane(Ink::K).is_none() && plane(darker).is_none() && plate().is_none());
    });
    assert_eq!(decode_failures(), before + 4);
    assert!(DecodeFailures::since(before).no_room_for(&blob));
    // Pixels of another size, decoded reduced, don't use the inks, so nothing is refused.
    let before = decode_failures();
    let mip = images::ImageKey { mip: 1, ..key.clone() };
    vectorcraft_doc::cmyk::with_image_room(1, || {
        assert!(ink::sized_key_inks(&key, Some(&blob), (4, 4), &key).unwrap().is_none());
        assert_eq!(decode_failures(), before);
        assert!(ink::sized_key_inks(&mip, Some(&blob), (4, 4), &mip).is_err());
    });
    let k = plane(Ink::K).unwrap();
    // 40% black ink leaves 60% of the paper: 153 of 255.
    assert_eq!(k.data().len(), 64);
    assert!(k.data().iter().all(|p| p.r.abs_diff(153) <= 1 && p.a == 255), "{:?}", k.data()[0]);
    assert!(plane(darker).is_some() && plate().is_some());
}

/// The separation preview of an image with its own plates is left out without the memory for them,
/// not shown from its composite inks.
#[test]
fn a_separation_preview_is_left_out_without_the_memory_for_an_images_plates() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let own = |name: &str, level: u8| InkPlate { name: name.into(), cmyk: [0.0; 4], data: vec![level; 64] };
    let plates = Separated::new(8, 8, vec![own("Cyan", 17), own("Black", 89)]).unwrap();
    let blob = ImageBlob::separated_tiff(&plates, None, &[]).unwrap();
    let (key, pm) = crate::blobs::blob_pixmap(&blob, false).unwrap();
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let lut = proof::plate_lut(&RenderOptions { proof: Some(proof), ..Default::default() }, &Document::new(8.0, 8.0)).unwrap();
    let plate = || proof::plate_image(&lut, &key, &pm, Some(&blob), false);
    let before = decode_failures();
    assert!(vectorcraft_doc::cmyk::with_image_room(1, plate).is_none());
    assert!(DecodeFailures::since(before).no_room_for(&blob));
    assert_eq!(decode_failures(), before + 1, "counted once");
    assert!(plate().is_some());
}

/// An image drawn from tiles draws the pixels it draws whole, across the tiles' edges too.
#[test]
fn a_tiled_image_draws_what_the_whole_image_draws() {
    let _fonts = fonts_steady();
    let (w, h) = (2 * images::TILE + 100, 40);
    let d = cmyk_doc_with("seams", ImageBlob::new("image/png", varied_png(w, h, 2)), w, h);
    let on = RenderOptions { image_mips: true, ..Default::default() };
    // Across the edge between the first two tiles.
    let (x0, x1) = (f64::from(images::TILE) - 150.0, f64::from(images::TILE) + 150.0);
    let drawn = Renderer::new().render_region_inks(&d, Rect::new(x0, 0.0, x1, 40.0), 1.0, &on);
    let (key, full) = crate::blobs::blob_pixmap(&d.images["seams"], false).unwrap();
    let plane = |ink| ink::ink_image(&key, &full, ink, d.images.get("seams"), false).unwrap().1;
    let bytes = |pm: &Pixmap| pm.data().iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect::<Vec<u8>>();
    let whole = ink::amounts(&bytes(&plane(Ink::Cmy)), &bytes(&plane(Ink::K)));
    assert_eq!(drawn.len(), 300 * 40 * 4, "300 × 40 pixels of four inks");
    for (i, got) in drawn.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (x0 as usize + i % 300, i / 300);
        let want = &whole[(y * w as usize + x) * 4..][..4];
        let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(off.is_some_and(|off| off <= 1), "pixel ({x}, {y}): {got:?}, whole {want:?}");
    }
}

#[test]
fn cached_text_effects_follow_discard_white_overprint_and_spot_inks() {
    let _fonts = fonts_steady();
    use vectorcraft_doc::text::{CharStyle, TextObject};

    let mut d = Document::new(200.0, 100.0);
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let swatch = "White ink";
    d.swatches.push(vectorcraft_color::Swatch { name: swatch.into(), paint: Paint::solid(white), global: false, spot: false });
    let red = filled(&mut d, craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), vec![]);
    let style = CharStyle {
        size: 50.0,
        fill: Paint::Solid { color: white, swatch: Some(swatch.into()), tint: 1.0 },
        overprint_fill: true,
        ..Default::default()
    };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 70.0), "Hamburg", style))));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(text)]);
    group.appearance.effects.push(effect("blur.gaussian", serde_json::json!({"radius": 1.0})));
    let mut d = with_art(d, vec![group]);
    let opts = RenderOptions { overprint_preview: true, ..Default::default() };
    d.setup.discard_white_overprint = false;
    draws_as_new(&mut d, &opts, &opts, |d| d.setup.discard_white_overprint = true);
    let mut renderer = draws_as_new(&mut d, &opts, &opts, |d| d.swatch_mut(swatch).unwrap().spot = true);
    let render = |r: &mut Renderer| r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels;
    assert!(render(&mut renderer) == render(&mut Renderer::new()), "reusing the same spot inputs keeps the correct effect");
}
