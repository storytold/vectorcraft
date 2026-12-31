//! Live colour adjustments (Effect → Color Adjustments) as drawn: on paths, type, embedded images,
//! groups and symbol instances, alone and with other effects.

use std::sync::Arc;

use craft_geom::{Point, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{Appearance, ColorMode, Effect, ImageBlob, ImageObject, Node, NodeKind, Symbol};

use crate::*;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// Hue +120°: red becomes green, green blue.
fn hue() -> Effect {
    fx("adjust.hueSaturation", json!({"hue": 120}))
}

fn doc_with(nodes: Vec<Node>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    for mut n in nodes {
        n.id = d.alloc_id();
        d.insert(Some(l), 0, n).unwrap();
    }
    d
}

fn render(d: &Document) -> Rendered {
    let mut r = Renderer::new();
    r.threads = 0;
    r.render(d, 100, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

fn red_square(x: f64, y: f64) -> Node {
    Node::path(
        NodeId(0),
        shapes::rectangle(Rect::new(x, y, x + 30.0, y + 30.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    )
}

fn red_image() -> (String, ImageBlob) {
    let img = image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 0, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    ("red".into(), ImageBlob::new("image/png", png))
}

#[test]
fn a_path_takes_its_adjusted_colour_and_keeps_its_other_effects() {
    let mut n = red_square(10.0, 10.0);
    n.appearance.effects = vec![hue(), fx("distort.transform", json!({"moveH": 40}))];
    let img = render(&doc_with(vec![n]));
    assert_eq!(img.pixel(65, 25), [0, 255, 0, 255], "green, and moved by the geometry effect");
    assert_eq!(img.pixel(25, 25), [255, 255, 255, 255]);
    // Hidden, it changes nothing.
    let mut n = red_square(10.0, 10.0);
    n.appearance.effects = vec![Effect { visible: false, ..hue() }];
    assert_eq!(render(&doc_with(vec![n])).pixel(25, 25), [255, 0, 0, 255]);
}

#[test]
fn a_group_recolours_its_members_and_type() {
    let style = CharStyle { size: 60.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..Default::default() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 90.0), "I", style))));
    let mut g = Node::group(NodeId(0), vec![Arc::new(red_square(5.0, 5.0)), Arc::new(text)]);
    g.appearance.effects.push(hue());
    let d = doc_with(vec![g]);
    let img = render(&d);
    assert_eq!(img.pixel(20, 20), [0, 255, 0, 255]);
    let inked: Vec<[u8; 4]> =
        (50..70).flat_map(|x| (50..90).map(move |y| (x, y))).map(|(x, y)| img.pixel(x, y)).filter(|p| p[0] < 128 || p[2] < 128).collect();
    assert!(inked.contains(&[0, 255, 0, 255]), "the type turns green too");
    // test-lint: allow all-unguarded the line above finds an inked pixel
    assert!(inked.iter().all(|p| p[1] == 255 && p[0] == p[2]), "no red left: {:?}", inked.iter().find(|p| p[1] != 255 || p[0] != p[2]));
}

#[test]
fn an_embedded_image_is_recoloured_and_the_original_pixels_stay() {
    let mut d = doc_with(vec![]);
    let (key, blob) = red_image();
    d.images.insert(key.clone(), blob.clone());
    let mut n = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key,
            width: 30,
            height: 30,
            xf: Affine::translate((20.0, 20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    n.appearance.effects.push(hue());
    d = {
        let l = d.layers[0].id;
        n.id = d.alloc_id();
        d.insert(Some(l), 0, n).unwrap();
        d
    };
    let img = render(&d);
    assert_eq!(img.pixel(35, 35), [0, 255, 0, 255]);
    assert_eq!(d.images.get("red"), Some(&blob), "non-destructive");
}

/// A recoloured CMYK image starts from the colours the canvas shows its inks in: through the profile
/// it embeds when it is marked to in an RGB document, and always through the document's in a CMYK one.
#[test]
fn a_cmyk_image_is_recoloured_from_the_colours_its_document_shows() {
    use vectorcraft_color::cms;
    let inks = vectorcraft_doc::cmyk::Inks::new(30, 30, [0, 255, 0, 0].repeat(900)).unwrap();
    let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap();
    let shown = |mode: ColorMode, embedded: bool| {
        let mut d = Document::new_with_mode(100.0, 100.0, mode);
        d.images.insert("ink".into(), blob.clone());
        let image =
            ImageObject { key: "ink".into(), width: 30, height: 30, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        n.appearance.effects.push(hue());
        n.extras_mut().embedded_profile = embedded;
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        render(&d).pixel(15, 15)
    };
    assert_ne!(shown(ColorMode::Rgb, true), shown(ColorMode::Rgb, false), "the profiles differ");
    assert_eq!(shown(ColorMode::Cmyk, true), shown(ColorMode::Cmyk, false));
}

#[test]
fn a_symbol_instance_recolours_its_art() {
    let mut d = Document::new(100.0, 100.0);
    let art = red_square(-15.0, -15.0);
    d.symbols.push(Symbol { dynamic: false, name: "Red".into(), art: Arc::new(art) });
    let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Affine::translate((50.0, 50.0)) });
    n.appearance.effects.push(hue());
    let l = d.layers[0].id;
    n.id = d.alloc_id();
    d.insert(Some(l), 0, n).unwrap();
    assert_eq!(render(&d).pixel(50, 50), [0, 255, 0, 255]);
}

/// An adjustment of an instance or of a group recolors the art of the symbols nested in it, at any
/// depth, after the adjustment that a nested instance has itself: red turned twice by 120 degrees is
/// blue. An instance of the same symbol beside them stays red.
#[test]
fn an_adjustment_recolours_the_symbols_nested_in_its_object() {
    let placed = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let with_hue = |mut n: Node| {
        n.appearance.effects.push(hue());
        n
    };
    let grouped = |n: Node| Node::group(NodeId(0), vec![Arc::new(n)]);
    let (green, blue) = ([0, 255, 0, 255], [0, 0, 255, 255]);
    for (what, n, want) in [
        ("an instance", with_hue(placed("Outer")), green),
        ("an instance around it", with_hue(placed("Outermost")), green),
        ("a group", with_hue(grouped(placed("Red"))), green),
        ("a group of a nested one", with_hue(grouped(placed("Outermost"))), green),
        ("a group of an adjusted one", with_hue(grouped(with_hue(placed("Red")))), blue),
        ("a group of an adjusted one around it", with_hue(grouped(with_hue(placed("Outer")))), blue),
    ] {
        let mut beside = placed("Red");
        beside.transform(Affine::translate((50.0, 0.0)), false);
        let mut d = doc_with(vec![n, beside]);
        for (name, art) in [("Red", red_square(10.0, 10.0)), ("Outer", grouped(placed("Red"))), ("Outermost", grouped(placed("Outer")))] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let img = render(&d);
        assert_eq!((img.pixel(25, 25), img.pixel(75, 25)), (want, [255, 0, 0, 255]), "{what}");
    }
}

/// In a group with an adjustment, the step halfway between a symbol instance and a red path, a copy of the
/// front key, mixes the paints that the keys have and is then adjusted once, after the adjustments that the
/// keys have themselves. A key without a fill mixes nothing in.
#[test]
fn a_step_between_an_instance_and_a_path_is_adjusted_once() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let with_hue = |mut n: Node| {
        n.appearance.effects.push(hue());
        n
    };
    let path = red_square(65.0, 35.0);
    let plain = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Blue".into(), xf: Affine::translate((20.0, 50.0)) });
    let mut stained = plain.clone();
    stained.appearance = path.appearance.clone();
    let mut art = red_square(-15.0, -15.0);
    art.appearance.set_fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let (green, blue) = ([0, 255, 0, 255], [0, 0, 255, 255]);
    for (what, keys, want) in [
        ("an instance without a fill", [plain, path.clone()], green),
        ("a red instance", [stained.clone(), path.clone()], green),
        ("adjusted keys", [with_hue(stained), with_hue(path)], blue),
    ] {
        let [instance, path] = keys.map(Arc::new);
        for (front, children) in [("the path", vec![instance.clone(), path.clone()]), ("the instance", vec![path, instance])] {
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            let blend = Node::new(NodeId(0), NodeKind::Blend { children, spec });
            let mut d = doc_with(vec![with_hue(Node::group(NodeId(0), vec![Arc::new(blend)]))]);
            d.symbols.push(Symbol { dynamic: false, name: "Blue".into(), art: Arc::new(art.clone()) });
            assert_eq!(render(&d).pixel(50, 50), want, "{what}, {front} in front");
        }
    }
}

/// In a group of type and an instance of a red symbol that Offset Path widens, the group's adjustment recolors
/// the instance and its copy 45 pt to the right, with Crop Marks on each copy and around all the copies.
#[test]
fn a_groups_adjustment_recolors_an_instance_beside_type_with_crop_marks() {
    let marks = fx("cropMarks", json!({}));
    let copies = fx("distort.transform", json!({"moveH": 45, "copies": 1}));
    for effects in [vec![marks.clone(), copies.clone()], vec![copies, marks]] {
        for (adjusted, want) in [(false, [255, 0, 0, 255]), (true, [0, 255, 0, 255])] {
            let mut instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Affine::IDENTITY });
            instance.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2.0})));
            let style = CharStyle { size: 12.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
            let text = Node::new(NodeId(902), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 80.0), "Type", style))));
            let mut group = Node::group(NodeId(0), vec![Arc::new(instance), Arc::new(text)]);
            group.appearance.effects.clone_from(&effects);
            if adjusted {
                group.appearance.effects.push(hue());
            }
            let mut d = doc_with(vec![group]);
            d.symbols.push(Symbol { dynamic: false, name: "Red".into(), art: Arc::new(red_square(10.0, 10.0)) });
            let img = render(&d);
            assert_eq!((img.pixel(25, 25), img.pixel(70, 25)), (want, want), "{effects:?}, adjusted: {adjusted}");
        }
    }
}

