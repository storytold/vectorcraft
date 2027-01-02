//! Knockout groups, the knockout shape and the page group (Transparency panel).

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{BlendMode as Blend, Color, Paint};
use vectorcraft_doc::{Appearance, Knockout, LayerColor, Node, NodeKind};

/// A 50% opaque rectangle: red at 10..60, blue at 40..90 (they overlap at 40..60).
fn half(d: &mut Document, x: f64, rgb: (f32, f32, f32)) -> Node {
    let id = d.alloc_id();
    let mut n = Node::path(
        id,
        shapes::rectangle(Rect::new(x, 10.0, x + 50.0, 90.0)),
        Appearance::basic(Paint::solid(Color::rgb(rgb.0, rgb.1, rgb.2)), Paint::None, 0.0),
    );
    n.opacity = 0.5;
    n
}

/// A document whose layer holds a group (`knockout`) of a 50% red and a 50% blue rectangle,
/// after `tweak` adjusts the group.
fn doc(knockout: Knockout, tweak: impl FnOnce(&mut Document, &mut Node)) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let red = half(&mut d, 10.0, (1.0, 0.0, 0.0));
    let blue = half(&mut d, 40.0, (0.0, 0.0, 1.0));
    let id = d.alloc_id();
    let mut g = Node::group(id, vec![Arc::new(red), Arc::new(blue)]);
    g.knockout = knockout;
    tweak(&mut d, &mut g);
    d.insert(Some(d.layers[0].id), 0, g).unwrap();
    d
}

fn render(d: &Document) -> Rendered {
    Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= 3)
}

const BLUE_OVER_WHITE: [u8; 4] = [128, 128, 255, 255];
/// 50% blue over 50% red over white.
const BLUE_OVER_RED: [u8; 4] = [128, 64, 191, 255];
/// The overlap with half of the red knocked out by an opaque blue: 0.5 · (50% red over white) +
/// 0.5 · blue (for Normal blending, the same as 50% blue over the red).
const HALF_KNOCKED: [u8; 4] = [128, 64, 191, 255];

#[test]
fn knockout_group_shows_the_top_object_over_the_backdrop() {
    let on = render(&doc(Knockout::On, |_, _| {}));
    assert!(close(on.pixel(50, 50), BLUE_OVER_WHITE), "overlap: {:?}", on.pixel(50, 50));
    assert!(close(on.pixel(20, 50), [255, 128, 128, 255]), "red alone: {:?}", on.pixel(20, 50));
    for k in [Knockout::Off, Knockout::Neutral] {
        let r = render(&doc(k, |_, _| {}));
        assert!(close(r.pixel(50, 50), BLUE_OVER_RED), "{k:?}: {:?}", r.pixel(50, 50));
    }
}

/// The translucent steps of a blend object that knocks out hide the ones below them, with a drop
/// shadow (here outside the page) on the blend as without one.
#[test]
fn a_blend_with_a_drop_shadow_keeps_its_steps_knocked_out() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    for (knockout, want) in [(Knockout::On, [204, 204, 255, 255]), (Knockout::Off, [97, 0, 158, 255])] {
        for shadow in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let (mut red, mut blue) = (half(&mut d, 10.0, (1.0, 0.0, 0.0)), half(&mut d, 40.0, (0.0, 0.0, 1.0)));
            (red.opacity, blue.opacity) = (1.0, 0.2);
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
            let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(red), Arc::new(blue)], spec });
            blend.knockout = knockout;
            if shadow {
                let params = serde_json::json!({"x": 300, "y": 0, "blur": 0});
                blend.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            d.insert(Some(d.layers[0].id), 0, blend).unwrap();
            // All five steps cover the middle.
            let got = render(&d).pixel(50, 50);
            assert!(close(got, want), "knockout {knockout:?}, shadow {shadow}: {got:?}");
        }
    }
}

/// The translucent steps of a blend object hide the ones below them by its own setting also where
/// the object is the whole art of a symbol, of a symbol in a symbol or of an opacity mask. The art
/// of a symbol with effects on the blended objects is placed again in every frame.
#[test]
fn a_blend_that_is_all_the_art_of_a_symbol_or_a_mask_keeps_its_steps_knocked_out() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, OpacityMask, Symbol};

    /// An opaque red and a 20% blue rectangle with three steps between them, each with a drop
    /// shadow outside the page with `shadow`.
    fn blend(d: &mut Document, knockout: Knockout, shadow: bool) -> Node {
        let mut keys = [half(d, 10.0, (1.0, 0.0, 0.0)), half(d, 40.0, (0.0, 0.0, 1.0))];
        for (key, opacity) in keys.iter_mut().zip([1.0, 0.2]) {
            key.opacity = opacity;
            if shadow {
                let params = serde_json::json!({"x": 300, "y": 0, "blur": 0});
                key.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
        }
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let mut n = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.map(Arc::new).into(), spec });
        n.knockout = knockout;
        n
    }
    /// An instance of a new symbol of `d` with art `art`.
    fn instance(d: &mut Document, name: &str, art: Node) -> Node {
        d.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }
    type Show = fn(&mut Document, Node) -> Node;
    let places: [(&str, Show); 3] = [
        ("the page", |_, n| n),
        ("a symbol", |d, n| instance(d, "Blend", n)),
        ("a symbol in a symbol", |d, n| {
            let inner = instance(d, "Blend", n);
            instance(d, "Outer", inner)
        }),
    ];

    for (knockout, want) in [(Knockout::On, [204, 204, 255, 255]), (Knockout::Off, [97, 0, 158, 255])] {
        for shadow in [false, true] {
            for (place, show) in places {
                let mut d = Document::new(100.0, 100.0);
                let n = blend(&mut d, knockout, shadow);
                let n = show(&mut d, n);
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
                // All five steps cover the middle.
                let got = render(&d).pixel(50, 50);
                assert!(close(got, want), "{place}, knockout {knockout:?}, shadow {shadow}: {got:?}");
            }
        }
    }

    // A black rectangle masked by the blend, alone or in a plain group.
    let masked = |knockout: Knockout, grouped: bool| {
        let mut d = Document::new(100.0, 100.0);
        let mut art = blend(&mut d, knockout, false);
        if grouped {
            art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        }
        let mut black = half(&mut d, 25.0, (0.0, 0.0, 0.0));
        black.opacity = 1.0;
        black.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        d.insert(Some(d.layers[0].id), 0, black).unwrap();
        render(&d).pixel(50, 50)
    };
    for knockout in [Knockout::On, Knockout::Off] {
        let (alone, grouped) = (masked(knockout, false), masked(knockout, true));
        assert!(close(alone, grouped), "a mask, knockout {knockout:?}: {alone:?}, in a group {grouped:?}");
    }
    let (on, off) = (masked(Knockout::On, false), masked(Knockout::Off, false));
    assert!(!close(on, off), "the mask shows the setting: {on:?}, {off:?}");
}

/// A blend object that knocks out, with `effect`, of `keys` with one step between them.
fn blend_with_effect(d: &mut Document, keys: [Node; 2], effect: &str, params: serde_json::Value) -> Node {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.map(Arc::new).into(), spec });
    blend.knockout = Knockout::On;
    blend.appearance.effects.push(Effect { id: effect.into(), params, visible: true });
    blend
}

/// The copies of a Repeat in the steps show through each other under a drop shadow too: each step
/// is one element of the blend's knockout group.
#[test]
fn a_repeat_in_the_steps_of_a_blend_with_a_drop_shadow_is_one_element() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    for shadow in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        // A half-opaque square and its reflection, one on the other: 75% blue.
        let mut mirrored = |opacity: f32| {
            let source = vec![Arc::new(half(&mut d, 25.0, (0.0, 0.0, 1.0)))];
            let kind = RepeatKind::Mirror { angle: 90.0, center: craft_geom::Point::new(50.0, 50.0) };
            let mut n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }));
            n.opacity = opacity;
            n
        };
        let keys = [mirrored(0.5), mirrored(1.0)];
        let mut blend = blend_with_effect(&mut d, keys, "stylize.dropShadow", serde_json::json!({"x": 300, "y": 0, "blur": 0}));
        if !shadow {
            blend.appearance.effects.clear();
        }
        d.insert(Some(d.layers[0].id), 0, blend).unwrap();
        // Each step leaves a quarter of what is below it, and adds 75% of blue at its own opacity
        // (50%, 75% and 100%): 91.4% in all.
        let got = render(&d).pixel(50, 50);
        assert!(close(got, [22, 22, 255, 255]), "shadow {shadow}: {got:?}");
    }
}

/// The ink dots of a CMYK Vector Halftone on a blend object multiply, whatever the blend's
/// knockout setting: the dots are not the blend's steps.
#[test]
fn the_ink_dots_of_a_halftoned_blend_do_not_knock_out() {
    let pixels = [Knockout::On, Knockout::Off].map(|knockout| {
        let mut d = Document::new(100.0, 100.0);
        let mut key = |x: f64| {
            let mut n = half(&mut d, x, (0.4, 0.2, 0.1));
            n.opacity = 1.0;
            n
        };
        let keys = [key(10.0), key(40.0)];
        let mut blend = blend_with_effect(&mut d, keys, "addon.color.halftone", serde_json::json!({"mode": "cmyk", "frequency": 9}));
        blend.knockout = knockout;
        d.insert(Some(d.layers[0].id), 0, blend).unwrap();
        render(&d).pixels
    });
    assert!(pixels[1].iter().any(|p| *p != 255), "the dots are drawn");
    assert!(pixels[0] == pixels[1], "the knockout setting changed the dots");
}

