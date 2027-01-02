//! The pieces a raster mesh warp cuts an image into (envelopes, Effect › Warp) overlap their
//! neighbors: a partly transparent image keeps its own alpha where they do.

use crate::*;
use craft_geom::{PathData, Point, SubPath};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::mesh_warp_image;
use vectorcraft_doc::{Appearance, ImageBlob, ImageObject, Node, NodeId, NodeKind};

/// A 4 × 4 px red PNG, every pixel `alpha` opaque.
fn png(alpha: u8) -> Vec<u8> {
    png_of(4, [255, 0, 0, alpha])
}

/// A square PNG of `side` pixels of color `rgba`.
pub(super) fn png_of(side: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(side, side, image::Rgba(rgba));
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

/// The image of [`png`] over (10, 10)–(90, 90), pushed through `f` as 4 × 4 cells (with `masked`,
/// as Preserve Shape Using Transparency cuts it), on a page of 100 × 100 pt, after `tweak`
/// adjusts the warped group.
fn warped(f: &dyn Fn(Point) -> Point, masked: bool, pixelated: bool, tweak: impl FnOnce(&mut Node)) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::png(png(128)));
    let im = ImageObject {
        key: "pic".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let mut g = mesh_warp_image(&n, &im, f, 4, pixelated, masked);
    tweak(&mut g);
    d.insert(Some(d.layers[0].id), 0, g).unwrap();
    d
}

/// `d` at 4 px a point over transparency.
fn drawn(d: &Document) -> Rendered {
    Renderer::new().render(d, 400, 400, Affine::scale(4.0), &RenderOptions { background: None, ..Default::default() })
}

/// The pixels of `r` inside (x0, y0)–(x1, y1) (points) whose alpha is more than 4 off `want`, with
/// that alpha: the first few.
fn uneven(r: &Rendered, (x0, y0, x1, y1): (u32, u32, u32, u32), want: u8) -> Vec<(u32, u32, u8)> {
    let mut out = vec![];
    for y in y0 * 4..y1 * 4 {
        for x in x0 * 4..x1 * 4 {
            let a = r.pixel(x, y)[3];
            if (i32::from(a) - i32::from(want)).abs() > 4 && out.len() < 8 {
                out.push((x, y, a));
            }
        }
    }
    out
}

/// Inside the image, away from its outer edges.
const INSIDE: (u32, u32, u32, u32) = (12, 12, 88, 88);

#[test]
fn a_half_transparent_image_is_half_transparent_where_its_warp_pieces_overlap() {
    let same = |p: Point| p;
    for masked in [false, true] {
        for pixelated in [false, true] {
            let r = drawn(&warped(&same, masked, pixelated, |_| {}));
            // The cells meet at x and y = 30, 50 and 70, and each cell's diagonal crosses it.
            assert_eq!(uneven(&r, INSIDE, 128), vec![], "masked {masked}, pixelated {pixelated}");
        }
    }
    // A wave bends every edge between the pieces.
    let wave = |p: Point| Point::new(p.x + 3.0 * (p.y / 7.0).sin(), p.y + 2.0 * (p.x / 9.0).cos());
    for masked in [false, true] {
        let r = drawn(&warped(&wave, masked, false, |_| {}));
        assert_eq!(uneven(&r, (16, 16, 84, 84), 128), vec![], "waved, masked {masked}");
    }
}

/// `d` drawn 120 × 120 px over transparency at `scale` px a point, turned by `angle` radians, the
/// point (50, 50) in the middle at (60, 60) plus `off` px each way: the pixels that lie inside
/// `area` (points) by more than 1.5 px whose alpha is more than 4 off `want`, with that alpha (the
/// first few), and how many pixels lie there.
fn uneven_at(d: &Document, (scale, angle, off): (f64, f64, f64), area: Rect, want: u8) -> (Vec<(u32, u32, u8)>, usize) {
    let view = Affine::translate((60.0 + off, 60.0 + off)) * Affine::rotate(angle) * Affine::scale(scale) * Affine::translate((-50.0, -50.0));
    let r = Renderer::new().render(d, 120, 120, view, &RenderOptions { background: None, ..Default::default() });
    // A pixel's corners are 0.71 px from its center.
    let area = area.inflate(-2.3 / scale, -2.3 / scale);
    let (mut out, mut looked) = (vec![], 0);
    for y in 0..120 {
        for x in 0..120 {
            if !area.contains(view.inverse() * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)) {
                continue;
            }
            looked += 1;
            let a = r.pixel(x, y)[3];
            if a.abs_diff(want) > 4 && out.len() < 8 {
                out.push((x, y, a));
            }
        }
    }
    (out, looked)
}

