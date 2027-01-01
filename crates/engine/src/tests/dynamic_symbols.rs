//! Dynamic symbols (#4938): an instance changes the appearance of objects in its symbol's art and
//! stays linked; editing the symbol keeps those changes, Reset and Break Link handle them. Direct
//! Selection picks one path, compound path or type object of an instance's art, and Fill, Stroke,
//! opacity and blend change it for that instance. Replace Symbol replaces a symbol nested in the art
//! for one instance.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::tooling::ViewInfo;
use crate::*;

include!("support/dynamic_symbols.rs");

#[test]
fn a_stroke_on_a_picked_type_object_without_a_weight_draws() {
    let mut s = session();
    let t = id(&s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap());
    s.execute("paint.setStroke", &json!({"ids": [t.0], "none": true})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Word", "ids": [t.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": []})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    let part = s.doc().unwrap().selected_symbol_part().unwrap();
    let NodeKind::Text(tx) = &part.kind else { panic!("type: {part:?}") };
    assert_eq!(tx.plain_text(), "Hi");
    let red = Paint::solid(vectorcraft_color::Color::from_hex("#ff0000").unwrap());
    assert!(!tx.runs.is_empty() && tx.runs.iter().all(|r| r.style.stroke_width == 1.0 && r.style.stroke == red), "{:?}", tx.runs);
}

#[test]
fn a_swatch_edit_recolors_a_picked_objects_own_paints() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let inst = pair(&mut s, "dynamic");
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Brand"})).unwrap();
    assert_eq!(pixel(&s, 80, 30), RED);
    s.execute("swatch.edit", &json!({"name": "Brand", "color": "#00ff00"})).unwrap();
    let fill = s.doc().unwrap().selected_symbol_part().unwrap().appearance.fill_paint();
    assert_eq!(fill.color().map(|c| c.to_hex()), Some("#00ff00".into()), "{fill:?}");
    assert_eq!(pixel(&s, 80, 30), [0, 255, 0, 255]);
}

/// The Eyedropper takes a picked object's paints only from a path, compound path or type.
#[test]
fn the_eyedropper_refuses_a_source_that_is_not_painted_art() {
    let mut s = session();
    let inst = pair(&mut s, "dynamic");
    let other = id(&s.execute("symbol.place", &json!({"name": "Pair", "x": 55, "y": 80})).unwrap());
    let (a, b) = (square(&mut s, 150.0), square(&mut s, 150.0));
    let group = id(&s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap());
    s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let (fill, stroke, own, undo) = (s.paint.fill.clone(), s.paint.stroke.clone(), node(&s, inst).extras().symbol_overrides.clone(), undo_steps(&s));
    s.eyedropper_sample = None;
    for source in [inst, other, group] {
        let e = s.execute("appearance.copyFrom", &json!({"source": source.0})).unwrap_err().to_string();
        assert!(e.contains(REFUSED), "{e}");
    }
    // A click with the tool on an instance, the picked one included.
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.select_tool("eyedropper", v).unwrap();
    let e = s.pointer(&PointerEvent::new(PointerKind::Down, 80.0, 30.0), v).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
    s.pointer(&PointerEvent::new(PointerKind::Up, 80.0, 30.0), v).unwrap();
    assert_eq!(node(&s, inst).extras().symbol_overrides, own, "the object keeps its paints");
    assert_eq!(undo_steps(&s), undo, "no undo step");
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&fill, &stroke), "the defaults for new art stay");
    assert!(s.eyedropper_sample.is_none(), "nothing was sampled");
    assert_eq!(pixel(&s, 80, 30), RED);
}

