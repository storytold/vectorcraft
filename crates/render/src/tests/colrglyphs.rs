//! COLR colour glyphs: drawn as their layers (or, for paints documents have no form for, their
//! image), which the type's fill doesn't paint, except in the layers in the foreground colour.

use craft_geom::Point;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLR_SWEEP_CHAR, colr_family, colr_font};

use crate::*;

/// 100 pt `text` in the COLR test font (v1 or v0), filled magenta, its baseline at (20, 120)
/// turned by `turn` about there, on a white 160×160 page.
fn render(v1: bool, text: char, turn: f64, opts: RenderOptions) -> Rendered {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(v1).unwrap());
    let mut d = Document::new(160.0, 160.0);
    let st = CharStyle { font_family: colr_family(v1).into(), size: 100.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 1.0)), ..Default::default() };
    let mut t = TextObject::point(Point::new(20.0, 120.0), &text.to_string(), st);
    t.xf = Affine::rotate_about(turn, (20.0, 120.0)) * t.xf;
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    Renderer::new().render(&d, 160, 160, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..opts })
}

/// The box of the pixels `like` says yes to.
fn ink(img: &Rendered, like: impl Fn([u8; 4]) -> bool) -> Option<(u32, u32, u32, u32)> {
    let mut b: Option<(u32, u32, u32, u32)> = None;
    for y in 0..img.height {
        for x in 0..img.width {
            if like(img.pixel(x, y)) {
                b = Some(b.map_or((x, y, x, y), |(x0, y0, x1, y1)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y))));
            }
        }
    }
    b
}

fn magenta(p: [u8; 4]) -> bool {
    p[0] > 200 && p[2] > 200 && p[1] < 60
}

#[test]
fn colr_layers_draw_their_colours_not_the_fill() {
    let img = render(true, COLOUR_CHAR, 0.0, RenderOptions::default());
    // The `O` with its linear gradient red → blue from x 0 to 500 units (20 to 70 pt).
    let reddish = ink(&img, |p| p[0] > 180 && p[2] < 90 && p[1] < 60).expect("red at the gradient's start");
    let bluish = ink(&img, |p| p[2] > 180 && p[0] < 90 && p[1] < 60).expect("blue at its end");
    assert!(reddish.0 < bluish.0, "red left of blue: {reddish:?} {bluish:?}");
    assert!(ink(&img, magenta).is_none(), "the fill doesn't paint the glyph");
}

#[test]
fn colr_glyphs_knock_out_after_an_overprinting_run_on_a_plate() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut d = Document::new(200.0, 160.0);
    d.brush_plate = Some(vectorcraft_doc::BrushPlate::new(|_| {}, None));
    let black = Paint::solid(Color::BLACK);
    let background = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 160.0)),
        vectorcraft_doc::Appearance::basic(black.clone(), Paint::None, 0.0),
    );
    d.insert(d.default_layer(), 0, background).unwrap();
    let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: black, ..Default::default() };
    let mut t = TextObject::point(Point::new(20.0, 120.0), "A", style.clone());
    t.runs[0].style.overprint_fill = true;
    t.runs.push(vectorcraft_doc::TextRun::new(COLOUR_CHAR.to_string(), style));
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(d.default_layer(), 1, n).unwrap();
    let img = Renderer::new().render(&d, 200, 160, Affine::IDENTITY, &RenderOptions::default());
    assert!(ink(&img, |p| p[0] > 180 && p[1] < 60).is_some(), "the color glyph is visible over black ink");
}

#[test]
fn separations_preview_converts_colr_palette_colors() {
    let proof = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), color_single_plate: true, ..Default::default() };
    let img = render(true, COLOUR_CHAR, 0.0, opts);
    assert!(ink(&img, |p| p[0].saturating_sub(p[1]) > 40 && p[0].saturating_sub(p[2]) > 40).is_none(), "original red is absent on Cyan");
    assert!(ink(&img, |p| p[1].saturating_sub(p[0]) > 30 && p[2].saturating_sub(p[0]) > 30).is_some(), "the glyph contains Cyan coverage");
}

