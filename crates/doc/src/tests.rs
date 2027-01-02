use super::*;
use craft_geom::shapes;

mod lookups;
mod slices;
mod units;

/// A guide label's text is a layer color's name or `#rrggbb`, and reads back as the same color;
/// other spellings, an alpha part and a short form are not labels.
#[test]
fn guide_label_text_names_a_layer_color_or_rgb() {
    for (i, (name, _)) in LAYER_COLORS.iter().enumerate() {
        let c = LayerColor::Preset(u8::try_from(i).unwrap());
        assert_eq!(c.label_text(), *name);
        assert_eq!(LayerColor::from_label_text(name), Some(c));
    }
    let custom = LayerColor::Custom([0x0a, 0xbc, 0xff]);
    assert_eq!(custom.label_text(), "#0abcff");
    assert_eq!(LayerColor::from_label_text("#0ABCff"), Some(custom));
    // A preset past the layer colors has no name: its text is the color it draws in.
    let [r, g, b] = LayerColor::Preset(200).rgb();
    assert_eq!(LayerColor::Preset(200).label_text(), format!("#{r:02x}{g:02x}{b:02x}"));
    for bad in ["red", "Red ", "", "#", "#fff", "#0abcff00", "0abcff", "#0abcfg", "#０abcff"] {
        assert_eq!(LayerColor::from_label_text(bad), None, "{bad:?}");
    }
}

/// An artboard's guide label: none unless set, left out of the JSON when none, and a preset past
/// the layer colors reading as none.
#[test]
fn artboard_guide_label_defaults_and_skips_in_json() {
    let mut a = Document::new(100.0, 100.0).artboards[0].clone();
    assert_eq!(a.guide_label, None);
    let plain = serde_json::to_value(&a).unwrap();
    assert!(plain.get("guide_label").is_none(), "{plain}");
    a.guide_label = Some(LayerColor::Custom([1, 2, 3]));
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["guide_label"], serde_json::json!({"Custom": [1, 2, 3]}));
    assert_eq!(serde_json::from_value::<Artboard>(v).unwrap(), a);
    let read = |label: serde_json::Value| {
        let mut v = plain.clone();
        v["guide_label"] = label;
        serde_json::from_value::<Artboard>(v).map(|a| a.guide_label)
    };
    assert_eq!(read(serde_json::json!({"Preset": 26})).unwrap(), Some(LayerColor::Preset(26)));
    assert_eq!(read(serde_json::json!({"Preset": 27})).unwrap(), None);
    assert_eq!(read(serde_json::json!({"Preset": 255})).unwrap(), None);
    assert_eq!(read(serde_json::Value::Null).unwrap(), None);
    assert!(read(serde_json::json!({"Preset": -1})).is_err());
    assert!(read(serde_json::json!({"Tint": 1})).is_err());
    assert_eq!(serde_json::from_value::<Artboard>(plain).unwrap().guide_label, None, "older files have none");
}

/// Zooming in on an inch ruler divided the inch into tenths (#2827). Its steps below an inch
/// are binary fractions now, and the minor ticks between them stay binary too; every other
/// unit is still read in tenths.
#[test]
fn an_inch_ruler_steps_in_binary_fractions() {
    let step = |u: Unit, zoom: f64| u.ruler_step(zoom);
    // Every inch step at or below an inch is 1/2^k, never a tenth or a fifth.
    for zoom in [1.0, 2.0, 5.0, 7.5, 10.0, 20.0, 40.0, 100.0, 400.0] {
        let s = step(Unit::Inches, zoom);
        if s <= 1.0 {
            let k = s.recip();
            assert_eq!(k, k.round(), "{s} at zoom {zoom} is 1/k for a whole k");
            assert!((k.round() as u64).is_power_of_two(), "{s} at zoom {zoom} is 1/2^k");
        }
        // A label step always leaves at least 50 px, which is what the ladder is picked for.
        assert!(s * Unit::Inches.points() * zoom >= 50.0, "zoom {zoom}");
    }
    // The steps the report named: tenths became quarters, eighths and sixteenths.
    assert_eq!(step(Unit::Inches, 5.0), 0.25);
    assert_eq!(step(Unit::Inches, 10.0), 0.125);
    assert_eq!(step(Unit::Inches, 20.0), 0.0625);
    // An inch and wider is unchanged.
    assert_eq!(step(Unit::Inches, 1.0), 1.0);
    // Labelling stops at a sixteenth, as the report says Illustrator's does, so zooming in
    // further only adds ticks. A label therefore never needs more than the six characters of
    // "0.0625", which the left ruler has room for when it spells one out a character per line.
    for zoom in [20.0, 50.0, 100.0, 400.0, 1600.0] {
        assert_eq!(step(Unit::Inches, zoom), 0.0625, "zoom {zoom}");
    }
    // The unlabelled ticks go on down to a hundred and twenty-eighth: the 32nds, 64ths and
    // 128ths the report expects to appear unlabelled when zoomed in close.
    assert_eq!(Unit::Inches.ruler_minor(0.0625), 1.0 / 128.0);
    // The minor ticks: an eighth of the step on an inch ruler, a tenth elsewhere.
    assert_eq!(Unit::Inches.ruler_minor(0.25), 0.03125);
    assert_eq!(Unit::Millimeters.ruler_minor(25.0), 2.5);
    assert_eq!(Unit::Points.ruler_minor(100.0), 10.0);
    // Other units keep the decimal ladder, so a tenth and a fifth still appear.
    assert!([0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 25.0].contains(&step(Unit::Millimeters, 5.0)), "{}", step(Unit::Millimeters, 5.0));
}

/// Ruler guide nodes on a layer and a sublayer are not art: Select All, a layer's target circle,
/// the object count, the art's bounds, clicks, the marquee and a knockout layer's elements are
/// the same as without them, and transforming the layer leaves them where they are.
#[test]
fn ruler_guide_nodes_are_not_art() {
    use crate::hit::{HitOptions, hit_test, marquee, objects_at};
    let (mut d, a, b) = doc_with_rects();
    let layer = d.layers[0].id;
    let sub = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sub", LayerColor::Preset(2))).unwrap();
    let s1 = d.alloc_id();
    d.insert(Some(sub), usize::MAX, Node::path(s1, shapes::rectangle(Rect::new(40.0, 0.0, 50.0, 10.0)), Appearance::default_art())).unwrap();
    let opt = HitOptions::default();
    let all = Rect::new(-100.0, -100.0, 700.0, 900.0);
    let before = (
        d.selectable_art(),
        d.layers[0].layer_art(false),
        d.node_count(),
        d.art_bounds(),
        marquee(&d, all, None, false),
        hit_test(&d, Point::new(5.0, 5.0), opt).map(|h| h.top_object(None)),
    );
    let guide = |id, vertical, pos| Node::new(id, NodeKind::RulerGuide { vertical, pos, angle: 0.0, artboard: None });
    let (g1, g2, g3) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(layer), usize::MAX, guide(g1, true, 5.0)).unwrap();
    d.insert(Some(layer), usize::MAX, guide(g2, false, 5.0)).unwrap();
    d.insert(Some(sub), usize::MAX, guide(g3, true, 45.0)).unwrap();
    let after = (
        d.selectable_art(),
        d.layers[0].layer_art(false),
        d.node_count(),
        d.art_bounds(),
        marquee(&d, all, None, false),
        hit_test(&d, Point::new(5.0, 5.0), opt).map(|h| h.top_object(None)),
    );
    assert_eq!(after, before);
    assert_eq!(after.0, [a, b, s1]);
    for p in [Point::new(5.0, 300.0), Point::new(300.0, 5.0), Point::new(45.0, 300.0)] {
        assert!(hit_test(&d, p, opt).is_none(), "nothing to click on the guide at {p:?}");
        assert!(objects_at(&d, p, opt, None).is_empty());
    }
    let mut sel = Selection::default();
    sel.set_target(&d, layer);
    assert_eq!(sel.objects, [a, b, s1]);
    let children = d.layers[0].children().unwrap().clone();
    assert_eq!(Node::knockout_elements(&children).iter().map(|c| c.id).collect::<Vec<_>>(), [a, b, s1]);
    assert!(d.node(g1).is_some_and(Node::is_ruler_guide) && d.node(g1).is_some_and(Node::is_guide));
    assert_eq!(d.node(g1).map(Node::geometric_bounds), Some(None));
    let mut moved = (*d.layers[0]).clone();
    moved.transform(Affine::translate((10.0, 10.0)), true);
    let g = moved.children().unwrap().iter().find(|c| c.id == g1).unwrap();
    assert!(matches!(g.kind, NodeKind::RulerGuide { pos, .. } if pos == 5.0));
}

/// Art inserted or moved onto a layer goes below the layer's ruler guides, a ruler guide goes
/// among them, and a clipped layer whose art is gone does not clip by a guide.
#[test]
fn layer_art_stays_below_its_ruler_guides() {
    let (mut d, a, b) = doc_with_rects();
    let layer = d.layers[0].id;
    let guide = |id, pos| Node::new(id, NodeKind::RulerGuide { vertical: true, pos, angle: 0.0, artboard: None });
    let (g1, g2) = (d.alloc_id(), d.alloc_id());
    d.insert(Some(layer), usize::MAX, guide(g1, 5.0)).unwrap();
    // Asked for the bottom, a guide still goes above the art.
    d.insert(Some(layer), 0, guide(g2, 7.0)).unwrap();
    let ids = |d: &Document| d.layers[0].children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&d), [a, b, g2, g1]);
    let c = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(c, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art())).unwrap();
    assert_eq!(ids(&d), [a, b, c, g2, g1]);
    d.move_node(a, Some(layer), usize::MAX).unwrap();
    assert_eq!(ids(&d), [b, c, a, g2, g1]);
    d.move_node(g1, Some(layer), 0).unwrap();
    assert_eq!(ids(&d), [b, c, a, g1, g2]);
    assert!(d.layer_object(g1).is_none());
    assert_eq!(d.layer_object(a).map(|n| n.id), Some(a));

    // A clipped layer clips by its first art object; with only guides left it clips nothing.
    if let Some(NodeKind::Layer { clip, .. }) = d.node_mut(layer).map(|n| &mut n.kind) {
        *clip = true;
    }
    assert!(d.node(layer).is_some_and(Node::clips));
    for id in [a, b, c] {
        d.remove(id).unwrap();
    }
    assert!(!d.node(layer).is_some_and(Node::clips));

    // Reading a file that clips a layer by a path beyond the canvas empties the layer of its art
    // only: its guides stay.
    let far = d.alloc_id();
    d.insert(Some(layer), 0, Node::path(far, shapes::rectangle(Rect::new(0.0, 0.0, 1e9, 10.0)), Appearance::default_art())).unwrap();
    assert!(d.node(layer).is_some_and(Node::clips));
    let gone = d.drop_beyond_canvas();
    assert_eq!(gone.objects, 1);
    assert_eq!(ids(&d), [g1, g2]);
}

/// `ruler_guides` keeps its list while the layers are unchanged, and lists again after any change
/// inside a layer, made in place or on a shared copy, and after layers are added, removed or
/// reordered.
#[test]
fn ruler_guides_follow_every_edit() {
    let (mut d, _, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let sub = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    let g1 = d.add_ruler_guide(&Guide { layer: Some(layer), ..Guide::new(true, 5.0) });
    let g2 = d.add_ruler_guide(&Guide { layer: Some(sub), ..Guide::new(false, 6.0) });
    let line = |d: &Document| d.ruler_guides().iter().map(|g| (g.id, g.pos, g.hidden, g.layer)).collect::<Vec<_>>();
    assert_eq!(line(&d), [(Some(g1), 5.0, false, Some(layer)), (Some(g2), 6.0, false, Some(sub))]);
    // Changed in place: the document is the only holder of its layers.
    assert!(d.edit_ruler_guide(g2, |g| g.pos = 9.0));
    assert_eq!(line(&d)[1], (Some(g2), 9.0, false, Some(sub)));
    d.node_mut(g1).unwrap().visible = false;
    assert_eq!(line(&d)[0], (Some(g1), 5.0, true, Some(layer)));
    // A copy shares the list until one of them changes.
    let copy = d.clone();
    assert_eq!(line(&copy), line(&d));
    d.remove(g1).unwrap();
    assert_eq!(line(&d), [(Some(g2), 9.0, false, Some(sub))]);
    assert_eq!(line(&copy).len(), 2);
    // A new layer with a guide, then the layers reordered and one removed.
    let top = d.add_layer(None);
    let g3 = d.add_ruler_guide(&Guide { layer: Some(top), ..Guide::new(true, 1.0) });
    assert_eq!(line(&d).len(), 2);
    d.layers.reverse();
    assert_eq!(line(&d), [(Some(g2), 9.0, false, Some(sub)), (Some(g3), 1.0, false, Some(top))]);
    d.layers.retain(|l| l.id != layer);
    assert_eq!(line(&d), [(Some(g3), 1.0, false, Some(top))]);
}

#[test]
fn strip_ruler_guides_leaves_a_layers_art() {
    let (mut d, a, b) = doc_with_rects();
    let layer = d.layers[0].id;
    let guide = |id| Node::new(id, NodeKind::RulerGuide { vertical: false, pos: 3.0, angle: 0.0, artboard: None });
    let sub = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    let (g1, g2) = (d.alloc_id(), d.alloc_id());
    d.insert(Some(layer), usize::MAX, guide(g1)).unwrap();
    d.insert(Some(sub), usize::MAX, guide(g2)).unwrap();
    let mut n = (*d.layers[0]).clone();
    assert!(n.holds_ruler_guides());
    n.strip_ruler_guides();
    assert!(!n.holds_ruler_guides());
    let mut left = vec![];
    n.walk(&mut |c| left.push(c.id));
    assert_eq!(left, [layer, a, b, sub]);
    // The art on the layer, as an editing mode stores it, is the same without the layer.
    let art = d.edit_layer_art(layer).unwrap();
    assert_eq!(art.iter().map(|n| n.id).collect::<Vec<_>>(), [a, b, sub]);
    assert!(art[2].children().is_some_and(Vec::is_empty), "the sublayer comes without its guide");
    assert!(std::sync::Arc::ptr_eq(&art[0], &d.layers[0].children().unwrap()[0]), "an object is not copied");
    assert!(d.edit_layer_art(a).is_none(), "an object that is not a layer has none");
    // Other nodes hold none and are left as they are.
    let mut p = d.node(a).unwrap().clone();
    p.strip_ruler_guides();
    assert_eq!(&p, d.node(a).unwrap());
}

/// The saved `guides` list becomes ruler guide nodes and is written back from them unchanged:
/// guides on a layer, a sublayer, no layer and a deleted layer, with an artboard guide, keep their
/// order, ids, names and their own lock and visibility; a saved id that another node has is
/// replaced; and the saved form of an older entry still reads.
#[test]
fn saved_guides_become_nodes_and_are_saved_back_the_same() {
    let (mut d, a, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let top = d.add_layer(Some("Top"));
    let sub = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    let json = serde_json::json!([
        {"vertical": true, "pos": 10.0, "layer": layer},
        {"vertical": false, "pos": 20.0, "layer": sub, "artboard": 1},
        {"vertical": true, "pos": 30.0},
        {"vertical": false, "pos": 40.0, "layer": 9999},
        {"vertical": true, "pos": 50.0, "layer": layer, "id": 500, "name": "Edge", "locked": true, "hidden": true},
        {"vertical": true, "pos": 60.0, "layer": layer, "id": a},
    ]);
    d.saved_guides = serde_json::from_value(json).unwrap();
    let before = d.peek_next_id();
    assert_eq!(d.guides_into_nodes(), 6);
    assert!(d.saved_guides.is_empty());
    let guides = d.ruler_guides();
    let lines: Vec<(f64, Option<NodeId>)> = guides.iter().map(|g| (g.pos, g.layer)).collect();
    // A guide on no layer, or on a deleted one, goes on the top visible, unlocked layer.
    assert_eq!(lines[..4], [(50.0, Some(layer)), (10.0, Some(layer)), (20.0, Some(sub)), (30.0, Some(top))], "by id: the kept id first");
    assert_eq!(lines[4..], [(40.0, Some(top)), (60.0, Some(layer))]);
    assert_eq!(guides[0].id, Some(NodeId(500)));
    assert!(guides[1..].iter().all(|g| g.id.unwrap().0 > 500), "new ids start above a kept one");
    assert_ne!(guides[5].id, Some(a), "an id another object has is not reused");
    assert!(d.peek_next_id() > 500 && before <= 500);
    let edge = d.node(NodeId(500)).unwrap();
    assert!(edge.locked && !edge.visible && edge.name.as_deref() == Some("Edge"));
    assert_eq!(guides[2].artboard, Some(1));
    // Each layer's guides sit at its top, above its art and its sublayer.
    let kids: Vec<bool> = d.node(layer).unwrap().children().unwrap().iter().map(|c| c.is_ruler_guide()).collect();
    assert_eq!(kids, [false, false, false, true, true, true]);
    assert_eq!(d.guides_into_nodes(), 0, "a second run does nothing");

    // Saved back: the guides leave the layers and the list names each one's layer and id.
    let mut saved = d.clone();
    saved.guides_to_saved();
    assert!(saved.ruler_guides().is_empty());
    assert_eq!(saved.node_count(), d.node_count());
    assert_eq!(saved.saved_guides, guides);
    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(json["guides"].as_array().map(Vec::len), Some(6));
    assert_eq!(
        json["guides"][0],
        serde_json::json!({"vertical": true, "pos": 50.0, "layer": layer, "id": 500, "name": "Edge", "locked": true, "hidden": true})
    );
    // Read again, the same guides come back with the same ids.
    let mut back: Document = serde_json::from_value(json).unwrap();
    back.fix_next_id();
    back.guides_into_nodes();
    assert_eq!(back.ruler_guides(), guides);
    // An older reader of the list ignores the new fields.
    #[derive(serde::Deserialize, PartialEq, Debug)]
    struct Old {
        vertical: bool,
        pos: f64,
        #[serde(default)]
        artboard: Option<u32>,
        #[serde(default)]
        layer: Option<NodeId>,
    }
    let old: Vec<Old> = serde_json::from_value(serde_json::to_value(&saved.saved_guides).unwrap()).unwrap();
    assert_eq!(old[0], Old { vertical: true, pos: 50.0, artboard: None, layer: Some(layer) });

    // A document with no layer gets a "Layer 1" for its guides.
    let mut empty = Document::new(10.0, 10.0);
    empty.layers.clear();
    empty.saved_guides = vec![Guide::new(true, 1.0)];
    assert_eq!(empty.guides_into_nodes(), 1);
    assert_eq!(empty.layers.len(), 1);
    assert_eq!(empty.layers[0].name.as_deref(), Some("Layer 1"));
    assert_eq!(empty.ruler_guides().len(), 1);
}

/// Editing, deleting and the artboard moves of ruler guide nodes, and the selection keeping step.
#[test]
fn ruler_guide_nodes_are_edited_by_id() {
    let (mut d, a, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let g1 = d.add_ruler_guide(&Guide { layer: Some(layer), ..Guide::new(true, 10.0) });
    let g2 = d.add_ruler_guide(&Guide { artboard: Some(1), ..Guide::new(false, 20.0) });
    assert!(d.edit_ruler_guide(g1, |g| g.pos = 15.0));
    assert!(!d.edit_ruler_guide(a, |g| g.pos = 15.0), "not a guide");
    assert_eq!(d.ruler_guide(g1).map(|g| g.pos), Some(15.0));
    d.move_artboard_guides(1, Vec2::new(5.0, 7.0));
    assert_eq!(d.ruler_guide(g2).map(|g| g.pos), Some(27.0));
    d.map_artboard_guides(1, Affine::scale(2.0));
    assert_eq!(d.ruler_guide(g2).map(|g| g.pos), Some(54.0));
    assert_eq!(d.ruler_guide(g1).map(|g| g.pos), Some(15.0), "a canvas guide stays");
    d.copy_artboard_guides(1, 2, Vec2::new(0.0, 100.0));
    let copies: Vec<(f64, Option<u32>)> = d.ruler_guides().iter().filter(|g| g.artboard == Some(2)).map(|g| (g.pos, g.artboard)).collect();
    assert_eq!(copies, [(154.0, Some(2))]);
    let mut sel = Selection::default();
    sel.set_guides([g1, g2]);
    sel.key_guide = Some(g2);
    assert_eq!(d.retain_guides(&mut sel, |g| g.artboard.is_none()), 2);
    assert_eq!(sel.guides, [g1]);
    assert_eq!(sel.key_guide, None);
    assert_eq!(d.ruler_guides().iter().map(|g| g.id).collect::<Vec<_>>(), [Some(g1)]);
    assert_eq!(d.retain_guides(&mut sel, |_| true), 0);
}

fn doc_with_rects() -> (Document, NodeId, NodeId) {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let a = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(a, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
    let b = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(b, shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::default_art())).unwrap();
    (d, a, b)
}

/// Output draws the background colors of the artboards asked for, and only theirs, as rectangles
/// of those artboards on a layer below the art; without a color there is nothing to draw.
#[test]
fn artboard_fills_go_below_the_art() {
    let (mut d, a, _) = doc_with_rects();
    assert!(d.with_artboard_fills([0]).is_none(), "no color, no fill");
    let second = Rect::new(700.0, 0.0, 800.0, 100.0);
    d.artboards.push(Artboard { id: 2, rect: second, ..d.artboards[0].clone() });
    let blue = vectorcraft_color::Color::cmyk(1.0, 0.5, 0.0, 0.0);
    d.artboards[1].color = Some(blue);
    assert!(d.with_artboard_fills([0]).is_none(), "only the artboards asked for");
    let out = d.with_artboard_fills([0, 1]).unwrap();
    assert_eq!(out.layers.len(), d.layers.len() + 1);
    assert_eq!(out.layers[1..], d.layers[..], "the art stays as it was, above the fills");
    let fills = out.layers[0].children().unwrap();
    assert_eq!(out.layers[0].display_name(), "Artboard Fill");
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].geometric_bounds(), Some(second));
    assert_eq!(fills[0].appearance.fill_paint(), vectorcraft_color::Paint::solid(blue), "in the color's own model");
    assert!(out.node(a).is_some() && out.node(fills[0].id).is_some() && fills[0].id != a);
    assert_eq!(d.artboards, out.artboards);
}

#[test]
fn new_document_has_layer_and_artboard() {
    let d = Document::new(612.0, 792.0);
    assert_eq!(d.layers.len(), 1);
    assert_eq!(d.layers[0].display_name(), "Layer 1");
    assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 612.0, 792.0));
}

