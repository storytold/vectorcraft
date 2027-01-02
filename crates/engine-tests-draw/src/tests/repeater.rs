//! The Repeater (Object › Repeat › Repeater, the Repeater panel and tool), driven through
//! `Session::execute`.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, RepeatKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use super::clip::{assert_outputs_agree, id_of, opaque, render, select};
use crate::*;

mod hex_grid;
mod last_settings;
mod plugin_boundary;
mod resize_option;
mod template_recursion;

include!("../../../engine/src/tests/support/repeater.rs");

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn make_puts_the_shapes_then_the_largest_object_as_the_boundary() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let before = undo_steps(&s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    assert_eq!(undo_steps(&s), before + 1);
    let d = &s.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
    assert!(matches!(spec.kind, RepeatKind::Repeater(_)));
    assert_eq!(spec.source.iter().map(|n| n.id).collect::<Vec<_>>(), [square, boundary]);
    let i = info(&mut s);
    assert_eq!((i["extentW"].clone(), i["spaceX"].clone(), i["clipped"].clone()), (json!(10.0), json!(2.5), json!(true)));
    assert!(i["copies"].as_u64().unwrap() > 1);
    assert_eq!(i["boundary"], json!(boundary.0));
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(r).is_none() && d.node(boundary).is_some() && d.node(square).is_some(), "one step undoes the make");
}

#[test]
fn make_takes_its_options_and_a_named_boundary() {
    let mut s = session();
    let (_, square) = shapes(&mut s);
    // The smaller object named as the boundary: the larger one is repeated in it.
    s.execute("object.repeater.make", &json!({"boundary": square.0, "extentW": 20, "shiftX": 50, "flipRowsVertical": true})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["extentW"].clone(), i["shiftX"].clone(), i["flipRowsVertical"].clone()), (json!(20.0), json!(50.0), json!(true)));
    assert_eq!(i["boundary"], json!(square.0));
}

#[test]
fn make_refuses_to_wrap_past_the_depth_limit() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = rect(&mut s, 0.0, 0.0, 20.0, 10.0);
    select(&mut s, &[boundary, source]);
    let stopped = (0..=vectorcraft_doc::MAX_DEPTH).find_map(|_| s.execute("object.group", &json!({})).err());
    let err = stopped.expect("grouping stops at the depth limit");
    assert!(err.to_string().contains(TOO_DEEP), "{err}");

    select(&mut s, &[boundary, source]);
    let before = s.doc().unwrap().doc.clone();
    assert_eq!(cmd::can_make_repeater(&s).unwrap_err(), TOO_DEEP);
    let err = s.execute("object.repeater.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains(TOO_DEEP), "{err}");
    assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the document is unchanged");
}

#[test]
fn make_refuses_when_symbol_writeback_would_exceed_the_drawn_depth_limit() {
    use std::sync::Arc;
    use vectorcraft_doc::Symbol;
    use vectorcraft_doc::depth::{DrawnHeights, MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        let mut s = session();
        shapes(&mut s);
        let symbol = "Tile";
        let instance = id_of(&s.execute("symbol.new", &json!({"name": symbol})).unwrap());
        let outer = s
            .edit("Nest symbol instances", |d, sel| {
                let mut art = d.remove(instance)?;
                for i in 0..MAX_DRAWN_DEPTH - 4 {
                    let name = format!("Parent {i}");
                    d.symbols.push(Symbol { name: name.clone(), dynamic: false, art });
                    art = Arc::new(vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Default::default() }));
                }
                let id = d.insert(d.default_layer(), usize::MAX, Arc::unwrap_or_clone(art))?;
                sel.set([id]);
                Ok(id)
            })
            .unwrap();
        let editing = s.execute("symbol.edit", &json!({"name": symbol})).unwrap();
        let layer = NodeId(editing["layer"].as_u64().unwrap());
        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let editor = before.symbol_edit.as_ref().unwrap();
        assert_eq!(editor.layer, layer);
        assert_eq!(editor.symbol, symbol);
        assert!(editor.group, "the symbol keeps its group when the editing layer changes");
        let parts = before.node(layer).unwrap().children().unwrap();
        assert_eq!(parts.len(), 2, "the editing layer holds the boundary and source");
        assert!(parts.iter().all(|part| matches!(part.kind, NodeKind::Path { .. })));
        assert_eq!(st.selection.objects.len(), parts.len());
        assert!(parts.iter().all(|part| st.selection.objects.contains(&part.id)), "both editing shapes are selected");
        assert!(!before.too_deep(None), "the document starts within the depth limit");
        let outer_depth = before.ancestry(outer).unwrap().len();
        assert_eq!(DrawnHeights::of(&before).deepest(before.node(outer).unwrap(), outer_depth), MAX_DRAWN_DEPTH);

        assert_eq!(cmd::can_make_repeater(&s).unwrap_err(), TOO_DEEP);
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the eligibility check leaves the document unchanged");
        let err = s.execute("object.repeater.make", &json!({})).unwrap_err();
        assert!(matches!(err, EngineError::Other(reason) if reason == TOO_DEEP));
        assert!(Arc::ptr_eq(&before, &s.doc().unwrap().doc), "the document is unchanged");
    });
}

#[test]
fn make_gives_a_small_source_a_cell_of_its_proportions() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let small = rect(&mut s, 0.0, 0.0, 0.25, 0.5);
    select(&mut s, &[boundary, small]);
    s.execute("object.repeater.make", &json!({"extentW": 4})).unwrap();
    let i = info(&mut s);
    // The source is scaled up to 0.5 by 1 pt; the gaps stay a quarter of that cell.
    assert_eq!(
        (i["extentW"].clone(), i["extentH"].clone(), i["spaceX"].clone(), i["spaceY"].clone()),
        (json!(4.0), json!(1.0), json!(0.125), json!(0.25))
    );
}

#[test]
fn make_enlarges_a_default_grid_that_would_reach_the_copy_limit() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = rect(&mut s, 0.0, 0.0, 0.02, 1.0);
    select(&mut s, &[boundary, source]);
    let before = undo_steps(&s);

    s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    let grid = info(&mut s);
    assert_eq!((grid["extentW"].as_f64(), grid["extentH"].as_f64()), (Some(1.0), Some(1.0)));
    assert_eq!((grid["spaceX"].as_f64(), grid["spaceY"].as_f64()), (Some(0.25), Some(0.25)));
    let copies = grid["copies"].as_u64().unwrap() as usize;
    assert!((1..vectorcraft_doc::repeater::MAX_REPEATER_CELLS).contains(&copies));

    s.execute("edit.undo", &json!({})).unwrap();
    let saved = json!({"clipped": false, "spaceX": null});
    assert!(s.execute("object.repeater.make", &saved).is_err());
    assert_eq!(undo_steps(&s), before);
    s.replay("object.repeater.make", &saved).unwrap();
    let replayed = info(&mut s);
    for key in ["extentW", "extentH", "spaceX", "spaceY", "copies"] {
        assert_eq!(replayed[key], grid[key], "saved spacing: {key}");
    }

    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.repeater.make", &json!({"clipped": false, "spaceX": 0})).unwrap();
    let grid = info(&mut s);
    assert_eq!((grid["extentW"].as_f64(), grid["spaceX"].as_f64()), (Some(0.02), Some(0.0)));
    assert_eq!(grid["copies"].as_u64(), Some(vectorcraft_doc::repeater::MAX_REPEATER_CELLS as u64));
}

#[test]
fn make_refuses_what_it_cannot_build() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let err = |s: &mut Session, p: Value| s.execute("object.repeater.make", &p).unwrap_err().to_string();
    assert!(err(&mut s, json!({"extentW": 0})).contains("extentW"));
    assert!(err(&mut s, json!({"content": 2000})).contains("content"));
    for shift in [-1001, 1001] {
        assert!(err(&mut s, json!({"shiftX": shift})).contains("shiftX"));
        assert!(err(&mut s, json!({"shiftY": shift})).contains("shiftY"));
    }
    assert!(err(&mut s, json!({"spaceX": -10})).contains("spaceX"));
    assert!(err(&mut s, json!({"angle": "45"})).contains("angle"));
    assert!(err(&mut s, json!({"clipped": 1})).contains("clipped"));
    assert!(err(&mut s, json!({"boundary": 999})).contains("not one of the objects"));
    select(&mut s, &[square]);
    assert!(err(&mut s, json!({})).contains("two or more"));
    // A group is not a boundary.
    select(&mut s, &[boundary]);
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    select(&mut s, &[group, square]);
    assert!(err(&mut s, json!({"boundary": group.0})).contains(cmd::REPEATER_BOUNDARY_KINDS));
    let mut repeats = 0;
    for l in &s.doc().unwrap().doc.layers {
        l.walk(&mut |n| repeats += usize::from(matches!(n.kind, NodeKind::Repeat(_))));
    }
    assert_eq!(repeats, 0, "nothing was made");
}

#[test]
fn options_change_the_layout_as_one_step_and_nothing_changed_is_no_step() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let copies = info(&mut s)["copies"].as_u64().unwrap();
    let before = undo_steps(&s);
    let v = s.execute("object.repeater.options", &json!({"spaceX": 22.5, "spaceY": 22.5})).unwrap();
    assert_eq!(v["changed"], 1);
    assert_eq!(undo_steps(&s), before + 1);
    assert!(info(&mut s)["copies"].as_u64().unwrap() < copies, "wider gaps, fewer copies");
    let v = s.execute("object.repeater.options", &json!({"spaceX": 22.5})).unwrap();
    assert_eq!(v["changed"], 0);
    assert_eq!(undo_steps(&s), before + 1, "no change, no step");
    // A bad value changes nothing.
    assert!(s.execute("object.repeater.options", &json!({"extentH": -1})).is_err());
    assert_eq!(info(&mut s)["extentH"], json!(10.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["copies"].as_u64().unwrap(), copies);
}

#[test]
fn copy_rotation_turns_the_copies_as_one_step_and_refuses_more_than_a_turn() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["copyRotation"], json!(0.0), "off by default");
    let copies = info(&mut s)["copies"].clone();
    let before = undo_steps(&s);
    let doc = s.doc().unwrap().doc.clone();
    for bad in [json!(361), json!(-360.5), json!("30")] {
        assert!(s.execute("object.repeater.options", &json!({"copyRotation": bad})).unwrap_err().to_string().contains("copyRotation"), "{bad}");
    }
    assert_eq!(s.doc().unwrap().doc, doc, "a refused value changes nothing");
    assert_eq!(undo_steps(&s), before, "a refused value records no step");
    let v = s.execute("object.repeater.options", &json!({"copyRotation": 45})).unwrap();
    assert_eq!(v["changed"], 1);
    assert_eq!(undo_steps(&s), before + 1);
    let i = info(&mut s);
    assert_eq!((i["copyRotation"].clone(), i["copies"].clone()), (json!(45.0), copies), "the option is set and the copy count stays the same");
    assert_eq!(s.execute("object.repeater.options", &json!({"copyRotation": 45})).unwrap()["changed"], 0);
    assert_eq!(undo_steps(&s), before + 1, "no change, no step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["copyRotation"], json!(0.0));
    let (b, sq) = (rect(&mut s, 0.0, 0.0, 100.0, 100.0), rect(&mut s, 0.0, 0.0, 10.0, 10.0));
    select(&mut s, &[b, sq]);
    let doc = s.doc().unwrap().doc.clone();
    let before = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"copyRotation": 400})).unwrap_err().to_string().contains("copyRotation"));
    assert_eq!(s.doc().unwrap().doc, doc, "a refused make changes nothing");
    assert_eq!(undo_steps(&s), before, "a refused make records no step");
    s.execute("object.repeater.make", &json!({"copyRotation": 15})).unwrap();
    assert_eq!(info(&mut s)["copyRotation"], json!(15.0));
}

#[test]
fn options_name_only_repeaters() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    let e = s.execute("object.repeater.options", &json!({"ids": [boundary.0], "spaceX": 1})).unwrap_err().to_string();
    assert!(e.contains("not a Repeater"), "{e}");
    select(&mut s, &[boundary]);
    assert!(s.execute("object.repeater.options", &json!({"spaceX": 1})).unwrap_err().to_string().contains("select a Repeater"));
}

#[test]
fn locked_artwork_is_neither_wrapped_nor_edited_by_explicit_ids() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("object.lock", &json!({"ids": [boundary.0]})).unwrap();
    let before = undo_steps(&s);
    let e = s.execute("object.repeater.make", &json!({"ids": [boundary.0, square.0]})).unwrap_err().to_string();
    assert!(e.contains("editable"), "{e}");
    assert_eq!(undo_steps(&s), before);
    assert!(s.doc().unwrap().doc.parent_of(boundary).is_some_and(|p| s.doc().unwrap().doc.node(p).is_some_and(|n| n.is_layer())));

    s.execute("object.unlockAll", &json!({})).unwrap();
    let locked = id_of(&s.execute("object.repeater.make", &json!({"ids": [boundary.0, square.0]})).unwrap());
    let (b2, sq2) = (rect(&mut s, 0.0, 0.0, 100.0, 100.0), rect(&mut s, 0.0, 0.0, 10.0, 10.0));
    let open = id_of(&s.execute("object.repeater.make", &json!({"ids": [b2.0, sq2.0]})).unwrap());
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    let before = undo_steps(&s);
    let e = s.execute("object.repeater.options", &json!({"ids": [open.0, locked.0], "spaceX": 7})).unwrap_err().to_string();
    assert!(e.contains("editable"), "{e}");
    assert_eq!(undo_steps(&s), before, "a mixed batch changes nothing");
    let space = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Repeat(spec) => match &spec.kind {
            RepeatKind::Repeater(g) => g.space_x,
            _ => panic!("a Repeater"),
        },
        _ => panic!("a Repeat"),
    };
    assert_eq!((space(&s, open), space(&s, locked)), (2.5, 2.5));
    assert_eq!(s.execute("object.repeater.options", &json!({"ids": [open.0], "spaceX": 7})).unwrap()["changed"], 1);
}

