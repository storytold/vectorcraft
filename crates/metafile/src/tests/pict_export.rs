//! PICT output read back through `craft_metafile`'s QuickDraw reader: the frame and resolution,
//! fills and their fill rules, strokes, images and their placement, and what the format leaves
//! out.

use craft_geom::{BezPath, FillRule, Shape};
use craft_metafile::{Item, Seg};

use super::*;
use crate::encode::UNCUT_FILLS;

fn pict(d: &Document) -> Output {
    export(d, d.artboards[0].rect, Kind::Pict).unwrap()
}

/// Read a complete PICT export.
pub(super) fn read(out: &Output) -> craft_metafile::Picture {
    let pic = craft_metafile::parse_pict(&out.bytes).unwrap();
    assert!(!pic.truncated && pic.skipped_records == 0 && pic.dropped_images == 0, "{pic:?}");
    pic
}

fn bez(segs: &[Seg]) -> BezPath {
    let mut bp = BezPath::new();
    for s in segs {
        match *s {
            Seg::Move(x, y) => bp.move_to((f64::from(x), f64::from(y))),
            Seg::Line(x, y) => bp.line_to((f64::from(x), f64::from(y))),
            Seg::Cubic(a, b, c, d, e, f) => bp.curve_to((f64::from(a), f64::from(b)), (f64::from(c), f64::from(d)), (f64::from(e), f64::from(f))),
            Seg::Close => bp.close_path(),
        }
    }
    bp
}

/// The filled paths of `pic`: their outline and their color.
fn fills(pic: &craft_metafile::Picture) -> Vec<(BezPath, [u8; 4])> {
    pic.items
        .iter()
        .filter_map(|i| match i {
            Item::Path { segs, fill: Some(c), stroke: None, .. } => Some((bez(segs), *c)),
            _ => None,
        })
        .collect()
}

/// Is `p` painted by one of `pic`'s fills, each filled even-odd as QuickDraw fills polygons?
pub(super) fn painted(pic: &craft_metafile::Picture, p: (f64, f64)) -> bool {
    fills(pic).iter().any(|(bp, _)| bp.winding(p.into()) % 2 != 0)
}

fn near(a: Rect, b: Rect, tol: f64) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= tol)
}

fn compound(parts: &[BezPath], rule: FillRule) -> Node {
    let mut bp = BezPath::new();
    parts.iter().for_each(|p| bp.extend(p.iter()));
    let mut n = path(PathData::from_bezpath(&bp), red(), Paint::None, 0.0);
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    n
}

fn square(x0: f64, y0: f64, x1: f64, y1: f64, clockwise: bool) -> BezPath {
    let mut pts = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    if !clockwise {
        pts.reverse();
    }
    let mut bp = BezPath::new();
    bp.move_to(pts[0]);
    pts[1..].iter().for_each(|p| bp.line_to(*p));
    bp.close_path();
    bp
}

/// The data of the PaintPoly opcodes of a picture.
fn paint_polys(bytes: &[u8]) -> Vec<&[u8]> {
    polys(bytes).into_iter().filter(|(opcode, _)| *opcode == 0x0071).map(|(_, data)| data).collect()
}

/// Walk the writer's version 2 opcodes and collect the polygons: PaintPoly (0x0071) and InvertPoly (0x0073),
/// each with its data.
pub(super) fn polys(bytes: &[u8]) -> Vec<(u16, &[u8])> {
    let word = |at: usize| u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap());
    let mut at = 522; // Application data, picSize, and frame.
    let mut polys = vec![];
    loop {
        at += at % 2;
        let opcode = word(at);
        at += 2;
        let len = match opcode {
            0x0011 => {
                assert_eq!(word(at), 0x02FF);
                2
            }
            0x0C00 => 24,
            0x0001 => usize::from(word(at)),
            0x0008 => 2,
            0x0009 => 8,
            0x001A => 6,
            0x0071 | 0x0073 => {
                let len = usize::from(word(at));
                polys.push((opcode, &bytes[at..at + len]));
                len
            }
            0x009A => {
                let row_bytes = usize::from(word(at + 4) & 0x3FFF);
                let rows = usize::from(word(at + 10) - word(at + 6));
                let mut end = at + 68; // PixMap, source and destination rectangles, mode.
                for _ in 0..rows {
                    if row_bytes < 8 {
                        end += row_bytes;
                    } else if row_bytes > 250 {
                        end += 2 + usize::from(word(end));
                    } else {
                        end += 1 + usize::from(bytes[end]);
                    }
                }
                end - at
            }
            0x00FF => {
                assert_eq!(at, bytes.len());
                return polys;
            }
            _ => panic!("unexpected PICT opcode {opcode:#06X}"),
        };
        at += len;
    }
}

