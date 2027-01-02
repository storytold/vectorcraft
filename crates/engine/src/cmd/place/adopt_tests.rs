use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::separated::{InkPlate, Separated};
use vectorcraft_doc::{
    Appearance, CharStyle, Document, GraphDesign, GraphSpec, ImageBlob, ImageObject, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol,
    TextObject,
};

use super::adopt::adopt;

/// A symbol or a pattern of a placed file whose type goes on with a paragraph of another frame, in its art or
/// in an opacity mask, is not the document's one of that name whose type starts the paragraph. It comes in
/// under a free name with the continued paragraph, and placing the file again uses it. So does a graph design
/// with such type in an opacity mask. A graph starts the paragraph of other type in a design, so the
/// document's design is used there.
#[test]
fn a_definition_with_a_continued_paragraph_differs_from_one_without_it() {
    let square = |id: u64| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    for in_mask in [false, true] {
        let library = |continues: bool| {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "Story", CharStyle::default());
            t.first_para_continues = continues;
            let mut art = Node::new(NodeId(900), NodeKind::Text(Box::new(t)));
            if in_mask {
                let mut masked = square(901);
                masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                art = masked;
            }
            let art = Arc::new(art);
            let mut d = Document::new(10.0, 10.0);
            d.symbols.push(Symbol { name: "Story".into(), art: art.clone(), dynamic: false });
            let mut pattern = PatternDef::new("Story", vec![art.clone()]);
            pattern.tile = craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(pattern);
            d.graph_designs.push(GraphDesign { name: "Story".into(), art });
            d
        };
        let source = library(true);
        let mut d = library(false);
        for _ in 0..2 {
            let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Story".into(), xf: craft_geom::Affine::IDENTITY });
            let mut tiled = square(2);
            let fill = Paint::Pattern { pattern: "Story".into(), xf: craft_geom::Affine::IDENTITY };
            tiled.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
            let mut graph = Node::group(NodeId(3), vec![Arc::new(square(4))]);
            graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Story".into())], ..Default::default() }));
            adopt(&mut d, &source, &mut [instance, tiled, graph], "file.place").unwrap();
        }
        let continues = |art: &Node| {
            let type_art = if in_mask { &*art.extras().mask.as_ref().unwrap().art } else { art };
            matches!(&type_art.kind, NodeKind::Text(t) if t.first_para_continues)
        };
        let symbols: Vec<_> = d.symbols.iter().map(|s| (s.name.as_str(), continues(&s.art))).collect();
        let patterns: Vec<_> = d.patterns.iter().map(|p| (p.name.as_str(), continues(&p.art[0]))).collect();
        let designs: Vec<_> = d.graph_designs.iter().map(|g| (g.name.as_str(), continues(&g.art))).collect();
        let expected = [("Story", false), ("Story 2", true)];
        assert_eq!([symbols, patterns], [expected; 2], "in a mask: {in_mask}");
        assert_eq!(designs, expected[..if in_mask { 2 } else { 1 }], "in a mask: {in_mask}");
    }
}

#[test]
fn editable_placement_and_swatch_edit_keep_the_raster_spot_plate() {
    let mut source = Document::new(10.0, 10.0);
    let plate = InkPlate { name: "Ink".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128] };
    let blob = ImageBlob::separated_tiff(&Separated::new(1, 1, vec![plate]).unwrap(), None, &[]).unwrap();
    let source_key = blob.content_key();
    source.images.insert(source_key.clone(), blob);
    source.swatches.push(Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)), global: true, spot: true });
    let mut art = Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject {
            key: source_key.clone(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 10, "height": 10})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#0000ff", "spot": true})).unwrap();
    s.edit("Place", |d, _| {
        let mut second = art.clone();
        adopt(d, &source, std::slice::from_mut(&mut art), "file.place")?;
        adopt(d, &source, std::slice::from_mut(&mut second), "file.place")?;
        assert!(d.swatch("Ink 3").is_none());
        art.id = d.alloc_id();
        d.insert(d.default_layer(), 0, art).unwrap();
        Ok(())
    })
    .unwrap();
    let check = |s: &crate::Session, name: &str| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(image) = &d.layers[0].children().unwrap()[0].kind else { panic!("placed image") };
        assert_eq!(image.key, d.images[&image.key].content_key());
        let separated = d.images[&image.key].separated().unwrap();
        assert_eq!(separated.plates[0].name, name);
        assert_eq!(separated.plates[0].data, [128]);
        assert!(d.swatch(name).unwrap().spot);
    };
    check(&s, "Ink 2");
    s.execute("swatch.edit", &json!({"name": "Ink 2", "newName": "Print Ink"})).unwrap();
    check(&s, "Print Ink");
    s.execute("edit.undo", &json!({})).unwrap();
    check(&s, "Ink 2");
}
