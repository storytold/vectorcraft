//! Effect › Rasterize on the canvas: the art drawn as square pixels of the effect's resolution
//! over its bounds and the room around them, on white or on nothing, its paths left as they are.

use craft_geom::{Anchor, PathData, Point, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Effect, FillLayer, ImageBlob, ImageObject, Node};

use crate::*;

/// A red shape (`path`, over 10..30 pt) with the effects `fx` (id, params), in a document whose
/// raster effects resolution is `ppi`.
fn doc(path: PathData, fx: &[(&str, Value)], ppi: f64) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = ppi;
    let l = d.layers[0].id;
    let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
    n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A right triangle over 10..30 pt whose long side runs diagonally.
fn triangle() -> PathData {
    let corner = |x, y| Anchor::corner(Point::new(x, y));
    PathData::single(SubPath::new(vec![corner(10.0, 10.0), corner(30.0, 10.0), corner(10.0, 30.0)], true))
}

/// `d` drawn at `zoom` device pixels a point on a transparent canvas `size` pixels square.
fn draw(d: &Document, zoom: f64, size: u32) -> Rendered {
    Renderer::new().render(d, size, size, Affine::scale(zoom), &RenderOptions { background: None, artboards: false, ..Default::default() })
}

fn pixel(r: &Rendered, x: usize, y: usize) -> [u8; 4] {
    let i = (y * r.width as usize + x) * 4;
    [r.pixels[i], r.pixels[i + 1], r.pixels[i + 2], r.pixels[i + 3]]
}

/// Whether each of the `n` × `n` squares `side` device pixels wide from (`at`, `at`) is one color.
fn squares_are_flat(r: &Rendered, at: usize, side: usize, n: usize) -> bool {
    (0..n * n).all(|k| {
        let (x0, y0) = (at + (k % n) * side, at + (k / n) * side);
        let first = pixel(r, x0, y0);
        (0..side * side).all(|i| pixel(r, x0 + i % side, y0 + i / side) == first)
    })
}

#[test]
fn rasterize_draws_the_art_in_pixels_of_its_resolution() {
    // (params, the document's resolution, device pixels a point, device pixels an image pixel)
    let cases = [
        (json!({"useDocumentResolution": false, "resolution": 72}), 300.0, 10.0, 10),
        (json!({"useDocumentResolution": false, "resolution": 72}), 300.0, 2.0, 2),
        (json!({"useDocumentResolution": false, "resolution": 300}), 72.0, 25.0, 6),
        (json!({}), 150.0, 25.0, 12),
    ];
    for (params, ppi, zoom, side) in cases {
        let at = (10.0 * zoom) as usize;
        // The whole image pixels inside the 20 pt triangle's bounds.
        let n = (20.0 * zoom) as usize / side;
        let canvas = (40.0 * zoom) as u32;
        let rasterized = draw(&doc(triangle(), &[("rasterize", params.clone())], ppi), zoom, canvas);
        assert!(squares_are_flat(&rasterized, at, side, n), "{params}");
        // Along the diagonal an image pixel takes the mean of the art it covers.
        let partly = (0..n).map(|k| pixel(&rasterized, at + k * side, at + (n - 1 - k) * side)[3]).filter(|a| *a > 0 && *a < 255).count();
        assert!(partly > n / 2, "{params}: {partly} of {n}");
        // Without the effect the diagonal edge runs through those squares.
        assert!(!squares_are_flat(&draw(&doc(triangle(), &[], ppi), zoom, canvas), at, side, n));
    }
}

#[test]
fn rasterize_is_drawn_where_only_its_image_reaches_the_view() {
    // At 1 ppi a pixel of the image is 72 pt wide: the 20 pt square's image runs to 82 pt.
    let d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[("rasterize", json!({"background": "white"}))], 1.0);
    // A view of 40..80 pt across, where only the image's white reaches.
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let r = Renderer::new().render(&d, 40, 40, Affine::translate((-40.0, 0.0)), &opts);
    assert_eq!(pixel(&r, 20, 20)[3], 255);
    // A blur of 4 pt (6 pt of spread) and 10 pt of white around it: the white reaches 46 pt.
    let fx = [("blur.gaussian", json!({"radius": 4})), ("rasterize", json!({"background": "white", "addAround": 10}))];
    let d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &fx, 72.0);
    let r = Renderer::new().render(&d, 40, 40, Affine::translate((-45.0, 0.0)), &opts);
    assert_eq!(pixel(&r, 0, 20), [255; 4]);
    // A fill's own Rasterize with 100 pt of white around: the white reaches 130 pt.
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[], 72.0);
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    n.appearance.items[0].effects_mut().push(Effect {
        id: "rasterize".into(),
        params: json!({"background": "white", "addAround": 100}),
        visible: true,
    });
    let r = Renderer::new().render(&d, 40, 40, Affine::translate((-115.0, 0.0)), &opts);
    assert_eq!(pixel(&r, 5, 20), [255; 4]);
}

#[test]
fn art_that_paints_nothing_takes_no_room_in_the_image() {
    // A second fill, hidden, under a Gaussian Blur that would spread 15 pt.
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[("rasterize", json!({"background": "white"}))], 72.0);
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    let mut hidden = n.appearance.items[0].clone();
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut hidden {
        f.visible = false;
        f.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 10}), visible: true });
    }
    n.appearance.items.push(hidden.clone());
    // A third, hidden too, offset 5 pt outward.
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut hidden {
        f.effects = vec![Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true }];
    }
    n.appearance.items.push(hidden);
    let r = draw(&d, 10.0, 400);
    assert_eq!((pixel(&r, 105, 105), pixel(&r, 95, 200)[3]), ([255, 0, 0, 255], 0));
    // Nor does a hidden member of a group.
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[], 72.0);
    let mut away = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(34.0, 10.0, 38.0, 30.0)), Appearance::default());
    away.visible = false;
    let l = d.layers[0].id;
    let mut members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
    members.push(Arc::new(away));
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
    d.insert(Some(l), 0, group).unwrap();
    assert_eq!(pixel(&draw(&d, 10.0, 400), 350, 200)[3], 0);
    // Nor does a Shaper group's source art, its first member, which paints nothing.
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[], 72.0);
    let none = Appearance::basic(Paint::None, Paint::None, 0.0);
    let source = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(34.0, 10.0, 38.0, 30.0)), none);
    let l = d.layers[0].id;
    let mut members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
    members.insert(0, Arc::new(source));
    let mut group = Node::group(d.alloc_id(), members);
    group.extras_mut().shaper = Some(Box::new(vectorcraft_doc::shaper::ShaperSpec { faces: vec![], edges: vec![] }));
    group.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
    d.insert(Some(l), 0, group).unwrap();
    assert_eq!(pixel(&draw(&d, 10.0, 400), 350, 200)[3], 0);
    // Nor does the path where its only fill's own Transform effect moves the fill away from it.
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[("rasterize", json!({"background": "white"}))], 72.0);
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
        f.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 40}), visible: true });
    }
    let r = draw(&d, 10.0, 800);
    assert_eq!((pixel(&r, 600, 200), pixel(&r, 200, 200)[3]), ([255, 0, 0, 255], 0));
}

#[test]
fn rasterize_covers_the_share_of_a_screen_pixel_its_image_covers() {
    // A 1 pt square from x = 10.25 at 72 ppi and 100%: its image pixel covers a quarter of
    // screen column 11, on white and on nothing.
    let square = || shapes::rectangle(Rect::new(10.25, 10.0, 11.25, 11.0));
    for (params, want) in [(json!({}), [64, 0, 0, 64]), (json!({"background": "white"}), [64, 0, 0, 64])] {
        let r = draw(&doc(square(), &[("rasterize", params.clone())], 72.0), 1.0, 20);
        assert_eq!(pixel(&r, 11, 10), want, "{params}");
        assert_eq!(pixel(&r, 12, 10)[3], 0, "{params}");
    }
}

#[test]
fn objects_wider_than_a_raster_can_be_are_drawn_with_their_pixel_effects() {
    // 65,530 pt across at 100%: wider than the rasters the effects are made in can safely be.
    let bar = || shapes::rectangle(Rect::new(0.0, 10.0, 65_530.0, 11.0));
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    for fx in [("rasterize", json!({"background": "white"})), ("blur.gaussian", json!({"radius": 1}))] {
        let r = Renderer::new().render(&doc(bar(), std::slice::from_ref(&fx), 72.0), 40, 20, Affine::translate((-65_500.0, 0.0)), &opts);
        assert!(pixel(&r, 10, 10)[3] > 0, "{}", fx.0);
    }
}

#[test]
fn a_stack_of_ten_thousand_rasterize_effects_is_drawn() {
    let fx = vec![("rasterize", json!({"background": "white"})); 10_000];
    let r = draw(&doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &fx, 72.0), 1.0, 40);
    assert_eq!(pixel(&r, 20, 20), [255, 0, 0, 255]);
}

#[test]
fn a_stack_of_rasterize_effects_with_shadows_draws_the_content_of_each_once() {
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 1, "color": "#0000ff"}));
    let glow = ("stylize.outerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#00ff00"}));
    // Five Rasterize effects, each followed by a drop shadow and an outer glow: on a 20 pt square
    // at 72 ppi, and on a 300 pt square at 2,400 ppi, whose images are too large for the canvas to
    // draw on their own grid.
    for (ppi, side, zoom) in [(72.0, 20.0, 1.0), (2400.0, 300.0, 0.1)] {
        let rasterize = ("rasterize", json!({"useDocumentResolution": false, "resolution": ppi}));
        let fx: Vec<_> = (0..5).flat_map(|_| [rasterize.clone(), shadow.clone(), glow.clone()]).collect();
        let d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 10.0 + side, 10.0 + side)), &fx, 72.0);
        let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
        let before = drawn();
        let r = draw(&d, zoom, 40);
        assert_eq!(drawn() - before, 5, "{ppi} ppi");
        assert_eq!(pixel(&r, 15, 15), [255, 0, 0, 255], "{ppi} ppi");
    }
}

#[test]
fn a_new_document_resolution_redraws_a_rasterized_member_of_a_blurred_group() {
    let mut d = doc(triangle(), &[("rasterize", json!({}))], 72.0);
    let l = d.layers[0].id;
    let members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 0.5}), visible: true });
    d.insert(Some(l), 0, group).unwrap();
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let mut r = Renderer::new();
    r.render(&d, 400, 400, Affine::scale(10.0), &opts);
    d.raster_effects_ppi = 18.0;
    let again = r.render(&d, 400, 400, Affine::scale(10.0), &opts);
    assert_eq!(again.pixels, Renderer::new().render(&d, 400, 400, Affine::scale(10.0), &opts).pixels);
}

#[test]
fn an_export_draws_the_image_with_the_effects_own_anti_aliasing() {
    // A supersampled Art Optimized export draws its art with hard edges and then averages them;
    // the effect's image keeps its smooth diagonal.
    let d = doc(triangle(), &[("rasterize", json!({"useDocumentResolution": false, "resolution": 72}))], 72.0);
    let opts = RenderOptions { background: None, artboards: false, anti_alias: AntiAlias::Art, supersample: true, ..Default::default() };
    let r = Renderer::new().render_region_with(&d, Rect::new(0.0, 0.0, 40.0, 40.0), 10.0, &opts);
    let partly = (0..20).map(|k| pixel(&r, 105 + k * 10, 105 + (19 - k) * 10)[3]).filter(|a| *a > 0 && *a < 255).count();
    assert!(partly > 10, "{partly} of 20");
}

/// A white square over 0..100 pt with a black bar over 40..60 pt on it, as a group with a Bitmap
/// Rasterize effect at `ppi` on a transparent background, shows the bar in black and the white as
/// nothing: in an image drawn on its own grid (72 ppi) and in one too large for it (2,400 ppi, 11
/// million pixels), at zooms that make image pixels wider and narrower than a screen pixel, in a
/// turned view and without anti-aliasing.
#[test]
fn a_transparent_bitmap_is_black_and_clear_on_the_canvas() {
    for (ppi, anti_alias) in [(72, "art"), (72, "none"), (2400, "art"), (2400, "none")] {
        let params = json!({"useDocumentResolution": false, "resolution": ppi, "colorModel": "bitmap", "antiAlias": anti_alias});
        let mut d = doc(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), &[], 72.0);
        let l = d.layers[0].id;
        let square = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
        square.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
        let bar = shapes::rectangle(Rect::new(40.0, 0.0, 60.0, 100.0));
        let bar = Node::path(d.alloc_id(), bar, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
        members.push(Arc::new(bar));
        let mut group = Node::group(d.alloc_id(), members);
        group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        d.insert(Some(l), 0, group).unwrap();
        // The views: upright at 50%, 100% and 4,000%, and turned 30° about the bar's center.
        let turned = Affine::translate((100.0, 100.0)) * Affine::rotate(30f64.to_radians()) * Affine::translate((-50.0, -50.0));
        let views = [
            Affine::translate((75.0, 75.0)) * Affine::scale(0.5),
            Affine::translate((50.0, 50.0)),
            Affine::translate((100.0, 100.0)) * Affine::scale(40.0) * Affine::translate((-50.0, -50.0)),
            Affine::translate((50.0, 100.0)) * Affine::scale(40.0) * Affine::translate((-40.0, -50.0)),
            turned,
        ];
        for view in views {
            let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
            let r = Renderer::new().render(&d, 200, 200, view, &opts);
            let what = format!("{ppi} ppi, {anti_alias}, {view:?}");
            assert!(r.pixels.chunks(4).all(|p| p[..3] == [0, 0, 0]), "{what}: no white");
            let to_doc = view.inverse();
            // Away from the bar's edges, the pixels in it are black and the others clear.
            for i in (0..200 * 200).step_by(7) {
                let (x, y) = (i % 200, i / 200);
                let p = to_doc * Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let clear_of = |v: f64| (v - 40.0).abs().min((v - 60.0).abs()) > 3.0;
                if clear_of(p.x) && (3.0..97.0).contains(&p.y) {
                    let want = if (40.0..60.0).contains(&p.x) { 255 } else { 0 };
                    assert_eq!(pixel(&r, x, y)[3], want, "{what}: {p:?}");
                }
            }
        }
    }
}

/// A black line thinner than a screen pixel shows as a partly covered pixel in a Bitmap image on a
/// transparent background whose pixels are smaller still.
#[test]
fn a_transparent_bitmap_keeps_thin_black_lines_on_the_canvas() {
    for (ppi, size) in [(2400, 100.0), (2400, 40.0)] {
        let params = json!({"useDocumentResolution": false, "resolution": ppi, "colorModel": "bitmap"});
        let mut d = doc(shapes::rectangle(Rect::new(20.25, 0.0, 20.5, size)), &[], 72.0);
        let l = d.layers[0].id;
        let line = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
        line.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        // A hairline at the far side makes the group `size` points wide.
        let mut far = line.clone();
        far.id = d.alloc_id();
        let NodeKind::Path { path, .. } = &mut far.kind else { panic!("a path") };
        *path = shapes::rectangle(Rect::new(size - 0.25, 0.0, size, size));
        let mut members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
        members.push(Arc::new(far));
        let mut group = Node::group(d.alloc_id(), members);
        group.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
        d.insert(Some(l), 0, group).unwrap();
        let [r, g, b, a] = pixel(&draw(&d, 1.0, 100), 20, 20);
        assert!([r, g, b] == [0, 0, 0] && (40..=90).contains(&a), "{size} pt: {:?}", [r, g, b, a]);
    }
}

#[test]
fn rasterize_without_anti_aliasing_has_hard_edges_at_any_zoom() {
    let fx = [("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "none"}))];
    for zoom in [10.0, 1.0] {
        let r = draw(&doc(triangle(), &fx, 72.0), zoom, (40.0 * zoom) as u32);
        let alphas: Vec<u8> = r.pixels.chunks(4).map(|p| p[3]).collect();
        assert!(alphas.iter().all(|a| *a == 0 || *a == 255), "zoom {zoom}");
        assert!(alphas.contains(&255));
    }
    // A bar 0.6 pt wide covers the center of the image pixel it starts, which it then fills, and
    // which at 50% covers half a screen pixel: it shows there, partly covering it.
    let bar = || shapes::rectangle(Rect::new(10.3, 10.0, 10.9, 30.0));
    assert_eq!(pixel(&draw(&doc(bar(), &fx, 72.0), 10.0, 400), 105, 200)[3], 255);
    let half = pixel(&draw(&doc(bar(), &fx, 72.0), 0.5, 20), 5, 10)[3];
    assert!(half > 0 && half < 255, "{half}");
    // At 100% that image pixel, 10.3..11.3 pt, covers 70% of screen column 10 and 30% of column 11.
    let full = draw(&doc(bar(), &fx, 72.0), 1.0, 40);
    assert_eq!((pixel(&full, 10, 20)[3], pixel(&full, 11, 20)[3]), (178, 77));
}

#[test]
fn rasterize_keeps_what_an_earlier_effect_spreads_beyond_the_bounds() {
    let fx = [("blur.gaussian", json!({"radius": 4})), ("rasterize", json!({"useDocumentResolution": false, "resolution": 72}))];
    let r = draw(&doc(triangle(), &fx, 72.0), 10.0, 400);
    // 1.5 pt left of the triangle's bounds, the blur still shows.
    assert!(pixel(&r, 85, 150)[3] > 0);
    // So does a blur of the fill's own.
    let mut d = doc(triangle(), &fx[1..], 72.0);
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    n.appearance.items[0].effects_mut().push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 4}), visible: true });
    assert!(pixel(&draw(&d, 10.0, 400), 85, 150)[3] > 0);
    // A fill's own Add Around that stays inside a 40 pt stroke takes no room past the stroke.
    let mut d = doc(shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)), &[("rasterize", json!({"background": "white"}))], 72.0);
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    n.appearance.items[0].effects_mut().push(Effect { id: "rasterize".into(), params: json!({"addAround": 10}), visible: true });
    n.appearance.items[1] = vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 40.0));
    let r = draw(&d, 2.0, 200);
    assert_eq!((pixel(&r, 156, 100)[3], pixel(&r, 170, 100)[3]), (255, 0));
}

#[test]
fn rasterize_and_shadows_paint_in_stack_order() {
    let square = || shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 5, "y": 5, "blur": 0, "color": "#0000ff"}));
    let gray = ("rasterize", json!({"colorModel": "grayscale"}));
    // Below the square's corner, only the shadow paints.
    let first = draw(&doc(square(), &[shadow.clone(), gray.clone()], 72.0), 10.0, 400);
    let [r, g, b, a] = pixel(&first, 330, 330);
    assert!(a == 255 && r == g && g == b, "the shadow is rasterized in grayscale: {:?}", [r, g, b, a]);
    let after = draw(&doc(square(), &[gray.clone(), shadow.clone()], 72.0), 10.0, 400);
    assert_eq!(pixel(&after, 330, 330), [0, 0, 255, 255], "a shadow after Rasterize keeps its color");
    // A shadow after Rasterize is the image's: a circle's square image on white casts a square shadow.
    let circle = shapes::ellipse(Rect::new(10.0, 10.0, 30.0, 30.0));
    let cast = draw(&doc(circle, &[("rasterize", json!({"background": "white"})), shadow.clone()], 72.0), 10.0, 400);
    assert_eq!(pixel(&cast, 320, 160), [0, 0, 255, 255]);
    // Between two Rasterize effects, the second one takes it in.
    let between = draw(&doc(square(), &[("rasterize", json!({})), shadow.clone(), gray], 72.0), 10.0, 400);
    let [r, g, b, _] = pixel(&between, 330, 330);
    assert!(r == g && g == b && b > 0, "{:?}", [r, g, b]);
    // A member's shadow is part of a group's art.
    let mut d = doc(square(), std::slice::from_ref(&shadow), 72.0);
    let l = d.layers[0].id;
    let members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
    d.insert(Some(l), 0, group).unwrap();
    assert_eq!(pixel(&draw(&d, 10.0, 400), 330, 330), [0, 0, 255, 255]);
    // So are a member's Crop Marks: the top right mark runs from x 39 to 57 at y 10.
    let mut d = doc(square(), &[("cropMarks", json!({}))], 72.0);
    let l = d.layers[0].id;
    let members = d.children_mut(Some(l)).map(std::mem::take).unwrap();
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
    d.insert(Some(l), 0, group).unwrap();
    let r = draw(&d, 10.0, 400);
    assert!((95..105).any(|y| pixel(&r, 395, y)[3] > 0));
    // So is the shadow in a symbol's art, for its instance.
    let mut d = Document::new(100.0, 100.0);
    let mut art = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    art.appearance.effects.push(Effect { id: shadow.0.into(), params: shadow.1.clone(), visible: true });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Shadowed".into(), art: Arc::new(art) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Shadowed".into(), xf: Affine::translate((20.0, 20.0)) });
    instance.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    assert_eq!(pixel(&draw(&d, 10.0, 400), 330, 330), [0, 0, 255, 255]);
}

#[test]
fn rasterize_takes_in_the_art_of_a_3d_effect() {
    let square = || shapes::rectangle(Rect::new(30.0, 30.0, 50.0, 50.0));
    let extrude = ("threeD.extrude", json!({}));
    let solid = draw(&doc(square(), std::slice::from_ref(&extrude), 72.0), 10.0, 800);
    // Pixels the extruded art covers outside the square.
    let outside: Vec<(usize, usize)> = (0..800 * 800)
        .map(|i| (i % 800, i / 800))
        .filter(|(x, y)| !((300..500).contains(x) && (300..500).contains(y)) && pixel(&solid, *x, *y)[3] == 255)
        .collect();
    assert!(!outside.is_empty());
    let rasterized = draw(&doc(square(), &[extrude, ("rasterize", json!({}))], 72.0), 10.0, 800);
    assert!(outside.iter().all(|(x, y)| pixel(&rasterized, *x, *y)[3] > 0));
}

#[test]
fn rasterize_takes_in_brush_art_wider_than_the_stroke() {
    // A 1 pt line under the 10 pt. Oval brush, which paints about 2 pt from its center line.
    let mut d = Document::new(200.0, 100.0);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
    let mut n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), ap);
    n.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let r = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    assert!(pixel(&r, 100, 52)[3] > 128, "{:?}", pixel(&r, 100, 52));
}

