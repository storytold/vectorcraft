//! Pattern swatches, pattern editing mode and Repeat, driven through `Session::execute`.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::{PATTERN_EDIT_LAYER, RepeatKind, TileType, pattern_paint};
use vectorcraft_doc::{Node, NodeKind, OpacityMask};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::tests_menucmds::place_undecodable_png;
use crate::*;

include!("../../../engine/src/tests/support/pattern.rs");

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn close(a: Point, b: Point) -> bool {
    (a - b).hypot() < 1e-6
}

// ---------- patterns ----------

#[test]
fn make_creates_definition_swatch_and_edit_mode() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.pattern.make", &json!({})).unwrap();
    assert_eq!(v["name"], "New Pattern 1");
    let d = doc(&s);
    let def = d.pattern("New Pattern 1").unwrap();
    assert_eq!(def.tile, Rect::new(0.0, 0.0, 10.0, 10.0));
    assert!(d.swatch("New Pattern 1").is_some_and(|sw| matches!(sw.paint, Paint::Pattern { .. })));
    let pe = d.pattern_edit.as_ref().unwrap();
    assert_eq!(d.node(pe.layer).unwrap().name.as_deref(), Some(PATTERN_EDIT_LAYER));
    assert_eq!(d.node(pe.layer).unwrap().children().unwrap().len(), 1);
    // The original art stays in the document; new art goes into the edit layer.
    assert!(d.node(r).is_some());
    assert_eq!(s.doc().unwrap().insertion_parent(), Some(pe.layer));
}

#[test]
fn done_saves_edited_art_and_leaves_mode() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    // Draw another shape inside the pattern.
    rect(&mut s, 2.0, 2.0, 3.0, 3.0);
    s.execute("object.pattern.done", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern_edit.is_none());
    assert_eq!(d.pattern("P").unwrap().art.len(), 2);
    assert!(d.layers.iter().all(|l| l.name.as_deref() != Some(PATTERN_EDIT_LAYER)));
    assert!(s.doc().unwrap().isolation.is_none());
}

/// Exit Isolation Mode while a pattern is edited (the canvas context menu and the Layers panel
/// menu offer it) leaves pattern editing as Done does, with the drawn art saved into the pattern.
#[test]
fn exit_isolation_while_editing_a_pattern_saves_it_and_leaves_the_mode() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    rect(&mut s, 2.0, 2.0, 3.0, 3.0);
    s.execute("object.exitIsolation", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern_edit.is_none());
    assert_eq!(d.pattern("P").unwrap().art.len(), 2);
    assert!(d.layers.iter().all(|l| l.name.as_deref() != Some(PATTERN_EDIT_LAYER)));
    let st = s.doc().unwrap();
    assert_eq!((st.isolation, st.active_layer), (None, st.doc.default_layer()));
    assert_eq!(st.history.undo.last().unwrap().label, "Done Editing Pattern");
}

/// Point type that a Type tool click placed in the tile and left empty is discarded when Done or
/// Exit Isolation Mode leaves pattern editing, so the pattern does not keep it.
#[test]
fn empty_point_type_is_not_saved_into_the_pattern() {
    for cmd in ["object.pattern.done", "object.exitIsolation"] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 200.0, 200.0), v).unwrap();
        }
        assert!(s.tool_wants_text(), "{cmd}: the click places point type to edit");
        s.execute(cmd, &json!({})).unwrap();
        assert!(!s.tool_wants_text(), "{cmd}");
        let art = &doc(&s).pattern("P").unwrap().art;
        assert_eq!(art.len(), 1, "{cmd}: the tile keeps only the square");
        assert!(!matches!(art[0].kind, NodeKind::Text(_)), "{cmd}");
        let labels = s.doc().unwrap().history.undo.iter().map(|e| e.label.as_str()).collect::<Vec<_>>();
        assert_eq!(labels.last(), Some(&"Done Editing Pattern"), "{cmd}");
        assert!(!labels.contains(&"Type"), "{cmd}: {labels:?}");
    }
}

/// The same for new type that Undo empties while the Eyedropper holds its edit.
#[test]
fn point_type_emptied_with_the_eyedropper_is_not_saved_into_the_pattern() {
    for cmd in ["object.pattern.done", "object.exitIsolation"] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 200.0, 200.0), v).unwrap();
        }
        s.tool_text("Hi", v).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        s.select_tool("eyedropper", v).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.tool_options()["editing"].is_u64(), "{cmd}: the Eyedropper holds the edit of the empty type");
        s.execute(cmd, &json!({})).unwrap();
        let art = &doc(&s).pattern("P").unwrap().art;
        assert_eq!(art.len(), 1, "{cmd}: the tile keeps only the square");
        assert!(!matches!(art[0].kind, NodeKind::Text(_)), "{cmd}");
    }
}

/// The same while a Cmd/Ctrl press has lent the Selection tool to the Type tool: Done or Exit
/// Isolation Mode before the release gives the Type tool back first, so the empty point type is
/// still discarded, and the release that follows leaves the tile as it is.
#[test]
fn empty_point_type_is_not_saved_into_the_pattern_during_a_cmd_press() {
    for cmd in ["object.pattern.done", "object.exitIsolation"] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 200.0, 200.0), v).unwrap();
        }
        let press = Mods { cmd: true, ..Mods::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 300.0).with_mods(press), v).unwrap();
        assert_eq!(s.tool_id(), "selection", "{cmd}: the press lends the Selection tool");
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(s.tool_id(), "type", "{cmd}: the Type tool is back");
        assert!(!s.tool_wants_text(), "{cmd}");
        s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0).with_mods(press), v).unwrap();
        let art = &doc(&s).pattern("P").unwrap().art;
        assert_eq!(art.len(), 1, "{cmd}: the tile keeps only the square");
        assert!(!matches!(art[0].kind, NodeKind::Text(_)), "{cmd}");
    }
}

/// Done during a drag of the lent Selection tool keeps the drag as its own step before the tile is
/// saved, so no drag is left open for the release to end. With Real-time Drawing and Editing off,
/// the drag's last position is applied first, as the release would apply it.
#[test]
fn done_during_a_lent_selection_drag_keeps_the_drag_as_its_own_step() {
    for real_time in [true, false] {
        let mut s = session();
        s.prefs.placeholder_text = false;
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
        let st = s.doc().unwrap();
        let b = st.doc.bounds_of(&st.selection.objects, false).expect("the tile art is selected");
        let c = b.center();
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 200.0, 200.0), v).unwrap();
        }
        let press = Mods { cmd: true, ..Mods::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, c.x, c.y).with_mods(press), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, c.x + 20.0, c.y).with_mods(press), v).unwrap();
        assert!(s.in_interaction(), "{real_time}: the lent Selection tool drags the square");
        s.execute("object.pattern.done", &json!({})).unwrap();
        assert!(!s.in_interaction(), "{real_time}: the drag is kept before the tile is saved");
        assert_eq!(s.tool_id(), "type", "{real_time}");
        s.pointer(&PointerEvent::new(PointerKind::Up, c.x + 20.0, c.y).with_mods(press), v).unwrap();
        let labels = s.doc().unwrap().history.undo.iter().map(|e| e.label.as_str()).collect::<Vec<_>>();
        assert_eq!(labels.last(), Some(&"Done Editing Pattern"), "{real_time}: {labels:?}");
        assert!(labels.contains(&"Move"), "{real_time}: {labels:?}");
        let art = &doc(&s).pattern("P").unwrap().art;
        assert_eq!(art.len(), 1, "{real_time}: the tile keeps only the square");
        assert!(!matches!(art[0].kind, NodeKind::Text(_)), "{real_time}");
    }
}

#[test]
fn cancel_new_pattern_removes_it() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    assert!(doc(&s).pattern("P").is_none());
    assert!(doc(&s).swatch("P").is_none());
    assert_eq!(doc(&s).layers.len(), 1);
}

/// A 30×40 blue rectangle at (100, 100) with no stroke, selected.
fn blue_rect(s: &mut Session) -> NodeId {
    let b = rect(s, 100.0, 100.0, 30.0, 40.0);
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [b.0], "none": true})).unwrap();
    sel(s, &[b]);
    b
}

/// Replace Pattern Art gives the pattern copies of the selected art as its tile art in one undo
/// step: the pattern keeps its name, swatch, place and options, the tile keeps its size and moves as
/// far as the art's bounds moved, art painted with it keeps the paint, and the selected art stays on
/// the canvas, selected. Undo and Redo swap the two tiles.
#[test]
fn replace_art_gives_a_pattern_new_tile_art() {
    let mut s = session();
    let red = make_dots(&mut s);
    let filled = rect(&mut s, 200.0, 200.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [filled.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"name": "Dots", "tileType": "hexByRow"})).unwrap();
    let blue = blue_rect(&mut s);
    let old = doc(&s).pattern("Dots").unwrap().clone();
    let place = |s: &Session| doc(s).swatches_iter().position(|w| w.name == "Dots");
    let (at, swatches, steps) = (place(&s), doc(&s).swatches_iter().count(), s.doc().unwrap().history.undo.len());
    let v = s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    assert_eq!(v["name"], "Dots");
    let d = doc(&s);
    let def = d.pattern("Dots").unwrap();
    assert_eq!(def.art.len(), 1);
    assert_eq!(def.art[0].kind, node(&s, blue).kind, "the tile art is the blue rectangle");
    assert_eq!(def.art[0].appearance, node(&s, blue).appearance);
    assert_ne!(def.art[0].id, blue, "a copy with an id of its own");
    // The red square's bounds start at (0, 0) and the blue rectangle's at (100, 100).
    assert_eq!(def.tile, old.tile + craft_geom::Vec2::new(100.0, 100.0), "the tile moves with the art");
    assert_eq!((def.tile_type, &def.name), (old.tile_type, &old.name), "the options stay");
    assert_eq!((d.patterns.len(), place(&s), d.swatches_iter().count()), (1, at, swatches), "no new pattern or swatch");
    assert!(is_pattern(&node(&s, filled).appearance.fill_paint(), "Dots"), "the filled art keeps the pattern");
    assert!(d.node(blue).is_some() && d.node(red).is_some(), "the art stays");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), vec![blue], "the art stays selected");
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.undo.last().map(|e| e.label.as_str())), (steps + 1, Some("Replace Pattern Art")));
    let new = def.art.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap(), &old, "Undo gives the old tile art back");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().art, new, "Redo gives the new tile art");
}

/// With Size Tile to Art on, the tile fits the new art (and its spacing); `ids` names the art.
#[test]
fn replace_art_fits_the_tile_when_size_tile_to_art_is_on() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("pattern.options", &json!({"name": "Dots", "sizeTileToArt": true, "hSpacing": 4, "vSpacing": 6})).unwrap();
    let blue = blue_rect(&mut s);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [blue.0]})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile, Rect::new(98.0, 97.0, 132.0, 143.0));
}

/// Art that matches the tile art already, its own ids aside, records no undo step.
#[test]
fn replace_art_that_matches_the_tile_art_records_nothing() {
    let mut s = session();
    make_dots(&mut s);
    blue_rect(&mut s);
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    assert_eq!(doc(&s), &before);
}

/// Art whose objects each have an opacity mask of their own matches tile art whose objects share one such mask.
#[test]
fn replace_art_with_a_mask_for_each_object_matches_a_shared_mask() {
    let mut s = session();
    make_dots(&mut s);
    let ids = [0.0, 20.0].map(|x| rect(&mut s, x, 0.0, 10.0, 10.0));
    let mask = OpacityMask::new(Node::group(doc_mut(&mut s).alloc_id(), vec![]), true);
    for id in ids {
        edit_node(&mut s, id, |n| n.extras_mut().mask = Some(Box::new(mask.clone())));
    }
    sel(&mut s, &ids);
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    let [first, second] = [0, 1].map(|i| doc(&s).pattern("Dots").unwrap().art[i].extras().mask.clone().unwrap());
    assert!(Arc::ptr_eq(&first.art, &second.art));

    let own = OpacityMask::new(Node::group(doc_mut(&mut s).alloc_id(), vec![]), true);
    edit_node(&mut s, ids[1], |n| n.extras_mut().mask = Some(Box::new(own)));
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    assert_eq!(doc(&s), &before);

    edit_node(&mut s, ids[1], |n| n.extras_mut().mask.as_mut().unwrap().invert = true);
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "an inverted mask is another mask");
}

/// The geometric bounds of object `id`.
fn bounds_of(s: &Session, id: NodeId) -> Rect {
    node(s, id).geometric_bounds().unwrap()
}

/// Place Pattern Art places a copy of the tile art in a group with an unpainted rectangle of the
/// tile at its back, centered where it is asked for (by default the first artboard's center), in
/// the current layer, selected, as one undo step; the pattern does not change.
#[test]
fn place_art_places_the_tile_art_with_its_tile() {
    let mut s = session();
    let red = make_dots(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap().clone();
    assert_eq!(def.tile, Rect::new(-5.0, -5.0, 15.0, 15.0));
    let steps = s.doc().unwrap().history.undo.len();
    let id = id_of(&s.execute("pattern.placeArt", &json!({"name": "Dots", "x": 200, "y": 150})).unwrap());
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.history.undo.last().map(|e| e.label.as_str())), (steps + 1, Some("Place Pattern Art")));
    assert_eq!(st.selection.objects.to_vec(), vec![id], "the copy is selected");
    assert_eq!(st.doc.parent_of(id), Some(st.doc.layers[0].id), "in the current layer");
    assert_eq!(doc(&s).pattern("Dots").unwrap(), &def, "the pattern stays as it was");
    let group = node(&s, id);
    let NodeKind::Group { children, clip: false } = &group.kind else { panic!("a group: {:?}", group.kind) };
    let [marker, art] = children.as_slice() else { panic!("the tile and the art: {children:?}") };
    // The tile, centered on (200, 150), is unpainted; the art keeps its place in the tile.
    assert_eq!(marker.geometric_bounds(), Some(Rect::new(190.0, 140.0, 210.0, 160.0)));
    assert!(marker.appearance.fill_paint().is_none() && marker.appearance.stroke().is_none_or(|k| k.paint.is_none()));
    assert_eq!(art.geometric_bounds(), Some(Rect::new(195.0, 145.0, 205.0, 155.0)));
    assert_eq!(art.appearance, def.art[0].appearance);
    assert!(art.id != red && art.id != def.art[0].id, "a copy with an id of its own");
    // Without a position: the first artboard's center (the document is 400 × 400).
    let centered = id_of(&s.execute("pattern.placeArt", &json!({"name": "Dots"})).unwrap());
    assert_eq!(bounds_of(&s, centered).center(), Point::new(200.0, 200.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(doc(&s).node(id).is_none() && doc(&s).node(centered).is_none(), "Undo removes the copies");
}

/// `pattern.addFromDocument` adds another open document's pattern with its swatch in one undo step, under a numbered
/// name beside another pattern of its name; the same pattern is used again with no edit; a pattern of the document
/// itself that has no swatch gets one; a missing pattern, a closed document and bad params are errors with no edit.
#[test]
fn another_documents_pattern_is_added_with_its_swatch() {
    const C: &str = "pattern.addFromDocument";
    let mut s = session();
    make_dots(&mut s);
    let source = s.doc().unwrap().uid;
    let source_doc = s.doc().unwrap().doc.clone();
    let red = doc(&s).pattern("Dots").unwrap().art[0].appearance.fill_paint();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    // The new document's own Dots is a wide blue bar.
    let bar = rect(&mut s, 0.0, 0.0, 30.0, 5.0);
    s.execute("paint.setFill", &json!({"ids": [bar.0], "color": "#0000ff"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [bar.0], "name": "Dots", "edit": false})).unwrap();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let (own, before) = (doc(&s).pattern("Dots").unwrap().clone(), steps(&s));
    let p = json!({"sourceDocument": source, "name": "Dots"});
    let r = s.execute(C, &p).unwrap();
    assert_eq!((steps(&s), r["added"].as_bool()), (before + 1, Some(true)), "one undo step");
    let (name, swatch) = (r["name"].as_str().unwrap().to_string(), r["swatch"].as_str().unwrap().to_string());
    assert_ne!(name, "Dots");
    assert_eq!(doc(&s).pattern(&name).unwrap().art[0].appearance.fill_paint(), red, "the source's art");
    assert_eq!(doc(&s).swatch(&swatch).unwrap().paint, pattern_paint(&name));
    assert_eq!(doc(&s).pattern("Dots").unwrap(), &own, "the document's own pattern stays");
    let again = s.execute(C, &p).unwrap();
    assert_eq!(again, json!({"name": name, "swatch": swatch, "added": false}));
    assert_eq!(steps(&s), before + 1, "the same pattern is used with no edit");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((doc(&s).patterns.len(), doc(&s).swatch(&swatch).is_some()), (1, false), "undo takes both");
    // The active document's own pattern: its swatch, or a new one when it has none.
    let active = s.doc().unwrap().uid;
    let p = json!({"sourceDocument": active, "name": "Dots"});
    assert_eq!(s.execute(C, &p).unwrap(), json!({"name": "Dots", "swatch": "Dots", "added": false}));
    s.edit("Test", |d, _| {
        d.swatches.retain(|w| w.name != "Dots");
        Ok(())
    })
    .unwrap();
    assert_eq!(s.execute(C, &p).unwrap(), json!({"name": "Dots", "swatch": "Dots", "added": true}));
    // Errors change nothing.
    let before = (steps(&s), doc(&s).clone());
    for p in [
        json!({"sourceDocument": source, "name": "Nope"}),
        json!({"sourceDocument": source}),
        json!({"sourceDocument": source, "name": "Dots", "swatch": "Dots"}),
        json!({"sourceDocument": source, "swatch": "Nope"}),
        json!({"sourceDocument": source, "swatch": "[Registration]"}),
        json!({"name": "Dots"}),
        json!({"sourceDocument": "1", "name": "Dots"}),
        json!({"sourceDocument": u64::MAX, "name": "Dots"}),
    ] {
        assert!(s.execute(C, &p).is_err(), "{p}");
        assert_eq!((steps(&s), doc(&s)), (before.0, &before.1), "{p}");
    }
    assert!(s.set_active(0));
    assert_eq!(*s.doc().unwrap().doc, *source_doc, "the source document is left as it was");
}

/// `pattern.addFromDocument` with a pattern swatch keeps the swatch's own placement and name; the global color its art
/// uses stays apart from another color of that name in the document; in a CMYK document its RGB colors become CMYK.
/// Added again, each one is found.
#[test]
fn another_documents_pattern_keeps_its_placement_and_colors() {
    const C: &str = "pattern.addFromDocument";
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Ink"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [r.0], "name": "Dots", "edit": false})).unwrap();
    let xf = Affine::scale(0.5);
    s.edit("Test", |d, _| {
        let paint = Paint::Pattern { pattern: "Dots".into(), xf };
        d.swatches.push(vectorcraft_color::Swatch { name: "Small Dots".into(), paint, global: false, spot: false });
        d.swatches.push(vectorcraft_color::Swatch { name: "Dots copy".into(), paint: pattern_paint("Dots"), global: false, spot: false });
        Ok(())
    })
    .unwrap();
    let source = s.doc().unwrap().uid;
    let p = json!({"sourceDocument": source, "swatch": "Small Dots"});
    // A document with a blue Ink and the same pattern painted with it.
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#0000ff", "global": true})).unwrap();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Ink"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [r.0], "name": "Dots", "edit": false})).unwrap();
    let color = |s: &Session, name: &str| doc(s).pattern(name).unwrap().art[0].appearance.fill_paint().color().unwrap();
    let added = s.execute(C, &p).unwrap();
    let name = added["name"].as_str().unwrap().to_string();
    assert_ne!(name, "Dots", "the document's Dots shows its own blue Ink");
    assert_eq!(color(&s, &name).to_hex(), "#ff0000", "the source's Ink");
    assert_eq!(added["swatch"], json!("Small Dots"));
    assert_eq!(doc(&s).swatch("Small Dots").unwrap().paint, Paint::Pattern { pattern: name.clone(), xf });
    assert_eq!(doc(&s).swatches_iter().filter(|w| w.paint == pattern_paint(&name)).count(), 0, "only the placed swatch comes in");
    assert_eq!(s.execute(C, &p).unwrap(), json!({"name": name, "swatch": "Small Dots", "added": false}));
    // A CMYK document.
    s.execute("file.new", &json!({"width": 400, "height": 400, "colorMode": "cmyk"})).unwrap();
    let added = s.execute(C, &p).unwrap();
    let name = added["name"].as_str().unwrap().to_string();
    assert!(matches!(color(&s, &name), vectorcraft_color::Color::Cmyk { .. }), "{:?}", color(&s, &name));
    assert_eq!(s.execute(C, &p).unwrap()["added"], json!(false));
    // A swatch with a name of its own comes in alone.
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let added = s.execute(C, &json!({"sourceDocument": source, "swatch": "Dots copy"})).unwrap();
    assert_eq!(added, json!({"name": "Dots", "swatch": "Dots copy", "added": true}));
    assert_eq!(doc(&s).swatches_iter().filter(|w| w.paint == pattern_paint("Dots")).count(), 1);
}

/// Text typed when `pattern.addFromDocument` runs stays, as its own undo step.
#[test]
fn adding_another_documents_pattern_keeps_the_text_being_typed() {
    let mut s = session();
    make_dots(&mut s);
    let source = s.doc().unwrap().uid;
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = id_of(&s.execute("text.create", &json!({"x": 50, "y": 50, "text": "ab"})).unwrap());
    s.begin_interaction("Typing").unwrap();
    // Typing not in the document yet, as with Real-time Drawing off: ending the typing puts it there.
    s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("text.setText".into(), json!({"ids": [id.0], "text": "abc"})));
    assert!(s.typing_in_progress());
    s.execute("pattern.addFromDocument", &json!({"sourceDocument": source, "name": "Dots"})).unwrap();
    let text = |s: &Session| {
        let NodeKind::Text(t) = node(s, id).kind else { panic!("the type") };
        t.plain_text()
    };
    assert_eq!((text(&s), doc(&s).pattern("Dots").is_some()), ("abc".to_string(), true));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((text(&s), doc(&s).pattern("Dots").is_some()), ("abc".to_string(), false), "undo takes only the pattern");
}

