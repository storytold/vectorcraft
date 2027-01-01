//! Paths longer than PDF renderers draw at high resolutions. A filled or stroked one is drawn in parts,
//! and so is an opaque image in a clipping path. Art that would show where parts overlap is drawn once,
//! through a mask of the parts.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Point, Rect, SubPath, shapes};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, ColorMode, Dash, Document, Effect, FillLayer, ImageBlob, ImageObject, Knockout, Node, NodeId, NodeKind,
    OpacityMask, PatternDef, StrokeAlign, StrokeLayer, TextObject,
};

use super::tagged::{link_tree, type_at};
use crate::*;

/// The outline of one path that a renderer of 2^22 pixels along a path draws whole at 2400 dpi.
const LONGEST: f64 = 4_194_304.0 * 72.0 / 2400.0;

/// Red pixels, `alpha` opaque.
fn red(alpha: u8) -> ImageBlob {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, alpha])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    ImageBlob::new("image/png", png.into_inner())
}

/// `n` × `n` squares over 600 × 600 pt, as wide as the gaps between them.
fn grid(n: u32) -> PathData {
    let pitch = 600.0 / f64::from(n);
    let square = |i: u32| {
        let (x, y) = (f64::from(i % n) * pitch, f64::from(i / n) * pitch);
        shapes::rectangle(Rect::new(x, y, x + pitch / 2.0, y + pitch / 2.0)).subpaths
    };
    PathData::new((0..n * n).flat_map(square).collect())
}