/// Give the 3 pt. Round brush of `d` a round nib of `size` pt.
fn set_nib(d: &mut Document, size: f64) {
    let mut lib = vectorcraft_brush::library(d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = size;
    vectorcraft_brush::store(d, &lib);
}

/// An effect on a brushed stroke itself is made over all of the brush art, here a 40 pt nib on a
/// 1 pt stroke: along the path, along the path a Transform effect of the object or of the stroke
/// makes, and with an arrowhead on the stroke. Feather, Inner Glow and Create Clipping Mask cut the
/// art to its own outline. The brush art is made and measured once for two frames, and measured
/// once when the brush cache has no room for it.
#[test]
fn effects_of_a_brushed_stroke_hold_its_brush_art() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 90}), visible: true };
    let glow = json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4, "source": "center"});
    let effects = [
        ("rasterize", json!({})),
        ("rasterize", json!({"clippingMask": true})),
        ("blur.gaussian", json!({"radius": 2})),
        ("stylize.feather", json!({"radius": 2})),
        ("stylize.innerGlow", glow),
    ];
    for (id, params) in effects {
        for what in ["plain", "moved object", "moved stroke", "arrowhead"] {
            let mut d = Document::new(200.0, 100.0);
            set_nib(&mut d, 40.0);
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            let st = ap.stroke_mut().unwrap();
            st.brush = Some("3 pt. Round".into());
            match what {
                "moved stroke" => st.effects.push(moved.clone()),
                "arrowhead" => st.start_arrow = Some(vectorcraft_doc::Arrowhead::Triangle),
                _ => {}
            }
            st.effects.push(Effect { id: id.into(), params: params.clone(), visible: true });
            let mut n = Node::path(d.alloc_id(), shapes::line((40.0, 30.0).into(), (40.0, 70.0).into()), ap);
            if what == "moved object" {
                n.appearance.effects.push(moved.clone());
            }
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
            let case = format!("{id} {params}, {what}");
            // What two frames of a renderer draw, and how many times it had made and measured brush
            // art after each. The cache of the art of the second renderer has no room.
            let [kept, full] = super::widelayer::with_bounds_kept(|| {
                [false, true].map(|full| {
                    let mut r = Renderer::new();
                    if full {
                        r.brushes.entries = FrameCache::new(0, 0);
                    }
                    [1, 2].map(|_| {
                        let drawn = r.render(&d, 200, 100, Affine::IDENTITY, &opts);
                        (drawn, r.brushes.made, r.brushes.measured)
                    })
                })
            });
            let first = &kept[0].0;
            // 15.5 pt right of the line, inside the nib's 20 pt.
            let (nib, before) = if what.starts_with("moved") { (145, 55) } else { (55, 145) };
            let drawn = pixel(first, nib, 50);
            assert!(drawn[3] > 240, "{case}: {drawn:?}");
            assert_eq!(drawn[0] > 200, id == "stylize.innerGlow", "{case}: the glow is red there: {drawn:?}");
            assert_eq!(pixel(first, before, 50)[3], 0, "{case}");
            for (what, frames) in [("room", &kept), ("no room", &full)] {
                for (drawn, _, measured) in frames {
                    assert!(drawn.pixels == first.pixels, "{case}, {what}: every frame draws the same");
                    assert_eq!(*measured, 1, "{case}, {what}: the brush art is measured once");
                }
            }
            assert_eq!([kept[0].1, kept[1].1], [1, 1], "{case}: the brush art measured is the art drawn");
        }
    }
}

/// Inner Glow and Feather in the effects of a stroke that scatters a clip group follow the round art
/// in it, which leaves the corners of its square clipping path clear.
#[test]
fn effects_of_a_brushed_stroke_follow_the_clipped_art_it_scatters() {
    let glow = json!({"color": "#ff0000", "mode": "normal", "opacity": 100, "blur": 4, "source": "center"});
    let [glowing, feathered] = [("stylize.innerGlow", glow), ("stylize.feather", json!({"radius": 4}))].map(|(id, params)| {
        let mut d = Document::new(120.0, 100.0);
        let disc = shapes::ellipse(Rect::new(-20.0, -20.0, 20.0, 20.0));
        let disc = Node::path(d.alloc_id(), disc, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let square = shapes::rectangle(Rect::new(-20.0, -20.0, 20.0, 20.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::None, Paint::None, 0.0));
        let art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(square), Arc::new(disc)], clip: true });
        let mut lib = vectorcraft_brush::library(&d);
        let scatter = vectorcraft_brush::Scatter { art, ..Default::default() };
        lib.push(vectorcraft_brush::Brush { name: "Discs".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) });
        vectorcraft_brush::store(&mut d, &lib);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let st = ap.stroke_mut().unwrap();
        st.brush = Some("Discs".into());
        // The glow covers half opaque art at its own full strength.
        st.opacity = if id == "stylize.innerGlow" { 0.5 } else { 1.0 };
        st.effects.push(Effect { id: id.into(), params, visible: true });
        // As long as the disc is wide, so one copy lies at the middle of the line.
        let n = Node::path(d.alloc_id(), shapes::line((40.0, 50.0).into(), (80.0, 50.0).into()), ap);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        Renderer::new().render(&d, 120, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() })
    });
    let center = pixel(&glowing, 60, 50);
    assert!(center[0] > 200 && center[3] > 240, "the glow is red over the disc: {center:?}");
    assert_eq!(pixel(&glowing, 43, 33)[3], 0, "and paints nothing in the corner of the square");
    assert!(pixel(&feathered, 60, 50)[3] > 240, "{:?}", pixel(&feathered, 60, 50));
    // 1 pt inside the disc and 6 pt inside the square.
    let edge = pixel(&feathered, 73, 63)[3];
    assert!((1..110).contains(&edge), "the disc fades to its edge: {edge}");
}

/// A stroke whose width profile is zero all along paints nothing plain. The image of a Rasterize on
/// white of its brush art starts at the art, which takes no width from the profile.
#[test]
fn the_image_of_a_brushed_stroke_without_a_plain_line_holds_the_brush_art_alone() {
    let mut d = Document::new(200.0, 100.0);
    set_nib(&mut d, 40.0);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let st = ap.stroke_mut().unwrap();
    st.brush = Some("3 pt. Round".into());
    st.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)] });
    st.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
    let n = Node::path(d.alloc_id(), shapes::line((140.0, 40.0).into(), (140.0, 60.0).into()), ap);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let r = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    assert_eq!(pixel(&r, 155, 50), [0, 0, 0, 255], "inside the nib");
    assert_eq!(pixel(&r, 122, 22), [255; 4], "the image is white in the corner of the nib's box");
    assert_eq!(pixel(&r, 50, 10)[3], 0, "and ends at that box");
}

/// A renderer that drew the Rasterize image of a group or a symbol instance keeps its bounds, and
/// measures it again when the brush of a path in it changes while the object stays the same.
#[test]
fn a_rasterize_image_grows_with_the_brush_of_the_paths_in_it() {
    for what in ["a group", "a symbol instance"] {
        let mut d = Document::new(200.0, 100.0);
        set_nib(&mut d, 10.0);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let line = Node::path(d.alloc_id(), shapes::line((60.0, 50.0).into(), (140.0, 50.0).into()), ap);
        let mut object = if what == "a group" {
            Node::group(d.alloc_id(), vec![Arc::new(line)])
        } else {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Line".into(), art: Arc::new(line) });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY })
        };
        object.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({}), visible: true });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, object).unwrap();
        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let mut r = Renderer::new();
        // 12 pt below the line: outside a 10 pt nib and inside a 40 pt one.
        assert_eq!(pixel(&r.render(&d, 200, 100, Affine::IDENTITY, &opts), 100, 62)[3], 0, "{what}");
        assert_eq!(r.rasterize_bounds.len(), 1, "{what}");
        set_nib(&mut d, 40.0);
        assert!(pixel(&r.render(&d, 200, 100, Affine::IDENTITY, &opts), 100, 62)[3] > 250, "{what}");
    }
}

#[test]
fn rasterize_takes_in_type_that_its_own_fills_effects_move() {
    // "IIII" is set at 40 pt from x 5 pt with a red fill of its own under the characters, and a
    // Transform effect on that fill moves it 100 pt to the right.
    let typed = |fx: &[Effect]| {
        let mut d = Document::new(200.0, 100.0);
        let style = vectorcraft_doc::text::CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let text = vectorcraft_doc::text::TextObject::point(Point::new(5.0, 60.0), "IIII", style);
        let mut n = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::Text(Box::new(text)));
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        fill.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100}), visible: true });
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
        n.appearance.set_contents_at(1);
        n.appearance.effects = fx.to_vec();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() })
    };
    // The pixels right of x 100 that the moved fill paints.
    let moved = |r: &Rendered| (0..200 * 100).filter(|i| i % 200 >= 100 && pixel(r, i % 200, i / 200)[0] > 128).count();
    assert!(moved(&typed(&[])) > 50);
    let rasterize = Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    assert!(moved(&typed(&[rasterize])) > 50);
}

#[test]
fn rasterize_fills_its_area_on_white_and_add_around_grows_it() {
    let circle = || shapes::ellipse(Rect::new(10.0, 10.0, 30.0, 30.0));
    let at = |params: Value| draw(&doc(circle(), &[("rasterize", params)], 72.0), 10.0, 400);
    let white = at(json!({"background": "white"}));
    // Inside the bounds, outside the circle: white; outside the bounds: nothing.
    assert_eq!((pixel(&white, 105, 105), pixel(&white, 200, 200)), ([255; 4], [255, 0, 0, 255]));
    assert_eq!(pixel(&white, 95, 200)[3], 0);
    let clear = at(json!({"background": "transparent"}));
    assert_eq!((pixel(&clear, 105, 105)[3], pixel(&clear, 200, 200)), (0, [255, 0, 0, 255]));
    // Add Around Object: 2 pt more on every side.
    let around = at(json!({"background": "white", "addAround": 2}));
    assert_eq!((pixel(&around, 85, 200), pixel(&around, 75, 200)[3]), ([255; 4], 0));
    // A second Rasterize makes its image over the first one's whole pixels, no larger.
    let twice = draw(&doc(circle(), &[("rasterize", json!({})), ("rasterize", json!({"background": "white"}))], 72.0), 10.0, 400);
    assert_eq!((pixel(&twice, 105, 105), pixel(&twice, 95, 200)[3], pixel(&twice, 305, 200)[3]), ([255; 4], 0, 0));
    // A Feather or an Inner Glow after a Rasterize on white works on the image's square edge.
    let white = ("rasterize", json!({"background": "white"}));
    let feathered = draw(&doc(circle(), &[white.clone(), ("stylize.feather", json!({"radius": 1}))], 72.0), 10.0, 400);
    assert!(pixel(&feathered, 106, 106)[3] > 0);
    let glow = ("stylize.innerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#ff0000", "source": "edge"}));
    let glowing = draw(&doc(circle(), &[white.clone(), glow.clone()], 72.0), 10.0, 400);
    assert!(pixel(&glowing, 102, 102)[1] < 200, "{:?}", pixel(&glowing, 102, 102));
    // With a Rasterize on nothing between them, the glow follows the same edge.
    let glowing = draw(&doc(circle(), &[white, ("rasterize", json!({})), glow], 72.0), 10.0, 400);
    assert!(pixel(&glowing, 102, 102)[1] < 200, "{:?}", pixel(&glowing, 102, 102));
    // Create Clipping Mask: the white stays inside the circle.
    let clipped = at(json!({"background": "white", "clippingMask": true}));
    assert_eq!((pixel(&clipped, 105, 105)[3], pixel(&clipped, 200, 200)), (0, [255, 0, 0, 255]));
    // Inside the outline the white shows where the art paints nothing: a circle stroked only.
    let mut ring = doc(circle(), &[], 72.0);
    let l = ring.layers[0].id;
    let n = Arc::make_mut(&mut ring.children_mut(Some(l)).unwrap()[0]);
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0).into();
    n.appearance.effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white", "clippingMask": true}), visible: true });
    let ring = draw(&ring, 10.0, 400);
    assert_eq!((pixel(&ring, 200, 200), pixel(&ring, 105, 105)[3]), ([255; 4], 0));
    // A stroke 1 pt wide widens the image by half a point a side, as it widens the visual bounds.
    let mut stroked = doc(circle(), &[], 72.0);
    let n = Arc::make_mut(&mut stroked.children_mut(Some(l)).unwrap()[0]);
    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0).into();
    n.appearance.effects.push(Effect {
        id: "rasterize".into(),
        params: json!({"background": "white", "resolution": 720, "useDocumentResolution": false}),
        visible: true,
    });
    let stroked = draw(&stroked, 10.0, 400);
    assert_eq!((pixel(&stroked, 96, 105), pixel(&stroked, 93, 105)[3]), ([255; 4], 0));
}

/// Rasterize params for hard-edged pixels a point wide, with `more`.
fn hard(more: Value) -> Value {
    let mut p = json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "none"});
    if let (Some(p), Some(more)) = (p.as_object_mut(), more.as_object()) {
        p.extend(more.clone());
    }
    p
}

/// A Transform effect after Rasterize enlarges the image it is given: each of the image's pixels
/// is drawn twice as wide, and so is the room around the art.
#[test]
fn rasterize_then_scale_uses_the_pretransform_pixels() {
    for strokes in [false, true] {
        let scale = ("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": strokes}));
        let r = draw(&doc(triangle(), &[("rasterize", hard(json!({}))), scale.clone()], 72.0), 10.0, 400);
        // The 20 × 20 pixels of the image over 10..30 pt, each 2 pt wide over 0..40 pt.
        assert!(squares_are_flat(&r, 0, 20, 20), "Scale Strokes & Effects {strokes}");
        assert_eq!((pixel(&r, 10, 10), pixel(&r, 390, 390)[3]), ([255, 0, 0, 255], 0), "Scale Strokes & Effects {strokes}");
        // 2 pt of white around the art becomes 4 pt: from -4 pt.
        let framed = doc(triangle(), &[("rasterize", hard(json!({"background": "white", "addAround": 2}))), scale], 72.0);
        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let r = Renderer::new().render(&framed, 600, 600, Affine::translate((100.0, 100.0)) * Affine::scale(10.0), &opts);
        assert_eq!((pixel(&r, 65, 300), pixel(&r, 55, 300)[3]), ([255; 4], 0), "Scale Strokes & Effects {strokes}");
        // It is measured where it is drawn: the image over the 10..30 pt art and 2 pt around it,
        // twice as wide about its center.
        let n = framed.layers[0].children().unwrap()[0].clone();
        let b = crate::drawn_bounds(&framed, &n).unwrap();
        assert!((b.x0 + 4.0).abs() < 1e-9 && (b.x1 - 44.0).abs() < 1e-9, "{b:?}");
        assert!(crate::painted_bounds(&framed, &n).is_some_and(|p| p.x0 <= -4.0 && p.x1 >= 44.0));
    }
}

/// A Transform effect after Rasterize turns, reflects or stretches the image it is given, its pixel
/// grid included: the canvas draws what the art before the Transform effect draws, moved by the
/// effect's map.
#[test]
fn rasterize_then_rotate_and_reflect_moves_the_pixel_grid() {
    let about = |m: Affine| Affine::translate((20.0, 20.0)) * m * Affine::translate((-20.0, -20.0));
    let cases = [
        (json!({"rotate": 30}), about(Affine::rotate(-30f64.to_radians()))),
        (json!({"reflectX": true}), about(Affine::scale_non_uniform(-1.0, 1.0))),
        (json!({"scaleH": 200, "scaleV": 100}), about(Affine::scale_non_uniform(2.0, 1.0))),
    ];
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let before = doc(triangle(), &[("rasterize", hard(json!({"background": "white", "addAround": 1})))], 72.0);
    for (params, map) in cases {
        let fx = [("rasterize", hard(json!({"background": "white", "addAround": 1}))), ("distort.transform", params.clone())];
        let r = draw(&doc(triangle(), &fx, 72.0), 10.0, 400);
        let want = Renderer::new().render(&before, 400, 400, Affine::scale(10.0) * map, &opts);
        let off = r.pixels.iter().zip(&want.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{params}");
    }
    // Twice as wide: each pixel 20 × 10 device pixels.
    let r = draw(&doc(triangle(), &[("rasterize", hard(json!({}))), ("distort.transform", json!({"scaleH": 200, "scaleV": 100}))], 72.0), 10.0, 400);
    let flat = (0..20 * 20).all(|k| {
        let (x0, y0) = ((k % 20) * 20, 100 + (k / 20) * 10);
        (0..200).all(|i| pixel(&r, x0 + i % 20, y0 + i / 20) == pixel(&r, x0, y0))
    });
    assert!(flat);
}

/// With Random on, a Transform effect after Rasterize moves the image by the shares that the art
/// takes: it draws as a Transform effect with those values and Random off does.
#[test]
fn rasterize_then_random_transform_moves_the_image_as_the_art_moves() {
    let random = ("distort.transform", json!({"scaleH": 200, "scaleV": 300, "moveH": 8, "moveV": 4, "random": true}));
    let art = doc(triangle(), std::slice::from_ref(&random), 72.0);
    let b = crate::drawn_bounds(&art, &art.layers[0].children().unwrap()[0]).unwrap();
    let taken = json!({
        "scaleH": b.width() * 5.0,
        "scaleV": b.height() * 5.0,
        "moveH": b.center().x - 20.0,
        "moveV": b.center().y - 20.0,
    });
    assert!(b.width() > 20.1 && b.height() > 20.1, "the shares scale the art: {b:?}");
    let raster = ("rasterize", hard(json!({"background": "white", "addAround": 1})));
    let moved = draw(&doc(triangle(), &[raster.clone(), random], 72.0), 5.0, 400);
    let want = draw(&doc(triangle(), &[raster, ("distort.transform", taken.clone())], 72.0), 5.0, 400);
    let off = moved.pixels.iter().zip(&want.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert_eq!(off, 0, "{taken}");
}

/// A Transform effect that scales the image to nothing leaves nothing to draw or measure.
#[test]
fn rasterize_then_nonuniform_scale_and_zero_scale_are_bounded() {
    let fx = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"scaleH": 0, "scaleV": 100}))];
    let d = doc(triangle(), &fx, 72.0);
    let r = draw(&d, 10.0, 400);
    assert_eq!(r.pixels.len(), 400 * 400 * 4);
    assert!(r.pixels.chunks(4).all(|p| p[3] == 0));
    let n = d.layers[0].children().unwrap()[0].clone();
    assert_eq!(crate::drawn_bounds(&d, &n), None);
    // A huge scale enlarges where the image is drawn, not the image: 20 × 20 pixels still.
    let fx = [("rasterize", hard(json!({}))), ("distort.transform", json!({"scaleH": 10000, "scaleV": 10000}))];
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let before = drawn();
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let r = Renderer::new().render(&doc(triangle(), &fx, 72.0), 100, 100, Affine::translate((500.0, 500.0)), &opts);
    assert_eq!(drawn() - before, 1);
    // The view, around -450 pt, lies inside the image's pixel at 15..16 pt, drawn 100 pt wide
    // about the art's center at 20 pt.
    assert_eq!(pixel(&r, 50, 50), [255, 0, 0, 255]);
}

/// A hidden Transform effect, or one with Transform Objects off, leaves the image where it is.
#[test]
fn rasterize_before_a_hidden_transform_keeps_its_image() {
    let plain = draw(&doc(triangle(), &[("rasterize", hard(json!({})))], 72.0), 10.0, 400);
    let off =
        draw(&doc(triangle(), &[("rasterize", hard(json!({}))), ("distort.transform", json!({"scaleH": 200, "objects": false}))], 72.0), 10.0, 400);
    assert!(plain.pixels == off.pixels);
    let mut hidden = doc(triangle(), &[("rasterize", hard(json!({}))), ("distort.transform", json!({"scaleH": 200}))], 72.0);
    let l = hidden.layers[0].id;
    Arc::make_mut(&mut hidden.children_mut(Some(l)).unwrap()[0]).appearance.effects[1].visible = false;
    assert!(plain.pixels == draw(&hidden, 10.0, 400).pixels);
}

