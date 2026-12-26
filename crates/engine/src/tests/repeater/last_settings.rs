//! General › Repeat › Start New Repeaters From the Last Settings (`repeaterLastSettings`).

use super::*;

fn last_settings(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "repeaterLastSettings", "value": on})).unwrap();
}

/// A 50 point boundary and a 5 point square. The square is selected.
fn other_shapes(s: &mut Session) -> (NodeId, NodeId) {
    (rect(s, 0.0, 0.0, 50.0, 50.0), rect(s, 0.0, 0.0, 5.0, 5.0))
}

#[test]
fn release_then_make_keeps_the_settings_only_with_the_preference_on() {
    for on in [false, true] {
        let mut s = session();
        last_settings(&mut s, on);
        let (boundary, square) = shapes(&mut s);
        s.execute("object.repeater.make", &json!({})).unwrap();
        assert_eq!(info(&mut s)["spaceX"], json!(2.5), "no Repeater to start from yet, preference {on}");
        let changed = json!({"spaceX": 7, "angle": 30, "copyRotation": 15, "shiftX": 50, "flipRowsVertical": true});
        s.execute("object.repeater.options", &changed).unwrap();
        s.execute("object.repeat.release", &json!({})).unwrap();
        select(&mut s, &[boundary, square]);
        s.execute("object.repeater.make", &json!({"content": 80})).unwrap();
        let i = info(&mut s);
        let carried = (i["spaceX"].clone(), i["angle"].clone(), i["shiftX"].clone(), i["flipRowsVertical"].clone());
        let expected = if on { (json!(7.0), json!(30.0), json!(50.0), json!(true)) } else { (json!(2.5), json!(0.0), json!(0.0), json!(false)) };
        assert_eq!(carried, expected, "preference {on}");
        assert_eq!(i["copyRotation"], json!(if on { 15.0 } else { 0.0 }), "Copy Rotation carries over too, preference {on}");
        assert_eq!(i["content"], json!(80.0), "the make's own option applies over them, preference {on}");
    }
}

/// A make that starts from the last settings keeps their cell and gaps at the copy limit, where a
/// make from the defaults enlarges its cell.
#[test]
fn a_dense_grid_keeps_the_last_settings_at_the_copy_limit() {
    let mut s = session();
    last_settings(&mut s, true);
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    let source = rect(&mut s, 0.0, 0.0, 0.02, 1.0);
    select(&mut s, &[boundary, source]);
    s.execute("object.repeater.make", &json!({"clipped": false, "spaceX": 0})).unwrap();
    let dense = info(&mut s);
    s.execute("object.repeat.release", &json!({})).unwrap();
    select(&mut s, &[boundary, source]);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let again = info(&mut s);
    assert_eq!(again["copies"].as_u64(), Some(vectorcraft_doc::repeater::MAX_REPEATER_CELLS as u64));
    for key in ["extentW", "extentH", "spaceX", "spaceY"] {
        assert_eq!(again[key], dense[key], "{key}");
    }
}

/// The check a frontend runs before Make Repeater reads the settings the make would start from, and
/// the start key differs whenever those settings do.
#[test]
fn the_make_check_reads_the_settings_the_make_starts_from() {
    let mut s = session();
    other_shapes(&mut s);
    s.execute("select.all", &json!({})).unwrap();
    // 1 pt tiles fit the 50 pt boundary, and are over the tile limit in the 1000 pt one.
    let last = id_of(&s.execute("object.repeater.make", &json!({"geometry": "recursion", "recursionOptions": {"minSize": 1}})).unwrap());
    let boundary = rect(&mut s, 0.0, 0.0, 1000.0, 1000.0);
    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[boundary, square]);
    let defaults = cmd::repeater_start_key(&s);
    assert_eq!(cmd::can_make_repeater(&s), Ok(()), "the default settings");

    last_settings(&mut s, true);
    let supplied = cmd::repeater_start_key(&s);
    assert_ne!(supplied, defaults);
    let reason = cmd::can_make_repeater(&s).unwrap_err();
    let err = s.execute("object.repeater.make", &json!({})).unwrap_err();
    assert!(err.to_string().contains(&reason), "{err}");
    assert_eq!(cmd::repeater_start_key(&s), supplied, "a refused make leaves the settings");

    s.execute("object.repeater.options", &json!({"ids": [last.0], "geometry": "grid"})).unwrap();
    select(&mut s, &[boundary, square]);
    assert_ne!(cmd::repeater_start_key(&s), supplied);
    assert_eq!(cmd::can_make_repeater(&s), Ok(()), "the last Repeater's Grid settings");
    last_settings(&mut s, false);
    assert_eq!(cmd::repeater_start_key(&s), defaults);
    s.execute("object.repeater.make", &json!({})).unwrap();
}

/// Release makes the released Repeater the one new Repeaters start from, and the Repeaters made
/// while the preference is off count once it is turned on.
#[test]
fn releasing_an_older_repeater_makes_its_settings_the_last() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3})).unwrap();
    s.execute("object.repeat.release", &json!({"ids": [older.0]})).unwrap();
    last_settings(&mut s, true);
    select(&mut s, &[boundary, square]);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

