//! How many objects the symbol instances of an EPS page may hold together.

use vectorcraft_doc::{MAX_SYMBOL_NODES, NodeId, Symbol};

use super::*;
use crate::scene::{Page, SYMBOLS_LEFT_OUT, Scene};

fn instance(symbol: &str) -> Node {
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
}

/// A symbol `S1` of ten instances of the red rectangle `S0` and an `S2` of ten of `S1`, and an instance
/// of `S2` below one of `S0`.
fn fan() -> Document {
    doc_with(|d| {
        let rect = red_rect(d);
        d.symbols.push(Symbol { dynamic: false, name: "S0".into(), art: Arc::new(rect) });
        for (name, below) in [("S1", "S0"), ("S2", "S1")] {
            let art = Node::group(d.alloc_id(), (0..10).map(|_| Arc::new(instance(below))).collect());
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        ["S2", "S0"]
            .map(|name| {
                let mut n = instance(name);
                n.id = d.alloc_id();
                n
            })
            .into()
    })
}

/// How many shapes `page` fills.
fn fills(page: &Page) -> usize {
    page.body.lines().filter(|line| *line == "f").count()
}

/// The page of `d` with room for `left` objects of symbol instances.
fn page(d: &Document, left: u64) -> Page {
    Scene::new(d, &opts(d)).with_symbol_nodes(MAX_SYMBOL_NODES - left).run()
}

/// Symbols in symbols are written until the page's symbol instances hold the most objects they may.
/// Each instance past that is left out, with one warning, and one that does not fit takes nothing from
/// what a later, smaller one has left.
#[test]
fn symbols_in_symbols_past_the_object_limit_are_left_out_with_a_warning() {
    let d = fan();
    // The groups of `S2` and its ten `S1` hold 11 objects each, and each rectangle is one.
    let all = 11 + 10 * 11 + 10 * 10 + 1;
    let whole = Scene::new(&d, &opts(&d)).run();
    assert_eq!(fills(&whole), 101);
    assert!(whole.warnings.is_empty(), "{:?}", whole.warnings);
    let fits = page(&d, all);
    assert_eq!((fits.body, fits.warnings), (whole.body, whole.warnings));
    // One object short, the last rectangle is left out. With 30, the first `S1` and eight of its
    // rectangles fit. With 20, no `S1` fits, and the rectangle after them does.
    for (left, rects) in [(all - 1, 100), (30, 8), (20, 1), (0, 0)] {
        let short = page(&d, left);
        assert_eq!(fills(&short), rects, "room for {left}: {}", short.body);
        assert_eq!(short.warnings, [SYMBOLS_LEFT_OUT], "room for {left}");
    }
}

/// Symbols eight deep in one another are written, and a ninth level is left out with a warning.
#[test]
fn symbols_nested_past_the_depth_limit_are_left_out_with_a_warning() {
    for (depth, rects) in [(8, 1), (9, 0)] {
        let d = doc_with(|d| {
            let mut art = red_rect(d);
            for level in 1..=depth {
                let name = format!("S{level}");
                d.symbols.push(Symbol { dynamic: false, name: name.clone(), art: Arc::new(art) });
                art = instance(&name);
            }
            art.id = d.alloc_id();
            vec![art]
        });
        let page = Scene::new(&d, &opts(&d)).run();
        assert_eq!(fills(&page), rects, "{depth} deep: {}", page.body);
        let warned = page.warnings.iter().any(|w| w == crate::scene::NESTED);
        assert_eq!(warned, rects == 0, "{depth} deep: {:?}", page.warnings);
    }
}

/// An instance copied by a Repeater that samples colors is written in the color sampled for it.
#[test]
fn a_recolored_symbol_instance_keeps_its_color() {
    let mut d = fan();
    let id = d.layers[0].children().unwrap()[1].id;
    d.node_mut(id).unwrap().extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
    // Only that instance fits.
    let page = page(&d, 1);
    assert_eq!(fills(&page), 1, "{}", page.body);
    assert!(page.body.contains("0 1 0 rg") && !page.body.contains("1 0 0 rg"), "{}", page.body);
}
