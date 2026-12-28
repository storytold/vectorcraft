//! Layer Options on screen: Preview off draws a layer in outline, Dim Images fades the images
//! of a layer and all the art of a template layer (#11321); exports (which leave templates out)
//! draw both as they are.

use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use crate::*;

/// A red square (10..40) and a 30×30 red image at (50, 10), on one layer set up by `layer`.
fn doc(layer: impl FnOnce(&mut NodeKind)) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let img = image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]));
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
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let l = d.layers[0].id;
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red);
    d.insert(Some(l), 0, sq).unwrap();
    let mut im = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key: "red".into(),
            width: 30,
            height: 30,
            xf: Affine::translate((50.0, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    im.id = d.alloc_id();
    d.insert(Some(l), 9, im).unwrap();
    layer(&mut d.node_mut(l).unwrap().kind);
    d
}

fn render(d: &Document, export: bool) -> Rendered {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), skip_templates: export, ..Default::default() };
    Renderer::new().render(d, 100, 100, Affine::IDENTITY, &opts)
}

#[test]
fn preview_off_draws_the_layer_in_outline_on_screen_only() {
    let d = doc(|k| {
        if let NodeKind::Layer { preview, .. } = k {
            *preview = false;
        }
    });
    assert_eq!(render(&d, false).pixel(25, 25), [255, 255, 255, 255], "no fill in outline");
    assert_eq!(render(&d, true).pixel(25, 25), [255, 0, 0, 255], "exports draw it as it is");
}

#[test]
fn dim_images_fades_only_the_images() {
    let plain = render(&doc(|_| {}), false);
    assert_eq!(plain.pixel(65, 25), [255, 0, 0, 255]);
    let d = doc(|k| {
        if let NodeKind::Layer { dim_images, .. } = k {
            *dim_images = Some(50);
        }
    });
    let img = render(&d, false);
    let [r, g, b, _] = img.pixel(65, 25);
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "half way to white: {:?}", img.pixel(65, 25));
    assert_eq!(img.pixel(25, 25), [255, 0, 0, 255], "vector art stays");
    assert_eq!(render(&d, true).pixel(65, 25), [255, 0, 0, 255], "exports are not dimmed");
}