#[test]
fn pict_frame_is_the_region_in_points_and_art_lands_within_a_sixteenth_of_a_point() {
    let r = Rect::new(10.5, 20.25, 100.0, 50.0);
    let d = doc_with(612.0, 792.0, vec![path(shapes::rectangle(r), red(), Paint::None, 0.0)]);
    let out = pict(&d);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // 512 bytes of application data, then the frame (top, left, bottom, right) at 72 dpi and the
    // version 2 opcodes.
    assert_eq!(out.bytes[514..522], [0, 0, 0, 0, 3, 24, 2, 100]);
    assert_eq!(out.bytes[522..528], [0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00]);
    let pic = read(&out);
    assert_eq!((pic.width, pic.height), (612.0, 792.0));
    let f = fills(&pic);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].1, [255, 0, 0, 255]);
    assert!(near(f[0].0.bounding_box(), r, 1.0 / 16.0), "{:?}", f[0].0.bounding_box());
}

#[test]
fn pict_fractional_artboards_keep_art_within_a_sixteenth_of_a_point() {
    let r = Rect::new(20.25, 10.5, 80.0, 50.0);
    let d = doc_with(100.4, 60.7, vec![path(shapes::rectangle(r), red(), Paint::None, 0.0)]);
    let pic = read(&pict(&d));
    let artboard = d.artboards[0].rect;
    assert_eq!((pic.width, pic.height), (artboard.width().round() as f32, artboard.height().round() as f32));
    let f = fills(&pic);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(near(f[0].0.bounding_box(), r, 1.0 / 16.0), "{:?}", f[0].0.bounding_box());
}

#[test]
fn fills_keep_their_holes_and_non_zero_overlaps() {
    let even_odd = compound(&[square(10.0, 10.0, 90.0, 90.0, true), square(30.0, 30.0, 70.0, 70.0, true)], FillRule::EvenOdd);
    let mut d = doc_with(300.0, 100.0, vec![even_odd]);
    // Two overlapping squares drawn the same way round: non-zero fills where they overlap.
    add(&mut d, compound(&[square(110.0, 10.0, 150.0, 50.0, true), square(130.0, 30.0, 170.0, 70.0, true)], FillRule::NonZero));
    // A square with a hole drawn the other way round.
    add(&mut d, compound(&[square(210.0, 10.0, 290.0, 90.0, true), square(230.0, 30.0, 270.0, 70.0, false)], FillRule::NonZero));
    let pic = read(&pict(&d));
    for (p, filled) in [
        ((20.0, 20.0), true),
        ((50.0, 50.0), false),
        ((120.0, 20.0), true),
        ((140.0, 40.0), true),
        ((160.0, 60.0), true),
        ((120.0, 60.0), false),
        ((220.0, 20.0), true),
        ((250.0, 50.0), false),
    ] {
        assert_eq!(painted(&pic, p), filled, "{p:?}");
    }
}

