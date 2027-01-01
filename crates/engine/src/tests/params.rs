//! The params descriptions name the keys their commands accept (#1442).

use serde_json::{Value, json};

use crate::cmd::params::{accepted_keys, check_params, doc_keys, left_out, named_ids};
use crate::{EngineError, Session, command_specs, find_command};

include!("support/params.rs");

/// A `…` entry leaves out only keys that the commands it names take: a misspelled one after `without` would leave the
/// key in the entry.
#[test]
fn an_entry_leaves_out_only_keys_of_the_commands_it_names() {
    let (mut left, mut unknown) = (vec![], vec![]);
    for spec in command_specs() {
        for more in doc_keys(spec.params).unwrap().more {
            let named: Vec<_> = named_ids(more).filter_map(find_command).collect();
            if named.is_empty() {
                continue;
            }
            let keys: Vec<&str> = named.iter().filter_map(|c| accepted_keys(c.params)).flatten().collect();
            let (known, other): (Vec<_>, Vec<_>) = left_out(more).map(|key| (spec.id, key)).partition(|(_, key)| keys.contains(key));
            left.extend(known);
            unknown.extend(other);
        }
    }
    assert!(left.contains(&("webExport.settings", "path")), "{left:?}");
    assert!(unknown.is_empty(), "{unknown:?}");
}

/// The check passes each key `document.formats` lists, each key a command's own description names,
/// and each field of the PDF settings and the flattener options. A key an encoder reads that none
/// of these names is outside this test.
#[test]
fn export_options_pass_every_listed_key() {
    use crate::cmd::fileio::{FORMATS, dxf, eps, pdf::OPTIONS};
    for f in FORMATS.iter().filter(|f| f.write) {
        for o in f.options {
            let params = json!({"format": f.id, o.name: null});
            assert!(check_params("document.export", &params).is_ok(), "{params}");
        }
    }
    for (id, options) in [("document.exportEps", eps::OPTIONS), ("document.exportDxf", dxf::OPTIONS), ("document.exportPdf", OPTIONS)] {
        for o in options {
            assert!(check_params(id, &json!({o.name: null})).is_ok(), "{id} {}", o.name);
        }
    }
    let exports =
        ["document.export", "document.exportSelection", "document.serialize", "document.exportPdf", "document.exportEps", "document.exportDxf"];
    let no_file = ["document.pdfSettings", "pdf.preset.save"];
    for id in exports {
        // An export reads these two when it writes over the file a lossy document came from.
        check_params(id, &json!({"path": "a", "acknowledgeLoss": true})).unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    // The PDF settings and a preset take the options of document.exportPdf, and write no file.
    for (id, key) in no_file.into_iter().flat_map(|id| ["path", "format", "acknowledgeLoss"].map(|key| (id, key))) {
        let e = refusal(id, json!({key: null}));
        assert!(e.starts_with(&format!("unknown parameter `{key}`")), "{id}: {e}");
    }
    for id in exports.into_iter().chain(no_file) {
        let keys = doc_keys(find_command(id).unwrap().params).unwrap().keys;
        let refused: Vec<&str> = keys.into_iter().filter(|key| check_params(id, &json!({*key: null})).is_err()).collect();
        // `document.exportPdf`'s description explains the page boxes as `BleedBox = …` between its
        // keys, which reads as two more keys.
        let prose = if id == "document.exportPdf" { vec!["BleedBox", "MediaBox"] } else { vec![] };
        assert_eq!(refused, prose, "{id} names and refuses these");
    }
    let settings = crate::cmd::fileio::pdf::settings_value(&vectorcraft_pdf::PdfSettings::default()).unwrap();
    for key in settings.as_object().unwrap().keys() {
        assert!(OPTIONS.iter().any(|o| o.name == key), "document.formats doesn't list the PDF option `{key}`");
    }
    let mut every = settings;
    every["flattener"] = serde_json::to_value(crate::cmd::flatten::FlattenOptions::default()).unwrap();
    every["security"]["openPassword"] = json!("a");
    every["security"]["permissionsPassword"] = json!("b");
    every["preset"] = json!("High Quality Print");
    for id in ["document.export", "document.exportPdf", "document.pdfSettings", "pdf.preset.save"] {
        check_params(id, &every).unwrap_or_else(|e| panic!("{id}: {e}"));
    }
}

/// A save takes `acknowledgeLoss` as true, false or a list of absolute paths, and an export to the file
/// at its `path` as true or false. Any other value is refused, also for a path that needs no answer.
#[test]
fn a_wrong_acknowledge_loss_is_refused() {
    use crate::cmd::fileio::MAX_ACKNOWLEDGED;
    let file = std::env::temp_dir().join("a.svg").to_string_lossy().into_owned();
    let list = |n: usize| json!(vec![file.as_str(); n]);
    let check = |id: &str, answer: &Value| check_params(id, &json!({"path": "new.svg", "acknowledgeLoss": answer})).map_err(|e| e.to_string());
    let refuses = |id: &str, answer: &Value, says: &str| {
        let e = check(id, answer).unwrap_err();
        assert!(e.contains(says), "{id} {answer}: {e}");
    };
    for id in ["document.save", "file.saveAs", "file.saveCopy", "file.saveAsTemplate"] {
        for answer in [json!(null), json!(false), json!(true), list(0), list(MAX_ACKNOWLEDGED)] {
            assert_eq!(check(id, &answer), Ok(()), "{id}");
        }
        for answer in [json!("true"), json!(1), json!([file, 1]), json!([file, "a.svg"]), list(MAX_ACKNOWLEDGED + 1)] {
            refuses(id, &answer, "`acknowledgeLoss` must be true, false or a list");
        }
    }
    for id in [
        "document.export",
        "document.exportSelection",
        "document.exportPdf",
        "document.exportEps",
        "document.exportDxf",
        "document.exportForOffice",
        "cut.export",
        "file.print",
    ] {
        for answer in [json!(null), json!(false), json!(true)] {
            assert_eq!(check(id, &answer), Ok(()), "{id}");
        }
        for answer in [json!("true"), json!(1), list(1)] {
            refuses(id, &answer, "`acknowledgeLoss` must be true or false");
        }
    }
}

/// A batch with a save or an export whose `acknowledgeLoss` is wrong runs none of its steps.
#[test]
fn a_wrong_acknowledge_loss_stops_a_batch_before_its_first_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let layers = s.doc().unwrap().doc.layers.len();
    let steps = json!([{"command": "layer.new"}, {"command": "document.export", "params": {"format": "svg", "acknowledgeLoss": "true"}}]);
    let e = s.execute("command.batch", &json!({"commands": steps})).unwrap_err().to_string();
    assert!(e.contains("`acknowledgeLoss` must be true or false"), "{e}");
    assert_eq!(s.doc().unwrap().doc.layers.len(), layers, "no layer is added");
}

