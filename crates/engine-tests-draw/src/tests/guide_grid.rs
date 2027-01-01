//! Guide Grid (`guide.grid`): where its guides go, which guides it leaves and deletes, and its
//! presets (`guide.gridPresets.*`).

use serde_json::{Value, json};
use vectorcraft_engine::cmd::guide_grid::LOCKED;

use crate::*;

/// A document whose one artboard is 580 by 290 pt: 58 units of 10 pt across, and of 5 pt down.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 580, "height": 290})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn grid(s: &mut Session, p: Value) -> Value {
    run(s, "guide.grid", p)
}

fn refused(s: &mut Session, id: &str, p: Value) -> String {
    match s.execute(id, &p) {
        Err(EngineError::BadParams { msg, .. }) => msg,
        other => panic!("{id} {p}: {other:?}"),
    }
}

/// The settings the list gives for the preset `name`.
fn preset(s: &mut Session, name: &str) -> Value {
    let list = run(s, "guide.gridPresets.list", json!({}));
    let row = list["presets"].as_array().unwrap().iter().find(|p| p["name"] == name);
    row.unwrap_or_else(|| panic!("no preset {name}"))["settings"].clone()
}

/// The places of the vertical or horizontal guides, ascending.
fn places(s: &Session, vertical: bool) -> Vec<f64> {
    let mut at: Vec<f64> = s.doc().unwrap().doc.ruler_guides().iter().filter(|g| g.vertical == vertical).map(|g| g.pos).collect();
    at.sort_by(f64::total_cmp);
    at
}