#[test]
fn separations_preview_keeps_colr_inks_with_a_raster_effect_on_the_types_own_fill() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut doc = Document::new(160.0, 160.0);
    let gold = Color::cmyk(0.0, 0.6, 1.0, 0.0);
    doc.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let fill = Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 };
    let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, fill, ..Default::default() };
    let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
    let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    let id = node.id;
    doc.insert(doc.default_layer(), 0, node).unwrap();
    let draw = |d: &Document, plate: &str| {
        let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
        let opts = RenderOptions { proof: Some(proof), color_single_plate: true, background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(d, 160, 160, Affine::IDENTITY, &opts)
    };
    let plain = doc.clone();
    let node = doc.node_mut(id).unwrap();
    let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)));
    fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
    node.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
    node.appearance.set_contents_at(1);

    let red = |[r, g, b, _]: [u8; 4]| r > g.saturating_add(40) && r > b.saturating_add(40);
    assert!(ink(&draw(&plain, "Cyan"), red).is_none());
    assert!(ink(&draw(&doc, "Cyan"), red).is_none(), "the red palette layer must separate on Cyan");
    let gold = |[r, _, b, _]: [u8; 4]| r > b.saturating_add(30);
    let live = ink(&draw(&plain, "Gold"), gold).expect("live type prints the spot foreground");
    let outlined = ink(&draw(&doc, "Gold"), gold).expect("outlined type prints the spot foreground");
    let edges = [live.0.abs_diff(outlined.0), live.1.abs_diff(outlined.1), live.2.abs_diff(outlined.2), live.3.abs_diff(outlined.3)];
    assert!(edges.iter().copied().max().unwrap() <= 1, "the same spot foreground prints: {live:?} and {outlined:?}");
}

/// A page with an instance of a symbol, and its id. The symbol's art is a color glyph whose foreground is the spot
/// ink "Gold". Add the font with [`colr_font`] first.
fn gold_glyph_instance() -> (Document, NodeId) {
    let mut doc = Document::new(160.0, 160.0);
    let color = Color::cmyk(0.0, 0.6, 1.0, 0.0);
    doc.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: Paint::solid(color), global: true, spot: true });
    let foreground = Paint::Solid { color, swatch: Some("Gold".into()), tint: 1.0 };
    let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: foreground, ..Default::default() };
    let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Gold glyph".into(), art: Arc::new(text), dynamic: false });
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Gold glyph".into(), xf: Affine::IDENTITY });
    let id = instance.id;
    doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
    (doc, id)
}

/// Does `doc` print ink on the plate "Gold"?
fn prints_gold(doc: &Document) -> bool {
    let proof = proof::ProofSetup { separations: Some(vec!["Gold".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), color_single_plate: true, background: Some([255; 4]), ..Default::default() };
    let image = Renderer::new().render(doc, 160, 160, Affine::IDENTITY, &opts);
    ink(&image, |[r, _, b, _]| r.saturating_sub(b) > 30).is_some()
}

#[test]
fn separations_preview_keeps_the_spot_foreground_in_a_color_glyph_symbol() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    assert!(prints_gold(&gold_glyph_instance().0), "the symbol's foreground prints on Gold");
}

/// The fill of an instance stains the foreground of a color glyph in its symbol, also when the fill has an adjustment.
/// The spot ink of the foreground then does not print.
#[test]
fn separations_preview_stains_the_foreground_of_a_color_glyph_with_an_adjusted_fill() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let hue = vectorcraft_doc::Effect { id: "adjust.hueSaturation".into(), params: serde_json::json!({"hue": 120}), visible: true };
    for (what, effects) in [("a red fill", vec![]), ("an adjusted red fill", vec![hue])] {
        let (mut doc, id) = gold_glyph_instance();
        let look = &mut doc.node_mut(id).unwrap().appearance;
        look.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        look.fill_mut().unwrap().effects = effects;
        assert!(!prints_gold(&doc), "{what}");
    }
}

/// The foreground of a color glyph in brush art is separated once: solid black ink stays solid on the
/// Black plate.
#[test]
fn separations_preview_keeps_the_black_foreground_of_a_color_glyph_in_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::Appearance;

    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut doc = Document::new(160.0, 160.0);
    let style =
        CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
    let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    // An unpainted square gives the brush art its size.
    let square = craft_geom::shapes::rectangle(Rect::new(20.0, 40.0, 100.0, 120.0));
    let size = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::None, Paint::None, 0.0));
    let art = Node::group(doc.alloc_id(), vec![Arc::new(size), Arc::new(text)]);
    vectorcraft_brush::store(&mut doc, &[Brush { name: "Glyphs".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let line = craft_geom::shapes::line((20.0, 80.0).into(), (110.0, 80.0).into());
    let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    line.appearance.stroke_mut().unwrap().brush = Some("Glyphs".into());
    doc.insert(doc.default_layer(), 0, line).unwrap();
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), background: Some([255; 4]), ..Default::default() };
    let image = Renderer::new().render(&doc, 160, 160, Affine::IDENTITY, &opts);
    assert!(ink(&image, |p| p[0] < 5).is_some(), "the foreground is solid black ink");
}

