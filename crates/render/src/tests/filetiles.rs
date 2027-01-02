//! Images past the memory one image may take: they are kept at reduced size, and where they are drawn
//! larger than that, the tiles in view are read from the file.

use super::*;
use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

/// The side of the test images: two tiles, the second ending inside a block of a halved image.
const SIDE: u32 = 1201;

/// What one image may take: 5.8 MB as RGBA is past it, and it is kept at 387 × 387 pixels.
const ALLOWANCE: u64 = 600_000;

/// The color of a pixel, different from its neighbors'. `mark` keeps the image of a test its own,
/// since every test shares the store.
fn color(x: u32, y: u32, mark: u8) -> [u8; 3] {
    [(x % 7 * 30) as u8, (y % 5 * 50) as u8, ((x + y) % 2 * 200) as u8 + mark]
}

fn pattern(mark: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(SIDE, SIDE, |x, y| image::Rgb(color(x, y, mark)));
    encoded(image::DynamicImage::ImageRgb8(img), image::ImageFormat::Png)
}

/// The PNG `file` with an alpha channel: its rows take enough bytes for the last saved place to be in its lower half.
fn with_alpha(file: &[u8]) -> Vec<u8> {
    let img = image::load_from_memory(file).unwrap().to_rgba8();
    encoded(image::DynamicImage::ImageRgba8(img), image::ImageFormat::Png)
}

/// A document of the image `file`, a point for each of its pixels.
fn document(file: Vec<u8>) -> Document {
    document_of(file, (SIDE, SIDE))
}

/// [`document`] of a file of `width` × `height` pixels.
fn document_of(file: Vec<u8>, (width, height): (u32, u32)) -> Document {
    let mut d = Document::new(f64::from(width), f64::from(height));
    d.images.insert("large".into(), ImageBlob::png(file));
    let id = d.alloc_id();
    let im = ImageObject { key: "large".into(), width, height, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

/// The colors of the 100 × 100 device pixels from (`at`, `at`) at `scale`, row by row.
fn view(d: &Document, scale: f64, at: u32, opts: &RenderOptions) -> Vec<[u8; 3]> {
    with_allowance(ALLOWANCE, || drawn_whole(d, scale, at, opts))
}

/// [`view`] with the usual limit, which holds the test images whole.
fn drawn_whole(d: &Document, scale: f64, at: u32, opts: &RenderOptions) -> Vec<[u8; 3]> {
    let to = Affine::translate((-f64::from(at), -f64::from(at))) * Affine::scale(scale);
    let r = Renderer::new().render(d, 100, 100, to, opts);
    (0..100 * 100).map(|i| r.pixel(i % 100, i / 100)).map(|p| [p[0], p[1], p[2]]).collect()
}

/// Reencodes a PNG as interlaced while preserving its color and alpha samples.
fn interlaced(file: &[u8]) -> Vec<u8> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
    let decoded = image::load_from_memory(file).unwrap();
    let (layout, samples) = if decoded.color().has_alpha() {
        (ChannelLayout::Rgba, decoded.to_rgba8().into_raw())
    } else {
        (ChannelLayout::Rgb, decoded.to_rgb8().into_raw())
    };
    let img = Image::from_u8(decoded.width(), decoded.height(), layout, samples).unwrap();
    encode(&img, Format::Png, &EncodeOptions { png_interlaced: true, ..Default::default() }).unwrap()
}

/// How many pixels of `file` past the limit, in a document that `look` changes, are drawn otherwise than
/// those of the same image drawn whole, and how often the file was read.
fn drawn_otherwise(file: &[u8], look: impl Fn(&mut Document), (scale, at): (f64, u32), opts: &RenderOptions) -> (usize, u64) {
    let made = |file: Vec<u8>| {
        let mut d = document(file);
        look(&mut d);
        d
    };
    let whole = drawn_whole(&made(interlaced(file)), scale, at, &RenderOptions { kept_images_only: false, ..opts.clone() });
    assert!(whole.windows(2).any(|p| p[0] != p[1]), "the image shows");
    let decodes = image_decodes();
    let tiled = view(&made(file.to_vec()), scale, at, opts);
    let read = image_decodes() - decodes;
    (tiled.iter().zip(&whole).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 1)).count(), read)
}

/// The image's node in a [`document`].
fn image_id(d: &Document) -> vectorcraft_doc::NodeId {
    d.layers[0].children().unwrap()[0].id
}

/// Outline mode shows the file's pixels in gray, also in the next frame of kept images.
#[test]
fn an_image_past_the_limit_shows_its_own_pixels_in_outline_mode() {
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    let look = |d: &mut Document| d.setup.outline_images = true;
    let file = pattern(10);
    assert_eq!(drawn_otherwise(&file, look, (1.0, 980), &opts), (0, 2), "the smaller copy, and the four tiles in one pass");
    assert_eq!(drawn_otherwise(&file, look, (1.0, 980), &RenderOptions { kept_images_only: true, ..opts }), (0, 0), "kept");
}

/// A color adjustment recolors the file's pixels before they are averaged.
#[test]
fn a_recolored_image_past_the_limit_is_made_from_its_own_pixels() {
    let look = |d: &mut Document| {
        let curve = serde_json::json!({"points": [[0, 40], [128, 60], [255, 250]]});
        let effect = vectorcraft_doc::Effect { id: "adjust.curves".into(), params: curve, visible: true };
        let id = image_id(d);
        d.node_mut(id).unwrap().appearance.effects.push(effect);
    };
    assert_eq!(drawn_otherwise(&pattern(11), look, (1.0, 980), &hard_pixels()).0, 0, "at its size");
    assert_eq!(drawn_otherwise(&pattern(12), look, (0.5, 450), &hard_pixels()).0, 0, "halved");
}

/// Tile reads apply both the image and group adjustments and keep different chains apart.
#[test]
fn tiles_apply_nested_adjustments_in_order() {
    let mark = 19;
    let mut d = document(pattern(mark));
    let id = image_id(&d);
    let image = d.layers[0].children().unwrap()[0].clone();
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![image], clip: false });
    let curve =
        |points: [[u8; 2]; 2]| vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": points }), visible: true };
    group.appearance.effects.push(curve([[0, 0], [255, 128]]));
    d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(group);
    let want: Vec<_> =
        (0..100 * 100).map(|i| color(980 + i % 100, 980 + i / 100, mark).map(|c| (((255 - u32::from(c)) * 128 + 127) / 255) as u8)).collect();
    let decodes = image_decodes();
    d.node_mut(id).unwrap().appearance.effects = vec![curve([[0, 255], [255, 0]])];
    assert!(near(&view(&d, 1.0, 980, &hard_pixels()), &want));
    assert_eq!(image_decodes() - decodes, 2, "the reduced copy and the tiles");
    d.node_mut(id).unwrap().appearance.effects = vec![curve([[0, 60], [255, 60]])];
    assert!(near(&view(&d, 1.0, 980, &hard_pixels()), &[[30; 3]; 100 * 100]));
    assert_eq!(image_decodes() - decodes, 3, "the changed chain's tiles");
}

/// Tile reads match the full-image adjustment chain for pixels with different alpha values.
#[test]
fn tiled_adjustments_match_full_image_translucent_pixels() {
    let img = image::RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let [r, g, b] = color(x, y, 22);
        image::Rgba([r, g, b, [9, 11, 255][(x % 3) as usize]])
    });
    let file = encoded(image::DynamicImage::ImageRgba8(img), image::ImageFormat::Png);
    let look = |d: &mut Document| {
        let curve = |points| vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": points }), visible: true };
        let id = image_id(d);
        d.node_mut(id).unwrap().appearance.effects.push(curve(vec![[0, 0], [25, 0], [28, 255], [255, 255]]));
        let image = d.layers[0].children().unwrap()[0].clone();
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![image], clip: false });
        group.appearance.effects.push(curve(vec![[0, 0], [255, 128]]));
        d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(group);
    };
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    assert_eq!(drawn_otherwise(&file, look, (1.0, 980), &opts), (0, 2));
}

/// The pieces of a bent image show the file's pixels, whose tiles are read in one pass for all of them.
#[test]
fn a_bent_image_past_the_limit_shows_its_own_pixels() {
    for (masked, mark) in [(false, 13), (true, 14)] {
        let look = |d: &mut Document| {
            let n = Node::clone(&d.layers[0].children().unwrap()[0]);
            let NodeKind::Image(im) = &n.kind else { panic!("the image") };
            let bent = vectorcraft_doc::live::mesh_warp_image(&n, im, &|p| p, 4, false, masked);
            d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(bent);
        };
        let (off, read) = drawn_otherwise(&pattern(mark), look, (1.0, 980), &hard_pixels());
        // A pixel on the line between two pieces can take its neighbor's color.
        assert!(off < 300, "masked {masked}: {off} pixels of the smaller copy");
        assert_eq!(read, 2, "masked {masked}: the smaller copy, and the tiles of all pieces in one pass");
    }
}

/// Outline mode draws the whole image of each piece, not only the part under the piece.
#[test]
fn a_bent_image_past_the_limit_shows_its_own_pixels_in_outline_mode() {
    let look = |d: &mut Document| {
        d.setup.outline_images = true;
        let n = Node::clone(&d.layers[0].children().unwrap()[0]);
        let NodeKind::Image(im) = &n.kind else { panic!("the image") };
        let bend = |p: craft_geom::Point| craft_geom::Point::new(p.x + p.x * p.y / 12_000.0, p.y);
        let bent = vectorcraft_doc::live::mesh_warp_image(&n, im, &bend, 20, false, false);
        d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(bent);
    };
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    let (off, read) = drawn_otherwise(&pattern(17), look, (1.0, 980), &opts);
    assert!(off < 300, "{off} pixels of the smaller copy");
    assert_eq!(read, 2, "the smaller copy, and the tiles of all pieces in one pass");
}

