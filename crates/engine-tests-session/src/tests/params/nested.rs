//! A live call refuses an unknown key inside an object of its params, and a number outside the range of an effect's
//! parameter. Saved steps, saved documents and edits that give back a stored value keep both.
use vectorcraft_plugins::wat as tpl;

use super::limits::state;
use super::*;

/// The commands that give an effect its parameters, with the params of a call for `effect`. The last one edits the
/// effect at index 0 of the selected object.
fn effect_calls(effect: &str, params: &Value) -> [(&'static str, Value); 3] {
    [
        ("effect.apply", json!({"effect": effect, "params": params})),
        ("appearance.addEffect", json!({"effect": effect, "params": params})),
        ("effect.setParams", json!({"index": 0, "params": params})),
    ]
}

/// The parameters stored for the effect at index 0 of the first object of `doc`.
fn stored(doc: &crate::Document) -> Value {
    doc.layers[0].children().unwrap()[0].appearance.effects[0].params.clone()
}

/// A parameter of an effect takes both ends of its range, and nothing past them, from each command.
#[test]
fn an_effect_number_outside_its_range_is_refused() {
    let (mut s, _) = square();
    for (effect, key, low, high) in [
        ("path.offsetPath", "offset", -100_000.0, 100_000.0),
        ("path.offsetPath", "miterLimit", 1.0, 500.0),
        ("distort.zigZag", "size", -10_000.0, 10_000.0),
        ("distort.roughen", "size", 0.0, 10_000.0),
        ("distort.transform", "scaleH", -100_000.0, 100_000.0),
        ("stylize.dropShadow", "opacity", 0.0, 100.0),
        ("stylize.scribble", "curviness", 0.0, 100.0),
        ("blur.gaussian", "radius", 0.0, 1000.0),
        ("blur.radial", "amount", 1.0, 100.0),
        ("sharpen.unsharpMask", "threshold", 0.0, 255.0),
        ("adjust.hueSaturation", "hue", -360.0, 360.0),
        ("warp.arc", "horizontal", -100.0, 100.0),
        ("warp.arc", "vertical", -100.0, 100.0),
        ("pixelate.colorHalftone", "channel2", -360.0, 360.0),
        ("pixelate.colorHalftone", "channel3", -360.0, 360.0),
        ("pixelate.colorHalftone", "channel4", -360.0, 360.0),
    ] {
        s.execute("effect.apply", &json!({"effect": effect})).unwrap();
        let before = state(&s);
        for value in [low, high] {
            for (command, call) in effect_calls(effect, &json!({key: value})) {
                s.check_params(command, &call).unwrap_or_else(|e| panic!("{command} {effect} {key} {value}: {e}"));
            }
        }
        for value in [low - 0.5, high + 0.5, -1e308, 1e308] {
            for (command, call) in effect_calls(effect, &json!({key: value})) {
                let e = s.execute(command, &call).unwrap_err();
                assert!(matches!(e, EngineError::BadParams { .. }), "{command} {effect} {key} {value}: {e}");
                assert!(e.to_string().contains(&format!("`{key}` must be from {low} to {high}")), "{command} {effect} {key} {value}: {e}");
                assert_eq!(state(&s), before, "{command} {effect} {key} {value}");
            }
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A batch with one number outside an effect's range changes nothing, also when a step edits the effect that an earlier
/// step added.
#[test]
fn a_batch_with_an_effect_number_outside_its_range_changes_nothing() {
    let (mut s, _) = square();
    let before = state(&s);
    let [(apply, good), ..] = effect_calls("path.offsetPath", &json!({"miterLimit": 500}));
    let [(_, bad), _, (edit, bad_edit)] = effect_calls("path.offsetPath", &json!({"miterLimit": 0.5}));
    let good = json!({"command": apply, "params": good});
    for step in [json!({"command": apply, "params": bad}), json!({"command": edit, "params": bad_edit})] {
        let e = s.execute("command.batch", &json!({"commands": [good, step]})).unwrap_err().to_string();
        assert!(e.contains("`miterLimit` must be from 1 to 500"), "{step}: {e}");
        assert_eq!(state(&s), before, "{step}");
    }
}

/// Apply as Filter refuses a misspelled key and a number outside the range of its color adjustment, as a call and as a
/// later step of a batch, and a saved step with either one plays.
#[test]
fn a_filter_checks_the_parameters_of_its_adjustment() {
    const FILTER: &str = "addon.color.filter";
    let (mut s, id) = square();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = state(&s);
    let brightness = |value: f64| json!({"effect": "adjust.brightnessContrast", "params": {"brightness": value}});
    for end in [-100.0, 100.0] {
        s.check_params(FILTER, &brightness(end)).unwrap_or_else(|e| panic!("{end}: {e}"));
    }
    let misspelled = json!({"effect": "adjust.hueSaturation", "params": {"hu": 90, "hue": 120}});
    let good = json!({"command": FILTER, "params": {"effect": "addon.color.invert"}});
    for (bad, message) in [
        (&misspelled, "did you mean `hue`?"),
        (&brightness(100.5), "`brightness` must be from -100 to 100"),
        (&brightness(-1e308), "`brightness` must be from -100 to 100"),
    ] {
        let batch = json!({"commands": [good, {"command": FILTER, "params": bad}]});
        for (command, call) in [(FILTER, bad), ("command.batch", &batch)] {
            let e = s.execute(command, call).unwrap_err();
            assert!(matches!(e, EngineError::BadParams { .. }), "{command} {bad}: {e}");
            assert!(e.to_string().contains(message), "{command} {bad}: {e}");
            assert_eq!(state(&s), before, "{command} {bad}");
        }
    }
    let fill = |s: &Session| s.doc().unwrap().doc.node(crate::NodeId(id)).unwrap().appearance.fill_paint().color().unwrap().to_hex();
    s.replay(FILTER, &misspelled).unwrap();
    assert_eq!(fill(&s), "#00ff00");
    // Brightness keeps a channel that is empty or full, so this color has two between them. A number below the range
    // counts as the least one of the range.
    let start = json!({"color": "#804000"});
    s.execute("paint.setFill", &start).unwrap();
    s.execute(FILTER, &brightness(-100.0)).unwrap();
    let darkest = fill(&s);
    assert_ne!(darkest, "#804000");
    s.execute("paint.setFill", &start).unwrap();
    s.replay(FILTER, &brightness(-1e308)).unwrap();
    assert_eq!(fill(&s), darkest);
}

/// A saved step plays with a number outside the range, and a document that holds one opens with it. An edit in either
/// document may give that number back beside a new value, and may not give another one outside the range.
#[test]
fn a_stored_effect_number_outside_its_range_is_kept() {
    let (mut s, _) = square();
    s.replay("effect.apply", &json!({"effect": "path.offsetPath", "params": {"miterLimit": 0.5}})).unwrap();
    assert_eq!(stored(&s.doc().unwrap().doc)["miterLimit"], json!(0.5));
    let file = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    for opened in [false, true] {
        if opened {
            let params = json!({"name": "Old.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&file)});
            s.execute("document.open", &params).unwrap();
            s.execute("select.all", &json!({})).unwrap();
        }
        let before = state(&s);
        let e = s.execute("effect.setParams", &json!({"index": 0, "params": {"miterLimit": 0.6}})).unwrap_err().to_string();
        assert!(e.contains("`miterLimit` must be from 1 to 500"), "opened {opened}: {e}");
        assert_eq!(state(&s), before, "opened {opened}");
        s.execute("effect.setParams", &json!({"index": 0, "params": {"miterLimit": 0.5, "offset": 5}})).unwrap();
        let kept = stored(&s.doc().unwrap().doc);
        assert_eq!((&kept["miterLimit"], kept["offset"].as_f64()), (&json!(0.5), Some(5.0)), "opened {opened}");
    }
    s.replay("effect.setParams", &json!({"index": 0, "params": {"offset": 1e308}})).unwrap();
    assert_eq!(stored(&s.doc().unwrap().doc)["offset"], json!(1e308));
}

/// An edit of two objects may give back a number outside the range only when the effect of each of them has it.
#[test]
fn a_stored_effect_number_outside_its_range_is_not_given_to_another_object() {
    let (mut s, first) = square();
    let second = s.execute("path.create", &json!({"d": "M200 0 L300 0 L300 100 Z"})).unwrap()["id"].as_u64().unwrap();
    for (id, limit) in [(first, 0.5), (second, 4.0)] {
        let call = json!({"ids": [id], "item": null, "effect": "path.offsetPath", "params": {"miterLimit": limit}});
        s.replay("effect.apply", &call).unwrap();
    }
    let edit = |ids: &[u64], params: Value| json!({"ids": ids, "item": null, "index": 0, "params": params});
    for ids in [[first, second], [second, first]] {
        let before = state(&s);
        let e = s.execute("effect.setParams", &edit(&ids, json!({"miterLimit": 0.5}))).unwrap_err().to_string();
        assert!(e.contains("`miterLimit` must be from 1 to 500"), "{ids:?}: {e}");
        assert_eq!(state(&s), before, "{ids:?}");
    }
    s.replay("effect.setParams", &edit(&[second], json!({"miterLimit": 0.5}))).unwrap();
    s.execute("effect.setParams", &edit(&[first, second], json!({"miterLimit": 0.5, "offset": 5}))).unwrap();
    assert_eq!(stored(&s.doc().unwrap().doc)["offset"].as_f64(), Some(5.0));
}

/// An edit can use a tile size within the scaled range while it keeps that range.
/// An edit that supplies a size outside the applicable range is refused without changing the effect.
#[test]
fn a_scaled_tile_size_is_taken_up_to_the_size_it_reached() {
    let (mut s, _) = square();
    s.execute("effect.apply", &json!({"effect": "texture.mosaicTiles", "params": {"tileSize": 60}})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 200, "strokes": true})).unwrap();
    assert_eq!(stored(&s.doc().unwrap().doc)["tileSize"].as_f64(), Some(120.0));
    let before = state(&s);
    let e = s.execute("effect.setParams", &json!({"index": 0, "params": {"tileSize": 110, "_scaled": {}}})).unwrap_err().to_string();
    assert!(e.contains("`tileSize` must be from"), "{e}");
    assert_eq!(state(&s), before);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"tileSize": 110}})).unwrap();
    let before = state(&s);
    let e = s.execute("effect.setParams", &json!({"index": 0, "params": {"tileSize": 121}})).unwrap_err().to_string();
    assert!(e.contains("`tileSize` must be from"), "{e}");
    assert_eq!(state(&s), before);
}