/// A 600 × 600 pt document with a red image, `alpha` opaque, over all of it, in a clip group whose
/// clipping path is `n` × `n` squares. `change` changes the clipping path and the image first.
fn squares(n: u32, alpha: u8, change: impl FnOnce(&mut Node, &mut Node)) -> Document {
    let mut d = Document::new(600.0, 600.0);
    let kind = NodeKind::Path { path: grid(n), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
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

/// The length across and down of each path in the content streams of a PDF, by what is done with it.
#[derive(Debug, Default)]
struct Outlines {
    clips: Vec<f64>,
    fills: Vec<f64>,
    strokes: Vec<f64>,
}

impl Outlines {
    /// How many are too long for a renderer. The outline of a stroke goes along both sides of its path.
    fn too_long(&self) -> usize {
        self.clips.iter().chain(&self.fills).filter(|l| **l > LONGEST).count() + self.strokes.iter().filter(|l| **l * 2.0 > LONGEST).count()
    }
}

/// The length across and down of each clipping path in the content streams of `pdf`.
fn clip_outlines(pdf: &str) -> Vec<f64> {
    outlines(pdf).clips
}

fn outlines(pdf: &str) -> Outlines {
    let (mut out, mut length) = (Outlines::default(), 0.0);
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
            ("c", Some(to)) => {
                for p in numbers.as_chunks::<2>().0 {
                    length += (p[0] - at[0]).abs() + (p[1] - at[1]).abs();
                    at = *p;
                }
                at = to;
            }
            ("W" | "W*", _) => out.clips.push(std::mem::take(&mut length)),
            // The cross-reference table has an `f` too.
            ("f" | "f*", _) if length > 0.0 => out.fills.push(std::mem::take(&mut length)),
            ("S", _) => out.strokes.push(std::mem::take(&mut length)),
            ("n", _) => length = 0.0,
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

#[test]
fn a_link_on_an_inner_clipping_path_is_read_where_the_parts_are_drawn() {
    let mut d = squares(300, 255, |_, _| {});
    in_bars(&mut d, 100.0, |clip, _| clip.edit_attrs(|a| a.url = "https://example.com/clip".into()));
    let layer = d.default_layer();
    for (index, y, text) in [(0, 100.0, "Below"), (2, 140.0, "Above")] {
        let mut n = type_at(y, text);
        n.id = d.alloc_id();
        d.insert(layer, index, n).unwrap();
    }
    let tree = [r#"P["Below"]"#, "P[Link (https://example.com/clip)[https://example.com/clip]]", r#"P["Above"]"#];
    assert_eq!(link_tree(&d, json!({"compatibility": "1.7"})), tree);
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

/// Asserts that art in a long clipping path is drawn once, through a mask of the path's parts.
fn assert_masked(pdf: &str, name: &str) {
    let outlines = outlines(pdf);
    assert_eq!(outlines.too_long(), 0, "{name}: {outlines:?}");
    assert!(outlines.fills.iter().sum::<f64>() >= 360_000.0, "{name}: {outlines:?}");
    assert!(is_masked(pdf), "{name}");
}

/// Whether `pdf` has a soft mask that shows what its art paints.
fn is_masked(pdf: &str) -> bool {
    pdf.replace(' ', "").contains("/S/Alpha")
}

/// An inner clip group that does more than clip is drawn once.
#[test]
fn an_inner_clip_group_that_paints_or_shows_through_is_drawn_through_a_mask() {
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
        assert_masked(&pdf(&d), name);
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
fn art_that_shows_through_is_drawn_through_a_mask() {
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
        assert_masked(&pdf(&squares(300, alpha, change)), name);
    }
}

/// The parts are in the mask alone: however many there are, a see-through image is painted once.
#[test]
fn a_see_through_image_is_painted_once_through_the_mask() {
    let [few, more] = [300, 500].map(|n| pdf(&squares(n, 128, |_, _| {})));
    let [fewer_parts, more_parts] = [&few, &more].map(|pdf| outlines(pdf).fills.len());
    assert!(1 < fewer_parts && fewer_parts < more_parts, "{fewer_parts} and {more_parts} parts");
    assert_eq!([&few, &more].map(|pdf| draws(pdf)), [2; 2], "the form that the mask is on and the image in it");
}

/// The PDF that prints `d` with `settings`, as text, its CMYK colors untagged.
fn printed(d: &Document, settings: serde_json::Value) -> String {
    let settings = serde_json::from_value(settings).unwrap();
    let opts = PrintOptions { settings, created: Some(0), uncompressed: true, colors: DocumentColors::Device, ..Default::default() };
    String::from_utf8_lossy(&print(d, &opts).unwrap().bytes).into_owned()
}

/// A mask is transparency: a CMYK page whose art has no other is in a group that blends in CMYK too.
#[test]
fn a_cmyk_page_with_a_mask_of_parts_has_its_page_group() {
    let shaded = |n: u32| {
        let mut d = squares(n, 255, |_, _| {});
        let group = d.layers[0].children().unwrap()[0].id;
        let mut over = shade();
        over.id = d.alloc_id();
        d.insert(Some(group), 2, over).unwrap();
        d
    };
    let patterned = |n: u32| painted(grid(n), fill(pattern_paint("Tile"), |_| {}));
    let inside = |n: u32| painted(grid(n), stroke(0.2, |st| st.align = StrokeAlign::Inside));
    let cases: [(&str, &dyn Fn(u32) -> Document); 3] =
        [("art in a clipping path", &shaded), ("a pattern", &patterned), ("a stroke inside its path", &inside)];
    for (name, document) in cases {
        for (n, masked) in [(300, true), (30, false)] {
            let mut d = document(n);
            d.color_mode = ColorMode::Cmyk;
            for (how, pdf) in [("exported", pdf(&d)), ("printed", printed(&d, json!({})))] {
                let pdf = pdf.replace(' ', "");
                assert_eq!(is_masked(&pdf), masked, "{name}, {how}, {n}");
                assert_eq!(pdf.contains("/Itrue"), masked, "{name}, {how}, {n}: the group of the page");
                assert_eq!(pdf.contains("/CS/DeviceCMYK"), masked, "{name}, {how}, {n}: it blends in CMYK");
            }
        }
    }
}

/// Only a page that holds a mask is put in a group.
#[test]
fn a_cmyk_page_without_a_mask_gets_no_group() {
    let mut d = painted(grid(300), fill(pattern_paint("Tile"), |_| {}));
    d.color_mode = ColorMode::Cmyk;
    // A page with a short pattern comes first.
    let mut other = d.artboards[0].clone();
    other.rect = Rect::new(700.0, 0.0, 1300.0, 600.0);
    d.artboards.insert(0, other);
    let mut short = tile();
    short.id = d.alloc_id();
    short.appearance = fill(pattern_paint("Tile"), |_| {}).into();
    let NodeKind::Path { path, .. } = &mut short.kind else { panic!("not a path") };
    *path = shapes::rectangle(Rect::new(800.0, 100.0, 900.0, 200.0));
    d.insert(d.default_layer(), 1, short).unwrap();
    let pdf = pdf(&d).replace(' ', "");
    assert_eq!(pdf.matches("/Itrue").count(), 1, "one page has a group");
}

/// The flattener leaves no transparency in what prints, so long paths add none back.
#[test]
fn a_job_with_a_flattener_preset_prints_without_masks() {
    let flattened = json!({"advanced": {"flattenerPreset": "high"}});
    let shaded = shaded_squares(|_| {});
    assert!(is_masked(&printed(&shaded, json!({}))), "transparency prints live without a preset");
    let pdf = printed(&shaded, flattened.clone());
    assert!(!is_masked(&pdf), "a mask in a flattened job");
    assert_eq!(outlines(&pdf).too_long(), 0);
    assert!(draws(&pdf) > 1, "the image is drawn part by part");

    // A pattern is opaque there.
    let patterned = painted(grid(300), fill(pattern_paint("Tile"), |_| {}));
    let pdf = printed(&patterned, flattened.clone());
    assert!(!is_masked(&pdf), "a mask in a flattened job");
    assert_eq!(outlines(&pdf).too_long(), 0, "the pattern is painted part by part");

    // Art that can't be drawn over itself keeps the path whole.
    let mut shaded = shaded_squares(|shade| shade.appearance.set_fill(pattern_paint("Tile")));
    shaded.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile())]));
    let pdf = printed(&shaded, flattened);
    assert!(!is_masked(&pdf), "a mask in a flattened job");
    assert_eq!(outlines(&pdf).too_long(), 1);
}

/// The flattener leaves images with alpha and the overprints of plates, which are written live. Long
/// paths can have masks on a page with such art.
#[test]
fn a_flattened_job_masks_long_paths_where_transparency_is_left() {
    let image = squares(300, 128, |_, _| {});
    let mut overprint = painted(grid(300), fill(Paint::solid(Color::BLACK), |f| f.overprint = true));
    overprint.color_mode = ColorMode::Cmyk;
    let cases = [("a see-through image", image, "composite"), ("an overprint on a plate", overprint, "separations")];
    for (name, document, mode) in cases {
        let settings = json!({"output": {"mode": mode}, "advanced": {"flattenerPreset": "high"}});
        assert_masked(&printed(&document, settings), name);
    }
}

/// A gray rectangle over the document.
fn shade() -> Node {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 600.0, 600.0));
    let mut n = Node::new(NodeId(0), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
    n.appearance = Appearance::basic(Paint::solid(Color::gray(0.5)), Paint::None, 0.0).into();
    n
}