/// The placed copy, edited and given back with Replace Pattern Art, becomes the tile art, and its
/// rectangle becomes the tile: the art keeps its place in the tile, so the pattern draws the same
/// arrangement with the new art. Given back unchanged, nothing is recorded.
#[test]
fn placed_art_given_back_keeps_its_place_in_the_tile() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let id = id_of(&s.execute("pattern.placeArt", &json!({"name": "Dots", "x": 200, "y": 150})).unwrap());
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [id.0]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    let def = doc(&s).pattern("Dots").unwrap().clone();
    assert_eq!(def.tile, Rect::new(190.0, 140.0, 210.0, 160.0), "the rectangle is the tile");
    assert_eq!(def.art.len(), 1, "the rectangle is not part of the art: {:?}", def.art);
    assert_eq!(def.art[0].geometric_bounds(), Some(Rect::new(195.0, 145.0, 205.0, 155.0)));
    let old = before.pattern("Dots").unwrap();
    let place = |tile: Rect, art: &[Arc<Node>]| vectorcraft_doc::live::nodes_bounds(art).unwrap().origin() - tile.origin();
    assert_eq!(place(def.tile, &def.art), place(old.tile, &old.art), "the art keeps its place in the tile");
    // Given back again without a change: nothing to record.
    let (again, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [id.0]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
    assert_eq!(doc(&s), &again);
    // Edited (the art recolored and the rectangle widened, ungrouped): the new art and tile.
    let NodeKind::Group { children, .. } = &node(&s, id).kind else { panic!("a group") };
    let (marker, art) = (children[0].id, children[1].id);
    s.execute("paint.setFill", &json!({"ids": [art.0], "color": "#0000ff"})).unwrap();
    sel(&mut s, &[id]);
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(doc(&s).node(id).is_none() && doc(&s).node(marker).is_some() && doc(&s).node(art).is_some(), "ungrouped");
    s.execute("object.transform", &json!({"ids": [marker.0], "matrix": [2, 0, 0, 1, -190, 0]})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [marker.0, art.0]})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert_eq!(def.tile, Rect::new(190.0, 140.0, 230.0, 160.0), "the widened rectangle is the tile");
    assert_eq!(def.art.len(), 1);
    assert_eq!(def.art[0].appearance, node(&s, art).appearance, "the recolored art");
}

/// Only an unpainted rectangle at the back of the art is the tile: a painted one, or an unpainted
/// one in front of other art, is tile art like any other, and a rectangle alone leaves no art.
#[test]
fn only_an_unpainted_rectangle_at_the_back_is_the_tile() {
    let mut s = session();
    make_dots(&mut s);
    let back = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    let front = rect(&mut s, 110.0, 110.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [front.0], "color": "#00ff00"})).unwrap();
    // Painted: art.
    s.execute("paint.setFill", &json!({"ids": [back.0], "color": "#ffffff"})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [back.0, front.0]})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().art.len(), 2);
    // Unpainted, but in front of the other art: art.
    s.execute("paint.setFill", &json!({"ids": [back.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [back.0], "none": true})).unwrap();
    sel(&mut s, &[back]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [back.0, front.0]})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().art.len(), 2);
    // Unpainted and at the back: the tile.
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [back.0, front.0]})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert_eq!((def.art.len(), def.tile), (1, Rect::new(100.0, 100.0, 140.0, 140.0)));
    // A rectangle alone is a tile with no art.
    let err = s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [back.0]})).unwrap_err();
    assert!(err.to_string().contains("select the art for the pattern tile"), "{err}");
    // An unpainted path through the four corners of its bounds in a crossing order is not a
    // rectangle: art.
    let corners = [(200, 200), (240, 240), (240, 200), (200, 240)];
    let anchors: Vec<_> = corners.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    let bowtie = NodeId(s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [bowtie.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [bowtie.0], "none": true})).unwrap();
    sel(&mut s, &[bowtie]);
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [bowtie.0, front.0]})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert_eq!(def.art.len(), 2, "the crossing path is art: {:?}", def.art);
    assert_ne!(def.tile, Rect::new(200.0, 200.0, 240.0, 240.0), "the crossing path is not the tile");
}

/// Place Pattern Art is refused, changing nothing, for a missing or unknown name, a position that
/// is not a number, a pattern with no art, while a pattern is edited and on a locked layer.
#[test]
fn place_art_is_refused_without_changing_anything() {
    let mut s = session();
    make_dots(&mut s);
    doc_mut(&mut s).patterns.push(vectorcraft_doc::pattern::PatternDef::new("Empty", vec![]));
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    let unchanged = |s: &Session, case: &str| {
        assert_eq!(doc(s), &before, "{case}: the document stays");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{case}: no undo step");
    };
    for (case, p, why) in [
        ("no name", json!({}), "missing name"),
        ("no pattern", json!({"name": "Stripes"}), "no pattern `Stripes`"),
        ("x not a number", json!({"name": "Dots", "x": "100"}), "`x` must be a number"),
        ("y not a number", json!({"name": "Dots", "y": true}), "`y` must be a number"),
        ("no art", json!({"name": "Empty"}), "no artwork"),
    ] {
        let err = s.execute("pattern.placeArt", &p).unwrap_err();
        assert!(err.to_string().contains(why), "{case}: {err}");
        unchanged(&s, case);
    }
    let layer = doc(&s).layers[0].id;
    s.execute("layer.setProps", &json!({"ids": [layer.0], "locked": true})).unwrap();
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    let err = s.execute("pattern.placeArt", &json!({"name": "Dots"})).unwrap_err();
    assert_eq!(err.to_string(), "the target layer is locked or hidden");
    assert_eq!((doc(&s), s.doc().unwrap().history.undo.len()), (&before, steps), "locked: unchanged");
    s.execute("layer.setProps", &json!({"ids": [layer.0], "locked": false})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    let err = s.execute("pattern.placeArt", &json!({"name": "Dots"})).unwrap_err();
    assert!(matches!(&err, EngineError::Disabled(_, w) if w == "finish editing the pattern first"), "while editing: {err}");
    assert_eq!((doc(&s), s.doc().unwrap().history.undo.len()), (&before, steps), "while editing: unchanged");
}

/// Replace Pattern Art is refused, changing nothing, for a missing name or pattern, with no art,
/// while a pattern is edited, and for art painted with the pattern itself, directly, through
/// another pattern, through a symbol, through the paints a graph stores, through a graph design a
/// graph draws its columns with, through the art of a brush on a stroke and through the symbol of an
/// inline graphic in type.
#[test]
fn replace_art_is_refused_without_changing_anything() {
    let mut s = session();
    make_dots(&mut s);
    // "Holds dots": a pattern whose tile is painted with Dots.
    let other = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [other.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[other]);
    s.execute("object.pattern.make", &json!({"name": "Holds dots", "edit": false})).unwrap();
    let via = rect(&mut s, 150.0, 150.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [via.0], "swatch": "Holds dots"})).unwrap();
    let stroked = rect(&mut s, 200.0, 200.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"ids": [stroked.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[stroked]);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Dotted"})).unwrap());
    let graph = graph_painted_with(&mut s, "Dots");
    // A graph whose stored columns name design "Dotted columns", drawn with Dots, before it is drawn
    // again.
    let design = rect(&mut s, 300.0, 300.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [design.0], "swatch": "Dots"})).unwrap();
    s.execute("graph.design", &json!({"new": "Dotted columns", "ids": [design.0]})).unwrap();
    let v = s.execute("graph.create", &json!({"type": "column", "x": 300, "y": 200, "width": 60, "height": 40, "csv": ",2024\nQ1,3"}));
    let designed = id_of(&v.unwrap());
    let mut extras = doc_mut(&mut s).node_mut(designed).unwrap().extras_mut();
    extras.graph.as_mut().unwrap().series_columns =
        vec![Some(vectorcraft_doc::ColumnDesign { design: "Dotted columns".into(), ..Default::default() })];
    drop(extras);
    // A path stroked with an art brush whose art is filled with Dots.
    let brush_art = rect(&mut s, 300.0, 350.0, 20.0, 5.0);
    s.execute("paint.setFill", &json!({"ids": [brush_art.0], "swatch": "Dots"})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Dotted brush", "ids": [brush_art.0]})).unwrap();
    let brushed = rect(&mut s, 300.0, 380.0, 40.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [brushed.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [brushed.0], "color": "#000000"})).unwrap();
    s.execute("brush.apply", &json!({"name": "Dotted brush", "ids": [brushed.0]})).unwrap();
    // Type that shows symbol "Dotted" as an inline graphic.
    let typed = id_of(&s.execute("text.create", &json!({"x": 20, "y": 420, "text": "Hi"})).unwrap());
    s.execute("text.insertInline", &json!({"id": typed.0, "at": 0, "symbol": "Dotted"})).unwrap();
    let plain = blue_rect(&mut s);
    let unchanged = |s: &Session, before: &vectorcraft_doc::Document, steps: usize, case: &str| {
        assert_eq!(doc(s), before, "{case}: the document stays");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{case}: no undo step");
    };
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    for (case, p, why) in [
        ("no name", json!({}), "missing name".to_string()),
        ("no pattern", json!({"name": "Stripes"}), "no pattern `Stripes`".into()),
        ("no art", json!({"name": "Dots", "ids": []}), "select the art for the pattern tile".into()),
        ("painted with it", json!({"name": "Dots", "ids": [other.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through a pattern", json!({"name": "Dots", "ids": [via.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through a symbol", json!({"name": "Dots", "ids": [instance.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through a graph's paints", json!({"name": "Dots", "ids": [graph.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through a graph design", json!({"name": "Dots", "ids": [designed.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through a brush", json!({"name": "Dots", "ids": [brushed.0]}), "art painted with `Dots` can't be its tile".into()),
        ("through an inline graphic", json!({"name": "Dots", "ids": [typed.0]}), "art painted with `Dots` can't be its tile".into()),
    ] {
        let err = s.execute("object.pattern.replaceArt", &p).unwrap_err();
        assert!(err.to_string().contains(&why), "{case}: {err}");
        unchanged(&s, &before, steps, case);
    }
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    let err = s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap_err();
    assert!(err.to_string().contains("select the art for the pattern tile"), "nothing selected: {err}");
    unchanged(&s, &before, steps, "nothing selected");
    s.execute("object.pattern.edit", &json!({"name": "Holds dots"})).unwrap();
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    let err = s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [plain.0]})).unwrap_err();
    assert!(matches!(&err, EngineError::Disabled(_, w) if w == "finish editing the pattern first"), "while editing: {err}");
    unchanged(&s, &before, steps, "while editing");
}

/// Make, Replace Pattern Art and the Repeat commands return an error, changing nothing, when an
/// `ids` entry names no object, also beside one that does: they never act on the rest alone.
#[test]
fn pattern_and_repeat_commands_refuse_an_unknown_id_without_changing_anything() {
    let mut s = session();
    make_dots(&mut s);
    let blue = blue_rect(&mut s);
    let (before, steps) = (doc(&s).clone(), s.doc().unwrap().history.undo.len());
    for (cmd, p) in [
        ("object.pattern.replaceArt", json!({"name": "Dots", "ids": [blue.0, 9999]})),
        ("object.pattern.make", json!({"name": "P", "ids": [blue.0, 9999]})),
        ("object.repeat.radial", json!({"ids": [blue.0, 9999]})),
        ("object.repeat.grid", json!({"ids": [9999, blue.0]})),
        ("object.repeat.mirror", json!({"ids": [9999]})),
    ] {
        let err = s.execute(cmd, &p).unwrap_err();
        assert!(err.to_string().contains("no such object id 9999"), "{cmd}: {err}");
        assert_eq!(doc(&s), &before, "{cmd}: the document stays");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{cmd}: no undo step");
    }
}

fn doc_mut(s: &mut Session) -> &mut vectorcraft_doc::Document {
    Arc::make_mut(&mut s.doc_mut().unwrap().doc)
}

fn is_pattern(p: &Paint, name: &str) -> bool {
    matches!(p, Paint::Pattern { pattern, .. } if pattern == name)
}

/// How many paints of pattern `name` the document holds: in the art and the definitions
/// ([`vectorcraft_doc::Document::visit_paints`]), the swatches, the character styles and the
/// stored brush library.
fn pattern_uses(d: &vectorcraft_doc::Document, name: &str) -> usize {
    let mut n = 0;
    d.visit_paints(&mut |p| n += usize::from(is_pattern(p, name)));
    n += d.swatches_iter().filter(|w| is_pattern(&w.paint, name)).count();
    let styled = d.char_styles.iter().flat_map(|c| ["fill", "stroke"].map(|k| c.attrs.get(k).cloned())).flatten();
    n += styled.filter(|v| serde_json::from_value::<Paint>(v.clone()).is_ok_and(|p| is_pattern(&p, name))).count();
    let needle = format!("\"pattern\":\"{name}\"");
    n + d.unknown.get(vectorcraft_brush::DOC_KEY).map_or(0, |v| v.to_string().matches(&needle).count())
}

/// Canceling a new pattern removes every swatch of it, a color group's included, and the fills and
/// strokes of it on art outside the editing layer become no paint. The object's other paints, and
/// a swatch that only shares the pattern's name, stay.
#[test]
fn cancel_new_pattern_forgets_group_swatch_and_outside_fills_and_strokes() {
    let mut s = session();
    let other = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setStroke", &json!({"ids": [other.0], "color": "#00ff00"})).unwrap();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Tiles"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [other.0], "swatch": "Tiles"})).unwrap();
    let d = doc_mut(&mut s);
    let solid = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    d.swatch_groups.push(vectorcraft_color::SwatchGroup {
        name: "Mine".into(),
        swatches: vec![
            vectorcraft_color::Swatch { name: "Grouped".into(), paint: pattern_paint("Tiles"), global: false, spot: false },
            vectorcraft_color::Swatch { name: "Tiles".into(), paint: solid.clone(), global: false, spot: false },
        ],
    });
    assert!(pattern_uses(doc(&s), "Tiles") >= 3);
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern("Tiles").is_none());
    assert_eq!(pattern_uses(d, "Tiles"), 0);
    assert!(d.swatch("Grouped").is_none(), "the group's pattern swatch goes");
    assert_eq!(d.swatch("Tiles").map(|w| &w.paint), Some(&solid), "a color swatch named like the pattern stays");
    let n = node(&s, other);
    assert!(n.appearance.fill_paint().is_none());
    assert!(matches!(n.appearance.stroke_paint(), Paint::Solid { .. }), "the stroke stays");
}

/// Save a Copy keeps the copy as its own pattern when the new pattern is canceled, and the copy's
/// tile art loses its paints of the canceled pattern.
#[test]
fn cancel_new_pattern_forgets_its_paints_in_a_saved_copy() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Tiles"})).unwrap();
    let layer = doc(&s).pattern_edit.as_ref().unwrap().layer;
    let tile = doc(&s).node(layer).unwrap().children().unwrap()[0].id;
    // An edit that paints the tile with its own pattern is refused, so the paint is set directly.
    doc_mut(&mut s).node_mut(tile).unwrap().appearance.set_fill(pattern_paint("Tiles"));
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({})).unwrap()["name"], "Tiles copy");
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let d = doc(&s);
    let copy = d.pattern("Tiles copy").expect("the copy stays");
    assert_eq!(copy.art.len(), 1);
    assert!(copy.art[0].appearance.fill_paint().is_none());
    assert_eq!(pattern_uses(d, "Tiles"), 0);
}

/// The objects of the tile being edited.
fn tile_art(s: &Session) -> Vec<NodeId> {
    let layer = doc(s).pattern_edit.as_ref().unwrap().layer;
    doc(s).node(layer).unwrap().children().unwrap().iter().map(|n| n.id).collect()
}

/// An edit that would make the tile art paint the pattern being edited is refused at once: as a
/// fill or a stroke, and through another pattern, a symbol, an inline graphic in type or a brush.
/// It changes nothing, new art's paints included, so Done still saves the tile.
#[test]
fn the_edited_tile_cant_paint_its_own_pattern() {
    let mut s = session();
    make_dots(&mut s);
    let outside = rect(&mut s, 150.0, 150.0, 10.0, 10.0);
    let dotted = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [dotted.0], "swatch": "Dots"})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Dotted brush", "ids": [dotted.0]})).unwrap();
    sel(&mut s, &[dotted]);
    s.execute("object.pattern.make", &json!({"name": "Holds dots", "edit": false})).unwrap();
    sel(&mut s, &[dotted]);
    s.execute("symbol.new", &json!({"name": "Dotted"})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let tile = tile_art(&s)[0];
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let typed = id_of(&s.execute("text.create", &json!({"x": 2, "y": 8, "text": "Hi"})).unwrap());
    let solid = rect(&mut s, 10.0, 10.0, 10.0, 10.0);
    sel(&mut s, &[solid]);
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null, "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}}))
        .unwrap();
    let (before, steps, paint) = (doc(&s).clone(), s.doc().unwrap().history.undo.len(), s.paint.clone());
    for (cmd, p) in [
        ("paint.setFill", json!({"ids": [tile.0], "swatch": "Dots"})),
        ("paint.setStroke", json!({"ids": [tile.0], "swatch": "Dots"})),
        ("paint.setFill", json!({"ids": [tile.0], "swatch": "Holds dots"})),
        ("symbol.place", json!({"name": "Dotted", "x": 5, "y": 5})),
        ("text.insertInline", json!({"id": typed.0, "at": 0, "symbol": "Dotted"})),
        ("brush.apply", json!({"name": "Dotted brush", "ids": [tile.0]})),
        ("threeD.mapGraphic", json!({"symbol": "Dotted", "ids": [solid.0]})),
    ] {
        let err = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(err.contains("a pattern can't paint its own tile"), "{cmd} {p}: {err}");
        assert_eq!(doc(&s), &before, "{cmd} {p}: the document stays");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{cmd} {p}: no undo step");
        assert_eq!(s.paint, paint, "{cmd} {p}: new art's paints stay");
    }
    // Art outside the tile takes the pattern while it is edited.
    s.execute("paint.setFill", &json!({"ids": [outside.0], "swatch": "Dots"})).unwrap();
    assert!(is_pattern(&node(&s, outside).appearance.fill_paint(), "Dots"));
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#0000ff"})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern_edit.is_none());
    let art = &d.pattern("Dots").unwrap().art;
    assert_eq!(art.len(), 3, "the square, the type and the solid");
    assert_eq!(art[0].appearance.fill_paint(), Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
}

/// A shape drawn in the tile while new art's fill is the pattern being edited is refused, and it is
/// drawn once another fill is picked. An unfilled line does not take that fill and is drawn at once.
#[test]
fn new_art_painted_with_the_edited_pattern_is_refused_until_another_paint_is_picked() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Dots"})).unwrap();
    let square = json!({"x": 5, "y": 5, "width": 3, "height": 3});
    let err = s.execute("shape.rectangle", &square).unwrap_err().to_string();
    assert!(err.contains("a pattern can't paint its own tile"), "{err}");
    assert_eq!(tile_art(&s).len(), 1);
    s.execute("shape.line", &json!({"x1": 1, "y1": 1, "x2": 9, "y2": 9, "fill": true})).unwrap_err();
    s.execute("shape.line", &json!({"x1": 1, "y1": 1, "x2": 9, "y2": 9, "select": false})).unwrap();
    assert_eq!(tile_art(&s).len(), 2, "the unfilled line alone");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("shape.rectangle", &square).unwrap();
    assert_eq!(tile_art(&s).len(), 3);
}

/// A pattern whose stored tile already paints the pattern, as a file can hold through an inline
/// graphic, opens for editing and takes edits. Once that paint is out, putting one in is refused.
#[test]
fn a_tile_that_already_paints_its_own_pattern_can_be_repaired() {
    let mut s = session();
    make_dots(&mut s);
    let dotted = rect(&mut s, 100.0, 100.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [dotted.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[dotted]);
    s.execute("symbol.new", &json!({"name": "Dotted"})).unwrap();
    let typed = id_of(&s.execute("text.create", &json!({"x": 2, "y": 8, "text": "Hi"})).unwrap());
    s.execute("text.insertInline", &json!({"id": typed.0, "at": 0, "symbol": "Dotted"})).unwrap();
    let art = Arc::new(node(&s, typed));
    doc_mut(&mut s).pattern_mut("Dots").unwrap().art.push(art);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let [square, words] = tile_art(&s)[..] else { panic!("the square and the type") };
    s.execute("paint.setFill", &json!({"ids": [square.0], "color": "#0000ff"})).unwrap();
    s.execute("edit.clear", &json!({"ids": [words.0]})).unwrap();
    let err = s.execute("paint.setFill", &json!({"ids": [square.0], "swatch": "Dots"})).unwrap_err().to_string();
    assert!(err.contains("a pattern can't paint its own tile"), "{err}");
    s.execute("object.pattern.done", &json!({})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().art.len(), 1);
}

/// Only the art that Done stores is the tile: the editing layer's own fill and a ruler guide on
/// that layer may name the pattern.
#[test]
fn the_editing_layer_and_its_ruler_guides_are_not_the_tile() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let layer = doc(&s).pattern_edit.as_ref().unwrap().layer;
    s.execute("guide.add", &json!({"vertical": false, "pos": 5})).unwrap();
    let guide = doc(&s).ruler_guides()[0].id.unwrap();
    for (what, id) in [("the layer", layer), ("the guide", guide)] {
        s.edit("Fill Color", |d, _| {
            d.node_mut(id).unwrap().appearance.set_fill(pattern_paint("Dots"));
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    }
    s.execute("object.pattern.done", &json!({})).unwrap();
    let art = &doc(&s).pattern("Dots").unwrap().art;
    assert!(art.len() == 1 && !is_pattern(&art[0].appearance.fill_paint(), "Dots"), "the tile is the square alone");
}

/// A ruler guide on a sublayer of the editing layer is not tile art either: it may name the
/// pattern, a move of the art alone moves the tile with it, and neither Save a Copy nor Done stores
/// it. The art on that sublayer is still refused the pattern.
#[test]
fn a_ruler_guide_on_a_sublayer_of_the_editing_layer_is_not_the_tile() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let layer = doc(&s).pattern_edit.as_ref().unwrap().layer;
    let square = tile_art(&s)[0];
    let sub = id_of(&s.execute("layer.newSublayer", &json!({"parent": layer.0})).unwrap());
    s.edit("Move to Sublayer", |d, _| {
        let art = d.remove(square)?;
        d.insert(Some(sub), usize::MAX, (*art).clone())?;
        Ok(())
    })
    .unwrap();
    s.execute("guide.add", &json!({"vertical": false, "pos": 5, "layer": sub.0})).unwrap();
    let guide = doc(&s).ruler_guides()[0].id.unwrap();
    s.edit("Fill Color", |d, _| {
        d.node_mut(guide).unwrap().appearance.set_fill(pattern_paint("Dots"));
        Ok(())
    })
    .expect("the guide may name the pattern");
    let err = s.execute("paint.setFill", &json!({"ids": [square.0], "swatch": "Dots"})).unwrap_err().to_string();
    assert!(err.contains("a pattern can't paint its own tile"), "{err}");

    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    let start = doc(&s).pattern("Dots").unwrap().tile;
    sel(&mut s, &[square]);
    s.execute("object.move", &json!({"dx": 4, "dy": 0})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile, start + craft_geom::Vec2::new(4.0, 0.0), "all of the art moved");

    s.execute("object.pattern.saveCopy", &json!({"name": "Copy"})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    for name in ["Copy", "Dots"] {
        let art = &doc(&s).pattern(name).unwrap().art;
        assert_eq!(art.len(), 1, "{name}: the sublayer");
        let kept = art[0].children().unwrap();
        assert!(kept.len() == 1 && !kept[0].is_ruler_guide(), "{name}: the square without the guide");
    }
    assert_eq!(doc(&s).ruler_guides().len(), 1, "the guide stays in the document");
}

/// Canceling a new pattern also clears its paints in type, opacity mask art, symbol definitions,
/// graph designs, graphic and character styles and brush art, and in the fill, stroke and
/// appearance new art takes, so new art does not take a paint of a pattern that is gone.
#[test]
fn cancel_new_pattern_forgets_hidden_paints_and_new_art_defaults() {
    let mut s = session();
    let masked = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let m = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [masked.0, m.0]})).unwrap();
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
    let band = rect(&mut s, 200.0, 200.0, 40.0, 10.0);
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Tiles"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [band.0], "swatch": "Tiles"})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Band", "ids": [band.0]})).unwrap();
    let p = pattern_paint("Tiles");
    let d = doc_mut(&mut s);
    let art = d.node(band).unwrap().clone();
    d.symbols.push(vectorcraft_doc::Symbol { name: "Sym".into(), art: Arc::new(art.clone()), dynamic: false });
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Bar".into(), art: Arc::new(art.clone()) });
    d.graphic_styles.push(vectorcraft_doc::GraphicStyle {
        name: "Style".into(),
        appearance: (*art.appearance).clone(),
        id: 0,
        opacity: 1.0,
        blend: Default::default(),
        isolate: false,
        knockout: Default::default(),
        unit_box: true,
    });
    let attrs = json!({"fill": p, "stroke": p, "size": 12});
    d.char_styles.push(vectorcraft_doc::TextStyleDef::new("Char", attrs.as_object().unwrap().clone()));
    if let Some(NodeKind::Text(text)) = d.node_mut(t).map(|n| &mut n.kind) {
        text.runs[0].style.fill = p.clone();
    }
    let mask = d.node_mut(masked).and_then(|n| n.extras_if_any()).and_then(|e| e.mask.as_deref_mut()).expect("the mask");
    Arc::make_mut(&mut mask.art).appearance = vectorcraft_doc::Appearance::basic(p.clone(), Paint::None, 0.0).into();
    s.paint.fill = p.clone();
    s.paint.appearance = Some(vectorcraft_doc::Appearance::basic(Paint::None, p.clone(), 1.0));
    assert!(pattern_uses(doc(&s), "Tiles") >= 10, "{}", pattern_uses(doc(&s), "Tiles"));
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    assert_eq!(pattern_uses(doc(&s), "Tiles"), 0);
    assert!(doc(&s).char_styles[0].attrs["size"] == json!(12), "the style's other attributes stay");
    assert!(s.paint.fill.is_none());
    assert!(s.paint.appearance.as_ref().unwrap().items.iter().all(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(f) => !is_pattern(&f.paint, "Tiles"),
        vectorcraft_doc::AppearanceItem::Stroke(k) => !is_pattern(&k.paint, "Tiles"),
    }));
    let fresh = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
    let n = node(&s, fresh);
    assert!(!is_pattern(&n.appearance.fill_paint(), "Tiles") && !is_pattern(&n.appearance.stroke_paint(), "Tiles"));
}

