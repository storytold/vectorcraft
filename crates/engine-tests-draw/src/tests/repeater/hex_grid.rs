use super::*;

/// The height of a regular hexagon 20 points across its flats, with a corner at the top.
const HEXAGON_HEIGHT: f64 = 23.094_010_767_585_03;

/// A Repeater of a `w` by `h` source over a 100 point boundary, made with `options` and selected.
fn repeater(s: &mut Session, w: f64, h: f64, options: Value) -> NodeId {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let source = rect(s, 0.0, 0.0, w, h);
    select(s, &[boundary, source]);
    id_of(&s.execute("object.repeater.make", &options).unwrap())
}

fn num(info: &Value, key: &str) -> f64 {
    info[key].as_f64().unwrap()
}

/// Checks the numbers of `info` against `expected`, to rounding.
fn assert_numbers(info: &Value, expected: &[(&str, f64)]) {
    for (key, value) in expected {
        assert!((num(info, key) - value).abs() < 1e-9, "{key}: {} is not {value}", info[key]);
    }
}

#[test]
fn a_hex_grid_places_each_copy_at_one_distance_from_its_six_neighbors() {
    let mut s = session();
    let id = repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"clipped": false, "hexGrid": "auto", "hexGap": 1}));
    let i = info(&mut s);
    assert_eq!((i["hexGrid"].clone(), i["hexGap"].clone()), (json!("auto"), json!(1.0)));
    let doc = &s.doc().unwrap().doc;
    let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("a Repeat") };
    let source = spec.repeated()[0].geometric_bounds().unwrap().center();
    let centers: Vec<_> = spec.transforms(Some(doc)).iter().map(|m| *m * source).collect();
    let middle = craft_geom::Point::new(50.0, 50.0);
    let from = centers.iter().min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle))).unwrap();
    let mut near: Vec<f64> = centers.iter().map(|p| p.distance(*from)).collect();
    near.sort_by(f64::total_cmp);
    assert!(near[1..7].iter().all(|d| (d - 21.0).abs() < 1e-9) && near[7] > 30.0, "{near:?}");
}

#[test]
fn turning_a_hex_grid_on_and_off_is_one_undo_step_each_and_saves() {
    let mut s = session();
    let id = repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"fixedTileCount": true}));
    let plain = info(&mut s);
    assert_eq!((plain["hexGrid"].clone(), plain.get("hexGap")), (json!("none"), None));
    let before = undo_steps(&s);
    s.execute("object.repeater.options", &json!({"hexGrid": "hexByRow"})).unwrap();
    let on = info(&mut s);
    assert_numbers(&on, &[("spaceX", 0.0), ("spaceY", -HEXAGON_HEIGHT / 4.0), ("shiftX", 50.0), ("shiftY", 0.0), ("hexGap", 0.0)]);
    assert_eq!(on["fixedTileCount"], json!(false));
    assert_eq!(undo_steps(&s), before + 1);

    // The options it reports, given back, change nothing.
    let mut same = on.clone();
    same.as_object_mut().unwrap().retain(|key, _| {
        ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "hexGrid", "hexGap", "angle", "fixedTileCount"].contains(&key.as_str())
    });
    assert_eq!(s.execute("object.repeater.options", &same).unwrap()["changed"], 0);
    assert_eq!(undo_steps(&s), before + 1);

    let saved = serde_json::to_vec(&s.doc().unwrap().doc).unwrap();
    let reopened: Document = serde_json::from_slice(&saved).unwrap();
    assert_eq!(reopened.node(id).unwrap().kind, s.doc().unwrap().doc.node(id).unwrap().kind);

    // Off, the spacing it left stays.
    s.execute("object.repeater.options", &json!({"hexGrid": "none"})).unwrap();
    let off = info(&mut s);
    assert_eq!((off["hexGrid"].clone(), off["spaceY"].clone(), off["shiftX"].clone()), (json!("none"), on["spaceY"].clone(), json!(50.0)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s), on);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s), plain);
}