/// Export for Screens passes each key its description names, each option of a format in a row or
/// in settings, and the built-in presets; `settings` takes the formats a row can write.
#[test]
fn export_for_screens_passes_every_listed_key() {
    use crate::cmd::fileio::{FORMATS, check_screen_settings, screen_export_builtin_presets};
    let id = "document.exportForScreens";
    let keys = doc_keys(find_command(id).unwrap().params).unwrap().keys;
    assert!(keys.len() > 20, "{keys:?}");
    // The keys the check takes are the ones the description names.
    let (mut named, mut taken) = (keys.clone(), crate::cmd::fileio::SCREEN_PARAM_KEYS.to_vec());
    named.sort_unstable();
    taken.sort_unstable();
    assert_eq!(named, taken);
    let refused: Vec<&str> = keys.into_iter().filter(|key| check_params(id, &json!({*key: null})).is_err()).collect();
    assert_eq!(refused, Vec::<&str>::new(), "{id} names and refuses these");
    check_params(id, &json!({"artboard": 0, "openLocation": true})).unwrap();
    let s = Session::new();
    for f in FORMATS.iter().filter(|f| f.write) {
        for o in f.options {
            let row = json!({"formats": [{"format": "png", "scale": 2, "suffix": "", "folder": "x", o.name: null}]});
            check_params(id, &row).unwrap_or_else(|e| panic!("{row}: {e}"));
        }
        let written = check_screen_settings(&s, &json!({"formats": [{"format": f.id}]})).is_ok();
        let settings = json!({"settings": {f.id: {}}});
        assert_eq!(check_params(id, &settings).is_ok(), written, "{settings}");
    }
    for preset in screen_export_builtin_presets() {
        let settings = serde_json::Value::Object(preset.settings);
        check_params(id, &settings).unwrap_or_else(|e| panic!("{}: {e}", preset.name));
        check_params("document.exportPresets.save", &json!({"name": "a", "settings": settings})).unwrap();
    }
}