/// Outline mode reads a piece's image even when its clipping path is outside the view.
#[test]
fn outline_mode_reads_tiles_outside_a_warp_pieces_clip() {
    let look = |d: &mut Document| clip_warp_piece(d, Rect::new(10.0, 10.0, 40.0, 40.0));
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    assert_eq!(drawn_otherwise(&pattern(18), look, (1.0, 1080), &opts), (0, 2));
}

/// A partial tile of a warped image needs room for its actual pixels.
#[test]
fn a_warp_piece_reads_an_edge_tile_when_it_fits() {
    let file = pattern(21);
    let bounds = Rect::new(1050.0, 1050.0, 1190.0, 1190.0);
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    let mut whole = document(interlaced(&file));
    clip_warp_piece(&mut whole, bounds);
    let want = drawn_whole(&whole, 1.0, 1080, &opts);
    let mut tiled = document(file);
    clip_warp_piece(&mut tiled, bounds);
    let decodes = image_decodes();
    let shown = paint::with_decode_room(2_000_000, || view(&tiled, 1.0, 1080, &opts));
    assert!(near(&shown, &want));
    assert_eq!(image_decodes() - decodes, 2);
}

/// A warp piece uses the remaining room for its drawing window and grayscale conversion.
#[test]
fn a_warp_piece_does_not_charge_for_held_tiles_again() {
    let mut d = document(pattern(23));
    view(&d, 1.0, 160, &hard_pixels());
    clip_warp_piece(&mut d, Rect::new(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)));
    let group = d.layers[0].children().unwrap()[0].id;
    d.node_mut(group).unwrap().extras_mut().warp_piece = true;
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    let want = (0..100 * 100)
        .map(|i| {
            let [r, g, b] = color(160 + i % 100, 160 + i / 100, 23).map(f32::from);
            [(0.2126 * r + 0.7152 * g + 0.0722 * b + 0.5) as u8; 3]
        })
        .collect::<Vec<_>>();
    let decodes = image_decodes();
    // One tile takes 4 MiB. The first draw adds a window and gray tile, and the second reuses the gray tile.
    for room in [9_000_000, 5_000_000] {
        let shown = paint::with_decode_room(room, || view(&d, 1.0, 160, &opts));
        assert!(near(&shown, &want), "{room} bytes");
    }
    assert_eq!(image_decodes(), decodes);
}

/// A standalone piece reads its tiles even when a mesh prepass would have refused them.
#[test]
fn a_warp_piece_reads_its_tiles_without_a_prepass() {
    let mut d = document(pattern(24));
    clip_warp_piece(&mut d, Rect::new(150.0, 150.0, 280.0, 280.0));
    let group = d.layers[0].children().unwrap()[0].id;
    d.node_mut(group).unwrap().extras_mut().warp_piece = true;
    let opts = hard_pixels();
    let want = (0..100 * 100).map(|i| color(160 + i % 100, 160 + i / 100, 24)).collect::<Vec<_>>();
    let decodes = image_decodes();
    // The clipped window fits beside one tile, but the prepass reserves room for two.
    let reduced = paint::with_decode_room(6_000_000, || view(&d, 1.0, 160, &opts));
    assert!(!near(&reduced, &want));
    assert_eq!(image_decodes() - decodes, 1);

    let image = &d.layers[0].children().unwrap()[0].children().unwrap()[1];
    let shown =
        with_allowance(ALLOWANCE, || Renderer::new().render_node_with(&d, image, 100, 100, Affine::translate((-160.0, -160.0)), &opts).unwrap());
    let shown: Vec<_> = (0..100 * 100).map(|i| shown.pixel(i % 100, i / 100)).collect();
    assert_eq!(shown, want.iter().map(|&[r, g, b]| [r, g, b, 255]).collect::<Vec<_>>());
    assert_eq!(image_decodes() - decodes, 2);
}

/// Nothing is read of the file of a hidden image in a shown piece.
#[test]
fn a_hidden_image_in_a_warp_piece_reads_no_tiles() {
    let mut d = document(pattern(29));
    clip_warp_piece(&mut d, Rect::new(150.0, 150.0, 280.0, 280.0));
    let image = d.layers[0].children().unwrap()[0].children().unwrap()[1].id;
    let reads = |d: &Document| {
        let before = image_decodes();
        view(d, 1.0, 160, &hard_pixels());
        image_decodes() - before
    };
    d.node_mut(image).unwrap().visible = false;
    assert_eq!(reads(&d), 0);
    d.node_mut(image).unwrap().visible = true;
    assert_ne!(reads(&d), 0, "the piece is in view");
}

/// Wraps the image in a clipping group marked as a warp piece and enables Outline images.
fn clip_warp_piece(d: &mut Document, bounds: Rect) {
    d.setup.outline_images = true;
    clip_at(d, bounds);
    let id = image_id(d);
    d.node_mut(id).unwrap().extras_mut().warp_piece = true;
}

/// So do the pieces that outline mode draws an image with moved corners in.
#[test]
fn an_image_with_moved_corners_past_the_limit_is_read_once_in_outline_mode() {
    let look = |d: &mut Document| {
        d.setup.outline_images = true;
        let id = image_id(d);
        let corners = [(0.0, 0.0), (1201.0, 0.0), (1190.0, 1201.0), (10.0, 1201.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        d.node_mut(id).unwrap().set_image_corners(corners).unwrap();
    };
    let opts = RenderOptions { outline: true, ..hard_pixels() };
    let (off, read) = drawn_otherwise(&pattern(15), look, (1.0, 980), &opts);
    assert!(off < 300, "{off} pixels of the smaller copy");
    assert_eq!(read, 2, "the smaller copy, and the tiles of all pieces in one pass");
}

/// Whether pixel (`x`, `y`) of plate `mark` is black: noise, which a PNG can't make small.
fn is_black(x: u32, y: u32, mark: u32) -> bool {
    let mixed = (x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ mark.wrapping_mul(0xC2B2_AE3D)).wrapping_mul(0x27D4_EB2F);
    (mixed ^ (mixed >> 15)).wrapping_mul(0x1656_67B1) >> 31 == 0
}

/// A black and white image.
fn plate(mark: u32) -> Vec<u8> {
    let img = image::GrayImage::from_fn(SIDE, SIDE, |x, y| image::Luma([if is_black(x, y, mark) { 0 } else { 255 }]));
    encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png)
}

/// Adds a second image, `file`, on the grid of the first: red and blue plates of a separation.
fn stacked_with(d: &mut Document, file: Vec<u8>, opaque: bool) {
    let id = image_id(d);
    let mut above = Node::clone(d.node(id).unwrap());
    above.id = d.alloc_id();
    d.images.insert("above".into(), ImageBlob::png(file));
    let NodeKind::Image(im) = &mut above.kind else { panic!("the image") };
    im.key = "above".into();
    above.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    d.node_mut(id).unwrap().extras_mut().colorize_opaque = opaque;
    d.insert(Some(d.layers[0].id), 1, above).unwrap();
}

/// Halved, colorized images on one grid cover each pixel as their files' pixels together do. At its
/// size and larger, a stack of black and white images keeps hard pixels.
#[test]
fn stacked_images_past_the_limit_are_made_from_their_own_pixels() {
    let above = plate(1);
    let whole_above = interlaced(&above);
    for (opaque, mark) in [(false, 2), (true, 3)] {
        let below = plate(mark);
        let drawn = |scale: f64, at: u32| {
            let opts = RenderOptions { background: Some([255; 4]), image_mips: true, ..Default::default() };
            let (mut whole, mut tiled) = (document(interlaced(&below)), document(below.clone()));
            stacked_with(&mut whole, whole_above.clone(), opaque);
            stacked_with(&mut tiled, above.clone(), opaque);
            near(&view(&tiled, scale, at, &opts), &drawn_whole(&whole, scale, at, &opts))
        };
        assert!(drawn(0.5, 450), "opaque {opaque}: halved");
        assert!(drawn(1.5, 900), "opaque {opaque}: enlarged");
    }
}

/// Finding whether a stack is black and white takes the rows it reads from the frame's budget: one row of an
/// image that has a color in it, and all rows of black and white images.
#[test]
fn a_bilevel_scan_of_a_stack_charges_for_the_rows_it_reads() {
    let (row, file) = (u64::from(SIDE), u64::from(SIDE).pow(2));
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    for (what, below, above, work) in [("colors", pattern(27), pattern(28), row), ("black and white", plate(67), plate(68), 2 * file)] {
        let mut d = document(below);
        stacked_with(&mut d, above, false);
        let mut r = Renderer::new();
        r.set_stack_budget(u64::MAX);
        with_allowance(ALLOWANCE, || r.render(&d, 100, 100, Affine::scale(1.5), &opts));
        assert_eq!(r.stack_work(), work, "{what}");
    }
}

/// Making a stack's tiles leaves a reduced copy of every ink for views outside those tiles.
#[test]
fn a_stack_keeps_every_ink_for_the_next_view() {
    let mut d = document(plate(7));
    stacked_with(&mut d, plate(8), false);
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    let decodes = image_decodes();
    view(&d, 0.5, 0, &opts);
    assert_eq!(image_decodes() - decodes, 3, "the stack's tiles and two reduced copies");
    let kept = view(&d, 1.0, 1080, &RenderOptions { kept_images_only: true, ..opts });
    assert_eq!([0, 2].map(|c| kept.iter().any(|p| p[c].saturating_sub(p[1]) > 30)), [true; 2]);
    assert_eq!(image_decodes() - decodes, 3);
}

/// Complementary plates cover the page in a kept view that uses a reduced stack mip.
#[test]
fn a_kept_reduced_stack_covers_the_page() {
    let plate = |inverse: bool| {
        let img = image::GrayImage::from_fn(SIDE, SIDE, |x, y| {
            // The alternating bands stay binary when reduced to 387 pixels.
            let black = if y < 128 { is_black(x, y, 16) } else { (x * 387 / SIDE).is_multiple_of(2) };
            image::Luma([if black == inverse { 255 } else { 0 }])
        });
        encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png)
    };
    let mut d = document(plate(false));
    stacked_with(&mut d, plate(true), false);
    let opts = RenderOptions { background: Some([255; 4]), image_mips: true, ..Default::default() };
    let mut r = Renderer::new();
    let decodes = image_decodes();
    r.set_stack_budget(2 * u64::from(SIDE).pow(2));
    with_allowance(ALLOWANCE, || r.render(&d, 100, 100, Affine::scale(0.5), &opts));
    assert_eq!(r.stats.stacks_deferred, 0);
    assert_eq!(image_decodes() - decodes, 3);

    r.set_stack_budget(u64::MAX);
    with_allowance(ALLOWANCE, || r.render(&d, 100, 100, Affine::scale(0.5), &opts));
    let kept = view(&d, 0.125, 48, &RenderOptions { kept_images_only: true, ..opts });
    let other: Vec<_> = kept.iter().filter(|&&[r, g, b]| g > 2 || r.abs_diff(127) > 2 || b.abs_diff(128) > 2).collect();
    assert_eq!((kept.len(), other), (100 * 100, vec![]));
    assert_eq!(image_decodes() - decodes, 3);
}