/// Where the edges between the pieces cross pixels, the image keeps its own alpha: the pieces'
/// stored overlap is less than a pixel at these scales.
#[test]
fn no_seams_show_between_the_warp_pieces_at_a_pixel_a_point_or_less() {
    // GUARDS: a pixel on the edge between two pieces, whole in neither, let the page show through.
    let same = |p: Point| p;
    for masked in [false, true] {
        let d = warped(&same, masked, false, |_| {});
        for view in [(1.0, 0.0, 0.5), (1.0, 0.4, 0.0), (0.25, 0.0, 0.0), (0.25, 0.7, 0.3), (0.1, 0.0, 0.5)] {
            let (off, looked) = uneven_at(&d, view, Rect::new(10.0, 10.0, 90.0, 90.0), 128);
            assert_eq!(off, vec![], "masked {masked}, view {view:?}");
            assert!(looked >= 9, "masked {masked}, view {view:?}: {looked} pixels");
        }
    }
}

/// No seams show beside a piece that is drawn on its own, beside pieces the warp squeezed to a line,
/// or when an object of the group blends with the art below it.
#[test]
fn no_seams_show_where_the_warp_pieces_are_drawn_apart() {
    let same = |p: Point| p;
    let squeezed = |p: Point| Point::new(p.x, 50.0 + (p.y - 50.0) * (90.0 - p.x) / 80.0);
    for masked in [false, true] {
        let another_look = warped(&same, masked, false, |g| Arc::make_mut(&mut g.children_mut().unwrap()[13]).opacity = 0.99);
        let blending = warped(&same, masked, false, |g| {
            let paint = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(900), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), paint);
            n.blend = vectorcraft_color::BlendMode::Multiply;
            g.children_mut().unwrap().push(Arc::new(n));
        });
        // A piece whose triangle got a fourth corner on one of its sides.
        let reshaped = warped(&same, masked, false, |g| {
            let piece = Arc::make_mut(&mut g.children_mut().unwrap()[13]);
            let corners = |shape: &mut Arc<Node>| {
                let path = Arc::make_mut(shape).path_data_mut().unwrap();
                let mut corners: Vec<Point> = path.subpaths[0].anchors.iter().map(|a| a.p).collect();
                corners.push(corners[2].midpoint(corners[0]));
                *path = PathData::single(SubPath::polyline(&corners, true));
            };
            if masked {
                corners(&mut piece.extras_mut().mask.as_deref_mut().unwrap().art);
            } else {
                corners(&mut piece.children_mut().unwrap()[0]);
            }
        });
        let collapsed = warped(&squeezed, masked, false, |_| {});
        let whole = Rect::new(10.0, 10.0, 90.0, 90.0);
        let left = Rect::new(10.0, 32.0, 50.0, 68.0);
        let cases = [("look", &another_look, whole), ("shape", &reshaped, whole), ("blend", &blending, whole), ("line", &collapsed, left)];
        for (what, d, area) in cases {
            for view in [(1.0, 0.0, 0.5), (1.0, 0.4, 0.0), (0.5, 0.7, 0.3)] {
                let (off, looked) = uneven_at(d, view, area, 128);
                assert_eq!(off, vec![], "{what}, masked {masked}, view {view:?}");
                assert!(looked >= 100, "{what}, masked {masked}, view {view:?}: {looked} pixels");
            }
        }
    }
}

/// The canvas draws an envelope around an opaque image without seams before Object › Expand cuts it.
#[test]
fn no_seams_show_in_an_image_a_live_envelope_bends() {
    use vectorcraft_doc::live::{EnvelopeKind, WARP_NET};
    // GUARDS: the 16 × 16 cells of an 80 pt image overlapped by a tenth of a point.
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::png(png(255)));
    let im = ImageObject {
        key: "pic".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let content = vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))))];
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
    let envelope = NodeKind::Envelope {
        content,
        kind: Box::new(kind),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(Affine::IDENTITY),
    };
    let envelope = Node::new(d.alloc_id(), envelope);
    d.insert(Some(d.layers[0].id), 0, envelope).unwrap();
    let (off, looked) = uneven_at(&d, (1.0, 0.0, 0.0), Rect::new(35.0, 40.0, 65.0, 60.0), 255);
    assert_eq!(off, vec![]);
    assert!(looked > 300, "{looked} pixels");
}

