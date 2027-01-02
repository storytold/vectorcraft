//! 1-bit images stacked on one pixel grid, each colorized by its own ink (an indexed
//! separation): where their black pixels don't overlap, the inks share each device pixel by the
//! area they cover, without the art below showing between them.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ImageBlob, ImageObject, Node, NodeKind};

/// An uncompressed 1-bit TIFF, BlackIsZero, of `w` × `h` pixels, black where `black` says.
fn bilevel_tiff(w: u32, h: u32, black: impl Fn(u32, u32) -> bool) -> Vec<u8> {
    let row = w.div_ceil(8);
    let entries: [(u16, u16, u32); 9] =
        [(256, 4, w), (257, 4, h), (258, 3, 1), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 4, h), (279, 4, row * h)];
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
    for y in 0..h {
        for b in 0..row {
            // BlackIsZero: a set bit is white.
            let byte = (0..8).fold(0u8, |acc, i| {
                let x = b * 8 + i;
                acc | (u8::from(x >= w || !black(x, y)) << (7 - i))
            });
            out.push(byte);
        }
    }
    out
}

const GRAY: [u8; 3] = [128, 128, 128];

/// A 16 × 16 pt page: a gray band, then one image per entry of `layers` over it, in that order,
/// each `size` pixels square covering the page, colorized with its color and black on one color
/// of a checkerboard of single pixels: those whose x + y leaves the entry's remainder by 2.
fn stacked(size: u32, layers: &[(Color, u32)]) -> Document {
    let colors: Vec<Color> = layers.iter().map(|l| l.0).collect();
    stacked_by(size, &colors, |i, x, y| layers.get(i).is_some_and(|&(_, parity)| (x + y) % 2 == parity))
}

/// [`stacked`] with image `i` black where `black(i, x, y)` says.
fn stacked_by(size: u32, colors: &[Color], black: impl Fn(usize, u32, u32) -> bool) -> Document {
    let mut d = Document::new(16.0, 16.0);
    let layer = Some(d.layers[0].id);
    let [r, g, b] = GRAY.map(|v| f32::from(v) / 255.0);
    let band = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 16.0, 16.0)),
        Appearance::basic(Paint::solid(Color::rgb(r, g, b)), Paint::None, 0.0),
    );
    d.insert(layer, 0, band).unwrap();
    for (i, &color) in colors.iter().enumerate() {
        let key = format!("ink{i}");
        d.images.insert(key.clone(), ImageBlob::new("image/tiff", bilevel_tiff(size, size, |x, y| black(i, x, y))));
        let im = ImageObject {
            key,
            width: size,
            height: size,
            xf: Affine::scale(16.0 / f64::from(size)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(color)));
        d.insert(layer, i + 1, n).unwrap();
    }
    d
}

/// The mean color of the middle half of `d`'s page drawn by `r` at `px` pixels a point.
fn mean_by(r: &mut Renderer, d: &Document, px: f64, opts: &RenderOptions) -> [f64; 3] {
    let n = (16.0 * px) as u32;
    mean_of(&r.render(d, n, n, Affine::scale(px), opts))
}

/// [`mean_by`] a new renderer.
fn mean(d: &Document, px: f64, opts: &RenderOptions) -> [f64; 3] {
    mean_by(&mut Renderer::new(), d, px, opts)
}

/// The mean color of the middle half of `out`, each way.
fn mean_of(out: &Rendered) -> [f64; 3] {
    let (lo, hi) = (out.width / 4, out.width * 3 / 4);
    let mut sum = [0.0; 3];
    for y in lo..hi {
        for x in lo..hi {
            let p = out.pixel(x, y);
            for c in 0..3 {
                sum[c] += f64::from(p[c]);
            }
        }
    }
    sum.map(|s| s / f64::from((hi - lo) * (hi - lo)))
}

fn close(got: [f64; 3], want: [f64; 3], tol: f64) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() <= tol)
}

/// A red and a blue layer that share a checkerboard of single pixels: every device pixel is red and
/// blue only, and none of the gray band shows (the band is the only green), shrunk or enlarged.
/// Shrunk to a mip level the two share each pixel evenly.
#[test]
fn complementary_1_bit_layers_hide_the_art_below_at_any_scale() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let d = stacked(64, &[(red, 0), (blue, 1)]);
    for image_mips in [false, true] {
        let opts = RenderOptions { image_mips, ..Default::default() };
        // 4 and 4/3 image pixels a device pixel, and 4 device pixels an image pixel (at a fraction
        // off the grid, so the smoothing has pixels to mix).
        for px in [1.0, 3.0, 16.0, 16.3] {
            let got = mean(&d, px, &opts);
            let what = format!("mips {image_mips}, {px} px/pt: {got:?} (gray {GRAY:?} must not show)");
            assert!(got[1] <= 4.0 && (got[0] + got[2] - 255.0).abs() <= 4.0, "{what}");
            if px == 1.0 {
                assert!((got[0] - got[2]).abs() <= 4.0, "{what}: half red, half blue");
            }
        }
    }
}

