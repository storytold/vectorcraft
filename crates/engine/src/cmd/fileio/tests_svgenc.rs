//! SVG encodings, profiles and embedded fonts through the engine: the options reach the file,
//! files in each encoding open again, and `document.serialize` reads them as text.

use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::*;

/// A 100 × 100 document whose 3 pt. Round brush paints with a nib of `size` pt, and the left edge of
/// its artboard.
fn nib_doc(size: f64) -> (Document, f64) {
    let mut d = Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = size;
    vectorcraft_brush::store(&mut d, &lib);
    let x0 = d.artboards[0].rect.x0;
    (d, x0)
}

/// A line from (`x`, 40) to (`x`, 60) with a 1 pt stroke in `paint`, painted by the nib of
/// [`nib_doc`] when `brushed`: the nib paints half its size either side of the line.
fn nib_line(d: &mut Document, x: f64, paint: vectorcraft_color::Paint, brushed: bool) -> vectorcraft_doc::Node {
    let mut look = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, paint, 1.0);
    if brushed {
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    }
    let line = craft_geom::shapes::line((x, 40.0).into(), (x, 60.0).into());
    vectorcraft_doc::Node::path(d.alloc_id(), line, look)
}

fn black() -> vectorcraft_color::Paint {
    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK)
}

/// A brushed path just left of a chosen artboard, whose brush art paints onto it, is in that
/// artboard's SVG and SVGZ, also when a wide nib reaches it from farther off than 16 times the stroke
/// width plus 8 pt; a brushed path too far off for its brush art to reach it is not.
#[test]
fn a_chosen_artboard_s_svg_keeps_brush_art_reaching_in() {
    for (nib, gap) in [(20.0, 5.0), (100.0, 40.0)] {
        let (mut d, x0) = nib_doc(nib);
        let layer = d.layers[0].id;
        let near = nib_line(&mut d, x0 - gap, black(), true);
        let far = nib_line(&mut d, x0 - 200.0, black(), true);
        let (near, far) = (d.insert(Some(layer), 0, near).unwrap(), d.insert(Some(layer), 0, far).unwrap());
        let kept = export::art_over(&d, d.artboards[0].rect, &mut vectorcraft_render::Renderer::new());
        assert!(kept.node(near).is_some(), "the {nib} pt nib paints onto the artboard from {gap} pt off");
        assert!(kept.node(far).is_none(), "the {nib} pt nib stops short of the artboard from 200 pt off");
        let mut s = Session::new();
        s.add_document(d, None);
        let svg = s.execute("document.serialize", &json!({"format": "svg", "artboard": 0})).unwrap();
        let svg = svg["text"].as_str().unwrap().to_string();
        assert!(vectorcraft_testkit::svg_shapes(&svg) > 0, "{nib} pt nib: {svg}");
        let svgz = s.execute("document.serialize", &json!({"format": "svgz", "artboard": 0})).unwrap();
        let svgz = vectorcraft_format::base64_decode(svgz["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(vectorcraft_svg::text_of(&svgz).unwrap(), svg, "the SVGZ is the SVG gzipped");
    }
}

/// A path beside a chosen artboard is in that artboard's SVG when only a live effect in the art of its
/// brush paints onto the artboard, and is left out when the effect is hidden.
#[test]
fn a_chosen_artboard_s_svg_keeps_brush_art_whose_live_effects_reach_in() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    for visible in [true, false] {
        let mut d = Document::new(100.0, 100.0);
        let x0 = d.artboards[0].rect.x0;
        let look = vectorcraft_doc::Appearance::basic(black(), vectorcraft_color::Paint::None, 0.0);
        let mut art = Node::path(NodeId(0), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 150}), visible });
        let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind }]);
        let mut line = nib_line(&mut d, x0 - 100.0, black(), true);
        line.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
        let layer = d.layers[0].id;
        let line = d.insert(Some(layer), 0, line).unwrap();
        let kept = export::art_over(&d, d.artboards[0].rect, &mut vectorcraft_render::Renderer::new());
        assert_eq!(kept.node(line).is_some(), visible);
    }
}