#[test]
fn separations_preview_keeps_the_fill_override_of_a_color_glyph_in_brush_art() {
    check_brush_glyph_fill_override(false);
}

#[test]
fn separations_preview_uses_the_brush_glyph_override_when_the_page_instance_has_the_same_id() {
    check_brush_glyph_fill_override(true);
}

fn check_brush_glyph_fill_override(page_instance: bool) {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{Appearance, Symbol, SymbolOverride};

    // In the fixture, magenta marks the foreground layer, an I over the palette's red O.
    let reference = render(false, COLOUR_CHAR, 0.0, RenderOptions::default());
    let (x0, y0, x1, y1) = ink(&reference, magenta).unwrap();
    let (x, y) = ((x0 + x1) / 2, (y0 + y1) / 2);
    assert_eq!(reference.pixel(x, y), [255, 0, 255, 255]);

    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut doc = Document::new(320.0, 160.0);
    let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let text = TextObject::point(Point::new(-40.0, 40.0), &COLOUR_CHAR.to_string(), style);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    doc.symbols.push(Symbol { name: "Glyph".into(), art: Arc::new(text), dynamic: true });
    let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Glyph".into(), xf: Affine::translate((60.0, 80.0)) });
    instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), ..Default::default() });
    if page_instance {
        let mut page = instance.clone();
        page.transform(Affine::translate((160.0, 0.0)), vectorcraft_doc::Scaling::default());
        page.extras_mut().symbol_overrides[0].fill = Some(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
        doc.insert(doc.default_layer(), 0, page).unwrap();
    }
    // The unpainted square centers the single scatter copy at (60, 80), matching the reference baseline.
    let square = craft_geom::shapes::rectangle(Rect::new(20.0, 40.0, 100.0, 120.0));
    let size = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::None, Paint::None, 0.0));
    let art = Node::group(doc.alloc_id(), vec![Arc::new(size), Arc::new(instance)]);
    vectorcraft_brush::store(&mut doc, &[Brush { name: "Glyphs".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let line = craft_geom::shapes::line((20.0, 80.0).into(), (110.0, 80.0).into());
    let mut line = Node::path(doc.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
    line.appearance.stroke_mut().unwrap().brush = Some("Glyphs".into());
    doc.insert(doc.default_layer(), 0, line).unwrap();

    // A solo plate renders 100% ink as black and 0% ink as white.
    let render_plate = |plate: &str| {
        let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
        let opts = RenderOptions { proof: Some(proof), background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(&doc, 320, 160, Affine::IDENTITY, &opts)
    };
    assert!(render_plate("Cyan").pixel(x, y)[0] < 5, "the foreground prints solid Cyan");
    assert!(render_plate("Black").pixel(x, y)[0] > 250, "the foreground has no Black ink");
    if page_instance {
        let magenta = render_plate("Magenta");
        assert!(magenta.pixel(x, y)[0] > 250, "the brush foreground has no Magenta ink");
        assert!(magenta.pixel(x + 160, y)[0] < 5, "the page foreground prints solid Magenta");
    }
}

/// The foreground of a color glyph beside a 3D object is separated once in a blend's step, whose art
/// the document does not hold.
#[test]
fn separations_preview_keeps_the_black_foreground_of_a_color_glyph_beside_3d_art_in_a_blend_step() {
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Effect, Scaling};

    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut doc = Document::new(160.0, 160.0);
    let style =
        CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
    let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    let square = craft_geom::shapes::rectangle(Rect::new(125.0, 20.0, 145.0, 40.0));
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let mut solid = Node::path(doc.alloc_id(), square, Appearance::basic(yellow, Paint::None, 0.0));
    let params = serde_json::json!({"depth": 2});
    solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params, visible: true });
    let group = Node::group(doc.alloc_id(), vec![Arc::new(solid), Arc::new(text)]);
    // The keys are outside the image, one on each side, and the step is where `group` is.
    let keys = [-300.0, 300.0].map(|x| {
        let mut key = group.clone();
        key.transform(Affine::translate((x, 0.0)), Scaling::default());
        Arc::new(key)
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
    doc.insert(doc.default_layer(), 0, blend).unwrap();
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), background: Some([255; 4]), ..Default::default() };
    let image = Renderer::new().render(&doc, 160, 160, Affine::IDENTITY, &opts);
    let glyph = ink(&image, |p| p[0] < 5).expect("the foreground is solid black ink");
    assert!(glyph.0 < 100, "it is in the glyph: {glyph:?}");
}

#[test]
fn the_foreground_layer_takes_the_fill() {
    let img = render(false, COLOUR_CHAR, 0.0, RenderOptions::default());
    assert!(ink(&img, magenta).is_some(), "the `I` layer is in the foreground colour");
    assert!(ink(&img, |p| p == [255, 0, 0, 255]).is_some(), "the `O` layer in red");
}

#[test]
fn turned_type_turns_its_colour_layers() {
    let size = |turn| {
        let (x0, y0, x1, y1) = ink(&render(false, COLOUR_CHAR, turn, RenderOptions::default()), magenta).unwrap();
        (x1 - x0, y1 - y0)
    };
    let (w, h) = size(0.0);
    assert!(h > w * 3, "the `I` stands: {w}×{h}");
    let (w, h) = size(std::f64::consts::FRAC_PI_2);
    assert!(w > h * 3, "turned, it lies: {w}×{h}");
}

#[test]
fn outline_mode_shows_the_layers_outlines() {
    let filled = render(false, COLOUR_CHAR, 0.0, RenderOptions::default());
    let outlined = render(false, COLOUR_CHAR, 0.0, RenderOptions { outline: true, ..Default::default() });
    let (x0, y0, x1, y1) = ink(&filled, |p| p == [255, 0, 0, 255]).unwrap();
    let dark = |p: [u8; 4]| p[0] < 128 && p[1] < 128 && p[2] < 128;
    assert!(ink(&outlined, |p| p == [255, 0, 0, 255]).is_none(), "no colours in outline mode");
    let (ox0, oy0, ox1, oy1) = ink(&outlined, dark).expect("the outlines show");
    assert!(ox0 <= x0 + 2 && oy0 <= y0 + 2 && ox1 + 2 >= x1 && oy1 + 2 >= y1, "around the layers: {:?} {:?}", (ox0, oy0, ox1, oy1), (x0, y0, x1, y1));
}

#[test]
fn a_sweep_glyph_draws_its_image() {
    let img = render(true, COLR_SWEEP_CHAR, 0.0, RenderOptions::default());
    assert!(ink(&img, |p| p[0] > 180 && p[1] < 60 && p[2] < 120).is_some(), "red where the sweep starts");
    assert!(ink(&img, magenta).is_none());
}

/// Type with a geometry effect is drawn reshaped as its outlines: its colour glyphs go with them,
/// as their art (here moved 40 pt by a Transform effect).
#[test]
fn colour_glyphs_go_with_type_that_a_geometry_effect_reshapes() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut d = Document::new(160.0, 160.0);
    let st = CharStyle { font_family: colr_family(false).into(), size: 100.0, ..Default::default() };
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), st))));
    let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 40}), visible: true };
    let mut appearance = (*n.appearance).clone();
    appearance.effects.push(moved);
    n.appearance = appearance.into();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let img = Renderer::new().render(&d, 160, 160, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() });
    let red = ink(&img, |p| p == [255, 0, 0, 255]).expect("the `O` layer, in red");
    assert!(red.0 >= 58, "moved right with the type: {red:?}");
}