/// Art drawn between the layers covers its share of each pixel between them: a white band over
/// the red layer and under the blue one shows white beside the blue over the band, red beside it
/// outside, and gray nowhere.
#[test]
fn art_between_the_layers_shares_their_pixels() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut d = stacked(64, &[(red, 0), (blue, 1)]);
    let layer = Some(d.layers[0].id);
    let band = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 16.0, 8.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 1.0)), Paint::None, 0.0),
    );
    d.insert(layer, 2, band).unwrap();
    let out = Renderer::new().render(&d, 16, 16, Affine::IDENTITY, &RenderOptions::default());
    let near = |p: [u8; 4], want: [f64; 3]| p.iter().zip(want).all(|(&g, w)| (f64::from(g) - w).abs() <= 4.0);
    for x in 2..14 {
        let (over, beside) = (out.pixel(x, 3), out.pixel(x, 12));
        assert!(near(over, [127.5, 127.5, 255.0]), "over the band, white and blue: {over:?}");
        assert!(near(beside, [127.5, 0.0, 127.5]), "beside it, red and blue: {beside:?}");
    }
}

/// A layer drawn hidden doesn't cover the layers under it: they draw as they would without it,
/// also by a renderer that drew them with it before.
#[test]
fn a_hidden_layer_leaves_the_layers_under_it_as_they_are() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let d = stacked(64, &[(red, 0), (blue, 1)]);
    let alone = stacked(64, &[(red, 0)]);
    let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
    let top = children.last().unwrap().id;
    let hidden = RenderOptions { hidden: [top].into_iter().collect(), ..Default::default() };
    let mut r = Renderer::new();
    let both = mean_by(&mut r, &d, 1.0, &RenderOptions::default());
    let got = mean_by(&mut r, &d, 1.0, &hidden);
    let want = mean(&alone, 1.0, &RenderOptions::default());
    assert!(close(got, want, 1.0), "with the blue layer hidden {got:?}, the red one alone {want:?}");
    assert!(want[1] > both[1] + 32.0, "the gray band shows through half the pixels alone {want:?}, not under both layers {both:?}");
}

/// An image of a stack drawn alone (a Layers panel thumbnail) is drawn as it is, not as the part
/// of it the images over it leave showing.
#[test]
fn an_image_of_a_stack_drawn_alone_is_all_of_it() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let d = stacked(64, &[(red, 0), (blue, 1)]);
    let alone = stacked(64, &[(red, 0)]);
    let bottom = |d: &Document| {
        let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
        children[1].clone()
    };
    let mut r = Renderer::new();
    // The page first, so the renderer has found the stack.
    let _ = mean_by(&mut r, &d, 1.0, &RenderOptions::default());
    let got = r.render_node(&d, &bottom(&d), 16, 16, Affine::IDENTITY).map(|o| mean_of(&o));
    let want = Renderer::new().render_node(&alone, &bottom(&alone), 16, 16, Affine::IDENTITY).map(|o| mean_of(&o));
    assert!(got.is_some() && got == want, "drawn alone from the stack {got:?}, from a page of its own {want:?}");
}