/// `transparency.set` and `object.setProps` name every key they read. Each refuses any other key, a
/// key that only the other one takes included, as a step of a batch too.
#[test]
fn transparency_set_and_set_props_refuse_an_unknown_key() {
    let value = |key: &str| match key {
        "aligned" | "isolate" | "knockoutShape" | "locked" | "visible" => json!(true),
        "blend" => json!("Multiply"),
        "data" => json!({"pivot": "1,2"}),
        "id" => json!(7),
        "ids" => json!([7]),
        "item" => json!(0),
        "knockout" => json!("on"),
        "meshPoints" => json!([{"id": 7, "index": 0}]),
        "name" => json!("A"),
        "opacity" => json!(50),
        "target" => json!("contents"),
        _ => json!("multiply"),
    };
    let step = |id: &str, params| json!({"commands": [{"command": "select.all", "params": {}}, {"command": id, "params": params}]});
    for (id, takes) in TRANSPARENCY_KEYS {
        let mut named = accepted_keys(find_command(id).unwrap().params).unwrap();
        named.sort_unstable();
        assert_eq!(named, takes, "{id}");
        let others = TRANSPARENCY_KEYS.iter().flat_map(|(_, keys)| keys.iter().copied());
        for key in others.chain(["blendMode", "opacityPct"]) {
            let params = json!({key: value(key)});
            if takes.contains(&key) {
                assert!(check_params(id, &params).is_ok(), "{id} {key}");
                assert!(check_params("command.batch", &step(id, params)).is_ok(), "{id} {key}");
                continue;
            }
            let e = refusal(id, params.clone());
            assert!(e.starts_with(&format!("unknown parameter `{key}`")), "{id}: {e}");
            match check_params("command.batch", &step(id, params)) {
                Err(EngineError::BadParams { cmd, msg }) => assert_eq!((cmd.as_str(), msg), (id, e)),
                other => panic!("{id} {key}: {other:?}"),
            }
        }
    }
}

/// `PAINTS_MESH_POINTS`, which gives a step the version of its action set file, lists every command whose params
/// describe `meshPoints`, except those that move or remove the points.
#[test]
fn every_command_that_paints_mesh_points_is_listed() {
    let edits_points = ["edit.clear", "object.nudge", "path.moveAnchors"];
    let named = |id: &str| doc_keys(find_command(id).unwrap().params).unwrap().keys.contains(&"meshPoints");
    assert_eq!(edits_points.map(named), [true; 3]);
    let mut paints: Vec<&str> = crate::command_specs().iter().map(|c| c.id).filter(|id| !edits_points.contains(id) && named(id)).collect();
    paints.sort_unstable();
    assert_eq!(paints, crate::action_art::PAINTS_MESH_POINTS);
}

