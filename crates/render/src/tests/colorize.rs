//! Grayscale and 1-bit images colorized by a fill color draw in that color, white pixels
//! transparent unless colorize_opaque is set; and how Separations Preview shows images.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ImageBlob, ImageObject, Node, NodeKind};

/// An uncompressed 1-bit TIFF, BlackIsZero, of 2 × 1 pixels: black, white.
fn bilevel_tiff() -> Vec<u8> {
    let entries: [(u16, u16, u32); 9] =
        [(256, 3, 2), (257, 3, 1), (258, 3, 1), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 3, 1), (279, 4, 1)];
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.push(0b0100_0000);
    out
}

/// A 2 × 1 gray PNG: black, white.
fn gray_png() -> Vec<u8> {
    let img = image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap();
    let mut png = vec![];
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
    png
}

/// A 40 × 20 pt page: a green band behind the image of `blob` (black, white), 20 pt a pixel,
/// colorized with `colorize`.
fn doc(blob: ImageBlob, colorize: Option<Paint>) -> Document {
    doc_of(blob, colorize, (2, 1), 20.0)
}

/// [`doc`] for an image of `size` pixels, `scale` pt a pixel.
fn doc_of(blob: ImageBlob, colorize: Option<Paint>, (width, height): (u32, u32), scale: f64) -> Document {
    let mut d = Document::new(40.0, 20.0);
    let layer = Some(d.layers[0].id);
    let band = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0),
    );
    d.insert(layer, 0, band).unwrap();
    d.images.insert("pic".into(), blob);
    let im = ImageObject { key: "pic".into(), width, height, xf: Affine::scale(scale), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = colorize.map(Box::new);
    d.insert(layer, 1, n).unwrap();
    d
}

#[test]
fn gray_and_1_bit_images_draw_in_their_spot_color_with_white_transparent() {
    let ink = Color::Cmyk { c: 0.0, m: 1.0, y: 1.0, k: 0.0 };
    let spot = Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 };
    let sharp = RenderOptions { smooth_images: false, ..Default::default() };
    let shown = Renderer::new().render(&doc(ImageBlob::new("image/png", gray_png()), None), 40, 20, Affine::IDENTITY, &sharp);
    assert_eq!(shown.pixel(10, 10), [0, 0, 0, 255], "uncolorized: black");
    let [r, g, b] = ink.to_rgb().map(|v| (v * 255.0).round() as u8);
    for (what, blob) in [("1-bit", ImageBlob::new("image/tiff", bilevel_tiff())), ("gray", ImageBlob::new("image/png", gray_png()))] {
        for image_mips in [false, true] {
            let d = doc(blob.clone(), Some(spot.clone()));
            let out = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { image_mips, smooth_images: false, ..Default::default() });
            let px = out.pixel(10, 10);
            assert!(px[0].abs_diff(r) <= 2 && px[1].abs_diff(g) <= 2 && px[2].abs_diff(b) <= 2, "{what}: the black pixel takes the ink, got {px:?}");
            assert_eq!(out.pixel(30, 10), [0, 255, 0, 255], "{what}: the white pixel shows the band below");
        }
    }
}

/// An opaque colorized image draws its white pixels as paper over what is below, and its black
/// pixels in its color.
#[test]
fn an_opaque_colorized_image_draws_its_white_pixels_as_paper() {
    let ink = Color::rgb(1.0, 0.0, 0.0);
    for image_mips in [false, true] {
        let mut d = doc(ImageBlob::new("image/png", gray_png()), Some(Paint::solid(ink)));
        let Some(id) = d.layers[0].children().and_then(|c| c.last()).map(|n| n.id) else { panic!("the image") };
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let out = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { image_mips, smooth_images: false, ..Default::default() });
        assert_eq!(out.pixel(10, 10), [255, 0, 0, 255], "the black pixel takes the color");
        assert_eq!(out.pixel(30, 10), [255, 255, 255, 255], "the white pixel hides the band below");
    }
}

/// An opaque overprinting colorized image that Flatten Transparency made opaque draws its white
/// pixel clear with Overprint Preview off; one opaque of its own (as a PDF image in one ink) keeps
/// drawing it as paper.
#[test]
fn an_opaque_colorized_image_clear_on_screen_shows_the_band_below_its_white_pixels() {
    let ink = Color::rgb(1.0, 0.0, 0.0);
    for clear in [false, true] {
        let mut d = doc(ImageBlob::new("image/png", gray_png()), Some(Paint::solid(ink)));
        let Some(id) = d.layers[0].children().and_then(|c| c.last()).map(|n| n.id) else { panic!("the image") };
        {
            let mut e = d.node_mut(id).unwrap().extras_mut();
            (e.colorize_opaque, e.colorize_overprint, e.colorize_clear_on_screen) = (true, true, clear);
        }
        let out = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { smooth_images: false, ..Default::default() });
        assert_eq!(out.pixel(10, 10), [255, 0, 0, 255], "clear {clear}: the black pixel takes the color");
        let white = if clear { [0, 255, 0, 255] } else { [255, 255, 255, 255] };
        assert_eq!(out.pixel(30, 10), white, "clear {clear}: the white pixel");
        // A raster export draws it opaque either way.
        let png = RenderOptions { smooth_images: false, ..encode::RasterExportOptions::default().render_options(encode::RasterFormat::Png) };
        let exported = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &png);
        assert_eq!(exported.pixel(30, 10), [255, 255, 255, 255], "clear {clear}: the exported white pixel hides the band below");
    }
}

/// Separations Preview shows an opaque spot-colorized image knocking out a cyan square under its
/// white pixel as well as under its black one.
#[test]
fn separations_preview_shows_an_opaque_colorized_image_knocking_out() {
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
    let square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    d.insert(Some(d.layers[0].id), 0, square).unwrap();
    d.images.insert("pic".into(), ImageBlob::new("image/png", gray_png()));
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 }));
    n.extras_mut().colorize_opaque = true;
    d.insert(Some(d.layers[0].id), 1, n).unwrap();
    let cyan = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &separations(&["Cyan"]));
    for x in [10, 30] {
        let px = cyan.pixel(x, 10);
        assert!(px[0] >= 250 && px[1] >= 250 && px[2] >= 250, "the Cyan plate shows paper under pixel {x}, got {px:?}");
    }
}

/// A shrunk copy kept from one frame draws colorized in the next, and the uncolorized image keeps
/// its own copy.
#[test]
fn shrunk_copies_are_kept_per_color() {
    let black = image::GrayImage::from_raw(64, 64, vec![0; 64 * 64]).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = black.into();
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
    let d = doc_of(blob.clone(), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), (64, 64), 1.0);
    let plain = doc_of(blob, None, (64, 64), 1.0);
    let opts = RenderOptions { image_mips: true, ..Default::default() };
    let view = Affine::scale(0.25);
    let mut r = Renderer::new();
    for _ in 0..2 {
        let px = r.render(&d, 16, 16, view, &opts).pixel(8, 8);
        assert!(px[2] >= 250 && px[0] <= 5 && px[1] <= 5, "blue, got {px:?}");
        let px = r.render(&plain, 16, 16, view, &opts).pixel(8, 8);
        // test-lint: allow all-unguarded a pixel always has three color channels
        assert!(px[..3].iter().all(|v| *v <= 5), "black, got {px:?}");
    }
}

/// With `kept_images_only` (the canvas's low-resolution fill), a colorized image draws from the
/// colorized pixels the store holds, not from the image's own.
#[test]
fn kept_images_only_draw_the_colorized_pixels() {
    let black = image::GrayImage::from_raw(48, 48, vec![0; 48 * 48]).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = black.into();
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
    let d = doc_of(ImageBlob::new("image/png", png), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), (48, 48), 1.0);
    let view = Affine::scale(0.25);
    let mut r = Renderer::new();
    let _ = r.render(&d, 12, 12, view, &RenderOptions { image_mips: true, ..Default::default() });
    let px = r.render(&d, 12, 12, view, &RenderOptions { kept_images_only: true, image_mips: true, ..Default::default() }).pixel(6, 6);
    assert!(px[2] >= 250 && px[0] <= 5 && px[1] <= 5, "blue, got {px:?}");
}

/// Drawn as ink amounts (CMYK exports, CMYK documents), a colorized image
/// keeps its color's own inks, as a fill of that color does.
#[test]
fn ink_planes_keep_the_colors_own_inks() {
    for (color, want) in [(Color::cmyk(0.0, 0.0, 0.0, 1.0), [0u8, 0, 0, 255]), (Color::cmyk(1.0, 0.0, 0.0, 0.0), [255, 0, 0, 0])] {
        let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        d.images.insert("pic".into(), ImageBlob::new("image/png", gray_png()));
        let im =
            ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(color)));
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let opts = RenderOptions { smooth_images: false, ..Default::default() };
        let inks = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 40.0, 20.0), 1.0, &opts);
        let at = |x: usize| inks[(10 * 40 + x) * 4..][..4].to_vec();
        // test-lint: allow all-unguarded a pixel is always four inks
        assert!(at(10).iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{color:?}: the black pixel, got {:?}", at(10));
        assert_eq!(at(30), [0, 0, 0, 0], "{color:?}: the white pixel has no ink");
    }
}

#[test]
fn colorize_dims_with_the_grays() {
    let gray = image::GrayImage::from_raw(2, 1, vec![128, 255]).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = gray.into();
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
    let d = doc(ImageBlob::new("image/png", png), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    let px = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { smooth_images: false, ..Default::default() }).pixel(10, 10);
    // Half blue over the green band.
    assert!(px[1].abs_diff(128) <= 3 && px[2].abs_diff(127) <= 3 && px[0] <= 2, "got {px:?}");
}

/// A linked image showing the missing-link placeholder draws it in its own colors though it keeps
/// a colorize paint for its file; a grayscale preview still draws colorized.
#[test]
fn a_colorized_missing_link_placeholder_draws_in_its_own_colors() {
    let proxy = |bytes: Vec<u8>| {
        let bytes = std::sync::Arc::new(bytes);
        ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() }
    };
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let sharp = RenderOptions { smooth_images: false, ..Default::default() };
    let placeholder = proxy(vectorcraft_doc::links::missing_placeholder().unwrap());
    // 64 pixels at 0.5 pt: (16, 5) is the light tile, (5, 5) the cross.
    let d = doc_of(placeholder, Some(blue.clone()), (64, 64), 0.5);
    let out = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &sharp);
    assert!(near(out.pixel(16, 5), [236, 236, 236, 255], 2), "the light tile, got {:?}", out.pixel(16, 5));
    assert!(near(out.pixel(5, 5), [200, 60, 60, 255], 2), "the red cross, got {:?}", out.pixel(5, 5));
    let d = doc(proxy(gray_png()), Some(blue));
    let px = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &sharp).pixel(10, 10);
    assert!(px[2] >= 250 && px[0] <= 5 && px[1] <= 5, "a grayscale preview takes the color, got {px:?}");
}

/// Separations Preview shows a spot-colorized image on its ink's plate only.
#[test]
fn separations_preview_shows_the_image_on_its_spot_plate() {
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
    d.images.insert("pic".into(), ImageBlob::new("image/png", gray_png()));
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 }));
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let shown = |plates: &[&str]| Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &separations(plates)).pixel(10, 10);
    let on = shown(&["Ink"]);
    // One plate shows as black ink.
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(on[..3].iter().all(|v| *v < 128), "the Ink plate shows the image, got {on:?}");
    let off = shown(&["Cyan", "Magenta", "Yellow", "Black"]);
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(off[..3].iter().all(|v| *v >= 250), "the process plates show paper, got {off:?}");
}

/// A spot-colorized image over a cyan square knocks the cyan out where it is dark, unless its
/// color overprints: then Separations Preview's Cyan plate keeps the square under it, its Ink
/// plate still shows the image, and Overprint Preview darkens the two together.
#[test]
fn an_overprinting_colorized_image_keeps_the_ink_below_in_the_previews() {
    let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let shown = |overprint: bool, plates: Option<&[&str]>| {
        let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
        let square = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
            Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, square).unwrap();
        d.images.insert("pic".into(), ImageBlob::new("image/png", gray_png()));
        let im =
            ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 }));
        n.extras_mut().colorize_overprint = overprint;
        d.insert(Some(d.layers[0].id), 1, n).unwrap();
        let opts = match plates {
            Some(plates) => separations(plates),
            None => RenderOptions { overprint_preview: true, smooth_images: false, ..Default::default() },
        };
        Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10)
    };
    let knocked = shown(false, Some(&["Cyan"]));
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(knocked[..3].iter().all(|v| *v >= 250), "knocking out, the Cyan plate is paper under the image, got {knocked:?}");
    let kept = shown(true, Some(&["Cyan"]));
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(kept[..3].iter().all(|v| *v < 128), "overprinting, the Cyan plate keeps the square, got {kept:?}");
    let on = shown(true, Some(&["Ink"]));
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(on[..3].iter().all(|v| *v < 128), "the Ink plate shows the image, got {on:?}");
    // Overprint Preview alone: the red ink over cyan darkens to near black where it knocked out
    // to red.
    let (red, dark) = (shown(false, None), shown(true, None));
    assert!(red[0] > 128 && dark[0] < 128, "knocking out {red:?}, overprinting {dark:?}");
}

/// Separations Preview shows an image placed from a DCS file through its own plates: its spot
/// plate on that ink's plate only, its cyan plate on the cyan plate only. Without the preview it
/// shows its composite, the spot ink mixed in.
#[test]
fn separations_preview_shows_a_dcs_image_through_its_own_plates() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    // Two pixels: the spot ink solid on the left, cyan solid on the right.
    let plates = vec![
        InkPlate { name: "Cyan".into(), cmyk: [0.0; 4], data: vec![0, 255] },
        InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![255, 0] },
    ];
    let s = Separated::new(2, 1, plates).unwrap();
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    d.images.insert("pic".into(), ImageBlob::separated_tiff(&s, None, &[]).unwrap());
    let im = ImageObject { key: "pic".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let shown = |plates: &[&str]| {
        let out = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &separations(plates));
        (out.pixel(10, 10), out.pixel(30, 10))
    };
    let (left, right) = shown(&["Ink"]);
    assert!(left[..3].iter().all(|v| *v < 20), "the Ink plate shows the spot plate as solid ink, got {left:?}");
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(right[..3].iter().all(|v| *v >= 250), "and nothing of cyan, got {right:?}");
    let (left, right) = shown(&["Cyan"]);
    assert!(left[..3].iter().all(|v| *v >= 250), "the Cyan plate shows nothing of the spot ink, got {left:?}");
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(right[..3].iter().all(|v| *v < 20), "and the cyan plate as solid ink, got {right:?}");
    let (left, _) = shown(&["Cyan", "Magenta", "Yellow", "Black"]);
    assert!(left[..3].iter().all(|v| *v >= 250), "the process plates show paper where only the spot ink prints, got {left:?}");
    let (left, _) = shown(&["Cyan", "Magenta", "Yellow", "Black", "Ink"]);
    assert!(left[0] > 150 && left[1] < 100 && left[2] < 100, "with every plate the spot ink shows red, got {left:?}");
    let composite = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { smooth_images: false, ..Default::default() }).pixel(10, 10);
    assert!(composite[0] > 150 && composite[1] < 100, "the composite mixes the spot ink in, got {composite:?}");
    // Without a spot swatch of the ink, the job prints no plate for it: it shows on the process
    // plates as its process equivalent, as it prints.
    d.swatches.retain(|s| s.name != "Ink");
    let process = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &separations(&["Cyan", "Magenta", "Yellow", "Black"])).pixel(10, 10);
    assert!(process[0] > 150 && process[1] < 100 && process[2] < 100, "the ink's magenta and yellow show, got {process:?}");
    let magenta = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &separations(&["Magenta"])).pixel(10, 10);
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(magenta[..3].iter().all(|v| *v < 20), "the Magenta plate alone shows it as solid ink, got {magenta:?}");
}

/// A document of 40 × 20 pt holding separated image `s` (2 × 1 pixels) at 20 pt a pixel.
fn separated_doc(s: &vectorcraft_doc::separated::Separated) -> Document {
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    d.images.insert("pic".into(), ImageBlob::separated_tiff(s, None, &[]).unwrap());
    let im = ImageObject {
        key: "pic".into(),
        width: s.width,
        height: s.height,
        xf: Affine::scale(40.0 / f64::from(s.width)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

/// A DCS spot plate shows in the color of the document's swatch of its ink, as the art on that ink
/// does, and follows an edit of the swatch.
#[test]
fn separations_preview_colors_a_dcs_spot_plate_by_the_documents_swatch() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    // The file says the ink is red; the document's swatch of it is cyan.
    let s = Separated::new(2, 1, vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![255, 0] }]).unwrap();
    let mut d = separated_doc(&s);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
    let all = ["Cyan", "Magenta", "Yellow", "Black", "Ink"];
    let left = |d: &Document, plates: &[&str]| Renderer::new().render(d, 40, 20, Affine::IDENTITY, &separations(plates)).pixel(10, 10);
    let p = left(&d, &all);
    assert!(p[0] < 100 && p[2] > 150, "the swatch's cyan, not the file's red, got {p:?}");
    // The swatch edited to yellow: the image follows.
    if let Some(w) = d.swatches.iter_mut().find(|w| w.name == "Ink") {
        w.paint = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    }
    let p = left(&d, &all);
    assert!(p[0] > 150 && p[2] < 100, "the edited swatch's yellow, got {p:?}");
    // A process swatch of the ink's name: the plate shows on the process plates as that swatch.
    if let Some(w) = d.swatches.iter_mut().find(|w| w.name == "Ink") {
        (w.paint, w.spot) = (Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), false);
    }
    let p = left(&d, &all[..4]);
    assert!(p[0] < 100 && p[2] > 150, "the process swatch's cyan, got {p:?}");
}

/// A DCS image drawn reduced (from a smaller mip level) shows the coverage its plate has there,
/// the mean of the plate pixels each reduced pixel covers.
#[test]
fn separations_preview_keeps_a_reduced_dcs_plates_coverage() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    // 64 × 64 pixels, the spot ink solid on every other column: 50% coverage.
    let data: Vec<u8> = (0..64 * 64).map(|i| if i % 2 == 0 { 255 } else { 0 }).collect();
    let s = Separated::new(64, 64, vec![InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data }]).unwrap();
    let mut d = Document::new_with_mode(64.0, 64.0, vectorcraft_doc::ColorMode::Cmyk);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    d.images.insert("pic".into(), ImageBlob::separated_tiff(&s, None, &[]).unwrap());
    let im = ImageObject { key: "pic".into(), width: 64, height: 64, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let opts = RenderOptions { image_mips: true, ..separations(&["Ink"]) };
    let p = Renderer::new().render(&d, 16, 16, Affine::scale(0.25), &opts).pixel(8, 8);
    // test-lint: allow all-unguarded a pixel always has three color channels
    assert!(p[..3].iter().all(|v| (100..=160).contains(v)), "half the ink, got {p:?}");
}

/// A gradient stop linked to a spot ink that prints process plates with it shows them on those
/// plates, and its tint on the spot plate.
#[test]
fn separations_preview_shows_a_spot_gradient_stops_process_plates() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let mut d = Document::new_with_mode(20.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    d.swatches.push(vectorcraft_color::Swatch {
        name: "Gold".into(),
        paint: Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1)),
        global: true,
        spot: true,
    });
    let stop = |offset| {
        let mut s = GradientStop::new(offset, Color::cmyk(0.25, 0.1, 0.8, 0.05));
        (s.swatch, s.tint, s.plates) = (Some("Gold".into()), 0.5, Some([0.25, 0.0, 0.4, 0.0]));
        s
    };
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]))));
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let square = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(g, Paint::None, 0.0));
    d.insert(Some(layer), 0, square).unwrap();
    let gray = |plate: &str| Renderer::new().render(&d, 20, 20, Affine::IDENTITY, &separations(&[plate])).pixel(10, 10)[0];
    let near = |v: u8, ink: f32| (f32::from(v) - 255.0 * (1.0 - ink)).abs() <= 3.0;
    for (plate, ink) in [("Cyan", 0.25), ("Magenta", 0.0), ("Yellow", 0.4), ("Black", 0.0), ("Gold", 0.5)] {
        let v = gray(plate);
        assert!(near(v, ink), "{plate}: {ink} of the ink, got {v}");
    }
}

