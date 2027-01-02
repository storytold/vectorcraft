//! Preferences: `prefs.get` / `prefs.set` / `prefs.reset` / `prefs.list`.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::cmd::prefscmds::{PREF_CATEGORIES, PREF_GROUPS, PREF_SPECS, PREFS_FORMAT, validate};
use crate::*;

#[test]
fn keep_drawing_tool_during_selection_hold_defaults_off_and_round_trips() {
    let key = "keepDrawingToolDuringSelectionHold";
    let legacy: Prefs = serde_json::from_value(json!({"ctrlClickSelectsBehind": false})).unwrap();
    assert_eq!(legacy.to_json()[key], json!(false));

    let mut s = Session::new();
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));
    set_pref(&mut s, key, json!(true));
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(saved.to_json()[key], json!(true));
    s.execute("prefs.reset", &json!({"category": "Selection & Anchor Display"})).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));
}

/// Hide Anchor Points with the Selection and Shape Tools is on in new preferences and in saved preferences from before
/// it, and stays off once it is turned off and saved.
#[test]
fn hiding_anchors_with_the_selection_and_shape_tools_defaults_on_and_round_trips() {
    let key = "hideAnchorsWithSelectionAndShapeTools";
    let mut older = Prefs::default().to_json();
    assert_eq!(older.as_object_mut().unwrap().remove(key), Some(json!(true)));
    let older: Prefs = serde_json::from_value(older).unwrap();
    assert!(older.hide_anchors_with_selection_and_shape_tools);

    let mut s = Session::new();
    set_pref(&mut s, key, json!(false));
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(!saved.hide_anchors_with_selection_and_shape_tools);
    s.execute("prefs.reset", &json!({"category": "Selection & Anchor Display"})).unwrap();
    assert!(s.prefs.hide_anchors_with_selection_and_shape_tools);
}

/// Saved preferences whose value has the wrong type are named and get their defaults. The other preferences are read,
/// and a key this version does not have is not named.
#[test]
fn saved_preferences_of_the_wrong_type_are_named_and_the_others_are_read() {
    let saved = json!({"keyboardIncrement": 7, "lockGuidesByDefault": true, "notAPreference": 1});
    let mut expected = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!((expected.0.keyboard_increment, expected.0.lock_guides_by_default), (7.0, true));
    assert_eq!(expected.1, []);

    let bad = [
        ("snappingTolerance", json!("wide")),
        ("constrainAngle", json!([45.0])),
        ("showSliceNumbers", json!(null)),
        ("hyphenationLanguage", json!(5)),
        ("printPresets", json!({"name": "Proof"})),
        ("toolSettings", json!([{"pen": {}}])),
        ("pathfinder", json!([0.5, "yes"])),
        ("transparencyGridSize", json!({"large": null, "small": null})),
    ];
    let mut damaged = saved;
    for (key, value) in bad {
        damaged[key] = value;
        expected.1.push(UnreadPreference { key: key.into(), entries: vec![] });
    }
    let (prefs, mut unread) = Prefs::from_saved(damaged.as_object().unwrap());
    unread.sort_unstable();
    expected.1.sort_unstable();
    assert_eq!((prefs, unread), expected);
}

/// A saved number outside its preference's range is named and gets the default, and the preferences saved with it are
/// read. So is a number in a group of options, which keeps its other entries. The ends of a range are inside it, and so
/// is every default. The Hold Shortcut Delay and UI Scaling are read as saved: they are brought inside the range in use.
#[test]
fn saved_numbers_outside_their_range_are_named_and_get_the_default() {
    let from_saved = |saved: Value| Prefs::from_saved(saved.as_object().unwrap());
    let outside = [
        ("keyboardIncrement", json!(1e300)),
        ("keyboardIncrement", json!(-5)),
        ("keyboardIncrement", json!(0)),
        ("constrainAngle", json!(360.5)),
        ("rotationTickStep", json!(0)),
        ("historyStates", json!(4)),
        ("historyStates", json!(1001)),
        ("renderThreads", json!(-2)),
        ("renderThreads", json!(65)),
        ("autosaveInterval", json!(0)),
    ];
    // Preferences saved without a `defaultsVersion` have version 0.
    let others = Prefs { lock_guides_by_default: true, defaults_version: 0, ..Default::default() };
    for (key, value) in outside {
        let (prefs, unread) = from_saved(json!({(key): value, "lockGuidesByDefault": true}));
        assert_eq!(prefs, others, "{key} {value}");
        assert_eq!(unread, [UnreadPreference { key: key.into(), entries: vec![] }], "{key} {value}");
    }

    let (prefs, mut unread) = from_saved(json!({
        "pathfinder": {"precision": 1e300, "removeUnpainted": true},
        "eyedropper": {"sampleSize": 2, "pickUp": {"character": false}},
    }));
    assert_eq!(prefs.pathfinder, PathfinderOptions { remove_unpainted: true, ..Default::default() });
    assert_eq!((prefs.eyedropper.sample_size, prefs.eyedropper.pick_up.character), (1, false));
    unread.sort_unstable();
    let named = |key: &str, entry: &str| UnreadPreference { key: key.into(), entries: vec![entry.into()] };
    assert_eq!(unread, [named("eyedropper", "sampleSize"), named("pathfinder", "precision")]);

    for ends in [
        json!({"keyboardIncrement": 0.001, "constrainAngle": -360.0, "historyStates": 5, "renderThreads": -1, "autosaveInterval": 1}),
        json!({"keyboardIncrement": 1296.0, "constrainAngle": 360.0, "historyStates": 1000, "renderThreads": 64, "autosaveInterval": 60}),
    ] {
        let (prefs, unread) = from_saved(ends.clone());
        assert_eq!(unread, []);
        let read = prefs.to_json();
        for (key, value) in ends.as_object().unwrap() {
            assert_eq!(&read[key], value, "{key}");
        }
    }
    assert_eq!(from_saved(Prefs::default().to_json()).1, []);

    let (prefs, unread) = from_saved(json!({"keyHoldDelay": 5.0, "uiScaling": 3.0}));
    assert_eq!((prefs.key_hold_delay, prefs.ui_scaling, unread), (5.0, 3.0, vec![]));
}

/// A saved list, map or group of options with entries that can't be read keeps the others in their order, and the
/// entries left out are named: by their name or key, and by their place in a list when they have no name.
#[test]
fn the_entries_of_a_saved_list_that_can_be_read_are_kept_and_the_others_are_named() {
    let saved = json!({
        "printPresets": [{"name": "Proof"}, {"name": "Broken", "settings": 5}, "Lost", {"name": ""}, {"name": 3}, {"name": "", "settings": 5}],
        "colorThemes": [{"name": "No colors"}],
        "toolSettings": {"pen": {"rubberBand": false}, "pencil": "smooth"},
        "scriptPreferences": {"count": {"integer": 4}, "size": {"length": 2}},
        "pathfinder": {"precision": 0.5, "removeUnpainted": "yes"},
    });
    let (prefs, mut unread) = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!(prefs.print_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Proof", ""]);
    assert_eq!(prefs.color_themes, []);
    assert_eq!(json!(prefs.tool_settings), json!({"pen": {"rubberBand": false}}));
    assert_eq!(json!(prefs.script_preferences), json!({"count": {"integer": 4}}));
    assert_eq!(prefs.pathfinder, PathfinderOptions { precision: 0.5, ..Default::default() });

    unread.sort_unstable();
    let unread: Vec<(&str, Vec<&str>)> = unread.iter().map(|u| (u.key.as_str(), u.entries.iter().map(String::as_str).collect())).collect();
    let expected = [
        ("colorThemes", vec!["No colors"]),
        ("pathfinder", vec!["removeUnpainted"]),
        ("printPresets", vec!["Broken", "#3", "#5", "#6"]),
        ("scriptPreferences", vec!["size"]),
        ("toolSettings", vec!["pencil"]),
    ];
    assert_eq!(unread, expected);
}

/// A group of options saved as a list of its fields in order, and a choice saved as an object of one key, are values
/// of the wrong type too, alone or in a list or a group.
#[test]
fn saved_options_in_a_list_and_choices_in_an_object_are_not_read() {
    let mut saved = json!({"keyboardIncrement": 7, "printPresets": [{"name": "Proof"}]});
    let (expected, _) = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!(expected.print_presets.len(), 1);
    for (key, value) in [
        ("pathfinder", json!([0.5, true])),
        ("pluginInstructionBudget", json!({"large": null})),
        ("transparencyGridSize", json!({"large": null})),
        ("printPresets", json!([{"name": "Proof"}, ["Lost"]])),
    ] {
        saved[key] = value;
    }
    let (prefs, mut unread) = Prefs::from_saved(saved.as_object().unwrap());
    assert_eq!(prefs, expected);
    unread.sort_unstable();
    let left_out = |key: &str, entries: &[&str]| UnreadPreference { key: key.into(), entries: entries.iter().map(|e| (*e).into()).collect() };
    let named = [
        left_out("pathfinder", &[]),
        left_out("pluginInstructionBudget", &[]),
        left_out("printPresets", &["#2"]),
        left_out("transparencyGridSize", &[]),
    ];
    assert_eq!(unread, named);
}

/// A saved version that can't be read does not make the settings saved with it older ones: they stay as saved.
#[test]
fn a_saved_version_that_cannot_be_read_updates_no_setting() {
    let saved = json!({
        "smoothBitmaps": true, "defaultsVersion": "1",
        "toolSettings": {"shapeBuilder": {"pickColorFrom": "artwork"}}, "toolSettingsVersion": "1"
    });
    let (mut prefs, mut unread) = Prefs::from_saved(saved.as_object().unwrap());
    unread.sort_unstable();
    assert_eq!(unread.iter().map(|u| u.key.as_str()).collect::<Vec<_>>(), ["defaultsVersion", "toolSettingsVersion"]);
    prefs.migrate_defaults();
    prefs.migrate_tool_settings();
    assert!(prefs.smooth_bitmaps);
    assert_eq!(prefs.tool_settings["shapeBuilder"]["pickColorFrom"], "artwork");
}

/// The Convert to Artboards Offset is 0 in new and older saved preferences, takes a length on either side of 0 and is
/// saved. A value out of range or that is no length is refused.
#[test]
fn convert_to_artboards_offset_defaults_to_zero_and_is_saved() {
    let key = "convertToArtboardsOffset";
    let older: Prefs = serde_json::from_value(json!({"artboardUpdateWhileDragging": false})).unwrap();
    assert_eq!(older.convert_to_artboards_offset, 0.0);

    let mut s = Session::new();
    set_pref(&mut s, key, json!("-0.5 in"));
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(saved.convert_to_artboards_offset, -36.0);
    let (least, most) = CONVERT_TO_ARTBOARDS_OFFSET_RANGE;
    for bad in [json!(least - 1.0), json!(most + 1.0), json!("wide"), json!(null)] {
        assert!(s.execute("prefs.set", &json!({"key": key, "value": bad})).is_err(), "{bad}");
        assert_eq!(s.prefs.convert_to_artboards_offset, -36.0, "{bad}");
    }
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert_eq!(s.prefs.convert_to_artboards_offset, 0.0);
}

/// The two settings that hide snapping controls are off in new and older saved preferences. Each is set on its own,
/// and saved preferences keep it.
#[test]
fn settings_that_hide_snapping_controls_default_off_and_are_kept_apart() {
    let (bar, properties) = ("hideStatusBarSnapping", "hidePropertiesSnapOptions");
    let legacy: Prefs = serde_json::from_value(json!({"taskBarPaintPopover": true})).unwrap();
    assert_eq!((&legacy.to_json()[bar], &legacy.to_json()[properties]), (&json!(false), &json!(false)));
    for (on, off) in [(bar, properties), (properties, bar)] {
        let mut s = Session::new();
        set_pref(&mut s, on, json!(true));
        let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
        assert_eq!((&saved.to_json()[on], &saved.to_json()[off]), (&json!(true), &json!(false)), "only {on} is saved as on");
    }
}

/// The status bar's render times are off in new preferences and in preferences saved before the setting existed. Saved
/// preferences keep the setting once it is on.
#[test]
fn status_bar_render_times_default_off_and_are_saved() {
    let key = "showStatusBarTimings";
    let legacy: Prefs = serde_json::from_value(json!({"taskBarPaintPopover": true})).unwrap();
    assert_eq!(legacy.to_json()[key], json!(false));
    let mut s = Session::new();
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(false));
    set_pref(&mut s, key, json!(true));
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(saved.show_status_bar_timings);
}

#[test]
fn transparency_grid_appearance_preserves_document_setup_and_export() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 64, "height": 64})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 24, "height": 24})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let setup = s.execute("document.setup", &json!({"gridSize": "large", "gridColors": ["#123456", "#abcdef"]})).unwrap();
    let export = json!({"format": "png", "scale": 1, "background": "transparent"});
    let before = s.execute("document.export", &export).unwrap();
    let pixels = before["dataBase64"].as_str().unwrap();
    s.execute("view.transparencyGrid", &json!({"on": true})).unwrap();
    let settings = json!({
        "transparencyGridOverride": true, "transparencyGridSize": "small",
        "transparencyGridColor1": "#1E1E1E", "transparencyGridColor2": "#1e1e1e"
    });
    s.execute("prefs.set", &json!({"values": settings})).unwrap();
    assert_eq!(s.execute("document.setup", &json!({})).unwrap(), setup);
    assert_eq!(s.execute("document.export", &export).unwrap()["dataBase64"], pixels);
    let saved = s.prefs.to_json();
    let read: Prefs = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(read.to_json()["transparencyGridColor1"], json!("#1e1e1e"));
    assert_eq!(read.to_json()["transparencyGridSize"], json!("small"));
    let invalid = json!({"values": {"transparencyGridColor1": "#abcdef", "transparencyGridColor2": "#ffffffff", "transparencyGridOverride": false}});
    assert!(s.execute("prefs.set", &invalid).is_err());
    assert_eq!(s.prefs.to_json(), saved, "a bad color leaves the appearance and override together");
    s.execute("prefs.reset", &json!({"category": "Guides & Grid"})).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "transparencyGridOverride"})).unwrap(), json!(false));
    assert_eq!(s.execute("document.setup", &json!({})).unwrap(), setup);
}

/// The saved preference reaches the real tool; older preferences keep Touching and invalid
/// values fail without changing the current setting.
#[test]
fn marquee_selection_preference_drives_the_selection_tool() {
    assert_eq!(serde_json::from_value::<Prefs>(json!({})).unwrap().marquee_selection, "touching");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    for (mode, selected) in [("touching", true), ("enclosed", false), ("directional", false)] {
        set_pref(&mut s, "marqueeSelection", json!(mode));
        s.execute("select.none", &json!({})).unwrap();
        for (k, x, y) in [(PointerKind::Down, 50.0, 50.0), (PointerKind::Drag, 150.0, 150.0), (PointerKind::Up, 150.0, 150.0)] {
            s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
        }
        assert_eq!(!s.doc().unwrap().selection.objects.is_empty(), selected, "{mode}");
        let persisted = s.prefs.to_json();
        assert_eq!(serde_json::from_value::<Prefs>(persisted).unwrap().marquee_selection, mode);
    }
    assert!(s.execute("prefs.set", &json!({"key": "marqueeSelection", "value": "unknown"})).is_err());
    assert_eq!(s.prefs.marquee_selection, "directional");
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs.marquee_selection, "touching");
}

#[test]
// test-lint: allow census the test is that the spec table, the Prefs fields and the categories list each other, so it reads every entry
fn every_spec_matches_a_prefs_field_and_back() {
    let all = Prefs::default().to_json();
    let obj = all.as_object().unwrap();
    for sp in PREF_SPECS {
        assert!(obj.contains_key(sp.key), "spec `{}` has no Prefs field", sp.key);
        assert!(PREF_CATEGORIES.contains(&sp.category), "spec `{}` has unknown category", sp.key);
        // Defaults validate against their own spec.
        assert!(validate(sp.key, &obj[sp.key]).is_ok(), "default of `{}` fails validation", sp.key);
    }
    // `defaultsVersion` says which defaults the file was saved with; it is not a preference to set.
    for k in obj.keys().filter(|k| *k != "defaultsVersion") {
        assert!(PREF_SPECS.iter().any(|s| s.key == k) || PREF_GROUPS.contains(&k.as_str()), "Prefs field `{k}` has no spec");
    }
    for c in PREF_CATEGORIES {
        assert!(PREF_SPECS.iter().any(|s| s.category == *c), "category {c} is empty");
    }
}

#[test]
fn set_and_get_keyboard_increment_drives_nudge() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "keyboardIncrement"})).unwrap(), json!(5.0));
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0})).unwrap();
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 15.0).abs() < 1e-9);
}

/// Ctrl/Cmd+arrow (`fine`) nudges by a tenth of the keyboard increment, and Shift+Ctrl+arrow
/// (`big` and `fine`) by one increment: art, direct-selected anchors and ruler guides, one undo
/// step per press, and repeated fine nudges add up to whole increments.
#[test]
fn fine_nudge_moves_a_tenth_of_the_keyboard_increment() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 5})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let x0 = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = undo(&s);
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "fine": true})).unwrap();
    assert!((x0(&s) - 10.5).abs() < 1e-9, "{}", x0(&s));
    assert_eq!(undo(&s), n + 1, "one undo step per press");
    s.execute("object.nudge", &json!({"dx": -1, "dy": 0, "big": true, "fine": true})).unwrap();
    assert!((x0(&s) - 5.5).abs() < 1e-9, "Shift+Ctrl: one increment, {}", x0(&s));
    for _ in 0..10 {
        s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "fine": true})).unwrap();
    }
    assert!((x0(&s) - 10.5).abs() < 1e-9, "ten fine nudges are one increment, {}", x0(&s));
    assert_eq!(undo(&s), n + 12);

    // Direct-selected anchors.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]]})).unwrap();
    let p0 = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    let before = p0(&s);
    s.execute("object.nudge", &json!({"dx": 0, "dy": 1, "fine": true})).unwrap();
    let d = p0(&s) - before;
    assert!(d.x.abs() < 1e-9 && (d.y - 0.5).abs() < 1e-9, "{d:?}");

    // Ruler guides.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "fine": true})).unwrap();
    let pos = s.doc().unwrap().doc.ruler_guides()[0].pos;
    assert!((pos - 100.5).abs() < 1e-9, "{pos}");

    assert!(s.execute("object.nudge", &json!({"dx": 1, "fine": "true"})).is_err());
}

#[test]
fn set_rejects_out_of_range_and_wrong_types() {
    let mut s = Session::new();
    assert!(s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": -1})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "anchorSize", "value": 9})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "anchorSize", "value": 2.5})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "scaleStrokes", "value": 3})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "uiBrightness", "value": "purple"})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "gridColor", "value": "#12345"})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "nope", "value": 1})).is_err());
    assert!(s.execute("prefs.set", &json!({"key": "scaleStrokes"})).is_err());
    assert_eq!(s.prefs, Prefs::default());
}

#[test]
fn set_normalizes_strings_labels_and_colours() {
    let mut s = Session::new();
    let r = s
        .execute(
            "prefs.set",
            &json!({"values": {"uiBrightness": "Medium Light", "gridColor": "ABCDEF", "keyboardIncrement": "2.5 pt", "scaleStrokes": "false"}}),
        )
        .unwrap();
    assert_eq!(r["uiBrightness"], json!("mediumLight"));
    assert_eq!(s.prefs.grid_color, "#abcdef");
    assert_eq!(s.prefs.keyboard_increment, 2.5);
    assert!(!s.prefs.scale_strokes);
}

/// Contrast starts at Standard and takes High and System by id or label.
#[test]
fn contrast_takes_standard_high_and_system() {
    let mut s = Session::new();
    assert_eq!(s.prefs.ui_contrast, "standard");
    for (value, saved) in [("System", "system"), ("high", "high"), ("system", "system"), ("Standard", "standard")] {
        s.execute("prefs.set", &json!({"key": "uiContrast", "value": value})).unwrap();
        assert_eq!(s.prefs.ui_contrast, saved);
    }
    assert!(s.execute("prefs.set", &json!({"key": "uiContrast", "value": "auto"})).is_err());
    assert_eq!(s.prefs.ui_contrast, "standard");
}

/// Panel Dividers starts at Gray, also in preferences saved without it, and takes its three choices by id or label.
#[test]
fn panel_dividers_take_gray_tint_and_glow() {
    let old: Prefs = serde_json::from_value(json!({"uiContrast": "high"})).unwrap();
    assert_eq!(old.panel_dividers, "gray");
    let mut s = Session::new();
    assert_eq!(s.prefs.panel_dividers, "gray");
    for (value, saved) in [("Accent Glow", "glow"), ("tint", "tint"), ("Gray", "gray"), ("glow", "glow")] {
        s.execute("prefs.set", &json!({"key": "panelDividers", "value": value})).unwrap();
        assert_eq!(s.prefs.panel_dividers, saved);
    }
    assert!(s.execute("prefs.set", &json!({"key": "panelDividers", "value": "red"})).is_err());
    assert_eq!(s.prefs.panel_dividers, "glow");
}

/// Underline Labels That Open a Panel is on in new preferences and in preferences saved without it. Saved preferences
/// keep it off once it is off, and it takes only true and false.
#[test]
fn underlined_panel_labels_default_on_and_are_saved() {
    let key = "underlinePanelLabels";
    let old: Prefs = serde_json::from_value(json!({"uiContrast": "high"})).unwrap();
    assert!(old.underline_panel_labels);
    let mut s = Session::new();
    assert_eq!(s.execute("prefs.get", &json!({"key": key})).unwrap(), json!(true));
    set_pref(&mut s, key, json!(false));
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(!saved.underline_panel_labels);
    assert!(s.execute("prefs.set", &json!({"key": key, "value": "hover"})).is_err());
    assert!(!s.prefs.underline_panel_labels);
}

#[test]
fn batch_set_is_atomic() {
    let mut s = Session::new();
    let before = s.prefs.keyboard_increment;
    assert!(s.execute("prefs.set", &json!({"values": {"keyboardIncrement": before + 1.0, "largeTabs": 99}})).is_err());
    assert_eq!(s.prefs.keyboard_increment, before);
}

#[test]
fn grid_prefs_apply_to_open_documents() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 36, "gridSubdivisions": 4}})).unwrap();
    let g = &s.doc().unwrap().doc.grid;
    assert_eq!((g.spacing, g.subdivisions), (36.0, 4));
}

/// A native document keeps the grid it was saved with until a grid preference is set, also to the value the preference
/// has. Another preference leaves the document's grid alone.
#[test]
fn setting_a_grid_pref_again_replaces_a_documents_own_grid() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 18, "gridSubdivisions": 3}})).unwrap();
    let native = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 36, "gridSubdivisions": 4}})).unwrap();
    s.execute("document.open", &json!({"name": "saved.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&native)})).unwrap();
    let grid = |s: &Session| {
        let g = &s.doc().unwrap().doc.grid;
        (g.spacing, g.subdivisions)
    };
    s.execute("prefs.set", &json!({"key": "gridsInBack", "value": false})).unwrap();
    assert_eq!(grid(&s), (18.0, 3));
    s.execute("prefs.set", &json!({"key": "gridlineEvery", "value": 36})).unwrap();
    assert_eq!(grid(&s), (36.0, 4));
}

/// The grid preferences are not an undo step in the documents they apply to, so undo and redo
/// leave the grid as the preferences set it.
#[test]
fn undo_and_redo_keep_the_grid_prefs() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 36, "gridSubdivisions": 4}})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let g = &s.doc().unwrap().doc.grid;
    assert_eq!((g.spacing, g.subdivisions), (36.0, 4));
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 18, "gridSubdivisions": 3}})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    let g = &s.doc().unwrap().doc.grid;
    assert_eq!((g.spacing, g.subdivisions), (18.0, 3));
}

/// Guides & Grid › Gridline every and Subdivisions (#394): set with no document open, as the
/// desktop app restores them at launch, they give `file.new`'s document their grid.
#[test]
fn grid_prefs_apply_to_new_documents() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 36, "gridSubdivisions": 4}})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let g = &s.doc().unwrap().doc.grid;
    assert_eq!((g.spacing, g.subdivisions), (36.0, 4));
}

/// An SVG file with no grid in it.
const GRIDLESS_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/></svg>"#;

/// Gridline every and Subdivisions (#394): an SVG or a plain PDF opens with their grid, while a
/// native file, and the native document a PDF saved with Preserve Editing carries, keep the grid
/// they were saved with.
#[test]
fn grid_prefs_apply_to_opened_files_without_a_grid() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 18, "gridSubdivisions": 3}})).unwrap();
    let native = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut pdf = |editing: bool| {
        let v = s.execute("document.exportPdf", &json!({"preserveEditing": editing})).unwrap();
        vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
    };
    let (editable, plain) = (pdf(true), pdf(false));
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 36, "gridSubdivisions": 4}})).unwrap();
    let mut open = |name: &str, bytes: &[u8]| {
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        let g = &s.doc().unwrap().doc.grid;
        (g.spacing, g.subdivisions, r["restored"].as_bool().unwrap())
    };
    assert_eq!(open("drawing.svg", GRIDLESS_SVG.as_bytes()), (36.0, 4, false));
    assert_eq!(open("plain.pdf", &plain), (36.0, 4, false));
    assert_eq!(open("saved.vectorcraft", &native), (18.0, 3, false));
    assert_eq!(open("editable.pdf", &editable), (18.0, 3, true));
}

/// Gridline every and Subdivisions (#394): File › Revert reads the file again, and an SVG gets
/// their grid while a native file gets the grid it was saved with.
#[test]
fn grid_prefs_apply_to_reverted_files_without_a_grid() {
    let dir = std::env::temp_dir().join(format!("vc-grid-revert-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_string_lossy().to_string();
    let (svg, native) = (path("drawing.svg"), path("saved.vectorcraft"));
    std::fs::write(&svg, GRIDLESS_SVG).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("prefs.set", &json!({"values": {"gridlineEvery": 18, "gridSubdivisions": 3}})).unwrap();
    s.execute("document.save", &json!({"path": native})).unwrap();
    // The preference changes while the file is open, which sets the open documents' grid.
    let mut reverted = |file: &str, every: f64| {
        s.execute("document.open", &json!({"path": file})).unwrap();
        s.execute("prefs.set", &json!({"values": {"gridlineEvery": every, "gridSubdivisions": 4}})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
        s.execute("file.revert", &json!({})).unwrap();
        let g = &s.doc().unwrap().doc.grid;
        (g.spacing, g.subdivisions)
    };
    assert_eq!(reverted(&svg, 36.0), (36.0, 4));
    assert_eq!(reverted(&native, 24.0), (18.0, 3));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn history_states_limit_undo_depth() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "historyStates", "value": 5})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    for i in 0..9 {
        s.execute("shape.rectangle", &json!({"x": i * 10, "y": 0, "width": 5, "height": 5})).unwrap();
    }
    assert!(s.doc().unwrap().history.undo.len() <= 5);
}

#[test]
fn reset_category_and_all() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"values": {"keyboardIncrement": 7, "gridColor": "#000000"}})).unwrap();
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert_eq!(s.prefs.keyboard_increment, 1.0);
    assert_eq!(s.prefs.grid_color, "#000000");
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs, Prefs::default());
    assert!(s.execute("prefs.reset", &json!({"category": "Bogus"})).is_err());
}

/// `prefs.reset` records each category it reset once, `None` for every category, and a failed
/// reset records nothing.
#[test]
fn prefs_reset_records_the_categories_it_reset() {
    let mut s = Session::new();
    assert!(s.take_prefs_resets().is_empty());
    s.execute("prefs.reset", &json!({"category": "general"})).unwrap();
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert_eq!(s.take_prefs_resets(), vec![Some("General")]);
    assert!(s.take_prefs_resets().is_empty(), "taking clears the list");
    assert!(s.execute("prefs.reset", &json!({"category": "Bogus"})).is_err());
    assert!(s.execute("prefs.reset", &json!({"category": 5})).is_err());
    assert!(s.take_prefs_resets().is_empty(), "a failed reset records nothing");
    s.execute("prefs.reset", &json!({})).unwrap();
    s.execute("prefs.reset", &json!({"category": "Type"})).unwrap();
    assert_eq!(s.take_prefs_resets(), vec![None, Some("Type")]);
}