#[test]
fn backdrop_options_change_the_layout_as_one_undo_step() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let transforms = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        spec.transforms(Some(d))
    };
    let original = transforms(&s);
    assert!(!original.is_empty());
    let before = undo_steps(&s);
    let changes = json!({"scaling": "backdropContent", "scaleMin": 50, "scaleMax": 50});
    assert_eq!(s.execute("object.repeater.options", &changes).unwrap()["changed"], 1);
    assert_eq!(info(&mut s)["scaling"], "backdropContent");
    let scaled = transforms(&s);
    assert_eq!(scaled.len(), original.len());
    assert!(original.iter().zip(scaled).all(|(a, b)| (a.determinant() / 4.0 - b.determinant()).abs() < 1e-10));
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(transforms(&s), original);
}

#[test]
fn backdrop_gradient_controls_copy_size_rotation_and_paint_after_reopen() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let gradient = json!({
        "kind": "linear", "start": [50, 0], "end": [50, 100],
        "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]
    });
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "gradient": gradient})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    let r = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({
                "scaling": "backdropContent", "scaleMin": 0, "scaleMax": 100,
                "rotateByTone": true, "toneRotation": 90, "colorizer": "backdropContent"
            }),
        )
        .unwrap(),
    );
    assert_eq!(info(&mut s)["scaleMin"], json!(0.0));
    let verify = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        let transforms = spec.transforms(Some(d));
        let source_center = craft_geom::Point::new(5.0, 5.0);
        let at = |y: f64| {
            let p = craft_geom::Point::new(50.0, y);
            transforms.iter().find(|a| (**a * source_center - p).hypot() < 1e-6).copied().unwrap()
        };
        let lighter = at(12.5);
        let darker = at(87.5);
        assert!(lighter.determinant() < 0.1 && darker.determinant() > 0.6);
        let drop_axis = |a: Affine| (a * craft_geom::Point::new(1.0, 0.0) - a * craft_geom::Point::ZERO).y;
        assert!(drop_axis(darker) > 3.0 * drop_axis(lighter), "the darker copy turns further");
        let frame = render(s);
        let bright_copy = frame.pixel(50, 12);
        let dark_copy = frame.pixel(50, 87);
        assert!(bright_copy[3] > 128 && dark_copy[3] > 128);
        assert!(bright_copy[0] > 200 && dark_copy[0] < 70);
    };
    verify(&s);
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "backdrop.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    verify(&opened);

    let before = undo_steps(&s);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#000000"})).unwrap();
    let darkened = render(&s).pixel(50, 12);
    assert!(darkened[0] < 70 && darkened[3] > 128, "a boundary edit updates the Repeater");
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    verify(&s);
}

#[test]
fn backdrop_recolors_symbol_copies_when_the_boundarys_pattern_changes() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    select(&mut s, &[square]);
    let symbol = id_of(&s.execute("symbol.new", &json!({"name": "Square"})).unwrap());
    let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
    let setup = |s: &mut Session, color: &str| {
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
    };
    setup(&mut s, "#ff0000");
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
    select(&mut s, &[boundary, symbol]);
    s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap();
    let pixel = render(&s).pixel(50, 50);
    assert!(pixel[0] > 220 && pixel[2] < 50 && pixel[3] > 235, "the symbol takes the original backdrop color: {pixel:?}");

    setup(&mut s, "#0000ff");
    s.execute("object.pattern.replaceArt", &json!({"ids": [tile.0], "name": "Backdrop"})).unwrap();
    let pixel = render(&s).pixel(50, 50);
    assert!(pixel[0] < 50 && pixel[2] > 220 && pixel[3] > 235, "definition edits invalidate the backdrop sample: {pixel:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let pixel = render(&s).pixel(50, 50);
    assert!(pixel[0] > 220 && pixel[2] < 50 && pixel[3] > 235, "undo restores the old definition and color: {pixel:?}");
}

/// A pattern in the boundary of a Repeater in symbol Badge changes the size of the copies, and with it the size
/// of Badge. A connector in symbol Hub that is attached to an instance of Badge goes to its port.
#[test]
fn new_backdrop_samples_in_a_symbol_route_the_connectors_to_it_in_stored_art() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    // The first row and column of copies are centered on the edge of the boundary. A black stroke there would
    // keep them at full size, and with them the size of Badge.
    s.execute("paint.setStroke", &json!({"ids": [boundary.0, square.0], "none": true})).unwrap();
    let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
    s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#ffffff"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
    select(&mut s, &[boundary, square]);
    let options = json!({"scaling": "backdropContent", "scaleMin": 20, "scaleMax": 100, "clipped": false, "spaceX": 2.5, "spaceY": 2.5});
    let repeater = id_of(&s.execute("object.repeater.make", &options).unwrap());
    let badge = id_of(&s.execute("symbol.new", &json!({"name": "Badge", "ids": [repeater.0]})).unwrap());
    let end = json!({"object": badge.0, "port": "right"});
    let wire = id_of(&s.execute("connector.create", &json!({"start": [200, 50], "end": end})).unwrap());
    s.execute("symbol.new", &json!({"name": "Hub", "ids": [badge.0, wire.0]})).unwrap();
    // Where the connector in Hub ends, at the port of the instance of Badge.
    let end = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let hub = &d.symbol("Hub").unwrap().art;
        let wire = hub.children().unwrap().iter().find(|n| n.extras().connector.is_some()).unwrap();
        let bound = wire.extras().connector.unwrap().end.unwrap();
        let target = hub.children().unwrap().iter().find(|n| n.id == bound.object).unwrap();
        let (port, _) = bound.resolve_on(target, &d.symbol_boxes()).unwrap();
        let end = wire.path_data().unwrap().subpaths[0].anchors.last().unwrap().p;
        assert!(end.distance(port) < 1e-6, "the connector ends at {end:?}, not at the port {port:?}");
        end
    };
    let was = end(&s);
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#000000"})).unwrap();
    let steps = undo_steps(&s);
    s.execute("object.pattern.replaceArt", &json!({"ids": [tile.0], "name": "Backdrop"})).unwrap();
    let now = end(&s);
    // The copies in the last column have their centers at 87.5, so they reach 88.5 at a fifth of their size and
    // 92.5 at full size. Hub was 201 wide, from -1 to 200, and its art has that width in 20 units.
    let moved = craft_geom::Vec2::new(4.0 * 20.0 / 201.0, 0.0);
    assert!((now - was - moved).hypot() < 1e-6, "larger copies move the port: {was:?} to {now:?}");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(end(&s), was);
}

/// A pattern in the boundary of a Repeater in symbol Badge changes the size of Badge. The label of a connector
/// attached to an instance of Badge is at its place on the new route, on the layers and, while symbol Hub is
/// edited with the connector in it, in the art of Hub too.
#[test]
fn a_label_follows_its_connector_to_a_symbol_that_new_backdrop_samples_resize() {
    for in_symbol in [false, true] {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        s.execute("paint.setStroke", &json!({"ids": [boundary.0, square.0], "none": true})).unwrap();
        let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
        s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#ffffff"})).unwrap();
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
        select(&mut s, &[boundary, square]);
        let options = json!({"scaling": "backdropContent", "scaleMin": 20, "scaleMax": 100, "clipped": false, "spaceX": 2.5, "spaceY": 2.5});
        let repeater = id_of(&s.execute("object.repeater.make", &options).unwrap());
        let badge = id_of(&s.execute("symbol.new", &json!({"name": "Badge", "ids": [repeater.0]})).unwrap());
        let end = json!({"object": badge.0, "port": "right"});
        let wire = id_of(&s.execute("connector.create", &json!({"start": [200, 50], "end": end})).unwrap());
        let label = id_of(&s.execute("connector.label", &json!({"id": wire.0, "text": "yes"})).unwrap());
        if in_symbol {
            let hub = id_of(&s.execute("symbol.new", &json!({"name": "Hub", "ids": [badge.0, wire.0, label.0]})).unwrap());
            s.execute("symbol.edit", &json!({"id": hub.0})).unwrap();
        }
        // In `art`, where the connector ends and how far its label is from its place on the route.
        fn read(art: &vectorcraft_doc::Node) -> (craft_geom::Point, f64) {
            let (mut route, mut off) = (None, None);
            art.walk(&mut |n| {
                if n.extras().connector.is_some() {
                    route = n.path_data().cloned();
                }
            });
            let route = route.unwrap();
            art.walk(&mut |n| {
                if let Some(label) = n.extras().connector_label {
                    off = Some(label.center(&route).distance(n.geometric_bounds().unwrap().center()));
                }
            });
            (route.subpaths[0].anchors.last().unwrap().p, off.unwrap())
        }
        let state = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            if in_symbol { read(&d.symbol("Hub").unwrap().art) } else { read(&d.layers[0]) }
        };
        let (was, off) = state(&s);
        assert!(off < 1e-6, "in a symbol {in_symbol}: the label starts on its place: {off}");
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#000000"})).unwrap();
        s.execute("object.pattern.replaceArt", &json!({"ids": [tile.0], "name": "Backdrop"})).unwrap();
        let (now, off) = state(&s);
        assert!(now.distance(was) > 1e-3, "in a symbol {in_symbol}: larger copies move the port: {was:?} to {now:?}");
        assert!(off < 1e-6, "in a symbol {in_symbol}: the label is on its place on the new route: {off}");
    }
}

/// An edit of a Repeater's boundary made without the memory to sample it is refused, so the copies
/// don't keep the colors of the earlier boundary, and is made once there is memory.
#[test]
fn a_boundary_edit_is_refused_without_the_memory_for_an_images_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    let before = backdrop_sample(&s, r);
    let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [0, 215, 199, 9].repeat(16)).unwrap()).unwrap();
    // The boundary becomes a CMYK image that nothing has decoded.
    let edit = |s: &mut Session| {
        let blob = blob.clone();
        s.edit("Boundary", |d, _| {
            d.images.insert("inks".into(), blob);
            let Some(NodeKind::Repeat(spec)) = d.node_mut(r).map(|n| &mut n.kind) else { panic!("a Repeat") };
            let boundary = std::sync::Arc::make_mut(spec.source.last_mut().unwrap());
            let xf = craft_geom::Affine::scale(25.0);
            let im =
                vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
            boundary.kind = NodeKind::Image(Box::new(im));
            Ok(())
        })
    };
    let e = with_image_room(1, || edit(&mut s)).unwrap_err().to_string();
    assert!(e.contains("there isn't enough memory for the inks of a CMYK image in the art"), "{e}");
    assert!(!s.active().unwrap().doc.images.contains_key("inks"), "the document stays as it was");
    assert_eq!(backdrop_sample(&s, r), before);
    edit(&mut s).unwrap();
    let sampled = backdrop_sample(&s, r);
    assert_ne!(sampled, before, "the image is sampled");

    // An edit of something else that has it sampled again goes through, and the sample stays. The
    // image's content is new, so its inks are decoded again.
    let loose = rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    let other = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [0, 214, 198, 11].repeat(16)).unwrap()).unwrap();
    with_image_room(1, || {
        s.edit("Resolution", |d, _| {
            d.images.insert("inks".into(), other);
            d.raster_effects_ppi += 1.0;
            Ok(())
        })
    })
    .unwrap();
    assert_eq!(backdrop_sample(&s, r), sampled, "the sample stays");

    // So does grouping the Repeater, which leaves its boundary as it was.
    select(&mut s, &[r, loose]);
    with_image_room(1, || s.execute("object.group", &json!({}))).unwrap();
    assert_eq!(backdrop_sample(&s, r), sampled, "the sample stays in the group");
}

/// The boundary's sample leaves out a template layer in the art of the pattern that fills it.
#[test]
fn backdrop_leaves_out_the_template_layers_of_the_boundarys_pattern() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    for on_template in [true, false] {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [square.0, tile.0], "none": true})).unwrap();
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
        s.edit("Add a layer to the tile", |d, _| {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(120.0, 0.0, 140.0, 20.0));
            let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
            let cover = Arc::new(Node::path(d.alloc_id(), path, blue));
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
                *template = on_template;
                children.push(cover);
            }
            d.pattern_mut("Backdrop").unwrap().art.push(Arc::new(notes));
            Ok(())
        })
        .unwrap();
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
        select(&mut s, &[boundary, square]);
        s.execute("object.repeater.make", &json!({"colorizer": "backdropContent", "spaceX": 0, "spaceY": 0, "fixedTileCount": true})).unwrap();
        let pixel = render(&s).pixel(5, 5);
        if on_template {
            assert!(pixel[0] > 220 && pixel[2] < 50 && pixel[3] > 235, "the copy takes the red below the template: {pixel:?}");
        } else {
            assert!(pixel[0] < 50 && pixel[2] > 220 && pixel[3] > 235, "an ordinary layer is sampled: {pixel:?}");
        }
    }
}

/// A boundary filled with a pattern of a filled layer is sampled without the shapes of the layer's
/// template sublayer.
#[test]
fn backdrop_leaves_template_sublayers_out_of_a_filled_layer_in_pattern_art() {
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    let sample = |template: bool, empty: bool| {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
        s.edit("Layered pattern", |d, _| {
            let outline = craft_geom::shapes::rectangle(craft_geom::Rect::new(120.0, 0.0, 140.0, 20.0));
            let noted = Node::path(d.alloc_id(), outline, Appearance::basic(Paint::None, Paint::None, 0.0));
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
                *is_template = template;
                if !empty {
                    children.push(Arc::new(noted));
                }
            }
            let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
            art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            art.children_mut().unwrap().push(Arc::new(notes));
            d.patterns.iter_mut().find(|p| p.name == "Backdrop").unwrap().art = vec![Arc::new(art)];
            Ok(())
        })
        .unwrap();
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
        select(&mut s, &[boundary, square]);
        let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
        backdrop_sample(&s, r)
    };
    let empty = sample(true, true);
    assert_eq!(sample(true, false), empty, "a template sublayer is left out");
    assert_ne!(sample(false, false), empty, "an ordinary sublayer's shape is filled");
}