/// The room for brush art also keeps a brushed path in a plain group on a sublayer. A brushed
/// stroke without a paint draws no brush art, a clipping group's clip keeps its members' brush art
/// inside it, and a compound path is painted with its own appearance, not its paths': those stay
/// out when only brush art could reach the artboard.
#[test]
fn a_chosen_artboard_s_svg_keeps_nested_brush_art_but_not_unpainted_or_clipped_art() {
    use vectorcraft_doc::{LayerColor, Node, NodeKind};
    let (mut d, x0) = nib_doc(20.0);
    let layer = d.layers[0].id;
    let x = x0 - 5.0;
    // A brushed line in a plain group on a sublayer.
    let line = nib_line(&mut d, x, black(), true);
    let nested = line.id;
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(line)], clip: false });
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", LayerColor::Preset(1));
    sublayer.children_mut().unwrap().push(Arc::new(group));
    d.insert(Some(layer), 0, sublayer).unwrap();
    // A brushed stroke without a paint.
    let unpainted = nib_line(&mut d, x, vectorcraft_color::Paint::None, true);
    let unpainted = d.insert(Some(layer), 0, unpainted).unwrap();
    // A clipping group whose clip, far left of the artboard, holds a brushed line just off it.
    let mut clip = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(x0 - 100.0, 40.0, x0 - 90.0, 60.0)),
        vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0),
    );
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let member = nib_line(&mut d, x, black(), true);
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
    let clipped = d.insert(Some(layer), 0, clipped).unwrap();
    // Compound paths of a brushed line: plain itself, then brushed itself.
    let mut compounds = vec![];
    for own in [false, true] {
        let member = nib_line(&mut d, x, black(), true);
        let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(member)], rule: craft_geom::FillRule::NonZero });
        compound.appearance = nib_line(&mut d, x, black(), own).appearance;
        compounds.push(d.insert(Some(layer), 0, compound).unwrap());
    }
    let kept = export::art_over(&d, d.artboards[0].rect, &mut vectorcraft_render::Renderer::new());
    assert!(kept.node(nested).is_some(), "the brushed line in the group on the sublayer");
    assert!(kept.node(unpainted).is_none(), "a brushed stroke without a paint");
    assert!(kept.node(clipped).is_none(), "a clipping group whose clip misses the artboard");
    assert!(kept.node(compounds[0]).is_none(), "a compound path that is not brushed itself");
    assert!(kept.node(compounds[1]).is_some(), "a compound path that is brushed itself");
}

/// The art over an artboard, among 300 instances with drop shadows and 2,000 symbols, is found
/// reading the symbol list once, and keeps the instances over it.
#[test]
fn art_over_an_artboard_reads_the_symbol_list_once() {
    let mut d = Document::new(100.0, 100.0);
    let square = |d: &mut Document, side: f64| {
        let r = craft_geom::Rect::new(-side, -side, side, side);
        let ap =
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), ap))
    };
    for i in 0..2000 {
        let art = square(&mut d, 0.5);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("Filler {i}"), art });
    }
    let art = square(&mut d, 2.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art });
    let layer = d.layers[0].id;
    // Twenty rows of 15: the first ten over the artboard, the rest below it.
    let ids: Vec<_> = (0..300)
        .map(|i| {
            let xf = craft_geom::Affine::translate((f64::from(i % 15) * 6.0 + 5.0, f64::from(i / 15) * 10.0 + 5.0));
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            n.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: json!({"x": 1, "y": 1, "blur": 0}),
                visible: true,
            });
            d.insert(Some(layer), usize::MAX, n).unwrap()
        })
        .collect();
    let before = vectorcraft_doc::symbols_read();
    let kept = export::art_over(&d, d.artboards[0].rect, &mut vectorcraft_render::Renderer::new());
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= d.symbols.len(), "{read} symbols read, {} in the document", d.symbols.len());
    assert_eq!(ids.iter().filter(|id| kept.node(**id).is_some()).count(), 150);
}

/// A Shaper group's source art off an artboard stays in that artboard's crop, so each face over
/// the artboard stays one of the group's faces (a PDF page draws a Shaper group's faces, not its
/// first member); a face off the artboard is still left out.
#[test]
fn art_over_an_artboard_keeps_a_shaper_group_s_source_art() {
    let mut d = Document::new(100.0, 100.0);
    let (layer, x0) = (d.layers[0].id, d.artboards[0].rect.x0);
    let square = |d: &mut Document, x: f64| {
        let r = craft_geom::Rect::new(x, 10.0, x + 20.0, 30.0);
        Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art()))
    };
    let source = square(&mut d, x0 - 200.0);
    let mut sources = Node::group(d.alloc_id(), vec![source]);
    sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
    let sources = Arc::new(sources);
    let faces = [square(&mut d, x0 + 10.0), square(&mut d, x0 + 50.0), square(&mut d, x0 - 100.0)];
    let mut shaper = Node::group(d.alloc_id(), [sources.clone()].into_iter().chain(faces.iter().cloned()).collect());
    shaper.extras_mut().shaper = Some(Box::default());
    let shaper = d.insert(Some(layer), 0, shaper).unwrap();
    let kept = export::art_over(&d, d.artboards[0].rect, &mut vectorcraft_render::Renderer::new());
    let group = kept.node(shaper).expect("the Shaper group is over the artboard");
    let ids = |nodes: &[Arc<Node>]| nodes.iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(ids(group.children().unwrap()), [sources.id, faces[0].id, faces[1].id]);
    assert_eq!(ids(group.editing_children()), [faces[0].id, faces[1].id], "both faces over the artboard stay faces");
}
