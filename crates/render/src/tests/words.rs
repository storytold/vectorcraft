//! A frame rendered in words ([`Renderer::render_words`]): the bytes [`Renderer::render`] returns,
//! rendered straight into the words. Node renders, thumbnails, regions with options and pattern
//! swatches render in words the same way.

use std::cell::Cell;

use craft_geom::shapes;
use vectorcraft_color::{BlendMode as Blend, Color, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, ColorMode, Node, PatternDef};

use crate::group::FINISHED;
use crate::*;

fn rect(d: &mut Document, r: Rect, c: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

/// A 100 × 100 pt page in `mode` with a page-sized rectangle under the nodes `top` makes.
fn page(mode: ColorMode, top: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::rgb(0.8, 0.6, 0.2));
    let top = top(&mut d);
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, below).unwrap();
    for n in top {
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

fn square(d: &mut Document) -> Node {
    rect(d, Rect::new(10.0, 20.0, 60.0, 45.0), Color::rgb(0.1, 0.4, 0.9))
}

/// A half-opaque group that blends with the page under it: drawn offscreen over a copy of it.
fn blending_group(d: &mut Document) -> Node {
    let mut child = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), Color::rgb(0.5, 0.5, 1.0));
    child.blend = Blend::Multiply;
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(child)]);
    g.opacity = 0.5;
    g
}

fn finished() -> usize {
    FINISHED.with(Cell::get)
}

#[test]
fn a_frame_in_words_holds_the_bytes_of_the_same_frame_in_bytes() {
    let rgb = |top: fn(&mut Document) -> Node| page(ColorMode::Rgb, |d| vec![top(d)]);
    let cases = [
        ("a square", rgb(square), RenderOptions::default()),
        ("over no background", rgb(square), RenderOptions { background: None, artboards: false, ..Default::default() }),
        ("a blending group", rgb(blending_group), RenderOptions::default()),
        ("CMYK blending", page(ColorMode::Cmyk, |d| vec![blending_group(d)]), RenderOptions::default()),
        ("supersampled", rgb(square), RenderOptions { supersample: true, ..Default::default() }),
        ("outline", rgb(square), RenderOptions { outline: true, ..Default::default() }),
    ];
    for (what, d, opts) in cases {
        for (w, h, view) in [(100, 100, Affine::IDENTITY), (37, 61, Affine::scale(1.7) * Affine::translate((-5.0, -3.0)))] {
            let bytes = Renderer::new().render(&d, w, h, view, &opts);
            let words = Renderer::new().render_words(&d, w, h, view, &opts);
            assert_eq!((words.width, words.height), (bytes.width, bytes.height), "{what}: the frame's size");
            assert_eq!(words.pixels.len() * 4, bytes.pixels.len(), "{what}: a word a pixel");
            assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == bytes.pixels.as_slice(), "{what} ({w} × {h}): the same bytes");
        }
    }
}

#[test]
fn a_frame_in_words_is_returned_in_the_buffer_it_rendered_into() {
    let d = page(ColorMode::Rgb, |d| vec![square(d)]);
    let mut r = Renderer::new();
    for background in [None, Some([255, 255, 255, 255])] {
        let opts = RenderOptions { background, ..Default::default() };
        let out = r.render_words(&d, 64, 48, Affine::IDENTITY, &opts);
        assert_eq!(out.pixels.len(), 64 * 48);
        assert_eq!(out.pixels.as_ptr() as usize, finished(), "background {background:?}: the words it rendered into are returned");
    }
    let patch = r.render_plain_patch_words(&d, 64, 48, Affine::IDENTITY, &RenderOptions::default()).expect("a plain page renders as a patch");
    assert_eq!(patch.pixels.as_ptr() as usize, finished(), "a patch's words are returned without a copy");
}

#[test]
fn a_region_in_words_holds_the_bytes_of_the_region_in_bytes() {
    let d = page(ColorMode::Rgb, |d| vec![square(d), blending_group(d)]);
    let region = Rect::new(5.0, 15.0, 70.0, 90.0);
    for white in [false, true] {
        let bytes = Renderer::new().render_region(&d, region, 1.3, white);
        let mut r = Renderer::new();
        let words = r.render_region_words(&d, region, 1.3, white);
        assert_eq!((words.width, words.height), (bytes.width, bytes.height), "white {white}: the region's size");
        assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == bytes.pixels.as_slice(), "white {white}: the same bytes");
    }
    let plain = page(ColorMode::Rgb, |d| vec![square(d)]);
    let words = Renderer::new().render_region_words(&plain, region, 1.3, false);
    assert_eq!(words.pixels.as_ptr() as usize, finished(), "a region's words are returned without a copy");
}

/// The page of [`page`] with [`square`], [`blending_group`] and a square filled with the pattern
/// "Checks" (a red square in a 20 pt tile) on it.
fn patterned() -> Document {
    page(ColorMode::Rgb, |d| {
        let red = rect(d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb(1.0, 0.0, 0.0));
        let mut def = PatternDef::new("Checks", vec![Arc::new(red)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        let filled = Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0);
        let filled = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 30.0, 90.0, 90.0)), filled);
        vec![square(d), blending_group(d), filled]
    })
}

fn same_bytes(words: &Rendered<Vec<u32>>, bytes: &Rendered, what: &str) {
    assert_eq!((words.width, words.height), (bytes.width, bytes.height), "{what}: the size");
    assert!(bytemuck::cast_slice::<u32, u8>(&words.pixels) == bytes.pixels.as_slice(), "{what}: the same bytes");
}

