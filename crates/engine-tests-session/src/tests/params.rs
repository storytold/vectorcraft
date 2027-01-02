//! The params descriptions name the keys their commands accept (#1442).

use serde_json::{Value, json};

use crate::cmd::params::{check_effect_params, check_keys, check_params, doc_keys};
use crate::{EngineError, Session, command_specs, find_command};

mod limits;
mod nested;

include!("../../../engine/src/tests/support/params.rs");

fn keys(doc: &str) -> Vec<&str> {
    doc_keys(doc).unwrap().keys
}

#[test]
fn a_description_names_its_keys() {
    assert_eq!(keys("{} → {id}"), Vec::<&str>::new());
    assert_eq!(
        keys("{x, y, width?: pt=612|\"210 mm\", sides=6, name?|title?: a name (default: Untitled-N)} → {index}"),
        ["x", "y", "width", "sides", "name", "title"]
    );
    // Brackets, quotes and backticks keep their commas and bars; a nested object isn't listed.
    assert_eq!(
        keys("{at: [x, y] (page, not view), stops: [{position: pt, leader?: \", \"}], csv?: a `|, ` in a label is a break, on?: bool}"),
        ["at", "stops", "csv", "on"]
    );
    // Alternatives after a note are keys when they have their own `?` or `:`; else values.
    assert_eq!(
        keys("{steps?: n | distance?: pt | smooth?: bool, spacing?: smooth|steps|distance, path? | data?: text | dataBase64?}"),
        ["steps", "distance", "smooth", "spacing", "path", "data", "dataBase64"]
    );
    let more = doc_keys("{name, …settings as file.new, …the format's options}").unwrap();
    assert_eq!((more.keys, more.more), (vec!["name"], vec!["settings as file.new", "the format's options"]));
    for bad in ["same as paint.setFill", "{a, b", "{opacity? 0..1}", "{path | name+dataBase64}", "{kind?: Group, Path or Type}"] {
        assert!(doc_keys(bad).is_err(), "{bad}");
    }
}

/// Every command's description reads as a params object, so none is left unchecked by accident.
#[test]
fn every_description_parses() {
    let bad: Vec<String> = command_specs().iter().filter_map(|c| doc_keys(c.params).err().map(|e| format!("{}: {e}", c.id))).collect();
    assert!(bad.is_empty(), "{} descriptions don't parse:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn an_unknown_key_is_named_with_the_nearest_accepted_one() {
    assert_eq!(refusal("file.new", json!({"widht": 300})), "unknown parameter `widht`; did you mean `width`?");
    assert_eq!(refusal("file.new", json!({"Width": 300})), "unknown parameter `Width`; did you mean `width`?");
    assert_eq!(refusal("select.none", json!({"zzz": 1})), "unknown parameter `zzz`; the command takes no parameters");
    assert_eq!(
        refusal("shape.line", json!({"x1": 0, "y1": 0, "x2": 5, "y2": 5, "colour": "red"})),
        "unknown parameter `colour`; the command takes: x1, y1, x2, y2, fill, join, joinStart, joinEnd, select"
    );
    for (id, ok) in [
        ("file.new", json!({"width": 300, "title": "a", "artboardLayout": {"anything": 1}})),
        ("file.new", json!({})),
        ("file.new", json!(null)),
        // Keys listed by reference, and any key where the description says so.
        ("file.newPresets.save", json!({"name": "a", "width": 300})),
        ("document.export", json!({"format": "png", "styling": "style"})),
        // Not a command: running it says so.
        ("no.such", json!({"x": 1})),
    ] {
        assert!(check_params(id, &ok).is_ok(), "{id} {ok}");
    }
    assert!(check_keys("x", "{a, …as file.new}", &json!({"a": 1, "width": 2})).is_ok());
    assert!(check_keys("x", "{a, …as file.new}", &json!({"b": 1})).is_err());
}

/// Params that are neither an object nor null are refused with the kind of value they are, also for a command
/// whose switch is checked first.
#[test]
fn params_that_are_not_an_object_are_refused() {
    for (id, params, got) in [
        ("prefs.reset", json!("General"), "a string"),
        ("prefs.reset", json!(["General"]), "an array"),
        ("select.none", json!(5), "a number"),
        ("artboard.rearrange", json!(true), "true or false"),
        ("object.ungroup", json!([]), "an array"),
    ] {
        assert_eq!(refusal(id, params), format!("the params must be an object, not {got}"), "{id}");
    }
    assert!(check_keys("x", "{a}", &json!([])).is_err());
    assert!(check_keys("x", "{a}", &json!(null)).is_ok());
}

/// A command given a string as its params, on its own, as a step of a `command.batch` or as the
/// preview of one, does not run with its defaults, and the batch's other steps do not run.
#[test]
fn a_command_does_not_run_with_params_that_are_not_an_object() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("prefs.set", &json!({"key": "usePreviewBounds", "value": true})).unwrap();
    let before = (s.active().unwrap().doc.clone(), s.active().unwrap().history.undo.len());
    let rectangle = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 10, "height": 10}});
    let reset = json!({"command": "prefs.reset", "params": "General"});
    for (id, params) in [
        ("prefs.reset", json!("General")),
        ("command.batch", json!({"commands": [rectangle, reset]})),
        ("command.batch", json!({"commands": [rectangle], "discard": true, "preview": reset})),
    ] {
        let error = s.execute(id, &params).unwrap_err().to_string();
        assert!(error.contains("`prefs.reset`: the params must be an object, not a string"), "{id} {params}: {error}");
        assert_eq!(s.execute("prefs.get", &json!({"key": "usePreviewBounds"})).unwrap(), json!(true), "{id} {params}: nothing is reset");
        let st = s.active().unwrap();
        assert_eq!((&st.doc, st.history.undo.len()), (&before.0, before.1), "{id} {params}: no step ran");
    }
    // Null params are none given: every category is reset.
    s.execute("command.batch", &json!({"commands": [{"command": "prefs.reset", "params": null}]})).unwrap();
    assert_eq!(s.execute("prefs.get", &json!({"key": "usePreviewBounds"})).unwrap(), json!(false));
}

/// Check the file and folder parameters declared by built-in commands. A key that names part of the document keeps
/// its own type.
#[test]
fn every_command_refuses_a_file_of_the_wrong_type() {
    let mut checked = 0;
    let mut taken = vec![];
    for spec in command_specs() {
        for (key, _) in vectorcraft_engine::cmd::location_keys(spec) {
            checked += 1;
            for wrong in [json!(5), json!({"path": "a.svg"})] {
                if check_params(spec.id, &json!({key: wrong})).is_ok() {
                    taken.push(format!("{} {key}: {wrong}", spec.id));
                }
            }
        }
    }
    assert!(checked > 0);
    assert!(taken.is_empty(), "{taken:?}");
    let list = json!(["a.svg"]);
    for (id, params, says) in [
        ("document.save", json!({"path": list}), "`path` must be a string"),
        ("document.exportPdf", json!({"path": list}), "`path` must be a string"),
        ("file.print", json!({"path": list}), "`path` must be a string"),
        ("document.exportForWeb", json!({"path": list}), "`path` must be a string"),
        ("document.open", json!({"path": 5, "dataBase64": "AAAA"}), "`path` must be a string"),
        ("document.open", json!({"name": 5, "dataBase64": "AAAA"}), "`name` must be a string"),
        ("document.psdInfo", json!({"dataBase64": list}), "`dataBase64` must be a string"),
        ("swatch.library.load", json!({"data": list}), "`data` must be a string"),
        ("dataset.import", json!({"path": "a.csv", "csv": 5}), "`csv` must be a string"),
        ("clipboard.importSvg", json!({"svg": 5, "dataBase64": "AAAA"}), "`svg` must be a string"),
        ("variable.loadLibrary", json!({"path": "a.xml", "xml": 5}), "`xml` must be a string"),
        ("file.place.queue", json!({"paths": "a.svg", "files": []}), "`paths` must be a list"),
    ] {
        assert_eq!(refusal(id, params), says, "{id}");
    }
    for (id, params) in [
        ("symbol.instance.selectPart", json!({"path": [0]})),
        ("document.open", json!({"path": null, "name": "a.svg", "dataBase64": "AAAA"})),
        ("file.place.queue", json!({"paths": list, "files": null})),
        ("object.setProps", json!({"data": {"pivot": "1,2"}})),
        ("plugin.run", json!({"id": "test.plugin", "path": [1, 2], "file": []})),
    ] {
        assert!(check_params(id, &params).is_ok(), "{id} {params}");
    }
}