/// The document of [`squares`] with a [`shade`], changed by `change`, over the image in the clip group.
fn shaded_squares(change: impl FnOnce(&mut Node)) -> Document {
    let mut d = squares(300, 255, |_, _| {});
    let group = d.layers[0].children().unwrap()[0].id;
    let mut over = shade();
    over.id = d.alloc_id();
    change(&mut over);
    d.insert(Some(group), 2, over).unwrap();
    d
}

#[test]
fn several_objects_are_drawn_once_through_a_mask() {
    let pdf = pdf(&shaded_squares(|_| {}));
    assert_masked(&pdf, "two objects");
    assert_eq!(draws(&pdf), 2, "the form that the mask is on and the image in it");
    let outlines = outlines(&pdf);
    // Each part has its rectangle and is filled in the mask, and the shade is filled once.
    assert_eq!(outlines.fills.len(), outlines.clips.len() + 1, "{outlines:?}");
}

/// A PDF 1.3 file holds no masks. Opaque art is drawn once for each part there, and art that can't be
/// drawn over itself keeps the path whole.
#[test]
fn several_opaque_objects_are_drawn_part_by_part_in_a_file_without_masks() {
    let settings = json!({"compatibility": "1.3", "compression": {"compressText": false}});
    let plain = pdf_with(&shaded_squares(|_| {}), settings.clone());
    let found = outlines(&plain);
    assert_eq!(found.too_long(), 0, "{found:?}");
    let parts = draws(&plain);
    assert!(parts > 1);
    assert_eq!((found.clips.len(), found.fills.len()), (2 * parts, parts), "each part has the image and the shade: {found:?}");

    let mut patterned = shaded_squares(|shade| shade.appearance.set_fill(pattern_paint("Tile")));
    patterned.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile())]));
    let found = outlines(&pdf_with(&patterned, settings));
    assert_eq!(found.too_long(), 1, "{found:?}");
}

/// The fill of a long clipping path is painted below the art, in parts of its own. Where the file holds no masks,
/// in PDF 1.3 and in a job printed with a flattener preset, opaque art is drawn for each part of the path all the
/// same.
#[test]
fn opaque_art_in_a_filled_clipping_path_is_drawn_part_by_part_in_a_file_without_masks() {
    let d = squares(300, 255, |clip, _| clip.appearance = fill(Paint::solid(Color::BLACK), |_| {}).into());
    let pdf = pdf_with(&d, json!({"compatibility": "1.3", "compression": {"compressText": false}}));
    let found = outlines(&pdf);
    assert_eq!(found.too_long(), 0, "{found:?}");
    let parts = draws(&pdf);
    assert!(parts > 1);
    assert_eq!(found.clips.len(), 2 * parts + found.fills.len(), "the rectangle and the path of each part of the image: {found:?}");
    // The squares are 300 × 300 × 4 sides of 1 pt long: no part of the fill is left out.
    let below = outlines(&pdf[..pdf.find(" Do\n").unwrap()]);
    assert!(below.fills.iter().sum::<f64>() >= 360_000.0, "the fill is below the image: {found:?}");

    let pdf = printed(&d, json!({"advanced": {"flattenerPreset": "high"}}));
    assert!(!is_masked(&pdf), "a mask in a flattened job");
    assert_eq!(outlines(&pdf).too_long(), 0);
    assert!(draws(&pdf) > 1, "the image is drawn part by part");
}

/// Art that can't be drawn over itself keeps a long clipping path with a fill whole in a file without masks. The
/// fill is painted once, below the art.
#[test]
fn a_filled_clipping_path_kept_whole_in_a_file_without_masks_paints_its_fill_once() {
    let mut d = shaded_squares(|shade| shade.appearance.set_fill(pattern_paint("Tile")));
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile())]));
    let clip = d.layers[0].children().unwrap()[0].children().unwrap()[0].id;
    d.node_mut(clip).unwrap().appearance.set_fill(Paint::solid(Color::BLACK));

    let pdf = pdf_with(&d, json!({"compatibility": "1.3", "compression": {"compressText": false}}));
    let found = outlines(&pdf);
    assert_eq!(found.too_long(), 1, "{found:?}");
    assert_eq!(draws(&pdf), 1, "the image is drawn once");
    let below = outlines(&pdf[..pdf.find(" Do\n").unwrap()]);
    let length = below.fills.iter().sum::<f64>();
    assert!((360_000.0..720_000.0).contains(&length), "the fill is painted once below the image: {below:?}");
}