/// Separations Preview showing `plates`, as the canvas draws it.
fn separations(plates: &[&str]) -> RenderOptions {
    let proof = proof::ProofSetup { separations: Some(plates.iter().map(|p| p.to_string()).collect()), ..Default::default() };
    RenderOptions { proof: Some(proof), overprint_preview: true, smooth_images: false, ..Default::default() }
}

/// A 10 pt tall page of `mode`: the image of `blob` (`size` pixels, `scale` pt a pixel) at the
/// origin, then from `x0` a 10 pt square of each of `fills`.
fn image_and_fills(mode: vectorcraft_doc::ColorMode, blob: ImageBlob, (width, height): (u32, u32), scale: f64, x0: f64, fills: &[Color]) -> Document {
    let mut d = Document::new_with_mode(x0 + 10.0 * fills.len() as f64, 10.0, mode);
    let layer = Some(d.layers[0].id);
    d.images.insert("pic".into(), blob);
    let im = ImageObject { key: "pic".into(), width, height, xf: Affine::scale(scale), link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(layer, 0, n).unwrap();
    for (i, c) in fills.iter().enumerate() {
        let x = x0 + 10.0 * i as f64;
        let square =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(Paint::solid(*c), Paint::None, 0.0));
        d.insert(layer, i + 1, square).unwrap();
    }
    d
}

/// An RGB PNG of `width` × `height` `pixels`.
fn rgb_png(width: u32, height: u32, pixels: &[[u8; 3]]) -> Vec<u8> {
    let img = image::RgbImage::from_raw(width, height, pixels.concat()).unwrap();
    let mut png = vec![];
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
    png
}

/// Whether `a` and `b` differ by at most `tolerance` in every channel.
fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

/// Separations Preview shows an RGB image's pixels as the visible plates print them, as it shows
/// fills of the same colors (#4153): with only Cyan visible a cyan pixel shows as dark ink and a
/// red one as paper; with Cyan hidden, or only Magenta and Yellow, as the fills do. With the
/// preview off the image keeps its own pixels.
#[test]
fn separations_preview_shows_an_rgb_images_process_inks() {
    let (cyan, red) = (Color::rgb(0.0, 1.0, 1.0), Color::rgb(1.0, 0.0, 0.0));
    let blob = ImageBlob::new("image/png", rgb_png(2, 1, &[[0, 255, 255], [255, 0, 0]]));
    let d = image_and_fills(vectorcraft_doc::ColorMode::Rgb, blob, (2, 1), 10.0, 20.0, &[cyan, red]);
    let render = |opts: &RenderOptions| Renderer::new().render(&d, 40, 10, Affine::IDENTITY, opts);
    let off = render(&RenderOptions { smooth_images: false, ..Default::default() });
    assert_eq!((off.pixel(5, 5), off.pixel(15, 5)), ([0, 255, 255, 255], [255, 0, 0, 255]), "the preview off: the image's own pixels");
    for plates in [&["Cyan"][..], &["Magenta", "Yellow", "Black"], &["Magenta", "Yellow"], &["Cyan", "Magenta", "Yellow", "Black"]] {
        let shown = render(&separations(plates));
        for (image, fill) in [(5, 25), (15, 35)] {
            let (a, b) = (shown.pixel(image, 5), shown.pixel(fill, 5));
            assert!(near(a, b, 3), "{plates:?}: the image pixel at {image} shows as the fill does, {a:?} vs {b:?}");
        }
    }
    let cyan_only = render(&separations(&["Cyan"]));
    let (c, r) = (cyan_only.pixel(5, 5), cyan_only.pixel(15, 5));
    assert!(c[0] < 128 && c[0] == c[1] && c[1] == c[2], "the cyan pixel shows its cyan ink as a grey, got {c:?}");
    assert!(r[0].min(r[1]).min(r[2]) >= 230, "red carries next to no cyan ink, got {r:?}");
    let colored = render(&RenderOptions { color_single_plate: true, ..separations(&["Cyan"]) });
    let cyan = colored.pixel(5, 5);
    assert!(cyan[0] < cyan[1] && cyan[0] < cyan[2], "the cyan ink is visible in its color, got {cyan:?}");
    assert!(near(cyan, colored.pixel(25, 5), 3), "the image and fill show the same cyan ink");
    let after_switch = render(&RenderOptions { color_single_plate: true, ..separations(&["Cyan", "Previous document spot"]) });
    assert_eq!(after_switch.pixels, colored.pixels, "a spot plate from another document does not prevent a solo preview");
    let composite = separations(&["Cyan", "Magenta", "Yellow", "Black"]);
    let before = render(&composite);
    let after = render(&RenderOptions { color_single_plate: true, ..composite });
    assert_eq!(before.pixels, after.pixels, "the setting affects solo plates only");
}

#[test]
fn separations_preview_tints_only_the_composited_cyan_coverage() {
    let mut doc = Document::new_with_mode(30.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let base = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    doc.insert(layer, 0, base).unwrap();
    let mut top = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 0.0, 30.0, 20.0)),
        Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    top.blend = vectorcraft_color::BlendMode::Difference;
    doc.insert(layer, 1, top).unwrap();
    let grey = separations(&["Cyan"]);
    let colored = RenderOptions { color_single_plate: true, ..grey.clone() };
    let draw = |opts: &RenderOptions| Renderer::new().render(&doc, 30, 20, Affine::IDENTITY, opts);
    let mono = draw(&grey);
    let tint = draw(&colored);
    let paper = mono.pixel(15, 10);
    assert!(paper[0].min(paper[1]).min(paper[2]) >= 250, "Difference leaves paper in the cyan plate: {paper:?}");
    assert!(near(tint.pixel(15, 10), paper, 2), "ink color preserves the composited paper: {:?}", tint.pixel(15, 10));
    let cyan = tint.pixel(5, 10);
    assert!(cyan[0] < cyan[1] && cyan[0] < cyan[2], "uncovered cyan still shows its ink color: {cyan:?}");
}

#[test]
fn separations_preview_keeps_path_guides_in_the_guide_color() {
    let mut doc = Document::new_with_mode(30.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(4.5, 4.5, 24.5, 15.5)), Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    doc.insert(layer, 0, guide).unwrap();
    let art = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(17.0, 0.0, 30.0, 20.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    doc.insert(layer, 1, art).unwrap();
    let options = RenderOptions { artboards: true, color_single_plate: true, guide: ([255, 0, 0], false), ..separations(&["Cyan"]) };
    let draw = |opts: &RenderOptions| Renderer::new().render(&doc, 30, 20, Affine::IDENTITY, opts);
    let shown = draw(&options);
    let red = shown.pixel(12, 4);
    assert!(red[0] >= 250 && red[1] < 50 && red[2] < 50, "the path guide stays red in the sole cyan plate: {red:?}");
    let covered = shown.pixel(21, 4);
    assert_eq!(covered, shown.pixel(21, 10), "art above the guide still covers it");
    assert!(covered[0] < covered[1] && covered[0] < covered[2], "the cyan object retains its ink color");
    let hidden = RenderOptions { hide_guides: true, ..options };
    assert_eq!(draw(&hidden).pixel(12, 4), [255; 4]);
}

#[test]
fn separations_preview_keeps_layer_outlines_neutral() {
    let mut doc = Document::new_with_mode(30.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let color_layer = doc.layers[0].id;
    let mut outline_layer = Node::layer(doc.alloc_id(), "Outline", vectorcraft_doc::LayerColor::Preset(1));
    let outline_id = outline_layer.id;
    if let NodeKind::Layer { preview, .. } = &mut outline_layer.kind {
        *preview = false;
    }
    doc.insert(None, 1, outline_layer).unwrap();
    for (layer, bounds) in [(color_layer, Rect::new(16.0, 0.0, 30.0, 20.0)), (outline_id, Rect::new(4.5, 4.5, 10.5, 15.5))] {
        let shape =
            Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0));
        doc.insert(Some(layer), 0, shape).unwrap();
    }
    let opts = RenderOptions { artboards: true, ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    let mono = renderer.render(&doc, 30, 20, Affine::IDENTITY, &opts);
    let color = RenderOptions { color_single_plate: true, ..opts };
    let tint = renderer.render(&doc, 30, 20, Affine::IDENTITY, &color);
    assert!(mono.pixel(7, 4)[0] < 100);
    assert_eq!(tint.pixel(7, 4), mono.pixel(7, 4));
    assert_eq!(tint.pixel(7, 8), [255; 4]);
    let cyan = tint.pixel(20, 8);
    assert!(cyan[0] < cyan[1] && cyan[0] < cyan[2], "the preview layer still shows cyan: {cyan:?}");
}

#[test]
fn separations_preview_shows_only_the_selected_ink_in_pattern_tiles() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = doc.layers[0].id;
    let make = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
    let inks = [Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)];
    let art = inks
        .into_iter()
        .enumerate()
        .map(|(i, ink)| {
            let x = i as f64 * 10.0;
            Arc::new(make(doc.alloc_id(), Rect::new(x, 0.0, x + 10.0, 20.0), Paint::solid(ink)))
        })
        .collect();
    let mut pattern = PatternDef::new("Inks", art);
    pattern.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    doc.patterns.push(pattern);
    let fill = make(doc.alloc_id(), Rect::new(0.0, 0.0, 40.0, 20.0), pattern_paint("Inks"));
    doc.insert(Some(layer), 0, fill).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    for _ in 0..2 {
        let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(shown.pixel(5, 10), [255; 4], "a black-only tile makes no mark on Cyan");
        let [r, g, b, _] = shown.pixel(15, 10);
        assert!(r < g && r < b, "a cyan tile shows in cyan: {r}, {g}, {b}");
        assert_eq!(shown.pixel(25, 10), [255; 4], "the repeated tile uses the same plates");
    }
}

#[test]
fn separations_preview_keeps_the_nonwhite_background() {
    let doc = Document::new(30.0, 20.0);
    let background = [185, 190, 195, 255];
    let opts = RenderOptions { background: Some(background), color_single_plate: true, ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    assert_eq!(renderer.render(&doc, 30, 20, Affine::IDENTITY, &opts).pixel(7, 4), background);
}

#[test]
fn separations_preview_keeps_a_pattern_opacity_masks_luminance() {
    use vectorcraft_doc::OpacityMask;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = doc.layers[0].id;
    let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
    let pattern_ink =
        Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0));
    doc.patterns.push(PatternDef::new("Mask", vec![Arc::new(pattern_ink)]));
    let mask = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(pattern_paint("Mask"), Paint::None, 0.0));
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let mut fill = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(cyan, Paint::None, 0.0));
    fill.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    doc.insert(Some(layer), 0, fill).unwrap();
    let mut renderer = Renderer::new();
    let normal = RenderOptions::default();
    let proof = RenderOptions { color_single_plate: true, ..separations(&["Cyan"]) };
    let baseline = renderer.render(&doc, 40, 20, Affine::IDENTITY, &normal).pixel(10, 10)[3];
    let separated = renderer.render(&doc, 40, 20, Affine::IDENTITY, &proof).pixel(10, 10)[3];
    assert!(baseline < 128, "the black pattern should mask most of the fill: {baseline}");
    assert!(baseline.abs_diff(separated) <= 1, "the selected plate changed mask coverage: {baseline} vs {separated}");
}

#[test]
fn separations_preview_keeps_a_multiply_groups_black_guide_visible() {
    use vectorcraft_color::BlendMode as Blend;
    for blend in [Blend::Multiply, Blend::Overlay, Blend::SoftLight, Blend::HardLight] {
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = doc.layers[0].id;
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan.clone(), Paint::None, 0.0));
        doc.insert(Some(layer), 0, ink).unwrap();
        let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
        if let NodeKind::Path { guide: flag, .. } = &mut guide.kind {
            *flag = true;
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
        group.blend = blend;
        doc.insert(Some(layer), 1, group).unwrap();
        let cover = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(13.0, 0.0, 23.0, 10.0)), Appearance::basic(cyan, Paint::None, 0.0));
        doc.insert(Some(layer), 2, cover).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
        let [r, g, b, _] = preview.pixel(12, 4);
        assert!(r < 30 && g < 30 && b < 30, "the guide remains black: {r}, {g}, {b}");
        let [r, g, b, _] = preview.pixel(12, 8);
        assert!(g > r + 20 && b > r + 20, "adjacent artwork still shows Cyan: {r}, {g}, {b}");
        assert_eq!(preview.pixel(19, 4), preview.pixel(19, 8), "artwork covers the guide without leaving an untinted line");
    }
}

/// A blend object draws the guides among its keys in its own blend mode, as a group does.
#[test]
fn separations_preview_keeps_a_multiply_blend_objects_black_guides_visible() {
    use vectorcraft_color::BlendMode as Blend;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
    for blend in [Blend::Multiply, Blend::Overlay, Blend::SoftLight, Blend::HardLight] {
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = doc.layers[0].id;
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan.clone(), Paint::None, 0.0));
        doc.insert(Some(layer), 0, ink).unwrap();
        let keys = [Rect::new(5.5, 4.5, 23.5, 15.5), Rect::new(28.5, 4.5, 36.5, 15.5)].map(|rect| {
            let mut key = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::default());
            if let NodeKind::Path { guide, .. } = &mut key.kind {
                *guide = true;
            }
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let mut object = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
        object.blend = blend;
        doc.insert(Some(layer), 1, object).unwrap();
        let cover = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(13.0, 0.0, 23.0, 10.0)), Appearance::basic(cyan, Paint::None, 0.0));
        doc.insert(Some(layer), 2, cover).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
        let [r, g, b, _] = preview.pixel(12, 4);
        assert!(r.max(g).max(b) < 30, "{blend:?}: the key's guide remains black: {r}, {g}, {b}");
        let [r, g, b, _] = preview.pixel(12, 8);
        assert!(g > r + 20 && b > r + 20, "{blend:?}: adjacent artwork still shows Cyan: {r}, {g}, {b}");
        assert_eq!(preview.pixel(19, 4), preview.pixel(19, 8), "{blend:?}: artwork covers the guide without leaving an untinted line");
    }
}

/// A brushed stroke draws the guides in its brush art in the stroke's blend mode.
#[test]
fn separations_preview_keeps_a_multiply_brush_strokes_black_guides_visible() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    let mut doc = Document::new_with_mode(80.0, 40.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = doc.layers[0].id;
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 40.0)), Appearance::basic(cyan, Paint::None, 0.0));
    doc.insert(Some(layer), 0, ink).unwrap();
    let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-5.5, -5.5, 5.5, 5.5)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut art.kind {
        *guide = true;
    }
    vectorcraft_brush::store(
        &mut doc,
        &[Brush { name: "Guides".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = appearance.stroke_mut().unwrap();
    stroke.brush = Some("Guides".into());
    stroke.blend = vectorcraft_color::BlendMode::Multiply;
    let line = Node::path(doc.alloc_id(), shapes::line((15.0, 20.0).into(), (65.0, 20.0).into()), appearance);
    doc.insert(Some(layer), 1, line).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let preview = Renderer::new().render(&doc, 80, 40, Affine::IDENTITY, &opts);
    // The first copy is centered half its width along the line, at (20.5, 20).
    let [r, g, b, _] = preview.pixel(20, 14);
    assert!(r.max(g).max(b) < 30, "the brush art's guide remains black: {r}, {g}, {b}");
    let [r, g, b, _] = preview.pixel(20, 17);
    assert!(g > r + 20 && b > r + 20, "the artwork inside the guide still shows Cyan: {r}, {g}, {b}");
}

#[test]
fn separations_preview_preserves_the_outline_in_a_multiply_group() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = doc.layers[0].id;
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
    doc.insert(Some(layer), 0, art).unwrap();
    let mut outline = Node::layer(doc.alloc_id(), "Outline", vectorcraft_doc::LayerColor::Preset(1));
    let rectangle = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
    if let NodeKind::Layer { preview, children, .. } = &mut outline.kind {
        *preview = false;
        children.push(Arc::new(rectangle));
    }
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(outline)]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(Some(layer), 1, group).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, ..separations(&["Cyan"]) };
    let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
    let [r, g, b, _] = preview.pixel(12, 4);
    assert!(r.max(g).max(b) < 30, "the layer outline remains black: {r}, {g}, {b}");
    let [r, g, b, _] = preview.pixel(12, 8);
    assert!(g.saturating_sub(r) > 20 && b.saturating_sub(r) > 20, "the fill shows on Cyan: {r}, {g}, {b}");
}

/// A CMYK image shows its own inks on the plates, not inks separated again from its display
/// colors: as a fill of the same inks does.
#[test]
fn separations_preview_shows_a_cmyk_images_own_inks() {
    let ink = [0u8, 102, 255, 25];
    let blob = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks::new(2, 2, ink.repeat(4)).unwrap()).unwrap();
    let fill = Color::cmyk(0.0, 0.4, 1.0, 25.0 / 255.0);
    let d = image_and_fills(vectorcraft_doc::ColorMode::Cmyk, blob, (2, 2), 5.0, 10.0, &[fill]);
    for (plates, grey) in [
        (&["Cyan"][..], Some(255)),
        (&["Magenta"], Some(153)),
        (&["Black"], Some(230)),
        (&["Magenta", "Yellow"], None),
        (&["Cyan", "Yellow", "Black"], None),
    ] {
        let shown = Renderer::new().render(&d, 20, 10, Affine::IDENTITY, &separations(plates));
        let (a, b) = (shown.pixel(5, 5), shown.pixel(15, 5));
        assert!(near(a, b, 3), "{plates:?}: the image shows as the fill does, {a:?} vs {b:?}");
        if let Some(v) = grey {
            assert!(near(a, [v, v, v, 255], 2), "{plates:?}: the plate's own ink as a grey, got {a:?}");
        }
    }
}

/// Showing other plates draws the image again through them, its shrunk copies too, and the image
/// drawn without the preview keeps its own pixels: each plate set's pixels are kept apart.
#[test]
fn separations_preview_keeps_an_images_pixels_per_plate_set() {
    let cyan = Color::rgb(0.0, 1.0, 1.0);
    let blob = ImageBlob::new("image/png", rgb_png(40, 40, &[[0, 255, 255]; 1600]));
    let d = image_and_fills(vectorcraft_doc::ColorMode::Rgb, blob, (40, 40), 0.25, 10.0, &[cyan]);
    let mips = |o: RenderOptions| RenderOptions { image_mips: true, ..o };
    let off = mips(RenderOptions { smooth_images: false, ..Default::default() });
    let mut r = Renderer::new();
    let mut seen = vec![];
    for _ in 0..2 {
        for opts in [off.clone(), mips(separations(&["Cyan"])), mips(separations(&["Magenta", "Yellow", "Black"])), off.clone()] {
            let shown = r.render(&d, 20, 10, Affine::IDENTITY, &opts);
            let (a, b) = (shown.pixel(5, 5), shown.pixel(15, 5));
            assert!(near(a, b, 3), "{:?}: the shrunk image shows as the fill does, {a:?} vs {b:?}", opts.proof.map(|p| p.separations));
            seen.push(a);
        }
    }
    assert_eq!(seen[0], [0, 255, 255, 255], "the preview off: the image's own pixels");
    assert_eq!(seen[3], seen[0], "and again after the preview");
    assert_ne!(seen[1], seen[2], "each plate set filters the image anew");
    assert_eq!(seen[..4], seen[4..], "frames drawn from kept copies draw the same");
}

/// An uncompressed 8-bit gray TIFF, BlackIsZero, of one pixel of `gray`.
fn gray_pixel_tiff(gray: u8) -> Vec<u8> {
    let entries: [(u16, u16, u32); 9] =
        [(256, 3, 1), (257, 3, 1), (258, 3, 8), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 3, 1), (279, 4, 1)];
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.push(gray);
    out
}

/// In a CMYK document, an opaque colorized image's midtone mixes its ink with paper in the inks
/// whether or not other art shows transparency: a half-transparent square beside it leaves its
/// color as it is.
#[test]
fn an_opaque_colorized_midtone_draws_the_same_beside_transparency() {
    let mut d = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(d.layers[0].id);
    d.images.insert("pic".into(), ImageBlob::new("image/tiff", gray_pixel_tiff(128)));
    let im = ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0))));
    n.extras_mut().colorize_opaque = true;
    d.insert(layer, 0, n).unwrap();
    let opts = RenderOptions { smooth_images: false, ..Default::default() };
    let alone = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    let mut square = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(30.0, 0.0, 40.0, 20.0)),
        Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    square.opacity = 0.5;
    d.insert(layer, 1, square).unwrap();
    let beside = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    assert!(near(alone, beside, 1), "alone {alone:?}, beside transparency {beside:?}");
    assert!(alone[1] < 250 && alone[1] > 5, "a midtone, got {alone:?}");
}