/// Layers each clipped by the same path (a PDF clips each image to the page) share their pixels
/// inside it as unclipped layers do.
#[test]
fn layers_clipped_by_the_same_path_share_their_pixels() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    for mask_on_top in [false, true] {
        let mut d = stacked(64, &[(red, 0), (blue, 1)]);
        let layer = d.layers[0].id;
        let NodeKind::Layer { children, .. } = &d.layers[0].kind else { panic!("a layer") };
        let images: Vec<Arc<Node>> = children[1..].to_vec();
        for (i, image) in images.into_iter().enumerate() {
            let mut clip =
                Node::path(d.alloc_id(), shapes::rectangle(Rect::new(2.0, 2.0, 14.0, 14.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            let clip = Arc::new(clip);
            let children = if mask_on_top { vec![image.clone(), clip] } else { vec![clip, image.clone()] };
            let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            d.remove(image.id).unwrap();
            d.insert(Some(layer), i + 1, group).unwrap();
        }
        let got = mean(&d, 1.0, &RenderOptions::default());
        assert!(close(got, [127.5, 0.0, 127.5], 4.0), "mask on top {mask_on_top}: inside the clip, half red and half blue: {got:?}");
    }
}

/// On the ink planes a CMYK export draws, each layer of a stack covers its pixels on every plane,
/// also one it puts no ink on or only some: a cyan layer and a half-black one share their pixels,
/// shrunk to a mip level, with neither ink over- or under-represented and the gray band's inks
/// showing on no plane.
#[test]
fn stacked_layers_share_their_pixels_on_every_ink_plane() {
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let half_black = Color::cmyk(0.0, 0.0, 0.0, 0.5);
    let mut d = stacked(64, &[(cyan, 0), (half_black, 1)]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let inks = Renderer::new().render_region_inks(&d, Rect::new(0.0, 0.0, 16.0, 16.0), 1.0, &RenderOptions::default());
    let mut sum = [0.0f64; 4];
    let mut n = 0.0;
    for y in 4..12 {
        for x in 4..12 {
            for (s, &v) in sum.iter_mut().zip(&inks[(y * 16 + x) * 4..][..4]) {
                *s += f64::from(v);
            }
            n += 1.0;
        }
    }
    let [c, m, yellow, k] = sum.map(|s| s / n);
    let what = format!("mean inks C {c:.1} M {m:.1} Y {yellow:.1} K {k:.1}");
    assert!(m <= 4.0 && yellow <= 4.0, "{what}: the gray band shows on the CMY plane");
    assert!((c - 127.5).abs() <= 4.0, "{what}: cyan covers half of each pixel");
    assert!((k - 63.75).abs() <= 4.0, "{what}: half black covers the other half");
}

/// A stack of CMYK images that show through the profile they embed is worked out again when the
/// document's color mode changes: an RGB document shows them through it, a CMYK one doesn't.
#[test]
fn a_stack_of_cmyk_images_follows_the_documents_color_mode() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::ColorMode;
    let inks = vectorcraft_doc::cmyk::Inks::new(64, 64, [0, 255, 0, 0].repeat(64 * 64)).unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap();
    let doc = |embedded: bool| {
        let mut d = stacked(64, &[(Color::rgb(1.0, 0.0, 0.0), 0), (Color::rgb(0.0, 0.0, 1.0), 1)]);
        for key in ["ink0", "ink1"] {
            d.images.insert(key.into(), blob.clone());
        }
        let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).map(|n| n.id).collect();
        assert_eq!(ids.len(), 2);
        for id in ids {
            d.node_mut(id).unwrap().extras_mut().embedded_profile = embedded;
        }
        d
    };
    let opts = RenderOptions::default();
    let mut d = doc(true);
    let through_its_own = mean(&d, 1.0, &opts);
    assert_ne!(through_its_own, mean(&doc(false), 1.0, &opts), "the profiles differ");
    d.color_mode = ColorMode::Cmyk;
    let mut r = Renderer::new();
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    d.color_mode = ColorMode::Rgb;
    assert_eq!(mean_by(&mut r, &d, 1.0, &opts), through_its_own);
}

/// A warm frame looks up the pixels of each image of a large stack at most once, shrunk (each
/// image drawn from its stacked level) or enlarged (each drawn unsmoothed when every image of the
/// stack is black and white): the keys and that answer are kept for the stack, not found again for
/// every image under the others.
#[test]
fn a_warm_frame_looks_up_each_image_of_a_large_stack_once() {
    const N: usize = 48;
    let layers: Vec<(Color, u32)> =
        (0..N).map(|i| (Color::rgb(0.2 + 0.6 * (i as f32 / N as f32), 0.35, 0.9 - 0.6 * (i as f32 / N as f32)), (i % 2) as u32)).collect();
    let d = stacked(64, &layers);
    for px in [1.0, 16.0] {
        let mut r = Renderer::new();
        let opts = RenderOptions::default();
        let _ = mean_by(&mut r, &d, px, &opts);
        let _ = mean_by(&mut r, &d, px, &opts);
        (r.stack_member_keys, r.stack_bilevel_lookups) = (0, 0);
        let got = mean_by(&mut r, &d, px, &opts);
        assert!(r.stack_member_keys <= N, "{px} px/pt: {} lookups for {N} images", r.stack_member_keys);
        assert!(r.stack_bilevel_lookups <= N, "{px} px/pt: {} black-and-white lookups for {N} images", r.stack_bilevel_lookups);
        assert!(got[1] <= 0.35 * 255.0 + 4.0, "{px} px/pt: the gray band shows {got:?}");
    }
}

/// A stack of `bottom` colors on a 64-pixel grid ([`stacked`]), and over it one of `top`
/// colors on a 32-pixel one.
fn two_stacks(bottom: [Color; 2], top: [Color; 2]) -> Document {
    let mut d = stacked(64, &[(bottom[0], 0), (bottom[1], 1)]);
    let upper = stacked(32, &[(top[0], 0), (top[1], 1)]);
    let layer = Some(d.layers[0].id);
    let NodeKind::Layer { children, .. } = &upper.layers[0].kind else { panic!("a layer") };
    for (i, image) in children[1..].iter().enumerate() {
        let NodeKind::Image(im) = &image.kind else { panic!("an image") };
        let key = format!("top{i}");
        d.images.insert(key.clone(), upper.images[&im.key].clone());
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(ImageObject { key, ..(**im).clone() })));
        n.extras_mut().colorize = image.extras().colorize.clone();
        d.insert(layer, 3 + i, n).unwrap();
    }
    d
}

