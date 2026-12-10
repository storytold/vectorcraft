//! Always Export Group as Block Reference: groups written as blocks placed by INSERT entities.

use super::*;

/// The user blocks of a drawing (not model or paper space): each its name and the entities
/// between its BLOCK and its ENDBLK.
fn blocks(out: &DxfOutput) -> Vec<(String, Vec<Pairs>)> {
    let mut found: Vec<(String, Vec<Pairs>)> = vec![];
    let mut open = false;
    for o in section(&pairs(&out.bytes), "BLOCKS") {
        match kind(&o) {
            "BLOCK" => {
                found.push((get(&o, 2).unwrap_or_default().to_string(), vec![]));
                open = true;
            }
            "ENDBLK" => open = false,
            _ if open => found.last_mut().expect("a block").1.push(o),
            _ => {}
        }
    }
    found.retain(|(name, _)| !name.starts_with('*'));
    found
}

/// A filled square outside any group; the group `Frame` holding a stroked rectangle and the group
/// `Ring` holding a circle, on a second layer `Parts`.
fn grouped_doc() -> Document {
    let mut d = doc_with(|d| vec![path(d, shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), Paint::solid(Color::BLACK), Paint::None, 0.0)]);
    let parts = d.add_layer(Some("Parts"));
    let rect = path(&mut d, shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 60.0)), Paint::None, Paint::solid(Color::BLACK), 1.0);
    let circle = path(&mut d, shapes::ellipse(Rect::new(40.0, 20.0, 70.0, 50.0)), Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 1.0);
    let mut ring = Node::group(d.alloc_id(), vec![Arc::new(circle)]);
    ring.name = Some("Ring".into());
    let mut frame = Node::group(d.alloc_id(), vec![Arc::new(rect), Arc::new(ring)]);
    frame.name = Some("Frame".into());
    d.insert(Some(parts), usize::MAX, frame).unwrap();
    d
}

#[test]
fn groups_are_blocks_placed_by_inserts_in_every_version() {
    let d = grouped_doc();
    for v in DxfVersion::ALL {
        let out = export(&d, &DxfOptions { version: v, group_blocks: true, ..opts(&d) }).unwrap();
        let top = entities(&out);
        let inserts: Vec<&Pairs> = top.iter().filter(|e| kind(e) == "INSERT").collect();
        assert_eq!(inserts.len(), 1, "{v:?}: the outer group alone is placed in model space");
        // Before 2000, names are capitals, letters, digits and $-_ only.
        let long = v >= DxfVersion::R2000;
        let (frame, ring, parts, first) = if long { ("Frame", "Ring", "Parts", "Layer 1") } else { ("FRAME", "RING", "PARTS", "LAYER_1") };
        assert_eq!((get(inserts[0], 2), get(inserts[0], 8)), (Some(frame), Some(parts)), "{v:?}");
        assert!(top.iter().any(|e| kind(e) != "INSERT" && get(e, 8) == Some(first)), "{v:?}: the loose square stays in model space");
        let found = blocks(&out);
        let names: Vec<&str> = found.iter().map(|b| b.0.as_str()).collect();
        assert_eq!(names, [ring, frame], "{v:?}: the inner block comes first");
        let (ring_entities, frame_entities) = (&found[0].1, &found[1].1);
        assert!(!ring_entities.is_empty() && ring_entities.iter().all(|e| kind(e) != "INSERT"), "{v:?}: the circle is in its group's block");
        let nested: Vec<&Pairs> = frame_entities.iter().filter(|e| kind(e) == "INSERT").collect();
        assert_eq!(nested.len(), 1, "{v:?}: the inner group is placed inside the outer block");
        assert_eq!(get(nested[0], 2), Some(ring), "{v:?}");
        assert!(frame_entities.iter().any(|e| kind(e) != "INSERT"), "{v:?}: the rectangle is in the outer block");
        if v >= DxfVersion::R13 {
            // Each block's entities are owned by its BLOCK_RECORD, and the INSERTs by what holds them.
            let records = table(&out, "BLOCK_RECORD");
            let record = |name: &str| records.iter().find(|r| get(r, 2) == Some(name)).and_then(|r| get(r, 5).map(str::to_string));
            for (name, ents) in &found {
                let owner = record(name).unwrap_or_else(|| panic!("{v:?}: no BLOCK_RECORD for {name}"));
                // A polyline's vertices and its SEQEND are owned by the polyline.
                let owned: Vec<&Pairs> = ents.iter().filter(|e| !matches!(kind(e), "VERTEX" | "SEQEND")).collect();
                assert!(!owned.is_empty() && owned.iter().all(|e| get(e, 330) == Some(owner.as_str())), "{v:?}: {name}");
            }
            assert_eq!(get(inserts[0], 330).map(str::to_string), record("*Model_Space"), "{v:?}: the outer INSERT is in model space");
            assert_eq!(get(nested[0], 330).map(str::to_string), record(frame), "{v:?}: the inner INSERT is in the outer block");
        }
    }
}