/// The pieces reach into each other and not past the image's own edges.
#[test]
fn the_warp_pieces_do_not_widen_the_image() {
    // GUARDS: with the clip of one piece larger than the image, the pieces beside it showed past the
    // image's edges.
    let same = |p: Point| p;
    for (masked, large_clip) in [(false, false), (true, false), (false, true), (true, true)] {
        let d = warped(&same, masked, false, |g| {
            if !large_clip {
                return;
            }
            // The first piece, so the others are drawn over it.
            let piece = Arc::make_mut(&mut g.children_mut().unwrap()[0]);
            let widen = |clip: &mut Arc<Node>| {
                *Arc::make_mut(clip).path_data_mut().unwrap() = craft_geom::shapes::rectangle(Rect::new(-50.0, -50.0, 150.0, 150.0));
            };
            if masked {
                widen(&mut piece.extras_mut().mask.as_deref_mut().unwrap().art);
            } else {
                widen(&mut piece.children_mut().unwrap()[0]);
            }
        });
        let case = format!("masked {masked}, large clip {large_clip}");
        // The image covers (2.5, 2.5) to (22.5, 22.5).
        let r = Renderer::new().render(&d, 25, 25, Affine::scale(0.25), &RenderOptions { background: None, ..Default::default() });
        for i in 0..25 {
            for (x, y) in [(1, i), (23, i), (i, 1), (i, 23)] {
                assert_eq!(r.pixel(x, y)[3], 0, "{case}: ({x}, {y})");
            }
        }
        assert!(r.pixel(12, 12)[3] > 120, "{case}: the image draws");
    }
}

/// The outer edge of a steeply bent image is as heavy as that of a path of its outline, also in
/// the pixels where several pieces meet on it.
#[test]
fn the_outer_edge_of_a_bent_image_is_drawn_once() {
    // GUARDS: each widened piece that reached a pixel on the edge added its own share of it, so a
    // pixel the image covers by a fifth was drawn half covered.
    let bend = |p: Point| Point::new(p.x, p.y - 40.0 * (1.0 - ((p.x - 50.0) / 40.0).powi(2)));
    for masked in [false, true] {
        let image = warped(&bend, masked, false, |_| {});
        let pieces = image.layers[0].children().unwrap()[0].children().unwrap().to_vec();
        let shape = PathData::from_bezpath(&crate::live::WarpImages::new(pieces).outlines[0]);
        let mut path = Document::new(100.0, 100.0);
        let mut n = Node::path(path.alloc_id(), shape, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
        n.opacity = 128.0 / 255.0;
        path.insert(Some(path.layers[0].id), 0, n).unwrap();
        // The last view is around a corner of the cells on the image's top edge.
        for (scale, angle, middle) in [(0.9, 0.0, (50.0, 30.0)), (0.6, 0.5, (50.0, 30.0)), (0.3, 0.0, (50.0, 30.0)), (4.0, 0.0, (30.0, -20.0))] {
            let view = Affine::translate((60.3, 60.4)) * Affine::rotate(angle) * Affine::scale(scale) * Affine::translate((-middle.0, -middle.1));
            let draw = |d: &Document| Renderer::new().render(d, 120, 120, view, &RenderOptions { background: None, ..Default::default() });
            let (got, want) = (draw(&image), draw(&path));
            let (mut off, mut edge) = (vec![], 0);
            for (x, y) in (0..120).flat_map(|y| (0..120).map(move |x| (x, y))) {
                let (a, b) = (got.pixel(x, y)[3], want.pixel(x, y)[3]);
                edge += usize::from(b > 0 && b < 124);
                if a.abs_diff(b) > 12 && off.len() < 8 {
                    off.push((x, y, a, b));
                }
            }
            assert_eq!(off, vec![], "masked {masked}, scale {scale}, angle {angle}");
            assert!(edge > 40, "masked {masked}, scale {scale}: {edge} pixels on the edge");
        }
    }
}

/// A small image that touches the edge of a larger one in the same knockout group keeps its pixels
/// where the larger one's pieces reach past their triangles.
#[test]
fn a_bent_image_does_not_paint_into_an_image_beside_it() {
    // GUARDS: one outline clipped all the images of the group, so the red pieces, drawn after the
    // green image and more than a pixel past their edge, covered the green pixels beside them.
    let same = |p: Point| p;
    for masked in [false, true] {
        let mut d = warped(&same, masked, false, |g| {
            let xf = Affine::translate((4.0, 33.0)) * Affine::scale_non_uniform(1.5, 1.0);
            let im = ImageObject { key: "green".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
            let n = Node::new(NodeId(900), NodeKind::Image(Box::new(im.clone())));
            let green = mesh_warp_image(&n, &im, &same, 1, false, masked).children().unwrap().to_vec();
            g.children_mut().unwrap().splice(0..0, green);
        });
        d.images.insert("green".into(), ImageBlob::png(png_of(4, [0, 255, 0, 255])));
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, ..Default::default() });
        // The green image covers (4, 33) to (10, 37). The red one starts at x = 10, and its stored
        // pieces reach half a point past that.
        for (x, y) in [(6, 35), (8, 34), (8, 35)] {
            assert_eq!(r.pixel(x, y), [0, 255, 0, 255], "masked {masked}: ({x}, {y})");
        }
        let red = r.pixel(11, 35);
        assert!(red[1] == 0 && red[3].abs_diff(128) <= 4, "masked {masked}: {red:?}");
    }
}

