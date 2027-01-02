//! Raster filters draw the same art the same way, whatever room it takes that nothing paints.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::text::CharStyle;
use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeId, NodeKind, TextObject};

use super::{FILTERED, filter_art, painted_box, part_with_art, without_idle};
use crate::effects::{ArtBounds, PixelSpace, RasterFx, effect_catalog, raster_effects};
use crate::fx::pixels::PIXEL_CONTENT_BUDGET;
use crate::placed_document::LayerMode;
use crate::renderer::PixelRect;
use crate::tests_fontchange::fonts_steady;
use crate::{RenderOptions, Rendered, Renderer};

/// The side of the page, in points and, at 100%, in pixels.
const SIDE: u32 = 100;

/// The square that [`square`] covers.
const SQUARE: Rect = Rect::new(25.0, 25.0, 75.0, 75.0);

/// Art with the filter it is given.
type Art<'a> = &'a dyn Fn(&Effect) -> Node;

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// Every filter that works on the pixels of an object, with its defaults.
fn filters() -> Vec<Effect> {
    let listed = effect_catalog().into_iter().filter(|e| e.raster).map(|e| effect(e.id, e.defaults));
    let filters: Vec<_> = listed.filter(|e| matches!(raster_effects(std::slice::from_ref(e)).first(), Some(RasterFx::Pixel(_)))).collect();
    assert!(filters.len() > 40, "{} filters", filters.len());
    filters
}

/// A path in three flat bands of color, which look the same wherever a raster starts, with a stroke
/// `width` wide whose miters have `limit`.
fn stroked(path: PathData, width: f64, limit: f64) -> Node {
    let bands = [(0.0, 0.3, [0.75, 0.19, 0.16]), (0.3, 0.6, [0.94, 0.75, 0.25]), (0.6, 1.0, [0.16, 0.38, 0.69])];
    let stops = bands.iter().flat_map(|(from, to, [r, g, b])| [from, to].map(|at| GradientStop::new(*at, Color::rgb(*r, *g, *b))));
    let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.collect()))));
    let mut n = Node::path(NodeId(10), path, Appearance::basic(fill, Paint::solid(Color::rgb(0.13, 0.19, 0.38)), width));
    n.appearance.stroke_mut().unwrap().miter_limit = limit;
    n
}

/// A stroked square that covers [`SQUARE`]. Every limit from 1.42 on draws its corners whole.
fn square(width: f64, limit: f64) -> Node {
    stroked(shapes::rectangle(SQUARE.inflate(-0.5 * width, -0.5 * width)), width, limit)
}

/// A stroked triangle. Every limit from 2.01 on draws its corners whole.
fn triangle(limit: f64) -> Node {
    stroked(shapes::polygon(Point::new(50.0, 55.0), 25.0, 3, 0.0), 6.0, limit)
}

/// `n` with the effects `effects`.
fn with_effects(mut n: Node, effects: &[&Effect]) -> Node {
    n.appearance.effects = effects.iter().map(|e| (*e).clone()).collect();
    n
}

/// A group of `members`, which clips to the first when `clips`.
fn group(id: u64, clips: bool, members: Vec<Node>) -> Node {
    let mut group = Node::group(NodeId(id), members.into_iter().map(Arc::new).collect());
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = clips;
    }
    group
}

/// A layer of `members`, whose Preview is on when `shown`.
fn layer(id: u64, members: Vec<Node>, shown: bool) -> Node {
    let mut layer = Node::layer(NodeId(id), "", LayerColor::Preset(0));
    if let NodeKind::Layer { children, preview, .. } = &mut layer.kind {
        *children = members.into_iter().map(Arc::new).collect();
        *preview = shown;
    }
    layer
}

/// A rectangle without paint.
fn frame(r: Rect) -> Node {
    Node::path(NodeId(11), shapes::rectangle(r), Appearance::default())
}