/// A rectangle made into a guide path; nothing is selected after.
fn guide_path(s: &mut Session, x: f64) -> NodeId {
    let id = square(s, x, 0.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    id
}

/// Lock Guides by Default is off, and preferences saved before it existed leave guides unlocked.
#[test]
fn lock_guides_by_default_is_off_and_older_preferences_leave_guides_unlocked() {
    assert!(!Prefs::default().lock_guides_by_default);
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert!(!older.lock_guides_by_default);
    let mut s = Session::new();
    s.apply_prefs(older);
    assert!(!s.guides_locked());
    assert!(s.execute("prefs.set", &json!({"key": "lockGuidesByDefault", "value": "yes"})).is_err());
    assert!(!s.guides_locked() && !s.prefs.lock_guides_by_default);
}

/// Show Handles When Multiple Anchors Are Selected is off by default and in preferences saved without it; preferences
/// saved with it on keep it on, so every handle of a selected path takes a press in that session.
#[test]
fn a_saved_show_handles_when_multiple_anchors_are_selected_stays_on() {
    // Whether a Direct Selection drag of the first anchor's handle moves it, with the whole path selected.
    let drags = |saved: serde_json::Value| {
        let mut s = Session::new();
        s.apply_prefs(serde_json::from_value(saved).unwrap());
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let anchors = json!([{"x": 100, "y": 300, "out": [100, 200]}, {"x": 300, "y": 300, "in": [300, 200]}]);
        let id = NodeId(s.execute("path.create", &json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let view = ViewInfo { smart_guides: false, ..Default::default() };
        s.select_tool("directSelection", view).unwrap();
        for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 140.0), (PointerKind::Up, 140.0)] {
            s.pointer(&PointerEvent::new(kind, x, 200.0), view).unwrap();
        }
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].h_out.x > 120.0
    };
    assert!(!drags(json!({"keyboardIncrement": 4})), "off by default");
    assert!(drags(json!({"keyboardIncrement": 4, "showHandlesMultipleAnchors": true})), "a saved on stays on");
}

/// On Copy: PDF is on by default and in preferences saved without it; preferences saved with it
/// off keep it off, so a Copy in that session offers no PDF.
#[test]
fn copy_as_pdf_is_on_by_default_and_a_saved_off_stays_off() {
    assert!(Prefs::default().copy_as_pdf);
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert!(older.copy_as_pdf);
    let mut first = Session::new();
    first.execute("prefs.set", &json!({"key": "copyAsPdf", "value": false})).unwrap();
    let saved: Prefs = serde_json::from_value(first.prefs.to_json()).unwrap();
    assert!(!saved.copy_as_pdf);
    let mut s = Session::new();
    s.apply_prefs(saved);
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    assert!(!s.clipboard_flavour_types().contains(&crate::cmd::clipboard::PDF));
    assert!(s.execute("prefs.set", &json!({"key": "copyAsPdf", "value": "on"})).is_err());
    assert!(!s.prefs.copy_as_pdf);
}

/// Preferences saved with the option on start a session with guides locked. A document opened in
/// it has its ruler guides and guide paths locked, and new guides can still be made. View › Guides
/// › Lock Guides then unlocks them for the session and leaves the preference on.
#[test]
fn saved_lock_guides_by_default_locks_a_new_session_and_the_documents_it_opens() {
    let file = std::env::temp_dir().join(format!("vc-lock-guides-{}.vectorcraft", std::process::id()));
    let file = file.to_string_lossy().to_string();
    let mut unlocked = new_doc();
    assert!(!unlocked.guides_locked(), "a session without the preference");
    let path = guide_path(&mut unlocked, 100.0);
    unlocked.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
    unlocked.execute("document.save", &json!({"path": file})).unwrap();

    // The preference is set with no document open, as a headless session can.
    let mut first = Session::new();
    first.execute("prefs.set", &json!({"key": "lockGuidesByDefault", "value": true})).unwrap();
    let saved = first.prefs.to_json();
    assert_eq!(saved["lockGuidesByDefault"], json!(true));

    let mut s = Session::new();
    s.apply_prefs(serde_json::from_value(saved).unwrap());
    assert!(s.guides_locked());
    s.execute("document.open", &json!({"path": file})).unwrap();
    let _ = std::fs::remove_file(&file);
    assert!(s.guides_locked(), "opening a document keeps the lock");
    assert!(matches!(s.execute("guide.select", &json!({"indexes": [0]})), Err(EngineError::Disabled(..))));
    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    assert!(s.doc().unwrap().selection.objects.is_empty(), "a guide path can't be selected");
    assert_eq!(s.execute("guide.add", &json!({"vertical": false, "pos": 20})).unwrap()["index"], 1);

    assert_eq!(s.execute("view.guides.lock", &json!({})).unwrap(), json!({"locked": false}));
    assert!(s.prefs.lock_guides_by_default, "the menu leaves the preference as it is");
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [path]);
}

/// Changing the preference sets the lock at once and deselects guides in every open document.
/// A change to any other preference, or setting it to the value it has, keeps the session's lock.
#[test]
fn changing_lock_guides_by_default_sets_the_lock_and_other_changes_keep_it() {
    let mut s = new_doc();
    s.execute("guide.add", &json!({"vertical": true, "pos": 50})).unwrap();
    s.execute("guide.select", &json!({"indexes": [0]})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let path = guide_path(&mut s, 100.0);
    s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();

    set_pref(&mut s, "lockGuidesByDefault", json!(true));
    assert!(s.guides_locked());
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the guide path in the active document");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert!(s.doc().unwrap().selection.guides.is_empty(), "the ruler guide in the other document");

    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    set_pref(&mut s, "keyboardIncrement", json!(4));
    set_pref(&mut s, "lockGuidesByDefault", json!(true));
    assert!(!s.guides_locked(), "the session's unlock stays");

    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    set_pref(&mut s, "lockGuidesByDefault", json!(false));
    assert!(!s.guides_locked(), "turning the preference off unlocks guides");
}

/// Reset turns the option off and unlocks guides. With the option already off, a reset keeps a
/// lock set from the View menu.
#[test]
fn resetting_lock_guides_by_default_unlocks_guides_only_when_it_was_on() {
    let mut s = new_doc();
    for params in [json!({"category": "Guides & Grid"}), json!({})] {
        set_pref(&mut s, "lockGuidesByDefault", json!(true));
        assert!(s.guides_locked());
        s.execute("prefs.reset", &params).unwrap();
        assert!(!s.prefs.lock_guides_by_default, "{params}");
        assert!(!s.guides_locked(), "{params}");
    }
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("prefs.reset", &json!({})).unwrap();
    assert!(s.guides_locked());
}

/// `prefs.set` refuses a recovery or plug-ins folder that is missing or is a file. Nothing changes,
/// other values in the same call included, and the document gets no undo step.
#[test]
fn set_refuses_a_missing_folder_or_a_file_as_a_recovery_or_plugins_folder() {
    let folder = crate::tests_links::Folder::new("prefs-set-refused");
    let file = folder.file("not-a-folder.txt");
    std::fs::write(&file, b"x").unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let before = s.prefs.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for key in ["recoveryFolder", "pluginsFolder"] {
        for path in [file.clone(), folder.file("missing")] {
            let e = s.execute("prefs.set", &json!({"key": key, "value": path})).unwrap_err();
            assert_eq!(e.to_string(), format!("{path} is not a folder"), "{key}");
            let e = s.execute("prefs.set", &json!({"values": {key: path, "keyboardIncrement": 7, "unitsGeneral": "millimeters"}})).unwrap_err();
            assert_eq!(e.to_string(), format!("{path} is not a folder"), "{key}");
            assert_eq!(s.prefs, before, "{key}: no preference changes");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{key}: no undo step");
        }
    }
}

/// `prefs.set` refuses a recovery folder that no folder can be created in or that can't be listed,
/// and a plug-ins folder that can't be listed.
#[cfg(unix)]
#[test]
fn set_refuses_a_recovery_or_plugins_folder_it_cannot_use() {
    use std::os::unix::fs::PermissionsExt;
    /// Gives a folder mode 0o755 again when dropped, also when an assertion fails, so the test
    /// folder can be removed.
    struct Unlock(std::path::PathBuf);
    impl Drop for Unlock {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
    let folder = crate::tests_links::Folder::new("prefs-set-unusable");
    let mut s = Session::new();
    let before = s.prefs.clone();
    let locked = folder.0.join("locked");
    std::fs::create_dir(&locked).unwrap();
    let unlock_locked = Unlock(locked.clone());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    // An account that may write anyway (root) has nothing to refuse.
    if std::fs::create_dir(locked.join("probe")).is_err() {
        let e = s.execute("prefs.set", &json!({"key": "recoveryFolder", "value": locked.to_string_lossy()})).unwrap_err();
        assert!(e.to_string().starts_with("Data Recovery can't keep copies in "), "{e}");
    }
    drop(unlock_locked);
    let unlisted = folder.0.join("unlisted");
    std::fs::create_dir(&unlisted).unwrap();
    let unlock_unlisted = Unlock(unlisted.clone());
    std::fs::set_permissions(&unlisted, std::fs::Permissions::from_mode(0o333)).unwrap();
    // An account that may list anyway (root) has nothing to refuse.
    if std::fs::read_dir(&unlisted).is_err() {
        let e = s.execute("prefs.set", &json!({"key": "recoveryFolder", "value": unlisted.to_string_lossy()})).unwrap_err();
        assert!(e.to_string().starts_with("Data Recovery can't keep copies in "), "{e}");
        let e = s.execute("prefs.set", &json!({"key": "pluginsFolder", "value": unlisted.to_string_lossy()})).unwrap_err();
        assert!(e.to_string().starts_with("Plug-ins can't be loaded from "), "{e}");
    }
    drop(unlock_unlisted);
    assert_eq!(s.prefs, before);
}

/// `prefs.set` saves a folder that passes as given and leaves nothing behind in it. An empty value
/// and a folder the preference already holds are not checked, nor is a held folder when the call
/// leaves it out, so they work while the folder is unavailable.
#[test]
fn set_takes_a_usable_empty_or_already_held_recovery_folder() {
    let folder = crate::tests_links::Folder::new("prefs-set-usable");
    let mut s = Session::new();
    let typed = format!(" {} ", folder.0.display());
    s.execute("prefs.set", &json!({"key": "recoveryFolder", "value": typed})).unwrap();
    assert_eq!(s.prefs.recovery_folder, typed);
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0, "the write check leaves nothing behind");

    let gone = folder.0.join("gone");
    std::fs::create_dir(&gone).unwrap();
    let gone = gone.to_string_lossy().into_owned();
    s.execute("prefs.set", &json!({"key": "recoveryFolder", "value": gone})).unwrap();
    std::fs::remove_dir(&gone).unwrap();
    s.execute("prefs.set", &json!({"values": {"recoveryFolder": gone, "keyboardIncrement": 7}})).unwrap();
    s.execute("prefs.set", &json!({"key": "keyboardIncrement", "value": 3})).unwrap();
    assert_eq!((s.prefs.recovery_folder.as_str(), s.prefs.keyboard_increment), (gone.as_str(), 3.0));

    for key in ["recoveryFolder", "pluginsFolder"] {
        s.execute("prefs.set", &json!({"key": key, "value": ""})).unwrap();
        assert_eq!(s.prefs.to_json()[key], json!(""), "{key}");
    }
}

#[test]
fn list_describes_every_pref() {
    let mut s = Session::new();
    let l = s.execute("prefs.list", &json!({})).unwrap();
    let a = l.as_array().unwrap();
    assert_eq!(a.len(), PREF_SPECS.len());
    assert!(a.iter().any(|e| e["key"] == "renderThreads" && e["kind"] == "integer" && e["min"] == -1));
}

/// Measure & Inspect shows a curve's normals while Shift is held with `measureCurveNormals` saved as off, and setting it
/// says that it has no effect. `measureCurveNormalDivisions` sets how many there are.
#[test]
fn shift_shows_curve_normals_whatever_the_stored_setting_says() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 50, "y": 50, "width": 200, "height": 200})).unwrap();
    s.apply_prefs(serde_json::from_value(json!({"measureCurveNormals": false})).unwrap());
    let view = ViewInfo::default();
    s.select_tool("measureInspect", view).unwrap();
    // The middle of the ellipse's upper right quarter.
    let d = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let normals = |s: &mut Session, shift: bool| {
        let mods = vectorcraft_tools::Mods { shift, ..Default::default() };
        s.pointer(&PointerEvent::new(PointerKind::Move, 150.0 + d, 150.0 - d).with_mods(mods), view).unwrap();
        s.overlays(view).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Line { .. })).count()
    };
    assert_eq!((normals(&mut s, false), normals(&mut s, true)), (0, 21), "20 divisions to start with");
    let set = s.execute("prefs.set", &json!({"key": "measureCurveNormalDivisions", "value": 4})).unwrap();
    assert_eq!(set.get("warnings"), None, "the number has an effect");
    assert_eq!(normals(&mut s, true), 5);
    let set = s.execute("prefs.set", &json!({"key": "measureCurveNormals", "value": true})).unwrap();
    let warning = "measureCurveNormals is stored but has no effect: holding Shift or Alt over a curve with the Measure & Inspect tool always works.";
    assert_eq!(set["warnings"], json!([warning]));
    assert_eq!(normals(&mut s, false), 0, "the keys still have to be held");
}

#[test]
fn prefs_serde_round_trip_and_tolerates_missing_fields() {
    let p = Prefs { ui_scaling: 1.25, units_general: "millimeters".into(), ..Default::default() };
    let back: Prefs = serde_json::from_value(p.to_json()).unwrap();
    assert_eq!(back, p);
    let partial: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert_eq!(partial.keyboard_increment, 4.0);
    assert_eq!(partial.corner_radius, 12.0);
}

/// Performance › Graphics Processor (#306, #502): automatic by default, set by value or label,
/// kept through a save/load round trip, and a bad value (0.5.0's `powerSaving` among them) is an
/// error that changes nothing.
#[test]
fn gpu_preference_defaults_to_automatic_and_validates() {
    let mut s = Session::new();
    assert_eq!(s.prefs.gpu_preference, "automatic");
    assert_eq!(s.execute("prefs.get", &json!({"key": "gpuPreference"})).unwrap(), json!("automatic"));
    s.execute("prefs.set", &json!({"key": "gpuPreference", "value": "highPerformance"})).unwrap();
    assert_eq!(s.prefs.gpu_preference, "highPerformance");
    s.execute("prefs.set", &json!({"key": "gpuPreference", "value": "Power Saving (integrated)"})).unwrap();
    assert_eq!(s.prefs.gpu_preference, "lowPower");
    s.execute("prefs.set", &json!({"key": "gpuPreference", "value": "automatic"})).unwrap();
    assert_eq!(s.prefs.gpu_preference, "automatic");
    for bad in [json!("powerSaving"), json!("turbo"), json!(""), json!(1), json!(null), json!(["highPerformance"])] {
        assert!(s.execute("prefs.set", &json!({"key": "gpuPreference", "value": bad})).is_err(), "{bad}");
        assert_eq!(s.prefs.gpu_preference, "automatic");
    }
    let p = Prefs { gpu_preference: "lowPower".into(), ..Default::default() };
    let back: Prefs = serde_json::from_value(p.to_json()).unwrap();
    assert_eq!(back.gpu_preference, "lowPower");
    // Preference files written before the preference existed get the default.
    let old: Prefs = serde_json::from_value(json!({"gpuPerformance": true})).unwrap();
    assert_eq!(old.gpu_preference, "automatic");
    let l = s.execute("prefs.list", &json!({})).unwrap();
    let row = l.as_array().unwrap().iter().find(|e| e["key"] == "gpuPreference").unwrap().clone();
    assert_eq!(row["category"], "Performance");
    assert_eq!(row["options"], json!(["automatic", "lowPower", "highPerformance"]));
    s.execute("prefs.set", &json!({"key": "gpuPreference", "value": "highPerformance"})).unwrap();
    s.execute("prefs.reset", &json!({"category": "Performance"})).unwrap();
    assert_eq!(s.prefs.gpu_preference, "automatic");
}

/// Plug-ins & Scratch Disks › Plug-in Instruction Budget: Normal by default, Large by value or
/// label, kept through a save and load, and reset with its category. Setting another value is an
/// error that changes nothing; a saved value that is missing, unknown or of another type reads as
/// Normal and leaves the other saved preferences as they are.
#[test]
fn plugin_instruction_budget_defaults_to_normal_and_validates() {
    let mut s = Session::new();
    assert_eq!(s.prefs.plugin_instruction_budget, PluginBudget::Normal);
    assert_eq!(s.execute("prefs.get", &json!({"key": "pluginInstructionBudget"})).unwrap(), json!("normal"));
    set_pref(&mut s, "pluginInstructionBudget", json!("Large"));
    assert_eq!(s.prefs.plugin_instruction_budget, PluginBudget::Large);
    assert_eq!(s.execute("prefs.get", &json!({"key": "pluginInstructionBudget"})).unwrap(), json!("large"));
    for bad in [json!("unlimited"), json!(""), json!(5), json!(null), json!(true), json!(["large"])] {
        assert!(s.execute("prefs.set", &json!({"key": "pluginInstructionBudget", "value": bad})).is_err(), "{bad}");
        assert_eq!(s.prefs.plugin_instruction_budget, PluginBudget::Large, "{bad}");
    }
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(back.plugin_instruction_budget, PluginBudget::Large);
    let other_values = [json!("unlimited"), json!(5), json!(null), json!(["large"]), json!({"large": true}), json!("LARGE")];
    let saved_files = other_values.map(|v| json!({"keyboardIncrement": 4, "pluginInstructionBudget": v}));
    for saved in std::iter::once(json!({"keyboardIncrement": 4})).chain(saved_files) {
        let (read, _) = Prefs::from_saved(saved.as_object().unwrap());
        assert_eq!((read.plugin_instruction_budget, read.keyboard_increment), (PluginBudget::Normal, 4.0), "{saved}");
    }
    let l = s.execute("prefs.list", &json!({})).unwrap();
    let row = l.as_array().unwrap().iter().find(|e| e["key"] == "pluginInstructionBudget").unwrap().clone();
    assert_eq!((row["category"].as_str(), row["section"].as_str()), (Some("Plug-ins & Scratch Disks"), Some("Plug-ins")));
    assert_eq!((&row["options"], &row["value"]), (&json!(["normal", "large"]), &json!("large")));
    s.execute("prefs.reset", &json!({"category": "Plug-ins & Scratch Disks"})).unwrap();
    assert_eq!(s.prefs.plugin_instruction_budget, PluginBudget::Normal);
}

/// Performance › Low-Latency Drawing (#6013): off by default and for preference files written
/// before it, a boolean only, kept through a save/load round trip, listed under Performance and
/// reset with it.
#[test]
fn low_latency_drawing_defaults_off_and_takes_only_a_boolean() {
    let mut s = Session::new();
    assert!(!s.prefs.low_latency_drawing);
    assert_eq!(s.execute("prefs.get", &json!({"key": "lowLatencyDrawing"})).unwrap(), json!(false));
    s.execute("prefs.set", &json!({"key": "lowLatencyDrawing", "value": true})).unwrap();
    assert!(s.prefs.low_latency_drawing);
    for bad in [json!(1), json!(null), json!("on"), json!("yes"), json!([true])] {
        assert!(s.execute("prefs.set", &json!({"key": "lowLatencyDrawing", "value": bad})).is_err(), "{bad}");
        assert!(s.prefs.low_latency_drawing);
    }
    // Booleans may be given as "true" and "false", as for every boolean preference.
    s.execute("prefs.set", &json!({"key": "lowLatencyDrawing", "value": "false"})).unwrap();
    assert!(!s.prefs.low_latency_drawing);
    s.execute("prefs.set", &json!({"key": "lowLatencyDrawing", "value": "true"})).unwrap();
    assert_eq!(s.prefs.to_json()["lowLatencyDrawing"], json!(true));
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(back.low_latency_drawing);
    let old: Prefs = serde_json::from_value(json!({"gpuPerformance": true})).unwrap();
    assert!(!old.low_latency_drawing);
    let l = s.execute("prefs.list", &json!({})).unwrap();
    let row = l.as_array().unwrap().iter().find(|e| e["key"] == "lowLatencyDrawing").unwrap().clone();
    assert_eq!(row["category"], "Performance");
    assert_eq!(row["label"], "Low-Latency Drawing");
    s.execute("prefs.reset", &json!({"category": "Performance"})).unwrap();
    assert!(!s.prefs.low_latency_drawing);
}

/// File Handling › Show App Icon Instead of Artwork in File Explorer (#12974): off by default, for
/// preference files written before it and for a malformed saved value, which leaves the other
/// preferences as they are. It is a boolean only and is kept through a save/load round trip.
#[test]
fn explorer_app_icon_defaults_off_and_takes_only_a_boolean() {
    let mut s = Session::new();
    assert_eq!(s.execute("prefs.get", &json!({"key": "explorerAppIcon"})).unwrap(), json!(false));
    s.execute("prefs.set", &json!({"key": "explorerAppIcon", "value": true})).unwrap();
    for bad in [json!(1), json!(null), json!("on")] {
        assert!(s.execute("prefs.set", &json!({"key": "explorerAppIcon", "value": bad})).is_err(), "{bad}");
        assert!(s.prefs.explorer_app_icon);
    }
    let back: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(back.explorer_app_icon);
    for saved in [json!({"keyboardIncrement": 4.0}), json!({"keyboardIncrement": 4.0, "explorerAppIcon": "yes"})] {
        let (read, _) = Prefs::from_saved(saved.as_object().unwrap());
        assert_eq!((read.explorer_app_icon, read.keyboard_increment), (false, 4.0), "{saved}");
    }
    s.execute("prefs.reset", &json!({"category": "File Handling"})).unwrap();
    assert!(!s.prefs.explorer_app_icon);
}

/// Performance › Linux Display Server (#1151): automatic by default, X11 by value or label, and
/// anything else is an error that changes nothing.
#[test]
fn linux_display_server_defaults_to_automatic_and_validates() {
    let mut s = Session::new();
    assert_eq!(s.prefs.linux_display_server, "automatic");
    s.execute("prefs.set", &json!({"key": "linuxDisplayServer", "value": "X11 (XWayland)"})).unwrap();
    assert_eq!(s.prefs.linux_display_server, "x11");
    for bad in [json!("wayland"), json!(""), json!(11), json!(null)] {
        assert!(s.execute("prefs.set", &json!({"key": "linuxDisplayServer", "value": bad})).is_err(), "{bad}");
        assert_eq!(s.prefs.linux_display_server, "x11");
    }
    assert_eq!(s.prefs.to_json()["linuxDisplayServer"], "x11");
    s.execute("prefs.reset", &json!({"category": "Performance"})).unwrap();
    assert_eq!(s.prefs.linux_display_server, "automatic");
}

/// Performance › Use Monitor Profile for Canvas: on by default and for preference files written
/// before it, a boolean only, saved, listed under Performance, and set without changing the
/// document.
#[test]
fn monitor_profile_display_is_on_by_default_and_changes_no_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    assert!(s.prefs.monitor_profile_display);
    let old: Prefs = serde_json::from_value(json!({"gpuPerformance": true})).unwrap();
    assert!(old.monitor_profile_display);
    let (revision, doc) = (s.active().unwrap().revision, s.active().unwrap().doc.clone());
    s.execute("prefs.set", &json!({"key": "monitorProfileDisplay", "value": false})).unwrap();
    assert!(!s.prefs.monitor_profile_display);
    assert_eq!(s.prefs.to_json()["monitorProfileDisplay"], false);
    for bad in [json!("off"), json!(0), json!(null)] {
        assert!(s.execute("prefs.set", &json!({"key": "monitorProfileDisplay", "value": bad})).is_err(), "{bad}");
        assert!(!s.prefs.monitor_profile_display);
    }
    assert_eq!(s.active().unwrap().revision, revision);
    assert!(std::sync::Arc::ptr_eq(&s.active().unwrap().doc, &doc), "the document is not edited");
    let l = s.execute("prefs.list", &json!({})).unwrap();
    let row = l.as_array().unwrap().iter().find(|e| e["key"] == "monitorProfileDisplay").unwrap().clone();
    assert_eq!((row["category"].as_str(), row["label"].as_str()), (Some("Performance"), Some("Use Monitor Profile for Canvas")));
    s.execute("prefs.reset", &json!({"category": "Performance"})).unwrap();
    assert!(s.prefs.monitor_profile_display);
}

/// Linux Display Server's pen choice (#2028): set by value or by label, saved, and off by default.
#[test]
fn linux_display_server_has_a_choice_for_an_attached_pen() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "linuxDisplayServer", "value": "x11WithPen"})).unwrap();
    assert_eq!(s.prefs.linux_display_server, "x11WithPen");
    assert_eq!(s.prefs.to_json()["linuxDisplayServer"], "x11WithPen");
    s.execute("prefs.set", &json!({"key": "linuxDisplayServer", "value": "automatic"})).unwrap();
    s.execute("prefs.set", &json!({"key": "linuxDisplayServer", "value": "X11 (XWayland) When a Pen Is Attached"})).unwrap();
    assert_eq!(s.prefs.linux_display_server, "x11WithPen");
    s.execute("prefs.reset", &json!({"category": "Performance"})).unwrap();
    assert_eq!(s.prefs.linux_display_server, "automatic");
}

/// Selection & Anchor Display › Tolerance, Object Selection by Path Only and Command Click to
/// Select Objects Behind, and General › Double Click To Isolate, as the Selection tool sees them
/// (#394).
#[test]
fn selection_preferences_drive_the_selection_tool() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = |s: &mut Session, x: f64| {
        NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap())
    };
    // Two filled squares overlapping between x = 150 and 200, `front` on top.
    let (back, front) = (rect(&mut s, 100.0), rect(&mut s, 150.0));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let set = |s: &mut Session, key: &str, value: Value| s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
    let click = |s: &mut Session, x: f64, mods: Mods| {
        for k in [PointerKind::Down, PointerKind::Up] {
            // Halfway between the bounding box's handles.
            s.pointer(&PointerEvent::new(k, x, 125.0).with_mods(mods), ViewInfo::default()).unwrap();
        }
        s.doc().unwrap().selection.objects.clone()
    };
    let plain = Mods::default();
    // Tolerance: the right edge's stroke ends at x = 250.5.
    assert_eq!(click(&mut s, 252.5, plain), vec![front], "2 px out: within the default 3 px");
    assert!(click(&mut s, 256.5, plain).is_empty(), "6 px out: beyond 3 px");
    set(&mut s, "selectionTolerance", json!(8));
    assert_eq!(click(&mut s, 256.5, plain), vec![front], "6 px out: within 8 px");
    set(&mut s, "selectionTolerance", json!(1));
    assert!(click(&mut s, 252.5, plain).is_empty(), "2 px out: beyond 1 px");
    set(&mut s, "selectionTolerance", json!(3));
    // Object Selection by Path Only: the fill no longer selects, the path does.
    assert_eq!(click(&mut s, 225.0, plain), vec![front]);
    set(&mut s, "objectSelectionByPathOnly", json!(true));
    assert!(click(&mut s, 225.0, plain).is_empty(), "a click inside the fill selects nothing");
    assert_eq!(click(&mut s, 250.0, plain), vec![front], "a click on the path selects it");
    set(&mut s, "objectSelectionByPathOnly", json!(false));
    // Command Click to Select Objects Behind (on by default): the first Cmd/Ctrl-click is Direct
    // Selection's, then each one goes one down, then back to the top.
    let cmd = Mods { cmd: true, ..Mods::default() };
    assert_eq!(click(&mut s, 175.0, plain), vec![front]);
    assert_eq!(click(&mut s, 175.0, cmd), vec![front], "the first Cmd-click arms Select Behind");
    assert_eq!(click(&mut s, 175.0, cmd), vec![back], "the object behind");
    assert_eq!(click(&mut s, 175.0, cmd), vec![front], "back to the topmost");
    set(&mut s, "ctrlClickSelectsBehind", json!(false));
    assert_eq!(click(&mut s, 175.0, cmd), vec![front], "off: a plain click");
    // Double Click To Isolate (on by default) isolates a group; off, it doesn't.
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let double = |s: &mut Session| {
        s.pointer(&PointerEvent::new(PointerKind::DoubleClick, 175.0, 150.0), ViewInfo::default()).unwrap();
        s.doc().unwrap().isolation
    };
    set(&mut s, "doubleClickToIsolate", json!(false));
    assert_eq!(double(&mut s), None, "off: no isolation");
    set(&mut s, "doubleClickToIsolate", json!(true));
    assert!(double(&mut s).is_some(), "on: the group is isolated");
}