/// While the last Repeater is still a Repeater its settings now count, also from another document.
/// Once a command deletes it or closes its document, the settings it had before that command,
/// an Undo included.
#[test]
fn a_new_repeater_takes_the_last_repeaters_current_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX": 9})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    shapes(&mut s);
    let second = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the undone change does not count");
    s.execute("object.repeater.options", &json!({"spaceX": 4})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.clear", &json!({"ids": [second.0]})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the deleted Repeater's settings after the Undo");
    s.execute("object.repeater.options", &json!({"spaceX": 5})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX": 6})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(5.0), "the closed document's Repeater's settings after the Undo");
}

#[test]
fn a_deleted_repeater_supplies_its_changed_settings_after_undo() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let clear = json!({"ids": [made.0]});
    s.execute("edit.clear", &clear).unwrap();
    let deleted = s.doc().unwrap().doc.clone();
    for _ in 0..2 {
        s.execute("object.repeater.info", &json!({})).unwrap();
        assert!(std::sync::Arc::ptr_eq(&deleted, &s.doc().unwrap().doc));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.transform", &json!({"ids": [made.0], "matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
    s.execute("edit.clear", &clear).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(14.0));
}

/// After a revert, a new Repeater starts from the settings the last Repeater had just before it, an
/// Undo included, not from the reverted document's Repeater with the same id.
#[test]
fn reverting_a_document_keeps_the_repeaters_previous_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    s.execute("object.repeater.options", &json!({"spaceX": 9})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let mut replacement = s.doc().unwrap().doc.as_ref().clone();
    let NodeKind::Repeat(spec) = &mut replacement.node_mut(made).unwrap().kind else { panic!("expected a Repeat") };
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("expected a Repeater") };
    grid.space_x = 3.0;
    assert!(s.replace_document(s.active_index().unwrap(), replacement), "the active document was replaced");
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the spacing after Undo survives the revert");
}

/// After its document is closed, a new Repeater starts from the settings the last Repeater had just
/// before the close, an Undo included.
#[test]
fn closing_a_document_directly_keeps_the_repeaters_settings_after_undo() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX": 9})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.close_document(s.active_index().unwrap()), "the active document was closed");
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the spacing after Undo survives the close");
}

/// Closing or reverting the active document first commits an open transform that is kept on a
/// document switch, and a new Repeater then starts from the transformed spacing.
#[test]
fn closing_or_reverting_a_document_keeps_spacing_from_a_committed_transform() {
    for revert in [false, true] {
        let mut s = session();
        last_settings(&mut s, true);
        shapes(&mut s);
        s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
        let replacement = s.doc().unwrap().doc.as_ref().clone();
        s.begin_interaction("Transform").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().keep_on_switch = true;
        s.preview("object.transform", &json!({"matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
        let index = s.active_index().unwrap();
        if revert {
            assert!(s.replace_document(index, replacement), "the active document was reverted");
        } else {
            assert!(s.close_document(index), "the active document was closed");
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        }
        shapes(&mut s);
        s.execute("object.repeater.make", &json!({})).unwrap();
        assert_eq!(info(&mut s)["spaceX"], json!(14.0), "the committed transform supplies the spacing, revert {revert}");
    }
}

/// Options count for the Repeaters they change, not for a given one that already had the values.
#[test]
fn options_count_for_the_repeaters_they_change() {
    let mut s = session();
    let (b, sq) = other_shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 7, "angle": 30})).unwrap());
    shapes(&mut s);
    let newer = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    s.execute("object.repeater.options", &json!({"ids": [newer.0, older.0], "spaceX": 7})).unwrap();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["spaceX"].clone(), i["angle"].clone()), (json!(7.0), json!(0.0)), "the changed Repeater, not the one given last");
}

/// Pasted geometry counts for the Repeater it changes.
#[test]
fn pasted_geometry_counts_for_the_repeater_it_changes() {
    let mut s = session();
    let (b, sq) = other_shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3})).unwrap());
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    let mut packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    packet["geometry"]["angle"] = json!(45);
    s.execute("object.repeater.geometry.paste", &json!({"id": older.0, "data": packet})).unwrap();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["spaceX"].clone(), i["angle"].clone()), (json!(7.0), json!(45.0)), "the Repeater the geometry was pasted on");
}

/// Applying a saved geometry preset makes its target the Repeater new Repeaters start from.
#[test]
fn applying_a_geometry_preset_counts_for_the_repeater_it_changes() {
    let mut s = session();
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    s.execute("object.repeater.geometry.save", &json!({"id": older.0, "name": "Narrow", "scope": "preset"})).unwrap();
    s.execute("object.repeater.options", &json!({"ids": [older.0], "spaceX": 5})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();

    last_settings(&mut s, true);
    let result = s.execute("object.repeater.geometry.apply", &json!({"id": older.0, "name": "Narrow", "scope": "preset"})).unwrap();
    assert_eq!(result["changed"], json!(true));
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(3.0));
}