/// The page with `n` on it.
fn page(n: Node) -> Document {
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

/// Pictures on white, without the guides.
fn on_white() -> RenderOptions {
    RenderOptions { background: Some([255; 4]), supersample: false, skip_templates: true, ..Default::default() }
}

/// The part of a page that a picture shows: `side` pixels from the point (`from`, `from`) on, `zoom` of
/// them to a point.
#[derive(Clone, Copy, Debug)]
struct Shown {
    from: f64,
    side: u32,
    zoom: f64,
}

const WHOLE: Shown = Shown { from: 0.0, side: SIDE, zoom: 1.0 };

fn drawn(n: Node, shown: Shown) -> Rendered {
    let view = Affine::scale(shown.zoom) * Affine::translate((-shown.from, -shown.from));
    Renderer::new().render(&page(n), shown.side, shown.side, view, &on_white())
}

/// How `part` differs from the pixels of `whole` from `at` on by more than the rounding of a channel: by
/// how much at most, and in how many pixels.
fn apart(whole: &Rendered, at: (u32, u32), part: &Rendered) -> Option<String> {
    let pixels = (0..part.height).flat_map(|y| (0..part.width).map(move |x| (x, y)));
    let most = |(x, y)| {
        let (a, b) = (whole.pixel(at.0 + x, at.1 + y), part.pixel(x, y));
        a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap()
    };
    let over: Vec<u8> = pixels.map(most).filter(|d| *d > 2).collect();
    over.iter().max().map(|most| format!("up to {most} in {} pixels", over.len()))
}

/// Each of `filters` draws each of `others` as it draws `usual`.
fn assert_drawn_the_same(filters: &[Effect], shown: Shown, usual: Art, others: &[(&str, Art)]) {
    let mut found = vec![];
    for filter in filters {
        let usual = drawn(usual(filter), shown);
        assert!(usual.pixels.iter().any(|v| *v < 200), "{} shows the art", filter.id);
        for (name, other) in others {
            let apart = apart(&usual, (0, 0), &drawn(other(filter), shown));
            found.extend(apart.map(|apart| format!("{}, {name}: {apart}", filter.id)));
        }
    }
    assert!(found.is_empty(), "{shown:?}: {found:#?}");
}

/// Every filter draws each of `others` as it draws `usual`.
fn assert_same_pictures(shown: Shown, usual: Art, others: &[(&str, Art)]) {
    assert_drawn_the_same(&filters(), shown, usual, others);
}

#[test]
fn a_filter_draws_a_path_the_same_with_any_miter_limit() {
    let (part, small) = (Shown { from: 15.0, side: 60, zoom: 2.0 }, Shown { from: 0.0, side: 50, zoom: 0.5 });
    for (width, shown) in [(6.0, WHOLE), (1.0, WHOLE), (6.0, part), (6.0, small)] {
        let with = |limit: f64| move |filter: &Effect| with_effects(square(width, limit), &[filter]);
        assert_same_pictures(shown, &with(10.0), &[("limit 1.5", &with(1.5)), ("limit 4", &with(4.0)), ("limit 40", &with(40.0))]);
    }
}

#[test]
fn a_filter_on_a_group_draws_it_the_same_with_any_miter_limit() {
    let with = |limit: f64| move |filter: &Effect| with_effects(group(20, false, vec![square(6.0, limit)]), &[filter]);
    assert_same_pictures(WHOLE, &with(10.0), &[("limit 1.5", &with(1.5)), ("limit 4", &with(4.0)), ("limit 40", &with(40.0))]);
}

#[test]
fn a_filter_beside_a_shadow_draws_a_path_the_same_with_any_miter_limit() {
    let shadow = &effect("stylize.dropShadow", json!({}));
    let after = |limit: f64| move |filter: &Effect| with_effects(square(6.0, limit), &[shadow, filter]);
    let before = |limit: f64| move |filter: &Effect| with_effects(square(6.0, limit), &[filter, shadow]);
    assert_same_pictures(WHOLE, &after(10.0), &[("after it, limit 1.5", &after(1.5)), ("after it, limit 40", &after(40.0))]);
    assert_same_pictures(WHOLE, &before(10.0), &[("before it, limit 1.5", &before(1.5)), ("before it, limit 40", &before(40.0))]);
}

#[test]
fn a_filter_on_a_fill_or_a_stroke_draws_it_the_same_with_any_miter_limit() {
    let fill = |limit: f64| {
        move |filter: &Effect| {
            let mut n = square(6.0, limit);
            n.appearance.fill_mut().unwrap().effects = vec![filter.clone()];
            n
        }
    };
    assert_same_pictures(WHOLE, &fill(10.0), &[("fill, limit 1.5", &fill(1.5)), ("fill, limit 40", &fill(40.0))]);
    let stroke = |limit: f64| {
        move |filter: &Effect| {
            let mut n = square(6.0, limit);
            n.appearance.stroke_mut().unwrap().effects = vec![filter.clone()];
            n
        }
    };
    assert_same_pictures(WHOLE, &stroke(10.0), &[("stroke, limit 1.5", &stroke(1.5)), ("stroke, limit 40", &stroke(40.0))]);
}

/// The coordinates of the letter are multiples of 1/16 point.
#[test]
fn a_filter_draws_type_the_same_with_any_miter_limit() {
    let _fonts = fonts_steady();
    let with = |limit: f64| {
        move |filter: &Effect| {
            let style = CharStyle { size: 62.5, fill: Paint::solid(Color::rgb(0.75, 0.19, 0.16)), ..Default::default() };
            let mut n = Node::new(NodeId(10), NodeKind::Text(Box::new(TextObject::point(Point::new(25.0, 75.0), "M", style))));
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.13, 0.19, 0.38)), 4.0).into();
            n.appearance.stroke_mut().unwrap().miter_limit = limit;
            with_effects(n, &[filter])
        }
    };
    assert_same_pictures(WHOLE, &with(10.0), &[("limit 20", &with(20.0)), ("limit 40", &with(40.0))]);
}

