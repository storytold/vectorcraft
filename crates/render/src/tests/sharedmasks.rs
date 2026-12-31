//! The parts a clipping path paints (its fill and its stroke, and the frame of area type) take
//! their pixels from one drawing of its opacity mask.

use crate::*;
use craft_geom::{Point, shapes};
use vectorcraft_color::{BlendMode as Blend, Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, ImageBlob, ImageObject, Node, OpacityMask, RepeatKind, RepeatSpec, Symbol, TextKind};

const SQUARE: Rect = Rect::new(20.0, 20.0, 80.0, 80.0);

/// A 100 × 100 Grid Repeat of `source` with 5 pt between the tiles.
fn hundred_by_hundred(d: &mut Document, source: Node) -> Node {
    let mut grid = RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (100, 100);
    }
    Node::new(d.alloc_id(), NodeKind::Repeat(grid))
}

/// The Repeats in the opacity mask of a repeated object count toward the most copies that a Repeat makes. A
/// renderer measures the Repeat again when a symbol shown in that mask gets art that makes many copies.
/// Nested, the instance is in the mask of the mask's own art.
#[test]
fn a_repeat_is_measured_again_when_a_symbol_in_its_mask_changes() {
    for nested in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let art = white(&mut d, SQUARE);
        d.symbols.push(Symbol { dynamic: false, name: "Mask art".into(), art: Arc::new(art) });
        let mut mask = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mask art".into(), xf: Affine::IDENTITY });
        if nested {
            mask = white(&mut d, SQUARE).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        }
        let tile = white(&mut d, SQUARE).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        let repeat = Arc::new(hundred_by_hundred(&mut d, tile));
        let mut r = Renderer::new();
        r.check_symbols(&d);
        let before = r.bounds_of(&d.symbol_boxes(), &repeat).unwrap();
        assert!(before.width() > 99.0 * 65.0 && before.height() > 99.0 * 65.0, "nested {nested}: all tiles are drawn, {before:?}");

        let square = white(&mut d, SQUARE);
        let many = hundred_by_hundred(&mut d, square);
        d.symbols[0].art = Arc::new(many);
        r.check_symbols(&d);
        let after = r.bounds_of(&d.symbol_boxes(), &repeat).unwrap();
        let fresh = Renderer::new().bounds_of(&d.symbol_boxes(), &repeat).unwrap();
        assert!(fresh.height() < before.height(), "nested {nested}: fewer tiles are drawn, {fresh:?} and {before:?}");
        assert_eq!(after, fresh, "nested {nested}");
    }
}

fn white(d: &mut Document, r: Rect) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0))
}

fn fill_and_stroke() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb(1.0, 0.8, 0.6)), Paint::solid(Color::rgb(0.6, 0.8, 1.0)), 6.0)
}