#[test]
fn art_off_the_frame_is_cut_to_it() {
    // Far enough out that its device coordinates would not fit 16 bits.
    let wide = path(shapes::rectangle(Rect::new(-5000.0, 10.0, 5000.0, 20.0)), red(), Paint::None, 0.0);
    let away = path(shapes::rectangle(Rect::new(400.0, 10.0, 410.0, 20.0)), blue(), Paint::None, 0.0);
    let pic = read(&pict(&doc_with(100.0, 100.0, vec![wide, away])));
    let f = fills(&pic);
    assert_eq!(f.len(), 1, "{f:?}");
    let b = f[0].0.bounding_box();
    assert!(b.x0 >= -1.0 && b.x1 <= 101.0 && near(Rect::new(0.0, b.y0, 100.0, b.y1), Rect::new(0.0, 10.0, 100.0, 20.0), 1.0 / 16.0), "{b:?}");
    assert!(painted(&pic, (1.0, 15.0)) && painted(&pic, (99.0, 15.0)));
}

/// A frame 4,681 points wide has 32,767 units, as many as 16 bits reach. The triangle's slanted side leaves it at
/// y = 50.
#[test]
fn a_slanted_side_keeps_its_slant_to_the_edge_of_the_widest_drawing() {
    let mut triangle = BezPath::new();
    triangle.move_to((4641.0, 10.0));
    triangle.line_to((4721.0, 90.0));
    triangle.line_to((4641.0, 90.0));
    triangle.close_path();
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let pic = read(&pict(&doc_with(4681.0, 100.0, vec![compound(std::slice::from_ref(&triangle), rule)])));
        assert_eq!([49.0, 50.0].map(|y| painted(&pic, (4680.5, y))), [false, true], "{rule:?}");
    }
}

/// The squares are too many to cut to such a frame. Their right sides are at 32,767.07 and 32,767.7 units.
#[test]
fn a_fill_that_cannot_be_cut_is_reported_where_its_points_round_past_16_bits() {
    for (right, warnings) in [(4681.01, vec![]), (4681.1, vec![UNCUT_FILLS])] {
        let squares = vec![square(10.0, 10.0, right, 90.0, true); 1001];
        let out = pict(&doc_with(4681.0, 100.0, vec![compound(&squares, FillRule::EvenOdd)]));
        assert_eq!(out.warnings, warnings, "{right}");
    }
}

#[test]
fn strokes_are_written_as_their_outlines() {
    let line = |y: f64| {
        let mut bp = BezPath::new();
        bp.move_to((10.0, y));
        bp.line_to((50.0, y));
        path(PathData::from_bezpath(&bp), Paint::None, blue(), 4.0)
    };
    let butt = line(20.0);
    let mut round = line(60.0);
    if let Some(s) = round.appearance.stroke_mut() {
        s.cap = LineCap::Round;
    }
    let pic = read(&pict(&doc_with(100.0, 100.0, vec![butt, round])));
    let f = fills(&pic);
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f.iter().all(|(_, c)| *c == [0, 0, 255, 255]));
    let tol = 1.0 / 8.0;
    assert!(near(f[0].0.bounding_box(), Rect::new(10.0, 18.0, 50.0, 22.0), tol), "{:?}", f[0].0.bounding_box());
    assert!(near(f[1].0.bounding_box(), Rect::new(8.0, 58.0, 52.0, 62.0), tol), "{:?}", f[1].0.bounding_box());
    // A stroke wider than the shape covers its interior.
    let dot = path(shapes::ellipse(Rect::new(45.0, 45.0, 55.0, 55.0)), Paint::None, blue(), 40.0);
    let pic = read(&pict(&doc_with(100.0, 100.0, vec![dot])));
    assert!(painted(&pic, (50.0, 50.0)) && painted(&pic, (50.0, 32.0)) && !painted(&pic, (50.0, 20.0)));
}

/// A PNG of `w` × `h` pixels, `rgba` row by row.
fn png_of(w: u32, h: u32, rgba: Vec<u8>) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// A bitmap read back: where it goes (`[x, y, w, h]`), its width and height in pixels, and its
/// RGB pixels.
type Bitmap = ([f32; 4], u32, u32, Vec<[u8; 3]>);