fn near(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn a_count_fills_the_room_between_the_margins_with_equal_columns() {
    let mut s = session();
    let n = undo_len(&s);
    let r = grid(&mut s, json!({"columns": 3, "columnGutter": 20, "marginLeft": 40, "marginRight": 20, "marginTop": 10}));
    let at = places(&s, true);
    let widths: Vec<f64> = at.as_chunks::<2>().0.iter().map(|[left, right]| right - left).collect();
    assert_eq!((r["columns"].clone(), r["rows"].clone(), widths.len()), (json!(3), json!(0), 3));
    assert!(widths.iter().all(|w| (w - widths[0]).abs() < 1e-6), "{widths:?}");
    assert_eq!((at.first(), at.last()), (Some(&40.0), Some(&560.0)));
    assert!((at[2] - at[1] - 20.0).abs() < 1e-6, "the gutter is between two columns: {at:?}");
    assert_eq!(places(&s, false), [10.0, 290.0], "no rows: the guides at the margins only");
    assert_eq!(undo_len(&s), n + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.ruler_guides(), []);
}

#[test]
fn columns_without_a_gutter_share_a_guide() {
    let mut s = session();
    let r = grid(&mut s, json!({"columns": 2, "rows": 2}));
    assert_eq!((places(&s, true), places(&s, false)), (vec![0.0, 290.0, 580.0], vec![0.0, 145.0, 290.0]));
    assert_eq!(r["added"], 6);
}

#[test]
fn a_width_alone_makes_as_many_whole_columns_as_fit() {
    let mut s = session();
    let r = grid(&mut s, json!({"columnWidth": 100, "columnGutter": 20}));
    assert_eq!(r["columns"], 5, "five columns and four gutters fill the 580 pt");
    let mut s = session();
    let r = grid(&mut s, json!({"columnWidth": 100, "columnGutter": 20, "marginRight": 1}));
    assert_eq!(r["columns"], 4, "a fifth one no longer fits");
    let msg = refused(&mut s, "guide.grid", json!({"columnWidth": 600}));
    assert!(msg.contains("do not fit"), "{msg}");
    assert!(refused(&mut s, "guide.grid", json!({"columnWidth": 1})).contains("more than"), "580 columns are too many");
}

/// The margins leave 9.01 pt, which is 9.009999999999991 in floating point: ten columns of the minimum
/// width and nine gutters of 1 pt.
#[test]
fn calculated_cells_of_the_minimum_size_fit_in_a_rounded_area() {
    for (count, size, gutter, far, room) in
        [("columns", "columnWidth", "columnGutter", "marginRight", 580.0), ("rows", "rowHeight", "rowGutter", "marginBottom", 290.0)]
    {
        let mut s = session();
        let p = json!({count: 10, gutter: 1, far: room - 9.01});
        assert_eq!(grid(&mut s, p.clone())[count], 10);
        let vertical = count == "columns";
        let at = places(&s, vertical);
        assert_eq!(at.len(), 20, "{at:?}");
        let mut given = p.clone();
        given[size] = json!(0.001);
        assert_eq!(grid(&mut s, given.clone())["added"], 0, "the minimum given makes the same grid");
        given[size] = json!(0.000_999_999_9);
        assert!(refused(&mut s, "guide.grid", given).contains(size), "a size that is given has no tolerance");
        let mut less = p;
        less[far] = json!(room - 9.009);
        assert!(refused(&mut s, "guide.grid", less).contains(count), "cells of 0.0009 pt are too small");
        // One cell of the minimum size between the margins.
        assert_eq!(grid(&mut s, json!({count: 1, far: room - 0.001}))[count], 1);
    }
}

#[test]
fn a_number_of_columns_of_a_width_stands_where_it_is_aligned() {
    for (align, first) in [("left", 0.0), ("center", 180.0), ("right", 360.0)] {
        let mut s = session();
        grid(&mut s, json!({"columns": 2, "columnWidth": 100, "columnGutter": 20, "alignColumns": align}));
        let mut want = vec![0.0, first, first + 100.0, first + 120.0, first + 220.0, 580.0];
        want.dedup();
        assert!(near(&places(&s, true), &want), "{align}: {:?}", places(&s, true));
    }
    let mut s = session();
    grid(&mut s, json!({"rows": 1, "rowHeight": 90, "alignRows": "bottom"}));
    assert!(near(&places(&s, false), &[0.0, 200.0, 290.0]));
    let msg = refused(&mut s, "guide.grid", json!({"columns": 6, "columnWidth": 100}));
    assert!(msg.contains("do not fit"), "{msg}");
}

/// Karl Gerstner's grid of 58 units with gutters of 2 has fields of a whole number of units for two
/// to six columns.
#[test]
fn the_gerstner_presets_make_fields_of_whole_units() {
    for (n, units) in [(2, 28.0), (3, 18.0), (4, 13.0), (5, 10.0), (6, 8.0)] {
        let mut s = session();
        let settings = preset(&mut s, &format!("Gerstner Grid {n}×{n}"));
        let r = grid(&mut s, settings);
        assert_eq!((r["columns"].clone(), r["rows"].clone()), (json!(n), json!(n)));
        for (vertical, unit) in [(true, 10.0), (false, 5.0)] {
            let at = places(&s, vertical);
            assert_eq!(at.len(), 2 * n);
            assert!((at[1] - at[0] - units * unit).abs() < 1e-6 && (at[2] - at[1] - 2.0 * unit).abs() < 1e-6, "{n}: {at:?}");
        }
    }
}

#[test]
fn the_guides_follow_the_artboard_or_cross_the_canvas() {
    let mut s = session();
    run(&mut s, "artboard.new", json!({"x": 1000, "y": 50, "width": 100, "height": 100}));
    let id = |s: &Session, i: usize| s.doc().unwrap().doc.artboards[i].id;
    let second = id(&s, 1);
    grid(&mut s, json!({"columns": 1, "artboard": 1}));
    assert_eq!((places(&s, true), places(&s, false)), (vec![1000.0, 1100.0], vec![50.0, 150.0]));
    let boards = |s: &Session| s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.artboard).collect::<Vec<_>>();
    assert_eq!(boards(&s), [Some(second); 4]);
    // The same places again for the canvas: other guides.
    assert_eq!(grid(&mut s, json!({"columns": 1, "artboard": 1, "scope": "canvas"}))["added"], 4);
    assert_eq!(boards(&s).iter().filter(|b| b.is_none()).count(), 4);
}

#[test]
fn the_selection_gives_the_area_and_canvas_guides() {
    let mut s = session();
    refused(&mut s, "guide.grid", json!({"area": "selection", "columns": 2}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 60, "width": 80, "height": 40}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    grid(&mut s, json!({"area": "selection", "columns": 2}));
    assert_eq!((places(&s, true), places(&s, false)), (vec![100.0, 140.0, 180.0], vec![60.0, 100.0]));
    let boards: Vec<_> = s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.artboard).collect();
    assert_eq!(boards, [None; 5]);
    std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc).artboards.clear();
    assert_eq!(grid(&mut s, json!({"area": "selection", "columns": 1, "marginLeft": 5, "artboard": "ignored"}))["added"], 1);
    refused(&mut s, "guide.grid", json!({"columns": 1}));
}

