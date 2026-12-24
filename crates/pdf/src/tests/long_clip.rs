//! Clipping paths longer than PDF renderers draw at high resolutions: an opaque image in one is
//! drawn once for each part of the path, and other art keeps the path whole.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, ImageObject, Knockout, Node, NodeId, NodeKind, OpacityMask};

use crate::*;

/// The outline of one path that a renderer of 2^22 pixels along a path draws whole at 2400 dpi.
const LONGEST: f64 = 4_194_304.0 * 72.0 / 2400.0;

/// Red pixels, `alpha` opaque.
fn red(alpha: u8) -> ImageBlob {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, alpha])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    ImageBlob::new("image/png", png.into_inner())
}

/// A 600 × 600 pt document with a red image, `alpha` opaque, over all of it, in a clip group whose
/// clipping path is `n` × `n` squares. `change` changes the clipping path and the image first.
fn squares(n: u32, alpha: u8, change: impl FnOnce(&mut Node, &mut Node)) -> Document {
    let mut d = Document::new(600.0, 600.0);
    let pitch = 600.0 / f64::from(n);
    let square = |i: u32| {
        let (x, y) = (f64::from(i % n) * pitch, f64::from(i / n) * pitch);
        shapes::rectangle(Rect::new(x, y, x + pitch / 2.0, y + pitch / 2.0)).subpaths
    };
    let path = PathData::new((0..n * n).flat_map(square).collect());
    let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false };
    let mut clip = Node::new(d.alloc_id(), kind);
    d.images.insert("red".into(), red(alpha));
    let image =
        ImageObject { key: "red".into(), width: 2, height: 2, xf: Affine::scale(300.0), link: None, placement: Default::default(), pixels: None };
    let mut image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    change(&mut clip, &mut image);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, group).unwrap();
    d
}

/// A marked clipping path above the image it clips is written as one below the image is, in one
/// piece or in several.
#[test]
fn a_clipping_path_above_its_art_is_written_the_same() {
    for n in [4, 90] {
        let below = squares(n, 255, |_, _| ());
        let mut above = below.clone();
        above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
        assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
        assert!(!clip_outlines(&pdf(&below)).is_empty());
        assert_eq!(clip_outlines(&pdf(&above)), clip_outlines(&pdf(&below)), "{n} squares across");
        assert_eq!(draws(&pdf(&above)), draws(&pdf(&below)), "{n} squares across");
    }
}

/// The PDF of `d` as text.
fn pdf(d: &Document) -> String {
    pdf_with(d, json!({"compatibility": "1.7", "compression": {"compressText": false}}))
}