/// The opacity mask of a boundary shows the boundary where a filled layer in the mask is painted,
/// without the shapes of the layer's template sublayer.
#[test]
fn backdrop_leaves_template_sublayers_out_of_the_boundarys_opacity_mask() {
    use vectorcraft_doc::{Appearance, LayerColor, Node, OpacityMask};

    let sample = |template: bool, empty: bool| {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ff0000"})).unwrap();
        s.edit("Mask", |d, _| {
            let outline = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0));
            let noted = Node::path(d.alloc_id(), outline, Appearance::basic(Paint::None, Paint::None, 0.0));
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
                *is_template = template;
                if !empty {
                    children.push(Arc::new(noted));
                }
            }
            let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
            art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 1.0, 1.0)));
            art.children_mut().unwrap().push(Arc::new(notes));
            d.node_mut(boundary).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        select(&mut s, &[boundary, square]);
        let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
        backdrop_sample(&s, r)
    };
    let empty = sample(true, true);
    assert_eq!(sample(true, false), empty, "a template sublayer in the mask is left out");
    assert_ne!(sample(false, false), empty, "an ordinary sublayer's shape shows the boundary");
}

#[test]
fn backdrop_refreshes_when_only_the_boundarys_brush_definition_changes() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [boundary.0], "color": "#000000"})).unwrap();
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Backdrop", "params": {"size": 40, "roundness": 100}})).unwrap();
    s.execute("brush.apply", &json!({"ids": [boundary.0], "name": "Backdrop"})).unwrap();
    let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    let state = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(r).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(g) = &spec.kind else { panic!("a Repeater") };
        (spec.boundary().unwrap().clone(), g.backdrop.sample.clone().unwrap())
    };
    let (before_boundary, before_sample) = state(&s);
    let steps = undo_steps(&s);
    s.execute("brush.options", &json!({"name": "Backdrop", "params": {"size": 4}})).unwrap();
    let (after_boundary, after_sample) = state(&s);
    assert!(std::sync::Arc::ptr_eq(&before_boundary, &after_boundary), "only the brush library changed");
    assert_ne!(before_sample, after_sample, "the boundary's newly painted brush changes the sampled pixels");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&s).1, before_sample);
}

#[test]
fn backdrop_refreshes_when_only_a_symbols_nine_slice_guides_change() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    let blue = rect(&mut s, 120.0, 0.0, 5.0, 20.0);
    let red = rect(&mut s, 125.0, 0.0, 15.0, 20.0);
    for (id, color) in [(blue, "#0000ff"), (red, "#ff0000")] {
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    }
    select(&mut s, &[blue, red]);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Strip"})).unwrap());
    s.execute("symbol.options", &json!({"name": "Strip", "nineSlice": true, "nineSliceGuides": [0.25, 0.25, 0.25, 0.25]})).unwrap();
    select(&mut s, &[instance]);
    s.execute("object.scale", &json!({"sx": 400, "sy": 100})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [instance.0], "name": "Backdrop", "edit": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
    select(&mut s, &[boundary, square]);
    let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    let sample = |s: &Session| {
        let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(r).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(g) = &spec.kind else { panic!("a Repeater") };
        g.backdrop.sample.clone().unwrap()
    };
    let before = sample(&s);
    let steps = undo_steps(&s);
    s.execute("symbol.options", &json!({"name": "Strip", "nineSliceGuides": [0.05, 0.25, 0.05, 0.25]})).unwrap();
    assert_ne!(sample(&s), before, "the boundary's pattern draws its symbol with the new guides");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sample(&s), before);
}

fn backdrop_sample(s: &Session, r: NodeId) -> std::sync::Arc<vectorcraft_doc::repeater::BackdropSample> {
    let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(r).unwrap().kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(g) = &spec.kind else { panic!("a Repeater") };
    g.backdrop.sample.clone().unwrap()
}

#[test]
fn a_grouped_repeater_resamples_after_a_boundary_edit_and_keeps_its_sample_otherwise() {
    let mut s = session();
    let other = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#ffffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    let loose = rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    select(&mut s, &[r, loose]);
    s.execute("object.group", &json!({})).unwrap();
    let sample = |s: &Session| backdrop_sample(s, r);
    let white = sample(&s);
    // Removing an object before the group shifts the group's index among the layer's children.
    s.execute("edit.clear", &json!({"ids": [other.0]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [loose.0], "color": "#00ff00"})).unwrap();
    assert_eq!(sample(&s), white, "an edit outside the boundary keeps the sample");
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "color": "#000000"})).unwrap();
    assert_ne!(sample(&s), white, "a boundary edit in a group resamples the boundary");
}

#[test]
fn moving_or_copying_a_patterned_boundary_samples_its_current_tiles() {
    for (patterns, copy) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
        let red = rect(&mut s, 120.0, 0.0, 10.0, 20.0);
        let blue = rect(&mut s, 130.0, 0.0, 10.0, 20.0);
        for (id, color) in [(red, "#ff0000"), (blue, "#0000ff")] {
            s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        }
        s.execute("object.pattern.make", &json!({"ids": [red.0, blue.0], "name": "Backdrop", "edit": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
        select(&mut s, &[boundary, square]);
        let original = id_of(
            &s.execute("object.repeater.make", &json!({"colorizer": "backdropContent", "spaceX": 0, "spaceY": 0, "fixedTileCount": true})).unwrap(),
        );
        let before = render(&s).pixel(5, 5);
        assert!(before[0] > 220 && before[2] < 50 && before[3] > 235, "starts on a red stripe: {before:?}");
        let steps = undo_steps(&s);
        s.execute("object.move", &json!({"dx": 10, "dy": 0, "patterns": patterns, "copy": copy})).unwrap();
        assert_eq!(undo_steps(&s), steps + 1);
        if copy {
            assert_ne!(s.doc().unwrap().selection.objects, [original], "the live copy has a new id");
            assert_eq!(render(&s).pixel(5, 5), before, "the original is unchanged");
        }
        let after = render(&s).pixel(15, 5);
        assert!(after[3] > 235, "the moved copy remains opaque: {after:?}");
        if patterns {
            assert!(after[0] > 220 && after[2] < 50, "moving the tiles preserves red: {after:?}");
        } else {
            assert!(after[0] < 50 && after[2] > 220, "stationary tiles now sample blue: {after:?}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(render(&s).pixel(5, 5), before);
    }
}

#[test]
fn stored_backdrop_samples_propagate_through_patterns_before_visible_consumers() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
    s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#ff0000"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
    select(&mut s, &[boundary, square]);
    let repeater = id_of(
        &s.execute("object.repeater.make", &json!({"colorizer": "backdropContent", "spaceX": 0, "spaceY": 0, "fixedTileCount": true})).unwrap(),
    );
    // Each stored Repeater samples the preceding pattern. The visible Repeater samples the
    // last one, so one simultaneous refresh cannot carry a change all the way through.
    for name in ["Sampled First", "Sampled Second", "Sampled Third"] {
        s.execute("object.pattern.make", &json!({"ids": [repeater.0], "name": name, "edit": false})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": name})).unwrap();
    }
    let before = s.doc().unwrap().doc.clone();
    let red = render(&s).pixel(50, 50);
    assert!(red[0] > 220 && red[2] < 50 && red[3] > 235, "the chain starts red: {red:?}");
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#0000ff"})).unwrap();
    let steps = undo_steps(&s);
    s.execute("object.pattern.replaceArt", &json!({"ids": [tile.0], "name": "Backdrop"})).unwrap();
    let blue = render(&s).pixel(50, 50);
    assert!(blue[0] < 50 && blue[2] > 220 && blue[3] > 235, "stored samples propagate to the visible consumer: {blue:?}");
    assert_eq!(undo_steps(&s), steps + 1, "propagation stays in the definition edit's undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(render(&s).pixel(50, 50), red);
    for (old, restored) in before.patterns.iter().zip(&s.doc().unwrap().doc.patterns) {
        assert_eq!(old.art, restored.art, "undo restores stored samples too");
    }
}

#[test]
fn a_repeater_stored_only_in_a_brush_refreshes_when_its_boundary_pattern_changes() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [square.0, boundary.0], "none": true})).unwrap();
    let tile = rect(&mut s, 120.0, 0.0, 20.0, 20.0);
    s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#ff0000"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": "Backdrop", "edit": false})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": "Backdrop"})).unwrap();
    select(&mut s, &[boundary, square]);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    s.execute("brush.new", &json!({"type": "scatter", "name": "Sampled Brush", "ids": [repeater.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [repeater.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(repeater).is_none(), "the Repeater exists only in the brush library now");
    let unknown_brush = json!({"name": "Future Brush", "type": "futureBrush", "data": 17});
    let unknown_field = json!({"version": 2, "value": 11});
    {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let entries = doc.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap().as_array_mut().unwrap();
        let brush = entries.iter_mut().find(|entry| entry["name"] == "Sampled Brush").unwrap();
        brush["futureField"] = unknown_field.clone();
        brush["art"]["futureField"] = unknown_field.clone();
        entries.push(unknown_brush.clone());
    }

    let pixels = |s: &Session| {
        let brushes = vectorcraft_brush::library(&s.doc().unwrap().doc);
        let brush = brushes.iter().find(|brush| brush.name == "Sampled Brush").unwrap();
        let mut sample = None;
        for art in brush.art() {
            art.walk(&mut |node| {
                if let NodeKind::Repeat(spec) = &node.kind
                    && let RepeatKind::Repeater(grid) = &spec.kind
                {
                    sample = grid.backdrop.sample.clone();
                }
            });
        }
        let sample = serde_json::to_value(sample.expect("the stored live Repeater has a sample")).unwrap();
        sample["pixels"].as_array().unwrap().clone()
    };
    let count = |pixels: &[serde_json::Value], channel: usize, other: usize| {
        pixels.iter().filter(|pixel| pixel[channel].as_u64().unwrap() > 220 && pixel[other].as_u64().unwrap() < 50).count()
    };
    let before = pixels(&s);
    assert!(count(&before, 0, 2) > before.len() / 2, "the stored brush starts with a red backdrop");
    s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#0000ff"})).unwrap();
    let steps = undo_steps(&s);
    s.execute("object.pattern.replaceArt", &json!({"ids": [tile.0], "name": "Backdrop"})).unwrap();
    let after = pixels(&s);
    assert!(count(&after, 2, 0) > after.len() / 2, "the brush's stored Repeater uses the changed blue backdrop");
    let entries = s.doc().unwrap().doc.unknown[vectorcraft_brush::DOC_KEY].as_array().unwrap();
    let brush = entries.iter().find(|entry| entry["name"] == "Sampled Brush").unwrap();
    assert_eq!(brush["futureField"], unknown_field, "refresh preserves fields outside the changed artwork");
    assert_eq!(brush["art"]["futureField"], unknown_field, "and those of the changed artwork");
    assert!(entries.contains(&unknown_brush), "refresh preserves unrecognized brush entries");
    assert_eq!(undo_steps(&s), steps + 1, "the brush refresh belongs to the pattern edit");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pixels(&s), before);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(pixels(&s), after);
}

#[test]
fn the_other_repeat_commands_leave_a_repeater_alone() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert!(s.execute("object.repeat.options", &json!({"hSpacing": 5})).unwrap_err().to_string().contains("object.repeater.options"));
    assert!(s.execute("object.repeat.radial", &json!({})).unwrap_err().to_string().contains("release the Repeater"));
}

#[test]
fn path_geometries_place_distinct_copies_and_preserve_options_after_reopen() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());
    let transforms = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        spec.transforms(Some(d))
    };
    let grid = transforms(&s);
    let before = undo_steps(&s);
    let mut layouts = vec![];
    for (geometry, count) in [("alongPath", 4), ("offsetPath", 12), ("zigZag", 12), ("waves", 12)] {
        s.execute("object.repeater.options", &json!({
            "geometry": geometry,
            "pathOptions": {"fixedCount": 4, "fixedStripes": 3, "fixedSegments": 3, "amplitude": 5, "frequency": 2.5, "scaling": 60, "rotateByPath": true}
        })).unwrap();
        let copies = transforms(&s);
        assert_eq!(copies.len(), count, "{geometry}");
        assert_ne!(copies, grid, "{geometry} uses its path instead of the grid");
        assert_ne!(layouts.last(), Some(&copies), "{geometry} uses a different guide");
        assert!((copies[0].determinant() - 0.36).abs() < 1e-10, "{geometry} scales the copy");
        layouts.push(copies);
    }
    assert_eq!(undo_steps(&s), before + 4);
    let wave = transforms(&s);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s)["geometry"], "zigZag");
    assert_ne!(transforms(&s), wave);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(transforms(&s), wave);
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "waves.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(transforms(&opened), wave);
}

#[test]
fn invalid_path_options_leave_the_layout_and_history_unchanged() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = undo_steps(&s);
    for path_options in [json!({"fixedCount": -1}), json!({"spacing": 0.0}), json!({"unknown": true})] {
        assert!(s.execute("object.repeater.options", &json!({"geometry": "alongPath", "pathOptions": path_options})).is_err());
        assert_eq!(info(&mut s)["geometry"], "grid");
    }
    assert_eq!(undo_steps(&s), before);
}

#[test]
fn radial_geometries_generate_live_nondegenerate_layouts() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());
    let transforms = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        spec.transforms(Some(d))
    };
    let mut layouts = vec![transforms(&s)];
    let before = undo_steps(&s);
    for geometry in ["concentric", "spiral", "offsetSpiral", "polygonalSpiral", "swirlingLines", "sunflower"] {
        s.execute(
            "object.repeater.options",
            &json!({
                "geometry": geometry,
                "pathOptions": {"spacing": 7.5, "rotateByPath": true},
                "radialOptions": {"innerRadius": 4, "shape": "square", "gap": 9, "fixedRings": 3, "sideShape": "curved"}
            }),
        )
        .unwrap();
        let copies = transforms(&s);
        assert!(copies.len() > 3, "{geometry} has visible copies");
        assert_eq!(info(&mut s)["copies"], json!(copies.len()));
        assert_ne!(layouts.last(), Some(&copies), "{geometry} uses a different layout");
        layouts.push(copies);
    }
    assert_eq!(undo_steps(&s), before + 6);
    let sunflower = transforms(&s);
    s.execute("object.repeater.options", &json!({"radialOptions": {"density": 2.5}})).unwrap();
    assert_ne!(transforms(&s), sunflower, "density changes the sunflower spacing");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(transforms(&s), sunflower);
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "radial.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(transforms(&opened), sunflower);
}