/// Pasting identical geometry on an older Repeater leaves the newest Repeater as the source for
/// new Repeaters.
#[test]
fn pasting_identical_geometry_keeps_the_last_repeater() {
    let mut s = session();
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();

    last_settings(&mut s, true);
    let packet = s.execute("object.repeater.geometry.copy", &json!({"id": older.0})).unwrap();
    let result = s.execute("object.repeater.geometry.paste", &json!({"id": older.0, "data": packet})).unwrap();
    assert_eq!(result, json!({"changed": false}));
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

/// Each step of a batch takes the settings from before it: a batch that undoes a change and then
/// deletes the Repeater leaves the settings from after the Undo.
#[test]
fn a_batch_step_takes_the_settings_from_before_it() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    s.execute("object.repeater.options", &json!({"spaceX": 9})).unwrap();
    let steps = json!([{"command": "edit.undo"}, {"command": "edit.clear", "params": {"ids": [made.0]}}]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

/// A make step of a batch starts from the settings an earlier step of the same batch changed.
#[test]
fn a_batch_make_uses_settings_changed_by_an_earlier_step() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    let steps = json!([
        {"command": "object.repeater.options", "params": {"ids": [made.0], "spaceX": 9}},
        {"command": "object.repeater.make", "params": {"ids": [b.0, sq.0]}}
    ]);
    let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
    let second = id_of(&result["results"][1]);
    let i = info(&mut s);
    assert_eq!(i["id"], json!(second.0), "the second Repeater is selected");
    assert_eq!(i["spaceX"], json!(9.0), "the options step supplies the spacing");
}

/// A Repeater whose make is undone keeps its settings, and a copy that then takes its id does not
/// count.
#[test]
fn a_copy_that_takes_an_undone_repeaters_id_does_not_count() {
    let mut s = session();
    let (b, sq) = other_shapes(&mut s);
    let first = id_of(&s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3})).unwrap());
    shapes(&mut s);
    let second = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    let copy = s.execute("edit.duplicate", &json!({"ids": [first.0]})).unwrap();
    assert_eq!(copy["ids"][0], json!(second.0), "the copy takes the id of the Repeater whose make was undone");
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the undone Repeater's settings, not the copy's");
}

#[test]
fn a_make_in_a_canceled_undo_group_supplies_its_settings() {
    for joined in [false, true] {
        let mut s = session();
        last_settings(&mut s, true);
        shapes(&mut s);
        s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
        let (b, sq) = shapes(&mut s);
        s.begin_undo_group();
        let scope = joined.then(|| s.begin_undo_scope().unwrap());
        let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
        s.execute("object.transform", &json!({"ids": [made.0], "matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
        if let Some(scope) = scope {
            s.end_undo_scope(scope, true);
        }
        s.end_undo_group(!joined);
        assert!(s.doc().unwrap().doc.node(made).is_none());
        s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0]})).unwrap();
        assert_eq!(info(&mut s)["spaceX"], json!(6.0), "joined scope: {joined}");
    }
}

/// The journal records the settings the preference supplied as `data`; saved steps take theirs
/// from `data` only, with the preference on or off.
#[test]
fn the_journal_records_the_settings_the_preference_supplied() {
    let mut s = session();
    last_settings(&mut s, true);
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("object.repeat.release", &json!({})).unwrap();
    select(&mut s, &[boundary, square]);
    s.execute("object.repeater.make", &json!({"angle": 10})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(command, "object.repeater.make");
    assert_eq!((params["data"]["geometry"]["spaceX"].clone(), params["angle"].clone()), (json!(7.0), json!(10)), "{params}");
    s.execute("edit.undo", &json!({})).unwrap();
    last_settings(&mut s, false);
    select(&mut s, &[boundary, square]);
    s.replay(&command, &params).unwrap();
    let i = info(&mut s);
    assert_eq!((i["spaceX"].clone(), i["angle"].clone()), (json!(7.0), json!(10.0)), "the entry replays with the preference off");
    s.execute("edit.undo", &json!({})).unwrap();
    last_settings(&mut s, true);
    select(&mut s, &[boundary, square]);
    s.replay("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(2.5), "a saved step without data starts from the defaults");
}

/// Given `data` wins over the remembered Repeater, and a packet that is not copied geometry or holds
/// settings the layout does not take is refused without an edit.
#[test]
fn make_starts_from_given_data_and_refuses_a_bad_packet() {
    let mut s = session();
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7, "angle": 30})).unwrap();
    let packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    s.execute("object.repeater.options", &json!({"spaceX": 9})).unwrap();
    s.execute("object.repeat.release", &json!({})).unwrap();
    last_settings(&mut s, true);
    select(&mut s, &[boundary, square]);
    let steps = undo_steps(&s);
    let other = json!({"format": "other", "geometry": packet["geometry"]});
    let mut shrunk = packet.clone();
    shrunk["geometry"]["extentW"] = json!(-5);
    let mut mistyped = packet.clone();
    mistyped["geometry"]["extentW"] = json!("10");
    let mut backdrop = packet.clone();
    backdrop["geometry"]["backdrop"] = json!({"scaleMax": 2000});
    for (data, named) in [
        (other, "copied Repeater geometry"),
        (shrunk, "extentW"),
        (mistyped, "invalid Repeater geometry"),
        (backdrop, "invalid Repeater backdrop values"),
    ] {
        let err = s.execute("object.repeater.make", &json!({"data": data})).unwrap_err().to_string();
        assert!(err.contains(named), "{err}");
        assert_eq!(undo_steps(&s), steps, "{err}");
    }
    s.execute("object.repeater.make", &json!({"data": packet, "angle": 10})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["spaceX"].clone(), i["angle"].clone()), (json!(7.0), json!(10.0)));
}