/// Opaque midtones match fills tinted in the source model on each drawing plane, while
/// coverage masks keep their darkness as opacity. The same conversion feeds stacked mips.
#[test]
fn opaque_tints_convert_the_source_color_before_display_and_stack_sampling() {
    // GUARDS: converting endpoints before tinting changes CMYK and Lab midtones.
    use crate::ink::Ink;
    use vello_cpu::color::PremulRgba8;
    let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::DEVICE_CMYK.into(), ..Default::default() };
    let cms = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
    vectorcraft_color::cms::with_active(cms, || {
        for color in [Color::cmyk(0.5, 0.0, 0.0, 0.5), Color::lab(50.0, 80.0, 70.0), Color::gray(0.5), Color::rgb(1.0, 0.0, 0.0)] {
            let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), Some(Paint::solid(color)));
            let id = d.layers[0].children().unwrap()[1].id;
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
            for ink in [Ink::Display, Ink::Cmy, Ink::K, Ink::Display.darkened(0.1)] {
                let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), ink, None).unwrap();
                for alpha in [0, 96, 255] {
                    let gray = (128.0 * f32::from(alpha) / 255.0).round() as u8;
                    let px = PremulRgba8 { r: gray, g: gray, b: gray, a: alpha };
                    let pm = Arc::new(vello_cpu::Pixmap::from_parts(vec![px; 4], 2, 2));
                    let converted = crate::images::colorized(&pm, tint.clone());
                    let levels = crate::images::stacked(&[pm], std::slice::from_ref(&tint), 1).unwrap();
                    assert_eq!(levels.len(), 1);
                    let dark = if alpha == 0 { 0.0 } else { ((1.0 - f32::from(gray) / f32::from(alpha)) * 255.0).round() / 255.0 };
                    let want = ink.rgb(&color.tinted(dark)).map(|v| (v.clamp(0.0, 1.0) * f32::from(alpha)).round() as u8);
                    for shown in [converted.data()[0], levels[0].data()[0]] {
                        assert_eq!(shown.a, alpha, "source alpha is independent of tint");
                        assert!(
                            near([shown.r, shown.g, shown.b, shown.a], [want[0], want[1], want[2], alpha], 1),
                            "{color:?} {ink:?} {alpha}: {shown:?} vs {want:?}"
                        );
                    }
                }
            }
            // The public drawing path and its retained pixels agree with a tinted fill.
            let opts = RenderOptions { smooth_images: false, ..Default::default() };
            let mut renderer = Renderer::new();
            let want = color.tinted(127.0 / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            for kept_images_only in [false, true] {
                if kept_images_only {
                    evict_display_tint_luts();
                }
                let shown = renderer.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { kept_images_only, ..opts.clone() });
                assert!(near(shown.pixel(10, 10), [want[0], want[1], want[2], 255], 1));
            }
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = false;
            let mask = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            let endpoint = color.to_rgb();
            let want = [endpoint[0] * 127.0, endpoint[1] * 127.0 + 128.0, endpoint[2] * 127.0].map(|v| v.round() as u8);
            assert!(near(mask, [want[0], want[1], want[2], 255], 2), "coverage masks keep their old behavior");
            let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
            let failed = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts);
            d.images.insert("pic".into(), good);
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
            let recovered = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            let fresh = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            assert_eq!(recovered, fresh, "repair must not retain failed or coverage-mask pixels");
            assert_ne!(failed.pixel(10, 10), recovered, "unreadable pixels must not reuse a cached tint");
        }
    });
}

/// Simulate other documents exhausting the bounded display LUT store between frames.
fn evict_display_tint_luts() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    for _ in 0..5 {
        let other = Arc::new(Cms::new(&ColorSettings::default()).unwrap());
        cms::with_active(other, || {
            crate::ink::display_lut();
        });
    }
}

/// Identical converted endpoints can have different tint curves; cached pixels must retain
/// the source model and the active conversion, including on warm renders.
#[test]
fn opaque_tint_cache_distinguishes_source_models_and_color_settings() {
    // GUARDS: endpoint-only keys reused pixels for different source tint curves.
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let settings = ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() };
    let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), Some(Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.5))));
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let mut renderer = Renderer::new();
    let opts = RenderOptions { smooth_images: false, ..Default::default() };
    for settings in [settings, ColorSettings::default()] {
        cms::with_active(Arc::new(Cms::new(&settings).unwrap()), || {
            let source = Color::cmyk(0.5, 0.0, 0.0, 0.5);
            let [r, g, b] = source.to_rgb();
            let endpoint = Color::rgb(r, g, b);
            let mut seen = Vec::new();
            for color in [source, endpoint, source] {
                d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(color)));
                let shown = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                let want = color.tinted(127.0 / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                assert!(near(shown, [want[0], want[1], want[2], 255], 1), "source or conversion changes invalidate cached tints");
                seen.push(shown);
            }
            assert_ne!(seen[0], seen[1], "equal endpoints do not imply equal midtones");
            assert_eq!(seen[0], seen[2], "the source model's cached pixels remain reusable");
        });
    }
    // Black endpoints coincide across RGB profiles, while their midtone curves differ.
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
    let mut endpoints = vec![];
    let mut midtones = vec![];
    let conversions = [cms::SRGB, cms::PROPHOTO_RGB].map(|rgb| Arc::new(Cms::new(&ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap()));
    for (rgb, conversion) in [(cms::SRGB, &conversions[0]), (cms::PROPHOTO_RGB, &conversions[1]), (cms::SRGB, &conversions[0])] {
        cms::with_active(conversion.clone(), || {
            endpoints.push(Color::BLACK.to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            let want = Color::BLACK.tinted(127.0 / 255.0).to_rgb().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            let shown = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            assert!(near(shown, [want[0], want[1], want[2], 255], 1), "{rgb}: {shown:?} vs {want:?}");
            midtones.push(shown);
        });
    }
    assert_eq!(endpoints[0], endpoints[1], "the rounded endpoints collide");
    assert_ne!(midtones[0], midtones[1], "the active settings change the expected midtone");
    assert_eq!(midtones[0], midtones[2], "returning to a setting reuses its own pixels");
}

/// Opaque image samples match source-tinted vector fills on one or several visible plates.
#[test]
fn opaque_tints_in_separations_match_source_tinted_fills() {
    // GUARDS: plate-mapped endpoints lost the source tint curve and spot link.
    let color = Color::lab(50.0, 80.0, 70.0);
    let mut renderer = Renderer::new();
    for swatch in [None, Some("Ink"), Some("Black"), Some(vectorcraft_color::swatch::REGISTRATION)] {
        let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), None);
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true });
        // First in the list: a link finds the first swatch of its name, and a new document has a "Black".
        d.swatches.insert(0, vectorcraft_color::Swatch { name: "Black".into(), paint: Paint::solid(Color::gray(1.0)), global: true, spot: true });
        let id = d.layers[0].children().unwrap()[1].id;
        let paint = Paint::Solid { color, swatch: swatch.map(str::to_string), tint: 0.7 };
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(paint));
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let dark = 127.0 / 255.0;
        let fill = Paint::Solid { color: color.tinted(dark), swatch: swatch.map(str::to_string), tint: 0.7 * dark };
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 40.0, 20.0)), Appearance::basic(fill, Paint::None, 0.0));
        d.insert(Some(d.layers[0].id), 2, n).unwrap();
        for plates in [&["Black"][..], &["Cyan", "Magenta", "Yellow", "Black", "Ink"], &["Ink"], &["Cyan", "Yellow"]] {
            let opts = separations(plates);
            let shown = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts);
            assert!(
                near(shown.pixel(10, 10), shown.pixel(30, 10), 1),
                "{swatch:?} {plates:?}: {:?} vs {:?}",
                shown.pixel(10, 10),
                shown.pixel(30, 10)
            );
            let kept = renderer.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { kept_images_only: true, ..opts.clone() });
            assert_eq!(shown.pixel(10, 10), kept.pixel(10, 10));
            let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
            let failed = renderer.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { mark_undecoded_images: true, ..opts.clone() }).pixel(10, 10);
            d.images.insert("pic".into(), good);
            let recovered = renderer.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            assert_eq!(recovered, shown.pixel(10, 10), "recovery keeps the source plates");
            assert_ne!(failed, recovered, "unreadable samples cannot reuse old pixels");
        }
    }
}

/// A synthetic gray/alpha pattern spanning several mip tiles at odd dimensions.
fn tiled_opaque_image() -> (Document, NodeId, (u32, u32)) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_IMAGE: AtomicU64 = AtomicU64::new(0);
    let (w, h) = (6147u32, 1027u32);
    let mut samples: Vec<u8> = (0..w * h).flat_map(|i| [if (i % w + i / w) % 3 == 0 { 0 } else { 255 }, if i % 5 == 0 { 96 } else { 255 }]).collect();
    // Content, rather than the document or renderer, identifies every derived image tile.
    // Keep each invocation independent without clearing caches other tests may be using.
    for (pixel, byte) in samples.rchunks_exact_mut(2).zip(NEXT_IMAGE.fetch_add(1, Ordering::Relaxed).to_le_bytes()) {
        pixel[0] = byte;
    }
    let mut png = Vec::new();
    image::GrayAlphaImage::from_raw(w, h, samples).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut d = doc_of(ImageBlob::png(png), Some(Paint::solid(Color::lab(43.0, 65.0, 53.0))), (w, h), 0.5);
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    (d, id, (w, h))
}

/// A colorized image past the memory one image may take draws the tiles in view of its file in the
/// colors of the whole image, at its own size and at half of it with and without
/// [`RenderOptions::image_mips`], opaque or not.
#[test]
fn a_colorized_image_past_the_limit_draws_its_own_pixels() {
    for (opaque, scale, image_mips) in [(true, 2.0, true), (true, 1.0, true), (false, 2.0, true), (false, 1.0, true), (false, 1.0, false)] {
        let opts = RenderOptions { smooth_images: false, image_mips, ..Default::default() };
        // Every call gives another image, which differs in its last pixels, out of view.
        let render = || {
            let (mut d, id, _) = tiled_opaque_image();
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
            Renderer::new().render(&d, 60, 60, Affine::translate((-1000.0, -5.0)) * Affine::scale(scale), &opts)
        };
        let decodes = crate::paint::image_decodes();
        let tiles = super::with_allowance(2_000_000, render);
        assert_eq!(crate::paint::image_decodes(), decodes + 1 + u64::from(image_mips), "one pass, and one for the smaller copy");
        let whole = render();
        let off = (0..60 * 60).map(|i| (i % 60, i / 60)).find(|&(x, y)| !near(tiles.pixel(x, y), whole.pixel(x, y), 3));
        assert_eq!(off, None, "opaque {opaque}, scale {scale}, mips {image_mips}");
    }
}

/// A black-and-white image mask past the memory one image may take keeps hard edges where it is
/// magnified, as a smaller one does. One with a gray pixel, also out of view, is smoothed.
#[test]
fn a_magnified_image_mask_past_the_limit_has_hard_edges() {
    let mask = |last: u8| {
        let mut img = image::GrayImage::from_fn(1201, 1201, |x, y| image::Luma([if (x + y) % 2 == 0 { 0 } else { 255 }]));
        img.put_pixel(1200, 1200, image::Luma([last]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        doc_of(ImageBlob::png(png), Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))), (1201, 1201), 1.0)
    };
    let render = |d: &Document, hard_image_masks: bool| {
        let opts = RenderOptions { hard_image_masks, ..Default::default() };
        let r = Renderer::new().render(d, 60, 60, Affine::translate((-3000.0, -3000.0)) * Affine::scale(3.0), &opts);
        (0..60 * 60).map(|i| r.pixel(i % 60, i / 60)).collect::<Vec<_>>()
    };
    let past = mask(0);
    let (hard, soft) = super::with_allowance(600_000, || (render(&past, true), render(&past, false)));
    assert_eq!(hard, render(&mask(255), true));
    assert_ne!(hard, soft, "smoothed without hard_image_masks");
    let gray = mask(127);
    assert_eq!(super::with_allowance(600_000, || render(&gray, true)), soft);
}

/// Cold opaque mips convert visible aligned blocks only, and reuse their derived tiles.
#[test]
fn opaque_tint_mips_convert_only_visible_source_tiles() {
    // GUARDS: cold opaque mips converted every source sample before checking the view.
    use crate::images::TINT_SAMPLES;
    let opts = RenderOptions { image_mips: true, smooth_images: false, ..Default::default() };
    // Another fixture may already have warmed the process-wide store in this test process.
    let (other, _, _) = tiled_opaque_image();
    Renderer::new().render(&other, 64, 64, Affine::IDENTITY, &opts);
    let (mut d, id, (w, h)) = tiled_opaque_image();
    let mut r = Renderer::new();
    let mut views = vec![];
    for x in [0, 3008] {
        let view = Affine::translate((-(x as f64), 0.0));
        TINT_SAMPLES.with(|n| n.set(0));
        let pending = r.render(&d, 64, 64, view, &RenderOptions { kept_images_only: true, ..opts.clone() });
        assert_eq!(TINT_SAMPLES.with(std::cell::Cell::get), 0, "missing retained tiles never trigger conversion");
        crate::images::CROP_PIXELS.with(|n| n.set(0));
        let cold = r.render(&d, 64, 64, view, &opts);
        assert_eq!(crate::images::CROP_PIXELS.with(std::cell::Cell::get), 0, "opaque mips borrow source rows without a crop allocation");
        let converted = TINT_SAMPLES.with(std::cell::Cell::get);
        assert!(converted > 0 && converted < (w * h) as usize / 2, "only visible source blocks are converted: {converted}");
        TINT_SAMPLES.with(|n| n.set(0));
        let warm = r.render(&d, 64, 64, view, &opts);
        assert_eq!(TINT_SAMPLES.with(std::cell::Cell::get), 0, "a warm tile needs no sample conversion");
        assert_eq!(cold.pixel(32, 32), warm.pixel(32, 32));
        assert_ne!(pending.pixel(32, 32), warm.pixel(32, 32), "missing retained tiles show pending art");
        let retained = r.render(&d, 64, 64, view, &RenderOptions { kept_images_only: true, ..opts.clone() });
        assert_eq!(retained.pixel(32, 32), cold.pixel(32, 32), "retained drawing assembles cached tiles");
        views.push(cold);
    }
    r.render(&d, 3074, 514, Affine::IDENTITY, &opts);
    let source_key = crate::blobs::blob_key(d.images.get("pic").unwrap()).0;
    let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
    let key = crate::images::ImageKey { tint: Some(tint), mip: 1, ..source_key };
    let (full_pixels, tile_pixels) = {
        let cache = crate::images::store();
        (cache.peek(&key).unwrap(), cache.peek(&crate::images::ImageKey { tile: Some((2, 0)), ..key }).unwrap())
    };
    for y in 0..usize::from(tile_pixels.height()) {
        for x in 0..usize::from(tile_pixels.width()) {
            assert_eq!(
                tile_pixels.data()[y * usize::from(tile_pixels.width()) + x],
                full_pixels.data()[y * usize::from(full_pixels.width()) + 2048 + x],
                "derived sample at {x},{y}"
            );
        }
    }
    let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
    let failed = r.render(&d, 64, 64, Affine::IDENTITY, &opts).pixel(32, 32);
    d.images.insert("pic".into(), good);
    let repaired = r.render(&d, 64, 64, Affine::IDENTITY, &opts).pixel(32, 32);
    assert_ne!(failed, repaired, "failed decoding cannot draw a stale tile");
    assert_eq!(repaired, views[0].pixel(32, 32));
}

/// Missing retained tiles must not allocate windows while probing finer fallback levels.
#[test]
fn missing_retained_tiles_do_not_allocate_windows() {
    // GUARDS: each unsuccessful retained level allocated its visible pixels before lookup.
    use crate::images::KEPT_WINDOW_PIXELS;
    let (mut d, id, _) = tiled_opaque_image();
    for mode in [0, 1, 2] {
        {
            let mut extras = d.node_mut(id).unwrap().extras_mut();
            extras.colorize_opaque = mode == 0;
            if mode == 2 {
                extras.colorize = None;
            }
        }
        let opts = RenderOptions {
            image_mips: true,
            smooth_images: false,
            proof: if mode == 2 { separations(&["Cyan"]).proof } else { None },
            ..Default::default()
        };
        let retained = RenderOptions { kept_images_only: true, ..opts.clone() };
        let mut r = Renderer::new();
        KEPT_WINDOW_PIXELS.with(|n| n.set(0));
        r.render(&d, 1100, 64, Affine::IDENTITY, &retained);
        assert_eq!(KEPT_WINDOW_PIXELS.with(std::cell::Cell::get), 0, "uncached view, mode {mode}");
        // Warm only the first tile, then request a view spanning it and a missing tile.
        r.render(&d, 64, 64, Affine::IDENTITY, &opts);
        KEPT_WINDOW_PIXELS.with(|n| n.set(0));
        r.render(&d, 1100, 64, Affine::IDENTITY, &retained);
        assert_eq!(KEPT_WINDOW_PIXELS.with(std::cell::Cell::get), 0, "partly cached view, mode {mode}");
        let complete = r.render(&d, 1100, 64, Affine::IDENTITY, &opts);
        KEPT_WINDOW_PIXELS.with(|n| n.set(0));
        let kept = r.render(&d, 1100, 64, Affine::IDENTITY, &retained);
        assert!(KEPT_WINDOW_PIXELS.with(std::cell::Cell::get) > 0, "complete windows are assembled");
        for x in [32, 1000, 1090] {
            assert_eq!(kept.pixel(x, 32), complete.pixel(x, 32), "complete tile output, mode {mode}, x {x}");
        }
    }
}

/// Panning can retain every tile without ever converting a whole image level.
#[test]
fn retained_tiles_draw_when_the_whole_image_enters_view() {
    // GUARDS: retained lookup rejected all-visible tile bounds as a conversion optimization.
    use crate::images::{KEPT_WINDOW_PIXELS, TINT_SAMPLES};
    let (mut d, id, _) = tiled_opaque_image();
    for mode in [0, 1, 2] {
        {
            let mut extras = d.node_mut(id).unwrap().extras_mut();
            extras.colorize_opaque = mode == 0;
            if mode == 2 {
                extras.colorize = None;
            }
        }
        let opts = RenderOptions {
            image_mips: true,
            smooth_images: false,
            proof: if mode == 2 { separations(&["Cyan"]).proof } else { None },
            ..Default::default()
        };
        let retained = RenderOptions { kept_images_only: true, ..opts.clone() };
        let mut r = Renderer::new();
        let pending = r.render(&d, 3074, 514, Affine::IDENTITY, &retained);
        let mut parts = vec![];
        for x in [0, 1024, 2048, 3008] {
            let part = r.render(&d, 64, 514, Affine::translate((-(x as f64), 0.0)), &opts);
            parts.push((x, part));
            if x == 0 {
                let incomplete = r.render(&d, 3074, 514, Affine::IDENTITY, &retained);
                assert_eq!(incomplete.pixel(32, 32), pending.pixel(32, 32), "missing tiles still show pending art, mode {mode}");
            }
        }
        TINT_SAMPLES.with(|n| n.set(0));
        let kept = r.render(&d, 3074, 514, Affine::IDENTITY, &retained);
        assert_ne!(kept.pixel(32, 32), pending.pixel(32, 32), "complete retained level draws, mode {mode}");
        for (x, part) in parts {
            for y in [32, 500] {
                assert_eq!(kept.pixel(x + 32, y), part.pixel(32, y), "retained tile output, mode {mode}, {x}, {y}");
            }
        }
        KEPT_WINDOW_PIXELS.with(|n| n.set(0));
        let warm = r.render(&d, 3074, 514, Affine::IDENTITY, &opts);
        assert!(KEPT_WINDOW_PIXELS.with(std::cell::Cell::get) > 0, "normal rendering also reuses the tiles, mode {mode}");
        assert_eq!(TINT_SAMPLES.with(std::cell::Cell::get), 0, "retained and warm views need no source conversion");
        assert_eq!(warm.pixel(32, 32), kept.pixel(32, 32));
        let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
        let failed = r.render(&d, 3074, 514, Affine::IDENTITY, &retained);
        assert_ne!(failed.pixel(32, 32), kept.pixel(32, 32), "changed unreadable sources cannot reuse tiles, mode {mode}");
        d.images.insert("pic".into(), good);
        let recovered = r.render(&d, 3074, 514, Affine::IDENTITY, &retained);
        assert_eq!(recovered.pixel(32, 32), kept.pixel(32, 32), "restored sources reuse their tiles, mode {mode}");
    }
}