/// The fill of clipping type can show outside its letters, as an underline does, so it is drawn in the whole
/// outline. The image in the type is still drawn part by part.
#[test]
fn an_image_in_long_filled_type_is_drawn_part_by_part_in_a_file_without_masks() {
    let text = vec!["W".repeat(70); 60].join("\n");
    let d = squares(1, 255, |clip, _| {
        let style = CharStyle { size: 8.0, underline: true, ..Default::default() };
        clip.kind = NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 8.0), &text, style)));
        clip.set_clipping_path(true);
    });
    let pdf = pdf_with(&d, json!({"compatibility": "1.3", "compression": {"compressText": false}}));
    let found = outlines(&pdf);
    assert_eq!(found.clips.iter().filter(|l| **l > LONGEST).count(), 1, "the clip of the letters: {found:?}");
    assert!(draws(&pdf) > 1, "the image is drawn part by part");
}

/// The image of a contour gradient on a long path is clipped to that path in a PDF 1.3 file, and drawn
/// once for each part of it.
#[test]
fn a_contour_image_in_a_file_without_masks_is_drawn_for_each_part_of_a_long_outline() {
    let bar = |i: u32| shapes::rectangle(Rect::new(f64::from(i) * 3.0, 0.0, f64::from(i) * 3.0 + 1.5, 600.0)).subpaths;
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let mut d = Document::new(600.0, 600.0);
    d.raster_effects_ppi = 72.0;
    let shape = PathData::new((0..200).flat_map(bar).collect());
    let node = Node::path(d.alloc_id(), shape, Appearance::basic(paint, Paint::None, 0.0));
    d.insert(d.default_layer(), 0, node).unwrap();
    let pdf = pdf_with(&d, json!({"compatibility": "1.3", "compression": {"compressText": false}}));
    let found = outlines(&pdf);
    assert_eq!(found.too_long(), 0, "{found:?}");
    let parts = draws(&pdf);
    assert!(parts > 1, "{found:?}");
    assert_eq!(found.clips.len(), 2 * parts, "each part has its rectangle and its bars: {found:?}");
}

/// The parts of a clipping path in the art of another long one draw that art again too. Both count
/// toward the same number of objects.
#[test]
fn long_clipping_paths_inside_one_another_share_the_limit_on_objects() {
    // `n` bars down the document, as wide as the gaps between them.
    let bars = |n: u32| {
        let pitch = 600.0 / f64::from(n);
        let bar = |i: u32| shapes::rectangle(Rect::new(f64::from(i) * pitch, 0.0, (f64::from(i) + 0.5) * pitch, 600.0)).subpaths;
        PathData::new((0..n).flat_map(bar).collect())
    };
    let settings = json!({"compatibility": "1.3", "compression": {"compressText": false}});
    for (objects, whole) in [(1, false), (3000, true)] {
        let mut d = Document::new(600.0, 600.0);
        // The inner group is not alone in the outer one, so the two paths are not divided together.
        let mut art: Vec<Arc<Node>> = vec![];
        for (n, count) in [(600, objects), (300, 1)] {
            let kind = NodeKind::Path { path: bars(n), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
            let mut children = vec![Arc::new(Node::new(d.alloc_id(), kind))];
            children.append(&mut art);
            for _ in 0..count {
                let mut over = shade();
                over.id = d.alloc_id();
                children.push(Arc::new(over));
            }
            art.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })));
        }
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, (*art[0]).clone()).unwrap();
        let found = outlines(&pdf_with(&d, settings.clone()));
        let fills = found.fills.len();
        assert_eq!(found.too_long() > 0, whole, "{objects} objects: {fills} fills, clips {:?}", found.clips);
        assert!(fills >= 2 * objects, "{objects} objects: the outer path is in parts: {fills} fills");
        assert!(fills <= 1 << 14, "{objects} objects: {fills} fills");
    }
}

/// A small black square.
fn tile() -> Node {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let mut n = Node::new(NodeId(0), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false });
    n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    n
}

/// A 600 × 600 pt document with `path`, painted as `appearance` says.
fn painted(path: PathData, appearance: Appearance) -> Document {
    let mut d = Document::new(600.0, 600.0);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile())]));
    let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: false };
    let mut n = Node::new(d.alloc_id(), kind);
    n.appearance = appearance.into();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// An appearance of one fill, changed by `change`.
fn fill(paint: Paint, change: impl FnOnce(&mut FillLayer)) -> Appearance {
    let mut fill = FillLayer::new(paint);
    change(&mut fill);
    Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }
}

/// An appearance of one stroke, changed by `change`.
fn stroke(width: f64, change: impl FnOnce(&mut StrokeLayer)) -> Appearance {
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    change(&mut stroke);
    Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }
}

/// A linear gradient whose first stop is `opacity` opaque.
fn gradient(opacity: f32) -> Paint {
    let mut gradient = Gradient::default();
    gradient.stops[0].opacity = opacity;
    Paint::Gradient(Box::new(GradientPaint::new(gradient)))
}