/// The PDF of `d` with `settings`, as text.
fn pdf_with(d: &Document, settings: serde_json::Value) -> String {
    let settings = serde_json::from_value(settings).unwrap();
    let bytes = export(d, &PdfOptions { settings, created: Some(0), ..Default::default() }).unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The length across and down of each clipping path in the content streams of `pdf`.
fn clip_outlines(pdf: &str) -> Vec<f64> {
    let (mut out, mut length) = (vec![], 0.0);
    let (mut at, mut start) = ([0.0; 2], [0.0; 2]);
    let mut numbers: Vec<f64> = vec![];
    for token in pdf.split_ascii_whitespace() {
        if let Ok(v) = token.parse() {
            numbers.push(v);
            continue;
        }
        let to = numbers.last_chunk::<2>().copied();
        match (token, to) {
            ("m", Some(to)) => (at, start) = (to, to),
            ("l", Some(to)) => {
                length += (to[0] - at[0]).abs() + (to[1] - at[1]).abs();
                at = to;
            }
            ("h", _) => {
                length += (start[0] - at[0]).abs() + (start[1] - at[1]).abs();
                at = start;
            }
            ("W" | "W*", _) => out.push(std::mem::take(&mut length)),
            ("f" | "S" | "n", _) => length = 0.0,
            _ => {}
        }
        numbers.clear();
    }
    out
}

/// How often the content streams of `pdf` draw an image or a form.
fn draws(pdf: &str) -> usize {
    pdf.split_ascii_whitespace().filter(|t| *t == "Do").count()
}

#[test]
fn an_opaque_image_in_a_long_clipping_path_is_drawn_part_by_part() {
    let pdf = pdf(&squares(300, 255, |_, _| {}));
    let outlines = clip_outlines(&pdf);
    assert!(outlines.iter().all(|l| *l <= LONGEST), "{outlines:?}");
    // The squares are 300 × 300 × 4 sides of 1 pt long: no part is left out.
    assert!(outlines.iter().sum::<f64>() >= 360_000.0, "{outlines:?}");
    let parts = draws(&pdf);
    assert!(parts > 1);
    assert_eq!(outlines.len(), 2 * parts, "each part has its rectangle and its path");
    assert_eq!(pdf.matches("/Subtype/Image").count(), 1, "the parts draw one image");
}

/// Puts the image of a document of [`squares`] in one more clip group, whose clipping path is bars
/// across the document, one for each `pitch` of its height and half as high. `change` changes that
/// path and the group first.
fn in_bars(d: &mut Document, pitch: f64, change: impl FnOnce(&mut Node, &mut Node)) {
    let bar = |i: u32| shapes::rectangle(Rect::new(0.0, f64::from(i) * pitch, 600.0, (f64::from(i) + 0.5) * pitch)).subpaths;
    let path = PathData::new((0..(600.0 / pitch) as u32).flat_map(bar).collect());
    let mut clip = Node::new(d.alloc_id(), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false });
    let outer = d.layers[0].children().unwrap()[0].id;
    let image = d.node(outer).unwrap().children().unwrap()[1].id;
    let image = d.remove(image).unwrap();
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![], clip: true });
    change(&mut clip, &mut group);
    let NodeKind::Group { children, .. } = &mut group.kind else { panic!("not a group") };
    children.extend([Arc::new(clip), image]);
    d.insert(Some(outer), 1, group).unwrap();
}

/// An image that a flattener clips to the pixels its art paints is in two clipping paths: every part
/// is in both, so the gaps of the inner one stay open.
#[test]
fn an_opaque_image_in_two_clipping_paths_is_drawn_part_by_part_in_both() {
    // The outer path is long, and the inner one is short or long too (600 bars of over 1,200 pt).
    for pitch in [100.0, 1.0] {
        let mut d = squares(300, 255, |_, _| {});
        in_bars(&mut d, pitch, |_, _| {});
        let pdf = pdf(&d);
        let outlines = clip_outlines(&pdf);
        assert!(outlines.iter().all(|l| *l <= LONGEST), "{pitch}: {outlines:?}");
        let parts = draws(&pdf);
        assert!(parts > 1, "{pitch}");
        assert_eq!(outlines.len(), 3 * parts, "{pitch}: each part has its rectangle and both paths");
        assert_eq!(pdf.matches("/Subtype/Image").count(), 1, "{pitch}: the parts draw one image");
        // No part of either path is left out down to the last bar, half a pitch above the bottom.
        let of_path = |i: usize| outlines.iter().skip(i).step_by(3).sum::<f64>();
        let rows = ((600.0 - pitch / 2.0) / 2.0).floor();
        assert!(of_path(1) >= rows * 1200.0, "{pitch}: {outlines:?}");
        assert!(of_path(2) >= 1200.0 * 600.0 / pitch, "{pitch}: {outlines:?}");
    }
}

/// Two paths are divided together: an inner one that needs too many parts for the page is in few enough
/// where a short outer one shows it.
#[test]
fn a_dense_inner_path_is_divided_where_the_outer_path_shows_it() {
    // One square over a quarter of the document, around 20,000 bars.
    let mut d = squares(1, 255, |_, _| {});
    in_bars(&mut d, 0.03, |_, _| {});
    let pdf = pdf(&d);
    let (outlines, parts) = (clip_outlines(&pdf), draws(&pdf));
    assert!(parts > 1);
    assert_eq!(outlines.len(), 3 * parts, "each part has its rectangle and both paths");
    assert!(outlines.iter().all(|l| *l <= LONGEST), "{outlines:?}");
}

