//! The pixels a render returns are the buffer it rendered into, handed over without a copy: a
//! page, a node, a pattern swatch and the image of Effect › Rasterize.

use std::cell::Cell;

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{Appearance, Effect, Node, PatternDef};
use vectorcraft_geom::shapes;

use crate::group::{FINISHED, RASTERIZE_BUFFERS, blank_pixmap, bytes_of, into_bytes};
use crate::*;

/// A red square over 10..30 pt with the effects `fx` (id, params).
fn red_square(fx: &[(&str, serde_json::Value)]) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn finished() -> usize {
    FINISHED.with(Cell::get)
}

/// A pixmap with the red square drawn into it, over transparency.
fn drawn(w: u16, h: u16) -> Pixmap {
    let mut ctx = crate::threads::single_threaded_context(w, h);
    ctx.set_paint(peniko::Color::from_rgba8(255, 0, 0, 255));
    ctx.fill_rect(&Rect::new(10.0, 10.0, 30.0, 30.0));
    ctx.flush();
    let mut pm = Pixmap::new(w, h);
    ctx.render(&mut pm, &mut Resources::new());
    pm
}

#[test]
fn a_pixmap_is_handed_over_in_its_own_buffer_with_the_same_bytes() {
    let pm = drawn(40, 30);
    let (bytes, at) = (pm.data_as_u8_slice().to_vec(), pm.data().as_ptr() as usize);
    let out = into_bytes(pm);
    assert_eq!(out.as_ptr() as usize, at, "the buffer is handed over, not copied");
    assert!(out == bytes, "the same bytes");
    assert_eq!(&out[(20 * 40 + 20) * 4..][..4], &[255, 0, 0, 255]);
}

#[test]
fn pixels_aligned_wider_than_a_byte_are_copied_with_the_same_bytes() {
    let words: Vec<u32> = (0..1000u32).map(|i| i.wrapping_mul(0x9e37_79b9)).collect();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
    let out = bytes_of(words);
    assert!(out == bytes, "a buffer the cast cannot take is copied byte for byte");
    assert!(bytes_of(Vec::<u32>::new()).is_empty());
    assert!(bytes_of(Vec::<vello_cpu::color::PremulRgba8>::new()).is_empty());
}

#[test]
fn a_blank_pixmap_is_transparent_and_renders_as_a_new_one_does() {
    for (w, h) in [(1, 1), (40, 30), (257, 3)] {
        let blank = blank_pixmap(w, h);
        assert_eq!((blank.width(), blank.height()), (w, h));
        assert!(blank.data_as_u8_slice() == Pixmap::new(w, h).data_as_u8_slice());
    }
    let mut ctx = crate::threads::single_threaded_context(40, 30);
    ctx.set_paint(peniko::Color::from_rgba8(0, 0, 255, 128));
    ctx.fill_rect(&Rect::new(5.0, 5.0, 25.0, 15.0));
    ctx.flush();
    let mut on_blank = blank_pixmap(40, 30);
    ctx.render(&mut on_blank, &mut Resources::new());
    assert!(on_blank.data_as_u8_slice() == drawn_with(&ctx).data_as_u8_slice());
}

/// What `ctx` renders into a new pixmap of its size.
fn drawn_with(ctx: &RenderContext) -> Pixmap {
    let mut pm = Pixmap::new(ctx.width(), ctx.height());
    ctx.render(&mut pm, &mut Resources::new());
    pm
}

#[test]
fn a_page_render_returns_the_buffer_it_rendered_into() {
    let d = red_square(&[]);
    let mut r = Renderer::new();
    for background in [None, Some([255, 255, 255, 255])] {
        let opts = RenderOptions { background, ..Default::default() };
        let out = r.render(&d, 64, 48, Affine::IDENTITY, &opts);
        assert_eq!(out.pixels.len(), 64 * 48 * 4);
        assert_eq!(out.pixels.as_ptr() as usize, finished(), "background {background:?}: the page's pixels are returned without a copy");
    }
}

#[test]
fn a_node_render_returns_the_buffer_it_rendered_into() {
    let d = red_square(&[]);
    let n = d.layers[0].children().unwrap()[0].clone();
    let out = Renderer::new().render_node(&d, &n, 40, 40, Affine::IDENTITY).unwrap();
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "the node's pixels are returned without a copy");
    assert_eq!(&out.pixels[(20 * 40 + 20) * 4..][..4], &[255, 0, 0, 255]);
}

#[test]
fn a_pattern_swatch_returns_the_buffer_it_rendered_into() {
    let mut d = Document::new(100.0, 100.0);
    let red = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut def = PatternDef::new("Checks", vec![Arc::new(red)]);
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    d.patterns.push(def);
    let l = d.layers[0].id;
    let filled =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(pattern_paint("Checks"), Paint::None, 0.0));
    d.insert(Some(l), 0, filled).unwrap();
    let out = render_pattern_swatch(&d, "Checks", 20).unwrap();
    assert_eq!(out.pixels.as_ptr() as usize, finished(), "the swatch's pixels are returned without a copy");
}

#[test]
fn the_rasterize_effect_keeps_the_buffer_it_rendered_its_image_into() {
    RASTERIZE_BUFFERS.with(|b| b.set((0, 0)));
    let d = red_square(&[("rasterize", json!({}))]);
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    Renderer::new().render(&d, 100, 100, Affine::scale(2.0), &opts);
    let (rendered, bytes) = RASTERIZE_BUFFERS.with(Cell::get);
    assert_ne!(rendered, 0, "the effect made its image");
    assert_eq!(bytes, rendered, "the image's pixels are taken from its pixmap without a copy");
}