/// Type's outlines stack as the canvas paints type: a run's colour glyphs under its fill, so a
/// plain character set over a colour one stays on top.
#[test]
fn outlined_colour_glyphs_stay_under_their_runs_fill() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let mut d = Document::new(160.0, 160.0);
    let st = CharStyle { font_family: colr_family(false).into(), size: 100.0, ..Default::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 120.0), &format!("{COLOUR_CHAR}F"), st))));
    let outlined = vectorcraft_effects::outline_text(&n).unwrap();
    let kinds: Vec<bool> = outlined.children().unwrap().iter().map(|c| matches!(c.kind, NodeKind::Group { .. })).collect();
    assert_eq!(kinds, [true, false], "the colour glyph's group, then the run's path");
}

#[test]
fn solo_plate_color_glyphs_keep_dynamic_instance_paints() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    for overridden in [false, true] {
        let mut doc = Document::new(160.0, 160.0);
        let color = Color::cmyk(0.0, 0.6, 1.0, 0.0);
        doc.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: Paint::solid(color), global: true, spot: true });
        let foreground = Paint::Solid { color, swatch: Some("Gold".into()), tint: 1.0 };
        let style = CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: foreground, ..Default::default() };
        let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Glyph".into(), art: Arc::new(text), dynamic: true });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Glyph".into(), xf: Affine::IDENTITY });
        if overridden {
            instance
                .extras_mut()
                .symbol_overrides
                .push(SymbolOverride { fill: Some(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))), ..Default::default() });
        }
        doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
        let mut renderer = Renderer::new();
        for plate in ["Gold", "Cyan", "Gold"] {
            let proof = proof::ProofSetup { separations: Some(vec![plate.into()]), ..Default::default() };
            let opts = RenderOptions { proof: Some(proof), color_single_plate: true, background: Some([255; 4]), ..Default::default() };
            let image = renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts);
            // This font's palette layer is red. Only the foreground layer carries Cyan or Gold.
            let marked = ink(&image, |p| p[..3].iter().any(|c| *c < 220)).is_some();
            assert_eq!(marked, if overridden { plate == "Cyan" } else { plate == "Gold" }, "override {overridden}, plate {plate}");
        }
    }
}