/// The room for stack tiles counts their dimensions at the mip being drawn.
#[test]
fn a_stack_reads_its_partial_mip_tiles_when_they_fit() {
    let (below, above) = (plate(9), plate(10));
    let mut whole = document(interlaced(&below));
    stacked_with(&mut whole, interlaced(&above), false);
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    let want = drawn_whole(&whole, 0.5, 450, &opts);
    let mut tiled = document(below);
    stacked_with(&mut tiled, above, false);
    let decodes = image_decodes();
    // The two 601 × 601 tiles and the drawing window fit in 6 MB.
    let shown = paint::with_decode_room(6_000_000, || view(&tiled, 0.5, 450, &opts));
    assert!(near(&shown, &want));
    assert_eq!(image_decodes() - decodes, 3);
}

/// A stack draws every cached tile when there is room for the drawing windows.
#[test]
fn a_stack_reuses_its_tiles_when_only_the_windows_fit() {
    let mut d = document(plate(11));
    stacked_with(&mut d, plate(12), false);
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    let draw = || view(&d, 0.5, 450, &opts);
    let before = image_decodes();
    let want = draw();
    let decodes = image_decodes();
    assert_eq!(decodes - before, 3);
    // Each image's window spans one 601 × 601 tile and takes about 1.4 MB.
    assert_eq!(paint::with_decode_room(3_000_000, draw), want);
    assert_ne!(paint::with_decode_room(2_000_000, draw), want, "neither image draws its tiles when only one window fits");
    assert_eq!(image_decodes(), decodes);
}

/// A frame that draws only made stacks defers a missing tile even when it has a reduced mip.
#[test]
fn a_made_stacks_frame_defers_a_missing_tile() {
    let mut d = document(plate(13));
    stacked_with(&mut d, plate(14), false);
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    let mut r = Renderer::new();
    let reduced = with_allowance(ALLOWANCE, || r.render(&d, 100, 100, Affine::scale(0.25), &opts));
    assert_ne!(reduced.pixel(50, 50), [255; 4]);

    r.set_made_stacks_only(true);
    let opts = RenderOptions { kept_images_only: true, ..opts };
    let decodes = image_decodes();
    let deferred = with_allowance(ALLOWANCE, || r.render(&d, 100, 100, Affine::scale(0.5), &opts));
    assert_eq!(r.stats.stacks_deferred, 2);
    assert_eq!(deferred.pixel(50, 50), [255; 4]);
    assert_eq!(image_decodes(), decodes);
}

/// The images of a stack wider than 65,535 pixels are halved together too: two that cover each pixel
/// between them leave nothing of the page below.
#[test]
fn a_very_wide_stack_past_the_limit_covers_the_page_when_halved() {
    let (w, h) = (70_000, 210);
    let plate = |white: bool| {
        let img = image::GrayImage::from_fn(w, h, |x, y| image::Luma([if is_black(x, y, 6) == white { 255 } else { 0 }]));
        encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png)
    };
    let mut d = document_of(plate(false), (w, h));
    stacked_with(&mut d, plate(true), false);
    let opts = RenderOptions { background: Some([255; 4]), image_mips: true, ..Default::default() };
    // More than the 1.5 MB that reading its rows takes, less than the image's 59 MB.
    let shown = with_allowance(3_000_000, || drawn_whole(&d, 0.5, 0, &opts));
    let most = [0, 1, 2].map(|c| shown.iter().map(|p| p[c]).max());
    assert!(most[0] > Some(100) && most[2] > Some(100), "both inks show: {most:?}");
    assert!(most[1] <= Some(2), "the page shows: {most:?}");
}

/// A limit on image work counts the pixels of the file that are recolored, not the fewer ones made of
/// them.
#[test]
fn recoloring_a_halved_image_past_the_limit_is_charged_for_the_files_pixels() {
    use vectorcraft_effects::render_allowance::{self, Allowance};
    let mut d = document(pattern(16));
    let id = image_id(&d);
    let curve = serde_json::json!({"points": [[0, 40], [255, 250]]});
    let effect = vectorcraft_doc::Effect { id: "adjust.curves".into(), params: curve, visible: true };
    d.node_mut(id).unwrap().appearance.effects.push(effect);
    // The tile of 601 × 601 pixels is made of all 1.44 million pixels of the file.
    for (pixels, refused) in [(1_300_000, true), (4_000_000, false)] {
        let allowance = Allowance { images: 10, pixels, refused: false };
        let (_, left) = render_allowance::with_allowance(allowance, || view(&d, 0.5, 450, &hard_pixels()));
        assert_eq!(left.refused, refused, "{pixels} pixels");
    }
}

/// Tile reads charge the source pixels for every adjustment in a chain.
#[test]
fn tiled_adjustments_charge_for_the_whole_chain() {
    use vectorcraft_effects::render_allowance::{self, Allowance};
    let mut d = document(pattern(25));
    let id = image_id(&d);
    let curve =
        |points: [[u8; 2]; 2]| vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": points }), visible: true };
    d.node_mut(id).unwrap().appearance.effects.push(curve([[0, 255], [255, 0]]));
    let image = d.layers[0].children().unwrap()[0].clone();
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![image], clip: false });
    group.appearance.effects.push(curve([[0, 0], [255, 128]]));
    d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(group);
    let decodes = image_decodes();
    let allowance = Allowance { images: 10, pixels: 2 * u64::from(SIDE).pow(2) - 1, refused: false };
    let (_, left) = render_allowance::with_allowance(allowance, || view(&d, 0.5, 450, &hard_pixels()));
    assert_eq!((left.refused, image_decodes() - decodes), (true, 1));
}

/// One pass over the files of a stack makes the tiles of all its images, when there is room.
#[test]
fn the_tiles_of_a_stack_need_room_for_each_image() {
    let files = [plate(4), plate(5)].map(|file| paint::StackFile { bytes: Arc::new(file), recolor: Vec::new() });
    let tint = |rgb| images::Tint { rgb, conversion: None, direct: false, plates: None, paper: None };
    let tints = [tint([255, 0, 0]), tint([0, 0, 255])];
    let read = |files: &[paint::StackFile], room| {
        let known = paint::stack_places(files);
        with_allowance(ALLOWANCE, || paint::with_decode_room(room, || paint::decode_stack_tiles(files, &known, &tints, 1, &[(0, 0)])))
    };
    // Two images of 601 × 601 pixels take 2.9 MB.
    assert!(read(&files, 2_800_000).is_none());
    let decodes = image_decodes();
    let sizes: Vec<_> = read(&files, 6_000_000).unwrap().iter().flatten().map(|pm| (pm.width(), pm.height())).collect();
    assert_eq!((sizes, image_decodes() - decodes), (vec![(601, 601); 2], 1));
    assert!(read(&files[..1], 6_000_000).is_none(), "a tint without an image");
}