/// An inner clip group that does more than clip is drawn as it is.
#[test]
fn an_inner_clip_group_that_paints_or_shows_through_keeps_the_long_clipping_path_whole() {
    type Change = fn(&mut Node, &mut Node);
    let filled: Change = |clip, _| clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let stroked: Change = |clip, _| clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.1).into();
    let mask: Change = |_, group| group.extras_mut().mask = Some(Box::new(OpacityMask::new(shade(), true)));
    let cases: [(&str, Change); 7] = [
        ("a filled clipping path", filled),
        ("a stroked clipping path", stroked),
        ("an isolated group", |_, group| group.isolate = true),
        ("a knockout group", |_, group| group.knockout = Knockout::On),
        ("an opacity mask", mask),
        ("opacity", |_, group| group.opacity = 0.5),
        ("a blend mode", |_, group| group.blend = BlendMode::Multiply),
    ];
    for (name, change) in cases {
        let mut d = squares(300, 255, |_, _| {});
        in_bars(&mut d, 100.0, change);
        let outlines = clip_outlines(&pdf(&d));
        assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), 1, "{name}: {outlines:?}");
    }
}

#[test]
fn a_short_clipping_path_is_written_whole() {
    let pdf = pdf(&squares(30, 255, |_, _| {}));
    assert_eq!(clip_outlines(&pdf).len(), 1);
    assert_eq!(draws(&pdf), 1);
}

/// Parts overlap, where art that is not opaque would be painted twice.
#[test]
fn art_that_shows_through_keeps_its_long_clipping_path_whole() {
    type Change = fn(&mut Node, &mut Node);
    let filled: Change = |clip, _| clip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let effect: Change = |_, image| {
        let params = json!({"mode": "normal", "opacity": 50.0});
        image.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    };
    let mask: Change = |_, image| image.extras_mut().mask = Some(Box::new(OpacityMask::new(shade(), true)));
    let distorted: Change = |_, image| {
        image.set_image_corners([(0.0, 0.0), (600.0, 0.0), (500.0, 600.0), (100.0, 600.0)].map(Into::into)).unwrap();
    };
    let cases: [(&str, u8, Change); 8] = [
        ("an effect", 255, effect),
        ("an opacity mask", 255, mask),
        ("a distortion", 255, distorted),
        ("see-through pixels", 128, |_, _| {}),
        ("opacity", 255, |_, image| image.opacity = 0.5),
        ("a blend mode", 255, |_, image| image.blend = BlendMode::Multiply),
        ("a color", 255, |_, image| image.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)))),
        ("a filled clipping path", 255, filled),
    ];
    for (name, alpha, change) in cases {
        let outlines = clip_outlines(&pdf(&squares(300, alpha, change)));
        assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), 1, "{name}: {outlines:?}");
    }
}

/// A gray rectangle over the document.
fn shade() -> Node {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 600.0));
    let mut n = Node::new(NodeId(0), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
    n.appearance = Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0).into();
    n
}

#[test]
fn several_objects_keep_their_long_clipping_path_whole() {
    let mut d = squares(300, 255, |_, _| {});
    let group = d.layers[0].children().unwrap()[0].id;
    let mut over = shade();
    over.id = d.alloc_id();
    d.insert(Some(group), 2, over).unwrap();
    let outlines = clip_outlines(&pdf(&d));
    assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), 1, "{outlines:?}");
}

/// A page of 20,000 pt is written in units of 1.389 pt, which make the lengths in the file shorter.
#[test]
fn the_parts_on_a_page_in_larger_units_are_as_short_in_points() {
    let mut d = squares(500, 255, |_, _| {});
    d.artboards[0].rect = Rect::new(0.0, 0.0, 20_000.0, 600.0);
    let pdf = pdf_with(&d, json!({"compatibility": "1.7", "longPagesInPoints": false, "compression": {"compressText": false}}));
    assert!(pdf.contains("/UserUnit"));
    let outlines = clip_outlines(&pdf);
    assert!(outlines.len() > 2 && outlines.iter().all(|l| l * 1.389 <= LONGEST), "{outlines:?}");
}

