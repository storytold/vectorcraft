//! Live effects in the art of a brush can paint far past the art. Culling leaves room for them, so
//! brush art that only its effects bring into the view is drawn.

use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
use vectorcraft_doc::{Document, Node, NodeKind, RepeatKind, RepeatSpec, Symbol, TileType};
use vectorcraft_testkit::fixtures::brushed_from_off_the_page;

use crate::{RenderOptions, Renderer};

/// How many pixels of the page are painted, 200 pixels wide and high.
fn painted(d: &Document) -> usize {
    let page = Renderer::new().render(d, 200, 200, Affine::IDENTITY, &RenderOptions::default());
    page.pixels.as_chunks::<4>().0.iter().filter(|px| px[3] != 0).count()
}

/// `d` with its one object given to `hold`, whose object takes its place.
fn held(d: &Document, hold: impl Fn(&mut Document, Node) -> Node) -> Document {
    let mut d = d.clone();
    let path = d.layers[0].children().unwrap()[0].clone();
    let holder = hold(&mut d, Node::clone(&path));
    *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(holder)];
    d
}

fn as_symbol(d: &mut Document, art: Node) {
    d.symbols.push(Symbol { dynamic: false, name: "Held".into(), art: Arc::new(art) });
}

fn in_symbol(d: &mut Document, n: Node) -> Node {
    as_symbol(d, n);
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Held".into(), xf: Affine::IDENTITY })
}

fn in_repeat(d: &mut Document, n: Node) -> Node {
    let kind = RepeatKind::Grid { h_spacing: 0.0, v_spacing: 0.0, rows: 1, cols: 1, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
    Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(n)] }))
}

/// Type at `x` whose one character is the art, as high as its path.
fn in_type(d: &mut Document, n: Node, x: f64) -> Node {
    let height = n.visual_bounds().unwrap().height();
    as_symbol(d, n);
    let style = CharStyle { size: height, ..CharStyle::default() };
    let mut t = TextObject::point((x, 180.0).into(), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Held"), style)];
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
}

#[test]
fn live_effects_bring_brush_art_into_the_view() {
    type Hold = fn(&mut Document, Node) -> Node;
    let holders: [(&str, Hold); 4] = [
        ("alone", |_, n| n),
        ("in a group", |d, n| Node::group(d.alloc_id(), vec![Arc::new(n)])),
        ("in a symbol", in_symbol),
        ("in a repeat", in_repeat),
    ];
    for (kind, live, pieces) in brushed_from_off_the_page() {
        let want = painted(&pieces);
        assert!(want > 100, "the pieces of the {kind} brush paint {want} pixels");
        let got = holders.map(|(holder, hold)| (holder, painted(&held(&live, hold))));
        assert_eq!(got, holders.map(|(holder, _)| (holder, want)), "{kind} brush");
    }
}

/// Type paints the same pixels of the page whether its box is in the view, which then also shows 300 pt to
/// the right of the page, or not.
#[test]
fn live_effects_bring_the_brush_art_in_type_into_the_view() {
    for (kind, live, _) in brushed_from_off_the_page() {
        let mut brought = 0;
        for x in (60..=320).step_by(20) {
            let d = held(&live, |d, n| in_type(d, n, f64::from(x)));
            let wide = Renderer::new().render(&d, 500, 200, Affine::IDENTITY, &RenderOptions::default());
            let rows = wide.pixels.as_chunks::<{ 500 * 4 }>().0.iter().flat_map(|row| row[..200 * 4].as_chunks::<4>().0);
            let want = rows.filter(|px| px[3] != 0).count();
            assert_eq!(painted(&d), want, "{kind} brush in type at {x}");
            let shown = d.layers[0].children().unwrap()[0].visual_bounds_with(&d.symbol_boxes()).unwrap();
            brought += usize::from(shown.x0 > 200.0 && want > 100);
        }
        assert!(brought > 0, "the {kind} brush in type off the page never paints on it");
    }
}

/// A picture of type holds the brush art in its inline graphic with its live effects, and leaves no more room
/// on the sides where that art passes the box of the type.
#[test]
fn the_painted_extent_of_type_fits_the_live_effects_in_its_brush_art() {
    for (kind, live, _) in brushed_from_off_the_page() {
        let d = held(&live, |d, n| in_type(d, n, 200.0));
        let extent = crate::painted_extent(&d, &d.layers[0].children().unwrap()[0]).unwrap();
        let page = Renderer::new().render(&d, 600, 600, Affine::translate((100.0, 200.0)), &RenderOptions::default());
        let painted = page.pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, px)| px[3] != 0);
        let pixels = painted.map(|(at, _)| craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0) + craft_geom::Vec2::new((at % 600) as f64, (at / 600) as f64));
        let shown = pixels.reduce(|a, b| a.union(b)).unwrap() - craft_geom::Vec2::new(100.0, 200.0);
        let past = [extent.x0 - shown.x0, extent.y0 - shown.y0, extent.y1 - shown.y1];
        assert!(past.iter().all(|by| by.abs() < 2.0) && extent.x1 > shown.x1 - 2.0, "{kind} brush: {extent:?}, painted {shown:?}");
    }
}