/// Odd source dimensions keep averaging cells fixed when whole and tiled mips are panned.
#[test]
fn opaque_tint_mips_keep_the_source_grid_when_panned() {
    // GUARDS: fitting rounded mip dimensions stretched the original averaging grid.
    let (mut d, id, _) = tiled_opaque_image();
    let opts = RenderOptions { image_mips: true, smooth_images: false, ..Default::default() };
    let mut r = Renderer::new();
    let views = [0, 3008].map(|x| r.render(&d, 64, 64, Affine::translate((-(x as f64), 0.0)), &opts));
    let whole = r.render(&d, 3074, 514, Affine::IDENTITY, &opts);
    let key = crate::blobs::blob_key(d.images.get("pic").unwrap()).0;
    let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
    let pixels = crate::images::store().peek(&crate::images::ImageKey { tint: Some(tint), mip: 1, ..key }).unwrap();
    let sample = pixels.data()[2 * usize::from(pixels.width()) + 3010];
    let straight = |v: u8| ((u32::from(v) * 255 + u32::from(sample.a) / 2) / u32::from(sample.a)) as u8;
    let expected = [straight(sample.r), straight(sample.g), straight(sample.b), sample.a];
    assert!(near(whole.pixel(3010, 2), expected, 1), "a displayed pixel matches its original averaging cell");
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = false;
    let control_part = r.render(&d, 64, 64, Affine::translate((-3008.0, 0.0)), &opts);
    let control_full = r.render(&d, 3074, 514, Affine::IDENTITY, &opts);
    assert!(near(control_part.pixel(2, 2), control_full.pixel(3010, 2), 1), "coverage masks keep the same averaging grid when panned");
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    for (part, x) in views.iter().zip([0, 3008]) {
        for (sx, sy) in [(2, 2), (32, 32), (60, 60)] {
            assert!(
                near(part.pixel(sx, sy), whole.pixel(x + sx, sy), 1),
                "tiles align with whole-image averaging blocks at {x}+{sx},{sy}: {:?} vs {:?}",
                part.pixel(sx, sy),
                whole.pixel(x + sx, sy)
            );
        }
    }
}

/// Generated vector black is mapped to plates while opaque images keep their source gray.
#[test]
fn generated_black_keeps_opaque_image_source_paints() {
    // GUARDS: effect art remapped retained grayscale image paints before their tint tables.
    let source = Paint::solid(Color::gray(0.7));
    let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), Some(source.clone()));
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    for plates in [&["Black"][..], &["Cyan"], &["Cyan", "Magenta", "Yellow", "Black"]] {
        let opts = separations(plates);
        let proof = opts.proof.as_ref().unwrap();
        let mut prepared = None;
        let prepared = proof::prepare(&d, &opts, &mut prepared);
        let art = proof::generated_black(&prepared, proof, &prepared.layers[0]);
        let image = art.children().unwrap().iter().find(|n| n.id == id).unwrap();
        assert_eq!(image.extras().colorize.as_deref(), Some(&source), "opaque source gray survives effect preparation");
        // Coverage masks retain the existing generated-gray mapping.
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = false;
        let art = proof::generated_black(&d, proof, &d.layers[0]);
        let image = art.children().unwrap().iter().find(|n| n.id == id).unwrap();
        assert_ne!(image.extras().colorize.as_deref(), Some(&source));
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    }
}

/// Mask luminance stays in display colors when the object's inks are separated.
#[test]
fn separation_plates_do_not_change_image_mask_luminance() {
    // GUARDS: image tint tables and ordinary raster plate mapping inherited mask proof settings.
    for gray in [0, 128, 255] {
        for colorize in [Some(true), None, Some(false)] {
            let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(gray)), Some(Paint::solid(Color::gray(1.0))));
            let children = d.layers[0].children().unwrap();
            let owner = children[0].id;
            let mut art = Node::clone(&children[1]);
            if let Some(opaque) = colorize {
                art.extras_mut().colorize_opaque = opaque;
            } else {
                art.extras_mut().colorize = None;
            }
            d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            for invert in [false, true] {
                d.node_mut(owner).unwrap().extras_mut().mask.as_mut().unwrap().invert = invert;
                let opts = RenderOptions { mask_view: Some(owner), smooth_images: false, ..Default::default() };
                let mut r = Renderer::new();
                let expected = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                for plates in [&["Cyan"][..], &["Black"], &["Cyan", "Magenta", "Yellow", "Black"]] {
                    let opts = RenderOptions { proof: separations(plates).proof, ..opts.clone() };
                    let shown = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                    assert_eq!(shown, expected, "mask {gray}, colorize {colorize:?}, invert {invert}, plates {plates:?}");
                    let kept = r.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { kept_images_only: true, ..opts.clone() });
                    assert_eq!(kept.pixel(10, 10), expected, "retained mask coverage stays the same");
                    if gray == 128 && colorize != Some(false) && !invert {
                        let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
                        let failed = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                        d.images.insert("pic".into(), good);
                        let repaired = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                        assert_ne!(failed, repaired, "failed mask images do not reuse complete coverage");
                        assert_eq!(repaired, expected);
                    }
                }
            }
        }
    }
}

/// Warm and retained frames reuse plate tint conversions; each color input invalidates them.
#[test]
fn opaque_separation_tint_tables_are_reused_and_follow_their_inputs() {
    // GUARDS: image_tint rebuilt all plate colors before every derived-pixel lookup.
    use crate::proof::OPAQUE_TABLE_BUILDS;
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let conversion = Arc::new(Cms::new(&ColorSettings::default()).unwrap());
    cms::with_active(conversion, || {
        let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), None);
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(0.2, 0.7, 0.3)), global: true, spot: true });
        let id = d.layers[0].children().unwrap()[1].id;
        let paint = Paint::Solid { color: Color::lab(43.0, 65.0, 53.0), swatch: Some("Ink".into()), tint: 0.7 };
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(paint.clone()));
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let mut r = Renderer::new();
        for step in 0..4 {
            let opts = separations(if step == 3 { &["Black"] } else { &["Ink"] });
            if step == 1 {
                d.swatches.iter_mut().find(|s| s.name == "Ink").unwrap().paint = Paint::solid(Color::rgb(0.8, 0.1, 0.5));
            } else if step == 2 {
                d.node_mut(id).unwrap().extras_mut().colorize =
                    Some(Box::new(Paint::Solid { color: Color::lab(43.0, 65.0, 53.0), swatch: Some("Ink".into()), tint: 0.3 }));
            }
            OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            let cold = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            assert!(OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get) > 0, "changed plate input builds its table");
            for kept_images_only in [false, true] {
                OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
                let warm = r.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { kept_images_only, ..opts.clone() }).pixel(10, 10);
                assert_eq!(OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get), 0, "warm and retained frames reuse plate conversions");
                assert_eq!(warm, cold);
            }
            let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
            let failed = r.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { mark_undecoded_images: true, ..opts.clone() }).pixel(10, 10);
            d.images.insert("pic".into(), good);
            let repaired = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
            assert_ne!(failed, repaired, "a cached table does not hide a failed source decode");
            assert_eq!(repaired, cold);
        }
        let proof = separations(&["Ink"]).proof.unwrap();
        let original = proof::opaque_tint_table(&d, &paint, &proof, crate::ink::Ink::Display).unwrap();
        let changed = Arc::new(Cms::new(&ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap());
        cms::with_active(changed, || {
            OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            let table = proof::opaque_tint_table(&d, &paint, &proof, crate::ink::Ink::Display).unwrap();
            assert!(OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get) > 0, "new conversion settings build their own table");
            assert!(!Arc::ptr_eq(&table, &original));
        });
        evict_display_tint_luts();
        // A second document's many paints must not displace this CMS's warm tables.
        let other = Arc::new(Cms::new(&ColorSettings::default()).unwrap());
        cms::with_active(other, || {
            for i in 0..65 {
                let paint = Paint::solid(Color::gray(i as f32 / 64.0));
                proof::opaque_tint_table(&d, &paint, &proof, crate::ink::Ink::Display).unwrap();
            }
        });
        OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
        let returned = proof::opaque_tint_table(&d, &paint, &proof, crate::ink::Ink::Display).unwrap();
        assert!(Arc::ptr_eq(&returned, &original), "returning to settings reuses their table");
        assert_eq!(OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get), 0);
        assert!(proof::opaque_tint_table(&d, &Paint::None, separations(&["Ink"]).proof.as_ref().unwrap(), crate::ink::Ink::Display).is_none());
        assert!(proof::opaque_tint_table(&d, &paint, &proof::ProofSetup::default(), crate::ink::Ink::Display).is_none());
    });
}

/// A warmed filter must replay the nested mark state, even when its outer group is Normal.
#[test]
fn solo_plate_cached_nested_blended_guides_keep_their_color() {
    use vectorcraft_doc::Effect;
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
    let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
    inner.blend = vectorcraft_color::BlendMode::Multiply;
    let mut outer = Node::group(doc.alloc_id(), vec![Arc::new(art), Arc::new(inner)]);
    outer.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true });
    let outer_id = outer.id;
    doc.insert(layer, 1, outer).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    let first = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
    let [r, g, b, _] = first.pixel(12, 4);
    assert!(r.max(g).max(b) < 50, "the blended guide is black");
    assert!(!renderer.pixel_fx.is_empty(), "the filter populated the pixel cache");
    let again = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
    assert_eq!(again.pixels, first.pixels, "cache reuse retains nested marks");
    let hidden = RenderOptions { hidden: [outer_id].into_iter().collect(), ..opts.clone() };
    let cleared = renderer.render(&doc, 40, 20, Affine::IDENTITY, &hidden);
    assert_eq!(cleared.pixel(12, 4), cleared.pixel(12, 8), "hidden marks leave no footprint");
    assert_eq!(renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts).pixels, first.pixels, "a hidden frame does not poison reuse");
}

/// Symbol instances and inline graphics draw art whose root is hidden, and its guides keep their
/// color as they do in art whose root is visible.
#[test]
fn solo_plate_guides_in_symbol_art_whose_root_is_hidden_keep_their_color() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    use vectorcraft_doc::{Effect, Symbol};
    let page = |case: &str, visible: bool| {
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = Some(doc.layers[0].id);
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut art.kind {
            *guide = true;
        }
        if case != "path" {
            art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        }
        art.visible = visible;
        if case == "blended text" {
            art.blend = vectorcraft_color::BlendMode::Multiply;
        }
        doc.symbols.push(Symbol { dynamic: false, name: "Marks".into(), art: Arc::new(art) });
        let instance = |id, name: &str| Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let shown = if case.ends_with("text") {
            let mut text = TextObject::point(craft_geom::Point::new(5.0, 18.0), "", CharStyle::default());
            text.runs[0] = TextRun::inline(InlineArt::new("Marks"), CharStyle::default());
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
        } else if case == "nested" {
            let mut outer = instance(doc.alloc_id(), "Marks");
            outer.visible = visible;
            doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
            instance(doc.alloc_id(), "Outer")
        } else {
            instance(doc.alloc_id(), "Marks")
        };
        if case == "blended text" {
            let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
            let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
            doc.insert(layer, 0, ink).unwrap();
            doc.insert(layer, 1, shown).unwrap();
        } else {
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
            group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true });
            doc.insert(layer, 0, group).unwrap();
        }
        doc.resolve_inline_art_with(&mut |t| t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds));
        doc
    };
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let white = RenderOptions { guide: ([255; 3], false), ..opts.clone() };
    for case in ["path", "group", "nested", "text", "blended text"] {
        let visible = page(case, true);
        let expected = Renderer::new().render(&visible, 40, 20, Affine::IDENTITY, &opts).pixels;
        let unmarked = Renderer::new().render(&visible, 40, 20, Affine::IDENTITY, &white).pixels;
        assert!(expected != unmarked, "{case}: the black guide shows");
        if case != "blended text" {
            for p in expected.as_chunks::<4>().0 {
                assert!(p[0] == p[1] && p[1] == p[2], "{case}: the guide takes no ink color");
            }
        }
        let hidden = page(case, false);
        let mut renderer = Renderer::new();
        for frame in ["first", "cached"] {
            let shown = renderer.render(&hidden, 40, 20, Affine::IDENTITY, &opts).pixels;
            assert!(shown == expected, "{case}: the guide of the hidden root keeps its color in the {frame} frame");
        }
    }
}

#[test]
fn solo_plate_screen_black_guides_leave_ink_unchanged() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
    let art_id = art.id;
    doc.insert(layer, 0, art).unwrap();
    let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
    group.blend = vectorcraft_color::BlendMode::Screen;
    let id = group.id;
    doc.insert(layer, 1, group).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    let baseline = renderer.render(&doc, 40, 20, Affine::IDENTITY, &RenderOptions { hidden: [id].into_iter().collect(), ..opts.clone() });
    use vectorcraft_color::BlendMode as Blend;
    for blend in [Blend::Screen, Blend::Lighten, Blend::ColorDodge, Blend::Difference, Blend::Exclusion] {
        doc.node_mut(id).unwrap().blend = blend;
        let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(shown.pixels, baseline.pixels, "black in {blend:?} has no composited effect");
    }
    doc.node_mut(id).unwrap().blend = Blend::Screen;
    let red = RenderOptions { guide: ([255, 0, 0], false), ..opts };
    let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &red);
    assert_ne!(shown.pixel(12, 4), baseline.pixel(12, 4), "a nonblack Screen guide can affect the backdrop");
    let bare = RenderOptions { artboards: false, background: Some([255; 4]), hidden: [art_id].into_iter().collect(), guide: ([0; 3], false), ..red };
    for blend in [Blend::Screen, Blend::Lighten, Blend::ColorDodge, Blend::Difference, Blend::Exclusion] {
        doc.node_mut(id).unwrap().blend = blend;
        let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &bare);
        let [r, g, b, _] = shown.pixel(12, 4);
        assert!(r.max(g).max(b) < 30, "a {blend:?} mark over transparency must not create Cyan ink");
        assert_eq!(shown.pixel(12, 8), [255; 4], "the empty page retains its background");
    }
}

