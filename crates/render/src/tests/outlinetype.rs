//! Outline view draws live type with its characters filled, and type converted to outlines as
//! hollow paths, so the two can be told apart (#9188).

use craft_geom::Point;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{Appearance, Node, NodeKind};

use crate::*;

const SIDE: u32 = 160;

/// 100 pt "H", its baseline at (20, 130).
fn live_h() -> TextObject {
    TextObject::point(Point::new(20.0, 130.0), "H", CharStyle { size: 100.0, ..Default::default() })
}

/// The "H" of [`live_h`] converted to outlines: its glyph outline as a black-filled path.
fn outlined_h() -> BezPath {
    let t = live_h();
    let mut p = crate::text_geom::text_geom(&t).all;
    p.apply_affine(t.xf);
    p
}

/// A white page holding `top`, rendered in Outline view.
fn outline_view(top: impl FnOnce(&mut Document) -> Node) -> Rendered {
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    let n = top(&mut d);
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { outline: true, background: Some([255; 4]), ..Default::default() };
    Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &opts)
}

/// Pixels whose centers lie inside the glyph with the points 3 px away on each side inside too:
/// away from the outline's hairline.
fn deep_inside(glyph: &BezPath) -> Vec<(u32, u32)> {
    let inside = |x: f64, y: f64| glyph.winding(kurbo::Point::new(x, y)) != 0;
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            [(0.0, 0.0), (3.0, 0.0), (-3.0, 0.0), (0.0, 3.0), (0.0, -3.0)].iter().all(|(dx, dy)| inside(cx + dx, cy + dy))
        })
        .collect()
}

fn dark(p: [u8; 4]) -> bool {
    p[0] < 64 && p[1] < 64 && p[2] < 64
}

fn white(p: [u8; 4]) -> bool {
    p[0] > 240 && p[1] > 240 && p[2] > 240
}

fn text(d: &mut Document) -> Node {
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(live_h())))
}

/// Live type draws black inside its characters; the same characters converted to outlines draw
/// only their edges.
#[test]
fn outline_view_fills_live_type_and_leaves_outlined_type_hollow() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let glyph = outlined_h();
    let interior = deep_inside(&glyph);
    assert!(interior.len() > 50, "the H's stems are wide enough to test: {} pixels", interior.len());
    let live = outline_view(text);
    let hollow = outline_view(|d| {
        let id = d.alloc_id();
        Node::path(id, craft_geom::PathData::from_bezpath(&glyph), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    });
    assert!(interior.iter().all(|&(x, y)| dark(live.pixel(x, y))), "live type is filled");
    assert!(interior.iter().all(|&(x, y)| white(hollow.pixel(x, y))), "outlined type is hollow");
    let edge = (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).filter(|&(x, y)| dark(hollow.pixel(x, y))).count();
    assert!(edge > 0, "outlined type draws its edges");
}

/// Type drawn by the slower paths (half opaque in a group, inside a clip group, reshaped by an
/// effect) is filled too.
#[test]
fn outline_view_fills_live_type_in_groups_clip_groups_and_with_effects() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    assert!(interior.len() > 50, "the H's stems are wide enough to test: {} pixels", interior.len());
    let faded_group = outline_view(|d| {
        let mut t = text(d);
        t.opacity = 0.5;
        Node::group(d.alloc_id(), vec![Arc::new(t)])
    });
    let clipped = outline_view(|d| {
        let clip = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 160.0)), Appearance::default());
        let t = text(d);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(t)]);
        if let NodeKind::Group { clip, .. } = &mut g.kind {
            *clip = true;
        }
        g
    });
    let with_effect = outline_view(|d| {
        let mut t = text(d);
        let mut appearance = (*t.appearance).clone();
        appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 0}), visible: true });
        t.appearance = appearance.into();
        t
    });
    for (what, img) in [("half-opaque type in a group", &faded_group), ("type in a clip group", &clipped), ("type with an effect", &with_effect)] {
        assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "{what} is filled");
    }
}

