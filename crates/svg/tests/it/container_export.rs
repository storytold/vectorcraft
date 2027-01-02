//! The appearance of groups and layers in SVG export: their own fills and strokes are baked into
//! paths painting the members (below or above them as the contents slot says), their geometry
//! effects into the members, and their raster effects filter the whole group.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use craft_svg::tree::usvg::roxmltree;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, BlendSpec, Document, Effect, EnvelopeKind, FillLayer, ImageBlob, ImageObject, Node, NodeKind,
    RepeatSpec, Symbol,
};
use vectorcraft_svg::{ExportOptions, export};

/// A group of a red and a blue square with a green fill of its own (`below`: under the members).
fn doc(below: bool, effects: Vec<Effect>) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let sq = |d: &mut Document, x: f64, hex: &str| {
        let fill = Paint::solid(Color::from_hex(hex).unwrap());
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 60.0)), Appearance::basic(fill, Paint::None, 0.0)))
    };
    let (a, b) = (sq(&mut d, 20.0, "#ff0000"), sq(&mut d, 100.0, "#0000ff"));
    let mut g = Node::group(d.alloc_id(), vec![a, b]);
    g.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::from_hex("#00ff00").unwrap()))));
    if below {
        g.appearance.set_contents_at(1);
    }
    g.appearance.effects = effects;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    d
}

#[test]
fn a_group_fill_exports_as_paths_over_or_under_the_members() {
    let svg = export(&doc(false, vec![]), &ExportOptions::default());
    // Two green paths, one per member, after both members.
    assert_eq!(svg.matches("fill=\"#00ff00\"").count(), 2, "{svg}");
    let green = svg.find("#00ff00").unwrap();
    assert!(svg.find("#ff0000").unwrap() < green && svg.find("#0000ff").unwrap() < green, "{svg}");
    // Below the contents: before them.
    let svg = export(&doc(true, vec![]), &ExportOptions::default());
    let green = svg.rfind("#00ff00").unwrap();
    assert!(green < svg.find("#ff0000").unwrap(), "{svg}");
}

/// The strokes of two squares that clip by their overlap are written when they overlap. Apart they clip to
/// nothing, and their strokes are left out.
#[test]
fn strokes_of_clipping_pieces_apart_are_not_written() {
    for (second, overlap) in [(30.0, true), (100.0, false)] {
        let mut d = Document::new(200.0, 200.0);
        let blue = Paint::solid(Color::from_hex("#0000ff").unwrap());
        let look = Appearance::basic(Paint::None, blue, 2.0);
        let parts = [20.0, second].map(|x| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 60.0)), look.clone())));
        let mut clip = Node::group(d.alloc_id(), parts.to_vec());
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::basic(red, Paint::None, 0.0));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
        group.set_clips(true);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("stroke=\"#0000ff\"").count(), if overlap { 2 } else { 0 }, "{svg}");
    }
}

#[test]
fn group_effects_bake_into_the_members_and_filter_the_group() {
    let fx = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let svg =
        export(&doc(false, vec![fx("distort.transform", json!({"moveV": 100})), fx("stylize.dropShadow", json!({}))]), &ExportOptions::default());
    // One filter around the whole group (one combined shadow).
    assert_eq!(svg.matches("<filter ").count(), 1, "{svg}");
    let open = svg.find("<g filter=\"url(#").expect("a filter group");
    assert!(svg[open..].contains("#ff0000") && svg[open..].contains("#0000ff") && svg[open..].contains("#00ff00"), "{svg}");
    // The members moved down by 100 pt.
    let doc = vectorcraft_effects::bake_document(&doc(false, vec![fx("distort.transform", json!({"moveV": 100}))])).unwrap();
    let g = &doc.layers[0].children().unwrap()[0];
    let b = g.geometric_bounds().unwrap();
    assert!((b.y0 - 120.0).abs() < 1e-6, "{b:?}");
    // Every baked piece has an id of its own and the group has no fills or effects left.
    let mut ids = std::collections::HashSet::new();
    g.walk(&mut |n| assert!(ids.insert(n.id), "duplicate id {}", n.id));
    assert!(g.appearance.items.is_empty() && g.appearance.effects.is_empty());
}