/// Stack tile reads require matching files, a supported mip level, and readable rows.
#[test]
fn stack_tiles_reject_invalid_or_canceled_reads() {
    let file = |bytes| paint::StackFile { bytes: Arc::new(bytes), recolor: Vec::new() };
    let bottom = file(plate(17));
    let upper = file(plate(18));
    let smaller = image::GrayImage::from_fn(SIDE, SIDE - 1, |x, y| image::Luma([if is_black(x, y, 19) { 0 } else { 255 }]));
    let different = file(encoded(image::DynamicImage::ImageLuma8(smaller), image::ImageFormat::Png));
    let short = file(upper.bytes[..upper.bytes.len() / 2].to_vec());
    let tints = [images::Tint::OPAQUE, images::Tint::OPAQUE];
    let tiles = [(0, 0)];
    let read =
        |files: &[paint::StackFile], mip| paint::decode_stack_tiles(files, &paint::stack_places(files), &tints, mip, &tiles).map(|made| made.len());
    with_allowance(ALLOWANCE, || {
        paint::with_decode_room(6_000_000, || {
            let bottom = || paint::StackFile { bytes: bottom.bytes.clone(), recolor: Vec::new() };
            assert_eq!(read(&[bottom(), different], 1), None);
            assert_eq!(read(&[bottom(), short], 1), None);
            let lower = |files: &[paint::StackFile]| {
                paint::decode_stack_tiles(files, &paint::stack_places(files), &tints, 0, &[(1, 1)]).map(|made| made.len())
            };
            let short = file(upper.bytes[..upper.bytes.len() / 2].to_vec());
            assert_eq!(lower(&[bottom(), short]), None, "cut short above the tile");
            let files = [bottom(), upper];
            assert_eq!([read(&files, 1), lower(&files)], [Some(1); 2]);
            assert_eq!(read(&files, 17), None);
            assert!(!paint::stack_tiles_fit(&files, 17, &tiles));
            let token = vectorcraft_doc::cancel::CancelToken::new();
            token.cancel();
            assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || [read(&files, 1), lower(&files)]), [None; 2]);
        })
    });
}

fn hard_pixels() -> RenderOptions {
    RenderOptions { smooth_images: false, image_mips: true, ..Default::default() }
}

fn near(a: &[[u8; 3]], b: &[[u8; 3]]) -> bool {
    a.len() == b.len() && a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= 1)
}

/// At its own size, every pixel in view is the file's, across the corner where four tiles meet. The
/// tiles are read once, and a frame of kept images draws them.
#[test]
fn an_image_past_the_limit_shows_its_own_pixels_where_it_is_enlarged() {
    let d = document(pattern(1));
    let want: Vec<_> = (0..100 * 100).map(|i| color(980 + i % 100, 980 + i / 100, 1)).collect();
    let decodes = image_decodes();
    assert!(near(&view(&d, 1.0, 980, &hard_pixels()), &want), "read");
    assert_eq!(image_decodes(), decodes + 2, "the smaller copy, and the four tiles in one pass");
    assert!(near(&view(&d, 1.0, 980, &hard_pixels()), &want), "kept");
    let kept = RenderOptions { kept_images_only: true, ..hard_pixels() };
    assert!(near(&view(&d, 1.0, 980, &kept), &want), "a frame of kept images");
    assert_eq!(image_decodes(), decodes + 2);
}

/// A frame of kept images draws the smaller copy while the tiles in its view aren't read yet, also when
/// the image was first drawn enlarged.
#[test]
fn an_image_first_drawn_enlarged_has_a_copy_for_the_next_view() {
    let d = document(pattern(5));
    view(&d, 1.0, 0, &hard_pixels());
    let decodes = image_decodes();
    let kept = view(&d, 1.0, 980, &RenderOptions { kept_images_only: true, ..hard_pixels() });
    assert_eq!(image_decodes(), decodes);
    // The light box of an image that isn't decoded has one color.
    assert!(kept.windows(2).any(|p| p[0] != p[1]), "the copy");
}

/// Switching to Outline mode keeps a gray preview for regions whose tiles are still missing.
#[test]
fn changing_the_look_keeps_a_preview_without_reading_the_file_again() {
    let mut d = document(pattern(20));
    d.setup.outline_images = true;
    view(&d, 1.0, 0, &hard_pixels());
    let outline = RenderOptions { outline: true, ..hard_pixels() };
    let decodes = image_decodes();
    view(&d, 1.0, 0, &outline);
    let kept = view(&d, 1.0, 1080, &RenderOptions { kept_images_only: true, ..outline.clone() });
    assert_eq!(image_decodes(), decodes);
    let reduced = paint::with_decode_room(200_000, || view(&d, 1.0, 1080, &outline));
    assert!(reduced.windows(2).any(|p| p[0] != p[1]));
    assert!(near(&kept, &reduced));

    let (key, _, _) = blobs::blob_key(&d.images["large"]);
    images::store().remove(&key);
    view(&d, 1.0, 0, &outline);
    assert_eq!(image_decodes(), decodes);
}

/// The mip of an adjusted opaque preview averages tinted samples.
#[test]
fn an_adjusted_opaque_preview_tints_before_averaging() {
    let (w, h) = (4200, 64);
    let img = image::GrayImage::from_fn(w, h, |x, y| image::Luma([if x < 32 { if x % 4 < 2 { 0 } else { 255 } } else { color(x, y, 26)[2] }]));
    let mut d = document_of(encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png), (w, h));
    let id = image_id(&d);
    let n = d.node_mut(id).unwrap();
    n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::lab(50.0, 80.0, 70.0))));
    n.extras_mut().colorize_opaque = true;
    // An adjustment on a colorized image changes its color, not its pixels: the image is given the
    // name of recolored pixels itself.
    let NodeKind::Image(im) = &mut n.kind else { panic!("the image") };
    im.key = "adjusted".into();
    let effect = vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": [[0, 255], [255, 0]] }), visible: true };
    let mut r = Renderer::new();
    r.adjusted_image("large", "adjusted".into(), 7_061, &vectorcraft_effects::color_map(&[effect]).unwrap());
    with_allowance(1_056_000, || r.render(&d, 100, 64, Affine::IDENTITY, &hard_pixels()));
    let adjust = r.adjusts.values().next().map(|(_, hash, _)| *hash);
    assert!(adjust.is_some());
    let key = images::ImageKey { adjust, ..blobs::blob_key(&d.images["large"]).0 };
    let pm = images::store().peek(&key).unwrap();
    let tint = crate::renderer::image_tint(&d, d.node(id).unwrap(), crate::ink::Ink::Display, None).unwrap();
    let want = images::stacked_region(&[pm], std::slice::from_ref(&tint), 1, (0, 0, 2, 2)).unwrap();
    let preview = images::store().peek(&images::ImageKey { tint: Some(tint), mip: 1, ..key }).unwrap();
    assert_eq!(preview.sample(0, 0), want[0].sample(0, 0));
}

/// At half its size, each pixel is the mean of the four it covers.
#[test]
fn an_image_past_the_limit_is_halved_from_its_own_pixels() {
    let d = document(pattern(2));
    let mean = |x: u32, y: u32| {
        let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| color(x * 2 + i, y * 2 + j, 2).map(u32::from));
        [0, 1, 2].map(|c| (four.iter().map(|p| p[c]).sum::<u32>() / 4) as u8)
    };
    let want: Vec<_> = (0..100 * 100).map(|i| mean(450 + i % 100, 450 + i / 100)).collect();
    assert!(near(&view(&d, 0.5, 450, &hard_pixels()), &want));
}

/// The smaller copy is drawn where it is as fine as the device pixels, and where there is no room for
/// the tiles.
#[test]
fn the_smaller_copy_is_drawn_where_the_tiles_are_not() {
    let own = |d: &Document| {
        let blob = &d.images["large"];
        let key = images::ImageKey { tile: Some((0, 0)), own_grid: true, ..blobs::blob_key(blob).0 };
        images::store().peek(&key).is_some()
    };
    let d = document(pattern(3));
    view(&d, 0.25, 0, &hard_pixels());
    assert!(!own(&d) && blobs::blob_key(&d.images["large"]).2 == Some((387, 387)), "drawn small");
    // The copy, 599,076 bytes, and the reader's buffers fit; four tiles of 5.8 MB don't.
    let room = 2_000_000;
    let drawn = paint::with_decode_room(room, || view(&d, 1.0, 980, &hard_pixels()));
    assert!(!own(&d), "no room");
    let want: Vec<_> = (0..100 * 100).map(|i| color(980 + i % 100, 980 + i / 100, 3)).collect();
    assert!(!near(&drawn, &want), "the smaller copy is less sharp");
}

#[test]
fn a_clipped_window_needs_room_for_the_whole_tiles_it_intersects() {
    let d = clipped(document(pattern(6)));
    let draw = |room| paint::with_decode_room(room, || view(&d, 1.0, 0, &hard_pixels()));
    let whole_tiles = draw(6_000_000);
    let small_copy = draw(2_000_000);
    let at = 20 * 100 + 20;
    assert!(near(&whole_tiles[at..at + 10], &(20..30).map(|x| color(x, 20, 6)).collect::<Vec<_>>()));
    assert!(!near(&small_copy[at..at + 10], &whole_tiles[at..at + 10]));
}

fn clipped(mut d: Document) -> Document {
    clip_at(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0));
    d
}

/// Clips the image to the rectangle at `bounds`.
fn clip_at(d: &mut Document, bounds: Rect) {
    let image = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let mut clip = rect_node(d, bounds, Paint::None, Paint::None, 0.0);
    clip.set_clipping_path(true);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), image], clip: true });
    d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(group);
}

#[test]
fn a_clipped_tinted_tile_needs_room_for_the_converted_tile() {
    let mut d = document(pattern(7));
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    let d = clipped(d);
    // On white: the colorized pixels differ in their opacity alone.
    let opts = RenderOptions { background: Some([255; 4]), ..hard_pixels() };
    let draw = |room| paint::with_decode_room(room, || view(&d, 1.0, 0, &opts));
    let small_copy = draw(5_000_000);
    let whole_tile = draw(10_000_000);
    let at = 20 * 100 + 20;
    let red = whole_tile[at..at + 10].iter().filter(|p| p[0] > p[1] && p[1] == p[2]).count();
    assert_eq!(red, 10);
    assert!(!near(&small_copy[at..at + 10], &whole_tile[at..at + 10]));
}