#[test]
fn art_on_artboard_takes_unlocked_objects_wholly_inside() {
    let (mut d, a, b) = doc_with_rects();
    let wide = Rect::new(-1.0, -1.0, 40.0, 15.0);
    assert_eq!(d.art_on_artboard(Rect::new(-1.0, -1.0, 15.0, 15.0), false), vec![a]);
    assert_eq!(d.art_on_artboard(Rect::new(-1.0, -1.0, 25.0, 15.0), false), vec![a], "b only half inside");
    // Flush with the artboard's edges counts as inside: the right and bottom ones too (#890).
    for board in [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(-5.0, 0.0, 10.0, 15.0), Rect::new(0.0, -5.0, 15.0, 10.0)] {
        assert_eq!(d.art_on_artboard(board, false), vec![a], "{board:?}");
    }
    d.node_mut(a).unwrap().locked = true;
    assert_eq!(d.art_on_artboard(wide, false), vec![b]);
    // Move Locked and Hidden Artwork with Artboard (#394): hidden art stays too, unless on.
    d.node_mut(b).unwrap().visible = false;
    assert!(d.art_on_artboard(wide, false).is_empty());
    assert_eq!(d.art_on_artboard(wide, true), vec![a, b]);
    Arc::make_mut(&mut d.layers[0]).locked = true;
    assert!(d.art_on_artboard(wide, false).is_empty());
    assert_eq!(d.art_on_artboard(wide, true), vec![a, b], "a locked layer's art too");
}

#[test]
fn art_on_artboard_tolerates_roundoff_at_each_edge() {
    let (d, a, _) = doc_with_rects();
    let roundoff = 1e-12;
    for board in [
        Rect::new(roundoff, 0.0, 10.0, 10.0),
        Rect::new(0.0, roundoff, 10.0, 10.0),
        Rect::new(0.0, 0.0, 10.0 - roundoff, 10.0),
        Rect::new(0.0, 0.0, 10.0, 10.0 - roundoff),
    ] {
        assert_eq!(d.art_on_artboard(board, false), vec![a], "roundoff at {board:?}");
    }
    // A real overhang remains outside.
    for board in
        [Rect::new(0.001, 0.0, 10.0, 10.0), Rect::new(0.0, 0.001, 10.0, 10.0), Rect::new(0.0, 0.0, 9.999, 10.0), Rect::new(0.0, 0.0, 10.0, 9.999)]
    {
        assert!(d.art_on_artboard(board, false).is_empty(), "overhang at {board:?}");
    }
}

#[test]
fn art_with_artboard_takes_artwork_larger_than_artboard_or_with_bleed() {
    let mut d = Document::new(200.0, 200.0);
    d.setup.bleed = [9.0; 4];
    let layer = d.layers[0].id;
    // An oversized background (250x250 centered on the 200x200 artboard, #4479).
    let bg = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(bg, shapes::rectangle(Rect::new(-25.0, -25.0, 225.0, 225.0)), Appearance::default_art())).unwrap();
    // A shape with 5pt bleed over the top-right corner.
    let bleed = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(bleed, shapes::rectangle(Rect::new(150.0, -5.0, 205.0, 50.0)), Appearance::default_art())).unwrap();
    // A shape lying entirely in the bleed margin without touching the artboard itself (-8..-2 vs 0..200).
    let bleed_margin_only = d.alloc_id();
    d.insert(
        Some(layer),
        usize::MAX,
        Node::path(bleed_margin_only, shapes::rectangle(Rect::new(-8.0, 50.0, -2.0, 100.0)), Appearance::default_art()),
    )
    .unwrap();
    // A small shape hanging 20pt over the left edge (center outside, more than bleed).
    let hanging = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(hanging, shapes::rectangle(Rect::new(-20.0, 90.0, 10.0, 120.0)), Appearance::default_art()))
        .unwrap();
    // A straight line hanging 60pt over the left edge (center outside, no area): it lies on the
    // artboard for 40pt, so it is copied as a thin rectangle there would be.
    let line = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(line, shapes::line(Point::new(-60.0, 150.0), Point::new(40.0, 150.0)), Appearance::default_art()))
        .unwrap();
    // A shape completely outside the artboard.
    let outside = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(outside, shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), Appearance::default_art()))
        .unwrap();

    // Standard art_on_artboard keeps strict containment: none of the overhanging shapes are on it.
    let strict_art = d.art_on_artboard(Rect::new(0.0, 0.0, 200.0, 200.0), false);
    assert!(!strict_art.contains(&bg), "strict art_on_artboard excludes oversized background");
    assert!(!strict_art.contains(&bleed), "strict art_on_artboard excludes bleed shape");
    assert!(!strict_art.contains(&bleed_margin_only), "strict art_on_artboard excludes bleed-margin-only shape");
    assert!(!strict_art.contains(&hanging), "strict art_on_artboard excludes hanging shape");
    assert!(!strict_art.contains(&outside), "strict art_on_artboard excludes outside shape");

    // Copying the artboard takes the artwork touching this artboard that belongs to it, or within bleed.
    let copy_art = d.art_with_artboard(0, false);
    assert!(copy_art.contains(&bg), "oversized background is copied with artboard: {copy_art:?}");
    assert!(copy_art.contains(&bleed), "bleed shape is copied with artboard: {copy_art:?}");
    assert!(copy_art.contains(&bleed_margin_only), "bleed-margin-only shape is copied with artboard: {copy_art:?}");
    assert!(copy_art.contains(&hanging), "touching shape owned by artboard 0 is copied: {copy_art:?}");
    assert!(copy_art.contains(&line), "a line hanging over the edge is copied: {copy_art:?}");
    assert!(!copy_art.contains(&outside), "outside shape is not copied: {copy_art:?}");

    // If Artboard 1 is added next to Artboard 0, art primarily on Artboard 1 is not copied with Artboard 0:
    d.artboards.push(Artboard {
        id: 2,
        name: "Artboard 2".into(),
        rect: Rect::new(200.0, 0.0, 400.0, 200.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    // Shape spanning (190..300) x (50..150): 10pt on Artboard 0, 100pt on Artboard 1.
    let neighbor_art = d.alloc_id();
    d.insert(Some(layer), usize::MAX, Node::path(neighbor_art, shapes::rectangle(Rect::new(190.0, 50.0, 300.0, 150.0)), Appearance::default_art()))
        .unwrap();

    let copy_art0 = d.art_with_artboard(0, false);
    assert!(!copy_art0.contains(&neighbor_art), "art owned by neighboring Artboard 1 is not copied with Artboard 0");
    let copy_art1 = d.art_with_artboard(1, false);
    assert!(copy_art1.contains(&neighbor_art), "art owned by Artboard 1 is copied with Artboard 1");
}

/// A moved artboard takes an overhanging background, a group crossing its edge, and a clip group
/// whose clipping path crosses the edge. A partially overlapping object goes with its owner.
/// Art also on another locked artboard and locked or hidden art stay unless `locked_and_hidden`.
#[test]
fn art_moving_with_takes_art_partly_on_the_artboard() {
    let mut d = Document::new(200.0, 200.0);
    d.artboards.push(Artboard { id: 2, rect: Rect::new(300.0, 0.0, 500.0, 200.0), ..d.artboards[0].clone() });
    let layer = d.layers[0].id;
    let add = |d: &mut Document, n: Node| {
        let id = n.id;
        d.insert(Some(layer), usize::MAX, n).unwrap();
        id
    };
    let path = |d: &mut Document, r: Rect| Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art());
    let bg = path(&mut d, Rect::new(-10.0, -10.0, 210.0, 210.0));
    let bg = add(&mut d, bg);
    let (g1, g2) = (path(&mut d, Rect::new(150.0, 20.0, 190.0, 40.0)), path(&mut d, Rect::new(190.0, 20.0, 240.0, 40.0)));
    let group = Node::group(d.alloc_id(), vec![Arc::new(g1), Arc::new(g2)]);
    let group = add(&mut d, group);
    // The clip path crosses the left edge; the clipped art reaches the other artboard.
    let (clip, wide) = (path(&mut d, Rect::new(-20.0, 50.0, 60.0, 100.0)), path(&mut d, Rect::new(-100.0, 50.0, 450.0, 100.0)));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(wide)], clip: true });
    let clipped = add(&mut d, clipped);
    // 20 pt on artboard 0, 100 pt on artboard 1, the center on neither.
    let span = path(&mut d, Rect::new(180.0, 120.0, 400.0, 140.0));
    let span = add(&mut d, span);
    let far = path(&mut d, Rect::new(600.0, 0.0, 700.0, 100.0));
    let far = add(&mut d, far);
    // Nothing lies wholly inside artboard 0.
    assert!(d.art_on_artboard(d.artboards[0].rect, false).is_empty());

    assert_eq!(d.art_moving_with(0, false), vec![bg, group, clipped]);
    assert_eq!(d.art_moving_with(1, false), vec![span]);
    assert_eq!(d.art_moving_with(0, false), d.art_with_artboard(0, false), "a move takes what a copy takes");
    assert_eq!(d.artboard_owning(d.node(span).unwrap().geometric_bounds().unwrap()), Some(1));
    assert_eq!(d.artboard_owning(d.node(far).unwrap().geometric_bounds().unwrap()), None);

    // Locked and hidden art stays unless `locked_and_hidden`.
    d.node_mut(bg).unwrap().locked = true;
    d.node_mut(group).unwrap().visible = false;
    assert_eq!(d.art_moving_with(0, false), vec![clipped]);
    assert_eq!(d.art_moving_with(0, true), vec![bg, group, clipped]);

    // Art partly on artboard 0 that also lies on a locked artboard 1 stays unless `locked_and_hidden`.
    d.artboards[1].locked = true;
    let mostly0 = path(&mut d, Rect::new(150.0, 160.0, 320.0, 180.0));
    let mostly0 = add(&mut d, mostly0);
    assert!(!d.art_moving_with(0, false).contains(&mostly0));
    assert!(d.art_moving_with(0, true).contains(&mostly0));
    assert!(d.art_with_artboard(0, false).contains(&mostly0), "a copy takes it");
}

#[test]
fn artboard_for_bounds_edge_cases_and_tie_breaks() {
    let mut d = Document::new(100.0, 100.0);
    // Artboard 0: (0, 0, 100, 100)
    // Artboard 1: (200, 0, 300, 100)
    d.artboards.push(Artboard {
        id: 2,
        name: "Artboard 2".into(),
        rect: Rect::new(200.0, 0.0, 300.0, 100.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });

    // 1. Artwork whose center is outside all boards, but overlaps Artboard 0 most:
    // Bounds: (50, -100, 150, 50) -> Center: (100, -25) which is outside all artboards.
    // Overlap with Board 0: 50x50 = 2500; Board 1: 0.
    let b_center_outside = Rect::new(50.0, -100.0, 150.0, 50.0);
    assert_eq!(d.artboard_for_bounds(b_center_outside), Some(0));

    // 2. Equal overlap on two boards (defined tie-break: the lower index, board 0):
    // Bounds: (50, -50, 250, 50) -> Center: (150, 0) outside all boards.
    // Overlap with Board 0: (50..100) x (0..50) = 2500; Board 1: (200..250) x (0..50) = 2500.
    let b_equal_overlap = Rect::new(50.0, -50.0, 250.0, 50.0);
    assert_eq!(d.artboard_for_bounds(b_equal_overlap), Some(0), "equal overlap picks lower index");

    // 3. No overlap at all: returns None.
    let b_no_overlap = Rect::new(500.0, 500.0, 600.0, 600.0);
    assert_eq!(d.artboard_for_bounds(b_no_overlap), None);

    // 4. Rotated object bounds (bounds, not the inner geometry):
    // A 40x40 square rotated 45 deg centered at (50, 50) has bounding box ~56.57x56.57.
    let b_rotated_bounds = Rect::new(50.0 - 28.28, 50.0 - 28.28, 50.0 + 28.28, 50.0 + 28.28);
    assert_eq!(d.artboard_for_bounds(b_rotated_bounds), Some(0));

    // 5. Zero-size bounds (a point):
    // On board 0:
    let b_zero_on_board = Rect::new(50.0, 50.0, 50.0, 50.0);
    assert_eq!(d.artboard_for_bounds(b_zero_on_board), Some(0));
    // Outside all boards:
    let b_zero_outside = Rect::new(150.0, 50.0, 150.0, 50.0);
    assert_eq!(d.artboard_for_bounds(b_zero_outside), None);

    // 6. Straight lines whose center is outside every board: owned by the board they lie on most,
    // as a rectangle of any thickness would be (they have no area to compare).
    // Horizontal, from x = -100 to 50 on board 0: center (-25, 50).
    assert_eq!(d.artboard_for_bounds(Rect::new(-100.0, 50.0, 50.0, 50.0)), Some(0));
    assert_eq!(d.artboard_for_bounds(Rect::new(-100.0, 50.0, 50.0, 50.1)), Some(0), "the same as a thin rectangle");
    // Vertical, from y = -100 to 50 on board 1: center (250, -25).
    assert_eq!(d.artboard_for_bounds(Rect::new(250.0, -100.0, 250.0, 50.0)), Some(1));
    // Below both boards.
    assert_eq!(d.artboard_for_bounds(Rect::new(80.0, 120.0, 260.0, 120.0)), None);
    // Across the gap between the boards, 20 pt on board 0 and 60 on board 1.
    assert_eq!(d.artboard_for_bounds(Rect::new(80.0, 50.0, 260.0, 50.0)), Some(1), "center (170, 50) in the gap: board 1 holds more of it");
    // Only touching a board's corner from outside: no overlap.
    let touching = Rect::new(-100.0, 0.0, 0.0, 0.0);
    assert_eq!(d.artboard_for_bounds(touching), None);
    assert_eq!(d.artboard_owning(touching), None);

    // Both bleeds hold these unowned bounds. The first match uses the edge tolerance.
    d.setup.bleed = [60.0; 4];
    let in_both_bleeds = Rect::new(150.0, 20.0, 160.0 + 0.5e-6, 40.0);
    assert_eq!(d.artboard_for_bounds(in_both_bleeds), None);
    assert!(d.artboard_takes(0, in_both_bleeds));
    assert!(d.artboard_takes(1, in_both_bleeds));
    assert_eq!(d.artboard_owning(in_both_bleeds), Some(0));
}

/// The art on a locked artboard (each object of a layer whose bounds overlap it, a group as one
/// object) can't be edited, and Select All, a click and a marquee pass over it; art flush with
/// the artboard from outside isn't on it, a layer is on no artboard, and new art isn't on one.
/// Unlocking the artboard gives the art back.
#[test]
fn art_on_a_locked_artboard_cannot_be_selected_or_edited() {
    use crate::hit::{HitOptions, hit_test, marquee, objects_at};
    let (mut d, a, b) = doc_with_rects();
    let layer = d.layers[0].id;
    d.artboards.push(Artboard {
        id: 2,
        name: "Artboard 2".into(),
        rect: Rect::new(700.0, 0.0, 900.0, 200.0),
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    });
    let rect = |d: &mut Document, r: Rect, appearance: Appearance| {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(r), appearance)).unwrap();
        id
    };
    let c = rect(&mut d, Rect::new(710.0, 10.0, 730.0, 30.0), Appearance::default_art());
    // A group with one member on the artboard and one right of it.
    let (g, m1, m2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let members = [(m1, 750.0), (m2, 950.0)]
        .map(|(id, x)| Arc::new(Node::path(id, shapes::rectangle(Rect::new(x, 50.0, x + 10.0, 60.0)), Appearance::default_art())));
    d.insert(Some(layer), usize::MAX, Node::group(g, members.to_vec())).unwrap();
    // Unstroked and flush with the artboard's left edge, from outside.
    let e = rect(&mut d, Rect::new(680.0, 10.0, 700.0, 30.0), Appearance::default());
    let opt = HitOptions::default();
    let top = |d: &Document, x, y| hit_test(d, Point::new(x, y), opt).map(|h| h.top_object(None));
    let all = Rect::new(-10.0, -10.0, 1000.0, 800.0);
    assert_eq!(top(&d, 720.0, 20.0), Some(c));
    d.artboards[1].locked = true;
    for id in [c, g, m1, m2] {
        assert!(d.on_locked_artboard(id) && !d.is_editable(id), "{id:?} is on the locked artboard");
    }
    for id in [a, b, e, layer] {
        assert!(!d.on_locked_artboard(id) && d.is_editable(id), "{id:?} isn't");
    }
    assert_eq!(d.selectable_art(), [a, b, e]);
    assert_eq!(top(&d, 720.0, 20.0), None, "a click passes over c");
    assert_eq!(top(&d, 955.0, 55.0), None, "and over the group's member off the artboard");
    let isolated = HitOptions { scope: Some(g), ..opt };
    assert!(hit_test(&d, Point::new(755.0, 55.0), isolated).is_none(), "and inside the group isolated before the lock");
    assert!(objects_at(&d, Point::new(720.0, 20.0), opt, None).is_empty());
    assert_eq!(marquee(&d, all, None, false), [a, b, e]);
    assert_eq!(marquee(&d, all, None, true), [a, b, e], "the Direct Selection tool's marquee too");
    // Deselected in one pass, with the key object and the anchors.
    let mut sel = Selection::default();
    sel.set([a, c]);
    sel.key = Some(c);
    sel.anchors.insert(c, [(0, 0)].into());
    sel.deselect_on_locked_artboards(&d);
    assert_eq!((sel.objects.clone(), sel.key, sel.anchors.is_empty()), (vec![a], None, true));
    // A targeted layer stays targeted, with its art off the locked artboard selected.
    sel.set_target(&d, layer);
    sel.deselect_on_locked_artboards(&d);
    assert_eq!((sel.objects.clone(), sel.target), (vec![a, b, e], Some(layer)));
    // Shift-clicking the layer's target circle removes its art off the locked artboard, and
    // a second Shift-click adds it again.
    sel.toggle_target(&d, layer);
    sel.deselect_on_locked_artboards(&d);
    assert_eq!((sel.objects.clone(), sel.target), (vec![], None));
    sel.toggle_target(&d, layer);
    sel.deselect_on_locked_artboards(&d);
    assert_eq!(sel.objects, [a, b, e]);
    // A sublayer with art on both artboards: its art off the locked artboard can still be clicked.
    let (sub, s1, s2) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(layer), usize::MAX, Node::layer(sub, "Sub", LayerColor::Preset(2))).unwrap();
    for (id, x, y) in [(s1, 300.0, 300.0), (s2, 800.0, 100.0)] {
        d.insert(Some(sub), usize::MAX, Node::path(id, shapes::rectangle(Rect::new(x, y, x + 10.0, y + 10.0)), Appearance::default_art())).unwrap();
    }
    assert_eq!((top(&d, 305.0, 305.0), top(&d, 805.0, 105.0)), (Some(s1), None));
    assert!(!d.on_locked_artboard(sub));
    let mut both = Selection::default();
    both.set([s1, s2]);
    both.deselect_on_locked_artboards(&d);
    assert_eq!(both.objects, [s1]);
    // New art on it is editable and can be clicked while it is new art.
    d.new_art.set(Arc::new([c].into()));
    assert!(!d.on_locked_artboard(c) && d.is_editable(c), "new art");
    assert_eq!(top(&d, 720.0, 20.0), Some(c));
    d.new_art.set(Default::default());
    d.artboards[1].locked = false;
    assert_eq!(d.selectable_art(), [a, b, c, g, e, s1, s2]);
    assert_eq!(top(&d, 955.0, 55.0), Some(g));
    assert_eq!(marquee(&d, all, None, false), [a, b, c, g, e, s1, s2]);
}