/// Call options override backdrop values before validation. Invalid backdrop values and reversed
/// scale bounds are refused without an undo step.
#[test]
fn make_validates_backdrop_values_after_call_overrides() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"scaleMax": 100})).unwrap();
    let packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    let mut invalid = packet.clone();
    invalid["geometry"]["backdrop"] = json!({"scaleMax": 2000});
    shapes(&mut s);

    let steps = undo_steps(&s);
    for (params, message) in [
        (json!({"data": invalid, "scaleMin": 10}), "invalid Repeater backdrop values"),
        (json!({"data": packet, "scaleMin": 200}), "scaleMin must be at most scaleMax"),
    ] {
        let err = s.execute("object.repeater.make", &params).unwrap_err().to_string();
        assert!(err.contains(message), "{err}");
        assert_eq!(undo_steps(&s), steps, "{err}");
    }
    s.execute("object.repeater.make", &json!({"data": invalid, "scaleMax": 100})).unwrap();
    assert_eq!(info(&mut s)["scaleMax"], json!(100.0));
}

/// A saved step with a null `data` makes the Repeater from the defaults. A live call with one is
/// refused without an undo step.
#[test]
fn make_treats_null_data_as_omitted_in_a_saved_step() {
    let mut s = session();
    last_settings(&mut s, true);
    let (boundary, square) = shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("object.repeat.release", &json!({})).unwrap();
    select(&mut s, &[boundary, square]);

    let params = json!({"data": null});
    let steps = undo_steps(&s);
    let err = s.execute("object.repeater.make", &params).unwrap_err().to_string();
    assert!(err.contains("copied Repeater geometry"), "{err}");
    assert_eq!(undo_steps(&s), steps);

    s.replay("object.repeater.make", &params).unwrap();
    let with_null = info(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[boundary, square]);
    s.replay("object.repeater.make", &json!({})).unwrap();
    let without_data = info(&mut s);
    for key in ["spaceX", "spaceY", "extentW", "extentH"] {
        assert!(with_null[key].is_number() && without_data[key].is_number(), "{key} must be a number");
        assert_eq!(with_null[key], without_data[key], "{key}");
    }
    assert_ne!(with_null["spaceX"].as_f64(), Some(7.0));
}

/// When the last Repeater has the Template geometry, a make whose shapes match none of the
/// template's areas uses the Grid geometry with the other settings and records those as `data`.
/// Explicit Template geometry and the same settings given as `data` are refused.
#[test]
fn a_make_whose_shapes_match_no_template_area_uses_the_grid_geometry() {
    let mut s = session();
    last_settings(&mut s, true);
    let (boundary, source) = shapes(&mut s);
    let area = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
    s.edit("Name template fixture", |doc, _| {
        for id in [source, area] {
            doc.node_mut(id).unwrap().name = Some("Tile".into());
        }
        Ok(())
    })
    .unwrap();
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let params = json!({"ids": [boundary.0, source.0], "geometry": "template", "templateId": template.0, "spaceX": 7});
    s.execute("object.repeater.make", &params).unwrap();
    let packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    let (_, matching) = shapes(&mut s);
    s.edit("Name matching source", |doc, _| {
        doc.node_mut(matching).unwrap().name = Some("Tile".into());
        Ok(())
    })
    .unwrap();
    s.execute("object.repeater.make", &json!({})).unwrap();
    let matching_packet = s.execute("object.repeater.geometry.copy", &json!({})).unwrap();
    assert_eq!(matching_packet, packet, "the matching source keeps the Template geometry");

    let (boundary, square) = shapes(&mut s);
    let error = s.execute("object.repeater.make", &json!({"data": packet})).unwrap_err().to_string();
    assert!(error.contains("match a template area"), "{error}");
    let error = s.execute("object.repeater.make", &json!({"geometry": "template"})).unwrap_err().to_string();
    assert!(error.contains("match a template area"), "{error}");
    s.execute("object.repeater.make", &json!({})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    let i = info(&mut s);
    assert_eq!((i["geometry"].clone(), i["spaceX"].clone()), (json!("grid"), json!(7.0)), "the make falls back to Grid");
    s.execute("edit.undo", &json!({})).unwrap();
    last_settings(&mut s, false);
    select(&mut s, &[boundary, square]);
    s.replay(&command, &params).expect("the entry replays with the preference off");
    let i = info(&mut s);
    assert_eq!((i["geometry"].clone(), i["spaceX"].clone()), (json!("grid"), json!(7.0)), "the replay uses the recorded Grid settings");
}

#[test]
fn a_make_with_a_new_matching_template_keeps_template_geometry() {
    let mut s = session();
    last_settings(&mut s, true);
    let (boundary, source) = shapes(&mut s);
    let area = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
    let (new_boundary, new_source) = shapes(&mut s);
    let new_area = rect(&mut s, 180.0, 0.0, 20.0, 20.0);
    s.edit("Name template fixtures", |doc, _| {
        for (id, name) in [(source, "Tile"), (area, "Tile"), (new_source, "New Tile"), (new_area, "New Tile")] {
            doc.node_mut(id).unwrap().name = Some(name.into());
        }
        Ok(())
    })
    .unwrap();
    let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
    let new_template = id_of(&s.execute("object.group", &json!({"ids": [new_area.0]})).unwrap());
    s.execute("object.repeater.make", &json!({"ids": [boundary.0, source.0], "geometry": "template", "templateId": template.0})).unwrap();
    s.execute("object.repeater.make", &json!({"ids": [new_boundary.0, new_source.0], "templateId": new_template.0})).unwrap();
    assert_eq!(info(&mut s)["geometry"], json!("template"));
}

/// The make measures its shapes along the axes of the angle the call gives. A level line has a
/// height only along turned axes, so it matches the template's area there and not at angle 0.
#[test]
fn a_make_measures_template_sources_at_the_angle_it_uses() {
    for (last, given, geometry) in [(0, 45, "template"), (45, 0, "grid")] {
        let mut s = session();
        last_settings(&mut s, true);
        let (boundary, source) = shapes(&mut s);
        let area = rect(&mut s, 150.0, 0.0, 20.0, 20.0);
        let new_boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        let line = id_of(&s.execute("shape.line", &json!({"x1": 10, "y1": 20, "x2": 30, "y2": 20})).unwrap());
        s.edit("Name template fixtures", |doc, _| {
            for id in [source, area, line] {
                doc.node_mut(id).unwrap().name = Some("Tile".into());
            }
            Ok(())
        })
        .unwrap();
        let template = id_of(&s.execute("object.group", &json!({"ids": [area.0]})).unwrap());
        let params = json!({"ids": [boundary.0, source.0], "geometry": "template", "templateId": template.0, "angle": last});
        s.execute("object.repeater.make", &params).unwrap();
        s.execute("object.repeater.make", &json!({"ids": [new_boundary.0, line.0], "angle": given})).unwrap();
        assert_eq!(info(&mut s)["geometry"], json!(geometry), "from angle {last} to {given}");
    }
}

/// A preview counts once it is committed. A canceled one leaves the Repeater new ones start from
/// as it was.
#[test]
fn a_preview_counts_once_it_is_committed() {
    let mut s = session();
    last_settings(&mut s, true);
    let (b, sq) = other_shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3})).unwrap());
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.begin_interaction("Repeater Options").unwrap();
    s.preview("object.repeater.options", &json!({"ids": [older.0], "angle": 45})).unwrap();
    s.cancel_interaction().unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the canceled preview");
    s.begin_interaction("Repeater Options").unwrap();
    s.preview("object.repeater.options", &json!({"ids": [older.0], "angle": 45})).unwrap();
    s.commit_interaction().unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    let i = info(&mut s);
    assert_eq!((i["spaceX"].clone(), i["angle"].clone()), (json!(3.0), json!(45.0)), "the committed preview");
}