/// Making stacks' pixels shares one budget a frame, for a view that sets one: past it a stack is
/// drawn image by image, its images counted ([`FrameStats::stacks_deferred`]), and the next frame
/// makes its pixels. A renderer that sets none (an export) makes every stack in its one frame.
#[test]
fn stacks_past_the_frames_budget_are_made_in_the_next_frame() {
    let yellow = Color::rgb(1.0, 1.0, 0.0);
    let cyan = Color::rgb(0.0, 1.0, 1.0);
    // Colors of their own in each document, so neither finds the other's pixels kept.
    let d = two_stacks([Color::rgb(0.9, 0.1, 0.2), Color::rgb(0.1, 0.2, 0.9)], [yellow, cyan]);
    let mut r = Renderer::new();
    r.set_stack_budget(1);
    let opts = RenderOptions::default();
    let first = mean_by(&mut r, &d, 1.0, &opts);
    assert_eq!(r.stats.stacks_deferred, 2, "both images of the second stack are past the budget");
    let next = mean_by(&mut r, &d, 1.0, &opts);
    assert_eq!(r.stats.stacks_deferred, 0, "the next frame makes it");
    assert!(close(next, [127.5, 255.0, 127.5], 4.0), "yellow and cyan share each pixel: {next:?}");
    assert!(!close(first, next, 8.0), "drawn image by image, what is below shows: {first:?}");

    let d = two_stacks([Color::rgb(0.8, 0.15, 0.25), Color::rgb(0.15, 0.25, 0.8)], [yellow, Color::rgb(0.0, 0.98, 1.0)]);
    let mut r = Renderer::new();
    let out = r.render_region(&d, Rect::new(0.0, 0.0, 16.0, 16.0), 1.0, true);
    assert_eq!(r.stats.stacks_deferred, 0, "an export makes every stack");
    let got = mean_of(&out);
    assert!(close(got, [127.5, 252.5, 127.5], 4.0), "yellow and cyan share each pixel in one frame: {got:?}");
}

/// A frame that draws only the stacks made ([`Renderer::set_made_stacks_only`]) spends nothing and
/// leaves out the images of a stack whose pixels are not made, enlarged or shrunk. With them made,
/// it draws what any other frame draws.
#[test]
fn a_frame_of_made_stacks_only_makes_none() {
    let opts = RenderOptions::default();
    for (px, blue) in [(1.0, 0.71), (16.0, 0.73)] {
        let d = stacked(64, &[(Color::rgb(0.9, 0.12, blue), 0), (Color::rgb(0.1, 0.22, blue), 1)]);
        let mut r = Renderer::new();
        r.set_made_stacks_only(true);
        r.set_stack_spent(7);
        let left_out = mean_by(&mut r, &d, px, &opts);
        assert_eq!((r.stats.stacks_deferred, r.stack_work()), (2, 7), "{px} px/pt");
        assert!(close(left_out, GRAY.map(f64::from), 1.0), "{px} px/pt: neither image is drawn: {left_out:?}");

        r.set_made_stacks_only(false);
        let made = mean_by(&mut r, &d, px, &opts);
        assert!(r.stack_work() > 7, "{px} px/pt: the stack is made");
        r.set_made_stacks_only(true);
        let again = mean_by(&mut r, &d, px, &opts);
        assert_eq!((r.stats.stacks_deferred, r.stack_work()), (0, 7), "{px} px/pt");
        assert_eq!(again, made, "{px} px/pt");
    }
}

