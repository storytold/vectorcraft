//! Blend modes and transparency groups in PDF export.

use craft_geom::{Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};

use crate::*;

fn rect(r: Rect, rgb: (f32, f32, f32)) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb(rgb.0, rgb.1, rgb.2)), Paint::None, 0.0))
}

fn add(d: &mut Document, mut n: Node) {
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// The file's text with spaces removed (content streams uncompressed).
fn text(d: &Document) -> String {
    let bytes = export(d, &PdfOptions::uncompressed()).unwrap();
    String::from_utf8_lossy(&bytes).replace(' ', "")
}

#[test]
fn every_blend_mode_is_written_under_its_pdf_name_and_read_back() {
    for mode in BlendMode::ALL.into_iter().filter(|m| *m != BlendMode::Normal) {
        let mut d = Document::new(100.0, 100.0);
        add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.2, 0.5, 0.9)));
        let mut top = rect(Rect::new(20.0, 20.0, 80.0, 80.0), (0.6, 0.25, 0.5));
        top.blend = mode;
        add(&mut d, top);
        let name = mode.label().replace(' ', "");
        assert!(text(&d).contains(&format!("/BM/{name}")), "{mode:?}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        let mut found = BlendMode::Normal;
        back.walk(|n| {
            if n.blend != BlendMode::Normal {
                found = n.blend;
            }
        });
        assert_eq!(found, mode);
    }
}

/// The backdrop and a 50% group (isolated or not) holding a Multiply square.
fn half_group(isolate: bool) -> Document {
    let mut d = Document::new(100.0, 100.0);
    add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.8, 0.6, 0.2)));
    let mut m = rect(Rect::new(20.0, 20.0, 80.0, 80.0), (0.5, 0.5, 1.0));
    (m.id, m.blend) = (d.alloc_id(), BlendMode::Multiply);
    let mut g = Node::group(NodeId(0), vec![std::sync::Arc::new(m)]);
    (g.opacity, g.isolate) = (0.5, isolate);
    add(&mut d, g);
    d
}

#[test]
fn a_group_is_written_non_isolated_unless_it_isolates_blending() {
    let open = text(&half_group(false));
    // A transparency group without /I, its 50% carried by a constant alpha soft mask.
    assert!(!open.contains("/Itrue"), "{open}");
    assert!(open.contains("/SMask") && open.contains("/Alpha") && open.contains("/BM/Multiply"), "{open}");
    let isolated = text(&half_group(true));
    assert!(isolated.contains("/Itrue") && isolated.contains("/ca0.5"), "{isolated}");
    assert!(!isolated.contains("/Alpha"), "{isolated}");
    // Either way the child's blend mode reads back: on the object, or on the fill of an object that
    // isolates blending.
    for isolate in [false, true] {
        let back = import(&export(&half_group(isolate), &PdfOptions::default()).unwrap()).unwrap();
        let want = if isolate { (BlendMode::Normal, BlendMode::Multiply) } else { (BlendMode::Multiply, BlendMode::Normal) };
        assert_eq!(blends(&back), [(isolate, want.0, vec![want.1])], "isolate {isolate}");
    }
}

#[test]
fn a_non_isolated_group_and_its_only_path_keep_both_blend_modes() {
    for child_mode in [BlendMode::Multiply, BlendMode::Screen] {
        let mut d = Document::new(100.0, 100.0);
        add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.7, 0.9, 0.7)));
        let mut path = rect(Rect::new(20.0, 20.0, 80.0, 80.0), (0.9, 0.7, 0.2));
        (path.id, path.blend) = (d.alloc_id(), child_mode);
        let mut group = Node::group(NodeId(0), vec![std::sync::Arc::new(path)]);
        group.blend = BlendMode::Multiply;
        add(&mut d, group);

        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        let mut kept_both = false;
        back.walk(|node| {
            if node.blend == BlendMode::Multiply
                && !node.isolate
                && let Some(children) = node.children()
                && let [only] = children.as_slice()
                && only.blend == child_mode
            {
                kept_both = true;
            }
        });
        assert!(kept_both, "Multiply group with {child_mode:?} child: {:?}", blends(&back));
    }
}

/// Whether each object of `d` that blends, or whose fills or strokes do, isolates blending, its blend
/// mode and those of its fills and strokes, bottom first.
fn blends(d: &Document) -> Vec<(bool, BlendMode, Vec<BlendMode>)> {
    let mut out = vec![];
    d.walk(|n| {
        let rows: Vec<BlendMode> = n.appearance.items.iter().map(vectorcraft_doc::AppearanceItem::blend).collect();
        if n.blend != BlendMode::Normal || rows.iter().any(|b| *b != BlendMode::Normal) {
            out.push((n.isolate, n.blend, rows));
        }
    });
    out
}

#[test]
fn groups_without_blending_inside_stay_isolated_groups() {
    let mut d = half_group(false);
    let g = d.layers[0].children().unwrap()[1].id;
    let m = d.node(g).unwrap().children().unwrap()[0].id;
    d.node_mut(m).unwrap().blend = BlendMode::Normal;
    let t = text(&d);
    assert!(t.contains("/Itrue") && t.contains("/ca0.5") && !t.contains("/SMask"), "{t}");
}

/// `d`, made by [`half_group`], with the Multiply square of its group in the art of a symbol that an
/// instance (with Isolate Blending as `isolate` says) shows in its place. With `nested`, through an
/// instance in a second symbol.
fn with_an_instance(mut d: Document, isolate: bool, nested: bool) -> Document {
    use std::sync::Arc;

    let g = d.layers[0].children().unwrap()[1].id;
    let mut art = d.node(g).unwrap().children().unwrap()[0].clone();
    for name in ["Mark", "Holder"].into_iter().take(1 + usize::from(nested)) {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
        let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY };
        art = Arc::new(Node::new(d.alloc_id(), kind));
    }
    Arc::make_mut(&mut art).isolate = isolate;
    d.node_mut(g).unwrap().children_mut().unwrap()[0] = art;
    d
}

/// A half-opaque group around an instance is written non-isolated when the symbol's art blends, as
/// the group around that art is, and isolated when nothing in it blends with the art below.
#[test]
fn a_group_around_an_instance_is_written_as_around_the_symbols_art() {
    for nested in [false, true] {
        let t = text(&with_an_instance(half_group(false), false, nested));
        assert!(!t.contains("/Itrue"), "nested {nested}: {t}");
        assert!(t.contains("/SMask") && t.contains("/Alpha") && t.contains("/BM/Multiply"), "nested {nested}: {t}");
        let isolated = text(&with_an_instance(half_group(true), false, nested));
        assert!(isolated.contains("/Itrue") && !isolated.contains("/Alpha"), "isolated group, nested {nested}: {isolated}");
        let isolated = text(&with_an_instance(half_group(false), true, nested));
        assert!(isolated.contains("/Itrue") && !isolated.contains("/Alpha"), "isolated instance, nested {nested}: {isolated}");
        let mut plain = with_an_instance(half_group(false), false, nested);
        std::sync::Arc::make_mut(&mut plain.symbols[0].art).blend = BlendMode::Normal;
        let plain = text(&plain);
        assert!(plain.contains("/Itrue") && !plain.contains("/SMask"), "art that does not blend, nested {nested}: {plain}");
    }
}

/// A knockout group around an instance is written non-isolated when the symbol's art blends.
#[test]
fn a_knockout_group_around_an_instance_is_non_isolated_when_its_art_blends() {
    for blend in [BlendMode::Multiply, BlendMode::Normal] {
        let mut d = with_an_instance(half_group(false), false, false);
        std::sync::Arc::make_mut(&mut d.symbols[0].art).blend = blend;
        let g = d.layers[0].children().unwrap()[1].id;
        let n = d.node_mut(g).unwrap();
        (n.opacity, n.knockout) = (0.5, vectorcraft_doc::Knockout::On);
        assert_eq!(text(&d).contains("/Itrue"), blend == BlendMode::Normal, "{blend:?}");
    }
}

/// `d`, made by [`half_group`], with the Multiply square of its group in the art of a file placed in
/// its place.
fn with_a_placed_file(mut d: Document, key: &str) -> Document {
    use vectorcraft_doc::{ImageBlob, LinkInfo, NodeKind, PlacedDocument, placed_document};

    let g = d.layers[0].children().unwrap()[1].id;
    let art = d.node(g).unwrap().children().unwrap()[0].clone();
    let p = PlacedDocument {
        link: LinkInfo::new("/art/card.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    let art = Node::group(NodeId(0), vec![art]);
    placed_document::prime(&p, blob.bytes.clone(), (Document::new(100.0, 100.0), art, Rect::new(0.0, 0.0, 100.0, 100.0)));
    d.images.insert(key.into(), blob);
    let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
    d.node_mut(g).unwrap().children_mut().unwrap()[0] = std::sync::Arc::new(placed);
    d
}

/// `d`, made by [`half_group`], with the Multiply square of its group as the art of a Scatter brush
/// that a stroke of `opacity` draws in its place.
fn with_a_brushed_stroke(mut d: Document, opacity: f32) -> Document {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};

    let g = d.layers[0].children().unwrap()[1].id;
    let art = (*d.node(g).unwrap().children().unwrap()[0]).clone();
    store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.brush, stroke.opacity) = (Some("Brush".into()), opacity);
    let line = Node::path(d.alloc_id(), shapes::line((5.0, 50.0).into(), (95.0, 50.0).into()), look);
    d.node_mut(g).unwrap().children_mut().unwrap()[0] = std::sync::Arc::new(line);
    d
}

/// [`half_group`] with a square that does not blend.
fn plain_half_group() -> Document {
    let mut d = half_group(false);
    let g = d.layers[0].children().unwrap()[1].id;
    std::sync::Arc::make_mut(&mut d.node_mut(g).unwrap().children_mut().unwrap()[0]).blend = BlendMode::Normal;
    d
}

/// A half-opaque group around a placed document or a brushed stroke is written non-isolated when the
/// art of the file or of the brush blends, as the group around that art is.
#[test]
fn a_group_around_a_file_or_a_brushed_stroke_is_written_as_around_their_art() {
    let blending = [with_a_placed_file(half_group(false), "pdf-blending"), with_a_brushed_stroke(half_group(false), 1.0)];
    for (what, d) in ["placed document", "brushed stroke"].into_iter().zip(blending) {
        let t = text(&d);
        assert!(!t.contains("/Itrue"), "{what}: {t}");
        assert!(t.contains("/SMask") && t.contains("/Alpha") && t.contains("/BM/Multiply"), "{what}: {t}");
    }
    for (what, d) in [
        ("isolated around a placed document", with_a_placed_file(half_group(true), "pdf-isolated")),
        ("a placed document that does not blend", with_a_placed_file(plain_half_group(), "pdf-plain")),
        ("isolated around a brushed stroke", with_a_brushed_stroke(half_group(true), 1.0)),
        ("a brushed stroke that does not blend", with_a_brushed_stroke(plain_half_group(), 1.0)),
        // The stroke's own group isolates its brush art.
        ("a half-opaque brushed stroke", with_a_brushed_stroke(half_group(false), 0.5)),
    ] {
        let t = text(&d);
        assert!(t.contains("/Itrue") && !t.contains("/Alpha"), "{what}: {t}");
    }
}

#[test]
fn a_knockout_group_with_blending_elements_is_non_isolated_unless_isolated() {
    for isolate in [false, true] {
        let mut d = half_group(isolate);
        let g = d.layers[0].children().unwrap()[1].id;
        let n = d.node_mut(g).unwrap();
        (n.opacity, n.knockout) = (1.0, vectorcraft_doc::Knockout::On);
        assert_eq!(text(&d).contains("/Itrue"), isolate, "isolate {isolate}");
    }
}

/// A knockout group of `n` red, green and blue squares at 50% opacity that all overlap, over an
/// opaque backdrop. `knockout_shape`: their opacity defines their knockout shape.
fn knockout_squares(n: usize, knockout_shape: bool, isolate: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    add(&mut d, rect(Rect::new(0.0, 0.0, 200.0, 200.0), (0.9, 0.8, 0.2)));
    let colors = [(1.0, 0.0, 0.0), (0.0, 0.8, 0.0), (0.0, 0.0, 1.0)];
    let squares = (0..n)
        .map(|i| {
            let x = (i % 20) as f64 * 2.0;
            let mut s = rect(Rect::new(20.0 + x, 50.0, 120.0 + x, 150.0), colors[i % 3]);
            (s.id, s.opacity, s.knockout_shape) = (d.alloc_id(), 0.5, knockout_shape);
            std::sync::Arc::new(s)
        })
        .collect();
    let mut g = Node::group(NodeId(0), squares);
    (g.knockout, g.isolate) = (vectorcraft_doc::Knockout::On, isolate);
    add(&mut d, g);
    d
}

/// The color [`multiplied`] is filled with, and the color of [`orange`].
const BLUE: [u8; 3] = [102, 204, 255];
const ORANGE: [u8; 3] = [255, 153, 51];

/// A 20 × 20 document filled with orange.
fn orange() -> Document {
    let mut d = Document::new(20.0, 20.0);
    let backdrop = bytes_square(&mut d, ORANGE);
    add(&mut d, backdrop);
    d
}

/// A blue square in the middle of a 20 × 20 document whose fill is drawn in Multiply.
fn multiplied(d: &mut Document, isolate: bool) -> Node {
    let mut n = rect(Rect::new(2.0, 2.0, 18.0, 18.0), (0.4, 0.8, 1.0));
    n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    (n.id, n.isolate) = (d.alloc_id(), isolate);
    n
}

/// How many objects of `d`, in its patterns too, isolate blending, and how many groups it has.
fn isolating(d: &Document) -> (usize, usize) {
    let (mut isolating, mut groups) = (0, 0);
    let mut count = |n: &Node| {
        isolating += usize::from(n.isolate);
        groups += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }));
    };
    d.walk(&mut count);
    for art in d.patterns.iter().flat_map(|p| &p.art) {
        art.walk(&mut count);
    }
    (isolating, groups)
}

