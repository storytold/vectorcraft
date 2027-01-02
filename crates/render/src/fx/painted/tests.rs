//! Raster filters draw the same art the same way, whatever room it takes that nothing paints.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::text::CharStyle;
use vectorcraft_doc::{Appearance, Document, Effect, Knockout, LayerColor, Node, NodeId, NodeKind, OpacityMask, Symbol, SymbolOverride, TextObject};

use super::{LAST_PART, ShownItems, lays_patterns, painted_box, part_with_art, without_idle};
use crate::effects::{PixelSpace, RasterFx, effect_catalog, raster_effects};
use crate::fx::pixels::PIXEL_CONTENT_BUDGET;
use crate::placed_document::LayerMode;
use crate::renderer::PixelRect;
use crate::tests::widelayer::with_bounds_kept;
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

/// The letter M in one color, which is dark enough for Stamp to print it, from `x` on. Its coordinates are multiples of
/// 1/16 point when `x` is one.
fn letter(x: f64) -> Node {
    let style = CharStyle { size: 62.5, fill: Paint::solid(Color::rgb(0.5, 0.13, 0.11)), ..Default::default() };
    Node::new(NodeId(10), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 75.0), "M", style))))
}

#[test]
fn a_filter_draws_type_the_same_with_any_miter_limit() {
    let _fonts = fonts_steady();
    let with = |limit: f64| {
        move |filter: &Effect| {
            let mut n = letter(25.0);
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.13, 0.19, 0.38)), 4.0).into();
            n.appearance.stroke_mut().unwrap().miter_limit = limit;
            with_effects(n, &[filter])
        }
    };
    assert_same_pictures(WHOLE, &with(10.0), &[("limit 20", &with(20.0)), ("limit 40", &with(40.0))]);
}

/// Stained Glass, Color Halftone and Grain.
fn patterns() -> Vec<Effect> {
    ["texture.stainedGlass", "pixelate.colorHalftone", "texture.grain"].map(|id| effect(id, json!({}))).into()
}

/// The filters draw the outlines of type that a Transform effect after them leaves in place or copies off
/// the page. Radial Blur and De-Interlace are not among them: their pictures lie in the layout box of type.
#[test]
fn a_filter_draws_type_as_its_outlines() {
    let _fonts = fonts_steady();
    let still = effect("distort.transform", json!({"moveH": 0}));
    let copy = effect("distort.transform", json!({"moveH": 400, "copies": 1}));
    let beside = || group(20, false, vec![letter(25.0), filled(Rect::new(40.0, 50.0, 52.0, 62.0), Color::BLACK)]);
    let blended = || {
        let keys = vec![Arc::new(letter(10.0)), Arc::new(Node { id: NodeId(14), ..letter(40.0) })];
        group(20, false, vec![Node::new(NodeId(15), NodeKind::Blend { children: keys, spec: Box::default() })])
    };
    let all: Vec<_> = filters().into_iter().filter(|f| !matches!(f.id.as_str(), "blur.radial" | "video.deinterlace")).collect();
    let cases: [(_, _, &dyn Fn() -> Node); _] = [
        ("type", all, &|| letter(25.0)),
        ("a group of type", patterns(), &|| group(20, false, vec![letter(25.0)])),
        ("type beside a path", patterns(), &beside),
        ("a group of a blend of type", patterns(), &blended),
    ];
    for (name, filters, art) in cases {
        let (outlined, copied) = (format!("{name}, outlined"), format!("{name}, copied"));
        assert_drawn_the_same(
            &filters,
            WHOLE,
            &|f| with_effects(art(), &[f]),
            &[(outlined.as_str(), &|f| with_effects(art(), &[f, &still])), (copied.as_str(), &|f| with_effects(art(), &[f, &copy]))],
        );
    }
}

