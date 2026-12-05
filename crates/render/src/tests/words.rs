//! A frame rendered in words ([`Renderer::render_words`]): the bytes [`Renderer::render`] returns,
//! rendered straight into the words.

use std::cell::Cell;

use vectorcraft_color::{BlendMode as Blend, Color, Paint};
use vectorcraft_doc::{Appearance, ColorMode, Node};
use vectorcraft_geom::shapes;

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
