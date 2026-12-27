//! A Repeater's Resize Changes Copy Count option (`resizeChangesCount`), and the preference that new Repeaters and
//! those saved before the option existed start with.

use super::*;

fn prefer(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "repeaterResizeChangesCount", "value": on})).unwrap();
}

/// The Repeater `id`'s own option, None when it has none.
fn own(s: &Session, id: NodeId) -> Option<bool> {
    let NodeKind::Repeat(spec) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
    grid.resize_changes_count
}

/// A selected Repeater with no option of its own, as a file saved before the option existed holds.
fn older(s: &mut Session) -> NodeId {
    shapes(s);
    let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    s.edit("Older file", |doc, _| {
        let NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.resize_changes_count = None;
        Ok(())
    })
    .unwrap();
    assert_eq!(own(s, id), None);
    id
}

fn last_params(s: &Session) -> Value {
    s.journal.last().unwrap().1.clone()
}

/// The commands that stretch the selected 100 point Repeater to twice its width.
fn stretches() -> [(&'static str, Value); 4] {
    [
        ("object.scale", json!({"sx": 200, "sy": 100})),
        ("object.transform", json!({"matrix": [2, 0, 0, 1, 0, 0]})),
        ("object.transformEach", json!({"scaleH": 200, "scaleV": 100})),
        ("object.setBounds", json!({"width": 200})),
    ]
}

#[test]
fn a_new_repeater_keeps_the_preference_it_was_made_with() {
    for on in [false, true] {
        for (command, params) in stretches() {
            let mut s = session();
            prefer(&mut s, on);
            shapes(&mut s);
            let id = id_of(&s.execute("object.repeater.make", &json!({"clipped": true})).unwrap());
            assert_eq!(own(&s, id), Some(on));
            assert_eq!(last_params(&s)["resizeChangesCount"], json!(on), "a replay makes the same Repeater");

            prefer(&mut s, !on);
            assert_eq!(info(&mut s)["resizeChangesCount"], json!(on), "a later change of the preference does not reach it");
            let (w, _, copies) = cells_and_copies(&mut s);
            s.execute(command, &params).unwrap();
            let (wide, _, count) = cells_and_copies(&mut s);
            assert_eq!((wide == w, count > copies), (on, on), "{command}, preference {on}: cells {w} to {wide}, copies {copies} to {count}");
            assert_eq!(own(&s, id), Some(on));
        }
    }
}

/// Start New Repeaters From the Last Settings takes the spacing of the last Repeater, not its resize option.
#[test]
fn a_repeater_from_the_last_settings_takes_the_preference() {
    for on in [false, true] {
        let mut s = session();
        s.execute("prefs.set", &json!({"key": "repeaterLastSettings", "value": true})).unwrap();
        shapes(&mut s);
        s.execute("object.repeater.make", &json!({"spaceX": 7, "resizeChangesCount": !on})).unwrap();
        prefer(&mut s, on);
        shapes(&mut s);
        let id = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
        assert_eq!(info(&mut s)["spaceX"], json!(7.0));
        assert_eq!(own(&s, id), Some(on));

        let params = last_params(&s);
        s.execute("edit.undo", &json!({})).unwrap();
        prefer(&mut s, !on);
        let id = id_of(&s.replay("object.repeater.make", &params).unwrap());
        assert_eq!(own(&s, id), Some(on), "the replay");
    }
}

/// A make recorded before the option existed gives the Repeater none, whatever the preference is when it plays. A
/// stretch recorded with it scales the Repeater whole.
#[test]
fn a_replayed_make_without_the_option_leaves_the_repeater_without_one() {
    for on in [false, true] {
        let mut s = session();
        prefer(&mut s, on);
        shapes(&mut s);
        let id = id_of(&s.replay("object.repeater.make", &json!({"clipped": true})).unwrap());
        assert_eq!(own(&s, id), None, "preference {on}");

        let (w, h, copies) = cells_and_copies(&mut s);
        s.replay("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
        assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies), "preference {on}");
        assert_eq!(own(&s, id), None, "preference {on}");
    }
}

