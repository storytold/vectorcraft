//! Blend modes inside groups that SVG isolates (#14047). The colors expected are those Chromium
//! draws for the same SVGs.

use craft_geom::{Rect, shapes};
use std::sync::Arc;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, Node, NodeKind, OpacityMask};
use vectorcraft_svg::{ExportOptions, base64_encode, export, import};
use vectorcraft_testkit::raster::{assert_similar, render_artboard};

const DEFS: &str = r##"<defs>
    <clipPath id="clip"><rect width="40" height="40"/></clipPath>
    <clipPath id="box" clipPathUnits="objectBoundingBox"><rect width="1" height="1"/></clipPath>
    <mask id="mask"><rect width="40" height="40" fill="white"/></mask>
    <filter id="blur" x="0" y="0" width="1" height="1"><feGaussianBlur stdDeviation="0.01"/></filter>
    <symbol id="symbol" viewBox="0 0 40 40"><rect width="40" height="40" fill="cyan" style="mix-blend-mode:multiply"/></symbol>
    </defs><rect width="40" height="40" fill="yellow"/>"##;

/// Cyan that multiplies with what is below it.
const CYAN: &str = r#"<rect width="40" height="40" fill="cyan" style="mix-blend-mode:multiply"/>"#;

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40">{DEFS}{body}</svg>"#)
}

/// Does the cyan in `body` multiply with the yellow below it (green), or not (cyan)?
fn mixes(body: &str) -> bool {
    let [r, g, b, _] = render_artboard(&import(&svg(body)).unwrap()).pixel(20, 20);
    assert!(r < 4 && g > 250 && !(4..=250).contains(&b), "{body}: {r} {g} {b}");
    b < 4
}