/// A replay makes the guides on the artboard that was active in the original run.
#[test]
fn the_journal_keeps_the_artboard() {
    let mut s = session();
    grid(&mut s, json!({"columns": 2}));
    let (id, p) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &p["artboard"]), ("guide.grid", &json!(0)));
}

#[test]
fn a_grid_that_is_there_adds_nothing() {
    let mut s = session();
    grid(&mut s, json!({"columns": 3, "columnGutter": 7}));
    let (n, before) = (undo_len(&s), s.doc().unwrap().doc.ruler_guides());
    for replace in [false, true] {
        let r = grid(&mut s, json!({"columns": 3, "columnGutter": 7, "replace": replace}));
        assert_eq!((r["added"].clone(), r["removed"].clone()), (json!(0), json!(0)));
    }
    assert_eq!((undo_len(&s), s.doc().unwrap().doc.ruler_guides()), (n, before));
    // A second grid adds only the guides the first one has not.
    assert_eq!(grid(&mut s, json!({"rows": 2}))["added"], 1);
}

#[test]
fn replace_deletes_the_other_guides_of_its_scope_that_can_be_edited() {
    let mut s = session();
    let guide = |s: &mut Session, p: Value| {
        let i = run(s, "guide.add", p)["index"].as_u64().unwrap() as usize;
        s.doc().unwrap().doc.ruler_guides()[i].id.unwrap()
    };
    let gone = guide(&mut s, json!({"vertical": true, "pos": 33, "artboard": 0}));
    let kept = guide(&mut s, json!({"vertical": true, "pos": 290, "artboard": 0}));
    let locked = guide(&mut s, json!({"vertical": true, "pos": 44, "artboard": 0}));
    let hidden = guide(&mut s, json!({"vertical": true, "pos": 55, "artboard": 0}));
    let canvas = guide(&mut s, json!({"vertical": true, "pos": 66}));
    run(&mut s, "layer.setProps", json!({"ids": [locked.0], "locked": true}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden.0], "visible": false}));
    let n = undo_len(&s);
    let r = grid(&mut s, json!({"columns": 2, "replace": true}));
    assert_eq!((r["added"].clone(), r["removed"].clone(), undo_len(&s)), (json!(4), json!(1), n + 1));
    let ids: Vec<_> = s.doc().unwrap().doc.ruler_guides().iter().filter_map(|g| g.id).collect();
    assert!(!ids.contains(&gone));
    assert!([kept, locked, hidden, canvas].iter().all(|id| ids.contains(id)), "{ids:?}");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.ruler_guide(gone).is_some());
}

#[test]
fn canvas_replacement_only_deletes_the_extra_canvas_guide() {
    let mut s = session();
    grid(&mut s, json!({"scope": "canvas"}));
    let canvas_grid = s.doc().unwrap().doc.ruler_guides();
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 33, "artboard": 0}));
    let kept = s.doc().unwrap().doc.ruler_guides();
    assert_eq!(kept.len(), canvas_grid.len() + 1);
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 33}));
    let before = s.doc().unwrap().doc.ruler_guides();
    let n = undo_len(&s);
    let r = grid(&mut s, json!({"scope": "canvas", "replace": true}));
    assert_eq!(r, json!({"added": 0, "removed": 1, "columns": 0, "rows": 0}));
    assert_eq!((s.doc().unwrap().doc.ruler_guides(), undo_len(&s)), (kept, n + 1));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.ruler_guides(), before);
}

#[test]
fn replacement_without_an_editable_layer_leaves_the_guides_and_undo_alone() {
    let mut s = session();
    run(&mut s, "guide.add", json!({"vertical": true, "pos": 33, "artboard": 0}));
    let layer = s.doc().unwrap().doc.default_layer().unwrap();
    run(&mut s, "layer.setProps", json!({"ids": [layer.0], "locked": true}));
    let before = s.doc().unwrap().doc.ruler_guides();
    let n = undo_len(&s);
    let error = s.execute("guide.grid", &json!({"replace": true})).unwrap_err();
    assert!(error.to_string().contains("target layer"), "{error}");
    assert_eq!((s.doc().unwrap().doc.ruler_guides(), undo_len(&s)), (before, n));
}