/// The copy lies off the page.
#[test]
fn a_filter_draws_the_original_of_a_transform_copy_as_the_path_alone() {
    let copy = effect("distort.transform", json!({"moveH": 400, "copies": 1}));
    for (name, path) in [("square", square(6.0, 10.0)), ("triangle", triangle(10.0))] {
        assert_same_pictures(WHOLE, &|f| with_effects(path.clone(), &[f]), &[(name, &|f| with_effects(path.clone(), &[f, &copy]))]);
    }
}

/// Radial Blur is not among the filters: its Blur Center lies in the box of all members.
#[test]
fn a_filter_draws_a_group_the_same_with_members_that_paint_nothing() {
    let far = |change: fn(&mut Node)| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(NodeId(12), shapes::rectangle(Rect::new(380.0, 380.0, 420.0, 420.0)), look);
        change(&mut n);
        n
    };
    let hidden = || far(|n| n.visible = false);
    let clear = || far(|n| n.opacity = 0.0);
    let unpainted = || far(|n| n.appearance = Appearance::default().into());
    let art = || square(6.0, 10.0);
    let filtered = |members: Vec<Node>, filter: &Effect| with_effects(group(20, false, members), &[filter]);
    let filters: Vec<_> = filters().into_iter().filter(|f| f.id != "blur.radial").collect();
    assert_drawn_the_same(
        &filters,
        WHOLE,
        &|f| filtered(vec![art()], f),
        &[
            ("hidden", &|f| filtered(vec![art(), hidden()], f)),
            ("at 0%", &|f| filtered(vec![clear(), art()], f)),
            ("without paint", &|f| filtered(vec![art(), unpainted()], f)),
            ("hidden in a group", &|f| filtered(vec![group(21, false, vec![hidden(), art()])], f)),
        ],
    );
}