/// The cell is the size of a copy: one extent sets the size and both hold the copy inside them.
#[test]
fn the_cell_of_a_hex_grid_keeps_the_sources_proportions() {
    let mut s = session();
    repeater(&mut s, 20.0, 10.0, json!({"extentW": 40, "extentH": 40, "hexGrid": "auto"}));
    let extents = |s: &mut Session| (num(&info(s), "extentW"), num(&info(s), "extentH"));
    assert_eq!(extents(&mut s), (40.0, 20.0));
    s.execute("object.repeater.options", &json!({"extentH": 30})).unwrap();
    assert_eq!(extents(&mut s), (60.0, 30.0));
    s.execute("object.repeater.options", &json!({"extentW": 20})).unwrap();
    assert_eq!(extents(&mut s), (20.0, 10.0));
    // Wider than it is tall, so by column: the columns are three quarters of the width apart.
    assert_numbers(&info(&mut s), &[("spaceX", -5.0), ("spaceY", 0.0), ("shiftX", 0.0), ("shiftY", 50.0)]);
    // Turned a quarter, the cell is taller than it is wide along the grid's axes.
    s.execute("object.repeater.options", &json!({"angle": 90})).unwrap();
    assert_numbers(&info(&mut s), &[("extentW", 10.0), ("extentH", 20.0), ("spaceX", 0.0), ("spaceY", -5.0), ("shiftX", 50.0), ("shiftY", 0.0)]);
}

/// Another geometry can measure the art in another frame, so the cell is fitted again on the way back.
#[test]
fn a_hex_grid_fits_its_cell_again_after_another_geometry() {
    let mut s = session();
    repeater(&mut s, 20.0, 10.0, json!({"hexGrid": "auto"}));
    s.execute("object.repeater.options", &json!({"geometry": "offsetPath", "pathOptions": {"rotateByPath": true}})).unwrap();
    s.execute("object.repeater.options", &json!({"angle": 90})).unwrap();
    s.execute("object.repeater.options", &json!({"geometry": "grid"})).unwrap();
    assert_numbers(&info(&mut s), &[("extentW", 10.0), ("extentH", 20.0), ("spaceY", -5.0), ("shiftX", 50.0), ("shiftY", 0.0)]);
}

/// Rotating copies by the path measures the art across its own axes, and leaving that off turns the frame by the angle.
#[test]
fn a_hex_grid_fits_its_cell_again_when_a_path_option_turns_the_frame() {
    let mut s = session();
    repeater(&mut s, 20.0, 10.0, json!({"hexGrid": "auto", "angle": 90, "geometry": "offsetPath", "pathOptions": {"rotateByPath": true}}));
    assert_numbers(&info(&mut s), &[("extentW", 20.0), ("extentH", 10.0)]);
    s.execute("object.repeater.options", &json!({"pathOptions": {"rotateByPath": false}})).unwrap();
    assert_numbers(&info(&mut s), &[("extentW", 10.0), ("extentH", 20.0), ("spaceY", -5.0), ("shiftX", 50.0), ("shiftY", 0.0)]);
}