/// The bounds kept for type out of the view are measured again when a brush in its inline graphic changes.
#[test]
fn type_out_of_the_view_follows_the_brush_in_its_inline_graphic() {
    for (kind, live, _) in brushed_from_off_the_page() {
        let shown = held(&live, |d, n| in_type(d, n, -2_000.0));
        let hidden = without_shown_effects(&shown);
        let mut r = Renderer::new();
        let mut kept = |d: &Document| {
            r.render(d, 200, 200, Affine::IDENTITY, &RenderOptions::default());
            let bounds: Vec<_> = r.geom.values().filter(|e| matches!(e.node.kind, NodeKind::Text(_))).filter_map(|e| e.bounds).collect();
            assert_eq!(bounds.len(), 1, "{kind} brush: {bounds:?}");
            bounds[0]
        };
        let (plain, wide, again) = (kept(&hidden), kept(&shown), kept(&hidden));
        assert!(wide.width() > plain.width() + 50.0, "{kind} brush: {plain:?}, then {wide:?}");
        assert_eq!(again, plain, "{kind} brush");
    }
}

/// `d` with every effect in the art of its brushes hidden.
fn without_shown_effects(d: &Document) -> Document {
    let mut hidden = d.clone();
    let mut library = vectorcraft_brush::library(&hidden);
    for brush in &mut library {
        for art in brush.art_mut() {
            art.appearance.effects.iter_mut().for_each(|e| e.visible = false);
        }
    }
    vectorcraft_brush::store(&mut hidden, &library);
    hidden
}

/// The room of an object with a Vector Halftone is that of the art the halftone samples.
#[test]
fn a_halftone_keeps_the_room_of_live_effects_in_brush_art() {
    for (kind, live, _) in brushed_from_off_the_page() {
        let mut n = Node::clone(&live.layers[0].children().unwrap()[0]);
        let room = |n: &Node| crate::brush_fx::pad(&live.symbol_boxes(), n);
        let plain = room(&n);
        n.appearance.effects.push(vectorcraft_doc::Effect {
            id: crate::effects::addons::halftone::HALFTONE.into(),
            params: serde_json::json!({"frequency": 18}),
            visible: true,
        });
        assert!(plain < 1_000.0, "{kind} brush: {plain}");
        assert_eq!(room(&n), plain, "{kind} brush");
    }
}

/// Culling adds room for visible effects, including effects whose reach cannot be measured.
/// Bounds that measure what is drawn leave only the edge room.
#[test]
fn hidden_effects_in_brush_art_add_no_room() {
    use crate::brush_fx::{edge_pad, pad, without_brush_art, without_points};

    for (kind, live, _) in brushed_from_off_the_page() {
        let hidden = without_shown_effects(&live);
        for (d, shown) in [(&live, true), (&hidden, false)] {
            let (n, symbols) = (d.layers[0].children().unwrap()[0].clone(), d.symbol_boxes());
            let plain = vectorcraft_brush::reach(&symbols, &n);
            assert_eq!(pad(&symbols, &n) > plain + 50.0, shown, "{kind} brush, effects shown {shown}");
            assert!(shown || pad(&symbols, &n) == plain, "{kind} brush");
            assert_eq!(without_points(|| pad(&symbols, &n)), edge_pad(&symbols, &n), "{kind} brush");
            assert_eq!(without_brush_art(|| pad(&d.symbol_boxes(), &n)), 0.0, "{kind} brush");
        }

        let mut n = Node::clone(&live.layers[0].children().unwrap()[0]);
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: serde_json::json!({"depth": 10}), visible: true });
        let symbols = live.symbol_boxes();
        let plain = vectorcraft_brush::reach(&symbols, &n);
        let live_reach = crate::effects::BrushArtBaker::default().reach_past_paths(&symbols, &vectorcraft_brush::BrushLookup::default(), &n);
        assert_eq!(live_reach, crate::effects::UNMEASURED_REACH, "{kind} brush");
        assert_eq!(pad(&symbols, &n), plain + live_reach, "{kind} brush");
    }
}