/// Double Click To Isolate: a double-click with the Selection tool isolates a single object too,
/// not only a group. Inside, only it is hit, marqueed and selected by Select All; new art goes
/// beside it; a double-click on the empty canvas leaves, with it selected. Type isn't isolated:
/// a double-click on it switches to the Type tool.
#[test]
fn double_clicking_a_single_object_isolates_it() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let rect = |s: &mut Session, x: f64| id(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 50, "height": 50})).unwrap());
    let (a, b) = (rect(&mut s, 100.0), rect(&mut s, 200.0));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let ev = |s: &mut Session, kinds: &[PointerKind], x: f64, y: f64| {
        for k in kinds {
            s.pointer(&PointerEvent::new(*k, x, y), ViewInfo::default()).unwrap();
        }
    };
    let click = [PointerKind::Down, PointerKind::Up];
    let double = [PointerKind::DoubleClick];
    ev(&mut s, &double, 125.0, 125.0);
    assert_eq!(s.doc().unwrap().isolation, Some(a));
    // Only the isolated object is hit: a click on the other selects nothing.
    ev(&mut s, &click, 225.0, 125.0);
    assert!(s.doc().unwrap().selection.objects.is_empty());
    ev(&mut s, &click, 125.0, 125.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    // A marquee over both and Select All take it alone.
    s.execute("select.none", &json!({})).unwrap();
    ev(&mut s, &[PointerKind::Down], 90.0, 90.0);
    ev(&mut s, &[PointerKind::Move, PointerKind::Up], 300.0, 300.0);
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    // A second double-click on it stays in isolation; new art lands on its layer.
    ev(&mut s, &double, 125.0, 125.0);
    assert_eq!(s.doc().unwrap().isolation, Some(a));
    let c = rect(&mut s, 300.0);
    let st = s.doc().unwrap();
    assert_eq!(st.doc.parent_of(c), st.doc.parent_of(a));
    // A double-click on the empty canvas leaves isolation, the object selected.
    ev(&mut s, &double, 50.0, 350.0);
    let st = s.doc().unwrap();
    assert_eq!((st.isolation, st.selection.objects.clone()), (None, vec![a]));
    assert!(st.doc.node(b).is_some());
    // Type is not isolated.
    let t = id(s.execute("text.create", &json!({"x": 100, "y": 300, "text": "Type"})).unwrap());
    assert!(s.execute("object.isolate", &json!({"id": t.0})).is_err());
    s.execute("prefs.set", &json!({"key": "doubleClickToIsolate", "value": false})).unwrap();
    ev(&mut s, &double, 225.0, 125.0);
    assert_eq!(s.doc().unwrap().isolation, None, "off: no isolation");
}

/// General › Use Precise Cursors (#394): the Pen's pointer becomes a crosshair; the Selection
/// tool's arrow stays. The canvas applies the preference to the tool's own pointer
/// (`Cursor::precise`).
#[test]
fn use_precise_cursors_makes_drawing_cursors_crosshairs() {
    use vectorcraft_tools::{Cursor, Mods};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let cursor = |s: &mut Session, tool: &str| {
        s.select_tool(tool, ViewInfo::default()).unwrap();
        s.cursor(craft_geom::Point::new(300.0, 300.0), Mods::default(), ViewInfo::default())
    };
    assert_eq!(cursor(&mut s, "pen"), Cursor::Pen);
    assert_eq!(cursor(&mut s, "eyedropper"), Cursor::Eyedropper);
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": true})).unwrap();
    assert_eq!(cursor(&mut s, "pen").precise(), Cursor::Crosshair);
    assert_eq!(cursor(&mut s, "eyedropper").precise(), Cursor::Crosshair);
    assert_eq!(cursor(&mut s, "selection").precise(), Cursor::Arrow);
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": false})).unwrap();
    assert_eq!(cursor(&mut s, "eyedropper"), Cursor::Eyedropper);
}

/// Caps Lock is reported and set through `view.capsLock`, and leaves the saved Use Precise
/// Cursors preference as it was; the canvas gives the drawing tools the crosshair while it is on.
#[test]
fn caps_lock_gives_drawing_tools_the_crosshair() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    assert_eq!(s.execute("view.capsLock", &json!({})).unwrap(), json!({"on": false}));
    assert_eq!(s.execute("view.capsLock", &json!({"on": true})).unwrap(), json!({"on": true}));
    assert!(!s.prefs.use_precise_cursors, "Caps Lock leaves the preference off");
    assert_eq!(s.execute("view.capsLock", &json!({})).unwrap(), json!({"on": true}));
    assert_eq!(s.execute("view.capsLock", &json!({"on": false})).unwrap(), json!({"on": false}));
    assert!(s.execute("view.capsLock", &json!({"on": 1})).is_err());
    assert_eq!(s.execute("view.capsLock", &json!({})).unwrap(), json!({"on": false}));
}

/// A `command.batch` that fails puts back the Caps Lock state its `view.capsLock` step set, and that no call set it;
/// a batch that finishes keeps both.
#[test]
fn a_failed_batch_puts_back_the_caps_lock_state() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let steps = json!({"commands": [{"command": "view.capsLock", "params": {"on": true}}, {"command": "no.such", "params": {}}]});
    assert!(s.execute("command.batch", &steps).is_err());
    assert_eq!((s.caps_lock, s.caps_lock_set), (false, false));
    let steps = json!({"commands": [{"command": "view.capsLock", "params": {"on": true}}]});
    s.execute("command.batch", &steps).unwrap();
    assert_eq!((s.caps_lock, s.caps_lock_set), (true, true));
}

/// A preview of `view.capsLock` leaves the set flag clear through cancellation. A later call sets the flag.
#[test]
fn a_caps_lock_preview_leaves_the_set_flag_clear() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();

    s.begin_interaction("Caps Lock").unwrap();
    s.preview("view.capsLock", &json!({"on": false})).unwrap();
    assert!(!s.caps_lock_set);
    s.cancel_interaction().unwrap();
    assert!(!s.caps_lock_set);

    s.execute("view.capsLock", &json!({"on": false})).unwrap();
    assert!(s.caps_lock_set);
}

/// Use Precise Cursors changes the pointer of the tools that have one of their own: off, each shows its own
/// pointer; on, a crosshair (the canvas applies `Cursor::precise` to it). Every other drawing tool shows a
/// crosshair either way, and the Type tool and the Scissors over no path keep theirs.
#[test]
fn use_precise_cursors_swaps_the_tools_own_pointers_for_a_crosshair() {
    use vectorcraft_tools::{Cursor, Mods};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let at = craft_geom::Point::new(300.0, 300.0);
    let cursor = |s: &mut Session, tool: &str| {
        s.select_tool(tool, ViewInfo::default()).unwrap();
        s.cursor(at, Mods::default(), ViewInfo::default())
    };
    // Off: the pointer of each tool whose own pointer the preference replaces.
    let own = [
        ("pen", Cursor::Pen),
        ("quickPen", Cursor::QuickPen),
        ("addAnchor", Cursor::PenAdd),
        ("deleteAnchor", Cursor::PenDelete),
        ("anchorPoint", Cursor::AnchorPoint),
        ("curvature", Cursor::Curvature),
        ("mesh", Cursor::MeshAdd),
        ("eyedropper", Cursor::Eyedropper),
        ("slice", Cursor::Slice),
        ("blend", Cursor::Blend),
        ("shapeBuilder", Cursor::ShapeBuilder),
        ("paintbrush", Cursor::Paintbrush),
        ("blobBrush", Cursor::BlobBrush),
        ("shaper", Cursor::Shaper),
        ("pencil", Cursor::PencilNew),
        ("pathEraser", Cursor::PathEraser),
        ("join", Cursor::Join),
        ("eraser", Cursor::Eraser),
        ("knife", Cursor::Knife),
        ("lineSegment", Cursor::LineSegment),
        ("arc", Cursor::Arc),
        ("threePointArc", Cursor::ThreePointArc),
        ("spiral", Cursor::Spiral),
        ("rectangularGrid", Cursor::RectangularGrid),
        ("polarGrid", Cursor::PolarGrid),
    ];
    for (tool, c) in own {
        assert_eq!(cursor(&mut s, tool), c, "{tool} off");
    }
    // The tools that show a crosshair whatever the preference says.
    let always = ["rectangle", "roundedRectangle", "ellipse", "polygon", "star", "flare", "mirrorCut", "lineCut", "rectCut", "gradient"];
    for tool in always {
        assert_eq!(cursor(&mut s, tool), Cursor::Crosshair, "{tool} off");
    }
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": true})).unwrap();
    for (tool, _) in own {
        assert_eq!(cursor(&mut s, tool).precise(), Cursor::Crosshair, "{tool} on");
    }
    for tool in always {
        assert_eq!(cursor(&mut s, tool).precise(), Cursor::Crosshair, "{tool} on");
    }
    assert_eq!(cursor(&mut s, "type").precise(), Cursor::Text);
    assert_eq!(cursor(&mut s, "scissors").precise(), Cursor::ScissorsNotAllowed);
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": false})).unwrap();
    for (tool, c) in own {
        assert_eq!(cursor(&mut s, tool), c, "{tool} off again");
    }
}

/// With no selected path, the Smooth tool shows Not Allowed, and Use Precise Cursors leaves it so; with a
/// selected path, it shows its own pointer, or a crosshair with the preference on (the canvas applies
/// `Cursor::precise`).
#[test]
fn use_precise_cursors_keeps_the_smooth_tools_not_allowed_pointer() {
    use vectorcraft_tools::{Cursor, Mods};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let at = craft_geom::Point::new(300.0, 300.0);
    s.select_tool("smooth", ViewInfo::default()).unwrap();
    let shown = |c: Cursor, precise: bool| if precise { c.precise() } else { c };
    for precise in [false, true] {
        s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": precise})).unwrap();
        assert_eq!(shown(s.cursor(at, Mods::default(), ViewInfo::default()), precise), Cursor::NotAllowed, "precise {precise}");
    }
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (precise, c) in [(false, Cursor::Smooth), (true, Cursor::Crosshair)] {
        s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": precise})).unwrap();
        assert_eq!(shown(s.cursor(at, Mods::default(), ViewInfo::default()), precise), c, "precise {precise}");
    }
}

/// With Alt held while drawing, the Pencil and the Paintbrush show their closing cursors, and Use Precise Cursors
/// turns those into a crosshair too (the canvas applies `Cursor::precise`).
#[test]
fn alt_shows_the_pencil_and_paintbrush_closing_cursors() {
    use vectorcraft_tools::{Cursor, Mods, PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let at = craft_geom::Point::new(300.0, 300.0);
    let alt = Mods { alt: true, ..Default::default() };
    for precise in [false, true] {
        s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": precise})).unwrap();
        for (tool, c) in [("pencil", Cursor::PencilClose), ("paintbrush", Cursor::PaintbrushClose)] {
            s.select_tool(tool, ViewInfo::default()).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Down, 250.0, 250.0), ViewInfo::default()).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 300.0, 300.0), ViewInfo::default()).unwrap();
            let shown = s.cursor(at, alt, ViewInfo::default());
            assert_eq!(shown, c, "{tool}, precise {precise}");
            assert_eq!(shown.precise(), Cursor::Crosshair, "{tool}");
            s.pointer(&PointerEvent::new(PointerKind::Up, 300.0, 300.0), ViewInfo::default()).unwrap();
        }
    }
}

/// Every state of the Pen's pointer, and the other drawing pointers, turn into a crosshair; the rest stay.
#[test]
fn precise_cursors_replace_every_pen_state() {
    use vectorcraft_tools::Cursor;
    for c in [
        Cursor::Pen,
        Cursor::QuickPen,
        Cursor::PenDrawing,
        Cursor::PenAdd,
        Cursor::PenDelete,
        Cursor::PenClose,
        Cursor::PenContinue,
        Cursor::PenJoin,
        Cursor::PenConvert,
        Cursor::Eyedropper,
        Cursor::Slice,
        Cursor::Blend,
        Cursor::BlendObject,
        Cursor::BlendAnchor,
        Cursor::ShapeBuilder,
        Cursor::ShapeBuilderErase,
        Cursor::AnchorPoint,
        Cursor::Curvature,
        Cursor::LivePaintBucket,
        Cursor::LivePaintBucketFace,
        Cursor::LivePaintBucketEdge,
        Cursor::LivePaintSelectFace,
        Cursor::LivePaintSelectEdge,
        Cursor::LivePaintSelectOutside,
    ] {
        assert_eq!(c.precise(), Cursor::Crosshair, "{c:?}");
    }
    for c in [Cursor::Arrow, Cursor::Move, Cursor::Text, Cursor::Hand, Cursor::NotAllowed, Cursor::SliceSelect] {
        assert_eq!(c.precise(), c, "{c:?}");
    }
}

/// Switching the preference is not an edit: no undo step, no unsaved changes.
#[test]
fn use_precise_cursors_is_not_an_edit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let before = (s.active().unwrap().history.undo.len(), s.active().unwrap().history.redo.len());
    assert!(!s.active().unwrap().is_dirty());
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": true})).unwrap();
    assert!(s.prefs.use_precise_cursors);
    let st = s.active().unwrap();
    assert_eq!((st.history.undo.len(), st.history.redo.len()), before, "no undo step");
    assert!(!st.is_dirty(), "the document stays saved");
}

/// The preference is saved with the others and reads back as it was.
#[test]
fn use_precise_cursors_is_saved_and_restored() {
    let mut s = Session::new();
    assert!(!s.prefs.use_precise_cursors, "off by default");
    s.execute("prefs.set", &json!({"key": "usePreciseCursors", "value": true})).unwrap();
    let saved = s.prefs.to_json();
    assert_eq!(saved["usePreciseCursors"], json!(true));
    let mut t = Session::new();
    t.apply_prefs(serde_json::from_value(saved).unwrap());
    assert!(t.prefs.use_precise_cursors);
}

// ---------- #394, second batch ----------

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn square(s: &mut Session, x: f64, y: f64) -> NodeId {
    NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap())
}

fn set_pref(s: &mut Session, key: &str, value: Value) {
    s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
}

/// New type with the session's defaults: its id and language.
fn new_type(s: &mut Session) -> (NodeId, Option<String>) {
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hello"})).unwrap()["id"].as_u64().unwrap());
    (id, type_language(s, id))
}

fn type_language(s: &Session, id: NodeId) -> Option<String> {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(id).map(|n| &n.kind) else { panic!("not text") };
    t.runs[0].style.language.clone()
}

/// Preferences › Hyphenation › Default Language (#394) is the language of new type, stored as its
/// tag. Type already there keeps its language, and a language chosen in Document Setup comes first.
#[test]
fn default_language_is_the_language_of_new_type() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let (before, language) = new_type(&mut s);
    assert_eq!(language, None, "the default language isn't stored");

    set_pref(&mut s, "hyphenationLanguage", json!("German"));
    assert_eq!(s.prefs.hyphenation_language, "de", "a name is stored as its tag");
    assert_eq!(new_type(&mut s).1.as_deref(), Some("de"));
    assert_eq!(type_language(&s, before), None, "type already there stays as it is");
    set_pref(&mut s, "hyphenationLanguage", json!("Kashmiri: Devanagari"));
    assert_eq!(new_type(&mut s).1.as_deref(), Some("ks-Deva"), "the tag keeps its script");

    s.execute("document.setup", &json!({"language": "French"})).unwrap();
    assert_eq!(new_type(&mut s).1.as_deref(), Some("fr"), "the document's own language comes first");

    set_pref(&mut s, "hyphenationLanguage", json!("en-US"));
    s.execute("document.setup", &json!({"language": "English: USA"})).unwrap();
    assert_eq!(new_type(&mut s).1, None);
}

/// Preferences saved before the language was a tag hold its name; a language no longer in the list
/// reads as the default.
#[test]
fn a_saved_default_language_reads_as_its_tag() {
    let read = |v: &str| serde_json::from_value::<Prefs>(json!({"hyphenationLanguage": v})).unwrap().hyphenation_language;
    assert_eq!(read("German"), "de");
    assert_eq!(read("English: USA"), "en-US");
    assert_eq!(read("de"), "de");
    assert_eq!(read("Klingon"), "en-US");
    assert_eq!(Prefs::default().hyphenation_language, "en-US");
}

/// The preference offers every language the Character panel and Document Setup do.
#[test]
fn default_language_offers_every_language() {
    let spec = PREF_SPECS.iter().find(|p| p.key == "hyphenationLanguage").unwrap();
    let crate::cmd::prefscmds::PrefKind::Choice(options) = spec.kind else { panic!("a choice") };
    let languages: Vec<(&str, &str)> = vectorcraft_doc::setup::LANGUAGES.iter().map(|(name, tag, _)| (*tag, *name)).collect();
    assert_eq!(options, languages.as_slice());
}

fn gesture(s: &mut Session, v: ViewInfo, events: &[(vectorcraft_tools::PointerKind, f64, f64)]) {
    for (k, x, y) in events {
        s.pointer(&vectorcraft_tools::PointerEvent::new(*k, *x, *y), v).unwrap();
    }
}

/// Where the transform tool draws its reference point: the centre of its crosshair, a level and
/// an upright line crossing at their midpoints.
fn reference_point(s: &mut Session, v: ViewInfo) -> (f64, f64) {
    use vectorcraft_tools::Overlay;
    let lines: Vec<_> =
        s.overlays(v).into_iter().filter_map(|o| if let Overlay::Line { a, b, dashed: false, .. } = o { Some((a, b)) } else { None }).collect();
    let mid = |(a, b): &(craft_geom::Point, craft_geom::Point)| ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
    let level = lines.iter().filter(|(a, b)| a.y == b.y).map(mid);
    let upright: Vec<_> = lines.iter().filter(|(a, b)| a.x == b.x).map(mid).collect();
    level.into_iter().find(|p| upright.contains(p)).unwrap()
}

fn top_left(s: &Session, id: NodeId) -> (f64, f64) {
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    (b.x0, b.y0)
}

/// Selects `ids` in the current document.
fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() })).unwrap();
}

/// Adds a 60 by 50 pt rectangle, whose size the tests mark, and a 50 pt square at 300, 300, whose resizes snap to it.
fn size_reference_art(s: &mut Session) -> [NodeId; 2] {
    let made = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 50})).unwrap();
    [NodeId(made["id"].as_u64().unwrap()), square(s, 300.0, 300.0)]
}

/// The width a drag of the right handle to 62 pt gives `target`, the square of [`size_reference_art`], with Smart
/// Guides and Snap to Point off. The drag is undone.
fn resized_to_62(s: &mut Session, target: NodeId) -> f64 {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};

    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    select(s, &[target]);
    s.select_tool("selection", v).unwrap();
    gesture(s, v, &[(Down, 350.0, 325.0), (Drag, 366.0, 325.0), (Drag, 362.0, 325.0), (Up, 362.0, 325.0)]);
    let width = s.doc().unwrap().doc.node(target).unwrap().geometric_bounds().unwrap().width();
    s.execute("edit.undo", &json!({})).unwrap();
    width
}

/// Marking a size turns the snap to it on, and clearing it turns the snap off. In between, the preference turned off
/// suspends the snap until a size is marked again, and Allow Snapping off suspends it too.
#[test]
fn a_marked_size_reference_snaps_a_resize_until_it_is_cleared() {
    let mut s = new_doc();
    let [reference, target] = size_reference_art(&mut s);
    set_pref(&mut s, "snappingTolerance", json!(4.0));
    let mark = |s: &mut Session| {
        select(s, &[reference]);
        assert_eq!(s.execute("select.markSizeReference", &json!({})).unwrap(), json!({ "width": 60.0, "height": 50.0 }));
    };
    assert_eq!(resized_to_62(&mut s, target), 62.0, "no size is marked");
    mark(&mut s);
    assert!(s.prefs.snap_to_size_reference);
    assert_eq!(resized_to_62(&mut s, target), 60.0);

    set_pref(&mut s, "snapToSizeReference", json!(false));
    assert_eq!(resized_to_62(&mut s, target), 62.0, "the preference is off");
    mark(&mut s);
    assert_eq!(resized_to_62(&mut s, target), 60.0, "marking a size turns it on again");

    set_pref(&mut s, "allowSnapping", json!(false));
    assert_eq!(resized_to_62(&mut s, target), 62.0, "Allow Snapping is off");
    set_pref(&mut s, "allowSnapping", json!(true));
    s.execute("select.clearSizeReference", &json!({})).unwrap();
    assert!(!s.prefs.snap_to_size_reference);
    assert_eq!(resized_to_62(&mut s, target), 62.0, "the mark is cleared");
}

/// Clearing the marked size of one document leaves the snap on for another that has one; clearing the last one turns
/// it off.
#[test]
fn clearing_one_documents_size_keeps_the_snap_of_another() {
    let mut s = new_doc();
    let [first_reference, first] = size_reference_art(&mut s);
    set_pref(&mut s, "snappingTolerance", json!(4.0));
    select(&mut s, &[first_reference]);
    s.execute("select.markSizeReference", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let [second_reference, second] = size_reference_art(&mut s);
    assert_eq!(resized_to_62(&mut s, second), 62.0, "the other document's mark does not count here");
    select(&mut s, &[second_reference]);
    s.execute("select.markSizeReference", &json!({})).unwrap();

    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("select.clearSizeReference", &json!({})).unwrap();
    assert_eq!(resized_to_62(&mut s, first), 62.0);
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert_eq!(resized_to_62(&mut s, second), 60.0, "this document still has its marked size");
    s.execute("select.clearSizeReference", &json!({})).unwrap();
    assert!(!s.prefs.snap_to_size_reference, "no document has a marked size left");
}

/// A size marked after the snap was turned off does not bring the snap back in another document that had a mark.
#[test]
fn marking_a_size_clears_the_marks_the_snap_was_turned_off_for() {
    let mut s = new_doc();
    let [first_reference, first] = size_reference_art(&mut s);
    select(&mut s, &[first_reference]);
    s.execute("select.markSizeReference", &json!({})).unwrap();
    s.execute("prefs.reset", &json!({"category": "Smart Guides"})).unwrap();
    set_pref(&mut s, "snappingTolerance", json!(4.0));
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let [second_reference, second] = size_reference_art(&mut s);
    select(&mut s, &[second_reference]);
    s.execute("select.markSizeReference", &json!({})).unwrap();
    assert_eq!(resized_to_62(&mut s, second), 60.0);

    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert!(!s.doc().unwrap().has_size_reference());
    assert_eq!(resized_to_62(&mut s, first), 62.0, "the snap stays off here");
}

/// Clear Size Reference without a marked size still turns off a preference that an earlier session left on.
#[test]
fn clearing_without_a_marked_size_turns_off_a_leftover_preference() {
    let mut s = new_doc();
    set_pref(&mut s, "snapToSizeReference", json!(true));
    s.execute("select.clearSizeReference", &json!({})).unwrap();
    assert!(!s.prefs.snap_to_size_reference);
}

/// A selection without a size cannot be marked: the preference and an earlier mark stay as they are.
#[test]
fn a_refused_size_reference_changes_nothing() {
    let mut s = new_doc();
    let [reference, target] = size_reference_art(&mut s);
    let point = NodeId(s.execute("path.create", &json!({"d": "M200 200"})).unwrap()["id"].as_u64().unwrap());
    set_pref(&mut s, "snappingTolerance", json!(4.0));
    select(&mut s, &[point]);
    s.execute("select.markSizeReference", &json!({})).unwrap_err();
    assert!(!s.prefs.snap_to_size_reference);
    assert!(!s.doc().unwrap().has_size_reference());

    select(&mut s, &[reference]);
    s.execute("select.markSizeReference", &json!({})).unwrap();
    select(&mut s, &[point]);
    s.execute("select.markSizeReference", &json!({})).unwrap_err();
    assert_eq!(resized_to_62(&mut s, target), 60.0, "the earlier mark still applies");
}

/// Marking a size while Allow Snapping is off stores it and warns that resizes do not snap to it yet.
#[test]
fn marking_a_size_warns_while_snapping_is_not_allowed() {
    let mut s = new_doc();
    let [reference, target] = size_reference_art(&mut s);
    set_pref(&mut s, "snappingTolerance", json!(4.0));
    set_pref(&mut s, "allowSnapping", json!(false));
    select(&mut s, &[reference]);
    let marked = s.execute("select.markSizeReference", &json!({})).unwrap();
    assert_eq!((&marked["width"], &marked["height"]), (&json!(60.0), &json!(50.0)));
    assert!(marked["warning"].as_str().unwrap().contains("Allow Snapping is off"), "{marked}");
    set_pref(&mut s, "allowSnapping", json!(true));
    assert_eq!(resized_to_62(&mut s, target), 60.0, "the size marked then applies once snapping is allowed");
}

/// A batch that fails brings back the marked size it cleared together with the snap to it, and a size it marked
/// leaves no preference behind. A batch with `discard: true` that fails does the same.
#[test]
fn a_failed_batch_puts_back_the_size_reference_and_its_snap() {
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    for discard in [false, true] {
        let mut s = new_doc();
        let [reference, target] = size_reference_art(&mut s);
        set_pref(&mut s, "snappingTolerance", json!(4.0));
        select(&mut s, &[reference]);
        let failing = |step: &str| json!({"discard": discard, "commands": [{"command": step}, fails]});

        s.execute("command.batch", &failing("select.markSizeReference")).unwrap_err();
        assert!(!s.prefs.snap_to_size_reference, "discard: {discard}");
        s.execute("select.markSizeReference", &json!({})).unwrap();
        s.execute("command.batch", &failing("select.clearSizeReference")).unwrap_err();
        assert_eq!(resized_to_62(&mut s, target), 60.0, "discard: {discard}");
    }
}

/// A failed batch puts Lock Guides back only when its steps changed Lock Guides by Default: a `view.guides.lock`
/// step leaves the lock as it set it.
#[test]
fn a_failed_batch_keeps_a_guide_lock_no_preference_set() {
    let mut s = new_doc();
    let before = s.prefs.keyboard_increment;
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    let lock = json!({"command": "view.guides.lock", "params": {"locked": true}});
    let steps = json!([lock, {"command": "prefs.set", "params": {"key": "keyboardIncrement", "value": 7}}, fails]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert!(s.guides_locked());
    assert_eq!(s.prefs.keyboard_increment, before);
}

/// The lock a `view.guides.lock` step set stays when the batch fails, also when steps before and after it changed Lock
/// Guides by Default and with it the lock.
#[test]
fn a_failed_batch_keeps_the_guide_lock_set_between_changes_of_the_preference() {
    for by_view in [true, false] {
        let mut s = new_doc();
        s.execute("view.guides.lock", &json!({"locked": !by_view})).unwrap();
        let steps = json!([
            {"command": "prefs.set", "params": {"key": "lockGuidesByDefault", "value": true}},
            {"command": "view.guides.lock", "params": {"locked": by_view}},
            {"command": "prefs.set", "params": {"key": "lockGuidesByDefault", "value": false}},
            {"command": "select.set", "params": {"ids": [999_999]}},
        ]);
        s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
        assert_eq!(s.guides_locked(), by_view);
        assert!(!s.prefs.lock_guides_by_default);
    }
}

/// Steps that change Lock Guides by Default and change it back unlock the guides. When the batch then fails, they
/// are locked again, as View › Guides › Lock Guides left them.
#[test]
fn a_failed_batch_locks_the_guides_again_when_the_preference_ends_as_it_was() {
    let mut s = new_doc();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    let set = |on: bool| json!({"command": "prefs.set", "params": {"key": "lockGuidesByDefault", "value": on}});
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    s.execute("command.batch", &json!({"commands": [set(true), set(false), fails]})).unwrap_err();
    assert!(s.guides_locked());
}

/// Snap to Slices: a moved object lines up with a user slice's edge only while the preference and
/// Smart Guides are on, snapping is allowed and the slices are shown (locked ones count), and with
/// Snap Only to the Active Artboard on, only while the slice touches that artboard.
#[test]
fn a_move_lines_up_with_a_slice_only_with_snap_to_slices_on() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};

    let mut s = new_doc();
    let id = square(&mut s, 100.0, 300.0);
    s.execute("object.slice.create", &json!({"x": 260, "y": 20, "width": 30, "height": 60})).unwrap();
    s.execute("select.set", &json!({ "ids": [id.0] })).unwrap();
    let on = ViewInfo { smart_guides: true, snap_to_point: false, ..ViewInfo::default() };
    s.select_tool("selection", on).unwrap();
    // Grabbed by its center, clear of the corner widgets. The right edge, dragged to 257, is 3 pt left of the slice.
    let moved = |s: &mut Session, v: ViewInfo| {
        gesture(s, v, &[(Down, 125.0, 325.0), (Drag, 190.0, 325.0), (Drag, 232.0, 325.0), (Up, 232.0, 325.0)]);
        let x = top_left(s, id).0;
        s.execute("edit.undo", &json!({})).unwrap();
        x
    };
    assert_eq!(moved(&mut s, on), 207.0, "off by default");
    set_pref(&mut s, "snapToSlices", json!(true));
    assert_eq!(moved(&mut s, on), 210.0);
    assert_eq!(moved(&mut s, ViewInfo { smart_guides: false, ..on }), 207.0, "Smart Guides off");
    s.execute("view.slices.lock", &json!({"locked": true})).unwrap();
    assert_eq!(moved(&mut s, on), 210.0, "a locked slice is still shown");
    s.execute("view.slices.hide", &json!({"hidden": true})).unwrap();
    assert_eq!(moved(&mut s, on), 207.0, "hidden slices");
    s.execute("view.slices.hide", &json!({"hidden": false})).unwrap();
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 400, "height": 400})).unwrap();
    set_pref(&mut s, "snapActiveArtboardOnly", json!(true));
    assert_eq!(moved(&mut s, on), 210.0, "the slice lies on the active artboard");
    assert_eq!(moved(&mut s, ViewInfo { artboard: 1, ..on }), 207.0, "the other artboard is the active one");
    set_pref(&mut s, "allowSnapping", json!(false));
    assert_eq!(moved(&mut s, on), 207.0, "snapping suspended");
}