/// Red triangles ([`triangle`]), one for each list of effects in `each`, the first lowest, in a
/// document whose raster effects resolution is 72 ppi.
fn stacked(each: &[Vec<(&str, Value)>]) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = 72.0;
    let l = d.layers[0].id;
    for (i, fx) in each.iter().enumerate() {
        let mut n = Node::path(d.alloc_id(), triangle(), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
        n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// Each copy a Transform effect after Rasterize makes carries the image made before it: the canvas
/// draws the same pixels as one object moved once for each copy, the last copy lowest and the
/// original on top, turned with each copy's map, the pixel grid and the white room around the art
/// included. The image is made once for all of them, and the drawn bounds take in every copy.
#[test]
fn rasterize_then_copying_transform_places_the_image_on_each_copy() {
    let raster = ("rasterize", hard(json!({"background": "white", "addAround": 1})));
    let moved = |params: Value| vec![raster.clone(), ("distort.transform", params)];
    let cases = [
        (json!({"moveH": 30, "copies": 2}), [json!({"moveH": 60}), json!({"moveH": 30})]),
        // Overlapping copies: the white room of the original covers the copies below it.
        (json!({"rotate": 90, "copies": 2}), [json!({"rotate": 180}), json!({"rotate": 90})]),
        (json!({"reflectX": true, "copies": 2}), [json!({}), json!({"reflectX": true})]),
    ];
    for (params, [lowest, middle]) in cases {
        let copied = doc(triangle(), &moved(params.clone()), 72.0);
        let want = stacked(&[moved(lowest), moved(middle), vec![raster.clone()]]);
        let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
        let before = drawn();
        let r = draw(&copied, 4.0, 400);
        assert_eq!(drawn() - before, 1, "{params}: one image for the three placements");
        let w = draw(&want, 4.0, 400);
        let off = r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{params}");
        assert!(r.pixels.chunks(4).any(|p| p[3] > 0), "{params}");
        let n = copied.layers[0].children().unwrap()[0].clone();
        let b = crate::drawn_bounds(&copied, &n).unwrap();
        let want_b = want.layers[0].children().unwrap().iter().filter_map(|c| crate::drawn_bounds(&want, c)).reduce(|a, b| a.union(b)).unwrap();
        assert!(
            [b.x0 - want_b.x0, b.y0 - want_b.y0, b.x1 - want_b.x1, b.y1 - want_b.y1].iter().all(|d| d.abs() < 1e-6),
            "{params}: {b:?} {want_b:?}"
        );
    }
    // Three placements 30 pt apart, each the 20 pt art and 1 pt of white around it: 9..91 pt.
    let copied = doc(triangle(), &moved(json!({"moveH": 30, "copies": 2})), 72.0);
    let n = copied.layers[0].children().unwrap()[0].clone();
    let b = crate::drawn_bounds(&copied, &n).unwrap();
    assert!((b.x0 - 9.0).abs() < 1e-9 && (b.x1 - 91.0).abs() < 1e-9 && (b.y0 - 9.0).abs() < 1e-9 && (b.y1 - 31.0).abs() < 1e-9, "{b:?}");
    // A renderer that keeps the placements' rasters draws the next frame without making the image.
    let mut renderer = Renderer::new();
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let rotated = doc(triangle(), &moved(json!({"rotate": 90, "copies": 2})), 72.0);
    let first = renderer.render(&rotated, 400, 400, Affine::scale(4.0), &opts);
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let before = drawn();
    let again = renderer.render(&rotated, 400, 400, Affine::scale(4.0), &opts);
    assert_eq!(drawn() - before, 0);
    assert!(first.pixels == again.pixels);
}

/// Two Transform effects with copies after Rasterize place the image on each copy of each copy: the
/// canvas draws and measures one object for each place, the last copy of the last copy lowest and
/// the original on top, and makes the image once for all of them.
#[test]
fn rasterize_then_two_copying_transforms_place_the_image_on_every_copy() {
    let raster = ("rasterize", hard(json!({"background": "white", "addAround": 1})));
    let with =
        |transforms: &[Value]| std::iter::once(raster.clone()).chain(transforms.iter().map(|p| ("distort.transform", p.clone()))).collect::<Vec<_>>();
    let cases = [
        (
            [json!({"moveH": 30, "copies": 1}), json!({"moveV": 30, "copies": 1})],
            [json!({"moveH": 30, "moveV": 30}), json!({"moveV": 30}), json!({"moveH": 30})],
        ),
        // Overlapping copies: the white room of each one covers those below it.
        (
            [json!({"rotate": 90, "copies": 1}), json!({"moveH": 10, "copies": 1})],
            [json!({"rotate": 90, "moveH": 10}), json!({"moveH": 10}), json!({"rotate": 90})],
        ),
    ];
    for (params, lower) in cases {
        let copied = doc(triangle(), &with(&params), 72.0);
        let mut each: Vec<_> = lower.iter().map(|p| with(std::slice::from_ref(p))).collect();
        each.push(with(&[]));
        let want = stacked(&each);
        let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
        let before = drawn();
        let r = draw(&copied, 4.0, 400);
        assert_eq!(drawn() - before, 1, "{params:?}: one image for the four placements");
        let w = draw(&want, 4.0, 400);
        assert_eq!(r.pixels.len(), w.pixels.len());
        let off = r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{params:?}");
        assert!(r.pixels.chunks(4).any(|p| p[3] > 0), "{params:?}");
        let b = crate::drawn_bounds(&copied, &copied.layers[0].children().unwrap()[0]).unwrap();
        let want_b = want.layers[0].children().unwrap().iter().filter_map(|c| crate::drawn_bounds(&want, c)).reduce(|a, b| a.union(b)).unwrap();
        assert!(
            [b.x0 - want_b.x0, b.y0 - want_b.y0, b.x1 - want_b.x1, b.y1 - want_b.y1].iter().all(|d| d.abs() < 1e-6),
            "{params:?}: {b:?} {want_b:?}"
        );
    }
    // The gap between the copies 30 pt apart, at 35 pt, is clear: no image covers all of them.
    let copied = doc(triangle(), &with(&[json!({"moveH": 30, "copies": 1}), json!({"moveV": 30, "copies": 1})]), 72.0);
    let r = draw(&copied, 4.0, 400);
    assert_eq!((pixel(&r, 140, 80)[3], pixel(&r, 80, 140)[3], pixel(&r, 240, 240)[3]), (0, 0, 255));
}

/// A shadow listed between Rasterize and a Transform effect with copies paints around each
/// placement of the image, as it does around one object moved once for each copy, and the image
/// is still made once for all the placements.
#[test]
fn rasterize_then_shadow_then_copying_transform_makes_the_image_once() {
    let raster = ("rasterize", hard(json!({"background": "white", "addAround": 1})));
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 0, "color": "#0000ff"}));
    let moved = |params: Value| vec![raster.clone(), shadow.clone(), ("distort.transform", params)];
    let copied = doc(triangle(), &moved(json!({"moveH": 30, "copies": 2})), 72.0);
    let want = stacked(&[moved(json!({"moveH": 60})), moved(json!({"moveH": 30})), vec![raster.clone(), shadow.clone()]]);
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let before = drawn();
    let r = draw(&copied, 4.0, 400);
    assert_eq!(drawn() - before, 1, "one image for the three placements");
    let w = draw(&want, 4.0, 400);
    let off = r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert_eq!(off, 0);
    assert!(r.pixels.chunks(4).any(|p| p[2] > 200 && p[0] < 50 && p[3] > 200), "the shadow is drawn");
}

/// [`doc`] of the [`triangle`] with the effects `fx` in a group with the effects `around`, at
/// 72 ppi.
fn in_group(fx: &[(&str, Value)], around: &[(&str, Value)]) -> Document {
    grouped(doc(triangle(), fx, 72.0), around)
}

/// `d` with its first object in a group with the effects `around`.
fn grouped(mut d: Document, around: &[(&str, Value)]) -> Document {
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let member = d.children_mut(Some(l)).unwrap().remove(0);
    let mut group = Node::group(id, vec![member]);
    group.appearance.effects = around.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    d.insert(Some(l), 0, group).unwrap();
    d
}

/// Raster effects listed after the Transform effects that place a Rasterize effect's image paint
/// around the placed images, each on its own turned, reflected or scaled pixel grid, as they do on
/// a group of the object without them. The bounds, with Use Preview Bounds too, are the group's.
#[test]
fn raster_effects_after_the_transform_paint_around_the_placed_images() {
    let raster = |more: Value| ("rasterize", hard(more));
    let white = || raster(json!({"background": "white", "addAround": 1}));
    let shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 3, "y": 2, "blur": 0, "color": "#0000ff"}));
    let transform = |params: Value| ("distort.transform", params);
    let cases = [
        (vec![white(), transform(json!({"rotate": 30}))], vec![shadow()]),
        (vec![raster(json!({})), transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true}))], vec![shadow()]),
        (vec![white(), transform(json!({"rotate": 20, "moveH": 30, "copies": 2}))], vec![shadow()]),
        (vec![white(), transform(json!({"rotate": 30})), transform(json!({"moveH": 25, "copies": 1}))], vec![shadow(), shadow()]),
        (vec![white(), transform(json!({"rotate": 30}))], vec![("blur.gaussian", json!({"radius": 1})), shadow()]),
        (vec![white(), transform(json!({"rotate": 30}))], vec![raster(json!({"addAround": 2}))]),
    ];
    for (placed, around) in cases {
        let listed: Vec<_> = placed.iter().chain(&around).cloned().collect();
        let (listed, want) = (doc(triangle(), &listed, 72.0), in_group(&placed, &around));
        let (r, w) = (draw(&listed, 4.0, 400), draw(&want, 4.0, 400));
        assert_eq!(r.pixels.len(), w.pixels.len());
        let off = r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{placed:?} {around:?}");
        if around.iter().all(|(id, _)| *id == "stylize.dropShadow") {
            assert!(r.pixels.chunks(4).any(|p| p[2] > 200 && p[0] < 50 && p[3] > 200), "{placed:?} {around:?}: the shadow is drawn");
        }
        // The next frame, drawn from what the renderer kept, is the same.
        let mut renderer = Renderer::new();
        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let first = renderer.render(&listed, 400, 400, Affine::scale(4.0), &opts);
        let again = renderer.render(&listed, 400, 400, Affine::scale(4.0), &opts);
        assert!(first.pixels == r.pixels && again.pixels == r.pixels, "{placed:?} {around:?}");
        let object = |d: &Document| d.layers[0].children().unwrap()[0].clone();
        let (n, g) = (object(&listed), object(&want));
        let near = |a: Rect, b: Rect, what: &str| {
            let sides = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
            assert!(sides.iter().all(|d| d.abs() < 1e-6), "{what} {placed:?} {around:?}: {a:?} {b:?}");
        };
        near(crate::drawn_bounds(&listed, &n).unwrap(), crate::drawn_bounds(&want, &g).unwrap(), "drawn");
        near(crate::painted_bounds(&listed, &n).unwrap(), crate::painted_bounds(&want, &g).unwrap(), "painted");
        let preview = |d: &Document, n: &Node| crate::effects::preview::bounds_of(d, &[n.id], true).unwrap();
        near(preview(&listed, &n), preview(&want, &g), "preview");
    }
}

/// A Transform effect after those raster effects moves and copies the placed image together with
/// what they paint around it: the image pixels, 2 pt wide after the first Transform effect, stay 2 pt
/// squares in each copy.
#[test]
fn a_transform_after_the_shadow_copies_the_placed_image_with_it() {
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 0, "color": "#0000ff"}));
    let scaled = |last: Option<Value>| {
        let mut fx =
            vec![("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"scaleH": 200, "scaleV": 200})), shadow.clone()];
        fx.extend(last.map(|p| ("distort.transform", p)));
        fx
    };
    let copied = doc(triangle(), &scaled(Some(json!({"moveH": 50, "copies": 1}))), 72.0);
    let r = draw(&copied, 4.0, 400);
    let w = draw(&stacked(&[scaled(Some(json!({"moveH": 50}))), scaled(None)]), 4.0, 400);
    assert_eq!(r.pixels.len(), w.pixels.len());
    assert_eq!(r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count(), 0);
    // The white image over 0..40 pt, on its 2 pt pixels, and its shadow 2 pt past it. The copy's
    // are 50 pt to the right.
    assert!(squares_are_flat(&r, 0, 8, 20));
    assert_eq!((pixel(&r, 150, 150), pixel(&r, 164, 80)), ([255; 4], [0, 0, 255, 255]));
    assert_eq!((pixel(&r, 180, 80)[3], pixel(&r, 350, 150), pixel(&r, 364, 80)), (0, [255; 4], [0, 0, 255, 255]));
}

/// Transform effects that copy an image which itself holds the copies of an earlier one make each of
/// the two images once for all its places. Past the limit on their draws, the later image is made of
/// the copied art.
#[test]
fn copies_of_an_image_of_copies_are_drawn_within_the_limit() {
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let copied = |n: u32| {
        let raster = ("rasterize", hard(json!({"background": "white"})));
        let copies = |key: &str| ("distort.transform", json!({key: 1, "copies": n}));
        doc(triangle(), &[raster.clone(), copies("moveH"), raster.clone(), copies("moveV")], 72.0)
    };
    // 11 places of an image that holds 11, over 10..40 pt.
    let before = drawn();
    let r = draw(&copied(10), 1.0, 100);
    let images = drawn() - before;
    assert!((2..=4).contains(&images), "{images}");
    assert_eq!((pixel(&r, 38, 38)[3], pixel(&r, 45, 45)[3]), (255, 0));
    // 61 places of an image that holds 61: 3721, drawn twice. They cover 10..90 pt.
    let before = drawn();
    let r = draw(&copied(60), 1.0, 100);
    let images = drawn() - before;
    assert!((1..=4).contains(&images), "{images}");
    assert_eq!((pixel(&r, 85, 85)[3], pixel(&r, 95, 95)[3]), (255, 0));
    // One more pair, which moves the image, copies the art in the first pair only: every copy that
    // the second one makes is there.
    let raster = ("rasterize", hard(json!({"background": "white"})));
    let copies = |key: &str| ("distort.transform", json!({key: 0.05, "copies": 1000}));
    let last = ("distort.transform", json!({"moveH": 5}));
    let before = drawn();
    let r = draw(&doc(triangle(), &[raster.clone(), copies("moveH"), raster.clone(), copies("moveV"), raster, last], 72.0), 1.0, 100);
    let images = drawn() - before;
    assert!((2..=6).contains(&images), "{images}");
    // The 20 pt triangle over 10..80 pt, moved 5 pt to the right.
    assert_eq!((pixel(&r, 80, 75)[3], pixel(&r, 80, 90)[3], pixel(&r, 5, 40)[3]), (255, 0, 0));
}

/// The image of copies that are objects of their own, as with two fills, is turned with its pixel grid
/// like the image of copies that one path holds, and what is painted around it follows the same outline.
/// So it is past the limit on draws, where the first Rasterize effect makes no image of its own.
#[test]
fn the_image_of_copies_that_are_objects_of_their_own_is_turned() {
    let raster = || ("rasterize", hard(json!({})));
    let copies = |key: &str, by: u32, count: u32| ("distort.transform", json!({key: by, "copies": count}));
    let turn = || ("distort.transform", json!({"rotate": 30}));
    let feather = || ("stylize.feather", json!({"radius": 3}));
    let cases = [
        ("one image", vec![copies("moveH", 30, 1), raster(), turn()]),
        ("a feather in the image", vec![copies("moveH", 30, 1), raster(), feather(), turn()]),
        // 61 × 2 × 61 = 7442 draws of the first image.
        ("past the limit", vec![raster(), copies("moveH", 1, 60), raster(), copies("moveV", 1, 60), turn()]),
    ];
    // The edges of every copy lie between pixels of the image, so a second fill adds no coverage.
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    for (what, fx) in cases {
        let one = doc(square.clone(), &fx, 72.0);
        let mut two = one.clone();
        let items = &mut first_mut(&mut two).appearance.items;
        let fill = items[0].clone();
        items.push(fill);
        let maps = |d: &Document| crate::rasterize_stage(d, &first(d)).map(|(_, maps)| maps);
        let want = maps(&one).expect("the image is placed");
        assert_eq!(maps(&two), Some(want), "{what}");
        assert_same_picture(&draw(&two, 4.0, 400), &draw(&one, 4.0, 400), what);
    }
}

/// What [`art_doc`] makes: a red letter, an image of 7 × 7 pixels over 10..30 pt, each of a color of
/// its own, or an instance of the symbol "Mark" over 10..30 pt, a red square with a blue corner.
#[derive(Clone, Copy, Debug)]
enum Art {
    Type,
    Image,
    Symbol,
}

const ARTS: [Art; 3] = [Art::Type, Art::Image, Art::Symbol];

/// The [`ARTS`] that these tests give a stroke with effects of its own.
const STROKED_ARTS: [Art; 2] = [Art::Type, Art::Image];

/// A rectangle from the origin to (`w`, `h`), filled with `color`.
fn filled_box(d: &mut Document, (w, h): (f64, f64), color: Color) -> Arc<Node> {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, w, h));
    Arc::new(Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0)))
}

/// [`stacked`] for type, an image or a symbol instance: one object of `art` for each list of effects
/// in `each`, the first lowest.
fn art_doc(art: Art, each: &[Vec<(&str, Value)>]) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = 72.0;
    let raw: Vec<u8> = (0..49u8).flat_map(|i| [i % 7 * 36, i / 7 * 36, 128, 255]).collect();
    let pixels = craft_image_codecs::Image::from_raw(7, 7, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    let mut png = vec![];
    png.extend_from_slice(
        &craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap(),
    );
    d.images.insert("pic".into(), ImageBlob::new("image/png", png));
    let members = vec![filled_box(&mut d, (10.0, 10.0), Color::rgb(1.0, 0.0, 0.0)), filled_box(&mut d, (4.0, 6.0), Color::rgb(0.0, 0.0, 1.0))];
    let mark = Arc::new(Node::group(d.alloc_id(), members));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Mark".into(), art: mark });
    let l = d.layers[0].id;
    for (i, fx) in each.iter().enumerate() {
        let kind = match art {
            Art::Symbol => NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((10.0, 10.0)) * Affine::scale(2.0) },
            Art::Type => {
                let style = CharStyle { size: 30.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..Default::default() };
                NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 30.0), "R", style)))
            }
            Art::Image => NodeKind::Image(Box::new(ImageObject {
                key: "pic".into(),
                width: 7,
                height: 7,
                xf: Affine::translate((10.0, 10.0)) * Affine::scale(20.0 / 7.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        };
        let mut n = Node::new(d.alloc_id(), kind);
        n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// The first object of `d`.
fn first(d: &Document) -> Node {
    (*d.layers[0].children().unwrap()[0]).clone()
}

/// Checks that `r` and `want` are the same picture, but for rounding, and that it shows color.
fn assert_same_picture(r: &Rendered, want: &Rendered, what: &str) {
    assert_eq!(r.pixels.len(), want.pixels.len(), "{what}");
    assert!(r.pixels.chunks(4).any(|p| p[3] == 255 && p[0] != p[1]), "{what}: the art is drawn");
    let off = r.pixels.iter().zip(&want.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert_eq!(off, 0, "{what}");
}

/// A Rasterize effect on white, with a point of room around the art, before any others.
fn white_raster() -> (&'static str, Value) {
    ("rasterize", hard(json!({"background": "white", "addAround": 1})))
}

/// A Transform effect after a Rasterize effect of type, an image or a symbol instance turns or
/// stretches the image that effect makes, its pixel grid included: the canvas draws what the object
/// without the Transform effect draws, moved by a map about the center of the art.
#[test]
fn a_transform_after_rasterize_moves_the_image_of_type_and_images() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let cases = [
        (json!({"rotate": 90}), Affine::rotate(-90f64.to_radians())),
        (json!({"rotate": 30}), Affine::rotate(-30f64.to_radians())),
        (json!({"scaleH": 200, "scaleV": 100}), Affine::scale_non_uniform(2.0, 1.0)),
    ];
    for art in ARTS {
        let before = art_doc(art, &[vec![white_raster()]]);
        for (params, turn) in &cases {
            let what = format!("{art:?} {params}");
            // A quarter turn leaves the center of the art's box where it is.
            let turned = art_doc(art, &[vec![("distort.transform", json!({"rotate": 90}))]]);
            let c = crate::drawn_bounds(&turned, &first(&turned)).unwrap().center().to_vec2();
            let map = Affine::translate(c) * *turn * Affine::translate(-c);
            let d = art_doc(art, &[vec![white_raster(), ("distort.transform", params.clone())]]);
            let want = Renderer::new().render(&before, 300, 300, Affine::scale(5.0) * map, &opts);
            assert_same_picture(&draw(&d, 5.0, 300), &want, &what);
            // It is measured where it is drawn.
            let (b, image) = (crate::drawn_bounds(&d, &first(&d)).unwrap(), crate::drawn_bounds(&before, &first(&before)).unwrap());
            let at = map.transform_rect_bbox(image);
            let off = [b.x0 - at.x0, b.y0 - at.y0, b.x1 - at.x1, b.y1 - at.y1].iter().filter(|d| d.abs() > 1e-6).count();
            assert_eq!(off, 0, "{what}: {b:?} {at:?}");
        }
    }
}

/// Documents whose first object, or for a layer the layer itself, has the effects `fx` and holds a red box
/// over (10, 10) to (30, 30) and a blue one over (40, 20) to (50, 30): a group, a layer and a blend
/// without steps.
fn holder_docs(fx: &[(&str, Value)]) -> [(&'static str, Document); 3] {
    ["a group", "a layer", "a blend"].map(|what| {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 72.0;
        let mut members = [((20.0, 20.0), (10.0, 10.0), Color::rgb(1.0, 0.0, 0.0)), ((10.0, 10.0), (40.0, 20.0), Color::rgb(0.0, 0.0, 1.0))]
            .map(|(size, at, color)| {
                let mut n = Arc::unwrap_or_clone(filled_box(&mut d, size, color));
                n.transform(Affine::translate(at), false);
                Arc::new(n)
            })
            .to_vec();
        let effects: Vec<Effect> = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        if what != "a layer" {
            let kind = if what == "a group" {
                NodeKind::Group { children: members, clip: false }
            } else {
                let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(0), ..Default::default() };
                NodeKind::Blend { children: members, spec: Box::new(spec) }
            };
            members = vec![Arc::new(Node::new(d.alloc_id(), kind))];
            Arc::make_mut(&mut members[0]).appearance.effects = effects.clone();
        }
        let layer = Arc::make_mut(&mut d.layers[0]);
        *layer.children_mut().unwrap() = members;
        if what == "a layer" {
            layer.appearance.effects = effects;
        }
        (what, d)
    })
}

/// A Transform effect after a Rasterize effect of a group, a layer or a blend turns the image that effect
/// makes, its pixel grid and its white background included, and raster effects after both paint around the
/// turned image. Use Preview Bounds holds the turned image.
#[test]
fn a_transform_after_rasterize_moves_the_image_of_groups_layers_and_blends() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let turn = || ("distort.transform", json!({"rotate": 30}));
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 3, "y": 2, "blur": 0, "color": "#0000ff"}));
    // The members cover (10, 10) to (50, 30).
    let map = Affine::translate((30.0, 20.0)) * Affine::rotate(-30f64.to_radians()) * Affine::translate((-30.0, -20.0));
    let before = holder_docs(&[white_raster()]);
    let listed = holder_docs(&[white_raster(), turn()]);
    let shadowed = holder_docs(&[white_raster(), turn(), shadow]);
    for (((what, before), (_, d)), (_, shadowed)) in before.iter().zip(&listed).zip(&shadowed) {
        let mut renderer = Renderer::new();
        let want = renderer.render(before, 300, 300, Affine::scale(5.0) * map, &opts);
        assert_same_picture(&draw(d, 5.0, 300), &want, what);

        let object = if *what == "a layer" { d.layers[0].clone() } else { d.layers[0].children().unwrap()[0].clone() };
        let b = crate::effects::preview::bounds_of(d, &[object.id], true).unwrap();
        // The white background reaches a point past the members, as set by Add Around Object.
        let image = map.transform_rect_bbox(Rect::new(9.0, 9.0, 51.0, 31.0));
        assert!(b.inflate(0.01, 0.01).contains_rect(image), "{what}: {b:?} {image:?}");

        // The shadow is that of the turned image: 3 pt right of its corner and 2 pt below.
        let r = draw(shadowed, 5.0, 300);
        let corner = map * Point::new(51.0, 31.0);
        let below = pixel(&r, ((corner.x + 0.5) * 5.0) as usize, ((corner.y + 1.0) * 5.0) as usize);
        assert_eq!(below, [0, 0, 255, 255], "{what}: the shadow past the corner of the image");
    }
}