#[test]
fn locked_guides_are_added_to_but_not_replaced() {
    let mut s = session();
    run(&mut s, "view.guides.lock", json!({"locked": true}));
    assert_eq!(refused(&mut s, "guide.grid", json!({"columns": 2, "replace": true})), LOCKED);
    assert_eq!(s.doc().unwrap().doc.ruler_guides(), []);
    assert_eq!(grid(&mut s, json!({"columns": 2}))["added"], 5);
}

#[test]
fn settings_that_make_no_grid_are_errors() {
    let mut s = session();
    let n = undo_len(&s);
    for (p, says) in [
        (json!({"columns": 501}), "columns"),
        (json!({"columns": 2.5}), "columns"),
        (json!({"columns": 0, "columnWidth": 10}), "columnWidth"),
        (json!({"rowHeight": 0}), "rowHeight"),
        (json!({"columnWidth": 0.0005}), "columnWidth"),
        (json!({"marginLeft": -1}), "marginLeft"),
        (json!({"marginLeft": 300, "marginRight": 280}), "margins"),
        (json!({"columns": 4, "columnGutter": 200}), "columns"),
        (json!({"gutterUnits": 2}), "gridUnits"),
        (json!({"gridUnits": 0}), "gridUnits"),
        (json!({"gridUnits": 10001}), "gridUnits"),
        (json!({"gridUnits": 10, "gutterUnits": 11}), "gutterUnits"),
        (json!({"gridUnits": 10, "columnGutter": 0}), "columnGutter"),
        (json!({"gridUnits": 10, "rowHeight": 20}), "rowHeight"),
        (json!({"alignRows": "left"}), "alignRows"),
        (json!({"area": "page"}), "area"),
        (json!({"scope": true}), "scope"),
        (json!({"replace": "true"}), "replace"),
    ] {
        let msg = refused(&mut s, "guide.grid", p.clone());
        assert!(msg.contains(says), "{p}: {msg}");
    }
    assert!(matches!(s.execute("guide.grid", &json!({"artboard": 1})), Err(EngineError::Other(msg)) if msg == "no such artboard"));
    assert_eq!((undo_len(&s), s.doc().unwrap().doc.ruler_guides()), (n, vec![]));
}

#[test]
fn a_preset_in_grid_units_leaves_room_for_cells() {
    let mut s = session();
    for axis in ["columns", "rows"] {
        let mut p = json!({"name": "Magazine", "gridUnits": 10, "gutterUnits": 5});
        p[axis] = json!(3);
        let msg = refused(&mut s, "guide.gridPresets.save", p.clone());
        assert!(msg.contains("`gutterUnits`") && msg.contains(axis), "{msg}");
        p["gutterUnits"] = json!(4);
        run(&mut s, "guide.gridPresets.save", p);
        let saved = preset(&mut s, "Magazine");
        assert_eq!(grid(&mut s, saved)[axis], 3);
    }
}

fn names(s: &mut Session) -> Vec<(String, bool)> {
    let r = run(s, "guide.gridPresets.list", json!({}));
    r["presets"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap().into(), p["builtIn"].as_bool().unwrap())).collect()
}