/// View › Snap to Point with Selection & Anchor Display › Snap to Point's distance (#394): with
/// Smart Guides off, the point a selection is dragged by lands on an anchor within 2 px.
#[test]
fn snap_to_point_lands_a_dragged_selection_on_anchors() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let a = square(&mut s, 100.0, 100.0);
    square(&mut s, 300.0, 100.0);
    let v = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    // Grabbed by its centre and dropped 1.5, 1 px from the other square's top-left anchor.
    let drag = |s: &mut Session, v: ViewInfo| {
        gesture(s, v, &[(Down, 125.0, 125.0), (Drag, 200.0, 110.0), (Drag, 301.5, 101.0), (Up, 301.5, 101.0)]);
        let at = top_left(s, a);
        s.execute("edit.undo", &json!({})).unwrap();
        at
    };
    assert_eq!(drag(&mut s, v), (275.0, 75.0), "the centre lands on the anchor");
    set_pref(&mut s, "allowSnapping", json!(false));
    assert_eq!(drag(&mut s, v), (276.5, 76.0), "Allow Snapping suppresses the enabled point snap");
    set_pref(&mut s, "allowSnapping", json!(true));
    assert_eq!(drag(&mut s, v), (275.0, 75.0), "the point mode resumes without changing the view");
    gesture(&mut s, v, &[(Down, 125.0, 125.0), (Drag, 200.0, 110.0)]);
    set_pref(&mut s, "allowSnapping", json!(false));
    gesture(&mut s, v, &[(Drag, 301.5, 101.0), (Up, 301.5, 101.0)]);
    assert_eq!(top_left(&s, a), (276.5, 76.0), "an active drag stops using its cached point targets");
    s.execute("edit.undo", &json!({})).unwrap();
    set_pref(&mut s, "allowSnapping", json!(true));
    set_pref(&mut s, "snapToPointTolerance", json!(1));
    assert_eq!(drag(&mut s, v), (276.5, 76.0), "1.8 px is beyond 1 px");
    set_pref(&mut s, "snapToPointTolerance", json!(2));
    assert_eq!(drag(&mut s, ViewInfo { snap_to_point: false, ..v }), (276.5, 76.0), "View › Snap to Point off");
}

/// Smart Guides › Spacing Guides (#394): a square dragged 21 pt to the right of a row of two
/// squares 20 pt apart lands 20 pt from it, with the gaps marked; off, it stays at 21.
#[test]
fn spacing_guides_space_a_dragged_square_like_its_row() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    square(&mut s, 20.0, 300.0);
    square(&mut s, 90.0, 300.0);
    let m = square(&mut s, 200.0, 305.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    // `m` grabbed by its centre and dragged so its left edge is 21 pt from the second square.
    let drag = |s: &mut Session| {
        gesture(s, v, &[(Down, 225.0, 330.0), (Drag, 200.0, 330.0), (Drag, 186.0, 330.0)]);
        let marks = s.overlays(v).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Line { a, b, .. } if a.y == b.y)).count();
        gesture(s, v, &[(Up, 186.0, 330.0)]);
        let at = top_left(s, m).0;
        s.execute("edit.undo", &json!({})).unwrap();
        (at, marks)
    };
    let (at, marks) = drag(&mut s);
    assert_eq!(at, 160.0, "20 pt from it");
    assert!(marks >= 2, "both gaps marked");
    set_pref(&mut s, "spacingGuides", json!(false));
    assert_eq!(drag(&mut s), (161.0, 0), "off: where it was dragged");
}

/// Smart Guides › Invoke Distance Guides: with a square selected, Alt held over another square to
/// its right shows the gap between them in the document's General unit; with the preference or
/// View › Smart Guides off, nothing.
#[test]
fn invoke_distance_guides_measures_the_selection_to_the_object_under_alt() {
    use vectorcraft_tools::{Mods, Overlay, PointerKind::Move};
    let mut s = new_doc();
    let a = square(&mut s, 100.0, 100.0);
    square(&mut s, 250.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let shown = |s: &mut Session, v: ViewInfo| {
        s.pointer(&PointerEvent::new(Move, 275.0, 125.0).with_mods(Mods { alt: true, ..Mods::default() }), v).unwrap();
        s.overlays(v).into_iter().filter_map(|o| if let Overlay::Distance { text, .. } = o { Some(text) } else { None }).collect::<Vec<_>>()
    };
    assert_eq!(shown(&mut s, v), ["100.00 pt"], "the 100 pt gap; the tops and bottoms are level");
    s.execute("document.setUnits", &json!({"units": "Millimeters"})).unwrap();
    assert_eq!(shown(&mut s, v), ["35.28 mm"]);
    assert!(shown(&mut s, ViewInfo { smart_guides: false, ..v }).is_empty(), "View › Smart Guides off");
    set_pref(&mut s, "distanceGuides", json!(false));
    assert!(shown(&mut s, v).is_empty(), "Invoke Distance Guides off");
}

/// Smart Guides › Snap to Last Location (off by default): on, a square dragged 6 pt right and 5 pt
/// down with a 10 px Snapping Tolerance goes back to where it was; dragged 12 pt away, or with the
/// option or View › Smart Guides off, it lands where it is dragged. A value that is not a boolean
/// is refused.
#[test]
fn snap_to_last_location_puts_a_dragged_square_back() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    // Its edges and center stay out of reach of the 400 pt artboard's.
    let m = square(&mut s, 100.0, 250.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let drag = |s: &mut Session, v: ViewInfo, to: (f64, f64)| {
        gesture(s, v, &[(Down, 125.0, 275.0), (Drag, 140.0, 290.0), (Drag, to.0, to.1), (Up, to.0, to.1)]);
        let at = top_left(s, m);
        if at != (100.0, 250.0) {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        at
    };
    set_pref(&mut s, "snappingTolerance", json!(10));
    assert_eq!(drag(&mut s, v, (131.0, 280.0)), (106.0, 255.0), "off by default");
    set_pref(&mut s, "snapToLastLocation", json!(true));
    assert_eq!(drag(&mut s, v, (131.0, 280.0)), (100.0, 250.0), "7.8 pt away: back where it was");
    assert_eq!(drag(&mut s, v, (134.0, 283.0)), (109.0, 258.0), "12 pt away");
    assert_eq!(drag(&mut s, ViewInfo { smart_guides: false, ..v }, (131.0, 280.0)), (106.0, 255.0), "View › Smart Guides off");
    let refused = s.execute("prefs.set", &json!({"key": "snapToLastLocation", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "snapToLastLocation"})).unwrap(), json!(true), "unchanged");
}

/// Smart Guides › Snap Moved Objects by Nearest Point (on by default): a square dragged from inside
/// it lands the corner nearest a slanted path on that path; with the option or View › Smart Guides
/// off, it lands where it is dragged. Preferences saved without the option get it on. A value that is not a boolean is refused.
#[test]
fn snap_moved_nearest_lands_a_dragged_squares_corner_on_a_path() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let slope = json!({"anchors": [{"x": 210, "y": 390}, {"x": 390, "y": 300}], "closed": false});
    s.execute("path.create", &slope).unwrap();
    let m = square(&mut s, 100.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    // The bottom right corner is dropped at (315, 335.5), 2 pt above the path. No edge or center of
    // the square is in line with the path's or the artboard's.
    let drag = |s: &mut Session, v: ViewInfo| {
        gesture(s, v, &[(Down, 115.0, 135.0), (Drag, 200.0, 250.0), (Drag, 280.0, 320.5), (Up, 280.0, 320.5)]);
        let at = top_left(s, m);
        s.execute("edit.undo", &json!({})).unwrap();
        at
    };
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    let on = drag(&mut s, v);
    assert!(near(on, (265.8, 287.1)), "on by default, the corner on the path at (315.8, 337.1): {on:?}");
    let no_guides = drag(&mut s, ViewInfo { smart_guides: false, ..v });
    assert!(near(no_guides, (265.0, 285.5)), "View › Smart Guides off: {no_guides:?}");
    set_pref(&mut s, "snapMovedNearest", json!(false));
    let off = drag(&mut s, v);
    assert!(near(off, (265.0, 285.5)), "the option off: {off:?}");
    let refused = s.execute("prefs.set", &json!({"key": "snapMovedNearest", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "snapMovedNearest"})).unwrap(), json!(false), "unchanged");

    let mut saved = s.prefs.to_json();
    let kept: Prefs = serde_json::from_value(saved.clone()).unwrap();
    assert!(!kept.snap_moved_nearest, "a saved choice is kept");
    assert_eq!(saved.as_object_mut().unwrap().remove("snapMovedNearest"), Some(json!(false)));
    let older: Prefs = serde_json::from_value(saved).unwrap();
    assert!(older.snap_moved_nearest, "preferences saved without it");
}

/// Snap Moved Objects by Nearest Point: a guide object dragged with a square lands by its anchor. While
/// Lock Guides is on during the drag it stays where it was and does not land, and once the guides are
/// unlocked it moves and lands again.
#[test]
fn a_guide_unlocked_during_a_drag_moves_and_lands_again() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    s.execute("path.create", &json!({"anchors": [{"x": 371, "y": 259}, {"x": 600, "y": 259}], "closed": false})).unwrap();
    let m = square(&mut s, 100.0, 100.0);
    let made = s.execute("path.create", &json!({"anchors": [{"x": 130, "y": 130}, {"x": 142, "y": 140}], "closed": false})).unwrap();
    let guide = NodeId(made["id"].as_u64().unwrap());
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0, guide.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    // The guide's end (130, 130) is dragged to 1 pt left of and above the start of the level path.
    gesture(&mut s, v, &[(Down, 115.0, 135.0), (Drag, 200.0, 250.0), (Drag, 355.0, 263.0)]);
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    let at = |s: &Session| (top_left(s, m), top_left(s, guide));
    let (landed, moved) = at(&s);
    assert!(near(landed, (341.0, 229.0)) && near(moved, (371.0, 259.0)), "{landed:?}, {moved:?}");
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    gesture(&mut s, v, &[(Drag, 355.0, 263.0)]);
    let (dragged, left) = at(&s);
    assert!(near(dragged, (340.0, 228.0)) && near(left, (130.0, 130.0)), "locked: {dragged:?}, {left:?}");
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    gesture(&mut s, v, &[(Drag, 355.0, 263.0), (Up, 355.0, 263.0)]);
    let (landed, moved) = at(&s);
    assert!(near(landed, (341.0, 229.0)) && near(moved, (371.0, 259.0)), "unlocked: {landed:?}, {moved:?}");
}

/// Smart Guides › Snap Moved Objects Tangent to Paths (on by default): a circle dragged beside another
/// one lands where they touch; with the option, Snap to Tangent or View › Smart Guides off, it lands
/// where it is dragged. Preferences saved without the option get it on. A value that is not a boolean
/// is refused.
#[test]
fn snap_moved_tangent_lands_a_dragged_circle_against_another() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    s.execute("shape.ellipse", &json!({"x": 280, "y": 300, "width": 120, "height": 120})).unwrap();
    let made = s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
    let m = NodeId(made["id"].as_u64().unwrap());
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    // The circles, 2 pt apart, touch with the top left of the dragged one's box at (247, 284).
    let drag = |s: &mut Session, v: ViewInfo| {
        gesture(s, v, &[(Down, 115.0, 130.0), (Drag, 200.0, 250.0), (Drag, 260.4, 312.8), (Up, 260.4, 312.8)]);
        let at = top_left(s, m);
        s.execute("edit.undo", &json!({})).unwrap();
        at
    };
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1;
    let (touching, dragged) = ((247.0, 284.0), (245.4, 282.8));
    let on = drag(&mut s, v);
    assert!(near(on, touching), "on by default: {on:?}");
    let no_guides = drag(&mut s, ViewInfo { smart_guides: false, ..v });
    assert!(near(no_guides, dragged), "View › Smart Guides off: {no_guides:?}");
    set_pref(&mut s, "snapTangent", json!(false));
    let no_tangent = drag(&mut s, v);
    assert!(near(no_tangent, dragged), "Snap to Tangent off: {no_tangent:?}");
    set_pref(&mut s, "snapTangent", json!(true));
    set_pref(&mut s, "snapMovedTangent", json!(false));
    let off = drag(&mut s, v);
    assert!(near(off, dragged), "the option off: {off:?}");
    let refused = s.execute("prefs.set", &json!({"key": "snapMovedTangent", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "snapMovedTangent"})).unwrap(), json!(false), "unchanged");

    let mut saved = s.prefs.to_json();
    let kept: Prefs = serde_json::from_value(saved.clone()).unwrap();
    assert!(!kept.snap_moved_tangent, "a saved choice is kept");
    assert_eq!(saved.as_object_mut().unwrap().remove("snapMovedTangent"), Some(json!(false)));
    let older: Prefs = serde_json::from_value(saved).unwrap();
    assert!(older.snap_moved_tangent, "preferences saved without it");
}