/// `document.open` reads a null `path` as left out.
#[test]
fn a_null_path_opens_inline_svg() {
    let mut s = Session::new();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#;
    let params = json!({"path": null, "name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    let opened = s.execute("document.open", &params).unwrap();
    assert_eq!(opened["format"], "svg");
    assert_eq!(s.documents().len(), 1);
}

/// A plug-in command takes a number as its `path` when its manifest says so.
#[test]
fn a_plugin_command_uses_its_manifest_type_for_path() {
    let mut s = Session::new();
    let id = "test.engine.params.path";
    let manifest = json!({
        "id": id, "name": "Path Parameter Test", "version": "1", "kind": "filter",
        "commands": [{"id": "count", "label": "Count", "params": {"path": {"type": "number", "min": 0, "max": 10, "default": 0}}}],
    });
    let wasm = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest.to_string(), r#"{"objects":[]}"#)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    let command = find_command(&crate::cmd::plugin::command_id(id, "count")).unwrap();
    assert!(check_params(command.id, &json!({"path": 5})).is_ok());
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// Save with a list as its path writes no file, returns no bytes and leaves the document modified, and a batch with such a
/// step runs none of its steps.
#[test]
fn a_save_does_not_run_with_a_path_that_is_a_list() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let rectangle = json!({"x": 0, "y": 0, "width": 10, "height": 10});
    s.execute("shape.rectangle", &rectangle).unwrap();
    let before = s.active().unwrap().doc.clone();
    let save = json!({"path": ["/x/a.svg"]});
    let steps = json!([{"command": "shape.rectangle", "params": rectangle}, {"command": "document.save", "params": save}]);
    for (id, params) in [("document.save", save), ("command.batch", json!({"commands": steps}))] {
        // The check that runs before a batch's first step refuses it.
        assert!(check_params(id, &params).is_err(), "{id}");
        let error = s.execute(id, &params).unwrap_err().to_string();
        assert!(error.contains("`path` must be a string"), "{id}: {error}");
        let st = s.active().unwrap();
        assert!(st.is_dirty(), "{id}");
        assert_eq!(st.doc, before, "{id}: no step ran");
    }
}

/// A saved Save step with a list as its path is an error and leaves the document's own file as it was.
#[test]
fn a_replayed_save_with_a_path_that_is_a_list_preserves_the_file() {
    let dir = vectorcraft_testkit::TempDir::new("replay-save-path-type");
    let path = dir.join("own.vectorcraft");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let before = std::fs::read(&path).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();

    let error = s.replay("document.save", &json!({"path": [dir.join("x.vectorcraft")]})).unwrap_err().to_string();
    assert!(error.contains("`path` must be a string"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // A key the command doesn't read still passes.
    s.replay("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10, "path": []})).unwrap();
}

/// An export's options: a key no format reads is refused, at the top level and in the PDF objects,
/// under each command that takes them.
#[test]
fn export_options_refuse_a_key_no_format_reads() {
    for id in ["document.export", "document.exportSelection", "document.serialize"] {
        assert_eq!(
            refusal(id, json!({"format": "pdf", "standard": "pdfX4", "noSuchOption": true})),
            "unknown parameter `noSuchOption`; no format takes it (see document.formats)"
        );
        assert_eq!(refusal(id, json!({"format": "pdf", "standardd": "pdfX4"})), "unknown parameter `standardd`; did you mean `standard`?");
        assert_eq!(
            refusal(id, json!({"format": "pdf", "options": {"standard": "pdfX4"}})),
            "unknown parameter `options`; no format takes it (see document.formats)"
        );
    }
    // A command that writes one format refuses another format's option, and says which format.
    for (id, why) in [
        ("document.exportPdf", "PDF doesn't take it"),
        ("document.pdfSettings", "PDF doesn't take it"),
        ("pdf.preset.save", "PDF doesn't take it"),
        ("document.exportEps", "EPS doesn't take it"),
        ("document.exportDxf", "DXF doesn't take it"),
    ] {
        for key in ["noSuchOption", "quality"] {
            assert_eq!(refusal(id, json!({key: 1})), format!("unknown parameter `{key}`; {why} (see document.formats)"));
        }
    }
    assert_eq!(
        refusal("document.exportEps", json!({"flattener": {"balanse": 50}})),
        "unknown parameter `flattener.balanse`; did you mean `flattener.balance`?"
    );
    assert!(refusal("document.exportDxf", json!({"flattener": {}})).contains("DXF doesn't take it"));
    assert!(refusal("document.exportEps", json!({"marks": {}})).contains("EPS doesn't take it"));
    for id in ["document.pdfSettings", "pdf.preset.save"] {
        assert!(refusal(id, json!({"marks": {"useDocumentBleed": true}})).starts_with("unknown parameter `marks.useDocumentBleed`;"), "{id}");
    }
    for (given, message) in [
        (json!({"marks": {"useDocumentBleed": true}}), "unknown parameter `marks.useDocumentBleed`; `marks` takes:"),
        (json!({"bleed": {"useDocumen": true}}), "unknown parameter `bleed.useDocumen`; did you mean `bleed.useDocument`?"),
        (json!({"output": {"intent": "x"}}), "unknown parameter `output.intent`;"),
        (json!({"advanced": {"outlineTxt": true}}), "unknown parameter `advanced.outlineTxt`; did you mean `advanced.outlineText`?"),
        (json!({"security": {"openPasswrd": "x"}}), "unknown parameter `security.openPasswrd`; did you mean `security.openPassword`?"),
        (json!({"compression": {"color": {"dpi": 300}}}), "unknown parameter `compression.color.dpi`;"),
        (json!({"flattener": {"balanse": 50}}), "unknown parameter `flattener.balanse`; did you mean `flattener.balance`?"),
    ] {
        for id in ["document.export", "document.exportPdf"] {
            let got = refusal(id, given.clone());
            assert!(got.starts_with(message), "{id} {given}: {got}");
        }
    }
}

const SAVES: [&str; 4] = ["document.save", "file.saveAs", "file.saveCopy", "file.saveAsTemplate"];

/// A save refuses a key no save format reads, beside the path, in `options` and in the PDF and
/// SVG objects of either, under each save command.
#[test]
fn save_options_refuse_a_key_no_save_format_reads() {
    let why = "no save format takes it (see file.formatOptions)";
    for id in SAVES {
        assert_eq!(refusal(id, json!({"path": "a.pdf", "noSuchOption": true})), format!("unknown parameter `noSuchOption`; {why}"));
        assert_eq!(
            refusal(id, json!({"path": "a.pdf", "options": {"noSuchOption": true}})),
            format!("unknown parameter `options.noSuchOption`; {why}")
        );
        assert_eq!(refusal(id, json!({"compres": true})), "unknown parameter `compres`; did you mean `compress`?");
        assert_eq!(refusal(id, json!({"options": {"compres": true}})), "unknown parameter `options.compres`; did you mean `options.compress`?");
        // An export's own key is not a save's.
        assert_eq!(refusal(id, json!({"path": "a.png", "quality": 80})), format!("unknown parameter `quality`; {why}"));
        for (given, message) in [
            (json!({"path": "a.pdf", "marks": {"useDocumentBleed": true}}), "unknown parameter `marks.useDocumentBleed`; `marks` takes:"),
            (json!({"path": "a.pdf", "options": {"marks": {"x": 1}}}), "unknown parameter `options.marks.x`; `options.marks` takes:"),
            (json!({"path": "a.ai", "bleed": {"useDocumen": true}}), "unknown parameter `bleed.useDocumen`; did you mean `bleed.useDocument`?"),
            // The `svg` object is checked when the save writes no SVG too.
            (json!({"path": "a.pdf", "svg": {"noSuchOption": true}}), "unknown parameter `svg.noSuchOption`; `svg` takes:"),
            (
                json!({"path": "a.pdf", "options": {"svg": {"minfy": true}}}),
                "unknown parameter `options.svg.minfy`; did you mean `options.svg.minify`?",
            ),
        ] {
            let got = refusal(id, given.clone());
            assert!(got.starts_with(message), "{id} {given}: {got}");
        }
        // A key that another format a save writes reads still passes: the save leaves it out.
        for given in [
            json!({"path": "a.svg", "compress": true}),
            json!({"path": "a.pdf", "options": {"preview": true, "styling": "style"}}),
            json!({"path": "a.vectorcraft", "standard": "pdfX4", "marks": {"trim": true}}),
            json!({"path": "a.ai", "acknowledgeLoss": true, "modified": null, "svg": {"minify": true}}),
            json!({"path": "a.svg", "svg": {"styling": "css", "artboard": 0, "useArtboards": true}}),
        ] {
            check_params(id, &given).unwrap_or_else(|e| panic!("{id} {given}: {e}"));
        }
    }
}

/// A save passes each option of each format it writes, beside the path and in `options`, and
/// each key its description names.
#[test]
fn save_options_pass_every_listed_key() {
    use crate::cmd::fileio::{FORMATS, SAVE_FORMATS, TEMPLATE_FORMATS};
    for f in FORMATS.iter().filter(|f| SAVE_FORMATS.contains(&f.id) || TEMPLATE_FORMATS.contains(&f.id)) {
        for o in f.options {
            for params in [json!({"format": f.id, o.name: null}), json!({"format": f.id, "options": {o.name: null}})] {
                for id in SAVES {
                    check_params(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
                }
            }
        }
    }
    for id in SAVES {
        let keys = doc_keys(find_command(id).unwrap().params).unwrap().keys;
        let refused: Vec<&str> = keys.into_iter().filter(|key| check_params(id, &json!({*key: null})).is_err()).collect();
        assert_eq!(refused, Vec::<&str>::new(), "{id} names and refuses these");
    }
}

/// Export for Screens refuses a key it doesn't take, and in its rows and settings a key no format
/// reads, by the row's path; `document.exportPresets.save` checks the rows of its settings.
#[test]
fn export_for_screens_refuses_a_key_no_format_reads() {
    let id = "document.exportForScreens";
    assert!(
        refusal(id, json!({"folder": "out", "noSuchOption": true})).starts_with("unknown parameter `noSuchOption`; the command takes: artboard, ")
    );
    assert_eq!(refusal(id, json!({"subfolder": true})), "unknown parameter `subfolder`; did you mean `subfolders`?");
    let no_format = "no format takes it (see document.formats)";
    for (given, message) in [
        (json!({"formats": [{"format": "png", "noSuchOption": 1}]}), format!("unknown parameter `formats[0].noSuchOption`; {no_format}")),
        (
            json!({"formats": [{"format": "png"}, {"format": "pdf", "marks": {"useDocumentBleed": true}}]}),
            "unknown parameter `formats[1].marks.useDocumentBleed`; `formats[1].marks` takes:".into(),
        ),
        (
            json!({"formats": [{"format": "pdf", "security": {"openPasswrd": "x"}}]}),
            "unknown parameter `formats[0].security.openPasswrd`; did you mean `formats[0].security.openPassword`?".into(),
        ),
        (
            json!({"formats": [{"format": "eps", "flattener": {"balanse": 50}}]}),
            "unknown parameter `formats[0].flattener.balanse`; did you mean `formats[0].flattener.balance`?".into(),
        ),
        (json!({"formats": [{"format": "jpg", "sufix": "@2x"}]}), "unknown parameter `formats[0].sufix`; did you mean `formats[0].suffix`?".into()),
        (json!({"settings": {"pnj": {}}}), "unknown parameter `settings.pnj`; did you mean `settings.png`?".into()),
        (json!({"settings": {"template": {}}}), "unknown parameter `settings.template`; `settings` takes: ".into()),
        (
            json!({"settings": {"png": {"bckground": "white"}}}),
            "unknown parameter `settings.png.bckground`; did you mean `settings.png.background`?".into(),
        ),
        (json!({"settings": {"pdf": {"bleed": {"top": 9, "inner": 1}}}}), "unknown parameter `settings.pdf.bleed.inner`;".into()),
    ] {
        let got = refusal(id, given.clone());
        assert!(got.starts_with(&message), "{given}: {got}");
    }
    let save = "document.exportPresets.save";
    assert_eq!(
        refusal(save, json!({"name": "a", "settings": {"formats": [{"format": "png", "noSuchOption": 1}]}})),
        format!("unknown parameter `settings.formats[0].noSuchOption`; {no_format}")
    );
    assert!(
        refusal(save, json!({"name": "a", "settings": {"settings": {"pdf": {"marks": {"x": 1}}}}}))
            .starts_with("unknown parameter `settings.settings.pdf.marks.x`;")
    );
    assert_eq!(
        refusal(save, json!({"name": "a", "settings": {"formtas": [{"format": "png"}]}})),
        "unknown parameter `settings.formtas`; did you mean `settings.formats`?"
    );
    assert!(
        refusal(save, json!({"name": "a", "settings": {"noSuchOption": true}}))
            .starts_with("unknown parameter `settings.noSuchOption`; `settings` takes: artboard, ")
    );
    // Export Assets takes the same rows and settings, and stores them.
    for asset in ["assets.export", "assets.settings.set"] {
        assert_eq!(
            refusal(asset, json!({"formats": [{"format": "png", "noSuchOption": 1}]})),
            format!("unknown parameter `formats[0].noSuchOption`; {no_format}")
        );
        assert!(refusal(asset, json!({"settings": {"pdf": {"marks": {"x": 1}}}})).starts_with("unknown parameter `settings.pdf.marks.x`;"));
        check_params(asset, &json!({"formats": [{"format": "jpg", "scale": "2x", "quality": 80}]})).unwrap();
    }
    // An exporter plug-in's `params` in a row (its format is a plug-in's: tests/plugin_export.rs).
    check_params(id, &json!({"formats": [{"format": "png", "params": {}}]})).unwrap();
    // Keys the preset leaves out are still Export for Screens params.
    check_params(save, &json!({"name": "a", "settings": {"zip": true, "formats": [{"format": "jpg", "quality": 80}]}})).unwrap();
    // The encoders read Include Artboard Fill and Appearance of Black from a row or a format's
    // settings.
    for given in [
        json!({"formats": [{"format": "png", "includeArtboardFill": false, "richBlack": true}]}),
        json!({"settings": {"png": {"includeArtboardFill": false, "richBlack": true}}}),
    ] {
        check_params(id, &given).unwrap_or_else(|e| panic!("{given}: {e}"));
    }
}

/// A saved row loses the keys Export for Screens refuses in it, inside its object options too, and
/// keeps the others.
#[test]
fn a_saved_row_drops_the_keys_no_format_reads() {
    use crate::cmd::params::drop_unread_row_options;
    let serde_json::Value::Object(mut row) = json!({
        "format": "pdf", "scale": "1x", "noSuchOption": 1, "params": {"x": 1},
        "marks": {"useDocumentBleed": true, "trim": true}, "preset": "High Quality Print",
        "security": {"passwordRequired": true, "noSuchLock": 1}
    }) else {
        panic!("an object")
    };
    drop_unread_row_options(&mut row);
    assert_eq!(
        serde_json::Value::Object(row.clone()),
        json!({
            "format": "pdf", "scale": "1x", "params": {"x": 1}, "marks": {"trim": true}, "preset": "High Quality Print",
            "security": {"passwordRequired": true}
        })
    );
    check_params("document.exportForScreens", &json!({"formats": [row]})).unwrap();
    // Remembered security whose passwords were left out, with one given again.
    let security = json!({"passwordRequired": true, "openPassword": "x"});
    for id in ["document.exportForScreens", "assets.export", "assets.settings.set"] {
        check_params(id, &json!({"formats": [{"format": "pdf", "security": security}], "settings": {"pdf": {"security": security}}})).unwrap();
    }
}

/// `stroke.set` names every key it reads (its own, `item`, and `ids`/`id`/`target`), so a
/// misnamed one is refused instead of answering `objects: 1` with nothing changed.
#[test]
fn stroke_set_refuses_an_unknown_key() {
    let e = refusal("stroke.set", json!({"ids": [7], "width": 0.5}));
    assert!(e.starts_with("unknown parameter `width`") && e.contains("weight"), "{e}");
    for ok in [
        json!({"ids": [7], "weight": 0.5}),
        json!({"id": 7, "weight": 1, "cap": "round", "join": "bevel", "miterLimit": 4, "align": "inside"}),
        json!({"dash": [6, 3], "dashOffset": 1, "alignDashes": true, "startArrow": "Arrow", "endArrow": null, "arrowAlign": "tip"}),
        json!({"profile": "lens", "item": null, "target": "contents"}),
        // `item_target` reads `aligned` for an explicit item.
        json!({"item": 1, "aligned": true, "weight": 2}),
        // What document.inspect reports in strokeOptions reads back unchanged.
        json!({"widthPoints": null, "gradientMode": "within"}),
    ] {
        assert!(check_params("stroke.set", &ok).is_ok(), "{ok}");
    }
}

/// `object.setLiveShape` names every key it reads, and each of its `items` takes `id` and
/// `corners` alone: another key, at the top level, in an item or in a batch step, is refused
/// instead of being ignored.
#[test]
fn set_live_shape_refuses_an_unknown_key() {
    const ID: &str = "object.setLiveShape";
    let e = refusal(ID, json!({"id": 3, "path": [[0, 0], [1, 1]], "radius": 5}));
    assert!(e.starts_with("unknown parameter `path`; the command takes: ") && e.contains("relativeRadii"), "{e}");
    let e = refusal(ID, json!({"radiuss": 5}));
    assert_eq!(e, "unknown parameter `radiuss`; did you mean `radius`?");
    let e = refusal(ID, json!({"items": [{"id": 3, "corners": [0]}, {"id": 4, "corner": [0]}], "radius": 5}));
    assert_eq!(e, "unknown parameter `items[1].corner`; did you mean `items[1].corners`?");
    let e = refusal(ID, json!({"items": [{"id": 3, "radius": 5}]}));
    assert_eq!(e, "unknown parameter `items[0].radius`; the command takes: items[0].id, items[0].corners");
    let step = |params| json!({"commands": [{"command": "select.all", "params": {}}, {"command": ID, "params": params}]});
    for (bad, key) in [(json!({"path": "x"}), "path"), (json!({"items": [{"id": 3, "kind": "chamfer"}]}), "items[0].kind")] {
        match check_params("command.batch", &step(bad.clone())) {
            Err(EngineError::BadParams { cmd, msg }) => {
                assert!(cmd == ID && msg.starts_with(&format!("unknown parameter `{key}`")), "{bad}: {cmd} {msg}")
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
    for ok in [
        json!({"items": [{"id": 3, "corners": [0, 2]}, {"id": 4}], "radius": 5}),
        json!({"corners": [0], "kind": "chamfer", "radius": 2, "relativeRadii": false}),
        json!({"id": 3, "radius": 5}),
        json!({"ids": [3], "sides": 6, "polygonAngle": 15, "polygonRadius": 20, "sideLength": null, "makeSidesEqual": true}),
        json!({"pieStart": 30, "pieEnd": 90, "invertPie": true}),
        json!({"pieEnd": 90, "constrainPie": true}),
        json!({"ids": [3], "lineLength": 72, "lineAngle": 90}),
        json!({"items": null}),
    ] {
        assert!(check_params(ID, &ok).is_ok(), "{ok}");
        assert!(check_params("command.batch", &step(ok.clone())).is_ok(), "{ok}");
    }
}

/// An unknown key beside valid ones changes nothing and records no undo step or journal entry. A
/// saved step with that key still plays, and so does a saved `transparency.set` with a key that only
/// `object.setProps` takes.
#[test]
fn an_unknown_transparency_key_changes_nothing_and_a_saved_step_plays() {
    use vectorcraft_color::BlendMode;
    for (id, _) in TRANSPARENCY_KEYS {
        let (mut s, object) = square();
        let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.journal.len());
        let node = |s: &Session| s.doc().unwrap().doc.node(crate::NodeId(object)).unwrap().clone();
        let before = state(&s);
        let params = json!({"ids": [object], "opacity": 50, "blendMode": "Multiply"});
        let e = s.execute(id, &params).unwrap_err().to_string();
        assert!(e.contains("unknown parameter `blendMode`"), "{id}: {e}");
        assert!(state(&s) == before, "{id}");
        s.replay(id, &params).unwrap();
        assert_eq!((node(&s).opacity, node(&s).blend), (0.5, BlendMode::Normal), "{id}");
        let old = json!({"ids": [object], "opacity": 60, "name": "Old", "aligned": true, "target": "object"});
        assert!(s.execute(id, &old).is_err(), "{id}");
        assert_eq!(node(&s).name, None, "{id}");
        s.replay(id, &old).unwrap();
        assert_eq!((node(&s).opacity, node(&s).name.as_deref()), (0.6, Some("Old")), "{id}");
    }
}

/// `transparency.set` gives `object.setProps` its object-level values without the keys that pick a
/// row (`item`, `target`, `aligned`), which `object.setProps` refuses.
#[test]
fn transparency_set_keeps_its_row_keys_from_object_set_props() {
    use vectorcraft_doc::Knockout;
    for row in [
        json!({"item": null, "target": "object", "aligned": false}),
        json!({"item": null, "target": "contents", "aligned": true}),
        json!({"item": 0, "target": "object", "aligned": true}),
        json!({"item": 0, "target": "contents", "aligned": false}),
    ] {
        let (mut s, object) = square();
        let node = |s: &Session| s.doc().unwrap().doc.node(crate::NodeId(object)).unwrap().clone();
        let mut params = json!({"id": object, "opacity": 40, "isolate": true, "knockout": "on", "knockoutShape": true});
        params.as_object_mut().unwrap().extend(row.as_object().unwrap().clone());
        s.execute("transparency.set", &params).unwrap();
        let n = node(&s);
        assert_eq!((n.isolate, n.knockout, n.knockout_shape), (true, Knockout::On, true), "{row}");
        let given = if row["item"].is_null() { (0.4, 1.0) } else { (1.0, 0.4) };
        assert_eq!((n.opacity, n.appearance.items[0].opacity()), given, "{row}");
    }
}

/// An object id given as something other than a whole number (`"5"`, `-1`) is refused as such,
/// naming its key, not as a missing id; an id left out is still a missing one.
#[test]
fn a_malformed_object_id_is_not_reported_as_missing() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    let points = json!([[0, 0], [10, 10], [20, 0]]);
    for bad in [json!("5"), json!(-1)] {
        let id = || json!({ "id": bad });
        let with = |extra: serde_json::Value| {
            let mut p = id();
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            p
        };
        for (cmd, p, key) in [
            ("stroke.widthPoint.set", id(), "id"),
            ("stroke.widthPoint.copy", id(), "id"),
            ("stroke.widthPoint.remove", id(), "id"),
            ("path.curvatureEdit", id(), "id"),
            ("path.removeAnchor", id(), "id"),
            ("path.convertAnchor", id(), "id"),
            ("path.reshapeSegment", id(), "id"),
            ("path.split", id(), "id"),
            ("path.appendAnchor", id(), "id"),
            ("path.close", id(), "id"),
            ("path.setHandle", id(), "id"),
            ("path.moveAnchor", id(), "id"),
            ("path.setAnchors", id(), "id"),
            ("path.reshape", id(), "id"),
            ("path.insertAnchor", id(), "id"),
            ("path.freehand", json!({"points": points, "extend": {"id": bad}}), "id"),
            ("path.freehand", json!({"points": points, "redraw": {"id": bad}}), "id"),
            ("document.node", id(), "id"),
            ("layer.target", id(), "id"),
            ("layer.setCurrent", id(), "id"),
            ("layer.selectAll", id(), "id"),
            ("layer.move", with(json!({"target": 1})), "id"),
            ("layer.move", json!({"ids": [1], "target": bad}), "target"),
            ("node.move", id(), "id"),
            ("node.move", json!({"id": 1, "parent": bad}), "parent"),
            ("text.reshapeArea", with(json!({"anchors": []})), "id"),
            ("text.reshapeArea", json!({"items": [{"id": bad, "anchors": []}]}), "id"),
            ("text.reshapePath", id(), "id"),
            ("text.setPathHandle", id(), "id"),
            ("text.editRange", id(), "id"),
            ("text.paste", id(), "id"),
            ("text.startList", id(), "id"),
            ("text.getRange", id(), "id"),
            ("text.setGlyphAlternate", id(), "id"),
            ("text.glyphAlternates", id(), "id"),
            ("text.touchType", id(), "id"),
            ("text.discardEmpty", id(), "id"),
            ("text.createInPath", json!({"path": bad}), "path"),
            ("object.envelope.setMeshPoint", id(), "id"),
            ("object.mesh.setPointColor", with(json!({"index": 0})), "id"),
            ("object.mesh.movePoint", with(json!({"index": 0, "x": 0, "y": 0})), "id"),
            ("object.mesh.movePoints", json!({"items": [{"id": bad, "index": 0}]}), "id"),
            ("object.mesh.addLine", with(json!({"x": 0, "y": 0})), "id"),
            ("object.mesh.deletePoint", with(json!({"index": 0})), "id"),
            ("object.slice.setRect", id(), "id"),
            ("appearance.transfer", json!({"source": bad, "target": 1}), "source"),
            ("appearance.transfer", json!({"source": 1, "target": bad}), "target"),
            ("appearance.copyFrom", json!({"source": bad}), "source"),
            ("livePaint.strokeEdge", json!({"point": [0, 0], "group": bad}), "group"),
            ("livePaint.fill", json!({"point": [0, 0], "group": bad}), "group"),
            ("livePaint.info", json!({"group": bad}), "group"),
            ("livePaint.info", id(), "id"),
            ("select.magicWand", id(), "id"),
        ] {
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            // `layer.move` checks an `id` that stands in for `ids` before it runs.
            let named = e.contains(&format!("`{key}` must be a whole number")) || (cmd == "layer.move" && e.contains("invalid object id"));
            assert!(named, "{cmd} {p}: {e}");
        }
    }
    for cmd in ["path.close", "layer.target", "text.reshapePath", "object.mesh.movePoint", "select.magicWand"] {
        let e = s.execute(cmd, &json!({})).unwrap_err().to_string();
        assert!(e.contains("missing"), "{cmd}: {e}");
    }
    assert_eq!(undo(&s), before);
}

/// A required number given as something other than a number (`"40"`, `true`, `[]`, `{}`) is refused
/// as the wrong type, naming its key and showing the value as given, not as a missing number; one left
/// out or given as null is still a missing number. Neither changes the document or records an undo step.
#[test]
fn a_malformed_required_number_is_not_reported_as_missing() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let with = |base: &serde_json::Value, key: &str, v: Option<serde_json::Value>| {
        let mut p = base.clone();
        let o = p.as_object_mut().unwrap();
        match v {
            Some(v) => o.insert(key.into(), v),
            None => o.remove(key),
        };
        p
    };
    let cases = [
        ("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}), "x"),
        ("edit.colors.saturate", json!({"intensity": 40}), "intensity"),
        ("object.envelope.setMeshPoint", json!({"id": 1, "index": 0, "x": 0, "y": 0}), "index"),
        ("object.envelope.setMeshPoint", json!({"id": 1, "index": 0, "x": 0, "y": 0}), "x"),
        ("object.mesh.movePoint", json!({"id": 1, "index": 0, "x": 0, "y": 0}), "y"),
        ("guide.add", json!({"pos": 40}), "pos"),
    ];
    for (cmd, base, key) in &cases {
        for (v, shown) in [(json!("40"), "\"40\""), (json!(true), "true"), (json!([]), "[]"), (json!({}), "{}")] {
            let p = with(base, key, Some(v));
            match s.execute(cmd, &p) {
                Err(EngineError::BadParams { cmd: c, msg }) => {
                    assert_eq!((c.as_str(), msg), (*cmd, format!("`{key}` must be a number, not {shown}")), "{p}");
                }
                other => panic!("{cmd} {p}: {other:?}"),
            }
        }
        for p in [with(base, key, None), with(base, key, Some(json!(null)))] {
            match s.execute(cmd, &p) {
                Err(EngineError::BadParams { cmd: c, msg }) => assert_eq!((c.as_str(), msg), (*cmd, format!("missing number `{key}`")), "{p}"),
                other => panic!("{cmd} {p}: {other:?}"),
            }
        }
    }
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // A whole JSON number is a number for a fractional parameter.
    s.execute("guide.add", &json!({"pos": 40})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// A required whole number given as something other than a whole number of 0 or more (`"3"`, `2.5`,
/// `-1`, `true`, `[]`, `{}`) is refused as the wrong type, naming its key, not as a missing integer; one
/// left out or given as null is still missing. An optional one left out keeps its default, and one
/// given as null is refused as the wrong type.
/// Neither changes the document or records an undo step.
#[test]
fn a_malformed_required_integer_is_not_reported_as_missing() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let with = |base: &serde_json::Value, key: &str, v: Option<serde_json::Value>| {
        let mut p = base.clone();
        let o = p.as_object_mut().unwrap();
        match v {
            Some(v) => o.insert(key.into(), v),
            None => o.remove(key),
        };
        p
    };
    let refused = |s: &mut Session, cmd: &str, p: &serde_json::Value, want: &str| match s.execute(cmd, p) {
        Err(EngineError::BadParams { cmd: c, msg }) => assert_eq!((c.as_str(), msg.as_str()), (cmd, want), "{p}"),
        other => panic!("{cmd} {p}: {other:?}"),
    };
    let ends = json!({"sourceDocument": 1, "grab": [0, 0], "at": [0, 0], "ids": [1]});
    let cases = [
        ("appearance.setItem", json!({"index": 0}), "index", "missing integer `index`"),
        ("path.removeAnchor", json!({"id": 1, "anchor": 0}), "anchor", "missing integer `anchor`"),
        ("path.split", json!({"id": 1, "anchor": 0}), "anchor", "need `anchor` or `segment` + `t`"),
        ("addon.pen.removePoint", json!({"anchor": 0}), "anchor", "missing integer `anchor`"),
        ("edit.dropSelection", ends, "sourceDocument", "missing integer `sourceDocument`"),
        ("document.activate", json!({"index": 0}), "index", "missing index"),
        ("document.move", json!({"to": 0}), "to", "missing `to`: a non-negative integer"),
    ];
    let malformed = [json!("3"), json!(2.5), json!(-1), json!(true), json!([]), json!({})];
    for (cmd, base, key, missing) in &cases {
        for v in &malformed {
            refused(&mut s, cmd, &with(base, key, Some(v.clone())), &format!("`{key}` must be a whole number"));
        }
        refused(&mut s, cmd, &with(base, key, None), missing);
        // `path.split` also takes `segment` + `t`, and `addon.pen.removePoint` reads `anchor` as an
        // optional index before it reports it missing, so a null is the wrong type there; a
        // required one given as null is missing.
        let optional = ["path.split", "addon.pen.removePoint"].contains(cmd);
        let null = if optional { format!("`{key}` must be a whole number") } else { missing.to_string() };
        refused(&mut s, cmd, &with(base, key, Some(json!(null))), &null);
    }
    // An optional `subpath` given as anything else, null included, is refused the same way; left
    // out, it is subpath 0 and the command goes on to read `anchor`.
    let base = json!({"id": 1, "anchor": "3"});
    for v in malformed.iter().chain([&json!(null)]) {
        refused(&mut s, "path.removeAnchor", &with(&base, "subpath", Some(v.clone())), "`subpath` must be a whole number");
    }
    refused(&mut s, "path.removeAnchor", &with(&base, "subpath", None), "`anchor` must be a whole number");
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // A whole JSON number is a whole number.
    s.execute("document.activate", &json!({"index": 0})).unwrap();
}

/// Every command refuses a key it does not know and names it, on its own and as a step of a batch. `plugin.run` knows
/// its keys by the filter it runs ([`a_plugin_run_refuses_a_key_its_plugin_does_not_declare`]).
#[test]
fn every_command_refuses_a_key_it_does_not_know() {
    let mut taken = vec![];
    for spec in command_specs() {
        let given = json!({"noSuchKey": 1});
        let step = json!({"commands": [{"command": spec.id, "params": given}]});
        for (id, params) in [(spec.id, &given), ("command.batch", &step)] {
            match check_params(id, params) {
                Err(EngineError::BadParams { cmd, msg }) if cmd == spec.id && msg.starts_with("unknown parameter `noSuchKey`") => {}
                _ => taken.push((id, spec.id)),
            }
        }
    }
    assert_eq!(taken, [("plugin.run", "plugin.run"), ("command.batch", "plugin.run")]);
}

/// A `…` entry leaves out the keys it gives after `without`: the command refuses them.
#[test]
fn a_key_after_without_is_left_out_of_the_entry() {
    let doc = "{a, …settings as file.new without width and height (they come from a)}";
    for (key, taken) in [("a", true), ("title", true), ("width", false), ("height", false)] {
        assert_eq!(check_keys("x", doc, &json!({key: 1})).is_ok(), taken, "{key}");
    }
    // Kept settings write no file, so they leave out what only an export takes.
    for (id, key) in [
        ("webExport.settings", "path"),
        ("webExport.presets.save", "richBlack"),
        ("document.exportForWeb.preview", "acknowledgeLoss"),
        ("flattener.presets.save", "ids"),
        ("pdf.preset.save", "format"),
    ] {
        let e = refusal(id, json!({key: null}));
        assert!(e.starts_with(&format!("unknown parameter `{key}`")), "{id}: {e}");
    }
}

/// `plugin.run` refuses a key that neither it nor the manifest of its filter names, in `params` and beside it, and a
/// parameter that `params` would hide, and so does a command of the plug-in, also when a run is prepared on its own.
/// A saved step with a parameter that the plug-in no longer declares plays.
#[test]
fn a_plugin_run_refuses_a_key_its_plugin_does_not_declare() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = "test.engine.params.keys";
    let number = json!({"type": "number", "min": 0, "max": 10, "default": 0});
    let manifest = json!({
        "id": id, "name": "Parameter Keys Test", "version": "1", "kind": "filter", "params": {"amount": number},
        "commands": [{"id": "count", "label": "Count", "params": {"steps": number}}],
    });
    let wasm = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest.to_string(), r#"{"objects":[]}"#)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    let count = find_command(&crate::cmd::plugin::command_id(id, "count")).unwrap().id;
    let rectangle = json!({"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 10, "height": 10}});
    let before = s.active().unwrap().doc.clone();
    for (command, params, says) in [
        ("plugin.run", json!({"id": id, "amout": 1}), "unknown parameter `amout`; did you mean `amount`?"),
        ("plugin.run", json!({"id": id, "steps": 1}), "unknown parameter `steps`; the command takes: id, ids, params, useSelection, amount"),
        ("plugin.run", json!({"id": id, "params": {"amout": 1}}), "unknown parameter `params.amout`; did you mean `params.amount`?"),
        ("plugin.run", json!({"id": id, "params": {"steps": 1}}), "unknown parameter `params.steps`; `params` takes: amount"),
        ("plugin.run", json!({"id": id, "params": {}, "amount": 1}), "`amount` is not read beside `params`: give it in `params`"),
        (count, json!({"step": 1}), "unknown parameter `step`; did you mean `steps`?"),
        (count, json!({"params": {"amount": 1}}), "unknown parameter `params.amount`; `params` takes: steps"),
        (count, json!({"params": null, "steps": 1}), "`steps` is not read beside `params`: give it in `params`"),
    ] {
        assert_eq!(refusal(command, params.clone()), says);
        let prepared = crate::cmd::plugin::FilterRun::prepare_for(&s, command, &params).map(drop).unwrap_err().to_string();
        assert!(prepared.contains(says), "{command} {params}: {prepared}");
        let batch = json!({"commands": [rectangle, {"command": command, "params": params}]});
        let refused = s.execute("command.batch", &batch).unwrap_err().to_string();
        assert!(refused.contains(says), "{command} {params}: {refused}");
        assert_eq!(s.active().unwrap().doc, before, "{command} {params}: no step ran");
    }
    for (command, params) in [
        ("plugin.run", json!({"id": id, "ids": [], "amount": 1})),
        ("plugin.run", json!({"id": id, "ids": [], "params": {"amount": 1}})),
        (count, json!({"ids": [], "steps": 1})),
        (count, json!({"ids": [], "params": {"steps": 1}})),
    ] {
        assert_eq!(s.execute(command, &params).unwrap()["plugin"], id, "{command} {params}");
    }
    for (command, params) in
        [("plugin.run", json!({"id": id, "ids": [], "params": {"amount": 1, "old": 2}})), (count, json!({"ids": [], "steps": 1, "old": 2}))]
    {
        assert_eq!(s.replay(command, &params).unwrap()["plugin"], id, "{command} {params}");
    }
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// The keys of listed gradient mesh points are checked.
#[test]
fn a_misspelled_key_of_a_mesh_point_is_refused() {
    let points = |key: &str| json!({"color": "#0000ff", "meshPoints": [{"id": 1, "index": 0, key: [1]}]});
    for id in ["paint.setFill", "paint.lastColor", "paint.sampleColor", "transparency.set"] {
        let step = |key: &str| json!({"commands": [{"command": id, "params": {"meshPoints": points(key)["meshPoints"]}}]});
        for (command, params) in [(id, json!({"meshPoints": points("point")["meshPoints"]})), ("command.batch", step("point"))] {
            match check_params(command, &params) {
                Err(EngineError::BadParams { cmd, msg }) => {
                    let expected = "unknown parameter `meshPoints[0].point`; did you mean `meshPoints[0].points`?";
                    assert_eq!((cmd.as_str(), msg.as_str()), (id, expected), "{command}");
                }
                other => panic!("{command} {id}: {other:?}"),
            }
        }
        assert_eq!(check_params("command.batch", &step("points")).err().map(|e| e.to_string()), None, "{id}");
    }
}

#[test]
fn a_batch_checks_its_steps() {
    let step = |params| json!({"commands": [{"command": "select.all"}, {"command": "file.new", "params": params}]});
    assert!(check_params("command.batch", &step(json!({"width": 300}))).is_ok());
    match check_params("command.batch", &step(json!({"widht": 300}))) {
        Err(EngineError::BadParams { cmd, msg }) => {
            assert_eq!((cmd.as_str(), msg.as_str()), ("file.new", "unknown parameter `widht`; did you mean `width`?"))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        refusal("command.batch", json!({"steps": []})),
        "unknown parameter `steps`; the command takes: label, commands, requireSavePath, artboard, fileAccess, discard, preview"
    );
    let settings_step = |params| json!({"commands": [{"command": "webExport.presets.save", "params": params}]});
    for (params, expected) in [
        (json!({"name": "Mine", "settings": {"quailty": 10}}), "`settings.quailty`; did you mean `settings.quality`?"),
        (json!({"nmae": "Mine", "settings": {"quailty": 10}}), "`nmae`; did you mean `name`?"),
    ] {
        match check_params("command.batch", &settings_step(params)) {
            Err(EngineError::BadParams { cmd, msg }) => {
                assert_eq!(cmd, "webExport.presets.save");
                assert_eq!(msg, format!("unknown parameter {expected}"));
            }
            other => panic!("{other:?}"),
        }
    }

    for (command, key, value, expected) in [
        ("webExport.presets.save", "settings", json!(5), "`settings` must be an object"),
        ("object.flattenTransparency", "options", json!([]), "`options` must be an object"),
    ] {
        let batch = |value| {
            let mut params = json!({});
            params[key] = value;
            json!({"commands": [{"command": "select.all"}, {"command": command, "params": params}]})
        };
        match check_params("command.batch", &batch(value)) {
            Err(EngineError::BadParams { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), (command, expected)),
            other => panic!("{other:?}"),
        }
        let left_out = check_params("command.batch", &batch(Value::Null));
        assert!(left_out.is_ok(), "{command}: {left_out:?}");
    }
}

/// A texture file named by anything but text is refused before a batch's first step runs. The file itself is not read
/// then: an earlier step may write it.
#[test]
fn a_batch_checks_the_texture_files_of_its_effects() {
    let check = |command: &str, texture: Value| {
        let mut params = json!({"params": {"textureImage": texture}});
        params[if command == "effect.setParams" { "index" } else { "effect" }] =
            if command == "effect.setParams" { json!(0) } else { json!("distort.glass") };
        check_params("command.batch", &json!({"commands": [{"command": "select.all"}, {"command": command, "params": params}]}))
    };
    for command in ["effect.apply", "appearance.addEffect", "effect.setParams"] {
        for (texture, says) in [
            (json!({"path": 5}), "`path` must be a string"),
            (json!({"name": 5, "dataBase64": "AAAA"}), "`name` must be a string"),
            (json!({"name": "a.png", "dataBase64": []}), "`dataBase64` must be a string"),
        ] {
            match check(command, texture.clone()) {
                Err(EngineError::BadParams { cmd, msg }) => assert_eq!((cmd.as_str(), msg.as_str()), (command, says), "{texture}"),
                other => panic!("{command} {texture}: {other:?}"),
            }
        }
        for texture in [json!({"path": "not-written-yet.png"}), json!({"path": null, "dataBase64": "AAAA"})] {
            assert!(check(command, texture.clone()).is_ok(), "{command} {texture}");
        }
    }
    let number = check("effect.apply", json!(5)).unwrap_err().to_string();
    assert!(number.contains("textureImage: give {path}"), "{number}");
}

/// #1592: the `params` of an effect are held to the effect's own keys and types, where the effect
/// is named (`effect.apply`) and where the document says which it is (`effect.setParams`).
#[test]
fn effect_params_are_the_effects_own() {
    use vectorcraft_render::effects::effect_catalog;
    for e in effect_catalog() {
        doc_keys(e.params).unwrap_or_else(|why| panic!("{}: {why}", e.id));
        check_effect_params("effect.apply", e.id, &e.defaults).unwrap_or_else(|why| panic!("{}'s defaults: {why}", e.id));
    }
    let apply = |effect: &str, params| json!({"effect": effect, "params": params});
    assert_eq!(refusal("effect.apply", apply("blur.gaussian", json!({"blurr": 3}))), "unknown parameter `blurr`; the command takes: radius, linear");
    assert_eq!(
        refusal("appearance.addEffect", apply("stylize.dropShadow", json!({"opacty": 50}))),
        "unknown parameter `opacty`; did you mean `opacity`?"
    );
    assert_eq!(refusal("effect.apply", apply("blur.gaussian", json!({"radius": "big"}))), "`radius` must be a number");
    assert_eq!(refusal("effect.apply", apply("threeD.revolve", json!({"shade": 1}))), "`shade` must be true or false");
    assert_eq!(refusal("effect.apply", apply("threeD.revolve", json!({"edge": 1}))), "`edge` must be a string");
    // A key only its description names is one the effect takes; the parameters of a plug-in that is not installed
    // pass; an unknown effect is the command's to report.
    for (effect, params) in [
        ("stylize.dropShadow", json!({"opacity": 50, "x": -3, "color": "#ff0000"})),
        ("stylize.dropShadow", json!({"color": [1, 0, 0]})),
        ("threeD.revolve", json!({"segments": 100000})),
        ("path.outlineStroke", json!({"width": 2})),
        ("plugin.anything", json!({"whatever": 1})),
        ("no.such", json!({"whatever": 1})),
    ] {
        assert!(check_params("effect.apply", &apply(effect, params.clone())).is_ok(), "{effect} {params}");
    }
    // `effect.setParams` names an index: the session knows the effect there.
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("effect.apply", &apply("blur.gaussian", json!({"radius": 2}))).unwrap();
    for (params, why) in [(json!({"blurr": 3}), "unknown parameter `blurr`"), (json!({"radius": true}), "`radius` must be a number")] {
        let e = s.execute("effect.setParams", &json!({"index": 0, "params": params})).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
    s.execute("effect.setParams", &json!({"index": 0, "params": {"radius": 1000}, "visible": false})).unwrap();
    // No effect at the index: the command says so, not the check.
    assert!(s.check_params("effect.setParams", &json!({"index": 7, "params": {"blurr": 3}})).is_ok());
}

/// Listed texture frames survive reapplication, while invalid edits leave the document intact.
#[test]
fn texture_basis_params_round_trip_and_reject_invalid_edits() {
    for effect in vectorcraft_render::effects::pixel::TEXTURE_BASIS_EFFECTS {
        for command in ["effect.apply", "appearance.addEffect"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
            let params = json!({"_textureBasis": [0, 1, -1, 0]});
            s.execute(command, &json!({"effect": effect, "params": params})).unwrap();
            let listed = s.execute("effect.list", &json!({})).unwrap();
            let reapplied = listed["applied"][0]["effects"][0]["params"].clone();
            assert_eq!(reapplied["_textureBasis"], params["_textureBasis"]);
            s.execute(command, &json!({"effect": effect, "params": reapplied})).unwrap();
            let listed = s.execute("effect.list", &json!({})).unwrap();
            assert_eq!(listed["applied"][0]["effects"][1]["params"]["_textureBasis"], params["_textureBasis"]);
            s.execute("effect.setParams", &json!({"index": 0, "params": {"_textureBasis": [-1, 0, 0, 1]}})).unwrap();
            let listed = s.execute("effect.list", &json!({})).unwrap();
            assert_eq!(listed["applied"][0]["effects"][0]["params"]["_textureBasis"], json!([-1, 0, 0, 1]));
            let doc = s.doc().unwrap().doc.clone();
            let undo = s.doc().unwrap().history.undo.len();
            for basis in [
                json!(null),
                json!("frame"),
                json!([1, 0, 1]),
                json!([1, 0, 0, 1, 0]),
                json!([1, false, 0, 1]),
                json!([1, 2, 2, 4]),
                json!([0, 0, 0, 0]),
                json!([1e-320, 0, 0, 1e-320]),
            ] {
                for edit in [command, "effect.setParams"] {
                    let args = if edit == "effect.setParams" {
                        json!({"index": 0, "params": {"_textureBasis": basis}})
                    } else {
                        json!({"effect": effect, "params": {"_textureBasis": basis}})
                    };
                    let error = s.execute(edit, &args).unwrap_err().to_string();
                    assert!(error.contains("_textureBasis"), "{error}");
                }
            }
            assert_eq!(s.doc().unwrap().doc, doc);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        }
    }
    assert!(check_effect_params("effect.apply", "blur.gaussian", &json!({"_textureBasis": [1, 0, 0, 1]})).is_err());
}

/// A Transform effect takes the raster effects stored for its reference point and the Transform
/// effects between them. Any other value is refused, a list inside a list included, and no other
/// effect takes one.
#[test]
fn stored_raster_effects_are_raster_and_transform_effects_on_a_transform() {
    let check = |v: serde_json::Value| check_effect_params("effect.apply", "distort.transform", &json!({"_rasterEffects": v}));
    let shadow = json!({"id": "stylize.dropShadow", "params": {"x": 10}, "visible": true});
    let turn = json!({"id": "distort.transform", "params": {"rotate": 90}, "visible": true});
    assert!(check(json!([shadow, turn])).is_ok());
    let nested = json!([{"id": "distort.transform", "params": {"_rasterEffects": [shadow]}}]);
    for bad in [json!(null), json!("shadow"), json!([10]), json!([{"params": {}}]), json!([{"id": "distort.twist", "params": {}}]), nested] {
        let error = check(bad.clone()).unwrap_err().to_string();
        assert!(error.contains("_rasterEffects"), "{bad}: {error}");
    }
    assert!(check_effect_params("effect.apply", "distort.twist", &json!({"_rasterEffects": [shadow]})).is_err());
}

/// Scaling an object with its effects stores the sizes of Mosaic Tiles that this takes past their
/// ranges. The stored parameters can be applied again and edited, and others than sizes are refused.
#[test]
fn a_scaled_effects_stored_sizes_survive_reapplication_and_edits() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("effect.apply", &json!({"effect": "texture.mosaicTiles", "params": {"tileSize": 60, "groutWidth": 10}})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 200, "strokes": true})).unwrap();
    let effect = |s: &mut Session, i: usize| s.execute("effect.list", &json!({})).unwrap()["applied"][0]["effects"][i]["params"].clone();
    let scaled = effect(&mut s, 0);
    let past = json!({"tileSize": 120.0, "groutWidth": 20.0});
    assert_eq!((scaled["tileSize"].as_f64(), &scaled["_scaled"]), (Some(120.0), &past));
    s.execute("effect.apply", &json!({"effect": "texture.mosaicTiles", "params": scaled})).unwrap();
    assert_eq!(effect(&mut s, 1)["_scaled"], past);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"lightenGrout": 4}})).unwrap();
    assert_eq!(effect(&mut s, 0)["_scaled"], past);
    let doc = s.doc().unwrap().doc.clone();
    for sizes in [json!(2), json!(null), json!({"relief": 2}), json!({"tileSize": "2"})] {
        for (command, args) in [
            ("effect.apply", json!({"effect": "texture.patchwork", "params": {"_scaled": sizes}})),
            ("effect.setParams", json!({"index": 0, "params": {"_scaled": sizes}})),
        ] {
            let error = s.execute(command, &args).unwrap_err().to_string();
            assert!(error.contains("`_scaled` must be an object of the effect's sizes as numbers"), "{command} {sizes}: {error}");
        }
    }
    assert_eq!(s.doc().unwrap().doc, doc);
    assert!(check_effect_params("effect.apply", "texture.craquelure", &json!({"_scaled": {"crackSpacing": 200}})).is_err());
}

/// `effect.apply`, `appearance.addEffect` and `effect.setParams` refuse such a parameter of the
/// wrong type when they run, and so does a step of a `command.batch` whose effect a step before it
/// added, with the document and its undo history as they were. A saved step still plays with it,
/// as with a key the effect no longer takes.
#[test]
fn effect_commands_refuse_an_undefaulted_parameter_of_the_wrong_type() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.history.undo.len(), st.doc.clone())
    };
    let before = state(&s);
    let apply = |effect: &str, params| json!({"effect": effect, "params": params});
    for (id, params, why) in [
        ("effect.apply", apply("path.outlineStroke", json!({"width": "10 pt"})), "`width` must be a number"),
        ("appearance.addEffect", apply("blur.gaussian", json!({"linear": 1})), "`linear` must be true or false"),
        ("effect.apply", apply("convertToShape.ellipse", json!({"onArt": 1})), "`onArt` must be true or false"),
        ("effect.apply", apply("threeD.revolve", json!({"perspective": "50"})), "`perspective` must be a number"),
    ] {
        let e = s.execute(id, &params).unwrap_err().to_string();
        assert!(e.contains(why), "{id} {params}: {e}");
        assert_eq!(state(&s), before, "{id} {params}");
    }
    let batch = json!({"commands": [
        {"command": "effect.apply", "params": apply("path.outlineStroke", json!({"width": 3}))},
        {"command": "effect.setParams", "params": {"index": 0, "params": {"width": "10 pt"}}},
    ]});
    let e = s.execute("command.batch", &batch).unwrap_err().to_string();
    assert!(e.contains("`width` must be a number"), "{e}");
    assert_eq!(state(&s), before);
    s.execute("effect.apply", &apply("path.outlineStroke", json!({"width": 3}))).unwrap();
    let applied = state(&s);
    for params in [json!({"width": "10 pt"}), json!({"width": null}), json!({"width": true})] {
        let e = s.execute("effect.setParams", &json!({"index": 0, "params": params.clone()})).unwrap_err().to_string();
        assert!(e.contains("`width` must be a number"), "{params}: {e}");
        assert_eq!(state(&s), applied, "{params}");
    }
    s.execute("effect.setParams", &json!({"index": 0, "params": {"width": 4}})).unwrap();
    s.replay("effect.setParams", &json!({"index": 0, "params": {"retired": "x", "width": "10 pt"}})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.layers[0].children().unwrap()[0].appearance.effects[0].params["width"], json!("10 pt"));
}

/// A word that is none of an effect's choices is refused where the effect is applied and edited, also in a batch, and
/// the document stays as it was. An effect that stores one takes an edit of another value, and a saved step with one
/// still plays.
#[test]
fn effect_commands_refuse_a_word_that_is_no_choice() {
    use vectorcraft_render::effects::choice_words;
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.history.undo.len(), st.doc.clone())
    };
    let before = state(&s);
    let apply = |effect: &str, params| json!({"effect": effect, "params": params});
    for (effect, key) in [
        ("path.offsetPath", "joins"),
        ("distort.zigZag", "points"),
        ("warp.arc", "orientation"),
        ("texture.grain", "grainType"),
        ("addon.path.split", "anchors"),
    ] {
        let words = choice_words(effect, key).unwrap().words.join(", ");
        for (command, value) in [("effect.apply", json!("sideways")), ("appearance.addEffect", json!(null))] {
            let e = s.execute(command, &apply(effect, json!({key: value}))).unwrap_err().to_string();
            assert!(e.contains(key) && e.contains(&words), "{command} {effect}: {e}");
            assert_eq!(state(&s), before, "{command} {effect}");
        }
    }
    let step = json!({"command": "effect.setParams", "params": {"index": 0, "params": {"joins": "sideways"}}});
    let batch = json!({"commands": [{"command": "effect.apply", "params": apply("path.offsetPath", json!({}))}, step]});
    assert!(s.execute("command.batch", &batch).unwrap_err().to_string().contains("joins"));
    assert_eq!(state(&s), before);

    s.execute("effect.apply", &apply("path.offsetPath", json!({"joins": "Round"}))).unwrap();
    let applied = state(&s);
    assert!(s.execute("effect.setParams", &json!({"index": 0, "params": {"joins": "sideways"}})).unwrap_err().to_string().contains("joins"));
    assert_eq!(state(&s), applied);
    s.replay("effect.setParams", &json!({"index": 0, "params": {"joins": "sideways"}})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "params": {"offset": 4}})).unwrap();
    let st = s.doc().unwrap();
    let stored = &st.doc.layers[0].children().unwrap()[0].appearance.effects[0].params;
    assert_eq!((&stored["joins"], stored["offset"].as_f64()), (&json!("sideways"), Some(4.0)));
}