#[test]
fn makes_own_option_wins_over_the_preference() {
    for on in [false, true] {
        let mut s = session();
        prefer(&mut s, !on);
        shapes(&mut s);
        let id = id_of(&s.execute("object.repeater.make", &json!({"resizeChangesCount": on})).unwrap());
        assert_eq!(own(&s, id), Some(on));
    }
    let mut s = session();
    shapes(&mut s);
    let before = undo_steps(&s);
    let error = s.execute("object.repeater.make", &json!({"resizeChangesCount": "yes"})).unwrap_err().to_string();
    assert!(error.contains("resizeChangesCount"), "{error}");
    assert_eq!(undo_steps(&s), before);
}

#[test]
fn an_older_repeater_follows_the_preference_until_its_first_stretch_keeps_it() {
    for on in [false, true] {
        for (command, params) in stretches() {
            let mut s = session();
            let id = older(&mut s);
            prefer(&mut s, on);
            assert_eq!(info(&mut s)["resizeChangesCount"], json!(on), "it shows the preference");
            s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            assert_eq!(own(&s, id), None, "a move decides nothing");

            let (w, _, copies) = cells_and_copies(&mut s);
            let before = undo_steps(&s);
            s.execute(command, &params).unwrap();
            let (wide, _, count) = cells_and_copies(&mut s);
            assert_eq!((wide == w, count > copies), (on, on), "{command}, preference {on}: cells {w} to {wide}, copies {copies} to {count}");
            assert_eq!(own(&s, id), Some(on), "{command}");
            assert_eq!(last_params(&s)["repeaterExtentDefault"], json!(on), "{command}: a replay needs the preference");
            assert_eq!(undo_steps(&s), before + 1, "{command}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(own(&s, id), None, "{command}: one step undoes the stretch and the option");
        }
    }
}

/// Transform Each records the Repeater resize preference only when it scales.
#[test]
fn transform_each_notes_the_repeater_default_only_with_scale() {
    for params in [json!({"moveH": 5}), json!({"rotate": 30}), json!({"reflectX": true}), json!({"relative": false, "moveH": 5})] {
        let mut s = session();
        let id = older(&mut s);
        prefer(&mut s, true);
        s.execute("object.transformEach", &params).unwrap();
        assert!(last_params(&s).get("repeaterExtentDefault").is_none(), "{params}");
        assert_eq!(own(&s, id), None, "{params}");
    }

    let mut s = session();
    older(&mut s);
    prefer(&mut s, true);
    s.execute("object.transformEach", &json!({"scaleH": 200})).unwrap();
    assert_eq!(last_params(&s)["repeaterExtentDefault"], json!(true));
}

/// A pixel-aligned compound path 10 points wide, whose linked opacity mask is a Repeater with no option of its own.
/// Returns the compound path and its outer path, which is selected.
fn compound_masked_by_an_older_repeater(s: &mut Session) -> (NodeId, NodeId) {
    let outer = rect(s, 0.0, 0.0, 10.0, 10.0);
    let inner = rect(s, 2.0, 2.0, 3.0, 3.0);
    s.execute("paint.setStroke", &json!({"ids": [outer.0, inner.0], "none": true})).unwrap();
    select(s, &[outer, inner]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("object.setPixelAligned", &json!({"ids": [compound.0], "on": true})).unwrap();
    let repeater = older(s);
    select(s, &[compound, repeater]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    select(s, &[outer]);
    (compound, outer)
}

/// The art of the linked opacity mask of `id`, a Repeater, with its own option and the width of its cells.
fn mask_repeater(s: &Session, id: NodeId) -> (vectorcraft_doc::Node, Option<bool>, f64) {
    let mask = s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_deref().unwrap();
    assert!(mask.linked);
    let NodeKind::Repeat(spec) = &mask.art.kind else { panic!("a Repeat") };
    let RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
    (vectorcraft_doc::Node::clone(&mask.art), grid.resize_changes_count, grid.extent_w)
}

/// A stretch of a path in a pixel-aligned compound path resizes the compound path's mask only when the snap to the
/// pixel grid resizes the compound path, so only then does a Repeater in the mask keep the preference.
#[test]
fn an_older_repeater_in_a_compounds_mask_keeps_the_preference_only_when_the_snap_stretches_it() {
    for (on, anchor) in [(false, false), (false, true), (true, false), (true, true)] {
        let run = |matrix: Value| {
            let mut s = session();
            let (compound, outer) = compound_masked_by_an_older_repeater(&mut s);
            if anchor {
                // An anchor of another path is selected too, so the objects transform together with it.
                let other = rect(&mut s, 50.0, 50.0, 10.0, 10.0);
                select(&mut s, &[outer]);
                s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            }
            prefer(&mut s, on);
            let before = mask_repeater(&s, compound);
            assert_eq!(before.1, None);
            let width = |s: &Session| s.doc().unwrap().doc.node(outer).unwrap().geometric_bounds().unwrap().width();
            let height = |s: &Session| s.doc().unwrap().doc.node(outer).unwrap().geometric_bounds().unwrap().height();
            s.execute("object.transform", &json!({"matrix": matrix, "anchors": anchor})).unwrap();
            let after = mask_repeater(&s, compound);
            (before, after, (width(&s), height(&s)), format!("matrix {matrix}, anchors {anchor}, preference {on}"))
        };

        let (before, after, size, case) = run(json!([2, 0, 0, 2, 0, 0]));
        assert!((size.0 - 20.0).abs() < 1e-9, "{case}: {size:?}");
        assert_eq!(after, before, "{case}: the snap changes nothing");

        let (before, after, size, case) = run(json!([1, 0, 0, 2, 0.3, 0]));
        assert!((size.0 - 10.0).abs() < 1e-9 && (size.1 - 20.0).abs() < 1e-9, "{case}: {size:?}");
        assert_ne!(after.0, before.0, "{case}: the mask moves with the snap");
        assert_eq!(after.1, None, "{case}");

        let (before, after, size, case) = run(json!([1.23, 0, 0, 1.23, 0, 0]));
        assert!((size.0 - 12.0).abs() < 1e-9, "{case}: {size:?}");
        assert_eq!(after.1, Some(on), "{case}");
        assert_eq!(after.2 == before.2, on, "{case}: cells {} to {}", before.2, after.2);
    }
}

/// `repeaterExtent` resizes every Repeater one way for one command, so it decides nothing for later ones.
#[test]
fn repeater_extent_leaves_an_older_repeater_undecided() {
    for extent in [false, true] {
        let mut s = session();
        let id = older(&mut s);
        s.execute("object.scale", &json!({"sx": 200, "sy": 100, "repeaterExtent": extent})).unwrap();
        assert_eq!(own(&s, id), None);
    }
    let mut s = session();
    let id = older(&mut s);
    let error = s.execute("object.scale", &json!({"sx": 200, "sy": 100, "repeaterExtentDefault": "yes"})).unwrap_err().to_string();
    assert!(error.contains("repeaterExtentDefault"), "{error}");
    assert_eq!(own(&s, id), None);
}

#[test]
fn an_older_repeaters_first_changed_option_keeps_the_preference() {
    for on in [false, true] {
        let mut s = session();
        let id = older(&mut s);
        prefer(&mut s, on);
        let before = undo_steps(&s);
        let space = info(&mut s)["spaceX"].clone();
        s.execute("object.repeater.options", &json!({"spaceX": space})).unwrap();
        assert_eq!((undo_steps(&s), own(&s, id)), (before, None), "nothing changed");
        assert!(s.execute("object.repeater.options", &json!({"spaceX": 7, "resizeChangesCountDefault": 1})).is_err());
        assert_eq!((undo_steps(&s), own(&s, id)), (before, None), "a refused call changes nothing");

        s.execute("object.repeater.options", &json!({"spaceX": 7})).unwrap();
        assert_eq!((undo_steps(&s), own(&s, id)), (before + 1, Some(on)));
        assert_eq!(last_params(&s)["resizeChangesCountDefault"], json!(on));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(own(&s, id), None);

        // The option itself, set to what the preference already shows, is a change: the Repeater had none.
        s.execute("object.repeater.options", &json!({"resizeChangesCount": on})).unwrap();
        assert_eq!((undo_steps(&s), own(&s, id)), (before + 1, Some(on)));
        assert!(last_params(&s).get("resizeChangesCountDefault").is_none(), "{:?}", last_params(&s));
    }
}

/// A recorded step gives an older Repeater the same result whatever the preference is when it plays. A step recorded
/// before the option existed scales it whole and leaves it undecided.
#[test]
fn a_replay_gives_an_older_repeater_the_recorded_result() {
    for on in [false, true] {
        let options = ("object.repeater.options", json!({"spaceX": 7}));
        for (command, params) in stretches().into_iter().chain([options]) {
            let (mut live, mut replayed) = (session(), session());
            let id = older(&mut live);
            assert_eq!(older(&mut replayed), id);
            prefer(&mut live, on);
            prefer(&mut replayed, !on);
            live.execute(command, &params).unwrap();
            let (recorded, recorded_params) = live.journal.last().unwrap().clone();
            replayed.replay(&recorded, &recorded_params).unwrap();
            assert_eq!(own(&replayed, id), Some(on), "{command}");
            assert_eq!(cells_and_copies(&mut replayed), cells_and_copies(&mut live), "{command}");
        }
    }
    let mut s = session();
    let id = older(&mut s);
    prefer(&mut s, true);
    let (w, h, copies) = cells_and_copies(&mut s);
    s.replay("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies));
    assert_eq!(own(&s, id), None);
}

#[test]
fn one_stretch_resizes_each_repeater_by_its_own_option() {
    let mut s = session();
    let ids = [false, true].map(|on| {
        shapes(&mut s);
        id_of(&s.execute("object.repeater.make", &json!({"resizeChangesCount": on})).unwrap())
    });
    let sizes = |s: &mut Session| {
        ids.map(|id| {
            select(s, &[id]);
            cells_and_copies(s)
        })
    };
    let before = sizes(&mut s);
    select(&mut s, &ids);
    let steps = undo_steps(&s);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let after = sizes(&mut s);
    assert_eq!(after[0], (2.0 * before[0].0, before[0].1, before[0].2), "off: the copies stretch");
    assert_eq!((after[1].0, after[1].1), (before[1].0, before[1].1), "on: the copies keep their size");
    assert!(after[1].2 > before[1].2, "on: more copies fit");
}

/// Transform Again repeats the stretch, and each Repeater follows its own option again.
#[test]
fn transform_again_follows_the_option_as_it_is_then() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"resizeChangesCount": true})).unwrap();
    let (w, _, copies) = cells_and_copies(&mut s);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let (kept, _, count) = cells_and_copies(&mut s);
    assert!(kept == w && count > copies);
    s.execute("object.repeater.options", &json!({"resizeChangesCount": false})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let (wide, _, same) = cells_and_copies(&mut s);
    assert_eq!((wide, same), (2.0 * w, count));
}

#[test]
fn transform_again_records_the_repeater_extent_override_after_a_move() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"resizeChangesCount": true})).unwrap();
    s.execute("object.transformEach", &json!({"moveH": 5, "repeaterExtent": true})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(last_params(&s)["repeaterExtent"], json!(true));
}