/// A 200 pt square document with a blend, an envelope, a repeat and an instance named after what they
/// are, each with a link, an SVG id, a class, data and an event of its own.
fn attributed_live_objects() -> (Document, Vec<Arc<Node>>) {
    let mut d = Document::new(200.0, 200.0);
    let sq = |d: &mut Document, x: f64, y: f64| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 10.0, y + 10.0)), black))
    };
    let art = sq(&mut d, 20.0, 150.0);
    d.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = NodeKind::Blend { children: vec![sq(&mut d, 20.0, 20.0), sq(&mut d, 80.0, 20.0)], spec };
    let envelope = NodeKind::Envelope {
        content: vec![sq(&mut d, 20.0, 60.0)],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: EnvelopeOptions::default(),
        fidelity: 50.0,
        editing: false,
    };
    let repeat = NodeKind::Repeat(RepeatSpec::grid(vec![sq(&mut d, 20.0, 100.0)], 5.0, 5.0));
    let instance = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY };
    let objects = [("blend", blend), ("envelope", envelope), ("repeat", repeat), ("instance", instance)]
        .into_iter()
        .map(|(name, kind)| {
            let mut n = Node::new(d.alloc_id(), kind);
            n.edit_attrs(|a| {
                a.url = format!("https://example.com/{name}");
                a.svg_id = Some(format!("the-{name}"));
                a.classes = vec![format!("kind-{name}")];
                a.data = vec![("part".into(), name.into())];
                a.events = vec![("onclick".into(), format!("show('{name}')"))];
            });
            Arc::new(n)
        })
        .collect();
    (d, objects)
}

/// Checks that `svg` has each link, SVG id, class, data and event of [`attributed_live_objects`] once.
fn assert_attributes_once(svg: &str, case: &str) {
    let xml = roxmltree::Document::parse(svg).unwrap();
    let count = |has: &dyn Fn(roxmltree::Node<'_, '_>) -> bool| xml.descendants().filter(|n| has(*n)).count();
    for name in ["blend", "envelope", "repeat", "instance"] {
        let (url, id, class) = (format!("https://example.com/{name}"), format!("the-{name}"), format!("kind-{name}"));
        let script = format!("show('{name}')");
        let found = [
            count(&|n| n.attribute(("http://www.w3.org/1999/xlink", "href")) == Some(url.as_str())),
            count(&|n| n.attribute("id") == Some(id.as_str())),
            count(&|n| n.attribute("class").is_some_and(|c| c.split_ascii_whitespace().any(|c| c == class))),
            count(&|n| n.attribute("data-part") == Some(name)),
            count(&|n| n.attribute("onclick") == Some(script.as_str())),
        ];
        assert_eq!(found, [1; 5], "{case}, {name}: link, id, class, data and event in {svg}");
    }
}

/// Live objects and symbol instances have their link, SVG id, class, data and event on their one
/// element, on their own and in a group with a geometry effect.
#[test]
fn live_objects_keep_their_attributes_in_a_group_with_a_geometry_effect() {
    for grouped in [false, true] {
        let (mut d, objects) = attributed_live_objects();
        let l = d.layers[0].id;
        if grouped {
            let mut g = Node::group(d.alloc_id(), objects);
            g.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
            d.insert(Some(l), 0, g).unwrap();
        } else {
            for (i, n) in objects.iter().enumerate() {
                d.insert(Some(l), i, (**n).clone()).unwrap();
            }
        }
        assert_attributes_once(&export(&d, &ExportOptions::default()), if grouped { "in a group" } else { "alone" });
    }
}

/// The live objects and symbol instances in an envelope keep their attributes in the art it bends.
#[test]
fn live_objects_in_an_envelope_keep_their_attributes() {
    let (mut d, content) = attributed_live_objects();
    let envelope = NodeKind::Envelope {
        content,
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: EnvelopeOptions::default(),
        fidelity: 50.0,
        editing: false,
    };
    let envelope = Arc::new(Node::new(d.alloc_id(), envelope));
    let mut g = Node::group(d.alloc_id(), vec![envelope]);
    g.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    assert_attributes_once(&export(&d, &ExportOptions::default()), "in an envelope");
}

/// #2023: a group's Transform effect copies an image among its members, as it does the paths: the
/// exported file draws the image three times, where the effect put it.
#[test]
fn a_group_transform_copies_its_images() {
    let mut d = Document::new(200.0, 100.0);
    d.images.insert("red".into(), ImageBlob::new("image/png", vec![1, 2, 3]));
    let im = ImageObject {
        key: "red".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((20.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(im))));
    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let square = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 60.0, 30.0, 70.0)), black));
    let mut g = Node::group(d.alloc_id(), vec![square, image]);
    g.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 40, "copies": 2}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let svg = export(&d, &ExportOptions::default());
    // Each drawing of the image: an `<image>`, or a `<use>` of one the defs share.
    let placed: Vec<&str> = svg
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with("<image") || l.starts_with("<use"))
        .filter_map(|l| l.split("transform=\"").nth(1)?.split('"').next())
        .collect();
    assert_eq!(placed, ["matrix(1 0 0 1 100 20)", "matrix(1 0 0 1 60 20)", "matrix(1 0 0 1 20 20)"], "the original on top: {svg}");
}