#[test]
fn shapes_without_a_size_refuse_a_hex_grid() {
    let mut s = session();
    let id = repeater(&mut s, 20.0, 10.0, json!({}));
    s.edit("Empty the source", |doc, _| {
        if let NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind {
            for node in &mut spec.source {
                let node = std::sync::Arc::make_mut(node);
                if node.geometric_bounds().is_some_and(|b| b.width() < 100.0) {
                    node.kind = NodeKind::Group { children: Vec::new(), clip: false };
                }
            }
        }
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let err = s.execute("object.repeater.options", &json!({"hexGrid": "auto"})).unwrap_err().to_string();
    assert!(err.contains("no size to fit a hex grid to"), "{err}");
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn spacing_of_its_own_turns_a_hex_grid_off() {
    for own in [json!({"spaceX": 4}), json!({"spaceY": 4}), json!({"shiftX": 25}), json!({"shiftY": 25}), json!({"fixedTileCount": true})] {
        let mut s = session();
        repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"hexGrid": "auto", "hexGap": 2}));
        let before = info(&mut s);
        s.execute("object.repeater.options", &own).unwrap();
        let after = info(&mut s);
        assert_eq!(after["hexGrid"], json!("none"), "{own}");
        for key in ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "fixedTileCount"] {
            let expected = own.get(key).unwrap_or(&before[key]);
            assert_eq!(after[key].as_f64(), expected.as_f64(), "{own}: {key}");
            assert_eq!(after[key].as_bool(), expected.as_bool(), "{own}: {key}");
        }
    }
}

#[test]
fn hex_grid_options_that_do_not_fit_together_are_refused() {
    let mut s = session();
    repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"hexGrid": "hexByRow", "hexGap": 2}));
    let refused = |s: &mut Session, options: Value, why: &str| {
        let doc = s.doc().unwrap().doc.clone();
        let err = s.execute("object.repeater.options", &options).unwrap_err().to_string();
        assert!(err.contains(why), "{options}: {err}");
        assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc), "{options}");
    };
    for bad in [json!("hex"), json!(true), json!(null)] {
        refused(&mut s, json!({"hexGrid": bad}), "hexGrid must be");
    }
    refused(&mut s, json!({"hexGap": "2"}), "`hexGap` must be a number");
    refused(&mut s, json!({"hexGrid": "auto", "spaceX": 9}), "hexGrid sets spaceX");
    refused(&mut s, json!({"hexGrid": "auto", "shiftY": 50}), "hexGrid sets spaceX");
    refused(&mut s, json!({"hexGrid": "auto", "fixedTileCount": true}), "fixedTileCount cannot be on");
    refused(&mut s, json!({"hexGap": 1, "spaceX": 9}), "hexGap needs a hex grid");
    refused(&mut s, json!({"hexGap": 1, "hexGrid": "none"}), "hexGap needs a hex grid");
    // By row the gap adds to the width, 20, and by column to the height.
    refused(&mut s, json!({"hexGap": -20}), "hexGap must be above");
    refused(&mut s, json!({"extentW": 2, "hexGap": -2}), "hexGap must be above");
    refused(&mut s, json!({"hexGrid": "hexByColumn", "hexGap": -HEXAGON_HEIGHT}), "hexGap must be above");
    s.execute("object.repeater.options", &json!({"hexGap": -15})).unwrap();
    assert_numbers(&info(&mut s), &[("spaceX", -15.0)]);
    s.execute("object.repeater.options", &json!({"hexGrid": "none"})).unwrap();
    refused(&mut s, json!({"hexGap": 1}), "hexGap needs a hex grid");
}

/// The larger cell that a crowded default grid falls back to does not replace a hex grid's.
#[test]
fn a_crowded_hex_grid_keeps_its_cell() {
    let mut s = session();
    repeater(&mut s, 0.02, 1.0, json!({"clipped": false, "hexGrid": "auto", "hexGap": 0.02}));
    assert_numbers(&info(&mut s), &[("extentW", 0.02), ("extentH", 1.0), ("spaceX", 0.02)]);
}

/// Pasted geometry fits its cell to the shapes it is pasted on, inside the copied cell.
#[test]
fn pasted_hex_geometry_fits_the_shapes_it_lands_on() {
    let mut s = session();
    let from = repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"hexGrid": "auto", "hexGap": 2}));
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": from.0})).unwrap();
    let steps = undo_steps(&s);
    assert_eq!(s.execute("object.repeater.geometry.paste", &json!({"id": from.0, "data": packet})).unwrap()["changed"], false);
    assert_eq!(undo_steps(&s), steps);
    let to = repeater(&mut s, 40.0, 20.0, json!({}));
    s.execute("object.repeater.geometry.paste", &json!({"id": to.0, "data": packet})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["id"].clone(), i["hexGrid"].clone(), i["hexGap"].clone()), (json!(to.0), json!("auto"), json!(2.0)));
    assert_numbers(&i, &[("extentW", 20.0), ("extentH", 10.0), ("spaceY", 2.0), ("shiftX", 0.0), ("shiftY", 50.0)]);
}