/// Cancel is one undo step: Undo gives the pattern, its paints and the fill new art takes back, and
/// Redo clears them again.
#[test]
fn cancel_new_pattern_is_one_undo_step() {
    let mut s = session();
    let other = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Tiles"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [other.0], "swatch": "Tiles"})).unwrap();
    s.paint.fill = pattern_paint("Tiles");
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert!(s.paint.fill.is_none() && doc(&s).pattern("Tiles").is_none());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(is_pattern(&s.paint.fill, "Tiles"));
    assert!(doc(&s).pattern("Tiles").is_some() && doc(&s).pattern_edit.is_some());
    assert!(is_pattern(&node(&s, other).appearance.fill_paint(), "Tiles"));
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.paint.fill.is_none() && doc(&s).pattern("Tiles").is_none());
    assert_eq!(pattern_uses(doc(&s), "Tiles"), 0);
}

/// Canceling the edit of a pattern that Pattern Options renamed while it was edited gives the
/// pattern its old name back, with its swatch and the paints of it, so nothing is left painted
/// with a name no pattern has.
#[test]
fn cancel_after_renaming_an_edited_pattern_restores_its_name_and_paints() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"newName": "Spots"})).unwrap();
    assert!(is_pattern(&node(&s, big).appearance.fill_paint(), "Spots"));
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern("Dots").is_some() && d.pattern("Spots").is_none());
    assert!(d.swatch("Dots").is_some_and(|w| is_pattern(&w.paint, "Dots")));
    assert!(is_pattern(&node(&s, big).appearance.fill_paint(), "Dots"));
    assert_eq!(pattern_uses(d, "Spots"), 0);
    // When Save a Copy has taken the old name since, the pattern keeps its new name and paints.
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"newName": "Spots"})).unwrap();
    s.execute("object.pattern.saveCopy", &json!({"name": "Dots"})).unwrap();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let d = doc(&s);
    assert!(d.pattern("Dots").is_some() && d.pattern("Spots").is_some());
    assert!(is_pattern(&node(&s, big).appearance.fill_paint(), "Spots"));
}

#[test]
fn edit_then_cancel_restores_definition() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"tileType": "hexByRow", "width": 40})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile_type, TileType::HexByRow);
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert_eq!(def.tile_type, TileType::Grid);
    assert_eq!(def.tile.width(), 20.0);
}

/// Pattern editing mode is not entered while an opacity mask is edited: Edit Pattern and Make are
/// off, with or without a name, and Make also with `edit: false`. Mask editing goes on, its layer
/// still isolated. After Stop Editing Opacity Mask, Edit Pattern works again.
#[test]
fn pattern_editing_is_not_entered_while_an_opacity_mask_is_edited() {
    let mut s = session();
    make_dots(&mut s);
    let obj = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let m = rect(&mut s, 100.0, 100.0, 50.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [m.0], "color": "#ffffff"})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [obj.0, m.0]})).unwrap();
    let layer = s.execute("transparency.editOpacityMask", &json!({"id": obj.0})).unwrap()["layer"].as_u64().map(NodeId);
    let why = "stop editing the opacity mask first";
    for (cmd, p) in [
        ("object.pattern.edit", json!({"name": "Dots"})),
        ("object.pattern.edit", json!({})),
        ("object.pattern.make", json!({})),
        ("object.pattern.make", json!({"name": "Mask Art", "edit": false})),
    ] {
        let err = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(&err, EngineError::Disabled(id, w) if id == cmd && w == why), "{cmd} {p}: {err}");
    }
    let st = s.doc().unwrap();
    assert!(st.doc.pattern_edit.is_none() && st.doc.pattern("Mask Art").is_none() && st.doc.pattern("New Pattern 1").is_none());
    assert_eq!(st.doc.mask_edit.map(|e| (e.object, Some(e.layer))), Some((obj, layer)));
    assert_eq!((st.isolation, st.active_layer), (layer, layer));
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, st.doc.pattern_edit.as_ref().map(|e| e.layer));
}

#[test]
fn edit_defaults_to_selected_objects_pattern() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[big]);
    let v = s.execute("object.pattern.edit", &json!({})).unwrap();
    assert_eq!(v["name"], "Dots");
    assert!(doc(&s).pattern_edit.is_some());
    // Edit again while editing is refused.
    assert!(s.execute("object.pattern.edit", &json!({"name": "Dots"})).is_err());
}

#[test]
fn set_fill_with_pattern_swatch() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    assert!(matches!(node(&s, big).appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Dots"));
}

#[test]
fn set_fill_with_pattern_name_without_swatch() {
    let mut s = session();
    make_dots(&mut s);
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.retain(|sw| sw.name != "Dots");
    let big = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    assert!(matches!(node(&s, big).appearance.fill_paint(), Paint::Pattern { .. }));
}

#[test]
fn options_set_tile_type_spacing_and_overlap() {
    let mut s = session();
    make_dots(&mut s);
    s.execute(
        "pattern.options",
        &json!({"name": "Dots", "tileType": "brickByColumn", "brickOffset": 0.25, "overlap": {"h": "right", "v": "bottom"}, "copies": 7, "dimCopies": 40}),
    )
    .unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert_eq!(def.tile_type, TileType::BrickByColumn { offset: 0.25 });
    assert!(def.overlap.right_in_front && def.overlap.bottom_in_front);
    assert_eq!(def.copies, 7);
    assert_eq!(def.dim_copies, 40.0);
    // Size tile to art with spacing.
    s.execute("pattern.options", &json!({"name": "Dots", "sizeTileToArt": true, "hSpacing": 4, "vSpacing": 6})).unwrap();
    let def = doc(&s).pattern("Dots").unwrap();
    assert!((def.tile.width() - 14.0).abs() < 1e-6 && (def.tile.height() - 16.0).abs() < 1e-6, "{:?}", def.tile);
    assert!(s.execute("pattern.options", &json!({"name": "Dots", "tileType": "zigzag"})).is_err());
    assert!(s.execute("pattern.options", &json!({"name": "Dots", "width": -1})).is_err());
}

/// Move Tile with Art: in pattern editing mode, a move of all of the tile art moves the tile by the
/// same offset, through `object.move`, `object.nudge` and `object.transform`. With the option off
/// (a new pattern's default), a move of part of the art, a rotation or a copy, the tile stays.
/// Undo puts the tile back, and Done keeps the moved tile.
#[test]
fn move_tile_with_art_moves_the_tile_when_all_of_the_art_moves() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 12.0, 0.0, 6.0, 6.0);
    sel(&mut s, &[a, b]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let tile = |s: &Session| doc(s).pattern("P").unwrap().tile;
    let start = tile(&s);
    let art: Vec<NodeId> = s.doc().unwrap().selection.objects.to_vec();
    assert_eq!(art.len(), 2);
    assert!(!doc(&s).pattern("P").unwrap().move_tile_with_art, "off for a new pattern");
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(tile(&s), start, "with the option off the tile stays");
    s.execute("object.move", &json!({"dx": -5, "dy": 0})).unwrap();

    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    assert_eq!(s.execute("pattern.list", &json!({})).unwrap()["patterns"][0]["moveTileWithArt"], true);
    s.execute("object.move", &json!({"dx": 3, "dy": 4})).unwrap();
    assert_eq!(tile(&s), start + craft_geom::Vec2::new(3.0, 4.0));
    s.execute("object.transform", &json!({"matrix": [1, 0, 0, 1, -1, 2]})).unwrap();
    assert_eq!(tile(&s), start + craft_geom::Vec2::new(2.0, 6.0));
    let k = s.prefs.keyboard_increment;
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(tile(&s), start + craft_geom::Vec2::new(2.0 + k, 6.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(tile(&s), start + craft_geom::Vec2::new(3.0, 4.0), "undo puts the tile back");
    let moved = tile(&s);

    sel(&mut s, &art[..1]);
    s.execute("object.move", &json!({"dx": 7, "dy": 0})).unwrap();
    assert_eq!(tile(&s), moved, "a move of part of the art leaves the tile");
    sel(&mut s, &art);
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    assert_eq!(tile(&s), moved, "a rotation leaves the tile");
    s.execute("object.move", &json!({"dx": 1, "dy": 1, "copy": true})).unwrap();
    assert_eq!(tile(&s), moved, "a copy leaves the tile");

    s.execute("object.pattern.done", &json!({})).unwrap();
    assert_eq!(tile(&s), moved, "Done keeps the moved tile");
    assert!(doc(&s).pattern("P").unwrap().move_tile_with_art);
}

/// Move Tile with Art counts a group in the tile art as moved when each of its members moved, one
/// by one selected.
#[test]
fn move_tile_with_art_counts_a_group_whose_members_all_moved() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 12.0, 0.0, 6.0, 6.0);
    sel(&mut s, &[a, b]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "G"})).unwrap();
    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    let start = doc(&s).pattern("G").unwrap().tile;
    let layer = doc(&s).pattern_edit.as_ref().unwrap().layer;
    let group = doc(&s).node(layer).unwrap().children().unwrap()[0].clone();
    let members: Vec<NodeId> = group.children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(members.len(), 2);
    sel(&mut s, &members[..1]);
    s.execute("object.move", &json!({"dx": 4, "dy": 0})).unwrap();
    assert_eq!(doc(&s).pattern("G").unwrap().tile, start, "one member of two");
    sel(&mut s, &members);
    s.execute("object.move", &json!({"dx": 0, "dy": 5})).unwrap();
    assert_eq!(doc(&s).pattern("G").unwrap().tile, start + craft_geom::Vec2::new(0.0, 5.0), "every member");
}

/// Move Tile with Art moves the tile as far as the art moved: when the art is aligned to the pixel
/// grid and a move snaps it to the grid, the tile moves by the snapped distance.
#[test]
fn move_tile_with_art_follows_art_that_snaps_to_the_pixel_grid() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    let art = s.doc().unwrap().selection.objects[0];
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(art).unwrap().extras_mut().pixel_aligned = true;
    let start = doc(&s).pattern("P").unwrap().tile;
    let origin = |s: &Session| doc(s).node(art).unwrap().geometric_bounds().unwrap().origin();
    let before = origin(&s);
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0})).unwrap();
    let moved = origin(&s) - before;
    assert!((moved.x - 0.3).abs() > 1e-6, "the art snapped to the grid: {moved:?}");
    assert_eq!(doc(&s).pattern("P").unwrap().tile, start + moved, "the tile moved as far");
}

/// An instance, selected, that draws its symbol's 40 × 30 art from (`x`, `y`), the symbol's origin:
/// the art lies off the 20 × 20 square around that origin.
fn card_instance(s: &mut Session, x: f64, y: f64) -> NodeId {
    let d = doc_mut(s);
    let card = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0));
    let art = Node::path(d.alloc_id(), card, vectorcraft_doc::Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { name: "Card".into(), art: Arc::new(art), dynamic: false });
    let id = d.alloc_id();
    let xf = Affine::translate((x, y));
    let layer = d.default_layer();
    d.insert(layer, usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Card".into(), xf })).unwrap();
    sel(s, &[id]);
    id
}

/// Make Pattern from a symbol instance gives a tile the size of the symbol's art, where the
/// instance draws it; a `width` keeps the tile centered on the art.
#[test]
fn make_from_a_symbol_instance_sizes_the_tile_to_its_art() {
    let mut s = session();
    let card = card_instance(&mut s, 100.0, 50.0);
    s.execute("object.pattern.make", &json!({"name": "Cards", "edit": false})).unwrap();
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, Rect::new(100.0, 50.0, 140.0, 80.0));
    s.execute("object.pattern.make", &json!({"name": "Wide", "ids": [card.0], "width": 60, "edit": false})).unwrap();
    assert_eq!(doc(&s).pattern("Wide").unwrap().tile, Rect::new(90.0, 50.0, 150.0, 80.0));
}

/// The tile of a symbol instance whose art turns another symbol fits the turned art's outline, not
/// the turned box around it: in Make, Pattern Options, Replace Pattern Art and Move Tile with Art.
/// Place Pattern Art centers the group by that outline too.
#[test]
fn a_tile_fits_the_outline_of_a_symbol_turned_inside_a_symbol() {
    let mut s = session();
    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let d = doc_mut(&mut s);
    let corners = [Point::ZERO, Point::new(100.0, 0.0), Point::new(0.0, 100.0)];
    let triangle = craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true));
    let triangle = Node::path(d.alloc_id(), triangle, vectorcraft_doc::Appearance::default_art());
    let turn = Affine::rotate(std::f64::consts::FRAC_PI_4);
    let turned = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Triangle".into(), xf: turn });
    for (name, art) in [("Triangle", triangle), ("Outer", turned)] {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let outer = d.alloc_id();
    let xf = Affine::translate((200.0, 50.0));
    let layer = d.default_layer();
    d.insert(layer, usize::MAX, Node::new(outer, NodeKind::SymbolInstance { symbol: "Outer".into(), xf })).unwrap();
    // The turned triangle points up at the origin, with its long side level below it.
    let side = 100.0 / 2f64.sqrt();
    let fits = |s: &Session, name: &str, dx: f64| {
        let tile = doc(s).pattern(name).unwrap().tile;
        let want = Rect::new(200.0 - side + dx, 50.0, 200.0 + side + dx, 50.0 + side);
        assert!(close(tile.origin(), want.origin()) && close(Point::new(tile.x1, tile.y1), Point::new(want.x1, want.y1)), "{name}: {tile:?}");
    };
    s.execute("object.pattern.make", &json!({"name": "Made", "ids": [outer.0], "edit": false})).unwrap();
    fits(&s, "Made", 0.0);
    s.execute("object.pattern.make", &json!({"name": "Other", "ids": [square.0], "edit": false})).unwrap();
    s.execute("pattern.options", &json!({"name": "Other", "sizeTileToArt": true})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Other", "ids": [outer.0]})).unwrap();
    fits(&s, "Other", 0.0);
    let placed = id_of(&s.execute("pattern.placeArt", &json!({"name": "Made", "x": 200, "y": 150})).unwrap());
    let marker = node(&s, placed).children().unwrap()[0].geometric_bounds().unwrap();
    assert!(close(marker.center(), Point::new(200.0, 150.0)), "the tile is placed around the point: {marker:?}");
    sel(&mut s, &[outer]);
    s.execute("object.pattern.make", &json!({"name": "Edited"})).unwrap();
    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    let art = tile_art(&s);
    sel(&mut s, &art);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    fits(&s, "Edited", 10.0);
    s.execute("pattern.options", &json!({"sizeTileToArt": true})).unwrap();
    fits(&s, "Edited", 10.0);
}

/// The tile of an envelope around a symbol instance holds the art that the envelope draws past its
/// surface, in Make and in Size Tile to Art.
#[test]
fn a_tile_holds_the_symbol_art_an_envelope_draws_past_its_surface() {
    let mut s = session();
    let d = doc_mut(&mut s);
    let art = craft_geom::shapes::rectangle(Rect::new(20.0, 25.0, 40.0, 45.0));
    let art = Node::path(d.alloc_id(), art, vectorcraft_doc::Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { name: "Far".into(), art: Arc::new(art), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::IDENTITY });
    // The mesh is twice the size of the 20 pt square around the origin that it bends the art from.
    let points = vectorcraft_doc::live::grid_points(Rect::new(0.0, 0.0, 40.0, 40.0), 1, 1);
    let kind = Box::new(vectorcraft_doc::live::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] });
    let (options, frame) = (vectorcraft_doc::live::EnvelopeOptions::NEW, Box::new(Affine::IDENTITY));
    let envelope = NodeKind::Envelope { content: vec![Arc::new(instance)], kind, fidelity: 50.0, editing: false, options, frame };
    let id = d.alloc_id();
    let layer = d.default_layer();
    d.insert(layer, usize::MAX, Node::new(id, envelope)).unwrap();
    let check = |s: &Session, what: &str| {
        let tile = doc(s).pattern("Bent").unwrap().tile;
        assert!(close(tile.origin(), Point::new(60.0, 70.0)) && close(Point::new(tile.x1, tile.y1), Point::new(100.0, 110.0)), "{what}: {tile:?}");
    };
    s.execute("object.pattern.make", &json!({"name": "Bent", "ids": [id.0], "edit": false})).unwrap();
    check(&s, "Make");
    s.execute("pattern.options", &json!({"name": "Bent", "width": 20, "height": 10})).unwrap();
    assert_eq!(doc(&s).pattern("Bent").unwrap().tile.size(), craft_geom::kurbo::Size::new(20.0, 10.0));
    s.execute("pattern.options", &json!({"name": "Bent", "sizeTileToArt": true})).unwrap();
    check(&s, "Size Tile to Art");
}

/// A tile made from a level line, or from an instance of a symbol of one, is 1 pt high around the
/// line, and Size Tile to Art keeps that height when there is no spacing.
#[test]
fn a_tile_sized_to_a_level_line_is_a_point_high() {
    let mut s = session();
    let line = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 50, "x2": 140, "y2": 50})).unwrap());
    let check = |s: &Session, name: &str| {
        let tile = doc(s).pattern(name).unwrap().tile;
        assert!(close(tile.origin(), Point::new(100.0, 49.5)) && close(Point::new(tile.x1, tile.y1), Point::new(140.0, 50.5)), "{name}: {tile:?}");
    };
    s.execute("object.pattern.make", &json!({"name": "Line", "ids": [line.0], "edit": false})).unwrap();
    check(&s, "Line");
    sel(&mut s, &[line]);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Rule"})).unwrap());
    s.execute("object.pattern.make", &json!({"name": "Rules", "ids": [instance.0], "edit": false})).unwrap();
    check(&s, "Rules");
    s.execute("pattern.options", &json!({"name": "Rules", "sizeTileToArt": true})).unwrap();
    check(&s, "Rules");
}

/// Size Tile to Art fits the tile to the art a symbol instance draws, from Pattern Options, Save a
/// Copy and Done.
#[test]
fn size_tile_to_art_fits_the_art_of_a_symbol_instance() {
    let mut s = session();
    card_instance(&mut s, 100.0, 50.0);
    s.execute("object.pattern.make", &json!({"name": "Cards"})).unwrap();
    let tile = |s: &Session, name: &str| doc(s).pattern(name).unwrap().tile;
    s.execute("pattern.options", &json!({"sizeTileToArt": true, "hSpacing": 4, "vSpacing": 6})).unwrap();
    assert_eq!(tile(&s, "Cards"), Rect::new(98.0, 47.0, 142.0, 83.0), "in pattern editing mode");
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("object.pattern.saveCopy", &json!({"name": "Copy"})).unwrap();
    assert_eq!(tile(&s, "Copy"), Rect::new(108.0, 47.0, 152.0, 83.0), "Save a Copy");
    s.execute("object.pattern.done", &json!({})).unwrap();
    assert_eq!(tile(&s, "Cards"), Rect::new(108.0, 47.0, 152.0, 83.0), "Done");
    s.execute("pattern.options", &json!({"name": "Cards", "hSpacing": 0})).unwrap();
    assert_eq!(tile(&s, "Cards"), Rect::new(110.0, 47.0, 150.0, 83.0), "the stored art");
}

/// Draw symbol "Card" as a rectangle `width` wide and 30 high from its origin, at opacity `opacity`.
fn redraw_card(s: &mut Session, width: f64, opacity: f32) {
    s.edit("Redraw", |d, _| {
        let card = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, width, 30.0));
        let mut art = Node::path(d.alloc_id(), card, vectorcraft_doc::Appearance::default_art());
        art.opacity = opacity;
        d.symbols[0].art = Arc::new(art);
        Ok(())
    })
    .unwrap();
}