#[test]
fn solo_plate_visibility_keeps_unrelated_artwork_blends() {
    for blend in [vectorcraft_color::BlendMode::Multiply, vectorcraft_color::BlendMode::Normal] {
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = Some(doc.layers[0].id);
        let shape = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
        let art = shape(doc.alloc_id(), Rect::new(0.0, 0.0, 40.0, 20.0), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        doc.insert(layer, 0, art).unwrap();
        let mut guide = shape(doc.alloc_id(), Rect::new(5.5, 4.5, 23.5, 15.5), Paint::None);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
        group.blend = vectorcraft_color::BlendMode::Multiply;
        doc.insert(layer, 1, group).unwrap();
        let cover = shape(doc.alloc_id(), Rect::new(13.0, 0.0, 23.0, 10.0), Paint::solid(Color::WHITE));
        let mut cover = Node::group(doc.alloc_id(), vec![Arc::new(cover)]);
        cover.blend = blend;
        doc.insert(layer, 2, cover).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
        if blend == vectorcraft_color::BlendMode::Multiply {
            let [r, g, b, _] = preview.pixel(19, 4);
            assert!(r.max(g).max(b) < 30, "Multiply-white leaves the black guide visible");
            let [r, g, b, _] = preview.pixel(19, 8);
            assert!(g > r && b > r, "Multiply-white keeps Cyan below");
        } else {
            assert_eq!(preview.pixel(19, 4), [255; 4], "Normal-white covers the guide");
        }
    }
}

/// White art in a Multiply object leaves the guides under it visible when the object holds guides
/// of its own, also when both are in another blended group.
#[test]
fn solo_plate_visibility_reaches_guides_under_a_blended_group_with_guides() {
    use vectorcraft_color::BlendMode::Multiply;
    // How the white art and its guides are held: a group, a group in a blended group that holds the
    // guide below too, and a group with an effect. The objects cover less than half of the page, so
    // the offscreen pixels of the nested groups fit the frame's budget.
    for case in ["group", "nested", "effect"] {
        let mut doc = Document::new_with_mode(40.0, 40.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = Some(doc.layers[0].id);
        let shape = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
        let guide = |id, rect| {
            let mut guide = shape(id, rect, Paint::None);
            if let NodeKind::Path { guide, .. } = &mut guide.kind {
                *guide = true;
            }
            Arc::new(guide)
        };
        let blended = |id, children| {
            let mut group = Node::group(id, children);
            group.blend = Multiply;
            group
        };
        let art = shape(doc.alloc_id(), Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        doc.insert(layer, 0, art).unwrap();
        let below = guide(doc.alloc_id(), Rect::new(3.5, 4.5, 17.5, 15.5));
        let below = blended(doc.alloc_id(), vec![below]);
        // The second white shape covers the right part of the object's own guide.
        let children = vec![
            Arc::new(shape(doc.alloc_id(), Rect::new(10.0, 0.0, 17.0, 10.0), Paint::solid(Color::WHITE))),
            guide(doc.alloc_id(), Rect::new(21.5, 4.5, 37.5, 15.5)),
            Arc::new(shape(doc.alloc_id(), Rect::new(29.0, 0.0, 36.0, 10.0), Paint::solid(Color::WHITE))),
        ];
        let mut cover = blended(doc.alloc_id(), children);
        if case == "effect" {
            let effect = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true };
            cover.appearance.effects.push(effect);
        }
        if case == "nested" {
            let both = blended(doc.alloc_id(), vec![Arc::new(below), Arc::new(cover)]);
            doc.insert(layer, 1, both).unwrap();
        } else {
            doc.insert(layer, 1, below).unwrap();
            doc.insert(layer, 2, cover).unwrap();
        }
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let preview = Renderer::new().render(&doc, 40, 40, Affine::IDENTITY, &opts);
        for (x, name) in [(7, "bare"), (13, "covered in Multiply")] {
            let [r, g, b, _] = preview.pixel(x, 4);
            assert!(r.max(g).max(b) < 30, "{case}: the {name} guide below stays black: {r}, {g}, {b}");
        }
        let [r, g, b, _] = preview.pixel(25, 4);
        assert!(r.max(g).max(b) < 50, "{case}: the object's own guide stays black: {r}, {g}, {b}");
        for x in [7, 13, 25, 32] {
            let [r, g, b, _] = preview.pixel(x, 8);
            assert!(g > r + 20 && b > r + 20, "{case}: the artwork at {x} shows Cyan: {r}, {g}, {b}");
        }
        assert_eq!(preview.pixel(32, 4), preview.pixel(32, 8), "{case}: art over a guide in the object covers it");
    }
}

/// White art in a Multiply group with a guide leaves the guide of a group below it as visible as
/// where no art lies over it, when both groups cover most of the view inside a third group: a
/// blended, translucent or masked one.
#[test]
fn solo_plate_visibility_reaches_guides_under_large_nested_blended_groups() {
    use vectorcraft_color::BlendMode as Blend;
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for (name, blend, opacity, masked) in [
        ("Multiply", Blend::Multiply, 1.0, false),
        ("Multiply at 50%", Blend::Multiply, 0.5, false),
        ("Normal at 50%", Blend::Normal, 0.5, false),
        ("masked", Blend::Normal, 1.0, true),
    ] {
        let mut doc = Document::new_with_mode(40.0, 40.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = Some(doc.layers[0].id);
        let shape = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
        let guide = |id, rect| {
            let mut guide = shape(id, rect, Paint::None);
            if let NodeKind::Path { guide, .. } = &mut guide.kind {
                *guide = true;
            }
            Arc::new(guide)
        };
        let multiplied = |id, children| {
            let mut group = Node::group(id, children);
            group.blend = Blend::Multiply;
            Arc::new(group)
        };
        let ink = shape(doc.alloc_id(), page, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        doc.insert(layer, 0, ink).unwrap();
        // The guides lie on half coordinates, so their lines cover whole pixels.
        let below = guide(doc.alloc_id(), Rect::new(3.5, 4.5, 36.5, 35.5));
        let below = multiplied(doc.alloc_id(), vec![below]);
        let white = Arc::new(shape(doc.alloc_id(), Rect::new(8.0, 0.0, 40.0, 40.0), Paint::solid(Color::WHITE)));
        let own = guide(doc.alloc_id(), Rect::new(12.5, 10.5, 30.5, 28.5));
        let above = multiplied(doc.alloc_id(), vec![white, own]);
        let mut both = Node::group(doc.alloc_id(), vec![below, above]);
        (both.blend, both.opacity) = (blend, opacity);
        if masked {
            let art = shape(doc.alloc_id(), page, Paint::solid(Color::WHITE));
            both.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }
        doc.insert(layer, 1, both).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let preview = Renderer::new().render(&doc, 40, 40, Affine::IDENTITY, &opts);
        let apart = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        let (bare, ink) = (preview.pixel(5, 4), preview.pixel(1, 20));
        assert!(apart(bare, ink) > 30, "{name}: the bare guide {bare:?} differs from the ink {ink:?}");
        for (x, y, what) in [(20, 4, "the guide below under white art"), (20, 10, "the guide of the group above")] {
            let shown = preview.pixel(x, y);
            assert!(apart(shown, bare) <= 4, "{name}: {what} is {shown:?}, the bare guide {bare:?}");
        }
        let art = preview.pixel(20, 20);
        assert!(apart(art, ink) <= 4, "{name}: the white art is {art:?}, the ink beside it {ink:?}");
    }
}

/// Ink in a Multiply group covers a guide below it wholly, also where a guide of the group covers
/// half of each pixel over that ink.
#[test]
fn solo_plate_visibility_keeps_guides_under_ink_in_a_blended_group_hidden() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    // The guides lie on whole coordinates, so their lines cover half of the pixels at each side.
    let guide = |id| {
        let mut guide = Node::path(id, shapes::rectangle(Rect::new(12.0, 5.0, 28.0, 15.0)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        Arc::new(guide)
    };
    let mut below = Node::group(doc.alloc_id(), vec![guide(doc.alloc_id())]);
    below.blend = vectorcraft_color::BlendMode::Multiply;
    let id = below.id;
    doc.insert(layer, 0, below).unwrap();
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(8.0, 0.0, 32.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(ink), guide(doc.alloc_id())]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(layer, 1, group).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let draw = |opts: &RenderOptions| Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, opts);
    let shown = draw(&opts);
    let line = shown.pixel(20, 4);
    let ink = shown.pixel(20, 10);
    assert!(line[2] < ink[2] && line[2] > 0, "the group's guide covers part of the pixel: {line:?} over {ink:?}");
    let without = draw(&RenderOptions { hidden: [id].into_iter().collect(), ..opts });
    assert_eq!(shown.pixels, without.pixels, "the covered guide changes nothing");
}

/// A guide of a blended group under translucent art of that group covers the guide below it wholly,
/// so the art over both keeps the tint it has over one: in a Multiply group, also when the art blends
/// with its backdrop, and in a Difference group, whose white art inverts the guide below.
#[test]
fn solo_plate_visibility_keeps_guides_under_a_guide_and_translucent_ink_hidden() {
    use vectorcraft_color::BlendMode as Blend;
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    // The guides lie on half coordinates, so their lines cover whole pixels.
    let guide = |id| {
        let mut guide = Node::path(id, shapes::rectangle(Rect::new(12.5, 4.5, 28.5, 15.5)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        Arc::new(guide)
    };
    let mut below = Node::group(doc.alloc_id(), vec![guide(doc.alloc_id())]);
    below.blend = Blend::Multiply;
    let below_id = below.id;
    doc.insert(layer, 0, below).unwrap();
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let (art_id, group_id, guide_id) = (doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
    // The canvas shows the same gray over one gray guide as over both in the Difference group.
    for (group_blend, art_blend, color, gray) in [
        (Blend::Multiply, Blend::Normal, cyan, 0),
        (Blend::Multiply, Blend::Multiply, cyan, 0),
        (Blend::Difference, Blend::Normal, Color::WHITE, 128),
    ] {
        let appearance = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let mut art = Node::path(art_id, shapes::rectangle(Rect::new(8.0, 0.0, 32.0, 20.0)), appearance);
        (art.blend, art.opacity) = (art_blend, 0.5);
        let mut group = Node::group(group_id, vec![guide(guide_id), Arc::new(art)]);
        group.blend = group_blend;
        let mut doc = doc.clone();
        doc.insert(layer, 1, group).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([gray; 3], false), ..separations(&["Cyan"]) };
        let draw = |opts: &RenderOptions| Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, opts).pixel(20, 4);
        let shown = draw(&opts);
        let without = draw(&RenderOptions { hidden: [below_id].into_iter().collect(), ..opts });
        let name = format!("{art_blend:?} art in a {group_blend:?} group");
        assert!(without[2] > without[0] + 40, "{name} is tinted over the group's guide: {without:?}");
        let apart = shown.iter().zip(without).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(apart <= 4, "{name} is {shown:?} over both guides, {without:?} over one");
    }
}

#[test]
fn solo_plate_visibility_preserves_outline_under_white_guide_in_a_blended_group() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan.clone(), Paint::None, 0.0));
    doc.insert(layer, 0, art).unwrap();
    let outline = |doc: &mut Document, rect| {
        let mut outline = Node::layer(doc.alloc_id(), "Outline", vectorcraft_doc::LayerColor::Preset(1));
        let rectangle = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::default());
        if let NodeKind::Layer { preview, children, .. } = &mut outline.kind {
            *preview = false;
            children.push(Arc::new(rectangle));
        }
        Arc::new(outline)
    };
    let below_outline = outline(&mut doc, Rect::new(5.5, 4.5, 23.5, 15.5));
    let mut below = Node::group(doc.alloc_id(), vec![below_outline]);
    below.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(layer, 1, below).unwrap();
    let ink = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(8.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan, Paint::None, 0.0));
    let mut guide = Node::path(doc.alloc_id(), shapes::line((12.5, 1.5).into(), (12.5, 18.5).into()), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let above_outline = outline(&mut doc, Rect::new(28.5, 4.5, 36.5, 15.5));
    let mut above = Node::group(doc.alloc_id(), vec![Arc::new(ink), Arc::new(guide), above_outline]);
    above.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(layer, 2, above).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([255; 3], false), ..separations(&["Cyan"]) };
    let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
    let [r, g, b, _] = preview.pixel(12, 4);
    assert!(r.max(g).max(b) < 30, "the outline remains black where the white guide crosses it: {r}, {g}, {b}");
}

#[test]
fn solo_plate_visibility_preserves_coincident_guides_in_a_translucent_blended_group() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let ink = |id| Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(cyan.clone(), Paint::None, 0.0));
    let art = ink(doc.alloc_id());
    doc.insert(layer, 0, art).unwrap();
    // The guides lie on half coordinates, so their lines cover whole pixels.
    let guide = |id| {
        let mut guide = Node::path(id, shapes::rectangle(Rect::new(12.5, 4.5, 28.5, 15.5)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        Arc::new(guide)
    };
    let mut below = Node::group(doc.alloc_id(), vec![guide(doc.alloc_id())]);
    below.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(layer, 1, below).unwrap();
    let mut above = Node::group(doc.alloc_id(), vec![Arc::new(ink(doc.alloc_id())), guide(doc.alloc_id())]);
    above.blend = vectorcraft_color::BlendMode::Multiply;
    above.opacity = 0.5;
    doc.insert(layer, 2, above).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let preview = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
    let [r, g, b, _] = preview.pixel(20, 4);
    assert!(r.max(g).max(b) < 30, "the coincident guides stay black: {r}, {g}, {b}");
    let [r, g, b, _] = preview.pixel(20, 10);
    assert!(g > r + 20 && b > r + 20, "the artwork inside the guide shows Cyan: {r}, {g}, {b}");
}

#[test]
fn solo_plate_pattern_tiles_replay_nested_blended_marks() {
    for filtered in [false, true] {
        use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let art = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(cyan, Paint::None, 0.0));
        let mark = Node::new(
            doc.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key: "unavailable-tile-image".into(),
                width: 18,
                height: 11,
                xf: Affine::translate((5.5, 4.5)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mark)]);
        group.blend = vectorcraft_color::BlendMode::Multiply;
        let mut pattern = PatternDef::new("Marked", vec![Arc::new(art), Arc::new(group)]);
        pattern.tile = rect;
        doc.patterns.push(pattern);
        let mut fill = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(pattern_paint("Marked"), Paint::None, 0.0));
        if filtered {
            fill.appearance.effects.push(vectorcraft_doc::Effect {
                id: "blur.gaussian".into(),
                params: serde_json::json!({"radius": 0.1}),
                visible: true,
            });
        }
        doc.insert(Some(doc.layers[0].id), 0, fill).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, mark_undecoded_images: true, ..separations(&["Cyan"]) };
        let mut renderer = Renderer::new();
        let first = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        let [r, g, b, _] = first.pixel(12, 4);
        assert!(r.max(g).max(b) < 30, "nested marks remain black inside the tile: {r}, {g}, {b}");
        let again = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(again.pixels, first.pixels, "cached tiles replay mark metadata");
        doc.patterns[0].art.truncate(1);
        let cleared = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(cleared.pixel(12, 4), cleared.pixel(12, 8), "removing marks invalidates the cached tile");
        let [r, g, b, _] = cleared.pixel(12, 8);
        assert!(r < g && r < b, "unmarked pattern artwork still uses Cyan");
    }
}

/// A CMYK page of cyan art, and the pattern "Marked", whose tile (`tile`: width, height) holds only
/// the mark of an image without pixels, half a point inside the tile's edges.
fn cyan_page_with_marked_pattern((width, height): (f64, f64), tile: (u32, u32)) -> Document {
    let mut doc = Document::new_with_mode(width, height, vectorcraft_doc::ColorMode::Cmyk);
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, width, height)), Appearance::basic(cyan, Paint::None, 0.0));
    doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
    let mark = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "unavailable-tile-image".into(),
            width: tile.0 - 1,
            height: tile.1 - 1,
            xf: Affine::translate((0.5, 0.5)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut pattern = vectorcraft_doc::pattern::PatternDef::new("Marked", vec![Arc::new(mark)]);
    pattern.tile = Rect::new(0.0, 0.0, f64::from(tile.0), f64::from(tile.1));
    doc.patterns.push(pattern);
    doc
}

/// A fill or stroke with a blend mode of its own draws the marks in its pattern in that mode, as a
/// group does: they keep their color over the ink below, and art above still covers them.
#[test]
fn solo_plate_marks_in_a_blended_pattern_paint_keep_their_color() {
    use vectorcraft_color::BlendMode as Blend;
    use vectorcraft_doc::pattern::pattern_paint;
    let page = Rect::new(0.0, 0.0, 40.0, 20.0);
    let fill = |blend, overprint| {
        let mut appearance = Appearance::basic(pattern_paint("Marked"), Paint::None, 0.0);
        let layer = appearance.fill_mut().unwrap();
        (layer.blend, layer.overprint) = (blend, overprint);
        (shapes::rectangle(page), appearance)
    };
    let stroke = |blend| {
        let mut appearance = Appearance::basic(Paint::None, pattern_paint("Marked"), 20.0);
        appearance.stroke_mut().unwrap().blend = blend;
        (shapes::line((0.0, 10.0).into(), (40.0, 10.0).into()), appearance)
    };
    let mut reshaped = fill(Blend::Multiply, false);
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 0}), visible: true };
    reshaped.1.effects.push(effect);
    let objects = [
        ("Multiply fill", fill(Blend::Multiply, false)),
        ("Overlay fill", fill(Blend::Overlay, false)),
        ("Hard Light fill", fill(Blend::HardLight, false)),
        ("overprinting fill", fill(Blend::Normal, true)),
        ("Multiply fill with an effect", reshaped),
        ("Multiply stroke", stroke(Blend::Multiply)),
    ];
    for (name, (path, appearance)) in objects {
        let mut doc = cyan_page_with_marked_pattern((40.0, 20.0), (20, 20));
        let layer = Some(doc.layers[0].id);
        let object = Node::path(doc.alloc_id(), path, appearance);
        doc.insert(layer, 1, object).unwrap();
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let cover = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(23.0, 0.0, 33.0, 10.0)), Appearance::basic(cyan, Paint::None, 0.0));
        doc.insert(layer, 2, cover).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, mark_undecoded_images: true, ..separations(&["Cyan"]) };
        let mut renderer = Renderer::new();
        let first = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        let [r, g, b, _] = first.pixel(12, 0);
        assert!(r.max(g).max(b) < 30, "{name}: the mark remains black: {r}, {g}, {b}");
        let [r, g, b, _] = first.pixel(10, 4);
        assert!(g > r + 20 && b > r + 20, "{name}: the ink inside the mark still shows Cyan: {r}, {g}, {b}");
        assert_eq!(first.pixel(28, 0), first.pixel(28, 5), "{name}: art above covers the mark without an untinted line");
        let again = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
        assert_eq!(again.pixels, first.pixels, "{name}: kept tiles draw the same marks");
    }
}

/// The gray that stands for a missing pattern, or for one nested past the most tiles whose art gives
/// no color, is a mark too, also in the fill of an area type frame in the pattern's tile.
#[test]
fn solo_plate_pattern_placeholders_in_a_blended_fill_keep_their_color() {
    use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, PatternDef, pattern_paint};
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let square = Rect::new(0.0, 0.0, 20.0, 20.0);
    for name in ["Missing", "Nested 0", "Framed"] {
        let mut doc = cyan_page_with_marked_pattern((40.0, 20.0), (20, 20));
        // Each pattern's tile is filled with the next pattern, and the last with white. The one
        // inside the most tiles is filled with another pattern, which gives no color.
        for depth in 0..=MAX_TILE_DEPTH + 1 {
            let last = depth == MAX_TILE_DEPTH + 1;
            let paint = if last { Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)) } else { pattern_paint(&format!("Nested {}", depth + 1)) };
            let art = Node::path(doc.alloc_id(), shapes::rectangle(square), Appearance::basic(paint, Paint::None, 0.0));
            let mut pattern = PatternDef::new(&format!("Nested {depth}"), vec![Arc::new(art)]);
            pattern.tile = square;
            doc.patterns.push(pattern);
        }
        // The tile of "Framed" holds area type without characters.
        let mut text = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(square) };
        text.type_path_paint = Some(Box::new(Appearance::basic(pattern_paint("Missing"), Paint::None, 0.0)));
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let mut framed = PatternDef::new("Framed", vec![Arc::new(text)]);
        framed.tile = square;
        doc.patterns.push(framed);
        let mut appearance = Appearance::basic(pattern_paint(name), Paint::None, 0.0);
        appearance.fill_mut().unwrap().blend = vectorcraft_color::BlendMode::Multiply;
        let object = Node::path(doc.alloc_id(), shapes::rectangle(square), appearance);
        doc.insert(Some(doc.layers[0].id), 1, object).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, ..separations(&["Cyan"]) };
        let shown = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
        let [r, g, b, _] = shown.pixel(10, 10);
        assert!(r.max(g).max(b) < 30, "{name}: the placeholder remains black over the ink: {r}, {g}, {b}");
        let [r, g, b, _] = shown.pixel(30, 10);
        assert!(g > r + 20 && b > r + 20, "{name}: the ink beside it still shows Cyan: {r}, {g}, {b}");
    }
}

/// Overprinting characters, and the type's own fills, draw the marks in their pattern in their
/// blend mode too.
#[test]
fn solo_plate_marks_in_a_types_blended_pattern_keep_their_color() {
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let characters = CharStyle { size: 100.0, fill: Paint::None, stroke: Paint::None, ..Default::default() };
    let filled = CharStyle { fill: pattern_paint("Marked"), overprint_fill: true, ..characters.clone() };
    let stroked = CharStyle { stroke: pattern_paint("Marked"), stroke_width: 8.0, overprint_stroke: true, ..characters.clone() };
    let mut own = vectorcraft_doc::FillLayer::new(pattern_paint("Marked"));
    own.blend = vectorcraft_color::BlendMode::Multiply;
    let types = [("character fill", filled, None), ("character stroke", stroked, None), ("type's own fill", characters, Some(own))];
    for (name, style, own) in types {
        let mut doc = cyan_page_with_marked_pattern((100.0, 100.0), (10, 10));
        let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 85.0), "H", style))));
        text.appearance.items.extend(own.map(vectorcraft_doc::AppearanceItem::Fill));
        doc.insert(Some(doc.layers[0].id), 1, text).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, mark_undecoded_images: true, ..separations(&["Cyan"]) };
        let shown = Renderer::new().render(&doc, 100, 100, Affine::IDENTITY, &opts);
        let black = |p: &[u8; 4]| p[0].max(p[1]).max(p[2]) < 30;
        assert!(shown.pixels.as_chunks::<4>().0.iter().any(black), "{name}: the marks remain black over the ink");
        let [r, g, b, _] = shown.pixel(2, 2);
        assert!(g > r + 20 && b > r + 20, "{name}: the ink beside the type still shows Cyan: {r}, {g}, {b}");
    }
}

/// White art in the tiles of a marked pattern leaves a guide of another blended object under it
/// visible when the fill or stroke painted with the pattern multiplies or overprints, also in a
/// blended group.
#[test]
fn solo_plate_visibility_reaches_guides_under_a_marked_pattern_with_white_art() {
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let page = marked_pattern_with_white_art();
    let multiply = vectorcraft_color::BlendMode::Multiply;
    let marked = || pattern_paint("Marked");
    let filled = |opacity| {
        let mut appearance = Appearance::basic(marked(), Paint::None, 0.0);
        let layer = appearance.fill_mut().unwrap();
        (layer.opacity, layer.blend) = (opacity, multiply);
        Node::path(NodeId::default(), shapes::rectangle(Rect::new(20.0, 40.0, 80.0, 80.0)), appearance)
    };
    let mut stroked = Appearance::basic(Paint::None, marked(), 40.0);
    stroked.stroke_mut().unwrap().blend = multiply;
    let stroked = Node::path(NodeId::default(), shapes::line((20.0, 60.0).into(), (80.0, 60.0).into()), stroked);
    let mut reshaped = filled(1.0);
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 0}), visible: true };
    reshaped.appearance.effects.push(effect);
    let typed = |style| {
        let text = TextObject::point(craft_geom::Point::new(10.0, 85.0), "H", style);
        Node::new(NodeId::default(), NodeKind::Text(Box::new(text)))
    };
    let characters = CharStyle { size: 100.0, fill: Paint::None, stroke: Paint::None, ..Default::default() };
    let character_fill = CharStyle { fill: marked(), overprint_fill: true, ..characters.clone() };
    let character_stroke = CharStyle { stroke: marked(), stroke_width: 8.0, overprint_stroke: true, ..characters.clone() };
    let mut type_fill = typed(characters);
    let own = vectorcraft_doc::FillLayer { blend: multiply, ..vectorcraft_doc::FillLayer::new(marked()) };
    type_fill.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(own));
    // The object, and whether one blended group holds it and the object with the guide.
    let objects = [
        ("fill", filled(1.0), false),
        ("translucent fill", filled(0.5), false),
        ("stroke", stroked, false),
        ("fill with an effect", reshaped, false),
        ("character fill", typed(character_fill), false),
        ("character stroke", typed(character_stroke), false),
        ("type's own fill", type_fill, false),
        ("fill in a blended group", filled(1.0), true),
    ];
    for (name, mut object, grouped) in objects {
        let mut doc = page.clone();
        let layer = Some(doc.layers[0].id);
        let below = multiplied_guide(&mut doc);
        let mut alone = doc.clone();
        alone.insert(layer, 1, below.clone()).unwrap();
        object.id = doc.alloc_id();
        if grouped {
            let mut both = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(object)]);
            both.blend = multiply;
            doc.insert(layer, 1, both).unwrap();
        } else {
            doc.insert(layer, 1, below).unwrap();
            doc.insert(layer, 2, object).unwrap();
        }
        let (alone, shown) = (marked_cyan_plate(&alone), marked_cyan_plate(&doc));
        for x in 0..100 {
            let dark = |p: [u8; 4]| p[0].max(p[1]).max(p[2]) < 30;
            assert!(dark(alone.pixel(x, 55)), "the guide is black without the object");
            assert!(dark(shown.pixel(x, 55)), "{name}: the guide stays black at {x}: {:?}", shown.pixel(x, 55));
        }
        assert_ne!(alone.pixels, shown.pixels, "{name}: the pattern's own marks show");
        let [r, g, b, _] = shown.pixel(2, 2);
        assert!(g > r + 20 && b > r + 20, "{name}: the ink beside the object still shows Cyan: {r}, {g}, {b}");
    }
}