/// The screen shows the guide and the template layer in white, as the paper is, and off the page. The
/// sketch filters are not among these: they spread the tones of all that is drawn, white included.
#[test]
fn a_filter_draws_art_beside_a_guide_or_a_template_as_an_export_does() {
    let far = Rect::new(125.0, 125.0, 165.0, 165.0);
    let mut guide = frame(far);
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let white = Node::path(NodeId(12), shapes::rectangle(far), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let mut template = layer(21, vec![white], true);
    if let NodeKind::Layer { template, .. } = &mut template.kind {
        *template = true;
    }
    let screen = RenderOptions { skip_templates: false, guide: ([255; 3], false), ..on_white() };
    let mut found = vec![];
    for filter in filters().into_iter().filter(|f| !f.id.starts_with("sketch.")) {
        for (name, beside) in [("guide", &guide), ("template", &template)] {
            let d = page(with_effects(layer(20, vec![beside.clone(), square(6.0, 10.0)], true), &[&filter]));
            let picture = |opts: &RenderOptions| Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, opts);
            found.extend(apart(&picture(&screen), (0, 0), &picture(&on_white())).map(|apart| format!("{}, {name}: {apart}", filter.id)));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// The clips leave the art whole, and the larger one reaches past the page.
#[test]
fn a_filter_draws_clipped_art_the_same_with_a_larger_clip() {
    let clipped =
        |room: f64| move |filter: &Effect| with_effects(group(20, true, vec![frame(SQUARE.inflate(room, room)), square(6.0, 10.0)]), &[filter]);
    assert_same_pictures(WHOLE, &clipped(10.0), &[("room 300", &clipped(300.0))]);
}

/// The box of the paint of `n` is `wanted`.
fn assert_painted_box(n: &Node, wanted: Rect) {
    let found = painted_box(&page(frame(SQUARE)).symbol_boxes(), n).unwrap();
    let apart = [found.x0 - wanted.x0, found.y0 - wanted.y0, found.x1 - wanted.x1, found.y1 - wanted.y1];
    assert!(apart.iter().all(|d| d.abs() < 1e-6), "{found:?}, not {wanted:?}");
}

/// Each member counts as far as the clips around it show it, and not at all beside them.
#[test]
fn the_box_of_clipped_art_leaves_out_what_the_clips_hide() {
    let bar = |x0: f64, x1: f64| stroked(shapes::rectangle(Rect::new(x0 + 1.0, 21.0, x1 - 1.0, 29.0)), 2.0, 10.0);
    let clip = || frame(Rect::new(10.0, 10.0, 80.0, 80.0));
    let is = |members: Vec<Node>, x1: f64| {
        let members = [vec![clip(), bar(20.0, 32.0)], members].concat();
        assert_painted_box(&group(20, true, members), Rect::new(20.0, 20.0, x1, 30.0));
    };
    is(vec![], 32.0);
    is(vec![bar(84.0, 96.0)], 32.0);
    is(vec![bar(70.0, 96.0)], 80.0);
    is(vec![group(21, false, vec![bar(-20.0, 0.0), bar(90.0, 110.0)])], 32.0);
    is(vec![group(21, false, vec![bar(-20.0, 0.0), bar(40.0, 52.0), bar(90.0, 110.0)])], 52.0);
    let narrow = || frame(Rect::new(10.0, 10.0, 60.0, 80.0));
    is(vec![group(21, true, vec![narrow(), bar(50.0, 96.0)])], 60.0);
    is(vec![group(21, true, vec![frame(Rect::new(84.0, 10.0, 99.0, 80.0)), bar(50.0, 96.0)])], 32.0);
}

/// The brush draws wider than its stroke of 1 pt.
#[test]
fn brush_art_counts_as_far_as_a_clip_shows_it() {
    let look = |brush: Option<&str>| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = brush.map(str::to_string);
        look
    };
    let line = |brush: Option<&str>| Node::path(NodeId(10), shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)), look(brush));
    let box_of = |n: &Node| painted_box(&page(frame(SQUARE)).symbol_boxes(), n).unwrap();
    let (plain, brushed) = (box_of(&line(None)), box_of(&line(Some("10 pt. Oval"))));
    assert!(brushed.y0 < plain.y0 - 1.0 && brushed.y1 > plain.y1 + 1.0, "{brushed:?} around {plain:?}");
    let clipped = |clip: Rect| group(20, true, vec![frame(clip), line(Some("10 pt. Oval"))]);
    assert_painted_box(&clipped(Rect::new(0.0, 0.0, 100.0, 100.0)), brushed);
    assert_painted_box(&clipped(Rect::new(30.0, 50.0, 60.0, 100.0)), Rect::new(30.0, 50.0, 60.0, brushed.y1));
}