/// A new document with symbol "Card" and pattern "Cards", whose tile shows it from (100, 50) and has Size Tile to
/// Art on.
fn cards_tile() -> Session {
    let mut s = session();
    card_instance(&mut s, 100.0, 50.0);
    s.execute("object.pattern.make", &json!({"name": "Cards", "edit": false})).unwrap();
    s.execute("pattern.options", &json!({"name": "Cards", "sizeTileToArt": true, "hSpacing": 4, "vSpacing": 6})).unwrap();
    s
}

/// Widening the art of a symbol in symbol editing mode fits the tile of a pattern that shows it, and Undo brings the
/// old tile back.
#[test]
fn a_tile_sized_to_its_art_fits_a_symbol_edited_in_symbol_editing_mode() {
    let mut s = cards_tile();
    let before = doc(&s).pattern("Cards").unwrap().tile;
    s.execute("symbol.edit", &json!({"name": "Card"})).unwrap();
    let layer = doc(&s).symbol_edit.as_ref().unwrap().layer;
    let art = doc(&s).node(layer).unwrap().children().unwrap()[0].id;
    s.execute("object.transform", &json!({"ids": [art.0], "matrix": [2, 0, 0, 1, 0, 0]})).unwrap();
    let now = doc(&s).pattern("Cards").unwrap().tile;
    // The art is 40 wide before and 80 wide after, with a spacing of 4.
    assert!((before.width() - 44.0).abs() < 1e-6 && (now.width() - 84.0).abs() < 1e-6, "{before:?} {now:?}");
    assert!((now.height() - before.height()).abs() < 1e-6, "{before:?} {now:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, before);
}

/// The tile of a pattern that shows a symbol inside another one fits it once it changes when Size Tile to Art is
/// on. With the option off the tile stays.
#[test]
fn a_tile_sized_to_its_art_fits_a_symbol_inside_the_one_it_shows() {
    for sized in [true, false] {
        let mut s = session();
        let shown = card_instance(&mut s, 100.0, 50.0);
        let d = doc_mut(&mut s);
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
        d.symbols.push(vectorcraft_doc::Symbol { name: "Frame".into(), art: Arc::new(inner), dynamic: false });
        d.node_mut(shown).unwrap().kind = NodeKind::SymbolInstance { symbol: "Frame".into(), xf: Affine::translate((100.0, 50.0)) };
        s.execute("object.pattern.make", &json!({"name": "Cards", "edit": false})).unwrap();
        s.execute("pattern.options", &json!({"name": "Cards", "sizeTileToArt": sized})).unwrap();
        assert_eq!(doc(&s).pattern("Cards").unwrap().tile, Rect::new(100.0, 50.0, 140.0, 80.0));
        redraw_card(&mut s, 80.0, 1.0);
        let right = if sized { 180.0 } else { 140.0 };
        assert_eq!(doc(&s).pattern("Cards").unwrap().tile, Rect::new(100.0, 50.0, right, 80.0), "sized: {sized}");
    }
}

/// A tile with Size Tile to Art on that has another rectangle than its art, as one from a file can, stays as it is
/// while the symbol it shows keeps its size, and fits the symbol once that has another size.
#[test]
fn a_tile_stays_while_the_symbol_it_shows_keeps_its_size() {
    let mut s = cards_tile();
    let other = Rect::new(90.0, 40.0, 150.0, 90.0);
    doc_mut(&mut s).pattern_mut("Cards").unwrap().tile = other;
    redraw_card(&mut s, 40.0, 0.5);
    assert_eq!(doc(&s).symbols[0].art.opacity, 0.5);
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, other);
    redraw_card(&mut s, 80.0, 0.5);
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, Rect::new(98.0, 47.0, 182.0, 83.0));
}

/// A tile of type that shows a symbol inline fits the type once the symbol has another size.
#[test]
fn a_tile_sized_to_its_art_fits_type_that_shows_a_changed_symbol_inline() {
    let mut s = session();
    card_instance(&mut s, 100.0, 50.0);
    let id = id_of(&s.execute("text.create", &json!({"x": 100, "y": 150, "text": "Card", "size": 20})).unwrap());
    s.edit("Insert Card", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
        let style = t.runs[0].style.clone();
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Card"), style));
        Ok(())
    })
    .unwrap();
    s.execute("object.pattern.make", &json!({"ids": [id.0], "name": "Line", "edit": false})).unwrap();
    s.execute("pattern.options", &json!({"name": "Line", "sizeTileToArt": true})).unwrap();
    let before = doc(&s).pattern("Line").unwrap().tile;
    redraw_card(&mut s, 80.0, 1.0);
    let now = doc(&s).pattern("Line").unwrap();
    let mut fitted = now.clone();
    fitted.fit_tile_to_art(doc(&s));
    assert!(now.tile.width() > before.width() + 5.0, "{before:?} {:?}", now.tile);
    assert_eq!(now.tile, fitted.tile);
}

/// The pattern that canceling pattern editing brings back fits a symbol that changed during the editing.
#[test]
fn canceling_pattern_editing_brings_back_a_tile_that_fits_a_changed_symbol() {
    let mut s = cards_tile();
    s.execute("object.pattern.edit", &json!({"name": "Cards"})).unwrap();
    let editing = doc(&s).pattern("Cards").unwrap().tile;
    redraw_card(&mut s, 80.0, 1.0);
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, editing, "the edited tile fits when the editing ends");
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    assert_eq!(doc(&s).pattern("Cards").unwrap().tile, Rect::new(98.0, 47.0, 182.0, 83.0));
}

/// Replace Pattern Art moves the tile to where a symbol instance draws its art, or with Size Tile
/// to Art on fits the tile to that art.
#[test]
fn replace_art_with_a_symbol_instance_places_the_tile_by_its_art() {
    let mut s = session();
    make_dots(&mut s);
    let card = card_instance(&mut s, 100.0, 50.0);
    // The square's bounds start at (0, 0) and the drawn card's at (100, 50).
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots"})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile, Rect::new(95.0, 45.0, 115.0, 65.0));
    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [square.0]})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile, Rect::new(-5.0, -5.0, 15.0, 15.0), "back from the card");
    s.execute("pattern.options", &json!({"name": "Dots", "sizeTileToArt": true})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Dots", "ids": [card.0]})).unwrap();
    assert_eq!(doc(&s).pattern("Dots").unwrap().tile, Rect::new(100.0, 50.0, 140.0, 80.0));
}

/// Move Tile with Art measures a symbol instance by its art: the square that is leftmost in the
/// drawn art sets how far the tile moves, though the instance's origin square lies left of it.
#[test]
fn move_tile_with_art_measures_a_symbol_instance_by_its_art() {
    let mut s = session();
    let card = card_instance(&mut s, 150.0, 50.0);
    let square = rect(&mut s, 145.0, 20.0, 10.0, 10.0);
    sel(&mut s, &[card, square]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    s.execute("pattern.options", &json!({"moveTileWithArt": true})).unwrap();
    let art = tile_art(&s);
    let square = *art.iter().find(|id| matches!(node(&s, **id).kind, NodeKind::Path { .. })).unwrap();
    doc_mut(&mut s).node_mut(square).unwrap().extras_mut().pixel_aligned = true;
    let start = doc(&s).pattern("P").unwrap().tile;
    let before = bounds_of(&s, square).origin();
    sel(&mut s, &art);
    s.execute("object.move", &json!({"dx": 0.3, "dy": 0})).unwrap();
    let moved = bounds_of(&s, square).origin() - before;
    assert!((moved.x - 0.3).abs() > 1e-6, "the square snapped to the grid: {moved:?}");
    assert_eq!(doc(&s).pattern("P").unwrap().tile, start + moved);
}

/// `pattern.options {proportional}`, which the Pattern Options panel's Constrain Width and Height
/// Proportions link passes (#8566): a width or height given alone changes the other in proportion,
/// in one undo step. Without it the other side stays, and with both given the width wins, as in
/// `object.setBounds`. A `proportional` that is not a bool is refused.
#[test]
fn options_proportional_keeps_the_tile_proportions() {
    let mut s = session();
    make_dots(&mut s);
    let size = |s: &Session| {
        let t = doc(s).pattern("Dots").unwrap().tile;
        (t.width(), t.height())
    };
    s.execute("pattern.options", &json!({"name": "Dots", "width": 20, "height": 10})).unwrap();
    assert_eq!(size(&s), (20.0, 10.0));
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("pattern.options", &json!({"name": "Dots", "width": 40, "proportional": true})).unwrap();
    assert_eq!(size(&s), (40.0, 20.0), "a new width scales the height");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
    s.execute("pattern.options", &json!({"name": "Dots", "height": 5, "proportional": true})).unwrap();
    assert_eq!(size(&s), (10.0, 5.0), "a new height scales the width");
    s.execute("pattern.options", &json!({"name": "Dots", "width": 30, "proportional": false})).unwrap();
    assert_eq!(size(&s), (30.0, 5.0), "off, the height stays");
    s.execute("pattern.options", &json!({"name": "Dots", "width": 12, "height": 12, "proportional": true})).unwrap();
    assert_eq!(size(&s), (12.0, 2.0), "both given, the width wins");
    s.execute("pattern.options", &json!({"name": "Dots", "width": 8, "height": 8})).unwrap();
    assert_eq!(size(&s), (8.0, 8.0), "both given without it, both are taken");
    assert!(s.execute("pattern.options", &json!({"name": "Dots", "width": 16, "proportional": "yes"})).is_err());
    assert_eq!(size(&s), (8.0, 8.0));
    s.execute("pattern.options", &json!({"name": "Dots", "width": 20, "height": 10})).unwrap();
    s.execute("pattern.options", &json!({"name": "Dots", "width": 1e308, "height": 12, "proportional": true})).unwrap();
    let (w, h) = size(&s);
    assert!(w == 1e308 && (w / h - 2.0).abs() < 1e-12, "a large width still wins and keeps the proportions: {w} x {h}");
}

/// Pattern Options that change nothing record no undo step.
#[test]
fn options_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    make_dots(&mut s);
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    s.execute("pattern.options", &json!({"name": "Dots", "moveTileWithArt": false, "copies": 5})).unwrap();
    assert_eq!(steps(&s), before);
    s.execute("pattern.options", &json!({"name": "Dots", "moveTileWithArt": true})).unwrap();
    assert_eq!(steps(&s), before + 1);
}