#[test]
fn art_on_artboard_measures_a_symbol_instance_by_its_art() {
    let mut d = Document::new(612.0, 792.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
    d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(art) });
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::translate((2.0, 2.0)) })).unwrap();
    // The art, (2, 2) to (12, 12), lies inside; the 20 × 20 square, (-8, -8) to (12, 12), doesn't.
    assert_eq!(d.art_on_artboard(Rect::new(0.0, 0.0, 15.0, 15.0), false), vec![id]);
}

/// Rounded geometry keeps the precision in a symbol's art at the symbol's natural size: a symbol
/// 400 pt wide holds its art 20 times smaller, so the art gets two more places. The art of a symbol
/// without a recorded size, or smaller than the square, is rounded as the layers are.
#[test]
fn rounded_geometry_keeps_the_precision_at_a_symbols_natural_size() {
    let mut d = Document::new(612.0, 792.0);
    d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({ "Large": [400.0, 40.0], "Small": [5.0, 5.0], "Damaged": [-400.0, "wide"] }));
    let art = |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(1.23456789, 0.0, 9.0, 9.0)), Appearance::default_art());
    for name in ["Large", "Small", "Damaged", "Plain"] {
        let art = Arc::new(art(&mut d));
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
    }
    let (layer, art) = (d.layers[0].id, art(&mut d));
    let id = art.id;
    d.insert(Some(layer), 0, art).unwrap();
    d.round_geometry(2);
    let left = |n: &Node| n.geometric_bounds().unwrap().x0;
    let symbols: Vec<_> = d.symbols.iter().map(|s| (s.name.as_str(), left(&s.art))).collect();
    assert_eq!(symbols, [("Large", 1.2346), ("Small", 1.23), ("Damaged", 1.23), ("Plain", 1.23)]);
    assert_eq!(left(d.node(id).unwrap()), 1.23);
}

#[test]
fn artboard_at_counts_the_right_and_bottom_edges() {
    // Artboard 0 is (0, 0) to (100, 100), artboard 1 is to its right and artboard 2 below it.
    let mut d = Document::new(100.0, 100.0);
    for rect in [Rect::new(100.0, 0.0, 200.0, 100.0), Rect::new(0.0, 100.0, 100.0, 200.0)] {
        let mut a = d.artboards[0].clone();
        a.rect = rect;
        d.artboards.push(a);
    }
    let held = |d: &Document, x: f64, y: f64| (d.artboard_at(Point::new(x, y)), d.artboard_holding(Point::new(x, y), false));
    // Each artboard's own right and bottom edges, edges with roundoff, and points beyond them.
    assert_eq!(held(&d, 200.0, 50.0), (Some(1), Some(1)), "right edge");
    assert_eq!(held(&d, 150.0, 100.0), (Some(1), Some(1)), "bottom edge");
    assert_eq!(held(&d, 200.0, 100.0), (Some(1), Some(1)), "bottom right corner");
    assert_eq!(held(&d, 100.0, 150.0), (Some(2), Some(2)), "right edge");
    assert_eq!(held(&d, 50.0, 200.0 + 1e-9), (Some(2), Some(2)), "roundoff past the bottom edge");
    assert_eq!(held(&d, -1e-9, 50.0), (Some(0), Some(0)), "roundoff past the left edge");
    assert_eq!(held(&d, 200.001, 50.0), (None, None));
    assert_eq!(held(&d, 50.0, 200.001), (None, None));
    // On an edge two artboards share, the artboard to the right of it or below it holds the
    // point, in either list order, except at the end of the edge that lies on that artboard's
    // bottom or right edge.
    assert_eq!(held(&d, 100.0, 50.0), (Some(1), Some(1)));
    assert_eq!(held(&d, 50.0, 100.0), (Some(2), Some(2)));
    // The bottom edges of artboards 0 and 1 meet at (100, 100), which is also artboard 2's top
    // right corner: the first holds the point, or the last when `topmost`.
    assert_eq!(held(&d, 100.0, 100.0), (Some(2), Some(0)), "shared corner");
    d.artboards.swap(0, 1);
    assert_eq!(held(&d, 100.0, 50.0), (Some(0), Some(0)));
    // Where two artboards overlap, the topmost holds the point, or the first one when not
    // `topmost`.
    let mut inner = d.artboards[1].clone();
    inner.rect = Rect::new(10.0, 10.0, 90.0, 90.0);
    d.artboards.push(inner);
    assert_eq!(held(&d, 50.0, 50.0), (Some(3), Some(1)));
    assert_eq!(held(&d, 90.0, 50.0), (Some(1), Some(1)), "inside artboard 1, on the right edge of artboard 3");
}

#[test]
fn find_and_paths() {
    let (d, a, b) = doc_with_rects();
    assert_eq!(d.index_path(b), Some(vec![0, 1]));
    assert_eq!(d.parent_of(a), Some(d.layers[0].id));
    assert_eq!(d.layer_of(b), Some(d.layers[0].id));
    assert!(d.node(NodeId(999)).is_none());
    assert_eq!(d.node_count(), 3);
}

#[test]
fn copy_on_write_shares_untouched() {
    let (d, a, b) = doc_with_rects();
    let mut e = d.clone();
    e.node_mut(a).unwrap().name = Some("A".into());
    // b's Arc is shared between both versions; a's is not.
    let lb = &d.layers[0].children().unwrap()[1];
    let eb = &e.layers[0].children().unwrap()[1];
    assert!(Arc::ptr_eq(lb, eb));
    assert_eq!(d.node(a).unwrap().name, None);
    assert_eq!(e.node(a).unwrap().name.as_deref(), Some("A"));
    let _ = b;
}

#[test]
fn move_and_remove() {
    let (mut d, a, b) = doc_with_rects();
    let layer = d.layers[0].id;
    d.move_node(a, Some(layer), usize::MAX).unwrap();
    assert_eq!(d.index_path(a), Some(vec![0, 1]));
    assert_eq!(d.index_path(b), Some(vec![0, 0]));
    let r = d.remove(a).unwrap();
    assert_eq!(r.id, a);
    assert!(d.node(a).is_none());
    assert!(d.move_node(layer, Some(layer), 0).is_err());
}

#[test]
fn layers_and_names() {
    let mut d = Document::new(100.0, 100.0);
    let l2 = d.add_layer(None);
    assert_eq!(d.node(l2).unwrap().display_name(), "Layer 2");
    assert_eq!(d.default_layer(), Some(l2));
    assert_eq!(d.layer_color(l2), LAYER_COLORS[1].1);
}

/// #1718: a file whose ids or counters are at their type's largest value still hands out ids
/// nothing in it uses (and never 0), instead of overflowing.
#[test]
fn exhausted_ids_in_a_file_dont_run_out() {
    let (d, a, b) = doc_with_rects();
    let mut v = serde_json::to_value(&d).unwrap();
    v["next_id"] = serde_json::json!(u64::MAX);
    // Object `a` gets the largest id there is.
    fn renumber(v: &mut serde_json::Value, from: u64) {
        match v {
            serde_json::Value::Object(o) => {
                if o.get("id").and_then(serde_json::Value::as_u64) == Some(from) {
                    o.insert("id".into(), serde_json::json!(u64::MAX));
                }
                o.values_mut().for_each(|c| renumber(c, from));
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|c| renumber(c, from)),
            _ => {}
        }
    }
    renumber(&mut v["layers"], a.0);
    let mut d: Document = serde_json::from_value(v).unwrap();
    assert!(d.node(NodeId(u64::MAX)).is_some(), "the file's largest id is kept");
    d.fix_next_id();
    let fresh: Vec<NodeId> = (0..3).map(|_| d.alloc_id()).collect();
    assert!(fresh.iter().all(|id| d.node(*id).is_none() && id.0 > b.0 && id.0 < MAX_NEXT_ID), "{fresh:?}");
    assert!(fresh[0] != fresh[1] && fresh[1] != fresh[2]);
    // A counter left at the end by other means stays there rather than wrapping to 0.
    d.next_id = u64::MAX;
    assert_eq!((d.alloc_id(), d.peek_next_id()), (NodeId(u64::MAX), u64::MAX));
    d.reserve_ids(u64::MAX);
    // Artboards and graphic styles: one past the largest, else the smallest id free.
    assert_eq!(free_id([1, 2, 7].into_iter()), 8);
    assert_eq!(free_id([u32::MAX, 0, 1, 2, 4].into_iter()), 3);
    assert_eq!(free_id([u32::MAX].into_iter()), 1);
    d.artboards[0].id = u32::MAX;
    assert_eq!(d.next_artboard_id(), 1);
}

/// The ids of art that is dropped are given out again, and no id is skipped to take them back.
#[test]
fn ids_taken_back_are_given_out_again() {
    let (mut d, _, _) = doc_with_rects();
    let start = d.peek_next_id();
    let first = d.alloc_id();
    d.alloc_id();
    d.take_back_ids(start);
    assert_eq!(d.alloc_id(), first);
    let next = d.peek_next_id();
    d.take_back_ids(next + 10);
    assert_eq!(d.peek_next_id(), next);
}

#[test]
fn serde_roundtrip() {
    let (d, _, _) = doc_with_rects();
    let s = serde_json::to_string(&d).unwrap();
    let back: Document = serde_json::from_str(&s).unwrap();
    assert_eq!(back.node_count(), d.node_count());
    assert_eq!(back.peek_next_id(), d.peek_next_id());
}

#[test]
fn reid_gives_fresh_ids() {
    let (mut d, a, b) = doc_with_rects();
    let g = d.alloc_id();
    let na = (*d.remove(a).unwrap()).clone();
    let nb = (*d.remove(b).unwrap()).clone();
    let group = Node::group(g, vec![Arc::new(na), Arc::new(nb)]);
    let copy = d.reid(&group);
    assert_ne!(copy.id, g);
    let ids: Vec<NodeId> = copy.children().unwrap().iter().map(|c| c.id).collect();
    assert!(!ids.contains(&a) && !ids.contains(&b));
}

/// A copy of a frame whose first paragraph goes on from another frame starts its own, without the character
/// a repeat mark there stands for. A copy stored as art keeps both.
#[test]
fn a_copied_frame_has_a_repeat_mark_character_only_with_its_continued_paragraph() {
    let (mut d, ..) = doc_with_rects();
    let mut frame = TextObject::point(craft_geom::Point::ZERO, "\u{3005}", CharStyle::default());
    (frame.first_para_continues, frame.first_para_lead) = (true, Some('\u{6642}'));
    let frame = Node::new(d.alloc_id(), NodeKind::Text(Box::new(frame)));
    let group = Node::group(d.alloc_id(), vec![Arc::new(frame)]);
    let state = |n: &Node| match &n.children().unwrap()[0].kind {
        NodeKind::Text(t) => (t.first_para_continues, t.first_para_lead),
        _ => panic!("type"),
    };
    assert_eq!(state(&d.reid(&group)), (false, None));
    assert_eq!(state(&d.reid_stored(&group)), (true, Some('\u{6642}')));
}

/// A copy of an Image Trace object records the copies of the objects its trace made, nested ones
/// included, and not the copy of an object added to it later.
#[test]
fn reid_remaps_what_a_tracing_records_it_made() {
    let (mut d, a, b) = doc_with_rects();
    let na = (*d.remove(a).unwrap()).clone();
    let nb = (*d.remove(b).unwrap()).clone();
    let inner = d.alloc_id();
    let inner = Node::group(inner, vec![Arc::new(na)]);
    let mut tracing = Node::group(d.alloc_id(), vec![Arc::new(inner.clone()), Arc::new(nb)]);
    tracing.extras_mut().trace = Some(Box::new(serde_json::json!({"preset": "Default"})));
    tracing.set_trace_made(&crate::TraceMade::of([inner.id, a]));
    let copy = d.reid(&tracing);
    let made = copy.trace_made().unwrap();
    let ch = copy.children().unwrap();
    let (inner_copy, added_copy) = (&ch[0], &ch[1]);
    let a_copy = inner_copy.children().unwrap()[0].id;
    assert!(made.contains(inner_copy.id) && made.contains(a_copy));
    assert!(!made.contains(added_copy.id) && !made.contains(inner.id) && !made.contains(a) && !made.contains(b));
    assert_eq!(made, crate::TraceMade::of([inner_copy.id, a_copy]));
}

/// A copy of a node in the document takes the Symbol Set Density recorded for it; a node from
/// another document with the same id does not.
#[test]
fn reid_copies_the_set_density_of_the_documents_own_node() {
    let (mut d, a, _) = doc_with_rects();
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ a.0.to_string(): 2.0 }));
    let density = |d: &Document, id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).cloned();
    let own = d.node(a).cloned().unwrap();
    let copy = d.reid(&own);
    assert_eq!(density(&d, copy.id), Some(serde_json::json!(2.0)));
    let foreign = Node::group(a, vec![]);
    let copy = d.reid(&foreign);
    assert_eq!(density(&d, copy.id), None);
}

/// A copy of a set stored in a symbol's art takes the density recorded for it, also when its objects have
/// moved. While an object on a layer has the id of the set, the density recorded under that id is the
/// layer object's, and the copy takes none.
#[test]
fn reid_copies_the_density_of_a_set_in_a_symbols_art() {
    let (mut d, a, _) = doc_with_rects();
    let mut inner = d.node(a).cloned().unwrap();
    inner.id = d.alloc_id();
    let set = d.alloc_id();
    let mut art = Node::group(set, vec![Arc::new(inner)]);
    let densities = serde_json::json!({ set.0.to_string(): 2.0, a.0.to_string(): 9.0 });
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), densities);
    let density = |d: &Document, id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).cloned();
    d.symbols.push(Symbol { name: "Row".into(), art: Arc::new(art.clone()), dynamic: false });
    art.transform(craft_geom::Affine::translate((5.0, 5.0)), false);
    let copy = d.reid(&art);
    assert_eq!(density(&d, copy.id), Some(serde_json::json!(2.0)));
    // Another group with that id.
    let copy = d.reid(&Node::group(set, vec![]));
    assert_eq!(density(&d, copy.id), None);
    // The id is that of an object on a layer too.
    art.id = a;
    d.symbols.push(Symbol { name: "Pasted".into(), art: Arc::new(art.clone()), dynamic: false });
    let copy = d.reid(&art);
    assert_eq!(density(&d, copy.id), None);
}

/// Each copy of the sets nested in a symbol's art, and in an opacity mask that two of its objects share,
/// takes the density of its own source.
#[test]
fn reid_copies_the_densities_of_all_the_sets_in_a_symbols_art() {
    let (mut d, a, _) = doc_with_rects();
    let object = d.node(a).cloned().unwrap();
    let mut set = |children: Vec<Arc<Node>>| {
        let mut inner = object.clone();
        inner.id = d.alloc_id();
        let id = d.alloc_id();
        (id, Node::group(id, children.into_iter().chain([Arc::new(inner)]).collect()))
    };
    let (deep, inside) = set(vec![]);
    let (masking, mask_art) = set(vec![]);
    let (outer, mut first) = set(vec![Arc::new(inside)]);
    let (beside, mut second) = set(vec![]);
    let mask = OpacityMask::new(mask_art, true);
    first.extras_mut().mask = Some(Box::new(mask.clone()));
    second.extras_mut().mask = Some(Box::new(mask));
    let art = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second)]);
    let sources = [(outer, 2.0), (deep, 3.0), (masking, 4.0), (beside, 5.0)];
    let record: serde_json::Map<_, _> = sources.iter().map(|(id, density)| (id.0.to_string(), serde_json::json!(density))).collect();
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record.into());
    d.symbols.push(Symbol { name: "Rows".into(), art: Arc::new(art.clone()), dynamic: false });

    let copy = d.reid(&art);
    let density = |n: &Node| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(n.id.0.to_string()).cloned();
    let [first, second] = copy.children().unwrap().as_slice() else { panic!("two sets") };
    let masks = [first, second].map(|n| n.extras().mask.as_ref().unwrap().art.clone());
    let copies = [first, &first.children().unwrap()[0], &masks[0], &masks[1], second].map(|n| density(n));
    assert_eq!(copies, [2.0, 3.0, 4.0, 4.0, 5.0].map(|density| Some(serde_json::json!(density))));
}

/// A copy of a set whose instances were turned, scaled and moved together takes the density of the set on a
/// layer, and art with the same ids whose instances are closer together takes none. Art that is drawn again
/// takes none either, and the record stays as it is.
#[test]
fn reid_copies_a_density_only_to_a_set_spaced_as_the_one_it_is_recorded_for() {
    let (mut d, _, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let ids = [d.alloc_id(), d.alloc_id(), d.alloc_id()];
    let set = d.alloc_id();
    let row = |apart: f64| {
        let instance = |i: usize| {
            let xf = Affine::translate((40.0 + apart * i as f64, 30.0)) * Affine::scale(0.5);
            Arc::new(Node::new(ids[i], NodeKind::SymbolInstance { symbol: "Dot".into(), xf }))
        };
        Node::group(set, vec![instance(0), instance(1), instance(2)])
    };
    d.insert(Some(layer), usize::MAX, row(25.0)).unwrap();
    let record = serde_json::json!({ set.0.to_string(): 2.0 });
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record.clone());
    let density = |d: &Document, id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).cloned();

    let drawn = d.reid_redrawn(row(25.0));
    assert_ne!(drawn.id, set);
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY], record);

    let mut moved = row(25.0);
    moved.transform(Affine::translate((300.0, -80.0)) * craft_geom::rotate_deg(30.0) * Affine::scale(3.0), false);
    let copy = d.reid(&moved);
    assert_eq!(density(&d, copy.id), Some(serde_json::json!(2.0)));

    let copy = d.reid(&row(10.0));
    assert_eq!(density(&d, copy.id), None);
}

/// Art that a document stores with the ids of its source gets new ids for its symbol sets alone, with the
/// densities given under the old ones. The document's own set with that id keeps its density.
#[test]
fn stored_art_gets_symbol_sets_of_its_own() {
    let (mut d, a, b) = doc_with_rects();
    let set = |id: NodeId, child: u64| {
        let mut set =
            Node::group(id, vec![Arc::new(Node::new(NodeId(child), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY }))]);
        set.name = Some(SYMBOL_SET.into());
        set
    };
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ a.0.to_string(): 9.0, b.0.to_string(): 8.0 }));
    let art = Node::group(NodeId(500), vec![Arc::new(set(a, 501)), Arc::new(set(b, 502))]);
    let given = [(a, serde_json::json!(2.0))].into_iter().collect();
    let own = d.with_own_symbol_sets(&art, &given).unwrap();
    let [first, second] = own.children().unwrap().as_slice() else { panic!("two sets") };
    assert_eq!((own.id, first.children().unwrap()[0].id, second.children().unwrap()[0].id), (NodeId(500), NodeId(501), NodeId(502)));
    // Neither id is one that the art or the document has.
    assert!(first.id.0 > 502 && second.id.0 > 502 && first.id != second.id, "{:?} {:?}", first.id, second.id);
    let record = serde_json::json!({ a.0.to_string(): 9.0, b.0.to_string(): 8.0, first.id.0.to_string(): 2.0 });
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY], record);
    // Without a symbol set the art stays as it is.
    assert!(d.with_own_symbol_sets(&Node::group(a, vec![]), &given).is_none());
}

/// Art for a brush with the ids of a symbol set on a layer has the density of that set only when it holds
/// instances of the same symbols.
#[test]
fn a_set_for_a_brush_has_the_density_of_a_set_of_the_same_symbols() {
    let set_of = |symbol: &str| {
        let instance = Node::new(NodeId(501), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut set = Node::group(NodeId(500), vec![Arc::new(instance)]);
        set.name = Some(SYMBOL_SET.into());
        set
    };
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, set_of("Dot")).unwrap();
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"500": 2.0}));
    let own = [(NodeId(500), serde_json::json!(2.0))].into_iter().collect();
    assert_eq!(d.set_densities_for_brush(&set_of("Dot")), own);
    assert!(d.set_densities_for_brush(&set_of("Star")).is_empty());
}

/// A renamed symbol takes its size and its options along as they are stored, also one that can't be read. What is stored
/// under its new name goes, and the settings of other symbols stay.
#[test]
fn a_renamed_symbol_takes_its_stored_settings_along() {
    use serde_json::json;

    let mut d = Document::new(100.0, 100.0);
    d.unknown.insert(SYMBOL_REGISTRATION.into(), json!({ "A": "later", "B": 0, "C": 8 }));
    d.unknown.insert(SYMBOL_EXPORT_TYPE.into(), json!({ "B": "graphic" }));
    let variant = json!({ "of": "Card", "swaps": [], "later": true });
    d.unknown.insert(SYMBOL_VARIANTS.into(), json!({ "A": variant }));
    d.rename_symbol_settings("A", "B");
    assert_eq!(d.unknown.get(SYMBOL_REGISTRATION), Some(&json!({ "B": "later", "C": 8 })));
    assert_eq!(d.unknown.get(SYMBOL_EXPORT_TYPE), None, "no symbol has one now");
    assert_eq!(d.unknown.get(SYMBOL_VARIANTS), Some(&json!({ "B": variant })));
    let before = d.clone();
    d.rename_symbol_settings("C", "C");
    assert_eq!(d, before);
}