/// Area type in a dynamic symbol's art flows around the new symbol where a nested wrap object is
/// replaced for one instance, also after a later edit of the symbols, and around the symbol's own
/// nested one in the symbol. Type that already flows around its replacement is not laid out again.
#[test]
fn area_type_flows_around_a_replaced_nested_wrap_object() {
    let mut s = session();
    card(&mut s);
    let area = json!({"x": 0, "y": 0, "text": "word ".repeat(20), "size": 6, "area": {"width": 100, "height": 60}});
    let text = id(&s.execute("text.create", &area).unwrap());
    let dot = id(&s.execute("symbol.place", &json!({"name": "Dot", "x": 50, "y": 30})).unwrap());
    s.execute("object.textWrap.make", &json!({"ids": [dot.0]})).unwrap();
    let inst = id(&s.execute("symbol.new", &json!({"name": "Note", "ids": [text.0, dot.0], "type": "dynamic"})).unwrap());
    s.execute("symbol.replace", &json!({"name": "Star", "ids": [inst.0], "path": [1]})).unwrap();
    // The widths of what the type of a symbol's art keeps out of, in points.
    let widths = |s: &Session, name: &str| {
        let d = &s.doc().unwrap().doc;
        let art = &d.symbols.iter().find(|y| y.name == name).unwrap().art;
        let NodeKind::Text(t) = &art.children().unwrap()[0].kind else { panic!("the area type") };
        t.wrap.iter().map(|w| w.path.bounds().unwrap().width().round()).collect::<Vec<_>>()
    };
    assert_eq!((widths(&s, "Note"), widths(&s, "Note [1: Star]")), (vec![40.0], vec![20.0]));
    // Compared with an empty document, every symbol is new.
    let (empty, mut same) = (Document::new(1.0, 1.0), s.doc().unwrap().doc.clone());
    crate::cmd::refresh_symbol_variants(&empty, &mut same, &mut crate::cmd::textwrap::WrapRefreshBudget::spent()).unwrap();
    assert_eq!(same.symbols, s.doc().unwrap().doc.symbols);
    let other = square(&mut s, 150.0);
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [other.0]})).unwrap();
    assert_eq!((widths(&s, "Note"), widths(&s, "Note [1: Star]")), (vec![40.0], vec![20.0]));
    // Dot's new art is 60 pt wide: the type of Note flows around it, and that of the variant around Star.
    let wide = id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 60, "height": 40})).unwrap());
    s.execute("symbol.update", &json!({"name": "Dot", "ids": [wide.0]})).unwrap();
    assert_eq!((widths(&s, "Note"), widths(&s, "Note [1: Star]")), (vec![60.0], vec![20.0]));
}

/// The art of many variants is worked out again with a few reads of the document's symbols, not one
/// for each variant.
#[test]
fn many_variants_are_worked_out_again_with_a_few_reads_of_the_symbols() {
    use std::sync::Arc;
    use vectorcraft_doc::{Symbol, SymbolSwap, SymbolVariant};
    const N: usize = 60;
    let instance = |symbol: &str| Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
    let holding = |symbol: &str| Arc::new(Node::group(NodeId(1), vec![instance(symbol)]));
    let mut d = Document::new(100.0, 100.0);
    let plain = |name: String| Symbol { name, art: Arc::new(Node::group(NodeId(1), vec![])), dynamic: false };
    for i in 0..N {
        // Its art is out of date: it holds the symbol's own nested one.
        d.symbols.push(Symbol { name: format!("Card {i}"), art: holding("Dot"), dynamic: true });
        d.symbols.push(plain(format!("Star {i}")));
        let swaps = vec![SymbolSwap { path: vec![0], symbol: format!("Star {i}"), scale: [1.0, 1.0] }];
        d.set_symbol_variant(&format!("Card {i}"), Some(&SymbolVariant { of: "Card".into(), swaps }));
    }
    d.symbols.push(plain("Dot".into()));
    d.symbols.push(Symbol { name: "Card".into(), art: holding("Dot"), dynamic: true });
    let mut d = Arc::new(d);
    let before = vectorcraft_doc::symbols_read();
    crate::cmd::refresh_symbol_variants(&Document::new(1.0, 1.0), &mut d, &mut crate::cmd::textwrap::WrapRefreshBudget::new()).unwrap();
    let read = vectorcraft_doc::symbols_read() - before;
    assert!(read <= 10 * d.symbols.len(), "{read} symbols read");
    assert_eq!(d.symbol_variants().len(), N);
    for i in 0..N {
        let art = &d.symbols.iter().find(|y| y.name == format!("Card {i}")).unwrap().art;
        let NodeKind::SymbolInstance { symbol, .. } = &art.children().unwrap()[0].kind else { panic!("an instance") };
        assert_eq!(*symbol, format!("Star {i}"));
    }
}

/// How many instances [`many_changed_instances`] makes.
const CHANGED: usize = 100;