/// Outline view draws no effects: type whose Transform effect moves it 30 pt right draws its
/// characters filled where the type is, and nothing where the effect moves them.
#[test]
fn outline_view_draws_type_with_effects_where_it_is() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let glyph = outlined_h();
    let interior = deep_inside(&glyph);
    let mut moved = glyph.clone();
    moved.apply_affine(Affine::translate((30.0, 0.0)));
    // Inside the moved H and well away from the H where it is.
    let only_moved: Vec<_> = deep_inside(&moved)
        .into_iter()
        .filter(|p| !interior.contains(p))
        .filter(|&(x, y)| {
            let c = kurbo::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
            [(0.0, 0.0), (3.0, 0.0), (-3.0, 0.0), (0.0, 3.0), (0.0, -3.0)].iter().all(|(dx, dy)| glyph.winding(c + kurbo::Vec2::new(*dx, *dy)) == 0)
        })
        .collect();
    assert!(interior.len() > 50 && only_moved.len() > 50, "{} and {} pixels", interior.len(), only_moved.len());
    let img = outline_view(|d| {
        let mut t = text(d);
        let mut appearance = (*t.appearance).clone();
        appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30}), visible: true });
        t.appearance = appearance.into();
        t
    });
    assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the type is filled where it is");
    assert!(only_moved.iter().all(|&(x, y)| white(img.pixel(x, y))), "nothing is drawn where the effect moves it");
}

/// Outline view draws no effects on the paint of an area-type frame: a frame at x 20 to 60 whose
/// Transform effect moves it 80 points right is drawn where it is.
#[test]
fn outline_view_draws_an_area_type_frame_with_effects_where_it_is() {
    let img = outline_view(|d| {
        let mut t = TextObject::point(Point::new(0.0, 0.0), "", CharStyle::default());
        t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(kurbo::Rect::new(20.0, 20.0, 60.0, 140.0)) };
        let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        paint.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 80}), visible: true });
        t.type_path_paint = Some(Box::new(paint));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    });
    assert!((19..=21).any(|x| img.pixel(x, 80)[0] < 128), "the frame's left edge is drawn at x 20");
    assert!((98..=102).all(|x| white(img.pixel(x, 80))), "nothing is drawn where the effect moves the frame");
}

/// Pixels at least 4 px inside `r`.
fn deep_inside_rect(r: Rect) -> Vec<(u32, u32)> {
    let r = r.inset(-4.0);
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| r.contains(kurbo::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)))
        .collect()
}

/// A group's geometry effect outlines the type in it to reshape it: the type's characters still
/// draw filled, and a path beside it in the group stays hollow.
#[test]
fn outline_view_fills_live_type_that_its_groups_effect_outlines() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    let square = Rect::new(100.0, 10.0, 150.0, 50.0);
    let square_inside = deep_inside_rect(square);
    assert!(interior.len() > 50 && square_inside.len() > 500, "{} and {} pixels", interior.len(), square_inside.len());
    let img = outline_view(|d| {
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), black);
        let t = text(d);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(path), Arc::new(t)]);
        let mut appearance = (*g.appearance).clone();
        appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 0}), visible: true });
        g.appearance = appearance.into();
        g
    });
    assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the type is filled");
    assert!(square_inside.iter().all(|&(x, y)| white(img.pixel(x, y))), "the path is hollow");
}

/// A symbol instance's geometry effect outlines the live type in the symbol's art, shown by the
/// instance and by an instance of a symbol holding it: the characters draw filled.
#[test]
fn outline_view_fills_live_type_in_symbols_that_effects_outline() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    assert!(interior.len() > 50, "the H's stems are wide enough to test: {} pixels", interior.len());
    let instance_of = |d: &mut Document, outer: bool| {
        let t = text(d);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Word".into(), art: Arc::new(t) });
        let mut shown = "Word";
        if outer {
            let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Word".into(), xf: Affine::IDENTITY });
            let art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(art) });
            shown = "Holder";
        }
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: shown.into(), xf: Affine::IDENTITY });
        let mut appearance = (*n.appearance).clone();
        appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 0}), visible: true });
        n.appearance = appearance.into();
        n
    };
    for outer in [false, true] {
        let img = outline_view(|d| instance_of(d, outer));
        assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the type is filled, nested {outer}");
    }
}