/// An image placed far smaller than a point is drawn when the view is enlarged enough to show it.
#[test]
fn a_tiny_bent_image_shows_in_an_enlarged_view() {
    // GUARDS: an image whose pixels were less than a millionth of a point wide was taken for one
    // that the warp squeezed to a line, and left out.
    for masked in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        d.images.insert("pic".into(), ImageBlob::png(png_of(400, [255, 0, 0, 128])));
        let im = ImageObject {
            key: "pic".into(),
            width: 400,
            height: 400,
            xf: Affine::scale(9e-7),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        d.insert(Some(d.layers[0].id), 0, mesh_warp_image(&n, &im, &|p| p, 4, false, masked)).unwrap();
        // The image covers (20, 20) to (92, 92), in cells of 18 pixels.
        let view = Affine::translate((20.0, 20.0)) * Affine::scale(2e5);
        let r = Renderer::new().render(&d, 112, 112, view, &RenderOptions { background: None, ..Default::default() });
        for (x, y) in (0..4).flat_map(|j| (0..4).map(move |i| (20 + 18 * i, 20 + 18 * j))) {
            // Inside each of the cell's two triangles.
            for (x, y) in [(x + 13, y + 5), (x + 5, y + 13)] {
                let a = r.pixel(x, y)[3];
                assert!(a.abs_diff(128) <= 4, "masked {masked}: ({x}, {y}) has alpha {a}");
            }
        }
        assert_eq!(r.pixel(10, 50)[3], 0, "masked {masked}");
    }
}

/// The paint of a clipping path shows over a piece whose image the warp squeezed to a line.
#[test]
fn a_painted_clipping_path_shows_over_a_squeezed_image() {
    // GUARDS: a piece with a squeezed image was left out whole, the paint of its clipping path
    // included.
    let d = warped(&|p: Point| Point::new(p.x, 50.0), false, false, |g| {
        let clip = Arc::make_mut(&mut Arc::make_mut(&mut g.children_mut().unwrap()[0]).children_mut().unwrap()[0]);
        *clip.path_data_mut().unwrap() = craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0));
        clip.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
    });
    assert_eq!(drawn(&d).pixel(120, 120), [0, 0, 255, 255]);
}

/// A piece whose image the warp squeezed to a line is written with the pieces around it, and on its
/// own when it holds other art too.
#[test]
fn art_added_to_a_squeezed_piece_is_not_joined_with_the_image() {
    // GUARDS: a squeezed piece was joined whatever it held, and the image's outline cut that art.
    for added in [false, true] {
        let d = warped(&|p| p, false, false, |g| {
            let parts = Arc::make_mut(&mut g.children_mut().unwrap()[9]).children_mut().unwrap();
            let NodeKind::Image(im) = &mut Arc::make_mut(&mut parts[1]).kind else { panic!("an image") };
            im.xf = Affine::new([20.0, 0.0, 0.0, 0.0, 10.0, 50.0]);
            if added {
                let square = craft_geom::shapes::rectangle(Rect::new(92.0, 40.0, 98.0, 60.0));
                parts.push(Arc::new(Node::path(NodeId(900), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))));
            }
        });
        let joined = joined_warp_pieces(d.layers[0].children().unwrap()[0].children().unwrap(), 0.5);
        let alone: Vec<usize> = joined.pieces.iter().enumerate().filter(|(_, p)| p.is_none()).map(|(i, _)| i).collect();
        assert_eq!(alone, if added { vec![9] } else { vec![] }, "added {added}");
    }
}

