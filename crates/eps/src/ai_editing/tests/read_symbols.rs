//! Symbols whose art only some of their instances' appearances read, which have a copy while the document
//! is baked.

use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Effect, RepeatSpec};

use super::super::read_symbols::join;
use super::*;

/// A document with the symbol `S`, whose art has a template sublayer.
fn with_symbol() -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let mut art = dressed(&mut doc, None, true);
    art.appearance = Default::default();
    doc.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    doc
}

/// A live Transform effect, which reads the art of the object it is on.
fn transform() -> Effect {
    Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true }
}

/// An instance of `symbol` with a Transform effect.
fn read_instance(doc: &mut Document, symbol: &str) -> Node {
    let mut n = instance(doc, symbol, Affine::IDENTITY);
    n.appearance.effects.push(transform());
    n
}

/// A repeat whose one source is an instance of `symbol`.
fn repeat_of(doc: &mut Document, symbol: &str) -> Node {
    let source = instance(doc, symbol, Affine::IDENTITY);
    Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))))
}

fn symbol_names(doc: &Document) -> Vec<&str> {
    doc.symbols.iter().map(|s| s.name.as_str()).collect()
}

/// The symbol and the name of every instance in `n`, its opacity masks included.
fn shown(n: &Node) -> Vec<(String, Option<String>)> {
    let mut found = vec![];
    walk_with_masks(n, &mut |n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            found.push((symbol.clone(), n.name.clone()));
        }
    });
    found
}

/// A saved file has a symbol once when an effect reads one instance of it and a repeat, a blend or an
/// envelope places another, and so has the opened file when it is saved again.
#[test]
fn a_symbol_that_is_read_and_placed_is_saved_once() {
    for holder in ["repeat", "blend", "envelope"] {
        let mut doc = with_symbol();
        let placing = match holder {
            "repeat" => repeat_of(&mut doc, "S"),
            "blend" => {
                let keys = [0.0, 60.0].map(|x| Arc::new(instance(&mut doc, "S", Affine::translate((x, 0.0)))));
                Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec: Box::default() })
            }
            _ => {
                let (_, kind) = live_envelope_kinds().remove(0);
                let mut envelope = envelope_node(&mut doc, kind, 50.0, false, EnvelopeOptions::NEW);
                let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope") };
                content[0] = Arc::new(instance(&mut doc, "S", Affine::IDENTITY));
                envelope
            }
        };
        put(&mut doc, placing);
        let reading = read_instance(&mut doc, "S");
        put(&mut doc, reading);
        assert_eq!(symbol_names(&doc.with_read_symbols_apart()), ["S", "S read"], "{holder}: the pages");

        let back = read_back(&doc);
        assert_eq!(symbol_names(&back), ["S"], "{holder}: opened");
        assert_eq!(symbol_names(&read_back(&back)), ["S"], "{holder}: saved again");
    }
}

/// The instances that showed a copy show the symbol again wherever they are: on a layer, in an opacity
/// mask, as the source of a repeat, which loses the name the copy gave it, and in the objects kept as
/// they were before baking. The symbol keeps its art.
#[test]
fn instances_show_the_symbol_again_in_place_of_its_copy() {
    let mut doc = with_symbol();
    let placing = repeat_of(&mut doc, "S");
    put(&mut doc, placing);
    let mut read_repeat = repeat_of(&mut doc, "S");
    read_repeat.appearance.effects = vec![transform()];
    put(&mut doc, read_repeat);
    let masking = read_instance(&mut doc, "S");
    let mut masked = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), Color::BLACK);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
    let masked_id = masked.id;
    put(&mut doc, masked);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let (copy, named) = (("S read".to_owned(), None), ("S read".to_owned(), Some("S".to_owned())));
    let before = shown(&apart.layers[0]);
    assert!(before.contains(&copy) && before.contains(&named), "the mask and the source of the repeat: {before:?}");
    let mut kept = Arc::new(apart.node(masked_id).unwrap().clone());
    assert_eq!(shown(&kept), [copy]);

    let left_out = join(&mut apart, &doc, &copies, std::iter::once(&mut kept));
    assert_eq!(left_out, HashSet::from(["S read".to_owned()]));
    assert_eq!(apart.symbols, doc.symbols);
    assert_eq!(shown(&apart.layers[0]), shown(&doc.layers[0]));
    assert_eq!(shown(&kept), [("S".to_owned(), None)]);
}