/// Separations Preview shows a symbol instance (35..65 across, 10..40 down) inside its crop marks as
/// it shows the instance without them: an adjustment recolors its own inks before the plate takes
/// them, and its copy 45 pt below it is on the plate too.
#[test]
fn separations_show_an_adjusted_instance_inside_its_crop_marks_as_without_them() {
    let invert = || fx("adjust.curves", json!({"points": [[0, 255], [255, 0]]}));
    let copies = || fx("distort.transform", json!({"moveV": 45, "copies": 1}));
    // Red holds magenta and no cyan, and inverted red is cyan.
    for (plate, effects) in [("Cyan", vec![invert()]), ("Magenta", vec![copies()]), ("Cyan", vec![invert(), copies()])] {
        let copied = effects.iter().any(|e| e.id == "distort.transform");
        let drawn = |marked: bool| {
            let mut d = Document::new(100.0, 100.0);
            d.symbols.push(Symbol { dynamic: false, name: "Red".into(), art: Arc::new(red_square(-15.0, -15.0)) });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Affine::translate((50.0, 25.0)) });
            n.appearance.effects.clone_from(&effects);
            if marked {
                n.appearance.effects.push(fx("cropMarks", json!({})));
            }
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
            let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
            Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
        };
        let (marked, plain) = (drawn(true), drawn(false));
        let what = format!("{plate}, copied: {copied}");
        assert_ne!(marked.pixel(17, 10), [255; 4], "{what}: the mark beside the upper edge");
        assert!(plain.pixel(50, 25)[0] < 160, "{what}: the instance has ink on the plate: {:?}", plain.pixel(50, 25));
        for y in [25, 70] {
            assert_eq!(marked.pixel(50, y), plain.pixel(50, y), "{what}, {y} down");
            assert_eq!(plain.pixel(50, y) == plain.pixel(50, 25), y == 25 || copied, "{what}, {y} down");
        }
    }
}