#[test]
fn a_replaced_preview_does_not_supply_the_last_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();

    s.begin_interaction("Repeater Options").unwrap();
    s.preview("object.repeater.options", &json!({"ids": [older.0], "spaceX": 9})).unwrap();
    s.preview("shape.rectangle", &json!({"x": 60, "y": 60, "width": 10, "height": 10})).unwrap();
    s.commit_interaction().unwrap();

    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

#[test]
fn a_preview_replaced_by_a_queued_tool_preview_does_not_supply_the_last_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 7})).unwrap();

    s.prefs.real_time_drawing = false;
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("rectangle", view).unwrap();
    s.begin_interaction("Repeater Options").unwrap();
    s.preview("object.repeater.options", &json!({"ids": [older.0], "spaceX": 9})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 60.0, 60.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 85.0, 85.0), view).unwrap();
    assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview_queued);
    // A direct edit replaces the queued rectangle before the tool commits.
    let square = rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    s.pointer(&PointerEvent::new(PointerKind::Up, 85.0, 85.0), view).unwrap();
    assert!(!s.in_interaction());
    assert!(s.doc().unwrap().doc.node(square).is_some());

    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

/// A make run inside an interaction counts on commit. Canceling the interaction or discarding
/// a batch leaves the last Repeater's settings as they were.
#[test]
fn a_make_inside_an_interaction_counts_once_it_is_committed() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    let (b, sq) = other_shapes(&mut s);
    let params = json!({"ids": [b.0, sq.0], "spaceX": 3});
    s.begin_interaction("Repeater").unwrap();
    s.execute("object.repeater.make", &params).unwrap();
    s.cancel_interaction().unwrap();
    let steps = json!([{"command": "object.repeater.make", "params": &params}]);
    s.execute("command.batch", &json!({"discard": true, "commands": steps})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the canceled interaction and discarded batch leave the spacing at 7");

    s.begin_interaction("Repeater").unwrap();
    s.execute("object.repeater.make", &params).unwrap();
    s.commit_interaction().unwrap();
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({})).unwrap());
    let i = info(&mut s);
    assert_eq!(i["id"], json!(made.0), "the new Repeater is selected");
    assert_eq!(i["spaceX"], json!(3.0), "the committed interaction supplies the spacing");
}

/// Playing back a batch recorded as a discarded preview leaves the Repeater new ones start from as
/// it was.
#[test]
fn replaying_a_discarded_preview_preserves_the_last_repeater() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    let (b, sq) = other_shapes(&mut s);
    let steps = json!([{"command": "object.repeater.make", "params": {"ids": [b.0, sq.0], "spaceX": 3}}]);
    s.replay("command.batch", &json!({"discardedPreview": true, "commands": steps})).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0), "the discarded preview leaves the spacing at 7");
}