/// A symbol set in a key of a blend with random Transform effects keeps its id in stored art. It gets the density
/// given for it, but not over another density under that id or for another object of the document with it, also
/// not for a set of another symbol whose instances have the same ids and places.
#[test]
fn a_symbol_set_that_keeps_its_id_gets_its_density_while_the_id_is_free() {
    let set_of = |symbol: &str, child: u64| {
        let instance = Node::new(NodeId(child), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let mut set = Node::group(NodeId(500), vec![Arc::new(instance)]);
        set.name = Some(SYMBOL_SET.into());
        Arc::new(set)
    };
    let set = |child: u64| set_of("Dot", child);
    let square = |id: u64| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
    let mut random = square(502);
    let params = serde_json::json!({"random": true, "moveH": 100});
    random.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params, visible: true });
    let keys = vec![Arc::new(Node::group(NodeId(503), vec![set(501), Arc::new(random)])), Arc::new(square(504))];
    let blend = Node::new(NodeId(505), NodeKind::Blend { children: keys, spec: Box::default() });
    let given = [(NodeId(500), serde_json::json!(2.0))].into_iter().collect();
    let density_in = |mut d: Document| {
        let own = d.with_own_symbol_sets(&blend, &given).unwrap();
        assert_eq!(own.children().unwrap()[0].children().unwrap()[0].id, NodeId(500), "the random values come from the ids");
        d.unknown.get(Document::SYMBOL_SET_DENSITY_KEY).and_then(|record| record.get("500")).cloned()
    };
    let free = Document::new(100.0, 100.0);
    let mut recorded = free.clone();
    recorded.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"500": 9.0}));
    let stored = |art: Arc<Node>| {
        let mut d = free.clone();
        d.symbols.push(Symbol { name: "Stored".into(), art, dynamic: false });
        d
    };
    let mut in_brush = free.clone();
    in_brush.unknown.insert("brushes".into(), serde_json::json!([{"name": "Spray", "art": *set(601)}]));
    let mut tag_in_brush = free.clone();
    tag_in_brush.unknown.insert("brushes".into(), serde_json::json!([{"name": "Spray", "art": {"tags": [{"id": 500, "name": "Tag"}]}}]));
    let found = [free.clone(), recorded, stored(set(501)), stored(set(601)), stored(set_of("Star", 501)), in_brush, tag_in_brush].map(density_in);
    let wanted = [Some(2.0), Some(9.0), Some(2.0), None, None, None, Some(2.0)];
    assert_eq!(found, wanted.map(|density| density.map(|density| serde_json::json!(density))));
}

/// A set that a graph draws can come from either of two designs with the same instances: it has their density
/// when it is one, and none when the designs have different ones.
#[test]
fn a_graph_set_has_no_density_when_its_designs_differ() {
    let set = |id: u64| {
        let instance = Node::new(NodeId(id + 1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
        let mut set = Node::group(NodeId(id), vec![Arc::new(instance)]);
        set.name = Some(SYMBOL_SET.into());
        Arc::new(set)
    };
    let mut d = Document::new(100.0, 100.0);
    d.graph_designs.extend([("Dots", 500), ("Spots", 510)].map(|(name, id)| GraphDesign { name: name.into(), art: set(id) }));
    let mut graph = Node::group(NodeId(520), vec![set(530)]);
    let series_markers = vec![Some("Dots".into()), Some("Spots".into())];
    graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers, ..Default::default() }));
    for (spots, want) in [(2.0, Some(2.0)), (3.0, None)] {
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"500": 2.0, "510": spots}));
        assert_eq!(d.graph_set_densities(&graph).get(&NodeId(530)).and_then(serde_json::Value::as_f64), want);
    }
}

/// Ungroup finds the density for each of many sets of one symbol in a graph with a single comparison when the
/// sets of the design all have it, and with two when they have different ones.
#[test]
fn the_sets_of_a_large_graph_design_are_not_all_compared() {
    use super::document_guides::SPACINGS_COMPARED;
    let sets = |first: u64| {
        let set = |id: u64| {
            let instance = Node::new(NodeId(id + 1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((id as f64, 0.0)) });
            let mut set = Node::group(NodeId(id), vec![Arc::new(instance)]);
            set.name = Some(SYMBOL_SET.into());
            Arc::new(set)
        };
        (0..50).map(|i| set(first + 2 * i)).collect::<Vec<_>>()
    };
    let mut d = Document::new(100.0, 100.0);
    d.graph_designs.push(GraphDesign { name: "Dots".into(), art: Arc::new(Node::group(NodeId(400), sets(500))) });
    let mut graph = Node::group(NodeId(401), sets(1000));
    graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Dots".into())], ..Default::default() }));
    for (last, found, compared) in [(2.0, 50, 50), (3.0, 0, 100)] {
        let density = |i: u64| if i == 49 { last } else { 2.0 };
        let record: serde_json::Map<_, _> = (0..50).map(|i| ((500 + 2 * i).to_string(), serde_json::json!(density(i)))).collect();
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record.into());
        SPACINGS_COMPARED.with(|n| n.set(0));
        assert_eq!(d.graph_set_densities(&graph).len(), found, "{last}");
        assert_eq!(SPACINGS_COMPARED.with(std::cell::Cell::get), compared, "{last}");
    }
}

/// The densities of two copies of one art are compared by the places of their sets, also in opacity masks,
/// whether or not the objects of a copy share a mask. A set without a density is like another without one.
#[test]
fn set_densities_are_compared_by_the_places_of_the_sets() {
    let set = |id: u64| {
        let mut set = Node::group(NodeId(id), vec![]);
        set.name = Some(SYMBOL_SET.into());
        set
    };
    let masked = |id: u64, mask: &OpacityMask| {
        let mut n = Node::group(NodeId(id), vec![]);
        n.extras_mut().mask = Some(Box::new(mask.clone()));
        Arc::new(n)
    };
    let shared = OpacityMask::new(set(501), true);
    let ours = Node::group(NodeId(500), vec![masked(502, &shared), masked(503, &shared), Arc::new(set(504))]);
    let apart = [601, 605].map(|id| OpacityMask::new(set(id), true));
    let theirs = Node::group(NodeId(600), vec![masked(602, &apart[0]), masked(603, &apart[1]), Arc::new(set(604))]);
    let mut d = Document::new(100.0, 100.0);
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({"501": 2.0}));
    for (densities, same) in [
        (vec![(601, 2.0), (605, 2.0)], true),
        (vec![(601, 2.0), (605, 9.0)], false),
        (vec![(601, 2.0)], false),
        (vec![(601, 2.0), (605, 2.0), (604, 5.0)], false),
        (vec![], false),
    ] {
        let given = densities.iter().map(|&(id, density)| (NodeId(id), serde_json::json!(density))).collect();
        assert_eq!(d.has_set_densities([(&ours, &theirs)], &given), same, "{densities:?}");
    }
    let whole = [601, 605].map(|id| (NodeId(id), serde_json::json!(2))).into_iter().collect();
    assert!(d.has_set_densities([(&ours, &theirs)], &whole), "2 is 2.0");
}

/// The set in art gets no id that the art keeps, also when the ids after the highest one in the lower half of
/// the range are in the upper half. It keeps its id when the art has the last one the document could give.
#[test]
fn the_new_id_of_a_stored_set_is_not_one_that_the_art_keeps() {
    let (mut d, _, _) = doc_with_rects();
    let half = 1 << 61;
    let mut set = Node::group(NodeId(half - 1), vec![]);
    set.name = Some(SYMBOL_SET.into());
    let set = Arc::new(set);
    let own = d.with_own_symbol_sets(&Node::group(NodeId(half), vec![set.clone()]), &Default::default()).unwrap();
    assert_eq!((own.id, own.children().unwrap()[0].id), (NodeId(half), NodeId(half + 1)));

    let last = (1 << 62) - 1;
    d.raise_next_id(last);
    assert!(d.with_own_symbol_sets(&Node::group(NodeId(last), vec![set]), &Default::default()).is_none());
    assert_eq!(d.ids_left(), 1);
}

/// The set in art with an id at the end of the range gets an id of its own, and the document keeps ids to give out.
#[test]
fn stored_art_with_an_id_at_the_end_of_the_range_leaves_the_document_ids() {
    let (mut d, a, _) = doc_with_rects();
    let last = NodeId((1 << 62) - 1);
    let mut set = Node::group(a, vec![]);
    set.name = Some(SYMBOL_SET.into());
    let left = d.ids_left();
    let own = d.with_own_symbol_sets(&Node::group(last, vec![Arc::new(set)]), &[(a, serde_json::json!(2.0))].into_iter().collect()).unwrap();
    let set = own.children().unwrap()[0].id;
    assert_eq!(own.id, last);
    assert!(set != a && set != last, "{set:?}");
    assert_eq!(d.ids_left(), left - 1);
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY], serde_json::json!({ set.0.to_string(): 2.0 }));
}

/// A second copy of a set that is not in the document yet takes the density recorded for the first. A set with an
/// id from before takes none, since the record under that id is of another set.
#[test]
fn a_copy_of_a_set_a_command_made_keeps_its_density() {
    let (mut d, _, _) = doc_with_rects();
    let earlier = d.alloc_id();
    let first = d.peek_next_id();
    let made = d.alloc_id();
    let set = |id: NodeId| {
        let mut set = Node::group(id, vec![]);
        set.name = Some(SYMBOL_SET.into());
        Arc::new(set)
    };
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ earlier.0.to_string(): 9.0, made.0.to_string(): 2.0 }));
    let art = Node::group(NodeId(0), vec![set(earlier), set(made)]);
    let copy = d.reid_made(first, art, Document::reid_drawn);
    let density = |id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).and_then(serde_json::Value::as_f64);
    let copies: Vec<NodeId> = copy.children().unwrap().iter().map(|c| c.id).collect();
    assert!(!copies.contains(&earlier) && !copies.contains(&made), "{copies:?}");
    assert_eq!(copies.iter().map(|id| density(*id)).collect::<Vec<_>>(), [None, Some(2.0)]);
}

/// Each copy that a live object draws of its set takes the density of the set, moved, turned or scaled. A set
/// with that id whose instances are at other distances takes none.
#[test]
fn each_drawn_copy_of_a_set_keeps_its_density() {
    let (mut d, _, _) = doc_with_rects();
    let ids = [d.alloc_id(), d.alloc_id(), d.alloc_id()];
    let set = |gap: f64, placed: Affine| {
        let dot =
            |id: NodeId, x: f64| Arc::new(Node::new(id, NodeKind::SymbolInstance { symbol: "Dot".into(), xf: placed * Affine::translate((x, 0.0)) }));
        let mut set = Node::group(ids[0], vec![dot(ids[1], 0.0), dot(ids[2], gap)]);
        set.name = Some(SYMBOL_SET.into());
        Arc::new(set)
    };
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ ids[0].0.to_string(): 2.0 }));
    let source = Node::group(d.alloc_id(), vec![set(10.0, Affine::IDENTITY)]);
    let turned = Affine::translate((40.0, 7.0)) * Affine::rotate(1.0) * Affine::scale(3.0);
    let drawn = Node::group(d.alloc_id(), vec![set(10.0, Affine::IDENTITY), set(10.0, turned), set(25.0, Affine::IDENTITY)]);
    let copy = d.reid_placed_copies(&source, drawn, Document::reid_drawn);
    let density = |id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).and_then(serde_json::Value::as_f64);
    let copies: Vec<NodeId> = copy.children().unwrap().iter().map(|c| c.id).collect();
    assert!(!copies.contains(&ids[0]), "{copies:?}");
    assert_eq!(copies.iter().map(|id| density(*id)).collect::<Vec<_>>(), [Some(2.0), Some(2.0), None]);
}

/// The copy of a set takes its density also when the transform of an instance has no inverse.
#[test]
fn reid_copies_the_density_of_a_set_with_a_flat_instance() {
    let (mut d, _, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let flat = Affine::new([0.0, 0.0, 0.0, 1.0, 20.0, 30.0]);
    // Of two flat instances, and of a flat one with another that has an inverse.
    for (second, moved) in [(flat, false), (Affine::translate((60.0, 30.0)), true)] {
        let instances = [flat, second].map(|xf| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf })));
        let mut set = Node::group(d.alloc_id(), instances.to_vec());
        d.insert(Some(layer), usize::MAX, set.clone()).unwrap();
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ set.id.0.to_string(): 2.0 }));
        if moved {
            set.transform(craft_geom::rotate_deg(30.0) * Affine::scale(3.0), false);
        }
        let copy = d.reid(&set);
        let density = d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(copy.id.0.to_string());
        assert_eq!(density, Some(&serde_json::json!(2.0)), "moved: {moved}");
    }
}

/// Far from the origin too, a copy takes a density only when its instances are as far apart as those of the
/// set it is recorded for.
#[test]
fn reid_compares_the_spacing_of_sets_far_from_the_origin() {
    let (mut d, _, _) = doc_with_rects();
    let layer = d.layers[0].id;
    let ids = [d.alloc_id(), d.alloc_id(), d.alloc_id()];
    let set = d.alloc_id();
    let row = |apart: f64| {
        let instance = |i: usize| {
            let xf = Affine::translate((1e8 + apart * i as f64, 1e8)) * Affine::scale(0.5);
            Arc::new(Node::new(ids[i], NodeKind::SymbolInstance { symbol: "Dot".into(), xf }))
        };
        Node::group(set, vec![instance(0), instance(1), instance(2)])
    };
    d.insert(Some(layer), usize::MAX, row(10.0)).unwrap();
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ set.0.to_string(): 2.0 }));
    let density = |d: &Document, id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).cloned();

    let copy = d.reid(&row(25.0));
    assert_eq!(density(&d, copy.id), None);

    let mut moved = row(10.0);
    moved.transform(Affine::translate((300.0, -80.0)) * craft_geom::rotate_deg(30.0) * Affine::scale(3.0), false);
    let copy = d.reid(&moved);
    assert_eq!(density(&d, copy.id), Some(serde_json::json!(2.0)));
}

/// The art that takes the id of a symbol instance takes its density along, and leaves the record of another
/// object with that id on a layer.
#[test]
fn take_instance_id_moves_the_density_to_the_id_of_the_instance() {
    let (mut d, a, _) = doc_with_rects();
    let instance = d.alloc_id();
    for (id, was, now) in [(instance, None, 2.0), (a, Some(7.0), 7.0)] {
        let made = d.alloc_id();
        let mut record = serde_json::Map::new();
        record.insert(made.0.to_string(), serde_json::json!(2.0));
        if let Some(was) = was {
            record.insert(id.0.to_string(), serde_json::json!(was));
        }
        d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record.into());
        let mut art = Node::group(made, vec![]);
        d.take_instance_id(&mut art, id);
        assert_eq!(art.id, id);
        assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY], serde_json::json!({ id.0.to_string(): now }));
    }
}

/// The copy of a set in an object's opacity mask takes the density recorded for the set.
#[test]
fn carry_set_densities_follows_an_opacity_mask() {
    let (mut d, a, _) = doc_with_rects();
    let set = d.alloc_id();
    let mut masked = d.node(a).cloned().unwrap();
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(set, vec![]), true)));
    let copy = d.reid(&masked);
    d.carry_set_densities(&masked, &copy, &[(set, serde_json::json!(7.0))].into_iter().collect());
    let art = copy.extras().mask.as_ref().unwrap().art.id;
    assert_ne!(art, set);
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(art.0.to_string()), Some(&serde_json::json!(7.0)));
}

/// The copy of a symbol set in an object's opacity mask takes the density of the set and keeps the paragraph
/// that goes on from another frame.
#[test]
fn a_copied_opacity_mask_keeps_densities_and_continued_paragraphs() {
    let (mut d, a, _) = doc_with_rects();
    let mut frame = TextObject::point(craft_geom::Point::ZERO, "Rest", CharStyle::default());
    frame.first_para_continues = true;
    let frame = Node::new(d.alloc_id(), NodeKind::Text(Box::new(frame)));
    let set = d.alloc_id();
    d.node_mut(a).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(set, vec![Arc::new(frame)]), true)));
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ set.0.to_string(): 7.0 }));
    let masked = d.node(a).cloned().unwrap();
    let copy = d.reid(&masked);
    let art = &copy.extras().mask.as_ref().unwrap().art;
    assert_ne!(art.id, set);
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(art.id.0.to_string()), Some(&serde_json::json!(7.0)));
    assert!(matches!(&art.children().unwrap()[0].kind, NodeKind::Text(t) if t.first_para_continues));
}

/// A pasted copy and its descendants take the densities recorded at Copy, and none where Copy
/// recorded none, whatever [`Document::reid`] found for an identical node in the document.
#[test]
fn carry_set_densities_gives_the_densities_recorded_at_copy() {
    let (mut d, a, b) = doc_with_rects();
    d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), serde_json::json!({ a.0.to_string(): 2.0 }));
    let density = |d: &Document, id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(id.0.to_string()).cloned();
    let (na, nb) = (d.node(a).cloned().unwrap(), d.node(b).cloned().unwrap());
    // Copy recorded nothing for `a`: the copy reid gave a density loses it.
    let copy = d.reid(&na);
    assert_eq!(density(&d, copy.id), Some(serde_json::json!(2.0)));
    d.carry_set_densities(&na, &copy, &Default::default());
    assert_eq!(density(&d, copy.id), None);
    // Copy recorded 7 for `b` inside a group: the group's copy has none, and `b`'s copy has 7.
    let g = d.alloc_id();
    let group = Node::group(g, vec![Arc::new(nb)]);
    let copy = d.reid(&group);
    d.carry_set_densities(&group, &copy, &[(b, serde_json::json!(7.0))].into_iter().collect());
    let inner = copy.children().unwrap()[0].id;
    assert_eq!((density(&d, copy.id), density(&d, inner)), (None, Some(serde_json::json!(7.0))));
}

#[test]
fn setup_round_trips_and_old_files_load() {
    let (mut d, _, _) = doc_with_rects();
    // A document without a setup writes no `setup` key (old readers and files stay unchanged).
    assert!(!serde_json::to_string(&d).unwrap().contains("\"setup\""));
    d.setup.bleed = [9.0, 9.0, 0.0, 18.0];
    d.setup.grid_size = GridSize::Large;
    d.setup.typographers_quotes = false;
    d.setup.quotes = setup::language_quotes("German").unwrap();
    d.setup.flattener_preset = Some("High Resolution".into());
    d.setup.background = Background::White;
    d.setup.export_text = ExportText::Appearance;
    let back: Document = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert_eq!(back.setup, d.setup);
    // Files written before Document Setup existed load with the defaults.
    let mut v = serde_json::to_value(&d).unwrap();
    v.as_object_mut().unwrap().remove("setup");
    let old: Document = serde_json::from_value(v).unwrap();
    assert_eq!(old.setup, DocSetup::default());
}

#[test]
fn char_position_round_trips() {
    let st =
        CharStyle { position: CharPosition::Subscript(ScriptMetrics { size: 50.0, position: 20.0 }), small_caps: Some(75.0), ..CharStyle::default() };
    let v = serde_json::to_value(&st).unwrap();
    assert_eq!(v["position"], serde_json::json!({"kind": "subscript", "size": 50.0, "position": 20.0}));
    assert_eq!(serde_json::from_value::<CharStyle>(v).unwrap(), st);
    let plain = serde_json::to_value(CharStyle::default()).unwrap();
    assert!(plain.get("position").is_none() && plain.get("small_caps").is_none());
    let (scale, shift) = CharPosition::Subscript(ScriptMetrics::DEFAULT).scale_shift(10.0);
    assert!((scale - 0.583).abs() < 1e-9 && (shift + 3.33).abs() < 1e-9);
}

#[test]
fn optical_kerning_round_trips_and_old_style_defaults_to_auto() {
    let st = CharStyle { optical_kerning: true, kerning: Some(120.0), ..CharStyle::default() };
    let value = serde_json::to_value(&st).unwrap();
    assert_eq!(value["opticalKerning"], true);
    assert_eq!(serde_json::from_value::<CharStyle>(value.clone()).unwrap(), st);
    let mut old = value;
    old.as_object_mut().unwrap().remove("opticalKerning");
    assert!(!serde_json::from_value::<CharStyle>(old).unwrap().optical_kerning);
    assert!(serde_json::to_value(CharStyle::default()).unwrap().get("opticalKerning").is_none());
}