/// Smart Guides › Snap Only to the Active Artboard (off by default): a square on the first
/// artboard dragged with its edges 2 pt from those of a square on a second artboard lines up with
/// it; with the option on it doesn't, unless the second artboard is the active one. A corner of a
/// drawn rectangle and the Rotate tool's dragged reference point are left out the same way. A
/// value that is not a boolean is refused.
#[test]
fn snap_only_to_the_active_artboard_leaves_out_art_on_the_others() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 400, "height": 400})).unwrap();
    // Its edges run at y 110, 135 and 160, out of reach of both artboards' (0, 200 and 400).
    square(&mut s, 600.0, 110.0);
    let m = square(&mut s, 100.0, 250.0);
    let first = ViewInfo::default();
    let second = ViewInfo { artboard: 1, ..first };
    set_pref(&mut s, "snappingTolerance", json!(10));
    // The square's top edge dragged to y 112.
    let drag = |s: &mut Session, v: ViewInfo| {
        s.select_tool("selection", v).unwrap();
        gesture(s, v, &[(Down, 125.0, 275.0), (Drag, 125.0, 200.0), (Drag, 125.0, 137.0), (Up, 125.0, 137.0)]);
        let at = top_left(s, m);
        s.execute("edit.undo", &json!({})).unwrap();
        at.1
    };
    // A rectangle drawn from (300, 112) on the first artboard: where its top lands.
    let draw = |s: &mut Session, v: ViewInfo| {
        s.select_tool("rectangle", v).unwrap();
        gesture(s, v, &[(Down, 300.0, 112.0), (Drag, 330.0, 150.0), (Drag, 350.0, 180.0), (Up, 350.0, 180.0)]);
        let id = *s.doc().unwrap().selection.objects.first().unwrap();
        let top = top_left(s, id).1;
        s.execute("edit.undo", &json!({})).unwrap();
        top
    };
    // The Rotate tool's reference point, dragged from where it is to y 112: where it lands.
    let pivot = |s: &mut Session, v: ViewInfo| {
        s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
        s.select_tool("rotate", v).unwrap();
        let at = reference_point(s, v);
        gesture(s, v, &[(Down, at.0, at.1), (Drag, 125.0, 200.0), (Drag, 125.0, 112.0), (Up, 125.0, 112.0)]);
        let y = reference_point(s, v).1;
        s.select_tool("selection", v).unwrap();
        y
    };
    assert_eq!(drag(&mut s, first), 110.0, "off by default: lined up with the other artboard's square");
    assert_eq!(draw(&mut s, first), 110.0, "off by default: drawn in line with it");
    assert_eq!(pivot(&mut s, first), 110.0, "off by default: the reference point lands in line with it");
    set_pref(&mut s, "snapActiveArtboardOnly", json!(true));
    assert_eq!(drag(&mut s, first), 112.0, "on: the other artboard's square gives no guide");
    assert_eq!(draw(&mut s, first), 112.0, "on: nor to a drawn point");
    assert_eq!(pivot(&mut s, first), 112.0, "on: nor to the reference point");
    assert_eq!(drag(&mut s, second), 110.0, "on, with that artboard active");
    let refused = s.execute("prefs.set", &json!({"key": "snapActiveArtboardOnly", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
}

/// Smart Guides › Snap Only Inside the Isolated Group (off by default): in an isolated group, a
/// square dragged with its edges 2 pt from those of a square outside the group lines up with it;
/// with the option on it doesn't, nor with the artboard's edge, and it still lines up with a square inside the group. A corner
/// of a rectangle drawn in the group is left out the same way.
#[test]
fn snap_only_inside_the_isolated_group_leaves_out_the_art_outside() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    // Outside the group, edges at y 110, 135 and 160; inside it, at 320, 345 and 370.
    square(&mut s, 300.0, 110.0);
    let m = square(&mut s, 100.0, 220.0);
    let inside = square(&mut s, 300.0, 320.0);
    let g = NodeId(s.execute("object.group", &json!({"ids": [m.0, inside.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.isolate", &json!({"id": g.0})).unwrap();
    s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
    set_pref(&mut s, "snappingTolerance", json!(10));
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    // The square's top edge dragged to `top`.
    let drag = |s: &mut Session, top: f64| {
        let y = top + 25.0;
        gesture(s, v, &[(Down, 125.0, 245.0), (Drag, 125.0, (245.0 + y) / 2.0), (Drag, 125.0, y), (Up, 125.0, y)]);
        let at = top_left(s, m);
        s.execute("edit.undo", &json!({})).unwrap();
        at.1
    };
    // A rectangle drawn from (200, 112) in the group: where its top lands.
    let draw = |s: &mut Session| {
        s.select_tool("rectangle", v).unwrap();
        gesture(s, v, &[(Down, 200.0, 112.0), (Drag, 220.0, 150.0), (Drag, 240.0, 180.0), (Up, 240.0, 180.0)]);
        let id = *s.doc().unwrap().selection.objects.first().unwrap();
        let top = top_left(s, id).1;
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [m.0]})).unwrap();
        s.select_tool("selection", v).unwrap();
        top
    };
    assert_eq!(drag(&mut s, 112.0), 110.0, "off by default: lined up with the square outside");
    assert_eq!(draw(&mut s), 110.0, "off by default: drawn in line with it");
    assert_eq!(drag(&mut s, 2.0), 0.0, "off by default: lined up with the artboard's top edge");
    set_pref(&mut s, "snapIsolatedGroupOnly", json!(true));
    assert_eq!(drag(&mut s, 2.0), 2.0, "on: the artboard, outside the group, gives no guide");
    assert_eq!(drag(&mut s, 112.0), 112.0, "on: the square outside gives no guide");
    assert_eq!(draw(&mut s), 112.0, "on: nor to a drawn point");
    assert_eq!(drag(&mut s, 322.0), 320.0, "on: the square inside still does");
}

/// Smart Guides › Angle Ticks While Rotating (off by default, #12272) reaches the tools' context,
/// which their rotation drags read. A value other than `true` or `false` is refused.
#[test]
fn angle_ticks_while_rotating_reach_the_tools() {
    let mut s = new_doc();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationAngleTicks"})).unwrap(), json!(false));
    let ticks = |s: &mut Session| s.with_tool_context(v, |cx| cx.rotation_angle_ticks);
    assert!(!ticks(&mut s), "off by default");
    set_pref(&mut s, "rotationAngleTicks", json!(true));
    assert!(ticks(&mut s));
    let refused = s.execute("prefs.set", &json!({"key": "rotationAngleTicks", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationAngleTicks"})).unwrap(), json!(true), "unchanged");
}

/// Smart Guides › Angle Tick Step (5° by default) and Shift Step While Rotating (45°, #973) reach the tools' context.
/// `prefs.set` refuses a number outside 1° to 180°, and one in a saved preferences file stands for the default.
#[test]
fn rotation_steps_reach_the_tools() {
    let mut s = new_doc();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let steps = |s: &mut Session| s.with_tool_context(v, |cx| (cx.rotation_tick_step, cx.rotation_shift_step));
    assert_eq!(steps(&mut s), (5.0, 45.0), "the defaults");
    set_pref(&mut s, "rotationTickStep", json!(15));
    set_pref(&mut s, "rotationShiftStep", json!(22.5));
    assert_eq!(steps(&mut s), (15.0, 22.5));
    for key in ["rotationTickStep", "rotationShiftStep"] {
        for bad in [json!(0), json!(0.5), json!(181), json!(-15), json!("wide")] {
            assert!(s.execute("prefs.set", &json!({"key": key, "value": bad})).is_err(), "{key}: {bad}");
        }
    }
    assert_eq!(steps(&mut s), (15.0, 22.5), "a refused value changes nothing");

    s.prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(steps(&mut s), (15.0, 22.5), "saved and read again");
    (s.prefs.rotation_tick_step, s.prefs.rotation_shift_step) = (0.0, 1000.0);
    assert_eq!(steps(&mut s), (5.0, 45.0));
}

/// Smart Guides › Level Guides While Rotating (off by default, #13044) reaches the tools' context,
/// which their rotation drags read. A value that is not a boolean is refused.
#[test]
fn level_guides_while_rotating_reach_the_tools() {
    let mut s = new_doc();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationLevelGuides"})).unwrap(), json!(false));
    let level = |s: &mut Session| s.with_tool_context(v, |cx| cx.rotation_level_guides);
    assert!(!level(&mut s), "off by default");
    set_pref(&mut s, "rotationLevelGuides", json!(true));
    assert!(level(&mut s));
    let refused = s.execute("prefs.set", &json!({"key": "rotationLevelGuides", "value": 1}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationLevelGuides"})).unwrap(), json!(true), "unchanged");
}

/// Smart Guides › Ctrl Locks the Rotation Line to an Axis (off by default) reaches the tools' context,
/// which the Rotate tool's drag reads. It requires Smart Guides and a value that is not a boolean is
/// refused.
#[test]
fn ctrl_axis_lock_reaches_the_tools() {
    let mut s = new_doc();
    let v = ViewInfo::default();
    s.select_tool("rotate", v).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationCtrlAxisLock"})).unwrap(), json!(false));
    let lock = |s: &mut Session| s.with_tool_context(v, |cx| cx.rotation_ctrl_axis_lock);
    assert!(!lock(&mut s), "off by default");
    set_pref(&mut s, "rotationCtrlAxisLock", json!(true));
    assert!(lock(&mut s));
    let refused = s.execute("prefs.set", &json!({"key": "rotationCtrlAxisLock", "value": "yes"}));
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(s.execute("prefs.get", &json!({"key": "rotationCtrlAxisLock"})).unwrap(), json!(true), "unchanged");
}

/// Preferences › Smart Guides (#394): Color, Alignment Guides, Anchor/Path Labels, Measurement
/// Labels, Transform Tools and Snapping Tolerance change what the Selection tool shows while a
/// square is dragged into line with another, and how far the pull reaches; a hidden guide still
/// snaps.
#[test]
fn smart_guide_display_preferences_filter_the_overlays() {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    square(&mut s, 100.0, 100.0);
    let b = square(&mut s, 200.0, 100.0);
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let count = |s: &mut Session, f: &dyn Fn(&Overlay) -> bool| s.overlays(v).iter().filter(|o| f(o)).count();
    let line = |o: &Overlay| matches!(o, Overlay::Line { .. });
    let label = |o: &Overlay| matches!(o, Overlay::Label { .. });
    let measure = |o: &Overlay| matches!(o, Overlay::Measure { .. });
    // `b` grabbed by its centre and dragged so its left edge comes `off` px from the first
    // square's right edge (x = 150): the x of its left edge mid-drag, before the pointer is let go.
    let drag_to = |s: &mut Session, off: f64| {
        gesture(s, v, &[(Down, 225.0, 125.0), (Drag, 200.0, 125.0), (Drag, 175.0 + off, 125.0)]);
        top_left(s, b).0
    };
    let release = |s: &mut Session| {
        gesture(s, v, &[(Up, 175.0, 125.0)]);
        s.execute("edit.undo", &json!({})).unwrap();
    };
    assert_eq!(drag_to(&mut s, 3.0), 150.0, "3 px off: into line");
    assert!(count(&mut s, &line) > 0 && count(&mut s, &measure) == 1);
    let magenta = s.overlays(v).iter().find_map(|o| if let Overlay::Line { color, .. } = o { Some(*color) } else { None });
    assert_eq!(magenta, Some(vectorcraft_tools::guides::MAGENTA), "the default colour");
    release(&mut s);
    set_pref(&mut s, "smartGuideColor", json!("#00ff00"));
    drag_to(&mut s, 3.0);
    assert!(s.overlays(v).iter().all(|o| !matches!(o, Overlay::Line { color, .. } | Overlay::Label { color, .. } if *color != [0, 255, 0])));
    release(&mut s);
    set_pref(&mut s, "alignmentGuides", json!(false));
    assert_eq!(drag_to(&mut s, 3.0), 150.0, "still into line");
    assert_eq!(count(&mut s, &line), 0, "no line");
    release(&mut s);
    set_pref(&mut s, "measurementLabels", json!(false));
    drag_to(&mut s, 3.0);
    assert_eq!(count(&mut s, &measure), 0);
    release(&mut s);
    // Snapping Tolerance: 6 px is beyond the default 4, within 8.
    assert_eq!(drag_to(&mut s, 6.0), 156.0);
    release(&mut s);
    set_pref(&mut s, "snappingTolerance", json!(8));
    assert_eq!(drag_to(&mut s, 6.0), 150.0);
    release(&mut s);
    // Transform Tools: the size readout while a bounding-box handle is dragged.
    let scale = |s: &mut Session| {
        gesture(s, v, &[(Down, 225.0, 150.0), (Drag, 225.0, 170.0)]);
        let n = count(s, &measure);
        gesture(s, v, &[(Up, 225.0, 170.0)]);
        s.execute("edit.undo", &json!({})).unwrap();
        n
    };
    assert_eq!(scale(&mut s), 1);
    set_pref(&mut s, "transformToolsGuides", json!(false));
    assert_eq!(scale(&mut s), 0);
    // Anchor/Path Labels: a drawn corner pulled onto an anchor says "anchor" (and still lands there).
    s.select_tool("rectangle", v).unwrap();
    let draw = |s: &mut Session| {
        gesture(s, v, &[(Down, 300.0, 300.0), (Drag, 153.0, 151.0)]);
        let n = count(s, &label);
        gesture(s, v, &[(Up, 153.0, 151.0)]);
        let at = top_left(s, s.doc().unwrap().selection.objects[0]);
        s.execute("edit.undo", &json!({})).unwrap();
        (n, at)
    };
    assert_eq!(draw(&mut s), (1, (150.0, 150.0)));
    set_pref(&mut s, "anchorPathLabels", json!(false));
    assert_eq!(draw(&mut s), (0, (150.0, 150.0)));
}

/// Enable Rubber Band for Pen Tool / Curvature Tool (#394): off, no segment follows the pointer.
#[test]
fn rubber_band_preferences_hide_the_preview_to_the_pointer() {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::PointerKind::{Down, Move, Up};
    let v = ViewInfo::default();
    for (tool, key) in [("pen", "penRubberBand"), ("curvature", "curvatureRubberBand")] {
        let mut s = new_doc();
        s.select_tool(tool, v).unwrap();
        gesture(&mut s, v, &[(Down, 50.0, 50.0), (Up, 50.0, 50.0), (Down, 150.0, 50.0), (Up, 150.0, 50.0), (Move, 200.0, 150.0)]);
        let bands = |s: &mut Session| s.overlays(v).iter().filter(|o| matches!(o, Overlay::Path { .. })).count();
        assert_eq!(bands(&mut s), 1, "{tool}: the rubber band");
        set_pref(&mut s, key, json!(false));
        assert_eq!(bands(&mut s), 0, "{tool}: off");
    }
}

/// Move Locked and Hidden Artwork with Artboard (#394): off, an artboard moved with its art
/// leaves locked and hidden objects where they are; on, they move too.
#[test]
fn move_locked_and_hidden_artwork_with_artboard() {
    let mut s = new_doc();
    let (free, locked, hidden) = (square(&mut s, 10.0, 10.0), square(&mut s, 100.0, 10.0), square(&mut s, 200.0, 10.0));
    for (id, cmd) in [(locked, "object.lock"), (hidden, "object.hide")] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute(cmd, &json!({})).unwrap();
    }
    let moved = |s: &mut Session| {
        s.execute("artboard.move", &json!({"index": 0, "dx": 30, "dy": 0, "moveArt": true})).unwrap();
        let xs = [free, locked, hidden].map(|id| top_left(s, id).0);
        s.execute("edit.undo", &json!({})).unwrap();
        xs
    };
    assert_eq!(moved(&mut s), [40.0, 100.0, 200.0]);
    set_pref(&mut s, "moveLockedWithArtboard", json!(true));
    assert_eq!(moved(&mut s), [40.0, 130.0, 230.0]);
}

/// General › Transform Pattern Tiles (#394) is what transforms do with pattern fills unless their
/// `patterns` param says otherwise (the dialogs' Transform Patterns).
#[test]
fn transform_pattern_tiles_is_the_transforms_default() {
    use vectorcraft_color::Paint;
    let mut s = new_doc();
    let tile = square(&mut s, 0.0, 0.0);
    s.execute("select.set", &json!({"ids": [tile.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let big = square(&mut s, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [big.0], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [big.0]})).unwrap();
    let tiles = |s: &Session| match s.doc().unwrap().doc.node(big).unwrap().appearance.fill_paint() {
        Paint::Pattern { xf, .. } => xf.as_coeffs(),
        p => panic!("not a pattern: {p:?}"),
    };
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "off: the tiles stay");
    set_pref(&mut s, "transformPatternTiles", json!(true));
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], "on: they move with the art");
    assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "the journal keeps the choice");
    s.execute("object.scale", &json!({"sx": 200, "origin": [0, 0], "patterns": false})).unwrap();
    assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], "the param wins");
    s.execute("object.scale", &json!({"sx": 50, "origin": [0, 0]})).unwrap();
    assert_eq!(tiles(&s), [0.5, 0.0, 0.0, 0.5, 5.0, 0.0]);
}

/// A transform of an object whose pattern is only in its linked opacity mask notes Transform
/// Patterns in the journal too, so a replay moves the mask's tiles alike.
#[test]
fn transform_patterns_is_journaled_for_a_pattern_in_a_linked_mask() {
    let mut s = new_doc();
    // The mask art is the patterned square above the polygon.
    let id = NodeId(s.execute("shape.polygon", &json!({"cx": 125, "cy": 125, "radius": 40, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    let art = patterned_square(&mut s);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [id.0, art.0]})).unwrap();
    set_pref(&mut s, "transformPatternTiles", json!(true));
    s.execute("object.move", &json!({"ids": [id.0], "dx": 10, "dy": 0})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "object.move");
    s.execute("object.setLiveShape", &json!({"ids": [id.0], "polygonAngle": 20})).unwrap();
    assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "object.setLiveShape");
}

/// A 50 pt square at (100, 100) with a 1 pt stroke, filled with a 20 pt pattern, selected.
fn patterned_square(s: &mut Session) -> NodeId {
    let tile = square(s, 0.0, 0.0);
    s.execute("select.set", &json!({"ids": [tile.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let id = square(s, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    id
}

/// The tile transform of the pattern fill of `id`.
fn pattern_tiles(s: &Session, id: NodeId) -> [f64; 6] {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Pattern { xf, .. } => xf.as_coeffs(),
        p => panic!("not a pattern: {p:?}"),
    }
}

/// Transform Again repeats the options of the transform it repeats, whatever the preferences say:
/// a Move with Transform Patterns off while Transform Pattern Tiles is on, and a Scale with Scale
/// Strokes & Effects on while its preference is off.
#[test]
fn transform_again_repeats_the_options_of_the_transform_it_repeats() {
    let mut s = new_doc();
    let id = patterned_square(&mut s);
    set_pref(&mut s, "transformPatternTiles", json!(true));
    s.execute("object.move", &json!({"dx": 10, "dy": 0, "patterns": false})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(top_left(&s, id), (120.0, 100.0), "the square moved twice");
    assert_eq!(pattern_tiles(&s, id), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "the tiles stay");
    assert_eq!(s.journal.last().unwrap().1, json!({"patterns": false, "guideBox": true, "guideLines": true}), "the journal keeps the choice");
    s.execute("object.scale", &json!({"sx": 200, "strokes": true})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width(), 4.0, "the 1 pt stroke scaled twice");
}

/// A recorded Transform Again plays back with the Transform Patterns its step records, whatever the
/// transform it repeats used.
#[test]
fn a_recorded_transform_again_plays_back_with_its_transform_patterns() {
    let mut s = new_doc();
    let id = patterned_square(&mut s);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let start = s.journal.len();
    s.execute("object.transformAgain", &json!({})).unwrap();
    let action = s.journal_for_action(start);
    assert_eq!(
        action,
        [("object.transformAgain".to_string(), json!({"patterns": false, "guideBox": true, "guideLines": true}))],
        "recorded with the preference off"
    );
    // With the preference on, a Move moves the tiles, and the recorded Transform Again leaves them.
    set_pref(&mut s, "transformPatternTiles", json!(true));
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(pattern_tiles(&s, id), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0]);
    for (cmd, p) in &action {
        s.execute(cmd, p).unwrap();
    }
    assert_eq!(top_left(&s, id), (140.0, 100.0), "the square moved");
    assert_eq!(pattern_tiles(&s, id), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], "the tiles stay");
}

/// General › Transform Pattern Tiles (#394) applies to Align and Distribute as it does to the
/// transforms: off, the tiles of a pattern-filled square stay in place when the square moves;
/// on, they move with it, and `patterns: false` keeps them in place for one call.
#[test]
fn align_and_distribute_follow_transform_pattern_tiles() {
    use vectorcraft_color::Paint;
    let mut s = new_doc();
    let plain = square(&mut s, 0.0, 0.0);
    s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    let far = square(&mut s, 300.0, 0.0);
    let filled = square(&mut s, 100.0, 0.0);
    s.execute("paint.setFill", &json!({"ids": [filled.0], "swatch": "Dots"})).unwrap();
    s.execute("select.set", &json!({"ids": [plain.0, filled.0, far.0]})).unwrap();
    let tiles = |s: &Session| match s.doc().unwrap().doc.node(filled).unwrap().appearance.fill_paint() {
        Paint::Pattern { xf, .. } => xf.as_coeffs(),
        p => panic!("not a pattern: {p:?}"),
    };
    // Align left moves the square 100 pt left, to the left edge of `plain`. Both Distribute
    // commands move it 50 pt right, halfway between the other two.
    for (cmd, p, dx) in [
        ("object.align", json!({"horizontal": "left"}), -100.0),
        ("object.distribute", json!({"horizontal": "left"}), 50.0),
        ("object.distributeSpacing", json!({"axis": "horizontal"}), 50.0),
    ] {
        s.execute(cmd, &p).unwrap();
        assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: off, the tiles stay");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(false), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        set_pref(&mut s, "transformPatternTiles", json!(true));
        s.execute(cmd, &p).unwrap();
        assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, dx, 0.0], "{cmd}: on, they move with the square");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        let mut p = p;
        p["patterns"] = json!(false);
        s.execute(cmd, &p).unwrap();
        assert_eq!(tiles(&s), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: the param wins");
        s.execute("edit.undo", &json!({})).unwrap();
        set_pref(&mut s, "transformPatternTiles", json!(false));
    }
}

/// General › Transform Pattern Tiles (#394) applies to art moved or duplicated with its artboard
/// as it does to the transforms: off, the tiles of a pattern-filled square stay in place; on, they
/// move with the square or its copy, and `patterns: false` keeps them in place for one call.
#[test]
fn art_moved_with_its_artboard_follows_transform_pattern_tiles() {
    use vectorcraft_color::Paint;
    let mut s = new_doc();
    let plain = square(&mut s, 500.0, 0.0);
    s.execute("select.set", &json!({"ids": [plain.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dots", "width": 20, "height": 20})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 400, "height": 400})).unwrap();
    let filled = square(&mut s, 1100.0, 100.0);
    s.execute("paint.setFill", &json!({"ids": [filled.0], "swatch": "Dots"})).unwrap();
    let tiles = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Pattern { xf, .. } => xf.as_coeffs(),
        p => panic!("not a pattern: {p:?}"),
    };
    // Artboard 1 starts at x 1000 and holds the square; artboard 0 holds no art, and `plain` is on
    // no artboard. Duplicate Artboard puts the copy 20 pt right of the last artboard, artboard 1, so
    // the art's copy is 420 pt right of the square. Rearranged in a row, artboard 1 moves to x 420,
    // 20 pt right of artboard 0, and `artboard.setProps` puts it at x 1030. `moved` and `ids` name
    // the art moved or its copies.
    for (cmd, p, key, d) in [
        ("artboard.move", json!({"index": 1, "dx": 30, "dy": 0, "moveArt": true}), Some("moved"), [30.0, 0.0]),
        ("artboard.move", json!({"indices": [0, 1], "dx": 30, "dy": 0, "moveArt": true}), Some("moved"), [30.0, 0.0]),
        ("artboard.move", json!({"index": 1, "dx": 0, "dy": 500, "moveArt": true, "copy": true}), Some("moved"), [0.0, 500.0]),
        ("artboard.duplicate", json!({"index": 1, "art": true}), Some("ids"), [420.0, 0.0]),
        ("artboard.rearrange", json!({"layout": "row"}), None, [-580.0, 0.0]),
        ("artboard.setProps", json!({"index": 1, "x": 1030, "moveArt": true}), None, [30.0, 0.0]),
    ] {
        let run = |s: &mut Session, p: &Value| {
            let r = s.execute(cmd, p).unwrap();
            let ids = key.and_then(|k| r[k].as_array().cloned()).unwrap_or_else(|| vec![json!(filled.0)]);
            assert_eq!(ids.len(), 1, "{cmd}: the square alone goes with the artboard");
            NodeId(ids[0].as_u64().unwrap())
        };
        let id = run(&mut s, &p);
        assert_eq!(tiles(&s, id), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: off, the tiles stay");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(false), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        set_pref(&mut s, "transformPatternTiles", json!(true));
        let id = run(&mut s, &p);
        assert_eq!(tiles(&s, id), [1.0, 0.0, 0.0, 1.0, d[0], d[1]], "{cmd}: on, they move with the square");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        let mut p = p;
        p["patterns"] = json!(false);
        let id = run(&mut s, &p);
        assert_eq!(tiles(&s, id), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: the param wins");
        s.execute("edit.undo", &json!({})).unwrap();
        set_pref(&mut s, "transformPatternTiles", json!(false));
    }
}

/// General › Transform Pattern Tiles (#394) applies to the objects selected whole that move with
/// direct-selected anchors (an arrow key, `path.moveAnchors` or a Direct Selection drag of an
/// anchor): off, the tiles of a pattern-filled square stay in place; on, they move with it, and
/// `patterns: false` keeps them in place for one call.
#[test]
fn whole_objects_moved_with_selected_anchors_follow_transform_pattern_tiles() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let filled = patterned_square(&mut s);
    let other = square(&mut s, 300.0, 100.0);
    let v = ViewInfo { smart_guides: false, snap_to_point: false, corner_widgets: false, ..ViewInfo::default() };
    s.select_tool("directSelection", v).unwrap();
    // The square is selected whole with the top-left anchor of `other`, as a click on the square's
    // fill and a Shift-click on that anchor select them. Each move takes both 10 pt right: Shift
    // with an arrow key, `path.moveAnchors`, and a drag of the anchor (no params).
    for (cmd, p) in [
        ("object.nudge", Some(json!({"dx": 1, "dy": 0, "big": true}))),
        ("path.moveAnchors", Some(json!({"dx": 10, "dy": 0}))),
        ("path.moveAnchors", None),
    ] {
        let run = |s: &mut Session, p: Option<&Value>| {
            s.execute("select.set", &json!({"ids": [filled.0]})).unwrap();
            s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            match p {
                Some(p) => {
                    s.execute(cmd, p).unwrap();
                }
                None => gesture(s, v, &[(Down, 300.0, 100.0), (Drag, 305.0, 100.0), (Drag, 310.0, 100.0), (Up, 310.0, 100.0)]),
            }
            assert_eq!(top_left(s, filled), (110.0, 100.0), "{cmd}: the square moves whole");
            let anchors = &s.doc().unwrap().doc.node(other).unwrap().path_data().unwrap().subpaths[0].anchors;
            assert_eq!((anchors[0].p.x, anchors[1].p.x), (310.0, 350.0), "{cmd}: the selected anchor moves alone");
            assert_eq!(s.journal.last().unwrap().0, cmd);
        };
        run(&mut s, p.as_ref());
        assert_eq!(pattern_tiles(&s, filled), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: off, the tiles stay");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(false), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        set_pref(&mut s, "transformPatternTiles", json!(true));
        run(&mut s, p.as_ref());
        assert_eq!(pattern_tiles(&s, filled), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], "{cmd}: on, they move with the square");
        assert_eq!(s.journal.last().unwrap().1["patterns"], json!(true), "{cmd}: the journal keeps the choice");
        s.execute("edit.undo", &json!({})).unwrap();
        if let Some(mut p) = p {
            p["patterns"] = json!(false);
            run(&mut s, Some(&p));
            assert_eq!(pattern_tiles(&s, filled), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], "{cmd}: the param wins");
            s.execute("edit.undo", &json!({})).unwrap();
        }
        set_pref(&mut s, "transformPatternTiles", json!(false));
    }
}

/// A Direct Selection or Group Selection drag that starts on the fill of a path selected whole,
/// while another path has an anchor selected, moves the path whole and only that anchor of the
/// other path, in one undo step, as a drag of the anchor does. With Transform Pattern Tiles on,
/// the tiles of the path selected whole move with it. Alt pressed during the drag copies the
/// selected objects instead.
#[test]
fn a_drag_from_a_fill_moves_only_the_selected_anchors_of_partly_selected_paths() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let filled = patterned_square(&mut s);
    let other = square(&mut s, 300.0, 100.0);
    let v = ViewInfo { smart_guides: false, snap_to_point: false, corner_widgets: false, ..ViewInfo::default() };
    set_pref(&mut s, "transformPatternTiles", json!(true));
    let xs = |s: &Session| -> Vec<f64> {
        s.doc().unwrap().doc.node(other).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p.x).collect()
    };
    let before = xs(&s);
    for tool in ["directSelection", "groupSelection"] {
        s.select_tool(tool, v).unwrap();
        s.execute("select.set", &json!({"ids": [filled.0]})).unwrap();
        s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        gesture(&mut s, v, &[(Down, 125.0, 125.0), (Drag, 130.0, 125.0), (Drag, 135.0, 125.0), (Up, 135.0, 125.0)]);
        assert_eq!(top_left(&s, filled), (110.0, 100.0), "{tool}: the square moves whole");
        let mut moved = before.clone();
        moved[0] += 10.0;
        assert_eq!(xs(&s), moved, "{tool}: the selected anchor moves alone");
        assert_eq!(s.journal.last().unwrap().0, "path.moveAnchors", "{tool}");
        assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Move"), "{tool}");
        assert_eq!(pattern_tiles(&s, filled), [1.0, 0.0, 0.0, 1.0, 10.0, 0.0], "{tool}: the tiles move with the square");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((top_left(&s, filled), xs(&s)), ((100.0, 100.0), before.clone()), "{tool}: one undo step");
        // Alt pressed during the drag copies the selected objects and leaves the originals.
        let count = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len());
        let objects = count(&s);
        s.execute("select.set", &json!({"ids": [filled.0]})).unwrap();
        s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
        let alt = vectorcraft_tools::Mods { alt: true, ..vectorcraft_tools::Mods::default() };
        s.pointer(&PointerEvent::new(Down, 125.0, 125.0), v).unwrap();
        s.pointer(&PointerEvent::new(Drag, 130.0, 125.0), v).unwrap();
        s.pointer(&PointerEvent::new(Drag, 135.0, 125.0).with_mods(alt), v).unwrap();
        s.pointer(&PointerEvent::new(Up, 135.0, 125.0).with_mods(alt), v).unwrap();
        assert_eq!((top_left(&s, filled), xs(&s), count(&s)), ((100.0, 100.0), before.clone(), objects + 2), "{tool}: copied");
        assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Copy"), "{tool}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(count(&s), objects, "{tool}");
    }
}

/// A path selected whole inside a selected group moves once, with the group, when the selection
/// also holds a direct-selected anchor: a completed Group Selection click adds the group, then
/// a drag and an arrow key move both by 10 pt. A leaf drag before that click keeps its sibling still.
#[test]
fn a_path_in_a_selected_group_moves_once_with_selected_anchors() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let (a, b) = (square(&mut s, 100.0, 100.0), square(&mut s, 160.0, 100.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let other = square(&mut s, 300.0, 100.0);
    let v = ViewInfo { smart_guides: false, snap_to_point: false, corner_widgets: false, ..ViewInfo::default() };
    let first_x = |s: &Session| s.doc().unwrap().doc.node(other).unwrap().path_data().unwrap().subpaths[0].anchors[0].p.x;
    s.select_tool("groupSelection", v).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    gesture(&mut s, v, &[(Down, 125.0, 125.0), (Drag, 130.0, 125.0), (Drag, 135.0, 125.0), (Up, 135.0, 125.0)]);
    assert!(!s.doc().unwrap().selection.contains(g), "the leaf drag keeps its selection");
    assert_eq!((top_left(&s, a), top_left(&s, b), first_x(&s)), ((110.0, 100.0), (160.0, 100.0), 310.0), "the leaf and selected anchor move");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    gesture(&mut s, v, &[(Down, 125.0, 125.0), (Up, 125.0, 125.0)]);
    assert!(s.doc().unwrap().selection.contains(g), "the completed click added the group");
    gesture(&mut s, v, &[(Down, 125.0, 125.0), (Drag, 130.0, 125.0), (Drag, 135.0, 125.0), (Up, 135.0, 125.0)]);
    assert_eq!((top_left(&s, a), top_left(&s, b), first_x(&s)), ((110.0, 100.0), (170.0, 100.0), 310.0), "the drag");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g.0, a.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("object.nudge", &json!({"dx": 1, "dy": 0, "big": true})).unwrap();
    assert_eq!((top_left(&s, a), top_left(&s, b), first_x(&s)), ((110.0, 100.0), (170.0, 100.0), 310.0), "the arrow key");
}

/// Transform Again after a Direct Selection drag from a fill with an anchor of another path
/// selected moves the path selected whole and only that anchor again, by the same distance. A
/// drag back to where it began leaves that move to repeat, and `path.moveAnchors` run as a
/// command is repeated too.
#[test]
fn transform_again_repeats_a_drag_from_a_fill_with_anchors_selected() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let filled = square(&mut s, 100.0, 100.0);
    let other = square(&mut s, 300.0, 100.0);
    let v = ViewInfo { smart_guides: false, snap_to_point: false, corner_widgets: false, ..ViewInfo::default() };
    let xs = |s: &Session| -> Vec<f64> {
        s.doc().unwrap().doc.node(other).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p.x).collect()
    };
    let mut moved = xs(&s);
    s.select_tool("directSelection", v).unwrap();
    s.execute("select.set", &json!({"ids": [filled.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    gesture(&mut s, v, &[(Down, 125.0, 125.0), (Drag, 130.0, 125.0), (Drag, 135.0, 125.0), (Up, 135.0, 125.0)]);
    s.execute("object.transformAgain", &json!({})).unwrap();
    moved[0] += 20.0;
    assert_eq!((top_left(&s, filled), xs(&s)), ((120.0, 100.0), moved.clone()));
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Transform Again"));
    // A drag that ends where it began leaves the move to repeat.
    gesture(&mut s, v, &[(Down, 145.0, 125.0), (Drag, 155.0, 125.0), (Drag, 145.0, 125.0), (Up, 145.0, 125.0)]);
    s.execute("object.transformAgain", &json!({})).unwrap();
    moved[0] += 10.0;
    assert_eq!((top_left(&s, filled), xs(&s)), ((130.0, 100.0), moved), "after a drag back to its start");
    // The command, as an action plays it back, is repeated the same way.
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 5})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_eq!(top_left(&s, filled), (130.0, 110.0), "path.moveAnchors");
}

/// General › Select Same Tint % (#394): off, Select › Same › Fill Color takes every tint of the
/// swatch; on, only the same tint.
#[test]
fn select_same_tint_percent() {
    let mut s = new_doc();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    // Before the others: new art takes the last fill applied.
    square(&mut s, 300.0, 10.0);
    let ids: Vec<NodeId> = [(10.0, 40), (100.0, 40), (200.0, 80)]
        .into_iter()
        .map(|(x, tint)| {
            let id = square(&mut s, x, 10.0);
            s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Ink", "tint": tint})).unwrap();
            id
        })
        .collect();
    let same = |s: &mut Session| {
        s.execute("select.set", &json!({"ids": [ids[0].0]})).unwrap();
        s.execute("select.same.fillColor", &json!({})).unwrap();
        s.doc().unwrap().selection.objects.len()
    };
    assert_eq!(same(&mut s), 3, "every tint of Ink");
    set_pref(&mut s, "selectSameTintPercent", json!(true));
    assert_eq!(same(&mut s), 2, "only Ink 40%");
}

fn style_at(s: &Session, id: NodeId, byte: usize) -> vectorcraft_doc::CharStyle {
    let Some(vectorcraft_doc::NodeKind::Text(t)) = s.doc().unwrap().doc.node(id).map(|n| &n.kind) else { panic!("not text") };
    let mut at = 0;
    for r in &t.runs {
        if byte < at + r.text.len() {
            return r.style.clone();
        }
        at += r.text.len();
    }
    panic!("byte {byte} past the text")
}

/// Type › Size/Leading, Tracking and Baseline Shift (#394): the increments `type.step` and the
/// font size shortcuts step by, on selected type objects and on the Type tool's selected text
/// (Alt+arrows; Cmd/Ctrl too: five steps).
#[test]
fn type_increments_step_the_type() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    use vectorcraft_tools::{Mods, ToolKey};
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Hello world", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("type.size.increase", &json!({})).unwrap();
    assert_eq!(style_at(&s, id, 0).size, 22.0, "Size/Leading is 2 pt");
    set_pref(&mut s, "typeSizeIncrement", json!(3));
    s.execute("type.size.decrease", &json!({})).unwrap();
    assert_eq!(style_at(&s, id, 0).size, 19.0);
    s.execute("type.step", &json!({"attribute": "leading"})).unwrap();
    assert!((style_at(&s, id, 0).leading.unwrap() - (19.0 * 1.2 + 3.0)).abs() < 1e-9, "from Auto");
    set_pref(&mut s, "baselineShiftIncrement", json!(1.5));
    s.execute("type.step", &json!({"attribute": "baselineShift", "by": -2})).unwrap();
    assert_eq!(style_at(&s, id, 10).baseline_shift, -3.0);
    // The Type tool: Alt+→ tracks the selected text by Tracking (20/1000 em), Cmd-Alt five times.
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    gesture(&mut s, v, &[(Down, 102.0, 95.0), (Up, 102.0, 95.0)]);
    assert_eq!(s.tool_options()["editing"], json!(id.0), "editing the text");
    let alt = Mods { alt: true, ..Mods::default() };
    let select = |s: &mut Session, a: usize, b: usize| s.set_tool_option("select", &json!({"start": a, "end": b}));
    select(&mut s, 0, 5);
    s.tool_key(ToolKey::Right, alt, v).unwrap();
    assert_eq!((style_at(&s, id, 0).tracking, style_at(&s, id, 6).tracking), (20.0, 0.0));
    s.tool_key(ToolKey::Left, Mods { cmd: true, ..alt }, v).unwrap();
    assert_eq!(style_at(&s, id, 4).tracking, -80.0);
    // At a caret: Alt+← kerns the character before it, Alt+↓ opens up the paragraph's leading.
    select(&mut s, 3, 3);
    s.tool_key(ToolKey::Left, alt, v).unwrap();
    assert_eq!((style_at(&s, id, 2).kerning, style_at(&s, id, 3).kerning), (Some(-20.0), None));
    let leading = style_at(&s, id, 0).leading.unwrap();
    s.tool_key(ToolKey::Down, alt, v).unwrap();
    assert_eq!(style_at(&s, id, 8).leading, Some(leading + 3.0));
    // Alt+Shift+↑ raises the selected text's baseline.
    select(&mut s, 6, 11);
    s.tool_key(ToolKey::Up, Mods { shift: true, ..alt }, v).unwrap();
    assert_eq!((style_at(&s, id, 0).baseline_shift, style_at(&s, id, 6).baseline_shift), (-3.0, -1.5));
    // The font size shortcut steps the selected text while the tool edits.
    s.execute("type.size.increase", &json!({})).unwrap();
    assert_eq!((style_at(&s, id, 0).size, style_at(&s, id, 6).size), (19.0, 22.0));
    // The type objects given in `ids` step in full while the tool edits.
    s.execute("type.step", &json!({"attribute": "size", "ids": [id.0]})).unwrap();
    assert_eq!((style_at(&s, id, 0).size, style_at(&s, id, 6).size), (22.0, 25.0));
}

/// Auto leading steps from the leading its paragraph's Justification › Auto Leading sets, which
/// is what the layout shows; a run spanning paragraphs with different Auto Leading is split.
/// Fill with Placeholder Text counts lines at that leading too.
#[test]
fn auto_leading_steps_and_fills_from_the_paragraph_auto_leading() {
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "One\nTwo", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("text.setFormat", &json!({"ids": [id.0], "autoLeading": 200, "start": 5, "end": 5})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("type.step", &json!({"attribute": "leading"})).unwrap();
    let lead = |s: &Session, byte| style_at(s, id, byte).leading.unwrap();
    assert!((lead(&s, 0) - (20.0 * 1.2 + 2.0)).abs() < 1e-9, "default Auto Leading 120%");
    assert!((lead(&s, 3) - (20.0 * 1.2 + 2.0)).abs() < 1e-9, "the line break is the first paragraph's");
    assert!((lead(&s, 5) - (20.0 * 2.0 + 2.0)).abs() < 1e-9, "Auto Leading 200%");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((style_at(&s, id, 0).leading, style_at(&s, id, 5).leading), (None, None), "one undo step");

    let area = |s: &mut Session, x: f64| {
        let r = s.execute("text.create", &json!({"x": x, "y": 10, "text": "x", "size": 10, "area": {"width": 100, "height": 200}})).unwrap();
        NodeId(r["id"].as_u64().unwrap())
    };
    let (normal, airy) = (area(&mut s, 10.0), area(&mut s, 200.0));
    s.execute("text.setFormat", &json!({"ids": [airy.0], "autoLeading": 240})).unwrap();
    s.execute("type.fillPlaceholder", &json!({"ids": [normal.0, airy.0]})).unwrap();
    let len = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).map(|n| &n.kind) {
        Some(vectorcraft_doc::NodeKind::Text(t)) => t.plain_text().len(),
        _ => panic!("not text"),
    };
    let (n, a) = (len(&s, normal), len(&s, airy));
    assert!(a * 3 < n * 2 && a * 3 > n, "half as many lines at twice the leading: {a} vs {n}");
}

/// Cmd/Ctrl+Alt+Shift+. and , step the font size by five times the Size/Leading increment, on
/// the selected type objects and on the Type tool's selected text.
#[test]
fn font_size_steps_by_five_increments() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Hello world", "size": 12})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(find_command("type.size.increaseByFive").unwrap().shortcut, Some("Cmd+Alt+Shift+."));
    assert_eq!(find_command("type.size.decreaseByFive").unwrap().shortcut, Some("Cmd+Alt+Shift+,"));
    s.execute("type.size.increaseByFive", &json!({})).unwrap();
    assert_eq!(style_at(&s, id, 0).size, 22.0, "five steps of the 2 pt Size/Leading increment");
    s.execute("type.size.decreaseByFive", &json!({})).unwrap();
    assert_eq!(style_at(&s, id, 0).size, 12.0);
    set_pref(&mut s, "typeSizeIncrement", json!(3));
    s.execute("type.size.increaseByFive", &json!({})).unwrap();
    assert_eq!(style_at(&s, id, 10).size, 27.0, "the step follows the preference");
    // While the Type tool edits, only its selected text steps.
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    gesture(&mut s, v, &[(Down, 102.0, 95.0), (Up, 102.0, 95.0)]);
    assert_eq!(s.tool_options()["editing"], json!(id.0), "editing the text");
    s.set_tool_option("select", &json!({"start": 6, "end": 11}));
    s.execute("type.size.decreaseByFive", &json!({})).unwrap();
    assert_eq!((style_at(&s, id, 0).size, style_at(&s, id, 6).size), (27.0, 12.0));
}

/// Cmd/Ctrl+Alt+Q resets tracking to 0 and kerning to Auto (0 in the Character panel) in every
/// selected type object and in the Type tool's selected text. At a caret it resets only the
/// kerning of the character before it. It is one undo step. Type objects given in `ids` are reset
/// in full while the Type tool edits, and the typing in progress ends first.
#[test]
fn reset_tracking_sets_tracking_and_kerning_to_zero() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Hello world", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let spaced = |s: &mut Session| s.execute("text.setRangeStyle", &json!({"id": id.0, "tracking": 200, "kerning": -40})).unwrap();
    let spacing = |s: &Session, byte| {
        let st = style_at(s, id, byte);
        (st.tracking, st.kerning)
    };
    spaced(&mut s);
    let other = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": "Other", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("text.setRangeStyle", &json!({"id": other.0, "tracking": 200})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(find_command("type.resetTracking").unwrap().shortcut, Some("Cmd+Alt+Q"));
    assert_eq!(s.execute("type.resetTracking", &json!({})).unwrap()["ids"], json!([id.0]));
    assert_eq!((spacing(&s, 0), spacing(&s, 10)), ((0.0, None), (0.0, None)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(spacing(&s, 0), (200.0, Some(-40.0)), "one undo step");
    // With the Type tool, it resets only the selected text.
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    gesture(&mut s, v, &[(Down, 102.0, 95.0), (Up, 102.0, 95.0)]);
    assert_eq!(s.tool_options()["editing"], json!(id.0), "editing the text");
    s.set_tool_option("select", &json!({"start": 0, "end": 5}));
    s.execute("type.resetTracking", &json!({})).unwrap();
    assert_eq!((spacing(&s, 4), spacing(&s, 6)), ((0.0, None), (200.0, Some(-40.0))));
    // At a caret it resets only the kerning of the character before it, and the tracking does not change.
    s.set_tool_option("select", &json!({"start": 8, "end": 8}));
    s.execute("type.resetTracking", &json!({})).unwrap();
    assert_eq!((spacing(&s, 6), spacing(&s, 7), spacing(&s, 8)), ((200.0, Some(-40.0)), (200.0, None), (200.0, Some(-40.0))));
    // While the Type tool edits, the type objects in `ids` are reset in full.
    s.execute("type.resetTracking", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((spacing(&s, 6), spacing(&s, 10)), ((0.0, None), (0.0, None)));
    // Typing in progress ends first, so the reset of another object stays when typing goes on.
    s.tool_text("!", v).unwrap();
    s.execute("type.resetTracking", &json!({"ids": [other.0]})).unwrap();
    s.tool_text("?", v).unwrap();
    assert_eq!(style_at(&s, other, 0).tracking, 0.0, "the reset stays");
}

/// Cmd/Ctrl+Shift+X resets the horizontal scale to 100% in every selected type object and in the
/// Type tool's selected text, as one undo step, and leaves the vertical scale as it is. At a caret
/// it leaves the text as it is. On a stretched object the scale the Character panel shows, which includes the
/// object's own stretch, goes to 100%. Type objects given in `ids` are reset in full while the
/// Type tool edits.
#[test]
fn reset_horizontal_scale_sets_it_to_100_percent() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Hello world", "size": 20})).unwrap()["id"].as_u64().unwrap());
    let scales = |s: &Session, byte| {
        let st = style_at(s, id, byte);
        (st.h_scale, st.v_scale)
    };
    s.execute("text.setRangeStyle", &json!({"id": id.0, "hScale": 150, "vScale": 80})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(find_command("type.resetHorizontalScale").unwrap().shortcut, Some("Cmd+Shift+X"));
    assert_eq!(s.execute("type.resetHorizontalScale", &json!({})).unwrap()["ids"], json!([id.0]));
    assert_eq!((scales(&s, 0), scales(&s, 10)), ((100.0, 80.0), (100.0, 80.0)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(scales(&s, 0), (150.0, 80.0), "one undo step");
    // A type object stretched to twice its width shows 200% and keeps half of it stored.
    let wide = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": "Wide", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [wide.0]})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    s.execute("type.resetHorizontalScale", &json!({})).unwrap();
    assert_eq!(style_at(&s, wide, 0).h_scale, 50.0);
    // With the Type tool, it resets only the selected text.
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    gesture(&mut s, v, &[(Down, 102.0, 95.0), (Up, 102.0, 95.0)]);
    assert_eq!(s.tool_options()["editing"], json!(id.0), "editing the text");
    s.set_tool_option("select", &json!({"start": 0, "end": 5}));
    s.execute("type.resetHorizontalScale", &json!({})).unwrap();
    assert_eq!((scales(&s, 4), scales(&s, 6)), ((100.0, 80.0), (150.0, 80.0)));
    // At a caret it leaves the text as it is.
    s.set_tool_option("select", &json!({"start": 8, "end": 8}));
    assert_eq!(s.execute("type.resetHorizontalScale", &json!({})).unwrap()["ids"], json!([]));
    assert_eq!((scales(&s, 7), scales(&s, 8)), ((150.0, 80.0), (150.0, 80.0)));
    // While the Type tool edits, the type objects in `ids` are reset in full.
    s.execute("type.resetHorizontalScale", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((scales(&s, 6), scales(&s, 10)), ((100.0, 80.0), (100.0, 80.0)));
}

/// Type › Fill New Type Objects With Placeholder Text (#394, on by default): type the Type tool
/// places starts with placeholder text, selected, so typing replaces it; off, it starts empty.
#[test]
fn new_type_starts_with_placeholder_text() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let v = ViewInfo::default();
    let mut s = new_doc();
    s.select_tool("type", v).unwrap();
    let text = |s: &Session| {
        let st = s.doc().unwrap();
        match &st.doc.node(st.selection.objects[0]).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        }
    };
    gesture(&mut s, v, &[(Down, 50.0, 50.0), (Up, 50.0, 50.0)]);
    let placeholder = text(&s);
    assert!(placeholder.len() > 10, "{placeholder}");
    assert_eq!((s.tool_options()["start"].clone(), s.tool_options()["end"].clone()), (json!(0), json!(placeholder.len())), "selected");
    s.tool_text("Hi", v).unwrap();
    assert_eq!(text(&s), "Hi");
    // Area type is filled to its frame.
    gesture(&mut s, v, &[(Down, 100.0, 150.0), (Drag, 300.0, 300.0), (Up, 300.0, 300.0)]);
    assert!(text(&s).len() > placeholder.len());
    set_pref(&mut s, "placeholderText", json!(false));
    // The first click ends editing the area type (#2871); the second places point type.
    for _ in 0..2 {
        gesture(&mut s, v, &[(Down, 50.0, 350.0), (Up, 50.0, 350.0)]);
    }
    assert_eq!(text(&s), "");
}

/// Type › Enable Missing Glyph Protection (#394, on by default): characters a new font has no
/// glyph for keep the font that has one; off, they take the new font.
#[test]
fn missing_glyph_protection_keeps_glyphs_a_new_font_lacks() {
    let (from, to, c) = ("Source Sans 3", "JetBrains Mono", '\u{180}');
    let db = vectorcraft_text::FontDb::global();
    let covers = |f: &str| db.face(f, "Regular").is_some_and(|face| face.covers(c));
    if !covers(from) || covers(to) {
        return; // Installed fonts of these names cover other characters.
    }
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "a\u{180}c", "font": from})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let fonts = |s: &Session| [0, 1, 3].map(|b| style_at(s, id, b).font_family);
    s.execute("text.setStyle", &json!({"font": to})).unwrap();
    assert_eq!(fonts(&s), [to, from, to], "the character keeps its font");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 1, "end": 4, "font": to})).unwrap();
    assert_eq!(fonts(&s), [from, from, to]);
    s.execute("edit.undo", &json!({})).unwrap();
    set_pref(&mut s, "missingGlyphProtection", json!(false));
    s.execute("text.setStyle", &json!({"font": to})).unwrap();
    assert_eq!(fonts(&s), [to, to, to]);
}

/// Missing Glyph Protection checks the characters drawn: in All Caps and Small Caps, a letter takes
/// a new font that has its capital, and keeps its font when the new one has only the letter as typed.
#[test]
fn missing_glyph_protection_checks_the_capitals_drawn() {
    const FROM: &str = "Source Sans 3";
    const TO: &str = "Cased Protection Test";
    let outline = craft_geom::Shape::to_path(&craft_geom::Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let glyphs = ['H', 'x'].map(|ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 });
    let info = vectorcraft_text::FileFontInfo { family: TO.into(), style: "Regular".into(), ..Default::default() };
    vectorcraft_text::FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
    for (case, fonts) in [(None, [FROM, TO]), (Some("allCaps"), [TO, FROM]), (Some("smallCaps"), [TO, FROM])] {
        let mut s = new_doc();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "hx", "font": FROM})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        if let Some(case) = case {
            s.execute("text.setFormat", &json!({case: true})).unwrap();
        }
        s.execute("text.setStyle", &json!({"font": TO})).unwrap();
        assert_eq!([0, 1].map(|b| style_at(&s, id, b).font_family), fonts, "{case:?}");
    }
    // A change of font and case keeps the old font only where it has the characters drawn after it:
    // with All Caps off, "h" is in neither the old font nor the new one.
    let one = |family: &str, ch| {
        let info = vectorcraft_text::FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
        let glyph = vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 };
        vectorcraft_text::FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &[glyph]).unwrap());
    };
    one("Cased Protection Capital", 'H');
    one("Cased Protection Other", 'z');
    let mut s = new_doc();
    let made = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "h", "font": "Cased Protection Capital"})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    s.execute("text.setFormat", &json!({"ids": [id.0], "allCaps": true})).unwrap();
    let change = json!({"id": id.0, "start": 0, "end": 1, "font": "Cased Protection Other", "allCaps": false});
    s.execute("text.setRangeStyle", &change).unwrap();
    assert_eq!(style_at(&s, id, 0).font_family, "Cased Protection Other");
}