/// In a previewed batch, a make uses the spacing of the Repeater an earlier step scaled.
#[test]
fn a_batch_preview_uses_the_scaled_repeaters_spacing() {
    let mut s = session();
    last_settings(&mut s, true);
    let (b, sq) = shapes(&mut s);
    let (other_b, other_sq) = other_shapes(&mut s);
    let batch = json!({"commands": [
        {"command": "object.repeater.make", "params": {"ids": [b.0, sq.0], "spaceX": 7}},
        {"command": "object.transform", "params": {"matrix": [2, 0, 0, 2, 0, 0]}},
        {"command": "object.repeater.make", "params": {"ids": [other_b.0, other_sq.0]}}
    ]});
    s.begin_interaction("Make Repeaters").unwrap();
    let result = s.preview("command.batch", &batch).unwrap();
    let second = id_of(&result["results"][2]);
    s.commit_interaction().unwrap();
    let made = info(&mut s);
    assert_eq!(made["id"], json!(second.0), "the second Repeater is selected");
    assert_eq!(made["spaceX"], json!(14.0), "the second Repeater inherits the scaled spacing");
}

/// In a previewed batch, a make uses the scaled spacing of a Repeater remembered before the batch.
#[test]
fn a_batch_preview_uses_the_scaled_session_repeaters_spacing() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let first = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    select(&mut s, &[first]);
    let batch = json!({"commands": [
        {"command": "object.transform", "params": {"matrix": [2, 0, 0, 2, 0, 0]}},
        {"command": "object.repeater.make", "params": {"ids": [b.0, sq.0]}}
    ]});
    s.begin_interaction("Scale and Make Repeaters").unwrap();
    let result = s.preview("command.batch", &batch).unwrap();
    let second = id_of(&result["results"][1]);
    s.commit_interaction().unwrap();
    let made = info(&mut s);
    assert_eq!(made["id"], json!(second.0), "the second Repeater is selected");
    assert_eq!(made["spaceX"], json!(14.0), "the second Repeater inherits the scaled spacing");
}

/// In a previewed batch that scales the Repeater remembered before it and then deletes it, a make
/// uses the scaled spacing. Canceling the preview drops that spacing, and committing it keeps it.
#[test]
fn a_batch_preview_keeps_the_scaled_spacing_of_a_deleted_session_repeater() {
    for commit in [false, true] {
        let mut s = session();
        last_settings(&mut s, true);
        shapes(&mut s);
        let first = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
        let (b, sq) = other_shapes(&mut s);
        select(&mut s, &[first]);
        let scale = json!({"command": "object.transform", "params": {"matrix": [2, 0, 0, 2, 0, 0]}});
        let clear = json!({"command": "edit.clear", "params": {"ids": [first.0]}});
        let make = json!({"command": "object.repeater.make", "params": {"ids": [b.0, sq.0]}});
        s.begin_interaction("Scale and Delete").unwrap();
        s.preview("command.batch", &json!({"commands": [&scale, &clear, &make]})).unwrap();
        assert_eq!(info(&mut s)["spaceX"], json!(14.0), "the make after the deletion");

        // The next preview replaces that one, its make included.
        s.preview("command.batch", &json!({"commands": [&scale, &clear]})).unwrap();
        if commit {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
            s.execute("edit.clear", &clear["params"]).unwrap();
        }
        s.execute("object.repeater.make", &make["params"]).unwrap();
        assert_eq!(info(&mut s)["spaceX"], json!(if commit { 14.0 } else { 7.0 }), "committed: {commit}");
    }
}

/// In a previewed batch, a make takes the settings of the Repeater an earlier step made, and the
/// journal records them as the make's `data`.
#[test]
fn a_batch_preview_carries_settings_between_steps() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap();
    let (b, sq) = shapes(&mut s);
    let (other_b, other_sq) = other_shapes(&mut s);
    let batch = json!({"commands": [
        {"command": "object.repeater.make", "params": {"ids": [b.0, sq.0], "spaceX": 7}},
        {"command": "object.repeater.make", "params": {"ids": [other_b.0, other_sq.0]}}
    ]});
    s.begin_interaction("Make Repeaters").unwrap();
    let result = s.preview("command.batch", &batch).unwrap();
    let second = id_of(&result["results"][1]);
    s.commit_interaction().unwrap();
    let made = info(&mut s);
    assert_eq!(made["id"], json!(second.0), "the second Repeater is selected");
    assert_eq!(made["spaceX"], json!(7.0), "the first step supplies the spacing");
    let (_, params) = s.journal.last().unwrap();
    assert_eq!(params["commands"][1]["params"]["data"]["geometry"]["spaceX"], json!(7.0), "the journal records the inherited spacing");
}