#[test]
fn units() {
    assert_eq!(Unit::Inches.parse("1"), Some(72.0));
    assert_eq!(Unit::Points.parse("1in"), Some(72.0));
    assert_eq!(Unit::Points.parse("10 mm").map(|v| (v * 1000.0).round()), Some(28346.0));
    assert_eq!(Unit::Points.parse("2p6"), Some(30.0));
    assert_eq!(Unit::Points.parse("10+5"), Some(15.0));
    assert_eq!(Unit::Points.parse("100/4"), Some(25.0));
    assert_eq!(Unit::Points.parse("-5"), Some(-5.0));
    assert_eq!(Unit::Points.parse("abc"), None);
    assert_eq!(Unit::Points.format(12.5), "12.5 pt");
    assert_eq!(Unit::Inches.format(144.0), "2 in");
}

#[test]
fn negative_picas_and_points_sign_applies_to_whole_value() {
    assert_eq!(Unit::Points.parse("-2p6"), Some(-30.0));
    assert_eq!(Unit::Points.parse("-0p6"), Some(-6.0));
    assert_eq!(Unit::Points.parse("-2p"), Some(-24.0));
    assert_eq!(Unit::Points.parse("2p6"), Some(30.0));
}

#[test]
fn positive_picas_and_points_accept_leading_sign() {
    for unit in [Unit::Points, Unit::Picas, Unit::Millimeters] {
        for (input, expected) in [("+2p6", 30.0), ("+0p6", 6.0), (" +2p6 ", 30.0), ("+.5p6", 12.0), ("+2.5p.5", 30.5), ("+2p6+1pt", 31.0)] {
            assert_eq!(unit.parse(input), Some(expected), "{input}");
        }
    }
}

#[test]
fn pica_form_rejects_exponent_notation() {
    for s in ["1e5p", "infp", "nanp", "infp3", "1p1e2"] {
        assert_eq!(Unit::Points.parse(s), None, "{s}");
    }
}

/// Symbol editing of symbol "S" on `layer`.
fn symbol_edit_on(layer: NodeId) -> SymbolEdit {
    SymbolEdit {
        symbol: "S".into(),
        layer,
        instance: None,
        xf: Affine::IDENTITY,
        group: false,
        changed: false,
        back_isolation: None,
        back_layer: None,
    }
}

/// The opacity-mask and symbol editing layers are left out of the saved document wherever they
/// are, also when `layer.move` made them sublayers of another layer.
#[test]
fn edit_mode_layers_are_dropped_as_sublayers_too() {
    let mut d = Document::new(612.0, 792.0);
    let host = d.layers[0].id;
    let mask = d.add_layer(Some("Mask"));
    let symbol = d.add_layer(Some("Symbol"));
    d.move_node(mask, Some(host), 0).unwrap();
    d.move_node(symbol, Some(host), usize::MAX).unwrap();
    let object = d.alloc_id();
    d.mask_edit = Some(MaskEdit { object, layer: mask });
    d.symbol_edit = Some(symbol_edit_on(symbol));
    let saved = d.without_edit_modes();
    assert!(saved.node(mask).is_none(), "the mask editing layer is left out");
    assert!(saved.node(symbol).is_none(), "the symbol editing layer is left out");
    assert!(saved.node(host).is_some_and(|l| l.children().is_some_and(|c| c.is_empty())));
    assert!(saved.mask_edit.is_none() && saved.symbol_edit.is_none());
}

/// A copy that keeps the editing layers holds them after the edit modes are left out. It is a knockout page
/// only when the document is one and all layers in the copy were drawn on that page: the layer of an edited
/// symbol is, and the layer of an edited opacity mask is not.
#[test]
fn a_copy_that_keeps_the_editing_layers_leaves_the_modes() {
    for knockout in [false, true] {
        for (mode, with_page_art, on_page) in
            [("mask", false, false), ("mask", true, false), ("symbol", false, true), ("symbol", true, true), ("none", false, true)]
        {
            let what = format!("{mode}, page art {with_page_art}, knockout {knockout}");
            let mut d = Document::new(100.0, 100.0);
            let layer = d.add_layer(Some("Editing"));
            d.page_knockout = knockout;
            match mode {
                "mask" => d.mask_edit = Some(MaskEdit { object: NodeId(99), layer }),
                "symbol" => d.symbol_edit = Some(symbol_edit_on(layer)),
                _ => {}
            }
            if !with_page_art {
                d.layers.retain(|l| l.id == layer);
            }
            let held: Vec<NodeId> = d.layers.iter().map(|l| l.id).collect();
            assert!(held.contains(&layer), "{what}");
            d.keep_edit_layers();
            assert!(d.mask_edit.is_none() && d.symbol_edit.is_none(), "{what}");
            assert_eq!(d.without_edit_modes().layers.iter().map(|l| l.id).collect::<Vec<_>>(), held, "{what}");
            assert_eq!(d.page_knockout, knockout && on_page, "{what}");
        }
    }
}

/// In a copy of a knockout page with the layer of an edited opacity mask, the layers of the page knock each
/// other out and the layer of the mask knocks nothing out. A layer that sets Knockout Group itself keeps that.
#[test]
fn the_layer_of_an_edited_mask_stays_out_of_the_knockout_of_the_page_in_a_copy() {
    let editing = |own: &[Knockout], mask_at: usize| {
        let mut d = Document::new(100.0, 100.0);
        d.layers.clear();
        for knockout in own {
            let id = d.add_layer(None);
            d.node_mut(id).unwrap().knockout = *knockout;
        }
        let page: Vec<NodeId> = d.layers.iter().map(|l| l.id).collect();
        let layer = d.add_layer(Some("Mask"));
        d.layers[mask_at..].rotate_right(1);
        d.page_knockout = true;
        d.mask_edit = Some(MaskEdit { object: NodeId(99), layer });
        d.keep_edit_layers();
        assert!(!d.page_knockout);
        assert_eq!(d.layers.len(), 2, "what holds the page, and the mask");
        let mask_index = usize::from(mask_at != 0);
        assert_eq!((d.layers[mask_index].id, d.layers[mask_index].knockout), (layer, Knockout::Neutral));
        (d.layers[1 - mask_index].clone(), page)
    };
    for (own, want) in [(Knockout::Neutral, Knockout::On), (Knockout::On, Knockout::On), (Knockout::Off, Knockout::Off)] {
        for mask_at in [0, 1] {
            let (layer, page) = editing(&[own], mask_at);
            assert_eq!((layer.id, layer.knockout), (page[0], want), "{own:?}, {mask_at}");
        }
    }
    // Also when the layer of the mask was moved between those of the page.
    for mask_at in [0, 1, 2] {
        let (layer, page) = editing(&[Knockout::Neutral, Knockout::Off], mask_at);
        assert!(layer.is_layer() && !page.contains(&layer.id), "{mask_at}");
        assert_eq!(layer.knockout, Knockout::On, "{mask_at}");
        let held: Vec<_> = layer.children().unwrap().iter().map(|l| (l.id, l.knockout)).collect();
        assert_eq!(held, [(page[0], Knockout::Neutral), (page[1], Knockout::Off)], "{mask_at}");
    }
}

/// A symbol instance whose override paints the clipping path of its symbol's art holds art, wherever
/// the path lies among its clip's members; one whose override paints another member doesn't by that.
#[test]
fn an_instance_that_paints_its_symbols_clipping_path_holds_art() {
    use vectorcraft_color::{Color, Paint};

    for mask_at in [0, 1] {
        let mut mask = Node::path(NodeId(11), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        mask.set_clipping_path(true);
        let mut children = vec![Arc::new(Node::group(NodeId(12), vec![]))];
        children.insert(mask_at, Arc::new(mask));
        let art = Node::new(NodeId(10), NodeKind::Group { children, clip: true });
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { name: "s".into(), art: Arc::new(art), dynamic: true });
        for painted in [0, 1] {
            let mut inst = Node::new(NodeId(20), NodeKind::SymbolInstance { symbol: "s".into(), xf: Default::default() });
            let fill = Some(Paint::solid(Color::BLACK));
            inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![painted as u32], fill, ..Default::default() }];
            assert_eq!(d.symbol_boxes().holds_art(&inst, &mut Default::default()), painted == mask_at, "{mask_at} {painted}");
        }
    }
}

/// A template layer is emptied for output when a layer or group that holds it, at any depth, has a
/// visible fill, stroke or effect; it keeps its place. Without one, the document is borrowed.
#[test]
fn template_sublayers_are_emptied_under_an_appearance() {
    let mut d = Document::new(100.0, 100.0);
    let art = d.layers[0].id;
    let [plain, notes, top] = ["Plain", "Notes", "Top"].map(|name| d.add_layer(Some(name)));
    d.move_node(plain, Some(art), 0).unwrap();
    d.move_node(notes, Some(plain), 0).unwrap();
    for layer in [notes, top, plain] {
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        d.insert(Some(layer), usize::MAX, square).unwrap();
    }
    for layer in [notes, top] {
        if let NodeKind::Layer { template, .. } = &mut d.node_mut(layer).unwrap().kind {
            *template = true;
        }
    }
    let held = |d: &Document, layer| d.node(layer).unwrap().children().unwrap().len();
    assert!(matches!(d.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "no appearance reads the template");
    // An effect whose eye is off reads nothing.
    let mut effect = Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: false };
    d.node_mut(art).unwrap().appearance.effects.push(effect.clone());
    assert!(matches!(d.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "the effect is hidden");
    effect.visible = true;
    d.node_mut(art).unwrap().appearance.effects = vec![effect];
    let out = d.without_template_sublayers().into_owned();
    assert_eq!((held(&out, notes), held(&out, top), held(&out, plain)), (0, 1, 2));
    let emptied = out.node(notes).unwrap();
    assert!(emptied.is_template() && !emptied.visible);
    assert_eq!(out.node(plain).unwrap().children().unwrap()[0].id, notes, "it keeps its place");
    assert_eq!(held(&d, notes), 1, "the document is not changed");
    assert!(matches!(out.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "nothing is left to empty");
    // A hidden template layer without art still loses its appearance and its opacity mask.
    for masked in [false, true] {
        let mut hidden = out.clone();
        let shape = Node::path(hidden.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let layer = hidden.node_mut(notes).unwrap();
        if masked {
            layer.extras_mut().mask = Some(Box::new(OpacityMask::new(shape, true)));
        } else {
            layer.appearance.effects = out.node(art).unwrap().appearance.effects.clone();
        }
        let out = hidden.without_template_sublayers();
        let bare = out.node(notes).unwrap();
        assert!(bare.appearance.effects.is_empty() && bare.extras().mask.is_none(), "masked: {masked}");
    }
    // The layer with the effect is a template itself.
    let mut nested = d.clone();
    if let NodeKind::Layer { template, .. } = &mut nested.node_mut(art).unwrap().kind {
        *template = true;
    }
    let out = nested.without_template_sublayers().into_owned();
    assert_eq!((held(&out, art), held(&out, plain), held(&out, notes)), (held(&d, art), 2, 0));
    assert!(out.node(art).unwrap().visible && !out.node(notes).unwrap().visible);
    // Every template layer, with or without an appearance around it.
    let effects = std::mem::take(&mut d.node_mut(art).unwrap().appearance.effects);
    let out = d.without_template_layers().into_owned();
    assert_eq!((held(&out, notes), held(&out, top), held(&out, plain)), (0, 0, 2));
    assert!(matches!(out.without_template_layers(), std::borrow::Cow::Borrowed(_)), "no template layer has art");
    // A layer with an effect inside a template layer: the outer layer keeps its art, the inner
    // template sublayer does not.
    d.move_node(plain, Some(top), 0).unwrap();
    d.node_mut(plain).unwrap().appearance.effects = effects;
    let out = d.without_template_sublayers().into_owned();
    assert_eq!((held(&out, notes), held(&out, top), held(&out, plain)), (0, 2, 2));
}

/// What holds the masked object of
/// [`template_sublayers_of_opacity_masks_are_emptied_under_the_masks_own_appearance`] as its first
/// member.
#[derive(Clone, Copy, Debug, PartialEq)]
enum MaskedIn {
    Layer,
    Blend,
    /// A clipping group, whose clipping path the object is.
    ClipGroup,
    /// A clipping group, whose clipping path is a group that holds the object.
    ClipPieces,
}

/// The art of an opacity mask, on an object at any depth, on a clipping path and on a piece of one, is
/// a tree of its own: its template sublayers are emptied when a group in the mask has an appearance,
/// and the appearance of the masked object and of the layer that holds it don't count.
#[test]
fn template_sublayers_of_opacity_masks_are_emptied_under_the_masks_own_appearance() {
    use vectorcraft_color::Paint;
    let doc = |fill_mask: bool, fill_layer: bool, holder: MaskedIn| {
        let red = || Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red());
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
            *template = true;
            children.push(Arc::new(square(&mut d)));
        }
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(notes)]);
        if fill_mask {
            art.appearance = red().into();
        }
        let mut masked = square(&mut d);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        if holder == MaskedIn::ClipPieces {
            masked = Node::group(d.alloc_id(), vec![Arc::new(masked)]);
        }
        if holder != MaskedIn::Layer {
            let children = vec![Arc::new(masked), Arc::new(square(&mut d))];
            let kind = match holder {
                MaskedIn::Blend => NodeKind::Blend { children, spec: Default::default() },
                _ => NodeKind::Group { children, clip: true },
            };
            masked = Node::new(d.alloc_id(), kind);
        }
        d.insert(Some(layer), 0, masked).unwrap();
        if fill_layer {
            d.node_mut(layer).unwrap().appearance = red().into();
        }
        d
    };
    let held = |d: &Document| {
        let mut masked = &d.layers[0].children().unwrap()[0];
        while masked.extras().mask.is_none() {
            masked = &masked.children().unwrap()[0];
        }
        masked.extras().mask.as_ref().unwrap().art.children().unwrap()[0].children().unwrap().len()
    };
    for holder in [MaskedIn::Layer, MaskedIn::Blend, MaskedIn::ClipGroup, MaskedIn::ClipPieces] {
        let read = doc(true, false, holder);
        assert_eq!((held(&read), held(&read.without_template_sublayers())), (1, 0), "in {holder:?}");
        for fill_layer in [false, true] {
            let unread = doc(false, fill_layer, holder);
            assert!(matches!(unread.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "in {holder:?}: the mask has no appearance");
            // A blend that holds other art is as `without_template_sublayers` has it.
            let kept = usize::from(holder == MaskedIn::Blend);
            assert_eq!(held(&unread.without_template_layers()), kept, "in {holder:?}: every template layer is emptied");
        }
    }
}

/// The template sublayer of a filled layer in the art of an opacity mask is emptied, in the mask of a
/// path, of a group and of a clipping path. The fill of the layer that holds the masked object
/// doesn't read it.
#[test]
fn template_sublayers_in_opacity_masks_are_emptied() {
    use vectorcraft_color::{Color, Paint};
    let square = |d: &mut Document| {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
    };
    let fill = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    for masked in ["path", "group", "clipping path"] {
        let mut d = Document::new(100.0, 100.0);
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
            *template = true;
            children.push(square(&mut d));
        }
        let art = Node::group(d.alloc_id(), vec![square(&mut d), Arc::new(notes)]);
        let mut shown = Node::clone(&square(&mut d));
        if masked == "group" {
            shown = Node::group(d.alloc_id(), vec![Arc::new(shown)]);
        }
        shown.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        let (layer, id) = (d.layers[0].id, shown.id);
        if masked == "clipping path" {
            shown = Node::group(d.alloc_id(), vec![Arc::new(shown), square(&mut d)]);
            if let NodeKind::Group { clip, .. } = &mut shown.kind {
                *clip = true;
            }
        }
        d.insert(Some(layer), 0, shown).unwrap();
        d.node_mut(layer).unwrap().appearance = fill();
        assert!(matches!(d.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "{masked}: nothing reads the template");
        if let Some(mask) = &mut d.node_mut(id).unwrap().extras_mut().mask {
            Arc::make_mut(&mut mask.art).appearance = fill();
        }
        let out = d.without_template_sublayers();
        let members = out.node(id).unwrap().extras().mask.as_ref().unwrap().art.children().unwrap();
        assert_eq!(members.len(), 2, "{masked}: the template layer keeps its place");
        assert_eq!(members[1].children().unwrap().len(), 0, "{masked}: the mask's fill reads the template");
    }
}

/// Template layers in the objects of a blend, envelope, repeat or Intertwine object are emptied like
/// those in groups. [`Document::without_template_layers`] leaves them in a blend, envelope or repeat
/// that holds other art, which their boxes help to place. The boundary of a Repeater stays as it is.
#[test]
fn template_layers_in_live_objects_are_emptied() {
    for other_art in [false, true] {
        for holder in ["blend", "envelope", "repeat", "repeater", "intertwine"] {
            let mut d = Document::new(100.0, 100.0);
            let square = |d: &mut Document| {
                let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
                Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
            };
            let notes = |d: &mut Document| {
                let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
                    *template = true;
                    children.push(square(d));
                }
                let id = layer.id;
                (id, Arc::new(Node::group(d.alloc_id(), vec![Arc::new(layer)])))
            };
            let (inner, group) = notes(&mut d);
            let mut children = vec![group];
            if other_art {
                children.push(square(&mut d));
            }
            let mut boundary = None;
            let kind = match holder {
                "blend" => NodeKind::Blend { children, spec: Box::default() },
                "envelope" => NodeKind::Envelope {
                    content: children,
                    kind: Box::new(EnvelopeKind::TopObject { path: shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), corners: None, axes: None }),
                    fidelity: 50.0,
                    editing: false,
                    options: live::EnvelopeOptions::default(),
                    frame: Box::default(),
                },
                "repeat" => {
                    let kind = RepeatKind::Radial {
                        instances: 3,
                        radius: 40.0,
                        center: Point::new(100.0, 100.0),
                        reverse_overlap: false,
                        start_angle: 0.0,
                        end_angle: 360.0,
                    };
                    NodeKind::Repeat(RepeatSpec { kind, source: children })
                }
                "repeater" => {
                    let (id, group) = notes(&mut d);
                    boundary = Some(id);
                    children.push(group);
                    let grid = repeater::RepeaterGrid::for_source(Rect::new(0.0, 0.0, 10.0, 10.0));
                    NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source: children })
                }
                _ => NodeKind::Intertwine { children },
            };
            let live = Node::new(d.alloc_id(), kind);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, live).unwrap();
            let held = |d: &Document, id| d.node(id).unwrap().children().unwrap().len();
            assert_eq!(held(&d.without_template_sublayers(), inner), 1, "{holder}: no appearance reads the template");
            let stays = other_art && holder != "intertwine";
            assert_eq!(held(&d.without_template_layers(), inner), usize::from(stays), "{holder}, other art: {other_art}");
            let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true };
            d.node_mut(layer).unwrap().appearance.effects.push(effect);
            for out in [d.without_template_sublayers(), d.without_template_layers()] {
                assert_eq!(held(&out, inner), 0, "{holder}, other art: {other_art}: the layer's effect reads the template");
                assert_eq!(boundary.map(|id| held(&out, id)), boundary.map(|_| 1), "{holder}: the boundary");
            }
        }
    }
}

