//! Transparency Flattener Presets (M3.93): built-in presets stay as they are, saved presets are
//! made, changed, renamed and deleted, travel through export/import and persist with the
//! preferences.

use serde_json::{Value, json};

use crate::cmd::{FlattenOptions, FlattenerPreset};
use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

fn names(s: &mut Session) -> Vec<(String, bool)> {
    let list = run(s, "flattener.presets.list", json!({}));
    list["presets"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap().to_string(), p["builtIn"].as_bool().unwrap())).collect()
}

#[test]
fn built_in_presets_are_listed_and_protected() {
    let mut s = Session::new();
    let builtin = [("High Resolution", true), ("Medium Resolution", true), ("Low Resolution", true)].map(|(n, b)| (n.to_string(), b));
    assert_eq!(names(&mut s), builtin);
    for name in ["High Resolution", "medium", "LOW"] {
        assert!(s.execute("flattener.presets.save", &json!({"name": name, "balance": 10})).is_err(), "{name} changed");
        assert!(s.execute("flattener.presets.delete", &json!({ "name": name })).is_err(), "{name} deleted");
    }
    assert!(s.execute("flattener.presets.delete", &json!({"name": "Nope"})).is_err());
    assert_eq!(FlattenOptions::preset("high"), FlattenOptions::find_preset("High Resolution", &[]));
    assert_eq!(names(&mut s), builtin, "nothing changed");
    // A saved preset can't take a built-in name either.
    run(&mut s, "flattener.presets.save", json!({"name": "Mine"}));
    assert!(s.execute("flattener.presets.save", &json!({"name": "Mine", "newName": "low resolution"})).is_err());
}

#[test]
fn saved_presets_are_made_changed_renamed_and_used() {
    let mut s = Session::new();
    let r = run(&mut s, "flattener.presets.save", json!({"name": "Press", "preset": "high", "balance": 40}));
    assert_eq!((r["name"].as_str(), r["created"].as_bool()), (Some("Press"), Some(true)));
    assert_eq!((r["options"]["balance"].as_f64(), r["options"]["lineArtPpi"].as_f64()), (Some(40.0), Some(1200.0)));
    // A change starts from the preset's own options.
    let r = run(&mut s, "flattener.presets.save", json!({"name": "press", "options": {"antiAlias": false}}));
    assert_eq!(
        (r["created"].as_bool(), r["options"]["balance"].as_f64(), r["options"]["antiAlias"].as_bool()),
        (Some(false), Some(40.0), Some(false))
    );
    assert_eq!(r["name"], "Press", "the saved name keeps its case");
    // Renaming, and names that are taken.
    run(&mut s, "flattener.presets.save", json!({"name": "Press", "newName": "Print"}));
    run(&mut s, "flattener.presets.save", json!({"name": "Other"}));
    assert!(s.execute("flattener.presets.save", &json!({"name": "Print", "newName": "other"})).is_err());
    assert!(s.execute("flattener.presets.save", &json!({"name": "  "})).is_err());
    assert!(s.execute("flattener.presets.save", &json!({"name": "Print", "balance": 101})).is_err(), "options are validated");
    // Unnamed presets are numbered.
    assert_eq!(run(&mut s, "flattener.presets.save", json!({}))["name"], "Flattener Preset 1");
    assert_eq!(run(&mut s, "flattener.presets.save", json!({}))["name"], "Flattener Preset 2");
    let saved: Vec<String> = names(&mut s).into_iter().filter(|n| !n.1).map(|n| n.0).collect();
    assert_eq!(saved, ["Print", "Other", "Flattener Preset 1", "Flattener Preset 2"]);
    // Anywhere options are taken, a saved preset works by name.
    let o = s.flatten_options(&json!({"preset": "PRINT"})).unwrap();
    assert_eq!((o.balance, o.line_art_ppi, o.anti_alias), (40.0, 1200.0, false));
    assert!(s.flatten_options(&json!({"preset": "Gone"})).is_err());
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}))["id"].clone();
    run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [id], "preset": "Print"}));
    assert_eq!(r["options"]["balance"], 40.0);
    assert_eq!(run(&mut s, "flattener.presets.delete", json!({"name": "print"}))["deleted"], "Print");
    assert!(s.execute("object.flattenTransparency", &json!({"preset": "Print"})).is_err());
}