#[test]
fn solo_plate_colr_foregrounds_keep_live_adjustments() {
    let _adding = crate::tests_fontchange::adding_fonts();
    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    for scope in ["text", "group", "symbol", "missing-symbol"] {
        let mut doc = Document::new(160.0, 160.0);
        let style =
            CharStyle { font_family: colr_family(false).into(), size: 100.0, fill: Paint::solid(Color::rgb(0.0, 1.0, 1.0)), ..Default::default() };
        let text = TextObject::point(Point::new(20.0, 120.0), &COLOUR_CHAR.to_string(), style);
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let mut node = match scope {
            "group" => Node::group(doc.alloc_id(), vec![Arc::new(node)]),
            "symbol" | "missing-symbol" => {
                if scope == "symbol" {
                    doc.symbols.push(vectorcraft_doc::Symbol { name: "Adjusted".into(), art: Arc::new(node), dynamic: true });
                }
                Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Adjusted".into(), xf: Affine::IDENTITY })
            }
            _ => node,
        };
        node.appearance.effects.push(vectorcraft_doc::Effect { id: "addon.color.invert".into(), params: serde_json::json!({}), visible: true });
        let id = node.id;
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let proof = proof::ProofSetup { separations: Some(vec!["Cyan".into()]), ..Default::default() };
        let opts = RenderOptions { proof: Some(proof), color_single_plate: true, background: Some([255; 4]), ..Default::default() };
        let mut renderer = Renderer::new();
        let adjusted = renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts);
        doc.node_mut(id).unwrap().appearance.effects[0].visible = false;
        let plain = renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts);
        // Plain palette red has no Cyan. Sample the solid foreground, since a group
        // adjustment can also invert the palette art underneath it.
        let darkest = plain.pixels.as_chunks::<4>().0.iter().map(|p| p[0]).min().unwrap_or(255);
        let foreground: Vec<usize> = plain
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[0] == darkest && p[1].saturating_sub(p[0]) > 30 && p[2].saturating_sub(p[0]) > 30)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(foreground.is_empty(), scope == "missing-symbol", "available foreground art prints: {scope}");
        assert!(foreground.iter().all(|i| adjusted.pixels[i * 4] > 200), "the inverted red foreground has no Cyan: {scope}");
        doc.node_mut(id).unwrap().appearance.effects[0].visible = true;
        assert_eq!(
            renderer.render(&doc, 160, 160, Affine::IDENTITY, &opts).pixels,
            adjusted.pixels,
            "restoring the effect invalidates cached foregrounds"
        );
    }
}