/// Transform Again of a stretch with `repeaterExtent: false` records it, so the step scales the whole Repeater when
/// it plays after another stretch too.
#[test]
fn a_recorded_transform_again_keeps_scaling_the_whole_repeater() {
    let stretch = |command: &str, params: &Value| {
        let mut s = session();
        shapes(&mut s);
        s.execute("object.repeater.make", &json!({"resizeChangesCount": true})).unwrap();
        s.execute(command, params).unwrap();
        s
    };
    for (command, params) in [("object.scale", json!({"sx": 200, "sy": 100})), ("object.transformEach", json!({"scaleH": 200, "scaleV": 100}))] {
        let mut whole = params.clone();
        whole["repeaterExtent"] = json!(false);
        let mut live = stretch(command, &whole);
        live.execute("object.transformAgain", &json!({})).unwrap();
        let recorded = last_params(&live);
        assert_eq!(recorded["repeaterExtent"], json!(false), "{command}");

        let mut other = stretch(command, &params);
        let (w, h, copies) = cells_and_copies(&mut other);
        other.replay("object.transformAgain", &recorded).unwrap();
        assert_eq!(cells_and_copies(&mut other), (2.0 * w, h, copies), "{command}");

        // One that followed the option follows it after a stretch of the whole Repeater too.
        let mut live = stretch(command, &params);
        live.execute("object.transformAgain", &json!({})).unwrap();
        let recorded = last_params(&live);
        assert!(recorded.get("repeaterExtent").is_none(), "{command}: {recorded}");

        let mut other = stretch(command, &whole);
        let (w, h, copies) = cells_and_copies(&mut other);
        other.replay("object.transformAgain", &recorded).unwrap();
        let (same_w, same_h, count) = cells_and_copies(&mut other);
        assert_eq!((same_w, same_h), (w, h), "{command}");
        assert!(count > copies, "{command}: {count} copies from {copies}");
    }
}