/// The sides kept for a bent image's pieces are used again while the image's pieces and outline are
/// kept, and do not keep those.
#[test]
fn the_sides_kept_for_warp_pieces_do_not_keep_the_images() {
    // GUARDS: the sides held the pieces and outlines past the budget of the cache that counts them.
    let d = warped(&|p| p, false, false, |_| {});
    let opts = RenderOptions { background: None, ..Default::default() };
    let mut r = Renderer::new();
    let frame = |r: &mut Renderer| r.render(&d, 400, 400, Affine::scale(4.0), &opts).pixels;
    let sides = |r: &Renderer| r.live.warp_edges.used_in(r.stamp).map(|(_, sides)| sides.clone()).collect::<Vec<_>>();
    let first = frame(&mut r);
    let kept = sides(&r);
    assert_eq!(kept.len(), 1);
    assert!(frame(&mut r) == first, "the second frame");
    assert!(std::sync::Arc::ptr_eq(&kept[0], &sides(&r)[0]), "the second frame uses the sides the first one kept");

    let images: Vec<_> = r.live.warp_images.used_in(r.stamp).map(std::sync::Arc::downgrade).collect();
    assert_eq!(images.len(), 1);
    r.live.warp_images.clear();
    assert_eq!(r.live.warp_edges.len(), 1, "the sides are still kept");
    assert!(images[0].upgrade().is_none(), "the sides keep the images");
    assert!(frame(&mut r) == first, "a frame that finds the images again");
}

/// The pixels drawn again for a changed area hold all that a piece drawn wider than its own bounds
/// covers, wherever it lies between two pixels and however the view is turned.
#[test]
fn the_pixels_drawn_again_hold_a_widened_piece() {
    // GUARDS: the area grew by one pixel, less than a piece can reach past its bounds, so an edge
    // pixel kept what a removed or moved piece had drawn there.
    let d = warped(&|p| p, false, false, |_| {});
    // The image's own frame does not stop this piece.
    let piece = &d.layers[0].children().unwrap()[0].children().unwrap()[10];
    let bounds = crate::brush_fx::cull_bounds(&d.symbol_boxes(), piece).unwrap();
    // At this zoom a piece is drawn a point wider each way, 1.18 pixels.
    let wide = crate::effects::widened_warp_piece(piece, 1.0).unwrap();
    let wide = wide.knockout_outline().unwrap().path_data().unwrap().to_bezpath();
    for turn in [0.0, 45.0_f64] {
        for tenth in 0..10 {
            let at = f64::from(tenth) / 10.0;
            let view = Affine::translate((100.0 + at, 20.0 + at)) * Affine::rotate(turn.to_radians()) * Affine::scale(1.18);
            let mut drawn = wide.clone();
            drawn.apply_affine(view);
            let b = craft_geom::Shape::bounding_box(&drawn);
            let [x0, y0, x1, y1] = view_pixels(bounds, view, 200, 200).unwrap().map(f64::from);
            let held = x0 <= b.x0.floor() && y0 <= b.y0.floor() && x1 >= b.x1.ceil() && y1 >= b.y1.ceil();
            assert!(held, "turned {turn}, {at} between pixels: {b:?} in {:?}", [x0, y0, x1, y1]);
        }
    }
}

/// A piece draws past its own bounds, over its neighbors: an edit of one piece draws the whole image
/// again.
#[test]
fn a_changed_warp_piece_draws_the_whole_image_again() {
    let same = |p: Point| p;
    let old = warped(&same, false, false, |_| {});
    let mut new = old.clone();
    let group = old.layers[0].children().unwrap()[0].id;
    new.node_mut(group).unwrap().children_mut().unwrap().remove(9);
    let Changed::Area(area) = changed(&old, &new) else { panic!("an area") };
    assert!(area.x0 <= 10.0 && area.y0 <= 10.0 && area.x1 >= 90.0 && area.y1 >= 90.0, "{area:?}");
}

#[test]
fn the_images_opacity_applies_once_over_the_warp_pieces() {
    let same = |p: Point| p;
    for masked in [false, true] {
        let r = drawn(&warped(&same, masked, false, |g| g.opacity = 0.5));
        assert_eq!(uneven(&r, INSIDE, 64), vec![], "masked {masked}");
    }
}