#[test]
fn opacity_defines_the_knockout_shape() {
    // The blue object's 50% opacity knocks out only half of the red below it.
    let r = render(&doc(Knockout::On, |_, g| {
        let blue = Arc::make_mut(&mut g.children_mut().unwrap()[1]);
        blue.knockout_shape = true;
    }));
    assert!(close(r.pixel(50, 50), HALF_KNOCKED), "{:?}", r.pixel(50, 50));
    // Its opacity mask counts too when it defines the shape, and is ignored otherwise.
    for shape in [false, true] {
        let r = render(&doc(Knockout::On, |d, g| {
            let id = d.alloc_id();
            let white = Node::path(
                id,
                shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
                Appearance::basic(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), Paint::None, 0.0),
            );
            let blue = Arc::make_mut(&mut g.children_mut().unwrap()[1]);
            blue.opacity = 1.0;
            blue.knockout_shape = shape;
            blue.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
        }));
        let want = if shape { HALF_KNOCKED } else { BLUE_OVER_WHITE };
        // A mid-grey mask is ~50% (luminance 0.5, not gamma-corrected): allow a little more slack.
        let px = r.pixel(50, 50);
        // test-lint: allow all-unguarded a pixel is always four channels
        assert!(px.iter().zip(want).all(|(a, b)| (*a as i32 - b as i32).abs() <= 6), "shape {shape}: {px:?}");
    }
}

#[test]
fn neutral_groups_pass_knockout_through() {
    // Red and blue in a neutral group inside a knockout group knock each other out…
    let nested = |inner: Knockout| {
        doc(Knockout::On, |d, g| {
            let children = std::mem::take(g.children_mut().unwrap());
            let mut inner_group = Node::group(d.alloc_id(), children);
            inner_group.knockout = inner;
            *g.children_mut().unwrap() = vec![Arc::new(inner_group)];
        })
    };
    assert!(close(render(&nested(Knockout::Neutral)).pixel(50, 50), BLUE_OVER_WHITE));
    // …an Off group's do not…
    assert!(close(render(&nested(Knockout::Off)).pixel(50, 50), BLUE_OVER_RED));
    // …and with no knockout group around it, a neutral group knocks out nothing.
    let mut plain = nested(Knockout::Neutral);
    Arc::make_mut(&mut Arc::make_mut(&mut plain.layers[0]).children_mut().unwrap()[0]).knockout = Knockout::Neutral;
    assert!(close(render(&plain).pixel(50, 50), BLUE_OVER_RED));
}

#[test]
fn page_knockout_and_isolated_blending() {
    // Page Knockout Group: the neutral layer passes its objects through to the page.
    let mut d = doc(Knockout::Neutral, |_, _| {});
    d.page_knockout = true;
    assert!(close(render(&d).pixel(50, 50), BLUE_OVER_WHITE), "{:?}", render(&d).pixel(50, 50));
    // A layer set to Off keeps its objects from knocking each other out.
    Arc::make_mut(&mut d.layers[0]).knockout = Knockout::Off;
    assert!(close(render(&d).pixel(50, 50), BLUE_OVER_RED));

    // A Difference object on the bare page keeps its color: the background goes under the
    // finished art (#6125), with Page Isolated Blending or without it.
    let mut d = Document::new(100.0, 100.0);
    let mut red = half(&mut d, 10.0, (1.0, 0.0, 0.0));
    red.opacity = 1.0;
    red.blend = Blend::Difference;
    d.insert(Some(d.layers[0].id), 0, red).unwrap();
    assert!(close(render(&d).pixel(30, 50), [255, 0, 0, 255]), "the bare page: {:?}", render(&d).pixel(30, 50));
    d.page_isolate = true;
    assert!(close(render(&d).pixel(30, 50), [255, 0, 0, 255]), "isolated: {:?}", render(&d).pixel(30, 50));
    // A white object under it is art: the Difference object inverts it.
    let id = d.alloc_id();
    let white = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    d.insert(Some(d.layers[0].id), 0, white).unwrap();
    assert!(close(render(&d).pixel(30, 50), [0, 255, 255, 255]), "inverts the white object: {:?}", render(&d).pixel(30, 50));
}

/// On a white or blue background, every blend mode on the bare page gives the transparent
/// render over that color (#6125).
#[test]
fn no_blend_mode_reads_the_background() {
    for mode in Blend::ALL {
        let mut d = Document::new(100.0, 100.0);
        let mut red = half(&mut d, 10.0, (1.0, 0.0, 0.0));
        red.blend = mode;
        d.insert(Some(d.layers[0].id), 0, red).unwrap();
        let clear = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixel(30, 50);
        for bg in [[255, 255, 255, 255], [0, 0, 255, 255]] {
            let got =
                Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some(bg), ..Default::default() }).pixel(30, 50);
            let a = i32::from(clear[3]);
            let want = [0, 1, 2].map(|c| (i32::from(clear[c]) * a + i32::from(bg[c]) * (255 - a)) / 255);
            assert!((0..3).all(|c| (i32::from(got[c]) - want[c]).abs() <= 3) && got[3] == 255, "{mode:?} on {bg:?}: {got:?}, want {want:?}");
        }
    }
}

/// Premultiplied pixels of alpha 0, 128 and 255 over backgrounds of alpha 0, 128 and 255.
#[test]
fn over_background_composites_premultiplied_pixels() {
    let over = |p: [u8; 4], a: u8| {
        let mut px = p.to_vec();
        crate::renderer::over_background(&mut px, [200, 100, 0, a]);
        [px[0], px[1], px[2], px[3]]
    };
    const CLEAR: [u8; 4] = [0; 4];
    const HALF: [u8; 4] = [64, 10, 100, 128];
    const SOLID: [u8; 4] = [9, 8, 7, 255];
    assert_eq!(over(CLEAR, 0), CLEAR);
    assert_eq!(over(HALF, 0), HALF);
    assert_eq!(over(SOLID, 0), SOLID);
    assert_eq!(over(CLEAR, 128), [100, 50, 0, 128]);
    assert_eq!(over(HALF, 128), [114, 35, 100, 192]);
    assert_eq!(over(SOLID, 128), SOLID);
    assert_eq!(over(CLEAR, 255), [200, 100, 0, 255]);
    assert_eq!(over(HALF, 255), [164, 60, 100, 255]);
    assert_eq!(over(SOLID, 255), SOLID);
}

/// An opaque rectangle filled with the given RGB color.
fn rect(d: &mut Document, r: Rect, (red, green, blue): (f32, f32, f32)) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb(red, green, blue)), Paint::None, 0.0))
}

#[test]
fn page_knockout_looks_the_same_when_another_object_blends() {
    // With Page Knockout Group on, a Multiply square on the page makes the renderer draw the page
    // over a copy of what is below it (white, or nothing). Four objects knock out part of the
    // orange page: a blue square whose left edge covers half of pixel column 10, a 50% blue square
    // whose opacity defines its knockout shape, a 50% blue square, and an isolated group of a green
    // square and a 50% group holding a Multiply square, which draws its middle half transparent.
    // Each looks the same with and without the Multiply square.
    let page = |blending: bool| {
        let mut d = Document::new(100.0, 100.0);
        d.page_knockout = true;
        let orange = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), (0.8, 0.6, 0.2));
        let edge = rect(&mut d, Rect::new(10.5, 10.0, 30.5, 30.0), (0.1, 0.3, 0.9));
        let mut shaped = rect(&mut d, Rect::new(40.0, 10.0, 60.0, 30.0), (0.1, 0.3, 0.9));
        (shaped.opacity, shaped.knockout_shape) = (0.5, true);
        let mut translucent = rect(&mut d, Rect::new(70.0, 10.0, 90.0, 30.0), (0.1, 0.3, 0.9));
        translucent.opacity = 0.5;
        let green = rect(&mut d, Rect::new(10.0, 40.0, 60.0, 90.0), (0.2, 0.9, 0.4));
        let mut multiply = rect(&mut d, Rect::new(20.0, 50.0, 50.0, 80.0), (0.5, 0.5, 1.0));
        multiply.blend = Blend::Multiply;
        let mut inner = Node::group(d.alloc_id(), vec![Arc::new(multiply)]);
        inner.opacity = 0.5;
        let mut isolated = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(inner)]);
        isolated.isolate = true;
        let mut objects = vec![orange, edge, shaped, translucent, isolated];
        if blending {
            let mut other = rect(&mut d, Rect::new(70.0, 70.0, 90.0, 90.0), (0.5, 0.5, 1.0));
            other.blend = Blend::Multiply;
            objects.push(other);
        }
        let l = d.layers[0].id;
        for n in objects {
            d.insert(Some(l), usize::MAX, n).unwrap();
        }
        d
    };
    // Half of the orange stays and blue takes the other half: 0.5 · orange + 0.5 · blue. The 50%
    // square knocks out all of the orange and shows over what is below the page: 0.5 · white +
    // 0.5 · blue, or blue at 50% over nothing.
    let half_blue = [115, 115, 140, 255];
    for (below, half_square) in [(Some([255, 255, 255, 255]), [140, 166, 242, 255]), (None, [26, 77, 230, 128])] {
        let opts = RenderOptions { background: below, ..Default::default() };
        let draw = |d: &Document| Renderer::new().render(d, 100, 100, Affine::IDENTITY, &opts);
        let (plain, blending) = (draw(&page(false)), draw(&page(true)));
        let cases = [("half-covered edge", 10, 20, half_blue), ("knockout shape", 50, 20, half_blue), ("50%", 80, 20, half_square)];
        for (what, x, y, want) in cases {
            for r in [&plain, &blending] {
                assert!(close(r.pixel(x, y), want), "{what} over {below:?}: {:?}", r.pixel(x, y));
            }
        }
        let (a, b) = (plain.pixel(35, 65), blending.pixel(35, 65));
        assert!(close(a, b), "the group's middle over {below:?}: {a:?} alone, {b:?} with the Multiply square");
    }
}

