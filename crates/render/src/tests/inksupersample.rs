//! How finely a frame drawn by ink planes is supersampled for its images (#10546): which images
//! the walk sees, through clipping paths, symbols and 9-slice cells, and how much it looks at.

use crate::renderer::{FINE_IMAGE_VISITED, FineImages};
use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, ImageObject, Node, NodeKind, Symbol, SymbolNineSlice};

/// An image of `px` × `px` pixels placed by `xf` (the walk needs no pixels).
fn image(d: &mut Document, px: u32, xf: Affine) -> Node {
    let im = ImageObject { key: "img".into(), width: px, height: px, xf, link: None, placement: Default::default(), pixels: None };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))
}

fn rect(d: &mut Document, r: Rect) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), Paint::None, 0.0))
}

fn group(d: &mut Document, children: Vec<Node>, clip: bool) -> Node {
    Node::new(d.alloc_id(), NodeKind::Group { children: children.into_iter().map(Arc::new).collect(), clip })
}

fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

fn add_symbol(d: &mut Document, name: &str, art: Node) {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
}

fn place(d: &mut Document, n: Node) {
    let layer = Some(d.layers[0].id);
    d.insert(layer, usize::MAX, n).unwrap();
}

/// The narrowest image pixel of `d`'s 16 × 16 pt page drawn at 1 px/pt.
fn finest(d: &Document) -> Option<f64> {
    FineImages::finest(d, Affine::IDENTITY, 16, 16, true)
}

/// An image whose clipping path lies outside the output draws nothing there, so it doesn't make
/// the frame finer; inside the same output, it does.
#[test]
fn a_clipped_out_image_leaves_the_frame_as_it_is() {
    for (path, shows) in [(Rect::new(100.0, 100.0, 110.0, 110.0), false), (Rect::new(4.0, 4.0, 12.0, 12.0), true)] {
        let mut d = Document::new(16.0, 16.0);
        let clip = rect(&mut d, path);
        let fine = image(&mut d, 64, Affine::scale(0.25));
        let g = group(&mut d, vec![clip, fine], true);
        place(&mut d, g);
        assert_eq!(finest(&d).is_some(), shows, "clipping path {path:?}: {:?}", finest(&d));
        d.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
        assert_eq!(d.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
        assert_eq!(finest(&d).is_some(), shows, "clipping path {path:?} above the image: {:?}", finest(&d));
    }
}

/// An image many symbols deep (each holding an instance of the next) is found, as drawing draws it.
#[test]
fn an_image_deep_in_nested_symbols_is_found() {
    let mut d = Document::new(16.0, 16.0);
    let fine = image(&mut d, 64, Affine::scale(0.25));
    let art = group(&mut d, vec![fine], false);
    add_symbol(&mut d, "S0", art);
    for level in 1..12 {
        let inner = instance(&mut d, &format!("S{}", level - 1), Affine::IDENTITY);
        let art = group(&mut d, vec![inner], false);
        add_symbol(&mut d, &format!("S{level}"), art);
    }
    let top = instance(&mut d, "S11", Affine::IDENTITY);
    place(&mut d, top);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.25).abs() < 1e-9), "got {got:?}");
}

/// An enlarged instance of a symbol with 9-slice guides draws its corners at their natural size:
/// an image in a corner is measured there, not at the instance's scale.
#[test]
fn an_image_in_a_9_slice_corner_keeps_its_natural_size() {
    let mut d = Document::new(16.0, 16.0);
    // A 4 × 4 pt symbol with a 1 × 1 pt image of 4 pixels in its top-left corner cell.
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
    let corner = image(&mut d, 4, Affine::scale(0.25));
    let art = group(&mut d, vec![frame, corner], false);
    add_symbol(&mut d, "Frame", art);
    d.set_symbol_nine_slice("Frame", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    let big = instance(&mut d, "Frame", Affine::scale(4.0));
    place(&mut d, big);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.25).abs() < 1e-9), "the corner's 0.25 px wide pixels, got {got:?}");
}

/// A 9-slice symbol at its natural size inside another symbol is cut by where the outer instance
/// places it: enlarged with the outer one, its corner keeps its natural size there too.
#[test]
fn a_9_slice_symbol_inside_an_enlarged_symbol_keeps_its_corners() {
    let mut d = Document::new(16.0, 16.0);
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
    let corner = image(&mut d, 4, Affine::scale(0.25));
    let art = group(&mut d, vec![frame, corner], false);
    add_symbol(&mut d, "Frame", art);
    d.set_symbol_nine_slice("Frame", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    let inner = instance(&mut d, "Frame", Affine::IDENTITY);
    let holder = group(&mut d, vec![inner], false);
    add_symbol(&mut d, "Holder", holder);
    let big = instance(&mut d, "Holder", Affine::scale(4.0));
    place(&mut d, big);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.25).abs() < 1e-9), "the corner's 0.25 px wide pixels, got {got:?}");
}