#[test]
fn scatter_geometry_and_randomize_are_seeded_undoable_and_saved() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());
    let transforms = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        spec.transforms(Some(d))
    };
    let mut previous = transforms(&s);
    for geometry in ["random", "dispersed", "halton", "hammersley", "scattered"] {
        s.execute(
            "object.repeater.options",
            &json!({
                "geometry": geometry, "scatterOptions": {"seed": 42, "count": 24, "minimumSeparation": 5}
            }),
        )
        .unwrap();
        let copies = transforms(&s);
        assert_eq!(copies.len(), 24, "{geometry}");
        assert_ne!(copies, previous, "{geometry} uses a distinct distribution");
        assert_eq!(transforms(&s), copies, "{geometry} repeats the same positions");
        previous = copies;
    }
    let before = undo_steps(&s);
    s.execute("object.repeater.options", &json!({"randomize": true})).unwrap();
    assert_eq!(info(&mut s)["scatterOptions"]["seed"], 43);
    let randomized = transforms(&s);
    assert_ne!(randomized, previous);
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(transforms(&s), previous);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(transforms(&s), randomized);
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "scattered.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(transforms(&opened), randomized);
}

#[test]
fn an_inner_radius_past_the_boundary_leaves_each_radial_layout_empty() {
    let mut s = session();
    shapes(&mut s);
    // The 100 point boundary's bounds reach about 70.7 points from their center.
    let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());
    for geometry in ["concentric", "spiral", "offsetSpiral", "polygonalSpiral", "swirlingLines", "sunflower"] {
        s.execute("object.repeater.options", &json!({"geometry": geometry, "radialOptions": {"innerRadius": 75}})).unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(r).unwrap().kind else { panic!("a Repeat") };
        assert_eq!(spec.transforms(Some(d)).len(), 0, "{geometry} places no copy");
        assert_eq!(info(&mut s)["copies"], json!(0));
    }
}

#[test]
fn a_radial_fixed_segment_gap_reads_the_radial_gap_not_a_zero_path_gap() {
    let mut s = session();
    shapes(&mut s);
    id_of(&s.execute("object.repeater.make", &json!({"geometry": "offsetPath", "pathOptions": {"gap": 0}})).unwrap());
    for geometry in ["concentric", "spiral", "offsetSpiral", "polygonalSpiral"] {
        s.execute("object.repeater.options", &json!({"geometry": geometry, "pathOptions": {"fixedSegmentGap": false}})).unwrap();
        s.execute("object.repeater.options", &json!({"pathOptions": {"fixedSegmentGap": true}})).unwrap();
        assert_eq!(info(&mut s)["pathOptions"]["gap"], json!(0.0), "{geometry} keeps the path gap");
    }
    // Moving the Repeater leaves the unused path gap alone.
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(info(&mut s)["pathOptions"]["gap"], json!(0.0), "a move keeps the path gap");
    // Layouts that do not read the flag take it as it is.
    for geometry in ["grid", "alongPath", "offsetPath", "swirlingLines", "sunflower"] {
        s.execute("object.repeater.options", &json!({"geometry": geometry})).unwrap();
    }
    // ZigZag and Waves read the zero path gap as the fixed gap, so they are refused until it is set.
    for geometry in ["zigZag", "waves"] {
        let err = s.execute("object.repeater.options", &json!({"geometry": geometry})).unwrap_err().to_string();
        assert!(err.contains("at least 0.001 pt"), "{geometry}: {err}");
    }
    s.execute("object.repeater.options", &json!({"geometry": "waves", "pathOptions": {"gap": 0.001}})).unwrap();
}

#[test]
fn fixed_segments_take_a_zero_fixed_segment_gap() {
    let mut s = session();
    shapes(&mut s);
    id_of(&s.execute("object.repeater.make", &json!({"geometry": "waves"})).unwrap());
    // A nonzero Fixed Segments count sets the spacing, so the unused gap may be 0.
    let fixed = json!({"pathOptions": {"fixedSegments": 4, "fixedSegmentGap": true, "gap": 0}});
    s.execute("object.repeater.options", &fixed).unwrap();
    s.execute("object.repeater.options", &json!({"geometry": "zigZag"})).unwrap();
    assert_eq!(info(&mut s)["pathOptions"]["gap"], json!(0.0));
    // Automatic segments read the gap again, so it needs the minimum.
    let err = s.execute("object.repeater.options", &json!({"pathOptions": {"fixedSegments": 0}})).unwrap_err().to_string();
    assert!(err.contains("at least 0.001 pt"), "{err}");
    s.execute("object.repeater.options", &json!({"pathOptions": {"fixedSegments": 0, "gap": 0.5}})).unwrap();
}

#[test]
fn release_gives_back_the_shapes_and_the_boundary() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let ids: Vec<u64> = s.execute("object.repeat.release", &json!({})).unwrap()["ids"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    assert_eq!(ids, [square.0, boundary.0]);
    let d = &s.doc().unwrap().doc;
    assert!(matches!(d.node(boundary).unwrap().kind, NodeKind::Path { clipping: false, .. }), "the boundary keeps its paint");
}

/// General › Repeat › Select Only the Shapes When Releasing a Repeater (`repeaterReleaseSelectsShapes`), the default
/// of `object.repeat.release`'s `selectShapesOnly`.
fn release_selects_shapes_only(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "repeaterReleaseSelectsShapes", "value": on})).unwrap();
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.doc().unwrap().selection.objects.clone()
}

/// Off (the default), Release selects the shapes and the boundary. On, it selects only the shapes and the boundary
/// goes back unselected. `selectShapesOnly` overrides the preference both ways, and the reply lists the shapes and the
/// boundary either way.
#[test]
fn release_selects_only_the_shapes_with_the_preference_on() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    assert!(!s.prefs.repeater_release_selects_shapes, "off by default");
    let release = |s: &mut Session, p: Value| {
        select(s, &[r]);
        let ids = s.execute("object.repeat.release", &p).unwrap()["ids"].clone();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(r).is_none(), "the Repeater is gone");
        assert!(doc.layers[0].children().unwrap().iter().any(|n| n.id == boundary), "the boundary is back on the layer");
        let picked = selected(s);
        s.execute("edit.undo", &json!({})).unwrap();
        (ids, picked)
    };
    let released = json!([square.0, boundary.0]);
    assert_eq!(release(&mut s, json!({})), (released.clone(), vec![square, boundary]));
    assert_eq!(release(&mut s, json!({"selectShapesOnly": true})), (released.clone(), vec![square]));
    release_selects_shapes_only(&mut s, true);
    assert_eq!(release(&mut s, json!({})), (released.clone(), vec![square]));
    assert_eq!(release(&mut s, json!({"selectShapesOnly": false})), (released, vec![square, boundary]));
}

/// The preference changes only a Repeater's selection: a grid repeat released with it keeps the usual selection, here
/// the group that keeps the grid's opacity, not the grid's source objects.
#[test]
fn release_selecting_shapes_only_keeps_the_usual_selection_for_another_repeat() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let (a, b) = (rect(&mut s, 20.0, 20.0, 5.0, 5.0), rect(&mut s, 30.0, 20.0, 5.0, 5.0));
    select(&mut s, &[a, b]);
    let grid = id_of(&s.execute("object.repeat.grid", &json!({})).unwrap());
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    release_selects_shapes_only(&mut s, true);
    select(&mut s, &[repeater, grid]);
    let ids = s.execute("object.repeat.release", &json!({})).unwrap()["ids"].clone();
    let group = NodeId(ids[2].as_u64().unwrap());
    let mut picked = selected(&s);
    picked.sort();
    let mut want = vec![square, group];
    want.sort();
    assert_eq!(picked, want);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(group).unwrap().children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [a, b], "the grid's group");
    assert!(doc.node(repeater).is_none(), "the Repeater is gone");
    assert!(doc.layers[0].children().unwrap().iter().any(|n| n.id == boundary), "the boundary is back on the layer");
}

/// When the Repeater's opacity goes on a group around the released art, the preference selects the shapes inside it.
#[test]
fn release_selecting_shapes_only_selects_the_shapes_inside_the_group_that_keeps_the_opacity() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    release_selects_shapes_only(&mut s, true);
    let ids = s.execute("object.repeat.release", &json!({})).unwrap()["ids"].clone();
    let group = NodeId(ids[0].as_u64().unwrap());
    let members: Vec<NodeId> = s.doc().unwrap().doc.node(group).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(members, [square, boundary]);
    assert_eq!(selected(&s), [square]);
}

/// The value Release used, false included, is recorded in its journal entry, so a replay selects what the recorded
/// Release did whatever the preference is then. A saved step without `selectShapesOnly`, or with null, selects the boundary too, as before the
/// preference.
#[test]
fn a_replayed_release_selects_what_the_recorded_one_did() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let start = s.journal.len();
    s.execute("object.repeat.release", &json!({})).unwrap();
    let (cmd, params) = s.journal.since(start).last().cloned().unwrap();
    assert_eq!((cmd.as_str(), &params["selectShapesOnly"]), ("object.repeat.release", &json!(false)));
    s.execute("edit.undo", &json!({})).unwrap();
    release_selects_shapes_only(&mut s, true);
    select(&mut s, &[r]);
    let start = s.journal.len();
    s.execute("object.repeat.release", &json!({})).unwrap();
    let (cmd, params) = s.journal.since(start).last().cloned().unwrap();
    assert_eq!((cmd.as_str(), &params["selectShapesOnly"]), ("object.repeat.release", &json!(true)));
    s.execute("edit.undo", &json!({})).unwrap();
    release_selects_shapes_only(&mut s, false);
    select(&mut s, &[r]);
    s.replay(&cmd, &params).unwrap();
    assert_eq!(selected(&s), [square]);
    s.execute("edit.undo", &json!({})).unwrap();
    release_selects_shapes_only(&mut s, true);
    select(&mut s, &[r]);
    s.replay("object.repeat.release", &json!({})).unwrap();
    assert_eq!(selected(&s), [square, boundary]);
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[r]);
    s.replay("object.repeat.release", &json!({"selectShapesOnly": null})).unwrap();
    assert_eq!(selected(&s), [square, boundary]);
}

/// Reverse Order does not put a Repeater's source in the place of its boundary: with the two rows it is refused,
/// and the panel does not offer it.
#[test]
fn reverse_order_keeps_the_boundary_of_a_repeater_in_its_place() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let rows: Vec<NodeId> = before.node(r).unwrap().children().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(rows, [square, boundary]);
    assert!(!crate::cmd::rows_taken(&before, &rows).reverse);
    assert!(s.execute("layer.reverse", &json!({"ids": [square.0, boundary.0]})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Release refuses a bad `selectShapesOnly` value in a live call and in a saved step.
#[test]
fn select_shapes_only_must_be_true_or_false() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let before = undo_steps(&s);
    for bad in [json!("yes"), json!(1), json!(null)] {
        let e = s.execute("object.repeat.release", &json!({"selectShapesOnly": bad})).unwrap_err().to_string();
        assert!(e.contains("`selectShapesOnly` must be true or false"), "{e}");
    }
    for bad in [json!("yes"), json!(1)] {
        let e = s.replay("object.repeat.release", &json!({"selectShapesOnly": bad})).unwrap_err().to_string();
        assert!(e.contains("`selectShapesOnly` must be true or false"), "{e}");
    }
    assert!(s.doc().unwrap().doc.node(r).is_some(), "the Repeater stays");
    assert_eq!(undo_steps(&s), before);
}

/// A batch refuses a Release step whose `selectShapesOnly` is not true or false before its first step runs.
#[test]
fn a_batch_refuses_a_bad_select_shapes_only_before_it_starts() {
    let steps =
        |v: Value| json!({"commands": [{"command": "object.unlockAll"}, {"command": "object.repeat.release", "params": {"selectShapesOnly": v}}]});
    crate::cmd::params::check_params("action.batch", &steps(json!(true))).unwrap();
    let e = crate::cmd::params::check_params("action.batch", &steps(json!("yes"))).unwrap_err().to_string();
    assert!(e.contains("action step 2 (`object.repeat.release`)") && e.contains("`selectShapesOnly` must be true or false"), "{e}");
    let e = crate::cmd::params::check_params("command.batch", &steps(json!(1))).unwrap_err().to_string();
    assert!(e.contains("`selectShapesOnly` must be true or false"), "{e}");
}

#[test]
fn expand_gives_a_clip_group_of_plain_copies() {
    let mut s = session();
    shapes(&mut s);
    let r = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let copies = info(&mut s)["copies"].as_u64().unwrap() as usize;
    s.execute("object.repeat.expand", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(r).unwrap();
    let NodeKind::Group { children, clip: true } = &n.kind else { panic!("a clip group") };
    assert_eq!(children.len(), copies + 1);
    let mut ids: Vec<NodeId> = vec![];
    n.walk(&mut |c| ids.push(c.id));
    assert!(ids.iter().all(|id| *id != NodeId(0)), "every expanded node has an id");
}

#[test]
fn the_copies_draw_clipped_on_screen_and_in_svg_and_pdf() {
    let mut s = session();
    let boundary = id_of(&s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
    select(&mut s, &[boundary, square]);
    s.execute("object.repeater.make", &json!({"spaceX": 0, "spaceY": 0})).unwrap();
    let r = render(&s);
    assert!(opaque(&r, 50, 50), "a copy at the center");
    assert!(!opaque(&r, 2, 2), "the corner is outside the circle");
    assert_outputs_agree(&mut s, &[(50, 50), (2, 2), (98, 98), (50, 1), (15, 15)]);
}

#[test]
fn a_repeater_survives_a_save_and_reopen() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"shiftY": 25, "angle": 30, "verticalFirst": true})).unwrap();
    let before = s.doc().unwrap().doc.layers.clone();
    let bytes = vectorcraft_format::save(&s.active().unwrap().doc, false);
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "r.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(o.doc().unwrap().doc.layers, before);
}

