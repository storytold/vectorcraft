//! `color.contrast`: the WCAG 2 contrast of a color against the color behind the selection.

use serde_json::{Value, json};

use crate::*;

include!("support/colorcontrast.rs");

/// New art inherits the Draw Inside target's containers, including an existing clipping group.
#[test]
fn new_art_contrast_uses_draw_inside_and_falls_back_for_a_missing_target() {
    let mut s = black_square();
    let target = s.active().unwrap().selection.objects[0];
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.default", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    let inside = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&inside) - gray).abs() < 0.01, "inside the translucent group: {inside}");
    let clip = crate::cmd::create::draw_inside_group(std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc), target).unwrap();
    s.execute("transparency.set", &json!({"ids": [clip.0], "opacity": 50})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let clipped = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&clipped) < ratio(&inside), "the existing clip group's opacity also applies: {clipped}");
    s.execute("select.set", &json!({"ids": [clip.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"lightness": 100}})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let adjusted = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&adjusted) < ratio(&clipped), "the clip group's live adjustment recolors new art: {adjusted}");
    s.draw_inside = Some(vectorcraft_doc::NodeId(u64::MAX));
    let missing = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&missing) > ratio(&inside), "a stale target falls back to the active layer: {missing}");
    s.draw_mode = crate::DrawMode::Normal;
    s.draw_inside = Some(target);
    let normal = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&normal) - ratio(&missing)).abs() < 0.01, "Normal ignores the remembered target");
}