/// Past the limit on made art, a piece of a warped image that is left out erases nothing below it in
/// its knockout group, whether the pieces are drawn together or, when they blend, one by one.
#[test]
fn warp_pieces_past_the_limit_leave_no_hole() {
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    for blend in [vectorcraft_color::BlendMode::Normal, vectorcraft_color::BlendMode::Multiply] {
        let mut d = warped(&|p| p, false, false, |g| {
            let children = g.children_mut().unwrap();
            for piece in children.iter_mut() {
                Arc::make_mut(piece).blend = blend;
            }
            let green = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0);
            let page = Node::path(NodeId(900), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), green);
            children.insert(0, Arc::new(page));
        });
        let render = |d: &Document, made_art| {
            let mut r = Renderer::new();
            let before = made_art_left_out();
            let image = r.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, made_art, ..Default::default() });
            (image, r.made_drawn, made_art_left_out() - before)
        };
        let least = |image: &Rendered| (1..99).flat_map(|y| (1..99).map(move |x| (x, y))).map(|(x, y)| image.pixel(x, y)[3]).min();
        // The image is half transparent, and shows nothing of the page that it knocks out. With only the
        // first key drawn, no other key or step fills that in.
        let floor = least(&render(&d, None).0).unwrap_or(0);
        assert!((120..=136).contains(&floor), "{blend:?}: {floor}");
        // The keys and the step of a blend are made art.
        let layer = d.layers[0].id;
        let key = d.layers[0].children().unwrap()[0].clone();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let art = Node::new(NodeId(901), NodeKind::Blend { children: vec![key.clone(), key], spec });
        *d.children_mut(Some(layer)).unwrap() = vec![Arc::new(art)];
        let (_, made, _) = render(&d, None);
        let mut limited = 0;
        for limit in (0..40).map(|part| 1 + made * part / 40) {
            let (image, _, left_out) = render(&d, Some(limit));
            // The page below the image is drawn first, and shows beside the image.
            if left_out == 0 || image.pixel(5, 5)[3] < 255 {
                continue;
            }
            limited += 1;
            let shown = least(&image).unwrap_or(0);
            assert!(shown.saturating_add(8) >= floor, "{blend:?}, limit {limit}: {shown} below {floor}");
        }
        assert!(limited > 4, "{blend:?}: {limited} of the limits left out a part");
    }
}

/// A clip group of a half transparent image made by hand, in a knockout group, knocks out by
/// where its image is opaque: only the pieces of a warp knock out by their whole triangle.
#[test]
fn other_clip_groups_in_a_knockout_group_knock_out_by_their_alpha() {
    let same = |p: Point| p;
    let d = warped(&same, false, false, |g| {
        let NodeKind::Group { children, .. } = &mut g.kind else { panic!("a group") };
        for c in children {
            Arc::make_mut(c).extras_mut().warp_piece = false;
        }
    });
    let r = drawn(&d);
    // On the shared edge at x = 30, y = 20: the neighbors' alphas add up there.
    let a = r.pixel(120, 80)[3];
    assert!(a > 160, "{a}");
}