#[test]
fn the_tool_makes_a_repeater_from_a_click_on_the_boundary() {
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 60.0, 60.0);
    let square = rect(&mut s, 80.0, 80.0, 10.0, 10.0);
    select(&mut s, &[square]);
    s.select_tool("pen", ViewInfo::default()).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    assert_eq!(s.tool_id(), vectorcraft_tools::repeater::ID);
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 30.0, 30.0), v).unwrap();
    let back = s.pointer(&PointerEvent::new(PointerKind::Up, 30.0, 30.0), v).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())], "back to the tool before");
    let st = s.doc().unwrap();
    let [r] = st.selection.objects.as_slice() else { panic!("the Repeater is selected") };
    let NodeKind::Repeat(spec) = &st.doc.node(*r).unwrap().kind else { panic!("a Repeat") };
    assert_eq!(spec.boundary().map(|b| b.id), Some(boundary));
}

#[test]
fn make_refuses_boundaries_without_area_without_editing() {
    use std::sync::Arc;

    use craft_geom::{PathData, Rect, shapes as geometry};

    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    for path in [PathData::default(), geometry::rectangle(Rect::new(0.0, 0.0, 0.0, 50.0)), geometry::rectangle(Rect::new(0.0, 0.0, 50.0, 0.0))] {
        let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let NodeKind::Path { path: stored, .. } = &mut d.node_mut(boundary).unwrap().kind else { panic!("a path") };
        *stored = path;
        let before = s.doc().unwrap().doc.clone();
        let selection = s.doc().unwrap().selection.clone();
        let steps = undo_steps(&s);
        assert!(s.execute("object.repeater.make", &json!({"boundary": boundary.0})).is_err());
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

#[test]
fn a_null_boundary_is_an_error_without_an_edit_or_undo_step() {
    let mut s = session();
    shapes(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let steps = undo_steps(&s);
    let err = s.execute("object.repeater.make", &json!({"boundary": null})).unwrap_err().to_string();
    assert!(err.contains("boundary") && err.contains("object id"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selection);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn choosing_the_repeater_tool_twice_keeps_the_tool_to_go_back_to() {
    let mut s = session();
    let view = ViewInfo::default();
    s.select_tool("pen", view).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    s.execute("object.repeater.tool", &json!({})).unwrap();
    let back = s.tool_key(vectorcraft_tools::ToolKey::Escape, vectorcraft_tools::Mods::default(), view).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("pen".into())]);
}

#[test]
fn options_validate_every_repeater_before_editing_any() {
    let mut s = session();
    shapes(&mut s);
    let wide = id_of(&s.execute("object.repeater.make", &json!({"extentW": 30})).unwrap());
    shapes(&mut s);
    let narrow = id_of(&s.execute("object.repeater.make", &json!({"extentW": 10})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &json!({"ids": [wide.0, narrow.0], "spaceX": -20})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn finite_options_whose_steps_overflow_are_refused() {
    let mut s = session();
    shapes(&mut s);
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.make", &json!({"extentW": f64::MAX, "spaceX": f64::MAX})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let steps = undo_steps(&s);
    assert!(s.execute("object.repeater.options", &json!({"extentH": f64::MAX, "spaceY": f64::MAX})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn repeater_revision_arrange_keeps_history_at_boundary() {
    let mut s = session();
    let (boundary, art) = shapes(&mut s);
    let extra = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    // Include an explicit boundary with two source shapes.
    select(&mut s, &[art, extra, boundary]);
    s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();
    select(&mut s, &[art]);
    let before = undo_steps(&s);
    s.execute("object.arrange.bringForward", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[extra]);
    let redo = s.doc().unwrap().history.redo.len();
    for cmd in ["object.arrange.bringForward", "object.arrange.bringToFront"] {
        s.execute(cmd, &json!({})).unwrap();
        assert_eq!(undo_steps(&s), before);
        assert_eq!(s.doc().unwrap().history.redo.len(), redo);
    }
    select(&mut s, &[boundary, extra]);
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before);
    select(&mut s, &[boundary]);
    s.execute("object.arrange.sendBackward", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), before);
    assert_eq!(s.doc().unwrap().history.redo.len(), redo);
}

#[test]
fn repeater_revision_expand_selects_releasable_clip() {
    for (clipped, empty) in [(false, false), (true, false), (true, true)] {
        let mut s = session();
        shapes(&mut s);
        let r = id_of(&s.execute("object.repeater.make", &json!({"clipped": clipped})).unwrap());
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(r).unwrap();
        n.opacity = 0.4;
        if empty {
            let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a Repeat node") };
            spec.source.clear();
        }
        s.execute("object.repeat.expand", &json!({})).unwrap();
        let n = s.doc().unwrap().doc.node(r).unwrap();
        assert_eq!(n.clips(), clipped && !empty);
        assert_eq!(n.opacity, 0.4);
        assert_eq!(s.doc().unwrap().selection.objects, vec![r]);
        if clipped && !empty {
            s.execute("object.clippingMask.release", &json!({})).unwrap();
            assert!(!s.doc().unwrap().doc.node(r).unwrap().clips());
        }
    }
}

/// The selected Repeater's cell width and height and its copy count.
fn cells_and_copies(s: &mut Session) -> (f64, f64, u64) {
    let i = info(s);
    (i["extentW"].as_f64().unwrap(), i["extentH"].as_f64().unwrap(), i["copies"].as_u64().unwrap())
}

/// A Repeater with Clipped Content off, of 0.5 point cells one point apart in its rows, in a strip
/// 2,000 points tall, selected: the ids of its boundary and of the Repeater.
fn thin_strip_repeater(s: &mut Session) -> (NodeId, NodeId) {
    // The strip is 0.125 points wide in each row and crosses just the center column.
    let boundary = id_of(&s.execute("path.create", &json!({"d": "M-2.0625 -1000 L-1.9375 -1000 L2.0625 1000 L1.9375 1000 Z"})).unwrap());
    let square = rect(s, -0.5, -0.5, 1.0, 1.0);
    select(s, &[boundary, square]);
    let repeater = id_of(
        &s.execute(
            "object.repeater.make",
            &json!({"boundary": boundary.0, "clipped": false, "extentW": 0.5, "extentH": 0.5, "spaceX": 3.5, "spaceY": 0.5}),
        )
        .unwrap(),
    );
    (boundary, repeater)
}

#[test]
fn resizing_a_grid_repeater_past_the_layout_work_limit_is_refused() {
    let scale = json!({"sx": 100, "sy": 60000, "basis": "page"});
    // The last case also selects an anchor of another path, so the Repeater transforms with that anchor.
    for (command, mut params, anchor) in
        [("object.scale", scale.clone(), false), ("object.transformEach", json!({"scaleV": 60000}), false), ("object.scale", scale, true)]
    {
        let mut s = session();
        let other = rect(&mut s, 10.0, -0.5, 1.0, 1.0);
        let (boundary, _) = thin_strip_repeater(&mut s);
        s.execute("object.repeater.options", &json!({"resizeChangesCount": true})).unwrap();
        if anchor {
            s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        }
        let bounds = |s: &Session| s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
        let before = bounds(&s);
        let (w, h, copies) = cells_and_copies(&mut s);
        assert!(copies > 0);
        let undo = undo_steps(&s);

        // At a one point row step the stretch adds more rows than the work limit allows.
        let error = s.execute(command, &params).unwrap_err();
        assert!(error.to_string().contains("boundary has no usable area or its layout exceeds the work limit"), "{command}: {error}");
        assert_eq!(undo_steps(&s), undo);
        assert_eq!(bounds(&s), before);
        assert_eq!(cells_and_copies(&mut s), (w, h, copies));

        params["repeaterExtent"] = json!(false);
        s.execute(command, &params).unwrap();
        let (scaled_w, scaled_h, scaled_copies) = cells_and_copies(&mut s);
        assert!(bounds(&s).height() > before.height() && scaled_h > h);
        assert_eq!((scaled_w, scaled_copies), (w, copies));
    }
}

/// Widening the inner Repeater by a quarter moves both pieces of its boundary between columns, so it draws no
/// copies. That is refused only where a Repeater around it repeats those copies.
#[test]
fn resizing_a_nested_repeater_cannot_leave_the_repeater_around_it_without_a_source() {
    let scale = ("object.scale", json!({"sx": 125, "sy": 100, "basis": "page", "repeaterExtent": true}));
    let each = ("object.transformEach", json!({"scaleH": 125, "scaleV": 100, "repeaterExtent": true}));
    // How the inner Repeater is held, whether a group holds it, and the error expected.
    let cases = [
        ("none", false, None),
        ("grid", false, Some("the Repeater around the resized one")),
        ("grid", true, Some("the Repeater around the resized one")),
        ("template", false, Some("the Template Repeater around this one")),
    ];
    for (around, grouped, refused) in cases {
        for (command, params) in [&scale, &each] {
            let mut s = session();
            let outer = rect(&mut s, -200.0, -200.0, 500.0, 500.0);
            let area = rect(&mut s, 400.0, 0.0, 100.0, 20.0);
            let d = "M8 48 L12 48 L12 52 L8 52 Z M88 48 L92 48 L92 52 L88 52 Z";
            let boundary = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
            let tile = rect(&mut s, 49.0, 49.0, 2.0, 2.0);
            select(&mut s, &[boundary, tile]);
            let grid = json!({"boundary": boundary.0, "clipped": false, "extentW": 2, "extentH": 2, "spaceX": 38, "spaceY": 38});
            let inner = id_of(&s.execute("object.repeater.make", &grid).unwrap());
            assert_eq!(cells_and_copies(&mut s).2, 2);
            let target = if grouped { id_of(&s.execute("object.group", &json!({"ids": [inner.0]})).unwrap()) } else { inner };
            match around {
                "grid" => {
                    s.execute("object.repeater.make", &json!({"ids": [outer.0, target.0], "boundary": outer.0, "clipped": false})).unwrap();
                }
                "template" => {
                    s.edit("Name template fixture", |doc, _| {
                        for id in [area, inner] {
                            doc.node_mut(id).unwrap().name = Some("Tile".into());
                        }
                        Ok(())
                    })
                    .unwrap();
                    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
                    let layout = json!({
                        "ids": [outer.0, inner.0, template.0], "boundary": outer.0,
                        "geometry": "template", "templateId": template.0, "clipped": false
                    });
                    s.execute("object.repeater.make", &layout).unwrap();
                }
                _ => {}
            }
            select(&mut s, &[target]);
            let (before, undo) = (s.doc().unwrap().doc.clone(), undo_steps(&s));

            let result = s.execute(command, params);

            if let Some(message) = refused {
                let error = result.unwrap_err().to_string();
                assert!(error.contains(message), "{command} in {around}, grouped {grouped}: {error}");
                assert_eq!(s.doc().unwrap().doc, before, "{command} in {around}, grouped {grouped}");
                assert_eq!(undo_steps(&s), undo);
                // A resize that keeps a copy is accepted in the same place.
                s.execute("object.scale", &json!({"sx": 101, "sy": 100, "basis": "page", "repeaterExtent": true})).unwrap();
                assert_eq!(undo_steps(&s), undo + 1);
            } else {
                result.unwrap();
                assert_eq!(cells_and_copies(&mut s).2, 0, "{command}");
            }
        }
    }
}

#[test]
fn canceling_a_refused_repeater_copy_preview_restores_the_interaction_snapshot() {
    let mut s = session();
    thin_strip_repeater(&mut s);
    let st = s.doc().unwrap();
    let (doc, selection, undo) = (st.doc.clone(), st.selection.clone(), undo_steps(&s));

    s.begin_interaction("Transform").unwrap();
    let error = s.preview("object.transform", &json!({"matrix": [1, 0, 0, 600, 0, 0], "copy": true, "repeaterExtent": true})).unwrap_err();
    assert!(error.to_string().contains("boundary has no usable area or its layout exceeds the work limit"), "{error}");
    s.cancel_interaction().unwrap();

    let st = s.doc().unwrap();
    assert_eq!(st.doc, doc);
    assert_eq!(st.selection, selection);
    assert_eq!(undo_steps(&s), undo);
}

#[test]
fn transform_each_checks_only_grid_repeaters_that_resize_their_boundaries() {
    let transform = |enabled| {
        let mut s = session();
        let boundary = id_of(&s.execute("path.create", &json!({"d": "M-4 -4 L4 -4 L4 4 L-4 4 Z"})).unwrap());
        let square = rect(&mut s, -0.5, -0.5, 1.0, 1.0);
        select(&mut s, &[boundary, square]);
        let repeater = id_of(
            &s.execute(
                "object.repeater.make",
                &json!({"boundary": boundary.0, "clipped": false, "extentW": 0.5, "extentH": 0.5, "spaceX": 1.5, "spaceY": 1.5, "resizeChangesCount": enabled}),
            )
            .unwrap(),
        );
        assert!(cells_and_copies(&mut s).2 > 0);

        // At the translated position, the scaled boundary is smaller than the spacing between floats.
        s.execute("object.transformEach", &json!({"scaleH": 1e-18, "scaleV": 1e-18, "reflectX": true, "moveH": 1024, "moveV": 1024})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(repeater).unwrap().kind else { panic!("The object must be a Repeat.") };
        assert!(!spec.repeater_fit_valid_with_doc(doc));
        let mut spec = spec.clone();
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("The object must be a Repeater.") };
        assert_eq!(grid.resize_changes_count.take(), Some(enabled));
        spec
    };
    assert_eq!(transform(false), transform(true));
}

#[test]
fn resizing_a_grid_repeater_in_a_linked_opacity_mask_past_the_layout_work_limit_is_refused() {
    let mut s = session();
    let object = rect(&mut s, -1.0, -1.0, 2.0, 2.0);
    let (_, repeater) = thin_strip_repeater(&mut s);
    select(&mut s, &[object, repeater]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    select(&mut s, &[object]);

    let mask_cells_and_copies = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let node = doc.node(object).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { .. }));
        let mask = node.extras().mask.as_deref().unwrap();
        assert!(mask.linked);
        assert_eq!(mask.art.id, repeater);
        let NodeKind::Repeat(spec) = &mask.art.kind else { panic!("The mask art must be a Repeat.") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("The mask art must be a Repeater.") };
        let copies = spec.repeater_fit_count_with_doc(doc).unwrap();
        (grid.extent_w, grid.extent_h, copies)
    };
    let (w, h, copies) = mask_cells_and_copies(&s);
    assert!(copies > 0);
    let undo = undo_steps(&s);
    let mut scale = json!({"sx": 100, "sy": 60000, "basis": "page", "repeaterExtent": true});
    let error = s.execute("object.scale", &scale).unwrap_err();
    assert!(error.to_string().contains("boundary has no usable area or its layout exceeds the work limit"), "{error}");
    assert_eq!(undo_steps(&s), undo);
    assert_eq!(mask_cells_and_copies(&s), (w, h, copies));

    scale["repeaterExtent"] = json!(false);
    s.execute("object.scale", &scale).unwrap();
    let (scaled_w, scaled_h, scaled_copies) = mask_cells_and_copies(&s);
    assert!(scaled_h > h);
    assert_eq!((scaled_w, scaled_copies), (w, copies));
}

#[test]
fn repeater_extent_refuses_a_boundary_emptied_by_its_offset_effect() {
    let scale = json!({"sx": 25, "sy": 25, "basis": "page", "strokes": false, "repeaterExtent": true});
    let each = json!({"scaleH": 25, "scaleV": 25, "strokes": false, "repeaterExtent": true});
    for (command, params, anchor) in [("object.scale", &scale, false), ("object.transformEach", &each, false), ("object.scale", &scale, true)] {
        let mut s = session();
        let other = rect(&mut s, 10.0, 10.0, 1.0, 1.0);
        let (boundary, _) = shapes(&mut s);
        s.execute("effect.apply", &json!({"ids": [boundary.0], "effect": "path.offsetPath", "params": {"offset": -20}, "item": null})).unwrap();
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap());
        let before = cells_and_copies(&mut s);
        assert!(before.2 > 0);
        if anchor {
            s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        }
        let undo = undo_steps(&s);

        // The saved 60 point outline scales to 15 points. Rebuilding offsets a 25 point boundary by 20 points inward.
        let error = s.execute(command, params).unwrap_err();
        assert!(error.to_string().contains("boundary has no usable area or its layout exceeds the work limit"), "{command}: {error}");
        assert_eq!(undo_steps(&s), undo);
        select(&mut s, &[repeater]);
        assert_eq!(cells_and_copies(&mut s), before);
    }
}

#[test]
fn set_bounds_fits_the_outline_that_an_offset_effect_gives_the_resized_boundary() {
    for proportional in [true, false] {
        let mut s = session();
        let (boundary, _) = shapes(&mut s);
        s.execute("effect.apply", &json!({"ids": [boundary.0], "effect": "path.offsetPath", "params": {"offset": -20}, "item": null})).unwrap();
        s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap();

        // The effect takes 20 points off each side, so a boundary must stay wider than 40 points to draw
        // copies. The saved outline alone would draw 5 points from a boundary about 8 points wide.
        let params = json!({"width": 5, "basis": "page", "proportional": proportional, "strokes": false, "repeaterExtent": true});
        s.execute("object.setBounds", &params).unwrap();

        let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        assert!((40.0..100.0).contains(&width), "proportional {proportional}: {width}");
        assert!(cells_and_copies(&mut s).2 > 0);
    }
}

#[test]
fn a_snap_after_a_whole_scale_scales_the_mask_repeater_whole_too() {
    // Each case scales the rectangle to 12.3 points, and it snaps to 12. The source art of a Repeat and the
    // art of a graph scale whole, and so does an object that Transform Each reflects.
    let cases = [
        ("repeat", "object.transform", json!({"matrix": [1.23, 0, 0, 1.23, 0, 0]})),
        ("graph", "object.transform", json!({"matrix": [1.23, 0, 0, 1.23, 0, 0]})),
        ("none", "object.transformEach", json!({"scaleH": 123, "reflectX": true})),
    ];
    let mask_cells = |holder: &str, command: &str, params: &Value, extent: bool| {
        let mut s = session();
        let object = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        s.execute("paint.setStroke", &json!({"ids": [object.0], "none": true})).unwrap();
        s.execute("object.setPixelAligned", &json!({"ids": [object.0], "on": true})).unwrap();
        let (_, repeater) = thin_strip_repeater(&mut s);
        select(&mut s, &[object, repeater]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        select(&mut s, &[object]);
        if holder == "repeat" {
            s.execute("object.repeat.radial", &json!({})).unwrap();
        } else if holder == "graph" {
            let group = id_of(&s.execute("object.group", &json!({})).unwrap());
            s.edit("Mark as a graph", |doc, _| {
                doc.node_mut(group).unwrap().extras_mut().graph = Some(Box::default());
                Ok(())
            })
            .unwrap();
        }
        let mut params = params.clone();
        params["repeaterExtent"] = json!(extent);
        s.execute(command, &params).unwrap();

        let node = s.doc().unwrap().doc.node(object).unwrap();
        let NodeKind::Repeat(spec) = &node.extras().mask.as_deref().unwrap().art.kind else { panic!("The mask art must be a Repeat.") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("The mask art must be a Repeater.") };
        (grid.extent_w, grid.extent_h)
    };
    for (holder, command, params) in cases {
        let whole = mask_cells(holder, command, &params, false);
        assert!(whole.0 > 0.5, "{holder}, {command}: {whole:?}");
        assert_eq!(mask_cells(holder, command, &params, true), whole, "{holder}, {command}");
    }
}

#[test]
fn snapping_a_live_rectangle_preserves_its_linked_mask_repeater_cells() {
    let mut s = session();
    let object = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"ids": [object.0], "none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [object.0], "on": true})).unwrap();
    let (_, repeater) = thin_strip_repeater(&mut s);
    select(&mut s, &[object, repeater]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    select(&mut s, &[object]);
    let mask_cells = |s: &Session| {
        let node = s.doc().unwrap().doc.node(object).unwrap();
        assert!(matches!(node.live_shape(), Some(vectorcraft_doc::LiveShape::Rectangle { .. })));
        let mask = node.extras().mask.as_deref().unwrap();
        assert!(mask.linked);
        let NodeKind::Repeat(spec) = &mask.art.kind else { panic!("The mask art must be a Repeat.") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("The mask art must be a Repeater.") };
        (grid.extent_w, grid.extent_h)
    };
    let before = mask_cells(&s);

    s.execute("object.transform", &json!({"matrix": [1.23, 0, 0, 1, 0, 0], "repeaterExtent": true})).unwrap();

    assert_eq!(mask_cells(&s), before);
}

#[test]
fn set_bounds_measures_a_turned_repeater_with_its_stored_boundary_effect() {
    for preview in [false, true] {
        let mut s = session();
        let first = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let (boundary, _) = shapes(&mut s);
        s.execute("effect.apply", &json!({"ids": [boundary.0], "effect": "distort.transform", "params": {"scaleH": 200}, "item": null})).unwrap();
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": true})).unwrap());
        select(&mut s, &[first, repeater]);
        let blend = id_of(&s.execute("object.blend.make", &json!({"orientation": "path"})).unwrap());
        let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L100 100"})).unwrap());
        select(&mut s, &[blend, spine]);
        s.execute("object.blend.replaceSpine", &json!({})).unwrap();
        select(&mut s, &[repeater]);
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        let bounds = |s: &Session| {
            let doc = &s.doc().unwrap().doc;
            let drawn = vectorcraft_doc::hit::drawn_document(doc, [repeater]);
            vectorcraft_render::effects::preview::bounds_of(&drawn, &[repeater], true).unwrap()
        };
        let before = bounds(&s);
        assert!((before.width() - 100.0).abs() < 1e-6 && (before.height() - 200.0).abs() < 1e-6, "The original bounds were {before:?}.");
        let params = json!({"width": 150, "height": 200, "basis": "page", "drawn": true, "strokes": false, "repeaterExtent": true});

        if preview {
            s.begin_interaction("Transform").unwrap();
            s.preview("object.setBounds", &params).unwrap();
        } else {
            s.execute("object.setBounds", &params).unwrap();
        }

        let after = bounds(&s);
        assert!(
            (after.width() - 150.0).abs() < 1e-6 && (after.height() - 200.0).abs() < 1e-6,
            "The final bounds were {after:?} with preview set to {preview}."
        );
    }
}

#[test]
fn stretching_a_turned_blend_key_only_translates_its_repeater_source_pattern() {
    let mut s = session();
    let tile = rect(&mut s, 0.0, 0.0, 4.0, 4.0);
    select(&mut s, &[tile]);
    s.execute("object.pattern.make", &json!({"name": "Tiles", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let first = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [square.0]})).unwrap();
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap());
    select(&mut s, &[first, repeater]);
    let blend = id_of(&s.execute("object.blend.make", &json!({"orientation": "path"})).unwrap());
    let spine = id_of(&s.execute("path.create", &json!({"d": "M0 0 L100 0 L100 100"})).unwrap());
    select(&mut s, &[blend, spine]);
    s.execute("object.blend.replaceSpine", &json!({})).unwrap();
    let rotation = vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, repeater);
    assert!(rotation.as_coeffs()[1].abs() > 0.9, "{rotation:?}");
    let placement = |s: &Session| {
        let items = &s.doc().unwrap().doc.node(square).unwrap().appearance.items;
        items.iter().find_map(|item| if let vectorcraft_color::Paint::Pattern { xf, .. } = item.paint() { Some(*xf) } else { None }).unwrap()
    };
    let before = placement(&s);
    let drawn_center = |s: &Session, id| {
        let doc = &s.doc().unwrap().doc;
        vectorcraft_doc::hit::drawn_transform(doc, id) * doc.node(id).unwrap().geometric_bounds().unwrap().center()
    };
    let source_before = drawn_center(&s, square);
    let pivot_x = drawn_center(&s, boundary).x;

    // Stretch horizontally about the boundary center and move the key along the final spine segment.
    s.execute(
        "object.transform",
        &json!({"ids": [repeater.0], "matrix": [2, 0, 0, 1, -pivot_x, 20], "drawn": true, "patterns": true, "repeaterExtent": true}),
    )
    .unwrap();

    let after = placement(&s);
    let turn_change = after.as_coeffs()[..4].iter().zip(&before.as_coeffs()[..4]).map(|(a, b)| (a - b).abs()).sum::<f64>();
    assert!(turn_change < 1e-9, "{before:?} changed to {after:?}");
    let source_move = drawn_center(&s, square) - source_before;
    let pattern_move = after.translation() - before.translation();
    assert!((source_move - craft_geom::Vec2::new(0.0, 20.0)).hypot() < 1e-9, "The source moved by {source_move:?}.");
    assert!((pattern_move - source_move).hypot() < 1e-9, "The pattern moved by {pattern_move:?} and the source moved by {source_move:?}.");
}

#[test]
fn transform_again_after_a_pattern_only_preview_matches_the_direct_command() {
    let repeat = |preview, command: &str, params: &Value| {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 4.0, 4.0);
        select(&mut s, &[tile]);
        s.execute("object.pattern.make", &json!({"name": "Tiles", "width": 20, "height": 20})).unwrap();
        s.execute("object.pattern.done", &json!({})).unwrap();
        let (boundary, square) = shapes(&mut s);
        s.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [square.0]})).unwrap();
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap());
        let before = cells_and_copies(&mut s);
        if preview {
            s.begin_interaction("Transform").unwrap();
            s.preview(command, params).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.execute(command, params).unwrap();
        }
        assert_eq!(cells_and_copies(&mut s), before);
        s.execute("object.transformAgain", &json!({"objects": true})).unwrap();
        assert_eq!(cells_and_copies(&mut s), (2.0 * before.0, before.1, before.2), "{command}, preview: {preview}");
        s.doc().unwrap().doc.node(repeater).unwrap().clone()
    };
    for (command, params) in [
        ("object.transform", json!({"matrix": [2, 0, 0, 1, 0, 0], "objects": false, "patterns": true, "repeaterExtent": true})),
        ("object.transformEach", json!({"scaleH": 200, "objects": false, "patterns": true, "repeaterExtent": true})),
    ] {
        assert_eq!(repeat(true, command, &params), repeat(false, command, &params), "{command}");
    }
}