/// A layer whose Preview is off draws the outlines of paths without paint too, where Layer Options apply.
#[test]
fn a_layer_that_draws_outlines_stays_without_paint() {
    let outlined = layer(21, vec![frame(SQUARE)], false);
    let art = layer(20, vec![square(6.0, 10.0), layer(22, vec![outlined], true)], true);
    let kept = |options: bool| {
        let _mode = LayerMode { options, outline: false, images: false }.enter();
        without_idle(&page(frame(SQUARE)).symbol_boxes(), &art)
    };
    assert!(kept(true).is_none(), "all of it stays on screen");
    assert_eq!(kept(false).unwrap().children().unwrap().len(), 1);
}

/// Smart Blur on a raster cropped to a view of 50 × 50 pixels is asked for these pixels and four more on
/// each side, for all of the raster when an effect after it reads the pixels around the view, and for
/// all of a raster that holds the whole object. The view, and the views after it that pan by whole
/// pixels, match a raster of the whole object.
#[test]
fn smart_blur_on_a_cropped_raster_filters_what_the_view_draws() {
    let (smart, blur) = (effect("blur.smart", json!({"radius": 3})), effect("blur.gaussian", json!({"radius": 2})));
    let (usual, half) = (PIXEL_CONTENT_BUDGET.get(), SIDE / 2);
    for (what, effects, budget, cropped) in [
        ("cropped", &[&smart][..], 60_000.0, true),
        ("cropped, before a blur", &[&smart, &blur][..], 60_000.0, false),
        ("the whole object", &[&smart][..], usual, false),
    ] {
        let d = page(with_effects(triangle(40.0), effects));
        let mut r = Renderer::new();
        for (x, y) in [(50, 50), (52, 49), (44, 57), (20, 30)] {
            let view = Affine::translate((-f64::from(x), -f64::from(y)));
            PIXEL_CONTENT_BUDGET.set(budget);
            FILTERED.set(Default::default());
            let part = r.render(&d, half, half, view, &on_white());
            PIXEL_CONTENT_BUDGET.set(usual);
            let ([left, top, right, bottom], (w, h)) = FILTERED.get();
            if (x, y) == (50, 50) {
                assert!(w > 58 && h > 58, "{what}: a raster of {w} x {h}");
                let want = if cropped { (58, 58) } else { (w, h) };
                assert_eq!((right - left, bottom - top), want, "{what}");
            }
            let whole = Renderer::new().render(&d, half, half, view, &on_white());
            assert_eq!(apart(&whole, (0, 0), &part), None, "{what} at ({x}, {y})");
        }
    }
}

/// Smart Blur changes the pixels that are shown as it does when all of them are, and no other ones, on the
/// whole raster and on the part of it that holds paint.
#[test]
fn smart_blur_leaves_the_pixels_that_are_not_shown() {
    let (w, h) = (40, 30);
    let space = PixelSpace {
        to_doc: Affine::translate((100.0, 50.0)),
        px: 1.0,
        center: Point::new(122.0, 66.0),
        size: Vec2::new(24.0, 20.0),
        painted: None,
        channels: Default::default(),
        line: 1.0,
        extent: 0.0,
    };
    let paint = Rect::new(110.0, 56.0, 134.0, 76.0);
    let source: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let tone = 100 + ((x * 37 + y * 11) % 50) as u8;
            if (10..34).contains(&x) && (6..26).contains(&y) { [tone, tone, tone, 255] } else { [0; 4] }
        })
        .collect();
    let effects = raster_effects(&[effect("blur.smart", json!({"radius": 3, "threshold": 100}))]);
    let Some(RasterFx::Pixel(smart)) = effects.first() else { panic!("{effects:?}") };
    let [left, top, right, bottom] = [14, 10, 24, 20];
    for (tight, part) in [(None, None), (Some(paint), Some([8, 4, 36, 28]))] {
        assert_eq!(tight.and_then(|tight| part_with_art(&source, (w, h), &space, tight)), part);
        let filtered = |shown: Option<[usize; 4]>| {
            let mut pixels = source.clone();
            filter_art(smart, &mut pixels, (w, h), &space, tight, ArtBounds { rect: paint, soft: true }, shown);
            pixels
        };
        let (all, some) = (filtered(None), filtered(Some([left, top, right, bottom])));
        let pixel = |of: &[u8], x: usize, y: usize| of[4 * (y * w + x)..][..4].to_vec();
        assert_ne!(pixel(&all, left - 1, top), pixel(&source, left - 1, top), "the blur changes a pixel beside them");
        assert_ne!(pixel(&all, left, top), pixel(&source, left, top), "the blur changes the first of them");
        for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
            let shown = (left..right).contains(&x) && (top..bottom).contains(&y);
            let want = if shown { &all } else { &source };
            assert_eq!(pixel(&some, x, y), pixel(want, x, y), "({x}, {y}), on the part {part:?}");
        }
    }
}