/// Instances of symbols holding instances of symbols are measured once a symbol: the walk looks
/// at each object of the document and of each symbol's art a bounded number of times, not once for
/// every instance that shows it.
#[test]
fn nested_instances_are_measured_once_a_symbol() {
    let mut d = Document::new(16.0, 16.0);
    let fine = image(&mut d, 64, Affine::scale(0.25));
    let art = group(&mut d, vec![fine], false);
    add_symbol(&mut d, "S0", art);
    for level in 1..=5 {
        let inner: Vec<Node> = (0..12).map(|_| instance(&mut d, &format!("S{}", level - 1), Affine::IDENTITY)).collect();
        let art = group(&mut d, inner, false);
        add_symbol(&mut d, &format!("S{level}"), art);
    }
    for _ in 0..12 {
        let top = instance(&mut d, "S5", Affine::IDENTITY);
        place(&mut d, top);
    }
    let objects = d.node_count() + d.symbols.iter().map(|s| s.art.count()).sum::<usize>();
    let before = FINE_IMAGE_VISITED.with(std::cell::Cell::get);
    let got = finest(&d);
    let visits = FINE_IMAGE_VISITED.with(std::cell::Cell::get) - before;
    assert!(got.is_some(), "the image is found");
    assert!(visits <= 2 * objects as u64, "{visits} visits for {objects} objects");
}

/// Many enlarged instances of a 9-slice symbol, in the output and outside it, measure the
/// symbol's art a bounded number of times, not once an instance: its cells come from the art box
/// the walk keeps.
#[test]
fn instances_of_a_9_slice_symbol_measure_its_art_once() {
    let mut d = Document::new(16.0, 16.0);
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
    let corner = image(&mut d, 4, Affine::scale(0.25));
    let art = group(&mut d, vec![frame, corner], false);
    add_symbol(&mut d, "Frame", art);
    d.set_symbol_nine_slice("Frame", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    for i in 0..200 {
        // Every other one far outside the 16 × 16 output.
        let at = if i % 2 == 0 { (0.0, 0.0) } else { (1000.0 + f64::from(i), 0.0) };
        let n = instance(&mut d, "Frame", Affine::translate(at) * Affine::scale(2.0));
        place(&mut d, n);
    }
    let before = vectorcraft_doc::art_boxes_measured();
    let got = finest(&d);
    let measured = vectorcraft_doc::art_boxes_measured() - before;
    assert!(got.is_some(), "the corners' images are found");
    assert!(measured <= 4, "the symbol's art measured {measured} times for 200 instances");
}

/// A clip group in the art of a 9-slice symbol hides what lies outside its clipping path there
/// too: a fine image it hides doesn't make the frame finer.
#[test]
fn a_clip_group_in_a_9_slice_symbol_hides_its_images() {
    for (path, shows) in [(Rect::new(0.0, 0.0, 1.0, 1.0), false), (Rect::new(2.5, 2.5, 4.0, 4.0), true)] {
        let mut d = Document::new(16.0, 16.0);
        let frame = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
        let clip = rect(&mut d, path);
        // In the bottom-right corner cell.
        let fine = image(&mut d, 4, Affine::translate((3.0, 3.0)) * Affine::scale(0.25));
        let clipped = group(&mut d, vec![clip, fine], true);
        let art = group(&mut d, vec![frame, clipped], false);
        add_symbol(&mut d, "Frame", art);
        d.set_symbol_nine_slice("Frame", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
        let big = instance(&mut d, "Frame", Affine::scale(4.0));
        place(&mut d, big);
        assert_eq!(finest(&d).is_some(), shows, "clipping path {path:?}: {:?}", finest(&d));
    }
}

/// An instance in a 9-slice symbol's art that crosses the guides is placed once, by the cell its
/// center is in: its images are measured at that cell's scale, not at the corners'.
#[test]
fn an_instance_across_the_guides_is_measured_in_its_center_cell() {
    let mut d = Document::new(16.0, 16.0);
    // An 80 × 80 unit image of 640 pixels, 0.125 units each.
    let fine = image(&mut d, 640, Affine::scale(0.125));
    let inner = group(&mut d, vec![fine], false);
    add_symbol(&mut d, "Inner", inner);
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let across = instance(&mut d, "Inner", Affine::translate((10.0, 10.0)));
    let art = group(&mut d, vec![frame, across], false);
    add_symbol(&mut d, "Outer", art);
    d.set_symbol_nine_slice("Outer", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    // Twice its size: the corners stay at 25 units, the center cell grows from 50 to 150 (3x).
    let big = instance(&mut d, "Outer", Affine::scale(2.0));
    place(&mut d, big);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.375).abs() < 1e-9), "0.125 units at the center cell's 3x, got {got:?}");
}