/// A make from outside a dialog starts from the settings the last Repeater has without the
/// dialog's preview.
#[test]
fn a_make_outside_a_dialog_uses_committed_spacing() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    select(&mut s, &[made]);
    s.begin_interaction("Repeater Adjustment").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.repeater.options", &json!({"ids": [made.0], "spaceX": 9})).unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    assert_eq!(info(&mut s)["spaceX"], json!(9.0), "the dialog shows the tentative spacing");
    let new = id_of(&s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0]})).unwrap());
    let result = s.execute("object.repeater.info", &json!({"ids": [new.0]})).unwrap();
    assert_eq!(result["repeaters"][0]["spaceX"], json!(7.0), "the outside make uses the committed spacing");
    s.cancel_interaction().unwrap();
}

#[test]
fn a_discarded_dialog_preview_does_not_supply_the_last_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3})).unwrap();

    s.begin_interaction("Repeater Adjustment").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    s.preview("object.repeater.options", &json!({"ids": [older.0], "spaceX": 9})).unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.execute("edit.clear", &json!({"ids": [older.0]})).unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = false;
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
    s.commit_interaction().unwrap();

    let square = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[boundary, square]);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(3.0));
}

/// A Repeater made in a plug-in run counts once the run succeeds.
#[test]
fn a_make_inside_a_plugin_transaction_counts_once_it_succeeds() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    shapes(&mut s);
    crate::cmd::plugin_call::transaction(&mut s, "Make Repeater", |s| s.execute("object.repeater.make", &json!({"spaceX": 3}))).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(3.0), "the successful transaction supplies the spacing");
}

/// Installs a filter `id` that calls `object.repeater.make` with `args` and then returns no
/// objects, so it removes the objects it was given.
fn install_make_repeater_then_remove(s: &mut Session, id: &str, args: &Value) {
    install_calls_then_remove(s, id, &[("object.repeater.make", args.clone())]);
}

/// Installs a filter `id` that makes `calls`, each a command with its args, and then returns no
/// objects, so it removes the objects it was given.
fn install_calls_then_remove(s: &mut Session, id: &str, calls: &[(&str, Value)]) {
    use vectorcraft_plugins::wat as tpl;

    s.allow_plugin_grants_from_requests();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let commands: Vec<_> = calls.iter().map(|(command, _)| *command).collect();
    let manifest = json!({
        "id": id,
        "name": format!("Test {id}"),
        "kind": "filter",
        "api": 2,
        "permissions": &grant,
        "commandAllowlist": commands
    });
    let mut imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))"#.to_string();
    let mut first = String::new();
    let mut at = 0x2000;
    for (command, args) in calls {
        let args = args.to_string();
        let args_at = at + command.len();
        imports.push_str(&format!(r#" (data (i32.const {at}) "{command}{}")"#, tpl::string(&args)));
        first.push_str(&format!(
            "(drop (call $vc_call (i32.const {at}) (i32.const {}) (i32.const {args_at}) (i32.const {})))",
            command.len(),
            args.len()
        ));
        at = args_at + args.len();
    }
    let wasm = wat::parse_str(tpl::with_imports(&manifest.to_string(), &imports, &first, r#"{"objects":[]}"#)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant, "replace": true})).unwrap();
}

/// A make that a plug-in run calls starts from the defaults, in the run and when its journal entry
/// plays back.
#[test]
fn a_make_called_by_a_plugin_uses_defaults_live_and_on_replay() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let (boundary, square) = shapes(&mut s);
    let input = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    select(&mut s, &[input]);
    let id = "test.engine.repeaterlastsettings";
    install_make_repeater_then_remove(&mut s, id, &json!({"ids": [boundary.0, square.0]}));
    s.execute("plugin.run", &json!({"id": id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(command, "plugin.run", "the journal records the filter run");
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(2.5), "the live filter run uses default spacing");

    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[input]);
    s.replay(&command, &params).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(2.5), "the replayed filter run uses default spacing");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// The journal entry of a plug-in run cannot hold the `repeaterResizeChangesCount` preference for the make the run
/// calls, so its Repeater has no Resize Changes Copy Count option, in the run and when the entry plays back.
#[test]
fn a_make_called_by_a_plugin_leaves_the_resize_option_unset_live_and_on_replay() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "repeaterResizeChangesCount", "value": true})).unwrap();
    let (boundary, square) = shapes(&mut s);
    let input = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    select(&mut s, &[input]);
    let id = "test.engine.repeaterresizeoption";
    install_make_repeater_then_remove(&mut s, id, &json!({"ids": [boundary.0, square.0]}));
    let options = |s: &Session| {
        let mut found = vec![];
        s.doc().unwrap().doc.walk(|node| {
            if let NodeKind::Repeat(spec) = &node.kind
                && let RepeatKind::Repeater(grid) = &spec.kind
            {
                found.push(grid.resize_changes_count);
            }
        });
        found
    };
    s.execute("plugin.run", &json!({"id": id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(options(&s), [None], "the live run");

    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[input]);
    s.replay(&command, &params).unwrap();
    assert_eq!(options(&s), [None], "the replayed run");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// The journal entry of a plug-in run cannot hold what a Transform Again that the run calls took from the stretch it
/// repeats, so the call scales the whole Repeater after a stretch with `repeaterExtent: false`, in the run and when
/// the entry plays back.
#[test]
fn a_transform_again_called_by_a_plugin_scales_the_whole_repeater_live_and_on_replay() {
    let mut s = session();
    shapes(&mut s);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"resizeChangesCount": true})).unwrap());
    let input = rect(&mut s, 200.0, 200.0, 5.0, 5.0);
    let id = "test.engine.repeatertransformagain";
    install_calls_then_remove(&mut s, id, &[("select.set", json!({"ids": [repeater.0]})), ("object.transformAgain", json!({}))]);
    select(&mut s, &[repeater]);
    s.execute("object.scale", &json!({"sx": 200, "sy": 100, "repeaterExtent": false})).unwrap();
    let (w, h, copies) = cells_and_copies(&mut s);

    select(&mut s, &[input]);
    s.execute("plugin.run", &json!({"id": id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(command, "plugin.run", "the journal records the filter run");
    select(&mut s, &[repeater]);
    assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies), "the live run");

    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[repeater]);
    assert_eq!(cells_and_copies(&mut s), (w, h, copies));
    select(&mut s, &[input]);
    s.replay(&command, &params).unwrap();
    select(&mut s, &[repeater]);
    assert_eq!(cells_and_copies(&mut s), (2.0 * w, h, copies), "the replayed run");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// A make that a plug-in run calls with data uses the packet's spacing in the run and when its