/// An inline graphic in live type with an effect that keeps the type live (Gaussian Blur) draws
/// as hollow paths, as it does without the effect; only the characters are filled.
#[test]
fn outline_view_leaves_inline_graphics_of_type_with_effects_hollow() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    // "H" then an inline graphic, a 0.5 em black square: drawn in Preview without the blur to
    // find where the square lands.
    let page = |outline: bool| {
        let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, -10.0, 10.0, 0.0)), black);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let mut t = live_h();
        let style = t.runs[0].style.clone();
        t.runs.push(vectorcraft_doc::text::TextRun::inline(
            vectorcraft_doc::text::InlineArt { scale: 0.5, ..vectorcraft_doc::text::InlineArt::new("S") },
            style,
        ));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        if outline {
            let mut appearance = (*n.appearance).clone();
            appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
            n.appearance = appearance.into();
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        d.resolve_inline_art();
        let opts = RenderOptions { outline, background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &opts)
    };
    let preview = page(false);
    let x_from = interior.iter().map(|p| p.0).max().unwrap_or(SIDE) + 8;
    let square: Vec<(u32, u32)> = (0..SIDE)
        .flat_map(|y| (x_from..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| (x.saturating_sub(4)..=x + 4).all(|xx| xx < SIDE && dark(preview.pixel(xx, y))))
        .filter(|&(x, y)| [y.saturating_sub(4), y + 4].iter().all(|&yy| yy < SIDE && dark(preview.pixel(x, yy))))
        .collect();
    assert!(interior.len() > 50 && square.len() > 100, "{} and {} pixels", interior.len(), square.len());
    let outline = page(true);
    assert!(interior.iter().all(|&(x, y)| dark(outline.pixel(x, y))), "the type is filled");
    assert!(square.iter().all(|&(x, y)| white(outline.pixel(x, y))), "the inline graphic is hollow");
}

/// Type drawn through a projection fills its characters, and those of type in the art of its inline
/// graphic, in Outline view, as it fills live type, and leaves the paths of the graphic hollow.
#[test]
fn outline_view_draws_inline_graphics_of_projected_type_hollow() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    let page = |outline: bool, typed: bool| {
        let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
        let art = if typed {
            text(&mut d)
        } else {
            let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, -10.0, 10.0, 0.0)), black)
        };
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let mut t = live_h();
        let style = t.runs[0].style.clone();
        let graphic = vectorcraft_doc::text::InlineArt { scale: 0.5, ..vectorcraft_doc::text::InlineArt::new("S") };
        t.runs.push(vectorcraft_doc::text::TextRun::inline(graphic, style));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        // The projection keeps every point where it is.
        let mut plane = vectorcraft_doc::PerspectiveAttachment::new("right", 0.0);
        plane.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        n.extras_mut().perspective = Some(Box::new(plane));
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        d.resolve_inline_art();
        let opts = RenderOptions { outline, background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &opts)
    };
    let x_from = interior.iter().map(|p| p.0).max().unwrap_or(SIDE) + 8;
    for typed in [false, true] {
        let preview = page(false, typed);
        let inside = |x: u32, y: u32| x < SIDE && y < SIDE && dark(preview.pixel(x, y));
        // The stems of the graphic's characters are thinner than the square.
        let edge = if typed { 1 } else { 2 };
        let graphic: Vec<(u32, u32)> = (edge..SIDE)
            .flat_map(|y| (x_from..SIDE).map(move |x| (x, y)))
            .filter(|&(x, y)| (x - edge..=x + edge).all(|xx| inside(xx, y)) && (y - edge..=y + edge).all(|yy| inside(x, yy)))
            .collect();
        assert!(interior.len() > 50 && graphic.len() > 20, "{} and {} pixels, typed {typed}", interior.len(), graphic.len());
        let outline = page(true, typed);
        assert!(interior.iter().all(|&(x, y)| dark(outline.pixel(x, y))), "the type is filled, typed {typed}");
        let drawn = if typed { dark } else { white };
        assert!(graphic.iter().all(|&(x, y)| drawn(outline.pixel(x, y))), "typed {typed}");
    }
}