#[test]
fn options_rename_updates_swatch_and_paints() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    assert!(doc(&s).pattern("Spots").is_some() && doc(&s).pattern("Dots").is_none());
    assert!(doc(&s).swatch("Spots").is_some());
    assert!(matches!(node(&s, big).appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Spots"));
}

/// Pattern Options refuses a new name that a swatch of another kind, a second swatch of the
/// pattern or a color group has, and takes a name that only the pattern's own swatch has.
#[test]
fn options_rename_refuses_a_name_another_swatch_has() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("swatch.new", &json!({"name": "Brick", "color": "#aa3300"})).unwrap();
    s.execute("swatch.newGroup", &json!({"name": "Mine", "colors": ["#0000ff"]})).unwrap();
    // "Dots copy": a second swatch of the pattern.
    s.execute("swatch.duplicate", &json!({"name": "Dots"})).unwrap();
    for taken in [" Brick ", "Mine", "Dots copy", "[Registration]"] {
        let e = s.execute("pattern.options", &json!({"name": "Dots", "newName": taken})).unwrap_err().to_string();
        assert!(e.contains(&format!("a swatch or color group named `{}` exists", taken.trim())), "{e}");
    }
    assert!(doc(&s).pattern("Dots").is_some());
    let named = |s: &Session, n: &str| doc(s).swatches_iter().filter(|w| w.name == n).count();
    assert_eq!((named(&s, "Brick"), named(&s, "Dots"), named(&s, "Dots copy")), (1, 1, 1));
    // The pattern's own swatch, renamed in Swatch Options: the pattern can take its name.
    s.execute("swatch.delete", &json!({"name": "Dots copy"})).unwrap();
    s.execute("swatch.edit", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    assert_eq!(s.execute("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap()["name"], "Spots");
    assert_eq!(named(&s, "Spots"), 1);
    assert!(matches!(&doc(&s).swatch("Spots").unwrap().paint, Paint::Pattern { pattern, .. } if pattern == "Spots"));
    // With no swatch of the pattern under its name, a color group's name is still refused.
    s.execute("swatch.edit", &json!({"name": "Spots", "newName": "Spot Tiles"})).unwrap();
    assert!(s.execute("pattern.options", &json!({"name": "Spots", "newName": "Mine"})).is_err());
}

/// Renaming a pattern renames only its own swatches: a color swatch that has the pattern's old
/// name keeps it, and art linked to that swatch stays linked.
#[test]
fn options_rename_leaves_other_swatches_of_the_old_name() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("swatch.edit", &json!({"name": "Dots", "newName": "Dot Tiles"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Dots", "color": "#3366cc", "global": true})).unwrap();
    let r = rect(&mut s, 100.0, 100.0, 20.0, 20.0);
    s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    assert!(doc(&s).swatch("Dots").is_some_and(|w| matches!(w.paint, Paint::Solid { .. })), "the color swatch keeps its name");
    assert!(matches!(&doc(&s).swatch("Dot Tiles").unwrap().paint, Paint::Pattern { pattern, .. } if pattern == "Spots"));
    assert!(matches!(node(&s, r).appearance.fill_paint(), Paint::Solid { swatch: Some(l), .. } if l == "Dots"));
}

#[test]
fn delete_pattern_unpaints_objects() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    let v = s.execute("pattern.delete", &json!({"name": "Dots"})).unwrap();
    assert_eq!(v["unpainted"], 1);
    assert!(doc(&s).pattern("Dots").is_none() && doc(&s).swatch("Dots").is_none());
    assert!(node(&s, big).appearance.fill_paint().is_none());
    assert!(s.execute("pattern.delete", &json!({"name": "Dots"})).is_err());
}

/// Several names are deleted in one undo step; one that is no pattern leaves every pattern in place.
#[test]
fn delete_pattern_takes_several_names() {
    let mut s = session();
    let r = make_dots(&mut s);
    for n in ["Stripes", "Checks"] {
        assert_eq!(s.execute("pattern.new", &json!({"name": n})).unwrap()["name"], n);
    }
    s.execute("paint.setFill", &json!({"ids": [r.0], "pattern": "Dots"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [r.0], "pattern": "Checks"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    let names = |s: &Session| doc(s).patterns.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let e = s.execute("pattern.delete", &json!({"names": ["Dots", "Missing"]})).unwrap_err().to_string();
    assert!(e.contains("no pattern `Missing`"), "{e}");
    assert!(s.execute("pattern.delete", &json!({"names": ["Dots", 5]})).is_err(), "a name that is not a string");
    assert!(s.execute("pattern.delete", &json!({"names": []})).is_err(), "no name given");
    assert_eq!((names(&s), s.doc().unwrap().history.undo.len()), (vec!["Dots".into(), "Stripes".into(), "Checks".into()], steps));

    let v = s.execute("pattern.delete", &json!({"names": ["Dots", "Checks", "Dots"]})).unwrap();
    assert_eq!(v["unpainted"], 2);
    assert_eq!(names(&s), ["Stripes"]);
    assert!(doc(&s).swatch("Dots").is_none() && doc(&s).swatch("Checks").is_none() && doc(&s).swatch("Stripes").is_some());
    let look = node(&s, r).appearance;
    assert!(look.fill_paint().is_none() && look.stroke_paint().is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// `pattern.new` makes a pattern with no art, a 10 pt tile and a swatch of the same name.
#[test]
fn new_pattern_is_empty_and_has_a_swatch() {
    let mut s = session();
    let steps = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("pattern.new", &json!({})).unwrap()["name"], "New Pattern 1");
    assert_eq!(s.execute("pattern.new", &json!({"name": " Dots "})).unwrap()["name"], "Dots");
    let again = s.execute("pattern.new", &json!({"name": "Dots"})).unwrap()["name"].as_str().unwrap().to_string();
    assert_ne!(again, "Dots", "a taken name gets another one");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 3, "each is one undo step");
    for name in ["New Pattern 1", "Dots", again.as_str()] {
        let def = doc(&s).pattern(name).unwrap();
        assert!(def.art.is_empty(), "{name}");
        assert_eq!((def.tile, def.tile_type), (Rect::new(0.0, 0.0, 10.0, 10.0), TileType::Grid), "{name}");
        assert!(doc(&s).swatch(name).is_some_and(|w| w.paint == pattern_paint(name)), "{name}");
    }
    refused(&mut s, vec![("pattern.new", json!({"name": 5}), string("name"))]);
}

/// The first art given to a pattern that `pattern.new` made sets its tile, as it does for a pattern
/// made from art; a tile that was set before keeps its size.
#[test]
fn the_first_art_of_a_new_pattern_sets_its_tile() {
    let mut s = session();
    let art = rect(&mut s, 100.0, 50.0, 60.0, 30.0);
    s.execute("pattern.new", &json!({"name": "Free"})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Free", "ids": [art.0]})).unwrap();
    let bounds = node(&s, art).geometric_bounds().unwrap();
    let free = doc(&s).pattern("Free").unwrap().clone();
    assert_eq!((free.art.len(), free.tile), (1, bounds));
    s.execute("pattern.new", &json!({"name": "Sized"})).unwrap();
    s.execute("pattern.options", &json!({"name": "Sized", "width": 20, "height": 25})).unwrap();
    s.execute("object.pattern.replaceArt", &json!({"name": "Sized", "ids": [art.0]})).unwrap();
    let sized = doc(&s).pattern("Sized").unwrap().clone();
    assert_eq!((sized.art.len(), sized.tile.width(), sized.tile.height()), (1, 20.0, 25.0));
}

/// `patternMatrix` on type is in document coordinates, as on a path: the characters store it in the
/// type's own space.
#[test]
fn a_pattern_on_type_is_placed_in_the_document() {
    let mut s = session();
    make_dots(&mut s);
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
    let m = [2.0, 0.0, 0.0, 2.0, 5.0, 7.0];
    for (cmd, fill) in [("paint.setFill", true), ("paint.setStroke", false)] {
        s.execute(cmd, &json!({"ids": [t.0], "pattern": "Dots", "patternMatrix": m})).unwrap();
        let n = node(&s, t);
        let NodeKind::Text(text) = &n.kind else { panic!("type") };
        assert_ne!(text.xf, Affine::IDENTITY, "the type is away from the origin");
        let style = &text.runs[0].style;
        let Paint::Pattern { pattern, xf } = (if fill { &style.fill } else { &style.stroke }) else { panic!("{cmd}: a pattern") };
        assert_eq!(pattern, "Dots");
        let shown = text.xf * *xf;
        for p in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
            assert!(close(shown * p, Affine::new(m) * p), "{cmd}: {shown:?}");
        }
    }
}

/// Type scaled down to a ten-millionth still has a space of its own that can be undone: a pattern and a
/// gradient vector keep their place in the document there.
#[test]
fn paint_on_type_of_a_tiny_scale_is_placed_in_the_document() {
    let mut s = session();
    make_dots(&mut s);
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
    let tiny = Affine::new([1e-7, 0.0, 0.0, 1e-7, 20.0, 300.0]);
    s.edit("Scale", |d, _| {
        let Some(NodeKind::Text(text)) = d.node_mut(t).map(|n| &mut n.kind) else { panic!("type") };
        text.xf = tiny;
        Ok(())
    })
    .unwrap();
    let fill = |s: &Session| {
        let n = node(s, t);
        let NodeKind::Text(text) = &n.kind else { panic!("type") };
        assert_eq!(text.xf, tiny);
        text.runs[0].style.fill.clone()
    };
    let m = [2.0, 0.0, 0.0, 2.0, 5.0, 7.0];
    s.execute("paint.setFill", &json!({"ids": [t.0], "pattern": "Dots", "patternMatrix": m})).unwrap();
    let Paint::Pattern { xf, .. } = fill(&s) else { panic!("a pattern") };
    for p in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
        assert!(close(tiny * (xf * p), Affine::new(m) * p), "{xf:?}");
    }
    // In the type's own space this translation is infinite.
    let far = json!({"ids": [t.0], "pattern": "Dots", "patternMatrix": [1, 0, 0, 1, 1e303, 0]});
    let before = s.doc().unwrap().doc.clone();
    for cmd in ["paint.setFill", "paint.setStroke"] {
        let e = s.execute(cmd, &far).unwrap_err().to_string();
        assert!(e.contains("`patternMatrix` is out of range in the type's own space"), "{cmd}: {e}");
    }
    assert_eq!(s.doc().unwrap().doc, before, "a refused paint changes nothing");
    s.execute("paint.setFill", &json!({"ids": [t.0], "gradient": {"start": [30, 290], "end": [60, 280]}})).unwrap();
    let Paint::Gradient(g) = fill(&s) else { panic!("a gradient") };
    let geom = g.geom.expect("a vector");
    assert!(close(tiny * geom.start, Point::new(30.0, 290.0)) && close(tiny * geom.end, Point::new(60.0, 280.0)), "{geom:?}");
}

/// Type flattened to a line at an angle has no space of its own that can be undone, though rounding can
/// leave its determinant a little off 0: a pattern given with its place in the document is refused, on
/// the whole type, on selected characters and on type in a symbol instance. A swatch goes on it.
#[test]
fn a_placed_pattern_on_flattened_type_is_refused() {
    let m = [2.0, 0.0, 0.0, 2.0, 5.0, 7.0];
    let placed = json!({"pattern": "Dots", "patternMatrix": m});
    let why = "`patternMatrix` is out of range in the type's own space".to_string();
    let angled = Affine::new([0.6, 0.8, 0.3, 0.4 + 1e-16, 20.0, 300.0]);
    assert!(angled.determinant() != 0.0, "rounding leaves a little");
    for flat in [angled, Affine::new([1.0, 0.0, 0.0, 1e-13, 20.0, 300.0])] {
        let mut s = session();
        make_dots(&mut s);
        let r = rect(&mut s, 20.0, 200.0, 50.0, 50.0);
        let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
        edit_node(&mut s, t, |n| {
            let NodeKind::Text(text) = &mut n.kind else { panic!("type") };
            text.xf = flat;
        });
        let whole = json!({"ids": [r.0, t.0], "pattern": "Dots", "patternMatrix": m});
        refused(&mut s, vec![("paint.setFill", whole.clone(), why.clone()), ("paint.setStroke", whole, why.clone())]);

        s.select_tool("type", ViewInfo::default()).unwrap();
        s.set_tool_option("textSelection", &json!({"editing": t.0, "anchor": 0, "caret": 1}));
        refused(&mut s, vec![("paint.setFill", placed.clone(), why.clone()), ("paint.setStroke", placed.clone(), why.clone())]);
        s.select_tool("selection", ViewInfo::default()).unwrap();

        s.execute("paint.setFill", &json!({"ids": [t.0], "swatch": "Dots"})).unwrap();
        let n = node(&s, t);
        let NodeKind::Text(text) = &n.kind else { panic!("type") };
        assert_eq!(text.runs[0].style.fill, pattern_paint("Dots"));

        let inst = id_of(&s.execute("symbol.new", &json!({"name": "Label", "ids": [r.0, t.0], "type": "dynamic"})).unwrap());
        let part = |key: &str| {
            let mut p = json!({"id": inst.0, "path": [1]});
            p[key] = placed.clone();
            ("symbol.instance.setAppearance", p, why.clone())
        };
        refused(&mut s, vec![part("fill"), part("stroke")]);
        s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [1]})).unwrap();
        refused(&mut s, vec![("paint.setFill", placed.clone(), why.clone()), ("paint.setStroke", placed.clone(), why.clone())]);
    }
}

/// A placement given for type in a symbol instance is in the symbol's coordinates, with
/// `symbol.instance.setAppearance` and on the selected object alike: the characters store it in the
/// type's own space, and a path keeps it as given.
#[test]
fn paint_on_type_in_a_symbol_instance_is_placed_in_the_symbol() {
    let mut s = session();
    make_dots(&mut s);
    let r = rect(&mut s, 20.0, 200.0, 50.0, 50.0);
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
    let inst = id_of(&s.execute("symbol.new", &json!({"name": "Label", "ids": [r.0, t.0], "type": "dynamic"})).unwrap());
    let art = doc(&s).symbols.iter().find(|d| d.name == "Label").unwrap().art.clone();
    let NodeKind::Text(text) = &art.children().unwrap()[1].kind else { panic!("type") };
    let xf = text.xf;
    assert_ne!(xf, Affine::IDENTITY, "the type is away from the symbol's origin");
    let m = Affine::new([2.0, 0.0, 0.0, 2.0, 5.0, 7.0]);
    let (start, end) = (Point::new(30.0, 290.0), Point::new(60.0, 280.0));
    let paints = [json!({"pattern": "Dots", "patternMatrix": m.as_coeffs()}), json!({"gradient": {"start": [30, 290], "end": [60, 280]}})];
    // `own` maps the space of the object at `path` to the symbol's.
    let mut check = |selected: bool, key: &str, cmd: &str, path: u32, own: Affine| {
        for paint in &paints {
            if selected {
                s.execute("symbol.instance.selectPart", &json!({"id": inst.0, "path": [path]})).unwrap();
                s.execute(cmd, paint).unwrap();
            } else {
                s.execute("symbol.instance.setAppearance", &json!({"id": inst.0, "path": [path], key: paint})).unwrap();
            }
            let n = node(&s, inst);
            let o = n.extras().symbol_overrides.iter().find(|o| o.path == [path]).cloned().unwrap();
            let painted = (if key == "fill" { o.fill } else { o.stroke }).unwrap();
            // A command that left the paint of the one before it would show another kind here.
            assert_eq!(matches!(painted, Paint::Pattern { .. }), paint.get("pattern").is_some(), "{key} of {path}, selected {selected}: {painted:?}");
            match painted {
                Paint::Pattern { xf, .. } => {
                    for p in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
                        assert!(close(own * (xf * p), m * p), "{key} of {path}, selected {selected}: {xf:?}");
                    }
                }
                Paint::Gradient(g) => {
                    // The type is scaled unevenly, which keeps the lines of one color, not the end point.
                    let mut geom = g.geom.expect("a vector");
                    geom.transform(own, g.gradient.kind);
                    assert!(close(geom.start, start) && close(geom.end, end), "{key} of {path}, selected {selected}: {geom:?}");
                }
                other => panic!("{other:?}"),
            }
        }
    };
    for selected in [false, true] {
        for (key, cmd) in [("fill", "paint.setFill"), ("stroke", "paint.setStroke")] {
            check(selected, key, cmd, 1, xf);
            check(selected, key, cmd, 0, Affine::IDENTITY);
        }
    }
}

/// A graph keeps a pattern given to a label without its placement in the document, which would be read
/// in the text space of the labels drawn again.
#[test]
fn a_graph_keeps_a_label_pattern_without_its_placement() {
    fn first_text(n: &Node) -> Option<NodeId> {
        if matches!(n.kind, NodeKind::Text(_)) { Some(n.id) } else { n.children()?.iter().find_map(|c| first_text(c)) }
    }
    let mut s = session();
    make_dots(&mut s);
    let v = s.execute("graph.create", &json!({"type": "column", "x": 200, "y": 200, "width": 60, "height": 40, "csv": ",2024\nQ1,3\nQ2,5"}));
    let g = id_of(&v.unwrap());
    let label = first_text(&node(&s, g)).expect("a label");
    s.execute("paint.setFill", &json!({"ids": [label.0], "pattern": "Dots", "patternMatrix": [2, 0, 0, 2, 5, 7]})).unwrap();
    let n = node(&s, g);
    let kept = &n.extras().graph.as_deref().unwrap().label_styles;
    let fills: Vec<&Paint> = [&kept.values, &kept.categories, &kept.legend].into_iter().flatten().map(|st| &st.fill).collect();
    assert_eq!(fills, [&pattern_paint("Dots")]);
}

/// A swatch keeps no placement of its pattern, so the swatch commands refuse a `patternMatrix`: in
/// `paint`, and as a parameter of `swatch.edit`, with where to give it, and as a parameter of
/// `swatch.new` as one it does not take.
#[test]
fn a_swatch_refuses_a_pattern_placement() {
    let mut s = session();
    make_dots(&mut s);
    let why = "a swatch keeps no placement: give `patternMatrix` to paint.setFill or paint.setStroke".to_string();
    let m = [2, 0, 0, 2, 5, 7];
    let paint = json!({"pattern": "Dots", "patternMatrix": m});
    refused(
        &mut s,
        vec![
            ("swatch.new", json!({"name": "Placed", "paint": paint}), why.clone()),
            ("swatch.edit", json!({"name": "Dots", "paint": paint}), why.clone()),
            ("swatch.edit", json!({"name": "Dots", "patternMatrix": m}), why),
        ],
    );
    let before = untouched(&s);
    let r = s.execute("swatch.new", &json!({"pattern": "Dots", "patternMatrix": m}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.starts_with("unknown parameter `patternMatrix`")), "{r:?}");
    assert!(untouched(&s) == before, "nothing changes");
}

/// The Shape Builder commands take a pattern by name in `fill`, as they take a swatch.
#[test]
fn shape_builder_fills_with_a_pattern() {
    let mut s = session();
    make_dots(&mut s);
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let b = rect(&mut s, 130.0, 100.0, 50.0, 50.0);
    let mut p = json!({"ids": [a.0, b.0], "points": [[110, 120], [170, 120]], "fill": {"gray": 50, "patternMatrix": [1, 0, 0, 1, 5, 7]}});
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("shapeBuilder.merge", &p).unwrap_err().to_string();
    assert!(e.contains("fill: `patternMatrix` goes with a `pattern`"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changes");
    p["fill"] = json!({"pattern": "Dots"});
    let v = s.execute("shapeBuilder.merge", &p).unwrap();
    let merged = NodeId(v["merged"].as_u64().unwrap());
    assert_eq!(node(&s, merged).appearance.fill_paint(), pattern_paint("Dots"));
}

/// `pattern` in a paint names the document's pattern even when a swatch of another kind has its
/// name, and `patternMatrix` places it.
#[test]
fn a_paint_names_a_pattern_and_places_it() {
    let mut s = session();
    make_dots(&mut s);
    let r = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let fill = |s: &Session| node(s, r).appearance.fill_paint();
    let m = [0.0, 2.0, -2.0, 0.0, 5.0, 7.0];
    let placed = Paint::Pattern { pattern: "Dots".into(), xf: Affine::new(m) };
    s.execute("paint.setFill", &json!({"ids": [r.0], "pattern": "Dots", "patternMatrix": m})).unwrap();
    assert_eq!(fill(&s), placed);
    // The swatch keeps the placement; the pattern without a matrix goes back to the identity.
    s.execute("paint.setFill", &json!({"ids": [r.0], "swatch": "Dots"})).unwrap();
    assert_eq!(fill(&s), placed);
    s.execute("paint.setFill", &json!({"ids": [r.0], "pattern": "Dots"})).unwrap();
    assert_eq!(fill(&s), pattern_paint("Dots"));
    let matrix = "`patternMatrix` must be [a, b, c, d, e, f], the numbers of a transformation that can be undone";
    let paint = |p: Value| {
        let mut p = p;
        p["ids"] = json!([r.0]);
        ("paint.setFill", p)
    };
    let cases = [
        (json!({"pattern": 5}), "`pattern` must be a string"),
        (json!({"pattern": "Missing"}), "no pattern `Missing`"),
        (json!({"pattern": "Dots", "swatch": "Dots"}), "give `swatch` or `pattern`, not both"),
        (json!({"patternMatrix": m, "color": "#ff0000"}), "`patternMatrix` goes with a `pattern`"),
        (json!({"pattern": "Dots", "patternMatrix": [1, 0, 0, 1, 0]}), matrix),
        (json!({"pattern": "Dots", "patternMatrix": [1, 1, 1, 1, 0, 0]}), matrix),
        // The determinant is 0.1, but the inverse overflows.
        (json!({"pattern": "Dots", "patternMatrix": [1e-309, 0, 0, 1e308, 0, 0]}), matrix),
        (json!({"pattern": "Dots", "patternMatrix": [1e-305, 0, 0, 1, 10000, 0]}), matrix),
        (json!({"pattern": "Dots", "patternMatrix": "identity"}), matrix),
        (json!({"pattern": "Dots", "patternMatrix": null}), matrix),
    ];
    let before = node(&s, r).appearance;
    for (p, part) in cases {
        let (id, p) = paint(p);
        let e = s.execute(id, &p).unwrap_err().to_string();
        assert!(e.contains(part), "{p}: {e}");
    }
    assert!(node(&s, r).appearance == before, "a refused paint changes nothing");
}

/// Puts paints of pattern `name` where the layers do not reach: a symbol definition, another
/// pattern's tile, a graphic style, a character style, a type run, a color group's swatch and the
/// fill new art takes.
fn paint_outside_the_layers(s: &mut Session, name: &str) {
    let t = id_of(&s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Hi"})).unwrap());
    let p = pattern_paint(name);
    let d = doc_mut(s);
    let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
    let art = Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::basic(p.clone(), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Sym".into(), art: Arc::new(art.clone()), dynamic: false });
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Other", vec![Arc::new(art.clone())]));
    d.graphic_styles.push(vectorcraft_doc::GraphicStyle {
        name: "Style".into(),
        appearance: (*art.appearance).clone(),
        id: 0,
        opacity: 1.0,
        blend: Default::default(),
        isolate: false,
        knockout: Default::default(),
        unit_box: true,
    });
    let attrs = json!({"fill": p});
    d.char_styles.push(vectorcraft_doc::TextStyleDef::new("Char", attrs.as_object().unwrap().clone()));
    if let Some(NodeKind::Text(text)) = d.node_mut(t).map(|n| &mut n.kind) {
        text.runs[0].style.fill = p.clone();
    }
    d.swatch_groups.push(vectorcraft_color::SwatchGroup {
        name: "Mine".into(),
        swatches: vec![vectorcraft_color::Swatch { name: "Grouped".into(), paint: p.clone(), global: false, spot: false }],
    });
    s.paint.fill = p;
}

/// Delete Pattern clears the pattern's paints outside the layers too, and in the fill new art takes.
#[test]
fn delete_pattern_forgets_paints_outside_the_layers() {
    let mut s = session();
    make_dots(&mut s);
    paint_outside_the_layers(&mut s, "Dots");
    assert_eq!(pattern_uses(doc(&s), "Dots"), 7);
    let v = s.execute("pattern.delete", &json!({"name": "Dots"})).unwrap();
    assert_eq!(v["unpainted"], 5, "the symbol, the other tile, the graphic style, the character style and the type");
    assert_eq!(pattern_uses(doc(&s), "Dots"), 0);
    assert!(doc(&s).swatch("Grouped").is_none() && doc(&s).pattern("Other").is_some());
    assert!(s.paint.fill.is_none());
}

/// A Pattern Options rename renames the pattern's paints outside the layers too, and in the fill
/// new art takes.
#[test]
fn rename_pattern_reaches_paints_outside_the_layers() {
    let mut s = session();
    make_dots(&mut s);
    paint_outside_the_layers(&mut s, "Dots");
    s.execute("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    assert_eq!(pattern_uses(doc(&s), "Dots"), 0);
    assert_eq!(pattern_uses(doc(&s), "Spots"), 7);
    assert!(is_pattern(&s.paint.fill, "Spots"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(is_pattern(&s.paint.fill, "Dots"), "Undo gives the fill its old name back");
}

/// A new graph whose stored series fill and stroke and value label fill and stroke are pattern
/// `name`, as a later redraw would give them to its marks and labels.
fn graph_painted_with(s: &mut Session, name: &str) -> NodeId {
    let v = s.execute("graph.create", &json!({"type": "column", "x": 200, "y": 200, "width": 60, "height": 40, "csv": ",2024\nQ1,3\nQ2,5"}));
    let id = id_of(&v.unwrap());
    let p = pattern_paint(name);
    let mut extras = doc_mut(s).node_mut(id).unwrap().extras_mut();
    let spec = extras.graph.as_mut().unwrap();
    spec.series_paints = vec![vectorcraft_doc::SeriesPaint { fill: Some(p.clone()), stroke: Some(p.clone()), ..Default::default() }];
    spec.label_styles.values = Some(vectorcraft_doc::CharStyle { fill: p.clone(), stroke: p, ..Default::default() });
    id
}

/// The series and label paints a graph stores, in order: series fill and stroke, then the value
/// labels' fill and stroke.
fn stored_graph_paints(s: &Session, id: NodeId) -> Vec<Paint> {
    let n = node(s, id);
    let g = n.extras().graph.as_deref().unwrap();
    let series = g.series_paints.iter().flat_map(|p| [p.fill.clone(), p.stroke.clone()]).flatten();
    series.chain(g.label_styles.values.iter().flat_map(|st| [st.fill.clone(), st.stroke.clone()])).collect()
}

/// Delete Pattern clears the series and label paints a graph stores, and a rename renames them, so
/// a later `graph.setData` draws no paint of a missing pattern.
#[test]
fn delete_and_rename_reach_a_graphs_stored_paints() {
    let mut s = session();
    make_dots(&mut s);
    let g = graph_painted_with(&mut s, "Dots");
    assert_eq!(stored_graph_paints(&s, g).len(), 4, "the series fill and stroke and the value labels' fill and stroke");
    s.execute("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    let renamed = stored_graph_paints(&s, g);
    assert!(renamed.len() == 4 && renamed.iter().all(|p| is_pattern(p, "Spots")), "the rename reaches the graph: {renamed:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let back = stored_graph_paints(&s, g);
    assert!(back.len() == 4 && back.iter().all(|p| is_pattern(p, "Dots")), "{back:?}");
    let v = s.execute("pattern.delete", &json!({"name": "Dots"})).unwrap();
    assert_eq!(v["unpainted"], 4, "the series fill and stroke and the value labels' fill and stroke");
    let cleared = stored_graph_paints(&s, g);
    assert!(cleared.len() == 4 && cleared.iter().all(Paint::is_none), "{cleared:?}");
    s.execute("graph.setData", &json!({"id": g.0, "rows": [[2], [4]]})).unwrap();
    assert_eq!(pattern_uses(doc(&s), "Dots"), 0, "the redrawn graph holds no paint of the deleted pattern");
}

/// Canceling a new pattern clears the series and label paints a graph stores.
#[test]
fn cancel_new_pattern_reaches_a_graphs_stored_paints() {
    let mut s = session();
    // The graph is made outside the editing layer, and its paints take the new pattern's name.
    let g = graph_painted_with(&mut s, "Tiles");
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "Tiles"})).unwrap();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    assert_eq!(stored_graph_paints(&s, g).len(), 4);
    assert!(stored_graph_paints(&s, g).iter().all(Paint::is_none));
    assert_eq!(pattern_uses(doc(&s), "Tiles"), 0);
}

/// With New Art Has Basic Appearance off, Redo of Delete Pattern gives new art the paints the
/// command left, the selected object's appearance taken after the pattern's fill was cleared.
#[test]
fn redo_of_delete_pattern_keeps_the_inherited_new_art_paints() {
    let mut s = session();
    let r = make_dots(&mut s);
    s.prefs.new_art_basic = false;
    sel(&mut s, &[r]);
    s.paint.fill = pattern_paint("Dots");
    s.execute("pattern.delete", &json!({"name": "Dots"})).unwrap();
    let after = s.paint.clone();
    assert!(!is_pattern(&after.fill, "Dots"));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.paint, after);
}

/// A Pattern Options rename tried as a preview changes the fill new art takes only while the
/// preview stands: another preview and Cancel start from the fill the interaction began with.
/// Keeping the preview keeps the rename, and Undo takes it back.
#[test]
fn rename_previews_restore_the_fill_new_art_takes() {
    let mut s = session();
    make_dots(&mut s);
    s.paint.fill = pattern_paint("Dots");
    s.begin_interaction("Pattern Options").unwrap();
    s.preview("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    assert!(is_pattern(&s.paint.fill, "Spots"));
    s.preview("pattern.options", &json!({"name": "Dots", "newName": "Tiles"})).unwrap();
    assert!(is_pattern(&s.paint.fill, "Tiles"));
    s.cancel_interaction().unwrap();
    assert!(is_pattern(&s.paint.fill, "Dots") && doc(&s).pattern("Dots").is_some());
    s.begin_interaction("Pattern Options").unwrap();
    s.preview("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    s.commit_interaction().unwrap();
    assert!(is_pattern(&s.paint.fill, "Spots") && doc(&s).pattern("Spots").is_some());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(is_pattern(&s.paint.fill, "Dots") && doc(&s).pattern("Dots").is_some());
}

/// With New Art Has Basic Appearance off, a canceled rename preview leaves new art with the
/// appearance of the selected object as the document has it again, so no paint of the previewed
/// name is left.
#[test]
fn canceled_rename_preview_leaves_no_inherited_paint_of_the_new_name() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.prefs.new_art_basic = false;
    sel(&mut s, &[big]);
    s.paint = vectorcraft_tools::PaintDefaults::default();
    s.begin_interaction("Pattern Options").unwrap();
    s.preview("pattern.options", &json!({"name": "Dots", "newName": "Spots"})).unwrap();
    s.cancel_interaction().unwrap();
    assert!(doc(&s).pattern("Dots").is_some() && doc(&s).pattern("Spots").is_none());
    let items = s.paint.appearance.iter().flat_map(|a| a.items.iter()).map(|it| match it {
        vectorcraft_doc::AppearanceItem::Fill(f) => f.paint.clone(),
        vectorcraft_doc::AppearanceItem::Stroke(k) => k.paint.clone(),
    });
    let paints: Vec<Paint> = [s.paint.fill.clone(), s.paint.stroke.clone()].into_iter().chain(items).collect();
    assert!(paints.iter().all(|p| !is_pattern(p, "Spots")), "{paints:?}");
}

#[test]
fn transform_patterns_only_moves_placement() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    let before = node(&s, big).geometric_bounds();
    s.execute("pattern.transform", &json!({"ids": [big.0], "matrix": [2, 0, 0, 2, 5, 0]})).unwrap();
    let n = node(&s, big);
    assert_eq!(n.geometric_bounds(), before);
    let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!() };
    assert_eq!(xf.as_coeffs(), [2.0, 0.0, 0.0, 2.0, 5.0, 0.0]);
}

/// #1448, #1460: with Transform Objects off, the transform commands leave the art where it is and
/// move only its pattern tiles (Transform Patterns on), or nothing at all; Transform Again repeats
/// that.
#[test]
fn transforms_without_transform_objects_move_only_the_pattern() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [big.0]})).unwrap();
    let before = node(&s, big).geometric_bounds();
    let tiles = |s: &Session| {
        let n = node(s, big);
        let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!() };
        xf.as_coeffs()
    };
    for (cmd, p, want) in [
        ("object.move", json!({"dx": 5, "dy": 0}), [1.0, 0.0, 0.0, 1.0, 5.0, 0.0]),
        ("object.transformAgain", json!({}), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0]),
        ("object.reflect", json!({"axis": "vertical", "origin": [0, 0]}), [-1.0, 0.0, 0.0, 1.0, -10.0, 0.0]),
        ("object.transformEach", json!({"moveH": 10, "reference": 0}), [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
    ] {
        // Transform Again repeats the move as it was made, options included.
        if cmd != "object.transformAgain" {
            let mut off = p.clone();
            off["objects"] = json!(false);
            off["patterns"] = json!(false);
            s.execute(cmd, &off).unwrap();
            assert_eq!(node(&s, big).geometric_bounds(), before, "{cmd}: neither transforms");
            off["patterns"] = json!(true);
            s.execute(cmd, &off).unwrap();
        } else {
            s.execute(cmd, &p).unwrap();
        }
        assert_eq!(node(&s, big).geometric_bounds(), before, "{cmd}");
        assert_eq!(tiles(&s), want, "{cmd}");
    }
}

/// With Transform Objects off, a transform that has no pattern tiles to move leaves the document,
/// its undo and redo steps, its saved state and what Transform Again repeats as they are, also as a
/// preview. A copy, and tiles in one of the objects, still record one step.
#[test]
fn transforms_without_transform_objects_record_no_step_when_no_tiles_move() {
    let commands = [
        ("object.move", json!({"dx": 5, "dy": 0})),
        ("object.nudge", json!({"dx": 1, "dy": 0})),
        ("object.rotate", json!({"angle": 30})),
        ("object.scale", json!({"sx": 200})),
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.shear", json!({"angle": 20})),
        ("object.transform", json!({"matrix": [2, 0, 0, 2, 5, 7]})),
        ("object.setBounds", json!({"width": 90})),
        ("object.transformEach", json!({"moveH": 10, "rotate": 30})),
    ];
    let with = |p: &Value, patterns: bool, copy: bool| {
        let mut p = p.clone();
        (p["objects"], p["patterns"]) = (json!(false), json!(patterns));
        if copy {
            p["copy"] = json!(true);
        }
        p
    };
    let mut s = session();
    make_dots(&mut s);
    let tiled = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [tiled.0], "swatch": "Dots"})).unwrap();
    let plain = rect(&mut s, 200.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [plain.0], "color": "#336699"})).unwrap();
    // A step to redo, and a document that counts as saved.
    rect(&mut s, 300.0, 300.0, 10.0, 10.0);
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let start = crate::tests::history(&s);
    assert_eq!((start.1, start.2), (1, false));
    let before = s.doc().unwrap().doc.clone();
    for (ids, patterns) in [(vec![plain], true), (vec![plain], false), (vec![tiled, plain], false)] {
        sel(&mut s, &ids);
        for (cmd, p) in &commands {
            let p = with(p, patterns, false);
            s.execute(cmd, &p).unwrap();
            assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "{cmd} {p}: the document");
            assert_eq!(crate::tests::history(&s), start, "{cmd} {p}");
        }
        for cmd in ["object.transform", "object.transformEach"] {
            let (_, p) = commands.iter().find(|(c, _)| *c == cmd).unwrap();
            s.begin_interaction("Preview").unwrap();
            s.preview(cmd, &with(p, patterns, false)).unwrap();
            s.commit_interaction().unwrap();
            assert_eq!(crate::tests::history(&s), start, "a preview of {cmd}");
        }
    }

    // Transform Again has nothing to repeat, and then keeps the transform before one that changed
    // nothing.
    let e = s.execute("object.transformAgain", &json!({})).unwrap_err().to_string();
    assert!(e.contains("no previous transform"), "{e}");
    sel(&mut s, &[tiled]);
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    let left = |s: &Session| node(s, tiled).geometric_bounds().unwrap().x0;
    for (cmd, p) in &commands {
        sel(&mut s, &[plain]);
        s.execute(cmd, &with(p, true, false)).unwrap();
        sel(&mut s, &[tiled]);
        let x = left(&s);
        s.execute("object.transformAgain", &json!({})).unwrap();
        assert!((left(&s) - x - 3.0).abs() < 1e-9, "{cmd}: the move of the art repeats");
    }

    for (cmd, p) in &commands {
        sel(&mut s, &[tiled, plain]);
        let (was, steps) = (node(&s, tiled), crate::tests::history(&s).0);
        s.execute(cmd, &with(p, true, false)).unwrap();
        assert_ne!(node(&s, tiled).appearance.fill_paint(), was.appearance.fill_paint(), "{cmd}: the tiles");
        assert_eq!(crate::tests::history(&s).0, steps + 1, "{cmd}: tiles in one object");
        if *cmd != "object.setBounds" {
            sel(&mut s, &[plain]);
            s.execute(cmd, &with(p, false, true)).unwrap();
            assert_eq!(crate::tests::history(&s).0, steps + 2, "{cmd}: a copy");
        }
    }
}