/// A make that starts from settings with a hex grid fits it to the shapes it repeats. `hexGrid: "none"` keeps their cell.
#[test]
fn a_make_that_starts_from_a_hex_grid_fits_it_to_the_new_shapes() {
    let mut s = session();
    let from = repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"hexGrid": "auto", "hexGap": 2}));
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": from.0})).unwrap();
    s.execute("prefs.set", &json!({"key": "repeaterLastSettings", "value": true})).unwrap();
    for start in [json!({}), json!({"data": packet})] {
        repeater(&mut s, 40.0, 20.0, start);
        let i = info(&mut s);
        assert_eq!((i["hexGrid"].clone(), i["hexGap"].clone()), (json!("auto"), json!(2.0)));
        assert_numbers(&i, &[("extentW", 20.0), ("extentH", 10.0), ("spaceY", 2.0), ("shiftX", 0.0), ("shiftY", 50.0)]);
    }
    repeater(&mut s, 40.0, 20.0, json!({"data": packet, "hexGrid": "none"}));
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("none"));
    assert_numbers(&i, &[("extentW", 20.0), ("extentH", HEXAGON_HEIGHT), ("shiftX", 50.0)]);
}

/// A symbol whose art was edited no longer has the size its instances were placed at. A hex grid fits its cell to the
/// art and draws the copies at the cell's size, while a grid without one keeps fitting the size of the instance.
#[test]
fn a_hex_grid_fits_the_art_of_symbol_instances() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 10.0, 20.0);
    let source = id_of(&s.execute("symbol.new", &json!({"name": "Edited", "ids": [art.0]})).unwrap());
    // The art becomes half as wide and one and a half times as tall: 5 by 30 where it is placed.
    s.edit("Edit the symbol", |doc, _| {
        let symbol = doc.symbols.iter_mut().find(|symbol| symbol.name == "Edited").unwrap();
        std::sync::Arc::make_mut(&mut symbol.art).transform(craft_geom::Affine::scale_non_uniform(0.5, 1.5), false);
        Ok(())
    })
    .unwrap();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    select(&mut s, &[boundary, source]);
    let id = id_of(&s.execute("object.repeater.make", &json!({"clipped": false, "extentW": 10, "extentH": 10})).unwrap());
    // How much a copy is scaled.
    let scale = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("a Repeat") };
        spec.transforms(Some(doc))[0].as_coeffs()[0]
    };
    assert!((scale(&s) - 0.5).abs() < 1e-9, "10 by 20 fits a 10 point cell at half its size: {}", scale(&s));

    // Turned on, the hex grid keeps the size of the copies.
    s.execute("object.repeater.options", &json!({"hexGrid": "auto"})).unwrap();
    assert_numbers(&info(&mut s), &[("extentW", 2.5), ("extentH", 15.0), ("shiftX", 50.0), ("shiftY", 0.0)]);
    assert!((scale(&s) - 0.5).abs() < 1e-9, "{}", scale(&s));
    // Turned a quarter, the frame measures the art on its side.
    s.execute("object.repeater.options", &json!({"extentW": 5, "angle": 90})).unwrap();
    assert_numbers(&info(&mut s), &[("extentW", 5.0), ("extentH", 5.0 / 6.0), ("shiftX", 0.0), ("shiftY", 50.0)]);
    assert!((scale(&s) - 1.0 / 6.0).abs() < 1e-9, "{}", scale(&s));

    // Turned off, by an option or by a stretch, it leaves the copies at their size.
    for (command, params) in [("object.repeater.options", json!({"hexGrid": "none"})), ("object.scale", json!({"sx": 200, "sy": 100}))] {
        s.execute(command, &params).unwrap();
        assert_eq!(info(&mut s)["hexGrid"], json!("none"), "{command}");
        assert!((scale(&s) - 1.0 / 6.0).abs() < 1e-9, "{command}: {}", scale(&s));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(info(&mut s)["hexGrid"], json!("auto"), "{command} undone");
    }
}