/// Missing Glyph Protection keeps a letter and its mark in one font, as layout draws them: both keep
/// the old font when the new one has the letter but not the mark, in the case they are drawn in.
#[test]
fn missing_glyph_protection_keeps_a_letter_and_its_mark_together() {
    let outline = craft_geom::Shape::to_path(&craft_geom::Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let add = |family: &str, chars: &[char]| {
        let info = vectorcraft_text::FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
        let glyphs: Vec<_> = chars.iter().map(|&ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 }).collect();
        vectorcraft_text::FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
    };
    const OLD: &str = "Cluster Protection Old";
    const NEW: &str = "Cluster Protection New";
    // U+0345 is drawn as the capital iota U+0399 in Small Caps.
    add(OLD, &[' ', 'e', '\u{301}', 'H', '\u{399}', 'x']);
    add(NEW, &['e', 'H', 'x']);
    for (text, small_caps) in [("e\u{301}x", false), ("h\u{345}", true)] {
        let mut s = new_doc();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": text, "font": OLD})).unwrap()["id"].as_u64().unwrap());
        s.execute("text.setFormat", &json!({"ids": [id.0], "smallCaps": small_caps})).unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": text.len(), "font": NEW})).unwrap();
        assert_eq!([0, 1].map(|b| style_at(&s, id, b).font_family), [OLD, OLD], "{text:?}");
        if text.ends_with('x') {
            assert_eq!(style_at(&s, id, 3).font_family, NEW);
        }
    }
    // A mark on a space is kept with it. When the old font lacks the mark, the letter keeps it alone.
    for (text, fonts) in [(" \u{301}", [OLD, OLD]), ("\u{399}\u{300}", [OLD, NEW])] {
        let mut s = new_doc();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": text, "font": OLD})).unwrap()["id"].as_u64().unwrap());
        s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": text.len(), "font": NEW})).unwrap();
        let mark = text.len() - '\u{300}'.len_utf8();
        assert_eq!([0, mark].map(|b| style_at(&s, id, b).font_family), fonts, "{text:?}");
    }
}

/// A character that keeps its font through Missing Glyph Protection keeps that font's Variable
/// Font settings too; the characters that take the new font lose them.
#[test]
fn missing_glyph_protection_keeps_the_variable_font_settings_of_the_font_kept() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY as FROM, two_axis_font};
    let (to, c) = ("JetBrains Mono", '\u{180}');
    let db = vectorcraft_text::FontDb::global();
    db.add_font(two_axis_font().unwrap());
    assert!(db.face(FROM, "Regular").unwrap().covers(c) && !db.face(to, "Regular").unwrap().covers(c), "only the font kept has the character");
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "a\u{180}c", "font": FROM})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("text.setFormat", &json!({"fontAxes": {"wght": 650}})).unwrap();
    let fonts = |s: &Session| [0, 1, 3].map(|b| style_at(s, id, b)).map(|st| (st.font_family, st.font_axes.get("wght").copied()));
    let (kept, moved) = ((FROM.to_string(), Some(650.0)), (to.to_string(), None));
    for change in [json!({"font": to}), json!({"id": id.0, "start": 0, "end": 4, "font": to})] {
        let cmd = if change.get("id").is_some() { "text.setRangeStyle" } else { "text.setStyle" };
        s.execute(cmd, &change).unwrap();
        assert_eq!(fonts(&s), [moved.clone(), kept.clone(), moved.clone()], "{cmd}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A character that keeps its font through Missing Glyph Protection keeps the version of it the
/// type names.
#[test]
fn missing_glyph_protection_keeps_the_version_of_the_font_kept() {
    use vectorcraft_text::test_fonts::{TWIN_FAMILY as FROM, TWIN_VERSIONS, twin_font};
    let (to, c) = ("JetBrains Mono", '\u{180}');
    let db = vectorcraft_text::FontDb::global();
    db.add_font(twin_font(false).unwrap());
    let older = db.face_version(FROM, "Regular", Some(TWIN_VERSIONS[0])).unwrap();
    assert_eq!(older.version, TWIN_VERSIONS[0]);
    assert!(older.covers(c) && !db.face(to, "Regular").unwrap().covers(c), "only the font kept has the character");
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "a\u{180}c", "font": FROM})).unwrap()["id"].as_u64().unwrap());
    if let Some(NodeKind::Text(t)) = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).map(|n| &mut n.kind) {
        t.runs[0].style.font_version = Some(TWIN_VERSIONS[0].into());
    }
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("text.setStyle", &json!({"font": to})).unwrap();
    let versions = [0, 1, 3].map(|b| (style_at(&s, id, b).font_family, style_at(&s, id, b).font_version));
    let (kept, moved) = ((FROM.to_string(), Some(TWIN_VERSIONS[0].to_string())), (to.to_string(), None));
    assert_eq!(versions, [moved.clone(), kept, moved]);
}

/// The font warning of `text.setStyle` and `text.setRangeStyle` names only the fonts the command
/// set: a character that keeps an unavailable font through Missing Glyph Protection isn't reported.
#[test]
fn missing_glyph_protection_leaves_the_font_kept_out_of_the_warning() {
    let (from, to, c) = ("No Such Font Family", "JetBrains Mono", '\u{180}');
    let db = vectorcraft_text::FontDb::global();
    // The unavailable family is drawn in the fallback font, which has the character; the new font is installed and lacks it.
    assert!(db.resolve(to, "Regular").is_some_and(|(_, m)| m == vectorcraft_text::FontMatch::Exact), "{to} is bundled");
    assert!(db.face(from, "Regular").unwrap().covers(c) && !db.face(to, "Regular").unwrap().covers(c), "only the font kept has the character");
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "a\u{180}c", "font": from})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    for change in [json!({"font": to}), json!({"id": id.0, "start": 0, "end": 4, "font": to})] {
        let cmd = if change.get("id").is_some() { "text.setRangeStyle" } else { "text.setStyle" };
        let out = s.execute(cmd, &change).unwrap();
        assert_eq!(style_at(&s, id, 1).font_family, from, "{cmd}: the character keeps its font");
        assert_eq!(out.get("warning"), None, "{cmd}: {out}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

// ---------- #394, fourth batch ----------

/// Type › Type Object Selection by Path Only (#394): on, a click among point type's glyphs no
/// longer selects it with the Selection tool, a click on its baseline does; off (the default),
/// anywhere in its bounds selects it.
#[test]
fn type_selection_by_path_only_picks_type_on_its_baseline() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = new_doc();
    let id = NodeId(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Hello world", "size": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let b = s.doc().unwrap().doc.node(id).and_then(|n| n.geometric_bounds()).unwrap();
    assert!(b.y0 < 95.0 && b.x1 > 130.0, "the glyphs rise above the baseline at y = 100: {b:?}");
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let click = |s: &mut Session, x: f64, y: f64| {
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, x, y), ViewInfo::default()).unwrap();
        }
        s.doc().unwrap().selection.objects.clone()
    };
    // Clear of the bounding box's handles: 15 px in from the left, halfway up the glyphs.
    let (x, glyphs) = (b.x0 + 15.0, (b.y0 + 100.0) / 2.0);
    assert_eq!(click(&mut s, x, glyphs), vec![id], "off: a click among the glyphs selects the type");
    assert!(click(&mut s, x, 300.0).is_empty(), "empty canvas deselects");
    set_pref(&mut s, "typeSelectionByPathOnly", json!(true));
    assert!(click(&mut s, x, glyphs).is_empty(), "on: a click among the glyphs selects nothing");
    assert_eq!(click(&mut s, x, 101.0), vec![id], "on: a click on the baseline selects it");
    assert!(click(&mut s, x, 300.0).is_empty());
    set_pref(&mut s, "typeSelectionByPathOnly", json!(false));
    assert_eq!(click(&mut s, x, glyphs), vec![id], "off again: the glyphs select it");
}

/// Type Object Selection by Path Only (#394) with real layout: every line's baseline picks point
/// type, between the lines nothing does; the Type tool still edits type clicked among its
/// characters, and the Eyedropper still samples it there.
#[test]
fn type_selection_by_path_only_takes_every_line_and_spares_the_type_tool_and_eyedropper() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let v = ViewInfo::default();
    let mut s = new_doc();
    let created = s
        .execute(
            "text.create",
            &json!({"x": 100, "y": 100, "text": "Hello
world", "size": 20}),
        )
        .unwrap();
    let src = NodeId(created["id"].as_u64().unwrap());
    s.execute("text.setStyle", &json!({"fill": "#00ff00"})).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(src).unwrap().kind else { panic!("not type") };
    let [(a, _), (b, _)] = t.cached_baselines[..] else { panic!("two baselines: {:?}", t.cached_baselines) };
    let (first, second) = (t.xf * a, t.xf * b);
    assert!(first.y == 100.0 && second.y > 115.0, "{first:?} {second:?}");
    let click = |s: &mut Session, tool: &str, x: f64, y: f64| {
        s.select_tool(tool, v).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, x, y), v).unwrap();
        }
        s.doc().unwrap().selection.objects.clone()
    };
    set_pref(&mut s, "typeSelectionByPathOnly", json!(true));
    let x = first.x + 15.0;
    assert!(click(&mut s, "selection", x, 300.0).is_empty());
    assert_eq!(click(&mut s, "selection", x, second.y + 1.0), vec![src], "the second line's baseline");
    assert!(click(&mut s, "selection", x, (first.y + second.y) / 2.0).is_empty(), "between the lines");
    // The Type tool: a click among the glyphs puts the caret in that type, it adds none.
    assert_eq!(click(&mut s, "type", x, first.y - 7.0), vec![src]);
    assert!(s.tool_wants_text(), "editing");
    let texts =
        |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count());
    assert_eq!(texts(&s), 1, "no new type");
    // The Eyedropper: a click among the glyphs samples the type into the selected type.
    s.select_tool("selection", v).unwrap();
    let dst = NodeId(s.execute("text.create", &json!({"x": 100, "y": 300, "text": "Target"})).unwrap()["id"].as_u64().unwrap());
    click(&mut s, "eyedropper", x, first.y - 7.0);
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(dst).unwrap().kind else { panic!("not type") };
    assert_eq!((t.first_style().size, t.first_style().fill.color().map(|c| c.to_hex())), (20.0, Some("#00ff00".into())));
}

/// Preferences › Type › Show Font Names in English (#394): stored and read by the font menus.
#[test]
fn show_font_names_in_english_preference_is_stored() {
    let mut s = Session::new();
    assert!(s.prefs.font_names_in_english, "on by default");
    set_pref(&mut s, "fontNamesInEnglish", json!(false));
    assert!(!s.prefs.font_names_in_english);
    set_pref(&mut s, "fontNamesInEnglish", json!(true));
    assert!(s.prefs.font_names_in_english);
}

/// Preferences › Devices › Enable Touch Workspace (#394): stored and restored through `prefs.set`.
#[test]
fn touch_workspace_preference_is_stored() {
    let mut s = Session::new();
    assert!(s.prefs.touch_workspace, "on by default");
    set_pref(&mut s, "touchWorkspace", json!(false));
    assert!(!s.prefs.touch_workspace);
    set_pref(&mut s, "touchWorkspace", json!(true));
    assert!(s.prefs.touch_workspace);
}

/// Preferences › Type › Highlight Alternate Glyphs (#394): off by default so OpenType
/// substitutions are not pink on every canvas until the user turns the preference on.
#[test]
fn highlight_alternate_glyphs_preference_is_off_by_default() {
    let mut s = Session::new();
    assert!(!s.prefs.highlight_alternate_glyphs, "off by default");
    set_pref(&mut s, "highlightAlternateGlyphs", json!(true));
    assert!(s.prefs.highlight_alternate_glyphs);
    set_pref(&mut s, "highlightAlternateGlyphs", json!(false));
    assert!(!s.prefs.highlight_alternate_glyphs);
}

/// Preferences › Type › Show Character Alternates: on by default, listed in the Type category,
/// saved with the other preferences, and a value that is not true or false is refused.
#[test]
fn show_character_alternates_preference_is_on_by_default_and_saved() {
    let mut s = Session::new();
    assert!(s.prefs.show_character_alternates, "on by default");
    let spec = crate::cmd::prefscmds::PREF_SPECS.iter().find(|p| p.key == "showCharacterAlternates").expect("listed");
    assert_eq!((spec.category, spec.label), ("Type", "Show Character Alternates"));
    assert_eq!(s.execute("prefs.get", &json!({"key": "showCharacterAlternates"})).unwrap(), json!(true));
    set_pref(&mut s, "showCharacterAlternates", json!(false));
    assert!(!s.prefs.show_character_alternates);
    assert!(s.execute("prefs.set", &json!({"key": "showCharacterAlternates", "value": "yes"})).is_err(), "not a boolean");
    assert!(!s.prefs.show_character_alternates, "a refused value changes nothing");
    let saved: Prefs = serde_json::from_value(serde_json::to_value(&s.prefs).unwrap()).unwrap();
    assert!(!saved.show_character_alternates);
    // Preferences saved before the key existed read it as on.
    let old: Prefs = serde_json::from_value(json!({"highlightAlternateGlyphs": true})).unwrap();
    assert!(old.show_character_alternates);
}

/// Preferences › Type › Highlight Substituted Fonts: on by default, listed in the Type category,
/// and saved with the other preferences.
/// <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/edit-text-without-replacing-missing-fonts.html>
#[test]
fn highlight_substituted_fonts_preference_is_on_by_default_and_saved() {
    let mut s = Session::new();
    assert!(s.prefs.highlight_substituted_fonts, "on by default");
    let spec = crate::cmd::prefscmds::PREF_SPECS.iter().find(|p| p.key == "highlightSubstitutedFonts").expect("listed");
    assert_eq!((spec.category, spec.label), ("Type", "Highlight Substituted Fonts"));
    assert_eq!(s.execute("prefs.get", &json!({"key": "highlightSubstitutedFonts"})).unwrap(), json!(true));
    set_pref(&mut s, "highlightSubstitutedFonts", json!(false));
    assert!(!s.prefs.highlight_substituted_fonts);
    let saved: Prefs = serde_json::from_value(serde_json::to_value(&s.prefs).unwrap()).unwrap();
    assert!(!saved.highlight_substituted_fonts);
    // Preferences saved before the key existed read it as on.
    let old: Prefs = serde_json::from_value(json!({"highlightAlternateGlyphs": true})).unwrap();
    assert!(old.highlight_substituted_fonts);
}

/// Preferences › Type › Invert Colors Under Selected Text: off by default and in preferences saved without it, listed in
/// the Type category, saved with the other preferences, and only ever a boolean.
#[test]
fn invert_text_selection_preference_is_off_by_default_and_saved() {
    let mut s = Session::new();
    assert!(!s.prefs.invert_text_selection, "off by default");
    let spec = crate::cmd::prefscmds::PREF_SPECS.iter().find(|p| p.key == "invertTextSelection").expect("listed");
    assert_eq!((spec.category, spec.label), ("Type", "Invert Colors Under Selected Text"));
    assert!(s.execute("prefs.set", &json!({"key": "invertTextSelection", "value": "yes"})).is_err());
    assert!(!s.prefs.invert_text_selection, "a refused value changes nothing");
    set_pref(&mut s, "invertTextSelection", json!(true));
    let saved: Prefs = serde_json::from_value(serde_json::to_value(&s.prefs).unwrap()).unwrap();
    assert!(saved.invert_text_selection);
    let old: Prefs = serde_json::from_value(json!({"highlightAlternateGlyphs": true})).unwrap();
    assert!(!old.invert_text_selection);
}

/// Turned on without a window that can invert colors, Invert Colors Under Selected Text is stored, and `prefs.set`,
/// `prefs.list` and `prefs.import` say that it is inactive. Turned off, or with such a window, nothing warns.
#[test]
fn inverted_text_selection_warns_without_a_window_that_can_invert() {
    let key = "invertTextSelection";
    for (value, can_invert) in [(true, false), (true, true), (false, false)] {
        let mut s = Session::new();
        s.can_invert_text_selection = can_invert;
        let warned = |reply: &Value| reply["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains(key)));
        let expected = value && !can_invert;
        let set = s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
        assert_eq!((&set[key], warned(&set)), (&json!(value), expected), "{set}");
        let list = s.execute("prefs.list", &json!({})).unwrap();
        let row = list.as_array().unwrap().iter().find(|row| row["key"] == key).unwrap();
        assert_eq!(warned(row), expected, "{row}");
        for imported_value in [json!(value), json!(value.to_string())] {
            s.prefs.invert_text_selection = !value;
            let file = json!({"format": PREFS_FORMAT, "version": 1, "prefs": {key: imported_value}}).to_string();
            let import = s.execute("prefs.import", &json!({"data": file})).unwrap();
            assert_eq!((&import["imported"], warned(&import)), (&json!(1), expected), "{import}");
            assert_eq!(s.prefs.invert_text_selection, value);
        }
    }
}

/// Preferences › Performance › Real-time Drawing and Editing (#394): off, the document isn't
/// previewed while dragging but the pending shape still shows as a canvas overlay until commit.
#[test]
fn real_time_drawing_off_skips_tool_previews_until_commit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    let paths = |s: &Session| {
        s.doc()
            .unwrap()
            .doc
            .layers
            .first()
            .and_then(|l| l.children())
            .map_or(0, |c| c.iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count())
    };
    let rev = s.doc().unwrap().revision;
    assert_eq!(paths(&s), 0);
    s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 150.0), v).unwrap();
    assert_eq!(s.doc().unwrap().revision, rev, "no preview steps");
    assert_eq!(paths(&s), 0, "the rectangle isn't in the document yet");
    assert!(s.overlays(v).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Path { .. })), "the deferred rectangle shows as an outline");
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 150.0), v).unwrap();
    assert!(s.doc().unwrap().revision > rev, "commit applies the shape");
    assert_eq!(paths(&s), 1);
    set_pref(&mut s, "realTimeDrawing", json!(true));
    let rev = s.doc().unwrap().revision;
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 120.0), v).unwrap();
    assert!(s.doc().unwrap().revision > rev, "on again: previews run while dragging");
}

/// #4646: with Real-time Drawing off, a ruler guide moved with the Selection tool still moves
/// while it is dragged (the guide is all the drag shows).
#[test]
fn real_time_drawing_off_still_shows_a_dragged_guide() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 200.0), v).unwrap();
    assert_eq!(s.doc().unwrap().doc.ruler_guides()[0].pos, 150.0, "the guide moves while dragged");
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 200.0), v).unwrap();
    assert_eq!(
        (s.doc().unwrap().doc.ruler_guides()[0].pos, s.doc().unwrap().history.undo.last().map(|e| e.label.as_str())),
        (150.0, Some("Move Guide"))
    );
}