/// Fills and strokes that blend in a path or a compound path that isolates blending are written in
/// one isolated group, so the art below them does not show through, as on the canvas. The file reads
/// back as one object with the setting on, twice. With the setting off there is no group.
#[test]
fn an_isolating_path_keeps_the_blending_of_its_fill_or_stroke() {
    for case in ["fill", "stroke", "compound path"] {
        for (isolate, want) in [(false, [102, 122, 51]), (true, BLUE)] {
            let mut d = orange();
            let mut n = multiplied(&mut d, isolate);
            if case == "stroke" {
                let look = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.4, 0.8, 1.0)), 8.0);
                n = Node::path(n.id, shapes::line((10.0, 2.0).into(), (10.0, 18.0).into()), look);
                n.appearance.stroke_mut().unwrap().blend = BlendMode::Multiply;
                n.isolate = isolate;
            }
            if case == "compound path" {
                let mut parts = [Rect::new(4.0, 4.0, 16.0, 16.0), Rect::new(0.0, 0.0, 2.0, 2.0)].map(|r| rect(r, (0.0, 0.0, 0.0)));
                parts.iter_mut().for_each(|p| p.id = d.alloc_id());
                let children = parts.into_iter().map(std::sync::Arc::new).collect();
                n.kind = vectorcraft_doc::NodeKind::Compound { children, rule: Default::default() };
            }
            add(&mut d, n);
            let case = format!("{case}, isolate {isolate}");
            assert_eq!(text(&d).matches("/Itrue").count(), usize::from(isolate), "{case}");
            assert_eq!(text(&d).contains("/Transparency"), isolate, "{case}");
            let mut read = d;
            for round in 1..=2 {
                assert_drawn(&read, 10, want);
                read = import(&export(&read, &PdfOptions::default()).unwrap()).unwrap();
                assert_eq!(isolating(&read), (usize::from(isolate), 0), "{case}, round {round}");
            }
        }
    }
}

/// Two fills of an isolating path blend with each other and not with the art below. They read back
/// as two objects in one isolated group, which stays one when the file is written again.
#[test]
fn the_fills_of_an_isolating_path_blend_with_each_other_only() {
    for (isolate, want) in [(false, [102, 61, 26]), (true, [102, 102, 128])] {
        let mut d = orange();
        let mut n = multiplied(&mut d, isolate);
        let over =
            vectorcraft_doc::FillLayer { blend: BlendMode::Multiply, ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.5, 0.5))) };
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(over));
        add(&mut d, n);
        let mut read = d;
        for round in 1..=2 {
            assert_eq!(text(&read).matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}, round {round}");
            assert_drawn(&read, 10, want);
            read = import(&export(&read, &PdfOptions::default()).unwrap()).unwrap();
            assert_eq!(isolating(&read), (usize::from(isolate), usize::from(isolate)), "isolate {isolate}, round {round}");
        }
    }
}

/// Type with a fill in Multiply over its characters is written in an isolated group when it isolates
/// blending, and draws in the file read back as on the canvas either way.
#[test]
fn isolating_type_keeps_the_blending_of_its_fill() {
    use vectorcraft_doc::{CharStyle, NodeKind, TextObject};

    for isolate in [false, true] {
        let mut d = orange();
        let look = multiplied(&mut d, isolate);
        let style = CharStyle { size: 20.0, fill: Paint::None, ..CharStyle::default() };
        let mut n = Node::new(look.id, NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(2.0, 17.0), "M", style))));
        (n.appearance, n.isolate) = (look.appearance, isolate);
        add(&mut d, n);
        assert_eq!(text(&d).matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        vectorcraft_testkit::raster::assert_similar(
            &vectorcraft_testkit::raster::render_artboard(&back),
            &vectorcraft_testkit::raster::render_artboard(&d),
            8.0,
            0.02,
        );
    }
}

/// An object that isolates blending keeps it with a blend mode, an opacity or an opacity mask of its
/// own, in a knockout group, in the tiles of a pattern and in a clip group. So do a symbol instance,
/// for the art of its symbol, and a path painted with tiles that blend. Each reads back drawn the
/// same with the setting on one object, twice.
#[test]
fn an_isolating_object_keeps_its_blending_wherever_it_is_drawn() {
    use std::sync::Arc;
    use vectorcraft_doc::{Knockout, NodeKind, OpacityMask, PatternDef, Symbol};

    let cases = [
        ("blend mode", [255, 235, 255]),
        ("opacity", [178, 178, 153]),
        ("opacity mask", BLUE),
        ("knockout group", BLUE),
        ("pattern tile", BLUE),
        ("clip group", BLUE),
        ("symbol", BLUE),
        ("blending tiles", BLUE),
    ];
    for (case, want) in cases {
        let mut d = orange();
        let mut n = multiplied(&mut d, true);
        match case {
            "blend mode" => n.blend = BlendMode::Screen,
            "opacity" => n.opacity = 0.5,
            "opacity mask" => {
                n.extras_mut().mask = Some(Box::new(OpacityMask::new(rect(Rect::new(0.0, 0.0, 14.0, 20.0), (1.0, 1.0, 1.0)), true)));
            }
            "knockout group" => {
                let red = bytes_square(&mut d, [200, 0, 0]);
                n = Node::group(NodeId(0), vec![Arc::new(red), Arc::new(n)]);
                n.knockout = Knockout::On;
            }
            "pattern tile" => {
                let below = bytes_square(&mut d, ORANGE);
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(below), Arc::new(n)]));
                n = bytes_square(&mut d, [0; 3]);
                n.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            }
            "clip group" => {
                let mut clip = rect(Rect::new(4.0, 4.0, 16.0, 16.0), (0.0, 0.0, 0.0));
                (clip.id, clip.appearance) = (d.alloc_id(), Default::default());
                n = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true });
            }
            "symbol" => {
                n.isolate = false;
                d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(n) });
                n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY });
                n.isolate = true;
            }
            _ => {
                let mut tile = bytes_square(&mut d, BLUE);
                tile.blend = BlendMode::Multiply;
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
                n.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), Paint::None, 0.0).into();
            }
        }
        add(&mut d, n);
        let mut read = d;
        for round in 1..=2 {
            assert!(text(&read).contains("/Itrue"), "{case}, round {round}: no isolated group");
            assert_drawn(&read, 10, want);
            if case == "opacity mask" {
                assert_drawn(&read, 16, ORANGE);
            }
            read = import(&export(&read, &PdfOptions::default()).unwrap()).unwrap();
            assert_eq!(isolating(&read).0, 1, "{case}, round {round}");
        }
    }
}

/// How many objects of `d` have a fill, a stroke or characters that overprint.
fn overprinting(d: &Document) -> usize {
    let mut found = 0;
    d.walk(|n| {
        let characters =
            matches!(&n.kind, vectorcraft_doc::NodeKind::Text(t) if t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke));
        found += usize::from(characters || n.appearance.items.iter().any(|i| i.overprint()));
    });
    found
}

/// A fill, a stroke or characters that overprint in an object that isolates blending are written in
/// one isolated group, where they find no inks to leave, so the object covers the art below it as on
/// the canvas. The file reads back with the setting on one object and the overprint kept, twice: a
/// path as itself, type in an isolated group. With the setting off there is no group.
#[test]
fn an_isolating_object_keeps_its_overprint() {
    use std::sync::Arc;
    use vectorcraft_doc::{CharStyle, NodeKind, Symbol, TextObject};

    for case in ["fill", "stroke", "compound path", "symbol", "type"] {
        for isolate in [false, true] {
            let mut d = orange();
            let mut n = multiplied(&mut d, isolate);
            let fill = n.appearance.fill_mut().unwrap();
            (fill.blend, fill.overprint) = (BlendMode::Normal, true);
            match case {
                "stroke" => {
                    let look = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.4, 0.8, 1.0)), 8.0);
                    n = Node::path(n.id, shapes::line((10.0, 2.0).into(), (10.0, 18.0).into()), look);
                    n.appearance.stroke_mut().unwrap().overprint = true;
                }
                "compound path" => {
                    let mut parts = [Rect::new(4.0, 4.0, 16.0, 16.0), Rect::new(0.0, 0.0, 2.0, 2.0)].map(|r| rect(r, (0.0, 0.0, 0.0)));
                    parts.iter_mut().for_each(|p| p.id = d.alloc_id());
                    n.kind = NodeKind::Compound { children: parts.into_iter().map(Arc::new).collect(), rule: Default::default() };
                }
                "symbol" => {
                    n.isolate = false;
                    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(n) });
                    n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY });
                }
                "type" => {
                    let style = CharStyle { size: 20.0, overprint_fill: true, ..CharStyle::default() };
                    n = Node::new(n.id, NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(2.0, 17.0), "M", style))));
                }
                _ => {}
            }
            n.isolate = isolate;
            add(&mut d, n);
            let mut read = d;
            for round in 1..=2 {
                let t = text(&read);
                assert_eq!(t.matches("/Itrue").count(), usize::from(isolate), "{case}, isolate {isolate}, round {round}");
                assert!(t.contains("/OPtrue/optrue/OPM1"), "{case}, isolate {isolate}, round {round}");
                read = import(&export(&read, &PdfOptions::default()).unwrap()).unwrap();
                let (isolates, groups) = isolating(&read);
                assert_eq!((isolates, overprinting(&read)), (usize::from(isolate), 1), "{case}, isolate {isolate}, round {round}");
                assert!(case == "type" || groups == 0, "{case}, isolate {isolate}, round {round}: {groups} groups");
            }
        }
    }
}

/// An isolated group whose one overprinting object isolates blending itself keeps nothing more to
/// itself, so it reads back as its objects.
#[test]
fn an_isolated_group_of_an_isolating_overprinting_path_reads_back_as_its_objects() {
    use std::sync::Arc;

    let mut d = orange();
    let mut top = multiplied(&mut d, true);
    let fill = top.appearance.fill_mut().unwrap();
    (fill.blend, fill.overprint) = (BlendMode::Normal, true);
    let below = bytes_square(&mut d, [200, 0, 0]);
    let mut group = Node::group(NodeId(0), vec![Arc::new(below), Arc::new(top)]);
    group.isolate = true;
    add(&mut d, group);
    assert_eq!(text(&d).matches("/Itrue").count(), 2, "the group and the path in it");
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert_eq!((isolating(&back), overprinting(&back)), ((1, 0), 1));
}

/// An isolated group of one path that isolates blending and has a blend mode of its own keeps that
/// blend mode and the one of the path's fill apart when it is read back.
#[test]
fn an_isolated_group_of_a_blending_isolating_path_keeps_both_blend_modes() {
    use std::sync::Arc;

    let mut d = orange();
    let mut top = multiplied(&mut d, true);
    top.blend = BlendMode::Multiply;
    top.appearance.fill_mut().unwrap().blend = BlendMode::Screen;
    let mut group = Node::group(NodeId(0), vec![Arc::new(top)]);
    group.isolate = true;
    add(&mut d, group);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert_eq!(blends(&back), [(true, BlendMode::Multiply, vec![BlendMode::Screen])]);
    assert_eq!(isolating(&back), (2, 1), "the group and the path in it");
}

/// A file that leaves overprinting out gets no isolated group for it, and neither does a PDF 1.3
/// file, which holds no transparency groups and still overprints.
#[test]
fn an_isolating_overprinting_object_opens_no_group_without_overprint_or_in_pdf_1_3() {
    let mut d = orange();
    let mut n = multiplied(&mut d, true);
    let fill = n.appearance.fill_mut().unwrap();
    (fill.blend, fill.overprint) = (BlendMode::Normal, true);
    add(&mut d, n);
    let mut discard = PdfOptions::uncompressed();
    discard.settings.advanced.overprint = Overprint::Discard;
    let mut flat = PdfOptions::uncompressed();
    flat.settings.compatibility = Compatibility::Pdf13;
    for (case, opts, overprints) in [("discard", discard, false), ("PDF 1.3", flat, true)] {
        let t = String::from_utf8_lossy(&export(&d, &opts).unwrap()).replace(' ', "");
        assert!(!t.contains("/S/Transparency"), "{case}: {t}");
        assert_eq!(t.contains("/OPtrue"), overprints, "{case}: {t}");
    }
}

/// Isolate Blending on an object in which nothing blends or overprints opens no isolated group: a
/// path, one whose overprinting fill is hidden or a white that knocks out, one whose fill has a blend
/// mode and no paint, one whose stroke has a blend mode and no width, one whose second fill has a blend
/// mode at opacity 0, one whose second fill is a pattern at opacity 0 with a tile that overprints, and
/// a symbol instance, also with a fill in a blend mode, on it or on an instance in its art, which only
/// stains the symbol's art. The file has as many isolated groups as without the setting.
#[test]
fn an_isolating_object_without_blending_inside_opens_no_group() {
    use std::sync::Arc;

    let paths = ["path", "hidden overprint", "white overprint", "clear paint", "stroke without a width", "fill at opacity 0", "pattern at opacity 0"];
    for case in paths.into_iter().chain(["symbol", "stained symbol", "stained symbol in a symbol"]) {
        let mut d = orange();
        assert!(d.setup.discard_white_overprint);
        let mut n = multiplied(&mut d, true);
        let fill = n.appearance.fill_mut().unwrap();
        fill.blend = BlendMode::Normal;
        match case {
            "hidden overprint" => (fill.overprint, fill.visible) = (true, false),
            "white overprint" => (fill.overprint, fill.paint) = (true, Paint::solid(Color::WHITE)),
            "clear paint" => (fill.blend, fill.paint) = (BlendMode::Multiply, Paint::None),
            "stroke without a width" => {
                let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
                stroke.blend = BlendMode::Multiply;
                n.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
            }
            "fill at opacity 0" => {
                let mut clear = fill.clone();
                (clear.blend, clear.opacity) = (BlendMode::Multiply, 0.0);
                n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(clear));
            }
            "pattern at opacity 0" => {
                let mut tile = rect(Rect::new(0.0, 0.0, 5.0, 5.0), (0.0, 0.0, 0.0));
                tile.appearance.fill_mut().unwrap().overprint = true;
                d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
                let mut clear = fill.clone();
                clear.paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
                clear.opacity = 0.0;
                n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(clear));
            }
            "symbol" | "stained symbol" | "stained symbol in a symbol" => {
                let mut stain = n.appearance.clone();
                stain.fill_mut().unwrap().blend = BlendMode::Multiply;
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(n) });
                let xf = craft_geom::Affine::IDENTITY;
                let instance = |symbol: &str| Node::new(NodeId(0), vectorcraft_doc::NodeKind::SymbolInstance { symbol: symbol.into(), xf });
                n = instance("Art");
                if case != "symbol" {
                    n.appearance = stain;
                }
                if case == "stained symbol in a symbol" {
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(n) });
                    n = instance("Outer");
                }
                n.isolate = true;
            }
            _ => {}
        }
        // The tiles of a see-through tiling pattern are in a group of their own in the pattern's cell,
        // whether the object isolates blending or not.
        let in_cell = usize::from(case == "pattern at opacity 0");
        for isolate in [false, true] {
            let mut d = d.clone();
            add(&mut d, Node { isolate, ..n.clone() });
            let t = text(&d);
            assert_eq!(t.matches("/Itrue").count(), in_cell, "{case}, isolate {isolate}: {t}");
        }
    }
}

/// How many objects each knockout group of `d` holds.
fn knockout_groups(d: &Document) -> Vec<usize> {
    let mut out = vec![];
    d.walk(|n| {
        if n.knockout == vectorcraft_doc::Knockout::On {
            out.push(n.children().map_or(0, |c| c.len()));
        }
    });
    out
}