/// The part of an image that a clipping path hides, shown in isolation mode
/// ([`RenderOptions::clipped_art_in_isolation`]), is faded by Dim Images too.
#[test]
fn dim_images_fades_an_image_shown_outside_its_clipping_path() {
    for (dim, strength) in [(None, ISOLATION_DIM), (Some(50), 0.5 * ISOLATION_DIM)] {
        let mut d = doc(|k| {
            if let NodeKind::Layer { dim_images, .. } = k {
                *dim_images = dim;
            }
        });
        let (group, clip) = (d.alloc_id(), d.alloc_id());
        let clip = Node::path(clip, shapes::rectangle(Rect::new(50.0, 10.0, 60.0, 40.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let layer = d.layers[0].id;
        let members = d.node_mut(layer).unwrap().children_mut().unwrap();
        let image = members.pop().unwrap();
        members.push(Arc::new(Node::new(group, NodeKind::Group { children: vec![Arc::new(clip), image], clip: true })));
        let opts =
            RenderOptions { background: Some([255, 255, 255, 255]), isolated: Some(group), clipped_art_in_isolation: true, ..Default::default() };
        let [r, g, ..] = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(75, 25);
        let want = 255.0 * (1.0 - strength);
        assert!(r == 255 && (f32::from(g) - want).abs() <= 3.0, "{dim:?}: {g}, want {want}");
    }
}

/// #11321: by default Dim Images fades only images (even on a template layer); with Dim All Art
/// enabled on a template layer, all of its art fades to its Dim Images percentage.
#[test]
fn a_template_layer_dims_all_its_art_by_dim_images() {
    let template = |dim: Option<u8>, all_art: bool| {
        let d = doc(|k| {
            if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = k {
                (*template, *dim_images, *dim_all_art) = (true, dim, all_art);
            }
        });
        let img = render(&d, false);
        (img.pixel(65, 25), img.pixel(25, 25))
    };
    let red = [255, 0, 0, 255];
    assert_eq!(template(None, false), (red, red), "Dim Images off: as it is");
    assert_eq!(template(None, true), (red, red), "Dim All Art without Dim Images: as it is");
    let (image, path) = template(Some(50), false);
    assert!(image[0] == 255 && (120..=135).contains(&image[1]) && image[1] == image[2], "default dims image: {image:?}");
    assert_eq!(path, red, "default leaves vectors undimmed");
    let (image, path) = template(Some(50), true);
    assert!(image[0] == 255 && (120..=135).contains(&image[1]) && image[1] == image[2], "half way to white: {image:?}");
    assert!(path[0] == 255 && (120..=135).contains(&path[1]) && path[1] == path[2], "vectors dim too: {path:?}");
    let (image, path) = template(Some(20), true);
    assert!((198..=210).contains(&image[1]) && image[1] == image[2], "a fifth of its strength: {image:?}");
    assert!((198..=210).contains(&path[1]) && path[1] == path[2], "vectors dim too: {path:?}");
    assert_eq!(template(Some(100), true), (red, red));
}

/// Nested template layers with Dim All Art dim to the smallest Dim Images percentage: the inner
/// layer's group fades by its share of the outer dim, so the art dims once.
#[test]
fn nested_template_layers_dim_to_the_smallest_percentage() {
    let nested = |outer_dim: u8, inner_dim: u8| {
        let mut d = doc(|k| {
            if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = k {
                (*template, *dim_images, *dim_all_art) = (true, Some(outer_dim), true);
            }
        });
        let l = d.layers[0].id;
        let sub = Node::layer(d.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(0));
        let sub_id = d.insert(Some(l), 0, sub).unwrap();
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 60.0, 40.0, 90.0)), red);
        d.insert(Some(sub_id), 0, sq).unwrap();
        if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = &mut d.node_mut(sub_id).unwrap().kind {
            (*template, *dim_images, *dim_all_art) = (true, Some(inner_dim), true);
        }
        render(&d, false).pixel(25, 75)
    };
    for (outer, inner) in [(50, 30), (30, 50)] {
        let [r, g, b, _] = nested(outer, inner);
        assert!(r == 255 && (170..=186).contains(&g) && g == b, "outer {outer}, inner {inner}: {r} {g} {b}");
    }
}

/// Mixing non-template image-only Dim Images with a Dim All Art template sublayer (or the reverse)
/// fades images once to the smallest percentage instead of applying both dims.
#[test]
fn mixed_template_and_image_dimming_applies_the_minimum_once() {
    let check = |outer: (bool, u8), inner: (bool, u8)| {
        let mut d = doc(|k| {
            if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = k {
                (*template, *dim_images, *dim_all_art) = (outer.0, Some(outer.1), outer.0);
            }
        });
        let l = d.layers[0].id;
        let sub = Node::layer(d.alloc_id(), "Inner", vectorcraft_doc::LayerColor::Preset(0));
        let sub_id = d.insert(Some(l), 0, sub).unwrap();
        if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = &mut d.node_mut(sub_id).unwrap().kind {
            (*template, *dim_images, *dim_all_art) = (inner.0, Some(inner.1), inner.0);
        }
        let mut im = Node::new(
            NodeId(0),
            NodeKind::Image(Box::new(ImageObject {
                key: "red".into(),
                width: 30,
                height: 30,
                xf: Affine::translate((50.0, 60.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        im.id = d.alloc_id();
        d.insert(Some(sub_id), 0, im).unwrap();
        render(&d, false).pixel(65, 75)
    };
    // 50% target: red halfway to white (~128).
    let [r, g, b, _] = check((false, 50), (true, 50));
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "image(50) > template(50): {r} {g} {b}");
    let [r, g, b, _] = check((true, 50), (false, 50));
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "template(50) > image(50): {r} {g} {b}");
    let [r, g, b, _] = check((true, 50), (false, 80));
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "template(50) > image(80): {r} {g} {b}");
    // 20% target: red a fifth of its strength (~204).
    let [r, g, b, _] = check((false, 20), (true, 50));
    assert!(r == 255 && (198..=212).contains(&g) && g == b, "image(20) > template(50): {r} {g} {b}");
    let [r, g, b, _] = check((true, 50), (false, 20));
    assert!(r == 255 && (198..=212).contains(&g) && g == b, "template(50) > image(20): {r} {g} {b}");
}

/// A template layer's Dim All Art group preserves blend modes against the art below it, both when
/// the blend mode is on a child and when it is on the template layer itself.
#[test]
fn template_layer_preserves_inner_blend_mode() {
    let check = |on_layer: bool| {
        let mut d = Document::new(100.0, 100.0);
        let bg = d.layers[0].id;
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let bg_sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red);
        d.insert(Some(bg), 0, bg_sq).unwrap();
        let tpl = d.add_layer(Some("Template"));
        if on_layer {
            d.node_mut(tpl).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
        }
        if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = &mut d.node_mut(tpl).unwrap().kind {
            (*template, *dim_images, *dim_all_art) = (true, Some(50), true);
        }
        let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        let mut sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)), blue);
        if !on_layer {
            sq.blend = vectorcraft_color::BlendMode::Multiply;
        }
        d.insert(Some(tpl), 0, sq).unwrap();
        // Red (255,0,0) multiplied by Blue (0,0,255) is Black (0,0,0); blended at 50% over Red is (~128,0,0).
        render(&d, false).pixel(30, 30)
    };
    for on_layer in [false, true] {
        let [r, g, b, _] = check(on_layer);
        assert!((120..=135).contains(&r) && g <= 5 && b <= 5, "multiply on_layer={on_layer}: {r} {g} {b}");
    }
}

