//! Grayscale and 1-bit images colorized by a fill color draw in that color, white pixels
//! transparent; and how Separations Preview shows images.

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
    assert!(on[..3].iter().all(|v| *v < 128), "the Ink plate shows the image, got {on:?}");
    let off = shown(&["Cyan", "Magenta", "Yellow", "Black"]);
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
    assert!(knocked[..3].iter().all(|v| *v >= 250), "knocking out, the Cyan plate is paper under the image, got {knocked:?}");
    let kept = shown(true, Some(&["Cyan"]));
    assert!(kept[..3].iter().all(|v| *v < 128), "overprinting, the Cyan plate keeps the square, got {kept:?}");
    let on = shown(true, Some(&["Ink"]));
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
    assert!(right[..3].iter().all(|v| *v >= 250), "and nothing of cyan, got {right:?}");
    let (left, right) = shown(&["Cyan"]);
    assert!(left[..3].iter().all(|v| *v >= 250), "the Cyan plate shows nothing of the spot ink, got {left:?}");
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
    assert!(r[..3].iter().all(|v| *v >= 230), "red carries next to no cyan ink, got {r:?}");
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
                let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), ink).unwrap();
                for alpha in [0, 96, 255] {
                    let gray = (128.0 * f32::from(alpha) / 255.0).round() as u8;
                    let px = PremulRgba8 { r: gray, g: gray, b: gray, a: alpha };
                    let pm = Arc::new(vello_cpu::Pixmap::from_parts(vec![px; 4], 2, 2));
                    let converted = crate::images::colorized(&pm, tint);
                    let levels = crate::images::stacked(&[pm], &[tint], 1).unwrap();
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
                let fresh = Renderer::new().render(&d, 40, 20, Affine::IDENTITY, &opts).pixel(10, 10);
                assert_eq!(shown, fresh, "source or conversion changes invalidate cached tints");
                seen.push(shown);
            }
            assert_ne!(seen[0], seen[1], "equal endpoints do not imply equal midtones");
            assert_eq!(seen[0], seen[2], "the source model's cached pixels remain reusable");
        });
    }
}