/// A clip group whose clipping path lies in one corner cell of a 9-slice symbol moves whole with
/// that cell, members reaching past it included: an instance in it is measured at the corner's
/// natural size, not at the center cell's.
#[test]
fn a_clip_group_in_one_cell_moves_whole_with_it() {
    let mut d = Document::new(16.0, 16.0);
    let fine = image(&mut d, 640, Affine::scale(0.125));
    let inner = group(&mut d, vec![fine], false);
    add_symbol(&mut d, "Inner", inner);
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let path = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
    let across = instance(&mut d, "Inner", Affine::translate((10.0, 10.0)));
    let clipped = group(&mut d, vec![path, across], true);
    let art = group(&mut d, vec![frame, clipped], false);
    add_symbol(&mut d, "Outer", art);
    d.set_symbol_nine_slice("Outer", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    let big = instance(&mut d, "Outer", Affine::scale(2.0));
    place(&mut d, big);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.125).abs() < 1e-9), "the corner's natural 0.125, got {got:?}");
}

/// A live object across the guides of a 9-slice symbol (a repeat of a fine image) draws a copy in
/// each cell it reaches, at that cell's scale: its corner copies, at their natural size, are the
/// finest, not its center cell's.
#[test]
fn a_repeat_across_the_guides_is_measured_in_every_cell() {
    let mut d = Document::new(16.0, 16.0);
    let fine = image(&mut d, 640, Affine::translate((10.0, 10.0)) * Affine::scale(0.125));
    let grid = vectorcraft_doc::TileType::Grid;
    let kind =
        vectorcraft_doc::RepeatKind::Grid { h_spacing: 0.0, v_spacing: 0.0, rows: 1, cols: 1, grid_type: grid, flip_rows: false, flip_cols: false };
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(vectorcraft_doc::RepeatSpec { kind, source: vec![Arc::new(fine)] }));
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0));
    let art = group(&mut d, vec![frame, repeat], false);
    add_symbol(&mut d, "Outer", art);
    d.set_symbol_nine_slice("Outer", SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25));
    // Twice its size: the corners stay at 25 units, the center cell grows 3x.
    let big = instance(&mut d, "Outer", Affine::scale(2.0));
    place(&mut d, big);
    let got = finest(&d);
    assert!(got.is_some_and(|px| (px - 0.125).abs() < 1e-9), "the corner copies' 0.125, got {got:?}");
}

/// A live Rasterize draws its art on its own grid, so a fine image under it counts as the effect's
/// image (here 36 ppi: 2 pt pixels), not as its own 0.25 pt pixels. Inside a symbol, where an
/// instance would scale the art but not the grid, the image still counts, which can only make the
/// frame finer than needed; so does it past the effect's size limits.
#[test]
fn an_image_under_a_live_rasterize_counts_as_the_effects_image() {
    let rasterize = || vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"useDocumentResolution": false, "resolution": 36}),
        visible: true,
    };
    let mut d = Document::new(16.0, 16.0);
    let fine = image(&mut d, 64, Affine::scale(0.25));
    let mut g = group(&mut d, vec![fine], false);
    g.appearance.effects.push(rasterize());
    place(&mut d, g.clone());
    assert_eq!(finest(&d), Some(2.0), "the effect's 2 pt pixels");

    let mut d = Document::new(16.0, 16.0);
    add_symbol(&mut d, "s", g);
    let i = instance(&mut d, "s", Affine::IDENTITY);
    place(&mut d, i);
    assert_eq!(finest(&d), Some(0.25), "inside a symbol, the image's own pixels");

    // Past the effect's limits the art is drawn at the frame's resolution: the image counts.
    let mut d = Document::new(16.0, 16.0);
    let big = image(&mut d, 64, Affine::scale(20.0));
    let mut g = group(&mut d, vec![big], false);
    g.appearance.effects.push(vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"useDocumentResolution": false, "resolution": 2400}),
        visible: true,
    });
    place(&mut d, g);
    assert_eq!(finest(&d), Some(20.0), "a 1,280 pt image at 2,400 ppi is past the limits");
}