/// A blended stroke with a marked pattern is drawn several times in each visibility drawing, which
/// outline it once and keep the outline.
#[test]
fn solo_plate_visibility_outlines_a_marked_pattern_stroke_once_per_drawing() {
    use crate::renderer::{STROKES_OUTLINED, UNCACHED_DRAW_STROKES};
    let mut doc = marked_pattern_with_white_art();
    let layer = Some(doc.layers[0].id);
    let below = multiplied_guide(&mut doc);
    doc.insert(layer, 1, below).unwrap();
    let mut stroked = Appearance::basic(Paint::None, vectorcraft_doc::pattern::pattern_paint("Marked"), 40.0);
    let stroke = stroked.stroke_mut().unwrap();
    (stroke.opacity, stroke.blend) = (0.5, vectorcraft_color::BlendMode::Multiply);
    let line = shapes::line((20.0, 60.0).into(), (80.0, 60.0).into());
    let stroked = Node::path(doc.alloc_id(), line, stroked);
    doc.insert(layer, 2, stroked).unwrap();
    let made = || (STROKES_OUTLINED.with(std::cell::Cell::get), UNCACHED_DRAW_STROKES.with(std::cell::Cell::get));
    let before = made();
    marked_cyan_plate(&doc);
    let after = made();
    assert_eq!(after.1 - before.1, 0, "every drawing of the stroke uses a kept outline");
    assert_eq!(after.0 - before.0, 3, "the plate and each of the two visibility drawings outline the stroke once");
}

/// A marked pattern and the guide below it share the coverage of the fill's antialiased edge.
#[test]
fn solo_plate_visibility_reaches_guides_at_marked_pattern_edges() {
    use vectorcraft_doc::pattern::pattern_paint;
    let mut doc = cyan_page_with_marked_pattern((100.0, 100.0), (10, 10));
    let layer = Some(doc.layers[0].id);
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    let square = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
    let ink = square(doc.alloc_id(), tile, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    let mark = square(doc.alloc_id(), tile, pattern_paint("Missing"));
    doc.patterns[0].art = vec![Arc::new(ink), Arc::new(mark)];
    let below = multiplied_guide(&mut doc);
    doc.insert(layer, 1, below).unwrap();
    let multiply = vectorcraft_color::BlendMode::Multiply;
    for grouped in [false, true] {
        let mut doc = doc.clone();
        let mut fill = square(doc.alloc_id(), Rect::new(20.5, 40.0, 80.0, 80.0), pattern_paint("Marked"));
        if grouped {
            let mut sibling = square(doc.alloc_id(), Rect::new(85.0, 40.0, 95.0, 80.0), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
            sibling.blend = multiply;
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(fill), Arc::new(sibling)]);
            group.blend = multiply;
            group.isolate = false;
            assert!(group.blends_through());
            doc.insert(layer, 2, group).unwrap();
        } else {
            fill.appearance.fill_mut().unwrap().blend = multiply;
            doc.insert(layer, 2, fill).unwrap();
        }
        let [r, g, b, _] = marked_cyan_plate(&doc).pixel(20, 55);
        assert!(r.max(g).max(b) < 30, "grouped={grouped}: the marks and guide cover the edge pixel: {r}, {g}, {b}");
    }
}

/// In a Multiply group, a Multiply fill with a marked pattern keeps the group's ink under its
/// white art, so that ink still covers a guide below the group.
#[test]
fn solo_plate_visibility_keeps_guides_under_ink_below_a_marked_pattern_hidden() {
    let mut doc = marked_pattern_with_white_art();
    let layer = Some(doc.layers[0].id);
    let below = multiplied_guide(&mut doc);
    let id = below.id;
    doc.insert(layer, 1, below).unwrap();
    let square = |id, rect, paint| Node::path(id, shapes::rectangle(rect), Appearance::basic(paint, Paint::None, 0.0));
    let ink = square(doc.alloc_id(), Rect::new(0.0, 0.0, 100.0, 100.0), Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    let mut fill = square(doc.alloc_id(), Rect::new(20.0, 40.0, 80.0, 80.0), vectorcraft_doc::pattern::pattern_paint("Marked"));
    fill.appearance.fill_mut().unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(ink), Arc::new(fill)]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    doc.insert(layer, 2, group).unwrap();
    let shown = marked_cyan_plate(&doc);
    assert_ne!(shown.pixel(22, 55), shown.pixel(2, 55), "the pattern's marks show over the ink");
    let mut without = doc.clone();
    without.remove(id).unwrap();
    assert_eq!(shown.pixels, marked_cyan_plate(&without).pixels, "the covered guide changes nothing");
}

/// [`cyan_page_with_marked_pattern`] with white art under the mark in the whole tile.
fn marked_pattern_with_white_art() -> Document {
    let mut doc = cyan_page_with_marked_pattern((100.0, 100.0), (10, 10));
    let tile = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let white = Node::path(doc.alloc_id(), tile, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    doc.patterns[0].art.insert(0, Arc::new(white));
    doc
}

/// A Multiply group of a horizontal guide that covers the pixels of row 55 of a 100 pt wide page.
fn multiplied_guide(doc: &mut Document) -> Node {
    let mut guide = Node::path(doc.alloc_id(), shapes::line((0.0, 55.5).into(), (100.0, 55.5).into()), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    group
}

/// The cyan plate of a 100 pt page in its ink color, with black guides and image marks.
fn marked_cyan_plate(doc: &Document) -> crate::Rendered {
    let guide = ([0; 3], false);
    let opts = RenderOptions { artboards: true, color_single_plate: true, mark_undecoded_images: true, guide, ..separations(&["Cyan"]) };
    Renderer::new().render(doc, 100, 100, Affine::IDENTITY, &opts)
}

fn assert_unavailable_pattern_color(cyclic: bool) {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let mut doc = Document::new(40.0, 20.0);
    let bounds = Rect::new(0.0, 0.0, 40.0, 20.0);
    let shape = |id| Node::path(id, shapes::rectangle(bounds), Appearance::basic(pattern_paint("Unavailable"), Paint::None, 0.0));
    if cyclic {
        let art = Arc::new(shape(doc.alloc_id()));
        let mut def = PatternDef::new("Unavailable", vec![art]);
        def.tile = bounds;
        doc.patterns.push(def);
    }
    let mut fill = shape(doc.alloc_id());
    fill.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true });
    doc.insert(Some(doc.layers[0].id), 0, fill).unwrap();
    let mono = RenderOptions { artboards: true, ..separations(&["Cyan"]) };
    let color = RenderOptions { color_single_plate: true, ..mono.clone() };
    let mut renderer = Renderer::new();
    let baseline = renderer.render(&doc, 40, 20, Affine::IDENTITY, &mono);
    assert!(baseline.pixel(12, 8)[0] < 240, "the unavailable pattern displays a placeholder");
    let colored = renderer.render(&doc, 40, 20, Affine::IDENTITY, &color);
    assert_eq!(colored.pixels, baseline.pixels, "cyclic {cyclic}: a placeholder is not ink coverage");
    assert_eq!(renderer.render(&doc, 40, 20, Affine::IDENTITY, &color).pixels, colored.pixels, "cached placeholders keep the same color");
}

#[test]
fn solo_plate_missing_pattern_keeps_its_placeholder_color() {
    assert_unavailable_pattern_color(false);
}

#[test]
fn solo_plate_cyclic_pattern_keeps_its_placeholder_color() {
    assert_unavailable_pattern_color(true);
}

#[test]
fn solo_plate_nested_screen_multiply_guides_leave_ink_unchanged() {
    for filtered in [false, true] {
        let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
        let layer = Some(doc.layers[0].id);
        let art = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
            Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        doc.insert(layer, 0, art).unwrap();
        let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(guide)]);
        inner.blend = vectorcraft_color::BlendMode::Multiply;
        if filtered {
            inner.appearance.effects.push(vectorcraft_doc::Effect {
                id: "blur.gaussian".into(),
                params: serde_json::json!({"radius": 0.1}),
                visible: true,
            });
        }
        let mut outer = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
        outer.blend = vectorcraft_color::BlendMode::Screen;
        outer.isolate = true;
        let id = outer.id;
        doc.insert(layer, 1, outer).unwrap();
        let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
        let mut renderer = Renderer::new();
        let baseline = renderer.render(&doc, 40, 20, Affine::IDENTITY, &RenderOptions { hidden: [id].into_iter().collect(), ..opts.clone() });
        for _ in 0..2 {
            let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
            assert_eq!(shown.pixels, baseline.pixels, "the outer Screen group leaves Cyan unchanged");
        }
        renderer = Renderer::new();
        for blend in [vectorcraft_color::BlendMode::Multiply, vectorcraft_color::BlendMode::Screen] {
            doc.node_mut(id).unwrap().blend = blend;
            let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
            let fresh = Renderer::new().render(&doc, 40, 20, Affine::IDENTITY, &opts);
            assert!(shown.pixels == fresh.pixels, "changing the outer blend invalidates reference rasters");
        }
        let red = RenderOptions { guide: ([255, 0, 0], false), ..opts };
        assert_ne!(renderer.render(&doc, 40, 20, Affine::IDENTITY, &red).pixels, baseline.pixels, "a colored guide still contributes");
    }
}

#[test]
fn solo_plate_filtered_brush_guides_keep_cache_passes_apart() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    let mut doc = Document::new_with_mode(80.0, 40.0, vectorcraft_doc::ColorMode::Cmyk);
    let mut art = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    if let NodeKind::Path { guide, .. } = &mut art.kind {
        *guide = true;
    }
    vectorcraft_brush::store(
        &mut doc,
        &[Brush { name: "Guides".into(), kind: BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }) }],
    );
    let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
    appearance.stroke_mut().unwrap().brush = Some("Guides".into());
    let stroke = Node::path(doc.alloc_id(), shapes::line((15.0, 20.0).into(), (65.0, 20.0).into()), appearance);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(stroke)]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true });
    let id = group.id;
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    let first = renderer.render(&doc, 80, 40, Affine::IDENTITY, &opts);
    assert!(first.pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 100), "the generated guides draw");
    assert!(first.pixels.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]), "guide-only art must not invent Cyan coverage");
    assert_eq!(renderer.render(&doc, 80, 40, Affine::IDENTITY, &opts).pixels, first.pixels, "a warm cache keeps marks neutral");
    let hidden = RenderOptions { hidden: [id].into_iter().collect(), ..opts.clone() };
    assert!(
        renderer.render(&doc, 80, 40, Affine::IDENTITY, &hidden).pixels.as_chunks::<4>().0.iter().all(|p| p == &[255; 4]),
        "hidden brush art leaves no mark"
    );
    assert_eq!(renderer.render(&doc, 80, 40, Affine::IDENTITY, &opts).pixels, first.pixels, "a hidden frame does not poison the cache");
    let white = RenderOptions { guide: ([255; 3], false), ..opts.clone() };
    assert!(
        renderer.render(&doc, 80, 40, Affine::IDENTITY, &white).pixels.as_chunks::<4>().0.iter().all(|p| p == &[255; 4]),
        "white guides add no ink"
    );
    vectorcraft_brush::store(&mut doc, &[]);
    assert!(
        renderer.render(&doc, 80, 40, Affine::IDENTITY, &opts).pixels.as_chunks::<4>().0.iter().all(|p| p == &[255; 4]),
        "an unavailable brush falls back without inventing Cyan"
    );
}

/// A dynamic symbol instance paints an object of its symbol with a pattern, or paints a brushed
/// stroke, that draws marks: in the raster of an effect around the instance they keep their color.
#[test]
fn solo_plate_marks_in_the_paints_of_a_dynamic_instance_keep_their_color() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{Effect, Symbol, SymbolOverride};
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let fill = |name: &str| SymbolOverride { fill: Some(pattern_paint(name)), ..Default::default() };
    let stroke = |paint: Paint| SymbolOverride { stroke: Some(paint), ..Default::default() };
    let cases = [
        ("fill with a missing pattern", fill("Missing")),
        ("fill of the whole art", fill("Missing")),
        ("fill with a marked pattern", fill("Marked")),
        ("stroke", stroke(pattern_paint("Missing"))),
        ("character fill", fill("Missing")),
        ("character stroke", stroke(pattern_paint("Missing"))),
        ("brushed stroke", stroke(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)))),
    ];
    for (case, change) in cases {
        let mut doc = cyan_page_with_marked_pattern((80.0, 40.0), (20, 20));
        // Only the marks can leave anything on the Cyan plate.
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().clear();
        let part = if case.starts_with("character") {
            let style = CharStyle { size: 40.0, fill: white.clone(), ..Default::default() };
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 34.0), "H", style))))
        } else if case == "brushed stroke" {
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), Appearance::default());
            if let NodeKind::Path { guide, .. } = &mut art.kind {
                *guide = true;
            }
            let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Guides".into(), kind }]);
            let mut appearance = Appearance::basic(Paint::None, Paint::None, 1.0);
            appearance.stroke_mut().unwrap().brush = Some("Guides".into());
            Node::path(doc.alloc_id(), shapes::line((15.0, 20.0).into(), (65.0, 20.0).into()), appearance)
        } else {
            let rect = shapes::rectangle(Rect::new(10.0, 10.0, 70.0, 30.0));
            Node::path(doc.alloc_id(), rect, Appearance::basic(white.clone(), Paint::None, 8.0))
        };
        let (art, path) = if case == "fill of the whole art" {
            (part, vec![])
        } else {
            let rect = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 40.0));
            let card = Node::path(doc.alloc_id(), rect, Appearance::basic(white.clone(), Paint::None, 0.0));
            (Node::group(doc.alloc_id(), vec![Arc::new(card), Arc::new(part)]), vec![1])
        };
        doc.symbols.push(Symbol { dynamic: true, name: "Card".into(), art: Arc::new(art) });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides.push(SymbolOverride { path, ..change });
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
        group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 0.1}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let opts = RenderOptions {
            artboards: true,
            color_single_plate: true,
            mark_undecoded_images: true,
            guide: ([0; 3], false),
            ..separations(&["Cyan"])
        };
        let mut renderer = Renderer::new();
        for frame in ["first", "cached"] {
            let shown = renderer.render(&doc, 80, 40, Affine::IDENTITY, &opts);
            let pixels = shown.pixels.as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p[0] < 220), "{case}: the marks show in the {frame} frame");
            for &[r, g, b, _] in pixels {
                let tint = r.max(g).max(b) - r.min(g).min(b);
                assert!(tint <= 4, "{case}: the marks take no ink color in the {frame} frame: {r}, {g}, {b}");
            }
        }
    }
}

#[test]
fn solo_plate_inner_screen_guides_leave_group_artwork_unchanged() {
    let mut doc = Document::new_with_mode(40.0, 20.0, vectorcraft_doc::ColorMode::Cmyk);
    let layer = Some(doc.layers[0].id);
    let make_art = |id| {
        Node::path(
            id,
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
            Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
        )
    };
    let backdrop = make_art(doc.alloc_id());
    doc.insert(layer, 0, backdrop).unwrap();
    let art = make_art(doc.alloc_id());
    let mut guide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(5.5, 4.5, 23.5, 15.5)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let id = guide.id;
    let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(art), Arc::new(guide)]);
    inner.blend = vectorcraft_color::BlendMode::Screen;
    inner.isolate = true;
    let mut outer = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
    outer.blend = vectorcraft_color::BlendMode::Multiply;
    outer.isolate = true;
    doc.insert(layer, 1, outer).unwrap();
    let opts = RenderOptions { artboards: true, color_single_plate: true, guide: ([0; 3], false), ..separations(&["Cyan"]) };
    let mut renderer = Renderer::new();
    let baseline = renderer.render(&doc, 40, 20, Affine::IDENTITY, &RenderOptions { hidden: [id].into_iter().collect(), ..opts.clone() });
    let shown = renderer.render(&doc, 40, 20, Affine::IDENTITY, &opts);
    assert!(shown.pixels == baseline.pixels, "inner Screen preserves the artwork under its black guide");
}

#[test]
fn opaque_tint_keeps_its_captured_conversion_until_sampling() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let conversions = [cms::SRGB, cms::PROPHOTO_RGB].map(|rgb| Arc::new(Cms::new(&ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap()));
    let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), Some(Paint::solid(Color::BLACK)));
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let sample = vello_cpu::color::PremulRgba8 { r: 128, g: 128, b: 128, a: 255 };
    let source = vello_cpu::Pixmap::from_parts(vec![sample], 1, 1);
    let (tint, expected) = cms::with_active(conversions[0].clone(), || {
        let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
        let expected = crate::images::colorized(&source, tint.clone());
        (tint, expected)
    });
    cms::with_active(conversions[1].clone(), || {
        let shown = crate::images::colorized(&source, tint);
        assert_eq!(shown.data(), expected.data(), "sampling retains the conversion captured with the key");
        let current = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
        assert_ne!(shown.data(), crate::images::colorized(&source, current).data(), "the two conversions have different midtones");
        d.node_mut(id).unwrap().extras_mut().colorize = None;
        assert!(crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).is_none());
    });
}

#[test]
fn opaque_tint_table_scans_retain_a_useful_resident_set() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    cms::with_active(Arc::new(Cms::new(&ColorSettings::default()).unwrap()), || {
        let d = Document::new(20.0, 20.0);
        let proof = separations(&["Cyan"]).proof.unwrap();
        let paints: Vec<_> = (0..65).map(|i| Paint::solid(Color::cmyk(i as f32 / 64.0, 0.0, 0.0, 0.0))).collect();
        let mut first = Vec::new();
        for paint in &paints {
            first.push(proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap());
        }
        for _ in 0..3 {
            proof::OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            for (paint, expected) in paints.iter().zip(&first) {
                let shown = proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
                assert_eq!(*shown, **expected);
            }
            assert!(proof::OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get) <= 1, "a repeated scan retains 64 useful tables");
        }
        assert!(proof::opaque_tint_table(&d, &Paint::None, &proof, crate::ink::Ink::Display).is_none());
    });
}