#[test]
fn presets_save_change_rename_and_delete() {
    let mut s = session();
    let built_in = names(&mut s);
    assert!(!built_in.is_empty() && built_in.iter().all(|(_, built_in)| *built_in), "{built_in:?}");
    let settings = json!({"columns": 4, "columnGutter": 9.5, "rows": 2, "rowHeight": 30, "alignRows": "center", "marginTop": 12});
    let mut p = settings.clone();
    p["name"] = json!(" Magazine ");
    assert_eq!(run(&mut s, "guide.gridPresets.save", p), json!({"name": "Magazine", "created": true}));
    // The list gives the settings as guide.grid takes them.
    let listed = preset(&mut s, "Magazine");
    for (key, v) in settings.as_object().unwrap() {
        assert_eq!(listed[key].as_f64(), v.as_f64(), "{key}");
    }
    assert_eq!(listed["alignRows"], "center");
    grid(&mut s, listed);
    assert_eq!(grid(&mut s, settings)["added"], 0, "the preset makes the grid its settings make");
    // Without settings a rename keeps them; with settings they replace all of the old ones.
    let saved = s.prefs.guide_grid_presets[0].grid;
    assert_eq!(run(&mut s, "guide.gridPresets.save", json!({"name": "Magazine", "newName": "Book"}))["name"], "Book");
    assert_eq!(s.prefs.guide_grid_presets[0].grid, saved);
    assert_eq!(run(&mut s, "guide.gridPresets.save", json!({"name": "book", "columns": 2}))["created"], false);
    let changed = &s.prefs.guide_grid_presets[0];
    assert_eq!((changed.name.as_str(), changed.grid.columns.count, changed.grid.rows.size), ("Book", Some(2), None));
    // The preferences keep it.
    let read: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::to_value(&s.prefs).unwrap()).unwrap();
    assert_eq!(read.guide_grid_presets, s.prefs.guide_grid_presets);
    run(&mut s, "prefs.reset", json!({}));
    assert_eq!(read.guide_grid_presets, s.prefs.guide_grid_presets, "a reset keeps the presets");
    assert_eq!(run(&mut s, "guide.gridPresets.delete", json!({"name": "BOOK"})), json!({"deleted": "Book"}));
    assert_eq!(names(&mut s), built_in);
}

#[test]
fn a_saved_preset_with_a_name_that_cannot_be_saved_is_not_listed() {
    let mut s = session();
    let built_in = names(&mut s);
    s.prefs.guide_grid_presets = serde_json::from_value(json!([{"name": "Rule of Thirds"}, {"columns": {"count": 2}}])).unwrap();
    assert_eq!(names(&mut s), built_in);
}

/// Preferences written elsewhere can hold a name with spaces around it, which the commands take off the
/// names they are given.
#[test]
fn a_saved_preset_with_spaces_around_its_name_is_found() {
    let mut s = session();
    let built_in = names(&mut s);
    let saved = json!({"guideGridPresets": [{"name": " Magazine\t", "columns": {"count": 2}}]});
    let read = |s: &mut Session| {
        let (prefs, unread) = Prefs::from_saved(saved.as_object().unwrap());
        assert_eq!(unread, []);
        s.prefs = prefs;
    };
    read(&mut s);
    assert_eq!(names(&mut s).last().unwrap(), &("Magazine".to_string(), false));
    assert!(s.has_guide_grid_preset("magazine"));
    let renamed = run(&mut s, "guide.gridPresets.save", json!({"name": "Magazine", "newName": "Book"}));
    assert_eq!(renamed, json!({"name": "Book", "created": false}));
    assert_eq!(preset(&mut s, "Book")["columns"], 2);
    read(&mut s);
    assert_eq!(run(&mut s, "guide.gridPresets.delete", json!({"name": " Magazine\t"})), json!({"deleted": "Magazine"}));
    assert_eq!(names(&mut s), built_in);
}

/// Each preset stays reachable when a name with spaces around it is another preset's without them.
#[test]
fn a_saved_name_with_spaces_that_another_preset_has_gets_a_number() {
    let preset = |name: &str, columns: usize| json!({"name": name, "columns": {"count": columns}});
    let saved = json!({"guideGridPresets": [preset(" Magazine ", 2), preset("magazine", 3), preset("Magazine ", 4), preset("  ", 5)]});
    let (prefs, unread) = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!(unread, []);
    let read: Vec<_> = prefs.guide_grid_presets.iter().map(|p| (p.name.as_str(), p.grid.columns.count)).collect();
    assert_eq!(read, [("Magazine 2", Some(2)), ("magazine", Some(3)), ("Magazine 3", Some(4)), ("", Some(5))]);
}