#[test]
fn replacing_a_hex_grid_source_refits_the_cell_and_spacing() {
    let mut s = session();
    let art = rect(&mut s, 0.0, 0.0, 10.0, 20.0);
    s.execute("symbol.new", &json!({"name": "Tall", "ids": [art.0]})).unwrap();
    let id = repeater(&mut s, 20.0, 10.0, json!({"hexGrid": "auto", "hexGap": 2}));
    let before = info(&mut s);
    let sources = s.execute("object.repeater.sources", &json!({"id": id.0})).unwrap();
    let source = sources["sources"][0]["id"].clone();
    let steps = undo_steps(&s);
    let replace = json!({"id": id.0, "action": "replace", "source": source, "symbol": "Tall"});
    let after = s.execute("object.repeater.editSources", &replace).unwrap();
    assert_eq!(after["sources"][0]["symbol"], "Tall");
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], "auto");
    assert_numbers(
        &i,
        &[
            ("extentW", 5.0),
            ("extentH", 10.0),
            ("spaceX", 2.0),
            ("spaceY", 7.5 + 3f64.sqrt() - 10.0),
            ("shiftX", 50.0),
            ("shiftY", 0.0),
            ("hexGap", 2.0),
        ],
    );
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.execute("object.repeater.editSources", &replace).unwrap(), after);
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(info(&mut s), before);
    assert_eq!(s.execute("object.repeater.sources", &json!({"id": id.0})).unwrap(), sources);
}

/// A regular hexagon 20 points across its flats, turned clockwise by `turn` degrees from one with a corner at the top.
fn hexagon(s: &mut Session, turn: f64) -> NodeId {
    id_of(&s.execute("shape.polygon", &json!({"cx": 50, "cy": 50, "radius": HEXAGON_HEIGHT / 2.0, "rotation": turn})).unwrap())
}

/// A Repeater of a hexagon turned by `turn` over a 100 point boundary, made with `options` and selected.
fn hexagon_repeater(s: &mut Session, turn: f64, options: &Value) -> NodeId {
    let boundary = rect(s, 0.0, 0.0, 100.0, 100.0);
    let source = hexagon(s, turn);
    select(s, &[boundary, source]);
    id_of(&s.execute("object.repeater.make", options).unwrap())
}

/// Replace the shape that the Repeater `id` repeats with the shape of `art`, as editing it in place does.
fn reshape(s: &mut Session, id: NodeId, art: NodeId) {
    let kind = s.doc().unwrap().doc.node(art).unwrap().kind.clone();
    s.edit("Edit Artwork", |doc, _| {
        let NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind else { panic!("a Repeat") };
        std::sync::Arc::make_mut(&mut spec.source[0]).kind = kind;
        Ok(())
    })
    .unwrap();
    select(s, &[id]);
}