/// A knockout group whose elements knock out the area they paint is written as one PDF knockout
/// group (`/K true`), whatever the number of elements, and reads back as a knockout group that
/// draws as the original does.
#[test]
fn a_knockout_group_is_written_as_one_pdf_knockout_group() {
    for n in [0, 1, 2, 49, 50, 200] {
        let d = knockout_squares(n, false, false);
        let t = text(&d);
        assert_eq!(t.matches("/Ktrue").count(), usize::from(n > 1), "{n}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap_or_else(|e| panic!("{n}: {e}"));
        assert_eq!(knockout_groups(&back), if n > 1 { vec![n] } else { vec![] }, "{n}");
        if n == 200 {
            vectorcraft_testkit::raster::assert_similar(
                &vectorcraft_testkit::raster::render_artboard(&back),
                &vectorcraft_testkit::raster::render_artboard(&d),
                4.0,
                0.01,
            );
        }
    }
}

/// A knockout group with nothing blending inside is drawn in an isolated group (`/I true`) only
/// when the group isolates, clipped or not, with opaque or translucent elements, and reads back
/// knocking out.
#[test]
fn a_knockout_group_without_blending_inside_is_isolated_only_when_it_isolates() {
    for clip in [false, true] {
        for opacity in [0.5, 1.0] {
            for isolate in [false, true] {
                let mut d = knockout_squares(3, false, isolate);
                let g = d.layers[0].children().unwrap()[1].id;
                let mut squares: Vec<_> = d.node(g).unwrap().children().unwrap().to_vec();
                for s in &mut squares {
                    std::sync::Arc::make_mut(s).opacity = opacity;
                }
                if clip {
                    let c = Node::path(
                        d.alloc_id(),
                        shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 190.0)),
                        Appearance::basic(Paint::None, Paint::None, 0.0),
                    );
                    squares.insert(0, std::sync::Arc::new(c));
                }
                d.node_mut(g).unwrap().kind = vectorcraft_doc::NodeKind::Group { children: squares, clip };
                let case = format!("clip {clip}, opacity {opacity}, isolate {isolate}");
                let t = text(&d);
                assert_eq!(t.matches("/Ktrue").count(), 1, "{case}");
                // Each translucent element is an isolated form with its opacity.
                let elements = if opacity < 1.0 { 3 } else { 0 };
                assert_eq!(t.matches("/Itrue").count(), elements + usize::from(isolate), "{case}");
                let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap_or_else(|e| panic!("{case}: {e}"));
                let mut found = vec![];
                back.walk(|n| {
                    if n.knockout == vectorcraft_doc::Knockout::On {
                        found.push(n.isolate);
                    }
                });
                assert_eq!(found, [false], "{case}");
            }
        }
    }
}

/// An overprinting element of a knockout group that does not isolate is drawn in a `/K` group
/// without `/I true`, so it overprints the art below the group, and its graphics state still
/// overprints (`/OP`, `/op`, `/OPM 1`). An isolated group keeps `/I true`, reads back isolated
/// and is written with `/I true` again.
#[test]
fn an_overprinting_element_of_a_knockout_group_that_does_not_isolate_overprints_the_art_below() {
    for isolate in [false, true] {
        let mut d = knockout_squares(3, false, isolate);
        let g = d.layers[0].children().unwrap()[1].id;
        let squares: Vec<_> = d.node(g).unwrap().children().unwrap().iter().map(|s| s.id).collect();
        for s in &squares {
            d.node_mut(*s).unwrap().opacity = 1.0;
        }
        d.node_mut(squares[2]).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let t = text(&d);
        assert_eq!(t.matches("/Ktrue").count(), 1, "isolate {isolate}");
        assert_eq!(t.matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}");
        assert!(t.contains("/OPtrue/optrue/OPM1"), "isolate {isolate}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap_or_else(|e| panic!("isolate {isolate}: {e}"));
        let mut overprints = vec![];
        back.walk(|n| {
            if let Some(f) = n.appearance.fill() {
                overprints.push(f.overprint);
            }
        });
        assert_eq!(overprints, [false, false, false, true], "isolate {isolate}");
        assert_eq!(knockout_groups(&back), [3], "isolate {isolate}");
        let mut found = vec![];
        back.walk(|n| {
            if n.knockout == vectorcraft_doc::Knockout::On {
                found.push(n.isolate);
            }
        });
        assert_eq!(found, [isolate], "isolate {isolate}");
        assert_eq!(text(&back).matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}");
    }
}

/// An isolated group with nothing blending inside but an overprinting fill reads back as an
/// isolated group and is written with `/I true` again; a group that does not isolate reads back
/// as its objects.
#[test]
fn an_isolated_group_with_an_overprinting_object_reads_back_isolated() {
    for isolate in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        add(&mut d, rect(Rect::new(0.0, 0.0, 200.0, 200.0), (0.9, 0.8, 0.2)));
        let mut top = rect(Rect::new(60.0, 60.0, 160.0, 160.0), (0.0, 0.0, 1.0));
        top.appearance.fill_mut().unwrap().overprint = true;
        let mut below = rect(Rect::new(20.0, 20.0, 120.0, 120.0), (1.0, 0.0, 0.0));
        (below.id, top.id) = (d.alloc_id(), d.alloc_id());
        let mut g = Node::group(NodeId(0), vec![std::sync::Arc::new(below), std::sync::Arc::new(top)]);
        g.isolate = isolate;
        add(&mut d, g);
        assert_eq!(text(&d).matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap_or_else(|e| panic!("isolate {isolate}: {e}"));
        let mut groups = vec![];
        back.walk(|n| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }) {
                groups.push(n.isolate);
            }
        });
        assert_eq!(groups, if isolate { vec![true] } else { vec![] }, "isolate {isolate}");
        assert_eq!(text(&back).matches("/Itrue").count(), usize::from(isolate), "isolate {isolate}");
    }
}

/// The knockout group of an isolated group is isolated too (`/I true` beside `/K true`), and the
/// group reads back as isolated and knocking out. (Each translucent element is a group of its own.)
#[test]
fn an_isolated_knockout_group_is_one_isolated_pdf_knockout_group() {
    for isolate in [false, true] {
        let mut d = knockout_squares(3, false, isolate);
        // Blending inside, which isolation keeps from the backdrop.
        let g = d.layers[0].children().unwrap()[1].id;
        let top = d.node(g).unwrap().children().unwrap()[2].id;
        d.node_mut(top).unwrap().blend = BlendMode::Multiply;
        let t = text(&d);
        assert_eq!(t.matches("/Ktrue").count(), 1, "isolate {isolate}");
        assert_eq!(t.contains("/Itrue/Ktrue"), isolate, "isolate {isolate}");
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        let mut found = vec![];
        back.walk(|n| {
            if n.knockout == vectorcraft_doc::Knockout::On {
                found.push(n.isolate);
            }
        });
        assert_eq!(found, [isolate]);
    }
}

/// A translucent knockout group is written as a form with its opacity around the `/K` group, and
/// reads back as one knockout group with that opacity and its isolation.
#[test]
fn a_translucent_knockout_group_reads_back_as_one_group() {
    for isolate in [false, true] {
        let mut d = knockout_squares(3, false, isolate);
        let g = d.layers[0].children().unwrap()[1].id;
        d.node_mut(g).unwrap().opacity = 0.5;
        let top = d.node(g).unwrap().children().unwrap()[2].id;
        d.node_mut(top).unwrap().blend = BlendMode::Multiply;
        let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
        let mut found = vec![];
        back.walk(|n| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }) {
                found.push((
                    n.knockout == vectorcraft_doc::Knockout::On,
                    n.isolate,
                    (n.opacity * 100.0).round(),
                    n.children().map_or(0, |c| c.len()),
                ));
            }
        });
        assert_eq!(found, [(true, isolate, 50.0, 3)], "isolate {isolate}");
    }
}

/// Elements whose opacity defines their knockout shape knock out less than a PDF knockout group
/// knocks out, and leave as much of the art below as they do drawn over it: they need no masks,
/// and 200 of them read back, every one of them.
#[test]
fn elements_whose_opacity_defines_their_knockout_shape_are_drawn_over_each_other() {
    let d = knockout_squares(200, true, false);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("knockout")), "{:?}", r.warnings);
    let t = text(&d);
    assert!(!t.contains("/Ktrue") && !t.contains("/S/Luminosity"));
    // The backdrop and the 200 squares.
    assert_eq!(painted_paths(&r.bytes), 201);
}

/// [`knockout_squares`] with fills at 50% opacity: at 50% object opacity, each square knocks out half
/// of what is below and covers a quarter of it.
fn half_filled_squares(n: usize) -> Document {
    let mut d = knockout_squares(n, false, false);
    let g = d.layers[0].children().unwrap()[1].id;
    for s in d.node_mut(g).unwrap().children_mut().unwrap() {
        std::sync::Arc::make_mut(s).appearance.fill_mut().unwrap().opacity = 0.5;
    }
    d
}

/// Elements under partly transparent knockout shapes at different opacities are drawn through one
/// mask each, with no warning, and the file draws as the canvas does.
#[test]
fn elements_under_partly_transparent_knockout_shapes_are_drawn_through_one_mask_each() {
    let mut d = half_filled_squares(8);
    let g = d.layers[0].children().unwrap()[1].id;
    for (i, s) in d.node_mut(g).unwrap().children_mut().unwrap().iter_mut().enumerate() {
        std::sync::Arc::make_mut(s).opacity = 0.125 * (i + 1) as f32;
    }
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(!r.warnings.iter().any(|w| w.contains("knockout")), "{:?}", r.warnings);
    let t = text(&d);
    assert!(!t.contains("/Ktrue"));
    // The top square is at full object opacity, so neither it nor the one below it needs a mask.
    assert_eq!(t.matches("/S/Luminosity").count(), 6);
    // The backdrop and the 8 squares (the masks' copies of them are opacity-mask art).
    assert_eq!(painted_paths(&r.bytes), 9);
    vectorcraft_testkit::raster::assert_similar(
        &vectorcraft_testkit::raster::render_artboard(&import(&r.bytes).unwrap()),
        &vectorcraft_testkit::raster::render_artboard(&d),
        4.0,
        0.01,
    );
}

/// A 20 × 20 square in `rgb` (0 to 255) at 50% opacity, in a group at `opacity` whose members don't
/// knock each other out: the group's knockout shape is half opaque.
fn half_opaque_group(d: &mut Document, rgb: [u8; 3], opacity: f32) -> Node {
    let mut square = bytes_square(d, rgb);
    square.opacity = 0.5;
    let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(square)]);
    (group.opacity, group.knockout) = (opacity, vectorcraft_doc::Knockout::Off);
    group
}

/// An opaque 20 × 20 square in `rgb` (0 to 255).
fn bytes_square(d: &mut Document, [r, g, b]: [u8; 3]) -> Node {
    let mut square = rect(Rect::new(0.0, 0.0, 20.0, 20.0), (f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0));
    square.id = d.alloc_id();
    square
}

/// A 20 × 20 document with a knockout group of a red square under `over`, bottom first.
fn knockout_over_red(mut d: Document, over: Vec<Node>) -> Document {
    let red = bytes_square(&mut d, [200, 0, 0]);
    let mut group = Node::group(NodeId(0), std::iter::once(red).chain(over).map(std::sync::Arc::new).collect());
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    d
}

/// Asserts that `d`, on the canvas and in the PDF file read back, draws `want` over white at `x`,
/// 10.
#[track_caller]
fn assert_drawn(d: &Document, x: u32, want: [u8; 3]) {
    let back = import(&export(d, &PdfOptions::default()).unwrap()).unwrap();
    for drawn in [d, &back] {
        vectorcraft_testkit::raster::assert_rgb(&vectorcraft_testkit::raster::render_artboard(drawn), x, 10, want, 4);
    }
}

/// The left half of a 20 × 20 document in blue.
fn blue_half(d: &mut Document) -> Node {
    let mut n = rect(Rect::new(0.0, 0.0, 10.0, 20.0), (0.0, 0.0, 200.0 / 255.0));
    n.id = d.alloc_id();
    n
}

/// A knockout clip group of `members` in a clipping path from 2 to 18 that is filled with red.
fn filled_clip(d: &mut Document, members: Vec<Node>) -> Node {
    let mut clip = rect(Rect::new(2.0, 2.0, 18.0, 18.0), (200.0 / 255.0, 0.0, 0.0));
    clip.id = d.alloc_id();
    clip.set_clipping_path(true);
    let children = std::iter::once(clip).chain(members).map(std::sync::Arc::new).collect();
    let mut group = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::Group { children, clip: true });
    group.knockout = vectorcraft_doc::Knockout::On;
    group
}

/// The elements of a knockout clip group knock out the fill of its clipping path too: a translucent
/// one and one that blends show the art below the group, and one with a partly transparent knockout
/// shape leaves as much of the fill as its shape lets through.
#[test]
fn members_of_a_knockout_clip_group_knock_out_the_fill_of_its_clipping_path() {
    type Member = fn(&mut Document) -> Node;
    let translucent: Member = |d| Node { opacity: 0.5, ..blue_half(d) };
    let half_shape: Member = |d| half_opaque_group(d, [0, 0, 200], 0.5);
    let multiplied: Member = |d| {
        let mut n = rect(Rect::new(0.0, 0.0, 10.0, 20.0), (0.4, 0.8, 1.0));
        (n.id, n.blend) = (d.alloc_id(), BlendMode::Multiply);
        n
    };
    // The member, the color it shows over the fill, and the knockout groups and the masks of the
    // elements above in the file.
    let cases = [
        ("translucent", translucent, [128, 128, 228], 1, 0),
        ("half shape", half_shape, [164, 64, 114], 0, 1),
        ("multiplied", multiplied, BLUE, 1, 0),
    ];
    for (case, member, want, knockouts, masks) in cases {
        let mut d = Document::new(20.0, 20.0);
        let member = member(&mut d);
        let group = filled_clip(&mut d, vec![member]);
        add(&mut d, group);
        let t = text(&d);
        assert_eq!((t.matches("/Ktrue").count(), t.matches("/S/Luminosity").count()), (knockouts, masks), "{case}");
        assert_drawn(&d, 5, want);
    }
}

/// Around the translucent member the fill of the clipping path shows, and its stroke is drawn over
/// both, outside the clip too.
#[test]
fn the_fill_and_stroke_of_a_clipping_path_show_around_a_member_that_knocks_out() {
    let mut d = Document::new(20.0, 20.0);
    let member = Node { opacity: 0.5, ..blue_half(&mut d) };
    let mut group = filled_clip(&mut d, vec![member]);
    let clip = std::sync::Arc::make_mut(&mut group.children_mut().unwrap()[0]);
    clip.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)));
    add(&mut d, group);
    for (x, want) in [(0, [255; 3]), (1, [0; 3]), (2, [0; 3]), (6, [128, 128, 228]), (14, [200, 0, 0])] {
        assert_drawn(&d, x, want);
    }
}