/// Show Images in Outline Mode paints a half transparent distorted image's pixels once, where the
/// pieces of its mesh overlap too: inside the image, its alpha is the preview's.
#[test]
fn outline_mode_paints_a_distorted_images_pixels_once_where_its_pieces_overlap() {
    let mut d = Document::new(100.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::png(png(128)));
    d.setup.outline_images = true;
    let im = ImageObject {
        key: "pic".into(),
        width: 4,
        height: 4,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.set_image_corners([(20.0, 10.0), (80.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    let pieces = vectorcraft_doc::image_quad::distorted_pieces(&vectorcraft_doc::image_quad::distorted_art(&n).unwrap()).len();
    assert!(pieces > 2, "{pieces}");
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let r = Renderer::new().render(&d, 400, 400, Affine::scale(4.0), &RenderOptions { outline: true, background: None, ..Default::default() });
    let preview = drawn(&d);
    let a = preview.pixel(200, 200)[3];
    assert!(a.abs_diff(128) <= 4, "the image's own alpha inside it: {a}");
    let mut off = vec![];
    for y in 80..320 {
        for x in 100..300 {
            let (a, b) = (r.pixel(x, y)[3], preview.pixel(x, y)[3]);
            if a.abs_diff(b) > 2 && off.len() < 8 {
                off.push((x, y, a, b));
            }
        }
    }
    assert_eq!(off, vec![], "outline alpha against preview alpha");
}

/// A distorted image has the same pixels with each piece's layers over the piece alone as with layers over
/// the whole picture, also in a clip group where art that blends makes the clip a clip path of each drawing,
/// whether the edge of the clip runs through the image or around it.
#[test]
fn the_size_of_a_pieces_layers_changes_no_pixel_of_a_distorted_image() {
    let drawn = |clip: Option<Rect>, outline: bool, whole: bool| {
        let mut d = Document::new(100.0, 100.0);
        d.images.insert("pic".into(), ImageBlob::png(png_of(32, [255, 0, 0, 160])));
        d.setup.outline_images = true;
        let (placement, xf) = (Default::default(), Affine::IDENTITY);
        let im = ImageObject { key: "pic".into(), width: 32, height: 32, xf, link: None, placement, pixels: None };
        let mut art = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        // The image reaches past the picture on the left.
        art.set_image_corners([(-20.0, 3.3), (97.0, 0.0), (90.0, 95.0), (10.0, 99.5)].map(|(x, y)| Point::new(x, y))).unwrap();
        if let Some(area) = clip {
            let clip = Node::path(d.alloc_id(), craft_geom::shapes::ellipse(area), Appearance::default());
            let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let mut blends = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(48.0, 48.0, 52.0, 52.0)), white);
            blends.blend = vectorcraft_color::BlendMode::Multiply;
            let children = [clip, art, blends].map(Arc::new).to_vec();
            art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        }
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        crate::group::WHOLE_LAYERS.set(whole);
        let options = RenderOptions { outline, background: None, ..Default::default() };
        let image = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &options);
        crate::group::WHOLE_LAYERS.set(false);
        assert!(image.pixel(40, 40)[3] > 100, "clip {clip:?}, outline {outline}: the image is drawn");
        image
    };
    for clip in [None, Some(Rect::new(25.0, 25.0, 75.0, 75.0)), Some(Rect::new(-200.0, -200.0, 300.0, 300.0))] {
        for outline in [false, true] {
            let (bounded, whole) = (drawn(clip, outline, false), drawn(clip, outline, true));
            let differs = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).find(|&(x, y)| bounded.pixel(x, y) != whole.pixel(x, y));
            let shown = differs.map(|(x, y)| (x, y, bounded.pixel(x, y), whole.pixel(x, y)));
            assert_eq!(shown, None, "clip {clip:?}, outline {outline}: the first pixel that differs");
        }
    }
}

/// A stroke on the clipping path of a warped image's piece is drawn past the piece, at its whole width.
#[test]
fn the_stroke_of_a_warp_pieces_clipping_path_reaches_past_the_piece() {
    let blue_beside = |width: f64| {
        let d = warped(&|p| p, false, false, |g| {
            let last = Arc::make_mut(g.children_mut().unwrap().last_mut().unwrap());
            let clip = Arc::make_mut(&mut last.children_mut().unwrap()[0]);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), width).into();
        });
        let drawn = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, ..Default::default() });
        // The last piece lies in the cell (70, 70)–(90, 90).
        let beside = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| x < 67 || y < 67);
        beside.filter(|&(x, y)| drawn.pixel(x, y)[2] > 200).count()
    };
    assert_eq!(blue_beside(0.0), 0);
    assert!(blue_beside(10.0) > 20, "{} blue pixels beside the piece", blue_beside(10.0));
}