#[test]
fn a_long_opaque_fill_is_painted_part_by_part() {
    for (name, paint) in [("a color", Paint::solid(Color::BLACK)), ("a gradient", gradient(1.0))] {
        for version in ["1.3", "1.7"] {
            let settings = json!({"compatibility": version, "compression": {"compressText": false}});
            let pdf = pdf_with(&painted(grid(300), fill(paint.clone(), |_| {})), settings);
            let outlines = outlines(&pdf);
            assert_eq!(outlines.too_long(), 0, "{name}, {version}: {outlines:?}");
            assert!(outlines.fills.iter().sum::<f64>() >= 360_000.0, "{name}, {version}: {outlines:?}");
            assert_eq!(outlines.fills.len(), outlines.clips.len(), "{name}, {version}: each part has its rectangle: {outlines:?}");
            assert!(!is_masked(&pdf), "{name}, {version}");
        }
    }
}

#[test]
fn a_long_fill_that_shows_through_is_painted_once_through_a_mask() {
    let black = || Paint::solid(Color::BLACK);
    let cases = [
        ("opacity", fill(black(), |f| f.opacity = 0.5)),
        ("a blend mode", fill(black(), |f| f.blend = BlendMode::Multiply)),
        ("a gradient", fill(gradient(0.5), |_| {})),
        ("a pattern", fill(pattern_paint("Tile"), |_| {})),
    ];
    for (name, appearance) in cases {
        assert_masked(&pdf(&painted(grid(300), appearance)), name);
    }
    let see_through = pdf(&painted(grid(300), fill(black(), |f| f.opacity = 0.5)));
    assert_eq!(draws(&see_through), 1, "the form that the mask is on");
    let outlines = outlines(&see_through);
    assert_eq!(outlines.fills.len(), outlines.clips.len() + 1, "the parts of the mask and the paint: {outlines:?}");
}

/// A stroke or an object with a blend mode is a group, in which a gradient overprints the art below it,
/// whether the clipping path in it is short or so long that it is written as a mask.
#[test]
fn a_gradient_overprints_in_the_group_of_a_screen_stroke_or_object() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let [cyan, magenta] = [[1.0, 0.0], [0.0, 1.0]].map(|[c, m]| Color::Cmyk { c, m, y: 0.0, k: 0.0 });
    let ramp = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, cyan), GradientStop::new(1.0, magenta)]);
    let art = |side: f64| {
        let square = |look| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look));
        let over = fill(Paint::Gradient(Box::new(GradientPaint::new(ramp.clone()))), |f| f.overprint = true);
        vec![square(fill(Paint::solid(Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 }), |_| {})), square(over)]
    };
    for (n, long) in [(120, true), (2, false)] {
        let kind = NodeKind::Path { path: grid(n), rule: FillRule::NonZero, live: None, clipping: true, guide: false };
        let mut children = vec![Arc::new(Node::new(NodeId(0), kind))];
        children.extend(art(600.0));
        let group = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
        // Long enough for one copy of the art: the first is half its width from the start.
        let line = shapes::line(Point::new(0.0, 300.0), Point::new(600.0, 300.0));
        let mut brushed = painted(line, stroke(1.0, |st| (st.brush, st.blend) = (Some("Art".into()), BlendMode::Screen)));
        store(&mut brushed, &[Brush { name: "Art".into(), kind: BrushKind::Scatter(Scatter { art: group, ..Default::default() }) }]);

        // A placement past the PDF number limits, a whole number of tiles away, writes the tiles one by one.
        let far = Paint::Pattern { pattern: "Two".into(), xf: Affine::translate((2e9, 0.0)) };
        let mut tiled = painted(grid(n), fill(far, |_| {}));
        let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        tiled.patterns.push(PatternDef { tile, ..PatternDef::new("Two", art(100.0)) });
        let id = tiled.layers[0].children().unwrap()[0].id;
        tiled.node_mut(id).unwrap().blend = BlendMode::Screen;

        for (case, mut d, masks) in [("brush art", brushed, 0), ("tiles", tiled, 1)] {
            d.color_mode = ColorMode::Cmyk;
            // The group of a page that blends with the paper has a mask of its own.
            d.page_isolate = true;
            let pdf = pdf(&d);
            // The mask of the long path, and that of the object's group, which does not isolate.
            assert_eq!(pdf.replace(' ', "").matches("/S/Alpha").count(), masks + usize::from(long), "{case}, {n}");
            assert!(pdf.contains("[/DeviceN[/Cyan/Magenta]/DeviceCMYK") && pdf.contains("/ShadingType 2"), "{case}, {n}");
        }
    }
}

/// The tiles of a blending fill, drawn one by one, are in an isolated group in a long path too, whose mask
/// is on a group that does not isolate.
#[test]
fn the_tiles_of_a_blending_fill_are_isolated_in_a_long_path() {
    let counts = [2, 120].map(|n| {
        let far = Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((2e9, 0.0)) };
        let mut d = painted(grid(n), fill(far, |f| f.blend = BlendMode::Screen));
        d.patterns[0].tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        let pdf = pdf(&d).replace(' ', "");
        ["/Itrue", "/S/Alpha"].map(|key| pdf.matches(key).count())
    });
    let [[isolated, masks], long] = counts;
    assert_eq!(long, [isolated, masks + 1], "the long path adds its mask alone");
    assert!(isolated > 0, "{counts:?}");
}