/// An envelope fills its live characters and leaves neighboring paths hollow.
#[test]
fn outline_view_fills_live_type_in_an_envelope() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    let square = Rect::new(100.0, 10.0, 150.0, 50.0);
    let square_inside = deep_inside_rect(square);
    assert!(interior.len() > 50 && square_inside.len() > 500);
    let img = outline_view(|d| {
        let t = text(d);
        let path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        Node::new(
            d.alloc_id(),
            NodeKind::Envelope {
                content: vec![Arc::new(t), Arc::new(path)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        )
    });
    assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the envelope's live type is filled");
    assert!(square_inside.iter().all(|&(x, y)| white(img.pixel(x, y))), "the envelope's path is hollow");
}

/// Live vector color glyphs fill their layers while inline graphics stay hollow.
#[test]
fn outline_view_fills_live_color_glyphs_without_filling_inlines() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).expect("the synthetic COLR font builds"));
    let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(20.0, 130.0), &COLOUR_CHAR.to_string(), style.clone());
    let geom = crate::text_geom::text_geom(&t);
    assert!(!geom.colours.is_empty(), "the glyph has vector color art");
    fn paths(n: &Node, out: &mut BezPath) {
        if let NodeKind::Path { path, .. } = &n.kind {
            out.extend(path.to_bezpath());
        }
        for c in n.children().into_iter().flatten() {
            paths(c, out);
        }
    }
    let mut glyph = BezPath::new();
    for art in geom.colours.iter() {
        paths(art, &mut glyph);
    }
    glyph.apply_affine(t.xf);
    let interior = deep_inside(&glyph);
    assert!(interior.len() > 50, "the color layers have testable interiors");
    t.runs.push(vectorcraft_doc::text::TextRun::inline(vectorcraft_doc::text::InlineArt::new("S"), style));
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    let art = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(Rect::new(0.0, -10.0, 10.0, 0.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let id = n.id;
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    d.resolve_inline_art();
    let NodeKind::Text(t) = &d.node(id).unwrap().kind else { panic!("live type") };
    let geom = crate::text_geom::text_geom(t);
    assert_eq!(geom.inlines.len(), 1);
    let glyph_box = glyph.bounding_box().inset(4.0);
    let square_inside: Vec<_> = deep_inside_rect(t.xf.transform_rect_bbox(geom.inlines[0].bounds))
        .into_iter()
        .filter(|&(x, y)| !glyph_box.contains(kurbo::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)))
        .collect();
    assert!(square_inside.len() > 100, "the inline graphic has a visible interior");
    let preview = Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &RenderOptions { background: Some([255; 4]), ..Default::default() });
    assert!(square_inside.iter().all(|&(x, y)| dark(preview.pixel(x, y))), "the inline graphic draws in Preview");
    let img =
        Renderer::new().render(&d, SIDE, SIDE, Affine::IDENTITY, &RenderOptions { outline: true, background: Some([255; 4]), ..Default::default() });
    assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "live color glyph layers are filled");
    assert!(square_inside.iter().all(|&(x, y)| white(img.pixel(x, y))), "inline graphics remain hollow");
}