/// The fill of the clipping path knocks out in an isolated group, at a group opacity, through an
/// opacity mask, and in a neutral clip group in a knockout group, where the green below it shows.
#[test]
fn a_clipping_path_fill_is_knocked_out_whatever_the_group_is_in() {
    type Change = fn(&mut Document, Node) -> Node;
    let isolated: Change = |_, g| Node { isolate: true, ..g };
    let faded: Change = |_, g| Node { opacity: 0.5, ..g };
    let masked: Change = |_, mut g| {
        let shown = rect(Rect::new(0.0, 0.0, 10.0, 20.0), (1.0, 1.0, 1.0));
        g.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shown, true)));
        g
    };
    let nested: Change = |d, mut g| {
        g.knockout = vectorcraft_doc::Knockout::Neutral;
        let green = bytes_square(d, [0, 160, 0]);
        let mut outer = Node::group(d.alloc_id(), vec![std::sync::Arc::new(green), std::sync::Arc::new(g)]);
        outer.knockout = vectorcraft_doc::Knockout::On;
        outer
    };
    let cases = [
        ("isolated", isolated, [128, 128, 228], [200, 0, 0]),
        ("faded", faded, [191, 191, 241], [228, 128, 128]),
        ("masked", masked, [128, 128, 228], [255; 3]),
        ("nested", nested, [0, 80, 100], [200, 0, 0]),
    ];
    for (case, change, on_member, on_fill) in cases {
        let mut d = Document::new(20.0, 20.0);
        let member = Node { opacity: 0.5, ..blue_half(&mut d) };
        let group = filled_clip(&mut d, vec![member]);
        let group = change(&mut d, group);
        add(&mut d, group);
        assert_eq!(text(&d).matches("/Ktrue").count(), 1, "{case}");
        assert_drawn(&d, 5, on_member);
        assert_drawn(&d, 14, on_fill);
    }
}

/// The file reads back as a clip group whose fill is the lowest element of a knockout group.
#[test]
fn a_knocked_out_clipping_path_fill_reads_back_as_the_lowest_element() {
    let mut d = Document::new(20.0, 20.0);
    let member = Node { opacity: 0.5, ..blue_half(&mut d) };
    let group = filled_clip(&mut d, vec![member]);
    add(&mut d, group);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let (mut clips, mut opacities) = (0, vec![]);
    back.walk(|n| {
        clips += usize::from(n.clips());
        if n.knockout == vectorcraft_doc::Knockout::On {
            opacities.extend(n.children().unwrap().iter().filter(|c| !c.is_clipping_path()).map(|c| (c.opacity * 100.0).round()));
        }
    });
    assert_eq!(opacities, [100.0, 50.0]);
    assert!(clips > 0, "the clip group");
}

/// Without a knockout group, and under members that cover as much of the fill as they knock out, the
/// fill is drawn below the members in no group of its own.
#[test]
fn a_clipping_path_fill_that_no_member_knocks_out_needs_no_knockout_group() {
    type Change = fn(&mut Node);
    let opaque: Change = |_| {};
    let shaped: Change = |g| {
        let member = std::sync::Arc::make_mut(&mut g.children_mut().unwrap()[1]);
        (member.opacity, member.knockout_shape) = (0.5, true);
    };
    let plain: Change = |g| {
        std::sync::Arc::make_mut(&mut g.children_mut().unwrap()[1]).opacity = 0.5;
        g.knockout = vectorcraft_doc::Knockout::Off;
    };
    let cases = [("opaque", opaque, [0, 0, 200]), ("shaped", shaped, [100, 0, 100]), ("no knockout", plain, [100, 0, 100])];
    for (case, change, want) in cases {
        let mut d = Document::new(20.0, 20.0);
        let member = blue_half(&mut d);
        let mut group = filled_clip(&mut d, vec![member]);
        change(&mut group);
        add(&mut d, group);
        let t = text(&d);
        assert!(!t.contains("/Ktrue") && !t.contains("/S/Luminosity") && !t.contains("/S/Alpha"), "{case}: {t}");
        assert_drawn(&d, 5, want);
    }
}

/// An element with a brushed stroke of opaque art knocks out the fill in a PDF knockout group, also
/// when only the stroke itself blends. A translucent brushed stroke lets the fill show, so the fill is
/// written below the group then, with a warning.
#[test]
fn elements_with_brushed_strokes_knock_out_a_clipping_path_fill_when_they_paint_opaquely() {
    type Change = fn(&mut Node, &mut vectorcraft_doc::StrokeLayer);
    let faded: Change = |n, _| n.opacity = 0.5;
    let multiplied: Change = |_, st| st.blend = BlendMode::Multiply;
    let translucent: Change = |_, st| st.opacity = 0.5;
    // The opacity of a blue element beside it, the color that one shows, and whether the fill is knocked
    // out.
    let cases = [
        ("faded", faded, 0.5, [128, 128, 228], true),
        ("multiplied", multiplied, 1.0, [0, 0, 200], true),
        ("translucent", translucent, 0.5, [100, 0, 100], false),
    ];
    for (case, change, opacity, want, knocked_out) in cases {
        let mut d = Document::new(20.0, 20.0);
        let first = Node { opacity, ..blue_half(&mut d) };
        let mut member = rect(Rect::new(12.0, 6.0, 16.0, 14.0), (0.0, 0.6, 0.0));
        member.id = d.alloc_id();
        let mut st = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        st.brush = Some("3 pt. Round".into());
        change(&mut member, &mut st);
        member.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(st));
        let group = filled_clip(&mut d, vec![first, member]);
        add(&mut d, group);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_FILL), !knocked_out, "{case}: {:?}", r.warnings);
        assert!(!knocked_out || text(&d).contains("/Ktrue"), "{case}");
        let back = vectorcraft_testkit::raster::render_artboard(&import(&r.bytes).unwrap());
        vectorcraft_testkit::raster::assert_rgb(&back, 5, 10, want, 4);
    }
}

/// The two pieces of a mesh-warped image of `pixels`, one point a pixel. The triangles clip the pieces,
/// or mask them when `masked`.
pub(super) fn warped_pieces(d: &mut Document, pixels: &image::RgbaImage, masked: bool) -> Vec<Node> {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

    let (width, height) = pixels.dimensions();
    let mut png = std::io::Cursor::new(vec![]);
    pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
    d.images.insert("warped".into(), ImageBlob::new("image/png", png.into_inner()));
    let xf = craft_geom::Affine::IDENTITY;
    let im = ImageObject { key: "warped".into(), width, height, xf, link: None, placement: Default::default(), pixels: None };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let warped = vectorcraft_doc::live::mesh_warp_image(&image, &im, &|p| p, 1, false, masked);
    let mut pieces: Vec<Node> = warped.children().unwrap().iter().map(|c| Node::clone(c)).collect();
    assert_eq!(pieces.len(), 2);
    for piece in &mut pieces {
        piece.id = d.alloc_id();
        for c in piece.children_mut().into_iter().flatten() {
            std::sync::Arc::make_mut(c).id = d.alloc_id();
        }
    }
    pieces
}

/// The pieces of a half transparent mesh-warped image knock out the fill of the clipping path they are
/// in under their whole triangles.
#[test]
fn the_pieces_of_a_see_through_warped_image_knock_out_a_clipping_path_fill() {
    let mut d = Document::new(20.0, 20.0);
    let pieces = warped_pieces(&mut d, &image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, 128])), false);
    let group = filled_clip(&mut d, pieces);
    add(&mut d, group);
    // One point in each piece, away from the diagonal between them.
    for x in [5, 15] {
        assert_drawn(&d, x, [127, 127, 227]);
    }
}

/// They do so too when the group has other elements, which they knock out as well when those are below
/// them: neither the fill nor a green square shows in the clear pixels of the image or through its half
/// transparent ones.
#[test]
fn the_pieces_of_a_see_through_warped_image_knock_out_what_is_below_them_beside_other_elements() {
    let half_clear = image::RgbaImage::from_fn(10, 20, |x, _| image::Rgba([0, 0, 200, if x < 6 { 0 } else { 128 }]));
    for (masked, square_below) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = Document::new(20.0, 20.0);
        let mut members = vec![];
        if square_below {
            members.push(rect(Rect::new(0.0, 0.0, 10.0, 20.0), (0.0, 0.6, 0.0)));
        }
        members.extend(warped_pieces(&mut d, &half_clear, masked));
        members.push(rect(Rect::new(12.0, 6.0, 16.0, 14.0), (0.0, 0.6, 0.0)));
        for member in &mut members {
            member.id = d.alloc_id();
        }
        let group = filled_clip(&mut d, members);
        add(&mut d, group);
        // The clear pixels, the half transparent ones, the square beside the image and the fill.
        for (x, want) in [(3, [255; 3]), (8, [127, 127, 227]), (13, [0, 153, 0]), (17, [200, 0, 0])] {
            assert_drawn(&d, x, want);
        }
    }
}

/// A piece whose image is moved off part of the triangle that masks it knocks out a square that only the
/// triangle reaches.
#[test]
fn a_warped_image_piece_knocks_out_what_its_triangle_covers_beside_its_image() {
    let mut d = Document::new(20.0, 20.0);
    let square = rect(Rect::new(0.0, 0.0, 3.5, 20.0), (0.0, 0.6, 0.0));
    let mut members = vec![square];
    members.extend(warped_pieces(&mut d, &image::RgbaImage::from_pixel(10, 20, image::Rgba([0, 0, 200, 128])), true));
    for member in &mut members {
        member.id = d.alloc_id();
        if let vectorcraft_doc::NodeKind::Image(im) = &mut member.kind {
            im.xf = craft_geom::Affine::translate((6.0, 0.0)) * im.xf;
        }
    }
    let group = filled_clip(&mut d, members);
    add(&mut d, group);
    for (x, want) in [(2, [255; 3]), (8, [127, 127, 227]), (17, [200, 0, 0])] {
        assert_drawn(&d, x, want);
    }
}

/// A live blend with three steps between a red square and a blue one at `opacity`. All five cover
/// the middle of a 20 × 20 document.
fn red_to_blue_blend(d: &mut Document, opacity: f32, knockout: vectorcraft_doc::Knockout) -> Node {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind};

    let mut first = rect(Rect::new(0.0, 0.0, 12.0, 20.0), (200.0 / 255.0, 0.0, 0.0));
    first.id = d.alloc_id();
    let mut last = rect(Rect::new(8.0, 0.0, 20.0, 20.0), (0.0, 0.0, 200.0 / 255.0));
    (last.id, last.opacity) = (d.alloc_id(), opacity);
    let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![first.into(), last.into()], spec: Box::new(spec) });
    blend.knockout = knockout;
    blend
}

/// The translucent steps of a live blend that knocks out are one PDF knockout group, as after
/// Expand, with the blend's own opacity and blend mode around it. Without knockout the steps show
/// through each other, and opaque steps need no group.
#[test]
fn the_steps_of_a_live_blend_knock_out_as_on_the_canvas() {
    use vectorcraft_doc::Knockout;

    // The last key's opacity, the blend's knockout, opacity and mode, the color where every step
    // is, and the knockout groups in the file.
    let cases = [
        (0.2, Knockout::On, 1.0, BlendMode::Normal, [204, 204, 244], 1),
        (0.2, Knockout::On, 0.5, BlendMode::Normal, [230, 230, 250], 1),
        (0.2, Knockout::On, 1.0, BlendMode::Multiply, [204, 204, 244], 1),
        (0.2, Knockout::Off, 1.0, BlendMode::Normal, [76, 0, 124], 0),
        (0.2, Knockout::Neutral, 1.0, BlendMode::Normal, [76, 0, 124], 0),
        (1.0, Knockout::On, 1.0, BlendMode::Normal, [0, 0, 200], 0),
    ];
    for (last, knockout, opacity, mode, want, groups) in cases {
        let mut d = Document::new(20.0, 20.0);
        let mut blend = red_to_blue_blend(&mut d, last, knockout);
        (blend.opacity, blend.blend) = (opacity, mode);
        let expanded = vectorcraft_doc::live::expanded_group(&blend, None);
        for n in [blend, expanded] {
            let mut d = d.clone();
            let case = format!("{} with the last key at {last}, knockout {knockout:?}, {opacity} {mode:?}", n.kind_label());
            add(&mut d, n);
            assert_eq!(text(&d).matches("/Ktrue").count(), groups, "{case}");
            assert_drawn(&d, 10, want);
        }
    }
}

/// The first of three steps between a clipping group and a path is the clipping group painted with
/// the path's fill, which covers its red member on the canvas and in the file.
#[test]
fn a_step_of_a_blend_that_is_a_group_with_a_fill_of_its_own_is_painted() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind};

    let mut d = Document::new(100.0, 20.0);
    let left = Rect::new(0.0, 0.0, 10.0, 20.0);
    let mut clip = rect(left, (0.0, 0.0, 0.0));
    clip.id = d.alloc_id();
    clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut member = rect(left, (200.0 / 255.0, 0.0, 0.0));
    member.id = d.alloc_id();
    let window = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip.into(), member.into()], clip: true });
    let mut last = rect(Rect::new(80.0, 0.0, 90.0, 20.0), (0.0, 0.0, 200.0 / 255.0));
    last.id = d.alloc_id();
    let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
    add(&mut d, Node::new(NodeId(0), NodeKind::Blend { children: vec![window.into(), last.into()], spec: Box::new(spec) }));
    assert_drawn(&d, 5, [200, 0, 0]);
    assert_drawn(&d, 25, [0, 0, 200]);
}

/// The steps of a live blend between two paths with a Multiply fill isolate their blending as the
/// nearer key does: the step next to the isolating key covers the art below it, and the others
/// multiply with it, on the canvas and in the file.
#[test]
fn a_step_next_to_an_isolating_key_does_not_blend_with_the_art_below() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind};

    let multiplied_orange = [102, 122, 51];
    for (first, second) in [(true, false), (false, true), (false, false)] {
        let [next_to_first, next_to_second] = [first, second].map(|isolate| if isolate { BLUE } else { multiplied_orange });
        let mut d = Document::new(100.0, 20.0);
        add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 20.0), (1.0, 0.6, 0.2)));
        // Both keys are 16 wide, at x 2 and 82, so the three steps are at x 22, 42 and 62.
        let a = multiplied(&mut d, first);
        let mut b = multiplied(&mut d, second);
        b.transform(craft_geom::Affine::translate((80.0, 0.0)), false);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        add(&mut d, Node::new(NodeId(0), NodeKind::Blend { children: vec![a.into(), b.into()], spec }));
        assert_drawn(&d, 10, next_to_first);
        assert_drawn(&d, 30, next_to_first);
        assert_drawn(&d, 70, next_to_second);
        assert_drawn(&d, 90, next_to_second);
    }
}

