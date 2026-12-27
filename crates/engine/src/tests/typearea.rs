//! Resizing area type (#252): a bounding-box handle drag and Area Type Options size the type area
//! and the text reflows at its size; Direct Selection reshapes the frame by a corner or an edge.
//! Point type still scales. The type widget converts point type to area type and back.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind, TextObject};

use crate::*;

include!("support/typearea.rs");

/// In a symbol whose clipping path grows by an effect, a click and a small marquee outside the
/// instance's box pick the instance inside the stem of a letter above the type's frame, and on ink
/// past the laid-out lines of turned type. The blank canvas between two stems picks nothing.
#[test]
fn letters_outside_the_frame_are_picked_where_they_paint_in_symbol_art() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    let mut s = session();
    let at = json!({"x": 0, "y": 0, "size": 200, "area": {"width": 900, "height": 200}, "text": "HHHH"});
    let id = id_of(&s.execute("text.create", &at).unwrap());
    s.execute("text.areaOptions", &json!({"ids": [id.0], "firstBaseline": "fixed", "firstBaselineMin": 0})).unwrap();
    let mut t = text(&s, id);
    t.xf = Affine::IDENTITY;
    let letter = glyph_box(&t, 3);
    let (stem, gap) = (Point::new(letter.x0 + 8.0, letter.y0 + 20.0), Point::new(letter.center().x, letter.y0 + 20.0));

    let raised = TextObject { xf: Affine::translate((100.0, 300.0)), ..t.clone() };
    // Only the feet of the letters are in the laid-out lines, so the rest is ink past them.
    let mut turned = TextObject { xf: Affine::translate((300.0, 100.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4), ..t };
    let ink = turned.ink().unwrap();
    let feet = Rect::new(0.0, -10.0, letter.x1, 10.0);
    turned.cached_bounds = Some(feet);
    turned.cached_ink = Some((feet, ink));
    assert!(!raised.bounds().unwrap().contains(raised.xf * stem), "setup: above the frame");
    assert!(turned.bounds().unwrap().contains(turned.xf * stem), "setup: in the upright box of the turned frame");

    // An inline graphic that is filled only, after the letters and as high as they are.
    let square = Rect::new(0.0, 0.0, 20.0, 20.0);
    let mut graphic = raised.clone();
    let inline = vectorcraft_doc::InlineArt { bounds: Some(square), ..vectorcraft_doc::InlineArt::new("Square") };
    let style = graphic.runs[0].style.clone();
    graphic.runs.push(vectorcraft_doc::TextRun::inline(inline, style));
    crate::cmd::typecmd::refresh_bounds_for_first_frame(&mut graphic);
    let room = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &graphic).inlines[0].bounds;
    assert!(!graphic.bounds().unwrap().contains(graphic.xf * room.center()), "setup: the graphic is above the frame");

    let cases = [(raised, stem, "above the frame"), (turned, stem, "past the lines"), (graphic, room.center(), "in the filled graphic")];
    for (t, stem, what) in cases {
        let (stem, gap) = (t.xf * stem, t.xf * gap);
        let mut d = Document::new(1200.0, 1200.0);
        let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), fill);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        let mask_path = craft_geom::shapes::rectangle(Rect::new(0.0, 1100.0, 10.0, 1110.0));
        let mut mask = Node::path(d.alloc_id(), mask_path, Default::default());
        let params = json!({"offset": 3000});
        mask.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(text)]);
        art.set_clips(true);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(art) });
        let instance = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(instance, NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY })).unwrap();
        let instance_box = d.node(instance).unwrap().geometric_bounds_with(&d.symbol_boxes()).unwrap();
        assert!(!instance_box.contains(stem), "setup: outside the instance's box");

        assert_eq!(picked(&d, stem), Some(instance), "{what}: in a stem");
        if what != "past the lines" {
            assert_eq!(picked(&d, gap), None, "{what}: between the stems");
        }
    }
}