#[test]
fn without_the_option_groups_are_written_as_their_contents() {
    let d = grouped_doc();
    let out = export(&d, &opts(&d)).unwrap();
    assert!(blocks(&out).is_empty());
    assert!(!kinds(&out).iter().any(|k| k == "INSERT"));
    let with = export(&d, &DxfOptions { group_blocks: true, ..opts(&d) }).unwrap();
    // The same entities are written, moved into blocks.
    let count = |o: &DxfOutput| {
        let drawn = |ents: &[Pairs]| ents.iter().filter(|e| kind(e) != "INSERT").count();
        drawn(&entities(o)) + blocks(o).iter().map(|b| drawn(&b.1)).sum::<usize>()
    };
    assert_eq!(count(&out), count(&with));
    assert_eq!(header(&pairs(&out.bytes), "$EXTMIN"), header(&pairs(&with.bytes), "$EXTMIN"));
    assert_eq!(header(&pairs(&out.bytes), "$EXTMAX"), header(&pairs(&with.bytes), "$EXTMAX"));
}

#[test]
fn blocks_read_back_at_the_place_their_group_was() {
    let d = grouped_doc();
    let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() };
    let plain = import(&export(&d, &opts(&d)).unwrap().bytes, &o).unwrap().document;
    let blocked = import(&export(&d, &DxfOptions { group_blocks: true, ..opts(&d) }).unwrap().bytes, &o).unwrap().document;
    let names: Vec<&str> = blocked.symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"Frame") && names.contains(&"Ring"), "{names:?}");
    let (a, b) = (plain.art_bounds().unwrap(), blocked.art_bounds().unwrap());
    assert!(close_to(&[a.x0, a.y0, a.x1, a.y1], &[b.x0, b.y0, b.x1, b.y1], 1e-6), "{a:?} against {b:?}");
}

#[test]
fn a_group_with_nothing_written_is_no_block_and_names_stay_unique() {
    let mut d = Document::new(200.0, 100.0);
    let layer = d.layers[0].id;
    let mut hidden = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
    hidden.visible = false;
    let empty = Node::group(d.alloc_id(), vec![Arc::new(hidden)]);
    d.insert(Some(layer), usize::MAX, empty).unwrap();
    for name in [Some("Part"), Some("part"), None, Some("*Model_Space")] {
        let p = path(&mut d, shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(p)]);
        g.name = name.map(str::to_string);
        d.insert(Some(layer), usize::MAX, g).unwrap();
    }
    let out = export(&d, &DxfOptions { group_blocks: true, ..opts(&d) }).unwrap();
    let names: Vec<String> = blocks(&out).into_iter().map(|b| b.0).collect();
    assert_eq!(names, ["Part", "part_2", "Group", "_Model_Space"], "the hidden-only group writes no block");
    assert_eq!(kinds(&out).iter().filter(|k| *k == "INSERT").count(), 4);
}