fn in_document(make: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let nodes = make(&mut d);
    let layer = d.layers[0].id;
    for n in nodes {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// A clip group whose clipping path `clip` has a mask, whose art is a clip group like it, and so
/// on for `levels` clipping paths.
fn nested_clip_masks(d: &mut Document, clip: &Node, levels: usize) -> Node {
    let mut art = white(d, Rect::new(30.0, 10.0, 70.0, 90.0));
    for _ in 0..levels {
        let mut masked = clip.clone().with_mask(Some(Box::new(OpacityMask::new(art, true))));
        masked.id = d.alloc_id();
        let content = white(d, Rect::new(40.0, 40.0, 60.0, 60.0));
        art = Node::group(d.alloc_id(), vec![Arc::new(masked), Arc::new(content)]);
        art.set_clips(true);
    }
    art
}

/// Masks nested through painted clipping paths are drawn once each: at any zoom, with the clip
/// groups in a group drawn offscreen, with parts that blend with what is below them, and with a
/// stroke drawn wider than its weight, whose miters reach past the box of the clipping path.
#[test]
fn masks_nested_through_painted_clipping_paths_are_drawn_once_each() {
    let path = Node::path(NodeId(0), shapes::rectangle(SQUARE), fill_and_stroke());
    let mut multiply = path.clone();
    multiply.opacity = 0.5;
    multiply.blend = Blend::Multiply;
    let mut hairline = path.clone();
    let stroke = hairline.appearance.stroke_mut().unwrap();
    (stroke.width, stroke.join, stroke.miter_limit) = (0.01, vectorcraft_doc::LineJoin::Miter, 40.0);
    let views = [Affine::IDENTITY, Affine::translate((-13.3, 4.7)) * Affine::scale(1.7)];
    for (what, clip) in [("path", &path), ("multiply", &multiply), ("hairline", &hairline)] {
        for levels in 1..=5 {
            for in_group in [false, true] {
                let d = in_document(|d| {
                    let mut top = nested_clip_masks(d, clip, levels);
                    if in_group {
                        top = Node::group(d.alloc_id(), vec![Arc::new(top)]);
                        top.opacity = 0.5;
                        top.blend = Blend::Multiply;
                        top.isolate = true;
                    }
                    vec![top]
                });
                for view in views {
                    let mut r = Renderer::new();
                    r.render(&d, 100, 100, view, &RenderOptions::default());
                    assert_eq!(r.masks_drawn, levels as u64, "{what}, {levels} levels, in a group {in_group}, {view:?}");
                }
            }
        }
    }
}

/// Area type that paints its frame draws three parts through one drawing of its mask.
#[test]
fn a_mask_nested_through_area_type_with_a_painted_frame_is_drawn_once() {
    let mut t = TextObject::point(Point::ZERO, "HI", CharStyle::default());
    t.kind = TextKind::Area { frame: shapes::rectangle(SQUARE) };
    t.type_path_paint = Some(Box::new(fill_and_stroke()));
    for run in &mut t.runs {
        run.style.size = 40.0;
        run.style.fill = Paint::solid(Color::WHITE);
        run.style.stroke = Paint::solid(Color::rgb(0.6, 0.8, 1.0));
        run.style.stroke_width = 1.0;
    }
    let clip = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
    for levels in 1..=3 {
        let d = in_document(|d| vec![nested_clip_masks(d, &clip, levels)]);
        let mut r = Renderer::new();
        r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(r.masks_drawn, levels as u64, "{levels} levels");
    }
}

/// A clip group whose clipping path has a red fill, a wide blue stroke, and a mask of white art
/// with an image that can't be decoded at `image_x`. With `levels` above 1 the
/// art also holds a clip group like it, one level less deep.
fn beside_an_undecodable_image(d: &mut Document, levels: usize, image_x: f64) -> Node {
    let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 20.0);
    let path = Node::path(d.alloc_id(), shapes::rectangle(SQUARE), look);
    let xf = Affine::translate((image_x, 40.0));
    let image = ImageObject { key: "bad".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    let mut art = vec![Arc::new(image)];
    if levels > 1 {
        art.push(Arc::new(beside_an_undecodable_image(d, levels - 1, image_x)));
    }
    art.push(Arc::new(white(d, Rect::new(0.0, 0.0, 100.0, 100.0))));
    let art = Node::group(d.alloc_id(), art);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(path.with_mask(Some(Box::new(OpacityMask::new(art, true)))))]);
    group.set_clips(true);
    group
}

/// An image in the mask art that can't be decoded and that only the stroke reaches hides the stroke
/// and not the fill. The masks drawn again for one part stay within a limit however deep they nest.
#[test]
fn an_undecodable_image_beside_a_part_leaves_the_part_shown() {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for levels in [1, 14] {
        let mut d = in_document(|d| vec![beside_an_undecodable_image(d, levels, 87.0)]);
        d.images.insert("bad".into(), ImageBlob::png(b"not a PNG: shared masks".to_vec()));
        let mut r = Renderer::new();
        let got = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        if levels == 1 {
            assert_eq!(got.pixel(50, 50), [255, 0, 0, 255], "the fill");
            assert_eq!(got.pixel(14, 50), [255, 255, 255, 255], "no stroke");
        } else {
            // Within the limit on masks drawn again this draws about 130 masks. Without the limit it
            // is about 680, and a mask for each part at every level is over 32,000.
            assert!(r.masks_drawn < 300, "{} masks drawn", r.masks_drawn);
        }
    }
}