/// The art's bounds without template layers leave out the art of template layers and the instances of
/// symbols that hold only template art, also inside other symbols, wherever their origins are.
#[test]
fn art_bounds_without_template_layers_leave_out_what_draws_nothing() {
    let square = |d: &mut Document, at: f64| {
        let path = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
        Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
    };
    for template in [true, false] {
        let mut d = Document::new(100.0, 100.0);
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { template: is_template, children, .. } = &mut notes.kind {
            *is_template = template;
            children.push(square(&mut d, 500.0));
        }
        let mut instance = |symbol: &str, x: f64| {
            let xf = Affine::translate((x, 0.0));
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
        };
        let (inner, notes_shown, outer_shown) = (instance("Notes", 300.0), instance("Notes", 700.0), instance("Outer", 20.0));
        let outer = Node::group(d.alloc_id(), vec![square(&mut d, 0.0), inner]);
        let art = Node::group(d.alloc_id(), vec![Arc::new(notes)]);
        for (name, art) in [("Notes", art), ("Outer", outer)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let layer = d.layers[0].id;
        for n in [notes_shown, outer_shown] {
            d.insert(Some(layer), usize::MAX, Node::clone(&n)).unwrap();
        }
        let bounds = d.art_bounds_without_template_layers().unwrap();
        if template {
            assert_eq!(bounds, Rect::new(20.0, 0.0, 30.0, 10.0), "only the square in the outer symbol draws");
        } else {
            assert_eq!(Some(bounds), d.art_bounds());
        }
    }
}

/// Instances of a symbol that holds only template art are left out of those bounds in groups and
/// Intertwine objects as in layers, whether or not the template layer is hidden and empty already.
/// The steps of a blend, the copies of a repeat and the cells of a symbol with 9-slice guides are
/// placed by the boxes of the instances in them, so these are measured as the picture places them.
#[test]
fn art_bounds_without_template_layers_leave_out_artless_instances_at_any_depth() {
    for emptied in [false, true] {
        for holder in ["layer", "group", "shaper group", "intertwine", "group in intertwine", "blend", "repeat", "9-slice symbol"] {
            let mut d = Document::new(100.0, 100.0);
            let mut path = |at: f64| {
                let path = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
                Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
            };
            let (square, template_art) = (path(0.0), path(500.0));
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            notes.visible = !emptied;
            if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
                *template = true;
                children.extend((!emptied).then_some(template_art));
            }
            let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(notes)]));
            d.symbols.push(Symbol { name: "Notes".into(), art, dynamic: false });
            let xf = Affine::translate((700.0, 0.0));
            let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Notes".into(), xf }));
            let members = vec![instance, square];
            let shown = match holder {
                "layer" => members,
                "group" => vec![Arc::new(Node::group(d.alloc_id(), members))],
                "shaper group" => {
                    // A Shaper group's first child is not measured, whatever it is.
                    let mut group = Node::group(d.alloc_id(), members);
                    group.extras_mut().shaper = Some(Box::default());
                    vec![Arc::new(group)]
                }
                "intertwine" => vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children: members }))],
                "group in intertwine" => {
                    let children = vec![Arc::new(Node::group(d.alloc_id(), members))];
                    vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Intertwine { children }))]
                }
                "blend" => vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Blend { children: members, spec: Box::default() }))],
                "repeat" => {
                    let kind = RepeatKind::Radial {
                        instances: 3,
                        radius: 40.0,
                        center: Point::new(100.0, 100.0),
                        reverse_overlap: false,
                        start_angle: 0.0,
                        end_angle: 360.0,
                    };
                    vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: members })))]
                }
                _ => {
                    let art = Arc::new(Node::group(d.alloc_id(), members));
                    d.symbols.push(Symbol { name: "Sliced".into(), art, dynamic: false });
                    d.set_symbol_nine_slice("Sliced", Some(SymbolNineSlice::default()));
                    let xf = Affine::scale_non_uniform(2.0, 1.0);
                    vec![Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf }))]
                }
            };
            let layer = d.layers[0].id;
            for n in shown {
                d.insert(Some(layer), usize::MAX, Node::clone(&n)).unwrap();
            }
            let bounds = d.art_bounds_without_template_layers();
            if matches!(holder, "blend" | "repeat" | "9-slice symbol") {
                assert_eq!(bounds, d.without_template_sublayers().art_bounds(), "{holder}, template layer emptied: {emptied}");
            } else {
                assert_eq!(bounds, Some(Rect::new(0.0, 0.0, 10.0, 10.0)), "{holder}, template layer emptied: {emptied}");
            }
        }
    }
}

/// A symbol that places art in a repeat is measured there with its template art, and its other
/// instances without it, whether the repeat is drawn, in a symbol that is drawn or in one that is not.
#[test]
fn art_bounds_without_template_layers_keep_placing_art_out_of_other_instances() {
    for shown in ["nowhere", "in the layer", "in a shown symbol"] {
        let mut d = Document::new(100.0, 100.0);
        let square = |d: &mut Document, at: f64| {
            let path = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
            Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
        };
        let instance = |d: &mut Document, symbol: &str, x: f64| {
            let xf = Affine::translate((x, 0.0));
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
        };
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
            *template = true;
            children.push(square(&mut d, 500.0));
        }
        let art = Node::group(d.alloc_id(), vec![square(&mut d, 0.0), Arc::new(notes)]);
        let kind = RepeatKind::Radial {
            instances: 3,
            radius: 40.0,
            center: Point::new(100.0, 100.0),
            reverse_overlap: false,
            start_angle: 0.0,
            end_angle: 360.0,
        };
        let source = vec![instance(&mut d, "Square", 0.0)];
        let repeat = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source })));
        let holder = Node::group(d.alloc_id(), vec![repeat.clone()]);
        for (name, art) in [("Square", art), ("Holder", holder)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let layer = d.layers[0].id;
        let placed = match shown {
            "nowhere" => None,
            "in the layer" => Some(repeat),
            _ => Some(instance(&mut d, "Holder", 0.0)),
        };
        if let Some(n) = &placed {
            d.insert(Some(layer), 0, Node::clone(n)).unwrap();
        }
        // The repeat alone, as the picture places its copies, with the template art.
        let repeated = d.without_template_sublayers().art_bounds();
        let alone = instance(&mut d, "Square", 5000.0);
        d.insert(Some(layer), 0, Node::clone(&alone)).unwrap();
        let expected = craft_geom::union_opt(repeated, Some(Rect::new(5000.0, 0.0, 5010.0, 10.0)));
        assert_eq!(d.art_bounds_without_template_layers(), expected, "the repeat is {shown}");
    }
}

/// The measuring document places the copies of a repeat by the box with the template art, and
/// measures an instance alone by the other art, where the symbol's 9-slice guides, which cut the box
/// with the template art, place it.
#[test]
fn measuring_without_template_layers_places_art_as_the_page_does() {
    for sliced in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let mut square = |at: f64| {
            let path = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
            Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
        };
        let (near, far) = (square(0.0), square(500.0));
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
            *template = true;
            children.push(far);
        }
        let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
        art.children_mut().unwrap().extend([near, Arc::new(notes)]);
        d.symbols.push(Symbol { name: "Square".into(), art: Arc::new(art), dynamic: false });
        d.set_symbol_nine_slice("Square", sliced.then(SymbolNineSlice::default));
        // The box of an instance in symbol art leaves out hidden objects.
        let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let outer = Node::group(d.alloc_id(), vec![Arc::new(nested)]);
        d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
        let mut instance = || {
            let xf = Affine::scale_non_uniform(2.0, 1.0);
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf })
        };
        let (alone, source) = (instance(), instance());
        let kind = RepeatKind::Radial {
            instances: 3,
            radius: 40.0,
            center: Point::new(100.0, 100.0),
            reverse_overlap: false,
            start_angle: 0.0,
            end_angle: 360.0,
        };
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(source)] }));
        let layer = d.layers[0].id;
        for n in [repeat, alone] {
            d.insert(Some(layer), 0, n).unwrap();
        }
        let boxes = |d: &Document| {
            let symbols = d.symbol_boxes();
            d.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds_with(&symbols).unwrap()).collect::<Vec<_>>()
        };
        let measuring = d.measuring_without_template_layers();
        let (measured, page) = (boxes(&measuring), boxes(&d));
        // Type that shows a symbol with an instance of "Square" keeps the layout that it has on the page.
        let inline = d.inline_art_bounds("Outer").unwrap();
        assert!(inline.width() > 500.0, "the template art counts: {inline:?}");
        assert_eq!(measuring.inline_art_bounds("Outer"), Some(inline), "in type, with guides: {sliced}");
        let (alone, width) = (measured[0], if sliced { 10.0 } else { 20.0 });
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(near(alone.x0, 0.0) && near(alone.y0, 0.0), "an instance alone, with guides: {sliced}: {alone:?}");
        assert!(near(alone.x1, width) && near(alone.y1, 10.0), "an instance alone, with guides: {sliced}: {alone:?}");
        assert_eq!(page[0], Rect::new(0.0, 0.0, 1020.0, 510.0), "all of the art, with guides: {sliced}");
        assert_eq!(measured[1], page[1], "a repeat, with guides: {sliced}");
    }
}

/// A 10 × 10 square at `at` on both axes, which paints nothing.
fn unpainted_square(d: &mut Document, at: f64) -> Arc<Node> {
    let path = shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0));
    Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
}

/// A blend between two clipping groups that hold only their clipping paths, squares at 300 and 500.
fn blend_of_clipping_paths(d: &mut Document) -> Node {
    let children = [300.0, 500.0]
        .map(|at| {
            let clipping_path = unpainted_square(d, at);
            let mut group = Node::group(d.alloc_id(), vec![clipping_path]);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            Arc::new(group)
        })
        .to_vec();
    Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() })
}

/// The box of object `i` of the first layer of `d`.
fn box_of_object(d: &Document, i: usize) -> Rect {
    d.layers[0].children().unwrap()[i].geometric_bounds_with(&d.symbol_boxes()).unwrap()
}

/// The measuring document keeps a blend, repeat, or envelope of clipping paths in symbol art when a fill of a
/// layer or group around it, at any depth, paints along them. Without one, or with a fill of no
/// paint, it leaves the object out.
#[test]
fn measuring_without_template_layers_keeps_clipping_paths_that_a_fill_around_them_paints() {
    use vectorcraft_color::{Color, Paint};
    let cases = [("no fill", None), ("a fill of no paint", Some(Paint::None)), ("a fill", Some(Paint::solid(Color::BLACK)))];
    for (around, fill) in cases {
        for in_group in [false, true] {
            for live in ["blend", "repeat", "envelope"] {
                let mut d = Document::new(100.0, 100.0);
                let near = unpainted_square(&mut d, 0.0);
                let mut undrawn = blend_of_clipping_paths(&mut d);
                if live == "repeat" {
                    let kind = RepeatKind::Radial {
                        instances: 3,
                        radius: 40.0,
                        center: Point::new(100.0, 100.0),
                        reverse_overlap: false,
                        start_angle: 0.0,
                        end_angle: 360.0,
                    };
                    undrawn = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(undrawn)] }));
                } else if live == "envelope" {
                    let surface = Rect::new(600.0, 700.0, 800.0, 900.0);
                    let kind = crate::EnvelopeKind::Mesh { rows: 1, cols: 1, points: crate::live::grid_points(surface, 1, 1), handles: vec![] };
                    undrawn = Node::new(
                        d.alloc_id(),
                        NodeKind::Envelope {
                            content: vec![Arc::new(undrawn)],
                            kind: Box::new(kind),
                            frame: Box::new(Affine::IDENTITY),
                            options: Default::default(),
                            fidelity: 50.0,
                            editing: false,
                        },
                    );
                }
                if in_group {
                    undrawn = Node::group(d.alloc_id(), vec![Arc::new(undrawn)]);
                }
                let mut art = Node::group(d.alloc_id(), vec![near, Arc::new(undrawn)]);
                if let Some(fill) = &fill {
                    art.appearance = Appearance::basic(fill.clone(), Paint::None, 0.0).into();
                }
                d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, instance).unwrap();
                let whole = box_of_object(&d, 0);
                assert!(whole.x1 > 100.0, "the box on the page holds the clipping paths: {whole:?}");
                let expected = if around == "a fill" { whole } else { Rect::new(0.0, 0.0, 10.0, 10.0) };
                let measured = box_of_object(&d.measuring_without_template_layers(), 0);
                assert_eq!(measured, expected, "{around}, in a group: {in_group}, live object: {live}");
            }
        }
    }
}

/// The measuring document keeps a blend of clipping paths for the symbol instance whose own fill of
/// the group around it paints along them, also in the art of another symbol and in a clipping group.
/// Another instance of the symbol is measured without it. Guides for 9-slice scaling place both.
#[test]
fn measuring_without_template_layers_keeps_clipping_paths_for_the_instance_that_paints_them() {
    use vectorcraft_color::{Color, Paint};
    for holder in ["the layer", "a symbol", "a clipping group"] {
        for sliced in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let (near, blend) = (unpainted_square(&mut d, 0.0), blend_of_clipping_paths(&mut d));
            let around = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
            let art = Node::group(d.alloc_id(), vec![near, Arc::new(around)]);
            d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: true });
            // Instances show the first symbol of a name.
            let second = unpainted_square(&mut d, 900.0);
            d.symbols.push(Symbol { name: "Art".into(), art: second, dynamic: true });
            d.set_symbol_nine_slice("Art", sliced.then(SymbolNineSlice::default));
            let mut instance = |symbol: &str, xf: Affine| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
            let wider = Affine::scale_non_uniform(2.0, 1.0);
            let (mut painting, plain, shown) = (instance("Art", wider), instance("Art", wider), instance("Holder", Affine::IDENTITY));
            let fill = Some(Paint::solid(Color::BLACK));
            painting.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![1], fill, ..Default::default() });
            if holder != "the layer" {
                let mut members = vec![Arc::new(painting)];
                if holder == "a clipping group" {
                    let frame = shapes::rectangle(Rect::new(-2000.0, -2000.0, 2000.0, 2000.0));
                    members.insert(0, Arc::new(Node::path(d.alloc_id(), frame, Appearance::default())));
                }
                let mut held = Node::group(d.alloc_id(), members);
                if let NodeKind::Group { clip, .. } = &mut held.kind {
                    *clip = holder == "a clipping group";
                }
                painting = held;
            }
            if holder == "a symbol" {
                d.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(painting), dynamic: false });
                painting = shown;
            }
            let layer = d.layers[0].id;
            for n in [plain, painting] {
                d.insert(Some(layer), 0, n).unwrap();
            }
            let boxes = |d: &Document| {
                // The box of a clipping group is that of its clipping path, so the member is measured.
                let symbols = d.symbol_boxes();
                let objects = d.layers[0].children().unwrap();
                let painting = if holder == "a clipping group" { &objects[0].children().unwrap()[1] } else { &objects[0] };
                [painting, &objects[1]].map(|n| n.geometric_bounds_with(&symbols).unwrap())
            };
            let measuring = d.measuring_without_template_layers();
            assert_eq!(measuring.symbols.iter().filter(|s| s.name.starts_with("Art painted")).count(), 1, "one copy, of the first symbol");
            let ([painting, plain], page) = (boxes(&measuring), boxes(&d));
            assert!(page[0].x1 > 500.0, "the box on the page holds the clipping paths: {:?}", page[0]);
            assert_eq!(painting, page[0], "the instance that paints, in {holder}, with guides: {sliced}");
            let width = if sliced { 10.0 } else { 20.0 };
            assert!((plain.x1 - width).abs() < 1e-6 && (plain.y1 - 10.0).abs() < 1e-6, "the other, with guides: {sliced}: {plain:?}");
        }
    }
}

/// An instance alone is measured with the clipping paths it paints. Its repeat is placed with the
/// whole symbol's art. Another repeat keeps the page's placement when a template layer in its symbol
/// refers to a missing symbol whose name the painted copy would otherwise get.
#[test]
fn measuring_without_template_layers_places_repeats_beside_an_instance_that_paints_clipping_paths() {
    let mut d = Document::new(100.0, 100.0);
    let blend = blend_of_clipping_paths(&mut d);
    let painted = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
    let mut unpainted = blend_of_clipping_paths(&mut d);
    unpainted.transform(Affine::translate((500.0, 0.0)), false);
    let art = Node::group(d.alloc_id(), vec![Arc::new(painted), Arc::new(unpainted)]);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: true });
    let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let (mut painting, missing, slot) = (instance("Art"), instance("Art painted"), instance("Slot"));
    let fill = Some(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK));
    painting.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], fill, ..Default::default() });
    let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
        *template = true;
        children.push(Arc::new(missing));
    }
    let near = unpainted_square(&mut d, 0.0);
    let art = Node::group(d.alloc_id(), vec![near, Arc::new(notes)]);
    d.symbols.push(Symbol { name: "Slot".into(), art: Arc::new(art), dynamic: false });
    let mut repeat = |source: Node| {
        let kind = RepeatKind::Radial {
            instances: 3,
            radius: 40.0,
            center: Point::new(100.0, 100.0),
            reverse_overlap: false,
            start_angle: 0.0,
            end_angle: 360.0,
        };
        Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(source)] }))
    };
    let (of_painting, of_slot) = (repeat(painting.clone()), repeat(slot));
    let layer = d.layers[0].id;
    for n in [of_slot, of_painting, painting] {
        d.insert(Some(layer), 0, n).unwrap();
    }
    let measured = d.measuring_without_template_layers();
    assert_eq!(box_of_object(&d, 0), Rect::new(300.0, 300.0, 1010.0, 510.0));
    assert_eq!(box_of_object(&measured, 0), Rect::new(300.0, 300.0, 510.0, 510.0));
    for (i, object) in [(1, "a repeat of the instance"), (2, "a repeat of the other symbol")] {
        assert_eq!(box_of_object(&measured, i), box_of_object(&d, i), "{object}");
    }
}

/// The measuring document keeps clipping paths when the instance's final overrides make the
/// surrounding group paint along them.
#[test]
fn measuring_without_template_layers_keeps_clipping_paths_that_the_final_overrides_paint() {
    use vectorcraft_color::{Color, Paint};
    let fill = |paint| SymbolOverride { path: vec![1], fill: Some(paint), ..Default::default() };
    let stroke = || SymbolOverride { path: vec![1], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() };
    let opacity = |path, value| SymbolOverride { path, opacity: Some(value), ..Default::default() };
    let black = || fill(Paint::solid(Color::BLACK));
    let visible_fill = (true, 1.0);
    let cases = [
        ("a visible fill", visible_fill, Paint::None, 1.0, vec![black()], true),
        ("a hidden fill", (false, 1.0), Paint::None, 1.0, vec![black()], false),
        ("a fill at zero opacity", (true, 0.0), Paint::None, 1.0, vec![black()], false),
        ("a fill cleared later", visible_fill, Paint::None, 1.0, vec![black(), fill(Paint::None)], false),
        ("a fill on a transparent object", visible_fill, Paint::None, 1.0, vec![black(), opacity(vec![1], 0.0)], false),
        ("a fill under a group made transparent", visible_fill, Paint::None, 1.0, vec![black(), opacity(vec![], 0.0)], false),
        ("a fill under a transparent root group", visible_fill, Paint::None, 0.0, vec![black()], false),
        ("a fill under a root group made opaque", visible_fill, Paint::None, 0.0, vec![black(), opacity(vec![], 1.0)], true),
        ("a new stroke color at zero width", visible_fill, Paint::solid(Color::WHITE), 1.0, vec![stroke()], false),
        ("paint on a stroke with no paint or width", visible_fill, Paint::None, 1.0, vec![stroke()], true),
    ];
    for (case, (visible, fill_opacity), initial_stroke, root_opacity, overrides, kept) in cases {
        let mut d = Document::new(100.0, 100.0);
        let (near, blend) = (unpainted_square(&mut d, 0.0), blend_of_clipping_paths(&mut d));
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(blend)]);
        let mut appearance = Appearance::basic(Paint::None, initial_stroke, 0.0);
        let fill = appearance.fill_mut().unwrap();
        (fill.visible, fill.opacity) = (visible, fill_opacity);
        around.appearance = appearance.into();
        let mut art = Node::group(d.alloc_id(), vec![near, Arc::new(around)]);
        art.opacity = root_opacity;
        d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: true });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        instance.extras_mut().symbol_overrides = overrides;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        let right = if kept { 510.0 } else { 10.0 };
        let measured = d.measuring_without_template_layers();
        assert_eq!(box_of_object(&measured, 0), Rect::new(0.0, 0.0, right, right), "{case}");
        assert_eq!(measured.symbols.len(), 1 + usize::from(kept), "{case}");
    }
}

/// A fill override on a type clipping path needs a painted symbol copy. A blend clipping path
/// draws no fill of its own, so the same override leaves the symbol count unchanged.
#[test]
fn measuring_without_template_layers_creates_copies_for_clipping_paths_that_use_override_paint() {
    use vectorcraft_color::{Color, Paint};
    let mut d = Document::new(100.0, 100.0);
    let blend = blend_of_clipping_paths(&mut d);
    let style = CharStyle { fill: Paint::None, stroke: Paint::None, ..Default::default() };
    let text = TextObject::point(Point::new(50.0, 50.0), "A", style);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    for (name, mut mask, copies) in [("Blend", blend, 0), ("Type", text, 1)] {
        let mut d = d.clone();
        mask.set_clipping_path(true);
        let art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let fill = Some(Paint::solid(Color::BLACK));
        instance.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], fill, ..Default::default() });
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();

        let measured = d.measuring_without_template_layers();
        assert_eq!(measured.symbols.len(), d.symbols.len() + copies, "{name}");
    }
}

/// Overrides that cannot name a target leave the measured box and the symbol list unchanged.
#[test]
fn measuring_without_template_layers_ignores_invalid_override_paths() {
    use crate::symbol_overrides::MAX_PATH_DEPTH;
    use vectorcraft_color::{Color, Paint};
    let mut d = Document::new(100.0, 100.0);
    let (near, blend, deep_blend) = (unpainted_square(&mut d, 0.0), blend_of_clipping_paths(&mut d), blend_of_clipping_paths(&mut d));
    let target = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(deep_blend)]));
    let deep = (0..MAX_PATH_DEPTH).fold(target, |child, _| Arc::new(Node::group(d.alloc_id(), vec![child])));
    let art = Node::group(d.alloc_id(), vec![near, Arc::new(blend), deep]);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: true });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    let baseline = d.measuring_without_template_layers();
    let mut too_deep = vec![0; MAX_PATH_DEPTH + 1];
    too_deep[0] = 2;
    let instance = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
    instance.extras_mut().symbol_overrides = [vec![3], vec![1, 0], too_deep]
        .into_iter()
        .map(|path| SymbolOverride { path, fill: Some(Paint::solid(Color::BLACK)), ..Default::default() })
        .collect();
    let measured = d.measuring_without_template_layers();
    assert_eq!(box_of_object(&baseline, 0), Rect::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(box_of_object(&measured, 0), box_of_object(&baseline, 0));
    assert_eq!(measured.symbols.len(), 1);
}