/// A soft mask leaves an element of a PDF knockout group its whole shape, so what the mask hides would
/// be knocked out: a fill that shows through is written whole there.
#[test]
fn a_long_fill_that_shows_through_in_a_knockout_group_stays_whole() {
    let mut d = painted(grid(300), fill(Paint::solid(Color::BLACK), |f| f.opacity = 0.5));
    let layer = d.layers[0].id;
    let squares = d.layers[0].children().unwrap()[0].id;
    let squares = d.remove(squares).unwrap();
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![squares, Arc::new(tile())], clip: false });
    group.knockout = Knockout::On;
    d.insert(Some(layer), 0, group).unwrap();
    let pdf = pdf(&d);
    assert!(pdf.replace(' ', "").contains("/Ktrue"), "a PDF knockout group");
    let outlines = outlines(&pdf);
    assert_eq!(outlines.too_long(), 1, "{outlines:?}");
}

/// The long fill of a clipping path that a translucent object in its knockout clip group knocks out is
/// drawn in parts: in the PDF knockout group when it is opaque, else through soft masks and in no PDF
/// knockout group.
#[test]
fn a_long_clipping_path_fill_that_is_knocked_out_is_drawn_in_parts() {
    let cases = [
        ("a color", fill(Paint::solid(Color::BLACK), |_| {}), true),
        ("a gradient", fill(gradient(1.0), |_| {}), true),
        ("opacity", fill(Paint::solid(Color::BLACK), |f| f.opacity = 0.5), false),
        ("a see-through gradient", fill(gradient(0.5), |_| {}), false),
        ("overprint", fill(Paint::solid(Color::BLACK), |f| f.overprint = true), false),
    ];
    for (name, appearance, knockout) in cases {
        let mut d = squares(300, 255, |clip, _| clip.appearance = appearance.into());
        let group = d.layers[0].children().unwrap()[0].id;
        let member = Arc::new(Node { opacity: 0.5, ..tile() });
        let group = d.node_mut(group).unwrap();
        group.knockout = Knockout::On;
        group.children_mut().unwrap()[1] = member;
        let pdf = pdf(&d);
        assert_eq!(pdf.replace(' ', "").contains("/Ktrue"), knockout, "{name}");
        let outlines = outlines(&pdf);
        assert_eq!(outlines.too_long(), 0, "{name}: {outlines:?}");
    }
}

/// A long opaque path that knocks out the fill of a clipping path is drawn in the PDF knockout group,
/// unless its fill overprints or the object has a blend mode: then it is drawn through soft masks.
#[test]
fn a_long_path_that_overprints_or_blends_over_a_clipping_path_fill_is_drawn_through_soft_masks() {
    for (overprint, blend, knockout) in [(false, BlendMode::Normal, true), (true, BlendMode::Normal, false), (false, BlendMode::Multiply, false)] {
        let mut d = painted(grid(300), fill(Paint::solid(Color::BLACK), |f| f.overprint = overprint));
        in_filled_knockout_clip(&mut d, |n| (n.opacity, n.blend) = (0.5, blend));
        let pdf = pdf(&d);
        assert_eq!(pdf.replace(' ', "").contains("/Ktrue"), knockout, "overprint {overprint}, {blend:?}");
        if !knockout {
            assert_eq!(outlines(&pdf).too_long(), 0, "overprint {overprint}, {blend:?}");
        }
    }
}

/// An object with a brushed stroke, which no soft mask of a knockout group can hold, leaves the long
/// opaque fill of the clipping path in the PDF knockout group, without a warning.
#[test]
fn a_long_opaque_clipping_path_fill_is_knocked_out_beside_a_brushed_stroke() {
    let mut d = squares(300, 255, |clip, _| clip.appearance = fill(Paint::solid(Color::BLACK), |_| {}).into());
    let mut brushed = tile();
    brushed.id = d.alloc_id();
    brushed.transform(Affine::translate((300.0, 300.0)), false);
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    st.brush = Some("3 pt. Round".into());
    brushed.appearance.items.push(AppearanceItem::Stroke(st));
    let faded = Node { id: d.alloc_id(), opacity: 0.5, ..tile() };
    let group = d.layers[0].children().unwrap()[0].id;
    let group = d.node_mut(group).unwrap();
    group.knockout = Knockout::On;
    let children = group.children_mut().unwrap();
    children.truncate(1);
    children.extend([Arc::new(faded), Arc::new(brushed)]);
    let settings = serde_json::from_value(json!({"compatibility": "1.7", "compression": {"compressText": false}})).unwrap();
    let report = export_with_report(&d, &PdfOptions { settings, created: Some(0), ..Default::default() }).unwrap();
    assert!(!report.warnings.iter().any(|w| w.contains("knockout")), "{:?}", report.warnings);
    let pdf = String::from_utf8_lossy(&report.bytes);
    assert_eq!(pdf.replace(' ', "").matches("/Ktrue").count(), 1);
    let outlines = outlines(&pdf);
    assert_eq!(outlines.too_long(), 0, "{outlines:?}");
}