/// A deeply nested mask does not consume the retry budget of a later clipping group. The earlier
/// group's retries leave less of one budget than a retry of the later group's outermost mask takes.
#[test]
fn an_earlier_clip_group_does_not_hide_the_fill_of_a_later_one() {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for earlier in [false, true] {
        let mut d = in_document(|d| {
            let mut nodes = Vec::new();
            if earlier {
                nodes.push(beside_an_undecodable_image(d, 14, 87.0));
            }
            let mut later = beside_an_undecodable_image(d, 5, 87.0);
            later.transform(Affine::translate((100.0, 0.0)), false);
            nodes.push(later);
            nodes
        });
        d.images.insert("bad".into(), ImageBlob::png(b"not a PNG: independent shared masks".to_vec()));
        let got = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts);
        assert_eq!(got.pixel(150, 50), [255, 0, 0, 255], "the later fill, earlier group {earlier}");
    }
}

/// The extra margin of a shared mask reaches an image that neither part's own drawing reaches.
/// Both parts remain visible when the clipping group is itself the art of another mask.
#[test]
fn a_failed_shared_drawing_does_not_hide_an_enclosing_mask_when_both_parts_succeed() {
    let mut d = in_document(|d| {
        let art = beside_an_undecodable_image(d, 1, 94.5);
        let outer = white(d, Rect::new(0.0, 0.0, 100.0, 100.0));
        vec![outer.with_mask(Some(Box::new(OpacityMask::new(art, true))))]
    });
    d.images.insert("bad".into(), ImageBlob::png(b"not a PNG: nested shared margin".to_vec()));
    let mut r = Renderer::new();
    let before = decode_failures();
    let got = r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(r.masks_drawn, 4, "the outer mask, shared drawing and both retries");
    assert!(got.pixel(50, 50)[3] > 0, "the fill contributes to the outer mask");
    assert!(got.pixel(14, 50)[3] > 0, "the stroke contributes to the outer mask");
    assert_eq!(decode_failures(), before, "neither part leaves out an image");
}

/// The parts of a masked clipping path show as two objects do that each have the mask: the fill
/// alone, then the stroke alone.
#[test]
fn a_shared_mask_shows_each_part_as_a_mask_of_its_own_does() {
    let gray = |d: &mut Document| {
        let fill = Appearance::basic(Paint::solid(Color::rgb(0.7, 0.4, 0.9)), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::ellipse(Rect::new(10.5, 5.25, 70.25, 95.5)), fill)
    };
    for (clip, invert) in [(true, false), (false, false), (true, true), (false, true)] {
        let masked = |n: Node, art: Node| {
            let mut m = OpacityMask::new(art, clip);
            m.invert = invert;
            n.with_mask(Some(Box::new(m)))
        };
        let shared = in_document(|d| {
            let path = Node::path(d.alloc_id(), shapes::rectangle(SQUARE), fill_and_stroke());
            let art = gray(d);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(masked(path, art))]);
            group.set_clips(true);
            vec![group]
        });
        let apart = in_document(|d| {
            let look = fill_and_stroke();
            let (fill, stroke) = (look.items[0].paint().clone(), look.items[1].paint().clone());
            [Appearance::basic(fill, Paint::None, 0.0), Appearance::basic(Paint::None, stroke, 6.0)]
                .into_iter()
                .map(|look| {
                    let path = Node::path(d.alloc_id(), shapes::rectangle(SQUARE), look);
                    let art = gray(d);
                    masked(path, art)
                })
                .collect()
        });
        let render = |d: &Document| {
            let mut r = Renderer::new();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            (r.render(d, 100, 100, Affine::IDENTITY, &opts), r.masks_drawn)
        };
        let ((got, once), (want, twice)) = (render(&shared), render(&apart));
        assert_eq!((once, twice), (1, 2), "clip {clip}, invert {invert}");
        for (i, (g, w)) in got.pixels.iter().zip(&want.pixels).enumerate() {
            let (x, y) = (i / 4 % 100, i / 400);
            assert!(g.abs_diff(*w) <= 2, "clip {clip}, invert {invert}, ({x}, {y}): {g}, want {w}");
        }
    }
}
