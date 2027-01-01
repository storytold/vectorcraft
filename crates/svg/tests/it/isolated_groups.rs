//! Blend modes inside groups that SVG isolates (#14047). The colors expected are those Chromium
//! draws for the same SVGs.

use craft_geom::{Affine, Point, Rect, shapes};
use std::sync::Arc;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, Node, NodeKind, OpacityMask, Symbol, TextKind, TextObject};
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
    mixes_at(body, 20)
}

/// [`mixes`], at `x` in the middle row.
fn mixes_at(body: &str, x: u32) -> bool {
    let [r, g, b, _] = render_artboard(&import(&svg(body)).unwrap()).pixel(x, 20);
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
    // It names one with percentages itself too, in a viewport of another size.
    let percent = r#"<clipPath id="percent"><rect width="100%" height="100%"/></clipPath>"#;
    let clipped = |size: u32, art: &str| format!(r##"<svg width="{size}" height="{size}"><g clip-path="url(#percent)">{art}</g></svg>"##);
    assert!(!mixes(&format!("{percent}{}{}", clipped(10, r#"<path d="M0 0h1v1z"/>"#), clipped(40, CYAN))));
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
    // Its own clip paths do, whatever their ids, and groups our export marked don't.
    let clipped = format!(r##"<clipPath id="clipPath7"><rect width="40" height="40"/></clipPath><g clip-path="url(#clipPath7)">{CYAN}</g>"##);
    assert!(!mixes(&image(&svg(&clipped))));
    let marked = |id: &str| format!(r#"<g {id} opacity=".999" data-vc-blend-through="true">{CYAN}</g>"#);
    for id in ["", r#"id="named""#] {
        let marked = marked(id);
        assert!(mixes(&image(&svg(&marked))), "{id}");
        // The marks and clip paths are those of each file.
        assert!(mixes(&format!("{}{marked}", image(&svg("")))), "{id}");
    }
    // So do those in each copy of a pattern, which usvg fits to the box of each object.
    for (art, mixed) in [(marked(""), true), (clipped, false)] {
        let body = format!(
            r##"<pattern id="p" width="1" height="1">{}</pattern>
            <rect width="20" height="40" fill="url(#p)"/><rect x="20" width="20" height="40" fill="url(#p)"/>"##,
            image(&svg(&art))
        );
        assert_eq!([mixes_at(&body, 10), mixes_at(&body, 30)], [mixed; 2], "{art}");
    }
    let selected = format!(r#"<style>g:first-child, g[id]{{display:none}}</style><g opacity=".999" data-vc-blend-through="true">{CYAN}</g>"#);
    assert!(mixes(&image(&svg(&selected))), "nothing is written that a selector matches");
    // Rules that would hide what is written, or undo it.
    for (rules, style) in [
        ("path{display:none}", ""),
        ("path{display:none!important}", ""),
        ("path{transform:scale(0)!important}clipPath{clip-path:url(#none)!important}svg{visibility:visible}", ""),
        ("g{clip-path:none!important}", ""),
        ("", "clip-path:none!important"),
        ("g{clip-path:none!important}", "fill:red;clip-path:none!important"),
    ] {
        let ruled = format!(r#"<style>{rules}</style><g opacity=".999" style="{style}" data-vc-blend-through="true">{CYAN}</g>"#);
        assert!(mixes(&ruled) && mixes(&image(&svg(&ruled))), "{rules} {style}");
    }
    // Attributes of an element around the image stay there.
    let rect = r#"<rect width="9" height="9" p:pen="2" xmlns:p="urn:plotter"/>"#;
    let marked = format!(r#"<g opacity=".5" data-vc-blend-through="true">{CYAN}{CYAN}</g>"#);
    let doc = import(&svg(&format!("{rect}{}", image(&svg(&marked))))).unwrap();
    let mut pens = 0;
    doc.walk(|n| pens += n.extras().attrs.as_ref().map_or(0, |a| a.foreign.len()));
    assert_eq!(pens, 1);
}

/// The properties may come from a CSS variable, in an SVG image too.
#[test]
fn a_variable_that_isolates_a_group_or_blends_its_art_counts() {
    let cyan = r#"<rect width="40" height="40" fill="cyan" style="mix-blend-mode:var(--blend)"/>"#;
    let sheet = "<style>:root{--blend:multiply;--opacity:.999;--isolation:isolate}</style>";
    let image = |body: &str| {
        let inner = svg(&format!("{sheet}{body}"));
        format!(r#"<image width="40" height="40" href="data:image/svg+xml;base64,{}"/>"#, base64_encode(inner.as_bytes()))
    };
    // The last group is marked as not isolated, and has no id.
    for (group, blends) in [
        ("", true),
        (r#"style="isolation:var(--isolation)""#, false),
        (r#"opacity="var(--opacity)""#, false),
        (r#"style="opacity:var(--none, .999)""#, false),
        (r#"style="opacity:var(--opacity)" data-vc-blend-through="true""#, true),
    ] {
        let body = format!("<g {group}>{cyan}</g>");
        assert_eq!(mixes(&format!("{sheet}{body}")), blends, "{group}");
        assert_eq!(mixes(&image(&body)), blends, "in an image: {group}");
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
            // Isolated or not, the art blends with the paint of the clipping path in the group.
            assert_eq!(svg.contains("data-vc-blend-through"), !isolate || clipped == Some(true), "{name}: {svg}");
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

/// Area type that clips, with a filled frame: the art blends with the frame's fill, which is written
/// outside the clip.
#[test]
fn art_clipped_by_type_blends_with_its_filled_frame_after_svg() {
    let full = Rect::new(0.0, 0.0, 120.0, 120.0);
    for isolate in [false, true] {
        let mut d = Document::new(120.0, 120.0);
        let mut type_ = TextObject::point(Point::ZERO, "M", CharStyle { size: 40.0, ..Default::default() });
        type_.kind = TextKind::Area { frame: shapes::rectangle(full) };
        type_.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb8(255, 255, 0)), Paint::None, 0.0)));
        for run in &mut type_.runs {
            run.style.fill = Paint::None;
        }
        let type_ = Node::new(d.alloc_id(), NodeKind::Text(Box::new(type_)));
        let mut cyan = Node::path(d.alloc_id(), shapes::rectangle(full), Appearance::basic(Paint::solid(Color::rgb8(0, 255, 255)), Paint::None, 0.0));
        cyan.blend = BlendMode::Multiply;
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(type_), Arc::new(cyan)], clip: true });
        group.isolate = isolate;
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, group).unwrap();
        let canvas = render_artboard(&d);
        let green = |p: &[u8]| p[0] < 4 && p[1] > 250 && p[2] < 4;
        assert!(canvas.rgba.chunks(4).any(green), "the art blends with the frame on the canvas");
        assert_similar(&render_artboard(&import(&export(&d, &ExportOptions::default())).unwrap()), &canvas, 8.0, 0.02);
    }
}

/// Loose type after an isolated layer joins it. The layer's own art is only put in a group when both
/// blend, so that sublayers stay sublayers.
#[test]
fn type_after_an_isolated_layer_leaves_its_sublayers() {
    let layers = |art: &str, text: &str| {
        let sublayer = format!(r#"<g id="Sub" data-vc-layer="sublayer"><rect width="9" height="9"/>{art}</g>"#);
        let text = format!(r#"<text y="30" style="mix-blend-mode:{text}">M</text>"#);
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><g id="A"><rect width="9" height="9"/></g><g id="B" style="isolation:isolate">{sublayer}</g>{text}</svg>"#
        );
        let doc = import(&svg).unwrap();
        let mut sublayers = 0;
        doc.layers[1].walk(&mut |n| sublayers += usize::from(n.is_layer() && n.name.as_deref() == Some("Sub")));
        (doc.layers.len(), sublayers, doc.layers[1].isolate)
    };
    assert_eq!(layers("", "multiply"), (2, 1, false));
    assert_eq!(layers(CYAN, "normal"), (2, 1, true));
    // Here the layer's isolation has to go on a group.
    assert_eq!(layers(CYAN, "multiply"), (2, 0, false));
    // Type before the first layer goes under its art, which doesn't blend with it.
    let text = r#"<text y="40" font-size="60" fill="yellow">MMM</text>"#;
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{text}<g id="B" style="isolation:isolate">{CYAN}</g></svg>"#);
    let drawn = render_artboard(&import(&svg).unwrap());
    assert!(!drawn.rgba.is_empty());
    assert!(drawn.rgba.chunks(4).all(|p| p[2] > 250), "no green where the type is");
}

/// A translucent, clipped or masked group around an instance, or a translucent instance, is marked
/// when the symbol's art blends with the art below, and comes back drawing as it did.
#[test]
fn groups_around_an_instance_come_back_from_svg_as_they_were() {
    let rect = |d: &mut Document, r: Rect, color: Color| {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    };
    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    for around in ["half-opaque group", "clip group", "masked group", "half-opaque instance"] {
        for (blend, isolate) in [(BlendMode::Multiply, false), (BlendMode::Multiply, true), (BlendMode::Normal, false)] {
            let mut d = Document::new(40.0, 40.0);
            let yellow = rect(&mut d, page, Color::rgb8(255, 255, 0));
            let mut cyan = rect(&mut d, page, Color::rgb8(0, 255, 255));
            cyan.blend = blend;
            let dot = rect(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0), Color::BLACK);
            let art = Node::group(d.alloc_id(), vec![Arc::new(cyan), Arc::new(dot)]);
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            if around != "half-opaque instance" {
                let clip = around == "clip group";
                let mut outline = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 40.0), Color::BLACK);
                outline.appearance = Default::default();
                let children = clip.then_some(outline).into_iter().chain([n]).map(Arc::new).collect();
                n = Node::new(d.alloc_id(), NodeKind::Group { children, clip });
            }
            n.isolate = isolate;
            match around {
                "clip group" => {}
                "masked group" => {
                    let white = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 40.0), Color::WHITE);
                    n.extras_mut().mask = Some(Box::new(OpacityMask::new(white, true)));
                }
                _ => n.opacity = 0.5,
            }
            let layer = d.layers[0].id;
            for n in [yellow, n] {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let what = format!("{around}, {blend:?}, isolate {isolate}");
            let svg = export(&d, &ExportOptions::default());
            let blends = blend != BlendMode::Normal && !isolate;
            assert_eq!(svg.contains("data-vc-blend-through"), blends, "{what}: {svg}");
            let (canvas, back) = (render_artboard(&d), render_artboard(&import(&svg).unwrap()));
            // Multiplied with the yellow, the cyan has no blue.
            let blue = canvas.pixel(20, 20)[2];
            assert_eq!(blue < 4, blends, "{what}: {blue}");
            assert_similar(&back, &canvas, 4.0, 0.01);
        }
    }
}

/// A half-opaque group around a placed document or a brushed stroke is marked when the art of the file
/// or of the brush blends with the art below, and comes back drawing as it did.
#[test]
fn groups_around_a_file_or_a_brushed_stroke_come_back_from_svg_as_they_were() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, placed_document};

    let page = Rect::new(0.0, 0.0, 40.0, 40.0);
    let rect =
        |d: &mut Document, color: Color| Node::path(d.alloc_id(), shapes::rectangle(page), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    for what in ["file", "brush"] {
        for (blend, isolate) in [(BlendMode::Multiply, false), (BlendMode::Multiply, true), (BlendMode::Normal, false)] {
            let mut d = Document::new(40.0, 40.0);
            let yellow = rect(&mut d, Color::rgb8(255, 255, 0));
            let mut art = rect(&mut d, Color::rgb8(0, 255, 255));
            art.blend = blend;
            let n = if what == "file" {
                let key = format!("svg-blending {blend:?}");
                let p = PlacedDocument {
                    link: LinkInfo::new("/art/card.vectorcraft"),
                    key: key.clone(),
                    bounding: false,
                    page_box: Default::default(),
                    width: 40.0,
                    height: 40.0,
                    xf: Affine::IDENTITY,
                    placement: Default::default(),
                };
                let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
                let art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                placed_document::prime(&p, blob.bytes.clone(), (Document::new(40.0, 40.0), art, page));
                d.images.insert(key, blob);
                Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
            } else {
                store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
                let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                look.stroke_mut().unwrap().brush = Some("Brush".into());
                Node::path(d.alloc_id(), shapes::line(Point::new(0.0, 20.0), Point::new(40.0, 20.0)), look)
            };
            let mut around = Node::group(d.alloc_id(), vec![Arc::new(n)]);
            (around.opacity, around.isolate) = (0.5, isolate);
            let layer = d.layers[0].id;
            for n in [yellow, around] {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let what = format!("{what}, {blend:?}, isolate {isolate}");
            let svg = export(&d, &ExportOptions::default());
            let blends = blend != BlendMode::Normal && !isolate;
            assert_eq!(svg.contains("data-vc-blend-through"), blends, "{what}: {svg}");
            let (canvas, back) = (render_artboard(&d), render_artboard(&import(&svg).unwrap()));
            // Multiplied with the yellow, the cyan has no blue.
            let blue = canvas.pixel(20, 20)[2];
            assert_eq!(blue < 4, blends, "{what}: {blue}");
            assert_similar(&back, &canvas, 4.0, 0.01);
        }
    }
}

/// A translucent instance in the art of an inline graphic is marked too. The stroke in that art scales
/// with the type, so SVG export writes the art in place, without object ids.
#[test]
fn a_translucent_instance_in_an_inline_graphic_comes_back_from_svg_as_it_was() {
    use vectorcraft_doc::{InlineArt, TextRun};

    let filled = |d: &mut Document, r: Rect, color: Color| {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    };
    for isolate in [false, true] {
        let mut d = Document::new(60.0, 60.0);
        let yellow = filled(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0), Color::rgb8(255, 255, 0));
        let mut cyan = filled(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb8(0, 255, 255));
        cyan.blend = BlendMode::Multiply;
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(cyan) });
        let mut mark = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        (mark.opacity, mark.isolate) = (0.5, isolate);
        let line = shapes::line(Point::new(2.0, 2.0), Point::new(8.0, 2.0));
        let line = Node::path(d.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        let art = Node::group(d.alloc_id(), vec![Arc::new(mark), Arc::new(line)]);
        d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(art) });
        // The type shows the 10 pt high art 40 pt high, from (10, 10) to (50, 50).
        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(10.0, 50.0), "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new("Holder"), style)];
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let layer = d.layers[0].id;
        for n in [yellow, text] {
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        d.resolve_inline_art();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.contains("data-vc-blend-through"), !isolate, "isolate {isolate}: {svg}");
        let (canvas, back) = (render_artboard(&d), render_artboard(&import(&svg).unwrap()));
        // Half cyan over the yellow: multiplied with it, the cyan has no blue.
        let [red, _, blue, _] = canvas.pixel(30, 30);
        assert!((100..=160).contains(&red), "isolate {isolate}: {red}");
        assert_eq!(blue < 4, !isolate, "isolate {isolate}: {blue}");
        assert_similar(&back, &canvas, 4.0, 0.01);
    }
}

/// SVG isolates a translucent `<use>`: the instance made of it isolates its art when that blends.
#[test]
fn a_translucent_use_of_a_symbol_comes_in_isolated() {
    let symbol = |art: &str| format!(r#"<symbol id="open" overflow="visible">{art}<path d="M0 0h1v1z"/></symbol>"#);
    let plain = r#"<rect width="40" height="40" fill="cyan"/>"#;
    for (art, opacity, isolated) in [(CYAN, ".999", true), (CYAN, "1", false), (plain, ".999", false)] {
        let body = format!(r##"{}<use xlink:href="#open" id="shown" opacity="{opacity}"/>"##, symbol(art));
        let mut found = vec![];
        import(&svg(&body)).unwrap().walk(|n| found.extend(matches!(n.kind, NodeKind::SymbolInstance { .. }).then_some(n.isolate)));
        assert_eq!(found, [isolated], "{body}");
        assert_eq!(mixes(&body), art == CYAN && !isolated, "{body}");
    }
}

/// The mark works on the art of a symbol, which SVG writes once and shows with `<use>`: the instances
/// come back as instances, their art blending as it did.
#[test]
fn groups_in_a_symbol_come_back_from_svg_as_they_were() {
    let rect = |d: &mut Document, r: Rect, color: Color| {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    };
    let square = Rect::new(0.0, 0.0, 20.0, 20.0);
    for clipped in [false, true] {
        let mut d = Document::new(90.0, 40.0);
        let yellow = rect(&mut d, square, Color::rgb8(255, 255, 0));
        let mut cyan = rect(&mut d, square, Color::rgb8(0, 255, 255));
        cyan.blend = BlendMode::Multiply;
        let mut clip = rect(&mut d, Rect::new(2.0, 2.0, 18.0, 18.0), Color::BLACK);
        clip.appearance = Default::default();
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let children = clipped.then_some(clip).into_iter().chain([cyan]).map(Arc::new).collect();
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: clipped });
        group.opacity = if clipped { 1.0 } else { 0.5 };
        let art = Node::group(d.alloc_id(), vec![Arc::new(yellow), Arc::new(group)]);
        let instance = |d: &mut Document, symbol: &str, x: f64| {
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((x, 0.0)) })
        };
        // The second symbol holds an instance of the first.
        let nested = instance(&mut d, "Mark", 0.0);
        let dot = rect(&mut d, Rect::new(0.0, 25.0, 9.0, 34.0), Color::BLACK);
        let nested = Node::group(d.alloc_id(), vec![Arc::new(nested), Arc::new(dot)]);
        for (name, art) in [("Mark", art), ("Nested", nested)] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        for (symbol, x) in [("Mark", 0.0), ("Mark", 25.0), ("Nested", 50.0)] {
            let instance = instance(&mut d, symbol, x);
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, instance).unwrap();
        }
        let svg = export(&d, &ExportOptions::default());
        let back = import(&svg).unwrap();
        let instances = |d: &Document| d.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!((instances(&back), back.symbols.len()), (3, 2), "clipped {clipped}: {svg}");
        let (canvas, back) = (render_artboard(&d), render_artboard(&back));
        // Multiplied with the yellow: cyan alone would leave blue there.
        for x in [10, 35, 60] {
            let [_, green, blue, _] = canvas.pixel(x, 10);
            assert!(green > 250 && blue < 4, "clipped {clipped}, x {x}");
        }
        assert_similar(&back, &canvas, 4.0, 0.01);
    }
}