/// The copy of a symbol goes when the symbol's own art shows another symbol both read and unread, so
/// that it holds a copy of that one as well.
#[test]
fn the_copy_of_a_symbol_that_shows_a_copy_itself_goes() {
    let mut doc = with_symbol();
    let art = vec![Arc::new(instance(&mut doc, "S", Affine::IDENTITY)), Arc::new(read_instance(&mut doc, "S"))];
    let holder = Node::group(doc.alloc_id(), art);
    doc.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) });
    let placing = repeat_of(&mut doc, "Holder");
    put(&mut doc, placing);
    let reading = read_instance(&mut doc, "Holder");
    put(&mut doc, reading);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let symbols = |art: &Node| shown(art).into_iter().map(|(symbol, _)| symbol).collect::<Vec<_>>();
    assert_eq!(symbols(&apart.symbols[1].art), ["S", "S read"], "the symbol");
    assert_eq!(symbols(&apart.symbols[3].art), ["S read", "S read"], "its copy");
    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out.len(), 2, "{left_out:?}");
    assert_eq!(apart.symbols, doc.symbols);
}

/// The source of a repeat that still shows a copy keeps the name the copy gave it, by which a Template
/// Repeater finds its area, when the symbol in its opacity mask is shown again.
#[test]
fn a_source_that_still_shows_a_copy_keeps_its_name() {
    let mut doc = with_symbol();
    let mut other = doc.symbols[0].clone();
    other.name = "Other".into();
    doc.symbols.push(other);
    for symbol in ["S", "Other"] {
        let placing = repeat_of(&mut doc, symbol);
        put(&mut doc, placing);
    }
    let masking = read_instance(&mut doc, "Other");
    let mut source = instance(&mut doc, "S", Affine::IDENTITY);
    source.extras_mut().mask = Some(Box::new(OpacityMask::new(masking, true)));
    let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(source)], 3, Some(40.0))));
    repeat.appearance.effects = vec![transform()];
    let id = repeat.id;
    put(&mut doc, repeat);

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    let copy = apart.symbols.iter_mut().find(|s| s.name == "S read").unwrap();
    Arc::make_mut(&mut copy.art).children_mut().unwrap().remove(0);
    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["Other read".to_owned()]));
    let want = [("S read".to_owned(), Some("S".to_owned())), ("Other".to_owned(), None)];
    assert_eq!(shown(apart.node(id).unwrap()), want);
}

/// A copy whose baked art is not that of its symbol stays for the instances that show it, and so does a
/// copy that shows it. The copy of another symbol goes.
#[test]
fn a_copy_that_draws_otherwise_than_its_symbol_stays() {
    let mut doc = with_symbol();
    let mut other = doc.symbols[0].clone();
    other.name = "Other".into();
    let nested = instance(&mut doc, "S", Affine::IDENTITY);
    let holder = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
    doc.symbols.extend([other, Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(holder) }]);
    for symbol in ["Holder", "Other"] {
        let placing = repeat_of(&mut doc, symbol);
        put(&mut doc, placing);
        let reading = read_instance(&mut doc, symbol);
        put(&mut doc, reading);
    }

    let (mut apart, copies) = doc.read_symbols_apart().unwrap();
    assert_eq!(symbol_names(&apart), ["S", "Other", "Holder", "S read", "Other read", "Holder read"]);
    let copy = apart.symbols.iter_mut().find(|s| s.name == "S read").unwrap();
    Arc::make_mut(&mut copy.art).children_mut().unwrap().remove(0);

    let left_out = join(&mut apart, &doc, &copies, std::iter::empty());
    assert_eq!(left_out, HashSet::from(["Other read".to_owned()]));
    assert_eq!(symbol_names(&apart), ["S", "Other", "Holder", "S read", "Holder read"]);
    let holder = apart.symbols.iter().find(|s| s.name == "Holder read").unwrap();
    assert_eq!(shown(&holder.art), [("S read".to_owned(), None)]);
    let mut names: Vec<String> = shown(&apart.layers[0]).into_iter().map(|(symbol, _)| symbol).collect();
    names.sort();
    assert_eq!(names, ["Holder", "Holder read", "Other", "Other"]);
}