/// A frame that draws only the stacks made goes through the images of a large stack once, not once
/// for each of them, when only the last is still to be decoded.
#[test]
fn a_frame_of_made_stacks_only_looks_for_a_stack_once() {
    const N: usize = 48;
    let colors: Vec<Color> = (0..N).map(|i| Color::rgb(0.15 + 0.5 * (i as f32 / N as f32), 0.55, 0.85 - 0.5 * (i as f32 / N as f32))).collect();
    // Pixels of their own for each image, so each is decoded on its own.
    let d = stacked_by(68, &colors, |i, x, y| (x * 5 + y * 3) % N as u32 == i as u32);
    let mut others = d.clone();
    let last = d.layers[0].children().and_then(|c| c.last()).map(|n| n.id).unwrap();
    others.remove(last).unwrap();
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    let _ = mean_by(&mut r, &others, 1.0, &opts);
    r.stack_member_keys = 0;
    r.set_made_stacks_only(true);
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    assert_eq!(r.stats.stacks_deferred, N, "every image is left out");
    assert_eq!(r.stack_member_keys, N, "each image is looked up once, the last one not decoded");
}

/// With one plate shown in its ink's color, a guide in a blended group is drawn again by renderers
/// of their own to find where it shows. They make no stack that a frame of made stacks only left
/// out.
#[test]
fn a_frame_of_made_stacks_only_makes_none_for_the_guides_on_a_plate() {
    let mut d = stacked(64, &[(Color::cmyk(0.77, 0.0, 0.0, 0.0), 0), (Color::cmyk(0.33, 0.0, 0.0, 0.0), 1)]);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(2.5, 2.5, 13.5, 13.5)), Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(guide)]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    let layer = Some(d.layers[0].id);
    d.insert(layer, 3, group).unwrap();
    let proof = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), overprint_preview: true, color_single_plate: true, guide: ([0; 3], false), ..Default::default() };
    let mut r = Renderer::new();
    r.set_made_stacks_only(true);
    for frame in 1..=2 {
        let _ = mean_by(&mut r, &d, 1.0, &opts);
        assert_eq!(r.stats.stacks_deferred, 2, "frame {frame}: the stack is not made");
    }
    r.set_made_stacks_only(false);
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    r.set_made_stacks_only(true);
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    assert_eq!(r.stats.stacks_deferred, 0, "the stack is made");
}

/// On the ink planes, the K plane's stacks past the frame's budget are counted too, and a renderer
/// with no budget (a CMYK export) makes them on both planes.
#[test]
fn stacks_deferred_on_the_k_plane_are_counted() {
    let planes = |c: f32, k: f32, budget: Option<u64>| {
        let mut d = stacked(64, &[(Color::cmyk(c, 0.0, 0.0, 0.0), 0), (Color::cmyk(0.0, 0.0, 0.0, k), 1)]);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let mut r = Renderer::new();
        if let Some(b) = budget {
            r.set_stack_budget(b);
        }
        let inks = r.render_region_inks(&d, Rect::new(0.0, 0.0, 16.0, 16.0), 1.0, &RenderOptions::default());
        let mut sum = [0.0f64; 4];
        for y in 4..12 {
            for x in 4..12 {
                for (s, &v) in sum.iter_mut().zip(&inks[(y * 16 + x) * 4..][..4]) {
                    *s += f64::from(v);
                }
            }
        }
        (sum.map(|s| s / 64.0), r.stats.stacks_deferred)
    };
    // Room for one plane's stack: the K plane's is past it. Colors of their own in each document.
    let ([_, _, _, k], deferred) = planes(0.9, 0.6, Some(64 * 64 * 2));
    assert!(deferred > 0, "the K plane's stack is past the budget and counted (K {k:.1})");
    let ([c, _, _, k], deferred) = planes(0.85, 0.7, None);
    assert_eq!(deferred, 0, "no budget, nothing deferred");
    assert!((c - 0.85 * 127.5).abs() <= 4.0 && (k - 0.7 * 127.5).abs() <= 4.0, "both planes stacked: C {c:.1} K {k:.1}");
}

/// Past the frame's budget, a large enlarged stack looks up whether its images are black and white
/// at most once more in that frame, not once more for every image of it.
#[test]
fn a_stack_past_the_budget_is_not_looked_at_again_that_frame() {
    const N: usize = 48;
    let colors: Vec<Color> = (0..N).map(|i| Color::rgb(0.3 + 0.5 * (i as f32 / N as f32), 0.45, 0.8 - 0.5 * (i as f32 / N as f32))).collect();
    // Pixels of their own for each image, so each is scanned on its own.
    let d = stacked_by(66, &colors, |i, x, y| (x * 7 + y * 3) % N as u32 == i as u32);
    let mut r = Renderer::new();
    r.set_stack_budget(1);
    let opts = RenderOptions::default();
    // Each frame scans one image more: ten frames leave ten answers kept.
    for _ in 0..10 {
        let _ = mean_by(&mut r, &d, 16.0, &opts);
    }
    r.stack_bilevel_lookups = 0;
    let _ = mean_by(&mut r, &d, 16.0, &opts);
    assert!(r.stats.stacks_deferred > 0, "still past the budget");
    assert!(r.stack_bilevel_lookups <= N, "{} lookups for {N} images", r.stack_bilevel_lookups);
}