/// A red square (35..65 on each side) whose fill or whose object in a group turns green draws a solid and a
/// Vector Bevel as a green square does. So does one whose own adjustment recolors a rendered solid.
#[test]
fn adjustments_recolor_what_solids_and_bevels_are_made_from() {
    let rendered = fx("threeD.extrude", json!({"depth": 10, "render": {"mode": "rendered", "quality": "low"}}));
    let effects = [("faces", fx("threeD.extrude", json!({"depth": 10}))), ("bevel", fx(effects::VECTOR_BEVEL, json!({}))), ("image", rendered)];
    let red = || red_square(35.0, 35.0);
    let green = || {
        let mut n = red();
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into();
        n
    };
    let grouped = |mut n: Node| {
        n.id = NodeId(900);
        Node::group(NodeId(0), vec![Arc::new(n)])
    };
    let adjusted = || {
        let mut n = red();
        n.appearance.effects.push(hue());
        n
    };
    let mut filled = red();
    filled.appearance.fill_mut().unwrap().effects.push(hue());
    for (what, effect) in &effects {
        let mut cases = vec![("a fill", filled.clone(), green()), ("a member", grouped(adjusted()), grouped(green()))];
        if *what == "image" {
            cases.push(("the object", adjusted(), green()));
        }
        for (owner, got, want) in cases {
            let [got, want] = [got, want].map(|mut n| {
                n.appearance.effects.push(effect.clone());
                render(&doc_with(vec![n]))
            });
            assert_ne!(want.pixel(50, 50), [255; 4], "{what}, {owner}: the square is drawn");
            for (x, y) in (0..100).flat_map(|y| (0..100).map(move |x| (x, y))) {
                let (a, b) = (got.pixel(x, y), want.pixel(x, y));
                for (one, other) in a.into_iter().zip(b) {
                    assert!(one.abs_diff(other) <= 2, "{what}, {owner}, at {x}, {y}: {a:?}, not {b:?}");
                }
            }
        }
    }
}