#[test]
fn opaque_knockout_fills_keep_pixels_without_per_element_backdrop_rasters() {
    // Fractional curved edges and holes exercise coverage, not just opaque interiors. A disabled
    // mask is visually neutral and keeps the general knockout path as an oracle, without adding
    // another compositing layer or rounding step to each fill.
    for precise in [false, true] {
        for (anti_alias, supersample) in [(AntiAlias::Art, false), (AntiAlias::Art, true), (AntiAlias::None, false)] {
            for copy_backdrop in [false, true] {
                let make = |reference: bool| {
                    let mut d = Document::new(80.0, 60.0);
                    let mut members = Vec::new();
                    for i in 0..12 {
                        let outer = shapes::ellipse(Rect::new(2.3 + f64::from(i), 3.7, 65.4, 53.2));
                        let inner = shapes::ellipse(Rect::new(20.2, 20.8, 40.6, 38.1));
                        let child = Node::path(d.alloc_id(), inner, Appearance::default());
                        let first = Node::path(d.alloc_id(), outer, Appearance::default());
                        let mut n = if i % 2 == 0 {
                            Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(first), Arc::new(child)], rule: FillRule::EvenOdd })
                        } else {
                            first
                        };
                        n.appearance = Appearance::basic(Paint::solid(Color::rgb(i as f32 / 12.0, 0.3, 0.7)), Paint::None, 0.0).into();
                        if reference {
                            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 60.0)), Appearance::default());
                            let mut mask = vectorcraft_doc::OpacityMask::new(art, false);
                            mask.disabled = true;
                            n.extras_mut().mask = Some(Box::new(mask));
                        }
                        members.push(Arc::new(n));
                    }
                    if copy_backdrop {
                        let mut blend = half(&mut d, 70.0, (0.5, 0.5, 0.5));
                        blend.blend = Blend::Multiply;
                        members.push(Arc::new(blend));
                    }
                    let mut g = Node::group(d.alloc_id(), members);
                    g.knockout = Knockout::On;
                    g.opacity = 0.5;
                    d.insert(Some(d.layers[0].id), 0, g).unwrap();
                    d
                };
                let opts = RenderOptions { background: Some([190, 210, 230, 255]), precise, anti_alias, supersample, ..Default::default() };
                let draw = |reference| {
                    crate::group::PIXELS_DRAWN.with(|n| n.set(0));
                    let mut r = Renderer::new();
                    r.threads = 0;
                    let img = r.render(&make(reference), 80, 60, Affine::IDENTITY, &opts);
                    let pixels = crate::group::PIXELS_DRAWN.with(|n| n.get());
                    (img, pixels, r.stats.drawn)
                };
                let (fast, fast_pixels, fast_draws) = draw(false);
                let (reference, reference_pixels, reference_draws) = draw(true);
                assert!(fast.pixels == reference.pixels, "precise={precise}, aa={anti_alias:?}, supersample={supersample}, backdrop={copy_backdrop}");
                if anti_alias == AntiAlias::None || supersample {
                    assert!(fast_draws < reference_draws, "opaque elements should draw once");
                    if copy_backdrop {
                        assert!(fast_pixels < reference_pixels, "opaque elements should not rasterize a backdrop per element");
                    }
                } else {
                    assert_eq!(fast_draws, reference_draws, "analytical AA must keep its rounding");
                    assert_eq!(fast_pixels, reference_pixels);
                }
            }
        }
    }
}

/// A smooth sliver in an isolated knockout group uses the same passes as a fill with a disabled mask.
#[test]
fn a_smooth_knockout_sliver_keeps_partial_coverage() {
    let draw = |masked| {
        let mut d = Document::new(100.0, 100.0);
        let lower = rect(&mut d, Rect::new(10.0, 10.0, 90.0, 90.0), (1.0, 0.0, 0.0));
        let mut sliver = rect(&mut d, Rect::new(20.0, 50.08, 80.0, 50.18), (0.0, 0.0, 1.0));
        if masked {
            let art = rect(&mut d, Rect::new(10.0, 10.0, 90.0, 90.0), (1.0, 1.0, 1.0));
            let mut mask = vectorcraft_doc::OpacityMask::new(art, false);
            mask.disabled = true;
            sliver.extras_mut().mask = Some(Box::new(mask));
        }
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(lower), Arc::new(sliver)]);
        g.knockout = Knockout::On;
        g.isolate = true;
        d.insert(Some(d.layers[0].id), 0, g).unwrap();
        let opts = RenderOptions { supersample: true, supersample_by: Some(4), precise: true, ..Default::default() };
        let mut r = Renderer::new();
        r.threads = 0;
        let img = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
        (img, r.stats.drawn)
    };
    let (sliver, draws) = draw(false);
    let (reference, reference_draws) = draw(true);
    let [red, _, blue, _] = sliver.pixel(50, 50);
    assert!(red > blue && blue > 0, "both paints show in the same pixel");
    assert!(sliver.pixels == reference.pixels, "the sliver matches the general knockout path");
    assert_eq!(draws, reference_draws, "the sliver is drawn in both knockout passes");
}

#[test]
fn translucent_knockout_objects_and_fills_keep_their_compositing() {
    for fill_opacity in [false, true] {
        let d = doc(Knockout::On, |_, g| {
            if fill_opacity {
                for n in g.children_mut().unwrap() {
                    let n = Arc::make_mut(n);
                    n.opacity = 1.0;
                    for item in &mut n.appearance.items {
                        if let vectorcraft_doc::AppearanceItem::Fill(fill) = item {
                            fill.opacity = 0.5;
                        }
                    }
                }
            }
        });
        let opts = RenderOptions { anti_alias: AntiAlias::None, background: Some([255; 4]), ..Default::default() };
        let mut renderer = Renderer::new();
        let r = renderer.render(&d, 100, 100, Affine::IDENTITY, &opts);
        // Object opacity is ignored by its knockout shape; a fill's own opacity is retained.
        let want = if fill_opacity { BLUE_OVER_RED } else { BLUE_OVER_WHITE };
        assert!(close(r.pixel(50, 50), want), "fill opacity={fill_opacity}: {:?}", r.pixel(50, 50));
        let nodes = d.layers.iter().map(|n| n.count()).sum::<usize>();
        assert!(renderer.stats.drawn > nodes, "translucent elements keep the separate knockout passes");
    }
}

fn square(d: &mut Document, r: Rect, c: [f32; 3]) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb(c[0], c[1], c[2])), Paint::None, 0.0))
}

fn group_of(d: &mut Document, knockout: Knockout, children: Vec<Node>) -> Node {
    let mut g = Node::group(d.alloc_id(), children.into_iter().map(Arc::new).collect());
    g.knockout = knockout;
    g
}

/// Give `n` a mask that shows half of it.
fn half_mask(d: &mut Document, n: &mut Node) {
    let gray = square(d, Rect::new(0.0, 0.0, 100.0, 100.0), [0.5; 3]);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(gray, true)));
}

type Tweak = fn(&mut Document, &mut Node);

/// `n` inside `levels` knockout groups set up by `tweak`, each with a green square at the left
/// edge below what it holds.
fn in_knockout_groups(d: &mut Document, mut n: Node, levels: usize, tweak: Tweak) -> Node {
    for _ in 0..levels {
        let below = square(d, Rect::new(0.0, 0.0, 5.0, 100.0), [0.0, 1.0, 0.0]);
        n = group_of(d, Knockout::On, vec![below, n]);
        tweak(d, &mut n);
    }
    n
}

/// A document of the art `make` builds, and what drawing it on white shows and counts.
fn draw_new(make: impl FnOnce(&mut Document) -> Node) -> (Rendered, usize) {
    let mut d = Document::new(100.0, 100.0);
    let n = make(&mut d);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut r = Renderer::new();
    let shown = r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    (shown, r.stats.drawn)
}