/// journal entry plays back.
#[test]
fn a_make_called_by_a_plugin_uses_explicit_data_live_and_on_replay() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let (boundary, square) = shapes(&mut s);
    let input = rect(&mut s, 20.0, 20.0, 5.0, 5.0);
    select(&mut s, &[input]);
    let id = "test.engine.repeaterexplicitdata";
    let params = json!({
        "ids": [boundary.0, square.0],
        "data": {"format": "vectorcraft.repeater.geometry", "geometry": {"extentW": 10, "extentH": 10, "spaceX": 11}}
    });
    install_make_repeater_then_remove(&mut s, id, &params);
    s.execute("plugin.run", &json!({"id": id})).unwrap();
    let (command, params) = s.journal.last().unwrap().clone();
    assert_eq!(command, "plugin.run", "the journal records the filter run");
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(11.0), "the live filter run uses the packet's spacing");

    s.execute("edit.undo", &json!({})).unwrap();
    select(&mut s, &[input]);
    s.replay(&command, &params).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(11.0), "the replayed filter run uses the packet's spacing");
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// A failed `command.batch`, with `discard` or without, a failed script run and a plug-in run that
/// is put back each leave the Repeater new ones start from as it was before them.
#[test]
fn a_run_that_is_put_back_leaves_the_repeater_new_ones_start_from() {
    let mut s = session();
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let before = s.repeater_last.clone();
    assert!(before.is_some());
    let (b, sq) = other_shapes(&mut s);
    select(&mut s, &[b, sq]);
    let make = json!({"command": "object.repeater.make", "params": {"ids": [b.0, sq.0], "spaceX": 3}});
    let refused = json!({"command": "object.repeater.options", "params": {"extentW": 0}});
    assert!(s.execute("command.batch", &json!({"commands": [make, refused]})).is_err());
    assert_eq!(s.repeater_last, before, "the failed batch");
    let turn = json!({"command": "object.repeater.options", "params": {"ids": [made.0], "angle": 45}});
    // Undo commits the turn before undoing it, which ends the interaction the batch needs.
    let undo = json!({"command": "edit.undo"});
    let error = s.execute("command.batch", &json!({"discard": true, "commands": [turn, undo]})).unwrap_err().to_string();
    assert!(error.contains("`edit.undo`) failed: it ended the preview it ran in"), "{error}");
    assert_eq!(s.repeater_last, before, "the failed batch with discard");
    let source = format!("vc.run('object.repeater.make', {{ids: [{}, {}], spaceX: 3}}); throw new Error('stop');", b.0, sq.0);
    let error = s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap_err().to_string();
    assert!(error.contains("Error: stop"), "{error}");
    assert_eq!(s.repeater_last, before, "the failed script run");
    s.execute("object.transform", &json!({"ids": [made.0], "matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
    assert_eq!(s.repeater_last, before, "the transform leaves the remembered settings to be read by the next command");
    let before_doc = s.doc().unwrap().doc.clone();
    let run = crate::cmd::plugin_call::transaction(&mut s, "Make Repeater", |s| {
        let calls = crate::cmd::plugin_call::Calls::of(s, true, true);
        crate::cmd::plugin_call::call(s, &calls, "object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3}))
            .expect("the make succeeds before rollback");
        assert_ne!(s.repeater_last, before, "the make refreshes the remembered settings from the transformed Repeater");
        Err(EngineError::Other("stop".into()))
    });
    assert!(matches!(run, Err(EngineError::Other(reason)) if reason == "stop"));
    assert_eq!(s.repeater_last, before, "the plug-in run's put-back");
    assert!(std::sync::Arc::ptr_eq(&before_doc, &s.doc().unwrap().doc), "the plug-in run restores the document");
}

#[test]
fn a_command_that_panics_leaves_the_repeater_new_ones_start_from() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    let before = s.repeater_last.clone();
    shapes(&mut s);
    let run = s.run_guarded("test.panic", |s| {
        s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap();
        assert_ne!(s.repeater_last, before, "the make is remembered until the panic");
        panic!("after the make")
    });
    assert!(matches!(run, Err(EngineError::Internal { msg, .. }) if msg.contains("after the make")));
    assert_eq!(s.repeater_last, before);
}