#[test]
fn a_filter_draws_an_instance_of_a_symbol_that_holds_type_as_its_art() {
    let _fonts = fonts_steady();
    let instance = || Node::new(NodeId(16), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
    let mut found = vec![];
    for filter in patterns() {
        let [art, placed, held] = [group(20, false, vec![letter(25.0)]), instance(), group(20, false, vec![instance()])].map(|n| {
            let mut d = page(with_effects(n, &[&filter]));
            d.symbols.push(Symbol { dynamic: false, name: "Letter".into(), art: Arc::new(letter(25.0)) });
            Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &on_white())
        });
        for (name, other) in [("an instance", placed), ("an instance in a group", held)] {
            found.extend(apart(&art, (0, 0), &other).map(|apart| format!("{}, {name}: {apart}", filter.id)));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// A frame measures the outlines of filtered type only when the type is new.
#[test]
fn the_outlines_of_filtered_type_are_measured_once() {
    let _fonts = fonts_steady();
    let mut d = page(with_effects(letter(25.0), &[&patterns()[0]]));
    let measured = |r: &mut Renderer, d: &Document| {
        let _ = r.render(d, SIDE, SIDE, Affine::IDENTITY, &on_white());
        r.shown_measured
    };
    let (mut r, first, next) = with_bounds_kept(|| {
        let mut r = Renderer::new();
        let (first, next) = (measured(&mut r, &d), measured(&mut r, &d));
        (r, first, next)
    });
    assert!(first > 0, "the first frame measures the letter");
    assert_eq!(next, first, "the next frame takes the box that is kept");
    let NodeKind::Text(t) = &mut d.node_mut(NodeId(10)).unwrap().kind else { panic!("type") };
    t.runs[0].text = "W".into();
    assert!(measured(&mut r, &d) > first, "another letter is measured");
}

/// Rasterize and Radial Blur go by the layout box of type, and Unsharp Mask has no pattern.
#[test]
fn type_keeps_its_layout_box_under_effects_that_lay_no_pattern_on_it() {
    let chains: [(&[&str], bool); 5] = [
        (&["texture.stainedGlass"], true),
        (&["stylize.dropShadow", "sharpen.unsharpMask", "texture.grain"], true),
        (&["sharpen.unsharpMask"], false),
        (&["rasterize", "texture.stainedGlass"], false),
        (&["texture.stainedGlass", "blur.radial"], false),
    ];
    for (ids, wanted) in chains {
        let chain: Vec<Effect> = ids.iter().map(|id| effect(id, json!({}))).collect();
        assert_eq!(lays_patterns(&raster_effects(&chain)), wanted, "{ids:?}");
    }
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

/// `path` made into a guide.
fn guide(path: PathData) -> Node {
    let mut n = Node::path(NodeId(13), path, Appearance::default());
    if let NodeKind::Path { guide, .. } = &mut n.kind {
        *guide = true;
    }
    n
}

/// A guide of one pixel across the middle of the page, with its ends off [`SQUARE`].
fn middle_guide() -> Node {
    guide(shapes::line(Point::new(5.0, 50.5), Point::new(95.0, 50.5)))
}

/// A rectangle in one color over `r`.
fn filled(r: Rect, color: Color) -> Node {
    Node::path(NodeId(12), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
}

/// A black rectangle over the right half of [`SQUARE`].
fn cover() -> Node {
    filled(Rect { x0: 50.0, ..SQUARE }, Color::BLACK)
}

/// The dynamic symbol "Cover" of [`cover`].
fn cover_symbol() -> Symbol {
    Symbol { dynamic: true, name: "Cover".into(), art: Arc::new(cover()) }
}

/// An instance of [`cover_symbol`], changed by `change`.
fn cover_instance(change: impl FnOnce(&mut Node)) -> Node {
    let mut n = Node::new(NodeId(13), NodeKind::SymbolInstance { symbol: "Cover".into(), xf: Affine::IDENTITY });
    change(&mut n);
    n
}

/// Shows the art of a symbol instance at half its opacity.
fn half_override(n: &mut Node) {
    n.extras_mut().symbol_overrides = vec![SymbolOverride { opacity: Some(0.5), ..SymbolOverride::default() }];
}

/// A layer of `members` with `filter`, as the screen shows it, with the guides in `color`, and as an export
/// does. The document has the symbol [`cover_symbol`].
fn screen_and_export(members: &[Node], filter: &Effect, color: [u8; 3]) -> [Rendered; 2] {
    let mut d = page(with_effects(layer(20, members.to_vec(), true), &[filter]));
    d.symbols.push(cover_symbol());
    let screen = RenderOptions { skip_templates: false, guide: (color, false), ..on_white() };
    [screen, on_white()].map(|opts| Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &opts))
}

/// The screen shows the guide and the template layer in white, as the paper is, and off the page.
#[test]
fn a_filter_draws_art_beside_a_guide_or_a_template_as_an_export_does() {
    let far = Rect::new(125.0, 125.0, 165.0, 165.0);
    let guide = guide(shapes::rectangle(far));
    let mut template = layer(21, vec![filled(far, Color::WHITE)], true);
    if let NodeKind::Layer { template, .. } = &mut template.kind {
        *template = true;
    }
    let art = square(6.0, 10.0);
    let cases = [
        ("guide below", vec![guide.clone(), art.clone()]),
        ("guide above", vec![art.clone(), guide]),
        ("template below", vec![template.clone(), art.clone()]),
        ("template between", vec![art, template, cover()]),
    ];
    let mut found = vec![];
    for filter in filters() {
        for (name, members) in &cases {
            let [screen, export] = screen_and_export(members, &filter, [255; 3]);
            found.extend(apart(&screen, (0, 0), &export).map(|apart| format!("{}, {name}: {apart}", filter.id)));
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// The guide shows at the left. At the right, the art above it or the clip around it hides it, and the screen
/// looks as an export.
#[test]
fn a_guide_in_filtered_art_keeps_its_color_and_its_place() {
    let left = Rect::new(10.0, 10.0, 50.0, 90.0);
    let cases = [
        ("between two paths", vec![square(6.0, 10.0), middle_guide(), cover()]),
        ("in a clip over a path", vec![square(6.0, 10.0), group(21, true, vec![frame(left), middle_guide()])]),
        ("over the fill of its clip", vec![group(21, true, vec![filled(left, Color::rgb(0.75, 0.19, 0.16)), middle_guide()])]),
    ];
    let mut found = vec![];
    for filter in filters() {
        for (name, members) in &cases {
            let [screen, export] = screen_and_export(members, &filter, [0, 0, 255]);
            let (shows, wanted) = ([screen.pixel(35, 50), screen.pixel(65, 50)], [[0, 0, 255, 255], export.pixel(65, 50)]);
            if shows != wanted {
                found.push(format!("{}, {name}: {shows:?}, not {wanted:?}", filter.id));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// Grain leaves the square opaque, and nothing of it reaches the end of the guide.
#[test]
fn a_filtered_path_covers_the_guide_below_it() {
    let [screen, export] = screen_and_export(&[middle_guide(), square(6.0, 10.0)], &effect("texture.grain", json!({})), [0, 0, 255]);
    assert_eq!(screen.pixel(10, 50), [0, 0, 255, 255], "beside the square");
    assert_eq!(screen.pixel(50, 50), export.pixel(50, 50), "on the square");
}

/// The guide hides the square, so what shows through the half-transparent cover over it is the guide alone. The filter changes
/// no pixel. The cover is half-transparent itself or is a symbol instance that makes the art of its symbol so.
#[test]
fn a_see_through_cover_shows_the_guide_below_it_alone() {
    let mut path = cover();
    path.opacity = 0.5;
    let filter = effect("sharpen.unsharpMask", json!({"amount": 1, "radius": 0.1, "threshold": 255}));
    for (what, cover) in [("a path", path), ("a symbol instance", cover_instance(half_override))] {
        let members = [square(6.0, 10.0), middle_guide(), cover];
        let [screen, _] = screen_and_export(&members, &filter, [0, 0, 255]);
        for (x, wanted) in [(35, [0, 0, 255]), (65, [0, 0, 128])] {
            let [r, g, b, _] = screen.pixel(x, 50);
            let near = [r, g, b].iter().zip(wanted).filter(|(is, wanted)| is.abs_diff(*wanted) < 3).count();
            assert_eq!(near, 3, "{what}, at {x}: {:?}, not {wanted:?}", [r, g, b]);
        }
    }
}

/// Art is taken apart where it changes between guides and other members, when the parts can keep their order and coverage.
#[test]
fn guides_are_taken_out_of_the_art_around_them() {
    let (art, line) = (|| square(6.0, 10.0), middle_guide);
    let hidden = || {
        let mut n = line();
        n.visible = false;
        n
    };
    let twist = effect("distort.twist", json!({"angle": 10}));
    let twisted = with_effects(group(21, false, vec![line()]), &[&twist]);
    let alternating = |count| [art(), line()].into_iter().cycle().take(count).collect::<Vec<_>>();
    let translucent = |members| {
        let mut n = group(21, false, members);
        n.opacity = 0.5;
        n
    };
    let multiply = |members| {
        let mut n = group(21, false, members);
        n.blend = BlendMode::Multiply;
        n
    };
    let mut isolated = group(21, false, vec![art(), line()]);
    isolated.isolate = true;
    let mut template = layer(21, vec![cover()], true);
    template.blend = BlendMode::Multiply;
    if let NodeKind::Layer { template, .. } = &mut template.kind {
        *template = true;
    }
    let neutral = || group(21, false, vec![line(), art()]);
    let masked = |disabled| {
        let mask = OpacityMask { disabled, ..OpacityMask::new(filled(SQUARE, Color::WHITE), true) };
        neutral().with_mask(Some(Box::new(mask)))
    };
    let mut knockout = neutral();
    knockout.knockout = Knockout::On;
    let above = Rect { y1: 40.0, ..SQUARE };
    let mut faded = filled(SQUARE, Color::BLACK);
    faded.appearance.fill_mut().unwrap().opacity = 0.5;
    let recolored = |n: &mut Node| n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::WHITE)));
    let cases = [
        ("none", vec![art()], false, None),
        ("hidden", vec![art(), hidden()], false, None),
        ("in a twisted group", vec![art(), twisted], false, None),
        ("below", vec![line(), art()], false, Some((true, 0))),
        ("above", vec![art(), line()], false, Some((false, 1))),
        ("between", vec![art(), line(), cover()], false, Some((false, 2))),
        ("below a Multiply cover", vec![art(), line(), multiply(vec![cover()])], false, None),
        ("below a Multiply cover alone", vec![line(), multiply(vec![cover()])], false, Some((true, 0))),
        ("below a see-through cover", vec![art(), line(), translucent(vec![cover()])], false, None),
        ("below a see-through cover alone", vec![line(), translucent(vec![cover()])], false, Some((true, 0))),
        ("beside a see-through cover", vec![art(), line(), translucent(vec![filled(above, Color::BLACK)])], false, Some((false, 2))),
        ("below the see-through fill of a clip", vec![art(), line(), group(21, true, vec![faded, art()])], false, None),
        ("below a symbol instance", vec![art(), line(), cover_instance(|_| {})], false, Some((false, 2))),
        ("below a symbol instance with an override", vec![art(), line(), cover_instance(half_override)], false, None),
        ("below a recolored symbol instance", vec![art(), line(), cover_instance(recolored)], false, None),
        ("in a group between", vec![group(21, false, vec![art(), line()]), cover()], false, Some((false, 2))),
        ("below and between", vec![line(), art(), line(), cover()], false, Some((true, 2))),
        ("at the part limit", alternating(LAST_PART + 1), false, Some((false, LAST_PART))),
        ("past the part limit", alternating(LAST_PART + 2), false, None),
        ("in a translucent group", vec![translucent(vec![line(), art()]), cover()], false, None),
        ("in a Multiply group", vec![multiply(vec![art(), line()])], false, None),
        ("in an isolated group", vec![isolated], false, None),
        ("in a Multiply group above", vec![art(), multiply(vec![line()])], false, Some((false, 1))),
        ("in a Multiply group between", vec![art(), multiply(vec![line()]), cover()], false, None),
        ("Multiply template between", vec![art(), template.clone(), cover()], false, None),
        ("Multiply template above", vec![art(), template], false, Some((false, 1))),
        ("in a masked group", vec![masked(false), cover()], false, None),
        ("in a group whose mask is disabled", vec![masked(true), cover()], false, Some((true, 0))),
        ("alone in a translucent group", vec![art(), translucent(vec![line()]), cover()], false, Some((false, 2))),
        ("in a knockout group", vec![knockout], false, None),
        ("in a neutral group with knockout around it", vec![neutral()], true, None),
        ("in a neutral group without knockout around it", vec![neutral()], false, Some((true, 0))),
        ("in a clip with a stroke", vec![group(21, true, vec![art(), line()])], false, None),
        ("in a clip with a fill alone", vec![group(21, true, vec![filled(SQUARE, Color::BLACK), line()])], false, Some((false, 1))),
    ];
    let opts = RenderOptions { skip_templates: false, ..on_white() };
    let mut d = page(frame(SQUARE));
    d.symbols.push(cover_symbol());
    for (name, members, enclosing, wanted) in cases {
        let items = ShownItems::of(&d.symbol_boxes(), &layer(20, members, true), &opts, enclosing);
        assert_eq!(items.map(|items| (items.under.is_some(), items.over.len())), wanted, "{name}");
    }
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