/// Isolated Multiply group holding an orange square below a knockout group of a red square and
/// a Multiply group of a violet one set up by `tweak`, inside `levels` pairs of a knockout group
/// and an isolated Multiply group. Every knockout group in it is drawn over a copy of its backdrop.
fn blending_knockouts(d: &mut Document, levels: usize, tweak: Tweak) -> Node {
    let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
    let (orange, red) = (square(d, cell, ORANGE), square(d, cell, [1.0, 0.0, 0.0]));
    let violet = square(d, cell, VIOLET);
    let violet = group_of(d, Knockout::Off, vec![violet]);
    let mut violet = group_of(d, Knockout::Off, vec![violet]);
    violet.blend = Blend::Multiply;
    tweak(d, &mut violet);
    let knockout = group_of(d, Knockout::On, vec![red, violet]);
    in_blending_groups(d, vec![orange, knockout], levels)
}

/// Isolated Multiply group of `children` inside `levels` pairs of a knockout group and an isolated
/// Multiply group.
fn in_blending_groups(d: &mut Document, children: Vec<Node>, levels: usize) -> Node {
    let mut n = group_of(d, Knockout::Off, children);
    (n.blend, n.isolate) = (Blend::Multiply, true);
    for _ in 0..levels {
        let knockout = group_of(d, Knockout::On, vec![n]);
        n = group_of(d, Knockout::Off, vec![knockout]);
        (n.blend, n.isolate) = (Blend::Multiply, true);
    }
    n
}

const ORANGE: [f32; 3] = [1.0, 0.6, 0.2];
const VIOLET: [f32; 3] = [0.6, 0.5, 1.0];

/// How many of the three color channels of `px` are within 6 of `want`.
fn channels_near(px: [u8; 4], want: [i32; 3]) -> usize {
    want.iter().zip(px).filter(|&(a, b)| (a - i32::from(b)).abs() <= 6).count()
}

/// Each knockout group around deeply nested ones adds the same number of draws, whatever is
/// around it: the work grows with the depth, not as a power of it.
#[test]
fn nested_knockout_groups_draw_in_proportion_to_their_depth() {
    let plain: Tweak = |_, _| {};
    let half: Tweak = |_, g| g.opacity = 0.5;
    let masked: Tweak = half_mask;
    let shaped: Tweak = |_, g| (g.opacity, g.knockout_shape) = (0.5, true);
    for (what, tweak) in [("plain", plain), ("half opaque", half), ("masked", masked), ("defining their shape", shaped)] {
        let drawn = |levels| {
            draw_new(|d| {
                // Small bounds keep the counted draws within the offscreen budget at every depth.
                let blue = square(d, Rect::new(10.0, 46.0, 20.0, 54.0), [0.0, 0.0, 1.0]);
                in_knockout_groups(d, blue, levels, tweak)
            })
            .1
        };
        let [a, b, c] = [6, 9, 12].map(drawn);
        assert!(a < b, "{what}: {a}, {b}");
        assert_eq!(c - b, b - a, "{what}: {a}, {b}, {c} objects drawn");
    }
    let [a, b, c] = [5, 6, 7].map(|levels| draw_new(|d| blending_knockouts(d, levels, plain)).1);
    assert!(a < b, "blending: {a}, {b}");
    assert_eq!(c - b, b - a, "blending: {a}, {b}, {c} objects drawn");
}

/// The same for Multiply elements that aren't isolated, each with a half-opaque group whose Multiply
/// square blends with the gray square below it in the element: an element with its own blend mode is
/// drawn once at each deeper level too. The levels are the first past the limit on knockout passes,
/// where the limit on groups drawn twice does not hold the work down yet.
#[test]
fn nested_multiply_elements_draw_in_proportion_to_their_depth() {
    let drawn = |levels| {
        draw_new(|d| {
            let cell = Rect::new(10.0, 46.0, 20.0, 54.0);
            let mut n = square(d, cell, [0.0, 0.0, 1.0]);
            for _ in 0..levels {
                let (gray, mut violet) = (square(d, cell, [0.9; 3]), square(d, cell, VIOLET));
                violet.blend = Blend::Multiply;
                let mut half = group_of(d, Knockout::Off, vec![violet]);
                half.opacity = 0.5;
                let mut element = group_of(d, Knockout::Off, vec![gray, half, n]);
                element.blend = Blend::Multiply;
                n = group_of(d, Knockout::On, vec![element]);
            }
            n
        })
        .1
    };
    let [a, b, c] = [5, 6, 7].map(drawn);
    assert!(a < b, "{a}, {b}");
    assert_eq!(c - b, b - a, "{a}, {b}, {c} objects drawn");
}

#[test]
fn deeply_nested_translucent_knockouts_release_offscreen_pixels() {
    let mut d = Document::new(100.0, 100.0);
    let blue = square(&mut d, Rect::new(10.0, 10.0, 90.0, 90.0), [0.0, 0.0, 1.0]);
    let n = in_knockout_groups(&mut d, blue, 12, |_, g| g.opacity = 0.5);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut renderer = Renderer::new();
    renderer.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(renderer.offscreen_live, 0);
}

/// A see-through fill or stroke of a knockout group itself knocks out the members below it as far as it
/// paints, over several of them as over one: it mixes with the red square below it either way, and with
/// the white page beside the square.
#[test]
fn a_see_through_paint_of_a_knockout_group_looks_the_same_over_one_member_or_two() {
    let red = Rect::new(10.0, 10.0, 60.0, 60.0);
    let apart = Rect::new(75.0, 75.0, 90.0, 90.0);
    for stroked in [false, true] {
        for members in [vec![red], vec![red, apart]] {
            let count = members.len();
            let (r, _) = draw_new(|d| {
                let squares = members.iter().map(|&at| square(d, at, [1.0, 0.0, 0.0])).collect();
                let mut g = group_of(d, Knockout::On, squares);
                let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
                let (fill, stroke) = if stroked { (Paint::None, blue) } else { (blue, Paint::None) };
                let mut look = Appearance::basic(fill, stroke, 8.0);
                if let Some(fill) = look.fill_mut() {
                    fill.opacity = 0.5;
                }
                if let Some(stroke) = look.stroke_mut() {
                    stroke.opacity = 0.5;
                }
                g.appearance = look.into();
                g
            });
            // Inside the first square: on its fill, or on the half of its stroke that is inside it.
            let over = if stroked { r.pixel(12, 35) } else { r.pixel(35, 35) };
            assert!(close(over, [128, 0, 128, 255]), "stroked: {stroked}, {count} members: {over:?}");
            if stroked {
                assert!(close(r.pixel(8, 35), BLUE_OVER_WHITE), "beside the square, {count} members: {:?}", r.pixel(8, 35));
            }
        }
    }
}

/// A group of a blue square over a red one, both opaque, knocks out the same inside seven more
/// knockout groups as on its own, whatever its opacity, mask and Define Knockout Shape are.
#[test]
fn deeply_nested_knockout_groups_look_as_they_do_alone() {
    let plain: Tweak = |_, _| {};
    let half: Tweak = |_, g| g.opacity = 0.5;
    let half_shape: Tweak = |_, g| (g.opacity, g.knockout_shape) = (0.5, true);
    let masked: Tweak = half_mask;
    let masked_shape: Tweak = |d, g| {
        half_mask(d, g);
        g.knockout_shape = true;
    };
    let hidden: Tweak = |_, g| g.opacity = 0.0;
    for (what, tweak, want) in [
        ("plain", plain, [0, 0, 255, 255]),
        ("half opaque", half, BLUE_OVER_WHITE),
        ("half opaque, defining the shape", half_shape, [128, 0, 128, 255]),
        ("masked", masked, BLUE_OVER_WHITE),
        ("masked, defining the shape", masked_shape, [128, 0, 128, 255]),
        ("0%", hidden, [255, 255, 255, 255]),
    ] {
        for levels in [0, 7] {
            let (r, _) = draw_new(|d| {
                let red = square(d, Rect::new(10.0, 10.0, 60.0, 90.0), [1.0, 0.0, 0.0]);
                let blue = square(d, Rect::new(40.0, 10.0, 90.0, 90.0), [0.0, 0.0, 1.0]);
                let blue = group_of(d, Knockout::Off, vec![blue]);
                let mut blue = group_of(d, Knockout::Off, vec![blue]);
                tweak(d, &mut blue);
                let pair = group_of(d, Knockout::On, vec![red, blue]);
                in_knockout_groups(d, pair, levels, plain)
            });
            let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() <= 6);
            assert!(near(r.pixel(50, 50), want), "{what}, {levels} around: {:?}, want {want:?}", r.pixel(50, 50));
            assert!(near(r.pixel(20, 50), [255, 0, 0, 255]), "{what}, {levels} around, red alone: {:?}", r.pixel(20, 50));
        }
    }
}