/// A blend that is neutral to knockout knocks out inside a knockout group. The blend is one element
/// of that group: the art below shows through as much as the steps let it.
#[test]
fn a_neutral_live_blend_knocks_out_in_a_knockout_group() {
    let mut d = Document::new(20.0, 20.0);
    let blend = red_to_blue_blend(&mut d, 0.2, vectorcraft_doc::Knockout::Neutral);
    // A fifth blue over the red square.
    assert_drawn(&knockout_over_red(d, vec![blend]), 10, [160, 0, 40]);
}

/// A step that is a live object is one element of the blend's knockout group: the pieces of a
/// Repeat show through each other, and knock out the steps below together.
#[test]
fn a_repeat_in_the_steps_of_a_live_blend_is_one_element() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Knockout, NodeKind, RepeatKind, RepeatSpec};

    let mut d = Document::new(20.0, 20.0);
    // A half-opaque square and its reflection, one on the other: 75% of the color.
    let mut mirrored = |opacity: f32| {
        let mut square = bytes_square(&mut d, [0, 0, 200]);
        square.opacity = 0.5;
        let kind = RepeatKind::Mirror { angle: 90.0, center: craft_geom::Point::new(10.0, 10.0) };
        let mut n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![square.into()] }));
        n.opacity = opacity;
        std::sync::Arc::new(n)
    };
    let children = vec![mirrored(0.5), mirrored(1.0)];
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
    blend.knockout = Knockout::On;
    add(&mut d, blend);
    // Each step leaves a quarter of what is below it, and adds 75% of blue at its own opacity (50%,
    // 75% and 100%): 91.4% in all.
    assert_drawn(&d, 10, [22, 22, 205]);
}

/// Steps whose translucency is in their fills look the same drawn over each other, so they need no
/// knockout group, which could not hold their brushed strokes. A brush whose art multiplies with
/// what is below it does need the group.
#[test]
fn steps_with_translucent_fills_and_brushed_strokes_need_no_knockout_group() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::AppearanceItem;

    for (art_blend, grouped) in [(vectorcraft_color::BlendMode::Normal, false), (vectorcraft_color::BlendMode::Multiply, true)] {
        let mut d = Document::new(20.0, 20.0);
        let mut art = bytes_square(&mut d, [0, 0, 0]);
        art.blend = art_blend;
        store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art, size: (1.0, 1.0), ..Default::default() }) }]);
        let mut blend = red_to_blue_blend(&mut d, 1.0, vectorcraft_doc::Knockout::On);
        for key in blend.children_mut().unwrap() {
            let key = std::sync::Arc::make_mut(key);
            for item in &mut key.appearance.items {
                if let AppearanceItem::Fill(fill) = item {
                    fill.opacity = 0.5;
                }
            }
            let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.5);
            stroke.brush = Some("Dots".into());
            key.appearance.items.push(AppearanceItem::Stroke(stroke));
        }
        add(&mut d, blend);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_BRUSHES), grouped, "{art_blend:?}: {:?}", r.warnings);
        if !grouped {
            assert!(!text(&d).contains("/Ktrue"));
            // Five half-opaque fills over each other.
            assert_drawn(&d, 10, [49, 8, 161]);
        }
    }
}

/// An element of a knockout group with a partly transparent knockout shape leaves as much of the
/// art below as its shape lets through, whatever its own opacity, as on the canvas. The elements
/// below one that paints as its shape need no mask for it.
#[test]
fn a_translucent_knockout_shape_keeps_the_art_below_as_on_the_canvas() {
    let (green, blue, yellow) = ([0, 160, 0], [0, 0, 200], [200, 200, 0]);
    /// A group's color and opacity (`None` for a plain opaque square).
    type Element = ([u8; 3], Option<f32>);
    // The elements over the red square, bottom first, the color they show and the masks they need.
    let cases: [(&[Element], [u8; 3], usize); 5] = [
        // Half of the red, half blue.
        (&[(blue, Some(1.0))], [100, 0, 100], 0),
        // Half of the red, a quarter blue.
        (&[(blue, Some(0.5))], [164, 64, 114], 1),
        // The green covers the red, and half of it shows.
        (&[(green, None), (blue, Some(0.5))], [64, 144, 114], 2),
        // A quarter of the red, an eighth green, a quarter blue.
        (&[(green, Some(0.5)), (blue, Some(0.5))], [146, 116, 146], 2),
        // An eighth of the red, a sixteenth green, a quarter blue, a tenth yellow.
        (&[(green, Some(0.5)), (blue, Some(1.0)), (yellow, Some(0.2))], [163, 148, 168], 3),
    ];
    for (over, want, masks) in cases {
        let mut d = Document::new(20.0, 20.0);
        let elements = over
            .iter()
            .map(|(rgb, opacity)| match opacity {
                Some(o) => half_opaque_group(&mut d, *rgb, *o),
                None => bytes_square(&mut d, *rgb),
            })
            .collect();
        let d = knockout_over_red(d, elements);
        assert_eq!(text(&d).matches("/S/Luminosity").count(), masks, "{over:?}");
        assert_drawn(&d, 10, want);
    }
}

/// An opacity mask that does not define the knockout shape hides the element, not what the shape
/// knocks out: where it is black, the art below still shows through the shape by half.
#[test]
fn a_masked_element_with_a_translucent_knockout_shape_keeps_the_art_below() {
    let mut d = Document::new(20.0, 20.0);
    let mut blue = half_opaque_group(&mut d, [0, 0, 200], 1.0);
    let mut mask = vectorcraft_doc::OpacityMask::new(rect(Rect::new(0.0, 0.0, 10.0, 20.0), (1.0, 1.0, 1.0)), true);
    mask.linked = false;
    blue.extras_mut().mask = Some(Box::new(mask));
    let d = knockout_over_red(d, vec![blue]);
    // Half of the red and half blue, then half of the red over the white paper.
    assert_drawn(&d, 5, [100, 0, 100]);
    assert_drawn(&d, 15, [228, 128, 128]);
}

/// One triangle of a 100 × 100 pt image in `rgba` cut into two (with `masked`, by an opacity mask): the
/// one below the diagonal from the top left, or with `mirrored` the one above the other diagonal.
fn half_piece(d: &mut Document, key: &str, rgba: [u8; 4], masked: bool, mirrored: bool) -> Node {
    use craft_geom::{Affine, Point};
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

    let img = Image::from_raw(4, 4, ChannelLayout::Rgba, SampleType::U8, rgba.repeat(16)).unwrap();
    d.images.insert(key.into(), ImageBlob::png(encode(&img, Format::Png, &EncodeOptions::default()).unwrap()));
    let xf = Affine::scale(25.0);
    let im = ImageObject { key: key.into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
    let place = |p: Point| if mirrored { Point::new(100.0 - p.x, p.y) } else { p };
    let pieces = vectorcraft_doc::live::mesh_warp_image(&n, &im, &place, 1, false, masked);
    (*pieces.children().unwrap()[usize::from(!mirrored)]).clone()
}

/// A half-transparent blending warp piece whose opacity and mask define its knockout shape is drawn over
/// what a mask of its own alpha leaves of the lower piece. That hides too much, and the export warns.
#[test]
fn a_see_through_blending_warp_piece_whose_opacity_defines_its_shape_warns() {
    // The upper piece's blend mode, whether its opacity and mask define its shape, whether the export
    // warns, and the color where the pieces overlap.
    for (blend, as_shape, warns, want) in [
        (BlendMode::Normal, true, false, [128, 0, 100]),
        (BlendMode::Multiply, false, false, [255, 127, 127]),
        (BlendMode::Multiply, true, true, [128, 64, 113]),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 128], false, true);
        (upper.knockout_shape, upper.blend) = (as_shape, blend);
        let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        let reported = r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDES);
        assert_eq!(reported, warns, "{blend:?}, shape {as_shape}: {:?}", r.warnings);
        let image = vectorcraft_testkit::raster::render_artboard(&import(&r.bytes).unwrap());
        vectorcraft_testkit::raster::assert_rgb(&image, 15, 50, want, 4);
    }
}

/// A brushed stroke on the opacity mask of a Normal warp piece leaves the lower piece visible
/// through the upper piece's transparency.
#[test]
fn a_warp_piece_with_a_brushed_opacity_mask_keeps_the_piece_below_visible() {
    let mut d = Document::new(100.0, 100.0);
    let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], true, false);
    let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 128], true, true);
    upper.knockout_shape = true;
    let brushed = brushed_square().appearance.items.pop().unwrap();
    std::sync::Arc::make_mut(&mut upper.extras_mut().mask.as_mut().unwrap().art).appearance.items.push(brushed);
    let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(!r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDES), "{:?}", r.warnings);
    let image = vectorcraft_testkit::raster::render_artboard(&import(&r.bytes).unwrap());
    vectorcraft_testkit::raster::assert_rgb(&image, 15, 50, [128, 0, 100], 4);
}

/// Where two pieces of mesh-warped images overlap, the lower one shows through the upper one's own
/// transparency when the upper one's opacity and mask define its knockout shape, as on the canvas,
/// also with another object in the group. Otherwise the upper piece hides it over its whole triangle.
#[test]
fn a_warp_piece_whose_opacity_defines_its_shape_knocks_out_by_its_own_alpha() {
    // The upper piece's alpha, whether its opacity and mask define its shape, whether another object is
    // in the group, and the color where the pieces overlap.
    for (alpha, as_shape, beside, want) in [
        (0, false, false, [255, 255, 255]),
        (0, true, false, [0, 0, 200]),
        (0, true, true, [0, 0, 200]),
        (128, false, false, [255, 127, 127]),
        (128, true, false, [128, 0, 100]),
        (128, true, true, [128, 0, 100]),
    ] {
        for masked in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
            let mut upper = half_piece(&mut d, "upper", [255, 0, 0, alpha], masked, true);
            upper.knockout_shape = as_shape;
            let mut children = vec![lower.into(), upper.into()];
            if beside {
                let mut square = rect(Rect::new(90.0, 40.0, 98.0, 48.0), (0.0, 0.6, 0.0));
                square.id = d.alloc_id();
                children.push(square.into());
            }
            let mut group = Node::group(NodeId(0), children);
            group.knockout = vectorcraft_doc::Knockout::On;
            add(&mut d, group);
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            for (what, drawn) in [("canvas", &d), ("file", &back)] {
                let image = vectorcraft_testkit::raster::render_artboard(drawn);
                // Where the pieces overlap, and the lower piece alone.
                for (x, y, want) in [(15, 50, want), (50, 85, [0, 0, 200])] {
                    let got = image.over_white(x, y);
                    let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                    let case = format!("alpha {alpha}, shape {as_shape}, beside {beside}, masked {masked}");
                    assert!(off <= Some(4), "{case}, {what} at {x},{y}: {got:?}, want {want:?}");
                }
            }
        }
    }
}

/// Draws a knockout group of two pieces of mesh-warped images, `lower` and `upper`, and of a green
/// square when `beside`, on the canvas and from the exported file, and compares both with `want`: the
/// place of a pixel and its color.
fn assert_pieces(mut d: Document, (lower, upper): (Node, Node), beside: bool, case: &str, want: &[(u32, u32, [u8; 3])]) {
    let mut children = vec![lower.into(), upper.into()];
    if beside {
        let mut square = rect(Rect::new(90.0, 40.0, 98.0, 48.0), (0.0, 0.6, 0.0));
        square.id = d.alloc_id();
        children.push(square.into());
    }
    let mut group = Node::group(NodeId(0), children);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    for (what, drawn) in [("canvas", &d), ("file", &back)] {
        let image = vectorcraft_testkit::raster::render_artboard(drawn);
        for &(x, y, want) in want {
            let got = image.over_white(x, y);
            let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
            assert!(off <= Some(4), "{case}, beside {beside}, {what} at {x},{y}: {got:?}, want {want:?}");
        }
    }
}

/// Opaque pieces of mesh-warped images with a blend mode do not blend with each other where they
/// overlap: they are the elements of a PDF knockout group.
#[test]
fn blending_warp_pieces_knock_out_the_pieces_below() {
    for (masked, beside) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], masked, true);
        upper.blend = BlendMode::Multiply;
        // Where the pieces overlap, and the lower piece alone.
        let want = [(15, 50, [255, 0, 0]), (50, 85, [0, 0, 200])];
        assert_pieces(d, (lower, upper), beside, &format!("masked {masked}"), &want);
    }
}

/// Pieces that all have one blend mode blend with the art below the warped image and not with each other,
/// on the canvas and in the PDF opened again. When the warped image is isolated, they do not blend with that
/// art either, nor when it is over a green square in a knockout group that is isolated. The file has them in
/// one group with that blend mode, and no PDF knockout group for a warped image that is alone.
#[test]
fn warp_pieces_with_one_blend_mode_are_one_blending_group() {
    for (isolated, over_square, alpha, upper_want, lower_want) in [
        (false, false, 255, [200, 0, 0], [0, 200, 0]),
        (false, false, 128, [227, 127, 0], [127, 227, 0]),
        (true, false, 255, [200, 0, 200], [0, 200, 200]),
        (true, false, 128, [227, 127, 100], [127, 227, 100]),
        (true, true, 255, [200, 0, 200], [0, 200, 200]),
    ] {
        for masked in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), (1.0, 1.0, 0.0)));
            let mut lower = half_piece(&mut d, "lower", [0, 200, 200, alpha], masked, false);
            let mut upper = half_piece(&mut d, "upper", [200, 0, 200, alpha], masked, true);
            (lower.blend, upper.blend) = (BlendMode::Multiply, BlendMode::Multiply);
            let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into()]);
            group.knockout = vectorcraft_doc::Knockout::On;
            if over_square {
                let mut square = rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.0, 0.6, 0.0));
                (square.id, group.id) = (d.alloc_id(), d.alloc_id());
                group = Node::group(NodeId(0), vec![square.into(), group.into()]);
                group.knockout = vectorcraft_doc::Knockout::On;
            }
            group.isolate = isolated;
            add(&mut d, group);
            let case = format!("isolated {isolated}, over a square {over_square}, alpha {alpha}, masked {masked}");
            assert!(over_square || !text(&d).contains("/Ktrue"), "{case}");
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            for (what, drawn) in [("canvas", &d), ("file", &back)] {
                let image = vectorcraft_testkit::raster::render_artboard(drawn);
                // Where the pieces overlap, and the lower piece alone.
                for (x, y, want) in [(15, 50, upper_want), (50, 85, lower_want)] {
                    let got = image.over_white(x, y);
                    let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                    assert!(off <= Some(4), "{case}, {what} at {x},{y}: {got:?}, want {want:?}");
                }
            }
        }
    }
}

