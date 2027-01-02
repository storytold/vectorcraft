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

/// A 9-sliced symbol whose gradient square crosses the guides counts the clip groups it is written as.
/// Without room for them it is left out, and a smaller instance after it is still written.
#[test]
fn a_sliced_symbol_counts_the_clip_groups_it_is_written_as() {
    let xf = Affine::scale_non_uniform(2.0, 1.5);
    let mut d = doc_with(|d| {
        let rect = red_rect(d);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let square = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), gradient, Paint::None, 0.0);
        for (name, art) in [("S0", rect), ("Sliced", square)] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let sliced = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf });
        let small = Node { id: d.alloc_id(), ..instance("S0") };
        vec![sliced, small]
    });
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let most = d.symbol_slice_map("Sliced", xf).unwrap().most_placed(&d.symbols[1].art, &d);
    assert!(most > 1, "{most} objects");
    // Room for both, and for one object less than the sliced one needs.
    let whole = Scene::new(&d, &opts(&d)).run();
    let fits = page(&d, most + 1);
    assert!(!fits.warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT), "{:?}", fits.warnings);
    assert_eq!(fits.body, whole.body);
    let short = page(&d, most - 1);
    assert!(short.warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT), "{:?}", short.warnings);
    assert_eq!(fills(&short), 1, "{}", short.body);
    assert!(short.body.contains("1 0 0 rg") && short.body.len() < whole.body.len(), "{}", short.body);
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