/// The bitmaps of `pic`.
fn bitmaps(pic: &craft_metafile::Picture) -> Vec<Bitmap> {
    pic.items
        .iter()
        .filter_map(|i| match i {
            Item::Bitmap { rect, width, height, rgba, .. } => {
                Some((*rect, *width, *height, rgba.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).collect()))
            }
            _ => None,
        })
        .collect()
}

/// Each pixel of a bitmap read back shows the pixel of `src` (`w` × `h`) that `xf` places under
/// its center.
fn shows(bitmap: &Bitmap, src: &[[u8; 3]], w: usize, xf: Affine) {
    let (rect, bw, bh, px) = bitmap;
    let inv = xf.inverse();
    let (cw, ch) = (f64::from(rect[2]) / f64::from(*bw), f64::from(rect[3]) / f64::from(*bh));
    for y in 0..*bh as usize {
        for x in 0..*bw as usize {
            let at = Point::new(f64::from(rect[0]) + (x as f64 + 0.5) * cw, f64::from(rect[1]) + (y as f64 + 0.5) * ch);
            let s = inv * at;
            let want = src[s.y.floor() as usize * w + s.x.floor() as usize];
            assert_eq!(px[y * *bw as usize + x], want, "pixel ({x}, {y}) at {at:?}");
        }
    }
}

#[test]
fn images_keep_their_pixels_mirrored_and_quarter_turned() {
    let src: Vec<[u8; 3]> = vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [0, 255, 255], [255, 0, 255]];
    let bytes = png_of(3, 2, src.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect());
    let places = [
        Affine::translate((10.0, 10.0)) * Affine::scale(4.0),
        Affine::translate((40.0, 10.0)) * Affine::scale_non_uniform(-4.0, 4.0),
        Affine::translate((60.0, 10.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(4.0),
        Affine::translate((70.0, 60.0)) * Affine::rotate(-std::f64::consts::FRAC_PI_2) * Affine::scale_non_uniform(4.0, -4.0),
    ];
    let mut d = doc_with(100.0, 100.0, vec![]);
    for xf in places {
        let n = image_node(&mut d, bytes.clone(), 3, 2, xf);
        add(&mut d, n);
    }
    let out = pict(&d);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let bm = bitmaps(&read(&out));
    assert_eq!(bm.len(), places.len());
    for (b, xf) in bm.iter().zip(places) {
        let want = xf.transform_rect_bbox(Rect::new(0.0, 0.0, 3.0, 2.0));
        let got = Rect::new(f64::from(b.0[0]), f64::from(b.0[1]), f64::from(b.0[0] + b.0[2]), f64::from(b.0[1] + b.0[3]));
        assert!(near(got, want, 1.0 / 16.0), "{got:?} {want:?}");
        shows(b, &src, 3, xf);
    }
}

#[test]
fn turned_and_translucent_images_are_reported() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    // One pixel: a row narrower than two pixels is stored unpacked.
    let half = image_node(&mut d, png(1, 1, [0, 0, 0, 128]), 1, 1, Affine::translate((10.0, 10.0)) * Affine::scale(10.0));
    add(&mut d, half);
    let out = pict(&d);
    assert_eq!(out.warnings, ["PICT has no transparency: images are written over white"]);
    let bm = bitmaps(&read(&out));
    assert_eq!(bm.len(), 1);
    assert_eq!(bm[0].3, [[127, 127, 127]]);
    let turned = image_node(&mut d, png(2, 2, [0, 0, 0, 255]), 2, 2, Affine::translate((50.0, 50.0)) * Affine::rotate(0.5));
    add(&mut d, turned);
    assert!(pict(&d).warnings.iter().any(|w| w.contains("quarter turns")));
}