/// Beside another object, a piece over another is in the lower one's soft mask only when the image is
/// partly transparent where they overlap: a mask over opaque pixels leaves a light line along the edge.
#[test]
fn opaque_warp_pieces_beside_another_object_take_no_soft_masks() {
    for alpha in [255, 128] {
        let mut d = Document::new(20.0, 20.0);
        let mut members = warped_pieces(&mut d, &image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, alpha])), false);
        let mut square = rect(Rect::new(12.0, 6.0, 16.0, 14.0), (0.0, 0.6, 0.0));
        square.id = d.alloc_id();
        members.push(square);
        let mut group = Node::group(NodeId(0), members.into_iter().map(std::sync::Arc::new).collect());
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        assert_eq!(text(&d).contains("/Luminosity"), alpha < 255, "alpha {alpha}");
    }
}

/// With downsampling on, a piece of an image with a half-transparent pixel away from the overlap stays in the
/// soft mask of the piece below it: resampling can move that transparency.
#[test]
fn downsampling_keeps_soft_masks_for_warp_pieces_of_a_partly_transparent_image() {
    let mut d = Document::new(20.0, 20.0);
    let pixels = image::RgbaImage::from_fn(20, 20, |x, y| image::Rgba([0, 0, 200, if (x, y) == (19, 0) { 128 } else { 255 }]));
    let mut members = warped_pieces(&mut d, &pixels, false);
    let mut square = rect(Rect::new(12.0, 6.0, 16.0, 14.0), (0.0, 0.6, 0.0));
    square.id = d.alloc_id();
    members.push(square);
    let mut group = Node::group(NodeId(0), members.into_iter().map(std::sync::Arc::new).collect());
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    for (method, masked) in [(Downsample::None, false), (Downsample::Bicubic, true)] {
        let mut options = PdfOptions::uncompressed();
        let c = &mut options.settings.compression;
        (c.color.downsample, c.gray.downsample, c.mono.downsample) = (method, method, method);
        let file = String::from_utf8_lossy(&export(&d, &options).unwrap()).replace(' ', "");
        assert_eq!(file.contains("/Luminosity"), masked, "resampled {masked}");
    }
}

/// Beside a piece that blends, a half-transparent piece whose opacity and mask define its knockout
/// shape still knocks out by its own alpha.
#[test]
fn a_warp_piece_knocks_out_by_its_own_alpha_beside_a_blending_one() {
    let mut d = Document::new(100.0, 100.0);
    let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], false, false);
    let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 128], false, true);
    upper.knockout_shape = true;
    let mut corner = half_piece(&mut d, "corner", [0, 160, 0, 255], false, true);
    corner.transform(craft_geom::Affine::translate((90.0, 90.0)), false);
    corner.blend = BlendMode::Multiply;
    let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into(), corner.into()]);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    for drawn in [&d, &back] {
        let image = vectorcraft_testkit::raster::render_artboard(drawn);
        vectorcraft_testkit::raster::assert_rgb(&image, 15, 50, [128, 0, 100], 4);
        vectorcraft_testkit::raster::assert_rgb(&image, 95, 97, [0, 160, 0], 4);
    }
}

/// A translucent piece away from an opaque blending overlap leaves the overlap in a PDF knockout
/// group. When the blending overlap is translucent, soft masks handle the knockout.
#[test]
fn an_opaque_blending_warp_overlap_uses_a_pdf_knockout_group_beside_a_translucent_piece() {
    for alpha in [255, 128] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, alpha], false, true);
        upper.blend = BlendMode::Multiply;
        let mut corner = half_piece(&mut d, "corner", [0, 160, 0, 128], false, true);
        corner.transform(craft_geom::Affine::translate((90.0, 90.0)), false);
        let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into(), corner.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        assert_eq!(text(&d).contains("/Ktrue"), alpha == 255);
        if alpha == 255 {
            let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
            for drawn in [&d, &back] {
                let image = vectorcraft_testkit::raster::render_artboard(drawn);
                vectorcraft_testkit::raster::assert_rgb(&image, 15, 50, [255, 0, 0], 4);
            }
        }
    }
}

/// A clipping stroke on a blending warp piece leaves the lower piece visible outside the upper triangle.
#[test]
fn a_blending_warp_piece_with_a_clipping_stroke_uses_soft_masks() {
    for stroked in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 255, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], false, true);
        upper.blend = BlendMode::Multiply;
        if stroked {
            let clip = std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[0]);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 40.0).into();
            clip.appearance.stroke_mut().unwrap().opacity = 0.5;
        }
        let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let bytes = export(&d, &PdfOptions::uncompressed()).unwrap();
        assert_eq!(String::from_utf8_lossy(&bytes).replace(' ', "").contains("/Ktrue"), !stroked);
        if stroked {
            // The matching blue stroke preserves the lower piece's color outside the outline, where
            // a PDF knockout group would lighten it.
            let (x, y) = (35, 75);
            let canvas = vectorcraft_testkit::raster::render_artboard(&d);
            let reopened = vectorcraft_testkit::raster::render_artboard(&import(&bytes).unwrap());
            vectorcraft_testkit::raster::assert_rgb(&canvas, x, y, [0, 0, 255], 4);
            vectorcraft_testkit::raster::assert_rgb(&reopened, x, y, [0, 0, 255], 4);
        }
    }
}

/// Beside a piece that blends, the stroke on the clipping path of a piece whose opacity and mask define
/// its knockout shape erases the lower piece as much as it is painted. Only with an opaque stroke are
/// the pieces a PDF knockout group.
#[test]
fn a_clipping_stroke_of_a_warp_piece_knocks_out_by_its_own_opacity() {
    for (opacity, in_group, want) in [(1.0, true, [0, 255, 0]), (0.5, false, [0, 128, 128])] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 255, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], false, true);
        upper.knockout_shape = true;
        let clip = std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[0]);
        clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 40.0).into();
        clip.appearance.stroke_mut().unwrap().opacity = opacity;
        let mut corner = half_piece(&mut d, "corner", [0, 160, 0, 255], false, true);
        corner.transform(craft_geom::Affine::translate((90.0, 90.0)), false);
        corner.blend = BlendMode::Multiply;
        let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into(), corner.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let bytes = export(&d, &PdfOptions::uncompressed()).unwrap();
        assert_eq!(String::from_utf8_lossy(&bytes).replace(' ', "").contains("/Ktrue"), in_group, "stroke at {opacity}");
        let back = import(&bytes).unwrap();
        for drawn in [&d, &back] {
            let image = vectorcraft_testkit::raster::render_artboard(drawn);
            // Under the stroke, outside the upper triangle and inside the lower one.
            vectorcraft_testkit::raster::assert_rgb(&image, 35, 75, want, 4);
        }
    }
}

/// A stack with at most one outline knockout stays within the comparison budget, even when every
/// lower piece needs a soft mask containing the top triangle.
#[test]
fn overlapping_warp_pieces_with_at_most_one_outline_knockout_export_without_an_overlap_warning() {
    for (count, top_by_outline) in [(8, true), (1100, true), (1100, false)] {
        let mut d = Document::new(100.0, 100.0);
        let mut piece = half_piece(&mut d, "pic", [255, 0, 0, 128], false, false);
        piece.knockout_shape = true;
        let piece = std::sync::Arc::new(piece);
        let mut pieces = vec![piece; count];
        std::sync::Arc::make_mut(&mut pieces[count - 1]).knockout_shape = !top_by_outline;
        let mut group = Node::group(NodeId(0), pieces);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        let warned = r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_WARP_PIECES);
        assert!(!warned, "{count} pieces, top knocks out by outline: {top_by_outline}, warnings: {:?}", r.warnings);
    }
}

/// The lower reaches share grid cells with distant silhouettes, so direct scans exhaust the budget.
#[test]
fn too_many_overlapping_warp_pieces_are_written_with_a_warning() {
    use craft_geom::Affine;
    use std::sync::Arc;

    let mut d = Document::new(1200.0, 1200.0);
    let mut lower = half_piece(&mut d, "pic", [255, 0, 0, 128], false, false);
    let mut upper = lower.clone();
    lower.knockout_shape = true;
    lower.transform(Affine::translate((110.0, 100.0)), false);
    upper.knockout_shape = false;
    upper.transform(Affine::scale(0.001), false);

    // The corner boxes make the cells about 25 pt wide. The cells each lower reach visits list
    // 1,098 silhouettes outside the reach, so scanning all 1,100 boxes costs less and exhausts the budget.
    let lower = Arc::new(lower);
    let mut pieces = vec![lower; 1100];
    pieces.extend((0..1100).map(|i| {
        let mut piece = upper.clone();
        let at = match i {
            0 => (0.0, 0.0),
            1099 => (1150.0, 1150.0),
            _ => (218.0 + f64::from((i - 1) % 9) * 0.5, 101.0 + f64::from((i - 1) / 9) * 0.8),
        };
        piece.transform(Affine::translate(at), false);
        Arc::new(piece)
    }));
    let mut group = Node::group(NodeId(0), pieces);
    group.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, group);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_WARP_PIECES), "{:?}", r.warnings);
}

/// The thousands of pieces of an opaque distorted image are drawn without soft masks, except below the
/// one whose image was moved, and without a warning.
#[test]
fn a_moved_piece_of_a_distorted_image_is_masked_without_an_overlap_warning() {
    use craft_geom::{Affine, Point};
    use std::sync::Arc;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};

    for moved in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_pixel(64, 64, image::Rgba([255, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        d.images.insert("pic".into(), ImageBlob::new("image/png", png.into_inner()));
        let im =
            ImageObject { key: "pic".into(), width: 64, height: 64, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(im)));
        n.set_image_corners([(40.0, 10.0), (60.0, 10.0), (90.0, 90.0), (10.0, 90.0)].map(Point::from)).unwrap();
        let mut art = vectorcraft_doc::image_quad::distorted_art(&n).unwrap();
        if moved {
            let mesh = Arc::make_mut(&mut art.children_mut().unwrap()[1]);
            let piece = Arc::make_mut(mesh.children_mut().unwrap().last_mut().unwrap());
            let image = Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
            let NodeKind::Image(im) = &mut image.kind else { panic!("a piece clips its image") };
            im.xf = Affine::translate((-30.0, 0.0)) * im.xf;
        }
        add(&mut d, art);
        assert_eq!(text(&d).contains("/Luminosity"), moved);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert!(!r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_WARP_PIECES), "moved {moved}: {:?}", r.warnings);
    }
}

/// A piece whose image was moved off part of its triangle knocks out the piece below it over the whole
/// triangle, also when it blends with the art below the group.
#[test]
fn a_warp_piece_with_a_moved_image_knocks_out_its_whole_triangle() {
    for blend in [BlendMode::Normal, BlendMode::Multiply] {
        for (masked, beside) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut d = Document::new(100.0, 100.0);
            let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
            let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], masked, true);
            upper.blend = blend;
            let image = if masked { &mut upper } else { std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[1]) };
            let vectorcraft_doc::NodeKind::Image(im) = &mut image.kind else { panic!("the image") };
            im.xf = craft_geom::Affine::translate((30.0, 0.0)) * im.xf;
            // In the upper triangle left of its image and on it, and the lower piece alone.
            let want = [(15, 50, [255, 255, 255]), (40, 50, [255, 0, 0]), (50, 85, [0, 0, 200])];
            assert_pieces(d, (lower, upper), beside, &format!("{blend:?}, masked {masked}"), &want);
        }
    }
}

/// A piece whose opacity and mask define its knockout shape knocks out only what it paints, also when
/// its image was moved off part of its triangle and it blends or has a brushed stroke on its clipping
/// path. The lower piece shows where the image leaves the triangle uncovered, without a warning.
#[test]
fn a_moved_warp_piece_whose_opacity_defines_its_shape_knocks_out_what_it_paints() {
    for (blend, masked, brushed) in
        [(BlendMode::Normal, false, false), (BlendMode::Multiply, false, false), (BlendMode::Multiply, true, false), (BlendMode::Normal, false, true)]
    {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], masked, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 255], masked, true);
        (upper.knockout_shape, upper.blend) = (true, blend);
        let image = if masked { &mut upper } else { std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[1]) };
        let vectorcraft_doc::NodeKind::Image(im) = &mut image.kind else { panic!("the image") };
        im.xf = craft_geom::Affine::translate((30.0, 0.0)) * im.xf;
        if brushed {
            let clip = std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[0]);
            clip.appearance.items.push(brushed_square().appearance.items.pop().unwrap());
        }
        let mut group = Node::group(NodeId(0), vec![lower.into(), upper.into()]);
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let case = format!("{blend:?}, masked {masked}, brushed {brushed}");
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert!(!r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDES), "{case}: {:?}", r.warnings);
        let back = import(&r.bytes).unwrap();
        for (what, drawn) in [("canvas", &d), ("file", &back)] {
            let image = vectorcraft_testkit::raster::render_artboard(drawn);
            // In the upper triangle left of its image and on it, and the lower piece alone.
            for (x, y, want) in [(15, 50, [0, 0, 200]), (40, 50, [255, 0, 0]), (50, 85, [0, 0, 200])] {
                let got = image.over_white(x, y);
                let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(w)).max();
                assert!(off <= Some(4), "{case}, {what} at {x},{y}: {got:?}, want {want:?}");
            }
        }
    }
}

/// Opaque pieces whose image was moved off part of their triangles knock out the fill of the clipping
/// path they are in under the whole triangles.
#[test]
fn moved_warp_pieces_knock_out_a_clipping_path_fill() {
    for masked in [false, true] {
        let mut d = Document::new(20.0, 20.0);
        let mut pieces = warped_pieces(&mut d, &image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 200, 255])), masked);
        for piece in &mut pieces {
            let image = if masked { piece } else { std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]) };
            let vectorcraft_doc::NodeKind::Image(im) = &mut image.kind else { panic!("the image") };
            im.xf = craft_geom::Affine::translate((12.0, 0.0)) * im.xf;
        }
        let group = filled_clip(&mut d, pieces);
        add(&mut d, group);
        // Left of the image, and on it.
        assert_drawn(&d, 5, [255; 3]);
        assert_drawn(&d, 15, [0, 0, 200]);
    }
}

/// A piece beside another, whose clipping path an Offset Path effect grows over it, knocks it out
/// there.
#[test]
fn a_warp_piece_knocks_out_the_outline_its_effects_grow() {
    for beside in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let lower = half_piece(&mut d, "lower", [0, 0, 200, 255], false, false);
        let mut upper = half_piece(&mut d, "upper", [255, 0, 0, 0], false, true);
        // 5 pt below the lower piece, and grown by 10 pt.
        upper.transform(craft_geom::Affine::translate((0.0, 105.0)), false);
        let clip = std::sync::Arc::make_mut(&mut upper.children_mut().unwrap()[0]);
        let offset = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 10.0}), visible: true };
        clip.appearance.effects.push(offset);
        assert_pieces(d, (lower, upper), beside, "offset", &[(20, 97, [255, 255, 255]), (20, 85, [0, 0, 200])]);
    }
}