/// A COLRv1 glyph's clip box stays hollow while the layers it clips are filled.
#[test]
fn outline_view_leaves_color_glyph_clip_boxes_hollow() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(true).expect("the synthetic COLR font builds"));
    let style = CharStyle { font_family: colr_family(true).into(), size: 100.0, ..Default::default() };
    let t = TextObject::point(Point::new(20.0, 130.0), &COLOUR_CHAR.to_string(), style);
    let geom = crate::text_geom::text_geom(&t);
    fn paths(n: &Node, clips: &mut BezPath, layers: &mut BezPath) {
        if let NodeKind::Path { path, clipping, .. } = &n.kind {
            if *clipping { &mut *clips } else { &mut *layers }.extend(path.to_bezpath());
        }
        for c in n.children().into_iter().flatten() {
            paths(c, clips, layers);
        }
    }
    let (mut clips, mut layers) = (BezPath::new(), BezPath::new());
    for art in geom.colours.iter() {
        paths(art, &mut clips, &mut layers);
    }
    clips.apply_affine(t.xf);
    layers.apply_affine(t.xf);
    let interior = deep_inside(&layers);
    assert!(interior.len() > 50, "the color layers have testable interiors");
    let layer_box = layers.bounding_box().inflate(4.0, 4.0);
    let box_only: Vec<_> =
        deep_inside(&clips).into_iter().filter(|&(x, y)| !layer_box.contains(kurbo::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5))).collect();
    assert!(box_only.len() > 50, "the clip box reaches past the layers");
    let img = outline_view(|d| Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "live color glyph layers are filled");
    assert!(box_only.iter().all(|&(x, y)| white(img.pixel(x, y))), "the clip box stays hollow");
}

/// A COLRv1 glyph's clip box that cuts through its layer clips the filled layer in Outline view:
/// the layer is filled inside the box and draws nothing outside it.
#[test]
fn outline_view_clips_color_glyph_layers_to_their_clip_box() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLR_CLIPPED_FAMILY, colr_clipped_font};
    let _fonts = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_clipped_font().expect("the synthetic COLR font builds"));
    let style = CharStyle { font_family: COLR_CLIPPED_FAMILY.into(), size: 100.0, ..Default::default() };
    let t = TextObject::point(Point::new(20.0, 130.0), &COLOUR_CHAR.to_string(), style);
    let geom = crate::text_geom::text_geom(&t);
    fn paths(n: &Node, clips: &mut BezPath, layers: &mut BezPath) {
        if let NodeKind::Path { path, clipping, .. } = &n.kind {
            if *clipping { &mut *clips } else { &mut *layers }.extend(path.to_bezpath());
        }
        for c in n.children().into_iter().flatten() {
            paths(c, clips, layers);
        }
    }
    let (mut clips, mut layers) = (BezPath::new(), BezPath::new());
    for art in geom.colours.iter() {
        paths(art, &mut clips, &mut layers);
    }
    clips.apply_affine(t.xf);
    layers.apply_affine(t.xf);
    let edge = clips.bounding_box().x1;
    let (inside, outside): (Vec<_>, Vec<_>) = deep_inside(&layers).into_iter().partition(|&(x, _)| f64::from(x) + 0.5 < edge);
    let inside: Vec<_> = inside.into_iter().filter(|&(x, _)| f64::from(x) + 4.5 < edge).collect();
    let outside: Vec<_> = outside.into_iter().filter(|&(x, _)| f64::from(x) - 3.5 > edge).collect();
    assert!(inside.len() > 50 && outside.len() > 50, "the clip box cuts the layer: {} and {} pixels", inside.len(), outside.len());
    let img = outline_view(|d| Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    assert!(inside.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the layer is filled inside its clip box");
    assert!(outside.iter().all(|&(x, y)| white(img.pixel(x, y))), "the layer is clipped outside its clip box");
}

/// Generated art can give live type and type converted to outlines the same id (an Intertwine
/// group's copies give every object id 0): the converted type stays hollow while the live type
/// is filled, with an effect that keeps the type live (Gaussian Blur) and with one that converts
/// it to glyph outlines (Offset Path), on the group in the symbol's art and on the instance.
#[test]
fn outline_view_leaves_outlined_type_hollow_beside_live_type_with_its_id() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let interior = deep_inside(&outlined_h());
    let square = Rect::new(100.0, 10.0, 150.0, 50.0);
    let square_inside = deep_inside_rect(square);
    assert!(interior.len() > 50 && square_inside.len() > 500, "{} and {} pixels", interior.len(), square_inside.len());
    let effects = [("blur.gaussian", serde_json::json!({"radius": 2})), ("path.offsetPath", serde_json::json!({"offset": 0}))];
    for on_instance in [false, true] {
        for (effect, params) in effects.clone() {
            let img = outline_view(|d| {
                let zero = vectorcraft_doc::NodeId(0);
                let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let mut outlined = Node::group(zero, vec![Arc::new(Node::path(zero, craft_geom::shapes::rectangle(square), black))]);
                outlined.extras_mut().type_outlines = true;
                let live = Node::new(zero, NodeKind::Text(Box::new(live_h())));
                let mut art = Node::group(zero, vec![Arc::new(live), Arc::new(outlined)]);
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Copy".into(), xf: Affine::IDENTITY });
                let target = if on_instance { &mut instance } else { &mut art };
                let mut appearance = (*target.appearance).clone();
                appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
                target.appearance = appearance.into();
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copy".into(), art: Arc::new(art) });
                instance
            });
            assert!(interior.iter().all(|&(x, y)| dark(img.pixel(x, y))), "the live type is filled, {effect}, on the instance {on_instance}");
            assert!(
                square_inside.iter().all(|&(x, y)| white(img.pixel(x, y))),
                "the outlined type is hollow, {effect}, on the instance {on_instance}"
            );
        }
    }
}