/// The replayed batch of a pattern-only preview records the same Repeater option as the live commit: no boundary
/// resized, so Transform Again scales the whole Repeater.
#[test]
fn replaying_a_pattern_only_preview_batch_keeps_the_resolved_extent_option() {
    let mut live = session();
    let tile = rect(&mut live, 0.0, 0.0, 4.0, 4.0);
    select(&mut live, &[tile]);
    live.execute("object.pattern.make", &json!({"name": "Tiles", "width": 20, "height": 20})).unwrap();
    live.execute("object.pattern.done", &json!({})).unwrap();
    let other = rect(&mut live, 200.0, 0.0, 10.0, 10.0);
    let (boundary, square) = shapes(&mut live);
    live.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [square.0]})).unwrap();
    let repeater = id_of(&live.execute("object.repeater.make", &json!({"boundary": boundary.0})).unwrap());
    let before = cells_and_copies(&mut live);

    live.begin_interaction("Transform").unwrap();
    let params = json!({"ids": [repeater.0], "matrix": [2, 0, 0, 1, 0, 0], "objects": false, "patterns": true, "repeaterExtent": true});
    live.preview("object.transform", &params).unwrap();
    live.execute("paint.setFill", &json!({"ids": [other.0], "color": "#ff0000"})).unwrap();
    live.commit_interaction().unwrap();
    assert_eq!(live.journal.last().unwrap().0, "command.batch");

    let mut replayed = Session::new();
    for (id, params) in &live.journal {
        replayed.replay(id, params).unwrap();
    }
    for s in [&mut live, &mut replayed] {
        select(s, &[repeater]);
        assert_eq!(cells_and_copies(s), before);
        s.execute("object.transformAgain", &json!({"objects": true})).unwrap();
        assert_eq!(cells_and_copies(s), (2.0 * before.0, before.1, before.2));
    }
}

#[test]
fn transform_again_after_a_grid_repeater_preview_follows_its_own_option() {
    let mut s = session();
    let (boundary, _) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({"geometry": "grid", "boundary": boundary.0, "resizeChangesCount": true})).unwrap();
    let boundary_width = |s: &Session| s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
    let start_width = boundary_width(&s);
    let (cell_width, cell_height, _) = cells_and_copies(&mut s);

    s.begin_interaction("Transform").unwrap();
    s.preview("object.transformEach", &json!({"scaleH": 200})).unwrap();
    s.commit_interaction().unwrap();

    s.execute("object.transformAgain", &json!({})).unwrap();

    let (width, height, _) = cells_and_copies(&mut s);
    assert_eq!((width, height), (cell_width, cell_height));
    let final_width = boundary_width(&s);
    assert!((final_width - 4.0 * start_width).abs() < 1e-6, "The boundary width changed from {start_width} to {final_width}.");
}