/// An effect parameter that only the effect's params description names, with no dialog default,
/// is held to the type the effect reads: the earlier 3D Perspective and light, Scribble's
/// `variation` and an Outline Stroke's `width` are numbers, and a Gaussian Blur's `linear` is true
/// or false. The `style` of Crop Marks is `roman` or `japanese`. Every such key of every effect is
/// listed, or has a check of its own. A key left out keeps its default.
#[test]
fn an_effect_parameter_without_a_default_is_held_to_its_type() {
    use crate::cmd::params::undefaulted_type;
    use vectorcraft_render::effects::{effect_catalog, takes_map_version};
    // Read by checks of their own: a stored texture or a texture to load, a stored texture frame,
    // stored scaled sizes, a Transform's stored raster effects, an SVG filter and its axes, a Warp's or
    // Free Distort's map, the style of Crop Marks, a custom bevel's name and points and the maps a
    // placement gave a Transform effect.
    let own_check = |effect: &str, key: &str| match key {
        "textureImage" | "name" | "xml" => true,
        "axes" => effect == "svg.filter",
        "_textureBasis" => vectorcraft_render::effects::pixel::TEXTURE_BASIS_EFFECTS.contains(&effect),
        "_scaled" => matches!(effect, "texture.mosaicTiles" | "texture.patchwork"),
        "_rasterEffects" => effect == "distort.transform",
        "version" => takes_map_version(effect),
        "style" => effect == "cropMarks",
        "stackOrder" => effect == "distort.transform",
        "bevelName" | "bevelProfile" => matches!(effect, "threeD.extrude" | "threeD.classicExtrude"),
        "moveMap" | "referenceMap" => effect == "distort.transform",
        _ => false,
    };
    let mut unlisted = vec![];
    for e in effect_catalog() {
        for key in doc_keys(e.params).unwrap().keys {
            if e.defaults.get(key).is_none() && undefaulted_type(e.id, key).is_none() && !own_check(e.id, key) {
                unlisted.push(format!("{}.{key}", e.id));
            }
        }
    }
    assert!(unlisted.is_empty(), "parameters without a default or a listed type: {unlisted:?}");
    let apply = |effect: &str, params| json!({"effect": effect, "params": params});
    for (effect, params, why) in [
        ("threeD.revolve", json!({"perspective": true}), "`perspective` must be a number"),
        ("threeD.extrude", json!({"lightAzimuth": "30"}), "`lightAzimuth` must be a number"),
        ("threeD.rotate", json!({"lightElevation": null}), "`lightElevation` must be a number"),
        ("threeD.inflate", json!({"perspective": "50%"}), "`perspective` must be a number"),
        ("path.outlineStroke", json!({"width": "10 pt"}), "`width` must be a number"),
        ("stylize.scribble", json!({"variation": false}), "`variation` must be a number"),
        ("blur.gaussian", json!({"radius": 2, "linear": 1}), "`linear` must be true or false"),
        ("stylize.feather", json!({"radius": 2, "wide": "true"}), "`wide` must be true or false"),
        ("cropMarks", json!({"style": "bogus"}), "`style` must be roman or japanese"),
        ("cropMarks", json!({"style": 1}), "`style` must be roman or japanese"),
        ("cropMarks", json!({"style": null}), "`style` must be roman or japanese"),
        ("distort.transform", json!({"moveMap": [1, 0, 0]}), "`moveMap` must be four finite coefficients [a, b, c, d]"),
        ("distort.transform", json!({"referenceMap": "x"}), "`referenceMap` must be four finite coefficients [a, b, c, d]"),
        ("distort.transform", json!({"scaleSharesSwapped": 1}), "`scaleSharesSwapped` must be true or false"),
        ("distort.transform", json!({"randomSettled": 1}), "`randomSettled` must be true or false"),
        ("distort.twist", json!({"strokeBounds": 1}), "`strokeBounds` must be true or false"),
        ("warp.arc", json!({"strokeBounds": "yes"}), "`strokeBounds` must be true or false"),
    ] {
        assert_eq!(refusal("effect.apply", apply(effect, params.clone())), why, "{effect} {params}");
        assert_eq!(refusal("appearance.addEffect", apply(effect, params.clone())), why, "{effect} {params}");
    }
    for (effect, params) in [
        ("threeD.revolve", json!({"perspective": 40, "lightAzimuth": 30.5, "lightElevation": 0})),
        ("path.outlineStroke", json!({"width": 10})),
        ("stylize.scribble", json!({"variation": 2})),
        ("blur.gaussian", json!({"linear": true})),
        ("stylize.feather", json!({"wide": true})),
        ("blur.gaussian", json!({})),
        ("cropMarks", json!({"style": "japanese"})),
        ("cropMarks", json!({})),
        // What a placement stores can be read and given again.
        ("distort.transform", json!({"moveMap": [1, 0, 0, 1], "scaleSharesSwapped": true, "referenceMap": [0.8, 0.6, -0.6, 0.8]})),
        // So can what an expansion of a placed document stores.
        ("distort.transform", json!({"moveH": 25, "random": false, "randomSettled": true})),
    ] {
        assert!(check_params("effect.apply", &apply(effect, params.clone())).is_ok(), "{effect} {params}");
    }
}