/// The preset libraries whose built-in names come first read their saved names without spaces around them.
#[test]
fn preset_libraries_read_their_names_without_spaces_around_them() {
    let gradient = json!(Session::new().gradient_presets()[0].gradient);
    let libraries = [
        "flattenerPresets",
        "tracePresets",
        "gradientPresets",
        "pdfPresets",
        "webExportPresets",
        "printPresets",
        "perspectivePresets",
        "guideGridPresets",
    ];
    let mut saved = json!({});
    for library in libraries {
        saved[library] = json!([{"name": " My Own ", "gradient": gradient}]);
    }
    let (prefs, unread) = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!(unread, []);
    let read = prefs.to_json();
    for library in libraries {
        assert_eq!(read[library][0]["name"], "My Own", "{library}");
    }
}

/// A batch's artboard is that of the grids that name none.
#[test]
fn a_batch_passes_its_artboard_on() {
    let mut s = session();
    run(&mut s, "artboard.new", json!({"x": 1000, "y": 0, "width": 100, "height": 100}));
    let ids: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| Some(a.id)).collect();
    let boards = |s: &Session| s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.artboard).collect::<Vec<_>>();
    for (board, other) in [(0, 1), (1, 0)] {
        let step = |params: Value| json!({"artboard": board, "commands": [{"command": "guide.grid", "params": params}]});
        run(&mut s, "command.batch", step(json!({})));
        assert_eq!(boards(&s), [ids[board]; 4]);
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "command.batch", step(json!({"artboard": other})));
        assert_eq!(boards(&s), [ids[other]; 4]);
        run(&mut s, "edit.undo", json!({}));
    }
}

#[test]
fn the_selection_can_give_the_area_of_artboard_guides() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 60, "width": 80, "height": 40}));
    run(&mut s, "stroke.set", json!({"weight": 4}));
    let board = s.doc().unwrap().doc.artboards[0].id;
    grid(&mut s, json!({"area": "selection", "scope": "artboard", "artboard": 0}));
    let boards: Vec<_> = s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.artboard).collect();
    assert_eq!(boards, [Some(board); 4]);
    let (vertical, horizontal) = (places(&s, true), places(&s, false));
    assert!(near(&vertical, &[98.0, 182.0]) && near(&horizontal, &[58.0, 102.0]), "the art with its stroke: {vertical:?} {horizontal:?}");
}

#[test]
fn an_invalid_saved_preset_stays_unlisted_until_replaced() {
    let mut s = session();
    let built_in = names(&mut s);
    s.prefs.guide_grid_presets = serde_json::from_value(json!([{"name": "Magazine", "columns": {"size": 0.0005}}])).unwrap();
    assert_eq!(names(&mut s), built_in);
    assert!(!s.has_guide_grid_preset("magazine"));
    run(&mut s, "guide.gridPresets.save", json!({"name": "magazine", "columns": 2}));
    assert!(s.has_guide_grid_preset("MAGAZINE"));
    assert_eq!(s.prefs.guide_grid_presets.len(), 1);
    assert_eq!(preset(&mut s, "Magazine")["columns"], 2);
}

#[test]
fn built_in_and_taken_preset_names_are_refused() {
    let mut s = session();
    for name in ["One", "Two"] {
        run(&mut s, "guide.gridPresets.save", json!({"name": name, "columns": 2}));
    }
    let before = s.prefs.guide_grid_presets.clone();
    for (id, p) in [
        ("guide.gridPresets.save", json!({"name": "3 columns", "columns": 2})),
        ("guide.gridPresets.save", json!({"name": "One", "newName": "Rule of Thirds"})),
        ("guide.gridPresets.save", json!({"name": "One", "newName": "two"})),
        ("guide.gridPresets.save", json!({"name": "One", "newName": false})),
        ("guide.gridPresets.save", json!({"name": "New"})),
        ("guide.gridPresets.save", json!({"name": "  ", "columns": 2})),
        ("guide.gridPresets.save", json!({"name": "x".repeat(4001), "columns": 2})),
        ("guide.gridPresets.save", json!({"columns": 2})),
        ("guide.gridPresets.save", json!({"name": "One", "columns": 0, "columnWidth": 5})),
        ("guide.gridPresets.delete", json!({"name": "3 Columns"})),
        ("guide.gridPresets.delete", json!({"name": "Three"})),
        ("guide.gridPresets.delete", json!({})),
    ] {
        refused(&mut s, id, p);
    }
    assert_eq!(s.prefs.guide_grid_presets, before);
}