/// An adjustment that inverts colors recolors a red object (35..65 across, 10..40 down) and its copy
/// 45 pt below it once, and leaves the crop marks around each of them or around both as they are
/// without it: the ones to their left are drawn 8..26 across.
#[test]
fn an_adjustment_recolours_an_object_once_and_leaves_its_crop_marks() {
    let invert = || fx("adjust.curves", json!({"points": [[0, 255], [255, 0]]}));
    let copies = || fx("distort.transform", json!({"moveV": 45, "copies": 1}));
    let marks = || fx("cropMarks", json!({}));
    let orders = [
        (vec![marks(), invert(), copies()], vec![marks(), copies()]),
        (vec![invert(), marks(), copies()], vec![marks(), copies()]),
        (vec![invert(), copies(), marks()], vec![copies(), marks()]),
    ];
    for (i, (adjusted, plain)) in orders.into_iter().enumerate() {
        for kind in ["path", "group", "instance"] {
            let what = format!("order {i}, {kind}");
            let drawn = |effects: &[Effect]| {
                let mut d = Document::new(100.0, 100.0);
                d.symbols.push(Symbol { dynamic: false, name: "Red".into(), art: Arc::new(red_square(-15.0, -15.0)) });
                let mut square = red_square(35.0, 10.0);
                square.id = d.alloc_id();
                let mut n = match kind {
                    "path" => square,
                    "group" => Node::group(d.alloc_id(), vec![Arc::new(square)]),
                    _ => Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Affine::translate((50.0, 25.0)) }),
                };
                n.appearance.effects = effects.to_vec();
                let l = d.layers[0].id;
                d.insert(Some(l), 0, n).unwrap();
                render(&d)
            };
            let (adjusted, plain) = (drawn(&adjusted), drawn(&plain));
            for y in [25, 70] {
                assert_eq!(plain.pixel(50, y), [255, 0, 0, 255], "{what}, {y} down");
                assert_eq!(adjusted.pixel(50, y), [0, 255, 255, 255], "{what}, {y} down");
            }
            // A mark is a line 0.3 pt wide on a pixel edge: it tints the pixels on both sides of it.
            assert_ne!(plain.pixel(17, 10), [255, 255, 255, 255], "{what}: the mark beside the upper edge");
            for y in 0..100 {
                assert_eq!(adjusted.pixel(17, y), plain.pixel(17, y), "{what}: the marks, {y} down");
            }
        }
    }
}