#[test]
fn art_in_a_group_svg_isolates_does_not_blend_with_the_art_below() {
    let groups = [
        r#"style="isolation:isolate""#,
        r#"opacity=".999""#,
        r##"clip-path="url(#clip)""##,
        r##"clip-path="url(#box)""##,
        r##"mask="url(#mask)""##,
        r##"filter="url(#blur)""##,
    ];
    for group in groups {
        assert!(!mixes(&format!("<g {group}>{CYAN}</g>")), "{group}");
        assert!(!mixes(&format!(r#"<g id="named" {group}><g><g transform="translate(1 0)">{CYAN}</g></g><path d="M0 0h1v1z"/></g>"#)), "{group}");
    }
    // The bounding box of a second one, whose clip path usvg names itself.
    let boxed = format!(r##"<g clip-path="url(#box)">{CYAN}</g>"##);
    assert!(!mixes(&format!(r##"<g clip-path="url(#box)"><path d="M0 0h1v1z"/></g>{boxed}"##)));
    for u in [r#"opacity=".999""#, r#"style="isolation:isolate""#, r##"clip-path="url(#clip)""##] {
        assert!(!mixes(&format!(r##"<use xlink:href="#symbol" width="40" height="40" {u}/>"##)), "{u}");
    }
    // All groups are layers here.
    let layers = format!(r#"<g id="A"><rect width="40" height="40" fill="yellow"/></g><g id="B" style="isolation:isolate">{CYAN}</g>"#);
    let layers = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{layers}</svg>"#);
    let layers = import(&layers).unwrap();
    assert_eq!(layers.layers.len(), 2);
    assert!(render_artboard(&layers).pixel(20, 20)[2] > 250, "a layer");
    // Loose type after an isolated layer goes in that layer, and still blends with the one below.
    let text = r#"<text y="60" font-size="90" fill="cyan" style="mix-blend-mode:multiply">MMM</text>"#;
    let loose = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><g id="A"><rect width="40" height="40" fill="yellow"/></g><g id="B" style="isolation:isolate"><rect width="1" height="1"/></g>{text}</svg>"#
    );
    let loose = import(&loose).unwrap();
    let (mut around, mut blended) = (vec![], 0);
    loose.walk(|n| blended += usize::from(n.blend != BlendMode::Normal));
    loose.walk(|n| around.extend((n.isolate && n.children().is_some_and(|c| c.iter().any(|c| c.blend != BlendMode::Normal))).then_some(n.id)));
    assert!(loose.layers.len() == 2 && blended == 1 && around.is_empty(), "{:?}", loose.layers);
}

#[test]
fn an_svg_image_is_isolated() {
    let inner = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{CYAN}</svg>"#);
    let image = |svg: &str| format!(r#"<image width="40" height="40" href="data:image/svg+xml;base64,{}"/>"#, base64_encode(svg.as_bytes()));
    assert!(!mixes(&image(&inner)));
    // In it, viewports don't isolate.
    let viewports = [r##"<use xlink:href="#symbol" width="40" height="40"/>"##.to_string(), format!(r#"<svg width="40" height="40">{CYAN}</svg>"#)];
    for body in viewports {
        assert!(mixes(&image(&svg(&body))), "{body}");
    }
}

/// A plain or moved group, and the viewport of an `<svg>` or a symbol, which cuts its art as a clip
/// path does.
#[test]
fn art_in_other_groups_still_blends_with_the_art_below() {
    for group in ["", r#"id="named""#, r#"opacity="1""#, r#"transform="translate(1 0)""#, r#"style="mix-blend-mode:normal""#] {
        assert!(mixes(&format!("<g {group}>{CYAN}</g>")), "{group}");
    }
    assert!(mixes(&format!(r#"<svg width="40" height="40">{CYAN}</svg>"#)));
    let symbol = r##"<use xlink:href="#symbol" width="40" height="40"/>"##;
    assert!(mixes(symbol));
    // usvg doesn't read this clip path, and gives its id to the symbol's viewport.
    assert!(mixes(&format!(r#"<metadata><clipPath id="clipPath1"/></metadata>{symbol}"#)));
    assert!(mixes(&format!(r#"<g style="mix-blend-mode:multiply">{CYAN}</g>"#)), "the group's own blend mode");
}

/// Isolate Blending is only on where it changes something, and groups fold as they did.
#[test]
fn groups_with_nothing_that_blends_come_in_as_before() {
    let plain = r#"<rect width="40" height="40"/>"#;
    // The blending one in it is isolated already.
    let inner = format!(r#"<g id="inner" opacity=".5">{CYAN}{plain}</g>"#);
    let doc = import(&svg(&format!(r#"<g opacity=".5">{plain}</g><g id="outer" opacity=".5">{plain}{inner}</g>"#))).unwrap();
    let (mut isolated, mut groups) = (vec![], 0);
    doc.walk(|n| {
        groups += usize::from(matches!(n.kind, NodeKind::Group { .. }));
        isolated.extend(n.isolate.then(|| n.name.clone().unwrap_or_default()));
    });
    assert_eq!((isolated, groups), (vec!["inner".to_string()], 2));
}

/// On the canvas, a translucent, clipped or masked group is only isolated with Isolate Blending on.
/// Browsers always isolate it, so export marks the group for import.
#[test]
fn groups_that_are_not_isolated_come_back_from_svg_as_they_were() {
    let mut d = Document::new(40.0, 40.0);
    let rect = |d: &mut Document, x: f64, color: Color| {
        let path = shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 40.0));
        Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    };
    let yellow = Node::group(d.alloc_id(), [0.0, 20.0].map(|x| Arc::new(rect(&mut d, x, Color::rgb8(255, 255, 0)))).into());
    let mut cyan = rect(&mut d, 10.0, Color::rgb8(0, 255, 255));
    cyan.blend = BlendMode::Multiply;
    let other = rect(&mut d, 0.0, Color::rgb8(255, 0, 255));
    let art = [Arc::new(other), Arc::new(cyan)];
    // The clipping path, without paint or with a stroke, which is drawn over what it clips.
    let clip = |d: &mut Document, painted: bool| {
        let paint = if painted { Paint::solid(Color::rgb8(200, 255, 200)) } else { Paint::None };
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 35.0, 35.0)), Appearance::basic(Paint::None, paint, 2.0));
        if let NodeKind::Path { clipping, .. } = &mut n.kind {
            *clipping = true;
        }
        Arc::new(n)
    };
    type Change = fn(&mut Node, &mut Document);
    let cases: [(&str, Option<bool>, Change); 7] = [
        ("translucent", None, |n, _| n.opacity = 0.5),
        ("named", None, |n, _| (n.opacity, n.name) = (0.5, Some("Named".into()))),
        ("darken", None, |n, _| n.blend = BlendMode::Darken),
        ("clipped", Some(false), |_, _| {}),
        ("clipped by a painted path", Some(true), |_, _| {}),
        ("shadowed", None, |n, _| {
            n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        }),
        ("masked", None, |n, d| {
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0));
            let art = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::rgb8(255, 255, 255)), Paint::None, 0.0));
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        }),
    ];
    for (name, clipped, change) in cases {
        for isolate in [false, true] {
            let mut d = d.clone();
            let children = clipped.map(|painted| clip(&mut d, painted)).into_iter().chain(art.iter().cloned()).collect();
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: clipped.is_some() });
            group.isolate = isolate;
            change(&mut group, &mut d);
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, yellow.clone()).unwrap();
            d.insert(Some(layer), usize::MAX, group).unwrap();
            let svg = export(&d, &ExportOptions::default());
            assert_eq!(svg.contains("data-vc-blend-through"), !isolate, "{name}: {svg}");
            assert_similar(&render_artboard(&import(&svg).unwrap()), &render_artboard(&d), 4.0, 0.01);
        }
    }
}

/// The same for a fill with an effect and a blend mode of its own.
#[test]
fn a_blended_fill_with_an_effect_comes_back_from_svg_as_it_was() {
    let mut d = Document::new(40.0, 40.0);
    let layer = d.layers[0].id;
    for (x, color) in [(0.0, Color::rgb8(255, 255, 0)), (5.0, Color::rgb8(0, 255, 255))] {
        let path = shapes::rectangle(Rect::new(x, 0.0, x + 30.0, 40.0));
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        if x > 0.0
            && let AppearanceItem::Fill(fill) = &mut n.appearance.items[0]
        {
            fill.blend = BlendMode::Multiply;
            fill.effects.push(Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        }
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    let back = import(&export(&d, &ExportOptions::default())).unwrap();
    assert_similar(&render_artboard(&back), &render_artboard(&d), 4.0, 0.01);
}