/// A frame checks the stacks it keeps against the document's layers once, not once for each image
/// it draws.
#[test]
fn a_frame_checks_the_stacks_kept_once() {
    const N: usize = 48;
    let colors: Vec<Color> = (0..N).map(|i| Color::rgb(0.25 + 0.5 * (i as f32 / N as f32), 0.4, 0.75 - 0.5 * (i as f32 / N as f32))).collect();
    let d = stacked_by(60, &colors, |i, x, y| (x + y) % 2 == (i % 2) as u32);
    let mut r = Renderer::new();
    let opts = RenderOptions::default();
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    r.stack_validations.set(0);
    let _ = mean_by(&mut r, &d, 1.0, &opts);
    let checks = r.stack_validations.get();
    assert!(checks <= 1, "{checks} checks for {N} images");
}

#[test]
fn clipped_image_fast_path_respects_hidden_objects() {
    use std::sync::Arc;
    let mut d = stacked_by(16, &[Color::BLACK], |_, _, _| true);
    let image = d.layers[0].children().unwrap().last().unwrap().clone();
    let mut mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 16.0, 16.0)), Appearance::default());
    mask.set_clipping_path(true);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![image.clone(), Arc::new(mask)], clip: true });
    *d.node_mut(d.layers[0].id).unwrap().children_mut().unwrap() = vec![Arc::new(group)];
    for hidden in [false, true] {
        let mut opts = RenderOptions::default();
        if hidden {
            opts.hidden.insert(image.id);
        }
        let r = Renderer::new().render(&d, 16, 16, Affine::IDENTITY, &opts);
        assert_eq!(r.pixel(8, 8)[3] > 128, !hidden);
    }
}