#[test]
fn export_bounds_include_the_scaled_padding_of_a_rasterized_placed_document() {
    use vectorcraft_doc::{LinkInfo, NodeKind, PlacedDocument};

    let mut file = Document::new(40.0, 20.0);
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    let mark = Node::path(file.alloc_id(), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let art = Node::group(file.alloc_id(), vec![Arc::new(mark)]);
    let placed = PlacedDocument {
        link: LinkInfo::new("scaled-raster-padding.vectorcraft"),
        key: "scaled-raster-padding".into(),
        bounding: false,
        page_box: Default::default(),
        width: frame.width(),
        height: frame.height(),
        xf: Affine::translate((100.0, 100.0)),
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
    vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (file, art, frame));

    let mut d = Document::new(240.0, 220.0);
    d.raster_effects_ppi = 72.0;
    d.images.insert(placed.key.clone(), blob);
    let mut n = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
    n.appearance.effects =
        [("rasterize", hard(json!({"background": "white", "addAround": 10}))), ("distort.transform", json!({"scaleH": 300, "scaleV": 300}))]
            .map(|(id, params)| Effect { id: id.into(), params, visible: true })
            .to_vec();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();

    let expected = Rect::new(30.0, 50.0, 210.0, 170.0);
    let bounds = crate::export_bounds(&d.symbol_boxes(), &first(&d)).expect("the placed file draws a padded image");
    assert!(bounds.inflate(0.01, 0.01).contains_rect(expected), "{bounds:?} must contain {expected:?}");
}

/// A Transform effect after a Rasterize effect of type or an image turns the image about the center of
/// the letters or of the image's frame, also when a stroke's own effects move or copy the stroke away
/// from them.
#[test]
fn a_moved_stroke_leaves_the_center_that_rasterized_type_and_images_turn_about() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let turn = || ("distort.transform", json!({"rotate": 30}));
    let away = |params: Value| ("distort.transform", params);
    let rows = [
        vec![away(json!({"moveH": 40}))],
        vec![away(json!({"moveH": 40, "strokes": true}))],
        vec![away(json!({"moveH": 40, "patterns": true}))],
        vec![hard_shadow(), away(json!({"moveH": 40, "copies": 1}))],
    ];
    for art in STROKED_ARTS {
        let plain = art_doc(art, &[vec![white_raster(), turn()]]);
        let (_, maps) = crate::rasterize_stage(&plain, &first(&plain)).unwrap();
        let [map] = maps[..] else { panic!("{art:?}: one place, {maps:?}") };
        for row in &rows {
            let what = format!("{art:?} {row:?}");
            // The object with the effects `fx` and a stroke with the effects of `row`. A stroke of an
            // image paints the shape that Outline Object gives it.
            let stroked = |fx: Vec<(&str, Value)>| {
                let mut d = art_doc(art, &[fx]);
                let mut stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0));
                let shape = matches!(art, Art::Image).then(|| ("path.outlineObject", json!({})));
                let own = shape.into_iter().chain(row.iter().cloned());
                stroke.effects_mut().extend(own.map(|(id, params)| Effect { id: id.into(), params, visible: true }));
                let l = d.layers[0].id;
                Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.items = vec![stroke];
                d
            };
            let before = stroked(vec![white_raster()]);
            let b = crate::drawn_bounds(&before, &first(&before)).unwrap();
            assert!(b.x0 < 15.0 && b.x1 > 60.0, "{what}: the stroke is drawn 40 pt away, {b:?}");

            let d = stroked(vec![white_raster(), turn()]);
            let (_, placed) = crate::rasterize_stage(&d, &first(&d)).unwrap();
            assert_eq!(placed.len(), 1, "{what}");
            let off = placed[0].as_coeffs().iter().zip(&map.as_coeffs()).filter(|(a, b)| (*a - *b).abs() > 1e-6).count();
            assert_eq!(off, 0, "{what}: {placed:?} {map:?}");
            let want = Renderer::new().render(&before, 300, 300, Affine::scale(3.0) * map, &opts);
            assert_same_picture(&draw(&d, 3.0, 300), &want, &what);
        }
    }
}

/// A Rasterize effect after a Transform effect makes its image of the moved type, image or symbol
/// instance, as one on a group around it does, and a hidden Transform effect after it leaves its
/// image where it is.
#[test]
fn rasterize_after_a_transform_makes_its_image_of_the_moved_type_and_images() {
    let turn = ("distort.transform", json!({"rotate": 30}));
    for art in ARTS {
        let d = art_doc(art, &[vec![turn.clone(), white_raster()]]);
        assert!(crate::rasterize_stage(&d, &first(&d)).is_none(), "{art:?}");
        let r = draw(&d, 5.0, 300);
        let want = grouped(art_doc(art, &[vec![turn.clone()]]), &[white_raster()]);
        assert_same_picture(&r, &draw(&want, 5.0, 300), &format!("{art:?}"));
        let mut other = art_doc(art, &[vec![white_raster(), turn.clone()]]);
        assert!(draw(&other, 5.0, 300).pixels != r.pixels, "{art:?}: the order counts");
        let l = other.layers[0].id;
        Arc::make_mut(&mut other.children_mut(Some(l)).unwrap()[0]).appearance.effects[1].visible = false;
        let plain = art_doc(art, &[vec![white_raster()]]);
        assert_same_picture(&draw(&other, 5.0, 300), &draw(&plain, 5.0, 300), &format!("{art:?}, hidden"));
    }
}

/// Each copy that a Transform effect after Rasterize makes of type, an image or a symbol instance
/// carries the one image made before it, as one object moved once for each copy draws it.
#[test]
fn copies_of_rasterized_type_and_images_share_one_image() {
    let moved = |params: Value| vec![white_raster(), ("distort.transform", params)];
    let cases = [
        (json!({"moveH": 25, "copies": 2}), [json!({"moveH": 50}), json!({"moveH": 25})]),
        (json!({"rotate": 30, "copies": 2}), [json!({"rotate": 60}), json!({"rotate": 30})]),
    ];
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    for art in ARTS {
        for (params, [lowest, middle]) in cases.clone() {
            let what = format!("{art:?} {params}");
            let copied = art_doc(art, &[moved(params)]);
            let want = art_doc(art, &[moved(lowest), moved(middle), vec![white_raster()]]);
            let before = drawn();
            let r = draw(&copied, 4.0, 400);
            assert_eq!(drawn() - before, 1, "{what}: one image for the three places");
            assert_same_picture(&r, &draw(&want, 4.0, 400), &what);
        }
    }
}

/// Raster effects after the Transform effects that place the image of type, an image or a symbol
/// instance paint around the placed images, as they do on a group of the object without them, and the
/// bounds are the group's.
#[test]
fn raster_effects_paint_around_the_placed_images_of_type_and_images() {
    let turn = || ("distort.transform", json!({"rotate": 30, "copies": 1}));
    let cases =
        [vec![hard_shadow()], vec![("blur.gaussian", json!({"radius": 1})), hard_shadow()], vec![("rasterize", hard(json!({"addAround": 2})))]];
    for art in ARTS {
        for around in &cases {
            let what = format!("{art:?} {around:?}");
            let placed = vec![white_raster(), turn()];
            let listed = art_doc(art, &[placed.iter().chain(around).cloned().collect()]);
            let want = grouped(art_doc(art, &[placed]), around);
            assert_same_picture(&draw(&listed, 4.0, 300), &draw(&want, 4.0, 300), &what);
            let (n, g) = (first(&listed), first(&want));
            let boxes = [
                (crate::drawn_bounds(&listed, &n), crate::drawn_bounds(&want, &g)),
                (crate::painted_bounds(&listed, &n), crate::painted_bounds(&want, &g)),
                (crate::effects::preview::bounds_of(&listed, &[n.id], true), crate::effects::preview::bounds_of(&want, &[g.id], true)),
            ];
            for (a, b) in boxes {
                let (a, b) = (a.unwrap(), b.unwrap());
                let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().filter(|d| d.abs() > 1e-6).count();
                assert_eq!(off, 0, "{what}: {a:?} {b:?}");
            }
        }
    }
}

/// The places of the image of type, an image or a symbol instance share the art that the image is made
/// of, in a layer and as the art of a symbol.
#[test]
fn the_places_of_rasterized_type_and_images_share_their_art() {
    for art in ARTS {
        for symbol in [false, true] {
            let made = |copies: u32| {
                let d = art_doc(art, &[vec![white_raster(), ("distort.transform", json!({"moveH": 2, "copies": copies}))]]);
                measured(&if symbol { in_symbol(&d) } else { d }).1.arts
            };
            let few = made(1);
            assert!(few > 0, "{art:?}, in a symbol: {symbol}");
            assert_eq!(made(10), few, "{art:?}, in a symbol: {symbol}");
        }
    }
}

/// Puts the art of the symbol "Mark" of [`art_doc`] in a symbol of its own, "Inner", which "Mark" then
/// shows an instance of.
fn nest_mark(d: &mut Document) {
    let art = d.symbols[0].art.clone();
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
    d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(inner)]));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Inner".into(), art });
}

/// Changes a document of [`art_doc`].
type Change = fn(&mut Document);

/// The first object of `d`, to change.
fn first_mut(d: &mut Document) -> &mut Node {
    let l = d.layers[0].id;
    Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0])
}

/// The image that a Transform effect after Rasterize turns shows the symbol's art as the instance shows
/// it: with the parts that a dynamic instance changes, stained by the instance's fill, also with a
/// Rasterize effect on that fill, and with the art of a symbol nested in it.
#[test]
fn the_turned_image_of_a_symbol_instance_shows_its_changes_and_nested_symbols() {
    let changed_part: Change = |d| {
        let part = vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::rgb(0.0, 1.0, 0.0))), ..Default::default() };
        first_mut(d).extras_mut().symbol_overrides = vec![part];
    };
    let stained: Change = |d| {
        let fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
        first_mut(d).appearance.items = vec![AppearanceItem::Fill(fill)];
    };
    let rasterized_stain: Change = |d| {
        let params = hard(json!({"background": "transparent"}));
        let effects = vec![Effect { id: "rasterize".into(), params, visible: true }];
        let fill = FillLayer { effects, ..FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))) };
        first_mut(d).appearance.items = vec![AppearanceItem::Fill(fill)];
    };
    let cases: [(&str, Change, [u8; 4]); _] = [
        ("a changed part", changed_part, [0, 255, 0, 255]),
        ("a stain", stained, [0, 255, 0, 255]),
        ("a rasterized stain", rasterized_stain, [0, 255, 0, 255]),
        ("a nested symbol", nest_mark, [255, 0, 0, 255]),
    ];
    let map = Affine::translate((20.0, 20.0)) * Affine::rotate(-30f64.to_radians()) * Affine::translate((-20.0, -20.0));
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    for (what, change, center) in cases {
        let made = |fx: Vec<(&str, Value)>| {
            let mut d = art_doc(Art::Symbol, &[fx]);
            change(&mut d);
            d
        };
        let r = draw(&made(vec![white_raster(), ("distort.transform", json!({"rotate": 30}))]), 5.0, 200);
        let want = Renderer::new().render(&made(vec![white_raster()]), 200, 200, Affine::scale(5.0) * map, &opts);
        assert_same_picture(&r, &want, what);
        // The center of the art, (20, 20), in its square.
        assert_eq!(pixel(&r, 102, 102), center, "{what}");
    }
}

/// A symbol edited between two frames, or one nested in it, changes the turned image of its instance,
/// also when the image turns about another center: the frame draws what a new renderer does.
#[test]
fn the_turned_image_of_a_symbol_instance_follows_an_edit_of_its_symbol() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let turn = || ("distort.transform", json!({"rotate": 30}));
    for nested in [false, true] {
        for around in [vec![], vec![hard_shadow()], vec![("stylize.feather", json!({"radius": 2}))]] {
            let what = format!("nested: {nested}, {around:?}");
            let mut d = art_doc(Art::Symbol, &[[white_raster(), turn()].into_iter().chain(around).collect()]);
            if nested {
                nest_mark(&mut d);
            }
            let mut renderer = Renderer::new();
            renderer.threads = 1;
            let was = renderer.render(&d, 200, 200, Affine::scale(4.0), &opts);
            let grown = filled_box(&mut d, (16.0, 12.0), Color::rgb(0.0, 1.0, 0.0));
            d.symbols[usize::from(nested)].art = grown;
            let r = renderer.render(&d, 200, 200, Affine::scale(4.0), &opts);
            let fresh = Renderer::new().render(&d, 200, 200, Affine::scale(4.0), &opts);
            assert!(r.pixels != was.pixels, "{what}: the edit shows");
            assert_same_picture(&r, &fresh, &what);
        }
    }
}

/// A symbol instance whose art the frame has no room for paints nothing: neither the white image of a
/// Rasterize effect after its Transform effect, nor a shadow.
#[test]
fn a_symbol_instance_past_the_symbol_budget_paints_nothing_around_its_placed_image() {
    use crate::renderer::SYMBOL_START;

    let turn = || ("distort.transform", json!({"rotate": 30}));
    for (what, last) in [("a shadow", hard_shadow()), ("a white image", white_raster())] {
        let d = art_doc(Art::Symbol, &[vec![white_raster(), turn(), last]]);
        // The symbol holds a group of two boxes.
        for (room, draws) in [(3, true), (2, false)] {
            let start = SYMBOL_START.replace(vectorcraft_doc::MAX_SYMBOL_NODES - room);
            let mut renderer = Renderer::new();
            renderer.threads = 1;
            let r = draw_with(&mut renderer, &d);
            SYMBOL_START.set(start);
            assert_eq!(r.pixels.iter().any(|p| *p != 0), draws, "{what}, with room for {room} objects");
            if draws {
                let [red, green, _, alpha] = pixel(&r, 20, 20);
                assert!(alpha == 255 && red > 200 && green < 50, "{what}: the red art shows in the middle of its image");
            }
            if draws && what == "a shadow" {
                // Just past the turned image, on the side its shadow falls.
                let [red, green, _, alpha] = pixel(&r, 26, 30);
                assert!(alpha == 255 && red < 50 && green > 200, "{what} shows beside the image");
            }
        }
    }
}

/// A symbol instance and the shadows and glows around it charge its symbol, and one nested in it, to the
/// frame once. With room for one charge it is drawn as with room for many, and with less it is left out
/// together with its effects.
#[test]
fn the_effects_around_a_symbol_instance_charge_its_symbol_once() {
    use crate::renderer::SYMBOL_START;

    let turn = || ("distort.transform", json!({"rotate": 30}));
    let far_shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 9, "y": 9, "blur": 0, "color": "#0000ff"}));
    let glow = |id| (id, json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#00ff00"}));
    let limited = |d: &Document, room: u64| {
        let start = SYMBOL_START.replace(vectorcraft_doc::MAX_SYMBOL_NODES - room);
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let r = draw_with(&mut renderer, d);
        SYMBOL_START.set(start);
        (r, renderer.symbol_nodes - (vectorcraft_doc::MAX_SYMBOL_NODES - room))
    };
    // The symbol holds a group of two boxes, and with a nested symbol also a group and the instance in it.
    for (nested, once) in [(false, 3), (true, 5)] {
        for (what, effects) in [
            ("a shadow of the image", vec![white_raster(), turn(), hard_shadow()]),
            ("two shadows of the image", vec![white_raster(), turn(), hard_shadow(), far_shadow()]),
            ("an outer glow of the image", vec![white_raster(), turn(), glow("stylize.outerGlow")]),
            ("an inner glow of the image", vec![white_raster(), turn(), glow("stylize.innerGlow")]),
            ("shadows of the art and of the image", vec![hard_shadow(), white_raster(), turn(), far_shadow()]),
            ("two shadows of the art", vec![hard_shadow(), far_shadow()]),
        ] {
            let what = format!("{what}, nested: {nested}");
            let mut d = art_doc(Art::Symbol, &[effects]);
            if nested {
                nest_mark(&mut d);
            }
            let (roomy, charged) = limited(&d, 1_000);
            assert_eq!(charged, once, "{what}: the symbol is charged once");
            let (exact, charged) = limited(&d, once);
            assert_eq!(charged, once, "{what}: the last of the room is taken");
            let [red, green, _, alpha] = pixel(&exact, 20, 20);
            assert!(alpha == 255 && red > 200 && green < 50, "{what}: the red art shows");
            assert!(exact.pixels == roomy.pixels, "{what}: all of it is drawn with room for one charge");
            let (short, _) = limited(&d, once - 1);
            let [red, green, ..] = pixel(&short, 20, 20);
            assert!(!(red > 200 && green < 50), "{what}: the red art does not fit");
            if !nested {
                assert_eq!(short.pixels.iter().filter(|p| **p != 0).count(), 0, "{what}: nor do its effects");
            }
        }
    }
}

/// The draws that stacked shadows add to a symbol instance are counted apart from the frame's symbol
/// budget, up to a limit of their own. Past it, each draw is charged to the frame, which stops them.
#[test]
fn the_draws_that_stacked_shadows_add_to_a_symbol_instance_are_limited() {
    use crate::renderer::{REPEAT_SYMBOL_START, SYMBOL_START};
    use vectorcraft_doc::MAX_SYMBOL_NODES;

    let limited = |d: &Document, room: u64, repeats: u64| {
        let start = SYMBOL_START.replace(MAX_SYMBOL_NODES - room);
        let repeat_start = REPEAT_SYMBOL_START.replace(MAX_SYMBOL_NODES - repeats);
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let image = draw_with(&mut renderer, d);
        SYMBOL_START.set(start);
        REPEAT_SYMBOL_START.set(repeat_start);
        let counts = (renderer.symbol_nodes - (MAX_SYMBOL_NODES - room), renderer.repeat_symbol_nodes - (MAX_SYMBOL_NODES - repeats));
        (image, counts)
    };
    let counted = |d: &Document, room: u64, repeats: u64| limited(d, room, repeats).1;
    let shadows = 40;
    let stack = || (0..shadows).map(|_| hard_shadow()).collect::<Vec<_>>();

    let mut d = art_doc(Art::Symbol, &[stack()]);
    nest_mark(&mut d);
    // A group and the instance in it, and the group of two boxes that one shows.
    let each = 2 + 3;
    assert_eq!(counted(&d, 1_000, 1_000), (each, shadows * each), "every shadow draws the symbols again");
    assert_eq!(counted(&d, 1_000, 10 * each), ((1 + 30) * each, 10 * each), "the frame is charged for 30 of the 40 shadows");
    assert_eq!(counted(&d, 3 * each, 0), (3 * each, 0), "the frame has room for three draws");

    // The shadows of an instance nested in another one with a shadow: the frame is charged for its
    // symbol, and their draws are counted.
    let mut d = art_doc(Art::Symbol, &[vec![hard_shadow()]]);
    nest_mark(&mut d);
    let mut art = (*d.symbols[0].art).clone();
    Arc::make_mut(&mut art.children_mut().unwrap()[0]).appearance.effects =
        stack().into_iter().map(|(id, params)| Effect { id: id.into(), params, visible: true }).collect();
    d.symbols[0].art = Arc::new(art);
    assert_eq!(counted(&d, 1_000, 1_000), (each, each + 2 * shadows * 3), "the outer shadow draws every nested one again");

    let turn = ("distort.transform", json!({"rotate": 30}));
    for (effects, shared) in
        [(vec![hard_shadow()], false), (vec![white_raster(), turn, hard_shadow()], false), (vec![white_raster(), hard_shadow()], true)]
    {
        let what = format!("{effects:?}");
        let d = art_doc(Art::Symbol, &[effects]);
        let (image, counts) = limited(&d, 3, 0);
        assert_eq!(counts, (3, 0), "{what}: only the instance is charged");
        let [red, green, _, alpha] = pixel(&image, 20, 20);
        assert!(alpha == 255 && red > 200 && green < 50, "{what}: the red art shows");
        let green_pixels = image.pixels.as_chunks::<4>().0.iter().filter(|p| p[1] > 200 && p[0] < 50).count();
        if shared {
            assert!(green_pixels > 0, "{what}: the shadow uses the same image as the red art");
        } else {
            assert_eq!(green_pixels, 0, "{what}: the shadow has no room");
        }
    }

    // A shadow in the darkened colors of the image, 40 points to its right, is cast by an image of its own.
    let darkness = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 40, "y": 0, "blur": 0, "shade": "darkness", "darkness": 25}));
    let beside = |r: &Rendered| r.pixels.as_chunks::<4>().0.iter().enumerate().filter(|(i, p)| i % 100 >= 45 && p[3] != 0).count();
    for (label, first) in [("Rasterize", white_raster()), ("Gaussian Blur", ("blur.gaussian", json!({"radius": 1})))] {
        let d = art_doc(Art::Symbol, &[vec![first, darkness.clone()]]);
        let (denied, _) = limited(&d, 3, 0);
        let [red, green, _, alpha] = pixel(&denied, 20, 20);
        assert!(alpha == 255 && red > 200 && green < 50, "{label}: the red art shows");
        assert_eq!(beside(&denied), 0, "{label}: the shadow has no room");
        let (admitted, _) = limited(&d, 3, 1_000);
        assert!(beside(&admitted) > 0, "{label}: the shadow shows when it has room");
    }
}

/// Symbols nested in each other, each instance with a shadow: every level doubles the draws of the levels
/// in it. The outermost four levels share a charge between their draws and count the ones that the
/// shadows add, and the levels in them charge the frame for every draw.
#[test]
fn shadows_at_every_level_of_nested_symbols_are_charged_for_their_draws() {
    use vectorcraft_doc::{NodeKind, Symbol};

    for effects in [vec![hard_shadow()], vec![white_raster(), ("distort.transform", json!({"moveH": 1})), hard_shadow()]] {
        let what = format!("{effects:?}");
        let mut d = art_doc(Art::Symbol, &[effects]);
        let applied = first(&d).appearance.effects.clone();
        let levels = 6;
        let mut inner = "Mark".to_string();
        for level in 1..=levels {
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: inner, xf: Affine::IDENTITY });
            instance.appearance.effects = applied.clone();
            let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(instance)]));
            inner = format!("Level {level}");
            d.symbols.push(Symbol { dynamic: false, name: inner.clone(), art });
        }
        first_mut(&mut d).kind = NodeKind::SymbolInstance { symbol: inner, xf: Affine::translate((10.0, 10.0)) };
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        draw_with(&mut renderer, &d);
        let (charged, repeated) = (renderer.symbol_nodes, renderer.repeat_symbol_nodes);
        assert!(charged + repeated >= 1 << levels, "{what}: {charged} objects charged and {repeated} counted as repeated");
        // Each of the six symbols holds a group and an instance, and "Mark" a group of two boxes.
        let once = 2 * levels + 3;
        assert!(charged > once && charged < 1 << levels, "{what}: {charged} objects charged, {once} of them in one draw");
    }
}

/// An instance nested in the art of a symbol instance with a placed image is charged also when a file gives
/// both the same id.
#[test]
fn a_nested_symbol_instance_with_the_id_of_the_outer_one_is_charged() {
    let charged = |same_id: bool| {
        let mut d = art_doc(Art::Symbol, &[vec![white_raster(), ("distort.transform", json!({"rotate": 30})), hard_shadow()]]);
        nest_mark(&mut d);
        let mut art = (*d.symbols[0].art).clone();
        let inner = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        // With an effect, the nested instance draws as the outer one does.
        inner.appearance.effects = vec![Effect { id: "stylize.feather".into(), params: json!({"radius": 1}), visible: true }];
        let id = inner.id;
        d.symbols[0].art = Arc::new(art);
        if same_id {
            first_mut(&mut d).id = id;
        }
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        draw_with(&mut renderer, &d);
        renderer.symbol_nodes
    };
    let apart = charged(false);
    assert_eq!(apart, 5, "a group, the instance in it and the group of two boxes it shows");
    assert_eq!(charged(true), apart);
}

/// The places of the image of a symbol instance charge the objects of its symbol, and of one nested in
/// it, to the frame once.
#[test]
fn the_places_of_a_symbol_instance_charge_its_symbol_once() {
    for nested in [false, true] {
        let charged = |copies: u32| {
            let mut d = art_doc(Art::Symbol, &[vec![white_raster(), ("distort.transform", json!({"moveH": 2, "copies": copies}))]]);
            if nested {
                nest_mark(&mut d);
            }
            let (_, maps) = crate::rasterize_stage(&d, &first(&d)).expect("the image is placed");
            let mut renderer = Renderer::new();
            renderer.threads = 1;
            let before = crate::fx::RASTERIZED.with(std::cell::Cell::get);
            draw_with(&mut renderer, &d);
            (maps.len(), crate::fx::RASTERIZED.with(std::cell::Cell::get) - before, renderer.symbol_nodes)
        };
        let (places, images, once) = charged(1);
        assert_eq!((places, images), (2, 1), "nested: {nested}");
        // A group of two boxes, and the group around the nested instance.
        assert!(once >= 3, "nested: {nested}, {once}");
        assert_eq!(charged(10), (11, 1, once), "nested: {nested}");
    }
}