/// The six copies around the middle one are the hexagon's width and the gap away, and no copy is turned or scaled.
#[test]
fn a_hex_grid_that_matches_its_shape_reads_the_hexagons_angle() {
    for (turn, angle) in [(0.0, 30.0), (15.0, 45.0), (30.0, 0.0), (47.0, 17.0)] {
        let mut s = session();
        let id = hexagon_repeater(&mut s, turn, &json!({"clipped": false, "hexGrid": "matchShape", "hexGap": 1}));
        let i = info(&mut s);
        assert_eq!(i["hexGrid"], json!("matchShape"), "{turn}");
        assert_numbers(&i, &[("angle", angle), ("hexGap", 1.0), ("shiftX", 0.0), ("shiftY", 50.0)]);
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("a Repeat") };
        let copies = spec.transforms(Some(doc));
        for copy in &copies {
            let [a, b, c, d, ..] = copy.as_coeffs();
            assert!([a - 1.0, b, c, d - 1.0].iter().all(|v| v.abs() < 1e-9), "{turn}: {copy:?}");
        }
        let middle = craft_geom::Point::new(50.0, 50.0);
        let centers: Vec<_> = copies.iter().map(|m| *m * middle).collect();
        let from = centers.iter().min_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle))).unwrap();
        let mut near: Vec<f64> = centers.iter().map(|p| p.distance(*from)).collect();
        near.sort_by(f64::total_cmp);
        assert!(near[1..7].iter().all(|d| (d - 21.0).abs() < 1e-6) && near[7] > 30.0, "{turn}: {near:?}");
    }
}

#[test]
fn making_a_matched_hex_grid_requires_one_hexagon_path() {
    for grouped in [false, true] {
        let mut s = session();
        let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let first = hexagon(&mut s, 0.0);
        if grouped {
            let group = id_of(&s.execute("object.group", &json!({"ids": [first.0]})).unwrap());
            select(&mut s, &[boundary, group]);
        } else {
            let second = hexagon(&mut s, 15.0);
            select(&mut s, &[boundary, first, second]);
        }
        let st = s.doc().unwrap();
        let (doc, selection, steps) = (st.doc.clone(), st.selection.clone(), undo_steps(&s));
        let err = s.execute("object.repeater.make", &json!({"hexGrid": "matchShape"})).unwrap_err().to_string();
        assert!(err.contains("closed regular hexagon"), "grouped: {grouped}: {err}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc, doc);
        assert_eq!(st.selection, selection);
        assert_eq!(undo_steps(&s), steps);
    }
}

/// The options a matched hex grid reports change nothing when they are given back. Another angle makes it automatic,
/// unless the call also asks to match the shape.
#[test]
fn an_angle_of_its_own_ends_the_match() {
    let mut s = session();
    hexagon_repeater(&mut s, 15.0, &json!({"hexGrid": "matchShape", "hexGap": 1}));
    let mut same = info(&mut s);
    same.as_object_mut()
        .unwrap()
        .retain(|key, _| ["extentW", "extentH", "spaceX", "spaceY", "shiftX", "shiftY", "hexGrid", "hexGap", "angle"].contains(&key.as_str()));
    assert_eq!(s.execute("object.repeater.options", &same).unwrap()["changed"], 0);
    let err = s.execute("object.repeater.options", &json!({"hexGrid": "matchShape", "angle": 20})).unwrap_err().to_string();
    assert!(err.contains("matchShape sets angle"), "{err}");
    // A sixth of a turn puts the grid on itself.
    s.execute("object.repeater.options", &json!({"angle": 105})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 105.0)]);
    s.execute("object.repeater.options", &json!({"angle": 20})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("angle", 20.0), ("hexGap", 1.0)]);
}

/// A hexagon turned after the grid was set is read again with the next change to the hex grid, in one undo step. A
/// shape that is no hexagon any more leaves an automatic hex grid at the same angle, and is refused when asked for.
#[test]
fn a_matched_hex_grid_reads_an_edited_shape_again() {
    let mut s = session();
    let id = hexagon_repeater(&mut s, 0.0, &json!({"hexGrid": "matchShape"}));
    let turned = hexagon(&mut s, 47.0);
    reshape(&mut s, id, turned);
    assert_numbers(&info(&mut s), &[("angle", 30.0)]);
    let steps = undo_steps(&s);
    s.execute("object.repeater.options", &json!({"hexGap": 2})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 17.0), ("hexGap", 2.0)]);

    let square = rect(&mut s, 40.0, 40.0, 20.0, 20.0);
    reshape(&mut s, id, square);
    let err = s.execute("object.repeater.options", &json!({"hexGrid": "matchShape"})).unwrap_err().to_string();
    assert!(err.contains("closed regular hexagon"), "{err}");
    s.execute("object.repeater.options", &json!({"hexGap": 3})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("angle", 17.0), ("hexGap", 3.0)]);
}