/// Puts the only object of `d`, changed by `change`, in a knockout clip group whose filled clipping path
/// is a square as large as the document.
fn in_filled_knockout_clip(d: &mut Document, change: impl FnOnce(&mut Node)) {
    let layer = d.layers[0].id;
    let member = d.layers[0].children().unwrap()[0].id;
    let mut member = Node::clone(&d.remove(member).unwrap());
    change(&mut member);
    let mut clip = tile();
    clip.id = d.alloc_id();
    clip.transform(Affine::scale(30.0), false);
    clip.set_clipping_path(true);
    let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    group.knockout = Knockout::On;
    d.insert(Some(layer), 0, group).unwrap();
}

/// A long clipping path in a member needs a mask of its parts, and so does one that a stroke inside its
/// path is drawn in. Such a member is drawn through soft masks.
#[test]
fn a_long_clip_that_knocks_out_a_clipping_path_fill_is_drawn_in_parts() {
    let mut clipped = squares(300, 255, |_, _| {});
    in_filled_knockout_clip(&mut clipped, |n| {
        n.opacity = 0.5;
        n.children_mut().unwrap()[1] = Arc::new(tile());
    });
    let mut inside = painted(grid(300), stroke(0.1, |st| st.align = StrokeAlign::Inside));
    in_filled_knockout_clip(&mut inside, |n| n.opacity = 0.5);
    for (name, d) in [("a clip group", clipped), ("a stroke inside", inside)] {
        let pdf = pdf(&d);
        assert!(!pdf.replace(' ', "").contains("/Ktrue"), "{name}: soft masks");
        let clips = clip_outlines(&pdf);
        assert!(!clips.is_empty() && !clips.iter().any(|l| *l > LONGEST), "{name}: {clips:?}");
    }
}

/// So is a long stroke that blends in such a group: its path is short enough for one part, and the
/// outline around its dashes is not.
#[test]
fn a_long_stroke_that_knocks_out_a_clipping_path_fill_is_drawn_in_pieces() {
    let down = |i: u32| [0.0, 600.0].map(|y| Point::new(f64::from(i) * 12.0, y));
    let line = PathData::single(SubPath::polyline(&(0..50).flat_map(down).collect::<Vec<_>>(), false));
    let multiplied = |st: &mut StrokeLayer| {
        st.blend = BlendMode::Multiply;
        st.dash = Some(Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false });
    };
    let mut d = painted(line, stroke(1.0, multiplied));
    in_filled_knockout_clip(&mut d, |_| {});
    let pdf = pdf(&d);
    assert!(!pdf.replace(' ', "").contains("/Ktrue"), "soft masks");
    assert!(outlines(&pdf).strokes.len() > 1, "{:?}", outlines(&pdf));
}

/// 400 lines down the document, joined into one when `joined`.
fn lines(joined: bool) -> PathData {
    let ends = |i: u32| {
        let x = f64::from(i) * 1.5 + 0.5;
        let (top, bottom) = (Point::new(x, 0.0), Point::new(x, 600.0));
        if i.is_multiple_of(2) { [top, bottom] } else { [bottom, top] }
    };
    if joined {
        return PathData::single(SubPath::polyline(&(0..400).flat_map(ends).collect::<Vec<_>>(), false));
    }
    PathData::new((0..400).map(|i| SubPath::polyline(&ends(i), false)).collect())
}

#[test]
fn a_long_opaque_stroke_is_drawn_in_pieces() {
    for joined in [false, true] {
        let pdf = pdf(&painted(lines(joined), stroke(0.1, |_| {})));
        let outlines = outlines(&pdf);
        assert_eq!(outlines.too_long(), 0, "{joined}: {outlines:?}");
        // 400 lines of 600 pt: none is left out.
        assert!(outlines.strokes.iter().sum::<f64>() >= 239_999.0, "{joined}: {outlines:?}");
        assert!(!is_masked(&pdf) && outlines.fills.is_empty(), "{joined}: {outlines:?}");
    }
    // A short one is written whole.
    let short = outlines(&pdf(&painted(grid(30), stroke(0.1, |_| {}))));
    assert_eq!(short.strokes.len(), 1, "{short:?}");
}

/// Coordinates are written as `f32`, which holds no fraction of a point ten million points from the
/// origin: the pieces of one line might not run over each other there. Lines that are not joined are not cut.
#[test]
fn a_long_line_too_far_from_the_origin_stays_whole() {
    for (x, joined, whole) in [(0.0, true, false), (1e7, true, true), (1e7, false, false)] {
        let mut d = painted(lines(joined).transformed(Affine::translate((x, 0.0))), stroke(0.1, |_| {}));
        d.artboards[0].rect = Rect::new(x, 0.0, x + 600.0, 600.0);
        let outlines = outlines(&pdf(&d));
        assert_eq!(outlines.strokes.len() == 1, whole, "at {x}, joined {joined}: {outlines:?}");
    }
}