/// An image placed inside another image charges the symbol once and draws when that charge fits.
#[test]
fn nested_images_of_a_symbol_instance_charge_its_symbol_once() {
    use crate::fx::RASTERIZE_BUDGET;
    use crate::renderer::SYMBOL_START;

    let turn = || ("distort.transform", json!({"rotate": 30}));
    let single = art_doc(Art::Symbol, &[vec![white_raster(), turn()]]);
    let nested = |last, resolution| {
        let clear_raster = ("rasterize", hard(json!({"background": "transparent", "resolution": resolution})));
        art_doc(Art::Symbol, &[vec![white_raster(), turn(), clear_raster, last]])
    };
    let copies = || ("distort.transform", json!({"moveH": 30, "copies": 2}));

    let mut renderer = Renderer::new();
    renderer.threads = 1;
    draw_with(&mut renderer, &single);
    let once = renderer.symbol_nodes;

    for (what, d, places, budget) in [
        ("one placement", nested(turn(), 72), 1, RASTERIZE_BUDGET.get()),
        ("three placements", nested(copies(), 72), 3, RASTERIZE_BUDGET.get()),
        // The inner image fits this budget at 72 ppi. The outer image at 300 ppi uses the canvas grid.
        ("three placements on the canvas grid", nested(copies(), 300), 3, 1_000.0),
    ] {
        let budget = RASTERIZE_BUDGET.replace(budget);
        draw_with(&mut renderer, &d);
        let charged = renderer.symbol_nodes;

        let start = SYMBOL_START.replace(vectorcraft_doc::MAX_SYMBOL_NODES - once);
        let mut limited = Renderer::new();
        limited.threads = 1;
        let r = draw_with(&mut limited, &d);
        SYMBOL_START.set(start);
        RASTERIZE_BUDGET.set(budget);

        assert_eq!(charged, once, "{what}: all placements charge one symbol");
        for place in 0..places {
            let left = 5 + 30 * place;
            assert!(
                (0..r.height as usize).any(|y| (left..left + 30).any(|x| {
                    let p = pixel(&r, x, y);
                    p[3] != 0 && p[0] != p[2]
                })),
                "{what}: placement {place} draws with room for one symbol charge"
            );
        }
    }
}

/// Draws `d` with `renderer` over 100 × 100 device pixels, one a point.
fn draw_with(renderer: &mut Renderer, d: &Document) -> Rendered {
    renderer.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() })
}

/// Area type whose frame has two fills keeps its image square to the page: a Transform effect after
/// Rasterize turns the type and its frame, and the image is made of what it turned.
#[test]
fn type_with_a_frame_that_export_takes_apart_is_rasterized_after_its_transform() {
    let mut d = art_doc(Art::Type, &[vec![white_raster(), ("distort.transform", json!({"rotate": 30}))]]);
    let l = d.layers[0].id;
    let style = CharStyle { size: 12.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..Default::default() };
    let mut area = TextObject::point(Point::new(0.0, 0.0), "R", style);
    area.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 30.0)) };
    let mut frame = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let set = |d: &mut Document, area: &TextObject| {
        Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).kind = NodeKind::Text(Box::new(area.clone()));
    };
    area.type_path_paint = Some(Box::new(frame.clone()));
    set(&mut d, &area);
    assert!(crate::rasterize_stage(&d, &first(&d)).is_some(), "a frame with one fill");
    frame.items.extend(Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).items);
    assert!(!frame.is_basic());
    area.type_path_paint = Some(Box::new(frame));
    set(&mut d, &area);
    assert!(crate::rasterize_stage(&d, &first(&d)).is_none(), "a frame with two fills");
}

/// The copies that a Transform effect makes of a placed image and the shadow around it share one
/// Rasterize image, and one more in the color of a shadow's silhouette at most.
#[test]
fn copies_of_a_placed_image_and_its_shadow_share_the_image() {
    let shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 0, "color": "#0000ff"}));
    let fx = [
        ("rasterize", hard(json!({"background": "white"}))),
        ("distort.transform", json!({"moveH": 5})),
        shadow(),
        ("distort.transform", json!({"moveV": 4, "copies": 10})),
        shadow(),
    ];
    let d = doc(triangle(), &fx, 72.0);
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let before = drawn();
    let r = draw(&d, 1.0, 100);
    let images = drawn() - before;
    assert!((1..=4).contains(&images), "{images}");
    // The lowest of the 11 images over 15..35 pt, and its shadow.
    assert_eq!((pixel(&r, 32, 69), pixel(&r, 32, 71)), ([255; 4], [0, 0, 255, 255]));
}

/// What the raster effects paint around is measured once for all the frames in which the object
/// stays the same.
#[test]
fn what_effects_paint_around_placed_images_is_measured_once() {
    for (id, params) in [("stylize.dropShadow", json!({"blur": 1})), ("stylize.feather", json!({"radius": 2}))] {
        let fx = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 5, "copies": 3})), (id, params)];
        let d = doc(triangle(), &fx, 72.0);
        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let mut renderer = Renderer::new();
        renderer.threads = 1;
        let before = crate::fx::PLACED_MEASURES.get();
        let first = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
        let again = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
        assert!(first.pixels == again.pixels, "{id}");
        renderer.render(&d, 100, 100, Affine::translate((3.0, 0.0)), &opts);
        assert_eq!(crate::fx::PLACED_MEASURES.get() - before, 1, "{id}");
    }
}

/// `d` ([`doc`]) with its path as the art of the symbol "Art", which one instance shows where the
/// path is.
fn in_symbol(d: &Document) -> Document {
    use vectorcraft_doc::{NodeKind, Symbol};

    let mut d = d.clone();
    let l = d.layers[0].id;
    let art = d.children_mut(Some(l)).unwrap().remove(0);
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    d.insert(Some(l), 0, instance).unwrap();
    d
}

/// A Rasterize image in 11 places, `last` around them, and all of that in one place more than
/// `copies`.
fn places_in_places(last: (&'static str, Value), copies: u32) -> [(&'static str, Value); 4] {
    [
        ("rasterize", hard(json!({"background": "white"}))),
        ("distort.transform", json!({"moveH": 1, "copies": 10})),
        last,
        ("distort.transform", json!({"moveV": 1, "copies": copies})),
    ]
}

/// A Drop Shadow without a blur.
fn hard_shadow() -> (&'static str, Value) {
    ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 2, "y": 2, "blur": 0, "color": "#00ff00"}))
}

/// What a renderer worked out to draw a document once.
struct Work {
    /// The groups of placed images measured.
    groups: usize,
    /// The outlines of placed images made.
    outlines: usize,
    /// The painted bounds of paths taken.
    painted: usize,
    /// The times geometry effects were applied to a path.
    geometry: usize,
    /// The times the art of an object with effects was made.
    arts: usize,
}

/// `d` drawn by a renderer of its own, and the work that took.
fn measured(d: &Document) -> (Rendered, Work) {
    let counts = || Work {
        groups: crate::fx::PLACED_MEASURES.get(),
        outlines: crate::fx::PLACED_OUTLINES.get(),
        painted: crate::fx::shape_bounds_measures(),
        geometry: crate::fx::geometry_evaluations(),
        arts: crate::fx::FX_ARTS_MADE.get(),
    };
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    let before = counts();
    let r = renderer.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    let after = counts();
    let work = Work {
        groups: after.groups - before.groups,
        outlines: after.outlines - before.outlines,
        painted: after.painted - before.painted,
        geometry: after.geometry - before.geometry,
        arts: after.arts - before.arts,
    };
    (r, work)
}

/// The 11 places of a group of 11 placed images share its measurements, its outline and the painted
/// bounds of the image in one draw, for a path that is the art of a symbol as for one in a layer,
/// and both draw the same.
#[test]
fn the_places_of_a_symbols_path_share_the_placed_image_group() {
    let feather = ("stylize.feather", json!({"radius": 2}));
    for (last, outlines) in [(hard_shadow(), 0), (feather, 1)] {
        let id = last.0;
        let d = doc(triangle(), &places_in_places(last, 10), 72.0);
        let (alone, in_layer) = measured(&d);
        let (placed, in_art) = measured(&in_symbol(&d));
        assert_eq!((in_layer.groups, in_layer.outlines, in_layer.painted), (1, outlines, 1), "{id}, in a layer");
        assert_eq!((in_art.groups, in_art.outlines, in_art.painted), (1, outlines, 1), "{id}, in a symbol");
        assert_eq!(alone.pixels.len(), placed.pixels.len());
        assert_eq!(alone.pixels.iter().zip(&placed.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count(), 0, "{id}");
        assert!(placed.pixels.iter().any(|v| *v > 0), "{id}");
    }
}

/// A group of placed images in 11 places has its art made as often in one draw as one in 2 places.
#[test]
fn the_places_of_a_placed_image_group_share_its_art() {
    for symbol in [false, true] {
        let arts = |copies| {
            let d = doc(triangle(), &places_in_places(hard_shadow(), copies), 72.0);
            measured(&if symbol { in_symbol(&d) } else { d }).1.arts
        };
        let few = arts(1);
        assert!(few > 0, "in a symbol: {symbol}");
        assert_eq!(arts(10), few, "in a symbol: {symbol}");
    }
}

/// The geometry effects before a Rasterize effect are applied as often in one draw for an image in
/// 11 places as for one in 2.
#[test]
fn the_places_of_a_path_share_its_geometry() {
    for symbol in [false, true] {
        let geometry = |copies: u32| {
            let fx = [
                ("path.offsetPath", json!({"offset": 2})),
                ("rasterize", hard(json!({"background": "white"}))),
                ("distort.transform", json!({"moveH": 2, "copies": copies})),
            ];
            let d = doc(triangle(), &fx, 72.0);
            measured(&if symbol { in_symbol(&d) } else { d }).1.geometry
        };
        let few = geometry(1);
        assert!(few > 0, "in a symbol: {symbol}");
        assert_eq!(geometry(10), few, "in a symbol: {symbol}");
    }
}

/// An image placed inside the one place of a second image, itself inside the 11 places of a third,
/// has its painted bounds taken once in one draw.
#[test]
fn painted_bounds_are_shared_through_an_image_in_one_place() {
    let fx = [
        ("rasterize", hard(json!({"background": "white"}))),
        ("distort.transform", json!({"moveH": 1, "copies": 10})),
        hard_shadow(),
        ("distort.transform", json!({"moveH": 5})),
        hard_shadow(),
        ("distort.transform", json!({"moveV": 1, "copies": 10})),
    ];
    let d = doc(triangle(), &fx, 72.0);
    assert_eq!((measured(&d).1.painted, measured(&in_symbol(&d)).1.painted), (1, 1));
}

/// The painted bounds that a path's Rasterize image is made over are taken once for all its places
/// in one draw, for a path in a layer and for one that is the art of a symbol.
#[test]
fn the_places_of_a_path_share_its_painted_bounds() {
    let fx = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 2, "copies": 10}))];
    let d = doc(triangle(), &fx, 72.0);
    let (alone, in_layer) = measured(&d);
    let (placed, in_art) = measured(&in_symbol(&d));
    assert_eq!((in_layer.painted, in_art.painted), (1, 1));
    assert_eq!(alone.pixels.len(), placed.pixels.len());
    assert_eq!(alone.pixels.iter().zip(&placed.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count(), 0);
    // The original, on top, shows its art, and the last copy, 20 pt to the right and lowest, the
    // white around its art.
    assert_eq!((pixel(&placed, 11, 11), pixel(&placed, 49, 28)), ([255, 0, 0, 255], [255; 4]));
}

/// Symbols whose art differs only in its fill share nothing in one draw: each is measured once and
/// drawn in its own color.
#[test]
fn placed_image_groups_of_two_symbols_are_not_shared() {
    use vectorcraft_doc::{NodeKind, Symbol};

    let mut d = in_symbol(&doc(triangle(), &places_in_places(hard_shadow(), 10), 72.0));
    let mut blue = Node::clone(&d.symbols[0].art);
    let effects = std::mem::take(&mut blue.appearance.effects);
    blue.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
    blue.appearance.effects = effects;
    d.symbols.push(Symbol { dynamic: false, name: "Blue".into(), art: std::sync::Arc::new(blue) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Blue".into(), xf: Affine::translate((50.0, 0.0)) });
    d.insert(Some(d.layers[0].id), 0, instance).unwrap();
    let (r, work) = measured(&d);
    assert_eq!((work.groups, work.painted), (2, 2));
    // The first place of each: the others start 1 pt further right or down.
    assert_eq!((pixel(&r, 10, 10), pixel(&r, 60, 10)), ([255, 0, 0, 255], [0, 0, 255, 255]));
}

/// The art of a symbol edited between two frames is measured once more, and the frame shows it as a
/// new renderer does.
#[test]
fn a_symbols_placed_image_group_is_made_again_when_the_symbol_is_edited() {
    let fx = places_in_places(hard_shadow(), 10);
    let mut d = in_symbol(&doc(triangle(), &fx, 72.0));
    let edited = in_symbol(&doc(shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0)), &fx, 72.0));
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    let first = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
    d.symbols[0].art = edited.symbols[0].art.clone();
    let before = crate::fx::PLACED_MEASURES.get();
    let warm = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(crate::fx::PLACED_MEASURES.get() - before, 1);
    let (fresh, _) = measured(&d);
    assert!(warm.pixels == fresh.pixels);
    assert!(warm.pixels != first.pixels);
}

/// What many placed images reach is kept when the frames that end started before the last ones that
/// used it, as the tiles of a pattern end them, and dropped once those frames are old.
#[test]
fn many_placed_images_stay_measured_when_older_frames_end() {
    let shadow = ("stylize.dropShadow", json!({"blur": 0}));
    let fx = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 5})), shadow];
    let mut d = doc(triangle(), &fx, 72.0);
    let n = (*d.layers[0].children().unwrap()[0]).clone();
    let layer = d.layers[0].id;
    // More than the renderer keeps without dropping any.
    for _ in 0..299 {
        let id = d.alloc_id();
        d.insert(Some(layer), 0, Node { id, ..n.clone() }).unwrap();
    }
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    for _ in 0..6 {
        renderer.render(&d, 40, 40, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    }
    assert_eq!(renderer.fx_reach.len(), 300);
    renderer.end_frames_since(0);
    assert_eq!(renderer.fx_reach.len(), 300);
    renderer.end_frames_since(renderer.stamp + 1);
    assert!(renderer.fx_reach.is_empty());
}

/// A symbol that the brush of a placed image shows grows, and the raster effects after the
/// Transform effect are painted around the larger art in the next frame.
#[test]
fn a_symbol_edited_in_brush_art_is_measured_again_around_the_placed_image() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{NodeKind, Symbol};

    let square = |d: &mut Document, half: f64| {
        let art = shapes::rectangle(craft_geom::Rect::new(-half, -half, half, half));
        std::sync::Arc::new(Node::path(d.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = 72.0;
    let small = square(&mut d, 2.0);
    d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: small });
    let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
    let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind }]);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    ap.stroke_mut().unwrap().brush = Some("Stamps".into());
    let mut n = Node::path(d.alloc_id(), shapes::line((30.0, 50.0).into(), (50.0, 50.0).into()), ap);
    let fx = [
        ("rasterize", hard(json!({"background": "transparent"}))),
        ("distort.transform", json!({"moveH": 10})),
        ("blur.gaussian", json!({"radius": 1})),
    ];
    n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    d.insert(Some(d.layers[0].id), 0, n).unwrap();

    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let mut renderer = Renderer::new();
    renderer.threads = 1;
    renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
    d.symbols[0].art = square(&mut d, 35.0);
    let before = crate::fx::PLACED_MEASURES.get();
    let warm = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(crate::fx::PLACED_MEASURES.get() - before, 1);
    // The line's brush art reaches 24 pt from it at most without the symbol.
    assert!(pixel(&warm, 40, 20)[3] > 200);
    let fresh = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert!(warm.pixels == fresh.pixels);
}

/// Raster effects around a placed image take in brush art wider than the stroke, as they do around
/// the same line without the Transform effect.
#[test]
fn effects_around_a_placed_image_take_in_brush_art_wider_than_the_stroke() {
    let line = |x: f64, fx: &[(&str, Value)]| {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 72.0;
        // The brush paints about 13 pt from the center line of a 4 pt stroke.
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        ap.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
        let mut n = Node::path(d.alloc_id(), shapes::line((x, 50.0).into(), (x + 60.0, 50.0).into()), ap);
        n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        draw(&d, 4.0, 400)
    };
    let raster = || ("rasterize", hard(json!({"background": "transparent"})));
    let shadow = json!({"mode": "normal", "opacity": 100, "x": 0, "y": 10, "blur": 0, "color": "#0000ff"});
    for around in [("blur.gaussian", json!({"radius": 1})), ("stylize.dropShadow", shadow)] {
        let r = line(10.0, &[raster(), ("distort.transform", json!({"moveH": 20})), around.clone()]);
        let w = line(30.0, &[raster(), around.clone()]);
        assert_eq!(r.pixels.len(), w.pixels.len());
        assert!(pixel(&w, 240, 220)[3] > 100, "{around:?}");
        assert_eq!(r.pixels.iter().zip(&w.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count(), 0, "{around:?}");
    }
}

/// The canvas draws a list of nine Rasterize effects, each followed by a Transform effect, which
/// nests eight placed images in the last one, and a longer list, whose first Transform effects move
/// the art, where the last Transform effect puts it. Use Preview Bounds measures it there.
#[test]
fn a_long_list_of_placed_images_is_drawn_and_measured() {
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let pair = || [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 5}))];
    for n in [9, 12] {
        let mut fx: Vec<_> = std::iter::repeat_with(pair).take(n).flatten().collect();
        fx.push(("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 4, "y": 4, "blur": 0, "color": "#0000ff"})));
        let d = doc(triangle(), &fx, 72.0);
        let before = drawn();
        let r = draw(&d, 1.0, 100);
        let images = drawn() - before;
        assert!((1..=crate::effects::MAX_IMAGE_DRAWS as u64).contains(&images), "{n}: {images}");
        // The white image over 10..30 pt, moved right by 5 pt for each pair, and its shadow.
        let x = 10 + 5 * n;
        let seen = (pixel(&r, x + 17, 27), pixel(&r, x + 22, 32), pixel(&r, x - 5, 20)[3]);
        assert_eq!(seen, ([255; 4], [0, 0, 255, 255], 0), "{n}");
        let id = d.layers[0].children().unwrap()[0].id;
        let b = crate::effects::preview::bounds_of(&d, &[id], true).unwrap();
        let x = x as f64;
        assert!((b.x0 - x).abs() < 1.0 && (b.y0 - 10.0).abs() < 1.0 && b.x1 > x + 23.0 && b.y1 > 33.0, "{n}: {b:?}");
    }
}

/// A Feather after the Transform effect works on the edge of the image on white that it places,
/// not on the outline of the path.
#[test]
fn a_feather_after_the_transform_follows_the_placed_image_on_white() {
    // Narrow enough that the points below lie well inside the fade.
    let feather = ("stylize.feather", json!({"radius": 0.2}));
    // Two points in one of the image's 2 pt pixels, on either side of the triangle's long edge: on
    // pixels 1 pt wide one of them would be red and the other white.
    let cases = [
        (json!({"scaleH": 200, "scaleV": 200}), [(185, 205), (195, 215)]),
        (json!({"scaleH": 200, "scaleV": 200, "reflectX": true}), [(205, 215), (215, 205)]),
    ];
    for (params, [a, b]) in cases {
        let with = |raster: Value, last| doc(triangle(), &[("rasterize", hard(raster)), ("distort.transform", params.clone()), last], 72.0);
        let r = draw(&with(json!({"background": "white"}), feather.clone()), 10.0, 400);
        // Inside the image over 0..40 pt, on both sides of the long edge.
        for (x, y) in [(100, 100), (300, 100), (100, 300), (300, 300)] {
            assert!(pixel(&r, x, y)[3] >= 250, "{params}: {:?} at {x}, {y}", pixel(&r, x, y));
        }
        assert!(pixel(&r, a.0, a.1)[1].abs_diff(pixel(&r, b.0, b.1)[1]) <= 8, "{params}");
        // The image's own edge fades.
        assert!(pixel(&r, 1, 200)[3] < 250, "{params}");
        // Create Clipping Mask clips to that image too, also with Use Preview Bounds: the image
        // reaches past the path by the room around the art, 2 pt scaled to 4 pt.
        let d = with(json!({"background": "white", "addAround": 2}), ("rasterize", hard(json!({"clippingMask": true}))));
        let n = d.layers[0].children().unwrap()[0].id;
        let b = crate::effects::preview::bounds_of(&d, &[n], true).unwrap();
        assert!(b.x0 < -2.0 && b.y0 < -2.0 && b.x1 > 42.0 && b.y1 > 42.0, "{params}: {b:?}");
    }
}

/// An Inner Glow from the edge after a Transform effect whose copies overlap glows along the edge
/// of all the placed images together, not where two of them overlap.
#[test]
fn an_inner_glow_after_overlapping_copies_follows_their_outer_edge() {
    let glow = ("stylize.innerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#0000ff", "source": "edge"}));
    let fx = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 10, "copies": 1})), glow];
    // Images on white over 10..30 and 20..40 pt.
    let r = draw(&doc(triangle(), &fx, 72.0), 10.0, 400);
    let (edge, overlap) = (pixel(&r, 102, 200), pixel(&r, 250, 200));
    assert!(edge[3] == 255 && edge[0] < 200, "the left edge glows: {edge:?}");
    // White and the red triangle both have full red: only the glow would take it away.
    assert!(overlap[3] == 255 && overlap[0] >= 250, "{overlap:?}");
}

/// Copies of an image on a transparent background that overlap an even number of times stay whole
/// under a Feather, and an Inner Glow from the edge glows along the edge of all of them together:
/// for an even-odd square, and for a nonzero one in two halves that run opposite ways.
#[test]
fn raster_effects_after_overlapping_transparent_copies_keep_where_they_overlap() {
    use craft_geom::FillRule;
    let polygon = |points: [(f64, f64); 4]| SubPath::polyline(&points.map(Point::from), true);
    let square = PathData::single(polygon([(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)]));
    let halves = PathData::new(vec![
        polygon([(10.0, 10.0), (20.0, 10.0), (20.0, 30.0), (10.0, 30.0)]),
        polygon([(20.0, 10.0), (20.0, 30.0), (30.0, 30.0), (30.0, 10.0)]),
    ]);
    let feather = ("stylize.feather", json!({"radius": 1}));
    let glow = ("stylize.innerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#0000ff", "source": "edge"}));
    for (name, rule, path) in [("even-odd", FillRule::EvenOdd, square), ("halves", FillRule::NonZero, halves)] {
        let with = |last| {
            let fx = [("rasterize", hard(json!({"background": "transparent"}))), ("distort.transform", json!({"moveH": 1, "copies": 9})), last];
            let mut d = doc(path.clone(), &fx, 72.0);
            let id = d.layers[0].children().unwrap()[0].id;
            let NodeKind::Path { rule: own, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not a path") };
            *own = rule;
            draw(&d, 10.0, 500)
        };
        let (feathered, glowing) = (with(feather.clone()), with(glow.clone()));
        // The images cover 10..39 pt. Each step across them is another number of places.
        for x in (155..=335).step_by(10) {
            let at = pixel(&feathered, x, 200);
            assert!(at[3] >= 250 && at[0] >= 250, "{name}, feather: {at:?} at {x}");
            let at = pixel(&glowing, x, 200);
            assert!(at[3] >= 250 && at[0] >= 250 && at[2] <= 5, "{name}, inner glow: {at:?} at {x}");
        }
        let edge = pixel(&glowing, 102, 200);
        assert!(edge[3] >= 250 && edge[0] < 200, "{name}: the left edge glows: {edge:?}");
        let edge = pixel(&feathered, 102, 200);
        assert!(edge[3] < 250, "{name}: the left edge fades: {edge:?}");
    }
}

