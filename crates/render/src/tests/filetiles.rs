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

/// A document of the image `file`, a point for each of its pixels.
fn document(file: Vec<u8>) -> Document {
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    d.images.insert("large".into(), ImageBlob::png(file));
    let id = d.alloc_id();
    let im =
        ImageObject { key: "large".into(), width: SIDE, height: SIDE, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    d
}

/// The colors of the 100 × 100 device pixels from (`at`, `at`) at `scale`, row by row.
fn view(d: &Document, scale: f64, at: u32, opts: &RenderOptions) -> Vec<[u8; 3]> {
    let to = Affine::translate((-f64::from(at), -f64::from(at))) * Affine::scale(scale);
    let r = with_allowance(ALLOWANCE, || Renderer::new().render(d, 100, 100, to, opts));
    (0..100 * 100).map(|i| r.pixel(i % 100, i / 100)).map(|p| [p[0], p[1], p[2]]).collect()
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
    let image = Arc::clone(&d.layers[0].children().unwrap()[0]);
    let mut clip = rect_node(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0), Paint::None, Paint::None, 0.0);
    clip.set_clipping_path(true);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), image], clip: true });
    d.children_mut(Some(d.layers[0].id)).unwrap()[0] = Arc::new(group);
    d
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
    let file = pattern(9);
    with_allowance(ALLOWANCE, || {
        let sizes = paint::tiled_sizes(&file).unwrap();
        let scratch = sizes.copy_bytes - u64::from(sizes.reduced.0) * u64::from(sizes.reduced.1) * 4;
        let side = u64::from(images::TILE);
        let edge = u64::from(SIDE) - side;
        let pixels = scratch + (side + edge) * edge * 4;
        let accumulators = (side + edge) * 40;
        let tables = 2 * 256 * 3 * 4;
        let read = |room, tint| paint::with_decode_room(room, || paint::decode_tiles(&file, 0, &[(0, 1), (1, 1)], tint));
        assert!(read(pixels + accumulators - 1, None).is_none());
        assert!(read(pixels + accumulators, None).is_some());
        let tint = images::Tint::OPAQUE;
        assert!(read(pixels + accumulators + tables - 1, Some(&tint)).is_none());
        assert!(read(pixels + accumulators + tables, Some(&tint)).is_some());
    });
}

#[test]
fn a_bilevel_scan_needs_room_for_a_full_width_accumulator() {
    let file = pattern(8);
    let scan = |room| with_allowance(ALLOWANCE, || paint::with_decode_room(room, || paint::rows_bilevel(&file, false)));
    assert_eq!(scan(560_000), None);
    assert_eq!(scan(650_000), Some(false));
}

/// A block at the image's edge is the mean of the pixels it has. Tiles aren't read after a cancel, and
/// not from a file cut short above their end.
#[test]
fn tiles_end_with_the_image() {
    let file = pattern(4);
    let read = |bytes: &[u8], tiles: &[(u32, u32)]| with_allowance(ALLOWANCE, || paint::decode_tiles(bytes, 1, tiles, None));
    let made = read(&file, &[(0, 0)]).expect("read");
    let last = made[0].sample(600, 600);
    assert_eq!((made[0].width(), made[0].height(), [last.r, last.g, last.b]), (601, 601, color(1200, 1200, 4)));
    assert!(read(&file, &[(1, 0)]).is_none(), "past the image");
    assert!(read(&file[..file.len() / 2], &[(0, 0)]).is_none(), "cut short");
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    assert!(vectorcraft_doc::cancel::scope(&token, None, || read(&file, &[(0, 0)])).is_none(), "canceled");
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