#[test]
fn opaque_tint_decode_reduction_converts_samples_before_averaging() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    cms::with_active(Arc::new(Cms::new(&ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap()), || {
        let color = Color::cmyk(0.5, 0.0, 0.0, 0.5);
        for alpha in [255, 128, 0] {
            let raw: Vec<_> = (0..800 * 800).flat_map(|i| [if i % 2 == 0 { 0 } else { 255 }, alpha]).collect();
            let image =
                craft_image_codecs::Image::from_raw(800, 800, craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, raw)
                    .unwrap();
            let bytes = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &Default::default()).unwrap();
            let mut d = doc_of(ImageBlob::png(bytes.clone()), Some(Paint::solid(color)), (800, 800), 1.0);
            let id = d.layers[0].children().unwrap()[1].id;
            d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
            let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
            struct Restore;
            impl Drop for Restore {
                fn drop(&mut self) {
                    crate::paint::TEST_ALLOWANCE.with(|v| v.set(None));
                }
            }
            let _restore = Restore;
            crate::paint::TEST_ALLOWANCE.with(|v| v.set(Some(800 * 800)));
            let refused = crate::paint::with_decode_room(0, || crate::paint::decode_reduced_tinted(&bytes, &tint, None));
            assert_eq!(refused.err(), Some(crate::paint::Undecoded::NoRoom));
            let pm = crate::paint::decode_reduced_tinted(&bytes, &tint, None).unwrap();
            assert!(pm.width() < 800 && pm.height() < 800, "the decode allowance still reduces the image");
            let endpoint = color.to_rgb();
            let want = endpoint.map(|v| ((v + 1.0) * f32::from(alpha) / 2.0).round() as u8);
            let px = pm.data()[pm.data().len() / 2];
            assert!(
                near([px.r, px.g, px.b, px.a], [want[0], want[1], want[2], alpha], 1),
                "tinted source samples must be averaged: {px:?} vs {want:?}"
            );
            let failures = crate::paint::decode_failures();
            assert!(crate::paint::decode_reduced_tinted(&[1, 2, 3], &tint, None).is_err());
            assert!(crate::paint::decode_failures() > failures, "failed decode is reported");
            let opts = RenderOptions { background: None, smooth_images: false, ..Default::default() };
            let shown = Renderer::new().render(&d, 40, 20, Affine::scale(1.0 / 30.0), &opts);
            for stacked in [false, true] {
                // GUARDS: shared tinted pixels skipped decoded-size bookkeeping for a new blob.
                let mut copy = d.clone();
                if stacked {
                    let mut duplicate = copy.node(id).unwrap().clone();
                    duplicate.id = copy.alloc_id();
                    copy.insert(Some(copy.layers[0].id), 2, duplicate).unwrap();
                }
                copy.images.insert("pic".into(), ImageBlob::png(bytes.clone()));
                let blob = &copy.images["pic"];
                assert!(crate::images::blob_id(blob).size.is_none(), "the independent allocation has no decoded size");
                let attempts = crate::paint::image_decodes();
                let mut renderer = Renderer::new();
                let view = Affine::scale(1.0 / 30.0);
                let warm = renderer.render(&copy, 40, 20, view, &opts);
                assert_eq!(crate::paint::image_decodes(), attempts, "the independent copy reuses tinted pixels");
                assert_eq!(crate::images::blob_id(blob).size, Some((pm.width(), pm.height())), "a cache hit records its decoded dimensions");
                let kept = renderer.render(&copy, 40, 20, view, &RenderOptions { kept_images_only: true, ..opts.clone() });
                assert_eq!(kept.pixel(10, 10), warm.pixel(10, 10), "retained rendering finds the independent copy, stacked {stacked}, alpha {alpha}");
            }
            if alpha == 255 {
                assert!(near(shown.pixel(10, 10), [want[0], want[1], want[2], alpha], 2), "the renderer uses converted reduced pixels");
                let mut duplicate = d.node(id).unwrap().clone();
                duplicate.id = d.alloc_id();
                d.insert(Some(d.layers[0].id), 2, duplicate).unwrap();
                let stacked = Renderer::new().render(&d, 40, 20, Affine::scale(1.0 / 30.0), &opts);
                assert!(near(stacked.pixel(10, 10), shown.pixel(10, 10), 2), "reduced stack samples are not tinted twice");
                let mut corrupt = bytes.clone();
                let at = corrupt.windows(4).position(|v| v == b"IDAT").unwrap() + 4;
                corrupt[at] = 0;
                let bad = ImageBlob::png(corrupt);
                assert!(crate::paint::reduced_size(&bad.bytes).is_some(), "the corrupt source retains its reducible header");
                d.images.insert("pic".into(), bad);
                let mut renderer = Renderer::new();
                let marked = RenderOptions { mark_undecoded_images: true, ..opts.clone() };
                let failed = renderer.render(&d, 40, 20, Affine::scale(1.0 / 30.0), &marked);
                let attempts = crate::paint::image_decodes();
                renderer.render(&d, 40, 20, Affine::scale(1.0 / 30.0), &marked);
                assert_eq!(crate::paint::image_decodes(), attempts, "an unreadable reduced source is not decoded each frame");
                d.images.insert("pic".into(), ImageBlob::png(bytes.clone()));
                let repaired = renderer.render(&d, 40, 20, Affine::scale(1.0 / 30.0), &marked);
                assert_ne!(failed.pixel(10, 10), repaired.pixel(10, 10));
                assert!(near(repaired.pixel(10, 10), shown.pixel(10, 10), 2), "repair recovers the converted source samples");
            }
        }
    });
}

#[test]
fn opaque_symbol_images_in_pattern_tiles_follow_selected_plates() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(0)), None);
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), global: true, spot: true });
    let id = d.layers[0].children().unwrap()[1].id;
    let mut image = d.node(id).unwrap().clone();
    image.extras_mut().colorize = Some(Box::new(Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some("Ink".into()), tint: 1.0 }));
    image.extras_mut().colorize_opaque = true;
    d.symbols.push(vectorcraft_doc::Symbol { name: "Image".into(), dynamic: false, art: Arc::new(image) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Image".into(), xf: Affine::IDENTITY });
    let mut pattern = PatternDef::new("Image tiles", vec![Arc::new(instance)]);
    pattern.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    d.patterns.push(pattern);
    *d.node_mut(id).unwrap() =
        Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), Appearance::basic(pattern_paint("Image tiles"), Paint::None, 0.0));
    let mut r = Renderer::new();
    for plate in ["Cyan", "Ink", "Cyan"] {
        let shown = r.render(&d, 40, 20, Affine::IDENTITY, &separations(&[plate]));
        if plate == "Cyan" {
            assert_eq!(shown.pixel(10, 10), [255; 4], "hidden spot ink contributes no process color");
        } else {
            assert!(shown.pixel(10, 10)[0] < 20, "the visible spot plate paints its coverage");
        }
    }
    let good = d.images.insert("pic".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
    let opts = RenderOptions { mark_undecoded_images: true, ..separations(&["Ink"]) };
    let failed = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    d.images.insert("pic".into(), good);
    let repaired = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    assert_ne!(failed, repaired, "failed pattern pixels cannot remain after the source is repaired");
}

#[test]
fn separation_masks_resolve_original_symbol_colors() {
    let mut d = Document::new(40.0, 20.0);
    let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Mask".into(), dynamic: false, art: Arc::new(art) });
    let mask = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mask".into(), xf: Affine::IDENTITY });
    let mut owner = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let id = owner.id;
    owner.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
    d.insert(Some(d.layers[0].id), 0, owner).unwrap();
    let opts = RenderOptions { mask_view: Some(id), ..Default::default() };
    let mut r = Renderer::new();
    let expected = r.render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
    assert!(expected[0] < 250, "cyan has less luminance than white");
    for plates in [&["Black"][..], &["Cyan"], &["Black"]] {
        let shown = r.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { proof: separations(plates).proof, ..opts.clone() });
        assert_eq!(shown.pixel(10, 10), expected, "the mask resolves unseparated symbol art");
    }
    d.symbols.clear();
    let missing = r.render(&d, 40, 20, Affine::IDENTITY, &RenderOptions { proof: separations(&["Black"]).proof, ..opts.clone() });
    assert_ne!(missing.pixel(10, 10), expected, "missing symbols must not reuse old mask pixels");
}

#[test]
fn opaque_tint_borrowed_regions_preserve_edges_and_reject_invalid_bounds() {
    let mut d = doc(ImageBlob::new("image/tiff", gray_pixel_tiff(128)), Some(Paint::solid(Color::cmyk(0.5, 0.0, 0.0, 0.5))));
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
    let data = (0..35)
        .map(|i| {
            let g = (i * 7) as u8;
            vello_cpu::color::PremulRgba8 { r: g, g, b: g, a: 255 }
        })
        .collect();
    let pm = Arc::new(vello_cpu::Pixmap::from_parts(data, 7, 5));
    for region in [(0, 0, 7, 5), (2, 2, 5, 3), (6, 4, 1, 1)] {
        let (x, y, w, h) = region;
        let copied = Arc::new(crate::images::crop(&pm, x, y, w, h).unwrap());
        let expected = crate::images::stacked(&[copied], std::slice::from_ref(&tint), 2).unwrap();
        let borrowed = crate::images::stacked_region(std::slice::from_ref(&pm), std::slice::from_ref(&tint), 2, region).unwrap();
        assert_eq!(borrowed[0].data(), expected[0].data(), "odd edge blocks keep the same samples");
    }
    for region in [(0, 0, 0, 1), (0, 0, 1, 0), (7, 0, 1, 1), (0, 5, 1, 1), (u32::MAX, 0, 2, 1)] {
        assert!(crate::images::stacked_region(std::slice::from_ref(&pm), std::slice::from_ref(&tint), 2, region).is_none());
    }
}

#[test]
fn opaque_tint_table_scans_adapt_when_some_paints_stay_warm() {
    // GUARDS: a hit on one retained tint must not keep unrelated stale tables alive.
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    for retained in [1, 32, 63] {
        cms::with_active(Arc::new(Cms::new(&ColorSettings::default()).unwrap()), || {
            let d = Document::new(20.0, 20.0);
            let proof = separations(&["Cyan"]).proof.unwrap();
            let paints: Vec<_> = (0..128).map(|i| Paint::solid(Color::cmyk(i as f32 / 128.0, 0.0, 0.0, 0.0))).collect();
            let mut original = Vec::new();
            for paint in &paints[..64] {
                original.push(proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap());
            }
            let changed: Vec<_> = paints[..retained].iter().chain(&paints[64..128 - retained]).collect();
            let expected: Vec<_> =
                changed.iter().map(|paint| proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap()).collect();
            // Even a hit between every miss must allow stale entries to age out.
            for _ in 0..65 {
                for (paint, expected) in changed.iter().zip(&expected) {
                    let kept = proof::opaque_tint_table(&d, &paints[0], &proof, crate::ink::Ink::Display).unwrap();
                    assert!(Arc::ptr_eq(&kept, &original[0]), "the retained tint stays resident");
                    let shown = proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
                    assert_eq!(*shown, **expected, "admission preserves the converted colors");
                }
            }
            proof::OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            for _ in 0..3 {
                for paint in &changed {
                    proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
                }
            }
            assert_eq!(proof::OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get), 0, "the changed working set warms with {retained} retained tints");
        });
    }
}

#[test]
fn opaque_tint_table_scans_adapt_after_proof_settings_change() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    cms::with_active(Arc::new(Cms::new(&ColorSettings::default()).unwrap()), || {
        let d = Document::new(20.0, 20.0);
        let paints: Vec<_> = (0..65).map(|i| Paint::solid(Color::cmyk(i as f32 / 64.0, 0.0, 0.0, 0.0))).collect();
        for plate in ["Cyan", "Black", "Cyan"] {
            let proof = separations(&[plate]).proof.unwrap();
            // One scan retires a stale full set, the next fills the new resident set.
            for _ in 0..2 {
                for paint in &paints {
                    proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
                }
            }
            proof::OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            for paint in &paints {
                proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
            }
            assert!(proof::OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get) <= 1, "changed proof settings acquire a useful warm set");
            assert!(proof::opaque_tint_table(&d, &Paint::None, &proof, crate::ink::Ink::Display).is_none());
            let paint = &paints[0];
            proof::OPAQUE_TABLE_BUILDS.with(|n| n.set(0));
            proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
            proof::opaque_tint_table(&d, paint, &proof, crate::ink::Ink::Display).unwrap();
            assert_eq!(proof::OPAQUE_TABLE_BUILDS.with(std::cell::Cell::get), 0, "unusable paint does not discard the resident set");
        }
    });
}

/// A gray PNG of `w` × `h` pixels.
fn gray_png_of(w: u32, h: u32, pixels: Vec<u8>) -> Vec<u8> {
    let mut png = vec![];
    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, pixels).unwrap())
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// How many pixels along row 10 of `out` (the image of [`doc`] over its green band) are neither
/// the blue ink nor the band: the in-between colors smoothing makes at the image's edge.
fn blended(out: &Rendered) -> usize {
    (0..40).filter(|x| !matches!(out.pixel(*x, 10), [0, 0, 255, 255] | [0, 255, 0, 255])).count()
}

/// A black-and-white image colorized by a fill (a 1-bit image mask) keeps hard pixels drawn
/// larger than its pixels, as PDF export asks viewers to: smoothing would show grey edges a
/// screen print can't hold. A colorized image with grey pixels, an image that isn't colorized,
/// and any image drawn without [`RenderOptions::hard_image_masks`] are still smoothed.
#[test]
fn a_black_and_white_colorized_image_keeps_hard_pixels() {
    let blue = Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    for (what, blob) in [("1-bit", ImageBlob::new("image/tiff", bilevel_tiff())), ("black and white gray", ImageBlob::new("image/png", gray_png()))] {
        for image_mips in [false, true] {
            let opts = RenderOptions { image_mips, ..Default::default() };
            let out = Renderer::new().render(&doc(blob.clone(), blue.clone()), 40, 20, Affine::IDENTITY, &opts);
            assert_eq!(blended(&out), 0, "{what}, mips {image_mips}: blue, then the band");
            // The canvas's quick fill, another renderer drawing only the pixels that frame kept,
            // draws them hard too.
            let kept = RenderOptions { kept_images_only: true, ..opts };
            let out = Renderer::new().render(&doc(blob.clone(), blue.clone()), 40, 20, Affine::IDENTITY, &kept);
            assert_eq!(blended(&out), 0, "{what}, mips {image_mips}, kept pixels: blue, then the band");
        }
    }
    // Without hard image masks (the import's page checks), smoothed as other images are.
    let opts = RenderOptions { hard_image_masks: false, ..Default::default() };
    let out = Renderer::new().render(&doc(ImageBlob::new("image/png", gray_png()), blue.clone()), 40, 20, Affine::IDENTITY, &opts);
    assert!(blended(&out) >= 4, "hard image masks off: smoothed");
    // Its grey pixel isn't the ink or the band drawn hard either: compared with it drawn nearest.
    let gray = ImageBlob::new("image/png", gray_png_of(2, 1, vec![64, 255]));
    let out = Renderer::new().render(&doc(gray.clone(), blue.clone()), 40, 20, Affine::IDENTITY, &RenderOptions::default());
    let nearest = RenderOptions { smooth_images: false, ..Default::default() };
    let hard = Renderer::new().render(&doc(gray, blue), 40, 20, Affine::IDENTITY, &nearest);
    assert!((0..40).filter(|x| out.pixel(*x, 10) != hard.pixel(*x, 10)).count() >= 4, "a grey pixel: smoothed");
    let out = Renderer::new().render(&doc(ImageBlob::new("image/png", gray_png()), None), 40, 20, Affine::IDENTITY, &RenderOptions::default());
    assert!((0..40).filter(|x| (16..240).contains(&out.pixel(*x, 10)[0])).count() >= 4, "not colorized: smoothed");
}

/// Drawn far zoomed out with mips, a black-and-white colorized image is drawn from a mip, which
/// averages its pixels, as other images are: a fine dither shows as the tone it makes, not as
/// the few pixels a nearest sample would pick.
#[test]
fn a_black_and_white_colorized_image_reduced_draws_from_its_mip() {
    let checker = (0..64 * 64).map(|i| if (i % 64 + i / 64) % 2 == 0 { 0 } else { 255 }).collect();
    let blob = ImageBlob::new("image/png", gray_png_of(64, 64, checker));
    let d = doc_of(blob, Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))), (64, 64), 1.0);
    let opts = RenderOptions { image_mips: true, ..Default::default() };
    let out = Renderer::new().render(&d, 16, 16, Affine::scale(0.25), &opts);
    // Below the band: the ink at about half opacity over nothing.
    let px = out.pixel(8, 8);
    assert!(px[2] > 100 && (100..160).contains(&px[3]), "the ink at about half, got {px:?}");
}

/// A black-and-white colorized image drawn below its own resolution, even from its full pixels
/// (no mips), or squeezed below it one way only, is smoothed as before, as other images are: a
/// nearest sample would alias a fine dither. Drawn above its resolution it keeps hard pixels.
#[test]
fn a_black_and_white_colorized_image_reduced_from_its_full_pixels_is_smoothed() {
    let checker = (0..64 * 64).map(|i| if (i % 64 + i / 64) % 2 == 0 { 0 } else { 255 }).collect();
    let blob = ImageBlob::new("image/png", gray_png_of(64, 64, checker));
    let blue = Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let soft = RenderOptions { hard_image_masks: false, ..Default::default() };
    let draw = |view: Affine, opts: &RenderOptions| {
        let d = doc_of(blob.clone(), blue.clone(), (64, 64), 1.0);
        Renderer::new().render(&d, 40, 20, view, opts).pixels
    };
    for (what, view) in [
        ("reduced", Affine::scale(0.3)),
        ("squeezed one way", Affine::scale_non_uniform(4.0, 0.3)),
        ("reduced and rotated", Affine::rotate(0.5) * Affine::scale(0.4)),
    ] {
        assert_eq!(draw(view, &RenderOptions::default()), draw(view, &soft), "{what}: smoothed as before");
    }
    for (what, view) in [("enlarged", Affine::scale(3.0)), ("enlarged and rotated", Affine::rotate(0.5) * Affine::scale(3.0))] {
        assert_ne!(draw(view, &RenderOptions::default()), draw(view, &soft), "{what}: hard");
    }
}

/// Colorized images marked pixelated keep hard pixels magnified, a grey one too, and drawn reduced
/// they are drawn as images that aren't marked: from a mip or smoothed, so a dither shows its
/// tone, and stacked on their grid with the others of it. With hard image masks off (the import's
/// page checks) the mark changes nothing.
#[test]
fn a_colorized_image_marked_pixelated_draws_reduced_as_one_that_is_not() {
    let checker = |odd: usize, dark: u8| (0..64 * 64).map(|i| if (i % 64 + i / 64) % 2 == odd { dark } else { 255 }).collect::<Vec<u8>>();
    let two = |dark: u8, marked: bool| {
        let mut d = doc_of(ImageBlob::new("image/png", gray_png_of(64, 64, checker(0, dark))), Some(Paint::solid(Color::BLACK)), (64, 64), 1.0);
        // The other pixels of the grid in another ink: no gaps show between the two.
        d.images.insert("other".into(), ImageBlob::new("image/png", gray_png_of(64, 64, checker(1, dark))));
        let last = d.layers[0].children().unwrap().last().unwrap().clone();
        let NodeKind::Image(im) = &last.kind else { panic!("the image is on top") };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(ImageObject { key: "other".into(), ..(**im).clone() })));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        let other = d.insert(Some(d.layers[0].id), usize::MAX, n).unwrap();
        for id in [last.id, other] {
            d.node_mut(id).unwrap().extras_mut().pixelated = marked;
        }
        d
    };
    let draw = |dark: u8, marked: bool, view: Affine, opts: &RenderOptions| Renderer::new().render(&two(dark, marked), 40, 20, view, opts).pixels;
    for image_mips in [false, true] {
        let opts = RenderOptions { image_mips, ..Default::default() };
        for scale in [0.25, 0.6] {
            let view = Affine::scale(scale);
            assert!(draw(0, true, view, &opts) == draw(0, false, view, &opts), "reduced to {scale}, mips {image_mips}: as unmarked");
        }
        let (large, soft) = (Affine::scale(3.0), RenderOptions { hard_image_masks: false, ..opts.clone() });
        let nearest = RenderOptions { smooth_images: false, ..opts.clone() };
        assert!(draw(64, false, large, &opts) != draw(64, false, large, &nearest), "grey plates, not marked: smoothed");
        assert!(draw(64, true, large, &opts) == draw(64, true, large, &nearest), "grey plates, marked: hard");
        assert!(draw(64, true, large, &soft) == draw(64, false, large, &soft), "page checks: the mark changes nothing");
        assert!(draw(0, true, large, &soft) == draw(0, false, large, &soft), "page checks of stencils: the mark changes nothing");
    }
}

/// The pieces of a colorized image warped with Anti-Alias off keep hard pixels drawn reduced too:
/// each piece has its own scale, and some would be smoothed beside others that aren't.
#[test]
fn the_pieces_of_a_pixelated_colorized_warp_keep_hard_pixels_drawn_reduced() {
    let checker = (0..64 * 64).map(|i| if (i % 64 + i / 64) % 2 == 0 { 64 } else { 255 }).collect();
    let flat = doc_of(ImageBlob::new("image/png", gray_png_of(64, 64, checker)), Some(Paint::solid(Color::BLACK)), (64, 64), 1.0);
    let warped = |pixelated: bool, masked: bool| {
        let mut d = flat.clone();
        let n = d.layers[0].children().unwrap()[1].clone();
        let NodeKind::Image(im) = &n.kind else { panic!("the image is on top") };
        let pieces = vectorcraft_doc::live::mesh_warp_image(&n, im, &|p| p, 2, pixelated, masked);
        d.remove(n.id).unwrap();
        d.insert(Some(d.layers[0].id), 1, pieces).unwrap();
        d
    };
    let opts = RenderOptions::default();
    let nearest = RenderOptions { smooth_images: false, ..opts.clone() };
    let draw = |d: &Document, opts: &RenderOptions| Renderer::new().render(d, 40, 20, Affine::scale(0.6), opts).pixels;
    for masked in [false, true] {
        let (marked, plain) = (warped(true, masked), warped(false, masked));
        assert!(draw(&marked, &opts) == draw(&marked, &nearest), "masked {masked}: hard pixels");
        assert!(draw(&plain, &opts) != draw(&plain, &nearest), "masked {masked}: smoothed with Anti-Alias on");
    }
}