/// With Real-time Drawing off, a 9-slice guide of the edited symbol moved with the Selection tool
/// still moves while it is dragged, and the release leaves one Symbol Options undo step.
#[test]
fn real_time_drawing_off_still_shows_a_dragged_nine_slice_guide() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box", "nineSlice": true})).unwrap();
    s.execute("symbol.edit", &json!({})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    let left = |s: &Session| s.doc().unwrap().doc.symbol_nine_slice("Box").unwrap().left;
    assert_eq!(left(&s), 0.25);
    let steps = s.doc().unwrap().history.undo.len();
    let drag = crate::tests::symbol_nine_slice::guide_drag(&mut s, v, craft_geom::Point::new(125.0, 150.0), craft_geom::Point::new(110.0, 150.0));
    assert!((left(&s) - 0.1).abs() < 1e-9, "the guide moves while dragged: {}", left(&s));
    s.apply_actions(drag.finish()).unwrap();
    let d = s.doc().unwrap();
    assert!((left(&s) - 0.1).abs() < 1e-9);
    assert_eq!((d.history.undo.len(), d.history.undo.last().map(|e| e.label.as_str())), (steps + 1, Some("Symbol Options")));
}

/// Real-time Drawing turned on mid-drag still applies the deferred preview on commit.
#[test]
fn real_time_drawing_turned_on_mid_drag_still_commits_deferred_preview() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    let paths = |s: &Session| {
        s.doc()
            .unwrap()
            .doc
            .layers
            .first()
            .and_then(|l| l.children())
            .map_or(0, |c| c.iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count())
    };
    s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 150.0), v).unwrap();
    assert_eq!(paths(&s), 0);
    set_pref(&mut s, "realTimeDrawing", json!(true));
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 150.0), v).unwrap();
    assert_eq!(paths(&s), 1, "the deferred rectangle is committed");
}

/// With Real-time Drawing off, Undo during a drag keeps the dragged move as its own step and takes
/// back only that: the rectangle drawn before stays, and Redo brings the move back.
#[test]
fn undo_during_a_deferred_drag_takes_back_only_the_drag() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    set_pref(&mut s, "realTimeDrawing", json!(false));
    let x = |s: &Session| s.doc().unwrap().doc.node(r).and_then(vectorcraft_doc::Node::geometric_bounds).map(|b| b.x0);
    let move_by = vectorcraft_tools::Action::Preview("object.move".into(), json!({"dx": 7, "dy": 0}));
    s.apply_actions(vec![vectorcraft_tools::Action::Begin("Move".into()), move_by]).unwrap();
    assert_eq!(x(&s), Some(10.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(x(&s), Some(10.0), "the rectangle stays");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(x(&s), Some(17.0), "Redo brings the move back");
}

/// Undo during a drag whose stored preview fails cancels the drag, as its release would, and then
/// takes back the step before it.
#[test]
fn undo_during_a_deferred_drag_that_fails_cancels_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    let bad = vectorcraft_tools::Action::Preview("no.such.command".into(), json!({}));
    s.apply_actions(vec![vectorcraft_tools::Action::Begin("Bad".into()), bad]).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.in_interaction());
    let d = s.doc().unwrap();
    assert_eq!(d.doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum::<usize>(), 0, "the rectangle is undone");
    assert!(d.history.undo.iter().all(|e| e.label != "Bad"));
}

/// Repeated overlay redraws with Real-time Drawing off reuse the cached deferred feedback.
#[test]
fn deferred_preview_overlays_are_cached_across_redraws() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 150.0), v).unwrap();
    let rev = s.doc().unwrap().revision;
    let count = |s: &mut Session| s.overlays(v).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { .. })).count();
    let first = count(&mut s);
    assert!(first > 0);
    assert_eq!(s.doc().unwrap().revision, rev);
    let second = count(&mut s);
    assert_eq!(first, second);
    assert_eq!(s.doc().unwrap().revision, rev, "the preview command is not run again");
}

/// With Real-time Drawing off, a moved selection whose outlines have more points than the canvas
/// outlines (100,000) shows its moved bounds instead (#525, #2460).
#[test]
fn real_time_drawing_off_draws_the_bounds_of_a_selection_too_big_to_outline() {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::draw2::FEEDBACK;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let anchors: Vec<Value> = (0..120_000).map(|i| json!({"x": 100.0 + f64::from(i) * 0.003, "y": if i % 2 == 0 { 100 } else { 150 }})).collect();
    let id = s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let at_rest = s.doc().unwrap().doc.bounds_of(&s.doc().unwrap().selection.objects, true).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 260.0, 160.0), v).unwrap();
    let feedback: Vec<_> = s
        .overlays(v)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Path { path, color, .. } if color == FEEDBACK => Some(path),
            _ => None,
        })
        .collect();
    let points: usize = feedback.iter().map(|p| p.elements().len()).sum();
    assert!(points <= 100_000, "the drag feedback has {points} points");
    let [bounds] = feedback.as_slice() else { panic!("one bounds rectangle, got {} paths", feedback.len()) };
    let b = kurbo::Shape::bounding_box(bounds);
    let moved = (b.x0 - at_rest.x0, b.y0 - at_rest.y0, b.width() - at_rest.width(), b.height() - at_rest.height());
    assert!(moved.0 > 1.0 && moved.1 > 1.0 && moved.2.abs() < 1e-6 && moved.3.abs() < 1e-6, "the bounds moved with the drag: {moved:?}");
}

/// The bounding boxes (left, top, width) of the Real-time Drawing off feedback after a drag by (30, 40)
/// from (x, y), left to right.
fn dragged_feedback_boxes(s: &mut Session, x: f64, y: f64) -> Vec<(f64, f64, f64)> {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::draw2::FEEDBACK;
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    set_pref(s, "realTimeDrawing", json!(false));
    s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, x + 30.0, y + 40.0), v).unwrap();
    let mut boxes: Vec<_> = s
        .overlays(v)
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Path { path, color, .. } if color == FEEDBACK => Some(kurbo::Shape::bounding_box(&path)),
            _ => None,
        })
        .map(|b| ((b.x0 * 1e3).round() / 1e3, (b.y0 * 1e3).round() / 1e3, (b.width() * 1e3).round() / 1e3))
        .collect();
    boxes.sort_by(|p, q| p.0.total_cmp(&q.0));
    boxes
}

/// The number of subpaths in each path of the Real-time Drawing off feedback the session shows now.
fn feedback_subpaths(s: &mut Session) -> Vec<usize> {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::draw2::FEEDBACK;
    s.overlays(ViewInfo::default())
        .into_iter()
        .filter_map(|o| match o {
            Overlay::Path { path, color, .. } if color == FEEDBACK => {
                Some(path.elements().iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).count())
            }
            _ => None,
        })
        .collect()
}

/// With Real-time Drawing off, a dragged group draws the outline of each member, nested groups'
/// members included, at the dragged position instead of one union of them all.
#[test]
fn real_time_drawing_off_outlines_a_dragged_group_member_by_member() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let rect = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let (a, b, c) = (rect(&mut s, 100.0), rect(&mut s, 150.0), rect(&mut s, 200.0));
    s.execute("select.set", &json!({"ids": [b, c]})).unwrap();
    let inner = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, inner]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes, [(130.0, 140.0, 100.0), (180.0, 140.0, 100.0), (230.0, 140.0, 100.0)], "one moved outline per member");
}

/// With Real-time Drawing off, a hidden member of a dragged group draws no outline.
#[test]
fn real_time_drawing_off_skips_a_hidden_member_of_a_dragged_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let rect = |s: &mut Session, x: f64| s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let (a, b, c) = (rect(&mut s, 100.0), rect(&mut s, 150.0), rect(&mut s, 200.0));
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes, [(130.0, 140.0, 100.0), (230.0, 140.0, 100.0)]);
}

/// With Real-time Drawing off, a dragged blend draws the outline of each of its objects and steps.
#[test]
fn real_time_drawing_off_outlines_a_dragged_blend_step_by_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 300, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.blend.make", &json!({"steps": 3})).unwrap();
    let lefts: Vec<f64> = dragged_feedback_boxes(&mut s, 120.0, 120.0).iter().map(|b| b.0).collect();
    assert_eq!(lefts, [130.0, 180.0, 230.0, 280.0, 330.0], "one moved outline per blended object and step");
}

/// With Real-time Drawing off, a dragged compound shape draws the outline of the area it makes.
#[test]
fn real_time_drawing_off_outlines_a_dragged_compound_shape_by_its_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let shape = s.execute("object.compoundShape.make", &json!({"mode": "intersect"})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [shape]})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 170.0, 120.0), [(180.0, 140.0, 50.0)]);
}

/// With Real-time Drawing off, a dragged group with a Pathfinder effect draws the outline of the area
/// the effect makes.
#[test]
fn real_time_drawing_off_outlines_a_dragged_pathfinder_group_by_its_area() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "pathfinder.intersect"})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 170.0, 120.0), [(180.0, 140.0, 50.0)]);
}

/// With Real-time Drawing off, a dragged group with a Drop Shadow draws the outline of each member
/// instead of one union of them.
#[test]
fn real_time_drawing_off_outlines_a_dragged_group_with_an_effect_member_by_member() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 120.0, 120.0), [(130.0, 140.0, 100.0), (180.0, 140.0, 100.0)]);
}

/// With Real-time Drawing off, a dragged clip group draws only its clipping path, as its selection
/// highlight does.
#[test]
fn real_time_drawing_off_outlines_a_dragged_clip_group_by_its_clipping_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap()["id"].clone();
    let clip = s.execute("shape.rectangle", &json!({"x": 120, "y": 110, "width": 50, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [art, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 140.0, 130.0), [(150.0, 150.0, 50.0)]);
}

/// With Real-time Drawing off, a dragged envelope draws the outline of each object it evaluates to: each
/// rectangle's fill and its outlined stroke.
#[test]
fn real_time_drawing_off_outlines_a_dragged_envelope_object_by_object() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes, [(129.5, 139.5, 101.0), (130.0, 140.0, 100.0), (179.5, 139.5, 101.0), (180.0, 140.0, 100.0)]);
}

/// With Real-time Drawing off, a dragged Shaper group draws the outline of its result and not of the
/// source art it keeps.
#[test]
fn real_time_drawing_off_skips_the_source_art_of_a_dragged_shaper_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap();
    let points = [[125.0, 120.0], [175.0, 135.0], [130.0, 150.0], [225.0, 165.0], [175.0, 180.0], [225.0, 185.0]];
    let shaper = s.execute("shaper.scribble", &json!({"points": points})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [shaper]})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes, [(130.0, 140.0, 150.0), (130.0, 140.0, 150.0)], "the merged result's fill and stroke");
}

/// With Real-time Drawing off, a dragged symbol instance draws the bounds its selection highlight
/// shows, alone and as a member of a group.
#[test]
fn real_time_drawing_off_outlines_a_dragged_symbol_instance_by_its_bounds() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 120.0, 120.0), [(130.0, 140.0, 100.0)]);
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 160.0), ViewInfo::default()).unwrap();
    s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 50, "height": 50})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 150.0, 160.0), [(160.0, 180.0, 100.0), (430.0, 140.0, 50.0)]);
}

/// With Real-time Drawing off, a handle resize of a group draws each member's outline at its new size.
#[test]
fn real_time_drawing_off_outlines_a_resized_group_member_by_member() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 300, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // The Right handle, dragged 30 pt out: the group goes from 300 pt wide to 330.
    assert_eq!(dragged_feedback_boxes(&mut s, 400.0, 125.0), [(100.0, 100.0, 110.0), (320.0, 100.0, 110.0)]);
}

/// With Real-time Drawing off, each copy of a gradient mesh in a dragged repeat draws its mesh lines
/// once, without the pieces the mesh is drawn with.
#[test]
fn real_time_drawing_off_outlines_each_mesh_of_a_dragged_repeat_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("object.repeat.grid", &json!({"rows": 1, "cols": 2})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes.len(), 2, "one outline per copy: {boxes:?}");
    assert_eq!(boxes[0], (130.0, 140.0, 100.0), "the first copy's mesh lines, moved");
    let subpaths = feedback_subpaths(&mut s);
    assert!(subpaths.len() == 2 && subpaths.iter().all(|&n| n > 1), "each copy's mesh lines, not one boundary: {subpaths:?}");
}

/// With Real-time Drawing off, a dragged gradient mesh with a Drop Shadow draws its mesh lines as one
/// outline, without the pieces the mesh is drawn with.
#[test]
fn real_time_drawing_off_outlines_a_dragged_mesh_with_an_effect_by_its_lines() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 120.0, 120.0), [(130.0, 140.0, 100.0)]);
    let subpaths = feedback_subpaths(&mut s);
    assert!(matches!(subpaths.as_slice(), [n] if *n > 1), "the mesh's lines, not one boundary: {subpaths:?}");
}

/// With Real-time Drawing off, a dragged group with a Vector Halftone keeps its own fill, which is what
/// the effect samples, so an unpainted member still gives an outline.
#[test]
fn real_time_drawing_off_outlines_a_dragged_halftone_group_with_its_own_fill() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [a], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [a], "none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#000000", "ids": []})).unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let fill = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group.as_u64().unwrap())).unwrap().appearance.fill_paint().label();
    assert_eq!(fill, "#000000", "the group's own fill");
    s.execute("effect.apply", &json!({"effect": "addon.color.halftone", "item": null})).unwrap();
    // The Right handle: the unpainted member gives nothing to press on.
    assert!(!dragged_feedback_boxes(&mut s, 200.0, 150.0).is_empty(), "the halftone's dots are outlined");
}

/// With Real-time Drawing off, a dragged object with Crop Marks draws the object's outline without its
/// marks.
#[test]
fn real_time_drawing_off_outlines_a_dragged_object_without_its_crop_marks() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "cropMarks", "item": null})).unwrap();
    assert_eq!(dragged_feedback_boxes(&mut s, 120.0, 120.0), [(130.0, 140.0, 100.0)]);
}

/// With Real-time Drawing off, the objects a dragged repeat evaluates to count toward the limit with
/// the points of their outlines: 18,000 rectangles have 90,000 points, and with the objects they come
/// to 108,000.
#[test]
fn real_time_drawing_off_draws_the_bounds_of_a_repeat_with_too_many_objects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("object.repeat.grid", &json!({"rows": 120, "cols": 150})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 105.0, 105.0);
    assert_eq!(boxes.len(), 1, "one bounds rectangle: {} boxes", boxes.len());
}

/// With Real-time Drawing off, a dragged intertwine draws the outline of each member, without the
/// area one of them is arranged over the other in.
#[test]
fn real_time_drawing_off_outlines_a_dragged_intertwine_member_by_member() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.intertwine.make", &json!({})).unwrap();
    s.execute("object.intertwine.arrange", &json!({"at": [175, 125], "order": "back"})).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 120.0, 120.0);
    assert_eq!(boxes, [(130.0, 140.0, 100.0), (180.0, 140.0, 100.0)]);
}

/// With Real-time Drawing off, a dragged group whose members have more than 100,000 points between
/// them shows its moved bounds, as a single path of that size does.
#[test]
fn real_time_drawing_off_draws_the_bounds_of_a_group_too_big_to_outline() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    let path = |s: &mut Session, y: f64| {
        let anchors: Vec<Value> =
            (0..60_000).map(|i| json!({"x": 100.0 + f64::from(i) * 0.003, "y": if i % 2 == 0 { y } else { y + 50.0 }})).collect();
        s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap()["id"].clone()
    };
    let (a, b) = (path(&mut s, 100.0), path(&mut s, 200.0));
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let at_rest = s.doc().unwrap().doc.bounds_of(&s.doc().unwrap().selection.objects, true).unwrap();
    let boxes = dragged_feedback_boxes(&mut s, 200.0, 100.0);
    let [(x, y, width)] = boxes.as_slice() else { panic!("one bounds rectangle, got {boxes:?}") };
    assert!((x - at_rest.x0 - 30.0).abs() < 1e-2 && (y - at_rest.y0 - 40.0).abs() < 1e-2 && (width - at_rest.width()).abs() < 1e-2, "{boxes:?}");
}

/// A deferred commit that fails its preview cancels the interaction instead of leaving it open.
#[test]
fn deferred_commit_preview_failure_cancels_interaction() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.begin_interaction("Bad").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("no.such.command".into(), json!({})));
    s.apply_actions(vec![vectorcraft_tools::Action::Commit]).unwrap();
    assert!(s.doc().unwrap().interaction.is_none());
}

/// A deferred commit applies preview warnings to the UI, as live previews do.
#[test]
fn deferred_commit_forwards_preview_warnings() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let text = s.execute("text.create", &json!({"x": 300, "y": 200, "text": "Hi"})).unwrap();
    s.execute("select.set", &json!({"ids": [rect["id"], text["id"]]})).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.begin_interaction("Bloat").unwrap();
    let p = json!({"tool": "bloat", "points": [[290.0, 200.0]], "width": 200.0, "height": 200.0});
    s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("object.liquify".into(), p));
    let ui = s.apply_actions(vec![vectorcraft_tools::Action::Commit]).unwrap();
    assert!(ui.iter().any(|r| matches!(r, UiRequest::Status(m) if m.contains("type"))), "{ui:?}");
}

#[test]
fn deferred_commit_groups_both_font_warnings_in_one_request() {
    use vectorcraft_tools::Action;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let missing = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi", "font": "No Such Font Family"})).unwrap();
    let sans = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Hi", "font": "Source Sans 3"})).unwrap();
    set_pref(&mut s, "missingGlyphProtection", json!(false));
    let params = json!({"ids": [missing["id"], sans["id"]], "style": "Black Wide"});

    // With Real-time Drawing on, tool actions applied directly run the preview immediately.
    set_pref(&mut s, "realTimeDrawing", json!(true));
    let live = s.apply_actions(vec![Action::Begin("Character".into()), Action::Preview("text.setStyle".into(), params.clone())]).unwrap();
    s.apply_actions(vec![Action::Cancel]).unwrap();

    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.begin_interaction("Character").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("text.setStyle".into(), params));
    let ui = s.apply_actions(vec![Action::Commit]).unwrap();
    let requests: Vec<_> = ui.iter().filter(|r| matches!(r, UiRequest::Warnings(_))).collect();
    let [UiRequest::Warnings(warnings)] = requests.as_slice() else { panic!("expected one warning request: {ui:?}") };
    assert!(
        matches!(warnings.as_slice(), [family, style] if family.contains("No Such Font Family") && style.contains("Source Sans 3") && style.contains("Black Wide")),
        "{warnings:?}"
    );
    let live_requests: Vec<_> = live.iter().filter(|r| matches!(r, UiRequest::Warnings(_))).collect();
    assert_eq!(live_requests, requests);
}

/// A session with a rectangle selected, and type too with `with_type`, tool `tool` chosen,
/// Real-time Drawing off, and an interaction labeled `label` whose deferred Bloat preview warns
/// that type is skipped when type is selected.
fn deferred_bloat(label: &str, with_type: bool, tool: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap();
    let text = s.execute("text.create", &json!({"x": 300, "y": 200, "text": "Hi"})).unwrap();
    let ids = if with_type { json!([rect["id"], text["id"]]) } else { json!([rect["id"]]) };
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    s.select_tool(tool, ViewInfo::default()).unwrap();
    set_pref(&mut s, "realTimeDrawing", json!(false));
    s.begin_interaction(label).unwrap();
    let p = json!({"tool": "bloat", "points": [[290.0, 200.0]], "width": 200.0, "height": 200.0});
    s.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("object.liquify".into(), p));
    s
}

/// A command that applies a deferred preview before it runs (Undo, Clear History) reports the
/// preview's warning in its result, as the tool's own commit reports it; the preview is its own
/// step, which Undo takes back. A preview without a warning adds none.
#[test]
fn settling_a_deferred_preview_keeps_its_warning() {
    let mut s = deferred_bloat("Bloat", true, "selection");
    let before = s.doc().unwrap().history.undo.len();
    let r = s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(r["undone"], "Bloat", "{r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("type")), "{r}");
    assert_eq!(r["previewWarning"], r["warning"], "{r}");
    assert_eq!(r["warningDetails"], json!([r["warning"]]), "{r}");
    assert_eq!(s.doc().unwrap().history.undo.len(), before, "the preview was a step of its own, and Undo took it back");
    let r = s.execute("edit.redo", &json!({})).unwrap();
    assert!(r.get("warning").is_none() && r.get("previewWarning").is_none(), "nothing was settled: {r}");

    let mut s = deferred_bloat("Bloat", true, "selection");
    let r = s.execute("edit.clearHistory", &json!({})).unwrap();
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("type")), "{r}");

    let mut s = deferred_bloat("Bloat", false, "selection");
    let r = s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(r, json!({"undone": "Bloat", "name": "Bloat"}));
}

/// Preparing a print job changes nothing in the document, so a drag whose preview Real-time Drawing
/// off left unapplied goes on: the reply has no warning, and Undo then settles the drag and reports
/// its preview's warning.
#[test]
fn preparing_a_print_job_leaves_a_deferred_preview_to_its_drag() {
    use vectorcraft_tools::Action;
    let mut s = deferred_bloat("Bloat", true, "selection");
    let (command, params) = s.doc().unwrap().interaction.as_ref().unwrap().preview.clone().unwrap();
    s.cancel_interaction().unwrap();
    s.apply_actions(vec![Action::Begin("Bloat".into()), Action::Preview(command, params)]).unwrap();
    let (doc, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());

    let (_, r) = s.prepare_print(&json!({}), None).unwrap();
    assert!(r.get("warning").is_none() && r.get("previewWarning").is_none(), "nothing was settled: {r}");
    let st = s.doc().unwrap();
    assert!(st.interaction.as_ref().is_some_and(|it| it.preview.is_some()), "the drag still has its preview");
    assert!(std::sync::Arc::ptr_eq(&st.doc, &doc), "the document is as it was");
    assert_eq!(st.history.undo.len(), steps);

    let r = s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(r["undone"], "Bloat", "{r}");
    assert!(r["previewWarning"].as_str().is_some_and(|w| w.contains("type")), "{r}");
    assert_eq!(r["previewWarning"], r["warning"], "{r}");
}

/// Typing kept as its own step when a tool's drag begins, or when a Cmd press lends the Selection
/// tool, shows its applied preview's warning in the status bar.
#[test]
fn settling_typing_for_a_tool_shows_its_preview_warning() {
    use vectorcraft_tools::{Action, Mods};
    let warned = |ui: &[UiRequest]| ui.iter().any(|r| matches!(r, UiRequest::Status(m) if m.contains("type")));
    let mut s = deferred_bloat("Typing", true, "selection");
    let ui = s.apply_actions(vec![Action::Begin("Move".into())]).unwrap();
    assert!(warned(&ui), "{ui:?}");

    let mut s = deferred_bloat("Typing", true, "rectangle");
    let cmd = Mods { cmd: true, ..Default::default() };
    let ui = s.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 380.0).with_mods(cmd), ViewInfo::default()).unwrap();
    assert!(warned(&ui), "{ui:?}");
    s.pointer(&PointerEvent::new(PointerKind::Up, 50.0, 380.0).with_mods(cmd), ViewInfo::default()).unwrap();
}

/// Typing kept as its own step when a dialog or a panel begins its preview, or when the font menus
/// end the typing session, returns its applied preview's warning for the status bar. A preview
/// without a warning returns none, and with no typing in progress nothing is kept and no step is
/// added.
#[test]
fn settling_typing_for_a_dialog_returns_its_preview_warning() {
    let warned = |w: &[String]| w.iter().any(|m| m.contains("type"));
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let mut s = deferred_bloat("Typing", true, "selection");
    let before = steps(&s);
    let w = s.begin_interaction_warned("Offset Path").unwrap();
    assert!(warned(&w), "{w:?}");
    assert_eq!(steps(&s), before + 1, "the typing is a step of its own");
    assert_eq!(s.doc().unwrap().interaction.as_ref().map(|it| it.label.as_str()), Some("Offset Path"));

    let mut s = deferred_bloat("Typing", true, "selection");
    let w = s.keep_typing().unwrap();
    assert!(warned(&w), "{w:?}");
    assert!(!s.in_interaction());
    assert_eq!(steps(&s), before + 1);
    let w = s.keep_typing().unwrap();
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(steps(&s), before + 1, "nothing in progress adds no step");

    let mut s = deferred_bloat("Typing", false, "selection");
    let w = s.begin_interaction_warned("Offset Path").unwrap();
    assert!(w.is_empty(), "{w:?}");
}

/// File Handling › Use Low Resolution Proxy for Linked EPS (#394): off by default; toggling it does
/// not replace full-resolution pixels already in the document.
#[test]
fn low_res_proxy_eps_preference_does_not_swap_full_resolution_pixels() {
    use crate::tests_links::{Folder, RED, place, png, save, write};
    let dir = Folder::new("eps-proxy-pref");
    let pic = dir.file("photo.eps");
    write(&pic, &png(600, 300, RED));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    assert!(!s.prefs.low_res_proxy_eps);
    let id = place(&mut s, &pic);
    let doc_path = dir.file("doc.vectorcraft");
    save(&mut s, &doc_path);
    s.execute("links.update", &json!({})).unwrap();
    let key = {
        let st = s.doc().unwrap();
        let NodeKind::Image(im) = &st.doc.node(id).unwrap().kind else { panic!("image") };
        im.key.clone()
    };
    assert!(!s.doc().unwrap().doc.images[&key].is_proxy());
    set_pref(&mut s, "lowResProxyEps", json!(true));
    assert!(!s.doc().unwrap().doc.images[&key].is_proxy(), "full pixels stay in the document");
    set_pref(&mut s, "lowResProxyEps", json!(false));
    assert!(!s.prefs.low_res_proxy_eps);
}

/// Preferences › Hyphenation › Exceptions (#394): `prefs.set` pushes the list into the hyphenator
/// and bumps open documents so type reflows. Parsing of the list is covered in `vectorcraft-text`.
#[test]
fn hyphenation_exceptions_preference_reaches_the_hyphenator() {
    // The exceptions are the whole process's: other tests lay out type through them.
    if !crate::tests::in_own_process("tests::prefs::hyphenation_exceptions_preference_reaches_the_hyphenator") {
        return;
    }
    let mut s = Session::new();
    set_pref(&mut s, "hyphenationExceptions", json!(""));
    assert!(vectorcraft_text::hyphenation_exceptions().is_empty());
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let before = s.doc().unwrap().revision;
    set_pref(&mut s, "hyphenationExceptions", json!("typography, hap-pen"));
    assert_eq!(s.prefs.hyphenation_exceptions, "typography, hap-pen");
    assert_eq!(vectorcraft_text::hyphenation_exceptions(), "typography, hap-pen");
    assert!(s.doc().unwrap().revision > before, "type reflows");
    set_pref(&mut s, "hyphenationExceptions", json!(""));
    assert!(vectorcraft_text::hyphenation_exceptions().is_empty());
}

/// A failed batch takes back the hyphenation exceptions and the Additional Fonts Folder its step set also where type is
/// laid out, not only in the preferences.
#[test]
fn a_failed_batch_puts_back_the_hyphenation_and_the_fonts_folder() {
    // Both are the whole process's: other tests lay out type through them.
    if !crate::tests::in_own_process("tests::prefs::a_failed_batch_puts_back_the_hyphenation_and_the_fonts_folder") {
        return;
    }
    let fonts = crate::tests_links::Folder::new("batch-fonts-folder");
    let mut s = new_doc();
    set_pref(&mut s, "hyphenationExceptions", json!("hap-pen"));
    let dirs = vectorcraft_text::user_font_dirs();
    let values = json!({"hyphenationExceptions": "ty-pog", "fontsFolder": fonts.0.display().to_string()});
    let steps = json!([{"command": "prefs.set", "params": {"values": values}}, {"command": "select.set", "params": {"ids": [999_999]}}]);
    s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
    assert_eq!(vectorcraft_text::hyphenation_exceptions(), "hap-pen");
    assert_eq!(vectorcraft_text::user_font_dirs(), dirs);
}

/// The hyphenation exceptions and the Additional Fonts Folder that a failed batch puts back are the process's from
/// before it, which another session set, not this session's own older ones, also when its steps leave its preferences as
/// they were.
#[test]
fn a_failed_batch_puts_back_the_hyphenation_and_the_fonts_folder_of_another_session() {
    // Both are the whole process's: other tests lay out type through them.
    if !crate::tests::in_own_process("tests::prefs::a_failed_batch_puts_back_the_hyphenation_and_the_fonts_folder_of_another_session") {
        return;
    }
    let (theirs, own) = (crate::tests_links::Folder::new("batch-fonts-theirs"), crate::tests_links::Folder::new("batch-fonts-own"));
    let values = |exceptions: &str, folder: &str| json!({"values": {"hyphenationExceptions": exceptions, "fontsFolder": folder}});
    let (mut s, mut other) = (new_doc(), new_doc());
    other.execute("prefs.set", &values("hap-pen", &theirs.0.display().to_string())).unwrap();
    let set = json!({"command": "prefs.set", "params": values("ty-pog", &own.0.display().to_string())});
    let clear = json!({"command": "prefs.set", "params": values("", "")});
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    for steps in [json!([set, fails]), json!([set, clear, fails])] {
        s.execute("command.batch", &json!({ "commands": steps })).unwrap_err();
        assert_eq!((s.prefs.hyphenation_exceptions.as_str(), s.prefs.fonts_folder.as_str()), ("", ""), "{steps}");
        assert_eq!(vectorcraft_text::hyphenation_exceptions(), "hap-pen", "{steps}");
        assert_eq!(vectorcraft_text::user_font_dirs(), std::slice::from_ref(&theirs.0), "{steps}");
    }
}