#[test]
fn nodes_thumbnails_and_swatches_in_words_hold_the_bytes_of_the_same_renders_in_bytes() {
    let d = patterned();
    let nodes = d.layers[0].children().expect("a layer").to_vec();
    let view = Affine::scale(0.7) * Affine::translate((-4.0, -9.0));
    let supersampled = RenderOptions { supersample: true, precise: true, image_mips: true, ..Default::default() };
    for (i, n) in nodes.iter().enumerate() {
        let bytes = Renderer::new().render_node(&d, n, 53, 41, view).expect("a node render");
        let words = Renderer::new().render_node_words(&d, n, 53, 41, view).expect("a node render");
        same_bytes(&words, &bytes, &format!("node {i}"));
        let outline = RenderOptions { outline: true, ..Default::default() };
        let bytes = Renderer::new().render_node_with(&d, n, 53, 41, view, &outline).expect("a node render");
        let outlined = Renderer::new().render_node_words_with(&d, n, 53, 41, view, &outline).expect("a node render");
        same_bytes(&outlined, &bytes, &format!("node {i} in outline"));
        assert!(outlined.pixels != words.pixels, "node {i}: the options change how it draws");
        for (what, background, opts) in [
            ("transparent", None, RenderOptions::default()),
            ("on white", Some([255; 4]), RenderOptions::default()),
            ("on a translucent color", Some([10, 200, 90, 128]), RenderOptions::default()),
            ("supersampled", None, supersampled.clone()),
            ("supersampled on white", Some([255; 4]), supersampled.clone()),
        ] {
            let bytes = Renderer::new().render_node_thumbnail_with(&d, n, 37, background, &opts).expect("a thumbnail");
            let words = Renderer::new().render_node_thumbnail_words_with(&d, n, 37, background, &opts).expect("a thumbnail");
            same_bytes(&words, &bytes, &format!("node {i}'s thumbnail, {what}"));
        }
        let bytes = Renderer::new().render_node_thumbnail(&d, n, 31, Some([255; 4])).expect("a thumbnail");
        let words = Renderer::new().render_node_thumbnail_words(&d, n, 31, Some([255; 4])).expect("a thumbnail");
        same_bytes(&words, &bytes, &format!("node {i}'s thumbnail on white, default options"));
        let bytes = Renderer::new().render_thumbnail(&d, n.id, 29).expect("a thumbnail");
        let words = Renderer::new().render_thumbnail_words(&d, n.id, 29).expect("a thumbnail");
        same_bytes(&words, &bytes, &format!("node {i}'s thumbnail by id"));
    }
    let region = Rect::new(5.0, 15.0, 70.0, 90.0);
    for (what, opts) in [("outline", RenderOptions { outline: true, ..Default::default() }), ("supersampled", supersampled)] {
        let bytes = Renderer::new().render_region_with(&d, region, 1.3, &opts);
        let words = Renderer::new().render_region_with_words(&d, region, 1.3, &opts);
        same_bytes(&words, &bytes, &format!("the region, {what}"));
    }
    let bytes = render_pattern_swatch(&d, "Checks", 23).expect("a swatch");
    let words = render_pattern_swatch_words(&d, "Checks", 23).expect("a swatch");
    same_bytes(&words, &bytes, "the pattern swatch");
    assert!(render_pattern_swatch_words(&d, "Missing", 23).is_none(), "a pattern the document lacks has no swatch");
    assert!(Renderer::new().render_thumbnail_words(&d, NodeId(u64::MAX), 29).is_none(), "a node the document lacks has no thumbnail");
}

#[test]
fn nodes_thumbnails_and_swatches_in_words_are_returned_in_the_buffer_they_rendered_into() {
    let d = patterned();
    let n = d.layers[0].children().expect("a layer")[1].clone();
    let mut r = Renderer::new();
    let out = r.render_node_words(&d, &n, 40, 40, Affine::IDENTITY).expect("a node render");
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a node's words are returned without a copy");
    let supersampled = RenderOptions { supersample: true, ..Default::default() };
    for background in [None, Some([255; 4])] {
        for (what, opts) in [("", RenderOptions::default()), (" supersampled", supersampled.clone())] {
            let out = r.render_node_thumbnail_words_with(&d, &n, 48, background, &opts).expect("a thumbnail");
            let at = out.pixels.as_ptr() as usize;
            assert_eq!(at, finished(), "background {background:?}{what}: a thumbnail's words are returned without a copy");
        }
    }
    let out = r.render_node_thumbnail_words(&d, &n, 48, Some([255; 4])).expect("a thumbnail");
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a thumbnail on a color's words are returned without a copy");
    let out = r.render_words(&d, 64, 48, Affine::IDENTITY, &supersampled);
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a supersampled frame's words are returned without a copy");
    let out = r.render_thumbnail_words(&d, n.id, 32).expect("a thumbnail");
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a thumbnail's words by id are returned without a copy");
    let plain = page(ColorMode::Rgb, |d| vec![square(d)]);
    let out = r.render_region_with_words(&plain, Rect::new(5.0, 15.0, 70.0, 90.0), 1.3, &RenderOptions::default());
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a region's words with options are returned without a copy");
    let out = render_pattern_swatch_words(&d, "Checks", 20).expect("a swatch");
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "a swatch's words are returned without a copy");
}