#[test]
fn a_brushed_stroke_reports_its_blending_mode() {
    let mut bp = BezPath::new();
    bp.move_to((10.0, 50.0));
    bp.line_to((90.0, 50.0));
    let plain = path(PathData::from_bezpath(&bp), Paint::None, blue(), 3.0);
    let mut line = plain.clone();
    if let Some(s) = line.appearance.stroke_mut() {
        s.brush = Some("3 pt. Round".into());
        s.blend = vectorcraft_color::BlendMode::Multiply;
    }
    let out = pict(&doc_with(100.0, 100.0, vec![line]));
    assert!(!fills(&read(&out)).is_empty(), "the brush's art is written");
    // A brush that doesn't resolve falls back to the stroke's outline.
    let mut unresolved = plain;
    if let Some(s) = unresolved.appearance.stroke_mut() {
        s.brush = Some("missing".into());
        s.blend = vectorcraft_color::BlendMode::Multiply;
    }
    let fallback = pict(&doc_with(100.0, 100.0, vec![unresolved]));
    assert_ne!(out.bytes, fallback.bytes, "the brush resolves, so its art is written rather than the fallback outline");
    assert!(out.warnings.iter().any(|w| w.contains("blending modes are left out")), "{:?}", out.warnings);
}

#[test]
fn large_images_are_written_in_tiles() {
    let (w, h) = (1500usize, 3usize);
    // Red changes along each row and green stays the same over long runs: both literal and
    // repeated bytes are packed, in rows longer than 250 bytes.
    let src: Vec<[u8; 3]> = (0..w * h).map(|i| [(i % w % 256) as u8, (i % w / 256) as u8, (i / w * 60) as u8]).collect();
    let mut d = doc_with(100.0, 100.0, vec![]);
    // A pixel a device unit (a sixteenth of a point) wide.
    let xf = Affine::translate((5.0, 5.0)) * Affine::scale(0.0625);
    let n = image_node(&mut d, png_of(w as u32, h as u32, src.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()), w as u32, h as u32, xf);
    add(&mut d, n);
    let bm = bitmaps(&read(&pict(&d)));
    assert_eq!(bm.iter().map(|b| (b.1, b.2)).collect::<Vec<_>>(), [(1024, 3), (476, 3)]);
    for b in &bm {
        shows(b, &src, w, xf);
    }
}

#[test]
fn pict_polygon_sizes_fit_a_signed_word() {
    // 8,800 figure points, plus closing points and bridges, fit the old unsigned limit.
    let squares: Vec<BezPath> = (0..2200)
        .map(|i| (f64::from(i % 50) * 1.5 + 1.0, f64::from(i / 50) * 1.5 + 1.0))
        .map(|(x, y)| square(x, y, x + 1.0, y + 1.0, true))
        .collect();
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&squares, FillRule::EvenOdd)]));
    let polys = paint_polys(&out.bytes);
    assert!(!polys.is_empty());
    for poly in polys {
        let size = i16::from_be_bytes(poly[..2].try_into().unwrap());
        assert!(size > 0, "polySize must be a positive signed byte count: {size}");
        let (points, remainder) = poly[10..].as_chunks::<4>();
        assert!(remainder.is_empty());
        assert!(!points.is_empty());
        assert_eq!(size as usize, 10 + 4 * points.len());
    }
}

#[test]
fn pict_warns_when_curved_fills_fit_only_after_coarsening() {
    // At the finest flatness the circles hold more points than one polygon; coarser, they fit.
    let circles: Vec<BezPath> = (0..900)
        .map(|i| {
            let center = (f64::from(i % 30) * 4.5 + 5.0, f64::from(i / 30) * 4.5 + 5.0);
            craft_geom::kurbo::Circle::new(center, 2.0).to_path(0.01)
        })
        .collect();
    let small = pict(&doc_with(140.0, 140.0, vec![compound(&circles[..1], FillRule::EvenOdd)]));
    assert!(small.warnings.is_empty(), "{:?}", small.warnings);
    let out = pict(&doc_with(140.0, 140.0, vec![compound(&circles, FillRule::EvenOdd)]));
    assert!(out.warnings.iter().any(|w| w.contains("curves flattened more coarsely")), "{:?}", out.warnings);
    assert!(!out.warnings.iter().any(|w| w.contains("several polygons")), "{:?}", out.warnings);
    assert_eq!(paint_polys(&out.bytes).len(), 1);
    let pic = read(&out);
    assert!(painted(&pic, (5.0, 5.0)) && painted(&pic, (135.5, 135.5)));
}