#[test]
fn deeply_nested_knockout_layers_in_outline_ignore_opacity() {
    let plain: Tweak = |_, _| {};
    let [shallow, deep] = [0, 7].map(|levels| {
        draw_new(|d| {
            let blue = square(d, Rect::new(10.5, 10.5, 90.5, 90.5), [0.0, 0.0, 1.0]);
            let mut layer = Node::layer(d.alloc_id(), "Outline", LayerColor::Preset(1));
            layer.opacity = 0.5;
            if let NodeKind::Layer { preview, children, .. } = &mut layer.kind {
                *preview = false;
                children.push(Arc::new(blue));
            }
            let g = group_of(d, Knockout::On, vec![layer]);
            in_knockout_groups(d, g, levels, plain)
        })
        .0
        .pixel(10, 50)
    });
    assert_ne!(shallow, [255; 4], "the outline is visible");
    assert!(close(shallow, deep), "shallow: {shallow:?}, deep: {deep:?}");
}

/// Members of a masked element of a deeply nested knockout group blend with each other: a violet
/// Multiply square in a half opaque group multiplies with the orange square below that group.
#[test]
fn members_of_deeply_nested_masked_elements_blend_with_each_other() {
    // Half of orange, half of orange times violet, all of it half masked over white.
    let want = [0, 1, 2].map(|i| (255.0 * (1.0 + ORANGE[i] * (1.0 + VIOLET[i]) / 2.0) / 2.0).round() as i32);
    for levels in [0, 7] {
        let (r, _) = draw_new(|d| {
            let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
            let (red, orange) = (square(d, cell, [1.0, 0.0, 0.0]), square(d, cell, ORANGE));
            let mut violet = square(d, cell, VIOLET);
            violet.blend = Blend::Multiply;
            let mut half = group_of(d, Knockout::Off, vec![violet]);
            half.opacity = 0.5;
            let mut masked = group_of(d, Knockout::Off, vec![orange, half]);
            half_mask(d, &mut masked);
            let pair = group_of(d, Knockout::On, vec![red, masked]);
            in_knockout_groups(d, pair, levels, |_, _| {})
        });
        let px = r.pixel(50, 50);
        assert_eq!(channels_near(px, want), 3, "{levels} around: {px:?}, want {want:?}");
    }
}

/// A Multiply element of a deeply nested knockout group drawn over a copy of its backdrop
/// multiplies with that backdrop and knocks out the element below it. An opacity mask fades it as its
/// opacity does.
#[test]
fn deeply_nested_knockout_elements_blend_with_the_backdrop() {
    let multiplied = [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]);
    let half: Tweak = |_, g| g.opacity = 0.5;
    let faded = [0, 1, 2].map(|i| (ORANGE[i] + multiplied[i]) / 2.0);
    for (what, tweak, want) in [("opaque", (|_, _| {}) as Tweak, multiplied), ("half opaque", half, faded), ("masked", half_mask, faded)] {
        let want = want.map(|v| (v * 255.0).round() as i32);
        for levels in [0, 7] {
            let px = draw_new(|d| blending_knockouts(d, levels, tweak)).0.pixel(50, 50);
            assert_eq!(channels_near(px, want), 3, "{what}, {levels} around: {px:?}, want {want:?}");
        }
    }
}