/// An opaque colorized image over another on its grid covers the image below, its white pixels painting paper, so no red from the image below shows, shrunk or not.
#[test]
fn an_opaque_colorized_image_covers_the_image_below_on_its_grid() {
    let red = Color::rgb(1.0, 0.0, 0.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let mut d = stacked(64, &[(red, 0), (blue, 1)]);
    let top = d.layers[0].children().and_then(|c| c.last()).map(|n| n.id).unwrap();
    d.node_mut(top).unwrap().extras_mut().colorize_opaque = true;
    for image_mips in [false, true] {
        let opts = RenderOptions { image_mips, ..Default::default() };
        let got = mean(&d, 1.0, &opts);
        // Half blue, half white: the red shows only as part of the white.
        assert!(close(got, [127.5, 127.5, 255.0], 6.0), "mips {image_mips}: {got:?}");
    }
}

/// Opaque tint members occlude by source alpha, including when masks follow them on the grid.
#[test]
fn opaque_tint_members_hide_lower_masks_before_averaging_the_stack() {
    // GUARDS: excluding an opaque middle member leaked the lower red mask into the mip.
    for (gray, alpha) in [0, 127, 255].into_iter().flat_map(|gray| [96, 255].map(|alpha| (gray, alpha))) {
        let mut d = stacked(64, &[(Color::rgb(1.0, 0.0, 0.0), 0), (Color::rgb(0.0, 1.0, 0.0), 0), (Color::rgb(0.0, 0.0, 1.0), 1)]);
        let middle = d.layers[0].children().unwrap()[2].id;
        let n = d.node_mut(middle).unwrap();
        n.extras_mut().colorize_opaque = true;
        let NodeKind::Image(im) = &n.kind else { panic!("image") };
        let key = im.key.clone();
        let mut png = vec![];
        let samples: Vec<_> = (0..64 * 64).flat_map(|i| [gray, if (i % 64 + i / 64) % 2 == 0 { alpha } else { 0 }]).collect();
        image::GrayAlphaImage::from_raw(64, 64, samples).unwrap().write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        d.images.insert(key.clone(), ImageBlob::png(png));
        let a = f64::from(alpha) / 255.0;
        let want = [((1.0 - a) * 255.0 + a * f64::from(gray)) / 2.0, a * 127.5, (255.0 + a * f64::from(gray)) / 2.0];
        let mut r = Renderer::new();
        for image_mips in [true, false] {
            let opts = RenderOptions { image_mips, ..Default::default() };
            let got = mean_by(&mut r, &d, 1.0, &opts);
            assert!(close(got, want, 4.0), "gray {gray}, mips {image_mips}: {got:?}, expected {want:?}");
            let warm = mean_by(&mut r, &d, 1.0, &opts);
            assert!(close(warm, want, 4.0), "cached: {warm:?}");
        }
        // An unreadable member cannot leave a failed or incomplete stack cached after repair.
        let good = d.images.insert(key.clone(), ImageBlob::png(vec![1, 2, 3])).unwrap();
        let failed = mean_by(&mut r, &d, 1.0, &RenderOptions::default());
        assert!(!close(failed, want, 4.0), "the missing middle image changes the result: {failed:?}");
        d.images.insert(key, good);
        let repaired = mean_by(&mut r, &d, 1.0, &RenderOptions::default());
        assert!(close(repaired, want, 4.0), "after repair: {repaired:?}");
        // Changing only the opaque flag changes occlusion and must invalidate cached lower mips.
        d.node_mut(middle).unwrap().extras_mut().colorize_opaque = false;
        let got = mean_by(&mut r, &d, 1.0, &RenderOptions::default());
        let fresh = mean(&d, 1.0, &RenderOptions::default());
        let covered = a * (1.0 - f64::from(gray) / 255.0);
        let mask_mean = [127.5 * (1.0 - covered), 127.5 * covered, 127.5];
        assert!(close(got, mask_mean, 4.0), "mask after opaque tint: {got:?}, expected {mask_mean:?}");
        assert!(close(got, fresh, 1.0), "changed coverage: {got:?}, fresh {fresh:?}");
    }
}

/// Adding a clear image on the same grid cannot change a reduced image's tint curve.
#[test]
fn opaque_tint_mips_match_a_stack_with_a_clear_member() {
    // GUARDS: reducing grayscale before nonlinear tint conversion changed standalone colors.
    use vectorcraft_color::cms::{self, Cms, ColorSettings};
    let settings = ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() };
    cms::with_active(Arc::new(Cms::new(&settings).unwrap()), || {
        for color in [Color::cmyk(0.5, 0.0, 0.0, 0.5), Color::lab(50.0, 80.0, 70.0)] {
            for opaque in [true, false] {
                for alpha in [96, 255] {
                    let mut alone = stacked_by(64, &[color], |_, x, y| (x + y) % 2 == 0);
                    let mut together = stacked_by(64, &[color, Color::gray(0.0)], |i, x, y| i == 0 && (x + y) % 2 == 0);
                    let mut png = Vec::new();
                    let samples = (0..64 * 64).flat_map(|i| [if (i % 64 + i / 64) % 2 == 0 { 0 } else { 255 }, alpha]).collect();
                    image::GrayAlphaImage::from_raw(64, 64, samples)
                        .unwrap()
                        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .unwrap();
                    for d in [&mut alone, &mut together] {
                        let id = d.layers[0].children().unwrap()[1].id;
                        d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
                        d.images.insert("ink0".into(), ImageBlob::png(png.clone()));
                    }
                    let mut r = Renderer::new();
                    for px in [1.0, 0.5] {
                        let opts = RenderOptions { image_mips: true, smooth_images: false, ..Default::default() };
                        let stacked = mean(&together, px, &opts);
                        for kept_images_only in [false, true] {
                            let got = mean_by(&mut r, &alone, px, &RenderOptions { kept_images_only, ..opts.clone() });
                            assert!(
                                close(got, stacked, 2.0),
                                "{color:?}, opaque {opaque}, alpha {alpha}, scale {px}, kept {kept_images_only}: {got:?} vs {stacked:?}"
                            );
                        }
                    }
                    let opts = RenderOptions { image_mips: true, ..Default::default() };
                    let good = alone.images.insert("ink0".into(), ImageBlob::png(vec![1, 2, 3])).unwrap();
                    let failed = mean_by(&mut r, &alone, 1.0, &opts);
                    alone.images.insert("ink0".into(), good);
                    let repaired = mean_by(&mut r, &alone, 1.0, &opts);
                    assert!(!close(failed, repaired, 2.0), "unreadable source must not reuse tinted mips");
                    assert!(close(repaired, mean(&together, 1.0, &opts), 2.0), "repaired source must recover converted mips");
                }
            }
        }
    });
}