/// With Transform Objects off and Transform Patterns on, the transform commands and
/// `pattern.transform` move the tiles on the characters of type as far as they move those of a path,
/// whatever the type's own transform is, and the type stays. With both off nothing moves.
#[test]
fn transforms_of_patterns_alone_move_the_tiles_on_characters() {
    let mut s = session();
    make_dots(&mut s);
    let id = patterned_type(&mut s);
    sel(&mut s, &[id]);
    let step = s.prefs.keyboard_increment;
    for (cmd, mut p, m) in [
        ("object.move", json!({"dx": 5, "dy": 7}), Affine::translate((5.0, 7.0))),
        ("object.transformAgain", json!({}), Affine::translate((5.0, 7.0))),
        ("object.nudge", json!({"dx": 1, "dy": 0}), Affine::translate((step, 0.0))),
        ("object.scale", json!({"sx": 200, "origin": [0, 0], "basis": "page"}), Affine::scale(2.0)),
        ("object.reflect", json!({"axis": "vertical", "origin": [0, 0], "basis": "page"}), Affine::scale_non_uniform(-1.0, 1.0)),
        ("object.transformEach", json!({"moveH": 10}), Affine::translate((10.0, 0.0))),
        ("pattern.transform", json!({"matrix": [0, 1, -1, 0, 6, 0]}), Affine::new([0.0, 1.0, -1.0, 0.0, 6.0, 0.0])),
    ] {
        let before = node(&s, id);
        if !["object.transformAgain", "pattern.transform"].contains(&cmd) {
            p["objects"] = json!(false);
            p["patterns"] = json!(false);
            s.execute(cmd, &p).unwrap();
            assert_only_tiles_moved(&node(&s, id), &before, Affine::IDENTITY, &format!("{cmd}: neither transforms"));
            p["patterns"] = json!(true);
        }
        let steps = crate::tests::history(&s).0;
        let r = s.execute(cmd, &p).unwrap();
        if cmd == "pattern.transform" {
            assert_eq!(r["count"], 1);
        }
        assert_only_tiles_moved(&node(&s, id), &before, m, cmd);
        assert_eq!(crate::tests::history(&s).0, steps + 1, "{cmd}: one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_only_tiles_moved(&node(&s, id), &before, Affine::IDENTITY, &format!("{cmd} undone"));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_only_tiles_moved(&node(&s, id), &before, m, &format!("{cmd} redone"));
    }
}

/// A script's `translate` with only its pattern arguments on moves the tiles on characters, up for a
/// positive `deltaY`.
#[test]
fn a_script_translate_of_patterns_alone_moves_the_tiles_on_characters() {
    let mut s = session();
    make_dots(&mut s);
    let id = patterned_type(&mut s);
    let before = node(&s, id);
    let source = "app.activeDocument.pageItems[0].translate(5, 7, false, true, false, true);";
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    assert_only_tiles_moved(&node(&s, id), &before, Affine::translate((5.0, -7.0)), "translate");
}

/// A transform of the type with its patterns moves the tiles on its characters once, with the type.
#[test]
fn the_tiles_on_characters_move_once_with_the_type() {
    let mut s = session();
    make_dots(&mut s);
    let id = patterned_type(&mut s);
    sel(&mut s, &[id]);
    let before = character_tiles(&node(&s, id));
    s.execute("object.move", &json!({"dx": 5, "dy": 7, "patterns": true})).unwrap();
    let after = character_tiles(&node(&s, id));
    assert!(!before.is_empty() && after.len() == before.len());
    for (now, was) in after.into_iter().zip(before) {
        let want = Affine::translate((5.0, 7.0)) * was;
        for (a, b) in now.as_coeffs().into_iter().zip(want.as_coeffs()) {
            assert!((a - b).abs() < 1e-6, "{now:?}, not {want:?}");
        }
    }
}

/// Type in a group and in the art of a linked opacity mask has its tiles moved with the group's; type
/// in an unlinked mask does not.
#[test]
fn transforms_of_patterns_alone_reach_type_in_groups_and_linked_masks() {
    let mut s = session();
    make_dots(&mut s);
    let id = patterned_type(&mut s);
    let other = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
    let before = node(&s, id);
    for linked in [true, false] {
        let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(before.clone(), true) };
        edit_node(&mut s, other, |n| n.extras_mut().mask = Some(Box::new(mask)));
        let masked = |s: &Session| (*node(s, other).extras().mask.as_ref().unwrap().art).clone();
        sel(&mut s, &[other]);
        s.execute("object.move", &json!({"dx": 5, "dy": 7, "objects": false, "patterns": true})).unwrap();
        let m = if linked { Affine::translate((5.0, 7.0)) } else { Affine::IDENTITY };
        assert_only_tiles_moved(&masked(&s), &before, m, &format!("linked: {linked}"));
    }
    sel(&mut s, &[id, other]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let before = node(&s, id);
    sel(&mut s, &[group]);
    s.execute("object.move", &json!({"dx": 5, "dy": 7, "objects": false, "patterns": true})).unwrap();
    assert_only_tiles_moved(&node(&s, id), &before, Affine::translate((5.0, 7.0)), "in a group");
    // The type is given with its group, and moves its tiles once.
    let before = node(&s, id);
    let r = s.execute("pattern.transform", &json!({"ids": [group.0, id.0], "matrix": [1, 0, 0, 1, 5, 7]})).unwrap();
    assert_eq!(r["count"], 1);
    assert_only_tiles_moved(&node(&s, id), &before, Affine::translate((5.0, 7.0)), "with its group");
}

/// Where the tiles of the pattern fill of `n` are placed.
fn fill_tiles(n: &Node) -> Affine {
    let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("not a pattern fill") };
    xf
}

/// The art of the opacity mask of `n`.
fn mask_art(n: &Node) -> Node {
    (*n.extras().mask.as_ref().unwrap().art).clone()
}

/// `pattern.transform` moves and counts the tiles in the art of a linked opacity mask, the linked
/// mask of that art included, with those of the object, once each and as one undo step. The tiles in
/// an unlinked mask stay and are not counted.
#[test]
fn pattern_transform_moves_the_tiles_in_linked_masks() {
    let mut s = session();
    make_dots(&mut s);
    let text = patterned_type(&mut s);
    let tile = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let masked = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [tile.0, masked.0], "swatch": "Dots"})).unwrap();
    let mut art = node(&s, tile);
    art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(node(&s, text), true)));
    sel(&mut s, &[masked]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let (matrix, m) = (json!([2, 0, 0, 2, 5, 7]), Affine::new([2.0, 0.0, 0.0, 2.0, 5.0, 7.0]));
    for linked in [true, false] {
        let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(art.clone(), true) };
        edit_node(&mut s, masked, |n| n.extras_mut().mask = Some(Box::new(mask)));
        for ids in [vec![masked.0], vec![group.0, masked.0, group.0]] {
            let before = node(&s, masked);
            let steps = crate::tests::history(&s).0;
            let r = s.execute("pattern.transform", &json!({"ids": ids, "matrix": matrix})).unwrap();
            let why = format!("linked: {linked}, ids {ids:?}");
            assert_eq!(r["count"], if linked { 3 } else { 1 }, "{why}");
            assert_eq!(crate::tests::history(&s).0, steps + 1, "{why}: one undo step");
            let after = node(&s, masked);
            assert_eq!(after.geometric_bounds(), before.geometric_bounds(), "{why}: the object stays");
            assert_eq!(fill_tiles(&after), m * fill_tiles(&before), "{why}: the object's tiles");
            let by = if linked { m } else { Affine::IDENTITY };
            let (now, was) = (mask_art(&after), mask_art(&before));
            assert_eq!(now.geometric_bounds(), was.geometric_bounds(), "{why}: the mask's art stays");
            assert_eq!(fill_tiles(&now), by * fill_tiles(&was), "{why}: the tiles of the mask's art");
            assert_only_tiles_moved(&mask_art(&now), &mask_art(&was), by, &why);
        }
    }
}

/// `object.transform` of an object listed twice in `ids` moves it, or with `objects` off its tiles,
/// once, as a fill and on characters.
#[test]
fn an_object_listed_twice_transforms_its_tiles_once() {
    let mut s = session();
    make_dots(&mut s);
    let text = patterned_type(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    let m = Affine::translate((5.0, 7.0));
    let ids = json!([text.0, big.0, text.0, big.0]);
    let (type_before, big_before) = (node(&s, text), node(&s, big));
    let r = s.execute("object.transform", &json!({"ids": ids, "matrix": m.as_coeffs(), "objects": false, "patterns": true})).unwrap();
    assert_eq!(r["ids"], json!([text.0, big.0]));
    assert_only_tiles_moved(&node(&s, text), &type_before, m, "on characters");
    assert_eq!(fill_tiles(&node(&s, big)), m * fill_tiles(&big_before), "the fill's tiles");
    assert_eq!(node(&s, big).geometric_bounds(), big_before.geometric_bounds(), "the object stays");
    s.execute("object.transform", &json!({"ids": ids, "matrix": m.as_coeffs(), "patterns": true})).unwrap();
    assert_eq!(node(&s, big).geometric_bounds(), Some(Rect::new(105.0, 107.0, 155.0, 157.0)), "the object moves once");
}

/// A script's `translate` with only its pattern arguments on moves the tiles in the art of a linked
/// opacity mask of an object without a pattern of its own.
#[test]
fn a_script_translate_of_patterns_alone_moves_the_tiles_in_a_linked_mask() {
    let mut s = session();
    make_dots(&mut s);
    let tile = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
    let art = node(&s, tile);
    let masked = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [masked.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [masked.0], "none": true})).unwrap();
    for linked in [true, false] {
        let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(art.clone(), true) };
        edit_node(&mut s, masked, |n| n.extras_mut().mask = Some(Box::new(mask)));
        let source = "app.activeDocument.pageItems[0].translate(5, 7, false, true, false, true);";
        s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
        let by = if linked { Affine::translate((5.0, -7.0)) } else { Affine::IDENTITY };
        assert_eq!(fill_tiles(&mask_art(&node(&s, masked))), by * fill_tiles(&art), "linked: {linked}");
    }
}

/// `pattern.transform` that moves no tiles (objects without a pattern, a pattern in an unlinked mask
/// only, the identity matrix, type flattened to a line) records no undo step: the step to redo stays
/// and the document stays unmodified. It still counts the objects with a pattern. One that moves tiles
/// is one step.
#[test]
fn a_pattern_transform_that_moves_no_tiles_records_no_undo_step() {
    use crate::tests::history;
    let mut s = session();
    make_dots(&mut s);
    let text = patterned_type(&mut s);
    let plain = rect(&mut s, 10.0, 200.0, 50.0, 50.0);
    let masked = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
    let tile = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
    let mask = vectorcraft_doc::OpacityMask { linked: false, ..vectorcraft_doc::OpacityMask::new(node(&s, tile), true) };
    edit_node(&mut s, masked, |n| n.extras_mut().mask = Some(Box::new(mask)));
    sel(&mut s, &[plain]);
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let start = history(&s);
    assert_eq!((start.1, start.2), (1, false), "a step to redo, and nothing to save");
    let (moved, identity) = (json!([2, 0, 0, 2, 5, 7]), json!([1, 0, 0, 1, 0, 0]));
    for (why, p, count) in [
        ("the selected object has no pattern", json!({"matrix": moved}), 0),
        ("no object has a pattern", json!({"ids": [plain.0, masked.0], "matrix": moved}), 0),
        ("the identity on a path", json!({"ids": [tile.0], "matrix": identity}), 1),
        ("the identity on turned type", json!({"ids": [text.0], "matrix": identity}), 1),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("pattern.transform", &p).unwrap();
        assert_eq!(r["count"], count, "{why}");
        assert_eq!(history(&s), start, "{why}");
        assert!(s.doc().unwrap().doc == before, "{why}: the document stays");
    }
    let r = s.execute("pattern.transform", &json!({"ids": [plain.0, tile.0], "matrix": moved})).unwrap();
    assert_eq!(r["count"], 1);
    assert_eq!(history(&s), (start.0 + 1, 0, true), "the tiles of one object move");
    // The tiles on type flattened to a line have no place to move to.
    edit_node(&mut s, text, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("not type") };
        t.xf = Affine::new([1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    });
    let before = history(&s);
    let r = s.execute("pattern.transform", &json!({"ids": [text.0], "matrix": moved})).unwrap();
    assert_eq!(r["count"], 1);
    assert_eq!(history(&s), before, "flattened type");
}

/// With Transform Objects off, a transform of type flattened to a line, whose tiles have no place to
/// move to, records no undo step, and neither does Transform Each to the size that the only object
/// with tiles already has, whatever the size of the others is.
#[test]
fn transforms_of_patterns_alone_that_leave_every_tile_record_no_undo_step() {
    use crate::tests::history;
    let mut s = session();
    make_dots(&mut s);
    let text = patterned_type(&mut s);
    let tiled = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [tiled.0], "swatch": "Dots"})).unwrap();
    let plain = rect(&mut s, 200.0, 100.0, 100.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [plain.0], "color": "#336699"})).unwrap();
    edit_node(&mut s, text, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("not type") };
        t.xf = Affine::new([1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    });
    let resize = |width: f64| json!({"relative": false, "scaleH": width, "objects": false, "patterns": true});
    let (before, start) = (s.doc().unwrap().doc.clone(), history(&s));
    for (ids, cmd, p) in [
        (vec![text], "object.move", json!({"dx": 5, "dy": 0, "objects": false, "patterns": true})),
        (vec![text], "object.nudge", json!({"dx": 1, "dy": 0, "objects": false, "patterns": true})),
        (vec![text], "object.transformEach", json!({"moveH": 10, "objects": false, "patterns": true})),
        (vec![tiled, plain], "object.transformEach", resize(50.0)),
    ] {
        sel(&mut s, &ids);
        s.execute(cmd, &p).unwrap();
        assert!(s.doc().unwrap().doc == before, "{cmd} {p}: the document stays");
        assert_eq!(history(&s), start, "{cmd} {p}");
    }
    s.execute("object.transformEach", &resize(100.0)).unwrap();
    assert_ne!(fill_tiles(&node(&s, tiled)), fill_tiles(before.node(tiled).unwrap()), "the tiles of the other size");
    assert_eq!(history(&s).0, start.0 + 1, "one undo step");
    // The journal still holds the preference that a move of the flattened type followed.
    sel(&mut s, &[text]);
    for on in [true, false] {
        s.execute("prefs.set", &json!({"key": "transformPatternTiles", "value": on})).unwrap();
        s.execute("object.move", &json!({"dx": 5, "dy": 0, "objects": false})).unwrap();
        let (cmd, p) = s.journal.last().unwrap();
        assert_eq!((cmd.as_str(), &p["patterns"]), ("object.move", &json!(on)));
    }
}

/// A transform that would give a pattern placement a number too large to store is refused, whether
/// the pattern is an object's own, on the characters of type or in the art of a linked opacity mask:
/// the document and its undo history stay as they were, and it opens again once saved.
#[test]
fn a_transform_past_what_a_pattern_placement_can_store_is_refused() {
    use crate::tests::history;
    for target in ["a path", "type", "a linked mask"] {
        for again in ["pattern.transform", "object.transform", "object.transformAgain"] {
            let mut s = session();
            make_dots(&mut s);
            let tile = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
            s.execute("paint.setFill", &json!({"ids": [tile.0], "swatch": "Dots"})).unwrap();
            let id = match target {
                "type" => patterned_type(&mut s),
                "a linked mask" => {
                    let masked = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
                    let mask = vectorcraft_doc::OpacityMask::new(node(&s, tile), true);
                    edit_node(&mut s, masked, |n| n.extras_mut().mask = Some(Box::new(mask)));
                    masked
                }
                _ => tile,
            };
            sel(&mut s, &[id]);
            let why = format!("{target}, {again}");
            let huge = json!({"matrix": [1e200, 0, 0, 1e200, 0, 0], "objects": false, "patterns": true});
            let at = node(&s, id);
            s.execute("object.transform", &huge).unwrap();
            assert_ne!(node(&s, id), at, "{why}: the first one is stored");
            let (before, steps) = (s.doc().unwrap().doc.clone(), history(&s));
            let p = match again {
                "pattern.transform" => json!({"matrix": huge["matrix"]}),
                "object.transform" => huge,
                _ => json!({}),
            };
            let e = s.execute(again, &p).unwrap_err().to_string();
            assert!(e.contains("coordinates out of range"), "{why}: {e}");
            assert!(s.doc().unwrap().doc == before, "{why}: the document stays");
            assert_eq!(history(&s), steps, "{why}");
            assert!(vectorcraft_format::load(&vectorcraft_format::save(&before, false)).is_ok(), "{why}");
        }
    }
}

#[test]
fn selection_backquote_drag_changes_pattern_fill_and_stroke_without_moving_mixed_art() {
    let mut s = session();
    make_dots(&mut s);
    let patterned = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let solid = rect(&mut s, 220.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [patterned.0], "swatch": "Dots"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [patterned.0], "swatch": "Dots"})).unwrap();
    s.execute("prefs.set", &json!({"key": "transformPatternTiles", "value": false})).unwrap();
    sel(&mut s, &[patterned, solid]);
    let before_patterned = node(&s, patterned);
    let before_solid = node(&s, solid);
    let history = crate::tests::history(&s).0;
    let v = ViewInfo { show_bbox: false, ..Default::default() };
    s.select_tool("selection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 125.0, 125.0), v).unwrap();
    s.pointer(&PointerEvent { backquote: true, ..PointerEvent::new(PointerKind::Drag, 145.0, 125.0) }, v).unwrap();
    s.pointer(&PointerEvent { backquote: true, ..PointerEvent::new(PointerKind::Up, 145.0, 125.0) }, v).unwrap();
    let after = node(&s, patterned);
    assert_eq!(after.geometric_bounds(), before_patterned.geometric_bounds());
    assert_eq!(node(&s, solid), before_solid);
    for paint in [after.appearance.fill_paint(), after.appearance.stroke_paint()] {
        let Paint::Pattern { xf, .. } = paint else { panic!("pattern paint expected") };
        assert_eq!(xf.as_coeffs()[4], 20.0);
    }
    assert_eq!(crate::tests::history(&s).0, history + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, patterned), before_patterned);
    assert_eq!(node(&s, solid), before_solid);
}

#[test]
fn selection_ctrl_shift_drag_links_pattern_and_art_without_changing_preferences() {
    let mut s = session();
    make_dots(&mut s);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    for cmd in ["paint.setFill", "paint.setStroke"] {
        s.execute(cmd, &json!({"ids": [id.0], "swatch": "Dots"})).unwrap();
    }
    s.execute("prefs.set", &json!({"key": "transformPatternTiles", "value": false})).unwrap();
    sel(&mut s, &[id]);
    let original = node(&s, id);
    let history = crate::tests::history(&s).0;
    let v = ViewInfo { show_bbox: false, ..Default::default() };
    s.select_tool("selection", v).unwrap();
    let chord = Mods { ctrl: true, cmd: true, shift: true, ..Default::default() };
    assert!(
        !s.press_lends_tool(&PointerEvent::new(PointerKind::Down, 125.0, 125.0).with_mods(chord), v),
        "the patterned object keeps the Selection tool"
    );
    let gesture = |s: &mut Session, start, drag_mods, up_mods| {
        s.pointer(&PointerEvent::new(PointerKind::Down, start, 125.0).with_mods(drag_mods), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, start + 20.0, 125.0).with_mods(drag_mods), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, start + 20.0, 125.0).with_mods(up_mods), v).unwrap();
    };
    let tile_x = |s: &Session| {
        let n = node(s, id);
        [n.appearance.fill_paint(), n.appearance.stroke_paint()].map(|paint| {
            let Paint::Pattern { xf, .. } = paint else { panic!("pattern paint expected") };
            xf.as_coeffs()[4]
        })
    };
    let original_x = original.geometric_bounds().unwrap().x0;
    let start_tiles = tile_x(&s);
    gesture(&mut s, 125.0, chord, chord);
    assert_eq!(node(&s, id).geometric_bounds().unwrap().x0, original_x + 20.0);
    assert_eq!(tile_x(&s), start_tiles.map(|x| x + 20.0));
    assert!(!s.prefs.transform_pattern_tiles);
    assert_eq!(crate::tests::history(&s).0, history + 1);
    // A subsequent ordinary drag moves the path while its linked placement stays put.
    gesture(&mut s, 145.0, Mods::default(), Mods::default());
    assert_eq!(node(&s, id).geometric_bounds().unwrap().x0, original_x + 40.0);
    assert_eq!(tile_x(&s), start_tiles.map(|x| x + 20.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), original);
    // Releasing the chord before mouse-up restores the preference for that same move.
    gesture(&mut s, 125.0, chord, Mods::default());
    assert_eq!(node(&s, id).geometric_bounds().unwrap().x0, original_x + 20.0);
    assert_eq!(tile_x(&s), start_tiles);
    assert!(!s.prefs.transform_pattern_tiles);
}