/// The measuring document leaves a clipping path in symbol art as it is when it lies above other
/// members of its group, and hides a member below it that draws nothing.
#[test]
fn measuring_without_template_layers_leaves_a_clipping_path_above_other_members() {
    let mut d = Document::new(100.0, 100.0);
    let (clipped, mut clipping_path) = (Arc::new(blend_of_clipping_paths(&mut d)), blend_of_clipping_paths(&mut d));
    clipping_path.set_clipping_path(true);
    let mut group = Node::group(d.alloc_id(), vec![clipped, Arc::new(clipping_path)]);
    if let NodeKind::Group { clip, .. } = &mut group.kind {
        *clip = true;
    }
    assert_eq!(group.clipping_path_index(), Some(1));
    let members = group.children().unwrap().clone();
    let art = Node::group(d.alloc_id(), vec![Arc::new(group)]);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
    let measuring = d.measuring_without_template_layers();
    let measured = measuring.symbols[0].art.children().unwrap()[0].children().unwrap();
    assert_eq!(measured[1], members[1], "the clipping path");
    let below = measured[0].children().unwrap();
    assert!(!below[0].visible, "the member below it: {:?}", below[0]);
}

/// A clipping group whose content is template art draws nothing, so those bounds leave it out, also in
/// a symbol. A clipping path that paints, also with the paint a symbol instance gives it, other
/// content, and a fill of the layer around it keep it; a fill of no paint does not.
#[test]
fn art_bounds_without_template_layers_leave_out_clips_of_template_art() {
    use vectorcraft_color::{Color, Paint};
    let cases = ["nothing", "nothing, an unpainted fill", "a painted clipping path", "other content", "a filled layer", "an instance's paint"];
    for keeps in cases {
        for in_symbol in [false, true] {
            if keeps == "an instance's paint" && !in_symbol {
                continue;
            }
            let mut d = Document::new(100.0, 100.0);
            let mut path = |at: f64| {
                let path = shapes::rectangle(Rect::new(at, 0.0, at + 10.0, 10.0));
                Node::path(d.alloc_id(), path, Appearance::default())
            };
            let (near, mut clip, held, other) = (path(0.0), path(500.0), path(500.0), path(500.0));
            let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            if keeps == "a painted clipping path" {
                clip.appearance = black();
            }
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
                *template = true;
                children.push(Arc::new(held));
            }
            let mut clipped = vec![Arc::new(clip), Arc::new(notes)];
            if keeps == "other content" {
                clipped.push(Arc::new(other));
            }
            let mut group = Node::group(d.alloc_id(), clipped);
            if let NodeKind::Group { clip, .. } = &mut group.kind {
                *clip = true;
            }
            let mut around = Node::layer(d.alloc_id(), "Around", LayerColor::Preset(2));
            if keeps == "a filled layer" {
                around.appearance = black();
            } else if keeps == "nothing, an unpainted fill" {
                around.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            }
            around.children_mut().unwrap().push(Arc::new(group));
            if in_symbol {
                let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(around)]));
                d.symbols.push(Symbol { name: "Clip".into(), art, dynamic: true });
                around = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clip".into(), xf: Affine::IDENTITY });
                if keeps == "an instance's paint" {
                    // The clipping path of the group in the symbol's layer.
                    let fill = Some(Paint::solid(Color::BLACK));
                    around.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0, 0, 0], fill, ..Default::default() });
                }
            }
            let layer = d.layers[0].id;
            for n in [near, around] {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let right = if keeps.starts_with("nothing") { 10.0 } else { 510.0 };
            let bounds = d.art_bounds_without_template_layers();
            assert_eq!(bounds, Some(Rect::new(0.0, 0.0, right, 10.0)), "kept by {keeps}, in a symbol: {in_symbol}");
        }
    }
}

/// A symbol holds a square and two clipping groups of template art. Those bounds keep the clipping
/// group that an instance paints for that instance alone: the group it does not paint, and both groups
/// of an instance that paints neither, are left out, also in another symbol. An override that paints
/// the square, or gives a clipping path no paint, keeps no group.
#[test]
fn art_bounds_without_template_layers_keep_a_painted_clip_for_the_instance_that_paints_it() {
    use vectorcraft_color::{Color, Paint};
    let black = Paint::solid(Color::BLACK);
    let cases = [
        ("the first clipping path", vec![1, 0], black.clone(), 510.0),
        ("the second clipping path", vec![2, 0], black.clone(), 910.0),
        ("the group around both", vec![], black.clone(), 910.0),
        ("the square", vec![0], black, 10.0),
        ("no paint for a clipping path", vec![1, 0], Paint::None, 10.0),
    ];
    for (paints, path, fill, right) in cases {
        for (nested, other) in [(false, ""), (false, "plain"), (false, "first painted"), (true, ""), (true, "plain"), (true, "first painted")] {
            let mut d = Document::new(100.0, 100.0);
            let mut square = |at: f64| {
                let path = shapes::rectangle(Rect::new(at, 0.0, at + 10.0, 10.0));
                Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))
            };
            let (near, clips) = (square(0.0), [500.0, 900.0].map(|at| (square(at), square(at))));
            let mut art = vec![near];
            for (clip, held) in clips {
                let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { template, children, .. } = &mut notes.kind {
                    *template = true;
                    children.push(held);
                }
                let mut group = Node::group(d.alloc_id(), vec![clip, Arc::new(notes)]);
                if let NodeKind::Group { clip, .. } = &mut group.kind {
                    *clip = true;
                }
                art.push(Arc::new(group));
            }
            let art = Arc::new(Node::group(d.alloc_id(), art));
            d.symbols.push(Symbol { name: "Clips".into(), art, dynamic: true });
            let mut instance = |symbol: &str, x: f64| {
                let xf = Affine::translate((x, 0.0));
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
            };
            let mut painting = instance("Clips", 0.0);
            painting.extras_mut().symbol_overrides.push(SymbolOverride { path: path.clone(), fill: Some(fill.clone()), ..Default::default() });
            let mut shown = vec![Arc::new(painting)];
            if !other.is_empty() {
                let mut n = instance("Clips", 5000.0);
                if other == "first painted" {
                    let fill = Some(Paint::solid(Color::BLACK));
                    n.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![1, 0], fill, ..Default::default() });
                }
                shown.push(Arc::new(n));
            }
            if nested {
                let holder = Arc::new(instance("Holder", 0.0));
                let art = Arc::new(Node::group(d.alloc_id(), std::mem::replace(&mut shown, vec![holder])));
                d.symbols.push(Symbol { name: "Holder".into(), art, dynamic: false });
            }
            let layer = d.layers[0].id;
            for n in shown {
                d.insert(Some(layer), usize::MAX, Node::clone(&n)).unwrap();
            }
            let right = match other {
                "" => right,
                "plain" => 5010.0,
                _ => 5510.0,
            };
            let bounds = d.art_bounds_without_template_layers();
            assert_eq!(bounds, Some(Rect::new(0.0, 0.0, right, 10.0)), "painting {paints}, in a symbol: {nested}, another instance: {other:?}");
        }
    }
}

/// A group around a template layer that holds a square. → the group and the template layer.
fn group_with_template(d: &mut Document) -> (Node, NodeId) {
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    let id = notes.id;
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = true;
        children.push(Arc::new(square));
    }
    (Node::group(d.alloc_id(), vec![Arc::new(notes)]), id)
}

/// How many objects the template layer `id` holds in `root` or its opacity masks.
fn held_in(root: &Node, id: NodeId) -> Option<usize> {
    let mut held = None;
    crate::swatches::walk_with_masks(root, &mut |n| {
        if n.id == id {
            held = n.children().map(Vec::len);
        }
    });
    held
}

/// A template layer that nothing around it reads keeps its art. A filled group in it reads its own
/// members, so the template layer in the group is emptied.
#[test]
fn template_layers_in_a_filled_group_are_emptied_inside_a_template_layer_too() {
    use vectorcraft_color::{Color, Paint};

    let mut d = Document::new(100.0, 100.0);
    let (mut group, notes) = group_with_template(&mut d);
    group.appearance.set_fill(Paint::solid(Color::BLACK));
    let outer = d.layers[0].id;
    d.insert(Some(outer), 0, group).unwrap();
    if let NodeKind::Layer { template, .. } = &mut d.node_mut(outer).unwrap().kind {
        *template = true;
    }
    let out = d.without_template_sublayers();
    assert_eq!((held_in(&out.layers[0], outer), held_in(&out.layers[0], notes)), (Some(1), Some(0)));
}

/// The art of an opacity mask on a path or a layer is emptied by its own appearances alone.
#[test]
fn template_sublayers_in_the_mask_of_a_path_or_layer_are_emptied() {
    use vectorcraft_color::{Color, Paint};

    for on_layer in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
        // The fill of the object does not read its mask.
        path.appearance.set_fill(Paint::solid(Color::BLACK));
        let owner = if on_layer { layer } else { path.id };
        d.insert(Some(layer), 0, path).unwrap();
        let (mut art, notes) = group_with_template(&mut d);
        d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art.clone(), true)));
        assert!(matches!(d.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "on_layer {on_layer}: nothing in the mask reads it");
        art.appearance.set_fill(Paint::solid(Color::BLACK));
        d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        let out = d.without_template_sublayers();
        assert_eq!(held_in(&out.layers[0], notes), Some(0), "on_layer {on_layer}");
        assert_eq!(held_in(&d.layers[0], notes), Some(1), "on_layer {on_layer}: the document is not changed");
    }
}

/// Type that shows a symbol inline keeps the size of the graphic when output empties the template
/// layers in the symbol's art.
#[test]
fn inline_graphics_keep_their_size_when_template_sublayers_are_emptied() {
    let mut d = Document::new(100.0, 100.0);
    let (notes, held) = group_with_template(&mut d);
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default());
    let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(notes)]);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, instance).unwrap();
    let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true };
    d.node_mut(layer).unwrap().appearance.effects.push(effect);

    let out = d.without_template_sublayers();
    assert_eq!(held_in(&out.symbols[0].art, held), Some(0));
    assert_eq!(out.symbol_art_bounds("Art"), Some(Rect::new(0.0, 0.0, 5.0, 5.0)));
    assert_eq!(out.inline_art_bounds("Art"), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
}

/// The template layers of a symbol are emptied when an appearance around an instance reads its art:
/// an effect reads every instance, and a fill the instances in compound shapes, also through another
/// symbol. In the art of a symbol with 9-slice guides a guide path keeps the box of the art, also in
/// a hidden template layer.
#[test]
fn template_sublayers_of_symbols_that_an_appearance_reads_are_emptied() {
    use vectorcraft_color::{Color, Paint};

    // The document's layer holds a group, a compound shape when `shape`, around an instance.
    let doc = |shape: bool| {
        let mut d = Document::new(100.0, 100.0);
        let (art, notes) = group_with_template(&mut d);
        d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
        let instance = |d: &mut Document, symbol: &str| {
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() }))
        };
        let inner = instance(&mut d, "Art");
        let outer = Node::group(d.alloc_id(), vec![inner]);
        d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
        let placed = instance(&mut d, "Outer");
        let mut group = Node::group(d.alloc_id(), vec![placed]);
        group.extras_mut().compound_shape = shape;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        (d, layer, notes)
    };
    let held = |d: &Document, notes| held_in(&d.without_template_sublayers().symbols[0].art, notes);
    for shape in [false, true] {
        let (mut d, layer, notes) = doc(shape);
        assert_eq!(held(&d, notes), Some(1), "shape {shape}: no appearance reads the symbol");
        d.node_mut(layer).unwrap().appearance.set_fill(Paint::solid(Color::BLACK));
        assert_eq!(held(&d, notes), Some(usize::from(!shape)), "shape {shape}: a fill");
        let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true };
        d.node_mut(layer).unwrap().appearance.effects.push(effect);
        assert_eq!(held(&d, notes), Some(0), "shape {shape}: an effect");
        d.set_symbol_nine_slice("Outer", Some(SymbolNineSlice::default()));
        let out = d.without_template_sublayers().into_owned();
        let emptied = &out.symbols[0].art.children().unwrap()[0];
        assert_eq!(emptied.children().unwrap().iter().map(|c| c.is_guide()).collect::<Vec<_>>(), [true], "shape {shape}: 9-slice guides");
        let size = |d: &Document| d.symbol_boxes().art_bounds("Outer");
        assert_eq!(size(&d), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
        assert_eq!(size(&out), size(&d), "shape {shape}: the box that the guides cut");
        assert!(matches!(out.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "shape {shape}: nothing is left to empty");
        // The box counts the hidden members of a group, so a hidden template layer keeps its share.
        let art = Arc::make_mut(&mut d.symbols[0].art).children_mut().unwrap();
        Arc::make_mut(&mut art[0]).visible = false;
        let out = d.without_template_sublayers().into_owned();
        assert!(!out.symbols[0].art.children().unwrap()[0].visible, "shape {shape}: it stays hidden");
        assert_eq!(size(&out), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), "shape {shape}: the box with a hidden template layer");
        assert!(matches!(out.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "shape {shape}: the hidden layer is left as it is");
        // So does one that clips to its first object.
        let art = Arc::make_mut(&mut d.symbols[0].art).children_mut().unwrap();
        if let NodeKind::Layer { clip, .. } = &mut Arc::make_mut(&mut art[0]).kind {
            *clip = true;
        }
        let out = d.without_template_sublayers().into_owned();
        assert_eq!(size(&out), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), "shape {shape}: the box with a clipping template layer");
        // A caller that measures or counts art finds none, not even a guide path.
        let bare = d.without_template_layers();
        assert_eq!(held_in(&bare.symbols[0].art, notes), Some(0), "shape {shape}: every template layer is emptied");
        // One that writes it finds the box that the guides cut, whether or not an appearance reads the art.
        for reads in [true, false] {
            if !reads {
                d.node_mut(layer).unwrap().appearance = Appearance::default().into();
            }
            for doc in [&d, &*d.without_template_sublayers()] {
                let out = doc.without_template_layers_for_output().into_owned();
                let mut guides = vec![];
                crate::swatches::walk_with_masks(&out.symbols[0].art, &mut |n| {
                    if n.id == notes {
                        guides.extend(n.children().into_iter().flatten().map(|c| c.is_guide()));
                    }
                });
                assert_eq!(guides, [true], "shape {shape}, read {reads}: a guide path in place of the art");
                assert_eq!(size(&out), size(&d), "shape {shape}, read {reads}: the box that the guides cut in written art");
            }
        }
    }
}

/// A blend in the art of a symbol with 9-slice guides that holds only template art is emptied for
/// written art too: the guide path that keeps its box is not other art.
#[test]
fn a_blend_of_template_art_in_sliced_art_is_emptied_for_output() {
    for other_art in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let (template_art, notes) = group_with_template(&mut d);
        let mut children = vec![Arc::new(template_art)];
        if other_art {
            let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::default());
            children.push(Arc::new(square));
        }
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() });
        let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(blend)]));
        d.symbols.push(Symbol { name: "Art".into(), art, dynamic: false });
        d.set_symbol_nine_slice("Art", Some(SymbolNineSlice::default()));
        let out = d.without_template_layers_for_output();
        let mut guides = vec![];
        crate::swatches::walk_with_masks(&out.symbols[0].art, &mut |n| {
            if n.id == notes {
                guides.extend(n.children().into_iter().flatten().map(|c| c.is_guide()));
            }
        });
        assert_eq!(guides, [!other_art], "other art: {other_art}");
    }
}

/// 9-slice guides cut the box of all of a symbol's art, which counts what the symbols in it hide and
/// places a turned symbol by its box. The guide path of an emptied template layer keeps that box, on
/// its own and in the source of a repeat, and the box of what the symbol draws stays the drawn one.
#[test]
fn an_emptied_template_layer_keeps_the_9_slice_box_of_hidden_and_turned_art() {
    for hides in [true, false] {
        for repeated in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let add = |d: &mut Document, name: &str, art: Vec<Arc<Node>>| {
                let art = Arc::new(Node::group(d.alloc_id(), art));
                d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
            };
            let instance = |d: &mut Document, symbol: &str, xf: Affine| {
                Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
            };
            let path = |d: &mut Document, path| Arc::new(Node::path(d.alloc_id(), path, Appearance::default()));
            // A square with a hidden one far from it, or a triangle, which is smaller than its box turned.
            let (inner, xf) = if hides {
                let shown = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)));
                let mut far = path(&mut d, shapes::rectangle(Rect::new(90.0, 0.0, 100.0, 10.0)));
                Arc::make_mut(&mut far).visible = false;
                (vec![shown, far], Affine::IDENTITY)
            } else {
                (vec![path(&mut d, shapes::polygon(Point::new(5.0, 5.0), 5.0, 3, 0.0))], Affine::rotate(std::f64::consts::FRAC_PI_4))
            };
            add(&mut d, "Inner", inner);
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            let id = notes.id;
            if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
                (*children, *template) = (vec![instance(&mut d, "Inner", xf)], true);
            }
            let mut art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(notes)]));
            if repeated {
                art = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![art], 3, Some(40.0)))));
            }
            add(&mut d, "Outer", vec![art]);
            d.set_symbol_nine_slice("Outer", Some(SymbolNineSlice::default()));
            let mut placed = Node::clone(&instance(&mut d, "Outer", Affine::IDENTITY));
            placed.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true });
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, placed).unwrap();

            let out = d.without_template_sublayers().into_owned();
            let case = format!("hidden art {hides}, repeated {repeated}");
            assert_eq!(held_in(&out.symbols[1].art, id), Some(1), "{case}: one guide path");
            if repeated {
                let laid_out = |d: &Document| d.symbols[1].art.geometric_bounds();
                assert_eq!(laid_out(&out), laid_out(&d), "{case}: the box of the copies as the repeat lays them out");
                let copies = |d: &Document| match &d.symbols[1].art.children().unwrap()[0].kind {
                    NodeKind::Repeat(r) => r.bounds(Some(d)),
                    other => panic!("not a repeat: {other:?}"),
                };
                assert_eq!(copies(&out), copies(&d), "{case}: the box of the copies with the art of the symbols");
            }
            let cut = |d: &Document| d.symbol_boxes().art_bounds("Outer");
            assert_eq!(cut(&out), cut(&d), "{case}: the box that the guides cut");
            if hides {
                let drawn = |d: &Document| d.symbol_boxes().art("Outer").unwrap().geometric;
                assert_ne!(Some(drawn(&d)), cut(&d), "{case}: the hidden square counts only between the guides");
                assert_eq!(drawn(&out), drawn(&d), "{case}: the box of what the symbol draws");
            }
        }
    }
}