#[test]
fn a_one_pixel_wide_png_uses_tiles_when_its_copy_is_shorter() {
    let height = 160_000;
    let gray = |y| if y % 2 == 0 { 20 } else { 220 };
    let img = image::GrayImage::from_fn(1, height, |_, y| image::Luma([gray(y)]));
    let mut d = document(encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png));
    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("the image") };
    (im.width, im.height) = (1, height);
    let opts = RenderOptions { image_mips: false, ..hard_pixels() };
    let shown = paint::with_decode_room(2_000_000, || view(&d, 1.0, 0, &opts));
    assert!((0..100).all(|y| shown[y as usize * 100][0].abs_diff(gray(y)) <= 1));
}

/// The tiles in view are drawn where there is room for them and not for the smaller copy.
#[test]
fn the_tiles_are_drawn_without_room_for_the_smaller_copy() {
    // 17.6 MB as RGBA; the copy takes 12 MB, and the tile in view and the window it is drawn from 8.4 MB.
    let img = image::GrayImage::from_fn(2100, 2100, |x, y| image::Luma([(x % 7 * 30 + y % 5 * 10) as u8]));
    let mut d = document(encoded(image::DynamicImage::ImageLuma8(img), image::ImageFormat::Png));
    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("the image") };
    (im.width, im.height) = (2100, 2100);
    let render = || Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &hard_pixels());
    let r = with_allowance(12_000_000, || paint::with_decode_room(10_000_000, render));
    let off = (0..100 * 100).map(|i| (i % 100, i / 100)).find(|&(x, y)| r.pixel(x, y)[0].abs_diff((x % 7 * 30 + y % 5 * 10) as u8) > 1);
    assert_eq!(off, None);
    assert_eq!(blobs::blob_key(&d.images["large"]).2, None, "no copy");
}

#[test]
fn tiles_are_drawn_when_the_preview_decode_is_refused_for_room() {
    let height = 240_000;
    let gray = |y: u32| ((y * 73 + y / 257) % 241 + 7) as u8;
    let img = image::ImageBuffer::from_fn(1, height, |_, y| image::Rgb([u16::from(gray(y)) * 257; 3]));
    let mut d = document(encoded(image::DynamicImage::ImageRgb16(img), image::ImageFormat::Png));
    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("the image") };
    (im.width, im.height) = (1, height);
    let file = &d.images["large"].bytes;
    // The preview estimate fits, but the whole-image room check runs before the fallback.
    let room = 850_000;
    with_allowance(1_000_000, || {
        assert!(paint::tiled_sizes(file).unwrap().copy_bytes + 3072 < room);
        paint::with_decode_room(room, || {
            assert_eq!(paint::decode_pixmap_or_why(file).err(), Some(paint::Undecoded::NoRoom));
            let failures = crate::decode_failures();
            let shown = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &hard_pixels());
            assert!((0..100).all(|y| shown.pixel(0, y)[0].abs_diff(gray(y)) <= 1));
            assert_eq!(crate::decode_failures(), failures);
        });
    });
}

#[test]
fn tiles_need_room_for_accumulators_and_tint_tables() {
    let file = Arc::new(pattern(9));
    with_allowance(ALLOWANCE, || {
        let sizes = paint::tiled_sizes(&file).unwrap();
        let scratch = sizes.copy_bytes - u64::from(sizes.reduced.0) * u64::from(sizes.reduced.1) * 4;
        let side = u64::from(images::TILE);
        let edge = u64::from(SIDE) - side;
        let pixels = scratch + (side + edge) * edge * 4;
        let accumulators = (side + edge) * 40;
        let tables = 2 * 256 * 3 * 4;
        let read = |room, tint| paint::with_decode_room(room, || paint::decode_tiles(&file, &[(0, (0, 1)), (0, (1, 1))], &[], tint));
        assert!(read(pixels + accumulators - 1, None).is_none());
        assert!(read(pixels + accumulators, None).is_some());
        let tint = images::Tint::OPAQUE;
        assert!(read(pixels + accumulators + tables - 1, Some(&tint)).is_none());
        assert!(read(pixels + accumulators + tables, Some(&tint)).is_some());
    });
}

#[test]
fn a_bilevel_scan_needs_room_for_a_full_width_accumulator() {
    let file = Arc::new(pattern(8));
    let scan = |room| with_allowance(ALLOWANCE, || paint::with_decode_room(room, || paint::rows_bilevel(&file, &[], paint::Stencil::Coverage, None)));
    assert_eq!(scan(560_000), None);
    assert_eq!(scan(650_000), Some(false));
}

/// A bilevel scan charges the file's pixels when it recolors them.
#[test]
fn a_recolored_bilevel_scan_charges_the_files_pixels() {
    use vectorcraft_effects::render_allowance::{self, Allowance};
    let file = Arc::new(plate(15));
    let effect = vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": [[0, 0], [255, 0]] }), visible: true };
    let maps = [Arc::new(vectorcraft_effects::color_map(&[effect]).unwrap())];
    let pixels = u64::from(SIDE) * u64::from(SIDE);
    let scan = |budget, recolor: &[Arc<_>]| {
        let allowance = Allowance { images: 0, pixels: budget, refused: false };
        let (answer, left) = render_allowance::with_allowance(allowance, || {
            with_allowance(ALLOWANCE, || paint::rows_bilevel(&file, recolor, paint::Stencil::Coverage, None))
        });
        (answer, left.pixels, left.refused)
    };
    assert_eq!(scan(pixels - 1, &maps), (None, pixels - 1, true));
    assert_eq!(scan(pixels, &maps), (Some(true), 0, false));
    assert_eq!(scan(0, &[]), (Some(true), 0, false));
    let chain = [maps[0].clone(), maps[0].clone()];
    assert_eq!(scan(pixels, &chain), (None, 0, true));
    assert_eq!(scan(2 * pixels, &chain), (Some(true), 0, false));
}

/// A binary stencil allows clear white and refuses partly transparent white.
#[test]
fn a_binary_stencil_requires_binary_alpha() {
    let scan = |alpha| {
        let img = image::RgbaImage::from_fn(SIDE, SIDE, |x, y| {
            let value = if is_black(x, y, 20) { 0 } else { 255 };
            image::Rgba(if (x, y) == (0, 0) { [255, 255, 255, alpha] } else { [value, value, value, 255] })
        });
        let bytes = Arc::new(encoded(image::DynamicImage::ImageRgba8(img), image::ImageFormat::Png));
        with_allowance(ALLOWANCE, || paint::rows_bilevel(&bytes, &[], paint::Stencil::Binary, None))
    };
    assert_eq!([scan(128), scan(0)], [Some(false), Some(true)]);
}

/// The inks of a test image, each pixel's different from its neighbors'.
fn ink_pattern(mark: u8) -> vectorcraft_doc::cmyk::Inks {
    let data = (0..SIDE).flat_map(|y| (0..SIDE).flat_map(move |x| [(x % 7 * 30) as u8, (y % 5 * 50) as u8, mark, ((x + y) % 2 * 120) as u8]));
    vectorcraft_doc::cmyk::Inks::new(SIDE, SIDE, data.collect()).unwrap()
}

/// The rows of a CMYK image are decoded in groups, so a bilevel scan that ends at the first row counts all
/// rows.
#[test]
fn a_bilevel_scan_of_inks_counts_every_row() {
    let blob = ImageBlob::cmyk_tiff(&ink_pattern(36)).unwrap();
    let lut = ink::display_lut().0;
    let mut read = 0;
    let answer = with_allowance(ALLOWANCE, || paint::counted_rows_bilevel(&blob.bytes, &[], paint::Stencil::Coverage, Some(&lut), &mut read));
    assert_eq!((answer, read), (Some(false), u64::from(SIDE)));
}

/// Two [`document`]s of a CMYK image of `inks` in a document of colors `mode`. Their files differ, so
/// that the store doesn't share their pixels.
fn ink_documents(inks: &vectorcraft_doc::cmyk::Inks, mode: vectorcraft_doc::ColorMode) -> [Document; 2] {
    [None, Some((144.0, 144.0))].map(|ppi| {
        let mut d = document(Vec::new());
        d.color_mode = mode;
        d.images.insert("large".into(), ImageBlob::cmyk_tiff_at(inks, ppi).unwrap());
        d
    })
}

/// A CMYK image past the limit shows its own pixels, as other images do, through the display table.
#[test]
fn a_cmyk_image_past_the_limit_shows_its_own_pixels() {
    let [large, whole] = ink_documents(&ink_pattern(31), vectorcraft_doc::ColorMode::Rgb);
    let before = decode_failures();
    for (scale, at, reads) in [(1.0, 980, 2), (0.5, 450, 1)] {
        let decodes = image_decodes();
        let shown = view(&large, scale, at, &hard_pixels());
        assert_eq!(image_decodes() - decodes, reads, "the smaller copy once, and the tiles in one pass at {scale}");
        let want = drawn_whole(&whole, scale, at, &hard_pixels());
        assert!(want.windows(2).any(|p| p[0] != p[1]), "the image shows");
        assert!(near(&shown, &want), "at {scale}");
    }
    assert_eq!(decode_failures(), before);
}

