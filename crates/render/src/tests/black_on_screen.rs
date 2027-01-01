//! Previews that stand for what the canvas shows follow Preferences › Appearance of Black › On Screen
//! ([`crate::rich_black_on_screen`]).

use vectorcraft_doc::process_setting::Setter;
use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, PatternDef, cmyk::Inks};

use super::*;

const PAGE: Rect = Rect::new(0.0, 0.0, 40.0, 40.0);

/// A 40 × 40 pt page in `mode` that pure CMYK black covers, with the same black in the tile of pattern "Black".
fn black_page(mode: ColorMode) -> Document {
    let mut d = Document::new_with_mode(40.0, 40.0, mode);
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let [tile, art] = [(); 2].map(|()| rect_node(&mut d, PAGE, black.clone(), Paint::None, 0.0));
    let mut def = PatternDef::new("Black", vec![Arc::new(tile)]);
    def.tile = PAGE;
    d.patterns.push(def);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, art).unwrap();
    d
}

/// Every preview the renderer draws by itself, and the options that the other ones take, show pure CMYK black as a
/// canvas with the same setting does, and follow a change of it.
#[test]
fn previews_show_pure_black_as_the_canvas_does() {
    if !in_own_process("tests::black_on_screen::previews_show_pure_black_as_the_canvas_does") {
        return;
    }
    assert!(rich_black_on_screen(), "the setting starts as the preference does by default");
    let dark = Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgb().map(|v| (v * 255.0).round() as u8);
    assert_ne!(dark, [0; 3], "the profile shows the black as a dark gray");
    let setter = Setter::unique();
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let d = black_page(mode);
        let art = &d.layers[0].children().unwrap()[0];
        for rich in [true, false, true] {
            set_rich_black_on_screen_by(rich, setter);
            let opts = RenderOptions { background: Some([255; 4]), rich_black: rich, ..Default::default() };
            let canvas = Renderer::new().render(&d, 40, 40, Affine::IDENTITY, &opts).pixel(20, 20);
            let want = if rich { [0; 3] } else { dark };
            let off = canvas.into_iter().zip(want).map(|(shown, want)| shown.abs_diff(want)).max();
            assert!(off <= Some(1), "{mode:?}, rich {rich}: the canvas shows {canvas:?}");
            let object = Renderer::new().render_node_thumbnail_with(&d, art, 40, Some([255; 4]), &RenderOptions::for_preview());
            let previews = [
                ("a region", Renderer::new().render_region_with(&d, PAGE, 1.0, &RenderOptions::for_region_preview(true))),
                ("an object", object.unwrap()),
                ("a pattern swatch", render_pattern_swatch(&d, "Black", 40).unwrap()),
                ("the picture of a file", encode::first_artboard(&d, 40).unwrap()),
            ];
            for (what, preview) in previews {
                assert_eq!(preview.pixel(20, 20), canvas, "{what}, {mode:?}, rich {rich}");
            }
        }
    }
}

/// A CMYK pattern swatch shows rich black for vector art and the ink color for a CMYK image.
#[test]
fn a_cmyk_pattern_swatch_shows_rich_black_only_for_vector_art() {
    if !in_own_process("tests::black_on_screen::a_cmyk_pattern_swatch_shows_rich_black_only_for_vector_art") {
        return;
    }
    let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);
    let vector = rect_node(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
    let inks = Inks::new(20, 20, [0, 0, 0, 255].repeat(400)).unwrap();
    d.images.insert("Black".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "Black".into(),
            width: 20,
            height: 20,
            xf: Affine::translate((20.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let mut def = PatternDef::new("Black", vec![Arc::new(vector), Arc::new(image)]);
    def.tile = Rect::new(0.0, 0.0, 40.0, 20.0);
    d.patterns.push(def);
    let [r, g, b] = crate::ink::display_inks([0.0, 0.0, 0.0, 1.0]).map(|v| (v * 255.0).round() as u8);
    let ink = [r, g, b, 255];
    let setter = Setter::unique();
    for (rich, vector) in [(false, ink), (true, [0, 0, 0, 255])] {
        set_rich_black_on_screen_by(rich, setter);
        let swatch = render_pattern_swatch(&d, "Black", 40).unwrap();
        assert_eq!([swatch.pixel(10, 20), swatch.pixel(30, 20)], [vector, ink], "rich {rich}");
    }
}

/// The preview of a region shows other colors as [`Renderer::render_region`] does, and leaves template layers out too.
#[test]
fn a_region_preview_leaves_template_layers_out() {
    let mut d = Document::new(40.0, 40.0);
    let red = rect_node(&mut d, Rect::new(0.0, 0.0, 20.0, 40.0), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, red).unwrap();
    let drawn = |d: &Document, white| Renderer::new().render_region_with(d, PAGE, 1.0, &RenderOptions::for_region_preview(white));
    for (white, paper) in [(false, [0; 4]), (true, [255; 4])] {
        let shown = drawn(&d, white);
        assert_eq!([shown.pixel(10, 20), shown.pixel(30, 20)], [[255, 0, 0, 255], paper]);
        assert!(shown.pixels == Renderer::new().render_region(&d, PAGE, 1.0, white).pixels, "white {white}");
    }
    let NodeKind::Layer { template, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("a layer") };
    *template = true;
    assert_eq!(drawn(&d, false).pixel(10, 20), [0; 4]);
}

/// The art of a placed file shows pure CMYK black as its caller asks.
#[test]
fn a_placed_files_art_shows_pure_black_as_asked() {
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        let d = black_page(mode);
        let art = &d.layers[0].children().unwrap()[0];
        let [accurate, rich] = [false, true].map(|rich| {
            let drawn = crate::placed_document::render_inside(&mut Renderer::new(), &d, art, 40, 40, Affine::IDENTITY, rich);
            drawn.unwrap().pixel(20, 20)
        });
        assert_eq!(rich, [0, 0, 0, 255], "{mode:?}");
        assert!(accurate[0] > 0 && accurate[3] == 255, "{mode:?}: {accurate:?}");
    }
}