/// Live type that shares its id with type converted to outlines moves by the random share of its
/// Transform effect that the id gives it, as it does without the converted type: the collision
/// changes how the type is styled, not where it is drawn.
#[test]
fn outline_view_keeps_the_random_move_of_live_type_with_outlined_types_id() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let square = Rect::new(100.0, 10.0, 150.0, 50.0);
    let scene = |d: &mut Document, with_outlined: bool| {
        let zero = vectorcraft_doc::NodeId(0);
        let mut live = Node::new(zero, NodeKind::Text(Box::new(live_h())));
        let mut appearance = (*live.appearance).clone();
        let moves = serde_json::json!({"random": true, "moveH": 60, "objects": true});
        appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: moves, visible: true });
        live.appearance = appearance.into();
        let mut members = vec![Arc::new(live)];
        if with_outlined {
            let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut outlined = Node::group(zero, vec![Arc::new(Node::path(zero, craft_geom::shapes::rectangle(square), black))]);
            outlined.extras_mut().type_outlines = true;
            members.push(Arc::new(outlined));
        }
        let mut art = Node::group(zero, members);
        let mut appearance = (*art.appearance).clone();
        appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
        art.appearance = appearance.into();
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copy".into(), art: Arc::new(art) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Copy".into(), xf: Affine::IDENTITY })
    };
    let alone = outline_view(|d| scene(d, false));
    let beside = outline_view(|d| scene(d, true));
    let below_square = |img: &Rendered| -> Vec<(u32, u32)> {
        (55..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).filter(|&(x, y)| dark(img.pixel(x, y))).collect()
    };
    let filled = below_square(&alone);
    assert!(filled.len() > 500, "{} filled pixels", filled.len());
    assert_eq!(below_square(&beside), filled, "the live type moves as it does without the converted type");
}

/// Type of kind `kind` holding `text` in 100 pt characters, placed by its frame or path alone.
fn typed(d: &mut Document, text: &str, kind: vectorcraft_doc::TextKind) -> Node {
    let mut t = TextObject::point(Point::ZERO, text, CharStyle { size: 100.0, ..Default::default() });
    t.kind = kind;
    t.xf = Affine::IDENTITY;
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
}

/// Outline view draws area type's frame as a hairline, and still fills the characters inside it.
#[test]
fn outline_view_draws_area_type_frames() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let frame = craft_geom::shapes::rectangle(Rect::new(10.5, 10.5, 150.5, 150.5));
    let img = outline_view(|d| typed(d, "H", vectorcraft_doc::TextKind::Area { frame }));
    for (x, y) in [(10, 80), (150, 80), (80, 10), (80, 150)] {
        assert!(dark(img.pixel(x, y)), "the frame at ({x}, {y}): {:?}", img.pixel(x, y));
    }
    assert!(white(img.pixel(145, 145)), "inside the frame, away from the character");
    let filled = (12..149).flat_map(|y| (12..149).map(move |x| (x, y))).filter(|&(x, y)| dark(img.pixel(x, y))).count();
    assert!(filled > 500, "the character stays filled: {filled} dark pixels");
}