#[test]
fn a_long_stroke_that_shows_through_is_painted_once_through_a_mask() {
    let see_through = pdf(&painted(lines(true), stroke(0.1, |st| st.opacity = 0.5)));
    let outlines = outlines(&see_through);
    assert_eq!(outlines.too_long(), 0, "{outlines:?}");
    assert!(outlines.strokes.len() > 1 && is_masked(&see_through), "{outlines:?}");
    assert_eq!(outlines.fills.len(), 1, "the paint: {outlines:?}");
    assert_eq!(draws(&see_through), 1, "the form that the mask is on");
}

/// A stroke on one side of its path is clipped to that side, by a path as long as its own.
#[test]
fn a_long_stroke_inside_or_outside_its_path_is_clipped_in_parts() {
    for align in [StrokeAlign::Inside, StrokeAlign::Outside] {
        let pdf = pdf(&painted(grid(300), stroke(0.2, |st| st.align = align)));
        assert_masked(&pdf, &format!("{align:?}"));
        assert!(outlines(&pdf).strokes.iter().sum::<f64>() >= 360_000.0, "{align:?}");
    }
}

/// The dashes of a line drawn in pieces go on from piece to piece: each piece starts at its own length
/// into them.
#[test]
fn the_pieces_of_a_long_dashed_line_start_where_its_dashes_are() {
    let dash = Dash { pattern: vec![7.0, 4.0], offset: 0.0, align_corners: false };
    let pdf = pdf(&painted(lines(true), stroke(0.1, |st| st.dash = Some(dash))));
    // `[7 4]0 d`: no space has to follow the bracket.
    let piece = |rest: &str| {
        let operands: Vec<&str> = rest.split_ascii_whitespace().take_while(|t| *t != "m").collect();
        let number = |i: usize| operands[i].parse::<f64>().unwrap();
        assert_eq!(operands[1], "d", "after {}", operands[0]);
        // Its offset, and the point it starts at.
        (number(0), number(operands.len() - 2), number(operands.len() - 1))
    };
    let pieces: Vec<(f64, f64, f64)> = pdf.split("[7 4]").skip(1).map(piece).collect();
    assert!(pieces.len() > 1 && pieces[0].0 == 0.0, "{pieces:?}");
    // The first piece starts at the top of the first line. The lines are 600 pt long and 1.5 pt apart,
    // and go down and up in turn.
    let (_, left, top) = pieces[0];
    for (offset, x, y) in &pieces {
        let line = ((x - left) / 1.5).round();
        let down = (y - top).abs();
        let along = line * 601.5 + if line % 2.0 == 0.0 { down } else { 600.0 - down };
        let apart = (offset - along).rem_euclid(11.0);
        assert!(apart.min(11.0 - apart) < 0.01, "{along} pt along the line, the dashes start at {offset}: {pieces:?}");
    }
    assert_eq!(outlines(&pdf).too_long(), 0);
}

/// Type drawn as outlines makes one path of all of its characters.
#[test]
fn long_type_outlines_are_painted_in_parts() {
    let text = vec!["W".repeat(70); 60].join("\n");
    let plain = CharStyle { size: 8.0, ..Default::default() };
    let patterned = CharStyle { fill: pattern_paint("Tile"), ..plain.clone() };
    let object = fill(Paint::solid(Color::BLACK), |_| {});
    for (name, style, appearance) in [("the object's fill", plain, object), ("a pattern on the characters", patterned, Appearance::default())] {
        let mut d = Document::new(600.0, 600.0);
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile())]));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 8.0), &text, style))));
        n.appearance = appearance.into();
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, n).unwrap();
        let outlines = outlines(&pdf(&d));
        assert_eq!(outlines.too_long(), 0, "{name}: {outlines:?}");
        assert!(outlines.fills.iter().sum::<f64>() > LONGEST, "{name}: the type is long: {outlines:?}");
    }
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
fn an_image_whose_color_mask_shows_through_is_drawn_through_a_mask() {
    let mask = json!({"key": "faded", "from": "red"});
    let mut d = squares(300, 255, |_, image| image.extras_mut().color_mask = Some(Box::new(serde_json::from_value(mask).unwrap())));
    d.images.insert("faded".into(), red(128));
    assert_masked(&pdf(&d), "a color mask");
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
fn an_image_that_cannot_be_decoded_is_not_drawn_part_by_part() {
    let mut d = squares(300, 255, |_, _| {});
    d.images.insert("red".into(), ImageBlob::new("image/png", b"not an image".to_vec()));
    assert_masked(&pdf(&d), "an unreadable image");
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
    // The stroke is long too: it is drawn in pieces, each once.
    let outlines = outlines(&pdf);
    assert_eq!(outlines.too_long(), 0, "{outlines:?}");
    let length = outlines.strokes.iter().sum::<f64>();
    assert!((359_900.0..361_000.0).contains(&length), "{outlines:?}");
    assert!(tokens.iter().rposition(|t| *t == "Do").is_some_and(|last| last < strokes[0]), "the stroke is over the image");
}