/// The box of the paint lies above the middle of its room. The raster of a filter that looks as far as the
/// whole object holds all of it, and that of any other one the view or the tile.
#[test]
fn a_filter_draws_a_part_of_the_page_and_its_tiles_as_the_whole_page() {
    let art = |limit: f64, filter: &Effect| page(with_effects(triangle(limit), &[filter]));
    let (from, half) = (50, SIDE / 2);
    let all = Rect::new(0.0, 0.0, f64::from(SIDE), f64::from(SIDE));
    let mut found = vec![];
    for filter in filters() {
        let (usual, other) = (art(10.0, &filter), art(40.0, &filter));
        let whole = Renderer::new().render(&usual, SIDE, SIDE, Affine::IDENTITY, &on_white());
        let near = matches!(raster_effects(std::slice::from_ref(&filter)).first(), Some(RasterFx::Pixel(p)) if p.reach(1.0).is_some());
        let budget = PIXEL_CONTENT_BUDGET.get();
        PIXEL_CONTENT_BUDGET.set(if near { 60_000.0 } else { budget });
        let mut r = Renderer::new();
        let part = r.render(&other, half, half, Affine::translate((-f64::from(from), -f64::from(from))), &on_white());
        assert_eq!(r.stats.view_sized > 0, near, "{} draws a raster of the view", filter.id);
        let mut pictures = vec![("part", (from, from), part)];
        for (x, y) in [(0, 0), (half, 0), (0, half), (half, half)] {
            let tile = PixelRect { x, y, width: half, height: half };
            pictures.push(("tile", (x, y), Renderer::new().render_region_part(&other, all, 1.0, &on_white(), tile, half)));
        }
        PIXEL_CONTENT_BUDGET.set(budget);
        for (name, at, picture) in pictures {
            found.extend(apart(&whole, at, &picture).map(|apart| format!("{}, {name} at {at:?}: {apart}", filter.id)));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// The box of the paint takes 2 pixels more on each side.
#[test]
fn a_filter_runs_on_the_box_of_the_paint_and_on_the_paint_past_it() {
    let (w, h) = (20, 10);
    let space = PixelSpace {
        to_doc: Affine::translate((100.0, 50.0)),
        px: 1.0,
        center: Point::new(107.0, 54.0),
        size: Vec2::new(40.0, 40.0),
        painted: None,
        channels: Default::default(),
        line: 1.0,
        extent: 0.0,
    };
    let mut pixels = vec![0; 4 * w * h];
    let rounded = 1e-9;
    let tight = Rect::new(105.0 - rounded, 53.0, 110.0 + rounded, 56.0);
    assert_eq!(part_with_art(&pixels, (w, h), &space, tight), Some([3, 1, 12, 8]));
    assert_eq!(part_with_art(&pixels, (w, h), &space, Rect::new(90.0, 40.0, 130.0, 70.0)), None, "all of the raster");
    assert_eq!(part_with_art(&pixels, (w, h), &space, Rect::new(200.0, 40.0, 230.0, 70.0)), None, "no pixel");
    // The alpha of the last pixel.
    pixels[4 * w * h - 1] = 1;
    assert_eq!(part_with_art(&pixels, (w, h), &space, tight), Some([3, 1, 20, 10]));
}