#[test]
fn cmyk_tiles_show_through_the_embedded_profile() {
    use vectorcraft_color::cms::{self, Cms, ColorSettings};

    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let active = Arc::new(Cms::new(&ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap());
    let inks = ink_pattern(35);
    let [mut large, whole] = [None, Some((144.0, 144.0))].map(|ppi| {
        let mut d = document(Vec::new());
        d.color_mode = vectorcraft_doc::ColorMode::Rgb;
        d.images.insert("large".into(), ImageBlob::cmyk_tiff_with_icc_at(&inks, Some(&icc), ppi).unwrap());
        let id = image_id(&d);
        d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
        d
    });
    cms::with_active(active, || {
        let opts = RenderOptions { image_mips: false, ..hard_pixels() };
        let shown = view(&large, 1.0, 980, &opts);
        let key = blobs::blob_key_with(&large.images["large"], true).0;
        let tile = images::ImageKey { tile: Some((0, 0)), own_grid: true, ..key };
        assert!(blobs::lookup(&tile, false).is_some());
        assert!(near(&shown, &drawn_whole(&whole, 1.0, 980, &opts)));
        let id = image_id(&large);
        large.node_mut(id).unwrap().extras_mut().embedded_profile = false;
        assert!(!near(&shown, &view(&large, 1.0, 980, &opts)));
    });
}

/// A first tile read rejects a short compressed strip even when its byte range fits in the file.
#[test]
fn a_first_cmyk_tile_read_without_mips_refuses_a_short_strip() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, TiffCompression, encode};

    let size = (128, SIDE);
    let samples = vec![73; (size.0 * size.1 * 4) as usize];
    let image = Image::from_u8(size.0, size.1, ChannelLayout::Cmyk, samples).unwrap();
    let options = EncodeOptions { tiff_compression: TiffCompression::PackBits, ..Default::default() };
    let file = encode(&image, Format::Tiff, &options).unwrap();
    let d = |file| {
        let mut d = document_of(Vec::new(), size);
        d.images.insert("large".into(), ImageBlob::new("image/tiff", file));
        d
    };
    let tile_key = |d: &Document| {
        let (key, _, size) = blobs::blob_key(&d.images["large"]);
        assert_eq!(size, None, "first read");
        images::ImageKey { tile: Some((0, 0)), own_grid: true, ..key }
    };
    let opts = RenderOptions { image_mips: false, ..hard_pixels() };
    let intact = d(file.clone());
    let key = tile_key(&intact);
    let _ = view(&intact, 1.0, 0, &opts);
    assert!(blobs::lookup(&key, false).is_some(), "the first tile was read");
    let intact_blob = &intact.images["large"];
    let (w, h) = with_allowance(ALLOWANCE, || reduced_size(&intact_blob.bytes)).unwrap();
    assert_eq!(blobs::blob_key(intact_blob).2, Some((u16::try_from(w).unwrap(), u16::try_from(h).unwrap())));

    let tiff = craft_tiff::Tiff::parse(&file).unwrap();
    let ifd = &tiff.ifds[0];
    let first = |tag| ifd.value(tag).unwrap().to_u64_vec()[0] as usize;
    let offset = first(craft_tiff::tags::STRIP_OFFSETS);
    let count = first(craft_tiff::tags::STRIP_BYTE_COUNTS);
    let mut file = file;
    file[offset..offset + count].fill(128); // PackBits no-ops.
    let rows = vectorcraft_doc::cmyk::InkRows::open(&file).unwrap();
    assert_eq!(
        rows.read(|top, inks| {
            assert_eq!((top, inks[0]), (0, [0; 4]));
            std::ops::ControlFlow::Break(())
        }),
        Some(Ok(()))
    );
    let short = d(file);
    let key = tile_key(&short);
    let before = decode_failures();
    let _ = view(&short, 1.0, 0, &opts);
    assert!(blobs::lookup(&key, false).is_none(), "no tile with zero-filled rows");
    assert!(decode_failures() > before);
}

/// The inks and the separation preview of a CMYK image past the limit come from its own inks, not from
/// its displayed colors separated again: in tiles, halved tiles and the smaller copy.
#[test]
fn a_cmyk_image_past_the_limit_paints_its_own_inks() {
    // Inks that separating their displayed color would not give back; the cyan varies, so that the
    // compressed file is long enough for its pixels.
    let data = (0..SIDE * SIDE).flat_map(|i| [(i.wrapping_mul(2_654_435_761) >> 30) as u8, 102, 255, 140]).collect();
    let inks = vectorcraft_doc::cmyk::Inks::new(SIDE, SIDE, data).unwrap();
    let [large, whole] = ink_documents(&inks, vectorcraft_doc::ColorMode::Cmyk);
    let region = |scale: f64, at: f64| Rect::new(at, at, at + 100.0 / scale, at + 100.0 / scale);
    for (scale, at) in [(1.0, 1080.0), (1.0, 980.0), (0.5, 980.0), (0.1, 980.0)] {
        let drawn = || with_allowance(ALLOWANCE, || Renderer::new().render_region_inks(&large, region(scale, at), scale, &hard_pixels()));
        let made = drawn();
        assert_eq!(made.len(), 100 * 100 * 4, "four inks a pixel at {scale}");
        let px = made.as_chunks::<4>().0.get(20 * 100 + 20).unwrap();
        let off = px.iter().zip([1u8, 102, 255, 140]).map(|(a, b)| a.abs_diff(b)).max();
        assert!(off.is_some_and(|off| off <= 2), "{px:?} at {scale}");
        let decodes = image_decodes();
        assert_eq!(drawn(), made);
        assert_eq!(image_decodes(), decodes, "kept at {scale}");
    }
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), ..hard_pixels() };
    for (scale, at) in [(1.0, 980), (1.0, 1080), (0.5, 450)] {
        let want = drawn_whole(&whole, scale, at, &opts);
        assert!(near(&view(&large, scale, at, &opts), &want), "the black plate at {scale}");
    }
}

/// The smaller copy of a CMYK image past the limit keeps its inks, and its tiles are left out while the
/// store has none of them.
#[test]
fn the_inks_of_a_cmyk_image_past_the_limit_are_found_for_its_pixels() {
    let blob = ImageBlob::cmyk_tiff(&ink_pattern(32)).unwrap();
    with_allowance(ALLOWANCE, || {
        let (key, pm) = blobs::blob_pixmap(&blob, false).unwrap();
        assert!(u32::from(pm.width()) < SIDE);
        let inks = ink::sized_key_inks(&key, Some(&blob), (pm.width(), pm.height()), &key).unwrap().unwrap();
        assert_eq!(inks.size(), (u32::from(pm.width()), u32::from(pm.height())));
        let yellow: Vec<u8> = inks.iter().map(|p| p[2]).collect();
        assert_eq!(yellow, vec![32; pm.data().len()]);
        let tile = images::ImageKey { tile: Some((0, 0)), own_grid: true, ..key };
        let before = decode_failures();
        assert!(ink::sized_key_inks(&tile, Some(&blob), (1024, 1024), &tile).is_err());
        assert!(DecodeFailures::since(before).no_room_for(&blob));
    });
}

/// Without room to read the inks of a CMYK image past the limit in parts, its pixels and its inks are
/// reported as left out for want of memory for its inks.
#[test]
fn inks_past_the_limit_without_room_are_reported_as_lacking_memory() {
    let blob = ImageBlob::cmyk_tiff(&ink_pattern(34)).unwrap();
    let (key, _, _) = blobs::blob_key(&blob);
    let pixels = || assert!(blobs::blob_pixmap(&blob, false).is_none());
    let inks = || assert!(ink::sized_key_inks(&key, Some(&blob), (100, 100), &key).is_err());
    for draw in [&pixels as &dyn Fn(), &inks] {
        let before = decode_failures();
        with_allowance(ALLOWANCE, || paint::with_decode_room(1_000, draw));
        let failed = DecodeFailures::since(before);
        assert_eq!(decode_failures() - before, 1, "counted once");
        assert!(failed.no_room_for(&blob) && failed.no_memory_for_inks());
    }
}

#[test]
fn a_darkened_cmyk_copy_matches_the_darkened_whole_image() {
    let side = 400;
    let inks = vectorcraft_doc::cmyk::Inks::new(side, side, [59, 131, 203, 41].repeat((side * side) as usize)).unwrap();
    let darkened = |blob: &ImageBlob| {
        let (key, pm) = blobs::blob_pixmap(blob, false).unwrap();
        let (_, dark) = ink::ink_image(&key, &pm, Ink::Display.darkened(0.25), Some(blob), false).unwrap();
        assert_ne!(pm.data()[0], dark.data()[0]);
        dark
    };
    let large = ImageBlob::cmyk_tiff(&inks).unwrap();
    let whole = ImageBlob::cmyk_tiff_at(&inks, Some((144.0, 144.0))).unwrap();
    let shown = with_allowance(ALLOWANCE, || darkened(&large));
    let want = darkened(&whole);
    assert_eq!(u32::from(want.width()), side);
    assert!(shown.width() < want.width());
    assert_eq!(shown.data(), &want.data()[..shown.data().len()]);
}

/// Finding whether a CMYK image is black and white looks at the pixels its inks show.
#[test]
fn a_bilevel_scan_of_inks_uses_the_pixels_they_show() {
    let blob = ImageBlob::cmyk_tiff(&ink_pattern(33)).unwrap();
    let lut = ink::display_lut().0;
    let effect = vectorcraft_doc::Effect { id: "adjust.curves".into(), params: serde_json::json!({ "points": [[0, 0], [255, 0]] }), visible: true };
    let black = [Arc::new(vectorcraft_effects::color_map(&[effect]).unwrap())];
    let scan = |recolor: &[Arc<_>], lut| with_allowance(ALLOWANCE, || paint::rows_bilevel(&blob.bytes, recolor, paint::Stencil::Opaque, lut));
    assert_eq!([scan(&[], Some(&*lut)), scan(&black, Some(&*lut)), scan(&black, None)], [Some(false), Some(true), None]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || scan(&black, Some(&*lut))), None);
}