/// PDF 1.3 and 1.4 files hold no fractions past 32,767, where parts can meet: a path that far along
/// the page stays whole, and the file is written.
#[test]
fn a_long_clipping_path_far_along_a_page_stays_whole_in_early_files() {
    // The squares are 39,000 pt along the page, with the artboard at the document's origin or before
    // it, or that far up it.
    let artboards = [
        (39_000.0, Rect::new(0.0, 0.0, 40_000.0, 600.0)),
        (0.0, Rect::new(-39_000.0, 0.0, 1000.0, 600.0)),
        (0.0, Rect::new(0.0, 0.0, 600.0, 40_000.0)),
    ];
    for (x, artboard) in artboards {
        let along = Affine::translate((x, 0.0));
        let mut d = squares(300, 255, |clip, image| {
            let (NodeKind::Path { path, .. }, NodeKind::Image(im)) = (&mut clip.kind, &mut image.kind) else { panic!("not a path and an image") };
            *path = path.transformed(along);
            im.xf = along * im.xf;
        });
        d.artboards[0].rect = artboard;
        for (version, whole) in [("1.4", 1), ("1.7", 0)] {
            let settings = json!({"compatibility": version, "longPagesInPoints": true, "compression": {"compressText": false}});
            let pdf = pdf_with(&d, settings);
            let outlines = clip_outlines(&pdf);
            assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), whole, "{artboard:?}, {version}: {outlines:?}");
            if whole == 1 {
                assert_eq!((draws(&pdf), outlines.len()), (1, 1), "{artboard:?}, {version}: one image in the whole path");
            } else {
                assert!(draws(&pdf) > 1, "{artboard:?}, {version}");
                assert_eq!(outlines.len(), 2 * draws(&pdf), "{artboard:?}, {version}: each part has its rectangle and its path");
            }
        }
    }
}

/// A color mask draws other pixels than the image's own.
#[test]
fn a_color_mask_that_shows_through_keeps_its_long_clipping_path_whole() {
    let mask = json!({"key": "faded", "from": "red"});
    let mut d = squares(300, 255, |_, image| image.extras_mut().color_mask = Some(Box::new(serde_json::from_value(mask).unwrap())));
    d.images.insert("faded".into(), red(128));
    let outlines = clip_outlines(&pdf(&d));
    assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), 1, "{outlines:?}");
}

/// As with a short clipping path, nothing is drawn in one that a PDF file can't hold.
#[test]
fn a_long_clipping_path_with_a_point_too_far_away_draws_nothing() {
    let d = squares(300, 255, |clip, _| {
        let NodeKind::Path { path, .. } = &mut clip.kind else { return };
        path.subpaths.extend(shapes::rectangle(Rect::new(2e9, 0.0, 3e9, 1.0)).subpaths);
    });
    assert_eq!(draws(&pdf(&d)), 0);
}

#[test]
fn an_image_that_cannot_be_decoded_keeps_its_long_clipping_path_whole() {
    let mut d = squares(300, 255, |_, _| {});
    d.images.insert("red".into(), ImageBlob::new("image/png", b"not an image".to_vec()));
    let outlines = clip_outlines(&pdf(&d));
    assert_eq!(outlines.iter().filter(|l| **l > LONGEST).count(), 1, "{outlines:?}");
}

#[test]
fn a_long_clipping_path_off_the_page_is_written_whole() {
    let mut d = squares(300, 255, |_, _| {});
    // The page shows a corner of the image.
    d.artboards[0].rect = Rect::new(-500.0, -500.0, 60.0, 60.0);
    assert_eq!(draws(&pdf(&d)), 1);
}

#[test]
fn a_stroke_of_a_long_clipping_path_is_drawn_once_over_the_parts() {
    let stroked = |clip: &mut Node, _: &mut Node| clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.1).into();
    let pdf = pdf(&squares(300, 255, stroked));
    assert!(draws(&pdf) > 1);
    let tokens: Vec<&str> = pdf.split_ascii_whitespace().collect();
    let strokes: Vec<usize> = (0..tokens.len()).filter(|i| tokens[*i] == "S").collect();
    assert_eq!(strokes.len(), 1);
    assert!(tokens.iter().rposition(|t| *t == "Do").is_some_and(|last| last < strokes[0]), "the stroke is over the image");
}