/// A geometry effect listed after the Transform effect reshapes the art, so Rasterize makes its
/// image of the reshaped art, and the raster effects after it paint around that image: the canvas
/// draws the same as with Rasterize listed after the geometry effect.
#[test]
fn a_geometry_effect_after_the_transform_goes_into_the_image() {
    let raster = ("rasterize", hard(json!({"background": "white"})));
    let scale = ("distort.transform", json!({"scaleH": 150, "scaleV": 150}));
    let roughen = ("distort.roughen", json!({"size": 4, "relative": false, "detail": 10, "points": "corner"}));
    let shadow = ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 3, "y": 2, "blur": 0, "color": "#0000ff"}));
    let before = doc(triangle(), &[raster.clone(), scale.clone(), roughen.clone(), shadow.clone()], 72.0);
    let after = doc(triangle(), &[scale, roughen, raster, shadow], 72.0);
    let r = draw(&before, 4.0, 400);
    assert!(r.pixels == draw(&after, 4.0, 400).pixels);
    assert!(r.pixels.chunks(4).any(|p| p[3] > 0));
}

/// `d` with the effects of its first object as those of the first fill or stroke of that object, and
/// `own` as the object's.
fn on_item(mut d: Document, own: &[(&str, Value)]) -> Document {
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    let own = own.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
    let listed = std::mem::replace(&mut n.appearance.effects, own);
    n.appearance.items[0].effects_mut().extend(listed);
    d
}

/// A rectangle over 10..30 × 10..26 pt with a red stroke of 2 pt and the effects `fx`, at 72 ppi.
fn stroked(fx: &[(&str, Value)]) -> Document {
    let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 26.0)), fx, 72.0);
    let l = d.layers[0].id;
    let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0));
    Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.items = vec![stroke];
    d
}

#[test]
fn expanding_a_strokes_white_rasterize_preserves_row_transparency() {
    // The image has the blend mode of its stroke: white over the black fill, or multiplied with it.
    let blends = [(vectorcraft_color::BlendMode::Normal, [255; 4]), (vectorcraft_color::BlendMode::Multiply, [0, 0, 0, 255])];
    for (width, opacity) in [(0.0, 0.0), (0.0, 0.5), (2.0, 0.0), (2.0, 0.5)] {
        for (blend, inside) in blends {
            let mut d = on_item(stroked(&[("rasterize", json!({"background": "white"}))]), &[]);
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            let st = n.appearance.stroke_mut().unwrap();
            st.width = width;
            st.opacity = opacity;
            st.blend = blend;
            n.appearance.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));

            let canvas = draw(&d, 1.0, 40);
            assert_eq!(pixel(&canvas, 20, 18), inside, "width {width}, opacity {opacity}, {blend:?}: the white background is opaque");
            if width > 0.0 && opacity > 0.0 && blend == vectorcraft_color::BlendMode::Normal {
                assert!(pixel(&canvas, 10, 18)[1] < pixel(&canvas, 20, 18)[1], "the stroke tints the image");
            }
            let source = d.node(id).unwrap().clone();
            let mut stroke_art = |_: &mut Document, _: &PathData, _: craft_geom::FillRule, _: &StrokeLayer| None;
            let expanded = vectorcraft_effects::expand_leaf(&mut d, &source, &mut stroke_art).unwrap();
            *d.node_mut(id).unwrap() = expanded;
            assert_eq!(draw(&d, 1.0, 40).pixels, canvas.pixels, "width {width}, opacity {opacity}, {blend:?}");
        }
    }
}

/// A Transform effect after a fill's or a stroke's own Rasterize effect turns or stretches the image
/// that effect makes, its pixel grid included, and so does the object's own Transform effect, which
/// comes after the effects of its fills and strokes: the canvas draws what the object without the
/// Transform effect draws, moved by a map about the center of its path.
#[test]
fn a_transform_after_a_fills_or_strokes_own_rasterize_moves_its_image() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let cases = [
        (json!({"rotate": 90}), Affine::rotate(-90f64.to_radians())),
        (json!({"rotate": 30}), Affine::rotate(-30f64.to_radians())),
        (json!({"scaleH": 150, "scaleV": 100}), Affine::scale_non_uniform(1.5, 1.0)),
    ];
    for fill in [true, false] {
        let art = |fx: &[(&str, Value)]| if fill { doc(triangle(), fx, 72.0) } else { stroked(fx) };
        let center = if fill { Vec2::new(20.0, 20.0) } else { Vec2::new(20.0, 18.0) };
        let plain = on_item(art(&[white_raster()]), &[]);
        for (params, map) in &cases {
            let map = Affine::translate(center) * *map * Affine::translate(-center);
            let want = Renderer::new().render(&plain, 400, 400, Affine::scale(10.0) * map, &opts);
            let transform = ("distort.transform", params.clone());
            let listed = on_item(art(&[white_raster(), transform.clone()]), &[]);
            assert_same_picture(&draw(&listed, 10.0, 400), &want, &format!("fill {fill}, its own {params}"));
            let object = on_item(art(&[white_raster()]), &[transform]);
            assert_same_picture(&draw(&object, 10.0, 400), &want, &format!("fill {fill}, the object's {params}"));
        }
    }
}

/// `d` with its first object in a group with the Transform effect `params`, and the id of that group.
fn in_transform_group(mut d: Document, params: Value) -> (Document, vectorcraft_doc::NodeId) {
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let children = d.children_mut(Some(l)).unwrap();
    let mut group = Node::group(id, vec![children.remove(0)]);
    group.appearance.effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
    children.insert(0, Arc::new(group));
    (d, id)
}

/// The image that a fill's, a stroke's or an object's own Rasterize effect makes turns with the Transform
/// effect after it in a group with a geometry effect as it does outside the group, and then moves and
/// turns with the group's Transform effect. Use Preview Bounds measures the image where it is drawn.
#[test]
fn a_transform_after_rasterize_moves_the_image_in_a_group_with_geometry_effects() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let groups = [
        (json!({"moveH": 0}), Affine::IDENTITY),
        (json!({"moveH": 5}), Affine::translate((5.0, 0.0))),
        (json!({"rotate": 30, "reference": 0}), Affine::rotate(-30f64.to_radians())),
    ];
    let list = |params: Value| vec![white_raster(), ("distort.transform", params)];
    let turn = list(json!({"rotate": 90}));
    // The image of a turned image, stretched.
    let nested: Vec<_> = turn.iter().cloned().chain(list(json!({"scaleH": 150}))).collect();
    let cases = [
        ("a nested image", doc(triangle(), &nested, 72.0), (5.0, 10.0)),
        ("a fill's nested image", on_item(doc(triangle(), &nested, 72.0), &[]), (5.0, 10.0)),
        ("a fill", on_item(doc(triangle(), &turn, 72.0), &[]), (10.0, 10.0)),
        ("a stroke", on_item(stroked(&turn), &[]), (12.0, 8.0)),
        ("an object", doc(triangle(), &turn, 72.0), (10.0, 10.0)),
        ("a stretched fill", on_item(doc(triangle(), &list(json!({"scaleH": 150})), 72.0), &[]), (5.0, 10.0)),
    ];
    for (name, d, corner) in cases {
        let id = d.layers[0].children().unwrap()[0].id;
        let alone = crate::effects::preview::bounds_of(&d, &[id], true).unwrap();
        for (params, map) in &groups {
            // The group turns about the top left corner of the turned path.
            let map = Affine::translate(corner) * *map * Affine::translate((-corner.0, -corner.1));
            let want = Renderer::new().render(&d, 400, 400, Affine::scale(10.0) * map, &opts);
            let (grouped, id) = in_transform_group(d.clone(), params.clone());
            assert_same_picture(&draw(&grouped, 10.0, 400), &want, &format!("{name}, {params}"));
            if params.get("rotate").is_none() {
                let b = crate::effects::preview::bounds_of(&grouped, &[id], true).unwrap();
                let (b, want) = ([b.x0, b.y0, b.x1, b.y1], map.transform_rect_bbox(alone));
                let off = b.iter().zip([want.x0, want.y0, want.x1, want.y1]).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                assert!(off < 1e-6, "{name}, {params}: {b:?}, not {want:?}");
            }
        }
    }
}

/// The image that a Rasterize effect makes of type turns with the Transform effect after it in a group
/// with geometry effects as the image of a path of the type's outline does, and Use Preview Bounds
/// measures it where it is drawn. In a group that only moves it, it is the picture drawn without the
/// group, moved.
#[test]
fn a_transform_after_rasterize_moves_the_image_of_type_in_a_group_with_geometry_effects() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let typed = art_doc(Art::Type, &[vec![white_raster(), ("distort.transform", json!({"rotate": 30}))]]);
    let l = typed.layers[0].id;
    let outlines = crate::effects::outline_text(&first(&typed)).unwrap();
    let Some([outline]) = outlines.children().map(Vec::as_slice) else { panic!("one run") };
    let mut outlined = typed.clone();
    let path = Arc::make_mut(&mut outlined.children_mut(Some(l)).unwrap()[0]);
    path.kind = outline.kind.clone();
    path.appearance.items = outline.appearance.items.clone();
    let groups = [
        ("moved", vec![("distort.transform", json!({"moveH": 5}))]),
        ("offset", vec![("path.offsetPath", json!({"offset": 2}))]),
        ("offset and turned", vec![("path.offsetPath", json!({"offset": 2})), ("distort.transform", json!({"rotate": 45}))]),
    ];
    for (name, effects) in groups {
        let grouped = |d: &Document| {
            let (mut d, id) = in_transform_group(d.clone(), json!({}));
            d.node_mut(id).unwrap().appearance.effects =
                effects.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            (d, id)
        };
        let ((typed, id), (outlined_group, _)) = (grouped(&typed), grouped(&outlined));
        let drawn = draw(&typed, 5.0, 300);
        assert_same_picture(&drawn, &draw(&outlined_group, 5.0, 300), name);
        if name == "moved" {
            let want = Renderer::new().render(&outlined, 300, 300, Affine::scale(5.0) * Affine::translate((5.0, 0.0)), &opts);
            assert_same_picture(&drawn, &want, "moved, beside the path without a group");
        }
        let [b, want] = [&typed, &outlined_group].map(|d| crate::effects::preview::bounds_of(d, &[id], true).unwrap());
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
        assert!(off < 1e-6, "{name}: {b:?}, not {want:?}");
    }
}

/// The image that a Rasterize effect makes of a placed image or a symbol instance turns with the Transform
/// effect after it in a group that offsets paths: the canvas draws the picture that the group shows of the
/// object before that turn, turned about the center of the art. The object is measured where it is drawn,
/// and the group's art is culled no closer.
#[test]
fn a_transform_after_rasterize_turns_the_image_of_art_in_a_group_that_offsets_paths() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    // The edges of the art lie between the pixels of its image, and the edges of those pixels between the
    // centers of the pixels drawn, also when the image is turned by 90 degrees.
    let offset = [("path.offsetPath", json!({"offset": 1.6}))];
    for art in [Art::Image, Art::Symbol] {
        // A Transform effect that moves nothing gives an image the paths of its frame.
        let still = ("distort.transform", json!({"moveH": 0}));
        let before = grouped(art_doc(art, &[vec![still, white_raster()]]), &offset);
        let image = crate::drawn_bounds(&before, &first(&before)).unwrap();
        let turned = art_doc(art, &[vec![("distort.transform", json!({"rotate": 90}))]]);
        let c = crate::drawn_bounds(&turned, &first(&turned)).unwrap().center().to_vec2();
        for degrees in [90, 30] {
            let what = format!("{art:?} {degrees}");
            let map = Affine::translate(c) * craft_geom::rotate_deg(-f64::from(degrees)) * Affine::translate(-c);
            let d = grouped(art_doc(art, &[vec![white_raster(), ("distort.transform", json!({"rotate": degrees}))]]), &offset);
            let want = Renderer::new().render(&before, 300, 300, Affine::scale(5.0) * map, &opts);
            assert_same_picture(&draw(&d, 5.0, 300), &want, &what);

            let (group, at) = (first(&d), map.transform_rect_bbox(image));
            let b = crate::drawn_bounds(&d, &group).unwrap();
            let off = [b.x0 - at.x0, b.y0 - at.y0, b.x1 - at.x1, b.y1 - at.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
            assert!(off < 1e-3, "{what}: {b:?}, not {at:?}");
            let shown = crate::effects::drawn_container(Some(&d), &group).unwrap();
            let culled = crate::fx::cull_bounds(&d.symbol_boxes(), &shown).unwrap();
            let short = [culled.x0 - at.x0, culled.y0 - at.y0, at.x1 - culled.x1, at.y1 - culled.y1].into_iter().fold(0.0, f64::max);
            assert!(short < 1e-3, "{what}: {culled:?} leaves out a part of {at:?}");
        }
    }
}

/// In a group that offsets paths, the canvas draws the image that a Rasterize effect makes of a placed image
/// or a symbol instance once for each copy that the Transform effect after it makes, each in its own place.
/// A Drop Shadow listed after that Transform effect is drawn around the placed images, as one on a group
/// around them is.
#[test]
fn copies_and_a_shadow_of_the_image_of_art_are_drawn_in_a_group_that_offsets_paths() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let offset = [("path.offsetPath", json!({"offset": 1.7}))];
    for art in [Art::Image, Art::Symbol] {
        let still = ("distort.transform", json!({"moveH": 0}));
        let before = grouped(art_doc(art, &[vec![still, white_raster()]]), &offset);
        let placed = vec![white_raster(), ("distort.transform", json!({"rotate": 30, "moveH": 40, "copies": 1}))];
        let copied = grouped(art_doc(art, std::slice::from_ref(&placed)), &offset);
        // The copy turns about the center of the art.
        let map = Affine::translate((60.0, 20.0)) * craft_geom::rotate_deg(-30.0) * Affine::translate((-20.0, -20.0));
        let mut want = draw(&before, 5.0, 400);
        let copy = Renderer::new().render(&before, 400, 400, Affine::scale(5.0) * map, &opts);
        // The two do not touch, so the brighter channel is that of the one that draws there.
        for (channel, other) in want.pixels.iter_mut().zip(&copy.pixels) {
            *channel = (*channel).max(*other);
        }
        assert_same_picture(&draw(&copied, 5.0, 400), &want, &format!("{art:?}, copied"));

        let listed: Vec<_> = placed.into_iter().chain([hard_shadow()]).collect();
        let shadowed = draw(&grouped(art_doc(art, &[listed]), &offset), 5.0, 400);
        assert_same_picture(&shadowed, &draw(&grouped(copied, &[hard_shadow()]), 5.0, 400), &format!("{art:?}, with a shadow"));
        let green = shadowed.pixels.chunks(4).filter(|p| p[0] < 5 && p[1] > 250 && p[2] < 5).count();
        assert!(green > 0, "{art:?}: the shadow is drawn");
    }
}

/// The art of a brush on a stroke in a symbol is measured in the place that a Transform effect after a
/// Rasterize effect gives the image it is in, in a group that offsets paths: twice as large, and twice as
/// far from the center of the art, with a Transform effect that makes the image twice as large.
#[test]
fn brush_art_in_the_image_of_a_symbol_is_measured_in_its_place_in_a_group_that_offsets_paths() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let brushed = |fx: Vec<(&str, Value)>, offset: f64| {
        let mut d = art_doc(Art::Symbol, &[fx]);
        let stamp = (*filled_box(&mut d, (4.0, 4.0), Color::rgb(1.0, 0.0, 0.0))).clone();
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art: stamp, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Stamp".into());
        let outline = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        d.symbols[0].art = Arc::new(Node::path(d.alloc_id(), outline, look));
        grouped(d, &[("path.offsetPath", json!({"offset": offset}))])
    };
    let measured = |d: &Document| crate::fx::brush_art_bounds(&d.symbol_boxes(), &first(d)).unwrap();
    // The offset takes the outline after the art is enlarged.
    let before = measured(&brushed(vec![("distort.transform", json!({"moveH": 0})), white_raster()], 0.85));
    // The symbol draws the outline at twice its size from (10, 10) with the stroke at its own weight, so half
    // of a 4 × 4 pt copy of the brush art lies past the offset outline. The image adds 1 pt and the rest of
    // a pixel at most.
    let art = Rect::new(10.0, 10.0, 30.0, 30.0).inflate(0.85 + 2.0, 0.85 + 2.0);
    let held = before.inflate(1e-3, 1e-3).contains_rect(art) && art.inflate(2.0, 2.0).contains_rect(before);
    assert!(held, "{before:?} holds the brush art in {art:?}");
    let larger = ("distort.transform", json!({"scaleH": 200, "scaleV": 200, "strokes": false}));
    let b = measured(&brushed(vec![white_raster(), larger], 1.7));
    let map = Affine::translate((20.0, 20.0)) * Affine::scale(2.0) * Affine::translate((-20.0, -20.0));
    let at = map.transform_rect_bbox(before);
    let off = [b.x0 - at.x0, b.y0 - at.y0, b.x1 - at.x1, b.y1 - at.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
    assert!(off < 1e-3, "{b:?}, not {at:?}");
}

/// A stroke's own Feather, Inner Glow and Rasterize with Create Clipping Mask cut to the outline of
/// the stroke when a Transform effect moves it, in the stroke's list or the object's: the canvas draws
/// what it does without the Transform effect, moved.
#[test]
fn a_moved_strokes_own_effects_cut_to_the_outline_of_the_stroke() {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let raster = ("rasterize", hard(json!({"background": "transparent"})));
    let glow = json!({"color": "#0000ff", "mode": "normal", "opacity": 100, "blur": 1, "source": "center"});
    let cases = [
        vec![("rasterize", hard(json!({"background": "transparent", "clippingMask": true})))],
        vec![raster.clone(), ("stylize.feather", json!({"radius": 1}))],
        vec![raster, ("stylize.innerGlow", glow)],
    ];
    let transform = ("distort.transform", json!({"moveH": 6}));
    for fx in cases {
        let what = fx.last().map(|(id, _)| *id);
        let want = Renderer::new().render(&on_item(stroked(&fx), &[]), 400, 400, Affine::scale(10.0) * Affine::translate((6.0, 0.0)), &opts);
        // On the left side of the rectangle, outside its path: half of the stroke lies there.
        assert!(pixel(&want, 155, 180)[3] > 0, "{what:?}");
        let listed: Vec<_> = fx.iter().cloned().chain([transform.clone()]).collect();
        for (whose, d) in [("its own", on_item(stroked(&listed), &[])), ("the object's", on_item(stroked(&fx), std::slice::from_ref(&transform)))] {
            let drawn = draw(&d, 10.0, 400);
            let off = drawn.pixels.iter().zip(&want.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
            assert_eq!(off, 0, "{what:?}, {whose}");
        }
    }
}

/// The moved image of a brushed stroke's own Rasterize with Create Clipping Mask is cut to the outline
/// of the brush art, here 6 pt wide because the 2 pt stroke scales the 3 pt nib. The mask clears the
/// white padding outside the brush outline.
#[test]
fn a_moved_brushed_strokes_clipped_image_holds_its_brush_art() {
    let raster = ("rasterize", hard(json!({"background": "white", "clippingMask": true, "addAround": 3})));
    let mut d = on_item(stroked(&[raster, ("distort.transform", json!({"moveH": 6}))]), &[]);
    set_nib(&mut d, 3.0);
    let l = d.layers[0].id;
    Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let drawn = draw(&d, 10.0, 400);
    // The left side of the path is moved to x 16: the brush art starts at 13 and the plain stroke at 15.
    assert!(pixel(&drawn, 140, 180)[3] > 200, "the brush art past the plain stroke");
    assert_eq!(pixel(&drawn, 115, 180)[3], 0, "inside the image padding past the brush art");
}

/// The image of an inside or outside stroke's own Rasterize with Create Clipping Mask is cut to the side
/// of the path that the stroke paints, in place and moved by a Transform effect: its white background
/// doesn't show on the other side.
#[test]
fn an_aligned_strokes_clipped_image_stays_on_its_side() {
    let raster = ("rasterize", hard(json!({"background": "white", "clippingMask": true})));
    for (align, painted, clear) in [(vectorcraft_doc::StrokeAlign::Outside, 90, 110), (vectorcraft_doc::StrokeAlign::Inside, 110, 90)] {
        for moved in [false, true] {
            let fx = [raster.clone(), ("distort.transform", json!({"moveH": 6}))];
            let mut d = on_item(stroked(&fx[..1 + usize::from(moved)]), &[]);
            let l = d.layers[0].id;
            Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.stroke_mut().unwrap().align = align;
            let drawn = draw(&d, 10.0, 400);
            // The left side of the path is at x 10, and the stroke is 2 pt wide on one side of it.
            let right = if moved { 60 } else { 0 };
            assert!(pixel(&drawn, painted + right, 180)[3] > 200, "{align:?} moved {moved}: the stroke");
            assert_eq!(pixel(&drawn, clear + right, 180)[3], 0, "{align:?} moved {moved}: the other side of the path");
        }
    }
}

/// A stroke's own Rasterize with Create Clipping Mask, Feather and Inner Glow keep its arrowhead, in
/// place and moved by a Transform effect.
#[test]
fn a_clipped_strokes_arrowhead_stays_in_its_image() {
    let raster = ("rasterize", hard(json!({"background": "transparent", "clippingMask": true})));
    let feather = ("stylize.feather", json!({"radius": 0.5}));
    let glow = ("stylize.innerGlow", json!({"color": "#00ff00", "mode": "normal", "opacity": 100, "blur": 1, "source": "edge"}));
    for effect in [raster, feather, glow] {
        for moved in [false, true] {
            let fx = [effect.clone(), ("distort.transform", json!({"moveH": 5}))];
            let mut d = on_item(doc(shapes::line((10.0, 20.0).into(), (30.0, 20.0).into()), &fx[..1 + usize::from(moved)], 72.0), &[]);
            let l = d.layers[0].id;
            let mut stroke = StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0);
            stroke.end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
            stroke.arrow_align = vectorcraft_doc::ArrowAlign::Tip;
            let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
            stroke.effects = n.appearance.items[0].effects().to_vec();
            n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            let drawn = draw(&d, 10.0, 400);
            // The head reaches from x 22 to its tip at x 30, 4 pt to either side at its back.
            let right = if moved { 50 } else { 0 };
            for y in [180, 200, 220] {
                assert!(pixel(&drawn, 238 + right, y)[3] > 100, "{} moved {moved}, y {y}: {:?}", effect.0, pixel(&drawn, 238 + right, y));
            }
        }
    }
}