/// An opaque element with an opacity mask hides all of the art below inside its shape, whatever its
/// opacity, and leaves half of it in the pixels its edge half covers, as on the canvas.
#[test]
fn a_masked_opaque_element_keeps_the_art_below_along_its_edge() {
    for (opacity, inside, edge) in [(1.0, [0, 0, 200], [100, 0, 100]), (0.5, [128, 128, 228], [164, 64, 114])] {
        let mut d = Document::new(20.0, 20.0);
        // The edge of the blue halves the pixels at x = 10.
        let mut blue = rect(Rect::new(0.0, 0.0, 10.5, 20.0), (0.0, 0.0, 200.0 / 255.0));
        (blue.id, blue.opacity) = (d.alloc_id(), opacity);
        let mut mask = vectorcraft_doc::OpacityMask::new(rect(Rect::new(0.0, 0.0, 20.0, 20.0), (1.0, 1.0, 1.0)), true);
        mask.linked = false;
        blue.extras_mut().mask = Some(Box::new(mask));
        // A translucent element beside it: the group is drawn through soft masks, not as a PDF
        // knockout group.
        let mut side = rect(Rect::new(14.0, 0.0, 18.0, 20.0), (0.0, 1.0, 0.0));
        side.id = d.alloc_id();
        side.appearance.fill_mut().unwrap().opacity = 0.5;
        let d = knockout_over_red(d, vec![blue, side]);
        assert!(!text(&d).contains("/Ktrue"), "opacity {opacity}");
        assert_drawn(&d, 5, inside);
        assert_drawn(&d, 10, edge);
    }
}

/// Under an element that blends with or overprints what is below it, the masks hide all that its
/// knockout shape covers, and the export warns, as it does for a brushed stroke in the element's
/// opacity mask. Blending and overprinting that an isolated group keeps to itself do not count, nor does
/// blending in opacity-mask art or of what is clear or has no paint, or overprinting of a white under
/// Discard White Overprint. An element below full opacity does not isolate its overprinting.
#[test]
fn elements_under_one_that_mixes_with_them_are_hidden_by_its_whole_shape() {
    let hidden = ["blend", "member", "fill", "overprint", "translucent overprint", "brushed mask", "white overprint in a stained symbol"];
    let shown = [
        "plain",
        "isolated",
        "mask art",
        "isolated overprint",
        "fill without a paint",
        "clear fill",
        "clear member",
        "white overprint",
        "white overprint in a symbol",
        "white overprint in a symbol stained white",
        "symbol with a blending stain",
    ];
    for (case, dodges) in hidden.map(|c| (c, false)).into_iter().chain(shown.map(|c| (c, true))) {
        let mut d = Document::new(20.0, 20.0);
        let mut over = half_opaque_group(&mut d, [0, 0, 200], 0.5);
        let mut multiply = bytes_square(&mut d, [0, 0, 200]);
        multiply.blend = BlendMode::Multiply;
        let fill = |over: &mut Node, change: &dyn Fn(&mut vectorcraft_doc::FillLayer)| {
            let member = std::sync::Arc::make_mut(&mut over.children_mut().unwrap()[0]);
            change(member.appearance.fill_mut().unwrap());
        };
        match case {
            "blend" => over.blend = BlendMode::Multiply,
            "member" | "clear member" | "isolated" => {
                multiply.opacity = if case == "clear member" { 0.0 } else { 1.0 };
                over.children_mut().unwrap().push(std::sync::Arc::new(multiply));
                over.isolate = case == "isolated";
            }
            "fill" => fill(&mut over, &|f| f.blend = BlendMode::Multiply),
            "fill without a paint" | "clear fill" => {
                let member = std::sync::Arc::make_mut(&mut over.children_mut().unwrap()[0]);
                let clear = case == "clear fill";
                let mut unseen = vectorcraft_doc::FillLayer::new(if clear { Paint::solid(Color::BLACK) } else { Paint::None });
                (unseen.blend, unseen.opacity) = (BlendMode::Multiply, if clear { 0.0 } else { 1.0 });
                member.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(unseen));
            }
            "overprint" => {
                (over.opacity, std::sync::Arc::make_mut(&mut over.children_mut().unwrap()[0]).opacity) = (1.0, 1.0);
                fill(&mut over, &|f| (f.overprint, f.opacity) = (true, 0.5));
            }
            "translucent overprint" | "isolated overprint" => {
                over.isolate = case == "isolated overprint";
                fill(&mut over, &|f| f.overprint = true);
            }
            "white overprint"
            | "white overprint in a symbol"
            | "white overprint in a stained symbol"
            | "white overprint in a symbol stained white"
            | "symbol with a blending stain" => {
                let blending = case == "symbol with a blending stain";
                assert!(d.setup.discard_white_overprint);
                (over.opacity, std::sync::Arc::make_mut(&mut over.children_mut().unwrap()[0]).opacity) = (1.0, 1.0);
                fill(&mut over, &|f| (f.overprint, f.opacity, f.paint) = (!blending, 0.5, Paint::solid(Color::WHITE)));
                if case != "white overprint" {
                    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "White".into(), art: std::sync::Arc::new(over) });
                    let xf = craft_geom::Affine::IDENTITY;
                    over = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "White".into(), xf });
                }
                if case.contains("stain") {
                    // A white stained blue overprints; the stain itself is not drawn.
                    let color = if case.ends_with("white") { Color::WHITE } else { Color::rgb(0.0, 0.0, 1.0) };
                    let mut stain = vectorcraft_doc::FillLayer::new(Paint::solid(color));
                    stain.blend = if blending { BlendMode::Multiply } else { BlendMode::Normal };
                    over.appearance.items = vec![vectorcraft_doc::AppearanceItem::Fill(stain)];
                }
                over.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(bytes_square(&mut d, [255; 3]), true)));
            }
            "mask art" => over.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(multiply, true))),
            "brushed mask" => over.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(brushed_square(), true))),
            _ => {}
        }
        let d = knockout_over_red(d, vec![over]);
        let t = text(&d);
        assert!(t.contains("/S/Luminosity"), "{case}");
        assert_eq!(t.contains("/BM/ColorDodge"), dodges, "{case}");
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_HIDES), !dodges, "{case}: {:?}", r.warnings);
    }
}

/// When the masks would draw more than [`crate::export::MAX_KNOCKOUT_MASK_OBJECTS`] objects, the
/// group is written as a PDF knockout group, with a warning, and reads back as a knockout group.
#[test]
fn a_knockout_group_too_large_to_mask_is_a_pdf_knockout_group_with_a_warning() {
    // 400 elements that all overlap: 79,800 objects in their masks.
    const { assert!(400 * 399 / 2 > crate::export::MAX_KNOCKOUT_MASK_OBJECTS) };
    let d = half_filled_squares(400);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_SHAPES), "{:?}", r.warnings);
    assert_eq!(text(&d).matches("/Ktrue").count(), 1);
    assert_eq!(knockout_groups(&import(&r.bytes).unwrap()), [400]);
}

/// The masks of the knockout groups inside opacity-mask art count toward the objects of the masks
/// that draw that art once for each element below: each group here is within
/// [`crate::export::MAX_KNOCKOUT_MASK_OBJECTS`] by itself, and the copies together are not, so the
/// group that holds them all is written as a PDF knockout group.
#[test]
fn knockout_groups_inside_opacity_masks_share_the_object_limit() {
    let group = |d: &Document| d.layers[0].children().unwrap()[1].clone();
    // The masks of the group of 20 draw 190 elements, and those of the art of each one's mask 378.
    let mut d = half_filled_squares(20);
    let art = group(&half_filled_squares(28));
    const { assert!(190 * 378 > crate::export::MAX_KNOCKOUT_MASK_OBJECTS) };
    let written = |d: &Document| {
        let r = export_with_report(d, &PdfOptions::default()).unwrap();
        (r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_SHAPES), knockout_groups(&import(&r.bytes).unwrap()).contains(&20))
    };
    let g = group(&d).id;
    assert_eq!(written(&d), (false, false));
    for s in d.node_mut(g).unwrap().children_mut().unwrap() {
        let mask = vectorcraft_doc::OpacityMask::new(Node::clone(&art), true);
        std::sync::Arc::make_mut(s).extras_mut().mask = Some(Box::new(mask));
    }
    assert_eq!(written(&d), (true, true));
}

/// An element's opacity mask counts toward the objects of the knockout masks only where they draw
/// it: not for an element at 0% opacity or one that blends with the art below it, unless the mask
/// defines the element's knockout shape.
#[test]
fn opacity_masks_that_knockout_masks_leave_out_do_not_count_toward_the_object_limit() {
    // The masks of the group of 20 hold 190 copies of its elements.
    let dot = std::sync::Arc::new(rect(Rect::new(20.0, 50.0, 200.0, 150.0), (1.0, 1.0, 1.0)));
    let art = Node::group(NodeId(0), vec![dot; 400]);
    const { assert!(190 * 400 > crate::export::MAX_KNOCKOUT_MASK_OBJECTS) };
    let cases = [
        (0.0, BlendMode::Normal, false, false),
        (0.5, BlendMode::Normal, false, true),
        (0.5, BlendMode::Multiply, false, false),
        (0.5, BlendMode::Multiply, true, true),
    ];
    for (opacity, blend, knockout_shape, over_limit) in cases {
        let mut d = half_filled_squares(20);
        let g = d.layers[0].children().unwrap()[1].id;
        for s in d.node_mut(g).unwrap().children_mut().unwrap() {
            let s = std::sync::Arc::make_mut(s);
            (s.opacity, s.blend, s.knockout_shape) = (opacity, blend, knockout_shape);
            s.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art.clone(), true)));
        }
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        let warns = r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_SHAPES);
        assert_eq!(warns, over_limit, "opacity {opacity}, {blend:?}, defines the shape: {knockout_shape}: {:?}", r.warnings);
    }
}

/// In a PDF knockout group each painting operation knocks out the ones before it: an element with
/// two fills, the second in Multiply, is drawn as one group (through a full alpha mask), so that
/// its second fill blends with its first. An element with one fill needs no group.
#[test]
fn an_element_with_several_paints_is_one_group_in_a_knockout_group() {
    for (fills, groups) in [(1, 0), (2, 1)] {
        let mut d = Document::new(200.0, 200.0);
        let below = rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.0, 0.0, 1.0));
        let mut top = rect(Rect::new(50.0, 50.0, 150.0, 150.0), (1.0, 0.0, 0.0));
        if fills == 2 {
            let mut multiply = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
            multiply.blend = BlendMode::Multiply;
            top.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(multiply));
        }
        top.id = d.alloc_id();
        let below = Node { id: d.alloc_id(), ..below };
        let mut g = Node::group(NodeId(0), vec![std::sync::Arc::new(below), std::sync::Arc::new(top)]);
        g.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, g);
        let t = text(&d);
        assert_eq!(t.matches("/Ktrue").count(), 1, "{fills}");
        let Some(start) = t.find("/Ktrue") else { panic!("no knockout group") };
        let group = &t[start..];
        let Some(end) = group.find("endstream") else { panic!("no knockout stream") };
        assert_eq!(group[..end].matches("Do").count(), groups, "{fills}: {t}");
    }
}

/// Elements that don't overlap need no masks of each other.
#[test]
fn knockout_masks_hold_only_the_elements_that_overlap() {
    let mut d = Document::new(200.0, 100.0);
    let squares = (0..3)
        .map(|i| {
            let x = f64::from(i) * 60.0;
            let mut s = rect(Rect::new(x, 0.0, x + 40.0, 40.0), (0.0, 0.0, 1.0));
            (s.id, s.opacity) = (d.alloc_id(), 0.5);
            s.appearance.fill_mut().unwrap().opacity = 0.5;
            std::sync::Arc::new(s)
        })
        .collect();
    let mut g = Node::group(NodeId(0), squares);
    g.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, g);
    let t = text(&d);
    assert!(!t.contains("/Luminosity") && !t.contains("/Ktrue"), "{t}");
}

/// The copies of symbol instances drawn in knockout masks don't count toward the objects the
/// visible symbol art of an export may hold (`MAX_SYMBOL_NODES`): of two overlapping 50% instances
/// whose art placed through 9-slice guides holds about 6,510,000 objects each (a gradient square
/// in all nine cells, each copy with a disabled opacity mask of 723,351 objects), both are written
/// in their nine cells, although the lower one's mask draws a copy of the upper one first.
#[test]
fn knockout_mask_copies_of_symbol_instances_leave_the_visible_art_its_object_limit() {
    let d = panel_instances(850, &[20.0, 40.0]);
    // Nine squares of each instance (the mask's copy of the upper one is opacity-mask art).
    assert_eq!(painted_paths(&export(&d, &PdfOptions::default()).unwrap()), 18);
}

/// A knockout group of overlapping 50% instances, at `xs`, of a symbol whose art placed through
/// 9-slice guides holds 9 × (`mask_objects`² + `mask_objects` + 3) objects (a gradient square in
/// all nine cells, each copy with a disabled opacity mask of `mask_objects`² + `mask_objects` + 1
/// objects).
fn panel_instances(mask_objects: usize, xs: &[f64]) -> Document {
    use craft_geom::Affine;
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut d = Document::new(300.0, 200.0);
    let leaf = std::sync::Arc::new(rect(Rect::new(0.0, 0.0, 1.0, 1.0), (0.0, 0.0, 0.0)));
    let inner = std::sync::Arc::new(Node::group(NodeId(0), vec![leaf; mask_objects]));
    let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(0), vec![inner; mask_objects]), true);
    (mask.linked, mask.disabled) = (false, true);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
    square.extras_mut().mask = Some(Box::new(mask));
    let art = Node::group(NodeId(0), vec![std::sync::Arc::new(square)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: std::sync::Arc::new(art) });
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let instances = xs
        .iter()
        .map(|&x| {
            let xf = Affine::translate((x, 20.0)) * Affine::scale_non_uniform(2.0, 1.5);
            let mut n = Node::new(NodeId(0), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Panel".into(), xf });
            (n.id, n.opacity) = (d.alloc_id(), 0.5);
            std::sync::Arc::new(n)
        })
        .collect();
    let mut g = Node::group(NodeId(0), instances);
    g.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, g);
    d
}

/// The paths of `pdf` read back, the art of opacity masks left out.
fn painted_paths(pdf: &[u8]) -> usize {
    let mut paths = 0;
    import(pdf).unwrap().walk(|n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
    paths
}

/// When the copies the knockout masks draw would hold more symbol objects than they may
/// (`MAX_SYMBOL_NODES` of their own), the group is written as a PDF knockout group, with a
/// warning, instead of masks that leave out art their elements cover: four overlapping instances
/// of about 3,870,000 objects each fit the visible art's limit, and the six copies in their masks
/// do not.
#[test]
fn knockout_masks_whose_symbol_copies_run_out_give_way_to_a_pdf_knockout_group() {
    let d = panel_instances(655, &[20.0, 40.0, 60.0, 80.0]);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    assert!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_SHAPES), "{:?}", r.warnings);
    assert_eq!(painted_paths(&r.bytes), 36);
}