/// The template art of a symbol is emptied for the instances that an appearance reads alone. Another
/// instance that a repeat or blend places by its box is drawn where it was, and those bounds measure
/// it there. A Template Repeater finds a changed instance by the symbol its variant is derived from.
#[test]
fn a_symbol_read_by_one_instance_keeps_its_box_for_the_others() {
    use vectorcraft_color::{Color, Paint};
    for holder in ["repeat", "template repeater", "template repeater of a changed instance", "blend"] {
        for in_symbol in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let square = |d: &mut Document, r: Rect| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default()));
            let instance = |d: &mut Document, symbol: &str, x: f64| {
                let xf = Affine::translate((x, 0.0));
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
            };
            let (template_art, notes) = group_with_template(&mut d);
            let art = vec![square(&mut d, Rect::new(20.0, 20.0, 30.0, 30.0)), Arc::new(template_art)];
            let art = Arc::new(Node::group(d.alloc_id(), art));
            d.symbols.push(Symbol { name: "Art".into(), art, dynamic: false });
            let source = Arc::new(instance(&mut d, "Art", 0.0));
            let changed = holder.ends_with("a changed instance");
            let kind = match holder {
                "repeat" => NodeKind::Repeat(RepeatSpec::radial(vec![source], 3, Some(40.0))),
                "blend" => {
                    let children = vec![source, square(&mut d, Rect::new(60.0, 0.0, 70.0, 10.0))];
                    NodeKind::Blend { children, spec: Box::default() }
                }
                _ => {
                    let boundary = square(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0));
                    let mut repeat = RepeatSpec::repeater(vec![source], boundary);
                    let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
                    grid.geometry = repeater::RepeaterGeometry::Template;
                    grid.clipped = false;
                    // The area is named for the symbol, since the source has no name of its own.
                    let name = if changed { "Card" } else { "Art" };
                    let area = repeater_template::TemplateArea { name: name.into(), bounds: Rect::new(0.0, 0.0, 20.0, 20.0) };
                    grid.template = repeater_template::RepeaterTemplate::new(vec![area]).map(Box::new);
                    NodeKind::Repeat(repeat)
                }
            };
            let mut placing = Node::new(d.alloc_id(), kind);
            let mut first = "Art";
            if in_symbol {
                let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(placing)]));
                d.symbols.push(Symbol { name: "Holder".into(), art, dynamic: false });
                placing = instance(&mut d, "Holder", 0.0);
                first = "Holder";
            }
            if changed {
                let card = square(&mut d, Rect::new(20.0, 20.0, 30.0, 30.0));
                d.symbols.push(Symbol { name: "Card".into(), art: card, dynamic: true });
                d.set_symbol_variant("Art", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
                assert_eq!(d.variant_base("Art"), Some("Card"));
            }
            let mut reading = instance(&mut d, first, 5000.0);
            reading.appearance.set_fill(Paint::solid(Color::BLACK));
            let (layer, placing_id, reading_id) = (d.layers[0].id, placing.id, reading.id);
            d.insert(Some(layer), 0, reading).unwrap();
            d.insert(Some(layer), 0, placing).unwrap();

            let case = format!("{holder}, in a symbol {in_symbol}");
            let out = d.without_template_sublayers().into_owned();
            let boxed = |d: &Document, id| d.node(id).unwrap().geometric_bounds_with(&d.symbol_boxes());
            assert_eq!(boxed(&out, placing_id), boxed(&d, placing_id), "{case}: the box of the object that places the symbol");
            let transforms = |d: &Document| {
                let mut found = vec![];
                for root in d.layers.iter().chain(d.symbols.iter().take(2).map(|s| &s.art)) {
                    crate::swatches::walk_with_masks(root, &mut |n| {
                        if let NodeKind::Repeat(r) = &n.kind {
                            found.extend(r.transforms(Some(d)));
                        }
                    });
                }
                found
            };
            assert_eq!(transforms(&out), transforms(&d), "{case}: where the copies go");
            // Written art without any template layers has its copies and steps in the same places.
            for doc in [&d, &out] {
                let written = doc.without_template_layers_for_output();
                assert_eq!(boxed(&written, placing_id), boxed(&d, placing_id), "{case}: the box in written art");
                assert_eq!(transforms(&written), transforms(&d), "{case}: where the copies go in written art");
                let mut guides = vec![];
                crate::swatches::walk_with_masks(&written.symbols[0].art, &mut |n| {
                    if n.id == notes {
                        guides.extend(n.children().into_iter().flatten().map(|c| c.is_guide()));
                    }
                });
                assert_eq!(guides, [true], "{case}: a guide path in place of the template art");
            }
            let held = |name: &str| held_in(&out.symbols.iter().find(|s| s.name == name).unwrap().art, notes);
            assert_eq!((held("Art"), held("Art read")), (Some(1), Some(0)), "{case}: the template art of the symbol and of its copy");
            let NodeKind::SymbolInstance { symbol, .. } = &out.node(reading_id).unwrap().kind else { panic!("an instance") };
            assert_eq!(*symbol, format!("{first} read"), "{case}: the instance that is read");
            assert!(matches!(out.without_template_sublayers(), std::borrow::Cow::Borrowed(_)), "{case}: nothing is left to empty");

            let expected = craft_geom::union_opt(boxed(&d, placing_id), boxed(&out, reading_id));
            assert_eq!(d.art_bounds_without_template_layers(), expected, "{case}: the bounds");
        }
    }
}

/// Symbol editing is never read from a file, so a layer that file data names as the editing layer
/// loads and stays in the document, and saving does not write the value again.
#[test]
fn symbol_edit_is_not_read_from_a_file() {
    let mut d = Document::new(612.0, 792.0);
    let layer = d.layers[0].id;
    let mut v = serde_json::to_value(&d).unwrap();
    v["symbol_edit"] = serde_json::to_value(symbol_edit_on(layer)).unwrap();
    d = serde_json::from_value(v).unwrap();
    assert_eq!(d.symbol_edit, None);
    assert!(d.extra.is_empty(), "not kept as an unknown key");
    d.drop_edit_modes();
    assert!(d.node(layer).is_some(), "the layer is kept");
    assert!(serde_json::to_value(&d).unwrap().get("symbol_edit").is_none(), "not saved again");
}

/// An opacity-mask editing id in file data that names art inside a layer, not a layer, leaves the
/// art in place.
#[test]
fn mask_edit_naming_art_leaves_it() {
    let (mut d, a, b) = doc_with_rects();
    d.mask_edit = Some(MaskEdit { object: b, layer: a });
    d.drop_edit_modes();
    assert!(d.node(a).is_some() && d.node(b).is_some());
    assert_eq!(d.mask_edit, None);
}

/// A copy whose nodes were written again with the values they had is unchanged. Changes to art, document state,
/// allocated IDs, link identities and replacement art for placed files count.
#[test]
fn a_document_is_unchanged_while_every_value_is_the_same() {
    let (before, a, _) = doc_with_rects();
    let mut d = before.clone();
    d.node_mut(a).unwrap().locked = false;
    assert!(!Arc::ptr_eq(&d.layers[0], &before.layers[0]) && d.unchanged_since(&before));

    let mut moved = d.clone();
    moved.node_mut(a).unwrap().locked = true;
    assert!(!moved.unchanged_since(&before));
    let mut retitled = d.clone();
    retitled.title = "Other".into();
    assert!(!retitled.unchanged_since(&before));
    let mut unresolved = d.clone();
    unresolved.unresolved_fonts.insert(("Gone".into(), "Regular".into()));
    assert!(!unresolved.unchanged_since(&before));
    let mut numbered = d.clone();
    numbered.alloc_id();
    assert!(!numbered.unchanged_since(&before));
    d.link_given.set(a, links::LinkGiven::new());
    assert!(!d.unchanged_since(&before));

    let mut host = before;
    let placement = PlacedDocument {
        link: LinkInfo::new("placed-unchanged-test.vectorcraft"),
        key: "placed-unchanged-test".into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: 40.0,
        height: 40.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", b"placed-unchanged-test".to_vec());
    let art = Node::group(NodeId(0), vec![Arc::new(host.node(a).unwrap().clone())]);
    placed_document::prime(&placement, blob.bytes.clone(), (Document::new(40.0, 40.0), art, Rect::new(0.0, 0.0, 40.0, 40.0)));
    host.images.insert(placement.key.clone(), blob);
    let id = host.alloc_id();
    host.insert(Some(host.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placement.clone())))).unwrap();
    let before = host.with_placed_art().into_owned();
    let mut replaced = before.clone();
    replaced.set_placed_art(&placement.key, Arc::new(Node::group(NodeId(0), vec![])));
    assert!(!replaced.unchanged_since(&before));
}

/// The debug text of a document leaves out the counts of font and plug-in changes it was last
/// evaluated at, and still shows a change of its content.
#[test]
fn debug_text_leaves_out_the_font_and_plugin_counts() {
    let (mut d, a, _) = doc_with_rects();
    let before = format!("{d:?}");
    d.type_measured.set(7);
    assert_eq!(format!("{d:?}"), before);
    d.plugins_evaluated.set(9);
    assert_eq!(format!("{d:?}"), before);
    assert_eq!((d.type_measured.get(), d.plugins_evaluated.get()), (7, 9));
    d.node_mut(a).unwrap().name = Some("renamed".into());
    assert_ne!(format!("{d:?}"), before);
}

#[test]
fn drawing_area_and_guide_bounds() {
    let doc = Document::new(800.0, 600.0);
    assert!(!doc.is_large_canvas());
    let da = doc.drawing_area();
    assert_eq!(da.width(), DRAWING_AREA_SIDE);
    assert_eq!(da.height(), DRAWING_AREA_SIDE);
    assert_eq!(da.center(), Point::new(400.0, 300.0));

    // Moving or resizing artboard 1 does not shift the drawing area:
    let mut moved_doc = Document::new(800.0, 600.0);
    moved_doc.artboards[0].rect = Rect::new(1000.0, 1000.0, 1800.0, 1600.0);
    assert_eq!(moved_doc.drawing_area(), da);

    let v_guide = Guide::new(true, 100.0);
    let h_guide = Guide::new(false, 200.0);
    assert_eq!(doc.guide_bounds(&v_guide), Rect::new(100.0, da.y0, 100.0, da.y1));
    assert_eq!(doc.guide_bounds(&h_guide), Rect::new(da.x0, 200.0, da.x1, 200.0));
    assert_eq!(doc.guide_length(&v_guide), DRAWING_AREA_SIDE);
    assert_eq!(doc.guide_length(&h_guide), DRAWING_AREA_SIDE);

    assert!(doc.guide_passes(&v_guide, Point::new(100.0, 300.0), 1.0));
    assert!(!doc.guide_passes(&v_guide, Point::new(100.0, da.y1 + 10.0), 1.0));

    // An object beyond the 16,383 pt canvas falls off the drawing area:
    assert!(!doc.falls_off_drawing_area(Rect::new(0.0, 0.0, 100.0, 100.0)));
    assert!(doc.falls_off_drawing_area(Rect::new(1_400_000.0, 0.0, 1_400_100.0, 100.0)));

    // Large canvas document:
    let large_doc = Document::new(30_000.0, 20_000.0);
    assert!(large_doc.is_large_canvas());
    let lda = large_doc.drawing_area();
    assert_eq!(lda.width(), LARGE_CANVAS_SIDE);
    assert_eq!(lda.height(), LARGE_CANVAS_SIDE);

    // Large canvas document with small artboard preserves large canvas mode:
    let mut small_art_large_doc = Document::new(800.0, 600.0);
    small_art_large_doc.large_canvas = true;
    assert!(small_art_large_doc.is_large_canvas());
    assert_eq!(small_art_large_doc.drawing_area().width(), LARGE_CANVAS_SIDE);

    // Artboard fits drawing area:
    assert!(doc.artboard_fits_drawing_area(Rect::new(0.0, 0.0, 800.0, 600.0)));
    assert!(!doc.artboard_fits_drawing_area(Rect::new(da.x1 + 10.0, 0.0, da.x1 + 500.0, 600.0)));
    assert!(!doc.artboard_fits_drawing_area(Rect::new(da.x1 - 100.0, 0.0, da.x1 + 100.0, 600.0)));
    assert!(!doc.artboard_fits_drawing_area(Rect::new(0.0, 0.0, DRAWING_AREA_SIDE + 100.0, 600.0)));
}

#[test]
fn drawing_area_union_angled_and_infinite_canvas() {
    let doc = Document::new(800.0, 600.0);
    let v_guide = Guide::new(true, 100.0);

    // Two 10,000 pt artboards side by side: union exceeds DRAWING_AREA_SIDE, so recenter_canvas promotes to Large Canvas.
    let mut wide_pair = Document::new(10_000.0, 5_000.0);
    wide_pair.artboards.push(Artboard { rect: Rect::new(10_100.0, 0.0, 20_100.0, 5_000.0), id: 2, ..wide_pair.artboards[0].clone() });
    wide_pair.recenter_canvas();
    assert!(wide_pair.is_large_canvas());
    assert!(wide_pair.artboards.iter().all(|a| wide_pair.artboard_fits_drawing_area(a.rect)));

    // An angled canvas guide ends on the edges of the drawing area.
    let angled = Guide { angle: 45.0, ..Guide::new(false, 0.0) };
    let (a, b) = doc.guide_effective_span(&angled).expect("angled canvas guide has finite span");
    let (p0, p1) = doc.guide_line(&angled).expect("angled canvas guide has finite line");
    assert!(p0.distance(p1) > DRAWING_AREA_SIDE);
    assert!((angled.along(p0) - a).abs() < 1e-6 && (angled.along(p1) - b).abs() < 1e-6);
    let ends_on_edge = |p: Point, r: Rect| {
        let gaps = [p.x - r.x0, r.x1 - p.x, p.y - r.y0, r.y1 - p.y];
        gaps.iter().all(|gap| *gap > -1e-6) && gaps.iter().any(|gap| gap.abs() < 1e-6)
    };
    let da = doc.drawing_area();
    assert!(ends_on_edge(p0, da) && ends_on_edge(p1, da), "{p0:?} {p1:?} in {da:?}");
    // One that misses the drawing area still has a span, as a vertical guide outside it has.
    let missing = Guide { pos: 2.0 * DRAWING_AREA_SIDE, ..angled.clone() };
    assert_eq!(missing.within(da), None);
    assert!(doc.guide_effective_span(&missing).is_some_and(|(a, b)| a < b && b.is_finite()));
    // One through a single corner has the same span as one beside it, at angles that round differently.
    for angle in [30.0, 37.0, 45.0, 61.3] {
        let mut touching = Guide { angle, ..Guide::new(false, 0.0) };
        for (x, y) in [(da.x0, da.y0), (da.x1, da.y0), (da.x0, da.y1), (da.x1, da.y1)] {
            touching.pos = touching.normal().dot(Vec2::new(x, y));
            let (a, b) = doc.guide_effective_span(&touching).unwrap();
            assert!(b - a > DRAWING_AREA_SIDE, "{angle} at ({x}, {y}): {a} to {b}");
        }
    }

    // Infinite canvas skips drawing-area bounds and canvas-guide spans.
    let mut inf_doc = Document::new(800.0, 600.0);
    inf_doc.canvas = CanvasKind::Infinite;
    // As a path, an angled canvas guide there ends on the edges of the artboards' bounds.
    let crossing = Guide { pos: angled.normal().dot(Vec2::new(400.0, 300.0)), ..angled.clone() };
    let (p0, p1) = inf_doc.guide_line(&crossing).unwrap();
    let boards = inf_doc.artboards[0].rect;
    assert!(ends_on_edge(p0, boards) && ends_on_edge(p1, boards), "{p0:?} {p1:?} in {boards:?}");
    assert!(!inf_doc.is_large_canvas());
    assert!(!inf_doc.falls_off_drawing_area(Rect::new(1_400_000.0, 0.0, 1_400_100.0, 100.0)));
    assert!(inf_doc.artboard_fits_drawing_area(Rect::new(1_400_000.0, 0.0, 1_400_500.0, 600.0)));
    assert_eq!(inf_doc.guide_effective_span(&v_guide), None);
}

/// A move changes both edges on either axis. The new artboard sizes determine the drawing area.
#[test]
fn artboards_that_would_move_off_the_drawing_area_are_found() {
    let mut doc = Document::new(800.0, 600.0);
    let da = doc.drawing_area();
    let board = |x: f64, w: f64| Rect::new(x, 0.0, x + w, 600.0);
    assert!(doc.moves_artboard_off_drawing_area(&[(0, board(da.x1 - 100.0, 800.0))]));
    assert!(!doc.moves_artboard_off_drawing_area(&[(0, board(da.x1 - 800.0, 800.0))]));
    assert!(!doc.moves_artboard_off_drawing_area(&[(0, board(0.0, da.x1 + 100.0))]), "a new width is no move");

    // A second artboard outside the area may go anywhere.
    doc.artboards.push(Artboard { rect: board(20_000.0, 500.0), id: 2, ..doc.artboards[0].clone() });
    assert!(!doc.moves_artboard_off_drawing_area(&[(1, board(50_000.0, 500.0))]));

    // While one artboard is longer than the standard area, the larger one counts; made shorter, the standard one.
    doc.artboards[0].rect = board(0.0, 20_000.0);
    doc.artboards[1].rect = board(100.0, 500.0);
    assert!(!doc.moves_artboard_off_drawing_area(&[(1, board(30_000.0, 500.0))]));
    assert!(doc.moves_artboard_off_drawing_area(&[(0, board(0.0, 800.0)), (1, board(30_000.0, 500.0))]));
    let left_resize = board(4_000.0, 16_000.0);
    assert!(!doc.moves_artboard_off_drawing_area(&[(0, left_resize)]));
    assert!(doc.moves_artboard_off_drawing_area(&[(0, left_resize), (1, board(30_000.0, 500.0))]));
    doc.canvas = CanvasKind::Infinite;
    assert!(!doc.moves_artboard_off_drawing_area(&[(0, board(0.0, 800.0)), (1, board(30_000.0, 500.0))]));
}

#[test]
fn on_canvas_art_bounds_keeps_full_bounds_of_partially_outside_objects() {
    let mut doc = Document::new(800.0, 600.0);
    let da = doc.drawing_area();
    let layer = doc.layers[0].id;
    let look = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::None, 0.0);

    // Object straddling the right edge of the drawing area: must NOT be clipped to da.x1.
    let partial = Rect::new(da.x1 - 200.0, 0.0, da.x1 + 1500.0, 500.0);
    let id1 = doc.alloc_id();
    doc.insert(Some(layer), 0, Node::path(id1, shapes::rectangle(partial), look.clone())).unwrap();
    assert_eq!(doc.on_canvas_art_bounds(), Some(partial));

    // Object completely outside the drawing area: excluded.
    let far = Rect::new(da.x1 + 50_000.0, 0.0, da.x1 + 50_100.0, 100.0);
    let id2 = doc.alloc_id();
    doc.insert(Some(layer), 1, Node::path(id2, shapes::rectangle(far), look.clone())).unwrap();
    assert_eq!(doc.on_canvas_art_bounds(), Some(partial));

    // A group with one member far outside: only the member on the drawing area counts, in a nested group too.
    let near = Rect::new(da.x0 + 100.0, 0.0, da.x0 + 200.0, 100.0);
    let mut member = |r| Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(r), look.clone()));
    let (near_member, far_member) = (member(near), member(far));
    let inner = Node::group(doc.alloc_id(), vec![near_member, far_member]);
    let inner_id = inner.id;
    let outer = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
    doc.insert(Some(layer), 2, outer.clone()).unwrap();
    assert_eq!(doc.on_canvas_art_bounds(), Some(partial.union(near)));
    // The paint of a group reaches past the members that count.
    let stroke = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 10.0);
    doc.node_mut(outer.id).unwrap().appearance = stroke.into();
    let painted = doc.on_canvas_art_bounds();
    assert!(painted.is_some_and(|b| b.x0 < near.x0 && b.x0 > da.x0));

    doc.node_mut(inner_id).unwrap().visible = false;
    assert_eq!(doc.on_canvas_art_bounds(), Some(partial.union(near)));
    doc.node_mut(inner_id).unwrap().appearance = doc.node(outer.id).unwrap().appearance.clone();
    assert_eq!(doc.on_canvas_art_bounds(), painted);

    // A member just outside counts when the paint of its group reaches the drawing area.
    let beside = Rect::new(da.x0 - 105.0, 0.0, da.x0 - 3.0, 100.0);
    let mut beside_doc = Document::new(800.0, 600.0);
    let member = Node::path(beside_doc.alloc_id(), shapes::rectangle(beside), look.clone());
    let group = beside_doc.alloc_id();
    let layer = beside_doc.layers[0].id;
    beside_doc.insert(Some(layer), 0, Node::group(group, vec![Arc::new(member)])).unwrap();
    assert_eq!(beside_doc.on_canvas_art_bounds(), None);
    beside_doc.node_mut(group).unwrap().appearance = doc.node(outer.id).unwrap().appearance.clone();
    assert!(beside_doc.on_canvas_art_bounds().is_some_and(|b| b.x0 < beside.x0 && b.x1 > da.x0));

    // One the paint does not reach is left out, also where a sharp corner of the stroke could reach that far.
    let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut beside_doc.node_mut(group).unwrap().children_mut().unwrap()[0]).kind else {
        panic!("a path")
    };
    *path = shapes::rectangle(beside - Vec2::new(20.0, 0.0));
    assert_eq!(beside_doc.on_canvas_art_bounds(), None);

    // The artboards count the same way: whole when they meet the drawing area, else not at all.
    let first = doc.artboards[0].rect;
    doc.artboards.push(Artboard { rect: partial, id: 2, ..doc.artboards[0].clone() });
    doc.artboards.push(Artboard { rect: far, id: 3, ..doc.artboards[0].clone() });
    assert_eq!(doc.on_canvas_artboard_bounds(), Some(first.union(partial)));

    // Clipping layer: clipped-out artwork outside the clip path must not expand on_canvas_art_bounds.
    let mut clipped_doc = Document::new(800.0, 600.0);
    let clip_layer = clipped_doc.layers[0].id;
    let clip_rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let clipped_out = Rect::new(5000.0, 0.0, 5100.0, 100.0);
    let cid = clipped_doc.alloc_id();
    let aid = clipped_doc.alloc_id();
    clipped_doc.insert(Some(clip_layer), 0, Node::path(cid, shapes::rectangle(clip_rect), look.clone())).unwrap();
    clipped_doc.insert(Some(clip_layer), 1, Node::path(aid, shapes::rectangle(clipped_out), look)).unwrap();
    if let NodeKind::Layer { clip, .. } = &mut Arc::make_mut(&mut clipped_doc.layers[0]).kind {
        *clip = true;
    }
    assert_eq!(clipped_doc.on_canvas_art_bounds(), Some(clip_rect));
}