/// The pixel grid of the image that a stroke's own Rasterize with Create Clipping Mask makes turns with
/// a Transform effect, in the stroke's list or the object's: inside the turned stroke, whose gradient
/// shows the pixels, the canvas draws what it does without the clipping mask.
#[test]
fn a_transform_turns_the_pixel_grid_of_a_strokes_clipped_image() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let graded = |fx: &[(&str, Value)]| {
        let mut d = stroked(fx);
        let l = d.layers[0].id;
        let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.stroke_mut().unwrap().paint = ramp;
        d
    };
    let raster = |clip: bool| ("rasterize", hard(json!({"background": "transparent", "clippingMask": clip})));
    let turn = || ("distort.transform", json!({"rotate": 30}));
    let center = Affine::translate((20.0, 18.0));
    let back = (Affine::scale(10.0) * center * Affine::rotate(-30f64.to_radians()) * center.inverse()).inverse();
    // Inside the stroke of 2 pt along the rectangle, a margin away from its edges.
    let in_stroke = |x: usize, y: usize| {
        let p = back * Point::new(x as f64 + 0.5, y as f64 + 0.5);
        Rect::new(9.4, 9.4, 30.6, 26.6).contains(p) && !Rect::new(10.6, 10.6, 29.4, 25.4).contains(p)
    };
    for own in [true, false] {
        let drawn = |clip: bool| {
            let d = if own { on_item(graded(&[raster(clip), turn()]), &[]) } else { on_item(graded(&[raster(clip)]), &[turn()]) };
            draw(&d, 10.0, 400)
        };
        let (clipped, whole) = (drawn(true), drawn(false));
        let (mut seen, mut off) = (0, 0);
        for (x, y) in (0..400).flat_map(|y| (0..400).map(move |x| (x, y))).filter(|(x, y)| in_stroke(*x, *y)) {
            let (a, b) = (pixel(&clipped, x, y), pixel(&whole, x, y));
            seen += usize::from(b[3] == 255);
            off += usize::from(a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > 2));
        }
        assert!(seen > 5000, "the stroke's own list {own}: {seen} pixels of the stroke");
        assert_eq!(off, 0, "the stroke's own list {own}");
    }
}

/// The bounds kept for a path with a brushed stroke follow the brush art: a symbol in the brush that
/// grows is in the image that the path's or the stroke's Rasterize effect makes in the next frame. A
/// frame with nothing changed measures nothing.
#[test]
fn kept_bounds_of_a_brushed_path_follow_a_symbol_in_its_brush() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{NodeKind, Symbol};

    let square = |d: &mut Document, half: f64| {
        let art = shapes::rectangle(craft_geom::Rect::new(-half, -half, half, half));
        Arc::new(Node::path(d.alloc_id(), art, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
    };
    let raster = || Effect { id: "rasterize".into(), params: hard(json!({"background": "transparent"})), visible: true };
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true };
    for (own, on_object) in [(vec![raster()], vec![moved]), (vec![], vec![raster()])] {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 72.0;
        let small = square(&mut d, 2.0);
        d.symbols.push(Symbol { dynamic: false, name: "Stamp".into(), art: small });
        let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Stamp".into(), xf: Affine::IDENTITY });
        let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind }]);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let st = ap.stroke_mut().unwrap();
        st.brush = Some("Stamps".into());
        st.effects = own;
        let mut n = Node::path(d.alloc_id(), shapes::line((30.0, 50.0).into(), (50.0, 50.0).into()), ap);
        n.appearance.effects = on_object.clone();
        d.insert(Some(d.layers[0].id), 0, n).unwrap();

        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let mut grown = d.clone();
        grown.symbols[0].art = square(&mut grown, 35.0);
        let (measured, warm) = super::widelayer::with_bounds_kept(|| {
            let mut renderer = Renderer::new();
            renderer.threads = 1;
            let mut measured = vec![];
            let mut frame = |d: &Document| {
                let drawn = renderer.render(d, 100, 100, Affine::IDENTITY, &opts);
                measured.push(renderer.brushes.measured);
                drawn
            };
            frame(&d);
            frame(&d);
            let warm = frame(&grown);
            (measured, warm)
        });
        let what = &on_object[0].id;
        assert_eq!(measured, [1, 1, 2], "{what}");
        // The line's brush art reaches 24 pt from it at most without the symbol.
        assert!(pixel(&warm, 45, 20)[3] > 200, "{what}");
        assert!(warm.pixels == Renderer::new().render(&grown, 100, 100, Affine::IDENTITY, &opts).pixels, "{what}");
    }
}

/// The pieces and Rasterize bounds of a scatter brush follow the natural size of its inline graphic.
#[test]
fn kept_brush_art_follows_the_natural_size_of_its_inline_graphic() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{InlineArt, NodeKind, SYMBOL_SIZES, Symbol, TextObject, TextRun};

    let _fonts = super::fontchange::fonts_steady();
    let mut d = Document::new(120.0, 100.0);
    d.raster_effects_ppi = 72.0;
    let square = shapes::rectangle(craft_geom::Rect::new(-10.0, -10.0, 10.0, 10.0));
    let symbol = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Bar".into(), art: Arc::new(symbol) });
    let style = CharStyle { size: 20.0, ..Default::default() };
    let mut text = TextObject::point(Point::ZERO, "", style.clone());
    text.runs = vec![TextRun::inline(InlineArt::new("Bar"), style)];
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let kind = BrushKind::Scatter(Scatter { art, spacing: (150.0, 150.0), ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Bars".into(), kind }]);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let st = ap.stroke_mut().unwrap();
    st.brush = Some("Bars".into());
    st.effects = vec![Effect { id: "rasterize".into(), params: hard(json!({"background": "transparent"})), visible: true }];
    let n = Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), ap);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut wider = d.clone();
    wider.unknown.insert(SYMBOL_SIZES.into(), json!({"Bar": [40.0, 20.0]}));

    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let draw = |r: &mut Renderer, doc| r.render(doc, 120, 100, Affine::IDENTITY, &opts).pixels;
    let (remade, remeasured, before, after, fresh) = super::widelayer::with_bounds_kept(|| {
        let mut r = Renderer::new();
        r.threads = 1;
        let before = draw(&mut r, &d);
        let (made, measured) = (r.brushes.made, r.brushes.measured);
        let after = draw(&mut r, &wider);
        let fresh = draw(&mut Renderer::new(), &wider);
        (r.brushes.made > made, r.brushes.measured > measured, before, after, fresh)
    });
    assert!(remade, "the pieces are spaced again");
    assert!(remeasured, "the brush area is measured again");
    assert!(before != after, "the spacing changes the picture");
    assert!(after == fresh, "as a new renderer draws it");
}

/// Rasterize listed after the Transform effect of a fill makes its image of the turned fill, on a grid
/// that is not turned: the canvas draws what the fill of a turned path does.
#[test]
fn a_fills_own_rasterize_after_its_transform_makes_the_image_of_the_moved_fill() {
    let turned = triangle().transformed(Affine::rotate_about(-30f64.to_radians(), Point::new(20.0, 20.0)));
    let want = on_item(doc(turned, &[white_raster()], 72.0), &[]);
    let listed = on_item(doc(triangle(), &[("distort.transform", json!({"rotate": 30})), white_raster()], 72.0), &[]);
    assert_same_picture(&draw(&listed, 10.0, 400), &draw(&want, 10.0, 400), "a turned fill");
}

/// The copies that a Transform effect after a fill's own Rasterize effect makes share the one image
/// that effect makes, and are drawn and measured as those of the object's own list are.
#[test]
fn copies_of_a_fills_own_image_share_it() {
    let fx = [white_raster(), ("distort.transform", json!({"rotate": 20, "moveH": 30, "copies": 2}))];
    let (listed, want) = (on_item(doc(triangle(), &fx, 72.0), &[]), doc(triangle(), &fx, 72.0));
    let drawn = || crate::fx::RASTERIZED.with(std::cell::Cell::get);
    let before = drawn();
    let r = draw(&listed, 4.0, 400);
    assert_eq!(drawn() - before, 1, "one image for the three placements");
    assert_same_picture(&r, &draw(&want, 4.0, 400), "copies");
    assert_same_boxes((&listed, &first(&listed)), (&want, &first(&want)), "copies");
}

/// Checks that each of two objects in its document is drawn, painted and measured with Use Preview
/// Bounds over the same box.
fn assert_same_boxes((a, n): (&Document, &Node), (b, g): (&Document, &Node), what: &str) {
    let boxes = [
        (crate::drawn_bounds(a, n), crate::drawn_bounds(b, g)),
        (crate::painted_bounds(a, n), crate::painted_bounds(b, g)),
        (crate::effects::preview::bounds_of(a, &[n.id], true), crate::effects::preview::bounds_of(b, &[g.id], true)),
    ];
    for (a, b) in boxes {
        let (a, b) = (a.unwrap(), b.unwrap());
        let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().filter(|d| d.abs() > 1e-6).count();
        assert_eq!(off, 0, "{what}: {a:?} {b:?}");
    }
}

/// Params of a Transform effect that no command sets, such as `imagesAround` and `movesArt` in a file,
/// change neither what the canvas draws nor the bounds of an object whose own Rasterize effect, or that
/// of its fill or stroke, has its image turned.
#[test]
fn params_in_a_file_do_not_change_a_turned_image() {
    let turn = |params: &Value| {
        let mut turn = json!({"rotate": 30});
        turn.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
        ("distort.transform", turn)
    };
    // The object with the effect on its fill, on its stroke or on itself, and `params` in its Transform
    // effects, the last of which is hidden.
    let object = |on: &str, params: &Value| {
        let fx = [white_raster(), turn(params)];
        let mut d = match on {
            "fill" => on_item(doc(triangle(), &fx, 72.0), &[turn(params)]),
            "stroke" => on_item(stroked(&fx), &[turn(params)]),
            _ => doc(triangle(), &[white_raster(), turn(params), hard_shadow(), turn(params), turn(params)], 72.0),
        };
        let l = d.layers[0].id;
        Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.effects.last_mut().unwrap().visible = false;
        d
    };
    let params = [
        json!({"imagesAround": [0, 0]}),
        json!({"imagesAround": [u64::MAX, u64::MAX]}),
        json!({"imagesAround": "0"}),
        json!({"movesArt": true}),
        json!({"movesArt": true, "imagesAround": [1, 9]}),
    ];
    for on in ["fill", "stroke", "object"] {
        let want = object(on, &json!({}));
        let picture = draw(&want, 10.0, 400);
        for p in &params {
            let (d, what) = (object(on, p), format!("{on} {p}"));
            assert_same_picture(&draw(&d, 10.0, 400), &picture, &what);
            assert_same_boxes((&d, &first(&d)), (&want, &first(&want)), &what);
        }
    }
}

/// The image of one fill turns alone, above the fill under it, and the object's raster effects paint
/// around both: the canvas draws, and the bounds take in, what a group of a path for each fill does.
#[test]
fn the_image_of_one_fill_moves_over_the_other() {
    let turned = [white_raster(), ("distort.transform", json!({"rotate": 30}))];
    for around in [vec![], vec![hard_shadow()], vec![("blur.gaussian", json!({"radius": 1})), hard_shadow()]] {
        let blue = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        let mut listed = on_item(doc(triangle(), &turned, 72.0), &around);
        let l = listed.layers[0].id;
        Arc::make_mut(&mut listed.children_mut(Some(l)).unwrap()[0]).appearance.items.insert(0, blue.clone());
        // The same two fills on paths of their own.
        let mut want = grouped(doc(triangle(), &turned, 72.0), &around);
        let below = Node::path(want.alloc_id(), triangle(), Appearance { items: vec![blue], ..Default::default() });
        let l = want.layers[0].id;
        Arc::make_mut(&mut want.children_mut(Some(l)).unwrap()[0]).children_mut().unwrap().insert(0, Arc::new(below));
        let what = format!("{around:?}");
        assert_same_picture(&draw(&listed, 4.0, 400), &draw(&want, 4.0, 400), &what);
        assert_same_boxes((&listed, &first(&listed)), (&want, &first(&want)), &what);
    }
}

/// An object's Inner Glow and Create Clipping Mask follow the edges of the image on white that one of
/// its two fills places, as they do with one fill.
#[test]
fn effects_around_two_fills_follow_a_placed_image_on_white() {
    let glow = ("stylize.innerGlow", json!({"mode": "normal", "opacity": 100, "blur": 2, "color": "#0000ff", "source": "edge"}));
    let two = |own: (&str, Value)| {
        // The image over 38..62 × 8..32 pt, of a triangle whose long side runs from 60, 10 to 40, 30.
        let image = [("rasterize", hard(json!({"background": "white", "addAround": 2}))), ("distort.transform", json!({"moveH": 30}))];
        let mut d = on_item(doc(triangle(), &image, 72.0), &[own]);
        let l = d.layers[0].id;
        let green = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
        Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.items.insert(0, green);
        d
    };
    let r = draw(&two(glow), 10.0, 700);
    let (edge, inside) = (pixel(&r, 618, 280), pixel(&r, 560, 260));
    assert!(edge[3] == 255 && edge[0] < 200, "the right edge of the image glows: {edge:?}");
    assert!(inside[3] == 255 && inside[0] >= 250, "white, away from the edges: {inside:?}");
    let d = two(("rasterize", hard(json!({"background": "transparent", "clippingMask": true}))));
    let b = crate::effects::preview::bounds_of(&d, &[first(&d).id], true).unwrap();
    assert!(b.x1 > 61.0 && b.y1 > 31.0, "the mask leaves the white around the art: {b:?}");
}

/// The outline an object's effects follow around two fills, one with a moved image on white, keeps the
/// Offset Path of the other fill when the object also has a Transform effect.
#[test]
fn effects_around_two_fills_keep_the_offset_of_the_plain_fill() {
    let image = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"moveH": 60}))];
    let mask = ("rasterize", hard(json!({"background": "transparent", "clippingMask": true})));
    let mut d = on_item(doc(shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), &image, 72.0), &[("distort.transform", json!({"moveH": 5})), mask]);
    let l = d.layers[0].id;
    let mut green = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
    green.effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true });
    Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.items.insert(0, green);
    let r = draw(&d, 10.0, 1200);
    // The fill moved by 5 pt covers 25..45 × 20..40 pt, and its offset 10 pt more on each side.
    let ring = pixel(&r, 200, 300);
    assert!(ring[3] == 255 && ring[1] >= 250 && ring[0] <= 5, "the offset ring of the plain fill: {ring:?}");
}

/// Use Preview Bounds measures a stroke as wide as it is in the image that a Transform effect after
/// Rasterize makes smaller, for the stroke's own effects and for the object's. An uneven scale is measured at
/// the stroke's widest part.
#[test]
fn preview_bounds_shrink_a_stroke_with_its_image() {
    let raster = || ("rasterize", hard(json!({"background": "transparent"})));
    let shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 0, "y": 0, "blur": 0, "color": "#00ff00"}));
    // The 2 pt stroke around 10..30 × 10..26 pt covers 9..31 × 9..27 pt.
    // At 50% by 25%, the image is 5.5 pt to each side of the center and 2.25 pt above and below it. Its
    // stroke is 1 pt wide at the left and right and 0.5 pt at the top and bottom, measured as 1 pt there.
    for (scale, want) in [((50, 50), Rect::new(14.5, 13.5, 25.5, 22.5)), ((50, 25), Rect::new(14.5, 15.5, 25.5, 20.5))] {
        let shrink = || ("distort.transform", json!({"scaleH": scale.0, "scaleV": scale.1}));
        let cases = [
            ("the stroke's effects", on_item(stroked(&[raster(), shrink()]), &[])),
            ("the object's Transform", on_item(stroked(&[raster()]), &[shrink()])),
            ("the object's effects", stroked(&[raster(), shrink()])),
            ("a later shadow", stroked(&[raster(), shrink(), shadow()])),
        ];
        for (what, d) in cases {
            let b = crate::effects::preview::bounds_of(&d, &[first(&d).id], true).unwrap();
            // The stroke at its full width would reach 0.5 pt further.
            let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().filter(|d| d.abs() > 0.2).count();
            assert_eq!(off, 0, "{what}, {scale:?}: {b:?}, not {want:?}");
        }
    }
    // A guide paints nothing, so it has no such art.
    let mut d = stroked(&[raster(), ("distort.transform", json!({"scaleH": 50, "scaleV": 50}))]);
    let l = d.layers[0].id;
    if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).kind {
        *guide = true;
    }
    let art = |n: &Node| crate::effects::preview::drawn_own_art(&d.symbol_boxes(), n);
    let mut path = first(&d);
    assert!(art(&path).is_none());
    if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut path.kind {
        *guide = false;
    }
    assert!(art(&path).is_some());
}

/// Use Preview Bounds measures the strokes of type in an image that a Transform effect makes half as large at
/// half their width: a stroke of the type, of its characters and of its frame. Without Rasterize, the
/// Transform effect leaves them at their full width.
#[test]
fn preview_bounds_shrink_the_strokes_of_type_with_its_image() {
    use vectorcraft_doc::{LineJoin, TextKind, TextObject};

    let round = || {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        ap.stroke_mut().unwrap().join = LineJoin::Round;
        ap
    };
    let fill = || CharStyle { size: 40.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..Default::default() };
    let point = |style| Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 90.0), "HH", style))));
    let mut row = point(fill());
    row.appearance = round().into();
    let characters = point(CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 20.0, stroke_join: LineJoin::Round, ..fill() });
    let mut frame = point(fill());
    if let NodeKind::Text(t) = &mut frame.kind {
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(40.0, 40.0, 140.0, 100.0)) };
        t.type_path_paint = Some(Box::new(round()));
    }
    let width = |n: &Node, fx: &[(&str, Value)]| {
        let mut d = Document::new(200.0, 200.0);
        d.raster_effects_ppi = 72.0;
        let mut n = n.clone();
        n.id = d.alloc_id();
        n.appearance.effects = fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
        let (id, l) = (n.id, d.layers[0].id);
        d.insert(Some(l), 0, n).unwrap();
        crate::effects::preview::bounds_of(&d, &[id], true).unwrap().width()
    };
    let raster = || ("rasterize", hard(json!({"background": "transparent"})));
    let shrink = || ("distort.transform", json!({"scaleH": 50, "scaleV": 50}));
    for (what, n) in [("the type's stroke", row), ("a character stroke", characters), ("the frame's stroke", frame)] {
        let narrower = width(&n, &[shrink()]) - width(&n, &[raster(), shrink()]);
        // A 20 pt stroke reaches 10 pt past each side, and 5 pt in the smaller image. The image can be a
        // few points wider than the letters.
        assert!((4.0..10.5).contains(&narrower), "{what}: {narrower}");
    }
}

/// Use Preview Bounds measures the strokes in a symbol's art as wide as they are in the image of an instance
/// that a Transform effect makes smaller, for art in the symbol and for an instance nested in it.
#[test]
fn preview_bounds_shrink_the_strokes_of_a_symbol_with_its_image() {
    use vectorcraft_doc::Symbol;

    let raster = ("rasterize", hard(json!({"background": "transparent"})));
    let shrink = ("distort.transform", json!({"scaleH": 50, "scaleV": 50}));
    // The 2 pt stroke around 10..30 × 10..26 pt is 1 pt wide in the image at half the size.
    let want = Rect::new(14.5, 13.5, 25.5, 22.5);
    for nested in [false, true] {
        let mut d = stroked(&[raster.clone(), shrink.clone()]);
        let effects = std::mem::take(&mut first_mut(&mut d).appearance.effects);
        let instance = |symbol: &str| NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY };
        let mut symbol = "Mark";
        let art = Arc::new(first(&d));
        d.symbols.push(Symbol { dynamic: false, name: symbol.into(), art });
        if nested {
            let inner = Arc::new(Node::new(d.alloc_id(), instance(symbol)));
            let art = Arc::new(Node::group(d.alloc_id(), vec![inner]));
            symbol = "Outer";
            d.symbols.push(Symbol { dynamic: false, name: symbol.into(), art });
        }
        let mut n = Node::new(d.alloc_id(), instance(symbol));
        n.appearance.effects = effects;
        let (id, l) = (n.id, d.layers[0].id);
        d.insert(Some(l), 0, n).unwrap();
        let b = crate::effects::preview::bounds_of(&d, &[id], true).unwrap();
        // The stroke at its full width would reach 0.5 pt further.
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().filter(|d| d.abs() > 0.2).count();
        assert_eq!(off, 0, "nested {nested}: {b:?}, not {want:?}");
    }
}

/// The images in the art of an inline graphic count those around its type, the type's own or those of a
/// symbol instance that shows it. Eight images around the type leave room for one more: a Transform
/// effect turns the white image in the graphic. With nine, it turns the art, and the image is upright.
#[test]
fn an_image_in_an_inline_graphic_counts_the_images_around_its_type() {
    use vectorcraft_doc::{InlineArt, NodeKind, Symbol, TextObject, TextRun};

    let list = |fx: &[(&str, Value)]| -> Vec<Effect> {
        fx.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect()
    };
    let around = || [("rasterize", hard(json!({"background": "transparent"}))), ("distort.transform", json!({"moveH": 1}))];
    let inside = [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"rotate": 45}))];
    for in_instance in [false, true] {
        for (images, upright) in [(8, false), (9, true)] {
            let mut d = Document::new(200.0, 200.0);
            d.raster_effects_ppi = 72.0;
            let square = shapes::rectangle(craft_geom::Rect::new(-10.0, -10.0, 10.0, 10.0));
            let mut mark = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            mark.appearance.effects = list(&inside);
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(mark) });
            let style = CharStyle { size: 60.0, ..Default::default() };
            let mut text = TextObject::point(Point::new(60.0, 130.0), "", style.clone());
            text.runs = vec![TextRun::inline(InlineArt::new("Mark"), style)];
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            if in_instance {
                d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(n) });
                n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::IDENTITY });
            }
            let pairs: Vec<_> = std::iter::repeat_with(around).take(images).flatten().collect();
            n.appearance.effects = list(&pairs);
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            d.resolve_inline_art();

            let shown = if in_instance { &d.symbols[1].art } else { &d.layers[0].children().unwrap()[0] };
            let NodeKind::Text(text) = &shown.kind else { panic!("type") };
            let geom = crate::text_geom::text_geom(text);
            let [graphic] = &geom.inlines[..] else { panic!("one inline graphic") };
            let placed = d.inline_placement("Mark", text.xf * graphic.xf).xf;
            // The center of the graphic, and half the side of its square.
            let (center, half) = (placed * Point::ZERO + Vec2::new(images as f64, 0.0), 10.0 * placed.determinant().abs().sqrt());
            assert!(half > 10.0, "the graphic is large enough to tell the two apart: {half}");
            let r = draw(&d, 1.0, 200);
            let alpha = |p: Point| pixel(&r, p.x as usize, p.y as usize)[3];
            let what = format!("{images} images around, in an instance: {in_instance}");
            assert_eq!(alpha(center), 255, "{what}: the art is drawn");
            // In the corner of the upright image, past the edge of the turned one.
            let corner = alpha(center + Vec2::new(0.9 * half, 0.9 * half));
            assert_eq!(corner, if upright { 255 } else { 0 }, "{what}");
        }
    }
}