/// The top element of a knockout group blends with the art below the group, and not with the element
/// below it, where its opacity mask shows it: with nothing when the group is isolated. A leaf and a
/// group do, whether the blend mode is on the masked object, on its fill or on a member, in a whole
/// draw and in one of the part of the page around it. ISO 32000-1, 11.3.5 and 11.4.6.
#[test]
fn masked_elements_blend_with_the_art_below_their_knockout_group() {
    type Make = fn(&mut Document, Blend, Option<bool>) -> Node;
    const CELL: Rect = Rect::new(40.0, 40.0, 60.0, 60.0);
    /// Give `n` a mask that shows half of its left half; its right half is hidden when the mask
    /// clips and shown when it does not. `None` is no mask.
    fn mask_left(d: &mut Document, n: &mut Node, clip: Option<bool>) {
        let Some(clip) = clip else { return };
        let gray = square(d, Rect::new(0.0, 0.0, 50.0, 100.0), [0.5; 3]);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(gray, clip)));
    }
    let leaf: Make = |d, blend, clip| {
        let mut n = square(d, CELL, VIOLET);
        n.blend = blend;
        mask_left(d, &mut n, clip);
        n
    };
    let fill: Make = |d, blend, clip| {
        let mut n = square(d, CELL, VIOLET);
        n.appearance.fill_mut().unwrap().blend = blend;
        mask_left(d, &mut n, clip);
        n
    };
    let group: Make = |d, blend, clip| {
        let violet = square(d, CELL, VIOLET);
        let mut n = group_of(d, Knockout::Off, vec![violet]);
        n.blend = blend;
        mask_left(d, &mut n, clip);
        n
    };
    let member: Make = |d, blend, clip| {
        let mut violet = square(d, CELL, VIOLET);
        violet.blend = blend;
        let mut n = group_of(d, Knockout::Off, vec![violet]);
        mask_left(d, &mut n, clip);
        n
    };
    let masked_member: Make = |d, blend, clip| {
        let mut violet = square(d, CELL, VIOLET);
        violet.blend = blend;
        mask_left(d, &mut violet, clip);
        group_of(d, Knockout::Off, vec![violet])
    };
    let elements = [("leaf", leaf), ("fill", fill), ("group", group), ("member", member), ("masked member", masked_member)];
    for (what, element) in elements {
        for blend in [Blend::Multiply, Blend::Screen] {
            for isolate in [false, true] {
                for clip in [None, Some(true), Some(false)] {
                    let mut d = Document::new(100.0, 100.0);
                    let (orange, red) = (square(&mut d, CELL, ORANGE), square(&mut d, CELL, [1.0, 0.0, 0.0]));
                    // A mask on a member lessens the knockout shape of the element, so the element
                    // below shows through it: it has the color of the art below the group.
                    let below = if what == "masked member" { square(&mut d, CELL, ORANGE) } else { red };
                    let top = element(&mut d, blend, clip);
                    let mut knockout = group_of(&mut d, Knockout::On, vec![below, top]);
                    knockout.isolate = isolate;
                    let layer = d.layers[0].id;
                    d.insert(Some(layer), 0, orange).unwrap();
                    d.insert(Some(layer), 1, knockout).unwrap();
                    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
                    let mut r = Renderer::new();
                    let whole = r.render(&d, 100, 100, Affine::IDENTITY, &opts);
                    let part = r.render(&d, 24, 24, Affine::translate((-38.0, -38.0)), &opts);
                    let mixed = if isolate { VIOLET } else { vectorcraft_color::blend::blend_rgb(blend, ORANGE, VIOLET) };
                    let right = if clip == Some(true) { 0.0 } else { 1.0 };
                    for (x, shown) in [(45, if clip.is_some() { 0.5 } else { 1.0 }), (55, right)] {
                        let want = [0, 1, 2].map(|i| ((ORANGE[i] * (1.0 - shown) + mixed[i] * shown) * 255.0).round() as i32);
                        for (drawn, px) in [("whole", whole.pixel(x, 50)), ("part", part.pixel(x - 38, 12))] {
                            assert_eq!(
                                channels_near(px, want),
                                3,
                                "{what}, {blend:?}, isolated {isolate}, clip {clip:?}, {drawn} at {x}: {px:?}, want {want:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// A masked Multiply element whose mask defines its knockout shape leaves the element below it where
/// the mask fades it, and multiplies with the art below the group elsewhere.
#[test]
fn a_mask_that_defines_the_knockout_shape_keeps_the_blend_mode() {
    let (r, _) = draw_new(|d| {
        let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
        let (orange, red) = (square(d, cell, ORANGE), square(d, cell, [1.0, 0.0, 0.0]));
        let mut violet = square(d, cell, VIOLET);
        (violet.blend, violet.knockout_shape) = (Blend::Multiply, true);
        half_mask(d, &mut violet);
        let knockout = group_of(d, Knockout::On, vec![red, violet]);
        group_of(d, Knockout::Off, vec![orange, knockout])
    });
    let red = [1.0, 0.0, 0.0];
    let want = [0, 1, 2].map(|i| ((red[i] + ORANGE[i] * VIOLET[i]) / 2.0 * 255.0).round() as i32);
    let px = r.pixel(50, 50);
    assert_eq!(channels_near(px, want), 3, "{px:?}, want {want:?}");
}

type MakeNode = fn(&mut Document) -> Node;

/// Violet objects around (50, 50) that hold a blend mode without having one of their own: Multiply on
/// the fill, on the stroke and on the member of a group.
const BLENDING_INSIDE: [(&str, MakeNode); 3] = [
    ("fill", |d| {
        let mut n = square(d, Rect::new(40.0, 40.0, 60.0, 60.0), VIOLET);
        n.appearance.fill_mut().unwrap().blend = Blend::Multiply;
        n
    }),
    ("stroke", |d| {
        let mut n = square(d, Rect::new(50.0, 30.0, 80.0, 70.0), VIOLET);
        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(VIOLET[0], VIOLET[1], VIOLET[2])), 12.0).into();
        n.appearance.stroke_mut().unwrap().blend = Blend::Multiply;
        n
    }),
    ("member", |d| {
        let mut violet = square(d, Rect::new(40.0, 40.0, 60.0, 60.0), VIOLET);
        violet.blend = Blend::Multiply;
        group_of(d, Knockout::Off, vec![violet])
    }),
];

/// What makes an object a group of its own, and how much of the object it shows.
const GROUPED: [(&str, Tweak, f32); 4] = [
    ("plain", |_, _| {}, 1.0),
    (
        "white mask",
        |d, n| {
            let white = square(d, Rect::new(0.0, 0.0, 100.0, 100.0), [1.0; 3]);
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
        },
        1.0,
    ),
    ("half mask", half_mask, 0.5),
    ("half opaque", |_, n| n.opacity = 0.5, 0.5),
];

/// `shown` of color `over` mixed with `under`, in 0 to 255.
fn mixed(under: [f32; 3], over: [f32; 3], shown: f32) -> [i32; 3] {
    [0, 1, 2].map(|i| ((under[i] * (1.0 - shown) + over[i] * shown) * 255.0).round() as i32)
}

/// A Multiply fill, stroke or member of an object one or two groups deep in an element of a knockout
/// group multiplies with the art below the knockout group, and not with the red element below it,
/// when the object has an opacity mask or is half opaque as when it has neither. The mask or the
/// opacity of the object lessens the knockout shape of the element, so half of it leaves half of the
/// red. ISO 32000-1, 11.4.5 and 11.4.6.
#[test]
fn nested_masked_objects_blend_with_the_art_below_the_knockout_group() {
    let multiplied = [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]);
    for (what, object) in BLENDING_INSIDE {
        for (how, tweak, shown) in GROUPED {
            for depth in [1, 2] {
                let (r, _) = draw_new(|d| {
                    let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
                    let (orange, red) = (square(d, cell, ORANGE), square(d, cell, [1.0, 0.0, 0.0]));
                    let mut element = object(d);
                    tweak(d, &mut element);
                    for _ in 0..depth {
                        element = group_of(d, Knockout::Off, vec![element]);
                    }
                    let knockout = group_of(d, Knockout::On, vec![red, element]);
                    group_of(d, Knockout::Off, vec![orange, knockout])
                });
                let (px, want) = (r.pixel(50, 50), mixed([1.0, 0.0, 0.0], multiplied, shown));
                assert_eq!(channels_near(px, want), 3, "{what}, {how}, {depth} deep: {px:?}, want {want:?}");
            }
        }
    }
}

/// A clip group of `members`, set to `knockout`, that area type clips. The type has an orange frame
/// from 10 to 90, painted with `blend`, and a green "I". Also the pixel in the middle of the letter.
fn in_framed_type(d: &mut Document, knockout: Knockout, blend: Blend, members: Vec<Node>) -> (Node, (u32, u32)) {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let style = CharStyle { size: 50.0, fill: Paint::solid(Color::rgb(0.0, 1.0, 0.0)), ..CharStyle::default() };
    let mut text = TextObject::point(craft_geom::Point::ZERO, "I", style);
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)) };
    let mut frame = Appearance::basic(Paint::solid(Color::rgb(ORANGE[0], ORANGE[1], ORANGE[2])), Paint::None, 0.0);
    frame.fill_mut().unwrap().blend = blend;
    text.type_path_paint = Some(Box::new(frame));
    let clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let middle = crate::effects::clip_outline(&clip).unwrap().0.bounding_box().center();
    let children = std::iter::once(clip).chain(members).map(Arc::new).collect();
    let mut g = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    g.knockout = knockout;
    (g, (middle.x as u32, middle.y as u32))
}

/// The members of a clip group that knocks out hide each other and the characters that clip them,
/// and show the frame of the type below them: a half-opaque member mixes with the frame, and a
/// Multiply member multiplies with it. A blend mode on another member or on the frame does not
/// change that, and neither does isolating the group. Without Knockout Group the members show the
/// red member below them.
#[test]
fn members_of_a_knockout_clip_group_show_the_frame_of_the_clipping_type() {
    const ALL: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    type Members = fn(&mut Document) -> Vec<Node>;
    let half: Members = |d| {
        let mut n = square(d, ALL, VIOLET);
        n.opacity = 0.5;
        vec![n]
    };
    let multiply: Members = |d| {
        let mut n = square(d, ALL, VIOLET);
        n.blend = Blend::Multiply;
        vec![n]
    };
    // The Multiply square lies outside the letter.
    let beside: Members = |d| {
        let mut half = square(d, ALL, VIOLET);
        half.opacity = 0.5;
        let mut corner = square(d, Rect::new(85.0, 85.0, 90.0, 90.0), VIOLET);
        corner.blend = Blend::Multiply;
        vec![half, corner]
    };
    let red = [1.0, 0.0, 0.0];
    let over = |under: [f32; 3], multiplies: bool| {
        if multiplies { mixed(under, [0, 1, 2].map(|i| under[i] * VIOLET[i]), 1.0) } else { mixed(under, VIOLET, 0.5) }
    };
    let cases = [
        ("half opaque", Blend::Normal, half, false),
        ("Multiply", Blend::Normal, multiply, true),
        ("half opaque beside Multiply", Blend::Normal, beside, false),
        ("half opaque over a Multiply frame", Blend::Multiply, half, false),
    ];
    for (what, frame, members, multiplies) in cases {
        // Over white, a Multiply group looks as a Normal one.
        let groups = [
            (Knockout::On, false, Blend::Normal),
            (Knockout::On, true, Blend::Normal),
            (Knockout::On, false, Blend::Multiply),
            (Knockout::Off, false, Blend::Normal),
        ];
        for (knockout, isolate, blend) in groups {
            let mut d = Document::new(100.0, 100.0);
            let mut art = vec![square(&mut d, ALL, red)];
            art.extend(members(&mut d));
            let (mut g, (x, y)) = in_framed_type(&mut d, knockout, frame, art);
            (g.isolate, g.blend) = (isolate, blend);
            d.insert(Some(d.layers[0].id), 0, g).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
            let at = Affine::translate((8.0 - f64::from(x), 8.0 - f64::from(y)));
            let part = Renderer::new().render(&d, 16, 16, at, &opts);
            let want = over(if knockout == Knockout::On { ORANGE } else { red }, multiplies);
            for (drawn, px) in [("whole", whole.pixel(x, y)), ("part", part.pixel(8, 8))] {
                assert_eq!(channels_near(px, want), 3, "{what}, {knockout:?}, isolated {isolate}, {blend:?}, {drawn}: {px:?}, want {want:?}");
            }
            let corner = whole.pixel(12, 88);
            assert_eq!(channels_near(corner, mixed(ORANGE, ORANGE, 1.0)), 3, "{what}, {knockout:?}: the frame outside the letter is {corner:?}");
        }
    }
}

/// In a view that the clipping letter fills, a half-opaque member of a knockout clip group with a
/// Multiply square in it still multiplies with the frame of the type.
#[test]
fn a_view_inside_the_clipping_letter_blends_nested_members_with_the_frame() {
    let mut d = Document::new(100.0, 100.0);
    let all = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (red, mut violet) = (square(&mut d, all, [1.0, 0.0, 0.0]), square(&mut d, all, VIOLET));
    violet.blend = Blend::Multiply;
    let mut half = group_of(&mut d, Knockout::Off, vec![violet]);
    half.opacity = 0.5;
    let (g, (x, y)) = in_framed_type(&mut d, Knockout::On, Blend::Normal, vec![red, half]);
    d.insert(Some(d.layers[0].id), 0, g).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let zoomed = Affine::translate((8.0, 8.0)) * Affine::scale(16.0) * Affine::translate((-f64::from(x) - 0.5, -f64::from(y) - 0.5));
    let want = mixed(ORANGE, [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]), 0.5);
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(x, y);
    let inside = Renderer::new().render(&d, 16, 16, zoomed, &opts).pixel(8, 8);
    for (drawn, px) in [("whole", whole), ("inside", inside)] {
        assert_eq!(channels_near(px, want), 3, "{drawn}: {px:?}, want {want:?}");
    }
}

/// At the edges of the clipping letter the top member of a knockout clip group mixes with the frame
/// alone: the red member that it hides leaves no fringe.
#[test]
fn a_hidden_member_leaves_no_fringe_at_the_edge_of_the_clipping_letter() {
    let mut d = Document::new(100.0, 100.0);
    let all = Rect::new(0.0, 0.0, 100.0, 100.0);
    let (red, mut violet) = (square(&mut d, all, [1.0, 0.0, 0.0]), square(&mut d, all, VIOLET));
    violet.blend = Blend::Multiply;
    let (g, (x, y)) = in_framed_type(&mut d, Knockout::On, Blend::Normal, vec![red, violet]);
    d.insert(Some(d.layers[0].id), 0, g).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut partly = 0;
    for shift in [0.0, 0.25, 0.5, 0.75] {
        let r = Renderer::new().render(&d, 101, 100, Affine::translate((shift, 0.0)), &opts);
        // From inside the left edge of the frame, past the right edge of the letter.
        for column in 12..=x + 10 {
            let px = r.pixel(column, y);
            // How much of the pixel the letter covers, from its red: 1 is the frame and 0.6 the member.
            let cover = (1.0 - f32::from(px[0]) / 255.0) / (ORANGE[0] - ORANGE[0] * VIOLET[0]);
            partly += u32::from(cover > 0.2 && cover < 0.8);
            let want = mixed(ORANGE, [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]), cover);
            assert_eq!(channels_near(px, want), 3, "shifted {shift}, column {column}: {px:?}, want {want:?}");
        }
    }
    assert!(partly > 0, "no pixel is partly covered by the letter");
}