/// An unpainted frame uses the same visible-band outline path as ordinary shapes at a deep zoom.
#[test]
fn outline_view_cuts_area_type_frames_to_the_visible_band() {
    let mut d = Document::new(5000.0, 5000.0);
    let zoom = 512.0;
    let frame = craft_geom::shapes::rectangle(Rect::new(10.5 / zoom, 10.5 / zoom, 4000.0, 4000.0));
    let n = typed(&mut d, "", vectorcraft_doc::TextKind::Area { frame });
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let opts = RenderOptions { outline: true, background: Some([255; 4]), ..Default::default() };
    let before = crate::renderer::SHAPES_CUT.with(std::cell::Cell::get);
    let img = Renderer::new().render(&d, SIDE, SIDE, Affine::scale(zoom), &opts);
    assert!(crate::renderer::SHAPES_CUT.with(std::cell::Cell::get) > before);
    assert!(dark(img.pixel(10, 80)));
    assert!(dark(img.pixel(80, 10)));
    assert!(white(img.pixel(80, 80)));
}

/// Area type whose object has effects of its own (a geometry effect, a raster effect) still shows
/// its unpainted frame in Outline view, where the frame is.
#[test]
fn outline_view_draws_the_frame_of_area_type_with_effects() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let frame = craft_geom::shapes::rectangle(Rect::new(10.5, 10.5, 150.5, 150.5));
    for (effect, params) in [("distort.transform", serde_json::json!({"moveH": 30})), ("blur.gaussian", serde_json::json!({"radius": 2}))] {
        let img = outline_view(|d| {
            let mut n = typed(d, "H", vectorcraft_doc::TextKind::Area { frame: frame.clone() });
            n.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
            n
        });
        for (x, y) in [(10, 80), (150, 80), (80, 10), (80, 150)] {
            assert!(dark(img.pixel(x, y)), "{effect}: the frame at ({x}, {y}): {:?}", img.pixel(x, y));
        }
        assert!(white(img.pixel(145, 145)), "{effect}: inside the frame, away from the character");
    }
}

/// A frame with a stroke of its own draws in Outline view once, as a stroked rectangle does: its
/// edge on a pixel boundary covers the two pixels beside it as lightly as the rectangle's edge.
#[test]
fn outline_view_draws_a_painted_type_frame_once() {
    let rect = Rect::new(30.0, 30.0, 130.0, 130.0);
    let frame = craft_geom::shapes::rectangle(rect);
    let painted = outline_view(|d| {
        let mut n = typed(d, "", vectorcraft_doc::TextKind::Area { frame: frame.clone() });
        if let NodeKind::Text(t) = &mut n.kind {
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0)));
        }
        n
    });
    let path = outline_view(|d| {
        let id = d.alloc_id();
        Node::path(id, frame.clone(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    });
    for x in [29, 30] {
        let (p, r) = (painted.pixel(x, 80)[0], path.pixel(x, 80)[0]);
        assert!(r > 64 && r < 224, "the rectangle's edge covers x = {x} in part: {r}");
        assert!(p.abs_diff(r) <= 8, "the frame at x = {x} draws as the rectangle does: {p} against {r}");
    }
}

/// Outline view draws type on a path's path as a hairline.
#[test]
fn outline_view_draws_type_on_a_paths_path() {
    let line = kurbo::Line::new((10.0, 80.5), (150.0, 80.5)).to_path(0.1);
    let path = vectorcraft_doc::TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    let img = outline_view(|d| typed(d, "", path));
    for x in [20, 80, 140] {
        assert!(dark(img.pixel(x, 80)), "the path at x = {x}: {:?}", img.pixel(x, 80));
    }
    assert!(white(img.pixel(80, 40)), "off the path");
}

/// A frame reaching past what the rasterizer takes is left undrawn in Outline view, as a path of
/// the same shape is.
#[test]
fn outline_view_leaves_a_frame_out_of_the_rasterizers_range_undrawn() {
    let frame = craft_geom::shapes::rectangle(Rect::new(10.5, 10.5, 1e11, 1e11));
    let img = outline_view(|d| typed(d, "", vectorcraft_doc::TextKind::Area { frame: frame.clone() }));
    let path = outline_view(|d| {
        let id = d.alloc_id();
        Node::path(id, frame.clone(), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    });
    let marked = |img: &Rendered| (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).filter(|&(x, y)| !white(img.pixel(x, y))).count();
    assert_eq!(marked(&path), 0, "the path of the same shape is undrawn");
    assert_eq!(marked(&img), 0, "the frame is undrawn");
}

/// Point type has neither a frame nor a path, so Outline view draws no box for it.
#[test]
fn outline_view_draws_no_box_for_point_type() {
    let img = outline_view(|d| typed(d, "", vectorcraft_doc::TextKind::Point));
    let marked = (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))).filter(|&(x, y)| !white(img.pixel(x, y))).count();
    assert_eq!(marked, 0, "a blank page");
}