/// A document with [`CHANGED`] instances of the dynamic symbol Card, each with another symbol in place of the first
/// object of Card's art. The second one is an image linked to a missing file. Card is the last symbol, so that a
/// search for it passes all the others.
fn many_changed_instances() -> (Session, Vec<NodeId>) {
    use std::sync::Arc;
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo, Symbol, SymbolSwap, SymbolVariant};
    let mut s = session();
    let made = s.edit("Symbols", |d, _| {
        let layer = d.layers[0].id;
        let instance = |d: &mut Document, symbol: &str| {
            let kind = NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY };
            Node::new(d.alloc_id(), kind)
        };
        d.images.insert("photo".into(), ImageBlob::png(vec![]));
        let link = Some(LinkInfo::new("/no-such-folder/photo.png"));
        let photo =
            ImageObject { key: "photo".into(), width: 10, height: 10, xf: Affine::IDENTITY, link, placement: Default::default(), pixels: None };
        // Card's art with an instance of `nested` in it. The objects of each such art have ids of their own.
        let holding = |d: &mut Document, nested: &str| {
            let photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(photo.clone())));
            let members = [instance(d, nested), photo].map(Arc::new);
            Arc::new(Node::group(d.alloc_id(), members.to_vec()))
        };
        let mut ids = vec![];
        for i in 0..CHANGED {
            let (star, card) = (format!("Star {i}"), format!("Card [0: Star {i}]"));
            let plain = Arc::new(Node::group(d.alloc_id(), vec![]));
            d.symbols.push(Symbol { name: star.clone(), art: plain, dynamic: false });
            let art = holding(d, &star);
            d.symbols.push(Symbol { name: card.clone(), art, dynamic: true });
            let swaps = vec![SymbolSwap { path: vec![0], symbol: star, scale: [1.0, 1.0] }];
            d.set_symbol_variant(&card, Some(&SymbolVariant { of: "Card".into(), swaps }));
            let shown = instance(d, &card);
            ids.push(shown.id);
            d.insert(Some(layer), usize::MAX, shown)?;
        }
        let dot = Arc::new(Node::group(d.alloc_id(), vec![]));
        d.symbols.push(Symbol { name: "Dot".into(), art: dot, dynamic: false });
        let art = holding(d, "Dot");
        d.symbols.push(Symbol { name: "Card".into(), art, dynamic: true });
        Ok(ids)
    });
    (s, made.unwrap())
}

/// Commands that go through many changed instances, or through the art of their variants, read the document's
/// symbols a few times, not once for each instance or variant.
#[test]
fn commands_on_many_changed_instances_read_the_symbols_a_few_times() {
    let (mut s, ids) = many_changed_instances();
    let d = s.doc().unwrap().doc.clone();
    let symbols = d.symbols.len();
    assert_eq!((symbols, d.symbol_variants().len()), (2 * CHANGED + 2, CHANGED));
    let photo = d.symbols.last().unwrap().art.children().unwrap()[1].id.0;
    s.execute("select.set", &json!({"ids": [ids[0].0]})).unwrap();
    let mut few = |command: &str, params: Value| {
        let before = vectorcraft_doc::symbols_read();
        let reply = s.execute(command, &params);
        let read = vectorcraft_doc::symbols_read() - before;
        assert!(read <= 30 * symbols, "{command}: {read} symbols read, {symbols} in the document");
        reply
    };

    assert_eq!(few("select.same.symbolInstance", json!({})).unwrap()["count"], CHANGED);
    let info = few("document.info", json!({})).unwrap();
    assert_eq!((&info["symbols"], &info["objects"]["symbolInstances"]), (&json!(["Card"]), &json!(CHANGED)));
    let list = few("symbol.list", json!({})).unwrap();
    let rows = list["symbols"].as_array().unwrap().iter().map(|row| (row["name"].as_str().unwrap(), row["instances"].as_u64().unwrap()));
    let rows: Vec<(&str, u64)> = rows.collect();
    assert_eq!((rows.len(), &rows[CHANGED..]), (CHANGED + 2, &[("Dot", 0), ("Card", CHANGED as u64)][..]));
    let links = few("links.list", json!({})).unwrap();
    assert_eq!((links["links"].as_array().unwrap().len(), &links["links"][0]["id"], &links["missing"]), (1, &json!(photo), &json!(1)));
    let preflight = few("document.preflight", json!({"output": "screen"})).unwrap();
    let missing: Vec<&Value> = preflight["findings"].as_array().unwrap().iter().filter(|finding| finding["code"] == "missingLink").collect();
    assert_eq!(missing.iter().map(|finding| &finding["sourceId"]).collect::<Vec<_>>(), vec![&json!(photo); CHANGED]);
    // The layer after the instances is no instance, so that nothing is edited.
    let picked: Vec<u64> = ids.iter().chain([&d.layers[0].id]).map(|id| id.0).collect();
    let refused = few("symbol.edit", json!({"ids": picked})).unwrap_err().to_string();
    assert!(refused.contains("select a symbol instance"), "{refused}");
}