/// The images in the file of a placed document count those around the symbol instance that shows the placed
/// document, on screen and drawn exactly. Eight images around it leave room for one more: a Transform effect
/// turns the white image in the file. With nine, it turns the art, and the image is upright.
#[test]
fn an_image_in_a_placed_file_counts_the_images_around_the_placed_document() {
    use vectorcraft_doc::{LinkInfo, NodeKind, PlacedDocument, Symbol};

    let effect = |(id, params): (&str, Value)| Effect { id: id.into(), params, visible: true };
    let around = || [("rasterize", hard(json!({"background": "transparent"}))), ("distort.transform", json!({"moveH": 1}))];
    let inside = || [("rasterize", hard(json!({"background": "white"}))), ("distort.transform", json!({"rotate": 45}))];
    for (images, upright) in [(8_u32, false), (9, true)] {
        let mut file = Document::new(60.0, 60.0);
        file.raster_effects_ppi = 72.0;
        let square = shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 40.0, 40.0));
        let mut mark = Node::path(file.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        mark.appearance.effects = inside().map(effect).to_vec();
        let art = Node::group(file.alloc_id(), vec![Arc::new(mark)]);
        let placed = PlacedDocument {
            link: LinkInfo::new("images-around.vectorcraft"),
            key: format!("images-around-{images}"),
            bounding: false,
            page_box: Default::default(),
            width: 60.0,
            height: 60.0,
            xf: Affine::translate((70.0, 70.0)),
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (file, art, craft_geom::Rect::new(0.0, 0.0, 60.0, 60.0)));

        let mut d = Document::new(200.0, 200.0);
        d.raster_effects_ppi = 72.0;
        d.images.insert(placed.key.clone(), blob);
        let shown = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(shown) });
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::IDENTITY });
        n.appearance.effects = (0..images).flat_map(|_| around()).map(effect).collect();
        d.insert(Some(d.layers[0].id), 0, n).unwrap();

        // The center of the square, and a corner of the upright image, past the edge of the turned one.
        let center = Point::new(100.0 + f64::from(images), 100.0);
        let corner = center + Vec2::new(9.0, 9.0);
        for progressive_placed in [false, true] {
            let opts = RenderOptions { background: None, artboards: false, progressive_placed, ..Default::default() };
            let r = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts);
            let what = format!("{images} images around, bitmaps on screen: {progressive_placed}");
            let alpha = |p: Point| pixel(&r, p.x as usize, p.y as usize)[3];
            assert_eq!([alpha(center), alpha(corner)], [255, if upright { 255 } else { 0 }], "{what}");
        }
    }
}

/// A Transform effect after Rasterize turns the image of type in the art of a symbol instance with a
/// raster effect, as it does in a group with that effect.
#[test]
fn the_turned_image_of_type_in_an_instance_with_a_raster_effect_stays_turned() {
    let (id, params) = hard_shadow();
    let turned = art_doc(Art::Type, &[vec![white_raster(), ("distort.transform", json!({"rotate": 30}))]]);
    let mut d = in_symbol(&turned);
    first_mut(&mut d).appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    let want = grouped(turned, &[hard_shadow()]);
    assert_same_picture(&draw(&d, 4.0, 300), &draw(&want, 4.0, 300), "a shadow");
}

/// Type with Rasterize and then Transform in a blend with Knockout Group off, a repeat or an Intertwine
/// group with a Drop Shadow, or with Invert Colors and a Drop Shadow, is drawn as in a group with those
/// effects around the object without them: the white image is turned, so the lower left corner of the box
/// of the turned letter stays empty. The image is as tall as the line of type, so it covers the upper left
/// corner. The blend with the default Knockout Group is a regression check: the canvas
/// draws its steps live.
#[test]
fn the_turned_image_of_type_in_a_live_object_with_a_raster_effect_stays_turned() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Knockout, NodeKind, RepeatSpec};

    let turn = || ("distort.transform", json!({"rotate": 45}));
    let bare = art_doc(Art::Type, &[vec![turn()]]);
    let b = crate::drawn_bounds(&bare, &first(&bare)).unwrap();
    let typed = art_doc(Art::Type, &[vec![("rasterize", hard(json!({"background": "white"}))), turn()]]);
    let mut letter = first(&typed);
    let NodeKind::Text(t) = &mut letter.kind else { panic!("type") };
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
    for what in ["a blend", "a neutral blend", "a repeat", "an Intertwine group"] {
        let mut plain = typed.clone();
        let mut at = |x: f64| {
            let mut n = letter.clone();
            n.id = plain.alloc_id();
            n.transform(Affine::translate((x, 10.0)), false);
            Arc::new(n)
        };
        let kind = match what {
            "a blend" | "a neutral blend" => {
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                NodeKind::Blend { children: vec![at(10.0), at(70.0)], spec }
            }
            "a repeat" => NodeKind::Repeat(RepeatSpec::grid(vec![at(10.0)], 20.0, 20.0)),
            _ => NodeKind::Intertwine { children: vec![at(10.0), at(70.0)] },
        };
        let mut live = Node::new(first(&typed).id, kind);
        if what == "a blend" {
            live.knockout = Knockout::Off;
        }
        *first_mut(&mut plain) = live;
        for around in [vec![hard_shadow()], vec![("addon.color.invert", json!({})), hard_shadow()]] {
            let what = format!("{what}, {}", around[0].0);
            let mut dressed = plain.clone();
            first_mut(&mut dressed).appearance.effects =
                around.iter().map(|(id, params)| Effect { id: (*id).into(), params: params.clone(), visible: true }).collect();
            let r = draw(&dressed, 4.0, 400);
            assert_same_picture(&r, &draw(&grouped(plain.clone(), &around), 4.0, 400), &what);
            // Only an upright image covers it.
            let corner = Point::new(b.x0 + 10.0 + 2.0, b.y1 + 10.0 - 2.0);
            assert_eq!(pixel(&r, (corner.x * 4.0) as usize, (corner.y * 4.0) as usize)[3], 0, "{what}: the corner is empty");
        }
    }
}

/// The image of type in the art of a symbol instance counts the images around the instance. Eight leave
/// room for one more: a Transform effect turns the white image. With nine, it turns the type, and the
/// image is upright.
#[test]
fn an_image_of_type_in_a_symbol_counts_the_images_around_its_instance() {
    let effect = |(id, params): (&str, Value)| Effect { id: id.into(), params, visible: true };
    let around = || [("rasterize", hard(json!({"background": "transparent"}))), ("distort.transform", json!({"moveH": 1}))];
    let turn = || ("distort.transform", json!({"rotate": 45}));
    let letter = art_doc(Art::Type, &[vec![turn()]]);
    let b = crate::drawn_bounds(&letter, &first(&letter)).unwrap();
    let white = ("rasterize", hard(json!({"background": "white"})));
    let typed = art_doc(Art::Type, &[vec![white, turn()]]);
    for (images, upright) in [(8_u32, false), (9, true)] {
        let mut d = in_symbol(&typed);
        first_mut(&mut d).appearance.effects = (0..images).flat_map(|_| around()).map(effect).collect();
        let r = draw(&d, 1.0, 100);
        // The bottom left corner of the box of the turned letter, which only the upright image covers. The
        // turned image reaches past the letter and covers the top left one.
        let corner = Point::new(b.x0 + f64::from(images) + 2.0, b.y1 - 2.0);
        assert!(r.pixels.chunks(4).any(|p| p[3] == 255 && p[0] > p[1]), "{images} images around: the red letter is drawn");
        assert_eq!(pixel(&r, corner.x as usize, corner.y as usize)[3], if upright { 255 } else { 0 }, "{images} images around");
    }
}

/// In a group with a Transform effect of its own, Use Preview Bounds measures a member's stroke as wide as
/// it is in the image that the member's Transform effect makes smaller, as outside the group. A stroke
/// beside it that is not rasterized counts at its full width.
#[test]
fn preview_bounds_shrink_a_group_members_stroke_with_its_image() {
    let raster = || ("rasterize", hard(json!({"background": "transparent"})));
    let shrink = || ("distort.transform", json!({"scaleH": 50, "scaleV": 50}));
    let shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 0, "y": 0, "blur": 0, "color": "#00ff00"}));
    let mut beside = on_item(stroked(&[raster(), shrink()]), &[]);
    let l = beside.layers[0].id;
    let plain = stroked(&[]).layers[0].children().unwrap()[0].appearance.items[0].clone();
    Arc::make_mut(&mut beside.children_mut(Some(l)).unwrap()[0]).appearance.items.push(plain);
    // The group moves its member 5 pt to the right. The 2 pt stroke is 1 pt wide in the smaller image.
    let small = Rect::new(19.5, 13.5, 30.5, 22.5);
    let cases = [
        ("the stroke's effects", on_item(stroked(&[raster(), shrink()]), &[]), small),
        ("the object's Transform", on_item(stroked(&[raster()]), &[shrink()]), small),
        ("the object's effects", stroked(&[raster(), shrink()]), small),
        ("a later shadow", stroked(&[raster(), shrink(), shadow()]), small),
        ("a plain stroke beside it", beside, Rect::new(14.0, 9.0, 36.0, 27.0)),
    ];
    for (what, member, want) in cases {
        let mut d = Document::new(100.0, 100.0);
        d.raster_effects_ppi = 72.0;
        d.alloc_id();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(first(&member))]);
        let id = group.id;
        group.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true }];
        let l = d.layers[0].id;
        d.insert(Some(l), 0, group).unwrap();
        let b = crate::effects::preview::bounds_of(&d, &[id], true).unwrap();
        // The stroke at its full width would reach 0.5 pt further.
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().filter(|d| d.abs() > 0.2).count();
        assert_eq!(off, 0, "{what}: {b:?}, not {want:?}");
    }
}

#[test]
fn preview_bounds_shrink_strokes_in_the_image_of_a_group_layer_or_blend() {
    let raster = ("rasterize", hard(json!({"background": "transparent"})));
    let shrink = ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "strokes": false}));
    for (what, mut d) in holder_docs(&[raster, shrink]) {
        let layer = Arc::make_mut(&mut d.layers[0]);
        let holder = if layer.appearance.effects.is_empty() { Arc::make_mut(&mut layer.children_mut().unwrap()[0]) } else { layer };
        let id = holder.id;
        for child in holder.children_mut().unwrap() {
            let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
            Arc::make_mut(child).appearance.items.push(AppearanceItem::Stroke(stroke));
        }
        let bounds = crate::effects::preview::bounds_of(&d, &[id], true).unwrap();
        // The image scales the 2 pt strokes to 1 pt.
        let want = Rect::new(19.5, 14.5, 40.5, 25.5);
        assert!(bounds.inflate(0.2, 0.2).contains_rect(want) && want.inflate(0.2, 0.2).contains_rect(bounds), "{what}: {bounds:?}");
    }
}

/// The first object of `d` with a second paint, a blue stroke of its own.
fn with_stroke(mut d: Document) -> Document {
    let l = d.layers[0].id;
    let n = Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]);
    n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0)));
    d
}

/// A Transform effect after a Rasterize effect enlarges the image of the copies that an earlier
/// Transform effect made, with the shadow each copy carries and its pixel grid, for a path, a path
/// with a fill and a stroke, type, an image and a symbol instance. The image takes in the shadows,
/// and the object is measured where the image is drawn.
#[test]
fn a_transform_after_rasterize_moves_the_image_of_copies_with_their_shadows() {
    let copies = || ("distort.transform", json!({"moveH": 40, "copies": 1}));
    let shadow = || ("stylize.dropShadow", json!({"x": 0, "y": 15, "blur": 0}));
    let larger = || ("distort.transform", json!({"scaleH": 200, "scaleV": 200}));
    type Make = fn(&[(&str, Value)]) -> Document;
    let makes: [(&str, Make); 5] = [
        ("a path", |fx| doc(triangle(), fx, 72.0)),
        ("a path with a stroke", |fx| with_stroke(doc(triangle(), fx, 72.0))),
        ("type", |fx| art_doc(Art::Type, &[fx.to_vec()])),
        ("an image", |fx| art_doc(Art::Image, &[fx.to_vec()])),
        ("a symbol instance", |fx| art_doc(Art::Symbol, &[fx.to_vec()])),
    ];
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    for (what, make) in makes {
        let before = make(&[shadow(), copies(), white_raster()]);
        let d = make(&[shadow(), copies(), white_raster(), larger()]);
        let (_, maps) = crate::rasterize_stage(&d, &first(&d)).expect(what);
        let [map] = maps[..] else { panic!("{what}: one place, {maps:?}") };
        assert!((map.as_coeffs()[0] - 2.0).abs() < 1e-9 && (map.as_coeffs()[3] - 2.0).abs() < 1e-9, "{what}: {map:?}");
        let view = Affine::translate((150.0, 100.0)) * Affine::scale(3.0);
        let want = Renderer::new().render(&before, 500, 400, view * map, &opts);
        assert_same_picture(&Renderer::new().render(&d, 500, 400, view, &opts), &want, what);
        // Each copy's shadow lies 15 pt below it, inside the image.
        let reach = |d: &Document| crate::fx::painted_reach(&d.symbol_boxes(), &first(d));
        let (art, image) = (make(&[copies()]), reach(&before).unwrap());
        let bottom = crate::drawn_bounds(&art, &first(&art)).unwrap().y1;
        assert!((14.0..19.0).contains(&(image.y1 - bottom)), "{what}: {image:?} below {bottom}");
        let at = map.transform_rect_bbox(image);
        for b in [reach(&d), crate::effects::preview::bounds_of(&d, &[first(&d).id], true)] {
            let b = b.unwrap();
            let off = [b.x0 - at.x0, b.y0 - at.y0, b.x1 - at.x1, b.y1 - at.y1].iter().filter(|d| d.abs() > 2.5).count();
            assert_eq!(off, 0, "{what}: {b:?}, not {at:?}");
        }
    }
}

/// The shadow that each copy of type, an image or a symbol instance carries counts once in the bounds:
/// the copies reach 15 pt further down than copies without a shadow do.
#[test]
fn the_shadows_that_copies_carry_count_once_in_the_bounds() {
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": 15, "blur": 0}));
    let copies = ("distort.transform", json!({"moveH": 40, "copies": 1}));
    for art in ARTS {
        let [plain, shaded] = [vec![copies.clone()], vec![shadow.clone(), copies.clone()]].map(|fx| {
            let d = art_doc(art, &[fx]);
            crate::fx::painted_reach(&d.symbol_boxes(), &first(&d)).unwrap()
        });
        // Counted twice, the shadow would reach 30 pt further.
        assert!((14.0..19.0).contains(&(shaded.y1 - plain.y1)), "{art:?}: {plain:?} {shaded:?}");
    }
}

/// The effects of a fill or stroke in the order Drop Shadow, Transform with copies, Rasterize, Transform
/// draw what the same effects of the object draw: the last Transform effect moves the image of the
/// copies with the shadow each of them carries.
#[test]
fn a_fills_or_strokes_own_transform_moves_its_image_of_copies() {
    let shadow = || ("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 0, "y": 8, "blur": 0, "color": "#00ff00"}));
    let fx = [
        shadow(),
        ("distort.transform", json!({"moveH": 30, "copies": 1})),
        ("rasterize", hard(json!({"background": "white", "addAround": 3}))),
        ("distort.transform", json!({"scaleH": 50, "scaleV": 50})),
    ];
    for (what, listed) in [("a fill", doc(triangle(), &fx, 72.0)), ("a stroke", stroked(&fx))] {
        let own = on_item(listed.clone(), &[]);
        assert_same_picture(&draw(&own, 10.0, 700), &draw(&listed, 10.0, 700), what);
        let reach = |d: &Document| crate::fx::painted_reach(&d.symbol_boxes(), &first(d)).unwrap();
        let (b, want) = (reach(&own), reach(&listed));
        let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().filter(|d| d.abs() > 1e-6).count();
        assert_eq!(off, 0, "{what}: {b:?}, not {want:?}");
    }
}

/// The plain art that selection and clicks use has the strokes of copies as wide as they are in the image
/// that a Transform effect after Rasterize makes smaller, with and without a shadow on each copy, and
/// also when that effect has Transform Patterns or Scale Strokes & Effects on. A larger copy's
/// strokes grow only when Scale Strokes & Effects is on in a Transform effect that enlarges the image.
#[test]
fn the_plain_art_of_a_smaller_image_of_copies_has_its_narrower_strokes() {
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": 5, "blur": 0}));
    let copies = ("distort.transform", json!({"moveH": 30, "copies": 1}));
    let raster = ("rasterize", hard(json!({"background": "transparent"})));
    let shrink = |strokes: bool| ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "strokes": strokes}));
    let shaded = |strokes| vec![shadow.clone(), copies.clone(), raster.clone(), shrink(strokes)];
    let plain = vec![copies.clone(), raster.clone(), shrink(false)];
    let patterns = ("distort.transform", json!({"scaleH": 50, "scaleV": 50, "patterns": true}));
    let patterns = vec![shadow.clone(), copies.clone(), raster.clone(), patterns];
    let mixed = |strokes| {
        vec![
            raster.clone(),
            ("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveH": 50, "copies": 1, "strokes": strokes})),
            ("distort.transform", json!({"scaleH": 75, "scaleV": 75, "strokes": strokes})),
        ]
    };
    let mut scales_before_rasterize = mixed(false);
    scales_before_rasterize.insert(0, ("distort.transform", json!({"moveH": 5, "strokes": true})));
    let mut moves_with_scaling = mixed(false);
    moves_with_scaling.push(("distort.transform", json!({"moveH": 5, "strokes": true})));
    let cases = [
        ("75% and 150%, with stroke scaling in a move alone", moves_with_scaling, [1.5, 2.0]),
        ("a shadow", shaded(false), [1.0, 1.0]),
        ("no shadow", plain, [1.0, 1.0]),
        ("Scale Strokes & Effects", shaded(true), [1.0, 1.0]),
        ("Transform Patterns alone", patterns, [1.0, 1.0]),
        ("75% and 150%, with stroke scaling", mixed(true), [1.5, 3.0]),
        ("75% and 150%, without stroke scaling", mixed(false), [1.5, 2.0]),
        ("75% and 150%, with stroke scaling before Rasterize", scales_before_rasterize, [1.5, 2.0]),
    ];
    for (what, fx, expected) in cases {
        let mut d = stroked(&fx);
        let l = d.layers[0].id;
        // A fill beside the stroke makes each copy an object of its own.
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
        Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance.items.insert(0, fill);
        let art = crate::effects::preview::drawn_own_art(&d.symbol_boxes(), &first(&d)).expect(what);
        let mut widths = vec![];
        art.walk(&mut |n| {
            widths.extend(n.appearance.items.iter().filter_map(|i| match i {
                AppearanceItem::Stroke(s) => Some(s.width),
                AppearanceItem::Fill(_) => None,
            }));
        });
        widths.sort_by(f64::total_cmp);
        assert_eq!(widths.len(), expected.len(), "{what}: {widths:?}");
        assert!(widths.iter().zip(expected).all(|(w, want)| (w - want).abs() < 1e-9), "{what}: {widths:?}");
    }
}

/// A stroke with a Transform effect of its own is measured by the corners it draws, as a stroke that
/// the object's Transform effect moves is: the image of a Rasterize effect gets no more room.
#[test]
fn a_stroke_with_its_own_transform_is_measured_by_the_corners_it_draws() {
    let away = Effect { id: "distort.transform".into(), params: json!({"moveH": 40}), visible: true };
    let stroked = |own: Vec<Effect>, object: Vec<Effect>| {
        let mut d = doc(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), &[], 72.0);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        stroke.effects = own;
        let l = d.layers[0].id;
        let appearance = &mut Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance;
        (appearance.items, appearance.effects) = (vec![AppearanceItem::Stroke(stroke)], object);
        crate::drawn_bounds(&d, &first(&d)).unwrap()
    };
    let (own, object) = (stroked(vec![away.clone()], vec![]), stroked(vec![], vec![away]));
    let off = [own.x0 - object.x0, own.y0 - object.y0, own.x1 - object.x1, own.y1 - object.y1].iter().filter(|d| d.abs() > 1e-6).count();
    assert_eq!(off, 0, "{own:?}, not {object:?}");
}

/// A stroke of an image with no weight draws the white of its Rasterize effect around the shape that
/// Outline Object gives it, as such a stroke of a path does, and nothing when the Rasterize effect is
/// listed before that effect.
#[test]
fn a_stroke_of_an_image_with_no_weight_draws_its_rasterize_effect() {
    let outline = || Effect { id: "path.outlineObject".into(), params: json!({}), visible: true };
    let white = || Effect { id: "rasterize".into(), params: hard(json!({"background": "white", "addAround": 4})), visible: true };
    for (row, alpha) in [(vec![outline(), white()], 255), (vec![white(), outline()], 0), (vec![outline()], 0)] {
        let mut d = art_doc(Art::Image, &[vec![]]);
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        stroke.effects = row;
        let l = d.layers[0].id;
        let appearance = &mut Arc::make_mut(&mut d.children_mut(Some(l)).unwrap()[0]).appearance;
        appearance.items = vec![AppearanceItem::Stroke(stroke)];
        // The image covers 10..30 pt.
        let r = draw(&d, 1.0, 50);
        assert_eq!((pixel(&r, 8, 20)[3], pixel(&r, 3, 20)[3]), (alpha, 0));
    }
}

/// Copies that a Transform effect after Rasterize scales to nothing leave nothing to draw or
/// measure; the original, which the effect leaves where it is, is still drawn and measured.
#[test]
fn rasterize_then_copies_scaled_to_nothing_are_left_out() {
    let raster = ("rasterize", hard(json!({"background": "white"})));
    let d = doc(triangle(), &[raster.clone(), ("distort.transform", json!({"scaleH": 0, "copies": 3}))], 72.0);
    let plain = doc(triangle(), &[raster], 72.0);
    assert!(draw(&d, 10.0, 400).pixels == draw(&plain, 10.0, 400).pixels);
    let bounds = |d: &Document| crate::drawn_bounds(d, &d.layers[0].children().unwrap()[0]);
    assert_eq!(bounds(&d), bounds(&plain));
    assert!(bounds(&d).is_some());
}