#[test]
fn pasted_geometry_brings_its_option_and_leaves_the_targets_without_one() {
    for source_choice in [None, Some(false), Some(true)] {
        let mut s = session();
        let source = older(&mut s);
        if let Some(on) = source_choice {
            s.execute("object.repeater.options", &json!({"resizeChangesCount": on})).unwrap();
        }
        s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
        shapes(&mut s);
        let target = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 9, "resizeChangesCount": true})).unwrap());
        s.execute("object.repeater.geometry.paste", &json!({})).unwrap();
        assert_ne!(info(&mut s)["spaceX"], json!(9.0), "the geometry was pasted");
        assert_eq!(own(&s, target), Some(source_choice.unwrap_or(true)));
        assert_eq!(own(&s, source), source_choice);
    }
}

/// Geometry without the option, pasted on a Repeater without it, is that Repeater's first change.
#[test]
fn geometry_pasted_between_older_repeaters_keeps_the_preference() {
    for on in [false, true] {
        let mut s = session();
        let target = older(&mut s);
        let source = older(&mut s);
        s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
        select(&mut s, &[target]);
        s.execute("object.repeater.geometry.paste", &json!({})).unwrap();
        assert_eq!(own(&s, target), None, "the geometry was the same already");

        select(&mut s, &[source]);
        s.edit("Older spacing", |doc, _| {
            let NodeKind::Repeat(spec) = &mut doc.node_mut(source).unwrap().kind else { panic!("a Repeat") };
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.space_x = 9.0;
            Ok(())
        })
        .unwrap();
        s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
        select(&mut s, &[target]);
        prefer(&mut s, on);
        let before = undo_steps(&s);
        s.execute("object.repeater.geometry.paste", &json!({})).unwrap();
        assert_eq!((undo_steps(&s), own(&s, target)), (before + 1, Some(on)));
        assert_eq!(last_params(&s)["resizeChangesCountDefault"], json!(on));
    }
}

/// A duplicate has its own option: changing one Repeater's leaves the other's.
#[test]
fn a_duplicate_keeps_the_option_as_its_own() {
    let mut s = session();
    shapes(&mut s);
    let original = id_of(&s.execute("object.repeater.make", &json!({"resizeChangesCount": true})).unwrap());
    s.execute("edit.duplicate", &json!({"dx": 200})).unwrap();
    let copy = NodeId(info(&mut s)["id"].as_u64().unwrap());
    assert_ne!(copy, original);
    assert_eq!(own(&s, copy), Some(true));
    s.execute("object.repeater.options", &json!({"resizeChangesCount": false})).unwrap();
    assert_eq!((own(&s, original), own(&s, copy)), (Some(true), Some(false)));
}