/// Whether an image is drawn magnified holds however much more one way is stretched than the
/// other: the smaller stretch decides.
#[test]
fn an_image_stretched_far_more_one_way_is_magnified_by_its_smaller_stretch() {
    use crate::images::magnified;
    assert!(magnified(Affine::scale_non_uniform(1e9, 2.0)));
    assert!(magnified(Affine::rotate(0.3) * Affine::scale_non_uniform(2.0, 1e9)));
    assert!(!magnified(Affine::scale_non_uniform(1e9, 0.5)));
    assert!(magnified(Affine::scale(1.0)) && !magnified(Affine::scale(0.99)) && !magnified(Affine::scale(0.0)));
}

/// An opaque colorized image (an image in one ink, as PDF import opens a Separation image) is not
/// a mask: black and white and drawn magnified, it is still smoothed, as PDF export lets viewers
/// smooth it.
#[test]
fn an_opaque_black_and_white_colorized_image_is_smoothed() {
    let mut d = doc(ImageBlob::new("image/tiff", bilevel_tiff()), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
    let soft = RenderOptions { hard_image_masks: false, ..Default::default() };
    let nearest = RenderOptions { smooth_images: false, ..Default::default() };
    let draw = |opts: &RenderOptions| Renderer::new().render(&d, 40, 20, Affine::IDENTITY, opts).pixels;
    assert_eq!(draw(&RenderOptions::default()), draw(&soft), "smoothed as other images are");
    assert_ne!(draw(&RenderOptions::default()), draw(&nearest), "not drawn hard");
}

/// Flatten Transparency with Preserve Overprints makes a stencil opaque for printing, keeping its
/// normal canvas behavior. A binary stencil should also retain the same magnified ink coverage
/// in Overprint Preview and on each separate plate.
#[test]
fn a_flattened_overprinting_stencil_keeps_hard_pixels_in_print_previews() {
    let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let mut original = doc(ImageBlob::new("image/png", gray_png()), Some(Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 }));
    original.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    original.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
    let children = original.layers[0].children().unwrap();
    let (band, id) = (children[0].id, children[1].id);
    original.node_mut(band).unwrap().appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0).into();
    original.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
    let mut flattened = original.clone();
    {
        let mut e = flattened.node_mut(id).unwrap().extras_mut();
        (e.colorize_opaque, e.colorize_clear_on_screen) = (true, true);
    }
    let draw = |doc: &Document, opts: &RenderOptions| Renderer::new().render(doc, 40, 20, Affine::IDENTITY, opts).pixels;
    for (label, opts) in [
        ("screen", RenderOptions::default()),
        ("overprint", RenderOptions { overprint_preview: true, ..Default::default() }),
        ("spot", RenderOptions { smooth_images: true, ..separations(&["Ink"]) }),
        ("cyan", RenderOptions { smooth_images: true, ..separations(&["Cyan"]) }),
    ] {
        for image_mips in [false, true] {
            let opts = RenderOptions { image_mips, ..opts.clone() };
            let expected = draw(&original, &opts);
            assert!(draw(&flattened, &opts) == expected, "{label}, mips {image_mips}: ink coverage must match");
            let kept = RenderOptions { kept_images_only: true, ..opts };
            assert!(draw(&flattened, &kept) == expected, "{label}, mips {image_mips}: kept pixels retain hard coverage");
        }
    }
    let soft = RenderOptions { overprint_preview: true, hard_image_masks: false, ..Default::default() };
    let ordinary = RenderOptions { overprint_preview: true, ..Default::default() };
    let reduced = |opts: &RenderOptions| Renderer::new().render(&flattened, 40, 20, Affine::scale_non_uniform(1.0, 0.03), opts).pixels;
    assert_eq!(reduced(&ordinary), reduced(&soft), "reduced coverage still uses smoothing");
    let mut exported = flattened.clone();
    exported.node_mut(id).unwrap().extras_mut().colorize_clear_on_screen = false;
    let export = RenderOptions { skip_templates: true, ..ordinary };
    assert_eq!(draw(&flattened, &export), draw(&exported, &export), "ordinary raster exports keep their sampling");
}

/// Neither fractional source darkness nor partially opaque paper sources should take binary
/// filtering, even if the black-and-white classification for the clear mask was already cached.
#[test]
fn a_flattened_stencil_with_partial_coverage_still_smooths() {
    let ink = Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let gray_alpha = |alpha| {
        let mut bytes = vec![];
        image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 255, alpha])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        bytes
    };
    let opts = RenderOptions { overprint_preview: true, ..Default::default() };
    let nearest = RenderOptions { smooth_images: false, ..opts.clone() };
    let draw = |doc: &Document, opts: &RenderOptions| Renderer::new().render(doc, 40, 20, Affine::IDENTITY, opts).pixels;
    for (label, bytes) in [("gray", gray_png_of(2, 1, vec![64, 255])), ("partial paper alpha", gray_alpha(96)), ("clear paper alpha", gray_alpha(0))]
    {
        let mut d = doc(ImageBlob::new("image/png", bytes), ink.clone());
        let id = d.layers[0].children().unwrap()[1].id;
        d.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
        // Warm the clear mask's classification first. A partially transparent white pixel is
        // binary as a clear mask, but only partly covers paper when the image is opaque.
        let _ = draw(&d, &opts);
        d.node_mut(id).unwrap().extras_mut().colorize_opaque = true;
        let ordinary = draw(&d, &opts);
        assert!(ordinary != draw(&d, &nearest), "{label}: ordinary opaque image is smoothed");
        d.node_mut(id).unwrap().extras_mut().colorize_clear_on_screen = true;
        assert!(draw(&d, &opts) == ordinary, "{label}: the marker does not make partial coverage binary");
        let kept = RenderOptions { kept_images_only: true, ..opts.clone() };
        assert!(draw(&d, &kept) == ordinary, "{label}: the kept classification is also correct");
    }
}

/// A black-and-white colorized image stacked on one pixel grid with a grey one (the plates of a
/// separation, one with tints) follows the stack's rule: a stack with a grey image is smoothed,
/// so the black-and-white plate is too.
#[test]
fn a_black_and_white_plate_in_a_stack_with_a_grey_one_is_smoothed() {
    let mut d = doc(ImageBlob::new("image/png", gray_png_of(2, 1, vec![128, 255])), Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let layer = Some(d.layers[0].id);
    d.images.insert("plate".into(), ImageBlob::new("image/tiff", bilevel_tiff()));
    let im =
        ImageObject { key: "plate".into(), width: 2, height: 1, xf: Affine::scale(20.0), link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    d.insert(layer, 2, n).unwrap();
    let soft = RenderOptions { hard_image_masks: false, ..Default::default() };
    let draw = |opts: &RenderOptions| Renderer::new().render(&d, 40, 20, Affine::IDENTITY, opts).pixels;
    assert_eq!(draw(&RenderOptions::default()), draw(&soft), "smoothed with its stack");
    // Drawn alone, the same plate keeps hard pixels.
    let alone = doc(ImageBlob::new("image/tiff", bilevel_tiff()), Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    assert_eq!(blended(&Renderer::new().render(&alone, 40, 20, Affine::IDENTITY, &RenderOptions::default())), 0);
}

/// A `w` × `h` gray wave of crests about 60 px apart, black and white with `bilevel`.
fn wave(w: u32, h: u32, bilevel: bool) -> Vec<u8> {
    let at = |x: u32, y: u32| 127.5 + 127.5 * (f64::from(x) / 9.0).sin() * (f64::from(y) / 11.0).cos();
    let shade = |v: f64| if bilevel { if v < 127.5 { 0 } else { 255 } } else { v as u8 };
    (0..w * h).map(|i| shade(at(i % w, i / w))).collect()
}

/// How a test bends an image: 8 × 8 cells through `map`, as masked and as pixelated pieces when asked.
#[derive(Clone, Copy)]
struct Bend {
    map: fn(craft_geom::Point) -> craft_geom::Point,
    masked: bool,
    pixelated: bool,
}

/// `pic` (`w` × `h` pixels, a quarter of a point each, from (-150, -120)) bent by `bend` on a
/// page of 300 × 300 pt, colorized with black when `colorize` says so: `Some(true)` makes it opaque.
fn bent(pic: image::DynamicImage, bend: Bend, colorize: Option<bool>) -> Document {
    let (width, height) = (pic.width(), pic.height());
    let mut png = Vec::new();
    pic.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut d = Document::new(300.0, 300.0);
    d.images.insert("pic".into(), ImageBlob::png(png));
    let xf = Affine::translate((-150.0, -120.0)) * Affine::scale(0.25);
    let im = ImageObject { key: "pic".into(), width, height, xf, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    if let Some(opaque) = colorize {
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
        n.extras_mut().colorize_opaque = opaque;
    }
    let pieces = vectorcraft_doc::live::mesh_warp_image(&n, &im, &bend.map, 8, bend.pixelated, bend.masked);
    d.insert(Some(d.layers[0].id), 0, pieces).unwrap();
    d
}

/// How many pixels of `a` are more than 4 off `b`'s in some channel.
fn unlike(a: &Rendered, b: impl Fn(u32, u32) -> [u8; 4]) -> usize {
    let near = |x, y| near(a.pixel(x, y), b(x, y), 4);
    (0..a.height).flat_map(|y| (0..a.width).map(move |x| (x, y))).filter(|&(x, y)| !near(x, y)).count()
}

/// The most pixels of a page that may be [`unlike`]: a sample on the edge of a 1-bit pixel can fall
/// to either side. A seam or a shifted piece is many more.
const ON_EDGES: usize = 20;

/// A colorized image an envelope bends, partly off the page, holds no more pixels for all its
/// pieces than a few times the image's own, and looks as the same image saved in its colors does.
#[test]
fn the_pieces_of_a_bent_colorized_image_hold_only_their_own_pixels() {
    // GUARDS: each piece of a bent image held a copy of all the image's pixels in view until the
    // frame was painted, gigabytes for a large texture.
    use crate::images::WINDOW_PIXELS;
    use craft_geom::Point;
    let (w, h) = (2500, 2100);
    let arc: fn(Point) -> Point = |p| Point::new(p.x, p.y + (p.x - 150.0).powi(2) / 2000.0);
    let turned: fn(Point) -> Point = |p| Affine::rotate_about(0.6, (150.0, 150.0)) * Point::new(300.0 - p.x, p.y + p.x * p.x / 3000.0);
    let edges: fn(Point) -> Point = |p| Point::new(p.x + 200.0, p.y + 150.0 + p.x * p.x / 3000.0);
    let zoomed = Affine::translate((-700.3, -420.7)) * Affine::scale(9.0);
    let cases = [
        // (what, bend, masked, black and white, opaque, view, mips, supersampled)
        ("export", arc, false, false, false, Affine::IDENTITY, false, false),
        ("edges on the page", edges, false, false, false, Affine::IDENTITY, false, false),
        ("masked pieces", arc, true, false, false, Affine::IDENTITY, false, false),
        ("turned and mirrored", turned, false, false, false, Affine::IDENTITY, false, false),
        ("supersampled", arc, false, false, false, Affine::IDENTITY, false, true),
        ("opaque", turned, false, false, true, Affine::IDENTITY, false, false),
        ("canvas, shrunk", arc, false, false, false, Affine::scale(1.9), true, false),
        ("canvas, shrunk and opaque", arc, false, false, true, Affine::scale(1.9), true, false),
        ("canvas, zoomed in on 1-bit pixels", turned, false, true, false, zoomed, true, false),
    ];
    for (what, map, masked, bilevel, opaque, view, image_mips, supersample) in cases {
        let gray = wave(w, h, bilevel);
        // Black where the image is dark, clear or white where it is light.
        let shown = gray.iter().flat_map(|&g| if opaque { [g, g, g, 255] } else { [0, 0, 0, 255 - g] }).collect();
        let (gray, shown) = (image::GrayImage::from_raw(w, h, gray).unwrap(), image::RgbaImage::from_raw(w, h, shown).unwrap());
        let bend = Bend { map, masked, pixelated: false };
        let d = bent(gray.into(), bend, Some(opaque));
        // 1-bit pixels drawn larger keep hard edges, as an image without smoothing does.
        let reference = bent(shown.into(), Bend { pixelated: bilevel, ..bend }, None);
        let opts = RenderOptions { image_mips, supersample, hard_image_masks: true, ..Default::default() };
        WINDOW_PIXELS.with(|n| n.set(0));
        let r = Renderer::new().render(&d, 300, 300, view, &opts);
        let held = WINDOW_PIXELS.with(std::cell::Cell::get);
        assert!(held > 0, "{what}: drawn from tiles");
        assert!(held < 3 * (w * h) as usize, "{what}: {held} pixels");
        let want = Renderer::new().render(&reference, 300, 300, view, &opts);
        let off = unlike(&r, |x, y| want.pixel(x, y));
        assert!(off < ON_EDGES, "{what}: {off} pixels differ");
    }
}

/// The inks of a bent image in a CMYK document are made only under its pieces too: what shows
/// looks as it does with all of the image in view.
#[test]
fn the_pieces_of_a_bent_image_on_ink_planes_hold_only_their_own_pixels() {
    // GUARDS: an image separated into inks took the same copy of the view for each piece.
    use crate::images::WINDOW_PIXELS;
    let (w, h) = (2500, 2100);
    let pixels = wave(w, h, false).iter().flat_map(|&g| [g, 255 - g, 90]).collect();
    let bend = Bend { map: |p| craft_geom::Point::new(p.x, p.y + p.x / 9.0), masked: false, pixelated: false };
    let mut d = bent(image::RgbImage::from_raw(w, h, pixels).unwrap().into(), bend, None);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let opts = separations(&["Cyan", "Magenta"]);
    WINDOW_PIXELS.with(|n| n.set(0));
    let r = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &opts);
    let held = WINDOW_PIXELS.with(std::cell::Cell::get);
    assert!(held > 0, "drawn from tiles");
    assert!(held < 3 * (w * h) as usize, "{held} pixels");
    WINDOW_PIXELS.with(|n| n.set(0));
    let all = Renderer::new().render(&d, 640, 640, Affine::translate((160.0, 150.0)), &opts);
    assert_eq!(WINDOW_PIXELS.with(std::cell::Cell::get), 0, "all in view: drawn whole");
    let off = unlike(&r, |x, y| all.pixel(x + 160, y + 150));
    assert!(off < ON_EDGES, "{off} pixels differ");
}

/// Pieces flattened or shrunk to a few pixels across share the whole image, since a pixel of the page
/// reaches over many of them.
#[test]
fn tiny_pieces_of_a_bent_image_share_its_pixels() {
    // GUARDS: each tiny piece held a copy of the image's pixels in view.
    use crate::images::WINDOW_PIXELS;
    use craft_geom::Point;
    let (w, h) = (2500, 2100);
    let flat: fn(Point) -> Point = |p| Point::new(p.x, 150.3 + p.y * 0.005);
    let tiny: fn(Point) -> Point = |p| Point::new(p.x * 0.03 - 6.0, p.y * 0.03 + 150.0);
    for (what, map) in [("flat", flat), ("tiny", tiny)] {
        let gray = wave(w, h, false);
        let shown = gray.iter().flat_map(|&g| [0, 0, 0, 255 - g]).collect();
        let bend = Bend { map, masked: false, pixelated: false };
        let d = bent(image::GrayImage::from_raw(w, h, gray).unwrap().into(), bend, Some(false));
        let reference = bent(image::RgbaImage::from_raw(w, h, shown).unwrap().into(), bend, None);
        WINDOW_PIXELS.with(|n| n.set(0));
        let r = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(WINDOW_PIXELS.with(std::cell::Cell::get), 0, "{what}");
        let want = Renderer::new().render(&reference, 300, 300, Affine::IDENTITY, &RenderOptions::default());
        let off = unlike(&r, |x, y| want.pixel(x, y));
        assert!(off < ON_EDGES, "{what}: {off} pixels differ");
        let page = r.pixel(299, 0);
        assert!(unlike(&r, |_, _| page) > ON_EDGES, "{what}: the image shows");
    }
}

/// A bent image of 2500 × 2100 pixels that its 8 × 8 cells draw a few pixels across, from (-10.5,
/// 146.4) to (8.25, 162.15). `shade` makes its pixels its own, so that no other test keeps them.
fn tiny_bent(shade: fn(u8) -> u8) -> Document {
    let (w, h) = (2500, 2100);
    let gray = wave(w, h, false).into_iter().map(shade).collect();
    let bend = Bend { map: |p| craft_geom::Point::new(p.x * 0.03 - 6.0, p.y * 0.03 + 150.0), masked: false, pixelated: false };
    bent(image::GrayImage::from_raw(w, h, gray).unwrap().into(), bend, Some(false))
}

/// Zoomed far out from a view that made only the tiles in it, a frame of kept images draws the pieces
/// over those tiles from one picture of them, whatever other tiles are missing.
#[test]
fn tiny_pieces_of_a_bent_image_draw_from_its_kept_tiles() {
    // GUARDS: the canvas showed a gray box for a tiny piece until its image was made whole.
    use crate::images::WINDOW_PIXELS;
    let (w, h) = (2500, 2100);
    let d = tiny_bent(|g| 255 - g);
    // Neither the first column of tiles nor the last row: the image ends at 162 pt, this view at 156.
    let zoomed = Affine::scale(40.0) * Affine::translate((0.0, -146.0));
    WINDOW_PIXELS.with(|n| n.set(0));
    Renderer::new().render(&d, 640, 400, zoomed, &RenderOptions::default());
    assert!(WINDOW_PIXELS.with(std::cell::Cell::get) > 0, "only tiles are made");
    WINDOW_PIXELS.with(|n| n.set(0));
    let kept = RenderOptions { kept_images_only: true, image_mips: true, ..Default::default() };
    let r = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &kept);
    let held = WINDOW_PIXELS.with(std::cell::Cell::get);
    assert!(held > 0, "drawn from tiles");
    assert!(held <= (w * h) as usize, "{held} pixels");
    let want = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &RenderOptions::default());
    // The pieces below reach the last row of tiles.
    let off = unlike(&r, |x, y| if y < 159 { want.pixel(x, y) } else { r.pixel(x, y) });
    assert!(off < ON_EDGES, "{off} pixels differ");
}

/// Pieces that find their kept tiles at different levels share one picture for each level, however
/// often the drawing switches between them.
#[test]
fn tiny_pieces_of_a_bent_image_share_the_kept_tiles_of_each_level() {
    // GUARDS: each switch of level put the tiles together again, and the frame held every copy.
    use crate::images::KEPT_WINDOW_PIXELS;
    let (w, h) = (2500, 2100);
    let d = tiny_bent(|g| 255 - g / 2);
    // Full size tiles, then half size ones only under the last column of cells. Each row of cells is
    // drawn from left to right.
    let zoomed = |scale: f64, x: f64| Affine::scale(scale) * Affine::translate((-x, -146.0));
    Renderer::new().render(&d, 640, 400, zoomed(40.0, 0.0), &RenderOptions::default());
    let mips = RenderOptions { image_mips: true, ..Default::default() };
    Renderer::new().render(&d, 200, 740, zoomed(53.0, 5.0), &mips);
    KEPT_WINDOW_PIXELS.with(|n| n.set(0));
    let r = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &RenderOptions { kept_images_only: true, ..mips });
    let held = KEPT_WINDOW_PIXELS.with(std::cell::Cell::get);
    assert!(held > (w - 1024) * h, "both levels are drawn: {held} pixels");
    assert!(held <= w * h, "each level once: {held} pixels");
    let want = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &RenderOptions::default());
    // The cells drawn from the full size tiles, above the last row.
    let off = unlike(&r, |x, y| if x < 5 && y < 159 { want.pixel(x, y) } else { r.pixel(x, y) });
    assert!(off < ON_EDGES, "{off} pixels differ");
}