#[test]
fn presets_round_trip_through_export_and_import() {
    let mut s = Session::new();
    assert!(s.execute("flattener.presets.export", &json!({})).is_err(), "nothing saved to export");
    run(&mut s, "flattener.presets.save", json!({"name": "A", "preset": "low", "clipComplexRegions": true}));
    run(&mut s, "flattener.presets.save", json!({"name": "B", "balance": 0}));
    let saved = s.prefs.flattener_presets.clone();
    let out = run(&mut s, "flattener.presets.export", json!({}));
    assert_eq!(out["count"], 2);
    let data = out["data"].as_str().unwrap().to_string();
    for n in ["A", "B"] {
        run(&mut s, "flattener.presets.delete", json!({ "name": n }));
    }
    assert_eq!(run(&mut s, "flattener.presets.import", json!({ "data": data }))["imported"], json!(["A", "B"]));
    assert_eq!(s.prefs.flattener_presets, saved, "the same presets come back");
    // Names in use get a number, unless the import replaces them.
    assert_eq!(run(&mut s, "flattener.presets.import", json!({ "data": data }))["imported"], json!(["A 2", "B 2"]));
    run(&mut s, "flattener.presets.save", json!({"name": "A", "balance": 55}));
    run(&mut s, "flattener.presets.import", json!({"data": data, "replace": true}));
    assert_eq!(s.prefs.flattener_presets[0], saved[0]);
    assert_eq!(s.prefs.flattener_presets.len(), 4);
    // Built-in presets export by id or name, and import as saved copies.
    let b64 = {
        let out = run(&mut s, "flattener.presets.export", json!({"names": ["high", "Medium Resolution"]}));
        assert_eq!(out["count"], 2);
        vectorcraft_format::base64_encode(out["data"].as_str().unwrap().as_bytes())
    };
    let r = run(&mut s, "flattener.presets.import", json!({ "dataBase64": b64 }));
    assert_eq!(r["imported"], json!(["High Resolution 2", "Medium Resolution 2"]));
    assert_eq!(s.flatten_options(&json!({"preset": "High Resolution 2"})).unwrap(), FlattenOptions::preset("high").unwrap());
    // Files on disk, and what isn't a presets file.
    let path = std::env::temp_dir().join(format!("vc-flattener-{}.{}", std::process::id(), crate::cmd::flatten::PRESET_FORMAT));
    let path = path.to_string_lossy().to_string();
    assert_eq!(run(&mut s, "flattener.presets.export", json!({"names": ["A"], "path": path}))["count"], 1);
    assert_eq!(run(&mut s, "flattener.presets.import", json!({ "path": path }))["imported"], json!(["A 3"]));
    let _ = std::fs::remove_file(&path);
    assert!(s.execute("flattener.presets.export", &json!({"names": ["Nope"]})).is_err());
    for bad in [json!({"data": "{}"}), json!({"data": "not json"}), json!({"data": "{\"format\": \"other\", \"presets\": []}"}), json!({})] {
        assert!(s.execute("flattener.presets.import", &bad).is_err(), "{bad}");
    }
    let wild = json!({"format": "vcflattener", "presets": [{"name": "Wild", "options": {"lineArtPpi": 99999}}]}).to_string();
    assert!(s.execute("flattener.presets.import", &json!({ "data": wild })).is_err(), "out-of-range values are rejected");
}