#[test]
fn on_art_effects_require_a_whole_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.group", &json!({"ids": [path]})).unwrap()["id"].as_u64().unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.history.undo.len(), st.doc.clone())
    };
    let why = "`onArt` requires an effect on a whole path or compound path";
    for (id, item) in [(group, Value::Null), (path, json!(0))] {
        let before = state(&s);
        let on = json!({"onArt": true});
        let apply = |params: Value| json!({"id": id, "item": item, "effect": "stylize.scribble", "params": params});
        let e = s.execute("effect.apply", &apply(on.clone())).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
        assert_eq!(state(&s), before);

        s.execute("effect.apply", &apply(json!({}))).unwrap();
        let applied = state(&s);
        let e = s.execute("effect.setParams", &json!({"id": id, "item": item, "index": 0, "params": on})).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
        assert_eq!(state(&s), applied);
    }
}

#[test]
fn on_art_effects_refuse_guides_and_clipping_paths() {
    use vectorcraft_doc::{NodeId, NodeKind};

    for (is_guide, is_clip) in [(true, false), (false, true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.edit("Set path flags", |d, _| {
            let NodeKind::Path { guide, clipping, .. } = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("a path") };
            *guide = is_guide;
            *clipping = is_clip;
            Ok(())
        })
        .unwrap();
        let apply = |params| json!({"id": id, "item": null, "effect": "stylize.scribble", "params": params});
        let on = json!({"onArt": true});
        let why = "`onArt` requires an effect on a whole path or compound path";
        let e = s.execute("effect.apply", &apply(on.clone())).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");

        s.execute("effect.apply", &apply(json!({}))).unwrap();
        let e = s.execute("effect.setParams", &json!({"id": id, "item": null, "index": 0, "params": on})).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
}

/// A compound path takes `onArt`, and not while it is a clipping path: one marked apart from its
/// kind, or the first member of a clip group without a mark, as a file keeps it.
#[test]
fn on_art_effects_refuse_a_compound_clipping_path() {
    use vectorcraft_doc::{NodeId, NodeKind};

    for marked in [true, false] {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let [a, b] = [10, 100].map(|x| {
            let rect = json!({"x": x, "y": 10, "width": 50, "height": 40});
            s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap()
        });
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let id = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 90, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let group = s.execute("object.group", &json!({"ids": [id, art]})).unwrap()["id"].as_u64().unwrap();
        let apply = json!({"id": id, "item": null, "effect": "stylize.scribble", "params": {"onArt": true}});
        let set = json!({"id": id, "item": null, "index": 0, "params": {"onArt": true}});
        s.execute("effect.apply", &apply).unwrap();
        s.edit("Clip the group", |d, _| {
            d.node_mut(NodeId(id)).unwrap().set_clipping_path(marked);
            let NodeKind::Group { clip, .. } = &mut d.node_mut(NodeId(group)).unwrap().kind else { panic!("a group") };
            *clip = true;
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        assert_eq!(before.node(NodeId(group)).unwrap().clipping_path().map(|path| path.id), Some(NodeId(id)));
        for (command, params) in [("effect.apply", apply), ("effect.setParams", set)] {
            let e = s.execute(command, &params).unwrap_err().to_string();
            assert!(e.contains("`onArt` requires an effect on a whole path or compound path"), "{command}: {e}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
        }
    }
}

/// The Transform effect (`distort.transform`) is held to its params description: `effect.apply`
/// and `effect.setParams` refuse each of its on/off options given as text, such as `reflectX:
/// "false"`, and each of its numbers given as text, such as `copies: "0"`, and leave the effect
/// as it was; true, false and numbers pass. The loop takes the keys from the effect's defaults, so
/// an option the effect gains is checked too.
#[test]
fn transform_effect_refuses_a_boolean_or_number_given_as_text() {
    let info = vectorcraft_render::effects::effect_info("distort.transform").unwrap();
    let one = |key: &str, v: serde_json::Value| serde_json::Value::Object([(key.to_string(), v)].into_iter().collect());
    let apply = |params| json!({"effect": "distort.transform", "params": params});
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("effect.apply", &apply(json!({"moveH": 20}))).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.history.undo.len(), st.doc.layers[0].children().unwrap()[0].appearance.effects[0].params.clone())
    };
    let before = state(&s);
    let mut switches = vec![];
    for (key, default) in info.defaults.as_object().unwrap() {
        let why = match default {
            serde_json::Value::Bool(_) => format!("`{key}` must be true or false"),
            serde_json::Value::Number(_) => format!("`{key}` must be a number"),
            _ => continue,
        };
        if default.is_boolean() {
            switches.push(key.as_str());
        }
        let text = json!(default.to_string());
        assert_eq!(refusal("effect.apply", apply(one(key, text.clone()))), why);
        let e = s.execute("effect.setParams", &json!({"index": 0, "params": one(key, text)})).unwrap_err().to_string();
        assert!(e.contains(&why), "{e}");
        assert!(check_params("effect.apply", &apply(one(key, default.clone()))).is_ok(), "{key}");
    }
    assert!(["reflectX", "reflectY", "random"].iter().all(|k| switches.contains(k)), "{switches:?}");
    assert_eq!(state(&s), before);
    s.execute("effect.setParams", &json!({"index": 0, "params": {"reflectX": true, "random": false, "copies": 2}})).unwrap();
}

/// What a command notes for its journal entry is a key its description names, so the entry
/// passes the check a caller's params get.
#[test]
fn journal_entries_pass_the_check() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.scale", &json!({"sx": 150})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 100, "text": "a"})).unwrap();
    assert!(s.journal.iter().count() >= 5);
    for (id, params) in s.journal.iter() {
        assert!(check_params(id, params).is_ok(), "{id} {params}");
    }
}

/// An index of a path, type, panel, library, style or ruler command given as something other than a
/// whole number of 0 or more (`"3"`, `2.5`, `-1`, `true`, `[]`, `{}`, `null`) is refused as the
/// wrong type, naming its key. A required one is not reported as missing, and an optional one
/// (`subpath` of `path.appendAnchor`, `path.close` and `path.reverse`, `artboard` of the ruler origin
/// commands) is not read as its default. A required one left out is still missing, and an optional
/// one left out keeps its default. Neither changes the document or records an undo step.
#[test]
fn a_malformed_index_is_not_missing_or_its_default() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let id = s.execute("path.create", &json!({"d": "M0 0 L10 0 M20 0 L30 0"})).unwrap()["id"].clone();
    s.execute("library.create", &json!({"name": "Brand"})).unwrap();
    s.execute("library.createGroup", &json!({"name": "Warm"})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let with = |base: &serde_json::Value, key: &str, v: Option<serde_json::Value>| {
        let mut p = base.clone();
        let o = p.as_object_mut().unwrap();
        match v {
            Some(v) => o.insert(key.into(), v),
            None => o.remove(key),
        };
        p
    };
    let refused = |s: &mut Session, cmd: &str, p: &serde_json::Value, want: &str| match s.execute(cmd, p) {
        Err(EngineError::BadParams { cmd: c, msg }) => assert_eq!((c.as_str(), msg.as_str()), (cmd, want), "{p}"),
        other => panic!("{cmd} {p}: {other:?}"),
    };
    let malformed = [json!("3"), json!(2.5), json!(-1), json!(true), json!([]), json!({}), json!(null)];
    let handle = json!({"id": id, "x": 5, "y": 5});
    let required = [
        ("path.setHandle", handle.clone(), "anchor", "missing anchor"),
        ("path.moveAnchor", handle.clone(), "anchor", "missing anchor"),
        ("path.insertAnchor", json!({"id": id}), "segment", "missing segment"),
        ("text.setPathHandle", handle.clone(), "anchor", "missing anchor"),
        ("artboard.reorder", json!({"index": 0}), "to", "missing to"),
        ("library.moveGroup", json!({"group": "Warm"}), "to", "missing `to` (an index)"),
        ("graphicStyle.move", json!({"name": "Default"}), "to", "missing `to` (an index)"),
    ];
    for (cmd, base, key, missing) in &required {
        for v in &malformed {
            refused(&mut s, cmd, &with(base, key, Some(v.clone())), &format!("`{key}` must be a whole number"));
        }
        refused(&mut s, cmd, &with(base, key, None), missing);
    }
    let optional = [
        ("path.appendAnchor", handle.clone(), "subpath"),
        ("path.close", json!({"id": id}), "subpath"),
        ("path.reverse", json!({"ids": [id]}), "subpath"),
        ("document.rulerOrigin", json!({}), "artboard"),
        ("document.setRulerOrigin", json!({"x": 5, "y": 5}), "artboard"),
        ("document.resetRulerOrigin", json!({}), "artboard"),
    ];
    for (cmd, base, key) in &optional {
        for v in &malformed {
            refused(&mut s, cmd, &with(base, key, Some(v.clone())), &format!("`{key}` must be a whole number"));
        }
    }
    // A whole number that names no artboard is still out of range.
    refused(&mut s, "document.resetRulerOrigin", &json!({"artboard": 1}), "index out of range");
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    // Left out, an optional one keeps its default.
    for (cmd, base, key) in &optional {
        let p = with(base, key, None);
        s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
    }
}

/// A square path from (0, 0) to (100, 100), selected → the session and its id.
fn square() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"created": 0})).unwrap();
    let id = s.execute("path.create", &json!({"d": "M0 0 L100 0 L100 100 L0 100 Z"})).unwrap()["id"].as_u64().unwrap();
    (s, id)
}