#[test]
fn resizing_a_grid_repeater_changes_its_copy_count_with_its_option_on() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let (w, h, copies) = cells_and_copies(&mut s);

    // Off by default: the copies stretch and their count stays.
    assert!(!s.prefs.repeater_resize_changes_count);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies));
    assert!(s.journal.last().unwrap().1.get("repeaterExtent").is_none(), "{:?}", s.journal.last());
    s.execute("edit.undo", &json!({})).unwrap();

    // With the option on, the cells keep their size and more copies fit. The journal needs no choice, since the
    // Repeater has its own.
    s.execute("object.repeater.options", &json!({"resizeChangesCount": true})).unwrap();
    let before = undo_steps(&s);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let (direct_w, direct_h, direct_count) = cells_and_copies(&mut s);
    assert_eq!((direct_w, direct_h), (w, h));
    assert!(direct_count > copies);
    assert!(s.journal.last().unwrap().1.get("repeaterExtent").is_none(), "{:?}", s.journal.last());
    assert_eq!(undo_steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();

    // Committing the preview records one step and keeps the explicit resize option.
    s.execute("object.repeater.options", &json!({"resizeChangesCount": false})).unwrap();
    let before = undo_steps(&s);
    s.begin_interaction("Transform").unwrap();
    s.preview("object.transform", &json!({"matrix": [2, 0, 0, 1, 0, 0], "repeaterExtent": true})).unwrap();
    s.commit_interaction().unwrap();
    let (wider_w, wider_h, wider) = cells_and_copies(&mut s);
    assert_eq!((wider_w, wider_h), (w, h));
    assert!(wider > copies, "{wider} copies from {copies}");
    assert_eq!(s.journal.last().unwrap().1["repeaterExtent"], json!(true), "the journal keeps the choice");
    assert_eq!(undo_steps(&s), before + 1);

    // Transform Again uses the committed resize option with the Repeater's own off.
    s.execute("object.transformAgain", &json!({})).unwrap();
    let (again_w, _, again) = cells_and_copies(&mut s);
    assert!(again_w == w && again > wider, "{again} copies of {again_w}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (w, h, copies));

    // Transform Each uses the option, and Transform Again with the parameter set to false scales the whole Repeater.
    s.execute("object.repeater.options", &json!({"resizeChangesCount": true})).unwrap();
    s.execute("object.transformEach", &json!({"scaleH": 200, "scaleV": 100})).unwrap();
    let (each_w, _, each) = cells_and_copies(&mut s);
    assert!(each_w == w && each > copies, "{each} copies of {each_w}");
    s.execute("object.transformAgain", &json!({"repeaterExtent": false})).unwrap();
    assert_eq!(cells_and_copies(&mut s).0, 2.0 * w);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let err = s.execute("object.transformEach", &json!({"scaleH": 200, "repeaterExtent": "yes"})).unwrap_err().to_string();
    assert!(err.contains("repeaterExtent"), "{err}");

    // A replayed step without the param follows the option too.
    s.replay("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (direct_w, direct_h, direct_count));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (w, h, copies));

    // Smaller through the Transform panel's width: fewer copies of the same size.
    s.execute("object.setBounds", &json!({"width": 50})).unwrap();
    let (narrow_w, _, narrow) = cells_and_copies(&mut s);
    assert!(narrow_w == w && narrow < copies, "{narrow} copies of {narrow_w}");
    s.execute("edit.undo", &json!({})).unwrap();

    // A scale that keeps the area still keeps the cells.
    s.execute("object.transform", &json!({"matrix": [2.0, 0.0, 0.0, 0.5, 0.0, 0.0]})).unwrap();
    assert_eq!(cells_and_copies(&mut s).0, w);
    s.execute("edit.undo", &json!({})).unwrap();

    let t = 30_f64.to_radians();
    let stretch = Affine::rotate(t) * Affine::scale_non_uniform(2.0, 1.0) * Affine::rotate(-t);
    s.execute("object.transform", &json!({"matrix": stretch.as_coeffs()})).unwrap();
    let (turned_w, turned_h, turned_count) = cells_and_copies(&mut s);
    assert!(turned_w == w && turned_h == h && turned_count > copies, "{turned_count} copies of {turned_w} by {turned_h}");
    s.execute("edit.undo", &json!({})).unwrap();

    // The param takes precedence over the option, and must be true or false.
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "repeaterExtent": false})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies));
    s.execute("edit.undo", &json!({})).unwrap();
    let err = s.execute("object.scale", &json!({"sx": 200, "repeaterExtent": "yes"})).unwrap_err().to_string();
    assert!(err.contains("repeaterExtent"), "{err}");
    assert_eq!(cells_and_copies(&mut s), (w, h, copies));

    // A turn still turns the whole Repeater.
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let angle = info(&mut s)["angle"].as_f64().unwrap();
    assert!((angle.rem_euclid(180.0) - 150.0).abs() < 1e-6, "{angle}");
    assert!(s.journal.last().unwrap().1.get("repeaterExtent").is_none(), "{:?}", s.journal.last());
    for (command, params) in [("object.reflect", json!({"axis": "vertical"})), ("object.shear", json!({"angle": 20, "axis": "horizontal"}))] {
        s.execute(command, &params).unwrap();
        assert!(s.journal.last().unwrap().1.get("repeaterExtent").is_none(), "{:?}", s.journal.last());
    }
}

/// A Repeater listed twice in `ids` resizes its boundary once, or with `copy` once in each of two copies, and
/// its Copy Rotation keeps turning every copy as far as before.
#[test]
fn a_repeater_listed_twice_resizes_its_boundary_once_and_keeps_its_copy_rotation() {
    for copy in [false, true] {
        let mut s = session();
        shapes(&mut s);
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"copyRotation": 30})).unwrap());
        let (w, h, copies) = cells_and_copies(&mut s);
        // The width of the boundary, and what each copy does to the shape apart from moving it.
        let layout = |s: &Session, id: NodeId| {
            let doc = &s.doc().unwrap().doc;
            let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("a Repeat") };
            let turns: Vec<_> = spec.transforms(Some(doc)).iter().map(|m| m.as_coeffs()[..4].to_vec()).collect();
            (spec.boundary().unwrap().geometric_bounds().unwrap().width(), turns)
        };
        let (width, turns) = layout(&s, repeater);
        assert!((turns[0][1] - 0.5).abs() < 1e-9, "each copy turns 30 degrees clockwise: {:?}", turns[0]);

        let params = json!({"ids": [repeater.0, repeater.0], "matrix": [2, 0, 0, 1, 0, 0], "copy": copy, "repeaterExtent": true});
        let ids = s.execute("object.transform", &params).unwrap()["ids"].as_array().unwrap().clone();
        assert_eq!(ids.len(), if copy { 2 } else { 1 });
        for id in ids {
            let id = NodeId(id.as_u64().unwrap());
            let (wider, resized) = layout(&s, id);
            assert!((wider - 2.0 * width).abs() < 1e-9, "copy {copy}: {wider} from {width}");
            assert!(resized.len() > turns.len(), "copy {copy}: {} copies from {}", resized.len(), turns.len());
            assert!(resized.iter().flat_map(|m| m.iter().zip(&turns[0])).all(|(a, b)| (a - b).abs() < 1e-9), "copy {copy}: {resized:?}");
            select(&mut s, &[id]);
            assert_eq!(info(&mut s)["copyRotation"], json!(30.0));
            let (resized_w, resized_h, count) = cells_and_copies(&mut s);
            assert!((resized_w, resized_h) == (w, h) && count > copies, "copy {copy}: {count} copies from {copies}");
        }
    }
}

#[test]
fn preview_bounds_below_one_copy_keeps_the_repeater_boundary_wide() {
    let mut s = session();
    shapes(&mut s);
    s.execute("prefs.set", &json!({"values": {"usePreviewBounds": true, "repeaterResizeChangesCount": true}})).unwrap();
    s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
    let (w, h, _) = cells_and_copies(&mut s);
    let boundary = NodeId(info(&mut s)["boundary"].as_u64().unwrap());
    let outcome = |s: &mut Session| {
        let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        let (cell_w, cell_h, _) = cells_and_copies(s);
        (width, cell_w, cell_h)
    };
    // One column still draws at the preview floor, so it ties the wider search result.
    let params = json!({"width": 5, "basis": "page", "proportional": true, "strokes": true});

    s.begin_interaction("Transform").unwrap();
    s.preview("object.setBounds", &params).unwrap();
    let preview = outcome(&mut s);
    s.cancel_interaction().unwrap();

    s.execute("object.setBounds", &params).unwrap();
    let applied = outcome(&mut s);
    let kept_boundary_and_cells = |(width, cell_w, cell_h)| width > 1.0 && (cell_w, cell_h) == (w, h);
    assert!(kept_boundary_and_cells(preview) && kept_boundary_and_cells(applied), "preview {preview:?}, applied {applied:?}");
}

#[test]
fn set_bounds_below_one_copy_keeps_a_wider_and_taller_repeater_boundary() {
    for preview in [false, true] {
        for params in [json!({"width": 0.01, "basis": "page", "proportional": true}), json!({"width": 0.01, "height": 0.01, "basis": "page"})] {
            let mut s = session();
            let (boundary, _) = shapes(&mut s);
            s.execute("prefs.set", &json!({"values": {"usePreviewBounds": preview, "repeaterResizeChangesCount": true}})).unwrap();
            s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
            let (w, h, _) = cells_and_copies(&mut s);

            s.execute("object.setBounds", &params).unwrap();

            let bounds = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
            let (cell_w, cell_h, copies) = cells_and_copies(&mut s);
            // The next centers enter at a boundary size of 25 points. The kept size is
            // above a quarter and at most half of that size on each axis.
            assert!(bounds.width() > 0.5 * w && bounds.height() > 0.5 * h, "Use Preview Bounds {preview}, {params}: boundary {bounds:?}");
            assert_eq!((cell_w, cell_h, copies), (w, h, 1), "Use Preview Bounds {preview}, {params}");
        }
    }
}

