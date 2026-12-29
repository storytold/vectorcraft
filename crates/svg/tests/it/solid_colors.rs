//! Solid colors of a CMYK document: the canvas draws Gray, RGB and Lab colors in the inks they
//! separate into, and SVG writes the colors those show. Opacity masks take the colors themselves.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, CharStyle, ColorMode, Document, Effect, MaskEdit, Node, NodeId, NodeKind, OpacityMask, PatternDef, Symbol, TextObject,
};
use vectorcraft_svg::{ExportOptions, export, import};
use vectorcraft_testkit::raster::{channel_diff, render_artboard};

const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };
const PAGE: Rect = Rect::new(0.0, 0.0, 120.0, 80.0);

fn page(mode: ColorMode) -> Document {
    Document::new_with_mode(120.0, 80.0, mode)
}

fn area(d: &mut Document, area: Rect, look: Appearance) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(area), look)
}

fn filled(paint: Paint) -> Appearance {
    Appearance::basic(paint, Paint::None, 0.0)
}

fn add(d: &mut Document, n: Node) {
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
}

fn svg(d: &Document) -> String {
    export(d, &ExportOptions::default())
}

/// The color that the inks of `c` show.
fn in_inks(c: Color) -> String {
    c.separated().to_hex()
}

/// Asserts that the SVG of `d`, opened again, has the canvas's color at each of `points`.
fn assert_as_on_canvas(d: &Document, points: &[(u32, u32)], what: &str) {
    let (canvas, written) = (render_artboard(d), render_artboard(&import(&svg(d)).unwrap()));
    for &(x, y) in points {
        let (want, got) = (canvas.pixel(x, y), written.pixel(x, y));
        assert!(channel_diff(want, got) <= 8, "{what}: {got:?} at {x}, {y}, not {want:?}");
    }
}

/// A fill, a stroke and a shadow in each color model that a CMYK document separates.
#[test]
fn a_solid_color_of_a_cmyk_document_looks_as_on_the_canvas() {
    for color in [Color::gray(0.5), BLUE, Color::lab(50.0, 70.0, -70.0)] {
        let mut d = page(ColorMode::Cmyk);
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let mut fill = area(&mut d, Rect::new(10.0, 10.0, 50.0, 30.0), look);
        fill.appearance.effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 0, "y": 35, "blur": 2, "opacity": 100, "mode": "normal", "color": serde_json::to_value(color).unwrap()}),
            visible: true,
        });
        add(&mut d, fill);
        let stroked = area(&mut d, Rect::new(75.0, 25.0, 105.0, 55.0), Appearance::basic(Paint::None, Paint::solid(color), 10.0));
        add(&mut d, stroked);
        assert_as_on_canvas(&d, &[(30, 20), (30, 55), (75, 40), (90, 25)], &format!("{color:?}"));
        let svg = svg(&d);
        let shown = in_inks(color);
        assert_ne!(shown, color.to_hex(), "setup: the inks show another color");
        for part in ["fill", "stroke", "flood-color"] {
            assert!(svg.contains(&format!("{part}=\"{shown}\"")), "{part} {shown}: {svg}");
        }
    }
}

/// Glows are too.
#[test]
fn a_glow_in_a_cmyk_document_has_the_color_of_its_inks() {
    for id in ["stylize.innerGlow", "stylize.outerGlow"] {
        let mut d = page(ColorMode::Cmyk);
        let mut n = area(&mut d, Rect::new(30.0, 20.0, 90.0, 60.0), filled(Paint::solid(Color::cmyk(0.0, 0.2, 0.2, 0.0))));
        let params = serde_json::json!({"blur": 4, "opacity": 100, "mode": "normal", "color": "#0000ff"});
        n.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        add(&mut d, n);
        let svg = svg(&d);
        assert!(svg.contains(&format!("flood-color=\"{}\"", in_inks(BLUE))), "{id}: {svg}");
    }
}