/// An opaque colorized CMYK image past the limit is colorized from the pixels its inks show.
#[test]
fn an_opaque_colorized_cmyk_image_past_the_limit_shows_its_own_pixels() {
    let [mut large, mut whole] = ink_documents(&ink_pattern(34), vectorcraft_doc::ColorMode::Rgb);
    for d in [&mut large, &mut whole] {
        let id = image_id(d);
        let mut extras = d.node_mut(id).unwrap().extras_mut();
        extras.colorize = Some(Box::new(Paint::solid(Color::rgb(0.8, 0.1, 0.1))));
        extras.colorize_opaque = true;
    }
    let want = drawn_whole(&whole, 1.0, 980, &hard_pixels());
    assert!(near(&view(&large, 1.0, 980, &hard_pixels()), &want));
}

/// A block at the image's edge is the mean of the pixels it has. Tiles aren't read after a cancel, and
/// not from a file cut short above their end.
#[test]
fn tiles_end_with_the_image() {
    let file = Arc::new(pattern(4));
    let read = |bytes: &Arc<Vec<u8>>, tiles: &[(u32, u32)]| {
        let tiles: Vec<_> = tiles.iter().map(|tile| (1, *tile)).collect();
        with_allowance(ALLOWANCE, || paint::decode_tiles(bytes, &tiles, &[], None))
    };
    let made = read(&file, &[(0, 0)]).expect("read");
    let last = made[0].sample(600, 600);
    assert_eq!((made[0].width(), made[0].height(), [last.r, last.g, last.b]), (601, 601, color(1200, 1200, 4)));
    assert!(read(&file, &[(1, 0)]).is_none(), "past the image");
    assert!(read(&Arc::new(file[..file.len() / 2].to_vec()), &[(0, 0)]).is_none(), "cut short");
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    assert!(vectorcraft_doc::cancel::scope(&token, None, || read(&file, &[(0, 0)])).is_none(), "canceled");
}

/// The rows of image files that `read` reads or passes over, and what it makes.
fn rows_read<T>(read: impl FnOnce() -> T) -> (u64, T) {
    let before = paint::ROWS_READ.get();
    let made = read();
    (paint::ROWS_READ.get() - before, made)
}

/// The color of each pixel of `tiles`.
fn colors(tiles: &[Pixmap]) -> Vec<[u8; 4]> {
    tiles.iter().flat_map(|pm| pm.data().iter().map(|p| [p.r, p.g, p.b, p.a])).collect()
}

/// Tiles at the bottom of a file that was read before are made without its upper rows, and have the pixels
/// they have when it is read from the top. A read without room for the places it passes keeps none.
#[test]
fn a_later_read_of_tiles_starts_below_the_top_of_the_file() {
    let (roomy, tight) = (64 << 20, 6_000_000);
    let read = |file: &Arc<Vec<u8>>, room, tile| {
        let tiles = || paint::decode_tiles(file, &[(0, tile)], &[], None).expect("read");
        rows_read(|| with_allowance(ALLOWANCE, || paint::with_decode_room(room, tiles)))
    };
    let file = Arc::new(with_alpha(&pattern(41)));
    let (all, _) = read(&file, tight, (0, 1));
    assert_eq!(all, u64::from(SIDE));
    let (again, from_top) = read(&file, roomy, (1, 1));
    assert_eq!(again, all, "nothing was kept without room");
    let (fewer, made) = read(&file, roomy, (1, 1));
    assert!(fewer < all / 2, "{fewer} rows of {all}");
    assert!(colors(&made) == colors(&from_top));
    // Tiles above every place are read from the top.
    let (top, _) = read(&file, roomy, (0, 0));
    assert_eq!(top, u64::from(images::TILE));
    assert_eq!(read(&Arc::new(with_alpha(&pattern(41))), roomy, (1, 1)).0, all, "another buffer");
}

/// Tiles below rows that can't be read, or that a cancel stops the read at, aren't made.
#[test]
fn tiles_below_rows_that_are_not_read_are_not_made() {
    let file = pattern(46);
    let read = |file: &[u8]| {
        let file = Arc::new(file.to_vec());
        rows_read(|| with_allowance(ALLOWANCE, || paint::decode_tiles(&file, &[(0, (1, 1))], &[], None).map(|made| made.len())))
    };
    assert_eq!(read(&file), (u64::from(SIDE), Some(1)));
    let (rows, made) = read(&file[..file.len() / 2]);
    assert!(rows < u64::from(images::TILE) && made.is_none(), "cut short above the tile, after {rows} rows");
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || read(&file)), (0, None));
}

/// The check whether an image is black and white keeps places for the read of its tiles, where there is
/// room for them.
#[test]
fn a_bilevel_scan_keeps_places_for_the_tiles() {
    let rows_after = |room, mark| {
        let img = image::RgbImage::from_fn(SIDE, SIDE, |x, y| image::Rgb([if is_black(x, y, mark) { 0 } else { 255 }; 3]));
        let file = Arc::new(with_alpha(&encoded(image::DynamicImage::ImageRgb8(img), image::ImageFormat::Png)));
        let scan = || paint::rows_bilevel(&file, &[], paint::Stencil::Opaque, None);
        assert_eq!(with_allowance(ALLOWANCE, || paint::with_decode_room(room, scan)), Some(true));
        let tiles = || paint::decode_tiles(&file, &[(0, (1, 1))], &[], None).expect("read");
        rows_read(|| with_allowance(ALLOWANCE, || paint::with_decode_room(64 << 20, tiles))).0
    };
    assert_eq!(rows_after(6_000_000, 47), u64::from(SIDE));
    assert!(rows_after(64 << 20, 48) < u64::from(SIDE) / 2);
}

/// The places of all files stay within their part of the store's budget: those of the file read longest ago
/// go first, and those of a file that are over it alone replace none.
#[test]
fn places_in_files_stay_within_a_part_of_the_budget() {
    let files = [44, 45].map(|mark| Arc::new(pattern(mark)));
    let places = files.each_ref().map(|file| {
        let made = with_allowance(ALLOWANCE, || paint::with_decode_room(64 << 20, || paint::decode_tiles(file, &[(0, (1, 1))], &[], None)));
        assert!(made.is_some());
        images::store().restarts(file)
    });
    let bytes = places[0].bytes();
    assert!(bytes > 0 && bytes <= images::FILE_RESTARTS);
    let mut store = images::ImageStore::new(16 * bytes * 3 / 2);
    for (file, places) in files.iter().zip(&places) {
        store.keep_restarts(file, places.clone());
        assert_eq!(store.restarts(file).bytes(), bytes);
    }
    assert_eq!(store.restarts(&files[0]).bytes(), 0, "read longest ago");
    // A read that uses the places of a file counts, also when it keeps no new ones.
    let mut both = images::ImageStore::new(16 * bytes * 2);
    for (file, places) in files.iter().zip(&places) {
        both.keep_restarts(file, places.clone());
    }
    assert_eq!(both.use_restarts(&files[0]).bytes(), bytes);
    both.set_budget(16 * bytes);
    assert_eq!(files.each_ref().map(|file| both.restarts(file).bytes()), [bytes, 0]);
    // Those of a file that is gone don't count.
    both.set_budget(16 * bytes * 2);
    let gone = Arc::new(files[1].to_vec());
    both.keep_restarts(&gone, places[1].clone());
    drop(gone);
    both.set_budget(16 * bytes);
    assert_eq!(both.restarts(&files[0]).bytes(), bytes);
    store.set_budget(16 * bytes - 1);
    assert_eq!(store.restarts(&files[1]).bytes(), 0);
    // A file with one place, where the others have two.
    let img = image::RgbImage::from_fn(SIDE, 700, |x, y| image::Rgb(color(x, y, 49)));
    let small = Arc::new(encoded(image::DynamicImage::ImageRgb8(img), image::ImageFormat::Png));
    let top = || paint::decode_tiles(&small, &[(0, (0, 0))], &[], None).is_some();
    assert!(with_allowance(ALLOWANCE, || paint::with_decode_room(64 << 20, top)));
    let one = images::store().restarts(&small);
    assert!((1..bytes).contains(&one.bytes()), "{} of {bytes}", one.bytes());
    store.keep_restarts(&small, one.clone());
    store.keep_restarts(&files[0], places[0].clone());
    assert_eq!((store.restarts(&small).bytes(), store.restarts(&files[0]).bytes()), (one.bytes(), 0));
    // The one place of a file whose two are over the limit stays.
    let part = Arc::new(pattern(50));
    let read = |to| {
        let dec = craft_image_codecs::PngDecodeRows::new_streaming(&part[..], &craft_image_codecs::Limits::default()).unwrap();
        let mut rows = dec.seek_rows(0, &craft_image_codecs::PngRestarts::new(images::FILE_RESTARTS)).unwrap();
        while rows.row() < to {
            rows.skip_row().unwrap();
        }
        rows.restarts().clone()
    };
    let (first, both) = (read(SIDE / 2), read(SIDE));
    assert!((1..bytes).contains(&first.bytes()) && both.bytes() == bytes);
    store.keep_restarts(&part, first.clone());
    store.keep_restarts(&part, both);
    assert_eq!(store.restarts(&part).bytes(), first.bytes());
}