/// A template layer with Dim All Art and an effect of its own dims the art produced by the effect.
#[test]
fn template_layer_dim_all_art_dims_layer_effect() {
    let mut d = Document::new(100.0, 100.0);
    let tpl = d.layers[0].id;
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), red);
    d.insert(Some(tpl), 0, sq).unwrap();
    let layer = d.node_mut(tpl).unwrap();
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 40.0}),
        visible: true,
    });
    if let NodeKind::Layer { template, dim_images, dim_all_art, .. } = &mut layer.kind {
        (*template, *dim_images, *dim_all_art) = (true, Some(50), true);
    }
    let [r, g, b, _] = render(&d, false).pixel(60, 20);
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "effect-shifted template art dimmed to 50%: {r} {g} {b}");
}

/// In Outline view a template layer still draws in Preview, dimmed, so its picture can be traced;
/// the layer above it draws in outline (#1486).
#[test]
fn a_template_layer_stays_in_preview_in_outline_view() {
    let mut d = doc(|k| {
        if let NodeKind::Layer { template, preview, dim_images, .. } = k {
            // As Layer Options makes a template: its images dimmed to 50 %.
            (*template, *dim_images) = (true, Some(50));
            // Preview off doesn't put a template in outline either.
            *preview = false;
        }
    });
    let top = Node::layer(d.alloc_id(), "Drawing", vectorcraft_doc::LayerColor::Preset(0));
    let top_id = d.insert(None, 9, top).unwrap();
    let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let sq = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 60.0, 40.0, 90.0)), red);
    d.insert(Some(top_id), 0, sq).unwrap();
    let draw = |outline: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), outline, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let (preview, outline) = (draw(false), draw(true));
    let [r, g, b, _] = outline.pixel(65, 25);
    assert!(r == 255 && (120..=135).contains(&g) && g == b, "the template's image, dimmed: {:?}", outline.pixel(65, 25));
    assert_eq!(outline.pixel(65, 25), preview.pixel(65, 25), "as in Preview");
    assert_eq!(outline.pixel(25, 75), [255, 255, 255, 255], "the drawing layer has no fill in outline");
    assert_eq!(preview.pixel(25, 75), [255, 0, 0, 255]);
}