/// Generated glyph art, two filled layers in a clip group, in Outline view: the clipping path sits
/// at `index` among them, with or without its mark, and clips to nothing unless `usable`.
fn generated_glyph_clip(index: usize, marked: bool, usable: bool) -> Rendered {
    let mut d = Document::new(100.0, 100.0);
    let crop = craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0));
    let mut mask = Node::path(d.alloc_id(), crop.clone(), Appearance::default());
    if !usable {
        let source = Node::path(d.alloc_id(), crop, Appearance::default_art());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "crop".into(), art: Arc::new(source) });
        mask.kind = NodeKind::SymbolInstance { symbol: "crop".into(), xf: Affine::IDENTITY };
    }
    mask.set_clipping_path(marked);
    let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(30.0, 30.0, 90.0, 90.0)), Appearance::default_art());
    let outside = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(70.0, 70.0, 80.0, 80.0)), Appearance::default_art());
    let mut children = vec![Arc::new(art), Arc::new(outside)];
    children.insert(index, Arc::new(mask));
    let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    d.insert(d.default_layer(), 0, group).unwrap();
    let mut renderer = Renderer::new();
    // Generated glyph art uses filled layers with a hollow clipping outline.
    renderer.outline_type = true;
    renderer.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { outline: true, background: Some([255; 4]), ..Default::default() })
}

fn assert_blank_generated_glyph(img: &Rendered) {
    assert!(!img.pixels.is_empty(), "the renderer must produce an image");
    let marked = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).find(|&(x, y)| !white(img.pixel(x, y)));
    assert_eq!(marked, None, "the glyph clip must hide all art");
}

#[test]
fn generated_glyph_clips_follow_mask_identity_in_outline_view() {
    for (index, marked) in [(0, false), (0, true), (1, true), (2, true)] {
        let img = generated_glyph_clip(index, marked, true);
        assert!(dark(img.pixel(40, 40)), "the glyph layer fills inside its mask");
        assert!(white(img.pixel(80, 30)), "the art outline outside the mask stays hidden");
        assert!(white(img.pixel(75, 75)), "a glyph layer wholly outside the mask stays hidden");
    }
}

#[test]
fn generated_glyph_clips_hide_layers_without_a_clipping_outline() {
    for (index, marked) in [(0, false), (0, true), (1, true), (2, true)] {
        assert_blank_generated_glyph(&generated_glyph_clip(index, marked, false));
    }
    let mut d = Document::new(100.0, 100.0);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![], clip: true });
    d.insert(d.default_layer(), 0, group).unwrap();
    let mut renderer = Renderer::new();
    renderer.outline_type = true;
    let img = renderer.render(&d, 100, 100, Affine::IDENTITY, &RenderOptions { outline: true, background: Some([255; 4]), ..Default::default() });
    assert_blank_generated_glyph(&img);
}