/// Each piece of a distorted image is drawn in layers over the piece alone, in the preview and in Show
/// Images in Outline Mode: layers over the whole picture take as many times the image's pixels as it has
/// pieces.
#[test]
fn the_layers_of_a_distorted_images_pieces_cover_the_pieces_alone() {
    let mut d = Document::new(800.0, 100.0);
    d.images.insert("pic".into(), ImageBlob::png(png_of(32, [255, 0, 0, 255])));
    d.setup.outline_images = true;
    let im = ImageObject { key: "pic".into(), width: 32, height: 32, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.set_image_corners([(0.0, 0.0), (800.0, 0.0), (720.0, 100.0), (80.0, 100.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    for outline in [false, true] {
        crate::group::PIECE_LAYERS.with_borrow_mut(Vec::clear);
        let options = RenderOptions { outline, background: None, ..Default::default() };
        let drawn = Renderer::new().render(&d, 800, 100, Affine::IDENTITY, &options);
        assert!(drawn.pixel(400, 50)[3] > 250, "outline {outline}: the image is drawn");
        let areas = crate::group::PIECE_LAYERS.with_borrow(Vec::clone);
        assert!(areas.len() > 100, "outline {outline}: {} layers", areas.len());
        let whole = 800.0 * 100.0;
        let covered: f64 = areas.iter().sum();
        assert!(covered < 0.1 * whole * areas.len() as f64, "outline {outline}: {covered} pixels in {} layers", areas.len());
        if outline {
            crate::group::PIECE_LAYERS.with_borrow_mut(Vec::clear);
            let (left, top) = (384, 32);
            let view = Affine::translate((-f64::from(left), -f64::from(top)));
            let crop = Renderer::new().render(&d, 32, 32, view, &options);
            let layers = crate::group::PIECE_LAYERS.with_borrow(Vec::len);
            assert!(layers < areas.len() / 4, "{layers} layers in the crop, {} in the whole image", areas.len());
            for y in 0..32 {
                for x in 0..32 {
                    let (a, b) = (crop.pixel(x, y), drawn.pixel(left + x, top + y));
                    let apart = [0, 1, 2, 3].map(|c| a[c].abs_diff(b[c])).into_iter().max();
                    assert!(apart <= Some(1), "crop pixel ({x}, {y}): {a:?} for {b:?}");
                }
            }
        }
    }
}

/// The sides kept for the pieces of bent images do not keep the pieces: they are freed when the
/// cache that counts their bytes drops them.
#[test]
fn the_kept_sides_of_warp_pieces_do_not_hold_the_pieces() {
    // GUARDS: the entry for the sides owned the images too and counted only the bytes of the sides.
    let d = warped(&|p| p, false, false, |_| {});
    let mut r = Renderer::new();
    r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, ..Default::default() });
    assert_eq!((r.live.warp_images.len(), r.live.warp_edges.len()), (1, 1));
    let images = Arc::downgrade(r.live.warp_images.used_in(r.stamp).next().unwrap());
    r.live.warp_images.clear();
    assert!(images.upgrade().is_none(), "the sides keep the images");
}

/// The canvas cuts a distorted image's mesh for the view's scale: more pieces zoomed in, fewer
/// zoomed out, than the mesh files and print take.
#[test]
fn the_canvas_cuts_a_distorted_images_mesh_for_the_zoom() {
    let im =
        ImageObject { key: "pic".into(), width: 400, height: 400, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Image(Box::new(im)));
    n.set_image_corners([(40.0, 0.0), (360.0, 0.0), (400.0, 400.0), (0.0, 400.0)].map(|(x, y)| Point::new(x, y))).unwrap();
    let page = vectorcraft_doc::image_quad::distorted_pieces(&vectorcraft_doc::image_quad::distorted_art(&n).unwrap()).len();
    let n = std::sync::Arc::new(n);
    let mut r = Renderer::new();
    let mut pieces = |scale: f64| vectorcraft_doc::image_quad::distorted_pieces(&r.distorted_art(&n, Affine::scale(scale), false).unwrap()).len();
    let (small, large) = (pieces(1.0 / 25.0), pieces(8.0));
    assert!(small < page && page < large, "{small} {page} {large}");
    // A view that stretches one way and squeezes the other as much keeps its area, and still
    // takes a finer mesh than an unscaled one.
    let (plain, stretched) = (pieces(1.0), r_pieces(&n, Affine::scale_non_uniform(16.0, 1.0 / 16.0)));
    assert!(stretched > plain, "{stretched} {plain}");
}

/// The opacity mask of a warp piece is white in the color model of its document. A mask that shows as
/// white gives the piece its shape, whatever the model and the swatch, and one with ink or gray does not.
#[test]
fn a_mask_that_shows_white_in_any_color_model_is_a_white_shape() {
    let swatch = |color, tint| Paint::Solid { color, swatch: Some("Paper".into()), tint };
    let cases = [
        ("RGB white", Paint::solid(Color::WHITE), true),
        ("CMYK without ink", Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), true),
        ("gray without ink", Paint::solid(Color::gray(0.0)), true),
        ("Lab white", Paint::solid(Color::lab(100.0, 0.0, 0.0)), true),
        ("a Lab yellow", Paint::solid(Color::lab(97.0, 0.0, 60.0)), false),
        ("a white swatch at half its tint", swatch(Color::cmyk(0.0, 0.0, 0.0, 0.0), 0.5), true),
        ("light gray", Paint::solid(Color::gray(0.1)), false),
        ("a yellow swatch", swatch(Color::cmyk(0.0, 0.0, 0.5, 0.0), 1.0), false),
    ];
    for (what, paint, white) in cases {
        let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let art = Node::path(NodeId(1), shape, Appearance::basic(paint, Paint::None, 0.0));
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        assert_eq!(crate::blobs::white_shape_mask(&mask), white, "{what}");
    }
}

fn r_pieces(n: &std::sync::Arc<Node>, view: Affine) -> usize {
    vectorcraft_doc::image_quad::distorted_pieces(&Renderer::new().distorted_art(n, view, false).unwrap()).len()
}