/// The anchors of path `id`.
fn anchors(s: &Session, id: u64) -> Vec<(f64, f64)> {
    let path = s.doc().unwrap().doc.node(crate::NodeId(id)).and_then(|n| n.path_data().cloned()).unwrap();
    path.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| (a.p.x, a.p.y))).collect()
}

/// An explicit null for an optional switch, number, string or list of objects is refused with an
/// error naming the key, and changes nothing; only a key left out takes the default.
#[test]
fn an_explicit_null_is_refused_and_only_an_omitted_key_takes_the_default() {
    let (mut s, id) = square();
    let undo = s.doc().unwrap().history.undo.len();
    let refused = |s: &mut Session, cmd: &str, p: serde_json::Value, want: &str| match s.execute(cmd, &p) {
        Err(e) => assert!(e.to_string().contains(want), "{cmd} {p}: {e}"),
        Ok(r) => panic!("{cmd} {p} ran: {r}"),
    };
    refused(&mut s, "path.insertAnchor", json!({"id": id, "segment": 0, "selectAnchor": null}), "`selectAnchor` must be true or false");
    refused(&mut s, "path.insertAnchor", json!({"id": id, "segment": 0, "t": null}), "`t` must be a number, not null");
    refused(&mut s, "select.similar", json!({"by": null}), "`by` must be a string");
    refused(&mut s, "object.setPixelAligned", json!({"ids": null}), "ids must be an array");
    assert_eq!(anchors(&s, id).len(), 4, "a refused call changes nothing");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nor records an undo step");
    // Left out, `t` is 0.5: the new anchor is halfway along the first side.
    s.execute("path.insertAnchor", &json!({"id": id, "segment": 0})).unwrap();
    assert_eq!(anchors(&s, id)[1], (50.0, 0.0));
}