/// A preset whose file has options that no preset has is imported with the others, and the answer
/// names each unknown option once.
#[test]
fn an_import_names_the_options_that_no_preset_has() {
    let file = |presets: Value| json!({ "data": json!({"format": "vcflattener", "presets": presets}).to_string() });
    let mut s = Session::new();
    let presets = json!([
        {"name": "Press", "options": {"balance": 40, "lineArtPPI": 1200, "overprintMode": {"on": [1, 2]}}},
        {"name": "Web", "options": {"gradientPpi": 144}},
        // An option of the exports alone, which a preset does not hold.
        {"name": "Plates", "options": {"inkImages": true}},
    ]);
    let r = run(&mut s, "flattener.presets.import", file(presets));
    assert_eq!(r["imported"], json!(["Press", "Web", "Plates"]));
    let [press, plates] = r["warnings"].as_array().unwrap().as_slice() else { panic!("two presets with unknown options: {r}") };
    let (press, plates) = (press.as_str().unwrap(), plates.as_str().unwrap());
    for name in ["`Press`", "`lineArtPPI`", "`overprintMode`"] {
        assert_eq!(press.matches(name).count(), 1, "{name}: {press}");
    }
    assert!(!press.contains("balance"), "{press}");
    assert!(plates.contains("`Plates`") && plates.contains("`inkImages`"), "{plates}");
    let medium = FlattenOptions::default();
    let options = |name: &str| s.flattener_preset(name).unwrap().options;
    assert_eq!(options("Press"), FlattenOptions { balance: 40.0, ..medium.clone() });
    assert_eq!(options("Web"), FlattenOptions { gradient_ppi: 144.0, ..medium.clone() });
    assert_eq!(options("Plates"), medium);

    // A file with known options alone gives no warnings.
    let r = run(&mut s, "flattener.presets.import", file(json!([{"name": "Plain", "options": {"balance": 10}}, {"name": "Bare"}])));
    assert_eq!(r, json!({"imported": ["Plain", "Bare"]}));
    // A warning names the preset as it is saved: numbered where its name is in use, or replaced.
    let again = json!({"format": "vcflattener", "presets": [{"name": "PLAIN", "options": {"other": 1}}]}).to_string();
    for (replace, name) in [(false, "PLAIN 2"), (true, "Plain")] {
        let r = run(&mut s, "flattener.presets.import", json!({"data": again, "replace": replace}));
        assert_eq!(r["imported"], json!([name]));
        let warning = r["warnings"][0].as_str().unwrap();
        assert!(warning.contains(&format!("`{name}`")), "{warning}");
    }
    // A bad value refuses the file, with an unknown option too.
    let saved = s.prefs.flattener_presets.clone();
    let bad = file(json!([{"name": "Bad", "options": {"balance": "high", "other": 1}}]));
    s.execute("flattener.presets.import", &bad).unwrap_err();
    assert_eq!(s.prefs.flattener_presets, saved);
}

