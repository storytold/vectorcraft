//! Swatches panel commands: moving swatches between colour groups, the panel menu's Add Used
//! Colors, Select All Unused, Merge, Ungroup and Sort by Kind, and colours following the
//! document's colour mode.

use serde_json::{Value, json};
use vectorcraft_color::Gradient;

use crate::*;

include!("support/swatchcmds.rs");

/// A run that finds no new color, while the Type tool is typing, still ends the typing session: the
/// typing is its own undo step.
#[test]
fn add_used_colors_with_no_new_color_ends_the_typing() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let v = ViewInfo::default();
    let t = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Hello"}))["id"].as_u64().unwrap());
    run(&mut s, "swatch.addUsedColors", json!({}));
    s.select_tool("type", v).unwrap();
    let b = doc(&s).bounds_of(&[t], false).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
    }
    s.tool_text("!", v).unwrap();
    assert!(crate::cmd::typing_in_progress(&s));
    let steps = undo_len(&s);
    assert_eq!(run(&mut s, "swatch.addUsedColors", json!({})), json!({"added": [], "linked": 0}));
    assert!(!crate::cmd::typing_in_progress(&s));
    let labels: Vec<String> = s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert_eq!((labels.len(), labels.last().map(String::as_str)), (steps + 1, Some("Typing")));
}

const TINT_INK: &str = "Glacier Ink";
const TINT_GROUP: &str = "Print Inks";
const TINT_CMYK: Color = Color::Cmyk { c: 0.8, m: 0.5, y: 0.0, k: 0.0 };
const TINT_RGB: Color = Color::Rgb { r: 0.1, g: 0.3, b: 0.8 };

fn sourced_ink_session() -> Session {
    use vectorcraft_color::{Swatch, SwatchGroup};
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    s.edit("Add Ink", |d, _| {
        let swatch = Swatch { name: TINT_INK.into(), paint: Paint::solid(TINT_CMYK), global: true, spot: true };
        d.swatch_groups.push(SwatchGroup { name: TINT_GROUP.into(), swatches: vec![swatch] });
        d.set_tint_source(TINT_INK, TINT_RGB);
        Ok(())
    })
    .unwrap();
    assert_eq!(doc(&s).ink_color(TINT_INK).unwrap().tints, Some(TINT_RGB));
    s
}

fn ink_ramp(color: Color, tint: f32) -> Gradient {
    use vectorcraft_color::{GradientKind, GradientStop};
    let stop = GradientStop { swatch: Some(TINT_INK.into()), tint, ..GradientStop::new(0.0, color) };
    Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, Color::WHITE)])
}

fn add_ink_ramp(s: &mut Session, fill: Paint) -> NodeId {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node};
    s.edit("Add Gradient", |d, _| {
        let id = d.alloc_id();
        let node = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(fill, Paint::None, 0.0));
        d.insert(Some(d.layers[0].id), usize::MAX, node).unwrap();
        Ok(id)
    })
    .unwrap()
}

#[test]
fn deleting_unused_swatches_drops_their_tint_sources() {
    let mut s = sourced_ink_session();
    run(&mut s, "document.deleteUnused", json!({}));
    assert!(doc(&s).swatch(TINT_INK).is_none());
    assert!(!doc(&s).tint_sources.contains_key(TINT_INK));
}

#[test]
fn recoloring_a_group_swatch_drops_its_tint_source() {
    let mut s = sourced_ink_session();
    run(&mut s, "swatch.editGroup", json!({"group": TINT_GROUP, "colors": ["#bb5533"], "keepModel": true}));
    assert_ne!(doc(&s).swatch(TINT_INK).unwrap().paint.color(), Some(TINT_CMYK));
    assert!(!doc(&s).tint_sources.contains_key(TINT_INK));
}

#[test]
fn changing_a_spot_to_process_clears_linked_stop_sources() {
    let mut s = sourced_ink_session();
    let mut g = ink_ramp(TINT_CMYK, 1.0);
    assert!(doc(&s).source_stops(&mut g));
    let paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
    let id = add_ink_ramp(&mut s, paint.clone());
    s.paint.fill = paint;

    run(&mut s, "swatch.edit", json!({"name": TINT_INK, "spot": false, "global": true}));
    assert!(!doc(&s).swatch(TINT_INK).unwrap().spot);
    assert!(!doc(&s).tint_sources.contains_key(TINT_INK));
    for p in [doc(&s).node(id).unwrap().appearance.fill_paint(), s.paint.fill.clone()] {
        let Paint::Gradient(g) = p else { panic!("the fill keeps its gradient") };
        let stop = &g.gradient.stops[0];
        assert_eq!((stop.swatch.as_deref(), stop.color, stop.tints), (Some(TINT_INK), TINT_CMYK, None));
    }
}

#[test]
fn adjusting_a_linked_stop_tint_gives_it_the_ink_source() {
    let mut s = sourced_ink_session();
    let g = ink_ramp(TINT_RGB.tinted(0.5), 0.5);
    let id = add_ink_ramp(&mut s, Paint::Gradient(Box::new(GradientPaint::new(g))));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "edit.colors.adjustBalance", json!({"mode": "global", "tint": 25}));
    let Paint::Gradient(g) = doc(&s).node(id).unwrap().appearance.fill_paint() else { panic!("the fill keeps its gradient") };
    let stop = &g.gradient.stops[0];
    assert_eq!((stop.swatch.as_deref(), stop.tint, stop.color, stop.tint_source()), (Some(TINT_INK), 0.75, TINT_RGB.tinted(0.75), Some(TINT_RGB)));
}