/// Characters are painted in the same colors.
#[test]
fn type_in_a_cmyk_document_has_the_color_of_its_inks() {
    let mut d = page(ColorMode::Cmyk);
    let style = CharStyle { size: 40.0, fill: Paint::solid(BLUE), stroke: Paint::solid(Color::gray(0.5)), stroke_width: 2.0, ..CharStyle::default() };
    let text = TextObject::point(Point::new(10.0, 60.0), "Ink", style);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    add(&mut d, n);
    let svg = svg(&d);
    assert!(svg.contains(&format!("fill=\"{}\"", in_inks(BLUE))), "{svg}");
    assert!(svg.contains(&format!("stroke=\"{}\"", in_inks(Color::gray(0.5)))), "{svg}");
}

/// Black ink alone at 100% stays black. An RGB document shows its colors as they are.
#[test]
fn full_gray_and_the_colors_of_an_rgb_document_are_written_as_they_are() {
    let fill = |mode, color: Color| {
        let mut d = page(mode);
        let n = area(&mut d, PAGE, filled(Paint::solid(color)));
        add(&mut d, n);
        svg(&d)
    };
    assert!(fill(ColorMode::Cmyk, Color::gray(1.0)).contains("fill=\"#000000\""));
    assert!(fill(ColorMode::Rgb, Color::gray(0.5)).contains("fill=\"#808080\""));
    assert!(fill(ColorMode::Rgb, BLUE).contains("fill=\"#0000ff\""));
}

/// The canvas separates the display colors of a gradient mesh too.
#[test]
fn a_mesh_of_rgb_colors_in_a_cmyk_document_looks_as_on_the_canvas() {
    let mut d = page(ColorMode::Cmyk);
    let mesh = GradientMesh::from_surface(1, 1, &|u, v| Point::new(120.0 * u, 80.0 * v), &|_, _| BLUE);
    let n = Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
    add(&mut d, n);
    let [r, g, b, _] = render_artboard(&d).pixel(60, 40);
    assert!(channel_diff([r, g, b, 255], BLUE.separated().to_rgba8(1.0)) <= 8, "the canvas shows {r}, {g}, {b}");
    let svg = svg(&d);
    assert!(svg.contains(&format!("fill=\"{}\"", in_inks(BLUE))) && !svg.contains("#0000ff"), "{svg}");
}

/// The canvas takes an opacity mask from the colors on screen. A pattern tile and a symbol with a solid
/// color that its inks change are written once for mask art and once for other art, whichever comes first.
#[test]
fn a_tile_or_symbol_with_a_solid_color_serves_a_mask_or_the_page() {
    let left = Rect::new(0.0, 0.0, 60.0, 80.0);
    for symbol in [false, true] {
        for mask_first in [false, true] {
            let mut d = page(ColorMode::Cmyk);
            let art = Arc::new(area(&mut d, PAGE, filled(Paint::solid(Color::gray(0.5)))));
            if symbol {
                d.symbols.push(Symbol { dynamic: false, name: "Flat".into(), art });
            } else {
                d.patterns.push(PatternDef::new("Flat", vec![art]));
            }
            let show = |id: NodeId, at: Rect| {
                if symbol {
                    let xf = Affine::scale_non_uniform(at.width() / PAGE.width(), 1.0);
                    Node::new(id, NodeKind::SymbolInstance { symbol: "Flat".into(), xf })
                } else {
                    Node::path(id, shapes::rectangle(at), filled(pattern_paint("Flat")))
                }
            };
            let plain = show(d.alloc_id(), left);
            let mut masked = area(&mut d, Rect::new(60.0, 0.0, 120.0, 80.0), filled(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(show(d.alloc_id(), PAGE), true)));
            for n in if mask_first { [masked, plain] } else { [plain, masked] } {
                add(&mut d, n);
            }
            let what = format!("symbol {symbol}, mask first {mask_first}");
            assert_as_on_canvas(&d, &[(20, 40), (90, 40)], &what);
            let svg = svg(&d);
            for color in [in_inks(Color::gray(0.5)), "#808080".into()] {
                assert!(svg.contains(&format!("fill=\"{color}\"")), "{what}, {color}: {svg}");
            }
        }
    }
}