/// A brushed stroke draws brush art that the objects counted for the knockout masks leave out:
/// a group in which a mask would draw an element with a brushed stroke is written as a PDF
/// knockout group, with a warning. A brushed element that no mask draws (the lowest one) leaves
/// the masks as they are.
#[test]
fn a_knockout_group_whose_masks_would_draw_a_brushed_stroke_is_a_pdf_knockout_group() {
    for (brushed, expected) in [(1, true), (0, false)] {
        let mut d = Document::new(200.0, 200.0);
        let squares = (0..2)
            .map(|i| {
                let x = f64::from(i) * 40.0;
                let mut s = rect(Rect::new(20.0 + x, 50.0, 120.0 + x, 150.0), (0.0, 0.0, 1.0));
                (s.id, s.opacity, s.knockout_shape) = (d.alloc_id(), 0.5, true);
                if i == brushed {
                    let mut st = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
                    st.brush = Some("3 pt. Round".into());
                    s.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(st));
                }
                std::sync::Arc::new(s)
            })
            .collect();
        let mut g = Node::group(NodeId(0), squares);
        g.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, g);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_BRUSHES), expected, "{brushed}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_SHAPES), "{brushed}: {:?}", r.warnings);
        assert_eq!(text(&d).matches("/Ktrue").count(), usize::from(expected), "{brushed}");
    }
}

/// The knockout group of `upper` at 50%, whose opacity defines its knockout shape when
/// `knockout_shape`, between two 50% squares whose opacity defines theirs (so that the group is
/// drawn through masks): whether the export gives the brushed-stroke warning.
fn warns_of_brushes(mut d: Document, mut upper: Node, knockout_shape: bool) -> bool {
    (upper.id, upper.opacity, upper.knockout_shape) = (d.alloc_id(), 0.5, knockout_shape);
    let mut lower = rect(Rect::new(20.0, 50.0, 120.0, 150.0), (1.0, 0.0, 0.0));
    (lower.id, lower.opacity, lower.knockout_shape) = (d.alloc_id(), 0.5, true);
    let mut top = rect(Rect::new(100.0, 50.0, 180.0, 150.0), (0.0, 0.8, 0.0));
    (top.id, top.opacity, top.knockout_shape) = (d.alloc_id(), 0.5, true);
    let mut g = Node::group(NodeId(0), [lower, upper, top].map(std::sync::Arc::new).to_vec());
    g.knockout = vectorcraft_doc::Knockout::On;
    add(&mut d, g);
    let r = export_with_report(&d, &PdfOptions::default()).unwrap();
    r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_BRUSHES)
}

/// A square at (60, 50) with a 3 pt brushed stroke.
fn brushed_square() -> Node {
    let mut line = rect(Rect::new(60.0, 50.0, 160.0, 150.0), (1.0, 1.0, 1.0));
    let mut st = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
    st.brush = Some("3 pt. Round".into());
    line.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(st));
    line
}

/// Only brushed strokes a mask draws count: a hidden member's is not drawn, nor is one without
/// paint or width, nor the one in the opacity mask of an element whose mask does not define its
/// knockout shape (its copy in a mask leaves the opacity mask out).
#[test]
fn brushed_strokes_that_a_mask_does_not_draw_leave_the_masks_as_they_are() {
    let d = Document::new(200.0, 200.0);
    let mut hidden = brushed_square();
    hidden.visible = false;
    let plain = rect(Rect::new(60.0, 50.0, 160.0, 150.0), (0.0, 0.0, 1.0));
    let group = Node::group(NodeId(0), vec![std::sync::Arc::new(plain.clone()), std::sync::Arc::new(hidden)]);
    assert!(!warns_of_brushes(d.clone(), group, true));
    // A brushed stroke without paint or width draws nothing.
    for (paint, width) in [(Paint::None, 3.0), (Paint::solid(Color::BLACK), 0.0)] {
        let mut idle = brushed_square();
        if let Some(vectorcraft_doc::AppearanceItem::Stroke(st)) = idle.appearance.items.last_mut() {
            (st.paint, st.width) = (paint, width);
        }
        assert!(!warns_of_brushes(d.clone(), idle, true), "width {width}");
    }
    assert!(warns_of_brushes(d.clone(), brushed_square(), true));
    // A group's own brushed stroke is drawn too: the export bakes it into a path among the
    // group's members.
    let mut stroked_group = Node::group(NodeId(0), vec![std::sync::Arc::new(plain.clone())]);
    stroked_group.appearance = brushed_square().appearance;
    assert!(warns_of_brushes(d.clone(), stroked_group, true));
    for (knockout_shape, expected) in [(false, false), (true, true)] {
        let mut masked = plain.clone();
        let mut mask = vectorcraft_doc::OpacityMask::new(brushed_square(), true);
        mask.linked = false;
        masked.extras_mut().mask = Some(Box::new(mask));
        assert_eq!(warns_of_brushes(d.clone(), masked, knockout_shape), expected, "knockout shape {knockout_shape}");
    }
}

/// A compound path's members are drawn with its own paint, so a brushed stroke on a member draws
/// nothing; one on the compound path does.
#[test]
fn a_brushed_stroke_counts_on_a_compound_path_and_not_on_its_members() {
    let d = Document::new(200.0, 200.0);
    let compound = |members: Vec<Node>| {
        let children = members.into_iter().map(std::sync::Arc::new).collect();
        let mut c = Node::new(NodeId(0), vectorcraft_doc::NodeKind::Compound { children, rule: Default::default() });
        c.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        c
    };
    assert!(!warns_of_brushes(d.clone(), compound(vec![brushed_square()]), true));
    let mut stroked = compound(vec![rect(Rect::new(60.0, 50.0, 160.0, 150.0), (1.0, 1.0, 1.0))]);
    stroked.appearance = brushed_square().appearance;
    assert!(warns_of_brushes(d, stroked, true));
}

/// A pattern's tiles draw the brushed strokes in its art: an element filled with such a pattern
/// counts, and one filled with a pattern without them does not.
#[test]
fn a_brushed_stroke_in_a_pattern_counts() {
    for (brushed_tile, expected) in [(true, true), (false, false)] {
        let mut d = Document::new(200.0, 200.0);
        let tile = if brushed_tile { brushed_square() } else { rect(Rect::new(60.0, 50.0, 160.0, 150.0), (1.0, 1.0, 1.0)) };
        d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![std::sync::Arc::new(tile)]));
        let pattern = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
        let filled = Node::path(NodeId(0), shapes::rectangle(Rect::new(60.0, 50.0, 160.0, 150.0)), Appearance::basic(pattern, Paint::None, 0.0));
        assert_eq!(warns_of_brushes(d, filled, true), expected, "brushed tile {brushed_tile}");
    }
}

/// A stroke whose brush the export does not know is drawn as a plain stroke, and a stroke without
/// width draws nothing, not even its pattern's brushed strokes.
#[test]
fn strokes_that_draw_no_brush_art_leave_the_masks_as_they_are() {
    let mut unknown = brushed_square();
    if let Some(vectorcraft_doc::AppearanceItem::Stroke(st)) = unknown.appearance.items.last_mut() {
        st.brush = Some("No Such Brush".into());
    }
    assert!(!warns_of_brushes(Document::new(200.0, 200.0), unknown, true));
    let mut d = Document::new(200.0, 200.0);
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![std::sync::Arc::new(brushed_square())]));
    let pattern = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
    let mut thin = rect(Rect::new(60.0, 50.0, 160.0, 150.0), (0.0, 0.0, 1.0));
    thin.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(pattern, 0.0)));
    assert!(!warns_of_brushes(d, thin, true));
}

/// Type draws the brushed strokes in the patterns its characters are filled with and in the art
/// of its inline graphics.
#[test]
fn brushed_strokes_in_type_patterns_and_inline_graphics_count() {
    let text = |d: &mut Document, fill: Paint, inline: bool| {
        let style = vectorcraft_doc::CharStyle { size: 60.0, fill, ..Default::default() };
        let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(60.0, 120.0), "Type", style.clone());
        if inline {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Brushed".into(), art: std::sync::Arc::new(brushed_square()) });
            let mut run = vectorcraft_doc::TextRun::new("\u{FFFC}", style);
            run.inline = Some(vectorcraft_doc::InlineArt::new("Brushed"));
            t.runs.push(run);
        }
        Node::new(NodeId(0), vectorcraft_doc::NodeKind::Text(Box::new(t)))
    };
    let black = Paint::solid(Color::BLACK);
    let mut d = Document::new(200.0, 200.0);
    let plain = text(&mut d, black.clone(), false);
    assert!(!warns_of_brushes(d.clone(), plain, true));
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![std::sync::Arc::new(brushed_square())]));
    let patterned = text(&mut d, Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY }, false);
    assert!(warns_of_brushes(d, patterned, true));
    let mut d = Document::new(200.0, 200.0);
    let inline = text(&mut d, black, true);
    assert!(warns_of_brushes(d, inline, true));
}

/// Type draws the brushed strokes of its appearance as brush art too.
#[test]
fn a_brushed_stroke_on_type_counts() {
    let style = vectorcraft_doc::CharStyle { size: 60.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(60.0, 120.0), "Type", style);
    let mut n = Node::new(NodeId(0), vectorcraft_doc::NodeKind::Text(Box::new(text)));
    n.appearance = brushed_square().appearance;
    assert!(warns_of_brushes(Document::new(200.0, 200.0), n, true));
}

/// The brushed strokes a mask would draw are found in the opacity-mask art of a symbol's art too,
/// and a disabled opacity mask, which is not drawn, holds none.
#[test]
fn brushed_strokes_in_mask_art_count_only_where_the_mask_is_on() {
    for (in_symbol, disabled, expected) in [(true, false, true), (false, true, false), (false, false, true)] {
        let mut d = Document::new(200.0, 200.0);
        let mut line = rect(Rect::new(0.0, 0.0, 100.0, 100.0), (1.0, 1.0, 1.0));
        let mut st = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
        st.brush = Some("3 pt. Round".into());
        line.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(st));
        let mut mask = vectorcraft_doc::OpacityMask::new(line, true);
        (mask.linked, mask.disabled) = (false, disabled);
        let mut masked = rect(Rect::new(0.0, 0.0, 100.0, 100.0), (0.0, 0.0, 1.0));
        masked.extras_mut().mask = Some(Box::new(mask));
        let mut upper = if in_symbol {
            let art = Node::group(NodeId(0), vec![std::sync::Arc::new(masked)]);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Masked".into(), art: std::sync::Arc::new(art) });
            let xf = craft_geom::Affine::translate((60.0, 50.0));
            Node::new(NodeId(0), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Masked".into(), xf })
        } else {
            masked.transform(craft_geom::Affine::translate((60.0, 50.0)), false);
            masked
        };
        (upper.id, upper.opacity, upper.knockout_shape) = (d.alloc_id(), 0.5, true);
        let mut lower = rect(Rect::new(20.0, 50.0, 120.0, 150.0), (1.0, 0.0, 0.0));
        (lower.id, lower.opacity, lower.knockout_shape) = (d.alloc_id(), 0.5, true);
        let mut g = Node::group(NodeId(0), vec![std::sync::Arc::new(lower), std::sync::Arc::new(upper)]);
        g.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, g);
        let r = export_with_report(&d, &PdfOptions::default()).unwrap();
        let warned = r.warnings.iter().any(|w| w == crate::export::KNOCKOUT_BRUSHES);
        assert_eq!(warned, expected, "symbol {in_symbol}, disabled {disabled}: {:?}", r.warnings);
    }
}

/// PDF/A-2 allows transparency: a knockout group is written as one there too.
#[test]
fn a_pdf_a_2b_file_keeps_a_knockout_group() {
    let mut o = PdfOptions::default();
    (o.settings.standard, o.settings.compatibility) = (Standard::PdfA2b, Standard::PdfA2b.version());
    let bytes = export(&knockout_squares(3, false, false), &o).unwrap();
    assert_eq!(knockout_groups(&import(&bytes).unwrap()), [3]);
}

/// Frame brushes, including hidden or empty rows, follow ordinary brush knockout preflight.
#[test]
fn type_path_review_knockout_preflight_reads_frame_brushes() {
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
    for (visible, width, painted, expected) in
        [(true, 2.0, true, true), (false, 2.0, true, false), (true, 0.0, true, false), (true, 2.0, false, false)]
    {
        let d = Document::new(200.0, 200.0);
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(60.0, 50.0, 160.0, 150.0)) };
        let mut st = vectorcraft_doc::StrokeLayer::new(if painted { Paint::solid(Color::BLACK) } else { Paint::None }, width);
        st.brush = Some("3 pt. Round".into());
        st.visible = visible;
        t.type_path_paint = Some(Box::new(Appearance { items: vec![vectorcraft_doc::AppearanceItem::Stroke(st)], ..Default::default() }));
        let text = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        assert_eq!(warns_of_brushes(d, text, true), expected, "visible={visible}, width={width}, painted={painted}");
    }
}

/// A frame fill whose pattern draws brushes also triggers the knockout fallback.
#[test]
fn type_path_review_knockout_preflight_reads_frame_patterns() {
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
    for brushed in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let tile = if brushed { brushed_square() } else { rect(Rect::new(60.0, 50.0, 160.0, 150.0), (1.0, 1.0, 1.0)) };
        d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![std::sync::Arc::new(tile)]));
        let mut t = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(60.0, 50.0, 160.0, 150.0)) };
        let fill = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
        t.type_path_paint = Some(Box::new(Appearance::basic(fill, Paint::None, 0.0)));
        assert_eq!(warns_of_brushes(d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))), true), brushed);
    }
}

#[test]
fn knockout_preflight_uses_sampled_symbol_paints() {
    use std::sync::Arc;

    use craft_geom::Affine;
    use vectorcraft_doc::{NodeKind, PatternDef, Symbol};

    for (brushed, sampled, warns) in [(false, false, false), (true, false, true), (true, true, false)] {
        let mut doc = Document::new(200.0, 200.0);
        let bounds = Rect::new(60.0, 50.0, 160.0, 150.0);
        let tile = if brushed { brushed_square() } else { rect(bounds, (1.0, 1.0, 1.0)) };
        doc.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let mut art = rect(bounds, (1.0, 1.0, 1.0));
        art.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        doc.symbols.push(Symbol { dynamic: false, name: "Sampled".into(), art: Arc::new(art) });
        let mut instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Sampled".into(), xf: Affine::IDENTITY });
        if sampled {
            instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        }
        assert_eq!(warns_of_brushes(doc, instance, true), warns, "brushed={brushed}, sampled={sampled}");
    }
}