/// Another geometry has an angle of its own, which the match leaves alone until the Grid geometry is back.
#[test]
fn a_matched_hex_grid_waits_for_the_grid_geometry() {
    let mut s = session();
    hexagon_repeater(&mut s, 15.0, &json!({"hexGrid": "matchShape"}));
    s.execute("object.repeater.options", &json!({"geometry": "spiral", "angle": 20})).unwrap();
    s.execute("object.repeater.options", &json!({"hexGap": 2})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 20.0), ("hexGap", 2.0)]);
    s.execute("object.repeater.options", &json!({"geometry": "grid"})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 45.0), ("hexGap", 2.0), ("shiftY", 50.0)]);
}

/// Settings with a matched hex grid read the angle of the next hexagon, and are automatic for another shape.
#[test]
fn a_make_that_starts_from_a_matched_hex_grid_reads_the_new_shape() {
    let mut s = session();
    let from = hexagon_repeater(&mut s, 0.0, &json!({"hexGrid": "matchShape", "hexGap": 2}));
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": from.0})).unwrap();
    hexagon_repeater(&mut s, 15.0, &json!({"data": packet}));
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 45.0), ("hexGap", 2.0)]);
    repeater(&mut s, 40.0, 20.0, json!({"data": packet}));
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("angle", 30.0), ("hexGap", 2.0)]);
}

#[test]
fn pasting_a_matched_hex_grid_reads_the_target_shape() {
    let mut s = session();
    let from = hexagon_repeater(&mut s, 0.0, &json!({"hexGrid": "matchShape", "hexGap": 2}));
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": from.0})).unwrap();

    let to = hexagon_repeater(&mut s, 15.0, &json!({}));
    s.execute("object.repeater.geometry.paste", &json!({"id": to.0, "data": packet})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("matchShape"));
    assert_numbers(&i, &[("angle", 45.0), ("hexGap", 2.0)]);

    let to = repeater(&mut s, 40.0, 20.0, json!({}));
    s.execute("object.repeater.geometry.paste", &json!({"id": to.0, "data": packet})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("angle", 30.0), ("hexGap", 2.0)]);
}

#[test]
fn adding_a_source_to_a_matched_hex_grid_keeps_its_angle_in_auto() {
    let mut s = session();
    let art = hexagon(&mut s, 15.0);
    s.execute("symbol.new", &json!({"name": "Hexagon", "ids": [art.0]})).unwrap();
    let id = hexagon_repeater(&mut s, 15.0, &json!({"hexGrid": "matchShape"}));
    let before = info(&mut s);
    assert_eq!(before["hexGrid"], json!("matchShape"));
    let after = s.execute("object.repeater.editSources", &json!({"id": id.0, "action": "add", "symbol": "Hexagon"})).unwrap();
    assert_eq!(after["sources"].as_array().unwrap().len(), 2);
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("angle", num(&before, "angle"))]);
}

/// Scaling the Repeater evenly keeps the hex grid. A stretch leaves plain spacing.
#[test]
fn scaling_a_repeater_carries_its_hex_grid() {
    let mut s = session();
    repeater(&mut s, 20.0, HEXAGON_HEIGHT, json!({"hexGrid": "auto", "hexGap": 2}));
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("auto"));
    assert_numbers(&i, &[("extentW", 40.0), ("hexGap", 4.0), ("spaceX", 4.0)]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let i = info(&mut s);
    assert_eq!(i["hexGrid"], json!("none"));
    assert_numbers(&i, &[("extentW", 80.0), ("spaceX", 8.0), ("shiftX", 50.0)]);
}