/// Rows between the wanted tiles are passed over, and one that can't be read there fails the read.
#[test]
fn tiles_with_rows_between_them_are_read_together() {
    let height = 2 * images::TILE + 100;
    let img = image::RgbImage::from_fn(700, height, |x, y| image::Rgb(color(x, y, 51)));
    let file = encoded(image::DynamicImage::ImageRgb8(img), image::ImageFormat::Png);
    let read = |file: &[u8]| {
        let file = Arc::new(file.to_vec());
        rows_read(|| with_allowance(ALLOWANCE, || paint::decode_tiles(&file, &[(0, (0, 0)), (0, (0, 2))], &[], None)))
    };
    let (rows, made) = read(&file);
    assert_eq!(rows, u64::from(height));
    let tiles = made.expect("read");
    assert_eq!(tiles.len(), 2, "a tile for each one wanted");
    for (tile, top) in tiles.iter().zip([0, 2 * images::TILE]) {
        let c = tile.sample(3, 60);
        assert_eq!([c.r, c.g, c.b], color(3, top + 60, 51));
    }
    // The file is cut in the rows between the tiles.
    let (rows, made) = read(&file[..file.len() * 7 / 10]);
    assert!((u64::from(images::TILE)..2 * u64::from(images::TILE)).contains(&rows) && made.is_none(), "after {rows} rows");
}

/// The tiles of a stack are made from the places kept in each of its files, and the frame's budget is
/// charged for the rows below them. A read without room for the places keeps none.
#[test]
fn a_later_read_of_a_stack_starts_below_the_top_of_its_files() {
    let files = [42, 43].map(|mark| paint::StackFile { bytes: Arc::new(with_alpha(&pattern(mark))), recolor: Vec::new() });
    let tint = |rgb| images::Tint { rgb, conversion: None, direct: false, plates: None, paper: None };
    let tints = [tint([255, 0, 0]), tint([0, 0, 255])];
    let read = |room| {
        // The places leave the store after they were looked up. The read still starts from them.
        let known = paint::stack_places(&files);
        for file in &files {
            images::store().forget_restarts(&file.bytes);
        }
        let tiles = || paint::decode_stack_tiles(&files, &known, &tints, 0, &[(1, 1)]).expect("read").into_iter().flatten().collect::<Vec<_>>();
        rows_read(|| with_allowance(ALLOWANCE, || paint::with_decode_room(room, tiles)))
    };
    let charged = || paint::stack_pixels_read(&paint::stack_places(&files), (SIDE, SIDE), 0, &[(1, 1)]).unwrap() / u64::from(SIDE);
    let side = u64::from(SIDE);
    let (rows, from_top) = read(6_000_000);
    assert_eq!((rows, charged()), (2 * side, 2 * side));
    // One of the two files has places.
    let one = || paint::decode_tiles(&files[0].bytes, &[(0, (1, 1))], &[], None).is_some();
    assert!(with_allowance(ALLOWANCE, || paint::with_decode_room(64 << 20, one)));
    let half = charged();
    assert!((side..side * 3 / 2).contains(&half), "{half} rows");
    let (rows, made) = read(64 << 20);
    assert_eq!((rows, charged()), (half, 2 * (half - side)));
    assert!(colors(&made) == colors(&from_top));
    let (rows, made) = read(64 << 20);
    assert_eq!(rows, 2 * (half - side));
    assert!(colors(&made) == colors(&from_top));
}

/// An image that has to be decoded whole is, past the limit, when the free memory holds it.
#[test]
fn an_image_decoded_whole_past_the_limit_needs_free_memory() {
    let gif = gif([30, 120, 200, 255]);
    let read = |free: Option<u64>| with_free(free, None, || with_allowance(16_000, || paint::decode_pixmap_or_why(&gif)));
    let pm = read(Some(1 << 40)).expect("decoded at reduced size");
    let c = pm.sample(36, 27);
    assert_eq!((pm.width(), pm.height(), [c.r, c.g, c.b]), (73, 54, [30, 120, 200]));
    assert_eq!(read(Some(SPARE_MEMORY + 16_000)).err(), Some(paint::Undecoded::NoRoom), "tried again later");
    assert_eq!(read(None).err(), Some(paint::Undecoded::Unreadable), "free memory unknown");
}

fn gif(color: [u8; 4]) -> Vec<u8> {
    encoded(image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(80, 60, image::Rgba(color))), image::ImageFormat::Gif)
}

#[test]
fn a_gif_past_the_limit_needs_memory_for_its_canvas_and_frame() {
    let gif = gif([30, 120, 200, 255]);
    let read = |free: u64| with_free(Some(SPARE_MEMORY + free), None, || with_allowance(16_000, || paint::decode_pixmap_or_why(&gif)));
    // The copy, canvas and conversion band take 45,208 bytes. The frame takes 19,200 more.
    assert_eq!(read(50_000).err(), Some(paint::Undecoded::NoRoom));
    assert!(read(65_000).is_ok());
}

#[test]
fn an_animated_webp_past_the_limit_needs_its_frame_and_canvas() {
    let (w, h) = (80, 60);
    let still =
        encoded(image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([30, 120, 200, 160]))), image::ImageFormat::WebP);
    let mut file = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0".to_vec();
    let size = [(w - 1) as u8, 0, 0, (h - 1) as u8, 0, 0];
    file.extend(size);
    file.extend(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
    file.extend(b"ANMF");
    let chunks = &still[if &still[12..16] == b"VP8X" { 30 } else { 12 }..];
    assert_eq!(&chunks[..4], b"VP8L");
    file.extend((16 + chunks.len() as u32).to_le_bytes());
    file.extend([0; 6]);
    file.extend(size);
    file.extend([1, 0, 0, 2]);
    file.extend(chunks);
    let len = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&len.to_le_bytes());

    let read = |free| with_free(Some(SPARE_MEMORY + free), None, || with_allowance(16_000, || paint::decode_pixmap_or_why(&file)));
    assert_eq!(read(50_000).err(), Some(paint::Undecoded::NoRoom));
    assert_eq!(read(70_000).err(), Some(paint::Undecoded::NoRoom));
    let pm = read(90_000).expect("the frame and canvas fit");
    assert!(u32::from(pm.width()) < w);
    assert_eq!(pm.sample(0, 0).a, 160);
}

#[test]
fn a_cmyk_jpeg_past_the_allowance_stays_undecodable_with_ample_memory() {
    let mut file = Vec::new();
    jpeg_encoder::Encoder::new(&mut file, 90).encode(&[30, 60, 90, 120].repeat(80 * 60), 80, 60, jpeg_encoder::ColorType::Cmyk).unwrap();
    with_free(Some(1 << 40), None, || {
        assert!(with_allowance(20_000, || paint::decode_pixmap_fit(&file, 40, 30)).is_some());
        with_allowance(16_000, || {
            assert_eq!(paint::reduced_size(&file), None);
            assert_eq!(paint::decode_pixmap_or_why(&file).err(), Some(paint::Undecoded::Unreadable));
        });
    });
}

#[test]
fn a_jpeg_whose_decoded_samples_exceed_the_allowance_needs_free_memory() {
    let file = encoded(image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(80, 60, image::Rgb([30, 120, 200]))), image::ImageFormat::Jpeg);
    check_whole_reduction(&file, 12_000);
}

#[test]
fn an_interlaced_png_whose_decoded_samples_exceed_the_allowance_needs_free_memory() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
    let img = Image::from_u16(80, 60, ChannelLayout::Rgb, &[30 * 257, 120 * 257, 200 * 257].repeat(80 * 60)).unwrap();
    let file = encode(&img, Format::Png, &EncodeOptions { png_interlaced: true, ..Default::default() }).unwrap();
    assert_eq!(file[28], 1);
    check_whole_reduction(&file, 16_000);
}

fn check_whole_reduction(file: &[u8], allowance: u64) {
    let format = craft_image_codecs::detect(file).unwrap();
    let (w, h, sample_bytes) = vectorcraft_doc::decode::decoded_layout(file, format).unwrap();
    assert!(u64::from(w) * u64::from(h) * sample_bytes > allowance);
    let read = |free| with_free(Some(SPARE_MEMORY + free), None, || with_allowance(allowance, || paint::decode_pixmap_or_why(file)));
    let pm = read(1 << 20).expect("decoded at reduced size");
    assert!(u32::from(pm.width()) < w && u32::from(pm.height()) < h);
    let c = pm.sample(0, 0);
    assert!([c.r, c.g, c.b].into_iter().zip([30, 120, 200]).all(|(got, want)| got.abs_diff(want) <= 2));
    assert_eq!(read(allowance).err(), Some(paint::Undecoded::NoRoom));
}

#[test]
fn a_cached_raster_retries_a_large_gif_when_free_memory_recovers() {
    let blob = ImageBlob::new("image/gif", gif([53, 172, 95, 255]));
    let raster = |draw: &dyn Fn()| {
        let (room, mark) = (images::RasterRoom::start(), paint::DecodeMark::now());
        draw();
        mark.take().in_raster(room)
    };
    let memory = |free: u64, check: &dyn Fn()| with_free(Some(SPARE_MEMORY + free), None, check);
    let inner = paint::with_decode_room(100_000, || {
        raster(&|| memory(16_000, &|| with_allowance(16_000, || assert!(blobs::blob_pixmap(&blob, false).is_none()))))
    });
    let outer = paint::with_decode_room(100_000, || raster(&|| inner.count_again()));
    for failed in [&inner, &outer] {
        assert!(failed.no_room_for(&blob));
        memory(30_000, &|| paint::with_decode_room(200_000, || assert!(!failed.has_more_room())));
        memory(100_000, &|| paint::with_decode_room(100_000, || assert!(failed.has_more_room())));
    }
}