#[test]
fn selection_backquote_drag_changes_stroke_only_pattern() {
    let mut s = session();
    make_dots(&mut s);
    let id = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[id]);
    let before = node(&s, id).geometric_bounds();
    let v = ViewInfo { show_bbox: false, ..Default::default() };
    s.select_tool("selection", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 125.0), v).unwrap();
    s.pointer(&PointerEvent { backquote: true, ..PointerEvent::new(PointerKind::Drag, 120.0, 125.0) }, v).unwrap();
    s.pointer(&PointerEvent { backquote: true, ..PointerEvent::new(PointerKind::Up, 120.0, 125.0) }, v).unwrap();
    let after = node(&s, id);
    assert_eq!(after.geometric_bounds(), before);
    let Paint::Pattern { xf, .. } = after.appearance.stroke_paint() else { panic!("pattern stroke expected") };
    assert_eq!(xf.as_coeffs()[4], 20.0);
}

#[test]
fn list_reports_patterns_and_edit_state() {
    let mut s = session();
    make_dots(&mut s);
    let v = s.execute("pattern.list", &json!({})).unwrap();
    assert_eq!(v["patterns"][0]["name"], "Dots");
    assert_eq!(v["patterns"][0]["tileType"], "grid");
    assert_eq!(v["patterns"][0]["width"], 20.0);
    assert!(v["editing"].is_null());
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    assert_eq!(s.execute("pattern.list", &json!({})).unwrap()["editing"]["name"], "Dots");
}

#[test]
fn save_a_copy_while_editing() {
    let mut s = session();
    make_dots(&mut s);
    s.execute("object.pattern.edit", &json!({"name": "Dots"})).unwrap();
    let v = s.execute("object.pattern.saveCopy", &json!({})).unwrap();
    assert_eq!(v["name"], "Dots copy");
    assert!(doc(&s).pattern("Dots copy").is_some());
}

/// Make, Save a Copy and Pattern Options trim the name they are given, as the Pattern Options
/// panel does; the trimmed name is the one compared with the names there are, and a blank name
/// gives the name the command gives when there is none.
#[test]
fn made_copied_and_renamed_patterns_trim_their_names() {
    let mut s = session();
    make_dots(&mut s);
    let make = |s: &mut Session, name: &str| {
        let r = rect(s, 0.0, 0.0, 10.0, 10.0);
        s.execute("object.pattern.make", &json!({"ids": [r.0], "name": name, "edit": false})).unwrap()["name"].clone()
    };
    assert_eq!(make(&mut s, "  Grid \t"), "Grid");
    assert_eq!(make(&mut s, " Dots"), "Dots 2");
    assert_eq!(make(&mut s, ""), "New Pattern 1");
    assert_eq!(make(&mut s, " \t "), "New Pattern 2");
    s.execute("object.pattern.edit", &json!({"name": "Grid"})).unwrap();
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({"name": " Lines\t"})).unwrap()["name"], "Lines");
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({"name": "  "})).unwrap()["name"], "Grid copy");
    s.execute("object.pattern.done", &json!({})).unwrap();
    assert_eq!(s.execute("pattern.options", &json!({"name": "Dots 2", "newName": " Spots "})).unwrap()["name"], "Spots");
    assert_eq!(s.execute("pattern.options", &json!({"name": "Spots", "newName": " "})).unwrap()["name"], "Spots");
    let e = s.execute("pattern.options", &json!({"name": "Spots", "newName": " Lines"})).unwrap_err().to_string();
    assert!(e.contains("a pattern named `Lines` exists"), "{e}");
    // Save a Copy names the copy of a pattern whose saved name has white space around it, as a
    // saved file can hold, from the trimmed name (" Old " gives "Old copy").
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.patterns.iter_mut().filter(|p| p.name == "Grid copy").for_each(|p| p.name = " Old ".into());
    s.execute("object.pattern.edit", &json!({"name": " Old "})).unwrap();
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({})).unwrap()["name"], "Old copy");
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let names: Vec<&str> = doc(&s).patterns.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Dots", "Grid", "Spots", "New Pattern 1", "New Pattern 2", "Lines", " Old ", "Old copy"]);
    assert!(doc(&s).swatch("Spots").is_some() && doc(&s).swatch(" Spots ").is_none());
}

/// Make and Save a Copy number a name that a color group has, as they number a swatch's name
/// (swatches and color groups share one namespace).
#[test]
fn made_and_copied_patterns_number_a_color_groups_name() {
    let mut s = session();
    s.execute("swatch.newGroup", &json!({"name": "Mine", "colors": ["#0000ff"]})).unwrap();
    s.execute("swatch.newGroup", &json!({"name": "New Pattern 1", "colors": ["#00ff00"]})).unwrap();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(s.execute("object.pattern.make", &json!({"ids": [r.0], "name": "Mine", "edit": false})).unwrap()["name"], "Mine 2");
    assert_eq!(s.execute("object.pattern.make", &json!({"ids": [r.0], "edit": false})).unwrap()["name"], "New Pattern 2");
    s.execute("object.pattern.edit", &json!({"name": "Mine 2"})).unwrap();
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({"name": "Mine"})).unwrap()["name"], "Mine 3");
}

#[test]
fn undo_make_pattern() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(doc(&s).pattern("P").is_none() && doc(&s).pattern_edit.is_none());
}

#[test]
fn hit_testing_in_edit_mode_only_reaches_tile_layer() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let other = rect(&mut s, 200.0, 200.0, 50.0, 50.0);
    sel(&mut s, &[r]);
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let d = doc(&s);
    let opt = vectorcraft_doc::hit::HitOptions::default();
    assert!(vectorcraft_doc::hit::hit_test(d, Point::new(220.0, 220.0), opt).is_none());
    let h = vectorcraft_doc::hit::hit_test(d, Point::new(5.0, 5.0), opt).unwrap();
    assert_ne!(h.leaf, r);
    let _ = other;
}

#[test]
fn save_load_roundtrip_keeps_patterns_and_repeats() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    let r = rect(&mut s, 300.0, 50.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.repeat.radial", &json!({"instances": 6})).unwrap();
    let bytes = vectorcraft_format::save(doc(&s), false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(back.patterns, doc(&s).patterns);
    assert_eq!(back.node(big).unwrap().appearance.fill_paint(), node(&s, big).appearance.fill_paint());
    assert!(back.layers[0].children().unwrap().iter().any(|n| matches!(n.kind, NodeKind::Repeat(_))));
}

#[test]
fn svg_export_writes_pattern_def() {
    let mut s = session();
    make_dots(&mut s);
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    let svg = vectorcraft_svg::export(doc(&s), &vectorcraft_svg::ExportOptions::default());
    assert!(svg.contains("<pattern id=\"pattern-1\""), "{svg}");
    assert!(svg.contains("patternUnits=\"userSpaceOnUse\""));
    assert!(svg.contains("width=\"20\" height=\"20\""));
    assert!(svg.contains("fill=\"url(#pattern-1)\"") || svg.contains("fill:url(#pattern-1)"), "{svg}");
    // The tile art is inside the pattern.
    let start = svg.find("<pattern").unwrap();
    let end = svg.find("</pattern>").unwrap();
    assert!(vectorcraft_testkit::svg_shapes(&svg[start..end]) > 0);
}

/// A pattern fill is written as a PDF tiling pattern, which PDF import reads back as a pattern
/// swatch: a rotated hatch over a long bar (#3849) stays one object with one pattern fill, in a few
/// kilobytes, instead of hundreds of tiles.
#[test]
fn pdf_export_writes_pattern_fills_as_tiling_patterns() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2812" height="300" viewBox="0 0 2812 300">
  <defs>
    <pattern id="hatch" patternUnits="userSpaceOnUse" width="24" height="24" patternTransform="rotate(45)">
      <rect width="12" height="24" fill="#EB003C"/>
      <rect x="12" width="12" height="24" fill="#FFFFFF"/>
    </pattern>
  </defs>
  <rect x="80" y="80" width="2650" height="140" fill="url(#hatch)" stroke="#EB003C" stroke-width="4"/>
</svg>"##;
    let d = vectorcraft_svg::import(svg).unwrap();
    let rep = vectorcraft_pdf::export_with_report(&d, &Default::default()).unwrap();
    assert!(rep.warnings.iter().all(|w| !w.contains("pattern")), "{:?}", rep.warnings);
    assert!(rep.bytes.len() < 8_000, "{} bytes", rep.bytes.len());
    let plain = vectorcraft_pdf::export(&d, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    assert!(String::from_utf8_lossy(&plain).contains("/PatternType 1"));
    let back = vectorcraft_pdf::import(&rep.bytes).unwrap();
    assert_eq!(back.patterns.len(), 1);
    assert_eq!(back.patterns[0].art.len(), 2, "the hatch's two stripes");
    let mut leaves = vec![];
    back.walk(|n| {
        if !n.is_container() {
            leaves.push(n.appearance.fill_paint());
        }
    });
    assert!(leaves.len() <= 2, "{leaves:?}");
    assert!(leaves.iter().any(|p| matches!(p, Paint::Pattern { pattern, .. } if *pattern == back.patterns[0].name)), "{leaves:?}");
}

/// A pattern fill nested more than four patterns deep is written as one color, and each export says so.
#[test]
fn exports_warn_of_patterns_nested_too_deep() {
    use std::sync::Arc;
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    use vectorcraft_doc::{Appearance, Document};
    let square = |paint: Paint| {
        Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mut d = Document::new(100.0, 100.0);
    d.patterns.push(PatternDef::new("P0", vec![Arc::new(square(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0))))]));
    for i in 1..=4 {
        d.patterns.push(PatternDef::new(&format!("P{i}"), vec![Arc::new(square(pattern_paint(&format!("P{}", i - 1))))]));
    }
    // P3 nests four patterns (P3 to P0); P4 one more, whose tiles are not written.
    for (top, too_deep) in [("P3", false), ("P4", true)] {
        let mut d = d.clone();
        let mut n = square(pattern_paint(top));
        n.id = d.alloc_id();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let pdf = vectorcraft_pdf::export_with_report(&d, &Default::default()).unwrap().warnings;
        let svg = vectorcraft_svg::export_with_report(&d, &Default::default()).1;
        for (format, warnings) in [("PDF", pdf), ("SVG", svg)] {
            let warned = warnings.iter().any(|w| w == "patterns nested more than 4 deep are written as one color");
            assert_eq!(warned, too_deep, "{format}, {top}: {warnings:?}");
        }
    }
}

#[test]
fn every_raster_export_says_when_a_pattern_holds_an_image_that_could_not_be_decoded() {
    // A PNG whose header reads but whose pixel data is cut short, made into a pattern and then
    // cleared from the page: only the pattern's tile draws it.
    let mut s = session();
    let placed = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 20, 20);
    sel(&mut s, &[placed]);
    s.execute("object.pattern.make", &json!({"name": "Cut", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    sel(&mut s, &[placed]);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(doc(&s).node(placed).is_none());
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Cut"})).unwrap();
    // The first export draws the pattern's tile, and the later ones draw it from the tile kept.
    for n in 0..3 {
        let r = s.execute("document.export", &json!({"format": "png", "background": "transparent"})).unwrap();
        let warnings = r["warnings"].as_array().cloned().unwrap_or_default();
        assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("couldn't be decoded"))), "export {n}: {r}");
    }
}

#[test]
fn a_raster_export_says_when_a_pattern_tile_draws_an_undecodable_image_from_its_kept_rasterize_image() {
    // A PNG whose pixel data is cut short, with Rasterize, a drop shadow and a blur: the shadow
    // draws the Rasterize image, and the blurred content draws the image kept from that draw.
    let mut s = session();
    let placed = place_undecodable_png(&mut s);
    for (effect, params) in [
        ("rasterize", json!({"background": "white"})),
        ("stylize.dropShadow", json!({"x": 2, "y": 2, "blur": 1})),
        ("blur.gaussian", json!({"radius": 4})),
    ] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [placed.0]})).unwrap();
    }
    sel(&mut s, &[placed]);
    s.execute("object.pattern.make", &json!({"name": "Cut", "width": 80, "height": 40})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    sel(&mut s, &[placed]);
    s.execute("edit.clear", &json!({})).unwrap();
    let big = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Cut"})).unwrap();
    let warns = |s: &mut Session| {
        let r = s.execute("document.export", &json!({"format": "png", "background": "transparent"})).unwrap();
        r["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("couldn't be decoded"))))
    };
    assert!(warns(&mut s), "the first export");
    // A new overlap draws a new tile of the same art, and the tile renderer draws its shadow and
    // its blurred content from the rasters it kept.
    s.execute("pattern.options", &json!({"name": "Cut", "overlap": {"h": "right"}})).unwrap();
    assert!(warns(&mut s), "the export after Pattern Options");
}

// ---------- repeat ----------

#[test]
fn radial_repeat_wraps_selection() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.radial", &json!({"instances": 8, "radius": 50})).unwrap();
    let n = node(&s, id_of(&v));
    let NodeKind::Repeat(spec) = &n.kind else { panic!("{:?}", n.kind) };
    assert_eq!(spec.source.len(), 1);
    let RepeatKind::Radial { instances, radius, center, .. } = spec.kind else { panic!() };
    assert_eq!((instances, radius), (8, 50.0));
    assert!(close(center, Point::new(200.0, 150.0)));
    assert_eq!(spec.transforms(None).len(), 8);
    assert_eq!(n.kind_label(), "Radial Repeat");
}

/// Repeat given `ids` that list an object and a group that holds it (directly, or inside another
/// group) repeats the outer group, which holds the object once, as it does with those objects
/// selected.
#[test]
fn repeat_of_an_object_and_a_group_that_holds_it_repeats_the_group() {
    let nested = || {
        let mut s = session();
        let (a, b) = (rect(&mut s, 195.0, 95.0, 10.0, 10.0), rect(&mut s, 215.0, 95.0, 10.0, 10.0));
        sel(&mut s, &[a, b]);
        let inner = id_of(&s.execute("object.group", &json!({})).unwrap());
        let c = rect(&mut s, 235.0, 95.0, 10.0, 10.0);
        sel(&mut s, &[inner, c]);
        let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
        s.execute("select.none", &json!({})).unwrap();
        (s, [a, inner, outer])
    };
    for (picks, group) in [(&[0, 1][..], 1), (&[1, 0, 2], 2)] {
        let (mut given, ids) = nested();
        let list: Vec<NodeId> = picks.iter().map(|i| ids[*i]).collect();
        let v = given.execute("object.repeat.radial", &json!({ "ids": list.iter().map(|i| i.0).collect::<Vec<_>>() })).unwrap();
        let NodeKind::Repeat(spec) = node(&given, id_of(&v)).kind else { panic!("{v}") };
        assert_eq!(spec.source.iter().map(|n| n.id).collect::<Vec<_>>(), [ids[group]]);
        let (mut selected, _) = nested();
        sel(&mut selected, &list);
        selected.execute("object.repeat.radial", &json!({})).unwrap();
        assert!(doc(&given).layers == doc(&selected).layers, "ids {list:?}");
    }
}

#[test]
fn radial_instance_transforms_rotate_around_center() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.radial", &json!({"instances": 4, "radius": 50})).unwrap();
    let NodeKind::Repeat(spec) = node(&s, id_of(&v)).kind else { panic!() };
    let t = spec.transforms(None);
    let c = Point::new(200.0, 100.0);
    assert!(close(t[0] * c, Point::new(200.0, 100.0)));
    assert!(close(t[1] * c, Point::new(250.0, 150.0)));
    assert!(close(t[2] * c, Point::new(200.0, 200.0)));
    assert!(close(t[3] * c, Point::new(150.0, 150.0)));
}

#[test]
fn expand_yields_n_copies() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.radial", &json!({"instances": 5})).unwrap();
    let id = id_of(&v);
    s.execute("object.repeat.expand", &json!({})).unwrap();
    let g = node(&s, id);
    assert!(matches!(g.kind, NodeKind::Group { .. }));
    assert_eq!(g.children().unwrap().len(), 5);
    // Every generated node has a real, unique id.
    let mut ids = vec![];
    g.walk(&mut |n| ids.push(n.id));
    assert!(ids.iter().all(|i| i.0 != 0));
    let mut u = ids.clone();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), ids.len());
}

/// #1756: Object → Expand turns radial, grid and mirror repeats into groups of their instances, in
/// one undo step, as Expand Repeat does.
#[test]
fn object_expand_expands_repeats() {
    for (cmd, opts) in [("object.repeat.radial", json!({"instances": 5})), ("object.repeat.grid", json!({})), ("object.repeat.mirror", json!({}))] {
        let mut s = session();
        let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        let id = id_of(&s.execute(cmd, &opts).unwrap());
        let NodeKind::Repeat(spec) = node(&s, id).kind else { panic!("{cmd}") };
        let n = spec.expand(None).len();
        assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(true), "{cmd}");
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
        let g = node(&s, id);
        assert!(matches!(g.kind, NodeKind::Group { .. }), "{cmd}");
        assert_eq!(g.children().unwrap().len(), n, "{cmd}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{cmd}");
        assert_eq!(s.doc().unwrap().selection.objects, vec![id], "{cmd}");
        // Nothing left to expand: the instances are plain rectangles.
        assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(false), "{cmd}");
    }
}

/// Expand reaches repeats inside a selected group, and with every option on also outlines the
/// instances' strokes.
#[test]
fn object_expand_expands_repeats_in_groups() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let rep = id_of(&s.execute("object.repeat.radial", &json!({"instances": 4})).unwrap());
    let other = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[rep, other]);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("object.expand", &json!({})).unwrap();
    let mut repeats = 0;
    for l in &doc(&s).layers {
        l.walk(&mut |c| repeats += usize::from(matches!(c.kind, NodeKind::Repeat(_))));
    }
    assert_eq!(repeats, 0);
    let g = node(&s, rep);
    assert_eq!(g.children().unwrap().len(), 4);
    assert!(g.children().unwrap().iter().all(|c| c.appearance.stroke_paint().is_none()));
}

#[test]
fn grid_repeat_and_options() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.grid", &json!({"hSpacing": 5, "vSpacing": 5})).unwrap();
    let id = id_of(&v);
    assert_eq!(node(&s, id).geometric_bounds(), Some(Rect::new(0.0, 0.0, 40.0, 40.0)));
    s.execute("object.repeat.options", &json!({"rows": 2, "cols": 4, "flipCols": true, "gridType": "brickByRow"})).unwrap();
    let NodeKind::Repeat(spec) = node(&s, id).kind else { panic!() };
    let RepeatKind::Grid { rows, cols, flip_cols, grid_type, .. } = spec.kind else { panic!() };
    assert_eq!((rows, cols, flip_cols), (2, 4, true));
    assert_eq!(grid_type, TileType::BrickByRow { offset: 0.5 });
    assert_eq!(spec.expand(None).len(), 8);
}

/// A `gridType` without a `brickOffset` leaves each selected brick grid its own offset, also when it changes between the
/// two brick types, and gives a plain grid an offset of 0.5. A `brickOffset` goes to every grid.
#[test]
fn a_grid_type_alone_keeps_each_brick_offset() {
    let mut s = session();
    let repeats = [None, Some(0.25), Some(0.75)].map(|offset| {
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        sel(&mut s, &[r]);
        let id = id_of(&s.execute("object.repeat.grid", &json!({})).unwrap());
        if let Some(offset) = offset {
            s.execute("object.repeat.options", &json!({"gridType": "brickByRow", "brickOffset": offset})).unwrap();
        }
        id
    });
    sel(&mut s, &repeats);
    let grid_types = |s: &Session| {
        repeats.map(|id| {
            let NodeKind::Repeat(spec) = node(s, id).kind else { panic!("not a repeat") };
            let RepeatKind::Grid { grid_type, .. } = spec.kind else { panic!("not a grid") };
            grid_type
        })
    };
    assert_eq!(grid_types(&s), [TileType::Grid, TileType::BrickByRow { offset: 0.25 }, TileType::BrickByRow { offset: 0.75 }]);
    s.execute("object.repeat.options", &json!({"gridType": "brickByRow"})).unwrap();
    assert_eq!(grid_types(&s), [0.5, 0.25, 0.75].map(|offset| TileType::BrickByRow { offset }));
    s.execute("object.repeat.options", &json!({"gridType": "brickByColumn"})).unwrap();
    assert_eq!(grid_types(&s), [0.5, 0.25, 0.75].map(|offset| TileType::BrickByColumn { offset }));
    s.execute("object.repeat.options", &json!({"gridType": "brickByColumn", "brickOffset": 0.1})).unwrap();
    assert_eq!(grid_types(&s), [TileType::BrickByColumn { offset: 0.1 }; 3]);
    // A hex or plain grid stores no offset, so a brick type after one starts at 0.5.
    s.execute("object.repeat.options", &json!({"gridType": "hexByRow"})).unwrap();
    s.execute("object.repeat.options", &json!({"gridType": "brickByRow"})).unwrap();
    assert_eq!(grid_types(&s), [TileType::BrickByRow { offset: 0.5 }; 3]);
}

#[test]
fn mirror_repeat_reflects() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.mirror", &json!({"offset": 5})).unwrap();
    let n = node(&s, id_of(&v));
    let b = n.geometric_bounds().unwrap();
    assert!((b.x1 - 30.0).abs() < 1e-9 && b.x0.abs() < 1e-9, "{b:?}");
    s.execute("object.repeat.options", &json!({"angle": 0})).unwrap();
    let b = node(&s, id_of(&v)).geometric_bounds().unwrap();
    assert!((b.width() - 10.0).abs() < 1e-9, "{b:?}");
}

#[test]
fn switching_repeat_kind_keeps_source() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.radial", &json!({})).unwrap();
    let id = id_of(&v);
    let v2 = s.execute("object.repeat.grid", &json!({})).unwrap();
    assert_eq!(id_of(&v2), id);
    let NodeKind::Repeat(spec) = node(&s, id).kind else { panic!() };
    assert!(matches!(spec.kind, RepeatKind::Grid { .. }));
    assert_eq!(spec.source[0].id, r);
}

#[test]
fn explicitly_nesting_repeats_keeps_each_repeat_live() {
    let mut s = session();
    let source = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[source]);
    let radial = id_of(&s.execute("object.repeat.radial", &json!({"instances": 3})).unwrap());
    let grid = id_of(&s.execute("object.repeat.grid", &json!({"nest": true, "rows": 2, "cols": 2})).unwrap());
    assert_ne!(grid, radial);
    let NodeKind::Repeat(spec) = node(&s, grid).kind else { panic!("the outer grid is live") };
    assert!(matches!(spec.kind, RepeatKind::Grid { .. }));
    assert_eq!(spec.source[0].id, radial);
    assert!(
        matches!(&spec.source[0].kind, NodeKind::Repeat(inner) if matches!(inner.kind, RepeatKind::Radial { instances: 3, .. }) && inner.source[0].id == source)
    );
    let mirrored = id_of(&s.execute("object.repeat.mirror", &json!({"nest": true})).unwrap());
    let NodeKind::Repeat(spec) = node(&s, mirrored).kind else { panic!("the outer mirror is live") };
    assert!(matches!(spec.kind, RepeatKind::Mirror { .. }));
    assert_eq!(spec.source[0].id, grid);
    assert!(s.execute("object.repeat.radial", &json!({"nest": "true"})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [grid]);
    assert!(matches!(node(&s, grid).kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Grid { .. })));
}