/// A knockout clip group of a red square and a Multiply violet one above it, which a path from
/// x 20.5 to 80.25 clips.
fn clipped_by_path(d: &mut Document) -> Node {
    let all = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.5, 10.0, 80.25, 90.0)), Appearance::default());
    clip.set_clipping_path(true);
    let (red, mut violet) = (square(d, all, [1.0, 0.0, 0.0]), square(d, all, VIOLET));
    violet.blend = Blend::Multiply;
    let children = [clip, red, violet].into_iter().map(Arc::new).collect();
    let mut g = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    g.knockout = Knockout::On;
    g
}

/// At the edges of a clipping path without a frame the top member of a knockout clip group mixes with
/// the art below the group alone: the red member that it hides leaves no fringe. An isolated group and
/// one in another knockout group draw the same edge.
#[test]
fn a_hidden_member_leaves_no_fringe_at_the_edge_of_a_clipping_path() {
    let multiplied = [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]);
    let plain: Tweak = |_, _| {};
    for (what, isolate, levels, shown) in
        [("on the art below", false, 0, multiplied), ("isolated", true, 0, VIOLET), ("in a knockout group", false, 1, multiplied)]
    {
        let (r, _) = draw_new(|d| {
            let below = square(d, Rect::new(0.0, 0.0, 100.0, 100.0), ORANGE);
            let mut g = clipped_by_path(d);
            g.isolate = isolate;
            let n = in_knockout_groups(d, g, levels, plain);
            group_of(d, Knockout::Off, vec![below, n])
        });
        for (column, cover) in [(19, 0.0), (20, 0.5), (50, 1.0), (80, 0.25), (81, 0.0)] {
            let (px, want) = (r.pixel(column, 50), mixed(ORANGE, shown, cover));
            assert_eq!(channels_near(px, want), 3, "{what}, column {column}: {px:?}, want {want:?}");
        }
    }
}

/// A clip group that knocks out, as an element of other knockout groups, isolated or not, keeps the
/// frame of the type that clips it under a Multiply member.
#[test]
fn a_nested_knockout_clip_group_keeps_the_frame_of_the_clipping_type() {
    let want = mixed(ORANGE, [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]), 1.0);
    let isolated: Tweak = |_, n| n.isolate = true;
    let plain: Tweak = |_, _| {};
    for (what, tweak) in [("plain", plain), ("isolated", isolated)] {
        for levels in [1, 2, crate::group::MAX_KNOCKOUT_PASSES as usize + 1] {
            let mut d = Document::new(100.0, 100.0);
            let all = Rect::new(0.0, 0.0, 100.0, 100.0);
            let (red, mut violet) = (square(&mut d, all, [1.0, 0.0, 0.0]), square(&mut d, all, VIOLET));
            violet.blend = Blend::Multiply;
            let (g, (x, y)) = in_framed_type(&mut d, Knockout::On, Blend::Normal, vec![red, violet]);
            let n = in_knockout_groups(&mut d, g, levels, tweak);
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            // The frame is larger than the document, so every level has room for its own pixels.
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let px = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &opts).pixel(x, y);
            assert_eq!(channels_near(px, want), 3, "{what}, {levels} levels: {px:?}, want {want:?}");
        }
    }
}

/// Clipping type that lies between the members of a knockout clip group or above them, marked as its
/// clipping path, shows its frame below a Multiply member as it does under them, also when the clip
/// group is an element of another knockout group.
#[test]
fn a_knockout_clip_group_shows_the_frame_wherever_its_clipping_type_lies() {
    let want = mixed(ORANGE, [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]), 1.0);
    let plain: Tweak = |_, _| {};
    for index in [0, 1, 2] {
        for levels in [0, 1] {
            let mut d = Document::new(100.0, 100.0);
            let all = Rect::new(0.0, 0.0, 100.0, 100.0);
            let (red, mut violet) = (square(&mut d, all, [1.0, 0.0, 0.0]), square(&mut d, all, VIOLET));
            violet.blend = Blend::Multiply;
            let (mut g, (x, y)) = in_framed_type(&mut d, Knockout::On, Blend::Normal, vec![red, violet]);
            let members = g.children_mut().unwrap();
            let mut clip = members.remove(0);
            Arc::make_mut(&mut clip).set_clipping_path(true);
            members.insert(index, clip);
            assert_eq!(g.clipping_path_index(), Some(index));
            let n = in_knockout_groups(&mut d, g, levels, plain);
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let r = Renderer::new().render(&d, 300, 300, Affine::IDENTITY, &opts);
            let (inside, outside) = (r.pixel(x, y), r.pixel(12, 88));
            assert_eq!(channels_near(inside, want), 3, "at {index}, {levels} levels: {inside:?}, want {want:?}");
            let frame = mixed(ORANGE, ORANGE, 1.0);
            assert_eq!(channels_near(outside, frame), 3, "at {index}, {levels} levels: the frame outside the letter is {outside:?}");
        }
    }
}

/// In an element of an isolated knockout group, on its own and inside seven more knockout groups,
/// the same objects multiply with the orange square below them in the element. A half-opaque element
/// whose opacity defines its knockout shape leaves half of the red square below it.
#[test]
fn nested_masked_objects_blend_inside_an_element_without_a_backdrop() {
    let multiplied = [0, 1, 2].map(|i| ORANGE[i] * VIOLET[i]);
    for (what, object) in BLENDING_INSIDE {
        for (how, tweak, shown) in GROUPED {
            let draw = |levels, half_shape: bool| {
                draw_new(|d| {
                    let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
                    let (red, orange) = (square(d, cell, [1.0, 0.0, 0.0]), square(d, cell, ORANGE));
                    let mut top = object(d);
                    tweak(d, &mut top);
                    let mut element = group_of(d, Knockout::Off, vec![orange, top]);
                    if half_shape {
                        (element.opacity, element.knockout_shape) = (0.5, true);
                    }
                    let mut knockout = group_of(d, Knockout::On, vec![red, element]);
                    knockout.isolate = true;
                    in_knockout_groups(d, knockout, levels, |_, _| {})
                })
            };
            let blended = [0, 1, 2].map(|i| ORANGE[i] * (1.0 - shown) + multiplied[i] * shown);
            for levels in [0, 7] {
                for (half_shape, part) in [(false, 1.0), (true, 0.5)] {
                    let (px, want) = (draw(levels, half_shape).0.pixel(50, 50), mixed([1.0, 0.0, 0.0], blended, part));
                    assert_eq!(channels_near(px, want), 3, "{what}, {how}, {levels} around, half shape {half_shape}: {px:?}, want {want:?}");
                }
            }
            let [a, b, c] = [6, 9, 12].map(|levels| draw(levels, false).1);
            assert!(a < b, "{what}, {how}: {a}, {b}");
            assert_eq!(c - b, b - a, "{what}, {how}: {a}, {b}, {c} objects drawn");
        }
    }
}

/// Between the object and the knockout group, an isolated group keeps the object from the art below,
/// and a knockout group gives it the backdrop of that group: the green square below it in the same
/// element, or the art below the outer knockout group when it is an element itself.
#[test]
fn groups_between_choose_what_a_nested_masked_object_blends_with() {
    const GREEN: [f32; 3] = [0.4, 0.9, 0.7];
    let multiplied = |under: [f32; 3]| [0, 1, 2].map(|i| under[i] * VIOLET[i]);
    for (what, object) in BLENDING_INSIDE {
        for (how, tweak, shown) in GROUPED.into_iter().filter(|(.., shown)| *shown == 1.0) {
            for (between, want) in [("isolated", VIOLET), ("knockout member", multiplied(GREEN)), ("knockout element", multiplied(ORANGE))] {
                let (r, _) = draw_new(|d| {
                    let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
                    let (orange, red) = (square(d, cell, ORANGE), square(d, cell, [1.0, 0.0, 0.0]));
                    let mut top = object(d);
                    tweak(d, &mut top);
                    let mut element = group_of(d, Knockout::Off, vec![top]);
                    if between == "isolated" {
                        element.isolate = true;
                        element = group_of(d, Knockout::Off, vec![element]);
                    } else {
                        let blue = square(d, cell, [0.0, 0.0, 1.0]);
                        element = group_of(d, Knockout::On, vec![blue, element]);
                    }
                    if between == "knockout member" {
                        let green = square(d, cell, GREEN);
                        element = group_of(d, Knockout::Off, vec![green, element]);
                    }
                    let knockout = group_of(d, Knockout::On, vec![red, element]);
                    group_of(d, Knockout::Off, vec![orange, knockout])
                });
                let (px, want) = (r.pixel(50, 50), mixed([0.0; 3], want, shown));
                assert_eq!(channels_near(px, want), 3, "{what}, {how}, {between}: {px:?}, want {want:?}");
            }
        }
    }
}