/// A number of another type is refused with an error that names the key, and changes nothing. A saved step with one plays
/// with the default.
#[test]
fn a_number_given_as_another_type_is_refused_and_a_saved_step_plays() {
    let (mut s, id) = square();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    for (cmd, key) in [("clipboard.exportPng", "scale"), ("document.exportForWeb.preview", "kbps")] {
        let default = s.execute(cmd, &json!({})).unwrap();
        assert_ne!(s.execute(cmd, &json!({key: 2})).unwrap(), default, "{cmd}");
        for v in [json!("2"), json!(true), json!(null)] {
            let error = s.execute(cmd, &json!({key: v})).unwrap_err().to_string();
            assert!(error.contains(&format!("`{key}` must be a number, not {v}")), "{cmd}: {error}");
            assert_eq!(s.replay(cmd, &json!({key: v})).unwrap(), default, "{cmd} {v}");
        }
    }
    let batch = |artboard: Value| json!({"artboard": artboard, "commands": [{"command": "select.allOnArtboard", "params": {}}]});
    for v in [json!("0"), json!(0.5), json!(-1), json!(true)] {
        let error = s.execute("command.batch", &batch(v.clone())).unwrap_err().to_string();
        assert!(error.contains("`artboard` must be a whole number"), "{v}: {error}");
        assert!(s.doc().unwrap().selection.objects.is_empty(), "{v}: no step ran");
    }
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.replay("command.batch", &batch(json!("0"))).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [crate::NodeId(id)]);
    // A null counts as left out.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("command.batch", &batch(json!(null))).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [crate::NodeId(id)]);
}

/// An index or a count that is negative or written with a decimal point is refused and changes nothing. A saved step with
/// one plays with the default.
#[test]
fn an_index_or_count_that_is_not_whole_is_refused_and_a_saved_step_plays() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    let shape = |x: i32| json!({"x": x, "y": x, "width": 10, "height": 10});
    let ids: Vec<Value> = [0, 20, 60].map(|x| s.execute("shape.rectangle", &shape(x)).unwrap()["id"].clone()).into();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let align = json!({"horizontal": "left", "to": "artboard"});
    let harmony = json!({"color": "#3a7bd5", "rule": "triad"});
    for (cmd, base, key) in [
        ("object.align", &align, "artboard"),
        ("object.distribute", &align, "artboard"),
        ("object.distributeSpacing", &json!({"axis": "horizontal", "to": "artboard"}), "artboard"),
        ("swatch.move", &json!({"name": "White"}), "to"),
        ("color.harmony", &harmony, "steps"),
    ] {
        for v in [json!(-1), json!(0.5), json!(1.0)] {
            let mut p = base.clone();
            p[key] = v;
            let error = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(error.contains(&format!("`{key}` must be a whole number")), "{cmd} {p}: {error}");
        }
    }
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let with = |base: &Value, key: &str, v: Value| {
        let mut p = base.clone();
        p[key] = v;
        p
    };
    let default = s.execute("color.harmony", &harmony).unwrap();
    assert_eq!(s.replay("color.harmony", &with(&harmony, "steps", json!(-1))).unwrap(), default);
    let six = s.execute("color.harmony", &with(&harmony, "steps", json!(6))).unwrap();
    assert_eq!(six["grid"][0].as_array().map(Vec::len), Some(13));
    let place = |s: &Session| s.doc().unwrap().doc.swatches.iter().position(|w| w.name == "White").unwrap();
    s.replay("swatch.move", &json!({"name": "White", "to": 1.0})).unwrap();
    assert_eq!(place(&s), s.doc().unwrap().doc.swatches.len() - 1);
    s.execute("swatch.move", &json!({"name": "White", "to": 1})).unwrap();
    assert_eq!(place(&s), 1);
    for (cmd, base) in [("object.distribute", &align), ("object.distributeSpacing", &json!({"axis": "horizontal", "to": "artboard"}))] {
        let mut placed = |p: &Value| {
            s.replay(cmd, p).unwrap();
            let lefts = ids.iter().map(|id| {
                let d = &s.doc().unwrap().doc;
                d.node(crate::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap().x0
            });
            let lefts: Vec<f64> = lefts.collect();
            s.execute("edit.undo", &json!({})).unwrap();
            lefts
        };
        let without = placed(base);
        assert_ne!(without, [0.0, 20.0, 60.0], "{cmd}");
        assert_eq!(placed(&with(base, "artboard", json!(-1))), without, "{cmd}");
    }
    // The objects are on the first artboard, which a saved step without a usable index aligns them to.
    let left = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        d.node(crate::NodeId(ids[2].as_u64().unwrap())).unwrap().geometric_bounds().unwrap().x0
    };
    let boards: Vec<f64> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect.x0).collect();
    assert_eq!(boards.len(), 2);
    s.replay("object.align", &with(&align, "artboard", json!(-1))).unwrap();
    assert_eq!(left(&s), boards[0]);
    s.execute("object.align", &with(&align, "artboard", json!(1))).unwrap();
    assert_eq!(left(&s), boards[1]);
}

/// A null `onLayer` keeps its own meaning: the shape is drawn normally on the active layer, outside
/// the group in isolation mode, and isolation mode is still on afterwards.
#[test]
fn a_null_on_layer_draws_normally_outside_an_isolated_group() {
    let (mut s, id) = square();
    let g = s.execute("object.group", &json!({"ids": [id]})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.isolate", &json!({"id": g})).unwrap();
    let rect = json!({"x": 200, "y": 0, "width": 10, "height": 10, "onLayer": null});
    let made = s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap();
    let d = s.doc().unwrap();
    assert_ne!(d.doc.parent_of(crate::NodeId(made)), Some(crate::NodeId(g)), "drawn outside the isolated group");
    assert_eq!(d.isolation, Some(crate::NodeId(g)), "isolation mode stays on");
}

/// The ids of the objects directly in group or layer `id`, bottom first.
fn members(s: &Session, id: u64) -> Vec<u64> {
    let d = &s.doc().unwrap().doc;
    d.node(crate::NodeId(id)).and_then(|n| n.children()).unwrap().iter().map(|n| n.id.0).collect()
}

/// A shape command's `parent` puts the shape on top of that group's contents in one undo step,
/// while another group is isolated and the drawing mode is Draw Behind, and keeps both.
#[test]
fn a_shape_with_a_parent_goes_in_that_group_past_isolation_and_draw_behind() {
    let (mut s, inside) = square();
    let isolated = s.execute("object.group", &json!({"ids": [inside]})).unwrap()["id"].as_u64().unwrap();
    let path = json!({"d": "M200 0 L300 0 L300 100 Z"});
    let other = s.execute("path.create", &path).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.group", &json!({"ids": [other]})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.isolate", &json!({"id": isolated})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let mut expected = vec![other];
    for (cmd, params) in [
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20, "parent": group})),
        ("shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20, "parent": group})),
        ("shape.polygon", json!({"cx": 30, "cy": 30, "radius": 10, "parent": group})),
        ("shape.star", json!({"cx": 30, "cy": 30, "radius1": 10, "parent": group})),
        ("path.create", json!({"d": "M0 0 L9 0 L9 9 Z", "parent": group})),
    ] {
        s.execute("select.set", &json!({"ids": [inside]})).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        expected.push(s.execute(cmd, &params).unwrap()["id"].as_u64().unwrap());
        assert_eq!(members(&s, group), expected, "{cmd}");
        assert_eq!(members(&s, isolated), [inside], "{cmd}");
        let st = s.doc().unwrap();
        assert_eq!(st.isolation, Some(crate::NodeId(isolated)), "{cmd}");
        assert_eq!(st.history.undo.len(), undo + 1, "{cmd}");
        assert_eq!(s.draw_mode, crate::DrawMode::Behind, "{cmd}");
    }
}

/// A `parent` that is not a shown, unlocked layer or group, and `parent` given with `onLayer`, null
/// included, are errors, and the document stays as it was.
#[test]
fn a_bad_parent_of_new_art_is_refused() {
    let (mut s, id) = square();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let locked = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": locked, "locked": true})).unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let commands = [
        ("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})),
        ("shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20})),
        ("shape.polygon", json!({"cx": 30, "cy": 30, "radius": 10})),
        ("shape.star", json!({"cx": 30, "cy": 30, "radius1": 10})),
        ("path.create", json!({"d": "M0 0 L9 0 L9 9 Z"})),
        ("text.createInPath", json!({"path": id, "mode": "area"})),
    ];
    for (cmd, params) in &commands {
        for (parent, says) in [
            (json!(null), "`parent` must be a whole number"),
            (json!(layer.to_string()), "`parent` must be a whole number"),
            (json!(99999), "no layer or group 99999"),
            (json!(id), "is not a layer or group"),
            (json!(locked), "the layer or group is hidden or locked"),
        ] {
            let mut p = params.clone();
            p["parent"] = parent;
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains(says), "{cmd} {p}: {e}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{cmd} {p}");
        }
    }
    for (cmd, params) in commands.iter().filter(|(cmd, _)| *cmd != "text.createInPath") {
        for on_layer in [json!(null), json!(layer)] {
            let mut p = params.clone();
            p["parent"] = json!(layer);
            p["onLayer"] = on_layer;
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("give `parent` or `onLayer`, not both"), "{cmd} {p}: {e}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
        }
    }
}

/// The five commands that take `memberOf`, with their other params.
fn member_commands() -> [(&'static str, serde_json::Value); 5] {
    [
        ("shape.rectangle", json!({"x": 200.3, "y": 10.4, "width": 20.2, "height": 20.6})),
        ("shape.ellipse", json!({"x": 200.3, "y": 10.4, "width": 20.2, "height": 20.6})),
        ("shape.polygon", json!({"cx": 230.3, "cy": 30.4, "radius": 10.2})),
        ("shape.star", json!({"cx": 230.3, "cy": 30.4, "radius1": 10.2})),
        ("path.create", json!({"d": "M200.3 0.4 L209.3 0.4 L209.3 9.2 Z"})),
    ]
}

/// `memberOf` puts a path on top of a compound path's contents in one undo step. The path has the
/// outline, the paint and the pixel alignment that the shape command, `path.reverse` and
/// `node.move` one after another give it, with a compound path that is empty, one that has a path,
/// one that is pixel-aligned, and an empty one in a document that aligns new objects.
#[test]
fn a_member_of_a_compound_path_is_as_one_moved_in() {
    for compound_is in ["empty", "filled", "aligned", "empty, new art aligned"] {
        for reversed in [false, true] {
            for (cmd, params) in member_commands() {
                let case = format!("{compound_is} {reversed} {cmd}");
                let setup = || {
                    let (mut s, id) = square();
                    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": compound_is.ends_with("new art aligned")})).unwrap();
                    let compound = if compound_is.starts_with("empty") {
                        s.execute("object.newGroup", &json!({"compound": true})).unwrap()["id"].as_u64().unwrap()
                    } else {
                        s.execute("select.set", &json!({"ids": [id]})).unwrap();
                        s.execute("object.compoundPath.make", &json!({})).unwrap();
                        s.doc().unwrap().doc.parent_of(crate::NodeId(id)).unwrap().0
                    };
                    if compound_is == "aligned" {
                        s.execute("object.setPixelAligned", &json!({"ids": [compound], "on": true})).unwrap();
                    }
                    s.execute("select.none", &json!({})).unwrap();
                    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
                    (s, compound)
                };
                let (mut one, compound) = setup();
                let undo = one.doc().unwrap().history.undo.len();
                let mut p = params.clone();
                p["memberOf"] = json!(compound);
                p["reversed"] = json!(reversed);
                let made = one.execute(cmd, &p).unwrap()["id"].as_u64().unwrap();
                assert_eq!(one.doc().unwrap().history.undo.len(), undo + 1, "{case}");
                assert_eq!(members(&one, compound).last(), Some(&made), "{case}");

                let (mut steps, _) = setup();
                let moved = steps.execute(cmd, &params).unwrap()["id"].as_u64().unwrap();
                if reversed {
                    steps.execute("path.reverse", &json!({"ids": [moved]})).unwrap();
                }
                steps.execute("node.move", &json!({"id": moved, "parent": compound})).unwrap();
                assert_eq!(members(&one, compound).len(), members(&steps, compound).len(), "{case}");
                let (a, b) = (anchors(&one, made), anchors(&steps, moved));
                assert_eq!(a.len(), b.len(), "{case}");
                for (a, b) in a.iter().zip(&b) {
                    assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{case}: {a:?} {b:?}");
                }
                let node = |s: &Session, id: u64| s.doc().unwrap().doc.node(crate::NodeId(id)).unwrap().clone();
                for (a, b) in [(node(&one, made), node(&steps, moved)), (node(&one, compound), node(&steps, compound))] {
                    assert_eq!(a.appearance, b.appearance, "{case}");
                    assert_eq!(a.extras().pixel_aligned, b.extras().pixel_aligned, "{case}");
                }
            }
        }
    }
}

/// `memberOf` that names a path, a layer, a hidden or locked compound path or group, or a compound
/// path on a locked artboard, and `memberOf` with `parent` or `onLayer`, are errors, and the
/// document stays as it was. `parent` refuses a compound path that `memberOf` takes.
#[test]
fn a_bad_member_of_is_refused() {
    let (mut s, id) = square();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let compound = s.doc().unwrap().doc.parent_of(crate::NodeId(id)).unwrap().0;
    let locked = s.execute("object.newGroup", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [locked], "locked": true})).unwrap();
    let hidden = s.execute("object.newGroup", &json!({"compound": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [hidden], "visible": false})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let refused = |s: &mut Session, extra: &serde_json::Value, says: &str| {
        let before = s.doc().unwrap().doc.clone();
        for (cmd, mut p) in member_commands() {
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains(says), "{cmd} {p}: {e}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd} {p}");
        }
    };
    for (extra, says) in [
        (json!({"memberOf": id}), "is not a compound path or group"),
        (json!({"memberOf": layer}), "is not a compound path or group"),
        (json!({"memberOf": 99999}), "no compound path or group 99999"),
        (json!({"memberOf": locked}), "the group is hidden or locked"),
        (json!({"memberOf": hidden}), "the compound path is hidden or locked"),
        (json!({"memberOf": compound, "parent": layer}), "give `memberOf` without `parent` and `onLayer`"),
        (json!({"memberOf": compound, "onLayer": null}), "give `memberOf` without `parent` and `onLayer`"),
        (json!({"parent": compound}), "is not a layer or group"),
        (json!({"reversed": 1}), "`reversed` must be true or false"),
    ] {
        refused(&mut s, &extra, says);
    }
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    refused(&mut s, &json!({"memberOf": compound}), "the compound path is hidden or locked");
}