#[test]
fn pict_coarse_flattening_keeps_small_curved_figures() {
    // Even four points per lens, plus closing points and bridges, exceed one polygon.
    // At the coarsest flatness both curves become lines between the same two endpoints.
    let lenses: Vec<BezPath> = (0..2200)
        .map(|i| {
            let (x, y) = (f64::from(i % 50) * 1.5 + 1.0, f64::from(i / 50) * 1.5 + 1.0);
            let mut bp = BezPath::new();
            bp.move_to((x, y));
            bp.quad_to((x + 0.5, y - 0.5), (x + 1.0, y));
            bp.quad_to((x + 0.5, y + 0.5), (x, y));
            bp.close_path();
            bp
        })
        .collect();
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&lenses, FillRule::EvenOdd)]));
    let pic = read(&out);
    for i in [0, lenses.len() / 2, lenses.len() - 1] {
        let p = lenses[i].bounding_box().center();
        assert!(painted(&pic, (p.x, p.y)), "lens {i} was lost");
    }
    assert!(fills(&pic).len() > 1);
    assert!(out.warnings.iter().any(|w| w.contains("several polygons")), "{:?}", out.warnings);
}

#[test]
fn pict_coarse_flattening_keeps_figures_that_become_one_line() {
    // At the coarsest flatness the curve becomes a line, and its three points lie on one line.
    let bumps: Vec<BezPath> = (0..2200)
        .map(|i| {
            let (x, y) = (f64::from(i % 50) * 1.5 + 1.0, f64::from(i / 50) * 1.5 + 1.0);
            let mut bp = BezPath::new();
            bp.move_to((x, y));
            bp.quad_to((x + 0.5, y - 0.5), (x + 1.0, y));
            bp.line_to((x + 0.5, y));
            bp.close_path();
            bp
        })
        .collect();
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&bumps, FillRule::EvenOdd)]));
    let pic = read(&out);
    for i in [0_u32, 1100, 2199] {
        let (x, y) = (f64::from(i % 50) * 1.5 + 1.0, f64::from(i / 50) * 1.5 + 1.0);
        assert!(painted(&pic, (x + 0.5, y - 0.1)), "bump {i} was lost");
    }
}

#[test]
fn a_fill_past_one_polygon_is_split_or_thinned() {
    // 3,000 separate squares: more points than one polygon holds.
    let squares: Vec<BezPath> = (0..3000)
        .map(|i| (f64::from(i % 60) * 1.5 + 1.0, f64::from(i / 60) * 1.5 + 1.0))
        .map(|(x, y)| square(x, y, x + 1.0, y + 1.0, true))
        .collect();
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&squares, FillRule::EvenOdd)]));
    assert!(out.warnings.iter().any(|w| w.contains("several polygons")), "{:?}", out.warnings);
    let pic = read(&out);
    assert!(fills(&pic).len() > 1);
    assert!(painted(&pic, (1.5, 1.5)) && painted(&pic, (59.0 * 1.5 + 1.5, 49.0 * 1.5 + 1.5)));
    // One outline of 20,000 points.
    let mut star = BezPath::new();
    for i in 0..20_000 {
        let t = f64::from(i) / 20_000.0 * std::f64::consts::TAU;
        let r = if i % 2 == 0 { 45.0 } else { 40.0 };
        let p = (50.0 + r * t.cos(), 50.0 + r * t.sin());
        if i == 0 { star.move_to(p) } else { star.line_to(p) }
    }
    star.close_path();
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&[star], FillRule::EvenOdd)]));
    assert!(out.warnings.iter().any(|w| w.contains("fewer points")), "{:?}", out.warnings);
    let pic = read(&out);
    assert!(painted(&pic, (50.0, 50.0)) && !painted(&pic, (2.0, 2.0)));
}