/// Five masked squares of one element copy their backdrop once each when a blend mode is inside them,
/// besides the copy that the knockout group takes. A blend mode on the masked squares themselves needs
/// no copy of their own there, and nothing is copied when every blend mode is Normal. Outside a
/// knockout group each masked square with a blend mode copies its backdrop. No offscreen pixels stay
/// charged.
#[test]
fn nested_masked_objects_copy_only_the_backdrops_they_blend_with() {
    let normal: Tweak = |_, _| {};
    let own: Tweak = |_, n| n.blend = Blend::Multiply;
    let fill: Tweak = |_, n| n.appearance.fill_mut().unwrap().blend = Blend::Multiply;
    let copied = || crate::group::BACKDROPS_COPIED.with(std::cell::Cell::get);
    for (what, tweak, masked, knockout, want) in [
        ("Normal", normal, true, Knockout::On, 0),
        ("Multiply objects", own, true, Knockout::On, 1),
        ("Multiply fills", fill, true, Knockout::On, 6),
        ("Multiply fills without a mask", fill, false, Knockout::On, 1),
        ("Multiply objects, no knockout group", own, true, Knockout::Off, 5),
        ("Multiply fills, no knockout group", fill, true, Knockout::Off, 5),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let (orange, red) = (square(&mut d, page, ORANGE), square(&mut d, Rect::new(0.0, 40.0, 100.0, 60.0), [1.0, 0.0, 0.0]));
        let mut squares = Vec::new();
        for i in 0..5 {
            let x = 5.0 + 20.0 * f64::from(i);
            let mut violet = square(&mut d, Rect::new(x, 45.0, x + 10.0, 55.0), VIOLET);
            tweak(&mut d, &mut violet);
            if masked {
                half_mask(&mut d, &mut violet);
            }
            squares.push(violet);
        }
        let element = group_of(&mut d, Knockout::Off, squares);
        let group = group_of(&mut d, knockout, vec![red, element]);
        let art = group_of(&mut d, Knockout::Off, vec![orange, group]);
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        let mut r = Renderer::new();
        let before = copied();
        r.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(copied() - before, want, "{what}");
        assert_eq!(r.offscreen_live, 0, "{what}");
    }
}

/// A masked Multiply member of a group multiplies with the member below it, and as strongly when an
/// effect of the group filters the pixels of its members.
#[test]
fn masked_members_blend_in_a_group_with_a_pixel_effect() {
    let want = [0, 1, 2].map(|i| (ORANGE[i] * (1.0 + VIOLET[i]) / 2.0 * 255.0).round() as i32);
    for effect in [None, Some("blur.gaussian"), Some("stylize.feather")] {
        let (r, _) = draw_new(|d| {
            let cell = Rect::new(20.0, 20.0, 80.0, 80.0);
            let (orange, mut violet) = (square(d, cell, ORANGE), square(d, cell, VIOLET));
            violet.blend = Blend::Multiply;
            half_mask(d, &mut violet);
            let mut group = group_of(d, Knockout::Off, vec![orange, violet]);
            if let Some(id) = effect {
                let params = serde_json::json!({"radius": 3});
                group.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
            }
            group
        });
        let px = r.pixel(50, 50);
        assert_eq!(channels_near(px, want), 3, "{effect:?}: {px:?}, want {want:?}");
    }
}

/// A layer that its Layer Options draw in Outline ignores its blend mode in a knockout group, with an
/// opacity mask too.
#[test]
fn masked_layers_in_outline_ignore_their_blend_mode() {
    let [normal, screen] = [Blend::Normal, Blend::Screen].map(|blend| {
        draw_new(|d| {
            let page = Rect::new(0.0, 0.0, 100.0, 100.0);
            let orange = square(d, page, ORANGE);
            let blue = square(d, Rect::new(10.5, 10.5, 90.5, 90.5), [0.0, 0.0, 1.0]);
            let mut layer = Node::layer(d.alloc_id(), "Outline", LayerColor::Preset(1));
            layer.blend = blend;
            let white = square(d, page, [1.0; 3]);
            layer.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
            if let NodeKind::Layer { preview, children, .. } = &mut layer.kind {
                *preview = false;
                children.push(Arc::new(blue));
            }
            let knockout = group_of(d, Knockout::On, vec![layer]);
            group_of(d, Knockout::Off, vec![orange, knockout])
        })
        .0
    });
    assert!(!close(normal.pixel(10, 50), normal.pixel(50, 50)), "the outline is visible: {:?}", normal.pixel(10, 50));
    assert!(close(screen.pixel(10, 50), normal.pixel(10, 50)), "{:?}, want {:?}", screen.pixel(10, 50), normal.pixel(10, 50));
}

/// Type with a Multiply fill and a path with a Multiply shadow, as elements of a deeply nested
/// knockout group, multiply with the art below that group.
#[test]
fn deeply_nested_type_and_shadows_blend_with_the_backdrop() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let type_fill: fn(&mut Document) -> Node = |d| {
        let style = CharStyle { size: 32.0, fill: Paint::None, ..Default::default() };
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(45.0, 62.0), "I", style))));
        let mut paint = Appearance::basic(Paint::solid(Color::rgb(VIOLET[0], VIOLET[1], VIOLET[2])), Paint::None, 0.0);
        for item in &mut paint.items {
            if let AppearanceItem::Fill(f) = item {
                f.blend = Blend::Multiply;
            }
        }
        n.appearance = paint.into();
        n
    };
    let shadow: fn(&mut Document) -> Node = |d| {
        let mut n = square(d, Rect::new(42.0, 48.0, 46.0, 52.0), [0.0, 1.0, 0.0]);
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"mode": "multiply", "color": "#9980ff", "x": 10, "y": 0, "blur": 0, "opacity": 100}),
            visible: true,
        });
        n
    };
    let want = [0, 1, 2].map(|i| (ORANGE[i] * VIOLET[i] * 255.0).round() as i32);
    let multiplied = |px: [u8; 4]| channels_near(px, want) == 3;
    for (what, element) in [("type", type_fill), ("shadow", shadow)] {
        let [alone, deep] = [0, 5].map(|levels| {
            draw_new(|d| {
                let cell = Rect::new(40.0, 40.0, 60.0, 60.0);
                let (orange, red) = (square(d, cell, ORANGE), square(d, cell, [1.0, 0.0, 0.0]));
                // The blend mode of a member gives the knockout group a copy of its backdrop.
                let mut corner = square(d, Rect::new(40.0, 40.0, 42.0, 42.0), VIOLET);
                corner.blend = Blend::Multiply;
                let element = element(d);
                let knockout = group_of(d, Knockout::On, vec![red, corner, element]);
                in_blending_groups(d, vec![orange, knockout], levels)
            })
            .0
        });
        let painted: Vec<_> = (44..60).flat_map(|x| (44..60).map(move |y| (x, y))).filter(|&(x, y)| multiplied(alone.pixel(x, y))).collect();
        assert!(!painted.is_empty(), "{what}: nothing multiplies with the backdrop");
        for (x, y) in painted {
            assert!(multiplied(deep.pixel(x, y)), "{what} at {x}, {y}: {:?}, want {want:?}", deep.pixel(x, y));
        }
    }
}

/// The black guide of a Multiply element of a knockout group shows over the ink below the group in a
/// single colored plate, with and without an opacity mask that shows the whole element.
#[test]
fn deeply_nested_knockout_elements_keep_blended_guides_visible_in_separations() {
    let proof = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let opts = RenderOptions {
        proof: Some(proof),
        overprint_preview: true,
        artboards: true,
        color_single_plate: true,
        guide: ([0; 3], false),
        ..Default::default()
    };
    for (levels, masked) in [(0, false), (7, false), (0, true), (7, true)] {
        let mut d = Document::new_with_mode(100.0, 100.0, vectorcraft_doc::ColorMode::Cmyk);
        let ink = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)),
            Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let mut guide = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(45.5, 44.5, 54.5, 55.5)), Appearance::default());
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let inner = group_of(&mut d, Knockout::Off, vec![guide]);
        let mut blended = group_of(&mut d, Knockout::Off, vec![inner]);
        blended.blend = Blend::Multiply;
        if masked {
            let white = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), [1.0; 3]);
            blended.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
        }
        let knockout = group_of(&mut d, Knockout::On, vec![blended]);
        let mut n = group_of(&mut d, Knockout::Off, vec![ink, knockout]);
        (n.blend, n.isolate) = (Blend::Multiply, true);
        for _ in 0..levels {
            let knockout = group_of(&mut d, Knockout::On, vec![n]);
            n = group_of(&mut d, Knockout::Off, vec![knockout]);
            (n.blend, n.isolate) = (Blend::Multiply, true);
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
        let [red, green, blue, _] = r.pixel(50, 44);
        assert!(red.max(green).max(blue) < 50, "{levels} around, masked {masked}: the guide is black, got {red}, {green}, {blue}");
        let [red, green, blue, _] = r.pixel(50, 50);
        assert!(green > red + 20 && blue > red + 20, "{levels} around, masked {masked}: the artwork shows Cyan, got {red}, {green}, {blue}");
    }
}
