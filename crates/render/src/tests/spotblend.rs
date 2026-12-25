//! Blending modes on the spot plates of Separations Preview: Difference, Exclusion and the modes
//! that are not separable blend as Normal there, as print separations make the plates.

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::{Appearance, ColorMode, Document, Effect, Node, NodeId};

use crate::{Arc, RenderOptions, Renderer, proof};

/// A 100 × 100 CMYK document filled with 100% cyan, with the spot swatches "Red Ink" and "Blue Ink"
/// and `art` over the cyan.
fn over_cyan(art: Node) -> (Document, NodeId) {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    for (name, color) in [("Red Ink", Color::cmyk(0.0, 1.0, 1.0, 0.0)), ("Blue Ink", Color::cmyk(1.0, 1.0, 0.0, 0.0))] {
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
    }
    let layer = d.layers[0].id;
    let mut cyan = square(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    cyan.id = d.alloc_id();
    d.insert(Some(layer), 0, cyan).unwrap();
    let mut art = art;
    art.id = d.alloc_id();
    let id = art.id;
    d.insert(Some(layer), usize::MAX, art).unwrap();
    (d, id)
}

/// A square that covers the page.
fn square(fill: Paint) -> Node {
    Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
}

fn yellow() -> Paint {
    Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))
}

/// The preview of `plates`.
fn plates(plates: &[&str]) -> RenderOptions {
    let separations = Some(plates.iter().map(|p| (*p).to_string()).collect());
    RenderOptions { background: Some([255; 4]), proof: Some(proof::ProofSetup { separations, ..Default::default() }), ..Default::default() }
}

/// The ink of `plate` in the middle of `d`, in percent.
fn ink(d: &Document, plate: &str) -> f64 {
    proof::sample_plate(&mut Renderer::new(), d, &proof::ProofSetup::default(), plate, Point::new(50.0, 50.0)).unwrap()
}

/// #15089: neither the cyan nor the yellow has any of the spot inks.
#[test]
fn an_unused_spot_plate_stays_empty_under_difference_and_exclusion() {
    for mode in [BlendMode::Difference, BlendMode::Exclusion] {
        let mut art = square(yellow());
        art.blend = mode;
        let (d, _) = over_cyan(art);
        assert_eq!(ink(&d, "Red Ink"), 0.0, "{mode:?}");
        // Both spot plates together.
        let shown = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &plates(&["Red Ink", "Blue Ink"]));
        let shown = shown.pixel(50, 50);
        assert!(shown.iter().min() > Some(&250), "{mode:?}: {shown:?}");
    }
}

#[test]
fn a_spot_plate_stays_empty_under_a_fill_or_a_shadow_in_difference() {
    let mut filled = square(yellow());
    filled.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
    assert_eq!(ink(&over_cyan(filled).0, "Red Ink"), 0.0, "a fill");

    // The object lies left of the page, and its shadow on the page.
    let bar = shapes::rectangle(Rect::new(-200.0, 0.0, -100.0, 100.0));
    let mut casting = Node::path(NodeId(900), bar, Appearance::basic(yellow(), Paint::None, 0.0));
    let params = serde_json::json!({"x": 200, "y": 0, "blur": 0, "opacity": 100, "mode": "difference", "color": "#ffffff"});
    casting.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    assert_eq!(ink(&over_cyan(casting).0, "Red Ink"), 0.0, "a shadow");
}

/// As Normal, art without the ink knocks out the ink below it; Multiply leaves it.
#[test]
fn art_in_difference_knocks_out_the_spot_ink_below_it() {
    for (mode, want) in [(BlendMode::Difference, 0.0), (BlendMode::Multiply, 100.0)] {
        let spot = square(Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0), swatch: Some("Red Ink".into()), tint: 1.0 });
        let mut above = square(yellow());
        above.id = NodeId(901);
        above.blend = mode;
        let (d, _) = over_cyan(Node::group(NodeId(902), vec![Arc::new(spot), Arc::new(above)]));
        let got = ink(&d, "Red Ink");
        assert!((got - want).abs() < 1.0, "{mode:?}: {got}");
    }
}

/// The art keeps its mode where a process plate shows, alone or with spot plates in one picture.
#[test]
fn a_visible_process_plate_keeps_the_mode() {
    let mut art = square(yellow());
    art.blend = BlendMode::Difference;
    let (d, id) = over_cyan(art);
    let mode = |visible: &[&str]| proof::prepare(&d, &plates(visible), &mut None).node(id).unwrap().blend;
    assert_eq!(mode(&["Cyan"]), BlendMode::Difference);
    assert_eq!(mode(&["Cyan", "Red Ink"]), BlendMode::Difference);
    assert_eq!(mode(&["Red Ink"]), BlendMode::Normal);
}

/// A Rasterize to a transparent Bitmap draws the art, with the effects before it, in its own
/// colors: only the finished picture and the effects after it blend with the plate.
#[test]
fn a_transparent_bitmap_keeps_the_modes_inside_its_image() {
    let shadow = |mode: &str| Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"mode": mode}), visible: true };
    let params = serde_json::json!({"useDocumentResolution": false, "resolution": 72, "colorModel": "bitmap", "background": "transparent"});
    let bitmap = Effect { id: "rasterize".into(), params, visible: true };
    let mut art = square(yellow());
    art.blend = BlendMode::Difference;
    art.appearance.fill_mut().unwrap().blend = BlendMode::Difference;
    art.appearance.effects = vec![shadow("difference"), bitmap.clone(), shadow("exclusion")];
    let (d, id) = over_cyan(art);
    let prepared = proof::prepare(&d, &plates(&["Red Ink"]), &mut None);
    let shown = prepared.node(id).unwrap();
    assert_eq!(shown.blend, BlendMode::Normal);
    assert_eq!(shown.appearance.fill().unwrap().blend, BlendMode::Difference);
    assert_eq!(shown.appearance.effects, [shadow("difference"), bitmap, shadow("normal")]);
}

/// An ordinary Rasterize draws in its art's own colors only when an effect after it reads them.
#[test]
fn an_ordinary_rasterize_after_a_bitmap_draws_a_shadow_with_the_plate() {
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let bitmap = effect("rasterize", serde_json::json!({"colorModel": "bitmap", "background": "transparent"}));
    let shadow = effect("stylize.dropShadow", serde_json::json!({"mode": "difference"}));
    let plain = effect("rasterize", serde_json::json!({"colorModel": "rgb"}));
    let kept = crate::fx::effects_in_source_colors;
    assert_eq!(kept(&[bitmap.clone(), shadow.clone(), plain.clone()]), Some(1));
    assert_eq!(kept(&[plain.clone(), shadow.clone(), bitmap]), Some(3));
    assert_eq!(kept(&[shadow, plain]), None);
}