/// View › Hide Template (#2000) leaves template layers out of the screen view and nothing else:
/// a guide path on another layer still draws, unlike in an export.
#[test]
fn hide_template_leaves_only_the_template_layers_out() {
    let mut d = doc(|k| {
        if let NodeKind::Layer { template, .. } = k {
            *template = true;
        }
    });
    let top = d.add_layer(Some("Guides"));
    let mut g = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(70.0, 70.0, 90.0, 90.0)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut g.kind {
        *guide = true;
    }
    d.insert(Some(top), 0, g).unwrap();
    let render = |hide: bool| {
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), hide_templates: hide, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let guide_drawn = |r: &Rendered| (60..100).flat_map(|y| (60..100).map(move |x| (x, y))).any(|(x, y)| r.pixel(x, y) != [255, 255, 255, 255]);
    let shown = render(false);
    assert_ne!(shown.pixel(25, 25), [255, 255, 255, 255], "the template layer's square shows (dimmed)");
    assert!(guide_drawn(&shown));
    let hidden = render(true);
    assert_eq!(hidden.pixel(25, 25), [255, 255, 255, 255], "Hide Template: the template layer is left out");
    assert_eq!(hidden.pixel(65, 25), [255, 255, 255, 255], "its image too");
    assert!(guide_drawn(&hidden), "the guide on the other layer still draws");
}

/// A guide path draws on screen only: exports leave it out, as they leave templates out (and as
/// the SVG, PSD and PDF exports and printing already do).
#[test]
fn guides_draw_on_screen_only() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut g = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(70.0, 70.0, 90.0, 90.0)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut g.kind {
        *guide = true;
    }
    d.insert(Some(l), 0, g).unwrap();
    let drawn = |export: bool| {
        let r = render(&d, export);
        (60..100).flat_map(|y| (60..100).map(move |x| (x, y))).filter(|&(x, y)| r.pixel(x, y) != [255, 255, 255, 255]).count()
    };
    assert!(drawn(false) > 0, "on screen the guide shows");
    assert_eq!(drawn(true), 0, "exports leave it out");
}

/// #3219: View > Hide Guides hides paths made into guides without using the export/template
/// filtering switch; Show Guides (the default) draws them again.
#[test]
fn hide_guides_hides_guide_paths_on_screen() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut g = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(70.0, 70.0, 90.0, 90.0)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut g.kind {
        *guide = true;
    }
    d.insert(Some(l), 0, g).unwrap();
    let pixels = |hide_guides: bool| {
        let opts = RenderOptions { background: Some([255; 4]), hide_guides, ..Default::default() };
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        (60..100).flat_map(|y| (60..100).map(move |x| (x, y))).filter(|&(x, y)| r.pixel(x, y) != [255; 4]).count()
    };
    assert!(pixels(false) > 0, "Show Guides draws the guide path");
    assert_eq!(pixels(true), 0, "Hide Guides leaves the guide path out");
}

/// #3219: hiding guides omits guide paths, including those inside cached group effects, without
/// hiding ordinary artwork. The same renderer must show them again when the view is toggled back.
#[test]
fn hidden_guide_paths_leave_the_artwork_and_refresh_cached_effects() {
    for effect in [false, true] {
        let mut d = Document::new(120.0, 120.0);
        let layer = d.layers[0].id;
        let mut guide =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.5, 20.5, 60.5, 60.5)), Appearance::basic(Paint::None, Paint::None, 0.0));
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let id = guide.id;
        let art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(80.0, 80.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
        );
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(guide), Arc::new(art)]);
        if effect {
            group.appearance.effects.push(vectorcraft_doc::Effect {
                id: "blur.gaussian".into(),
                params: serde_json::json!({"radius":2}),
                visible: true,
            });
        }
        d.insert(Some(layer), 0, group).unwrap();
        let mut without_guide = d.clone();
        without_guide.remove(id).unwrap();
        let mut renderer = Renderer::new();
        for outline in [false, true] {
            let opts = RenderOptions { outline, background: Some([255; 4]), ..Default::default() };
            let shown = renderer.render(&d, 120, 120, Affine::IDENTITY, &opts);
            let hidden = RenderOptions { hide_guides: true, ..opts.clone() };
            let expected = Renderer::new().render(&without_guide, 120, 120, Affine::IDENTITY, &hidden);
            assert_ne!(shown.pixels, expected.pixels, "the guide is initially visible, effect={effect}, outline={outline}");
            assert!(
                renderer.render(&d, 120, 120, Affine::IDENTITY, &hidden).pixels == expected.pixels,
                "only guides hide, effect={effect}, outline={outline}"
            );
            assert!(
                renderer.render(&d, 120, 120, Affine::IDENTITY, &opts).pixels == shown.pixels,
                "guides show again, effect={effect}, outline={outline}"
            );
        }
    }
}