/// `path.create` strokes an open path in black while new art has no fill and no stroke, and
/// `keepUnpainted` leaves it with neither.
#[test]
fn an_open_path_stays_unpainted_when_asked() {
    let (mut s, _) = square();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    for (keep, unpainted) in [(true, true), (false, false)] {
        let id = s.execute("path.create", &json!({"d": "M0 0 L9 0", "keepUnpainted": keep})).unwrap()["id"].as_u64().unwrap();
        let look = s.doc().unwrap().doc.node(crate::NodeId(id)).unwrap().appearance.clone();
        assert!(look.fill_paint().is_none(), "{keep}");
        assert_eq!(look.stroke_paint().is_none(), unpainted, "{keep}");
        s.execute("select.none", &json!({})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    }
}

/// `text.createInPath` with `parent` takes the path out of its place and puts the type on top of
/// the group's contents in one undo step. A locked path and a clip group's clipping path are
/// refused, and the document stays as it was.
#[test]
fn type_made_in_a_path_goes_on_top_of_the_parent_it_names() {
    let (mut s, a) = square();
    let group = s.execute("object.group", &json!({"ids": [a]})).unwrap()["id"].as_u64().unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let mut made = vec![a];
    for mode in ["area", "onPath"] {
        let path = s.execute("path.create", &json!({"d": "M200 0 L300 0 L300 100 L200 100 Z"})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(members(&s, layer), [group, path], "{mode}");
        let undo = s.doc().unwrap().history.undo.len();
        let params = json!({"path": path, "mode": mode, "text": "a", "parent": group});
        made.push(s.execute("text.createInPath", &params).unwrap()["id"].as_u64().unwrap());
        assert_eq!(members(&s, group), made, "{mode}");
        assert_eq!(members(&s, layer), [group], "{mode}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{mode}");
    }
    let square = json!({"d": "M0 200 L100 200 L100 300 L0 300 Z"});
    let below = s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap();
    let mask = s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [below, mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let locked = s.execute("path.create", &square).unwrap()["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [locked], "locked": true})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    for (path, says) in [(mask, "release the clipping mask first"), (locked, "the path is hidden or locked")] {
        let params = json!({"path": path, "mode": "area", "text": "a", "parent": group});
        let e = s.execute("text.createInPath", &params).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
        assert_eq!(s.doc().unwrap().doc, before, "{says}");
    }
}

/// A null `parent` moves a nested layer to the top level.
#[test]
fn a_null_parent_moves_a_nested_layer_to_the_top_level() {
    let (mut s, _) = square();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = s.execute("layer.newSublayer", &json!({"name": "Sub"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(crate::NodeId(sub)), Some(layer));
    s.execute("node.move", &json!({"id": sub, "parent": null, "index": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(crate::NodeId(sub)), None);
}

/// A saved step recorded with an explicit null, as older versions accepted it, still plays: the
/// null reads as the key left out, alone and as a step of a batch.
#[test]
fn a_saved_step_with_a_null_still_plays() {
    let (mut s, id) = square();
    s.replay("path.insertAnchor", &json!({"id": id, "segment": 0, "t": null, "selectAnchor": null})).unwrap();
    assert_eq!(anchors(&s, id)[1], (50.0, 0.0));
    let step = json!({"command": "path.insertAnchor", "params": {"id": id, "segment": 2, "t": null}});
    s.replay("command.batch", &json!({"commands": [step]})).unwrap();
    assert_eq!(anchors(&s, id).len(), 6);
    // The same steps run live are refused.
    assert!(s.execute("command.batch", &json!({"commands": [step]})).is_err());
    assert_eq!(anchors(&s, id).len(), 6);
}

/// A number outside the range of its param is refused with an error that names the param, the range
/// and the number, and changes nothing. Both ends of the range are accepted.
#[test]
fn a_number_outside_its_range_is_refused() {
    let (mut s, id) = square();
    let polygon = |sides: u32| json!({"cx": 50, "cy": 50, "radius": 20, "sides": sides});
    let calls = [
        ("shape.polygon", polygon(2), "`sides` must be from 3 to 1000, not 2"),
        ("shape.polygon", polygon(1001), "`sides` must be from 3 to 1000, not 1001"),
        (
            "shape.polygon",
            json!({"cx": 50, "cy": 50, "radius": 20, "sides": 1e30}),
            "`sides` must be from 3 to 1000, not 1000000000000000000000000000000",
        ),
        ("shape.star", json!({"cx": 50, "cy": 50, "radius1": 20, "points": 1}), "`points` must be from 2 to 1000, not 1"),
        ("shape.spiral", json!({"cx": 50, "cy": 50, "radius": 20, "segments": 1}), "`segments` must be from 2 to 1000, not 1"),
        ("path.insertAnchor", json!({"id": id, "segment": 0, "t": 1.5}), "`t` must be from 0 to 1, not 1.5"),
        ("path.reshapeSegment", json!({"id": id, "segment": 0, "t": -0.5, "dx": 5, "dy": 5}), "`t` must be from 0 to 1, not -0.5"),
        ("object.blend.spine.reshapeSegment", json!({"segment": 0, "t": 1.5, "dx": 5, "dy": 5}), "`t` must be from 0 to 1, not 1.5"),
        ("stroke.widthPoint.set", json!({"id": id, "t": 2, "left": 1, "right": 1}), "`t` must be from 0 to 1, not 2"),
        ("stroke.widthPoint.copy", json!({"id": id, "index": 0, "t": 2}), "`t` must be from 0 to 1, not 2"),
        ("object.repeat.grid", json!({"rows": 0}), "`rows` must be from 1 to 500, not 0"),
        ("object.repeat.grid", json!({"cols": 501}), "`cols` must be from 1 to 500, not 501"),
        ("object.repeat.grid", json!({"cols": 3.5}), "`cols` must be a whole number from 1 to 500, not 3.5"),
        ("shape.rectangularGrid", json!({"x": 0, "y": 0, "width": 10, "height": 10, "rows": 1000}), "`rows` must be from 0 to 999, not 1000"),
        ("shape.rectangularGrid", json!({"x": 0, "y": 0, "width": 10, "height": 10, "columns": 1000}), "`columns` must be from 0 to 999, not 1000"),
        ("shape.polarGrid", json!({"x": 0, "y": 0, "width": 10, "height": 10, "concentric": 1000}), "`concentric` must be from 0 to 999, not 1000"),
        ("shape.polarGrid", json!({"x": 0, "y": 0, "width": 10, "height": 10, "radial": 1000}), "`radial` must be from 0 to 999, not 1000"),
        ("object.puppetWarp", json!({"pins": [[0, 0]], "moved": [[5, 5]], "expand": -1}), "`expand` must be from 0 to 1000, not -1"),
        ("object.puppetWarp.pins", json!({"expand": 1001}), "`expand` must be from 0 to 1000, not 1001"),
        ("object.envelope.makeWithWarp", json!({"bend": 150}), "`bend` must be from -100 to 100, not 150"),
        ("object.envelope.makeWithWarp", json!({"horizontalDistortion": -101}), "`horizontalDistortion` must be from -100 to 100, not -101"),
        ("object.mesh.create", json!({"highlight": -5}), "`highlight` must be from 0 to 100, not -5"),
        ("object.path.offsetPath", json!({"offset": 5, "miterLimit": 0.5}), "`miterLimit` must be from 1 to 500, not 0.5"),
        ("addon.contour.set", json!({"offset": 5, "miterLimit": 501}), "`miterLimit` must be from 1 to 500, not 501"),
        ("object.path.simplify", json!({"cornerAngle": 181}), "`cornerAngle` must be from 0 to 180, not 181"),
        ("shapeBuilder.merge", json!({"points": [[50, 50]], "erase": true, "tolerance": -1}), "`tolerance` must be from 0 to 1000, not -1"),
        ("shapeBuilder.merge", json!({"points": [[50, 50]], "tolerance": 1001}), "`tolerance` must be from 0 to 1000, not 1001"),
        ("livePaint.strokeEdge", json!({"group": id, "point": [50, 0], "tolerance": 1001}), "`tolerance` must be from 0 to 1000, not 1001"),
        ("edit.colors.adjustBalance", json!({"r": 200}), "`r` must be from -100 to 100, not 200"),
        ("edit.colors.overprintBlack", json!({"percentage": 101}), "`percentage` must be from 0 to 100, not 101"),
        ("symbol.adjust", json!({"tool": "size", "points": [[0, 0]], "radius": 0}), "`radius` must be from 1 to 2000, not 0"),
        ("symbol.adjust", json!({"tool": "size", "points": [[0, 0]], "intensity": 11}), "`intensity` must be from 1 to 10, not 11"),
        ("artboard.rearrange", json!({"spacing": 200_000}), "`spacing` must be from -100000 to 100000, not 200000"),
    ];
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    for (cmd, p, want) in calls {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
        assert!(state(&s) == before, "{cmd} {p} changed the document");
    }
    s.execute("path.insertAnchor", &json!({"id": id, "segment": 0, "t": 1})).unwrap();
    for sides in [3, 1000] {
        s.execute("shape.polygon", &polygon(sides)).unwrap();
    }
}

/// A number past the one limit of its param, or outside the range of a flare, Transform Each or type
/// setting, is refused with an error that names the param, and changes nothing. The limit is accepted.
#[test]
fn a_number_past_its_limit_is_refused() {
    let (mut s, id) = square();
    let text = s.execute("text.create", &json!({"x": 20, "y": 200, "text": "abc"})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let flare = |key: &str, count: u32| json!({"cx": 50, "cy": 50, key: count});
    let rectangle = |radius: i32| json!({"x": 0, "y": 0, "width": 40, "height": 40, "radius": radius});
    let reshape = |tol: i32| json!({"id": id, "x": 0, "y": 0, "dx": 5, "dy": 5, "tol": tol});
    let calls = [
        ("shape.flare", flare("rays", 51), "`rays` must be from 0 to 50, not 51"),
        ("shape.flare", json!({"cx": 50, "cy": 50, "rays": 1e20}), "`rays` must be from 0 to 50, not 100000000000000000000"),
        ("shape.flare", flare("rings", 51), "`rings` must be from 0 to 50, not 51"),
        ("shape.rectangle", rectangle(-5), "`radius` must be 0 or more, not -5"),
        ("path.reshape", reshape(-1), "`tol` must be 0 or more, not -1"),
        ("object.mesh.create", json!({"ids": [id], "tolerance": -1}), "`tolerance` must be 0 or more, not -1"),
        ("object.mesh.addLine", json!({"id": id,"x": 50, "y": 50, "tolerance": -1}), "`tolerance` must be 0 or more, not -1"),
        ("object.createTrimMarks", json!({"offset": -1}), "`offset` must be 0 or more, not -1"),
        ("object.createTrimMarks", json!({"length": 0}), "`length` must be 0.1 or more, not 0"),
        ("object.createTrimMarks", json!({"style": "japanese", "bleed": -1}), "`bleed` must be 0 or more, not -1"),
        ("object.createTrimMarks", json!({"weight": 0}), "`weight` must be 0.01 or more, not 0"),
        ("object.transformEach", json!({"rotate": 90, "reference": 9}), "`reference` must be from 0 to 8, not 9"),
        ("object.transformEach", json!({"rotate": 90, "reference": 1e20}), "`reference` must be from 0 to 8, not 100000000000000000000"),
        ("object.transformEach", json!({"moveH": 50, "random": true, "seed": 0}), "`seed` must be 1 or more, not 0"),
        (
            "object.transformEach",
            json!({"moveH": 50, "random": true, "seed": 1e20}),
            "`seed` must be at most 18446744073709551615, not 100000000000000000000",
        ),
        ("graph.create", json!({"x": 0, "y": 0, "width": 0.5}), "`width` must be 1 or more, not 0.5"),
        ("graph.create", json!({"x": 0, "y": 0, "height": -100}), "`height` must be 1 or more, not -100"),
        ("text.setStyle", json!({"ids": [text], "leading": 0}), "`leading` must be from 0.1 to 5000, not 0"),
        ("text.setStyle", json!({"ids": [text], "strokeWidth": 1001}), "`strokeWidth` must be from 0 to 1000, not 1001"),
        ("text.setRangeStyle", json!({"id": text, "start": 0, "end": 2, "leading": 5001}), "`leading` must be from 0.1 to 5000, not 5001"),
        ("text.setRangeStyle", json!({"id": text, "start": 0, "end": 2, "strokeWidth": -1}), "`strokeWidth` must be from 0 to 1000, not -1"),
        ("text.newTypeStyle", json!({"leading": 5001}), "`leading` must be from 0.1 to 5000, not 5001"),
    ];
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    for (cmd, p, want) in calls {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
        assert!(state(&s) == before, "{cmd} {p} changed the document");
    }
    for (cmd, p) in [
        ("path.reshape", reshape(0)),
        ("object.transformEach", json!({"moveH": 50, "random": true, "seed": 1, "reference": 8})),
        ("object.createTrimMarks", json!({"offset": 0, "length": 0.1, "weight": 0.01})),
        ("text.setStyle", json!({"ids": [text], "leading": 5000, "strokeWidth": 1000})),
        ("shape.rectangle", rectangle(0)),
        ("shape.flare", flare("rays", 50)),
        ("graph.create", json!({"x": 0, "y": 0, "width": 1, "height": 1})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(r.is_ok(), "{cmd} {p}: {r:?}");
    }
}

/// A flare whose stored settings hold more rays than `shape.flare` takes can still be edited, while an
/// edit cannot give it more than 50.
#[test]
fn a_flare_stored_with_too_many_rays_stays_editable() {
    let (mut s, _) = square();
    let made = s.execute("shape.flare", &json!({"cx": 50, "cy": 50, "rays": 50})).unwrap();
    let id = crate::NodeId(made["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().extras_mut().flare.as_deref_mut().unwrap().params["rays"] = json!(60);
    let r = s.execute("shape.editFlare", &json!({"ids": [id.0], "rays": 51}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`rays` must be from 0 to 50, not 51"), "{r:?}");
    s.execute("shape.editFlare", &json!({"ids": [id.0], "rings": 3})).unwrap();
    let spec = crate::flare_settings(&s.doc().unwrap().doc, id).unwrap();
    assert_eq!((spec.params["rays"].as_f64(), spec.params["rings"].as_f64()), (Some(50.0), Some(3.0)));
}

/// Transform Again repeats a Transform Each that a saved step ran with a reference point and a seed
/// that a new command refuses.
#[test]
fn transform_again_repeats_a_saved_transform_each_past_its_limits() {
    let after = |play: fn(&mut Session, &str, &Value) -> Result<Value, EngineError>, reference: u32, seed: Value| {
        let (mut s, id) = square();
        play(&mut s, "object.transformEach", &json!({"rotate": 30, "random": true, "reference": reference, "seed": seed})).unwrap();
        s.execute("object.transformAgain", &json!({})).unwrap();
        anchors(&s, id)
    };
    for (saved_seed, live_seed) in [(json!(0), json!(1)), (json!(1e20), json!(u64::MAX))] {
        let saved = after(Session::replay, 9, saved_seed);
        let live = after(Session::execute, 8, live_seed);
        assert_eq!(saved, live);
    }
}

#[test]
fn resetting_an_envelope_with_warp_refuses_distortion_outside_its_range() {
    let (mut s, id) = square();
    s.execute("object.envelope.makeWithWarp", &json!({"ids": [id]})).unwrap();
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    let r = s.execute("object.envelope.resetWithWarp", &json!({"verticalDistortion": 101}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "`verticalDistortion` must be from -100 to 100, not 101"), "{r:?}");
    assert_eq!(state(&s), before);
}

#[test]
fn a_grid_repeat_option_or_symbol_spray_number_outside_its_range_is_refused() {
    use vectorcraft_doc::{NodeKind, RepeatKind};

    let (mut s, id) = square();
    let symbol = s.execute("symbol.new", &json!({"ids": [id], "name": "Square", "keepArt": true})).unwrap();
    let grid = s.execute("object.repeat.grid", &json!({"ids": [id]})).unwrap();
    let grid = crate::NodeId(grid["id"].as_u64().unwrap());
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let before = state(&s);
    for (cmd, p, want) in [
        ("object.repeat.options", json!({"rows": 0}), "`rows` must be from 1 to 500, not 0"),
        ("object.repeat.options", json!({"rows": 4, "cols": 501}), "`cols` must be from 1 to 500, not 501"),
        ("object.repeat.options", json!({"rows": 2.5}), "`rows` must be a whole number from 1 to 500, not 2.5"),
        ("object.repeat.options", json!({"cols": -1}), "`cols` must be from 1 to 500, not -1"),
        ("symbol.spray", json!({"points": [[50, 50]], "name": symbol["name"], "radius": 0}), "`radius` must be from 1 to 2000, not 0"),
        ("symbol.spray", json!({"points": [[50, 50]], "name": symbol["name"], "scale": 101}), "`scale` must be from 0.01 to 100, not 101"),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
        assert!(state(&s) == before, "{cmd} {p} changed the document");
    }
    s.replay("object.repeat.options", &json!({"rows": 2.5, "cols": 501})).unwrap();
    let node = s.doc().unwrap().doc.node(grid).unwrap();
    assert!(matches!(&node.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Grid { rows: 2, cols: 500, .. })));
}

/// Refused rows or columns leave the typing in progress as it is.
#[test]
fn a_refused_grid_count_leaves_the_typing_in_progress() {
    let (mut s, id) = square();
    let grid = s.execute("object.repeat.grid", &json!({"ids": [id]})).unwrap();
    let grid = crate::NodeId(grid["id"].as_u64().unwrap());
    let text = s.execute("text.create", &json!({"x": 10, "y": 300, "text": "a"})).unwrap()["id"].clone();
    let view = crate::ViewInfo::default();
    s.select_tool("type", view).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": text, "anchor": 1, "caret": 1}));
    s.tool_text("b", view).unwrap();
    s.doc_mut().unwrap().selection.set([grid]);
    assert!(s.typing_in_progress());
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    for p in [json!({"rows": 0}), json!({"cols": 501})] {
        let r = s.execute("object.repeat.options", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { .. })), "{p}: {r:?}");
        assert!(s.typing_in_progress(), "{p}");
        assert!((s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len()) == before, "{p}");
    }
}

/// The options of a radial repeat do not read `rows` and `cols`.
#[test]
fn a_radial_repeat_does_not_read_grid_counts() {
    use vectorcraft_doc::{NodeKind, RepeatKind};

    let (mut s, id) = square();
    let radial = s.execute("object.repeat.radial", &json!({"ids": [id]})).unwrap();
    let radial = crate::NodeId(radial["id"].as_u64().unwrap());
    s.execute("object.repeat.options", &json!({"instances": 5, "rows": 0, "cols": 501})).unwrap();
    let node = s.doc().unwrap().doc.node(radial).unwrap();
    assert!(matches!(&node.kind, NodeKind::Repeat(spec) if matches!(spec.kind, RepeatKind::Radial { instances: 5, .. })));
}

/// A saved step recorded with a number outside its range, as older versions accepted it, plays with
/// the nearest end of the range.
#[test]
fn a_saved_step_with_a_number_outside_its_range_still_plays() {
    let after = |cmd: &str, saved: Value, live: Value| {
        let (mut replayed, id) = square();
        let (mut run, _) = square();
        for s in [&mut replayed, &mut run] {
            s.execute("paint.setFill", &json!({"color": "#204060"})).unwrap();
        }
        let made = replayed.replay(cmd, &saved).unwrap();
        assert_eq!(made, run.execute(cmd, &live).unwrap(), "{cmd}");
        let node = |s: &Session| s.doc().unwrap().doc.node(crate::NodeId(made["id"].as_u64().unwrap_or(id))).cloned();
        let changed = node(&replayed);
        assert!(changed.is_some(), "{cmd}");
        assert!(changed == node(&run), "{cmd}");
    };
    let polygon = |sides: u32| json!({"cx": 50, "cy": 50, "radius": 20, "sides": sides});
    after("shape.polygon", polygon(2), polygon(3));
    after("object.repeat.grid", json!({"rows": 2.5, "cols": 501}), json!({"rows": 2, "cols": 500}));
    let grid = |rows: u32| json!({"x": 0, "y": 0, "width": 10, "height": 10, "rows": rows, "columns": 0});
    after("shape.rectangularGrid", grid(1000), grid(999));
    after("edit.colors.adjustBalance", json!({"r": 200}), json!({"r": 100}));
    let flare = |key: &str, count: u32| json!({"cx": 50, "cy": 50, key: count});
    after("shape.flare", flare("rays", 60), flare("rays", 50));
    after("shape.flare", flare("rings", 60), flare("rings", 50));
    let rectangle = |radius: i32| json!({"x": 0, "y": 0, "width": 40, "height": 40, "radius": radius});
    after("shape.rectangle", rectangle(-5), rectangle(0));
    after("object.transformEach", json!({"rotate": 30, "reference": 9}), json!({"rotate": 30, "reference": 8}));
    let transform = |seed: Value| json!({"rotate": 30, "random": true, "seed": seed});
    after("object.transformEach", transform(json!(1e20)), transform(json!(u64::MAX)));
    after("object.mesh.create", json!({"tolerance": -1}), json!({"tolerance": 0}));
    let trim_marks = |offset: f64, length: f64, weight: f64| json!({"offset": offset, "length": length, "weight": weight});
    after("object.createTrimMarks", trim_marks(-1.0, 0.0, 0.0), trim_marks(0.0, 0.1, 0.01));
    let graph = |width: f64, height: f64| json!({"x": 10, "y": 10, "width": width, "height": height});
    after("graph.create", graph(-200.0, 0.5), graph(200.0, 1.0));
}

#[test]
fn a_saved_edit_uses_the_limit_for_an_existing_object() {
    let setup = || {
        let (mut s, path) = square();
        let flare = s.execute("shape.flare", &json!({"cx": 50, "cy": 50})).unwrap()["id"].as_u64().unwrap();
        let text = s.execute("text.create", &json!({"x": 20, "y": 200, "text": "abc"})).unwrap()["id"].as_u64().unwrap();
        (s, [path, flare, text])
    };
    let (mut replayed, ids) = setup();
    let (mut run, live_ids) = setup();
    assert_eq!(ids, live_ids);
    let [path, flare, text] = ids;
    let reshape = |tol: i32| json!({"id": path, "x": 1, "y": 0, "dx": 5, "dy": 5, "tol": tol});
    let edit_flare = |rays: u32| json!({"ids": [flare], "rays": rays});
    let style = |leading: f64, stroke_width: u32| json!({"ids": [text], "leading": leading, "strokeWidth": stroke_width});
    let range_style = |leading: u32, stroke_width: u32| json!({"id": text, "start": 0, "end": 2, "leading": leading, "strokeWidth": stroke_width});
    type PlaybackCase = (&'static str, u64, Value, Value);
    let cases: [PlaybackCase; 4] = [
        ("path.reshape", path, reshape(-1), reshape(0)),
        ("shape.editFlare", flare, edit_flare(60), edit_flare(50)),
        ("text.setRangeStyle", text, range_style(5001, 1001), range_style(5000, 1000)),
        ("text.setStyle", text, style(0.0, 1001), style(0.1, 1000)),
    ];
    for (cmd, id, saved, live) in cases {
        assert_eq!(replayed.replay(cmd, &saved).unwrap(), run.execute(cmd, &live).unwrap(), "{cmd}");
        let id = crate::NodeId(id);
        let saved_node = replayed.doc().unwrap().doc.node(id).unwrap();
        let live_node = run.doc().unwrap().doc.node(id).unwrap();
        assert!(saved_node == live_node, "{cmd}");
    }
}

/// Local readers share the live-null contract, including mixed requests that could otherwise edit.
#[test]
fn local_null_readers_reject_before_editing_and_keep_saved_defaults() {
    let cases = [
        ("object.setProps", json!({"opacity": 50, "name": null}), "name"),
        ("object.setProps", json!({"opacity": 50, "blend": null}), "blend"),
        ("object.setProps", json!({"opacity": 50, "data": null}), "data"),
        ("text.create", json!({"x": 0, "y": 0, "text": "Hi", "leadingModel": null}), "leadingModel"),
        ("artboard.new", json!({"side": null}), "side"),
        ("paint.setFill", json!({"color": "#0000ff", "opacity": null}), "opacity"),
        ("select.color", json!({"fill": null, "stroke": "#000000"}), "fill"),
        ("select.key", json!({"guide": null}), "guide"),
        ("addon.shapes.configure", json!({"radius": 5, "arcMode": null}), "arcMode"),
        ("addon.shapes.configure", json!({"radius": 5, "radii": null}), "radii"),
        ("recolor.reduce", json!({"colors": null}), "colors"),
        ("recolor.reduce", json!({"method": null}), "method"),
        ("recolor.reduce", json!({"limitTo": null}), "limitTo"),
        ("recolor.reduce", json!({"preserve": null}), "preserve"),
        ("recolor.apply", json!({"map": {"#ff0000": "#0000ff"}, "globalAdjust": null}), "globalAdjust"),
        ("object.vectorHalftone", json!({"color": null}), "color"),
        ("paint.setFill", json!({"swatch": "Null test", "tint": null}), "tint"),
        ("object.rasterize", json!({"clipBounds": null}), "clipBounds"),
        ("object.rasterize", json!({"antiAlias": null}), "antiAlias"),
        ("object.rasterize", json!({"padding": null}), "padding"),
        ("object.rasterize", json!({"colorModel": null}), "colorModel"),
        ("object.rasterize", json!({"clippingMask": null}), "clippingMask"),
        ("file.place", json!({"name": "a.txt", "dataBase64": "SGk=", "text": {"replaceSpaces": null}}), "replaceSpaces"),
    ];
    let mut accepted = Vec::new();
    for (command, params, key) in cases {
        let (mut s, id) = square();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("swatch.new", &json!({"name": "Null test", "color": "#0000ff"})).unwrap();
        let snapshot = |s: &Session| {
            let st = s.doc().unwrap();
            (st.doc.clone(), st.history.undo.len(), st.history.redo.len(), st.revision, st.selection.clone())
        };
        let before = snapshot(&s);
        let error = match s.execute(command, &params) {
            Err(error) => error.to_string(),
            Ok(_) => {
                accepted.push(format!("{command}: {key}"));
                continue;
            }
        };
        assert!(error.contains(key), "{command} {params}: {error}");
        assert!(snapshot(&s) == before, "{command}: refused without an edit");
        // Saved nulls do exactly what omitted keys do, including nested options.
        let mut omitted = params.clone();
        if command == "file.place" {
            omitted["text"].as_object_mut().unwrap().remove(key);
        } else {
            omitted.as_object_mut().unwrap().remove(key);
        }
        let saved = s.replay(command, &params).unwrap();
        let saved_doc = s.doc().unwrap().doc.clone();
        let (mut other, other_id) = square();
        assert_eq!(other_id, id);
        other.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        other.execute("swatch.new", &json!({"name": "Null test", "color": "#0000ff"})).unwrap();
        let live = other.execute(command, &omitted).unwrap();
        assert_eq!(saved, live, "{command}: same result with omitted keys");
        assert!(saved_doc == other.doc().unwrap().doc, "{command}: same artwork with omitted keys");
    }
    assert!(accepted.is_empty(), "live null was accepted: {accepted:?}");
}

#[test]
fn local_text_null_readers_reject_mixed_edits_and_replay() {
    // Exercise each local formatting reader, rather than accepting a generic "nothing to change".
    let keys = [
        "mojikumi",
        "kinsoku",
        "kinsokuType",
        "direction",
        "leadingModel",
        "burasagari",
        "kashida",
        "singleWordJustification",
        "autoLeading",
        "composer",
        "antiAlias",
        "charDirection",
        "warichuLines",
        "warichuCharsBefore",
        "warichuCharsAfter",
        "warichuGap",
        "warichuAlign",
        "tcyUpDown",
        "akiLeft",
        "tsume",
        "digits",
        "glyphForm",
        "language",
        "fontAxes",
        "charAlign",
        "fontHeightReference",
        "listLevel",
        "startNumber",
    ];
    let (mut s, _) = square();
    let id = s.execute("text.create", &json!({"x": 0, "y": 30, "text": "ab"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let snapshot = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.history.undo.len(), st.revision)
    };
    for key in keys {
        let before = snapshot(&s);
        let params = json!({"leftIndent": 30, key: null});
        let error = s.execute("text.setFormat", &params).unwrap_err().to_string();
        assert!(error.contains(key), "{key}: {error}");
        assert!(snapshot(&s) == before, "{key}: no edit or undo step");
        s.replay("text.setFormat", &params).unwrap();
    }
    for (command, params, key) in [
        ("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "features": null, "size": 20}), "features"),
        ("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "featureChanges": null, "size": 20}), "featureChanges"),
        ("type.insert", json!({"code": null, "unicode": "00B0"}), "code"),
        ("text.touchType", json!({"id": id, "start": 1, "dx": null, "dy": -2}), "dx"),
        ("text.touchType", json!({"id": id, "start": 1, "dx": 2, "dy": null}), "dy"),
    ] {
        let before = snapshot(&s);
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains(key), "{command}: {error}");
        assert!(snapshot(&s) == before, "{command}: no edit or undo step");
        s.replay(command, &params).unwrap();
    }
}

#[test]
fn saved_effect_alias_keeps_loose_paths_separate() {
    for saved in [false, true] {
        for alias in [false, true] {
            let (mut s, a) = square();
            let b = s.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
            let params = if alias { json!({"id": "pathfinder.add"}) } else { json!({"effect": "pathfinder.add"}) };
            let result = if saved { s.replay("effect.apply", &params) } else { s.execute("effect.apply", &params) }.unwrap();
            let d = &s.doc().unwrap().doc;
            if alias {
                assert!(result.get("grouped").is_none());
                for id in [a, b] {
                    assert_eq!(d.node(crate::NodeId(id)).unwrap().appearance.effects.len(), 1);
                }
            } else {
                assert_eq!(result["grouped"], true);
            }
        }
    }
}

#[test]
fn saved_wrap_null_options_read_back_without_overwriting_other_objects() {
    let (mut s, a) = square();
    let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    for (id, offset) in [(a, 10), (b, 20)] {
        s.execute("object.textWrap.options", &json!({"ids": [id], "offset": offset})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let params = json!({"offset": null, "invert": null});
    s.replay("object.textWrap.options", &params).unwrap();
    assert!(s.doc().unwrap().doc == before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(s.execute("object.textWrap.options", &params).is_err());
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn saved_same_appearance_can_be_reselected_without_null_item() {
    for item in [json!(null), json!(1)] {
        let (mut s, a) = square();
        s.execute("shape.rectangle", &json!({"x": 150, "y": 0, "width": 100, "height": 100})).unwrap();
        s.execute("select.set", &json!({"ids": [a]})).unwrap();
        s.replay("select.same.appearanceAttribute", &json!({"item": item})).unwrap();
        let selected = s.doc().unwrap().selection.objects.clone();
        assert_eq!(selected.len(), 2);
        let params = &s.doc().unwrap().last_selection_cmd.as_ref().unwrap().params;
        assert_eq!(params.get("item"), if item.is_null() { None } else { Some(&item) });
        s.execute("select.reselect", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, selected);
    }
}

#[test]
fn touch_type_null_movement_is_rejected_before_a_character_changes() {
    let (mut s, _) = square();
    let id = s.execute("text.create", &json!({"x": 0, "y": 30, "text": "ab"})).unwrap()["id"].as_u64().unwrap();
    for (key, other) in [("dx", "dy"), ("dy", "dx")] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let params = json!({"id": id, "start": 1, key: null, other: 2});
        let error = s.execute("text.touchType", &params).unwrap_err().to_string();
        assert!(error.contains(key), "{error}");
        assert!(s.doc().unwrap().doc == before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        s.replay("text.touchType", &params).unwrap();
    }
}

#[test]
fn saved_selection_filters_can_be_reselected_without_null_options() {
    for (command, params, key) in [
        ("select.color", json!({"fill": "#ff0000", "stroke": null}), "stroke"),
        ("select.byNote", json!({"note": "tag", "caseSensitive": null}), "caseSensitive"),
    ] {
        let (mut s, _) = square();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("attributes.set", &json!({"note": "tag"})).unwrap();
        s.replay(command, &params).unwrap();
        let selected = s.doc().unwrap().selection.objects.clone();
        assert!(!selected.is_empty());
        assert!(s.doc().unwrap().last_selection_cmd.as_ref().unwrap().params.get(key).is_none());
        s.execute("select.reselect", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, selected);
        assert!(s.execute(command, &params).is_err());
    }
}

#[test]
fn effect_alias_keeps_object_default_and_explicit_items() {
    for saved in [false, true] {
        for alias in [false, true] {
            for item in [None, Some(json!(null)), Some(json!(0)), Some(json!(999))] {
                let (mut s, id) = square();
                s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
                let mut params = if alias { json!({"id": "blur.gaussian"}) } else { json!({"effect": "blur.gaussian"}) };
                params["params"] = json!({"radius": 3});
                if let Some(item) = &item {
                    params["item"] = item.clone();
                }
                let before = s.doc().unwrap().doc.clone();
                let undo = s.doc().unwrap().history.undo.len();
                let result = if saved { s.replay("effect.apply", &params) } else { s.execute("effect.apply", &params) };
                if item == Some(json!(999)) {
                    assert!(result.is_err());
                    assert!(s.doc().unwrap().doc == before);
                    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
                    continue;
                }
                result.unwrap();
                let appearance = &s.doc().unwrap().doc.node(crate::NodeId(id)).unwrap().appearance;
                let top = item.as_ref().map_or(alias, serde_json::Value::is_null);
                assert_eq!(appearance.effects.is_empty(), !top, "alias={alias}, saved={saved}, item={item:?}");
                assert_eq!(appearance.items[0].effects().is_empty(), top);
            }
        }
    }
}

#[test]
fn distribution_spacing_refuses_live_null_and_replays_as_omitted() {
    for (command, direction) in [("object.distribute", "horizontal"), ("object.distributeSpacing", "axis")] {
        let setup = || {
            let (mut s, a) = square();
            let b = s.execute("shape.rectangle", &json!({"x": 150, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            let c = s.execute("shape.rectangle", &json!({"x": 500, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
            s
        };
        let mut s = setup();
        let params = json!({direction: if direction == "axis" { "horizontal" } else { "left" }});
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        for value in [json!(null), json!("10"), json!({})] {
            let mut invalid = params.clone();
            invalid["spacing"] = value;
            let error = s.execute(command, &invalid).unwrap_err().to_string();
            assert!(error.contains("spacing"), "{error}");
            assert!(s.doc().unwrap().doc == before);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        }
        let mut saved = params.clone();
        saved["spacing"] = json!(null);
        s.replay(command, &saved).unwrap();
        let mut live = setup();
        live.execute(command, &params).unwrap();
        assert!(s.doc().unwrap().doc == live.doc().unwrap().doc);
        assert!(s.doc().unwrap().doc != before);
        let mut explicit = setup();
        let mut params = params;
        params["spacing"] = json!(10);
        explicit.execute(command, &params).unwrap();
        assert!(explicit.doc().unwrap().doc != before);
    }
}

/// An optional param of the wrong type is refused with an error that names its key, and is not read as
/// its default. The document, the preferences and the undo history stay as they were.
#[test]
fn an_optional_param_of_the_wrong_type_is_refused_not_read_as_its_default() {
    let (mut s, id) = square();
    s.execute("view.saved.new", &json!({"name": "Front", "center": [0, 0], "zoom": 1})).unwrap();
    let base = s.execute("document.inspect", &json!({})).unwrap();
    let patch =
        |key: &str, value: Value| json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "remove": [id], key: value});
    let mixed = json!(["A", 5]);
    let cases: [(&str, Value, &str); _] = [
        // Words that choose what a command does.
        ("path.average", json!({"axis": 5}), "axis"),
        ("path.average", json!({"axis": "sideways"}), "axis"),
        ("path.mirrorCut", json!({"axis": 5}), "axis"),
        ("path.mirrorCut", json!({"keep": 5}), "keep"),
        ("path.setHandle", json!({"id": id, "anchor": 0, "which": 5, "x": 9, "y": 9}), "which"),
        ("path.setHandle", json!({"id": id, "anchor": 0, "which": "outer", "x": 9, "y": 9}), "which"),
        ("path.setHandle", json!({"id": id, "anchor": 0, "which": "out", "x": 9, "y": 9, "with": 5}), "with"),
        ("path.setHandle", json!({"id": id, "anchor": 0, "which": "out", "x": 9, "y": 9, "with": [{"id": id, "anchor": 1, "which": 5}]}), "which"),
        ("select.sharedPoints", json!({"x": 0, "y": 0, "mode": 5}), "mode"),
        ("object.repeater.make", json!({"ids": [id], "createMode": 5}), "createMode"),
        ("art.find", json!({"mode": 5}), "mode"),
        ("art.find", json!({"scope": 5}), "scope"),
        ("action.batch", json!({"commands": [{"command": "edit.copy"}], "source": 5}), "source"),
        ("select.magicWand", json!({"id": id, "mode": 5}), "mode"),
        ("layer.highlight", json!({"ids": [id], "mode": 5}), "mode"),
        ("links.list", json!({"show": 5}), "show"),
        ("links.list", json!({"sort": 5}), "sort"),
        ("document.info", json!({"category": 5}), "category"),
        ("document.info", json!({"format": 5}), "format"),
        ("perspective.plane.move", json!({"plane": "left", "by": 5, "objects": 5}), "objects"),
        ("perspective.attach", json!({"plane": 5}), "plane"),
        ("perspective.move", json!({"from": [0, 0], "to": [5, 5], "plane": 5}), "plane"),
        ("path.curvatureEdit", json!({"id": id, "op": "move", "anchor": 0, "x": 5, "y": 5, "from": 5}), "from"),
        ("select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": 5}), "mode"),
        ("view.drawMode", json!({"mode": 5}), "mode"),
        ("object.mesh.create", json!({"appearance": 5}), "appearance"),
        ("flattener.preview", json!({"highlight": 5}), "highlight"),
        ("flattener.preview", json!({"preset": 5}), "preset"),
        ("object.flattenTransparency", json!({"preset": 5}), "preset"),
        ("object.flattenTransparency", json!({"options": 5}), "options"),
        ("text.spelling.suggest", json!({"word": "teh", "lang": 5}), "lang"),
        ("file.newPresets", json!({"category": 5}), "category"),
        ("document.exportForScreens", json!({"exportPreset": 5}), "exportPreset"),
        ("document.exportForWeb", json!({"preset": 5, "format": "png24", "width": 16}), "preset"),
        ("prefs.get", json!({"key": 5}), "key"),
        ("colorTheme.save", json!({"colors": ["#ff0000"], "rule": 5}), "rule"),
        ("file.formatOptions", json!({"format": 5}), "format"),
        ("file.new", json!({"orientation": 5}), "orientation"),
        // Names and text.
        ("file.new", json!({"title": 5}), "title"),
        ("text.create", json!({"x": 0, "y": 0, "text": 5}), "text"),
        ("text.create", json!({"x": 0, "y": 0, "text": "Hi", "font": 5}), "font"),
        ("text.fontList", json!({"family": 5}), "family"),
        ("importMatches.list", json!({"query": 5}), "query"),
        ("library.create", json!({"name": 5}), "name"),
        ("graphicStyle.new", json!({"name": 5}), "name"),
        ("symbol.new", json!({"name": 5}), "name"),
        ("symbol.place", json!({"name": 5}), "name"),
        ("paraStyle.new", json!({"name": 5}), "name"),
        ("brush.new", json!({"type": "calligraphic", "name": 5}), "name"),
        ("brush.saveLibrary", json!({"name": 5}), "name"),
        ("symbol.saveLibrary", json!({"name": 5}), "name"),
        ("assets.add", json!({"ids": [id], "name": 5}), "name"),
        ("dataset.new", json!({"name": 5}), "name"),
        ("colorTheme.save", json!({"colors": ["#ff0000"], "name": 5}), "name"),
        ("print.presets.save", json!({"name": 5}), "name"),
        ("print.presets.save", json!({"preset": 5}), "preset"),
        ("pdf.preset.save", json!({"name": 5}), "name"),
        ("pdf.preset.save", json!({"description": 5}), "description"),
        ("webExport.presets.save", json!({"name": "Test Web", "newName": 5}), "newName"),
        ("flattener.presets.save", json!({"name": 5}), "name"),
        ("perspective.presets.save", json!({"name": 5}), "name"),
        ("command.batch", json!({"label": 5, "commands": []}), "label"),
        ("command.batch", json!({"discard": true, "label": 5, "commands": [{"command": "edit.copy", "params": {}}]}), "label"),
        (
            "shape.drawTrail",
            json!({"label": 5, "commands": [{"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 10, "height": 10}}]}),
            "label",
        ),
        ("document.patch", patch("label", json!(5)), "label"),
        ("document.patch", patch("editLocked", json!("yes")), "editLocked"),
        ("prefs.set", json!({"key": 5, "value": 1}), "key"),
        // Lists, objects and whole numbers.
        ("graphicStyle.delete", json!({"names": mixed}), "names"),
        ("graphicStyle.merge", json!({"names": "Default"}), "names"),
        ("print.presets.export", json!({"names": mixed}), "names"),
        ("pdf.preset.export", json!({"names": mixed}), "names"),
        ("flattener.presets.export", json!({"names": mixed}), "names"),
        ("brush.saveLibrary", json!({"names": mixed}), "names"),
        ("view.saved.edit", json!({"edits": "Front"}), "edits"),
        ("prefs.set", json!({"values": 5}), "values"),
        ("node.move", json!({"id": id, "index": "0"}), "index"),
    ];
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.history.undo.len(), st.selection.clone(), serde_json::to_value(&s.prefs).unwrap(), s.clipboard.is_empty())
    };
    let before = state(&s);
    let mut wrong = vec![];
    for (command, params, key) in cases {
        match s.execute(command, &params) {
            Err(EngineError::BadParams { msg, .. }) if msg.contains(key) => {}
            other => wrong.push(format!("{command} {params}: {other:?}")),
        }
        if state(&s) != before {
            wrong.push(format!("{command} {params}: the refused call changed something"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn saved_selection_edits_refuse_a_non_list() {
    let (mut s, _) = square();
    s.execute("select.save", &json!({"name": "Front"})).unwrap();
    let before = s.doc().unwrap().history.undo.len();
    let error = s.execute("select.editSaved", &json!({"name": "Front", "newName": "Back", "edits": 5})).unwrap_err();
    assert!(matches!(error, EngineError::BadParams { msg, .. } if msg.contains("`edits`")));
    assert_eq!(s.execute("select.savedList", &json!({})).unwrap(), json!(["Front"]));
    assert_eq!(s.doc().unwrap().history.undo.len(), before);
}

/// A switch that is not true or false is refused with an error that names its key, and is not read as its
/// default. The document, the preferences and the undo history stay as they were.
#[test]
fn a_switch_that_is_not_true_or_false_is_refused_not_read_as_its_default() {
    let (mut s, id) = square();
    let font = |family: &str| json!({ "family": family });
    let cases: [(&str, Value, &str); _] = [
        ("assets.add", json!({"ids": [id]}), "multiple"),
        ("brush.addFromLibrary", json!({"library": "arrows", "name": "Double Arrow"}), "apply"),
        ("symbol.addFromLibrary", json!({"library": "basic shapes"}), "place"),
        ("charStyle.apply", json!({"name": "[Normal Character Style]"}), "clearOverrides"),
        ("dataset.update", json!({}), "all"),
        ("document.exportForWeb.preview", json!({"format": "png24"}), "image"),
        ("document.pdfSettings", json!({}), "includeDocument"),
        ("file.print", json!({}), "forPrinter"),
        ("file.saveCopy", json!({"format": "ai"}), "separateArtboards"),
        ("file.saveCopy", json!({"format": "vectorcraft"}), "separateArtboards"),
        ("file.saveCopy", json!({"format": "eps"}), "selectedOnly"),
        ("graphicStyle.setOptions", json!({}), "overrideCharColor"),
        ("links.findFiles", json!({}), "stop"),
        ("links.relink", json!({"path": "missing.png"}), "copy"),
        ("print.tiling.set", json!({}), "reset"),
        ("select.anchorsMany", json!({"items": []}), "add"),
        ("select.anchorsMany", json!({"items": [], "mode": "set"}), "add"),
        ("select.globalEdit", json!({}), "size"),
        ("select.globalEditOptions", json!({}), "appearance"),
        ("select.globalEditOptions", json!({}), "includeCanvas"),
        ("shaper.select", json!({"point": [50, 50]}), "source"),
        ("text.findFontFiles", json!({}), "stop"),
        ("text.fonts", json!({}), "selectionOnly"),
        ("text.replaceFont", json!({"from": font("Source Serif 4"), "to": font("Source Sans 3")}), "selectionOnly"),
        ("variable.lock", json!({}), "locked"),
        ("webExport.settings", json!({}), "reset"),
    ];
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.doc.clone(), st.history.undo.len(), st.selection.clone(), serde_json::to_value(&s.prefs).unwrap(), st.global_edit.is_some())
    };
    let before = state(&s);
    let mut wrong = vec![];
    for (command, params, key) in cases {
        for value in [json!("true"), json!(1), Value::Null] {
            // A null option of a save counts as left out.
            if value.is_null() && command == "file.saveCopy" {
                continue;
            }
            let mut params = params.clone();
            params[key] = value;
            match s.execute(command, &params) {
                Err(EngineError::BadParams { msg, .. }) if msg.contains(&format!("`{key}`")) => {}
                other => wrong.push(format!("{command} {params}: {other:?}")),
            }
            if state(&s) != before {
                wrong.push(format!("{command} {params}: the refused call changed something"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A step that an older version recorded with a switch that is not true or false plays with the default.
#[test]
fn a_saved_switch_that_is_not_true_or_false_plays_as_an_omitted_one() {
    for value in [json!("false"), json!(0), Value::Null] {
        let (mut s, _) = square();
        // Without `locked` the command turns the lock on.
        assert_eq!(s.replay("variable.lock", &json!({"locked": value})).unwrap(), json!({"locked": true}), "{value}");
        assert!(s.doc().unwrap().doc.variables.locked, "{value}");
    }
}

/// Steps of a recorded batch play with the default of such a switch, the steps that change nothing included.
#[test]
fn a_saved_batch_plays_a_query_with_a_switch_that_is_not_true_or_false() {
    let (mut s, _) = square();
    let steps = json!([
        {"command": "webExport.settings", "params": {"reset": "false"}},
        {"command": "text.fonts", "params": {"selectionOnly": "false"}},
        {"command": "document.pdfSettings", "params": {"includeDocument": 0}},
        {"command": "variable.lock", "params": {"locked": "false"}}
    ]);
    let batch = json!({ "commands": steps });
    assert!(s.execute("command.batch", &batch).is_err());
    assert!(!s.doc().unwrap().doc.variables.locked);
    s.replay("command.batch", &batch).unwrap();
    assert!(s.doc().unwrap().doc.variables.locked);
}

/// The document remembers the default of a saved step's save switch that is not true or false, so the next save
/// without options works.
#[test]
fn a_save_after_a_saved_step_with_a_wrong_switch_works() {
    let dir = std::env::temp_dir().join(format!("vc-saved-save-switch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, key) in [("square.vectorcraft", "separateArtboards"), ("square.eps", "selectedOnly")] {
        let (mut s, _) = square();
        let mut params = json!({"path": dir.join(file)});
        params[key] = json!("false");
        s.replay("file.saveAs", &params).unwrap_or_else(|e| panic!("{params}: {e}"));
        assert_eq!(s.doc().unwrap().save_options.get(key), Some(&json!(false)), "{file}");
        s.execute("document.save", &json!({})).unwrap_or_else(|e| panic!("{file}: {e}"));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The app plans a save without a command. It reads the params as those of a saved step while the session plays one:
/// Save as Template then takes another format, or a value of another type, as the native template.
#[test]
fn a_save_planned_during_a_replay_reads_a_saved_step() {
    use crate::cmd::fileio::{SaveMode, save_plan};
    let (mut s, _) = square();
    for format in [json!("pdf"), json!(5), Value::Null] {
        let params = json!({ "format": format });
        let refused = save_plan(&s, SaveMode::Template, &params).map(|plan| plan.format.id).unwrap_err().to_string();
        assert!(refused.contains("`format` must be"), "{format}: {refused}");
        let outer = s.set_replaying(true);
        let planned = save_plan(&s, SaveMode::Template, &params).map(|plan| plan.format.id);
        s.set_replaying(outer);
        assert_eq!(planned.unwrap(), "template", "{format}");
        assert!(save_plan(&s, SaveMode::Template, &params).is_err(), "{format}: a new save is refused again");
    }
}

/// An EPS save of the selected objects only is refused, with the editable file's own reason when it is asked for.
#[test]
fn an_eps_save_refuses_selected_only() {
    let (mut s, _) = square();
    for (editable, reason) in [(false, "EPS Save writes all artwork"), (true, "Editable EPS requires the whole document")] {
        let error = s.execute("file.saveCopy", &json!({"format": "eps", "editableEps": editable, "selectedOnly": true})).unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
    }
}

/// The check for text that Replace Font skips refuses the switch as the command does.
#[test]
fn skipped_font_ids_refuses_a_selection_only_that_is_not_true_or_false() {
    let (s, _) = square();
    let request = |selection_only: Value| json!({"from": {"family": "Source Serif 4"}, "selectionOnly": selection_only});
    let error = s.skipped_font_ids(&request(json!("true")), None).unwrap_err().to_string();
    assert!(error.contains("`selectionOnly` must be true or false"), "{error}");
    assert_eq!(s.skipped_font_ids(&request(json!(false)), None).unwrap(), []);
}

/// A null option of a save counts as left out. A legacy `.ai` save does not read `separateArtboards`, so it
/// accepts any value.
#[test]
fn a_save_accepts_a_null_switch_and_a_switch_it_does_not_read() {
    let (mut s, _) = square();
    for params in [
        json!({"format": "vectorcraft", "separateArtboards": null}),
        json!({"format": "eps", "options": {"selectedOnly": null}}),
        json!({"format": "eps", "editableEps": true, "options": {"selectedOnly": null}}),
        json!({"format": "ai", "aiVersion": "7", "separateArtboards": "true"}),
    ] {
        let saved = s.execute("file.saveCopy", &params).unwrap_or_else(|e| panic!("{params}: {e}"));
        assert!(saved["dataBase64"].as_str().is_some_and(|data| data.len() > 100), "{params}: {saved}");
    }
}

/// A saved step recorded with a null, or with a value of another type, for one of these params plays as if
/// the key was left out.
#[test]
fn a_saved_param_of_another_type_plays_as_an_omitted_one() {
    let lock = json!([{"command": "variable.lock", "params": {"locked": true}}]);
    for (command, omitted, key, wrong) in [
        ("path.average", json!({}), "axis", json!(5)),
        ("graphicStyle.new", json!({}), "name", json!(5)),
        ("node.move", json!({}), "index", json!("0")),
        ("select.magicWand", json!({}), "mode", json!(5)),
        ("text.create", json!({"x": 0, "y": 0, "text": "Hi"}), "font", json!(5)),
        ("text.create", json!({"x": 0, "y": 0, "text": "Hi"}), "size", json!("9 pt")),
        ("perspective.plane.move", json!({"plane": "left", "by": 5}), "objects", json!(5)),
        ("brush.addFromLibrary", json!({"library": "arrows", "name": "Double Arrow"}), "names", json!(5)),
        ("text.createInPath", json!({"mode": "area", "text": "Hi"}), "size", json!("9 pt")),
        ("command.batch", json!({ "commands": lock }), "label", json!(5)),
        ("prefs.set", json!({"key": "keyboardIncrement", "value": 3}), "values", json!(5)),
    ] {
        for value in [Value::Null, wrong] {
            let (mut s, id) = square();
            let (mut other, other_id) = square();
            assert_eq!(id, other_id);
            let mut omitted = omitted.clone();
            if command == "text.createInPath" {
                omitted["path"] = json!(id);
            }
            if matches!(command, "node.move" | "select.magicWand") {
                omitted["id"] = json!(id);
            }
            if command == "node.move" {
                // Without a `parent` the square would go to the top level, which holds only layers.
                omitted["parent"] = json!(s.doc().unwrap().doc.parent_of(crate::NodeId(id)).unwrap().0);
            }
            let mut params = omitted.clone();
            params[key] = value;
            let refused = s.execute(command, &params).unwrap_err().to_string();
            assert!(refused.contains(key), "{command} {params}: {refused}");
            let played = s.replay(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"));
            assert_eq!(played, other.execute(command, &omitted).unwrap(), "{command} {params}");
            assert!(s.doc().unwrap().doc == other.doc().unwrap().doc, "{command} {params}");
        }
    }
}

/// The parameter schema of a view command decides for a new call and for a saved step alike: a null counts as
/// left out, and a value of another type is refused and changes nothing.
#[test]
fn a_view_param_is_read_alike_in_a_new_call_and_in_a_saved_step() {
    let rename = json!({"name": "Front", "newName": "Back"});
    let edits = json!({ "edits": [rename] });
    for (command, omitted, place, key, wrong) in [
        ("view.saved.new", json!({"center": [0, 0], "zoom": 1}), "", "name", json!(5)),
        ("view.saved.edit", rename.clone(), "", "edits", json!("Front")),
        ("view.saved.edit", rename, "", "delete", json!("true")),
        ("view.saved.edit", edits, "/edits/0", "delete", json!("true")),
        ("view.saved.edit", json!({"name": "Front", "delete": true}), "", "newName", json!(5)),
    ] {
        for saved in [false, true] {
            let session = || {
                let (mut s, _) = square();
                s.execute("view.saved.new", &json!({"name": "Front", "center": [0, 0], "zoom": 1})).unwrap();
                s
            };
            let run = |s: &mut Session, value: &Value| {
                let mut params = omitted.clone();
                params.pointer_mut(place).unwrap()[key] = value.clone();
                if saved { s.replay(command, &params) } else { s.execute(command, &params) }
            };
            let (mut s, mut other) = (session(), session());
            let before = s.doc().unwrap().doc.clone();
            let refused = run(&mut s, &wrong).unwrap_err().to_string();
            assert!(refused.contains(key), "{command} {key}, saved {saved}: {refused}");
            assert!(s.doc().unwrap().doc == before, "{command} {key}, saved {saved}");
            let played = run(&mut s, &Value::Null).unwrap_or_else(|e| panic!("{command} {key}, saved {saved}: {e}"));
            assert_eq!(played, other.execute(command, &omitted).unwrap(), "{command} {key}, saved {saved}");
            assert!(s.doc().unwrap().doc == other.doc().unwrap().doc, "{command} {key}, saved {saved}");
        }
    }
}

/// The commands that read a file from `dataBase64` take a null `name` as left out, and refuse another type, in a
/// new call and in a saved step.
#[test]
fn a_null_name_of_a_file_given_as_data_counts_as_left_out() {
    let (mut s, _) = square();
    let native = s.execute("file.saveCopy", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#;
    let svg = json!(vectorcraft_format::base64_encode(svg));
    for (command, data) in [("document.open", &svg), ("file.place", &svg), ("file.newFromTemplate", &native)] {
        for saved in [false, true] {
            let run = |params: Value| {
                let (mut s, _) = square();
                let reply = if saved { s.replay(command, &params) } else { s.execute(command, &params) };
                reply.map(|reply| (reply, s.documents().len()))
            };
            let omitted = run(json!({ "dataBase64": data })).unwrap_or_else(|e| panic!("{command}, saved {saved}: {e}"));
            let null = run(json!({"dataBase64": data, "name": null})).unwrap_or_else(|e| panic!("{command}, saved {saved}: {e}"));
            assert_eq!(null, omitted, "{command}, saved {saved}");
            let refused = run(json!({"dataBase64": data, "name": 5})).unwrap_err().to_string();
            assert!(refused.contains("`name`"), "{command}, saved {saved}: {refused}");
        }
    }
}

/// A patch that an older version recorded with an `editLocked` or a `label` of another type plays with the
/// defaults. The same patch is refused when it is new.
#[test]
fn a_saved_patch_with_a_wrong_switch_or_label_plays() {
    for (key, value) in [("editLocked", json!("false")), ("editLocked", json!(1)), ("label", json!(5))] {
        let (mut s, id) = square();
        let base = s.execute("document.inspect", &json!({})).unwrap();
        let mut patch = json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "remove": [id]});
        patch[key] = value;
        let refused = s.execute("document.patch", &patch).unwrap_err().to_string();
        assert!(refused.contains(&format!("`{key}`")), "{patch}: {refused}");
        assert!(s.doc().unwrap().doc.node(crate::NodeId(id)).is_some(), "{patch}");
        s.replay("document.patch", &patch).unwrap_or_else(|e| panic!("{patch}: {e}"));
        assert!(s.doc().unwrap().doc.node(crate::NodeId(id)).is_none(), "{patch}");
    }
}

#[test]
fn paint_defaults_refuse_null_targets_before_changing_state() {
    for command in ["paint.setFill", "paint.setStroke"] {
        for key in ["id", "ids"] {
            for defaults_only in [false, true] {
                let (mut s, _) = square();
                if !defaults_only {
                    s.select_tool("livePaintBucket", crate::ViewInfo::default()).unwrap();
                }
                let mut params = json!({"color": "#123456", key: null});
                if defaults_only {
                    params["defaultsOnly"] = json!(true);
                }
                let before = s.doc().unwrap().doc.clone();
                let paint = s.paint.clone();
                let undo = s.doc().unwrap().history.undo.len();
                let error = s.execute(command, &params).unwrap_err().to_string();
                assert!(error.contains(key), "{error}");
                assert!(s.doc().unwrap().doc == before);
                assert_eq!(s.paint, paint);
                assert_eq!(s.doc().unwrap().history.undo.len(), undo);
                s.replay(command, &params).unwrap();
                assert_ne!(s.paint, paint);
                assert!(s.doc().unwrap().doc == before);
            }
        }
    }
}