/// The warnings of a file with a great number of unknown options, and with long names, stay short.
#[test]
fn an_import_names_a_bounded_number_of_unknown_options() {
    let warnings = |presets: usize, options: usize, name: &str| {
        let unknown: serde_json::Map<String, Value> = (0..options).map(|i| (format!("{name}{i:03}"), json!(i))).collect();
        let presets: Vec<Value> = (0..presets).map(|i| json!({"name": format!("P{i}"), "options": unknown})).collect();
        let count = presets.len();
        let data = json!({"format": "vcflattener", "presets": presets}).to_string();
        let r = run(&mut Session::new(), "flattener.presets.import", json!({ "data": data }));
        assert_eq!(r["imported"].as_array().map(Vec::len), Some(count));
        r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let all = &warnings(1, 20, "x")[0];
    assert!(all.contains("`x019`") && !all.contains("more"), "{all}");
    let cut = &warnings(1, 23, "x")[0];
    let (_, after) = cut.split_once("`x019`").unwrap();
    assert!(after.contains('3') && !after.contains("`x020`"), "{cut}");
    assert_eq!(warnings(20, 1, "x").len(), 20);
    let many = warnings(25, 1, "x");
    assert_eq!(many.len(), 21);
    assert!(many[20].contains('5'), "{}", many[20]);
    let long = &warnings(1, 1, &"é".repeat(5000))[0];
    assert!(long.chars().count() < 200, "{} characters", long.chars().count());
}

#[test]
fn an_import_skips_an_unknown_number_outside_float_range() {
    let mut s = Session::new();
    let data = r#"{"format":"vcflattener","presets":[{"name":"Press","options":{"futureNumber":1e400,"balance":40}}]}"#;
    let r = run(&mut s, "flattener.presets.import", json!({"data": data}));
    assert_eq!(r["imported"], json!(["Press"]));
    assert_eq!(r["warnings"], json!(["Flattener preset `Press` was imported without its unknown options: `futureNumber`"]));
    assert_eq!(s.flattener_preset("Press").unwrap().options, FlattenOptions { balance: 40.0, ..FlattenOptions::default() });
}

/// A file can write a preset's options as a list of values, which has no names to warn about.
#[test]
fn an_import_reads_options_written_as_a_list() {
    let mut s = Session::new();
    let data = json!({"format": "vcflattener", "presets": [
        {"name": "Empty", "options": []},
        {"name": "Press", "options": [40, 600]},
        {"name": "Web", "options": {"futureNumber": 1}},
    ]});
    let r = run(&mut s, "flattener.presets.import", json!({"data": data.to_string()}));
    assert_eq!(r["imported"], json!(["Empty", "Press", "Web"]));
    assert_eq!(r["warnings"], json!(["Flattener preset `Web` was imported without its unknown options: `futureNumber`"]));
    assert_eq!(s.flattener_preset("Empty").unwrap().options, FlattenOptions::default());
    let listed = FlattenOptions { balance: 40.0, line_art_ppi: 600.0, ..FlattenOptions::default() };
    assert_eq!(s.flattener_preset("Press").unwrap().options, listed);
}

#[test]
fn preset_imports_reject_a_non_boolean_replace_without_changing_preferences() {
    for (commands, mut settings) in [
        ("flattener.presets", json!({})),
        ("print.presets", json!({})),
        ("pdf.preset", json!({})),
        ("document.exportPresets", json!({"settings": {"formats": [{"format": "png", "scale": 2}], "prefix": "a-"}})),
    ] {
        let mut s = Session::new();
        settings["name"] = json!("Preset");
        run(&mut s, &format!("{commands}.save"), settings);
        let exported = run(&mut s, &format!("{commands}.export"), json!({}));
        let data = exported["data"].as_str().unwrap();
        let before = serde_json::to_value(&s.prefs).unwrap();

        let import = format!("{commands}.import");
        for replace in [json!("true"), Value::Null] {
            let err = s.execute(&import, &json!({"data": data, "replace": replace})).unwrap_err();
            assert!(err.to_string().contains("`replace`"), "{import} with replace {replace}: {err}");
            assert_eq!(serde_json::to_value(&s.prefs).unwrap(), before, "{import} with replace {replace} changed saved preferences");
        }
    }
}

#[test]
fn print_and_pdf_preset_imports_number_repeated_accented_names_separately() {
    for commands in ["print.presets", "pdf.preset"] {
        let mut s = Session::new();
        run(&mut s, &format!("{commands}.save"), json!({"name": "Preset"}));
        let exported = run(&mut s, &format!("{commands}.export"), json!({}));
        let mut file: Value = serde_json::from_str(exported["data"].as_str().unwrap()).unwrap();
        let mut preset = file["presets"][0].take();
        file["presets"] = ["É", "É", "é", "é"]
            .into_iter()
            .map(|name| {
                preset["name"] = json!(name);
                preset.clone()
            })
            .collect();
        let import = format!("{commands}.import");
        let reply = run(&mut Session::new(), &import, json!({"data": file.to_string()}));
        assert_eq!(reply["imported"], json!(["É", "É 2", "é", "é 2"]), "{import}");
    }
}

#[test]
fn replacing_a_flattener_preset_updates_only_the_first_case_insensitive_match() {
    let mut s = Session::new();
    s.prefs.flattener_presets = vec![
        FlattenerPreset { name: "Twin".into(), options: FlattenOptions { balance: 10.0, ..Default::default() } },
        FlattenerPreset { name: "twin".into(), options: FlattenOptions { balance: 20.0, ..Default::default() } },
    ];
    let mut expected = s.prefs.flattener_presets.clone();
    expected[0].options.balance = 30.0;

    let data = json!({"format": "vcflattener", "presets": [{"name": "TWIN", "options": expected[0].options}]}).to_string();
    run(&mut s, "flattener.presets.import", json!({"data": data, "replace": true}));
    assert_eq!(s.prefs.flattener_presets, expected);
}

/// A name repeated in the file, in any case, is numbered past the names in use, or replaced each
/// time it comes.
#[test]
fn a_file_that_repeats_a_preset_name_is_numbered_or_replaced_in_order() {
    let mut s = Session::new();
    run(&mut s, "flattener.presets.save", json!({"name": "a 3", "balance": 5}));
    let file = |names: &[&str]| {
        let presets: Vec<Value> = names.iter().enumerate().map(|(i, name)| json!({"name": name, "options": {"balance": 10 + i}})).collect();
        json!({"format": "vcflattener", "presets": presets}).to_string()
    };
    let data = file(&["A", " a ", "A", "High", "high", ""]);
    let first = run(&mut s, "flattener.presets.import", json!({ "data": data }));
    assert_eq!(first["imported"], json!(["A", "a 2", "A 4", "High 2", "high 3", "Flattener Preset"]));

    let data = file(&["A 4", "a 4", "New", "NEW"]);
    let second = run(&mut s, "flattener.presets.import", json!({"data": data, "replace": true}));
    assert_eq!(second["imported"], json!(["A 4", "A 4", "New", "New"]));
    // Only the case of ASCII letters is ignored, so these are two names, each with numbers of its own.
    let accented = run(&mut Session::new(), "flattener.presets.import", json!({ "data": file(&["É", "É", "é", "é"]) }));
    assert_eq!(accented["imported"], json!(["É", "É 2", "é", "é 2"]));
    let saved: Vec<(&str, f64)> = s.prefs.flattener_presets.iter().map(|p| (p.name.as_str(), p.options.balance)).collect();
    let numbered =
        [("a 3", 5.0), ("A", 10.0), ("a 2", 11.0), ("A 4", 11.0), ("High 2", 13.0), ("high 3", 14.0), ("Flattener Preset", 15.0), ("New", 13.0)];
    assert_eq!(saved, numbered);
}

#[test]
fn saved_presets_persist_with_the_preferences() {
    let mut s = Session::new();
    // Preferences saved before presets existed load without any.
    let old = json!({"keyboardIncrement": 2.0});
    assert!(serde_json::from_value::<Prefs>(old).unwrap().flattener_presets.is_empty());
    assert!(Prefs::default().to_json().get("flattenerPresets").is_none(), "nothing saved while there are none");
    run(&mut s, "flattener.presets.save", json!({"name": "Keep", "gradientPpi": 72}));
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let back: Prefs = serde_json::from_str(&saved).unwrap();
    assert_eq!(back.flattener_presets, [FlattenerPreset { name: "Keep".into(), options: s.flatten_options(&json!({"preset": "Keep"})).unwrap() }]);
    let mut t = Session::new();
    t.apply_prefs(back);
    assert_eq!(t.flatten_options(&json!({"preset": "keep"})).unwrap().gradient_ppi, 72.0);
    // They aren't a preference key, and resetting the preferences keeps them.
    assert!(t.execute("prefs.set", &json!({"key": "flattenerPresets", "value": []})).is_err());
    run(&mut t, "prefs.reset", json!({}));
    assert_eq!(t.prefs.flattener_presets.len(), 1);
    assert_eq!(run(&mut t, "prefs.get", json!({}))["prefs"]["flattenerPresets"][0]["name"], "Keep");
}