/// An instance of a symbol that the document does not have is counted under no symbol of the symbol list, also
/// when the document still tells which symbol the missing one changed.
#[test]
fn the_symbol_list_does_not_count_an_instance_of_a_missing_symbol() {
    use vectorcraft_doc::{Symbol, SymbolVariant};
    let mut s = session();
    s.edit("Symbols", |d, _| {
        let layer = d.layers[0].id;
        let art = std::sync::Arc::new(Node::group(d.alloc_id(), vec![]));
        d.symbols.push(Symbol { name: "Card".into(), art, dynamic: true });
        d.set_symbol_variant("Card changed", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        for symbol in ["Card", "Card changed"] {
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            d.insert(Some(layer), usize::MAX, instance)?;
        }
        Ok(())
    })
    .unwrap();
    assert!(s.doc().unwrap().doc.symbol_variant("Card changed").is_some());
    let list = s.execute("symbol.list", &json!({})).unwrap();
    let rows = list["symbols"].as_array().unwrap().iter().map(|row| (row["name"].as_str().unwrap(), row["instances"].as_u64().unwrap()));
    assert_eq!(rows.collect::<Vec<_>>(), [("Card", 1)]);
}

/// An unnamed instance with a replaced nested symbol is a Template Repeater's source for the area
/// named after its dynamic symbol.
#[test]
fn a_changed_instance_fills_the_template_area_of_its_symbol() {
    let mut s = session();
    let repeater = template_of_a_changed_instance(&mut s);
    let (copies, _) = copies_and_source(&s, repeater);
    assert_ne!(copies, 0);
    // The copied Repeater keeps its copies in a document without the variant's link.
    let clip = Clipboard::gather(&s.doc().unwrap().doc, vec![node(&s, repeater)]);
    let boxes = s.doc().unwrap().doc.symbol_boxes();
    assert_eq!(clip.bounds(), node(&s, repeater).visual_bounds_with(&boxes));
    let count = |d: &Document| {
        let mut counts = vec![];
        d.layers[0].walk(&mut |n| {
            if let NodeKind::Repeat(spec) = &n.kind {
                counts.push(spec.transforms(Some(d)).len());
            }
        });
        counts
    };
    assert_eq!(count(&clip.to_document()), [copies]);
    // So does the one an SVG is checked with, whose symbols leave out the unplaced dynamic symbol.
    let written = crate::cmd::links::svg_written_art(&s.doc().unwrap().doc, false, false);
    assert!(written.symbols.iter().all(|y| y.name != "Card"));
    assert_eq!(count(&written.to_document()), [copies]);

    // So does one in the art of a copied pattern.
    let mut src = (*s.doc().unwrap().doc).clone();
    src.patterns.push(vectorcraft_doc::PatternDef::new("Tiles", vec![std::sync::Arc::new(node(&s, repeater))]));
    let fill = Paint::Pattern { pattern: "Tiles".into(), xf: Default::default() };
    let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
    let filled = Node::path(NodeId(9_000), path, vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0));
    let clip = Clipboard::gather(&src, vec![filled]);
    let d = clip.to_document();
    let NodeKind::Repeat(spec) = &d.pattern("Tiles").unwrap().art[0].kind else { panic!("the pattern's Repeater") };
    assert_eq!(spec.transforms(Some(&d)).len(), copies);

    // A paste into another copy of the document uses the pattern and the symbols it has.
    let count = src.symbols.len();
    clip.import_into(&mut src, &Default::default(), false).unwrap();
    assert_eq!(src.patterns.iter().filter(|p| p.name.starts_with("Tiles")).count(), 1);
    assert_eq!(src.symbols.len(), count);
}