#[test]
fn release_restores_source() {
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let b = rect(&mut s, 20.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[a, b]);
    s.execute("object.repeat.mirror", &json!({})).unwrap();
    assert!(doc(&s).layers[0].children().unwrap().len() == 1);
    let v = s.execute("object.repeat.release", &json!({})).unwrap();
    assert_eq!(v["ids"], json!([a.0, b.0]));
    assert_eq!(node(&s, a).geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
    assert!(s.execute("object.repeat.release", &json!({})).is_err());
}

#[test]
fn repeat_moves_with_transform() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    let v = s.execute("object.repeat.radial", &json!({"instances": 4, "radius": 50})).unwrap();
    let id = id_of(&v);
    let before = node(&s, id).geometric_bounds().unwrap();
    s.execute("object.transform", &json!({"ids": [id.0], "matrix": [1, 0, 0, 1, 10, 20]})).unwrap();
    let after = node(&s, id).geometric_bounds().unwrap();
    assert!(after.x0 > before.x0 && after.y0 > before.y0, "{before:?} {after:?}");
}

#[test]
fn repeat_hit_test_uses_instances() {
    let mut s = session();
    let r = rect(&mut s, 195.0, 95.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    s.execute("object.repeat.radial", &json!({"instances": 4, "radius": 50})).unwrap();
    let d = doc(&s);
    let opt = vectorcraft_doc::hit::HitOptions::default();
    assert!(vectorcraft_doc::hit::hit_test(d, Point::new(250.0, 150.0), opt).is_some());
    // The empty centre of the ring is not the repeat.
    assert!(vectorcraft_doc::hit::hit_test(d, Point::new(200.0, 150.0), opt).is_none());
}

#[test]
fn repeat_commands_validate() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    sel(&mut s, &[r]);
    assert!(s.execute("object.repeat.radial", &json!({"instances": 0})).is_err());
    assert!(s.execute("object.repeat.options", &json!({"instances": 4})).is_err(), "no repeat selected");
    s.execute("select.none", &json!({})).ok();
    assert!(s.execute("object.pattern.make", &json!({})).is_err());
}

/// #1970: picking another pattern swatch keeps the transform the fill already had; a fill that was
/// a colour gets the pattern untransformed.
#[test]
fn picking_another_pattern_swatch_keeps_the_pattern_transform() {
    let mut s = session();
    make_dots(&mut s);
    let bars = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [bars.0], "color": "#0000ff"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [bars.0], "name": "Bars", "edit": false})).unwrap();
    let big = rect(&mut s, 20.0, 20.0, 200.0, 200.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "color": "#00ff00"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Bars"})).unwrap();
    let Paint::Pattern { xf, .. } = node(&s, big).appearance.fill_paint() else { panic!() };
    assert_eq!(xf.as_coeffs(), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.transform", &json!({"ids": [big.0], "matrix": [2, 0, 0, 2, 15, 10]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Bars"})).unwrap();
    let Paint::Pattern { pattern, xf } = node(&s, big).appearance.fill_paint() else { panic!() };
    assert_eq!(pattern, "Bars");
    assert_eq!(xf.as_coeffs(), [2.0, 0.0, 0.0, 2.0, 15.0, 10.0]);
    // The Appearance panel picks the swatch for one fill through `appearance.setItem`.
    let index = node(&s, big).appearance.items.iter().position(|it| matches!(it, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [big.0], "index": index, "swatch": "Dots"})).unwrap();
    let Paint::Pattern { pattern, xf } = node(&s, big).appearance.fill_paint() else { panic!() };
    assert_eq!(pattern, "Dots");
    assert_eq!(xf.as_coeffs(), [2.0, 0.0, 0.0, 2.0, 15.0, 10.0]);
}

/// A pattern swatch made from the current fill holds the pattern untransformed: a fill picked up
/// from art whose tiles were moved does not carry that placement to the art the swatch is applied
/// to, which keeps its own (#1970).
#[test]
fn a_pattern_swatch_made_from_a_transformed_fill_holds_the_pattern_untransformed() {
    let mut s = session();
    make_dots(&mut s);
    let src = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [src.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.transform", &json!({"ids": [src.0], "matrix": [2, 0, 0, 2, 15, 10]})).unwrap();
    sel(&mut s, &[]);
    s.execute("appearance.copyFrom", &json!({"source": src.0})).unwrap();
    let Paint::Pattern { xf, .. } = &s.paint.fill else { panic!("the picked-up pattern fill") };
    assert_eq!(xf.as_coeffs(), [2.0, 0.0, 0.0, 2.0, 15.0, 10.0], "the current fill has the tiles' placement");
    s.execute("swatch.new", &json!({"name": "Picked"})).unwrap();
    let Paint::Pattern { pattern, xf } = doc(&s).swatch("Picked").unwrap().paint.clone() else { panic!("a pattern swatch") };
    assert_eq!((pattern.as_str(), xf.as_coeffs()), ("Dots", [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    let dst = rect(&mut s, 300.0, 100.0, 50.0, 50.0);
    s.execute("paint.setFill", &json!({"ids": [dst.0], "color": "#00ff00"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [dst.0], "swatch": "Dots"})).unwrap();
    s.execute("pattern.transform", &json!({"ids": [dst.0], "matrix": [3, 0, 0, 3, 0, 0]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [dst.0], "swatch": "Picked"})).unwrap();
    let Paint::Pattern { xf, .. } = node(&s, dst).appearance.fill_paint() else { panic!("a pattern fill") };
    assert_eq!(xf.as_coeffs(), [3.0, 0.0, 0.0, 3.0, 0.0, 0.0], "the art keeps its own placement");
}

#[test]
fn inner_glow_on_a_pattern_fill_stays_inside_the_object_on_the_threaded_renderer() {
    // #2426: the glow's pixmap was drawn with the pattern's paint transform, so it landed
    // scaled at the top left instead of along the object's edges.
    let mut s = session();
    make_dots(&mut s);
    let bg = rect(&mut s, 0.0, 0.0, 400.0, 400.0);
    s.execute("paint.setFill", &json!({"ids": [bg.0], "color": "#223344"})).unwrap();
    let big = rect(&mut s, 100.0, 100.0, 150.0, 150.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    sel(&mut s, &[big]);
    s.execute("effect.apply", &json!({"effect": "stylize.innerGlow", "params": {"blur": 10}})).unwrap();
    let mut r = vectorcraft_render::Renderer::new();
    r.threads = 2;
    let view = Affine::scale(1.5) * Affine::translate((-20.0, -30.0));
    let out = r.render(&s.doc().unwrap().doc, 400, 400, view, &Default::default());
    let [red, ..] = out.pixel(110, 100);
    assert!(red < 0x30, "glow outside the object: red {red}");
    let [red, ..] = out.pixel(123, 200);
    assert!(red > 0x40, "no glow along the edge: red {red}");
}

fn mirror_axis(s: &Session) -> vectorcraft_tools::mirror::MirrorAxis {
    let st = s.active().unwrap();
    vectorcraft_tools::mirror::MirrorAxis::of(&st.doc, &st.selection, 1.0).unwrap()
}

/// A press on the mirror axis at `at`, as the canvas's selection widgets take it.
fn mirror_press(s: &mut Session, at: Point) -> vectorcraft_tools::mirror::MirrorDrag {
    s.with_tool_context(ViewInfo::default(), |cx| vectorcraft_tools::mirror::MirrorDrag::hit(cx, at, Mods::default())).expect("a press on the axis")
}

/// The mirror axis drag `d` moved to `to`, its actions applied as the canvas's selection widgets apply them.
fn mirror_drag(s: &mut Session, d: &mut vectorcraft_tools::mirror::MirrorDrag, to: Point, mods: Mods) {
    let acts = s.with_tool_context(ViewInfo::default(), |cx| d.drag(cx, to, mods));
    s.apply_actions(acts).unwrap();
}

#[test]
fn mirror_axis_drag_previews_once_and_undo_redo_preserve_source() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 60.0, 80.0);
    let id = id_of(&s.execute("object.repeat.mirror", &json!({})).unwrap());
    let before = node(&s, id);
    let axis = mirror_axis(&s);
    let h = crate::tests::history(&s);
    let mut d = mirror_press(&mut s, axis.center);
    for dx in [20.0, 30.0, 40.0] {
        mirror_drag(&mut s, &mut d, axis.center + craft_geom::Vec2::new(dx, 0.0), Mods::default());
        assert!(close(mirror_axis(&s).center, axis.center + craft_geom::Vec2::new(dx, 0.0)));
    }
    s.apply_actions(d.finish()).unwrap();
    assert_eq!(crate::tests::history(&s).0, h.0 + 1);
    let after = node(&s, id);
    let (NodeKind::Repeat(a), NodeKind::Repeat(b)) = (&before.kind, &after.kind) else { panic!() };
    assert_eq!(a.source, b.source, "moving the mirror axis leaves the source artwork in place");
    assert_ne!(a.transforms(None), b.transforms(None), "the reflected copy updates live");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(node(&s, id), after);
}

#[test]
fn mirror_axis_rotation_snaps_and_escape_restores_document_and_history() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 60.0, 80.0);
    let id = id_of(&s.execute("object.repeat.mirror", &json!({})).unwrap());
    let before = node(&s, id);
    let h = crate::tests::history(&s);
    let axis = mirror_axis(&s);
    let end = axis.ends[1];
    let destination = axis.center + craft_geom::Vec2::new(70.0, 60.0);
    let shift = Mods { shift: true, ..Default::default() };
    let mut d = mirror_press(&mut s, end);
    mirror_drag(&mut s, &mut d, destination, shift);
    assert!((mirror_axis(&s).angle - 45.0).abs() < 1e-6);
    assert_eq!(mirror_axis(&s).center, axis.center);
    s.apply_actions(d.cancel()).unwrap();
    assert_eq!(node(&s, id), before);
    assert_eq!(crate::tests::history(&s), h);
    // A click is not an edit, and a subsequent real drag still works after cancellation.
    let click = mirror_press(&mut s, end).finish();
    s.apply_actions(click).unwrap();
    assert_eq!(crate::tests::history(&s), h);
    let mut d = mirror_press(&mut s, end);
    mirror_drag(&mut s, &mut d, destination, shift);
    s.apply_actions(d.finish()).unwrap();
    assert!((mirror_axis(&s).angle - 45.0).abs() < 1e-6);
    assert_eq!(crate::tests::history(&s).0, h.0 + 1);
}

#[test]
fn mirror_axis_hidden_controls_and_other_repeat_kinds_do_not_capture_drags() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for command in ["object.repeat.mirror", "object.repeat.radial", "object.repeat.grid"] {
        let mut s = session();
        rect(&mut s, 100.0, 100.0, 60.0, 80.0);
        let id = id_of(&s.execute(command, &json!({})).unwrap());
        let before = node(&s, id);
        let st = s.active().unwrap();
        if command != "object.repeat.mirror" {
            assert!(vectorcraft_tools::mirror::MirrorAxis::of(&st.doc, &st.selection, 1.0).is_none());
        }
        let v = ViewInfo { show_bbox: false, ..Default::default() };
        s.select_tool("selection", v).unwrap();
        // Away from every instance: the hidden axis's top handle cannot edit the repeat.
        s.pointer(&PointerEvent::new(PointerKind::Down, 170.0, 76.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 80.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 80.0), v).unwrap();
        assert_eq!(node(&s, id), before);
    }
}

/// The document, its revision, the undo and redo stacks and the selection: what a refused call
/// must leave as it was.
fn untouched(s: &Session) -> (std::sync::Arc<vectorcraft_doc::Document>, u64, (usize, usize, bool), Vec<NodeId>) {
    let st = s.doc().unwrap();
    (st.doc.clone(), st.revision, crate::tests::history(s), st.selection.objects.to_vec())
}

/// Each call in `calls` is refused with the parameter error `want` and changes nothing.
fn refused(s: &mut Session, calls: Vec<(&str, Value, String)>) {
    let before = untouched(s);
    for (cmd, p, want) in calls {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}, want {want:?}");
        assert!(untouched(s) == before, "{cmd} {p}: nothing changes");
    }
}

fn number(k: &str, v: Value) -> String {
    format!("`{k}` must be a number, not {v}")
}

fn switch(k: &str) -> String {
    format!("`{k}` must be true or false")
}

fn string(k: &str) -> String {
    format!("`{k}` must be a string")
}

/// Radial, Grid, Mirror and Repeat Options refuse a param of the wrong type with an error naming
/// it, and change nothing; a distance given as text with a unit is refused like any other string.
/// Null counts as a param left out, which keeps its default.
#[test]
fn repeat_commands_refuse_a_param_of_the_wrong_type() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 60.0, 80.0);
    sel(&mut s, &[r]);
    refused(
        &mut s,
        vec![
            ("object.repeat.radial", json!({"instances": "8"}), number("instances", json!("8"))),
            ("object.repeat.radial", json!({"radius": true}), number("radius", json!(true))),
            ("object.repeat.radial", json!({"radius": "5 mm"}), number("radius", json!("5 mm"))),
            ("object.repeat.radial", json!({"radius": -5}), "`radius` must be a number not below 0".into()),
            ("object.repeat.grid", json!({"hSpacing": "5 mm"}), number("hSpacing", json!("5 mm"))),
            ("object.repeat.grid", json!({"vSpacing": [1]}), number("vSpacing", json!([1]))),
            ("object.repeat.grid", json!({"rows": "3"}), number("rows", json!("3"))),
            ("object.repeat.grid", json!({"cols": false}), number("cols", json!(false))),
            ("object.repeat.grid", json!({"rows": 2.5, "cols": 4}), "`rows` must be a whole number from 1 to 500, not 2.5".into()),
            ("object.repeat.grid", json!({"rows": -1}), "`rows` must be from 1 to 500, not -1".into()),
            ("object.repeat.mirror", json!({"angle": "45"}), number("angle", json!("45"))),
            ("object.repeat.mirror", json!({"offset": {}}), number("offset", json!({}))),
        ],
    );
    // A null param is refused and makes no repeat.
    for (cmd, null) in [
        ("object.repeat.radial", json!({"instances": null})),
        ("object.repeat.grid", json!({"hSpacing": null})),
        ("object.repeat.mirror", json!({"angle": null})),
    ] {
        let mut t = session();
        let r = rect(&mut t, 100.0, 100.0, 60.0, 80.0);
        sel(&mut t, &[r]);
        let before = doc(&t).clone();
        assert!(t.execute(cmd, &null).is_err(), "{cmd} {null}");
        assert_eq!(*doc(&t), before, "{cmd} {null}");
    }
    // A grid's rows and cols are whole numbers.
    let id = id_of(&s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 4})).unwrap());
    assert!(matches!(node(&s, id).kind, NodeKind::Repeat(ref r) if matches!(r.kind, RepeatKind::Grid { rows: 2, cols: 4, .. })));
    // `brickOffset` alone sets the offset of a brick grid, and leaves a plain grid as it is.
    let grid_type = |s: &Session| match node(s, id).kind {
        NodeKind::Repeat(r) => match r.kind {
            RepeatKind::Grid { grid_type, .. } => grid_type,
            other => panic!("not a grid: {other:?}"),
        },
        other => panic!("not a repeat: {other:?}"),
    };
    s.execute("object.repeat.options", &json!({"brickOffset": 0.25})).unwrap();
    assert_eq!(grid_type(&s), TileType::Grid);
    s.execute("object.repeat.options", &json!({"gridType": "brickByRow"})).unwrap();
    s.execute("object.repeat.options", &json!({"brickOffset": 0.25})).unwrap();
    assert_eq!(grid_type(&s), TileType::BrickByRow { offset: 0.25 });

    // Repeat Options checks every param, whichever kind the selected repeat is.
    s.execute("object.repeat.radial", &json!({"instances": 4, "radius": 50})).unwrap();
    let kind = |s: &Session| match node(s, id).kind {
        NodeKind::Repeat(r) => r.kind,
        other => panic!("not a repeat: {other:?}"),
    };
    let radial = kind(&s);
    refused(
        &mut s,
        vec![
            ("object.repeat.options", json!({"instances": "4"}), number("instances", json!("4"))),
            ("object.repeat.options", json!({"radius": "50 pt"}), number("radius", json!("50 pt"))),
            ("object.repeat.options", json!({"startAngle": true}), number("startAngle", json!(true))),
            ("object.repeat.options", json!({"endAngle": "x"}), number("endAngle", json!("x"))),
            ("object.repeat.options", json!({"hSpacing": "1"}), number("hSpacing", json!("1"))),
            ("object.repeat.options", json!({"vSpacing": [1]}), number("vSpacing", json!([1]))),
            ("object.repeat.options", json!({"rows": "2"}), number("rows", json!("2"))),
            ("object.repeat.options", json!({"cols": [2]}), number("cols", json!([2]))),
            ("object.repeat.options", json!({"brickOffset": "0.5"}), number("brickOffset", json!("0.5"))),
            ("object.repeat.options", json!({"angle": "10"}), number("angle", json!("10"))),
            ("object.repeat.options", json!({"reverseOverlap": "true"}), switch("reverseOverlap")),
            ("object.repeat.options", json!({"flipRows": 1}), switch("flipRows")),
            ("object.repeat.options", json!({"flipCols": "no"}), switch("flipCols")),
            ("object.repeat.options", json!({"gridType": 3}), string("gridType")),
            ("object.repeat.options", json!({"center": [1]}), "center must be [x, y] with finite coordinates".into()),
            ("object.repeat.options", json!({"center": "0, 0"}), "center must be [x, y] with finite coordinates".into()),
        ],
    );
    refused(
        &mut s,
        vec![
            ("object.repeat.options", json!({"instances": null}), number("instances", json!(null))),
            ("object.repeat.options", json!({"reverseOverlap": null}), switch("reverseOverlap")),
        ],
    );
    s.execute("object.repeat.options", &json!({})).unwrap();
    assert_eq!(kind(&s), radial, "params left out keep the options");
    s.execute("object.repeat.options", &json!({"instances": 6, "reverseOverlap": true, "center": [10, 20]})).unwrap();
    assert!(matches!(kind(&s), RepeatKind::Radial { instances: 6, reverse_overlap: true, .. }));
}

/// Make, Edit Pattern, Save a Copy, Pattern Options and Delete Pattern refuse a param of the wrong
/// type (and Pattern Options an `overlap` side it doesn't know) with an error naming it, and change
/// nothing. A null is refused too; a param left out keeps its default.
#[test]
fn pattern_commands_refuse_a_param_of_the_wrong_type() {
    let mut s = session();
    let r = make_dots(&mut s);
    sel(&mut s, &[r]);
    let options = |p: Value| {
        let mut p = p;
        p["name"] = json!("Dots");
        p
    };
    refused(
        &mut s,
        vec![
            ("object.pattern.make", json!({"name": 5}), string("name")),
            ("object.pattern.make", json!({"tileType": 2}), string("tileType")),
            ("object.pattern.make", json!({"brickOffset": "0.5"}), number("brickOffset", json!("0.5"))),
            ("object.pattern.make", json!({"width": "20"}), number("width", json!("20"))),
            ("object.pattern.make", json!({"height": true}), number("height", json!(true))),
            ("object.pattern.make", json!({"edit": "false"}), switch("edit")),
            ("object.pattern.edit", json!({"name": 5}), string("name")),
            ("pattern.options", json!({"name": ["Dots"]}), string("name")),
            ("pattern.options", options(json!({"newName": 5})), string("newName")),
            ("pattern.options", options(json!({"tileType": []})), string("tileType")),
            ("pattern.options", options(json!({"width": "20"})), number("width", json!("20"))),
            ("pattern.options", options(json!({"hSpacing": "1"})), number("hSpacing", json!("1"))),
            ("pattern.options", options(json!({"vSpacing": true})), number("vSpacing", json!(true))),
            ("pattern.options", options(json!({"copies": "5"})), number("copies", json!("5"))),
            ("pattern.options", options(json!({"dimCopies": "50"})), number("dimCopies", json!("50"))),
            ("pattern.options", options(json!({"sizeTileToArt": "true"})), switch("sizeTileToArt")),
            ("pattern.options", options(json!({"moveTileWithArt": "yes"})), switch("moveTileWithArt")),
            ("pattern.options", options(json!({"showTileEdge": 1})), switch("showTileEdge")),
            ("pattern.options", options(json!({"showSwatchBounds": "no"})), switch("showSwatchBounds")),
            ("pattern.options", options(json!({"overlap": "right"})), "`overlap` must be an object, not \"right\"".into()),
            ("pattern.options", options(json!({"overlap": {"h": "center"}})), "`overlap.h` must be one of left, right".into()),
            ("pattern.options", options(json!({"overlap": {"v": 1}})), "`overlap.v` must be one of top, bottom".into()),
            ("pattern.delete", json!({"name": 5}), string("name")),
        ],
    );
    // A null param is refused; params left out keep the defaults: a new pattern named
    // "New Pattern 1", a grid tile the size of the art, edited.
    assert!(s.execute("object.pattern.make", &json!({"brickOffset": null})).is_err());
    let made = s.execute("object.pattern.make", &json!({})).unwrap();
    assert_eq!(made["name"], "New Pattern 1");
    let def = doc(&s).pattern("New Pattern 1").unwrap().clone();
    assert_eq!(def.tile_type, TileType::Grid);
    assert!((def.tile.width() - 10.0).abs() < 1e-6, "{:?}", def.tile);
    assert_eq!(doc(&s).pattern_edit.as_ref().map(|e| e.pattern.as_str()), Some("New Pattern 1"));
    // In editing mode: Save a Copy refuses a name that isn't a string, Pattern Options refuses a
    // null one, and Pattern Options with its params left out keeps the edited pattern's options.
    refused(
        &mut s,
        vec![("object.pattern.saveCopy", json!({"name": 5}), string("name")), ("pattern.options", json!({"name": null}), string("name"))],
    );
    s.execute("pattern.options", &json!({})).unwrap();
    assert!(doc(&s).pattern("New Pattern 1").unwrap() == &def);
    s.execute("pattern.options", &json!({"overlap": {"h": "right"}})).unwrap();
    assert!(doc(&s).pattern("New Pattern 1").unwrap().overlap.right_in_front);
    assert!(s.execute("object.pattern.saveCopy", &json!({"name": null})).is_err(), "a null name is refused");
    assert_eq!(s.execute("object.pattern.saveCopy", &json!({})).unwrap()["name"], "New Pattern 1 copy");
    s.execute("object.pattern.done", &json!({})).unwrap();
    assert!(s.execute("pattern.delete", &json!({"name": null})).is_err(), "no name given");
}