/// A failed batch leaves the render thread count that another session set, whether its steps changed no
/// preference that is applied, applied another one, which publishes this session's own count, or set the count.
#[test]
fn a_failed_batch_leaves_the_render_threads_of_another_session() {
    // The count is the whole process's.
    if !crate::tests::in_own_process("tests::prefs::a_failed_batch_leaves_the_render_threads_of_another_session") {
        return;
    }
    let (mut s, mut other) = (new_doc(), new_doc());
    set_pref(&mut other, "renderThreads", json!(0));
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    for step in [
        json!({"command": "imageTrace.presets.save", "params": {"name": "A"}}),
        json!({"command": "prefs.set", "params": {"key": "keyboardIncrement", "value": 7}}),
        json!({"command": "prefs.set", "params": {"key": "renderThreads", "value": 2}}),
    ] {
        s.execute("command.batch", &json!({"commands": [step, fails]})).unwrap_err();
        assert_eq!(s.prefs.render_threads, -1, "{step}");
        assert_eq!(vectorcraft_render::default_threads_override(), Some(0), "{step}");
    }
}

/// Appearance of Black › On Screen reaches the previews of art when it is set, reset or loaded. A failed batch puts it
/// back, and a change of another preference leaves the choice that another session made.
#[test]
fn the_black_on_screen_reaches_the_previews() {
    // The choice is the whole process's: other tests draw previews with it.
    if !crate::tests::in_own_process("tests::prefs::the_black_on_screen_reaches_the_previews") {
        return;
    }
    let rich = vectorcraft_render::rich_black_on_screen;
    let mut s = new_doc();
    assert!(rich(), "the default");
    let accurate = json!({"command": "prefs.set", "params": {"key": "blackOnScreen", "value": "accurate"}});
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    s.execute("command.batch", &json!({"commands": [accurate, fails]})).unwrap_err();
    assert!(rich(), "a failed batch");
    s.execute("command.batch", &json!({"commands": [accurate]})).unwrap();
    assert!(!rich(), "set");
    set_pref(&mut new_doc(), "keyboardIncrement", json!(7));
    assert!(!rich(), "another preference of another session");
    let saved = s.prefs.clone();
    s.execute("prefs.reset", &json!({"category": "Appearance of Black"})).unwrap();
    assert!(rich(), "reset");
    Session::new().apply_prefs(saved);
    assert!(!rich(), "loaded");
}

/// A request that names Appearance of Black › On Screen reaches the previews also when its session has the choice
/// already, because another session can have made another one since. A failed batch takes it back. A request that does
/// not name it leaves the other session's choice.
#[test]
fn a_named_black_on_screen_reaches_the_previews_when_the_session_has_it_already() {
    // The choice is the whole process's: other tests draw previews with it.
    if !crate::tests::in_own_process("tests::prefs::a_named_black_on_screen_reaches_the_previews_when_the_session_has_it_already") {
        return;
    }
    let rich = vectorcraft_render::rich_black_on_screen;
    let (mut s, mut other) = (new_doc(), new_doc());
    let file = s.execute("prefs.export", &json!({})).unwrap()["data"].clone();
    for (command, params) in [
        ("prefs.set", json!({"key": "blackOnScreen", "value": "rich"})),
        ("prefs.set", json!({"values": {"keyboardIncrement": 7, "blackOnScreen": "rich"}})),
        ("prefs.import", json!({"data": file})),
        ("prefs.reset", json!({"category": "Appearance of Black"})),
        ("prefs.reset", json!({})),
    ] {
        set_pref(&mut other, "blackOnScreen", json!("accurate"));
        assert!(!rich(), "the other session's choice, before {command} {params}");
        s.execute(command, &params).unwrap();
        assert!(rich(), "{command} {params}");
    }

    set_pref(&mut other, "blackOnScreen", json!("accurate"));
    let named = json!({"command": "prefs.set", "params": {"key": "blackOnScreen", "value": "rich"}});
    let fails = json!({"command": "select.set", "params": {"ids": [999_999]}});
    s.execute("command.batch", &json!({"commands": [named, fails]})).unwrap_err();
    assert!(!rich(), "a failed batch");
    set_pref(&mut s, "keyboardIncrement", json!(7));
    s.execute("prefs.reset", &json!({"category": "Guides & Grid"})).unwrap();
    let own = s.prefs.clone();
    s.apply_prefs(own);
    assert!(!rich(), "requests that do not name it");
    assert_eq!(s.prefs.black_on_screen, "rich", "the session keeps its own choice");
}

/// #1274: View › Snap to Point lands the anchor a selection is grabbed by (a press within a few
/// pixels of it) on another object's anchor, with Smart Guides on or off, not the pressed spot
/// beside it.
#[test]
fn snap_to_point_lands_the_grabbed_anchor_on_another_anchor() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let mut s = new_doc();
    let a = square(&mut s, 100.0, 100.0);
    square(&mut s, 300.0, 100.0);
    for v in [ViewInfo { smart_guides: false, ..ViewInfo::default() }, ViewInfo::default()] {
        s.select_tool("selection", v).unwrap();
        // Nothing selected, so no bounding box handle sits on the corner.
        s.execute("select.none", &json!({})).unwrap();
        // Pressed 2 px left of and below the top-right anchor (150, 100), released with the
        // pointer 1.4 px from the other square's top-left anchor (300, 100).
        gesture(&mut s, v, &[(Down, 148.0, 102.0), (Drag, 200.0, 110.0), (Drag, 299.0, 101.0), (Up, 299.0, 101.0)]);
        assert_eq!(top_left(&s, a), (250.0, 100.0), "the grabbed anchor lands on the anchor ({v:?})");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// #1274: with Smart Guides off, View › Snap to Point turns the selection arrow hollow over an
/// anchor a press would grab, and lands a Pen click within 2 px of an anchor on it.
#[test]
fn snap_to_point_cues_anchors_and_lands_pen_clicks_on_them() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    use vectorcraft_tools::{Cursor, Mods};
    let mut s = new_doc();
    square(&mut s, 300.0, 100.0);
    s.execute("select.none", &json!({})).unwrap();
    let on = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    let off = ViewInfo { snap_to_point: false, ..on };
    s.select_tool("selection", on).unwrap();
    let near = craft_geom::Point::new(302.0, 102.0);
    assert_eq!(s.cursor(near, Mods::default(), on), Cursor::ArrowHollow);
    assert_eq!(s.cursor(craft_geom::Point::new(325.0, 125.0), Mods::default(), on), Cursor::Arrow, "away from the anchors");
    assert_eq!(s.cursor(near, Mods::default(), off), Cursor::Arrow, "Snap to Point off");
    for (v, first) in [(on, (300.0, 100.0)), (off, (301.0, 101.0))] {
        s.select_tool("pen", v).unwrap();
        gesture(&mut s, v, &[(Down, 301.0, 101.0), (Up, 301.0, 101.0), (Down, 200.0, 250.0), (Up, 200.0, 250.0)]);
        let id = *s.doc().unwrap().selection.objects.first().unwrap();
        let p = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
        assert_eq!((p.x, p.y), first, "{v:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
    }
}

/// A millimetre document with a rectangle (100, 100)–(300, 250) stroked 1 pt and a vertical
/// ruler guide at no whole number of millimetres or points (62.31 mm): the rectangle and the
/// guide's x.
fn stroked_rect_and_guide() -> (Session, NodeId, f64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600, "units": "Millimeters"})).unwrap();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 150})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"weight": 1})).unwrap();
    let g = 62.31 / 25.4 * 72.0;
    s.execute("guide.add", &json!({"vertical": true, "pos": g})).unwrap();
    (s, id, g)
}

/// #3701: at 3,891%, the Selection tool pressed on a rectangle's 1 pt stroke inside its left edge,
/// or on its fill 3 px inside it, and dragged until the edge is 1 px from a ruler guide lands the
/// edge on the guide exactly, with "align". The pressed spot used to be what snapped, so the edge
/// stopped that far beside the guide however far one zoomed in.
#[test]
fn a_move_held_by_a_paths_stroke_lands_the_path_on_a_ruler_guide() {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let (mut s, id, g) = stroked_rect_and_guide();
    let v = ViewInfo { zoom: 38.91, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    // 0.3 pt (12 px) into the stroke, and 3 px into the fill.
    for x in [100.3, 100.0 + 3.0 / v.zoom] {
        s.execute("select.none", &json!({})).unwrap();
        let to = x + g + 1.0 / v.zoom - 100.0;
        gesture(&mut s, v, &[(Down, x, 175.0), (Drag, (x + to) / 2.0, 175.0), (Drag, to, 175.0)]);
        let align = s.overlays(v).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align"));
        gesture(&mut s, v, &[(Up, to, 175.0)]);
        let edge = top_left(&s, id).0;
        assert!((edge - g).abs() < 1e-9 && align, "pressed at {x}: the edge is {} pt off the guide (align: {align})", edge - g);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// #5746: a rectangle dragged until its left edge and its top edge are each 1 px from a ruler
/// guide lands on both guides, with "align", whichever guide was added last and wherever it was
/// grabbed; between two upright guides, its left edge lands on the one within reach; and an edge
/// Smart Guides line up with another object stays there, not on a ruler guide as near.
#[test]
fn a_moved_rectangle_lines_its_edges_up_with_two_ruler_guides() {
    use vectorcraft_tools::Overlay;
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let v = ViewInfo::default();
    // (guides as (vertical, pos), where it is grabbed, the top left it lands on)
    type Case = (&'static [(bool, f64)], (f64, f64), (f64, f64));
    let cases: [Case; 3] = [
        (&[(true, 250.0), (false, 320.0)], (200.0, 100.0), (250.0, 320.0)),
        (&[(false, 320.0), (true, 250.0)], (100.0, 175.0), (250.0, 320.0)),
        (&[(true, 250.0), (true, 455.0)], (200.0, 175.0), (250.0, 100.0)),
    ];
    for (guides, (x, y), want) in cases {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 150})).unwrap()["id"].as_u64().unwrap());
        for (vertical, pos) in guides {
            s.execute("guide.add", &json!({"vertical": vertical, "pos": pos})).unwrap();
        }
        s.execute("select.none", &json!({})).unwrap();
        s.select_tool("selection", v).unwrap();
        // 1 px past the guides: the left edge at 251, the top edge at 321 (or where it was).
        let (to_x, to_y) = (x + 151.0, if want.1 == 100.0 { y } else { y + 221.0 });
        gesture(&mut s, v, &[(Down, x, y), (Drag, (x + to_x) / 2.0, (y + to_y) / 2.0), (Drag, to_x, to_y)]);
        let align = s.overlays(v).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "align"));
        gesture(&mut s, v, &[(Up, to_x, to_y)]);
        assert_eq!(top_left(&s, id), want, "guides {guides:?}, grabbed at ({x}, {y})");
        assert!(align, "guides {guides:?}, grabbed at ({x}, {y}): no align");
    }
    // Dragged by its centre until its left edge is at 401: 1 px from another rectangle's left
    // edge (400) and 1 px from a ruler guide (402).
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 150})).unwrap()["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 400, "y": 400, "width": 60, "height": 60})).unwrap();
    s.execute("guide.add", &json!({"vertical": true, "pos": 402.0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", v).unwrap();
    gesture(&mut s, v, &[(Down, 200.0, 175.0), (Drag, 350.0, 175.0), (Drag, 501.0, 175.0), (Up, 501.0, 175.0)]);
    assert_eq!(top_left(&s, id), (400.0, 100.0), "a Smart Guides alignment gave way to a ruler guide");
}

/// #3701: at 28,757%, Direct Selection pressed 1.5 px beside a rectangle's straight left side and
/// dragged until the side is 1 px from a ruler guide lands both its anchors on the guide; so does
/// the same press and drag on the rectangle selected whole, which moves it.
#[test]
fn a_straight_segment_dragged_by_direct_selection_lands_on_a_ruler_guide() {
    use vectorcraft_tools::PointerKind::{Down, Drag, Up};
    let (mut s, id, g) = stroked_rect_and_guide();
    let v = ViewInfo { zoom: 287.57, ..ViewInfo::default() };
    s.select_tool("directSelection", v).unwrap();
    for whole in [false, true] {
        s.execute("select.set", &json!({"ids": if whole { vec![id.0] } else { vec![] }})).unwrap();
        let x = 100.0 + 1.5 / v.zoom;
        let to = x + g + 1.0 / v.zoom - 100.0;
        gesture(&mut s, v, &[(Down, x, 175.0), (Drag, (x + to) / 2.0, 175.0), (Drag, to, 175.0), (Up, to, 175.0)]);
        let mut xs: Vec<f64> = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.iter().map(|a| a.p.x).collect();
        xs.sort_by(f64::total_cmp);
        assert_eq!(xs.len(), 4);
        assert!(
            xs[..2].iter().all(|x| (x - g).abs() < 1e-9),
            "whole: {whole}, the side's anchors are {:?} pt off the guide",
            xs[..2].iter().map(|x| x - g).collect::<Vec<_>>()
        );
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// General › Scroll Sideways with Cmd/Ctrl + Wheel starts on: in a new session, in a preferences
/// file saved before the option existed and after a reset.
#[test]
fn scroll_sideways_with_cmd_wheel_is_on_by_default() {
    assert!(Prefs::default().ctrl_wheel_scrolls_sideways);
    let old: Prefs = serde_json::from_value(json!({"zoomWithMouseWheel": false})).unwrap();
    assert!(old.ctrl_wheel_scrolls_sideways);
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "ctrlWheelScrollsSideways", "value": false})).unwrap();
    assert!(!s.prefs.ctrl_wheel_scrolls_sideways);
    s.execute("prefs.reset", &json!({})).unwrap();
    assert!(s.prefs.ctrl_wheel_scrolls_sideways);
}

/// General › Alt Key Selects the Menu Bar starts off: in a new session, in a preferences file saved
/// before the option existed and after a reset. `prefs.set` turns it on, a saved file keeps it
/// on, and a value that is not a boolean is refused without changing it.
#[test]
fn alt_selects_the_menu_bar_is_off_by_default_and_kept_when_saved() {
    let mut s = Session::new();
    assert!(!s.prefs.alt_selects_menu_bar);
    let old: Prefs = serde_json::from_value(json!({"zoomWithMouseWheel": false})).unwrap();
    assert!(!old.alt_selects_menu_bar, "a file saved before the option existed reads as off");
    s.execute("prefs.set", &json!({"key": "altSelectsMenuBar", "value": true})).unwrap();
    assert!(s.prefs.alt_selects_menu_bar);
    let saved: Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert!(saved.alt_selects_menu_bar, "a saved file keeps it on");
    assert!(s.execute("prefs.set", &json!({"key": "altSelectsMenuBar", "value": "no"})).is_err());
    assert!(s.prefs.alt_selects_menu_bar, "a refused value leaves it as it was");
    s.execute("prefs.reset", &json!({})).unwrap();
    assert!(!s.prefs.alt_selects_menu_bar);
}

/// The Transform panel menu's choice starts as `default` (the panels follow General › Transform
/// Pattern Tiles): in a new session, in a preferences file saved before the choice existed and
/// after a reset; `prefs.set` takes it and the three menu choices, and nothing else.
#[test]
fn transform_panel_patterns_defaults_to_following_the_general_preference() {
    assert_eq!(Prefs::default().transform_panel_patterns, "default");
    let old: Prefs = serde_json::from_value(json!({"transformPatternTiles": true, "scaleStrokes": true})).unwrap();
    assert_eq!((old.transform_panel_patterns.as_str(), old.transform_pattern_tiles), ("default", true));
    let mut s = Session::new();
    for v in ["object", "pattern", "both", "default"] {
        s.execute("prefs.set", &json!({"key": "transformPanelPatterns", "value": v})).unwrap();
        assert_eq!(s.prefs.transform_panel_patterns, v);
    }
    assert!(s.execute("prefs.set", &json!({"key": "transformPanelPatterns", "value": "tiles"})).is_err());
    s.execute("prefs.set", &json!({"key": "transformPanelPatterns", "value": "both"})).unwrap();
    s.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert_eq!(s.prefs.transform_panel_patterns, "default");
}

/// Character panel › Show Snap to Glyph Options (#4232): `view.snapToGlyph.options` reads and sets
/// the options, all on by default, kept as the `glyphSnap` preference group; bad keys and values
/// change nothing, and resetting the preferences turns them all back on.
#[test]
fn snap_to_glyph_options_read_set_and_reset() {
    let mut s = Session::new();
    let all = json!({"baseline": true, "xHeight": true, "bounds": true, "proximity": true, "angular": true, "anchors": true});
    assert_eq!(s.execute("view.snapToGlyph.options", &json!({})).unwrap(), all);
    let mut set = all.clone();
    (set["xHeight"], set["angular"]) = (json!(false), json!(false));
    assert_eq!(s.execute("view.snapToGlyph.options", &json!({"xHeight": false, "angular": false})).unwrap(), set);
    assert_eq!(s.execute("prefs.get", &json!({"key": "glyphSnap"})).unwrap(), set);
    assert!(!s.prefs.glyph_snap.x_height && s.prefs.glyph_snap.baseline);
    for bad in [json!({"xHeight": 1}), json!({"glyphBounds": false})] {
        assert!(s.execute("view.snapToGlyph.options", &bad).is_err(), "{bad}");
        assert!(s.execute("prefs.set", &json!({"key": "glyphSnap", "value": bad})).is_err(), "{bad}");
    }
    s.execute("prefs.set", &json!({"key": "glyphSnap", "value": {"anchors": false}})).unwrap();
    set["anchors"] = json!(false);
    assert_eq!(s.execute("view.snapToGlyph.options", &json!({})).unwrap(), set);
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.execute("view.snapToGlyph.options", &json!({})).unwrap(), all);
}

/// File Handling › Use fonts embedded in imported PDFs (`pdfImportEmbeddedFonts`, on by default)
/// reaches Open and Place as the `embeddedFonts` choice, unless a call gives its own (#4568).
#[test]
fn the_embedded_fonts_preference_reaches_the_import_options() {
    use crate::cmd::fileio::LoadOptions;
    let mut s = Session::new();
    assert!(s.prefs.pdf_import_embedded_fonts, "on by default");
    let on = s.prefs.with_pdf_font_choice(&json!({}));
    assert!(LoadOptions::from_params("x", &on).unwrap().embedded_fonts);
    s.execute("prefs.set", &json!({"key": "pdfImportEmbeddedFonts", "value": false})).unwrap();
    let off = s.prefs.with_pdf_font_choice(&json!({"page": 2}));
    assert_eq!(off["page"], 2, "the call's own params stay");
    assert!(!LoadOptions::from_params("x", &off).unwrap().embedded_fonts);
    assert!(!LoadOptions::from_params("x", &s.prefs.with_pdf_font_choice(&Value::Null)).unwrap().embedded_fonts);
    // A call that says so wins over the preference.
    let own = s.prefs.with_pdf_font_choice(&json!({"embeddedFonts": true}));
    assert!(LoadOptions::from_params("x", &own).unwrap().embedded_fonts);
    assert!(LoadOptions::from_params("x", &json!({"embeddedFonts": "yes"})).is_err());
}

/// Type › Load fonts from the document's Fonts folder (`loadDocumentFonts`, off by default) reaches
/// Open as the `loadDocumentFonts` choice, unless a call gives its own.
#[test]
fn the_document_fonts_preference_reaches_the_open_options() {
    use crate::cmd::fileio::LoadOptions;
    let mut s = Session::new();
    let loads = |s: &Session, p: &Value| LoadOptions::from_params("x", &s.prefs.with_open_import_choices(p)).unwrap().load_document_fonts;
    assert!(!loads(&s, &json!({})), "off by default");
    // test-lint: allow shared-state the test opens no document, so it loads no font
    s.execute("prefs.set", &json!({"key": "loadDocumentFonts", "value": true})).unwrap();
    assert!(loads(&s, &json!({"page": 2})) && loads(&s, &Value::Null));
    assert!(!loads(&s, &json!({"loadDocumentFonts": false})), "the call's own choice wins");
}

/// Pixel Snapping Options: `view.snapToPixel.options` reads and sets While Drawing, While Moving
/// and While Scaling, all on by default, kept as the `pixelSnap` preference group; bad keys and
/// values change nothing, preferences saved without the group read it as all on, and resetting the
/// preferences turns them all back on.
#[test]
fn pixel_snapping_options_read_set_and_reset() {
    let mut s = Session::new();
    let all = json!({"drawing": true, "moving": true, "scaling": true});
    assert_eq!(s.execute("view.snapToPixel.options", &json!({})).unwrap(), all);
    let set = json!({"drawing": true, "moving": false, "scaling": true});
    assert_eq!(s.execute("view.snapToPixel.options", &json!({"moving": false})).unwrap(), set);
    assert_eq!(s.execute("prefs.get", &json!({"key": "pixelSnap"})).unwrap(), set);
    assert!(!s.prefs.pixel_snap.moving && s.prefs.pixel_snap.drawing && s.prefs.pixel_snap.scaling);
    for bad in [json!({"moving": 1}), json!({"rotating": false})] {
        assert!(s.execute("view.snapToPixel.options", &bad).is_err(), "{bad}");
        assert!(s.execute("prefs.set", &json!({"key": "pixelSnap", "value": bad})).is_err(), "{bad}");
        assert_eq!(s.execute("view.snapToPixel.options", &json!({})).unwrap(), set, "{bad}");
    }
    s.execute("prefs.set", &json!({"key": "pixelSnap", "value": {"scaling": false}})).unwrap();
    let both = json!({"drawing": true, "moving": false, "scaling": false});
    assert_eq!(s.execute("view.snapToPixel.options", &json!({})).unwrap(), both);
    // Preferences written before the group existed, and a group that names only some options.
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert_eq!(older.pixel_snap, vectorcraft_tools::PixelSnap::default());
    let partial: Prefs = serde_json::from_value(json!({"pixelSnap": {"drawing": false}})).unwrap();
    assert_eq!(partial.pixel_snap, vectorcraft_tools::PixelSnap { drawing: false, moving: true, scaling: true });
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.execute("view.snapToPixel.options", &json!({})).unwrap(), all);
}

/// User Interface › Tool Icons is Classic by default and in preferences saved before it existed. Current,
/// once set, is saved and read back by a new session; a value that is neither is refused and changes nothing.
#[test]
fn tool_icons_default_to_classic_and_current_survives_a_restart() {
    assert_eq!(Prefs::default().ui_tool_icons, "classic");
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert_eq!(older.ui_tool_icons, "classic");

    let mut first = Session::new();
    assert_eq!(first.execute("prefs.get", &json!({"key": "uiToolIcons"})).unwrap(), json!("classic"));
    for bad in [json!("modern"), json!(""), json!(true), json!(1)] {
        assert!(first.execute("prefs.set", &json!({"key": "uiToolIcons", "value": bad})).is_err(), "{bad}");
        assert_eq!(first.prefs.ui_tool_icons, "classic", "{bad} left the preference as it was");
    }
    first.execute("prefs.set", &json!({"key": "uiToolIcons", "value": "current"})).unwrap();
    let saved = first.prefs.to_json();
    assert_eq!(saved["uiToolIcons"], "current");

    let mut restarted = Session::new();
    restarted.apply_prefs(serde_json::from_value(saved).unwrap());
    assert_eq!(restarted.execute("prefs.get", &json!({"key": "uiToolIcons"})).unwrap(), json!("current"));
    restarted.execute("prefs.reset", &json!({"category": "User Interface"})).unwrap();
    assert_eq!(restarted.prefs.ui_tool_icons, "classic");
}

/// User Interface › Tool Icon Size is Regular by default and in preferences saved before it existed. A larger size, once
/// set, is saved and read back by a new session. The English name shown in Preferences sets a size too, in any letter
/// case; a value that is no size is refused and changes nothing.
#[test]
fn tool_icon_size_defaults_to_regular_and_a_larger_one_survives_a_restart() {
    let older: Prefs = serde_json::from_value(json!({"keyboardIncrement": 4})).unwrap();
    assert_eq!(older.tool_icon_size, "regular");

    let mut first = Session::new();
    for (size, shown) in [("large", "LARGE"), ("extraLarge", "extra large")] {
        first.execute("prefs.set", &json!({"key": "toolIconSize", "value": "regular"})).unwrap();
        first.execute("prefs.set", &json!({"key": "toolIconSize", "value": shown})).unwrap();
        assert_eq!(first.prefs.tool_icon_size, size, "the shown name in another letter case is accepted");
        first.execute("prefs.set", &json!({"key": "toolIconSize", "value": size})).unwrap();
        assert_eq!(first.prefs.tool_icon_size, size);
        for bad in [json!("huge"), json!("extra"), json!(""), json!(true), json!(150)] {
            assert!(first.execute("prefs.set", &json!({"key": "toolIconSize", "value": bad})).is_err(), "{bad}");
            assert_eq!(first.prefs.tool_icon_size, size, "{bad} left the preference as it was");
        }
        let mut restarted = Session::new();
        restarted.apply_prefs(serde_json::from_value(first.prefs.to_json()).unwrap());
        assert_eq!(restarted.execute("prefs.get", &json!({"key": "toolIconSize"})).unwrap(), json!(size));
        restarted.execute("prefs.reset", &json!({"category": "User Interface"})).unwrap();
        assert_eq!(restarted.prefs.tool_icon_size, "regular");
    }
}

/// Preferences saved with `addToolMenuBeside`, a setting there no longer is, load with their other settings, and the key
/// is not saved again.
#[test]
fn saved_preferences_with_the_removed_add_tool_menu_setting_load() {
    for beside in [true, false] {
        let read: Prefs = serde_json::from_value(json!({"addToolMenuBeside": beside, "toolStripsInRow": true})).unwrap();
        assert!(read.tool_strips_in_row, "the other settings are read");
        assert!(read.to_json().get("addToolMenuBeside").is_none(), "the key is not saved again");
    }
    let mut s = Session::new();
    assert!(s.execute("prefs.set", &json!({"key": "addToolMenuBeside", "value": true})).is_err(), "there is no such setting");
}

/// Preferences saved with `showCenterlineCommand` and `repeatPreviewRadialMirror`, settings there no longer are, load
/// with their other settings, and neither key is saved again.
#[test]
fn saved_preferences_with_the_removed_centerline_and_repeat_preview_settings_load() {
    let saved = json!({"showCenterlineCommand": false, "repeatPreviewRadialMirror": true, "repeatOptionsOnMake": true});
    let read: Prefs = serde_json::from_value(saved).unwrap();
    assert!(read.repeat_options_on_make, "the other settings are read");
    let mut s = Session::new();
    for key in ["showCenterlineCommand", "repeatPreviewRadialMirror"] {
        assert!(read.to_json().get(key).is_none(), "{key} is not saved again");
        assert!(s.execute("prefs.set", &json!({"key": key, "value": true})).is_err(), "there is no setting {key}");
    }
}

/// User Interface › Direction is Language by default and in preferences saved before it existed. Right to Left, once
/// set, is saved and read back by a new session; a value that is not one of the three is refused and changes nothing.
#[test]
fn direction_defaults_to_language_and_right_to_left_survives_a_restart() {
    assert_eq!(Prefs::default().ui_direction, "language");
    let older: Prefs = serde_json::from_value(json!({"interfaceLanguage": "ar"})).unwrap();
    assert_eq!(older.ui_direction, "language");

    let mut first = Session::new();
    for bad in [json!("auto"), json!(""), json!("right"), json!(true), json!(1)] {
        assert!(first.execute("prefs.set", &json!({"key": "uiDirection", "value": bad})).is_err(), "{bad}");
        assert_eq!(first.prefs.ui_direction, "language", "{bad} left the preference as it was");
    }
    first.execute("prefs.set", &json!({"key": "uiDirection", "value": "rtl"})).unwrap();
    let saved = first.prefs.to_json();
    assert_eq!(saved["uiDirection"], "rtl");

    let mut restarted = Session::new();
    restarted.apply_prefs(serde_json::from_value(saved).unwrap());
    assert_eq!(restarted.execute("prefs.get", &json!({"key": "uiDirection"})).unwrap(), json!("rtl"));
    restarted.execute("prefs.reset", &json!({"category": "User Interface"})).unwrap();
    assert_eq!(restarted.prefs.ui_direction, "language");
}