/// A parameter that an effect plug-in doesn't declare is refused with the nearest one it declares. One that an earlier
/// version of the plug-in declared, and that the document stores, may be given back. A saved step plays with any name.
#[test]
fn a_parameter_the_effect_plugin_does_not_declare_is_refused() {
    let id = "test.engine.params.effect";
    let effect = vectorcraft_plugins::effect::effect_id(id);
    let number = r#"{"type":"number","min":0,"max":10,"default":3}"#;
    let (mut s, _) = square();
    let install = |s: &mut Session, params: &str| {
        let wasm = wat::parse_str(tpl::returning(&tpl::manifest(id, "effect", params), r#"{"objects":[]}"#)).unwrap();
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
    };
    install(&mut s, &format!(r#"{{"amount":{number},"old":{number}}}"#));
    s.execute("effect.apply", &json!({"effect": effect, "params": {"amount": 1, "old": 2}})).unwrap();
    install(&mut s, &format!(r#"{{"amount":{number}}}"#));

    let before = state(&s);
    for (params, why) in [
        (json!({"amount": 1, "amout": 4}), "unknown parameter `params.amout`; did you mean `params.amount`?"),
        (json!({"zzzzzzzz": null}), "unknown parameter `params.zzzzzzzz`; `params` takes: amount"),
    ] {
        for (command, call) in effect_calls(&effect, &params) {
            let e = s.execute(command, &call).unwrap_err();
            assert!(matches!(e, EngineError::BadParams { .. }), "{command} {params}: {e}");
            assert!(e.to_string().contains(why), "{command} {params}: {e}");
            assert_eq!(state(&s), before, "{command} {params}");
        }
    }
    let [(apply, with_old), ..] = effect_calls(&effect, &json!({"old": 2}));
    assert!(s.execute(apply, &with_old).is_err_and(|e| e.to_string().contains("`params.old`")), "a new effect has no stored value");
    s.execute("effect.setParams", &json!({"index": 0, "params": {"amount": 5, "old": 2}})).unwrap();
    let kept = stored(&s.doc().unwrap().doc);
    assert_eq!((kept["amount"].as_f64(), kept["old"].as_f64()), (Some(5.0), Some(2.0)));
    for (command, call) in effect_calls(&effect, &json!({"amout": 4})) {
        s.replay(command, &call).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// A batch step that applies the effect of a plug-in which an earlier step replaces takes the parameters of the new
/// version, and is refused with one that only the version before it took.
#[test]
fn a_batch_checks_an_effect_against_the_version_an_earlier_step_installs() {
    let id = "test.engine.params.replaced";
    let effect = vectorcraft_plugins::effect::effect_id(id);
    let (mut s, _) = square();
    let install = |name: &str| {
        let params = json!({name: {"type": "number", "min": 0, "max": 10, "default": 3}}).to_string();
        let wasm = wat::parse_str(tpl::returning(&tpl::manifest(id, "effect", &params), r#"{"objects":[]}"#)).unwrap();
        json!({"command": "plugin.install", "params": {"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true}})
    };
    for command in ["effect.apply", "appearance.addEffect"] {
        let batch = |name: &str| {
            let apply = json!({"command": command, "params": {"effect": effect, "params": {name: 1}}});
            json!({"commands": [install("after"), apply]})
        };
        s.execute("command.batch", &json!({"commands": [install("before")]})).unwrap();
        let before = state(&s);
        let e = s.execute("command.batch", &batch("before")).unwrap_err().to_string();
        assert!(e.contains("batch step 1") && e.contains("unknown parameter `params.before`"), "{command}: {e}");
        assert_eq!(state(&s), before, "{command}");
        s.execute("command.batch", &json!({"commands": [install("before")]})).unwrap();
        s.execute("command.batch", &batch("after")).unwrap_or_else(|e| panic!("{command}: {e}"));
        assert_eq!(stored(&s.doc().unwrap().doc)["after"].as_f64(), Some(1.0), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// A batch step after a preference step is checked before the batch runs, except when the preference step can change the
/// Additional Plug-ins Folder.
#[test]
fn a_batch_checks_an_effect_first_after_a_preference_that_changes_no_plugin() {
    let id = "test.engine.params.preference";
    let effect = vectorcraft_plugins::effect::effect_id(id);
    let (mut s, _) = square();
    let manifest = tpl::manifest(id, "effect", r#"{"amount":{"type":"number","min":0,"max":10,"default":3}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    for (command, params, waits) in [
        ("prefs.set", json!({"key": "pdfTextAs", "value": "outlines"}), false),
        ("prefs.set", json!({"values": {"pdfTextAs": "outlines"}}), false),
        ("prefs.reset", json!({"category": "File Handling"}), false),
        ("prefs.set", json!({"key": "pluginsFolder", "value": ""}), true),
        ("prefs.set", json!({"values": {"pluginsFolder": ""}}), true),
        ("prefs.reset", json!({"category": "plug-ins & scratch disks"}), true),
        ("prefs.reset", json!({}), true),
    ] {
        let apply = json!({"command": "effect.apply", "params": {"effect": effect, "params": {"amout": 1}}});
        let checked = check_params("command.batch", &json!({"commands": [{"command": command, "params": params}, apply]}));
        assert_eq!(checked.is_ok(), waits, "{command} {params}: {checked:?}");
    }
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// The `settings` of each print command take the keys of the print settings, in the objects and the inks inside them
/// too. `printerOptions` takes any name, as the printer's driver names them.
#[test]
fn an_unknown_print_setting_is_refused() {
    for command in ["print.setup", "print.preview", "file.print", "print.presets.save", "print.tiling"] {
        for (settings, key, near) in [
            (json!({"copies": 2, "copis": 2}), "settings.copis", "settings.copies"),
            (json!({"marks": {"trim": true, "trimm": true}}), "settings.marks.trimm", "settings.marks.trim"),
            (
                json!({"output": {"inks": [{"name": "Cyan"}, {"name": "Black", "frequancy": 60}]}}),
                "settings.output.inks[1].frequancy",
                "settings.output.inks[1].frequency",
            ),
        ] {
            let want = format!("unknown parameter `{key}`; did you mean `{near}`?");
            assert_eq!(refusal(command, json!({"settings": settings})), want, "{command} {settings}");
        }
        for settings in [json!({"printerOptions": {"AnyName": "On"}}), json!({"advanced": {"bitmapResolution": 300}}), json!({})] {
            check_params(command, &json!({"settings": settings})).unwrap_or_else(|e| panic!("{command} {settings}: {e}"));
        }
    }
    let (mut s, _) = square();
    let before = state(&s);
    let call = json!({"settings": {"copies": 2, "marks": {"trimm": true}}});
    s.execute("print.setup", &call).unwrap_err();
    assert_eq!(state(&s), before);
    s.replay("print.setup", &call).unwrap();
    assert_eq!(s.doc().unwrap().doc.print_setup.as_ref().map(|set| set["copies"].clone()), Some(json!(2)));
}

/// The `colorTable` of a web export takes the keys of a color table. The keys of its `shifted` are colors.
#[test]
fn an_unknown_color_table_key_is_refused() {
    let table = json!({"transparent": ["#ffffff"], "transparant": ["#ff0000"]});
    for command in ["document.exportForWeb", "document.exportForWeb.preview", "document.exportForWeb.saveColorTable", "webExport.loadColorTable"] {
        assert_eq!(
            refusal(command, json!({"format": "gif", "colorTable": table})),
            "unknown parameter `colorTable.transparant`; did you mean `colorTable.transparent`?",
            "{command}"
        );
        let shifted = json!({"format": "gif", "colorTable": {"shifted": {"#112233": "#445566"}}});
        check_params(command, &shifted).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    assert_eq!(
        refusal("webExport.presets.save", json!({"name": "Mine", "settings": {"colorTable": table}})),
        "unknown parameter `settings.colorTable.transparant`; did you mean `settings.colorTable.transparent`?"
    );
    let (mut s, _) = square();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let call = json!({"format": "gif", "colorTable": {"transparant": ["#ff0000"]}});
    let e = s.execute("document.exportForWeb", &call).unwrap_err().to_string();
    assert!(e.contains("`colorTable.transparant`"), "{e}");
    s.replay("document.exportForWeb", &call).unwrap();
}