#[test]
fn svg_source_shows_the_mask_editing_layer_in_screen_colors() {
    let mut d = page(ColorMode::Cmyk);
    let mask_layer = d.default_layer().unwrap();
    let ordinary = d.add_layer(Some("Ordinary"));
    let gray = Color::gray(0.5);
    let paint = || filled(Paint::solid(gray));
    let art = Arc::new(area(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), paint()));
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art });

    let mut add_art = |layer, x| {
        let fill = area(&mut d, Rect::new(x, 0.0, x + 20.0, 20.0), paint());
        let fill = d.insert(Some(layer), usize::MAX, fill).unwrap();
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 30.0)) });
        let instance = d.insert(Some(layer), usize::MAX, instance).unwrap();
        (fill, instance)
    };
    let (mask_fill, mask_use) = add_art(mask_layer, 0.0);
    let (page_fill, page_use) = add_art(ordinary, 60.0);
    d.mask_edit = Some(MaskEdit { object: page_fill, layer: mask_layer });

    let inks = in_inks(gray);
    assert_ne!(inks, "#808080");
    for knockout in [false, true] {
        d.page_knockout = knockout;
        let svg = vectorcraft_svg::source::project(&d).source;
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let object = |id: NodeId| {
            let marker = id.0.to_string();
            xml.descendants().find(|n| n.attribute("data-vc-source-node") == Some(marker.as_str())).unwrap()
        };
        assert_eq!(xml.descendants().filter(|n| n.has_tag_name("symbol")).count(), 2, "{svg}");
        for (fill, instance, color) in [(mask_fill, mask_use, "#808080"), (page_fill, page_use, inks.as_str())] {
            assert_eq!(object(fill).attribute("fill"), Some(color), "{svg}");
            let href = object(instance).attribute(("http://www.w3.org/1999/xlink", "href")).unwrap();
            let id = href.strip_prefix('#').unwrap();
            let symbol = xml.descendants().find(|n| n.has_tag_name("symbol") && n.attribute("id") == Some(id)).unwrap();
            assert!(symbol.descendants().any(|n| n.attribute("fill") == Some(color)), "{svg}");
        }
    }
}

fn show_on_page_and_in_mask(d: &mut Document, art: Node) {
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let instance = |id, xf| Node::new(id, NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
    let plain = instance(d.alloc_id(), Affine::IDENTITY);
    add(d, plain);
    let mut masked = area(d, Rect::new(60.0, 0.0, 120.0, 80.0), filled(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    let mask = instance(d.alloc_id(), Affine::translate((60.0, 0.0)));
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    add(d, masked);
}

#[test]
fn a_full_gray_symbol_shares_its_definition_with_a_mask() {
    let mut d = page(ColorMode::Cmyk);
    let art = area(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0), filled(Paint::solid(Color::gray(1.0))));
    show_on_page_and_in_mask(&mut d, art);
    let svg = svg(&d);
    assert_eq!(svg.matches("<symbol ").count(), 1, "{svg}");
    assert_eq!(svg.matches("href=\"#Mark\"").count(), 2, "{svg}");
    let symbol = svg.split_once("<symbol ").unwrap().1.split_once("</symbol>").unwrap().0;
    assert!(symbol.contains("fill=\"#000000\""), "{svg}");
}

#[test]
fn a_symbols_shadow_has_its_own_flood_color_in_a_mask() {
    let mut d = page(ColorMode::Cmyk);
    let mut art = area(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0), filled(Paint::solid(Color::gray(1.0))));
    art.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 20, "blur": 2, "opacity": 100, "mode": "normal", "color": "#0000ff"}),
        visible: true,
    });
    show_on_page_and_in_mask(&mut d, art);
    let svg = svg(&d);
    let inks = in_inks(BLUE);
    assert_ne!(inks, "#0000ff", "the inks show another blue");
    assert_eq!(svg.matches("<symbol ").count(), 2, "{svg}");
    let floods: Vec<_> = svg.split("flood-color=\"").skip(1).map(|f| f.split_once('"').unwrap().0).collect();
    assert_eq!(floods, [inks.as_str(), "#0000ff"], "{svg}");
}