#[test]
fn an_image_reaching_far_past_the_frame_keeps_its_columns_in_place() {
    // Two columns, each 2,550 pt wide: red ends at x = 50, well inside the frame, while the outer
    // edges lie past 16-bit device coordinates.
    let mut d = doc_with(100.0, 100.0, vec![]);
    let bytes = png_of(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]);
    let n = image_node(&mut d, bytes, 2, 1, Affine::translate((-2500.0, 10.0)) * Affine::scale_non_uniform(2550.0, 10.0));
    add(&mut d, n);
    let bm = bitmaps(&read(&pict(&d)));
    let color_at = |x: f64| {
        bm.iter().find_map(|(r, bw, _, px)| {
            let (x0, w) = (f64::from(r[0]), f64::from(r[2]));
            (x0..x0 + w).contains(&x).then(|| px[((x - x0) / w * f64::from(*bw)) as usize])
        })
    };
    assert_eq!(color_at(25.0), Some([255, 0, 0]), "{bm:?}");
    assert_eq!(color_at(49.0), Some([255, 0, 0]), "{bm:?}");
    assert_eq!(color_at(51.0), Some([0, 0, 255]), "{bm:?}");
}

#[test]
fn a_non_zero_fill_too_complex_to_resolve_is_reported() {
    // The bar turns the other way, so it cancels the squares where it lies over them and they can't be
    // united in parts.
    let mut squares: Vec<BezPath> = (0..1000).map(|_| square(10.0, 10.0, 50.0, 50.0, true)).collect();
    squares.push(square(5.0, 20.0, 55.0, 30.0, false));
    let out = pict(&doc_with(100.0, 100.0, vec![compound(&squares, FillRule::NonZero)]));
    assert!(out.warnings.iter().any(|w| w.contains("written even-odd")), "{:?}", out.warnings);
    assert!(!fills(&read(&out)).is_empty(), "it is still written, not left out");
}

/// An even number of copies leaves nothing painted when their overlaps are filled even-odd.
#[test]
fn a_fill_or_stroke_of_a_thousand_copies_is_painted_whole() {
    // `start` and `end` lie near the two ends of what shows in the frame.
    let painted_whole = |n: Node, start: (f64, f64), end: (f64, f64)| {
        let out = pict(&doc_with(100.0, 100.0, vec![n]));
        assert!(!out.warnings.iter().any(|w| w.contains("written even-odd")), "{:?}", out.warnings);
        let pic = read(&out);
        assert!(fills(&pic).iter().all(|(bp, _)| bp.bounding_box().x1 < 110.0), "it is cut to the frame");
        [start, (30.0, 50.0), end].map(|p| painted(&pic, p))
    };
    let squares: Vec<BezPath> = (0..1000).map(|_| square(10.0, 10.0, 160.0, 60.0, true)).collect();
    assert_eq!(painted_whole(compound(&squares, FillRule::NonZero), (12.0, 12.0), (98.0, 58.0)), [true; 3]);
    let mut lines = BezPath::new();
    for _ in 0..1000 {
        lines.move_to((10.0, 50.0));
        lines.line_to((90.0, 50.0));
    }
    let stroked = path(PathData::from_bezpath(&lines), Paint::None, blue(), 4.0);
    assert_eq!(painted_whole(stroked, (12.0, 50.0), (88.0, 50.0)), [true; 3]);
}

#[test]
fn pict_regions_over_32767_points_are_refused() {
    let d = doc_with(100.0, 100.0, vec![]);
    assert!(export(&d, Rect::new(0.0, 0.0, 40_000.0, 10.0), Kind::Pict).is_err());
    assert!(check_regions_for(&[Rect::new(0.0, 0.0, 40_000.0, 10.0)], Kind::Pict).is_err());
    assert!(check_regions_for(&[Rect::new(0.0, 0.0, 40_000.0, 10.0)], Kind::Emf).is_ok());
    assert!(export(&d, Rect::new(0.0, 0.0, 32_000.0, 10.0), Kind::Pict).is_ok());
}