/// A black and a cyan layer sharing a checkerboard of single pixels, exported shrunk from a CMYK
/// document drawn by ink planes, come out the color the same layers export as in an RGB document
/// (#10546): the inks that share each output pixel side by side are shown before they are averaged,
/// not converted from their average, which comes out lighter.
#[test]
fn cmyk_exports_show_fine_black_and_cyan_as_an_rgb_document_does() {
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let rgb = stacked(64, &[(black, 0), (cyan, 1)]);
    let mut cmyk = rgb.clone();
    cmyk.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let export = RenderOptions { background: Some([255; 4]), skip_templates: true, precise: true, supersample: true, ..Default::default() };
    let page = Rect::new(0.0, 0.0, 16.0, 16.0);
    for px in [0.25, 1.0] {
        let want = mean_of(&Renderer::new().render_region_with(&rgb, page, px, &export));
        let got = mean_of(&Renderer::new().render_region_with(&cmyk, page, px, &export));
        assert!(close(got, want, 4.0), "{px} px/pt: CMYK {got:?}, RGB {want:?}");
    }
}

/// A CMYK PSD's layers are drawn at the merged image's supersampling, also where a layer, being
/// smaller, could afford finer: the layer then shows the colors the merged image shows. The
/// export is 8,200 pixels wide, so three times is the most the 32,768-pixel side allows, and its
/// image, 0.23 pixels a pixel, would take five.
#[test]
fn a_cmyk_psd_draws_its_layers_at_the_merged_images_supersampling() {
    use crate::encode::jpeg::ColorModel;
    use crate::encode::psd::PsdOptions;
    let mut d = Document::new(8_200.0, 4.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    d.images.insert("k".into(), ImageBlob::new("image/tiff", bilevel_tiff(16, 16, |x, y| (x + y) % 2 == 0)));
    let im = ImageObject {
        key: "k".into(),
        width: 16,
        height: 16,
        xf: Affine::translate((0.3, 0.45)) * Affine::scale(0.23),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    let layer = Some(d.layers[0].id);
    d.insert(layer, 0, n).unwrap();
    let o = encode::RasterExportOptions {
        ppi: 72.0,
        psd: PsdOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..PsdOptions::default() },
        ..Default::default()
    };
    crate::renderer::SUPERSAMPLED_BY.with(|v| v.borrow_mut().clear());
    let file = Renderer::new().export_region(&d, Rect::new(0.0, 0.0, 8_200.0, 4.0), encode::RasterFormat::Psd, &o).unwrap();
    let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
    assert!(psd.iter_layers().any(|l| !l.record.rect.is_empty()), "a layer with pixels");
    let factors = crate::renderer::SUPERSAMPLED_BY.with(|v| v.take());
    assert!(factors.len() >= 4 && factors.iter().all(|k| *k == 3), "the merged image's colors and inks, then the layer's: {factors:?}");
}

/// A CMYK PSD layer of a partly transparent black image finer than its pixels keeps solid black
/// ink wherever it paints: the layer's alpha and its inks are drawn at the same supersampling, so
/// dividing one by the other gives the image's own K100. The image is uneven and off the pixel
/// grid, so the two would differ pixel by pixel at different supersampling.
#[test]
fn a_cmyk_psd_layer_of_fine_black_keeps_its_black_ink() {
    use crate::encode::jpeg::ColorModel;
    use crate::encode::psd::PsdOptions;
    let mut d = Document::new(16.0, 16.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    let black = |x: u32, y: u32| (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 7 < 3;
    d.images.insert("k".into(), ImageBlob::new("image/tiff", bilevel_tiff(64, 64, black)));
    let im = ImageObject {
        key: "k".into(),
        width: 64,
        height: 64,
        xf: Affine::translate((0.3, 0.45)) * Affine::scale(0.23),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    let layer = Some(d.layers[0].id);
    d.insert(layer, 0, n).unwrap();
    for ppi in [18.0, 36.0] {
        let o = encode::RasterExportOptions {
            ppi,
            psd: PsdOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..PsdOptions::default() },
            ..Default::default()
        };
        let file = Renderer::new().export_region(&d, Rect::new(0.0, 0.0, 16.0, 16.0), encode::RasterFormat::Psd, &o).unwrap();
        let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
        let layer = psd.iter_layers().find(|l| !l.record.rect.is_empty()).expect("a layer with pixels");
        let (alpha, k) = (layer.channel_bytes(-1).unwrap(), layer.channel_bytes(3).unwrap());
        assert!(alpha.iter().any(|a| (1..255).contains(a)), "{ppi} ppi: partly transparent, alpha {alpha:?}");
        // Inverted: 0 is solid ink.
        let painted: Vec<u8> = alpha.iter().zip(&k).filter(|(a, _)| **a > 0).map(|(_, k)| 255 - k).collect();
        assert!(!painted.is_empty() && painted.iter().all(|k| *k >= 250), "{ppi} ppi: black ink where it paints, got {painted:?}");
    }
}