#[test]
fn set_bounds_keeps_one_repeater_column_after_pixel_snapping() {
    let mut s = session();
    let boundary = id_of(&s.execute("path.create", &json!({"d": "M0 0 L101 0 L101 10 L0 10 Z"})).unwrap());
    let tile = rect(&mut s, 0.0, 0.0, 14.2, 10.0);
    s.execute("paint.setStroke", &json!({"ids": [boundary.0, tile.0], "none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"ids": [boundary.0], "on": true})).unwrap();
    select(&mut s, &[boundary, tile]);
    s.execute(
        "object.repeater.make",
        &json!({"boundary": boundary.0, "clipped": false, "extentW": 14.2, "extentH": 10.0, "spaceX": -1.75, "spaceY": 2.5}),
    )
    .unwrap();
    assert_eq!(cells_and_copies(&mut s).2, 9);

    // The fit keeps a boundary about 12.43 points wide. The next probe is 24.85 points wide
    // and snaps to 25 points, drawing the center column and its two neighbors.
    s.execute("object.setBounds", &json!({"width": 14.0, "basis": "page", "repeaterExtent": true})).unwrap();

    let bounds = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
    assert_eq!((bounds.x0.fract(), bounds.x1.fract()), (0.0, 0.0), "{bounds:?}");
    assert_eq!(cells_and_copies(&mut s).2, 1, "{bounds:?}");
}

#[test]
fn set_bounds_keeps_the_prior_fit_when_the_larger_layout_exceeds_its_work_limit() {
    for (height, fits) in [(40, true), (4000, false)] {
        let mut s = session();
        let d = "M3.4375 -500 L3.5625 -500 L4.5625 500 L4.4375 500 Z M-3.5625 -500 L-3.4375 -500 L-4.4375 500 L-4.5625 500 Z";
        let boundary = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
        let tile = rect(&mut s, -0.5, -0.5, 1.0, 1.0);
        select(&mut s, &[boundary, tile]);
        let hidden = id_of(
            &s.execute(
                "object.repeater.make",
                &json!({"boundary": boundary.0, "clipped": false, "extentW": 0.5, "extentH": 0.5, "spaceX": 3.5, "spaceY": 0.5}),
            )
            .unwrap(),
        );

        let frame = rect(&mut s, -4.0, -0.5, 8.0, 1.0);
        let tile = rect(&mut s, -5.0, -0.5, 10.0, 1.0);
        select(&mut s, &[frame, tile]);
        let visible = id_of(&s.execute("object.repeater.make", &json!({"boundary": frame.0, "clipped": false, "spaceY": 4000})).unwrap());
        let tall = rect(&mut s, -1.0, -0.5, 2.0, 1.0);
        select(&mut s, &[hidden, visible, tall]);
        let group = id_of(&s.execute("object.group", &json!({})).unwrap());
        select(&mut s, &[hidden]);
        s.execute("object.hide", &json!({})).unwrap();
        select(&mut s, &[group]);
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
        let hidden_width = |s: &Session| s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        let before = hidden_width(&s);

        // The visible copy is ten points wide at each scale. Only the full-width candidate reaches
        // the hidden columns at plus and minus four. At the greater height the hidden strips scan
        // over a million empty rows before reaching the first copy.
        s.execute("object.setBounds", &json!({"basis": "page", "width": 2.5, "height": height, "repeaterExtent": true})).unwrap();

        let after = hidden_width(&s);
        if fits {
            assert!((after - before).abs() < 1e-6, "The boundary changed from {before} to {after}.");
        } else {
            assert!(after <= before / 2.0, "The boundary changed from {before} to {after}.");
        }
    }
}

#[test]
fn resizing_only_pattern_tiles_beside_a_grid_repeater_ignores_the_copy_count_preference() {
    let tiles = |copy_count: bool, params: &Value| {
        let mut s = session();
        let tile = rect(&mut s, 0.0, 0.0, 4.0, 4.0);
        select(&mut s, &[tile]);
        s.execute("object.pattern.make", &json!({"name": "Tiles", "width": 20, "height": 20})).unwrap();
        s.execute("object.pattern.done", &json!({})).unwrap();
        let filled = rect(&mut s, 40.0, 40.0, 10.0, 10.0);
        s.execute("paint.setFill", &json!({"swatch": "Tiles", "ids": [filled.0]})).unwrap();
        let (boundary, _) = shapes(&mut s);
        s.execute("prefs.set", &json!({"values": {"repeaterResizeChangesCount": copy_count}})).unwrap();
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());
        select(&mut s, &[repeater, filled]);
        let placement = |s: &Session| {
            let items = &s.doc().unwrap().doc.node(filled).unwrap().appearance.items;
            let tile = items.iter().find_map(|item| if let vectorcraft_color::Paint::Pattern { xf, .. } = item.paint() { Some(*xf) } else { None });
            tile.expect("the shape has a pattern fill")
        };
        let bounds = |s: &Session| s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
        let (before, boundary_before) = (placement(&s), bounds(&s));

        s.execute("object.setBounds", params).unwrap();

        assert_eq!(bounds(&s), boundary_before, "{params}");
        assert!(s.journal.last().unwrap().1.get("repeaterExtent").is_none(), "{:?}", s.journal.last());
        assert_ne!(placement(&s), before, "{params}");
        placement(&s)
    };
    for params in [
        json!({"width": 5, "basis": "page", "proportional": true, "objects": false, "patterns": true}),
        json!({"width": 5, "height": 5, "basis": "page", "objects": false, "patterns": true}),
    ] {
        assert_eq!(tiles(true, &params), tiles(false, &params), "{params}");
    }
}

#[test]
fn proportional_preview_bounds_smaller_than_fixed_stroke_margins_keep_the_repeater_open() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [square.0], "color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [square.0], "weight": 20})).unwrap();
    s.execute("prefs.set", &json!({"values": {"usePreviewBounds": true, "repeaterResizeChangesCount": true}})).unwrap();
    s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
    let (w, h, _) = cells_and_copies(&mut s);

    // The fixed stroke adds 20 points to the drawn width, so the closed form gives a scale of 0
    // for 5 points, and the minimum scale would leave the boundary 0.01 points wide.
    s.execute("object.setBounds", &json!({"width": 5, "basis": "page", "proportional": true, "strokes": false})).unwrap();

    let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
    let (cell_w, cell_h, copies) = cells_and_copies(&mut s);
    assert!(width > 1.0 && copies > 0 && (cell_w, cell_h) == (w, h), "boundary width {width}, cells {cell_w} by {cell_h}, copies {copies}");
}

#[test]
fn preview_bounds_retry_at_unchanged_size_when_the_repeater_seed_has_no_copies() {
    for params in [
        json!({"width": 5, "basis": "page", "proportional": true, "strokes": false}),
        json!({"width": 5, "height": 5, "basis": "page", "strokes": false}),
    ] {
        let mut s = session();
        let outer = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let inner = rect(&mut s, 40.0, 40.0, 20.0, 20.0);
        select(&mut s, &[outer, inner]);
        let boundary = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
        let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        s.execute("paint.setStroke", &json!({"ids": [square.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [square.0], "weight": 20})).unwrap();
        s.execute("prefs.set", &json!({"values": {"usePreviewBounds": true, "repeaterResizeChangesCount": true}})).unwrap();
        select(&mut s, &[boundary, square]);
        s.execute("object.repeater.make", &json!({"clipped": false})).unwrap();
        let (w, h, before) = cells_and_copies(&mut s);
        assert!(before > 0);

        // At the first trial scale, the only cell center within the outer contour lies in the hole.
        s.execute("object.setBounds", &params).unwrap();

        let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        let (cell_w, cell_h, copies) = cells_and_copies(&mut s);
        assert!(
            width > 1.0 && copies > 0 && (cell_w, cell_h) == (w, h),
            "{params}: boundary width {width}, cells {cell_w} by {cell_h}, copies {copies}"
        );
    }
}

#[test]
fn clipped_repeater_bounds_shrink_when_the_first_size_draws_nothing() {
    for proportional in [true, false] {
        let mut s = session();
        let d = "M8 48 L12 48 L12 52 L8 52 Z M88 48 L92 48 L92 52 L88 52 Z";
        let boundary = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
        let tile = rect(&mut s, 49.0, 49.0, 2.0, 2.0);
        s.execute("effect.apply", &json!({"ids": [tile.0], "effect": "path.offsetPath", "params": {"offset": 0.1}, "item": null})).unwrap();
        s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
        select(&mut s, &[boundary, tile]);
        s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": true, "extentW": 2, "extentH": 2, "spaceX": 38, "spaceY": 38}))
            .unwrap();
        assert!(cells_and_copies(&mut s).2 > 0);

        // A width near eight points puts both boundary pieces between columns. At the original size, each piece overlaps a cell.
        let params = json!({"width": 8.4, "basis": "page", "proportional": proportional, "strokes": true, "repeaterExtent": true});
        s.execute("object.setBounds", &params).unwrap();

        // The pieces start 84 points apart at their outer edges and must span about 78 points to reach both cells.
        let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        assert!(width < 82.0, "proportional {proportional}: {width}");
        assert!(cells_and_copies(&mut s).2 > 0);
    }
}

#[test]
fn a_zero_width_collapses_a_grid_repeater_boundary_instead_of_keeping_its_copies() {
    for (clipped, proportional) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut s = session();
        let (boundary, _) = shapes(&mut s);
        s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": clipped})).unwrap();

        s.execute("object.setBounds", &json!({"width": 0, "basis": "page", "proportional": proportional, "repeaterExtent": true})).unwrap();

        let width = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        assert!(width < 1.0, "clipped {clipped}, proportional {proportional}: {width}");
    }
}

#[test]
fn widening_a_horizontal_line_group_resizes_only_the_hidden_repeater_boundary() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": false})).unwrap();
    let (boundary, _) = shapes(&mut s);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": false})).unwrap());
    let line = id_of(&s.execute("shape.line", &json!({"x1": 20, "y1": 50, "x2": 40, "y2": 50})).unwrap());
    let group = id_of(&s.execute("object.group", &json!({"ids": [repeater.0, line.0]})).unwrap());
    s.execute("object.hide", &json!({"ids": [repeater.0]})).unwrap();
    select(&mut s, &[group]);

    let repeater_size = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(repeater).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
        let width = doc.node(boundary).unwrap().geometric_bounds().unwrap().width();
        ((grid.extent_w, grid.extent_h), width)
    };
    let (cells, width) = repeater_size(&s);

    s.execute("object.setBounds", &json!({"width": 40, "basis": "page", "repeaterExtent": true})).unwrap();

    let (resized_cells, resized_width) = repeater_size(&s);
    assert_eq!(resized_cells, cells);
    assert!(resized_width > width);
}

#[test]
fn zero_box_width_scales_a_turned_grid_repeater_whole() {
    let resize = |angle, extent: Option<bool>, replay| {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "repeaterResizeChangesCount", "value": true})).unwrap();
        let (boundary, _) = shapes(&mut s);
        s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": false})).unwrap();
        s.execute("object.rotate", &json!({"angle": angle})).unwrap();

        let mut params = json!({"width": 0, "basis": "box"});
        if let Some(extent) = extent {
            params["repeaterExtent"] = json!(extent);
        }
        if replay {
            s.replay("object.setBounds", &params).unwrap();
        } else {
            s.execute("object.setBounds", &params).unwrap();
            if extent.is_none() {
                assert_eq!(s.journal.last().unwrap().1["repeaterExtentDefault"], json!(true));
            }
        }

        let st = s.doc().unwrap();
        let Some(LastTransform::Matrix(_, options)) = &st.last_transform else { panic!("no transform to repeat") };
        assert_ne!(options["repeaterExtent"], json!(true));
        let bounds = st.doc.node(boundary).unwrap().geometric_bounds().unwrap();
        let (cell_w, cell_h, _) = cells_and_copies(&mut s);
        (bounds, cell_w, cell_h)
    };

    for angle in [15, 30, 75] {
        let whole = resize(angle, Some(false), false);
        assert_eq!(resize(angle, None, false), whole, "preference on at angle {angle}");
        assert_eq!(resize(angle, Some(true), false), whole, "angle {angle}");
        assert_eq!(resize(angle, Some(true), true), whole, "replay with the option at angle {angle}");
        assert_eq!(resize(angle, None, true), whole, "replay without the option at angle {angle}");
    }
}

#[test]
fn zero_width_preview_commits_the_same_grid_repeater_as_scaling_it_whole() {
    let preview_and_commit = |params: Value| {
        let mut s = session();
        let (boundary, _) = shapes(&mut s);
        s.execute("prefs.set", &json!({"key": "repeaterResizeChangesCount", "value": true})).unwrap();
        s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": false})).unwrap();

        s.begin_interaction("Transform").unwrap();
        s.preview("object.setBounds", &params).unwrap();
        s.commit_interaction().unwrap();

        let bounds = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
        let (cell_w, cell_h, _) = cells_and_copies(&mut s);
        (bounds, cell_w, cell_h)
    };

    let params = json!({"width": 0, "basis": "page"});
    let with_preference = preview_and_commit(params.clone());
    let mut whole = params;
    whole["repeaterExtent"] = json!(false);
    assert_eq!(with_preference, preview_and_commit(whole));
}

#[test]
fn proportional_bounds_preview_keeps_repeater_cells_when_width_overrides_zero_height() {
    let resize = |preview| {
        let mut s = session();
        let (boundary, _) = shapes(&mut s);
        s.execute("object.repeater.make", &json!({"boundary": boundary.0, "clipped": true})).unwrap();
        let (w, h, _) = cells_and_copies(&mut s);
        let params = json!({"width": 50, "height": 0, "proportional": true, "basis": "page", "repeaterExtent": true});

        if preview {
            s.begin_interaction("Transform").unwrap();
            s.preview("object.setBounds", &params).unwrap();
            s.commit_interaction().unwrap();
        } else {
            s.execute("object.setBounds", &params).unwrap();
        }

        let (cell_w, cell_h, _) = cells_and_copies(&mut s);
        assert_eq!((cell_w, cell_h), (w, h));
        s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap()
    };

    assert_eq!(resize(true), resize(false));
}

#[test]
fn reflected_preview_bounds_keep_the_same_fit_with_repeater_extent_on_or_off() {
    let preview = |changes_count| {
        let mut s = session();
        let (boundary, square) = shapes(&mut s);
        s.execute("paint.setStroke", &json!({"ids": [square.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [square.0], "weight": 20})).unwrap();
        s.execute("prefs.set", &json!({"values": {"usePreviewBounds": true, "repeaterResizeChangesCount": changes_count}})).unwrap();
        s.execute("object.repeater.make", &json!({"clipped": false, "spaceX": 5, "spaceY": 5})).unwrap();

        // A reflection transforms the whole Repeater, so both fits match. The height asked for is
        // below the margins of the stroke, which does not scale, so the previewed height ends at
        // the minimum scale.
        s.begin_interaction("Transform").unwrap();
        s.preview("object.setBounds", &json!({"width": -60, "height": 5, "basis": "page", "strokes": false})).unwrap();

        let bounds = s.doc().unwrap().doc.node(boundary).unwrap().geometric_bounds().unwrap();
        let (cell_w, cell_h, copies) = cells_and_copies(&mut s);
        ([bounds.width(), bounds.height(), cell_w, cell_h], copies)
    };

    let (off, off_copies) = preview(false);
    let (on, on_copies) = preview(true);
    let difference = off.into_iter().zip(on).map(|(off, on)| (off - on).abs()).sum::<f64>();
    assert!(difference < 1e-6, "off {off:?}, on {on:?}");
    assert_eq!(off_copies, on_copies);
}

/// Set Length scales a Repeater whole with the copy count preference on, so its paths reach the length.
#[test]
fn set_length_scales_a_repeater_whole_with_the_copy_count_preference_on() {
    let mut s = session();
    shapes(&mut s);
    s.execute("prefs.set", &json!({"values": {"repeaterResizeChangesCount": true}})).unwrap();
    s.execute("object.repeater.make", &json!({})).unwrap();
    let length = s.selection_path_length().unwrap();
    let (cell_w, cell_h, copies) = cells_and_copies(&mut s);

    let reply = s.execute("object.setLength", &json!({"length": length * 2.0})).unwrap();

    let reached = reply["length"].as_f64().unwrap();
    assert!((reached - length * 2.0).abs() < 1e-3, "{length} became {reached}");
    let (scaled_w, scaled_h, scaled_copies) = cells_and_copies(&mut s);
    assert!((scaled_w - cell_w * 2.0).abs() < 1e-3 && (scaled_h - cell_h * 2.0).abs() < 1e-3, "{cell_w} by {cell_h} became {scaled_w} by {scaled_h}");
    assert_eq!(scaled_copies, copies);
    assert!(s.execute("object.setLength", &json!({"length": length, "repeaterExtent": true})).is_err());
}

#[test]
fn proportional_set_bounds_shrinks_an_oversized_repeater_plateau() {
    for preview in [true, false] {
        let mut s = session();
        let boundary = rect(&mut s, 0.0, 0.0, 74.0, 74.0);
        let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        s.execute("paint.setStroke", &json!({"ids": [square.0], "none": true})).unwrap();
        select(&mut s, &[boundary, square]);
        s.execute("prefs.set", &json!({"values": {"usePreviewBounds": preview, "repeaterResizeChangesCount": true}})).unwrap();
        let repeater = id_of(&s.execute("object.repeater.make", &json!({"clipped": false})).unwrap());

        // The centered grid draws 60 points across, and each pair of columns added draws 25 more.
        // The scale of 82 / 60 puts the boundary just above 100 points, where the grid draws 110
        // points across; the 85 and 60 point widths are both nearer 82.
        let target = 82.0;
        s.execute("object.setBounds", &json!({"width": target, "basis": "page", "proportional": true, "strokes": true})).unwrap();

        let width = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[repeater], true).unwrap().width();
        assert!((width - target).abs() < 110.0 - target, "Use Preview Bounds {preview}: the drawn width was {width}");
    }
}
