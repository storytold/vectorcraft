//! Effect → Document Raster Effects Settings (`document.rasterEffectsSettings`): the settings, the
//! raster effect images they make (PDF export, Expand Appearance), the Rasterize defaults, and
//! Effect › Rasterize's image.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};

use crate::*;

include!("support/rastersettings.rs");

/// Art a rounding error wider and taller than whole pixels gets no pixel more for it, in the image
/// that the canvas draws, in the one Expand Appearance makes, in that of Object › Rasterize and in the
/// size counted for it.
#[test]
fn every_image_of_the_rasterize_effect_leaves_out_a_rounding_error() {
    for (past, size) in [(1e-8, (40, 30)), (0.01, (41, 31))] {
        let art = || {
            let mut s = session();
            let r = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40.0 + past, "height": 30.0 + past})).unwrap());
            s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
            (s, r)
        };
        let (mut s, r) = art();
        let made = id(&s.execute("object.rasterize", &json!({"ids": [r.0], "ppi": 72})).unwrap());
        let d = &s.doc().unwrap().doc;
        let (w, h, ..) = rasterized(d, d.node(made).unwrap());
        assert_eq!((w, h), size, "{past} past: Object › Rasterize");
        let (mut s, r) = art();
        let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params, "ids": [r.0]})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        let n = d.node(r).unwrap();
        assert_eq!(crate::cmd::rasterfx::raster_pixels(&d, n, false, true), u64::from(size.0 * size.1), "{past} past: the size counted");
        let shown = vectorcraft_render::drawn_bounds(&d, n).unwrap();
        assert!((shown.width() - f64::from(size.0)).abs() < 1e-6 && (shown.height() - f64::from(size.1)).abs() < 1e-6, "{past} past: {shown:?}");
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let expanded = &s.doc().unwrap().doc;
        let (w, h, ..) = rasterized(expanded, expanded.node(r).unwrap());
        assert_eq!((w, h), size, "{past} past: Expand Appearance");
    }
}

/// An instance in a group is checked for spot inks through its symbol's art, whatever the
/// visibility of the art's root: art that blends each ink alike keeps its ink, and art in it that
/// blends in Screen makes one process image.
#[test]
fn symbol_art_whose_root_is_hidden_is_checked_ink_by_ink() {
    use vectorcraft_color::BlendMode;
    let images = |visible: bool, mode: BlendMode| {
        let (s, r) = inked("rgb", 100);
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut art = d.node(r).unwrap().clone();
        (art.visible, art.blend) = (visible, mode);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Inked".into(), art: Arc::new(art) });
        let xf = craft_geom::Affine::IDENTITY;
        let inst = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inked".into(), xf });
        let mut group = vectorcraft_doc::Node::group(d.alloc_id(), vec![Arc::new(inst)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        crate::cmd::rasterfx::raster_images(&d, &group, false, true)
    };
    assert_eq!(images(false, BlendMode::Screen), 1, "one process image");
    assert_eq!(images(false, BlendMode::Screen), images(true, BlendMode::Screen));
    assert!(images(false, BlendMode::Normal) > 1, "an image for the ink");
    assert_eq!(images(false, BlendMode::Normal), images(true, BlendMode::Normal));
}

/// The raster budget charges the Rasterize image of a hidden clip group with a brushed clipping
/// path as many pixels as the image of the same group when it is shown.
#[test]
fn the_rasterize_image_of_hidden_brush_art_counts_its_whole_size() {
    let (mut s, n) = nib_art("a clip group");
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": {"background": "transparent"}, "ids": [n.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let shown = d.node(n).cloned().unwrap();
    let mut hidden = shown.clone();
    hidden.visible = false;
    let pixels = |n| crate::cmd::rasterfx::raster_pixels(d, n, false, true);
    assert!(pixels(&shown) > 0);
    assert_eq!(pixels(&hidden), pixels(&shown));
}
