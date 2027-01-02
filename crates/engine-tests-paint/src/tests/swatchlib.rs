//! Swatch libraries: listing, reading, adding to the document (deduped, one undo step, applied)
//! and Default Swatches.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn list_and_get_every_builtin_library() {
    let mut s = Session::new();
    let libs = run(&mut s, "swatch.library.list", json!({}));
    let libs = libs["libraries"].as_array().unwrap();
    let ids: Vec<&str> = libs.iter().map(|l| l["id"].as_str().unwrap()).collect();
    for id in [
        "web-safe-216",
        "grays-neutrals",
        "earth-tones",
        "skin-tone-ramps",
        "pastels",
        "brights",
        "metallic-gradients",
        "perceptual-scales",
        "harmony-sets",
    ] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let web = libs.iter().find(|l| l["id"] == "web-safe-216").unwrap();
    assert_eq!((web["name"].as_str(), web["count"].as_u64()), (Some("Web Safe 216"), Some(216)));
    // By id or by name in any case; groups list their swatches.
    let g = run(&mut s, "swatch.library.get", json!({"library": "earth tones"}));
    assert_eq!(g["id"], "earth-tones");
    let clay = g["groups"].as_array().unwrap().iter().find(|x| x["name"] == "Clay").unwrap();
    assert_eq!(clay["swatches"].as_array().unwrap().len(), 6);
    assert!(g["swatches"].as_array().unwrap().iter().all(|w| w["kind"] == "color" && w["group"].is_string()));
    let m = run(&mut s, "swatch.library.get", json!({"library": "metallic-gradients"}));
    assert!(m["swatches"].as_array().unwrap().iter().all(|w| w["kind"] == "gradient"));
    assert!(s.execute("swatch.library.get", &json!({"library": "nope"})).is_err());
}

#[test]
fn add_dedupes_as_one_undo_step() {
    let mut s = session();
    let before = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": "earth-tones", "names": ["Clay", "Ochre 2", "Clay 3"]}));
    // The Clay group comes whole (its third swatch once); Ochre 2 comes ungrouped.
    let added: Vec<&str> = r["added"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(added.len(), 7, "{added:?}");
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    let d = doc(&s);
    assert_eq!(d.swatch_groups.iter().find(|g| g.name == "Clay").map(|g| g.swatches.len()), Some(6));
    assert!(d.swatches.iter().any(|w| w.name == "Ochre 2"));
    // Adding again finds them all and changes nothing (no undo step).
    let r = run(&mut s, "swatch.library.add", json!({"library": "earth-tones", "names": ["Clay", "Ochre 2"]}));
    assert_eq!((r["added"].as_array().unwrap().len(), r["existing"].as_array().unwrap().len()), (0, 7));
    assert_eq!(undo_len(&s), before + 1);
    // A name taken by a different colour gets a number.
    run(&mut s, "swatch.new", json!({"name": "Ochre 3", "color": "#123456"}));
    let r = run(&mut s, "swatch.library.add", json!({"library": "earth-tones", "names": ["Ochre 3"]}));
    assert_eq!(r["added"], json!(["Ochre 3 2"]));
    // Undo removes the whole first add.
    for _ in 0..3 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert!(doc(&s).swatch_groups.iter().all(|g| g.name != "Clay") && doc(&s).swatch("Ochre 2").is_none());
    assert!(s.execute("swatch.library.add", &json!({"library": "earth-tones", "names": ["Nope"]})).is_err());
}

#[test]
fn add_with_apply_paints_the_selection_in_the_same_undo_step() {
    let mut s = session();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
    let before = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": "web-safe-216", "names": ["#FF6600"], "apply": "fill"}));
    assert_eq!((r["added"].clone(), r["applied"].clone()), (json!(["#FF6600"]), json!("#FF6600")));
    let fill = doc(&s).node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert_eq!(fill.color().map(|c| c.to_hex()), Some("#ff6600".into()));
    assert_eq!(undo_len(&s), before + 1, "added and applied as one step");
    run(&mut s, "edit.undo", json!({}));
    assert!(doc(&s).swatch("#FF6600").is_none());
    // A gradient swatch applied to the stroke; an existing swatch is applied without an add.
    run(&mut s, "swatch.library.add", json!({"library": "metallic-gradients", "names": ["Gold"], "apply": "stroke"}));
    let n = doc(&s).node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
    assert!(matches!(n.appearance.stroke_paint(), Paint::Gradient(_)));
    let r = run(&mut s, "swatch.library.add", json!({"library": "metallic-gradients", "names": ["Gold"], "apply": "fill"}));
    assert_eq!((r["added"].clone(), r["applied"].clone()), (json!([]), json!("Gold")));
}

/// A command that adds something of a library to the document and applies it: the command, its
/// params, the name of its undo step, and whether a document has what it adds.
type AddAndApply = (&'static str, Value, &'static str, fn(&vectorcraft_doc::Document) -> bool);

fn adding_and_applying() -> [AddAndApply; 3] {
    [
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": "Halo", "apply": true}), "Add to Graphic Styles", |d| {
            d.graphic_style("Halo").is_some()
        }),
        ("swatch.library.add", json!({"library": "web-safe-216", "names": ["#FF6600"], "apply": "fill"}), "Add to Swatches", |d| {
            d.swatch("#FF6600").is_some()
        }),
        ("addon.color.applyNearestSwatch", json!({"library": "web-safe-216", "stroke": false}), "Apply Nearest Swatch", |d| {
            d.swatch("#FF6633").is_some()
        }),
    ]
}

/// A document with ten undo steps and a selected rectangle, whose fill no library swatch has.
fn ten_steps() -> (Session, vectorcraft_doc::NodeId) {
    let mut s = session();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#ff6634"}));
    for i in 0..8 {
        run(&mut s, "artboard.rename", json!({"index": 0, "name": format!("Board {i}")}));
    }
    assert_eq!((undo_len(&s), s.doc().unwrap().selection.objects.len()), (10, 1));
    (s, vectorcraft_doc::NodeId(id))
}

fn newest_label(s: &Session) -> &str {
    &s.doc().unwrap().history.undo.last().unwrap().label
}

/// One Undo takes back what was added with its use, and one Redo brings both back, also when the
/// history is full, has room for one more step, or is over its memory budget.
#[test]
fn adding_and_applying_is_one_undo_step_when_the_history_lets_steps_go() {
    let unlimited = usize::MAX;
    for (limit, byte_budget, kept) in [(10, unlimited, 10), (11, unlimited, 11), (unlimited, 0, History::MIN_STEPS)] {
        for (command, params, label, has) in adding_and_applying() {
            let case = format!("{command}, limit {limit}, budget {byte_budget}");
            let (mut s, id) = ten_steps();
            let history = &mut s.active_mut().unwrap().history;
            (history.limit, history.byte_budget) = (limit, byte_budget);
            let before = s.doc().unwrap().doc.clone();
            assert!(!has(&before), "{case}");
            run(&mut s, command, params);
            let after = s.doc().unwrap().doc.clone();
            assert!(has(&after), "{case}: added");
            assert_ne!(after.node(id).unwrap().appearance, before.node(id).unwrap().appearance, "{case}: applied");
            assert_eq!((undo_len(&s), newest_label(&s)), (kept, label), "{case}");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().same_content(&before), "{case}: one Undo takes both back");
            run(&mut s, "edit.redo", json!({}));
            assert!(s.doc().unwrap().same_content(&after), "{case}: one Redo brings both back");
        }
    }
}

/// Typing in progress ends as an undo step of its own, so Undo takes back what was added with its
/// use and leaves what was typed.
#[test]
fn adding_and_applying_leaves_the_typing_its_own_step() {
    for (command, params, label, has) in adding_and_applying() {
        let (mut s, _) = ten_steps();
        s.begin_interaction("Typing").unwrap();
        s.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
        assert!(s.typing_in_progress(), "{command}");
        run(&mut s, command, params);
        assert!(has(doc(&s)) && !s.typing_in_progress(), "{command}");
        assert_eq!((undo_len(&s), newest_label(&s)), (12, label), "{command}");
        run(&mut s, "edit.undo", json!({}));
        assert!(!has(doc(&s)), "{command}");
        assert_eq!((newest_label(&s), doc(&s).artboards[0].name.as_str()), ("Typing", "Typed"), "{command}");
    }
}

/// A library without swatches has nothing to add or apply, so typing in progress goes on.
#[test]
fn applying_from_an_empty_library_leaves_the_typing_in_progress() {
    let (mut s, _) = ten_steps();
    let lib = run(&mut s, "swatch.library.load", json!({"data": "GIMP Palette\nName: Empty\n#\n", "name": "Empty.gpl"}))["library"].clone();
    s.begin_interaction("Typing").unwrap();
    s.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
    let r = run(&mut s, "swatch.library.add", json!({"library": lib, "apply": "fill"}));
    assert_eq!(r["added"], json!([]));
    assert!(s.typing_in_progress());
    assert_eq!(undo_len(&s), 10);
}

/// In an undo group that is open already, adding and applying is a part of the group's step, which
/// keeps its name.
#[test]
fn adding_and_applying_in_a_named_undo_group_keeps_the_name() {
    for (command, params, _, has) in adding_and_applying() {
        let (mut s, _) = ten_steps();
        let before = s.doc().unwrap().doc.clone();
        run(&mut s, "edit.undoGroup.begin", json!({"label": "New look"}));
        run(&mut s, command, params);
        run(&mut s, "edit.undoGroup.end", json!({}));
        assert!(has(doc(&s)), "{command}");
        assert_eq!((undo_len(&s), newest_label(&s)), (11, "New look"), "{command}");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().same_content(&before), "{command}");
    }
}

#[test]
fn reset_defaults_restores_missing_swatches_or_replaces_them() {
    let mut s = session();
    let defaults: Vec<String> = doc(&s).swatches_iter().map(|w| w.name.clone()).collect();
    run(&mut s, "swatch.delete", json!({"names": ["Red", "Grays"]}));
    run(&mut s, "swatch.new", json!({"name": "Mine", "color": "#abcdef"}));
    let r = run(&mut s, "swatch.resetDefaults", json!({}));
    assert!(r["added"].as_array().unwrap().iter().any(|n| n == "Red"));
    let d = doc(&s);
    assert!(d.swatch("Mine").is_some(), "the user's swatches stay");
    assert_eq!(d.swatch_groups.iter().find(|g| g.name == "Grays").map(|g| g.swatches.len()), Some(9));
    assert!(defaults.iter().all(|n| d.swatch(n).is_some()));
    // Replace: exactly the defaults; art linked to a removed global swatch keeps its colour.
    run(&mut s, "swatch.edit", json!({"name": "Mine", "global": true}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Mine"}));
    assert_eq!(s.paint.fill, Paint::Solid { color: Color::from_hex("#abcdef").unwrap(), swatch: Some("Mine".into()), tint: 1.0 });
    run(&mut s, "swatch.resetDefaults", json!({"replace": true}));
    let d = doc(&s);
    assert_eq!(d.swatches_iter().map(|w| w.name.clone()).collect::<Vec<_>>(), defaults);
    let fill = d.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    assert_eq!(fill, Paint::solid(Color::from_hex("#abcdef").unwrap()));
    assert_eq!(s.paint.fill, Paint::solid(Color::from_hex("#abcdef").unwrap()), "the default fill is unlinked too");
}

/// Default Swatches with replace makes an undo step in a document that already has the default swatches only
/// when it unlinks the fill for new art, and Undo links that fill again.
#[test]
fn reset_defaults_makes_a_step_for_the_fill_of_new_art_alone() {
    let mut s = session();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    run(&mut s, "swatch.resetDefaults", json!({"replace": true}));
    let count = steps(&s);
    run(&mut s, "swatch.resetDefaults", json!({"replace": true}));
    assert_eq!(steps(&s), count, "nothing changes");

    let color = Color::from_hex("#abcdef").unwrap();
    let linked = Paint::Solid { color, swatch: Some("Gone".into()), tint: 1.0 };
    s.paint.fill = linked.clone();
    run(&mut s, "swatch.resetDefaults", json!({"replace": true}));
    assert_eq!((steps(&s), s.paint.fill.clone()), (count + 1, Paint::solid(color)));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((steps(&s), s.paint.fill.clone()), (count, linked));
}

/// Default Swatches with replace unlinks the art and the fill for new art painted with a gradient
/// swatch it removes, and keeps the links to the default gradient swatches.
#[test]
fn reset_defaults_with_replace_unlinks_the_gradients_of_removed_swatches() {
    let mut s = session();
    let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    run(&mut s, "swatch.new", json!({"name": "Dawn", "gradient": ramp}));
    let mut painted = |swatch: &str| {
        let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"ids": [id], "swatch": swatch}));
        vectorcraft_doc::NodeId(id)
    };
    let (mine, default) = (painted("Dawn"), painted("Sunset"));
    run(&mut s, "select.set", json!({"ids": []}));
    run(&mut s, "paint.setFill", json!({"swatch": "Dawn"}));
    let fill = |s: &Session, id| doc(s).node(id).unwrap().appearance.fill_paint();
    let link = |p: &Paint| match p {
        Paint::Gradient(g) => g.swatch.clone(),
        _ => panic!("a gradient: {p:?}"),
    };
    let stops = |p: &Paint| match p {
        Paint::Gradient(g) => g.gradient.stops.clone(),
        _ => panic!("a gradient: {p:?}"),
    };
    let (before, sunset, new_art) = (fill(&s, mine), fill(&s, default), s.paint.fill.clone());
    assert_eq!((link(&before).as_deref(), link(&sunset).as_deref(), link(&new_art).as_deref()), (Some("Dawn"), Some("Sunset"), Some("Dawn")));
    run(&mut s, "swatch.resetDefaults", json!({"replace": true}));
    assert!(doc(&s).swatch("Dawn").is_none());
    let after = fill(&s, mine);
    assert_eq!((link(&after), link(&s.paint.fill)), (None, None));
    assert_eq!((stops(&after), stops(&s.paint.fill)), (stops(&before), stops(&new_art)));
    assert_eq!(fill(&s, default), sunset);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((fill(&s, mine), s.paint.fill.clone()), (before, new_art));
}

/// A fresh scratch folder for one test, removed when the returned value is dropped.
fn temp_dir(name: &str) -> vectorcraft_testkit::TempDir {
    vectorcraft_testkit::TempDir::new(&format!("swatchlib-{name}"))
}

#[test]
fn save_and_load_round_trip_keeps_cmyk_spot_and_groups() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 1.0, "m": 0.5, "y": 0.0, "k": 0.2}, "spot": true}));
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#123456", "#abcdef"]}));
    let r = run(&mut s, "swatch.library.save", json!({"names": ["Ink", "Brand", "Sunset"], "name": "Brand Kit"}));
    assert_eq!((r["format"].as_str(), r["count"].as_u64()), (Some("vcswatches"), Some(4)));
    let data = r["data"].as_str().unwrap().to_string();
    let r = run(&mut s, "swatch.library.load", json!({"data": data, "name": "kit.vcswatches"}));
    assert_eq!((r["name"].as_str(), r["count"].as_u64()), (Some("Brand Kit"), Some(4)));
    let id = r["library"].as_str().unwrap().to_string();
    let (_, lib) = cmd::swatchlib::library(&s, &id).unwrap();
    let ink = lib.swatch("Ink").unwrap();
    assert!(ink.spot && ink.global);
    assert_eq!(ink.paint.color(), Some(Color::cmyk(1.0, 0.5, 0.0, 0.2)));
    assert_eq!(lib.groups[0].name, "Brand");
    assert_eq!(lib.groups[0].swatches.len(), 2);
    assert!(matches!(lib.swatch("Sunset").unwrap().paint, Paint::Gradient(_)));
    // Listed as loaded; adding from it works like any library.
    let list = run(&mut s, "swatch.library.list", json!({}));
    assert!(list["libraries"].as_array().unwrap().iter().any(|l| l["id"] == id.as_str() && l["category"] == "loaded"));
    assert!(s.execute("swatch.library.save", &json!({"names": ["Nope"]})).is_err());
    assert!(s.execute("swatch.library.save", &json!({"user": true})).is_err(), "no user folder in a headless session");
}

/// A library color group that holds a gradient comes into the document whole, the gradient at its
/// place in the group, as a `.ai` library's pattern swatch comes in its color group.
#[test]
fn add_brings_a_library_color_group_holding_a_gradient_whole() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#123456", "#abcdef"]}));
    let r = run(&mut s, "swatch.library.save", json!({"names": ["Brand", "Sunset"], "name": "Mixed"}));
    // Move the Sunset gradient into the library's Brand group, as a hand-edited file can.
    let mut lib: Value = serde_json::from_str(r["data"].as_str().unwrap()).unwrap();
    let swatches = lib["swatches"].as_array_mut().unwrap();
    let at = swatches.iter().position(|w| w["name"] == "Sunset").unwrap();
    let sunset = swatches.remove(at);
    lib["groups"][0]["swatches"].as_array_mut().unwrap().insert(1, sunset);
    let r = run(&mut s, "swatch.library.load", json!({"data": lib.to_string(), "name": "mixed.vcswatches"}));
    let id = r["library"].as_str().unwrap().to_string();
    let (_, loaded) = cmd::swatchlib::library(&s, &id).unwrap();
    assert!(matches!(loaded.groups[0].swatches[1].paint, Paint::Gradient(_)), "the reader keeps the gradient in the group");
    run(&mut s, "swatch.delete", json!({"names": ["Brand", "Sunset"]}));
    for p in [json!({"library": id}), json!({"library": id, "names": ["Brand"]})] {
        let undo = undo_len(&s);
        let r = run(&mut s, "swatch.library.add", p.clone());
        assert!(r["added"].as_array().unwrap().iter().any(|n| n == "Sunset"), "{p}: {r}");
        let brand = doc(&s).swatch_groups.iter().find(|g| g.name == "Brand").map(|g| g.swatches.clone()).unwrap_or_default();
        let kinds: Vec<(&str, bool)> = brand.iter().map(|w| (w.name.as_str(), matches!(w.paint, Paint::Gradient(_)))).collect();
        assert_eq!(kinds.len(), 3, "{p}: {kinds:?}");
        assert_eq!(kinds[1], ("Sunset", true), "{p}: the gradient keeps its place in the group");
        assert_eq!(undo_len(&s), undo + 1, "{p}: one undo step");
        run(&mut s, "edit.undo", json!({}));
    }
}

/// The swatch library commands, and the graphic style library save and load that share their file
/// handling, refuse a parameter of the wrong form, such as `user: "true"` or `names: "Grays"`, with
/// an error that names it; the document keeps its swatches and no undo step is recorded. A null is
/// refused too.
#[test]
fn library_commands_refuse_params_of_the_wrong_form() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
    let swatches = |s: &Session| doc(s).swatches_iter().map(|w| w.name.clone()).collect::<Vec<_>>();
    let (names, before) = (swatches(&s), undo_len(&s));
    let data = run(&mut s, "swatch.library.save", json!({"names": ["Grays"]}))["data"].clone();
    for (cmd, p, msg) in [
        ("swatch.library.get", json!({"library": 5}), "`library` must be a string"),
        ("swatch.library.add", json!({"library": "earth-tones", "names": "Clay"}), "`names` must be a list of names"),
        ("swatch.library.add", json!({"library": "earth-tones", "names": ["Clay", 3]}), "`names` must be a list of names"),
        ("swatch.library.add", json!({"library": "earth-tones", "names": ["Clay"], "apply": 5}), "`apply` must be a string"),
        ("swatch.library.add", json!({"library": "earth-tones", "apply": "fill", "focus": "true"}), "`focus` must be true or false"),
        ("swatch.resetDefaults", json!({"replace": "true"}), "`replace` must be true or false"),
        ("swatch.library.save", json!({"user": "true"}), "`user` must be true or false"),
        ("swatch.library.save", json!({"path": 5}), "`path` must be a string"),
        ("swatch.library.save", json!({"format": 5}), "`format` must be a string"),
        ("swatch.library.save", json!({"format": ""}), "unknown format ``"),
        ("swatch.library.save", json!({"name": 5}), "`name` must be a string"),
        ("swatch.library.save", json!({"names": "Grays"}), "`names` must be a list of names"),
        ("swatch.library.load", json!({"path": 5, "data": data}), "`path` must be a string"),
        ("swatch.library.load", json!({"data": 5}), "`data` must be a string"),
        ("swatch.library.load", json!({"dataBase64": 5}), "`dataBase64` must be a string"),
        ("swatch.library.load", json!({"data": data, "name": 5}), "`name` must be a string"),
        ("graphicStyle.saveLibrary", json!({"user": "true"}), "`user` must be true or false"),
        ("graphicStyle.saveLibrary", json!({"names": "Halo"}), "`names` must be a list of names"),
        ("graphicStyle.saveLibrary", json!({"name": 5}), "`name` must be a string"),
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "names": "Halo"}), "`names` must be a list of names"),
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "name": 5}), "`name` must be a string"),
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "apply": "true"}), "`apply` must be true or false"),
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "apply": true, "add": "true"}), "`add` must be true or false"),
        ("graphicStyle.addFromLibrary", json!({"library": "shadows-glows", "apply": true, "ids": "x"}), "ids must be an array"),
        ("graphicStyle.loadLibrary", json!({"path": 5, "data": "{}"}), "`path` must be a string"),
        ("swatch.library.save", json!({"path": null}), "`path` must be a string"),
        ("swatch.resetDefaults", json!({"replace": null}), "`replace` must be true or false"),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{cmd} {p}: {e}");
    }
    assert_eq!((swatches(&s), undo_len(&s)), (names.clone(), before), "nothing changed");
    let r = run(&mut s, "swatch.library.save", json!({}));
    assert_eq!(r["format"], "vcswatches");
    let r = run(&mut s, "swatch.library.load", json!({"data": data}));
    assert_eq!(r["count"], 9);
    run(&mut s, "swatch.resetDefaults", json!({}));
    let r = run(&mut s, "swatch.library.add", json!({"library": "earth-tones"}));
    assert!(r["added"].as_array().is_some_and(|a| !a.is_empty()) && r.get("applied").is_none(), "{r}");
    run(&mut s, "graphicStyle.saveLibrary", json!({}));
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": "shadows-glows"}));
    assert!(r["added"].as_array().is_some_and(|a| !a.is_empty()), "{r}");
}

#[test]
fn library_loads_validate_name_before_reading_a_file_or_decoding_data() {
    let mut s = session();
    let missing = temp_dir("invalid-load-name").join("missing.vcswatches").to_string_lossy().to_string();
    for cmd in ["swatch.library.load", "graphicStyle.loadLibrary", "symbol.loadLibrary", "brush.loadLibrary"] {
        for name in [json!(5), json!([])] {
            let p = json!({"path": missing, "name": name});
            let e = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(e.contains("`name` must be a string"), "{cmd} {p}: {e}");
        }
        let p = json!({"dataBase64": "not base64!", "name": 5});
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("`name` must be a string"), "{cmd} {p}: {e}");
    }
}

#[test]
fn libraries_saved_in_the_user_folder_are_user_defined() {
    let dir = temp_dir("user");
    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let r = run(&mut s, "swatch.library.save", json!({"user": true, "name": "My: Greys", "format": "gpl", "names": ["Grays"]}));
    assert_eq!(r["library"], "user/My- Greys.gpl");
    let path = r["path"].as_str().unwrap().to_string();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("GIMP Palette\nName: My: Greys\n"));
    let list = run(&mut s, "swatch.library.list", json!({}));
    let user: Vec<&Value> = list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "user").collect();
    assert_eq!(user.len(), 1);
    assert_eq!((user[0]["name"].as_str(), user[0]["count"].as_u64()), (Some("My: Greys"), Some(9)));
    // Opening a file of the user folder gives its User Defined library.
    let r = run(&mut s, "swatch.library.load", json!({ "path": path }));
    assert_eq!(r["library"], "user/My- Greys.gpl");
    // CSS by extension.
    let css = dir.join("out.css").to_string_lossy().to_string();
    run(&mut s, "swatch.library.save", json!({ "path": css }));
    assert!(std::fs::read_to_string(&css).unwrap().contains("  --white: #ffffff;"));
    // A name with nothing a file name can keep is saved as Library.vcswatches, and User Defined lists it.
    let r = run(&mut s, "swatch.library.save", json!({"user": true, "name": "..."}));
    assert_eq!(r["library"], "user/Library.vcswatches");
    assert_eq!(cmd::swatchlib::library(&s, "user/Library.vcswatches").map(|(info, _)| info.name), Some("...".into()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_infers_the_format_from_the_file_name() {
    let dir = temp_dir("save-extension");
    let mut s = session();
    let folder = dir.join("palette.v2");
    std::fs::create_dir(&folder).unwrap();
    let native = folder.join("out");
    assert_eq!(run(&mut s, "swatch.library.save", json!({"path": native}))["format"], "vcswatches");
    let data: Value = serde_json::from_slice(&std::fs::read(&native).unwrap()).unwrap();
    assert_eq!(data["format"], "vcswatches");

    let css = dir.join(".css");
    assert_eq!(run(&mut s, "swatch.library.save", json!({"path": css}))["format"], "css");
    assert!(std::fs::read_to_string(&css).unwrap().contains("  --white: #ffffff;"));
}

/// Refreshing User Defined keeps the parsed library while its bytes match and picks up replacements and removals.
#[test]
fn refreshing_user_libraries_reuses_only_the_same_contents() {
    use std::sync::Arc;

    let dir = temp_dir("user-library-refresh");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Colors.gpl");
    let original = "GIMP Palette\nName: Warm\n255 0 0 Red\n";
    let replacement = "GIMP Palette\nName: Cool\n0 0 255 Sky\n";
    assert_eq!(original.len(), replacement.len());
    std::fs::write(&path, original).unwrap();

    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().into_owned()));
    let id = "user/Colors.gpl";
    let (_, first) = s.swatch_libraries.get(id).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(Arc::ptr_eq(&first, &s.swatch_libraries.get(id).unwrap().1), "the unchanged palette is still parsed once");

    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, replacement).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    let (info, replaced) = s.swatch_libraries.get(id).unwrap();
    assert_eq!(info.name, "Cool");
    assert!(replaced.swatch("Sky").is_some());
    assert!(!Arc::ptr_eq(&first, &replaced));

    std::fs::remove_file(&path).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).is_none(), "a removed file is no longer listed");
    std::fs::write(&path, original).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).unwrap().1.swatch("Red").is_some(), "a readded file is parsed again");

    std::fs::write(&path, b"not a palette").unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).is_none(), "invalid bytes evict the cached library");
    std::fs::write(&path, original).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).is_some());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).is_none(), "an unreadable file is skipped");
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, replacement).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    assert!(s.swatch_libraries.get(id).unwrap().1.swatch("Sky").is_some(), "a repaired file is read again");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Graphic style libraries share the content cache and discard invalid replacements.
#[test]
fn refreshing_user_style_libraries_reuses_only_the_same_contents() {
    use std::sync::Arc;
    use vectorcraft_doc::{StyleLibrary, style_libs};

    let dir = temp_dir("user-style-library-refresh");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Looks.vcstyles");
    let write = |name: &str| {
        std::fs::write(&path, style_libs::write(&StyleLibrary { name: name.into(), ..StyleLibrary::default() })).unwrap();
    };
    write("Warm");
    let mut libraries = cmd::swatchlib::Libraries::<StyleLibrary>::default();
    libraries.set_user_dir(Some(dir.to_string_lossy().into_owned()));
    let id = "user/Looks.vcstyles";
    let (_, first) = libraries.get(id).unwrap();
    libraries.rescan();
    assert!(Arc::ptr_eq(&first, &libraries.get(id).unwrap().1));
    write("Cool");
    libraries.rescan();
    let (info, replaced) = libraries.get(id).unwrap();
    assert_eq!(info.name, "Cool");
    assert!(!Arc::ptr_eq(&first, &replaced));
    std::fs::write(&path, b"not a style library").unwrap();
    libraries.rescan();
    assert!(libraries.get(id).is_none());
    write("Back");
    libraries.rescan();
    assert_eq!(libraries.get(id).unwrap().0.name, "Back");
    libraries.set_user_dir(None);
    assert!(libraries.get(id).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A library kind whose reader panics on a file that holds `trap`, as a parser bug would.
#[derive(Default)]
struct Trap(String);

impl cmd::swatchlib::LibraryFile for Trap {
    const EXTS: &'static [&'static str] = &["trap"];
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        if bytes == b"trap" {
            panic!("a parser bug");
        }
        Ok((Self(stem.to_string()), vec![]))
    }
    fn name(&self) -> &str {
        &self.0
    }
}

/// When reading one file of the user library folder panics, `set_user_dir` (as the desktop app
/// calls it at launch) skips that file and lists the other one.
#[test]
fn a_user_library_file_whose_reading_panics_is_skipped() {
    let dir = temp_dir("user-panic");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Calm.trap"), "calm").unwrap();
    std::fs::write(dir.join("Loud.trap"), "trap").unwrap();
    let mut libraries = cmd::swatchlib::Libraries::<Trap>::default();
    libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let names: Vec<&str> = libraries.infos().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Calm"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_documents_swatches_load_as_a_library() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Signal", "color": "#ff3300"}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let r = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Poster.vectorcraft"}));
    assert_eq!(r["name"], "Poster");
    let (_, lib) = cmd::swatchlib::library(&s, r["library"].as_str().unwrap()).unwrap();
    assert!(lib.swatch("Signal").is_some() && lib.swatch("[None]").is_none());
    assert!(s.execute("swatch.library.load", &json!({"data": "hello", "name": "x.txt"})).is_err());
}

/// Three pattern swatches of another document that paint one pattern, one of them turned, load as
/// three library swatches and come into a document as three swatches of one pattern, each with its
/// own name and placement.
#[test]
fn another_documents_pattern_swatches_of_one_pattern_add_as_separate_swatches() {
    use std::sync::Arc;
    let turned = craft_geom::Affine::rotate(0.5);
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0));
        let dot = vectorcraft_doc::Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art());
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(dot)]) });
        let swatch = |name: &str, xf| vectorcraft_color::Swatch {
            name: name.into(),
            paint: Paint::Pattern { pattern: "Dots".into(), xf },
            global: false,
            spot: false,
        };
        d.swatches.push(swatch("Tiles", craft_geom::Affine::IDENTITY));
        d.swatches.push(swatch("More tiles", craft_geom::Affine::IDENTITY));
        d.swatches.push(swatch("Turned tiles", turned));
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Dots.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "More tiles", "Turned tiles"]}));
    assert_eq!(r["added"], json!(["Tiles", "More tiles", "Turned tiles"]), "{r}");
    let d = doc(&s);
    assert_eq!(d.patterns.iter().filter(|p| p.name.starts_with("Dots")).count(), 1, "one pattern");
    let xf = |name: &str| match d.swatch(name).map(|w| &w.paint) {
        Some(Paint::Pattern { pattern, xf }) if pattern == "Dots" => Some(*xf),
        _ => None,
    };
    assert_eq!((xf("Tiles"), xf("Turned tiles")), (Some(craft_geom::Affine::IDENTITY), Some(turned)));
    let again = run(&mut s, "swatch.library.add", json!({"library": id}));
    assert_eq!(again["added"], json!([]), "{again}");
}

/// A library swatch named after its pattern, added in one call after another swatch of that pattern
/// with the same placement, stands for the swatch just added: it is listed as existing, not added
/// again.
#[test]
fn a_pattern_swatch_named_after_its_pattern_reuses_one_added_in_the_same_call() {
    use std::sync::Arc;
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let path = craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0));
        let dot = vectorcraft_doc::Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art());
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(dot)]) });
        for name in ["Tiles", "Dots"] {
            let paint = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
            d.swatches.push(vectorcraft_color::Swatch { name: name.into(), paint, global: false, spot: false });
        }
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Dots.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Dots"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Tiles"]), &json!(["Tiles"])), "{r}");
    let d = doc(&s);
    assert_eq!(d.swatches_iter().filter(|w| matches!(&w.paint, Paint::Pattern { pattern, .. } if pattern == "Dots")).count(), 1, "{r}");
}

/// A library pattern painted with another pattern is not taken for a document pattern with the
/// same art when the pattern its art paints with differs: it comes in as a numbered copy with its
/// own inner pattern, and adding it again reuses that copy.
#[test]
fn a_pattern_painted_with_another_pattern_is_not_matched_by_the_inner_patterns_name() {
    use std::sync::Arc;
    use vectorcraft_doc::pattern::pattern_paint;
    // `Inner` with a tile of `inner` points, `Dots` painted with it, and swatch `Tiles` painting `Dots`.
    let make = |d: &mut vectorcraft_doc::Document, inner: f64| {
        let dot = craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 2.0, 2.0));
        let dot = vectorcraft_doc::Node::path(d.alloc_id(), dot, vectorcraft_doc::Appearance::default_art());
        let tile = craft_geom::Rect::new(0.0, 0.0, inner, inner);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Inner", vec![Arc::new(dot)]) });
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(pattern_paint("Inner"), Paint::None, 0.0));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Dots", vec![Arc::new(square)]) });
        d.swatches.push(vectorcraft_color::Swatch { name: "Tiles".into(), paint: pattern_paint("Dots"), global: false, spot: false });
    };
    let mut s = session();
    s.edit("Pattern", |d, _| {
        make(d, 4.0);
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Dots.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s.edit("Pattern", |d, _| {
        make(d, 5.0);
        Ok(())
    })
    .unwrap();
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Tiles 2"]), &json!([])), "{r}");
    let d = doc(&s);
    let Some(Paint::Pattern { pattern, .. }) = d.swatch("Tiles 2").map(|w| &w.paint) else { panic!("no pattern swatch Tiles 2: {r}") };
    let inner = d.pattern(pattern).and_then(|p| p.art.first()).map(|n| n.appearance.fill_paint());
    let Some(Paint::Pattern { pattern: inner, .. }) = inner else { panic!("the added pattern is not painted with a pattern: {r}") };
    assert_eq!(d.pattern(&inner).map(|p| p.tile), Some(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0)), "the library's inner pattern");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Tiles 2"])), "{again}");
}

/// A global color that a library pattern's art links to, added in the same call after the pattern
/// swatch, is the swatch the pattern brought with it: it is added once, not again as a numbered
/// copy, and goes into the library swatch's color group.
#[test]
fn a_color_a_pattern_brings_is_not_added_twice_in_one_call() {
    use std::sync::Arc;
    use vectorcraft_doc::pattern::pattern_paint;
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#123456", "global": true}));
    s.edit("Pattern", |d, _| {
        let ink = Paint::Solid { color: Color::rgb8(0x12, 0x34, 0x56), swatch: Some("Ink".into()), tint: 1.0 };
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(ink, Paint::None, 0.0));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", vec![Arc::new(square)]) });
        d.swatches.push(vectorcraft_color::Swatch { name: "Tiles".into(), paint: pattern_paint("Squares"), global: false, spot: false });
        // `Ink` goes into a color group of its own.
        let i = d.swatches.iter().position(|w| w.name == "Ink").unwrap();
        let ink = d.swatches.remove(i);
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Inks".into(), swatches: vec![ink] });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Inks"]}));
    let d = doc(&s);
    let inks: Vec<&str> = d.swatches_iter().filter(|w| w.name.starts_with("Ink")).map(|w| w.name.as_str()).collect();
    assert_eq!(inks, ["Ink"], "{r}");
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Tiles", "Ink"]), &json!([])), "{r}");
    let group = d.swatch_groups.iter().find(|g| g.name == "Inks").map(|g| g.swatches.iter().map(|w| w.name.as_str()).collect::<Vec<_>>());
    assert_eq!(group, Some(vec!["Ink"]), "{r}");
    assert!(d.swatches.iter().all(|w| w.name != "Ink"), "{r}");
}

/// Many colors a pattern brings go into the library's color group in one call, in its order, each
/// found by its name without searching the document's swatches for it.
#[test]
fn the_colors_a_pattern_brings_move_without_a_search_for_each() {
    use std::sync::Arc;
    use vectorcraft_color::{Swatch, SwatchGroup};
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::swatches::swatch_scans;
    const INKS: usize = 100;
    let names: Vec<String> = (0..INKS).map(|i| format!("Ink{i}")).collect();
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let mut art = vec![];
        let mut inks = vec![];
        for (i, name) in names.iter().enumerate() {
            let color = Color::rgb8(i as u8, 0x34, 0x56);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
            let paint = Paint::Solid { color, swatch: Some(name.clone()), tint: 1.0 };
            art.push(Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(paint, Paint::None, 0.0))));
            inks.push(Swatch { name: name.clone(), paint: Paint::solid(color), global: true, spot: false });
        }
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", art) });
        d.swatches.push(Swatch { name: "Tiles".into(), paint: pattern_paint("Squares"), global: false, spot: false });
        d.swatch_groups.push(SwatchGroup { name: "Inks".into(), swatches: inks });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let had: Vec<String> = doc(&s).swatches.iter().map(|w| w.name.clone()).collect();
    let before = swatch_scans();
    run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Inks"]}));
    let scans = swatch_scans() - before;
    // A few passes over the document's swatches, where a search for each color makes a hundred.
    assert!(scans < 10 * INKS, "{scans} swatches compared");
    let d = doc(&s);
    let group = d.swatch_groups.iter().find(|g| g.name == "Inks").unwrap();
    assert_eq!(group.swatches.iter().map(|w| w.name.clone()).collect::<Vec<_>>(), names);
    let ungrouped: Vec<String> = d.swatches.iter().map(|w| w.name.clone()).collect();
    assert_eq!(ungrouped, [had, vec!["Tiles".to_string()]].concat());
}

/// A library pattern whose art links to a global color that the document has under the same name
/// in another color keeps the library's color: the color comes in under a free name ("Ink 2") and
/// the pattern links to it, as the color added in the same call does, and the document's own color
/// is left as it was. Adding the pattern again finds it.
#[test]
fn a_library_pattern_keeps_its_global_color_when_the_document_has_that_name_in_another_color() {
    use std::sync::Arc;
    use vectorcraft_doc::pattern::pattern_paint;
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    s.edit("Pattern", |d, _| {
        let ink = Paint::Solid { color: Color::rgb8(0, 0, 0xff), swatch: Some("Ink".into()), tint: 1.0 };
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(ink, Paint::None, 0.0));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", vec![Arc::new(square)]) });
        d.swatches.push(vectorcraft_color::Swatch { name: "Tiles".into(), paint: pattern_paint("Squares"), global: false, spot: false });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Tiles", "Ink 2"]), &json!([])), "{r}");
    let d = doc(&s);
    let hex = |n: &str| d.swatch(n).and_then(|w| w.paint.color()).map(|c| c.to_hex());
    assert_eq!((hex("Ink"), hex("Ink 2")), (Some("#ff0000".to_string()), Some("#0000ff".to_string())), "{r}");
    let fill = d.pattern("Squares").unwrap().art[0].appearance.fill_paint();
    let Paint::Solid { color, swatch, .. } = &fill else { panic!("the tile is filled with a color: {fill:?}") };
    assert_eq!((swatch.as_deref(), color.to_hex()), (Some("Ink 2"), "#0000ff".to_string()), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Tiles"])), "{again}");
}

/// A library with pattern swatch `Tiles`, whose pattern `Squares` is filled with global color
/// `Ink` (#0000ff), loaded into `s`, which is then left in a new document whose own global `Ink`
/// is #ff0000 → the library's id. The library document's square painted with `Tiles` is on the
/// clipboard.
fn squares_library_and_a_red_ink(s: &mut Session) -> Value {
    use std::sync::Arc;
    use vectorcraft_doc::pattern::pattern_paint;
    run(s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    s.edit("Pattern", |d, _| {
        let ink = Paint::Solid { color: Color::rgb8(0, 0, 0xff), swatch: Some("Ink".into()), tint: 1.0 };
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::basic(ink, Paint::None, 0.0));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", vec![Arc::new(square)]) });
        d.swatches.push(vectorcraft_color::Swatch { name: "Tiles".into(), paint: pattern_paint("Squares"), global: false, spot: false });
        Ok(())
    })
    .unwrap();
    let b64 = run(s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    let r = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(s, "select.set", json!({"ids": [r]}));
    run(s, "edit.copy", json!({}));
    run(s, "file.new", json!({"width": 100, "height": 100}));
    run(s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    id
}

/// The names of the swatches of `s`'s document that are `base` or a numbered copy of it.
fn named_after(s: &Session, base: &str) -> Vec<String> {
    let copy = |n: &str| n == base || n.strip_prefix(base).and_then(|r| r.strip_prefix(' ')).is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()));
    doc(s).swatches_iter().filter(|w| copy(&w.name)).map(|w| w.name.clone()).collect()
}

/// A library color that the document has as a numbered copy of the same color ("Ink 2", brought by
/// the pattern added with it before) is that copy: adding the pattern and the color again adds
/// nothing.
#[test]
fn adding_a_library_pattern_and_its_color_again_reuses_the_numbered_color() {
    let mut s = session();
    let id = squares_library_and_a_red_ink(&mut s);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink"]}));
    assert_eq!(r["added"], json!(["Tiles", "Ink 2"]), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Tiles", "Ink 2"])), "{again}");
    assert_eq!(named_after(&s, "Ink"), ["Ink", "Ink 2"]);
}

/// The colors a library pattern brings with its art are listed with the swatches added, the
/// numbered ones included, when the call adds the pattern swatch alone.
#[test]
fn the_colors_a_library_pattern_brings_are_listed_as_added() {
    let mut s = session();
    let id = squares_library_and_a_red_ink(&mut s);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!(named_after(&s, "Ink"), ["Ink", "Ink 2"]);
    assert_eq!(r["added"], json!(["Tiles", "Ink 2"]), "{r}");
}

/// A library pattern that is already in the document with its art linked to the document's own
/// color of that name (as pasting with Merge leaves it) is that pattern: adding its swatch adds no
/// numbered copy of the pattern or of the color.
#[test]
fn a_library_pattern_linked_to_the_documents_own_color_is_not_added_again() {
    let mut s = session();
    let id = squares_library_and_a_red_ink(&mut s);
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    assert_eq!(doc(&s).patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Squares"]);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!(doc(&s).patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Squares"], "{r}");
    assert_eq!(named_after(&s, "Ink"), ["Ink"], "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Tiles"])), "{again}");
}

/// With `apply`, the color picked first is the one applied, even when a pattern added in the same
/// call brings a numbered copy of its name.
#[test]
fn apply_paints_with_the_picked_color_not_one_a_pattern_brought() {
    let mut s = session();
    let id = squares_library_and_a_red_ink(&mut s);
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    // The document's Ink is the library's color as a process color.
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff"}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Tiles"], "apply": "fill"}));
    assert_eq!(named_after(&s, "Ink"), ["Ink", "Ink 2"], "{r}");
    // The picked global color is not the process one: it comes in numbered, and the pattern's art
    // takes it.
    assert_eq!(r["applied"], "Ink 2", "{r}");
    assert!(is_global(&s, "Ink 2", "#0000ff"), "{r}");
    // A picked color the document already has is applied, not the pattern added after it.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Tiles"], "apply": "fill"}));
    assert_eq!((&r["existing"], &r["applied"]), (&json!(["Ink"]), &json!("Ink")), "{r}");
}

/// A numbered copy that another swatch of the same name hides (the document finds the first of a
/// name) is not taken for a library color, even when it has that color.
#[test]
fn a_hidden_numbered_copy_is_not_taken_for_a_library_color() {
    let mut s = session();
    let id = squares_library_and_a_red_ink(&mut s);
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.newGroup", json!({"name": "Blues", "swatches": ["Ink 2"]}));
    s.edit("Green", |d, _| {
        let green = Paint::Solid { color: Color::rgb8(0, 0xff, 0), swatch: None, tint: 1.0 };
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink 2".into(), paint: green, global: true, spot: false });
        Ok(())
    })
    .unwrap();
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    assert_eq!(r["existing"], json!([]), "{r}");
    let name = r["added"][0].as_str().unwrap_or_default().to_string();
    let blue = doc(&s).swatch(&name).and_then(|w| w.paint.color()).map(|c| c.to_hex());
    assert_eq!(blue.as_deref(), Some("#0000ff"), "{r}");
}

/// The global color the swatch `name` of `s`'s document is a tint of.
fn tint_base(s: &Session, name: &str) -> Option<String> {
    match doc(s).swatch(name).map(|w| &w.paint) {
        Some(Paint::Solid { swatch, .. }) => swatch.clone(),
        _ => None,
    }
}

/// A library with global color `Ink` (#0000ff) and its tint `Ink half` loaded into `s`, which is
/// then left in a new document whose own global `Ink` is #ff0000 → the library's id.
fn tinted_ink_library_and_a_red_ink(s: &mut Session) -> Value {
    run(s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let b64 = run(s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(s, "file.new", json!({"width": 100, "height": 100}));
    run(s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    id
}

/// A library tint added with its global color, which comes in under a numbered name, is a tint of
/// that numbered color, not of the document's own color of the library color's name.
#[test]
fn a_library_tint_follows_its_color_to_its_numbered_name() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink half"]}));
    assert_eq!(r["added"], json!(["Ink 2", "Ink half"]), "{r}");
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink half"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink 2", "Ink half"])), "{again}");
}

/// A library tint picked before its global color still follows the color to its numbered name.
#[test]
fn a_library_tint_picked_before_its_color_follows_it_to_its_numbered_name() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half", "Ink"]}));
    assert_eq!(r["added"], json!(["Ink half", "Ink 2"]), "{r}");
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half", "Ink"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink half", "Ink 2"])), "{again}");
}

/// A library tint added without its global color finds the numbered copy an earlier add brought.
#[test]
fn a_library_tint_added_alone_finds_its_colors_numbered_copy() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!(r["added"], json!(["Ink half"]), "{r}");
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink half"])), "{again}");
}

/// A library tint added alone links to the numbered copy of its own color, not to another library
/// color's copy of the same paint.
#[test]
fn a_library_tint_added_alone_skips_another_library_colors_copy() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink 2"]}));
    assert_eq!(r["added"], json!(["Ink 3"]), "{r}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 3"), "{r}");
}

/// A library tint added alone finds its color's numbered copy when a color group of the document
/// has the color's name.
#[test]
fn a_library_tint_finds_its_colors_copy_beside_a_group_of_its_name() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "swatch.delete", json!({"names": ["Ink"]}));
    run(&mut s, "swatch.newGroup", json!({"name": "Ink", "colors": ["#123456"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    assert_eq!(r["added"], json!(["Ink 2"]), "{r}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{r}");
}

/// A library pattern whose art uses a tint of a library color added earlier in the same call
/// does not bring a second copy of that tint, also when the call does not pick the color.
#[test]
fn a_pattern_after_its_tint_in_one_call_does_not_copy_the_tint() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 50, "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    for names in [json!(["Ink", "Ink half", "Squares"]), json!(["Ink half", "Ink", "Squares"]), json!(["Ink half", "Squares"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Ink half"), ["Ink half"], "{names}: {r}");
        assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{names}: {r}");
    }
}

/// A library color added under a numbered name skips the names of the library's other swatches,
/// so adding it again finds that copy.
#[test]
fn a_library_colors_copy_skips_the_librarys_other_names() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    assert_eq!(r["added"], json!(["Ink 3"]), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink 3"])), "{again}");
}

/// A library tint links to a global color even when the document has a process color of the same
/// name and paint, which the picked library color matches: the pattern's art brings the global one.
#[test]
fn a_library_tint_links_to_the_global_color_a_pattern_brought() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    for names in [json!(["Ink", "Tiles", "Ink half"]), json!(["Ink", "Ink half", "Tiles"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff"}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        let base = tint_base(&s, "Ink half").unwrap_or_default();
        assert!(doc(&s).swatch(&base).is_some_and(|w| w.global), "{names}: {r}");
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Ink half"), ["Ink half"], "{names}: {again}");
    }
}

/// A library tint added with a pattern whose art brought the tint's global color under a numbered
/// name is a tint of that numbered color.
#[test]
fn a_library_tint_follows_the_color_a_pattern_brought() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink half"]}));
    assert!(r["added"].as_array().is_some_and(|a| a.contains(&json!("Ink 2"))), "{r}");
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{r}");
}

/// A numbered copy of a color's name that the library also has as a swatch of its own stands for
/// that swatch alone, even when both library swatches have its color.
#[test]
fn a_numbered_copy_the_library_also_names_is_not_shared() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink 2"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Ink 3"]), &json!(["Ink 2"])), "{r}");
}

/// A tint of the document whose global color was deleted without unlinking it is the library's
/// tint only with that color: adding the tint brings the color back under its name, listed as
/// added, and the tint links to it again.
#[test]
fn a_library_tint_whose_color_the_document_deleted_brings_the_color_back() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    run(&mut s, "swatch.delete", json!({"names": ["Ink"], "unlink": false}));
    assert!(doc(&s).swatch("Ink").is_none());
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Ink"]), &json!(["Ink half"])), "{r}");
    assert!(is_global(&s, "Ink", "#0000ff"), "{r}");
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink"), "{r}");
    assert_eq!(named_after(&s, "Ink half"), ["Ink half"], "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink half"])), "{again}");
}

/// A numbered tint of the document whose global color was deleted without unlinking it is the
/// library's tint only with that color: adding the tint brings the color back under its name.
#[test]
fn a_numbered_tint_whose_color_the_document_deleted_brings_the_color_back() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "color": "#00ff00"}));
    run(&mut s, "swatch.new", json!({"name": "Ink half 2", "swatch": "Ink", "tint": 50}));
    run(&mut s, "swatch.delete", json!({"names": ["Ink"], "unlink": false}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Ink"]), &json!(["Ink half 2"])), "{r}");
    assert!(is_global(&s, "Ink", "#0000ff"), "{r}");
    assert_eq!(tint_base(&s, "Ink half 2").as_deref(), Some("Ink"), "{r}");
}

/// A swatch brought back for a tint that links to it can paint a pattern. A swatch of that pattern
/// picked in the same call is then the one brought back, not a second one.
#[test]
fn a_pattern_swatch_brought_back_for_a_tint_stands_for_the_picked_one() {
    use vectorcraft_color::Swatch;
    use vectorcraft_doc::pattern::pattern_paint;
    let mut s = session();
    s.edit("Pattern", |d, _| {
        let black = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), square, black));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Squares", vec![square]) });
        let half = Paint::Solid { color: Color::rgb8(0x80, 0x34, 0x56), swatch: Some("Weave".into()), tint: 0.5 };
        d.swatches.push(Swatch { name: "Weave".into(), paint: pattern_paint("Squares"), global: true, spot: false });
        d.swatches.push(Swatch { name: "Half".into(), paint: half, global: false, spot: false });
        d.swatches.push(Swatch { name: "Squares".into(), paint: pattern_paint("Squares"), global: false, spot: false });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Weave.vectorcraft"}))["library"].clone();
    s.edit("Delete Swatches", |d, _| {
        d.swatches.retain(|w| w.name != "Weave" && w.name != "Squares");
        Ok(())
    })
    .unwrap();
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Half", "Squares"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Weave"]), &json!(["Half", "Weave"])), "{r}");
    let d = doc(&s);
    let painted: Vec<&str> = d.swatches_iter().filter(|w| w.paint == pattern_paint("Squares")).map(|w| w.name.as_str()).collect();
    assert_eq!(painted, ["Weave"], "{r}");
}

/// A deleted color that a document tint found here links to keeps its name when the call also
/// picks it, so a pattern added earlier in the call whose art brings another color of a taken
/// name does not take that name first.
#[test]
fn a_deleted_color_a_found_tint_links_to_keeps_its_name_beside_a_pattern() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#00ff00", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2 half", "swatch": "Ink 2", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2 half", "swatch": "Ink 2", "tint": 50}));
    run(&mut s, "swatch.delete", json!({"names": ["Ink 2"], "unlink": false}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink 2 half", "Ink 2"]}));
    assert!(r["existing"].as_array().is_some_and(|a| a.contains(&json!("Ink 2 half"))), "{r}");
    assert_eq!(tint_base(&s, "Ink 2 half").as_deref(), Some("Ink 2"), "{r}");
    assert!(is_global(&s, "Ink 2", "#0000ff"), "{r}");
    let fill = doc(&s).pattern("Tiles").unwrap().art[0].appearance.fill_paint();
    let Paint::Solid { swatch, .. } = &fill else { panic!("the tile is filled with a color: {fill:?}") };
    let green = swatch.clone().unwrap_or_default();
    assert!(is_global(&s, &green, "#00ff00"), "{r}");
}

/// A library tint added with a pattern whose art took a numbered copy that the library also names
/// is found again on the next add: the tint links to the copy the art took, and adding the pattern
/// and the tint again adds nothing.
#[test]
fn a_library_tint_linked_to_the_copy_a_pattern_took_is_found_again() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink half"]}));
    let base = tint_base(&s, "Ink half").unwrap_or_default();
    assert!(is_global(&s, &base, "#0000ff"), "{r}");
    // The pattern's art and the tint link to the same color.
    let fill = doc(&s).pattern("Tiles").unwrap().art[0].appearance.fill_paint();
    let Paint::Solid { swatch, .. } = &fill else { panic!("the tile is filled with a color: {fill:?}") };
    assert_eq!(swatch.as_deref(), Some(base.as_str()), "{r}");
    let swatches = doc(&s).swatches_iter().count();
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink half"]}));
    assert_eq!(again["added"], json!([]), "{again}");
    assert_eq!(doc(&s).swatches_iter().count(), swatches, "{again}");
    assert_eq!(named_after(&s, "Ink half"), ["Ink half"], "{again}");
    assert_eq!(tint_base(&s, "Ink half"), Some(base), "{again}");
}

/// Without a pattern whose art takes it, a numbered copy that the library also names stands for
/// that library swatch alone: the document's tint linked to it is not the library's tint of the
/// color the copy is numbered after.
#[test]
fn a_tint_linked_to_a_copy_the_library_names_is_not_another_colors_tint() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink 2", "tint": 50}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!(r["existing"], json!([]), "{r}");
    let added = r["added"][0].as_str().unwrap_or_default().to_string();
    let base = tint_base(&s, &added).unwrap_or_default();
    assert!(base != "Ink 2" && is_global(&s, &base, "#0000ff"), "{r}");
}

/// A numbered copy of a color's name that the library also has as a swatch of another color is
/// still the copy of the color: adding the color to a document that has such a copy (as a pattern
/// added by an earlier version left it) adds no other copy.
#[test]
fn a_numbered_copy_named_like_another_library_color_is_found() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Ink 2"])), "{r}");
}

/// A library tint picked before its global color links to the color under the name it comes in
/// with, not to a numbered copy of the same color when the document has none of the color's name.
#[test]
fn a_library_tint_links_to_its_color_under_the_name_it_comes_in_with() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "swatch.delete", json!({"names": ["Ink"]}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    for names in [json!(["Ink half", "Ink"]), json!(["Ink", "Ink half"])] {
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink"), "{names}: {r}");
        run(&mut s, "swatch.delete", json!({"names": ["Ink half", "Ink"]}));
    }
}

/// A library tint of a spot color links to the spot color a pattern's art brought, not to the
/// document's global process color of the same name and paint.
#[test]
fn a_library_spot_tint_links_to_the_spot_color_not_a_process_one() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    for names in [json!(["Ink", "Tiles", "Ink half"]), json!(["Ink half", "Tiles"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        let base = tint_base(&s, "Ink half").unwrap_or_default();
        assert!(doc(&s).swatch(&base).is_some_and(|w| w.spot), "{names}: {r}");
    }
}

/// The library's process color of a numbered name is not the document's global color of that name
/// and paint, so that global color is the numbered copy of the library's global color it is named
/// after.
#[test]
fn a_numbered_process_color_of_the_library_is_not_the_documents_global_copy() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff"}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink 2"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Ink 2 2"]), &json!(["Ink 2"])), "{r}");
}

/// A library tint added with a pattern whose art took the document's numbered copy of the tint's
/// color is a tint of that copy.
#[test]
fn a_library_tint_follows_the_numbered_color_a_pattern_took() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    for names in [json!(["Tiles", "Ink half"]), json!(["Ink half", "Tiles"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Ink"), ["Ink 2"], "{names}: {r}");
        assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{names}: {r}");
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Ink half"), ["Ink half"], "{names}: {again}");
    }
}

/// A numbered copy that the library's own tint of that name is, once its color is linked as the
/// document has it, is not also taken for the library tint it is numbered after.
#[test]
fn a_numbered_tint_the_library_has_is_not_shared() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Half", "swatch": "Ink", "tint": 50}));
    run(&mut s, "swatch.new", json!({"name": "Half 2", "swatch": "Ink", "tint": 50}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Half", "color": "#00ff00"}));
    run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Half 2"]}));
    assert_eq!(tint_base(&s, "Half 2").as_deref(), Some("Ink 2"));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Half", "Half 2"]}));
    assert_eq!(r["existing"], json!(["Half 2"]), "{r}");
    assert_eq!(r["added"].as_array().map(Vec::len), Some(1), "{r}");
}

/// The document's swatch `name` is a global color showing `hex`.
fn is_global(s: &Session, name: &str, hex: &str) -> bool {
    doc(s).swatch(name).is_some_and(|w| w.global && w.paint.color().is_some_and(|c| c.to_hex() == hex))
}

/// A library inks library (global `Ink` #0000ff and its tint `Ink half`) loaded into `s`, which is
/// then left in a new document whose own `Ink` is the same blue as a process color → the id.
fn tinted_ink_library_and_a_process_ink(s: &mut Session) -> Value {
    let id = tinted_ink_library_and_a_red_ink(s);
    run(s, "swatch.delete", json!({"names": ["Ink"]}));
    run(s, "swatch.new", json!({"name": "Ink", "color": "#0000ff"}));
    id
}

/// A library global color is not the document's process color of the same name and paint: it
/// comes in numbered, its tint links to it, and adding the two again adds nothing.
#[test]
fn a_library_tint_of_a_color_the_document_has_as_process_is_added_once() {
    let mut s = session();
    let id = tinted_ink_library_and_a_process_ink(&mut s);
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink half"]}));
    let base = tint_base(&s, "Ink half").unwrap_or_default();
    assert!(base != "Ink" && is_global(&s, &base, "#0000ff"), "{r}");
    let before = (named_after(&s, "Ink"), named_after(&s, "Ink half"));
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink", "Ink half"]}));
    assert_eq!(again["added"], json!([]), "{again}");
    assert_eq!((named_after(&s, "Ink"), named_after(&s, "Ink half")), before, "{r} then {again}");
}

/// A library tint added without its global color, in a document whose swatch of the color's name
/// is another color or a process color, brings its color along and links to it, not to the
/// document's swatch; adding the tint again adds nothing.
#[test]
fn a_library_tint_added_alone_brings_its_color_beside_a_namesake() {
    for process in [false, true] {
        let mut s = session();
        let id = if process { tinted_ink_library_and_a_process_ink(&mut s) } else { tinted_ink_library_and_a_red_ink(&mut s) };
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
        let base = tint_base(&s, "Ink half").unwrap_or_default();
        assert!(base != "Ink" && is_global(&s, &base, "#0000ff"), "process {process}: {r}");
        assert_eq!(r["added"], json!(["Ink half", base]), "process {process}: {r}");
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
        assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Ink half"])), "process {process}: {again}");
    }
}

/// A library tint of a spot color is not the document's tint of the same name and paint whose
/// color is a global process color: adding it alone brings the spot color and a tint of it.
#[test]
fn a_library_spot_tint_is_not_the_documents_tint_of_a_process_namesake() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Inks.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    let tint = r["added"][0].as_str().unwrap_or_default().to_string();
    let base = tint_base(&s, &tint).unwrap_or_default();
    assert!(doc(&s).swatch(&base).is_some_and(|w| w.spot), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!([tint])), "{again}");
}

/// A tint of a process namesake that a pattern's art brings is not taken for a picked library
/// tint of a spot color.
#[test]
fn a_library_spot_tint_is_not_a_process_tint_a_pattern_brought() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink half", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    let tints: Vec<String> = doc(&s).swatches_iter().filter(|w| w.name.starts_with("Ink half")).map(|w| w.name.clone()).collect();
    if !tints.is_empty() {
        run(&mut s, "swatch.delete", json!({"names": tints}));
    }
    run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink half"]}));
    let picked = r["added"].as_array().and_then(|a| a.iter().filter_map(|n| n.as_str()).find(|n| n.starts_with("Ink half"))).unwrap_or_default();
    let base = tint_base(&s, picked).unwrap_or_default();
    assert!(doc(&s).swatch(&base).is_some_and(|w| w.spot), "{r}");
}

/// A library tint of a spot color added with a pattern whose art the document holds linked to its
/// process color of the spot color's name and paint (as pasting with Merge leaves it) links to a
/// spot color, not to that process color, in either pick order.
#[test]
fn a_library_spot_tint_is_not_linked_to_the_process_color_a_merged_pattern_takes() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    for names in [json!(["Ink half", "Tiles"]), json!(["Tiles", "Ink half"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
        run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
        // The paste merged the spot color into the document's process color of its name.
        assert_eq!(named_after(&s, "Ink"), ["Ink"], "{names}");
        assert!(doc(&s).swatch("Ink").is_some_and(|w| w.global && !w.spot), "{names}");
        run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        let base = tint_base(&s, "Ink half").unwrap_or_default();
        assert!(doc(&s).swatch(&base).is_some_and(|w| w.spot), "{names}: {r}");
    }
}

/// A color a library pattern's art brings under a numbered name does not take a name the library
/// gives another swatch: adding that swatch next adds it under its own name, and adding the two
/// again adds nothing.
#[test]
fn a_color_a_pattern_brings_skips_the_librarys_numbered_names() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let brought =
        first["added"].as_array().and_then(|a| a.iter().filter_map(|n| n.as_str()).find(|n| n.starts_with("Ink"))).unwrap_or_default().to_string();
    assert!(brought != "Ink 2" && is_global(&s, &brought, "#0000ff"), "{first}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
    assert_eq!(r["added"], json!(["Ink 2"]), "{r}");
    assert!(is_global(&s, "Ink 2", "#00ff00"), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink", "Ink 2"]}));
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(["Tiles", brought, "Ink 2"])), "{again}");
}

/// A pattern whose art brings both a color and the library's numbered color of the same name keeps
/// the numbered color under its own name, and the other color takes the next free one.
#[test]
fn a_pattern_bringing_a_color_and_its_numbered_namesake_keeps_the_librarys_name() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let blue = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 3, "height": 6}))["id"].clone();
    let green = run(&mut s, "shape.rectangle", json!({"x": 3, "y": 0, "width": 3, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [blue]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 2", "ids": [green]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [blue, green]}));
    run(&mut s, "select.set", json!({"ids": [blue, green]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert!(is_global(&s, "Ink 2", "#00ff00"), "{r}");
    assert!(named_after(&s, "Ink").iter().any(|n| n != "Ink" && n != "Ink 2" && is_global(&s, n, "#0000ff")), "{r}");
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles", "Ink", "Ink 2"]}));
    assert_eq!(again["added"], json!([]), "{again}");
}

/// A library pattern with a numbered name comes in under that name when the document does not use
/// it.
#[test]
fn a_numbered_library_pattern_keeps_its_name() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles 2", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    assert!(r["added"].as_array().is_some_and(|a| a.contains(&json!("Tiles 2"))), "{r}");
    assert!(doc(&s).pattern("Tiles 2").is_some(), "{r}");
}

/// A color a library pattern's art brings does not change art of the document that is still
/// linked to a deleted color of a numbered name the library uses.
#[test]
fn a_color_a_pattern_brings_leaves_links_to_a_deleted_color_alone() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#ffff00", "global": true}));
    let box_id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 2", "ids": [box_id]}));
    run(&mut s, "swatch.delete", json!({"names": ["Ink 2"], "unlink": false}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let fill = doc(&s).node(vectorcraft_doc::NodeId(box_id.as_u64().unwrap())).unwrap().appearance.fill_paint();
    let Paint::Solid { swatch, .. } = &fill else { panic!("the box is filled with a color: {fill:?}") };
    assert_eq!(swatch.as_deref(), Some("Ink 2"), "{r}");
    assert!(doc(&s).swatch("Ink 2").is_none(), "{r}");
}

/// A tint or gradient of a numbered library name ("Ink 2") that a library pattern's art brings
/// keeps that name when the document gives the art's color "Ink" another color, so adding the
/// library's "Ink 2" next finds it.
#[test]
fn a_numbered_tint_or_gradient_a_pattern_brings_keeps_the_librarys_name() {
    let tint = json!({"name": "Ink 2", "swatch": "Ink", "tint": 50});
    let gradient = json!({"name": "Ink 2", "gradient": {"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]}});
    for numbered in [tint, gradient] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
        run(&mut s, "swatch.new", numbered.clone());
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Ink 2", "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        run(&mut s, "select.set", json!({"ids": [dot]}));
        run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
        run(&mut s, "object.pattern.done", json!({}));
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
        assert!(doc(&s).swatch("Ink 2").is_some_and(|w| !w.global && !w.spot), "{numbered}: {first}");
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
        assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Ink 2"])), "{numbered}: {first} {r}");
    }
}

/// A library pattern swatch that comes in under a numbered name skips the names the library gives
/// its other swatches: adding the library's "Dots 2" next adds it under its own name.
#[test]
fn a_library_pattern_swatchs_copy_skips_the_librarys_other_names() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    s.edit("Dots", |d, _| {
        let paint = vectorcraft_doc::pattern::pattern_paint("Squares");
        d.swatches.push(vectorcraft_color::Swatch { name: "Dots".into(), paint, global: false, spot: false });
        Ok(())
    })
    .unwrap();
    run(&mut s, "swatch.new", json!({"name": "Dots 2", "color": "#00ff00", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Dots", "color": "#ff0000"}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Dots"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Dots 2"]}));
    assert_eq!(r["added"], json!(["Dots 2"]), "{first} {r}");
    assert!(is_global(&s, "Dots 2", "#00ff00"), "{first} {r}");
}

/// A library whose spot color "Ink" shares its name with a global color in a color group: a
/// pattern's art painted with both brings both. A library tint of the spot color, picked before
/// the pattern, links to the document's copy of the spot color the art takes, not to the global
/// color the art brings under a numbered name, whether that color has another paint or the same.
/// The library's own spot "Ink 2" is green, so the document's blue "Ink 2" is not that swatch.
#[test]
fn a_library_tint_is_not_linked_to_a_namesake_of_another_kind_a_pattern_brings() {
    for global_color in ["#ff0000", "#0000ff"] {
        a_library_tint_skips_a_namesake_the_pattern_brings(global_color);
    }
}

fn a_library_tint_skips_a_namesake_the_pattern_brings(global_color: &str) {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    run(&mut s, "swatch.new", json!({"name": "Crimson", "color": global_color, "global": true}));
    let blue = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 3, "height": 6}))["id"].clone();
    let red = run(&mut s, "shape.rectangle", json!({"x": 3, "y": 0, "width": 3, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [blue]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Crimson", "ids": [red]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [blue, red]}));
    run(&mut s, "select.set", json!({"ids": [blue, red]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    // The global color becomes "Ink" in a color group, and the pattern's art links to it by that name.
    s.edit("Rename", |d, _| {
        let i = d.swatches.iter().position(|w| w.name == "Crimson").unwrap();
        let mut global = d.swatches.remove(i);
        global.name = "Ink".into();
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Reds".into(), swatches: vec![global] });
        let def = d.pattern_mut("Tiles").unwrap();
        for node in &mut def.art {
            for it in &mut std::sync::Arc::make_mut(node).appearance.items {
                it.paint_mut().map_links(&mut |_, link, _| {
                    let red = link.as_deref() == Some("Crimson");
                    if red {
                        *link = Some("Ink".into());
                    }
                    red
                });
            }
        }
        Ok(())
    })
    .unwrap();
    let art_links: Vec<Option<String>> = doc(&s).pattern("Tiles").unwrap().art.iter().map(|n| tint_link(&n.appearance.fill_paint())).collect();
    assert_eq!(art_links, [Some("Ink".to_string()), Some("Ink".to_string())]);
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff"}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "spot": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half", "Tiles"]}));
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink 2"), "{global_color}: {r}");
    assert!(doc(&s).swatch("Ink 2").is_some_and(|w| w.spot), "{global_color}: {r}");
}

/// A color of a numbered library name ("Ink 2") that a pattern's art brings comes in under that
/// name when the document does not use it, not as the document's copy of it ("Ink 2 2"), so
/// adding the library's "Ink 2" next finds it.
#[test]
fn a_numbered_color_a_pattern_brings_keeps_its_name_beside_a_copy_of_it() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 2", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2 2", "color": "#00ff00", "global": true}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert!(is_global(&s, "Ink 2", "#00ff00"), "{first}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
    assert_eq!((&r["added"], &r["existing"]), (&json!([]), &json!(["Ink 2"])), "{first} {r}");
}

/// A pattern that a library pattern's art is painted with ("Inner"), brought under a numbered name
/// because the document has a swatch "Inner", skips the name "Inner 2" that the library gives a
/// color, as does the swatch that comes with it.
#[test]
fn a_nested_pattern_a_library_pattern_brings_skips_the_librarys_names() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Inner", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Inner", "ids": [tile]}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "object.pattern.make", json!({"name": "Outer", "width": 12, "height": 12}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.new", json!({"name": "Inner 2", "color": "#00ff00", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Outer.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Inner", "color": "#ff0000"}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Outer"]}));
    assert!(doc(&s).pattern("Inner 2").is_none(), "{first}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Inner 2"]}));
    assert_eq!(r["added"], json!(["Inner 2"]), "{first} {r}");
    assert!(is_global(&s, "Inner 2", "#00ff00"), "{first} {r}");
}

/// A library pattern that was pasted into the document with its art linked to the document's
/// copy of a numbered library color ("Ink 2 2" for "Ink 2") is found when it is added from the
/// library, not added again.
#[test]
fn a_pasted_pattern_linked_to_a_copy_of_a_numbered_color_is_found() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink 2", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2 2", "color": "#00ff00", "global": true}));
    run(&mut s, "edit.paste", json!({}));
    assert!(doc(&s).swatch("Ink 2").is_none(), "the paste reused the copy");
    run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert_eq!(doc(&s).patterns.len(), 1, "{r}");
}

/// A library pattern swatch named after its pattern ("Tiles 2") that comes in with a new pattern
/// under a numbered name ("Tiles 2 2"), because the document has another pattern of that name
/// without a swatch, takes the library swatch's name.
#[test]
fn a_new_patterns_swatch_takes_the_library_swatchs_free_name() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles 2", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let own = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [own]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles 2", "width": 12, "height": 12}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Tiles 2"]}));
    assert!(doc(&s).pattern("Tiles 2").is_some(), "the document keeps its pattern");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    assert_eq!(r["added"], json!(["Tiles 2"]), "{r}");
    let paint = doc(&s).swatch("Tiles 2").map(|w| w.paint.clone());
    assert!(matches!(&paint, Some(Paint::Pattern { pattern, .. }) if pattern != "Tiles 2"), "{r} {paint:?}");
    // Added again after its swatch is deleted, it reuses the pattern under the same swatch name.
    run(&mut s, "swatch.delete", json!({"names": ["Tiles 2"]}));
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    assert_eq!(again["added"], json!(["Tiles 2"]), "{r} {again}");
    assert_eq!(doc(&s).swatch("Tiles 2").map(|w| w.paint.clone()), paint, "{r} {again}");
}

/// A library pattern swatch "Tiles" named after its pattern, added to a document that has another
/// pattern "Tiles" without a swatch, is named after the pattern that comes in ("Tiles 2"), as
/// before numbered names were reserved: only a numbered name is kept for the library swatch.
#[test]
fn a_new_patterns_swatch_of_an_unnumbered_name_is_named_after_its_pattern() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let own = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [own]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 12, "height": 12}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let added = r["added"].as_array().and_then(|a| a.first()).and_then(|n| n.as_str()).unwrap_or_default().to_string();
    assert_ne!(added, "Tiles", "{r}");
    let paint = doc(&s).swatch(&added).map(|w| w.paint.clone());
    assert!(matches!(&paint, Some(Paint::Pattern { pattern, .. }) if *pattern == added), "{r} {paint:?}");
    assert!(doc(&s).swatch("Tiles").is_none(), "{r}");
}

/// A library whose process color "Ink 2" shares its name with a global color in a color group
/// that a pattern's art is painted with: the global color comes in numbered, so adding the
/// library's "Ink 2" next adds the process color under its own name.
#[test]
fn a_numbered_name_is_kept_for_the_library_swatch_it_names() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00"}));
    run(&mut s, "swatch.new", json!({"name": "Crimson", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Crimson", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    group_as(&mut s, "Crimson", "Ink 2");
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
    assert_eq!(r["added"], json!(["Ink 2"]), "{first} {r}");
    assert!(doc(&s).swatch("Ink 2").is_some_and(|w| !w.global && !w.spot), "{first} {r}");
}

/// A library pattern pasted with Add, whose color came in as "Ink 2" and was then deleted without
/// unlinking the art, is not reused through a new "Ink 2" when the library gives that name another
/// color: adding that color next adds it under its own name. This holds too when the document has
/// a pattern "Ink 2" without a swatch.
#[test]
fn a_pasted_pattern_is_not_reused_by_taking_a_librarys_name() {
    for bare in [false, true] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
        run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        run(&mut s, "select.set", json!({"ids": [dot]}));
        run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
        run(&mut s, "object.pattern.done", json!({}));
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
        let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
        run(&mut s, "select.set", json!({"ids": [r]}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        if bare {
            let own = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
            run(&mut s, "select.set", json!({"ids": [own]}));
            run(&mut s, "object.pattern.make", json!({"name": "Ink 2", "width": 12, "height": 12}));
            run(&mut s, "object.pattern.done", json!({}));
            run(&mut s, "swatch.delete", json!({"names": ["Ink 2"]}));
            assert!(doc(&s).pattern("Ink 2").is_some(), "the document keeps its pattern");
        }
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        run(&mut s, "edit.paste", json!({"swatchConflict": "add"}));
        assert!(is_global(&s, "Ink 2", "#0000ff"), "the paste brings the blue color as Ink 2 ({bare})");
        run(&mut s, "swatch.delete", json!({"names": ["Ink 2"], "unlink": false}));
        run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
        let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
        assert_eq!(r["added"], json!(["Ink 2"]), "{bare} {first} {r}");
        assert!(is_global(&s, "Ink 2", "#00ff00"), "{bare} {first} {r}");
    }
}

/// A library pattern painted with two global colors of one paint, "Ink" and "Ink 2", added beside
/// the document's red "Ink" brings them as "Ink 3" and "Ink 2". Adding the pattern again finds it,
/// in either order of the library's colors: "Ink" does not reuse the library's "Ink 2".
#[test]
fn a_color_a_pattern_brings_again_does_not_reuse_a_copy_the_library_names() {
    for ink_first in [true, false] {
        let mut s = session();
        let names = if ink_first { ["Ink", "Ink 2"] } else { ["Ink 2", "Ink"] };
        for n in names {
            run(&mut s, "swatch.new", json!({"name": n, "color": "#0000ff", "global": true}));
        }
        let mut dots = vec![];
        for (i, n) in ["Ink", "Ink 2"].iter().enumerate() {
            let dot = run(&mut s, "shape.rectangle", json!({"x": i * 5, "y": 0, "width": 4, "height": 4}))["id"].clone();
            run(&mut s, "paint.setFill", json!({"swatch": n, "ids": [dot]}));
            run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
            dots.push(dot);
        }
        run(&mut s, "select.set", json!({"ids": dots}));
        run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 12, "height": 6}));
        run(&mut s, "object.pattern.done", json!({}));
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
        assert!(is_global(&s, "Ink 2", "#0000ff") && is_global(&s, "Ink 3", "#0000ff"), "{ink_first} {first}");
        run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
        assert_eq!(doc(&s).patterns.len(), 1, "{ink_first} {first} {r}");
    }
}

/// A library pattern painted with a blue global "Ink" and a green global "Ink 2", added to a
/// document with a red "Ink" and a blue global "Ink 2": the art's "Ink" is the document's "Ink 2",
/// since that is not the library's "Ink 2", and no third copy comes in.
#[test]
fn a_color_a_pattern_brings_reuses_a_copy_that_is_not_the_librarys_namesake() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00", "global": true}));
    let mut dots = vec![];
    for (i, n) in ["Ink", "Ink 2"].iter().enumerate() {
        let dot = run(&mut s, "shape.rectangle", json!({"x": i * 5, "y": 0, "width": 4, "height": 4}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": n, "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        dots.push(dot);
    }
    run(&mut s, "select.set", json!({"ids": dots}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 12, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert!(doc(&s).swatch("Ink 3").is_none(), "{r}");
    assert!(is_global(&s, "Ink 2", "#0000ff") && is_global(&s, "Ink 2 2", "#00ff00"), "{r}");
}

/// A library pattern painted with a blue global "Ink", from a library that also has a blue global
/// "Ink 2" the art does not use, added beside the document's red "Ink" after the library's "Ink 2"
/// came in: the art's "Ink" does not reuse the library's "Ink 2" and comes in as "Ink 3".
#[test]
fn a_color_a_pattern_brings_does_not_reuse_another_library_colors_copy() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
    assert!(is_global(&s, "Ink 2", "#0000ff"), "{first}");
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert!(is_global(&s, "Ink 3", "#0000ff"), "{first} {r}");
    let links: Vec<Option<String>> = doc(&s).pattern("Tiles").unwrap().art.iter().map(|n| tint_link(&n.appearance.fill_paint())).collect();
    assert_eq!(links, vec![Some("Ink 3".to_string())], "{first} {r}");
}

/// A library pattern painted with a blue global "Ink", pasted beside the document's red "Ink" and
/// then left without its color "Ink 2" (deleted without unlinking), is not reused by bringing the
/// library's "Ink" back as "Ink 2" when the library has its own blue "Ink 2": the pattern links to
/// another copy.
#[test]
fn a_pasted_pattern_is_not_reused_by_giving_a_librarys_name_to_another_color() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "add"}));
    assert!(is_global(&s, "Ink 2", "#0000ff"), "the paste brings the blue color as Ink 2");
    run(&mut s, "swatch.delete", json!({"names": ["Ink 2"], "unlink": false}));
    run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let added = r["added"].as_array().and_then(|a| a.first()).and_then(|n| n.as_str()).unwrap_or_default().to_string();
    let pattern = match doc(&s).swatch(&added).map(|w| w.paint.clone()) {
        Some(Paint::Pattern { pattern, .. }) => pattern,
        p => panic!("{r} {p:?}"),
    };
    let links: Vec<Option<String>> = doc(&s).pattern(&pattern).unwrap().art.iter().map(|n| tint_link(&n.appearance.fill_paint())).collect();
    assert!(!links.contains(&Some("Ink 2".to_string())), "{r} {links:?}");
}

/// A library pattern painted with two alike gradients of its blue global "Ink", "Ramp 2" and then
/// "Ramp", added beside the document's red "Ink": the color comes in as "Ink 2", and both
/// gradients come in under their own names, linked to it, instead of "Ramp" taking "Ramp 2".
#[test]
fn alike_gradients_a_pattern_brings_keep_their_names_when_their_color_is_renamed() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let ramp = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]});
    run(&mut s, "swatch.new", json!({"name": "Ramp 2", "gradient": ramp}));
    run(&mut s, "swatch.new", json!({"name": "Ramp", "gradient": ramp}));
    let mut dots = vec![];
    for (i, n) in ["Ramp 2", "Ramp"].iter().enumerate() {
        let dot = run(&mut s, "shape.rectangle", json!({"x": i * 5, "y": 0, "width": 4, "height": 4}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": n, "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        dots.push(dot);
    }
    run(&mut s, "select.set", json!({"ids": dots}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 12, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    assert!(is_global(&s, "Ink 2", "#0000ff"), "{r}");
    assert!(doc(&s).swatch("Ramp").is_some() && doc(&s).swatch("Ramp 2").is_some(), "{r}");
}

/// A library pattern painted with blue globals "Ink" and "Ink 2", pasted twice beside the
/// document's red "Ink" and blue "Ink 2" (with Add, both fills on "Ink 2"; with Merge, one on the
/// red "Ink"), is found again as the copy that keeps its blue, not the merged one.
#[test]
fn a_pattern_pasted_with_add_and_with_merge_is_found_as_the_copy_with_its_colors() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    let mut dots = vec![];
    for (i, n) in ["Ink", "Ink 2"].iter().enumerate() {
        let dot = run(&mut s, "shape.rectangle", json!({"x": i * 5, "y": 0, "width": 4, "height": 4}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": n, "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        dots.push(dot);
    }
    run(&mut s, "select.set", json!({"ids": dots}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 12, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "add"}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    let links = |s: &Session, p: &str| -> Vec<Option<String>> {
        doc(s).pattern(p).unwrap().art.iter().map(|n| tint_link(&n.appearance.fill_paint())).collect()
    };
    let kept: Vec<String> = doc(&s).patterns.iter().map(|p| p.name.clone()).filter(|p| !links(&s, p).contains(&Some("Ink".into()))).collect();
    assert_eq!((doc(&s).patterns.len(), kept.len()), (2, 1), "one pasted copy keeps the blue color");
    for w in doc(&s).swatches.clone().iter().filter(|w| matches!(w.paint, Paint::Pattern { .. })) {
        run(&mut s, "swatch.delete", json!({"names": [w.name]}));
    }
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let pattern = match doc(&s).swatch("Tiles").map(|w| w.paint.clone()) {
        Some(Paint::Pattern { pattern, .. }) => pattern,
        p => panic!("{r} {p:?}"),
    };
    assert_eq!((doc(&s).patterns.len(), &pattern), (2, &kept[0]), "{r}");
}

/// A library whose color "Tiles 2" shares its name with a pattern swatch in a color group: adding
/// the group gives the pattern swatch another name, so adding the color next adds it under its own.
#[test]
fn a_grouped_pattern_swatch_leaves_a_numbered_name_to_the_librarys_color() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.new", json!({"name": "Tiles 2", "color": "#00ff00", "global": true}));
    s.edit("Group", |d, _| {
        let i = d.swatches.iter().position(|w| w.name == "Dots").unwrap();
        let mut w = d.swatches.remove(i);
        w.name = "Tiles 2".into();
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Group".into(), swatches: vec![w] });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Dots.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Group"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    assert_eq!(r["added"], json!(["Tiles 2"]), "{first} {r}");
    assert!(is_global(&s, "Tiles 2", "#00ff00"), "{first} {r}");
}

/// As above, with the grouped swatch named after its pattern "Tiles 2", which the document holds
/// (pasted there) without a swatch: the reused pattern's swatch leaves the name to the color too.
#[test]
fn a_grouped_swatch_of_a_reused_pattern_leaves_a_numbered_name_to_the_librarys_color() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles 2", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles 2", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "swatch.new", json!({"name": "Bright", "color": "#00ff00", "global": true}));
    s.edit("Group", |d, _| {
        let i = d.swatches.iter().position(|w| w.name == "Tiles 2").unwrap();
        let w = d.swatches.remove(i);
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Group".into(), swatches: vec![w] });
        d.swatches.iter_mut().find(|w| w.name == "Bright").unwrap().name = "Tiles 2".into();
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "edit.paste", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Tiles 2"]}));
    assert!(doc(&s).pattern("Tiles 2").is_some() && doc(&s).swatch("Tiles 2").is_none(), "the pasted pattern stays");
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Group"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    assert_eq!(r["added"], json!(["Tiles 2"]), "{first} {r}");
    assert!(is_global(&s, "Tiles 2", "#00ff00"), "{first} {r}");
}

/// A pattern "Inner 2" that a library pattern's art is painted with, whose library swatch "Inner 2"
/// places it with an offset, leaves the name to that swatch: adding the library's "Inner 2" next
/// adds it under its own name with its placement. Picked first, "Inner 2" comes in under its own
/// name too.
#[test]
fn a_nested_pattern_leaves_its_name_to_a_library_swatch_that_places_it_otherwise() {
    for outer_first in [true, false] {
        let mut s = session();
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [dot]}));
        run(&mut s, "object.pattern.make", json!({"name": "Inner 2", "width": 6, "height": 6}));
        run(&mut s, "object.pattern.done", json!({}));
        let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Inner 2", "ids": [tile]}));
        run(&mut s, "select.set", json!({"ids": [tile]}));
        run(&mut s, "object.pattern.make", json!({"name": "Outer", "width": 12, "height": 12}));
        run(&mut s, "object.pattern.done", json!({}));
        let offset = Paint::Pattern { pattern: "Inner 2".into(), xf: kurbo::Affine::translate((3.0, 0.0)) };
        let lib_paint = offset.clone();
        s.edit("Offset", move |d, _| {
            d.swatches.iter_mut().find(|w| w.name == "Inner 2").unwrap().paint = lib_paint;
            Ok(())
        })
        .unwrap();
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Outer.vectorcraft"}))["library"].clone();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        let picks = if outer_first { ["Outer", "Inner 2"] } else { ["Inner 2", "Outer"] };
        let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": [picks[0]]}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": [picks[1]]}));
        assert_eq!(doc(&s).swatch("Inner 2").map(|w| w.paint.clone()), Some(offset), "{outer_first} {first} {r}");
        assert_eq!(doc(&s).patterns.len(), 2, "{outer_first} {first} {r}");
    }
}

/// A pattern "Inner 2" that a library pattern's art is painted with, brought under a numbered name
/// because the document has another pattern "Inner 2" without a swatch, comes with a swatch under
/// the library swatch's free name "Inner 2": adding the library's "Inner 2" next finds it.
#[test]
fn a_nested_patterns_swatch_takes_the_library_swatchs_free_name() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Inner 2", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Inner 2", "ids": [tile]}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "object.pattern.make", json!({"name": "Outer", "width": 12, "height": 12}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Outer.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let own = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [own]}));
    run(&mut s, "select.set", json!({"ids": [own]}));
    run(&mut s, "object.pattern.make", json!({"name": "Inner 2", "width": 14, "height": 14}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Inner 2"]}));
    assert!(doc(&s).pattern("Inner 2").is_some(), "the document keeps its pattern");
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Outer"]}));
    let paint = doc(&s).swatch("Inner 2").map(|w| w.paint.clone());
    assert!(
        matches!(&paint, Some(Paint::Pattern { pattern, .. }) if pattern != "Inner 2" && doc(&s).pattern(pattern).is_some()),
        "{first} {paint:?}"
    );
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Inner 2"]}));
    assert_eq!(r["added"], json!([]), "{first} {r}");
    assert_eq!(doc(&s).swatch("Inner 2").map(|w| w.paint.clone()), paint, "{first} {r}");
    assert_eq!(doc(&s).patterns.len(), 3, "{first} {r}");
}

/// A library with a pattern swatch "Tiles 2" and, in a color group, a swatch of the same name that
/// places the same pattern with an offset: adding the group first leaves the name to the
/// ungrouped swatch, which comes in under it next.
#[test]
fn a_grouped_namesake_of_a_pattern_swatch_leaves_it_the_name() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles 2", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    s.edit("Group", |d, _| {
        let offset = Paint::Pattern { pattern: "Tiles 2".into(), xf: kurbo::Affine::translate((3.0, 0.0)) };
        let w = vectorcraft_color::Swatch { name: "Tiles 2".into(), paint: offset, global: false, spot: false };
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Group".into(), swatches: vec![w] });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Group"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
    let paint = doc(&s).swatch("Tiles 2").map(|w| w.paint.clone());
    assert!(matches!(&paint, Some(Paint::Pattern { xf, .. }) if *xf == kurbo::Affine::IDENTITY), "{first} {r} {paint:?}");
}

/// A pattern "Inner 2" that a library pattern's art is painted with, whose swatch the library
/// deleted before giving the name "Inner 2" to a color, comes in under another name, so adding
/// that color next adds it under its own name.
#[test]
fn a_nested_pattern_does_not_take_a_name_the_library_gives_a_color() {
    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 4, "height": 4}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Inner 2", "width": 6, "height": 6}));
    run(&mut s, "object.pattern.done", json!({}));
    let tile = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Inner 2", "ids": [tile]}));
    run(&mut s, "select.set", json!({"ids": [tile]}));
    run(&mut s, "object.pattern.make", json!({"name": "Outer", "width": 12, "height": 12}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Inner 2"]}));
    assert!(doc(&s).pattern("Inner 2").is_some(), "the library keeps the pattern");
    run(&mut s, "swatch.new", json!({"name": "Inner 2", "color": "#00ff00", "global": true}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Outer.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Outer"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Inner 2"]}));
    assert_eq!(r["added"], json!(["Inner 2"]), "{first} {r}");
    assert!(is_global(&s, "Inner 2", "#00ff00"), "{first} {r}");
}

/// A library pattern pasted into the document, whose global color "Ink 2" (in a color group) was
/// then deleted without unlinking the art, is not reused by bringing that color back as "Ink 2"
/// when the library also has a process color "Ink 2": adding that color next adds it under its
/// own name.
#[test]
fn a_pasted_pattern_is_not_reused_by_bringing_back_a_librarys_name() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#00ff00"}));
    run(&mut s, "swatch.new", json!({"name": "Crimson", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Crimson", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    group_as(&mut s, "Crimson", "Ink 2");
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "edit.paste", json!({}));
    assert!(is_global(&s, "Ink 2", "#0000ff"), "the paste brings the global color as Ink 2");
    run(&mut s, "swatch.delete", json!({"names": ["Ink 2"], "unlink": false}));
    run(&mut s, "swatch.delete", json!({"names": ["Tiles"]}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink 2"]}));
    assert_eq!(r["added"], json!(["Ink 2"]), "{first} {r}");
    assert!(doc(&s).swatch("Ink 2").is_some_and(|w| !w.global && !w.spot), "{first} {r}");
}

/// Move swatch `name` of `s`'s document into a new color group under the name `to`, and link the
/// art of every pattern linked to it to `to`.
fn group_as(s: &mut Session, name: &str, to: &str) {
    s.edit("Group", |d, _| {
        let i = d.swatches.iter().position(|w| w.name == name).unwrap();
        let mut w = d.swatches.remove(i);
        w.name = to.into();
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Group".into(), swatches: vec![w] });
        for def in &mut d.patterns {
            for node in &mut def.art {
                for it in &mut std::sync::Arc::make_mut(node).appearance.items {
                    it.paint_mut().map_links(&mut |_, link, _| {
                        let hit = link.as_deref() == Some(name);
                        if hit {
                            *link = Some(to.into());
                        }
                        hit
                    });
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The swatch paint `p` links to.
fn tint_link(p: &Paint) -> Option<String> {
    match p {
        Paint::Solid { swatch, .. } => swatch.clone(),
        _ => None,
    }
}

/// A library pattern "Tiles" added beside the document's own swatch "Tiles" does not take the name
/// "Tiles 2" that the library gives a color, neither for the pattern nor for its swatch; nor does
/// its swatch when the document holds the pattern as "Tiles 2" (pasted there) without a swatch.
#[test]
fn a_pattern_swatch_named_after_its_numbered_pattern_skips_the_librarys_names() {
    for pasted in [false, true] {
        let mut s = session();
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [dot]}));
        run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
        run(&mut s, "object.pattern.done", json!({}));
        run(&mut s, "swatch.new", json!({"name": "Tiles 2", "color": "#00ff00", "global": true}));
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
        let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 40}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Tiles", "ids": [r]}));
        run(&mut s, "select.set", json!({"ids": [r]}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Tiles", "color": "#ff0000"}));
        if pasted {
            run(&mut s, "edit.paste", json!({}));
            assert!(doc(&s).pattern("Tiles 2").is_some(), "the paste numbers the pattern");
            let names: Vec<String> = doc(&s)
                .swatches_iter()
                .filter(|w| matches!(&w.paint, Paint::Pattern { pattern, .. } if pattern == "Tiles 2"))
                .map(|w| w.name.clone())
                .collect();
            run(&mut s, "swatch.delete", json!({"names": names}));
        }
        let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles"]}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Tiles 2"]}));
        assert_eq!(r["added"], json!(["Tiles 2"]), "{pasted}: {first} {r}");
        assert!(is_global(&s, "Tiles 2", "#00ff00"), "{pasted}: {first} {r}");
    }
}

/// A library tint added without its global color to a document that has no swatch of the color's
/// name brings the color along under its own name.
#[test]
fn a_library_tint_added_alone_brings_its_missing_color() {
    let mut s = session();
    let id = tinted_ink_library_and_a_red_ink(&mut s);
    run(&mut s, "swatch.delete", json!({"names": ["Ink"]}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Ink half"]}));
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink"), "{r}");
    assert!(is_global(&s, "Ink", "#0000ff"), "{r}");
}

/// A library tint added with a pattern the document already has (pasted with Merge, so it brings
/// no colors), through the pattern's own swatch or another library swatch of it, is added once,
/// however often the two are added.
#[test]
fn a_library_tint_with_a_pattern_the_document_has_is_added_once() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    s.edit("Dots", |d, _| {
        let paint = vectorcraft_doc::pattern::pattern_paint("Squares");
        d.swatches.push(vectorcraft_color::Swatch { name: "Dots".into(), paint, global: false, spot: false });
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Squares", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    let first = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Squares", "Ink half"]}));
    let before = named_after(&s, "Ink half");
    for pattern in ["Squares", "Dots"] {
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": [pattern, "Ink half"]}));
        assert_eq!(named_after(&s, "Ink half"), before, "{pattern}: {first} then {again}");
    }
}

/// A library gradient whose stops link to a color and to the Registration swatch, picked before or
/// after a pattern whose art brings the color under a numbered name, is not added a second time.
#[test]
fn a_gradient_with_a_registration_stop_before_its_pattern_is_not_copied() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let fade = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "swatch": "[Registration]"}]});
    run(&mut s, "swatch.new", json!({"name": "Fade", "gradient": fade}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Fade", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    for names in [json!(["Fade", "Squares"]), json!(["Squares", "Fade"])] {
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Fade"), ["Fade"], "{names}: {r}");
    }
}

/// A library tint follows its color when the call picks the color, even when a pattern added
/// before it took the document's numbered copy of that color, with the color itself or with the
/// tint in its art.
#[test]
fn a_library_tint_follows_its_picked_color_not_the_copy_a_pattern_took() {
    for tint in [100, 50] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
        run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": tint, "ids": [dot]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
        run(&mut s, "select.set", json!({"ids": [dot]}));
        run(&mut s, "object.pattern.make", json!({"name": "Tiles", "width": 8, "height": 8}));
        run(&mut s, "object.pattern.done", json!({}));
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Tiles.vectorcraft"}))["library"].clone();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "swatch.new", json!({"name": "Ink 2", "color": "#0000ff", "global": true}));
        let names = json!(["Tiles", "Ink half", "Ink"]);
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        let picked = r["added"].as_array().and_then(|a| a.iter().find(|n| n.as_str().is_some_and(|n| n.starts_with("Ink half"))).cloned());
        let picked = picked.and_then(|n| n.as_str().map(str::to_string)).unwrap_or_default();
        assert_eq!(tint_base(&s, &picked).as_deref(), Some("Ink"), "tint {tint}: {r}");
        let before = named_after(&s, "Ink half");
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
        assert_eq!(named_after(&s, "Ink half"), before, "tint {tint}: {again}");
    }
}

/// A library tint is not taken for the tint a pattern brought back in the library color's place
/// when that tint shows the document's own color (the pattern's art links to it, as pasting with
/// Merge leaves it): it comes in as a tint of the library color's numbered copy.
#[test]
fn a_library_tint_is_not_the_one_a_merged_pattern_brought() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Ink half", "swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 50, "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Squares", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    assert_eq!(tint_base(&s, "Ink half").as_deref(), Some("Ink"), "the pasted tint follows the document's Ink");
    run(&mut s, "swatch.delete", json!({"names": ["Ink half"], "unlink": false}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Squares", "Ink", "Ink half"]}));
    assert_eq!(doc(&s).patterns.len(), 1, "{r}");
    let tint = r["added"][1].as_str().unwrap_or_default().to_string();
    assert!(tint.starts_with("Ink half"), "{r}");
    assert_eq!(tint_base(&s, &tint).as_deref(), Some("Ink 2"), "{r}");
}

/// A library gradient is not taken for the gradient a pattern brought back in its place when that
/// gradient's stops show the document's own color.
#[test]
fn a_library_gradient_is_not_the_one_a_merged_pattern_brought() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let fade = json!({"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]});
    run(&mut s, "swatch.new", json!({"name": "Fade", "gradient": fade}));
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Fade", "ids": [dot]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [dot]}));
    run(&mut s, "select.set", json!({"ids": [dot]}));
    run(&mut s, "object.pattern.make", json!({"name": "Squares", "width": 8, "height": 8}));
    run(&mut s, "object.pattern.done", json!({}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    let r = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Squares", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    run(&mut s, "swatch.delete", json!({"names": ["Fade"], "unlink": false}));
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": ["Squares", "Ink", "Fade"]}));
    assert_eq!(doc(&s).patterns.len(), 1, "{r}");
    let fade = r["added"][1].as_str().unwrap_or_default().to_string();
    assert!(fade.starts_with("Fade"), "{r}");
    let (first, link) = match doc(&s).swatch(&fade).map(|w| &w.paint) {
        Some(Paint::Gradient(g)) => (g.gradient.stops.first().map(|stop| stop.color), g.gradient.stops.first().and_then(|stop| stop.swatch.clone())),
        _ => (None, None),
    };
    assert_eq!(link.as_deref(), Some("Ink 2"), "the stop links to the library's color: {r}");
    let blue = match doc(&s).swatch("Ink 2").map(|w| &w.paint) {
        Some(Paint::Solid { color, .. }) => Some(*color),
        _ => None,
    };
    assert!(blue.is_some() && first == blue, "{r}");
}

#[test]
fn swatch_exchange_files_load_add_and_list_as_user_libraries() {
    let bytes = vectorcraft_testkit::ase::sample();
    let mut s = session();
    let r = run(&mut s, "swatch.library.load", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Brand.ase"}));
    assert_eq!((r["library"].as_str(), r["name"].as_str(), r["count"].as_u64()), (Some("loaded/Brand.ase"), Some("Brand"), Some(4)));
    let g = run(&mut s, "swatch.library.get", json!({"library": r["library"]}));
    let swatches = g["swatches"].as_array().unwrap();
    let kinds: Vec<(&str, bool, bool)> =
        swatches.iter().map(|w| (w["name"].as_str().unwrap(), w["global"].as_bool().unwrap(), w["spot"].as_bool().unwrap())).collect();
    assert_eq!(kinds, [("Sky", true, false), ("Ink", true, true), ("Mist", false, false), ("Clay", false, false)]);
    assert_eq!(swatches[3]["color"], json!({"model": "lab", "l": 50.0, "a": 20.0, "b": -30.0}));
    // Added to the document, the spot color stays a spot color and the group stays a color group.
    run(&mut s, "swatch.library.add", json!({"library": r["library"]}));
    let d = doc(&s);
    assert!(d.swatch("Ink").is_some_and(|w| w.spot && w.global));
    assert_eq!(d.swatch_groups.iter().find(|g| g.name == "Neutrals").map(|g| g.swatches.len()), Some(2));
    // A damaged file is an error from the swatch exchange reader, not from the document loader.
    let cut = vectorcraft_format::base64_encode(&bytes[..bytes.len() - 1]);
    let e = s.execute("swatch.library.load", &json!({"dataBase64": cut, "name": "Cut.ase"})).unwrap_err().to_string();
    assert!(e.contains("cut short"), "{e}");
    // `.ase` files in the user library folder are User Defined libraries.
    let dir = temp_dir("ase");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Brand.ase"), &bytes).unwrap();
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let list = run(&mut s, "swatch.library.list", json!({}));
    let user: Vec<(&str, u64)> = list["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["category"] == "user")
        .map(|l| (l["id"].as_str().unwrap(), l["count"].as_u64().unwrap()))
        .collect();
    assert_eq!(user, [("user/Brand.ase", 4)]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn swatch_exchange_files_save_with_models_kinds_and_groups() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 1.0, "m": 0.5, "y": 0.0, "k": 0.2}, "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Clay", "color": {"l": 50, "a": 20, "b": -30}}));
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#123456", "#abcdef"]}));
    let r = run(&mut s, "swatch.library.save", json!({"format": "ase", "names": ["Ink", "Clay", "Brand", "Grays", "Sunset"], "name": "Brand Kit"}));
    assert_eq!(r["format"], "ase");
    assert!(r.get("data").is_none(), "a binary file comes back as dataBase64");
    let b64 = r["dataBase64"].as_str().unwrap().to_string();
    assert!(vectorcraft_format::base64_decode(&b64).unwrap().starts_with(b"ASEF"));
    let r = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Brand Kit.ase"}));
    let (_, lib) = cmd::swatchlib::library(&s, r["library"].as_str().unwrap()).unwrap();
    assert_eq!(lib.name, "Brand Kit", "named after the file");
    let ink = lib.swatch("Ink").unwrap();
    assert!(ink.spot && ink.global);
    assert_eq!(ink.paint.color(), Some(Color::cmyk(1.0, 0.5, 0.0, 0.2)));
    assert_eq!(lib.swatch("Clay").unwrap().paint.color(), Some(Color::lab(50.0, 20.0, -30.0)));
    assert!(lib.swatch("Sunset").is_none(), "a gradient is left out");
    let groups: Vec<(&str, usize)> = lib.groups.iter().map(|g| (g.name.as_str(), g.swatches.len())).collect();
    assert_eq!(groups, [("Grays", 9), ("Brand", 2)], "in document order");
    // Gray colors come back within float rounding.
    let grays = &doc(&s).swatch_groups.iter().find(|g| g.name == "Grays").unwrap().swatches;
    for (w, want) in lib.groups[0].swatches.iter().zip(grays) {
        let (Some(Color::Gray { k }), Some(Color::Gray { k: want_k })) = (w.paint.color(), want.paint.color()) else {
            panic!("{} isn't gray", w.name)
        };
        assert!(w.name == want.name && (k - want_k).abs() < 1e-4, "{}: {k} for {want_k}", w.name);
    }
    // Into the user library folder, and to a path ending in .ase.
    let dir = temp_dir("ase-save");
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let r = run(&mut s, "swatch.library.save", json!({"format": "ase", "user": true, "name": "Brand Kit"}));
    assert_eq!(r["library"], "user/Brand Kit.ase");
    assert!(std::fs::read(r["path"].as_str().unwrap()).unwrap().starts_with(b"ASEF"));
    assert!(cmd::swatchlib::library(&s, "user/Brand Kit.ase").is_some(), "the user folder lists it");
    let path = dir.join("out.ase").to_string_lossy().to_string();
    assert_eq!(run(&mut s, "swatch.library.save", json!({ "path": path }))["format"], "ase");
    assert!(std::fs::read(&path).unwrap().starts_with(b"ASEF"));
    assert_eq!(run(&mut s, "swatch.library.save", json!({ "path": dir.join("out") }))["format"], "vcswatches");
    let e = s.execute("swatch.library.save", &json!({"format": "aco"})).unwrap_err().to_string();
    assert!(e.contains("vcswatches, gpl, ase or css"), "{e}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_counts_the_swatches_the_file_holds() {
    let mut s = session();
    // A new document has 46 solid colors and 4 linear or radial gradients besides None. Mesh is a freeform gradient.
    run(&mut s, "swatch.new", json!({"name": "Mesh", "gradient": {"kind": "freeform"}}));
    let mut counts = vec![];
    for format in ["vcswatches", "gpl", "ase", "css"] {
        let r = run(&mut s, "swatch.library.save", json!({ "format": format }));
        // The libraries load back with that many swatches, and the CSS file has one property for each.
        let held = if format == "css" {
            r["data"].as_str().unwrap().lines().filter(|l| l.starts_with("  --")).count() as u64
        } else {
            let key = if r["data"].is_null() { "dataBase64" } else { "data" };
            let load = json!({key: r[key], "name": format!("Saved.{format}")});
            run(&mut s, "swatch.library.load", load)["count"].as_u64().unwrap()
        };
        counts.push((format, r["count"].as_u64().unwrap(), held));
    }
    assert_eq!(counts, [("vcswatches", 51, 51), ("gpl", 46, 46), ("ase", 46, 46), ("css", 50, 50)]);
}

/// The color at `percent` along the CSS gradient `value` (`…(90deg, #rrggbb 0%, …)`), mixed evenly
/// between the two stops around it, in levels of 0..255.
fn css_gradient_at(value: &str, percent: f32) -> [f32; 3] {
    let (_, stops) = value.split_once(", ").unwrap();
    let stops: Vec<(f32, [f32; 3])> = stops
        .trim_end_matches(')')
        .split(", ")
        .map(|stop| {
            let (hex, at) = stop.split_once(' ').unwrap();
            let level = |i: usize| f32::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
            (at.trim_end_matches('%').parse().unwrap(), [level(1), level(3), level(5)])
        })
        .collect();
    let next = stops.iter().position(|(at, _)| *at >= percent).unwrap().max(1);
    let ((from, a), (to, b)) = (stops[next - 1], stops[next]);
    let way = (percent - from) / (to - from);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * way)
}

/// The value of the custom property `name` in the CSS library `css`.
fn css_value<'a>(css: &'a str, name: &str) -> &'a str {
    let value = css.lines().find_map(|line| line.trim_start().strip_prefix(name)?.strip_prefix(": "));
    value.and_then(|v| v.split_once(';')).unwrap_or_else(|| panic!("no {name} in {css}")).0
}

/// Saved as CSS, a gradient swatch between two spot inks has the colors the canvas shows, the inks
/// printed over each other, on its own and in a color group, also when the inks are not saved.
#[test]
fn css_libraries_print_two_spot_inks_of_a_gradient_over_each_other() {
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": mode}));
        run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": "#ff0000", "spot": true}));
        run(&mut s, "swatch.new", json!({"name": "Blue Ink", "color": "#0000ff", "spot": true}));
        run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#123456"]}));
        let blend = json!({"stops": [{"offset": 0, "swatch": "Red Ink"}, {"offset": 1, "swatch": "Blue Ink"}]});
        run(&mut s, "swatch.new", json!({"name": "Blend", "gradient": blend}));
        // A color group of an opened file can hold a gradient.
        s.edit("Group", |d, _| {
            let grouped = vectorcraft_color::Swatch { name: "Grouped".into(), ..d.swatch("Blend").unwrap().clone() };
            d.swatch_groups.iter_mut().find(|g| g.name == "Brand").unwrap().swatches.push(grouped);
            Ok(())
        })
        .unwrap();
        let r = run(&mut s, "swatch.library.save", json!({"format": "css", "names": ["Blend", "Brand"]}));
        assert_eq!(r["warnings"], json!([]), "{mode}: every stop fits");
        let css = r["data"].as_str().unwrap();
        assert!(!css.contains("-ink:"), "{mode}: the inks are not saved: {css}");
        let value = css_value(css, "--blend");
        assert_eq!(css_value(css, "--grouped"), value, "{mode}");

        let d = doc(&s);
        let Paint::Gradient(g) = &d.swatch("Blend").unwrap().paint else { panic!("{mode}: a gradient") };
        let shown = vectorcraft_doc::inks::shown_gradient(d, &g.gradient).unwrap_or_else(|| panic!("{mode}: the inks mix"));
        for percent in [0.0, 25.0, 50.0, 75.0, 100.0] {
            let want = shown.sample_keep_model(percent / 100.0).0.to_rgb().map(|v| v * 255.0);
            let got = css_gradient_at(value, percent);
            let apart = [got[0] - want[0], got[1] - want[1], got[2] - want[2]].map(f32::abs).into_iter().fold(0.0, f32::max);
            assert!(apart < 3.0, "{mode} at {percent}%: {got:?} against {want:?}");
        }
        if mode == "rgb" {
            // Half of each ink lets through [1, 0.5, 0.5] and [0.5, 0.5, 1]; an even mix has no green.
            let middle = css_gradient_at(value, 50.0);
            assert!((middle[1] - 63.75).abs() < 3.0, "{middle:?}");
        }
    }
}

/// A gradient of so many spot inks side by side that their mixes would take more stops than a
/// gradient is written with keeps its own stops and as many of the added ones as fit.
#[test]
fn css_libraries_hold_a_long_spot_gradient_to_the_stop_limit() {
    use vectorcraft_color::gradient::{Gradient, GradientSpread, GradientStop, MAX_SPREAD_STOPS};
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": "#ff0000", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Blue Ink", "color": "#0000ff", "spot": true}));
    let inks = [("Red Ink", Color::rgb(1.0, 0.0, 0.0)), ("Blue Ink", Color::rgb(0.0, 0.0, 1.0))];
    let spans = 2048_u16;
    let stops = (0..=spans).map(|i| {
        let (name, color) = inks[usize::from(i % 2)];
        GradientStop { swatch: Some(name.into()), ..GradientStop::new(f32::from(i) / f32::from(spans), color) }
    });
    let gradient = Gradient::new(vectorcraft_color::GradientKind::Linear, stops.collect());
    let mixed = vectorcraft_doc::inks::shown_gradient(doc(&s), &gradient).unwrap().stops.len();
    assert!(mixed > MAX_SPREAD_STOPS, "{mixed} stops are over the limit");
    let css = |s: &mut Session, gradient: Gradient| {
        s.edit("Swatch", |d, _| {
            let paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(gradient)));
            d.swatches.retain(|w| w.name != "Long");
            d.swatches.push(vectorcraft_color::Swatch { name: "Long".into(), paint, global: false, spot: false });
            Ok(())
        })
        .unwrap();
        let r = run(s, "swatch.library.save", json!({"format": "css", "names": ["Long"]}));
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].as_str().unwrap().ends_with(": Long"), "the swatch is named once: {warnings:?}");
        css_value(r["data"].as_str().unwrap(), "--long").to_string()
    };
    let value = css(&mut s, gradient.clone());
    assert_eq!(value.matches('%').count(), MAX_SPREAD_STOPS);
    for i in [0, 1, spans / 2, spans - 1, spans] {
        let percent = 100.0 * f32::from(i) / f32::from(spans);
        let want = inks[usize::from(i % 2)].1.to_rgb().map(|v| v * 255.0);
        assert_eq!(css_gradient_at(&value, percent), want, "the gradient's own stop at {percent}%");
    }

    // Black and white mix half and half nine tenths of the way between their stops.
    let mut moved = gradient.clone();
    for (i, color) in [(0, Color::BLACK), (1, Color::rgb(1.0, 1.0, 1.0))] {
        moved.stops[i] = GradientStop { midpoint: if i == 0 { 0.9 } else { 0.5 }, ..GradientStop::new(moved.stops[i].offset, color) };
    }
    for (spread, repeats) in [(GradientSpread::Pad, 1_u16), (GradientSpread::Repeat, 2)] {
        let value = css(&mut s, Gradient { spread, repeats: u32::from(repeats), ..moved.clone() });
        assert_eq!(value.matches('%').count(), MAX_SPREAD_STOPS, "{spread:?}");
        for run in 0..repeats {
            let percent = (100.0 * f32::from(run) + 90.0 / f32::from(spans)) / f32::from(repeats);
            let middle = css_gradient_at(&value, percent);
            assert!(middle.iter().all(|v| (v - 127.5).abs() < 5.0), "{spread:?} at {percent}%: {middle:?}");
        }
    }

    // Leave a span that needs opacity stops after the spot mixes have filled the budget.
    let mut translucent = gradient.clone();
    for stop in &mut translucent.stops {
        stop.offset *= 0.5;
    }
    translucent.stops.push(GradientStop { opacity: 0.1, ..GradientStop::new(1.0, Color::BLACK) });
    assert_eq!(css(&mut s, translucent).matches('%').count(), MAX_SPREAD_STOPS);

    let mut fades = gradient.without_links();
    // A gradient with more stops of its own than the limit gets no more than those.
    let own = MAX_SPREAD_STOPS + 1;
    let mut longer = gradient;
    let last = (own - 1) as f32;
    longer.stops = (0..own).map(|i| GradientStop { offset: i as f32 / last, ..longer.stops[i % 2].clone() }).collect();
    assert_eq!(css(&mut s, longer).matches('%').count(), own);

    for stop in fades.stops.iter_mut().skip(1).step_by(2) {
        stop.opacity = 0.0;
    }
    s.edit("Swatches", |d, _| {
        let paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(fades)));
        let fade = vectorcraft_color::Swatch { name: "Fade".into(), paint, global: false, spot: false };
        let at = d.swatches.iter().position(|w| w.name == "Long").unwrap();
        d.swatches.insert(at, fade.clone());
        let grouped = vectorcraft_color::Swatch { name: "Long".into(), ..fade };
        d.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Kit".into(), swatches: vec![grouped] });
        Ok(())
    })
    .unwrap();
    let r = run(&mut s, "swatch.library.save", json!({"format": "css", "names": ["Fade", "Long"]}));
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].as_str().unwrap().ends_with(": Fade, Long, Long"), "{warnings:?}");
}

#[test]
fn loaded_libraries_copy_into_the_user_folder_without_replacing_files() {
    use vectorcraft_testkit::ase::{Block, ase, sample};
    let dir = temp_dir("copy");
    let (user, elsewhere) = (dir.join("user"), dir.join("elsewhere"));
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let source = elsewhere.join("Brand.ase");
    std::fs::write(&source, sample()).unwrap();
    let source = source.to_string_lossy().to_string();
    // Another library whose file name differs only in case.
    let other = ase(&[Block::Color("Only", b"RGB ", &[1.0, 0.0, 0.0], 2)]);
    std::fs::write(user.join("brand.ase"), &other).unwrap();
    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(user.to_string_lossy().to_string()));
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": source }))["library"].clone();
    assert_eq!(loaded, format!("loaded/{source}"));
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    // A swatch exchange library is named after its file.
    assert_eq!(
        (r["library"].as_str(), r["name"].as_str(), r["count"].as_u64(), r["copied"].as_bool()),
        (Some("user/Brand 2.ase"), Some("Brand 2"), Some(4), Some(true))
    );
    assert_eq!(r["path"], user.join("Brand 2.ase").to_string_lossy().to_string());
    assert_eq!(std::fs::read(user.join("Brand 2.ase")).unwrap(), sample(), "the file as it is");
    assert_eq!(std::fs::read(user.join("brand.ase")).unwrap(), other, "never replaced");
    let listed = |s: &mut Session| -> Vec<String> {
        let list = run(s, "swatch.library.list", json!({}));
        let libs = list["libraries"].as_array().unwrap().iter().filter(|l| matches!(l["category"].as_str(), Some("user" | "loaded")));
        libs.map(|l| l["id"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(listed(&mut s), ["user/Brand 2.ase", "user/brand.ase"], "listed as User Defined only");
    // The loaded id finds the copy, so choices made with it (Limit to Library) keep their colors.
    let found = cmd::swatchlib::library(&s, loaded.as_str().unwrap()).map(|(info, _)| info.id);
    assert_eq!(found.as_deref(), Some("user/Brand 2.ase"));
    assert!(cmd::swatchlib::limit_palette(&s, loaded.as_str().unwrap()).is_some());
    // The same file again opens the copy, which is listed once; copying it writes nothing.
    let again = run(&mut s, "swatch.library.load", json!({ "path": source }))["library"].clone();
    assert_eq!(again, "user/Brand 2.ase");
    assert_eq!(listed(&mut s), ["user/Brand 2.ase", "user/brand.ase"]);
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": again }));
    assert_eq!((r["library"].as_str(), r["copied"].as_bool()), (Some("user/Brand 2.ase"), Some(false)));
    assert_eq!(std::fs::read_dir(&user).unwrap().count(), 2);
    // A document's swatches and a library loaded from data are written as .vcswatches.
    run(&mut s, "swatch.new", json!({"name": "Signal", "color": "#ff3300"}));
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let poster = elsewhere.join("Poster.vectorcraft");
    std::fs::write(&poster, vectorcraft_format::base64_decode(&b64).unwrap()).unwrap();
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": poster.to_string_lossy() }))["library"].clone();
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    assert_eq!((r["library"].as_str(), r["copied"].as_bool()), (Some("user/Poster.vcswatches"), Some(true)));
    assert!(cmd::swatchlib::library(&s, "user/Poster.vcswatches").unwrap().1.swatch("Signal").is_some());
    // Copied again, the document's swatches are written as the same bytes: the copy there is used.
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": poster.to_string_lossy() }))["library"].clone();
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    assert_eq!((r["library"].as_str(), r["copied"].as_bool()), (Some("user/Poster.vcswatches"), Some(false)));
    let kit = vectorcraft_format::base64_encode(&sample());
    let loaded = run(&mut s, "swatch.library.load", json!({"dataBase64": kit, "name": "Kit.ase"}))["library"].clone();
    assert_eq!(run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }))["library"], "user/Kit.vcswatches");
    // A library without a name is copied as Library.
    let loaded = run(&mut s, "swatch.library.load", json!({"data": "GIMP Palette\nName:\n0 0 0 Black\n"}))["library"].clone();
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    assert_eq!((r["library"].as_str(), r["name"].as_str(), r["copied"].as_bool()), (Some("user/Library.vcswatches"), Some("Library"), Some(true)));
    // When the source no longer reads as a library, the copy fails and no new file is left in the folder.
    let junk = elsewhere.join("Junk.ase");
    std::fs::write(&junk, ase(&[Block::Color("Junk", b"RGB ", &[0.0, 1.0, 0.0], 2)])).unwrap();
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": junk.to_string_lossy() }))["library"].clone();
    std::fs::write(&junk, b"not a library").unwrap();
    let files = std::fs::read_dir(&user).unwrap().count();
    let e = s.execute("swatch.library.copyToUser", &json!({ "library": loaded })).unwrap_err().to_string();
    assert!(e.contains("the copy `user/Junk.ase` can't be read as a library"), "{e}");
    assert_eq!(std::fs::read_dir(&user).unwrap().count(), files);
    // A User Defined library comes back as it is; a built-in one is an error.
    let r = run(&mut s, "swatch.library.copyToUser", json!({"library": "user/brand.ase"}));
    assert_eq!((r["library"].as_str(), r["copied"].as_bool()), (Some("user/brand.ase"), Some(false)));
    assert!(s.execute("swatch.library.copyToUser", &json!({"library": "pastels"})).unwrap_err().to_string().contains("built in"));
    assert!(s.execute("swatch.library.copyToUser", &json!({})).is_err());
    // Without a user library folder (the web, headless sessions) there is nowhere to copy to, and
    // the command is off.
    let mut headless = session();
    let info = find_command("swatch.library.copyToUser").unwrap().info(&headless);
    assert!(!info.enabled && info.disabled_reason.as_deref() == Some("no user library folder here"), "{info:?}");
    assert!(find_command("swatch.library.copyToUser").unwrap().info(&s).enabled);
    let loaded = run(&mut headless, "swatch.library.load", json!({"dataBase64": kit, "name": "Kit.ase"}))["library"].clone();
    let e = headless.execute("swatch.library.copyToUser", &json!({ "library": loaded })).unwrap_err().to_string();
    assert!(e.contains("no user library folder"), "{e}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A color book opened from a host temporary path (macOS sandbox copies) is stored under its title
/// when copied into the user library folder (#2996).
#[test]
fn copying_a_color_book_from_a_temporary_path_uses_its_title() {
    fn acb_str(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        out.extend((units.len() as u32).to_be_bytes());
        units.iter().for_each(|u| out.extend(u.to_be_bytes()));
    }
    let mut bytes = b"8BCB".to_vec();
    bytes.extend(1u16.to_be_bytes());
    bytes.extend(3000u16.to_be_bytes());
    for s in ["$$$/colorbook/Test/title=Test Book^R", "TEST ", " C", "a book"] {
        acb_str(&mut bytes, s);
    }
    bytes.extend(1u16.to_be_bytes());
    bytes.extend(7u16.to_be_bytes());
    bytes.extend(0u16.to_be_bytes());
    bytes.extend(0u16.to_be_bytes());
    acb_str(&mut bytes, "185");
    bytes.extend(b"TST001");
    bytes.extend([228, 0, 43]);
    bytes.extend(b"spflspot");

    let dir = temp_dir("acb-temp");
    let user = dir.join("user");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let source = elsewhere.join("tmp1F2C.tmp.acb");
    std::fs::write(&source, &bytes).unwrap();
    let source = source.to_string_lossy().to_string();

    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(user.to_string_lossy().to_string()));
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": source }))["library"].clone();
    assert_eq!(run(&mut s, "swatch.library.get", json!({ "library": loaded }))["name"], "Test Book®");
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    assert_eq!((r["library"].as_str(), r["name"].as_str(), r["copied"].as_bool()), (Some("user/Test Book®.acb"), Some("Test Book®"), Some(true)));
    assert_eq!(r["path"], user.join("Test Book®.acb").to_string_lossy().to_string());
    assert_eq!(std::fs::read(user.join("Test Book®.acb")).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(dir);
}

/// Color books in the user library folder and opened by path show the file name as the tab title
/// (#3395), not only the title stored inside the book.
#[test]
fn color_book_tab_titles_use_the_file_name() {
    fn acb_bytes(title: &str) -> Vec<u8> {
        fn acb_str(out: &mut Vec<u8>, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            out.extend((units.len() as u32).to_be_bytes());
            units.iter().for_each(|u| out.extend(u.to_be_bytes()));
        }
        let mut bytes = b"8BCB".to_vec();
        bytes.extend(1u16.to_be_bytes());
        bytes.extend(3000u16.to_be_bytes());
        for s in [title, "PANTONE ", " C", ""] {
            acb_str(&mut bytes, s);
        }
        bytes.extend(1u16.to_be_bytes());
        bytes.extend(7u16.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        acb_str(&mut bytes, "185");
        bytes.extend(b"TST001");
        bytes.extend([228, 0, 43]);
        bytes.extend(b"spflspot");
        bytes
    }
    let dir = temp_dir("acb-name");
    let user = dir.join("user");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let on_disk = user.join("PANTONE Solid Coated.acb");
    std::fs::write(&on_disk, acb_bytes("Internal Book Title")).unwrap();
    let named = elsewhere.join("Brand Colors.acb");
    std::fs::write(&named, acb_bytes("Another Internal Title")).unwrap();

    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(user.to_string_lossy().to_string()));
    assert_eq!(run(&mut s, "swatch.library.get", json!({ "library": "user/PANTONE Solid Coated.acb" }))["name"], "PANTONE Solid Coated");
    let loaded = run(&mut s, "swatch.library.load", json!({ "path": named.to_string_lossy() }))["library"].clone();
    assert_eq!(run(&mut s, "swatch.library.get", json!({ "library": loaded }))["name"], "Brand Colors");
    let r = run(&mut s, "swatch.library.copyToUser", json!({ "library": loaded }));
    assert_eq!((r["library"].as_str(), r["name"].as_str(), r["copied"].as_bool()), (Some("user/Brand Colors.acb"), Some("Brand Colors"), Some(true)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_library_group_stays_one_group_when_a_swatch_has_its_name() {
    use vectorcraft_testkit::ase::{Block, ase};
    let mut s = session();
    assert!(doc(&s).swatch("Blue").is_some(), "a new document has a swatch named Blue");
    let bytes = ase(&[
        Block::GroupStart("Blue"),
        Block::Color("Deep", b"RGB ", &[0.0, 0.0, 0.4], 2),
        Block::Color("Pale", b"RGB ", &[0.6, 0.7, 1.0], 2),
        Block::GroupEnd,
        Block::GroupStart("Blue 2"),
        Block::Color("Frost", b"RGB ", &[0.9, 0.95, 1.0], 2),
        Block::GroupEnd,
    ]);
    let r = run(&mut s, "swatch.library.load", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Blues.ase"}));
    run(&mut s, "swatch.library.add", json!({"library": r["library"]}));
    let groups: Vec<(&str, Vec<&str>)> =
        doc(&s).swatch_groups.iter().map(|g| (g.name.as_str(), g.swatches.iter().map(|w| w.name.as_str()).collect())).collect();
    assert!(groups.contains(&("Blue 2", vec!["Deep", "Pale"])), "{groups:?}");
    assert!(groups.contains(&("Blue 2 2", vec!["Frost"])), "the library's own Blue 2 stays apart: {groups:?}");
}

#[test]
fn text_libraries_sent_as_bytes_load_when_they_are_not_valid_utf8() {
    let mut s = session();
    let latin1 = vectorcraft_format::base64_encode(b"GIMP Palette\n237 28 36 Rouge fonc\xe9\n");
    let r = run(&mut s, "swatch.library.load", json!({"dataBase64": latin1, "name": "Rouge.gpl"}));
    assert_eq!(r["count"], 1);
}

#[test]
fn gradient_libraries_are_listed_and_gradient_swatches_rename_and_take_new_gradients() {
    let mut s = session();
    let list = run(&mut s, "swatch.library.list", json!({}));
    let grads: Vec<&Value> = list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "gradients").collect();
    assert!(grads.len() >= 5 && grads.iter().any(|l| l["id"] == "sky-gradients"));
    run(&mut s, "swatch.library.add", json!({"library": "sky-gradients", "names": ["Dawn"]}));
    // Rename keeps the gradient.
    let before = doc(&s).swatch("Dawn").unwrap().paint.clone();
    run(&mut s, "swatch.edit", json!({"name": "Dawn", "newName": "Early"}));
    assert_eq!(doc(&s).swatch("Early").unwrap().paint, before);
    // An edited gradient replaces it, unplaced and unlinked; one undo step.
    let undo = undo_len(&s);
    let g =
        json!({"gradient": {"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}], "swatch": "Early"}});
    run(&mut s, "swatch.edit", json!({"name": "Early", "paint": g}));
    let Paint::Gradient(gp) = &doc(&s).swatch("Early").unwrap().paint else { panic!("a gradient") };
    assert_eq!((gp.gradient.kind, gp.gradient.stops.len(), gp.swatch.clone(), gp.geom), (vectorcraft_color::GradientKind::Radial, 2, None, None));
    assert_eq!(undo_len(&s), undo + 1);
    // Kinds don't mix; a colour replaces a colour.
    assert!(s.execute("swatch.edit", &json!({"name": "Early", "paint": {"color": "#00ff00"}})).is_err());
    run(&mut s, "swatch.edit", json!({"name": "Red", "paint": {"color": "#00ff00"}}));
    assert_eq!(doc(&s).swatch("Red").unwrap().paint.color().map(|c| c.to_hex()), Some("#00ff00".into()));
}

/// A radial gradient from red to blue, with `extra` keys.
fn radial_gradient(extra: Value) -> Value {
    let mut g = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    if let (Some(g), Some(extra)) = (g.as_object_mut(), extra.as_object()) {
        g.extend(extra.clone());
    }
    g
}

/// The gradient swatch `name` keeps an aspect of 50%, holds no swatch link, and applies with that
/// aspect, fitted to the object it is applied to.
fn assert_swatch_applies_with_half_aspect(s: &mut Session, name: &str) {
    let Paint::Gradient(sw) = &doc(s).swatch(name).unwrap().paint else { panic!("{name}: a gradient swatch") };
    assert!(sw.geom.is_some_and(|g| (g.aspect - 0.5).abs() < 1e-9), "{name} keeps the aspect: {:?}", sw.geom);
    assert_eq!(sw.swatch, None, "{name} holds no link to the swatch its gradient came from");
    let r = run(s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 100, "height": 60}));
    let id = r["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"ids": [id], "swatch": name}));
    let fill = doc(s).node(vectorcraft_doc::NodeId(id)).unwrap().appearance.fill_paint();
    let Paint::Gradient(g) = fill else { panic!("{name}: a gradient fill") };
    let geom = g.geom.unwrap();
    assert!(
        geom.start.distance(craft_geom::Point::new(150.0, 30.0)) < 1e-9 && (geom.aspect - 0.5).abs() < 1e-9,
        "{name} fits the object with its aspect: {geom:?}"
    );
}

/// An edited gradient with a vector and an aspect that replaces a gradient swatch keeps its aspect,
/// as a new swatch made from it does.
#[test]
fn a_gradient_swatch_takes_an_edited_gradient_with_its_aspect() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Edited", "gradient": radial_gradient(json!({}))}));
    let placed = radial_gradient(json!({"start": [25, 25], "end": [50, 25], "aspect": 50}));
    run(&mut s, "swatch.edit", json!({"name": "Edited", "paint": {"gradient": placed}}));
    assert_swatch_applies_with_half_aspect(&mut s, "Edited");
}

/// A gradient swatch Alt-dropped on another gradient swatch gives it its gradient with its aspect.
#[test]
fn a_gradient_swatch_takes_a_dropped_swatch_with_its_aspect() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Dropped", "gradient": radial_gradient(json!({}))}));
    let placed = radial_gradient(json!({"start": [25, 25], "end": [50, 25], "aspect": 50}));
    run(&mut s, "swatch.new", json!({"name": "Oval", "gradient": placed}));
    run(&mut s, "swatch.edit", json!({"name": "Dropped", "paint": {"swatch": "Oval"}}));
    assert_swatch_applies_with_half_aspect(&mut s, "Dropped");
}

/// A gradient given an aspect but no vector keeps the aspect in a new swatch and in a replacement,
/// as `paint.setFill` keeps it on the object.
#[test]
fn a_gradient_without_a_vector_keeps_its_aspect_in_a_swatch() {
    let mut s = session();
    let oval = radial_gradient(json!({"aspect": 50}));
    run(&mut s, "swatch.new", json!({"name": "New", "gradient": oval}));
    assert_swatch_applies_with_half_aspect(&mut s, "New");
    run(&mut s, "swatch.new", json!({"name": "Edited", "gradient": radial_gradient(json!({}))}));
    run(&mut s, "swatch.edit", json!({"name": "Edited", "paint": {"gradient": oval}}));
    assert_swatch_applies_with_half_aspect(&mut s, "Edited");
    // Without an aspect the swatch stays unplaced.
    run(&mut s, "swatch.new", json!({"name": "Round", "gradient": radial_gradient(json!({}))}));
    let Paint::Gradient(round) = &doc(&s).swatch("Round").unwrap().paint else { panic!("a gradient swatch") };
    assert_eq!(round.geom, None);
}

/// A pattern that replaces a pattern swatch is stored untransformed, as a new swatch stores it, so
/// art the swatch is applied to keeps its own tile placement.
#[test]
fn a_pattern_swatch_takes_a_new_pattern_untransformed() {
    let mut s = session();
    for (name, color) in [("Dots", "#ff0000"), ("Bars", "#0000ff")] {
        let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
        run(&mut s, "paint.setFill", json!({"ids": [r["id"]], "color": color}));
        run(&mut s, "select.set", json!({"ids": [r["id"]]}));
        run(&mut s, "object.pattern.make", json!({"name": name, "width": 20, "height": 20}));
        run(&mut s, "object.pattern.done", json!({}));
    }
    // A pattern swatch holding a tile transform, as documents saved by older versions can.
    let moved = craft_geom::Affine::new([2.0, 0.0, 0.0, 2.0, 15.0, 10.0]);
    let st = s.doc_mut().unwrap();
    let Some(Paint::Pattern { xf, .. }) = std::sync::Arc::make_mut(&mut st.doc).swatch_mut("Bars").map(|w| &mut w.paint) else {
        panic!("the Bars pattern swatch")
    };
    *xf = moved;
    run(&mut s, "swatch.edit", json!({"name": "Dots", "paint": {"swatch": "Bars"}}));
    assert_eq!(doc(&s).swatch("Dots").unwrap().paint, vectorcraft_doc::pattern::pattern_paint("Bars"));
}

/// A pattern swatch takes a pattern given by name, as an Alt-drop of a pattern fill sends it, and
/// an unknown pattern is an error that leaves the swatch as it was.
#[test]
fn a_pattern_swatch_takes_a_pattern_by_name() {
    let mut s = session();
    for (name, color) in [("Dots", "#ff0000"), ("Bars", "#0000ff")] {
        let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
        run(&mut s, "paint.setFill", json!({"ids": [r["id"]], "color": color}));
        run(&mut s, "select.set", json!({"ids": [r["id"]]}));
        run(&mut s, "object.pattern.make", json!({"name": name, "width": 20, "height": 20}));
        run(&mut s, "object.pattern.done", json!({}));
    }
    run(&mut s, "swatch.edit", json!({"name": "Dots", "paint": {"pattern": "Bars"}}));
    assert_eq!(doc(&s).swatch("Dots").unwrap().paint, vectorcraft_doc::pattern::pattern_paint("Bars"));
    let before = doc(&s).swatch("Dots").unwrap().paint.clone();
    for (pattern, message) in [(json!("Nope"), "no pattern `Nope`"), (json!(5), "`pattern` must be a string")] {
        let e = s.execute("swatch.edit", &json!({"name": "Dots", "paint": {"pattern": pattern, "swatch": "Dots"}})).unwrap_err().to_string();
        assert!(e.contains(message), "{pattern}: {e}");
    }
    assert_eq!(doc(&s).swatch("Dots").unwrap().paint, before);
}

/// A pattern has no tints: `swatch.new` and `swatch.edit` refuse a `tint` with a `pattern`, also
/// when a `swatch` is named beside them, and leave the document and the undo history as they were.
#[test]
fn a_tint_of_a_pattern_given_by_name_is_refused() {
    let mut s = session();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(&mut s, "select.set", json!({"ids": [r["id"]]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let before = (doc(&s).clone(), undo_len(&s));
    for paint in [json!({"pattern": "Dots", "tint": 40}), json!({"pattern": "Dots", "swatch": "Dots", "tint": 40})] {
        for (cmd, p) in
            [("swatch.new", paint.clone()), ("swatch.new", json!({ "paint": paint })), ("swatch.edit", json!({"name": "Dots", "paint": paint}))]
        {
            let e = s.execute(cmd, &p).expect_err(&format!("{cmd} {p}")).to_string();
            assert!(e.contains("`tint` needs"), "{cmd} {p}: {e}");
            assert_eq!((doc(&s).clone(), undo_len(&s)), before, "{cmd} {p}");
        }
    }
}

/// `swatch.new` saves the color, tint, gradient or pattern that its `paint` gives, as it saves the
/// same one given directly, and not the current fill.
#[test]
fn a_new_swatch_saves_its_paint_param() {
    let mut s = session();
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(&mut s, "select.set", json!({"ids": [r["id"]]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#336699", "spot": true}));
    run(&mut s, "paint.setFill", json!({"color": "#123456"}));
    let fill = s.paint.fill.clone();
    for paint in [
        json!({"color": "#ff0000"}),
        json!({"swatch": "Ink"}),
        json!({"swatch": "Ink", "tint": 40}),
        json!({"gradient": radial_gradient(json!({"aspect": 50}))}),
        json!({"pattern": "Dots"}),
    ] {
        let undo = undo_len(&s);
        let nested = run(&mut s, "swatch.new", json!({ "paint": paint }))["name"].as_str().unwrap().to_string();
        assert_eq!(undo_len(&s), undo + 1, "{paint}");
        let direct = run(&mut s, "swatch.new", paint.clone())["name"].as_str().unwrap().to_string();
        let saved = doc(&s).swatch(&nested).unwrap().paint.clone();
        assert_ne!(saved, fill, "{paint}");
        assert_eq!(saved, doc(&s).swatch(&direct).unwrap().paint, "{paint}");
    }
    run(&mut s, "swatch.new", json!({"name": "Half", "paint": {"gradient": radial_gradient(json!({"aspect": 50}))}}));
    assert_swatch_applies_with_half_aspect(&mut s, "Half");
    run(&mut s, "swatch.new", json!({"name": "Plate", "spot": true, "group": "Brights", "paint": {"color": "#ff0000"}}));
    let group = doc(&s).swatch_groups.iter().find(|g| g.name == "Brights").unwrap();
    assert!(group.swatches.iter().any(|w| w.name == "Plate" && w.spot && w.global), "the other params apply to the paint");
}

/// A `paint` that gives no paint, one next to another paint param, and a `pattern` or `colors` of
/// the wrong type are errors that leave the document and its undo history as they were.
#[test]
fn a_new_swatch_refuses_a_paint_it_cannot_save() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#336699", "spot": true}));
    let before = (doc(&s).clone(), undo_len(&s));
    let red = json!({"color": "#ff0000"});
    for (p, message) in [
        (json!({"paint": {}}), "`paint` must give"),
        (json!({"paint": "#ff0000"}), "`paint` must give"),
        (json!({"paint": {"tint": 40}}), "`paint` must give"),
        (json!({"paint": {"none": true}}), "a swatch needs a colour"),
        (json!({"paint": {"color": "nope"}}), "bad color"),
        (json!({"paint": {"color": "#ff0000", "tint": 40}}), "`tint` needs"),
        (json!({"paint": {"color": "#ff0000", "tint": 40, "swatch": null}}), "`tint` needs"),
        (json!({"paint": {"color": "#ff0000", "tint": 40, "swatch": 5}}), "`swatch` must be a string"),
        (json!({"paint": {"pattern": "Nope", "swatch": 5}}), "`swatch` must be a string"),
        (json!({"paint": {"swatch": "Red", "tint": 40}}), "process colour"),
        (json!({"paint": {"pattern": "Nope"}}), "no pattern `Nope`"),
        (json!({"paint": {"pattern": 5}}), "`pattern` must be a string"),
        (json!({"paint": {"color": "#ff0000", "keepModel": "yes"}}), "`keepModel` must be true or false"),
        (json!({"paint": red, "color": "#00ff00"}), "`paint` or `color`"),
        (json!({"paint": red, "colors": ["#00ff00"]}), "`paint` or `colors`"),
        (json!({"paint": red, "swatch": "Ink"}), "`paint` or `swatch`"),
        (json!({"paint": red, "tint": 40}), "`paint` or `tint`"),
        (json!({"paint": red, "gradient": radial_gradient(json!({}))}), "`paint` or `gradient`"),
        (json!({"paint": red, "pattern": "Nope"}), "`paint` or `pattern`"),
        (json!({"paint": red, "none": true}), "`paint` or `none`"),
        (json!({"paint": {"pattern": "Nope", "none": "true"}}), "`none` must be true or false"),
        (json!({"paint": {"pattern": "Nope", "tint": "40"}}), "`tint` must be a number"),
        (json!({"pattern": 5}), "`pattern` must be a string"),
        (json!({"colors": "#ff0000"}), "`colors` must be a list"),
    ] {
        let e = s.execute("swatch.new", &p).expect_err(&p.to_string()).to_string();
        assert!(e.contains(message), "{p}: {e}");
        assert_eq!((doc(&s).clone(), undo_len(&s)), before, "{p}");
    }
    run(&mut s, "paint.setFill", json!({"none": true}));
    let before = (doc(&s).clone(), undo_len(&s));
    let e = s.execute("swatch.new", &json!({"name": "Empty"})).unwrap_err().to_string();
    assert!(e.contains("a swatch needs a colour"), "a current fill of None: {e}");
    assert_eq!((doc(&s).clone(), undo_len(&s)), before);
}

/// `swatch.edit` refuses a `paint` next to another param that names a paint, and a `tint` in a
/// `paint` that names no swatch, as `swatch.new` does, and leaves the swatch and the undo history
/// as they were. A null param and a `none` of false name no paint.
#[test]
fn a_swatch_edit_refuses_a_paint_it_would_use_in_part() {
    let mut s = session();
    let before = (doc(&s).clone(), undo_len(&s));
    let blue = json!({"color": "#0000ff"});
    for (p, message) in [
        (json!({"paint": blue, "color": "#00ff00"}), "give `paint` or `color`, not both"),
        (json!({"paint": blue, "colors": ["#00ff00"]}), "give `paint` or `colors`, not both"),
        (json!({"paint": blue, "swatch": "Teal"}), "give `paint` or `swatch`, not both"),
        (json!({"paint": blue, "tint": 40}), "give `paint` or `tint`, not both"),
        (json!({"paint": blue, "gradient": radial_gradient(json!({}))}), "give `paint` or `gradient`, not both"),
        (json!({"paint": blue, "pattern": "Nope"}), "give `paint` or `pattern`, not both"),
        (json!({"paint": blue, "none": true}), "give `paint` or `none`, not both"),
        (json!({"paint": {"color": "#0000ff", "tint": 40}}), "`tint` needs"),
        (json!({"paint": {"color": "#0000ff", "tint": 40, "swatch": null}}), "`tint` needs"),
        (json!({"paint": {"color": "#0000ff", "tint": 40, "swatch": 5}}), "`swatch` must be a string"),
    ] {
        let mut p = p;
        p["name"] = json!("Red");
        let e = s.execute("swatch.edit", &p).expect_err(&p.to_string()).to_string();
        assert!(e.contains(message), "{p}: {e}");
        assert_eq!((doc(&s).clone(), undo_len(&s)), before, "{p}");
    }
    // test-lint: allow unlisted-param another paint that is null or false is not one given beside `paint`
    run(&mut s, "swatch.edit", json!({"name": "Red", "paint": blue, "color": null, "swatch": null, "none": false}));
    assert_eq!(doc(&s).swatch("Red").unwrap().paint, Paint::solid(Color::from_hex("#0000ff").unwrap()));
}

/// A gradient that replaces a gradient swatch in a CMYK document keeps its RGB stops with the
/// command's `keepModel`, and converts them without it.
#[test]
fn a_gradient_paint_param_keeps_its_stop_models_with_keep_model() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    for keep in [true, false] {
        let p = json!({"paint": {"gradient": radial_gradient(json!({}))}, "keepModel": keep});
        let new = run(&mut s, "swatch.new", p.clone())["name"].as_str().unwrap().to_string();
        let edited = run(&mut s, "swatch.new", json!({"gradient": {"kind": "linear"}}))["name"].as_str().unwrap().to_string();
        let mut q = p;
        q["name"] = json!(edited);
        run(&mut s, "swatch.edit", q);
        for swatch in [&new, &edited] {
            let Paint::Gradient(g) = &doc(&s).swatch(swatch).unwrap().paint else { panic!("{swatch}: a gradient swatch") };
            assert_eq!(matches!(g.gradient.stops[0].color, Color::Rgb { .. }), keep, "{swatch}");
        }
    }
}

/// In a CMYK document an RGB color in the `paint` of `swatch.new` and `swatch.edit` becomes CMYK
/// unless `keepModel` is true. The `keepModel` in `paint` goes before the command's own, and a
/// `mode` converts the color as given.
#[test]
fn a_paint_param_keeps_its_color_model_with_keep_model() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let red = Color::from_hex("#ff0000").unwrap();
    for (extra, own, kept) in [
        (json!({}), None, false),
        (json!({"keepModel": true}), None, true),
        (json!({}), Some(true), true),
        (json!({"keepModel": true}), Some(false), false),
        (json!({"mode": "rgb"}), None, true),
    ] {
        let mut paint = json!({"color": "#ff0000"});
        if let Some(own) = own {
            paint["keepModel"] = json!(own);
        }
        let mut p = extra.clone();
        p["paint"] = paint;
        let name = run(&mut s, "swatch.new", p.clone())["name"].as_str().unwrap().to_string();
        let edited = run(&mut s, "swatch.new", json!({"color": {"gray": 40}}))["name"].as_str().unwrap().to_string();
        let mut q = p.clone();
        q["name"] = json!(edited);
        run(&mut s, "swatch.edit", q);
        for swatch in [&name, &edited] {
            let color = doc(&s).swatch(swatch).unwrap().paint.color().unwrap();
            if kept {
                assert_eq!(color, red, "{swatch} {p}");
            } else {
                assert!(matches!(color, Color::Cmyk { .. }), "{swatch} {p}: {color:?}");
            }
        }
    }
}

/// In a CMYK document `swatch.edit` keeps the RGB model of a swatch given its own color again, in
/// `paint` as in `color`, also with `keepModel` false. Another RGB color becomes CMYK.
#[test]
fn a_swatch_given_its_own_color_in_a_paint_keeps_its_model() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "keepModel": true, "global": true}));
    let red = Color::from_hex("#ff0000").unwrap();
    for p in [
        json!({"color": "#ff0000"}),
        json!({"paint": {"color": "#ff0000"}}),
        json!({"paint": {"color": "#ff0000", "keepModel": false}}),
        json!({"paint": {"color": "#ff0000", "swatch": null}}),
    ] {
        let mut q = p.clone();
        q["name"] = json!("Ink");
        run(&mut s, "swatch.edit", q);
        assert_eq!(doc(&s).swatch("Ink").unwrap().paint.color(), Some(red), "{p}");
    }
    run(&mut s, "swatch.edit", json!({"name": "Ink", "paint": {"color": "#00ff00"}}));
    assert!(matches!(doc(&s).swatch("Ink").unwrap().paint.color(), Some(Color::Cmyk { .. })), "another color");
}

#[test]
fn organic_fades_add_with_their_method_midpoints_and_opacities_in_rgb_and_cmyk() {
    let lib = vectorcraft_color::libraries::builtin_library("organic-fades").unwrap();
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": mode}));
        let list = run(&mut s, "swatch.library.list", json!({}));
        let row = list["libraries"].as_array().unwrap().iter().find(|l| l["id"] == "organic-fades").unwrap().clone();
        assert_eq!(
            (row["name"].as_str(), row["category"].as_str(), row["count"].as_u64()),
            (Some("Organic Fades"), Some("gradients"), Some(lib.len() as u64))
        );
        let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        let r = run(&mut s, "swatch.library.add", json!({"library": "organic-fades", "names": ["Petal", "Dew"], "apply": "fill"}));
        assert_eq!((r["added"].clone(), r["applied"].clone()), (json!(["Petal", "Dew"]), json!("Petal")), "{mode}");
        for name in ["Petal", "Dew"] {
            // The swatch comes as the library has it: stops (colors as given, opacities, midpoints) and method.
            let Paint::Gradient(added) = &doc(&s).swatch(name).unwrap().paint else { panic!("{name} is a gradient") };
            let Paint::Gradient(want) = &lib.swatch(name).unwrap().paint else { panic!("{name} is a gradient") };
            assert_eq!(added.gradient, want.gradient, "{mode} {name}");
            assert_eq!(added.gradient.method, vectorcraft_color::GradientMethod::Perceptual);
            assert!(added.gradient.stops.iter().all(|st| matches!(st.color, Color::Rgb { .. })), "{mode} {name}: the stops stay RGB");
            assert!(added.gradient.stops.iter().any(|st| st.opacity < 1.0 && (st.midpoint - 0.5).abs() > 0.02), "{mode} {name}");
        }
        // The fill takes the fade's method, opacities and midpoints.
        let fill = doc(&s).node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().appearance.fill_paint();
        let (Paint::Gradient(fill), Paint::Gradient(want)) = (fill, &lib.swatch("Petal").unwrap().paint) else { panic!("a gradient fill") };
        assert_eq!(fill.gradient.method, want.gradient.method, "{mode}");
        let shape = |g: &vectorcraft_color::Gradient| g.stops.iter().map(|st| (st.offset, st.opacity, st.midpoint)).collect::<Vec<_>>();
        assert_eq!(shape(&fill.gradient), shape(&want.gradient), "{mode}");
    }
}

#[test]
fn holographic_glows_add_whole_in_rgb_and_cmyk_as_one_undo_step() {
    let lib = vectorcraft_color::libraries::builtin_library("holographic").unwrap();
    let Paint::Gradient(want) = &lib.swatch("Mint Halo").unwrap().paint else { panic!("Mint Halo is a gradient") };
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": mode}));
        let list = run(&mut s, "swatch.library.list", json!({}));
        let row = list["libraries"].as_array().unwrap().iter().find(|l| l["id"] == "holographic").unwrap().clone();
        assert_eq!((row["name"].as_str(), row["category"].as_str(), row["count"].as_u64()), (Some("Holographic"), Some("gradients"), Some(14)));
        let got = run(&mut s, "swatch.library.get", json!({"library": "holographic"}));
        assert!(got.to_string().contains("Mint Halo"), "{mode}: get lists Mint Halo");
        let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        let node = vectorcraft_doc::NodeId(id.as_u64().unwrap());
        let before = undo_len(&s);
        let r = run(&mut s, "swatch.library.add", json!({"library": "holographic", "names": ["Mint Halo"], "apply": "fill"}));
        assert_eq!((r["added"].clone(), r["applied"].clone()), (json!(["Mint Halo"]), json!("Mint Halo")), "{mode}");
        assert_eq!(undo_len(&s), before + 1, "{mode}: added and applied as one step");
        // The swatch comes as the library has it: kind, stops (RGB colors, opacities, midpoints) and method.
        let Paint::Gradient(added) = &doc(&s).swatch("Mint Halo").unwrap().paint else { panic!("{mode}: a gradient swatch") };
        assert_eq!(added.gradient, want.gradient, "{mode}");
        assert!(added.gradient.stops.iter().all(|st| matches!(st.color, Color::Rgb { .. })), "{mode}: the stops stay RGB");
        assert_eq!(added.gradient.stops.last().map(|st| st.opacity), Some(0.0), "{mode}: clear at the edge");
        let Paint::Gradient(fill) = doc(&s).node(node).unwrap().appearance.fill_paint() else { panic!("{mode}: a gradient fill") };
        assert_eq!((fill.gradient.kind, fill.gradient.method), (want.gradient.kind, want.gradient.method), "{mode}");
        assert_eq!(fill.gradient.stops, want.gradient.stops, "{mode}");
        run(&mut s, "edit.undo", json!({}));
        assert!(doc(&s).swatch("Mint Halo").is_none(), "{mode}: undo removes the add");
        assert!(!matches!(doc(&s).node(node).unwrap().appearance.fill_paint(), Paint::Gradient(_)), "{mode}: and the fill");
        // A document swatch already named Mint Halo stays; the glow comes in under a number.
        run(&mut s, "swatch.new", json!({"name": "Mint Halo", "color": "#123456"}));
        let r = run(&mut s, "swatch.library.add", json!({"library": "holographic", "names": ["Mint Halo"]}));
        assert_eq!(r["added"], json!(["Mint Halo 2"]), "{mode}");
        assert!(doc(&s).swatch("Mint Halo").unwrap().paint.color().is_some(), "{mode}: the document's swatch is kept");
        assert!(matches!(&doc(&s).swatch("Mint Halo 2").unwrap().paint, Paint::Gradient(g) if g.gradient == want.gradient));
    }
}

#[test]
fn pattern_libraries_bring_their_patterns_and_add_each_once() {
    let mut s = session();
    let list = run(&mut s, "swatch.library.list", json!({}));
    let libs = list["libraries"].as_array().unwrap();
    let categories: Vec<&str> = libs.iter().map(|l| l["category"].as_str().unwrap()).collect();
    let first = categories.iter().position(|c| *c == "patterns").expect("a pattern library");
    assert!(categories.iter().rposition(|c| *c == "gradients") < Some(first), "{categories:?}");
    let geo = libs.iter().find(|l| l["id"] == "geometric-patterns").unwrap();
    assert_eq!(geo["name"], "Geometric Patterns");
    let got = run(&mut s, "swatch.library.get", json!({"library": "geometric patterns"}));
    let swatches = got["swatches"].as_array().unwrap();
    assert_eq!(swatches.len() as u64, geo["count"].as_u64().unwrap());
    assert!(swatches.iter().all(|w| w["kind"] == "pattern" && w["pattern"] == w["name"]));
    // Clicking a pattern adds it with its definition and fills the selection with it, one undo step.
    let id = vectorcraft_doc::NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
    let before = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "fill"}));
    assert_eq!((r["added"].clone(), r["applied"].clone()), (json!(["Polka Dots"]), json!("Polka Dots")));
    assert_eq!(undo_len(&s), before + 1, "added and applied as one step");
    let d = doc(&s);
    let def = d.pattern("Polka Dots").expect("the pattern comes with its swatch");
    assert!(!def.art.is_empty());
    assert!(matches!(d.swatch("Polka Dots").map(|w| &w.paint), Some(Paint::Pattern { pattern, .. }) if pattern == "Polka Dots"));
    assert!(matches!(d.node(id).unwrap().appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Polka Dots"));
    // Again: nothing is added; the stroke takes the same pattern.
    let counts = |d: &vectorcraft_doc::Document| (d.patterns.len(), d.swatches_iter().count());
    let had = counts(doc(&s));
    let r = run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "stroke"}));
    assert_eq!((r["added"].clone(), r["existing"].clone(), r["applied"].clone()), (json!([]), json!(["Polka Dots"]), json!("Polka Dots")));
    assert_eq!(counts(doc(&s)), had);
    assert!(matches!(doc(&s).node(id).unwrap().appearance.stroke_paint(), Paint::Pattern { pattern, .. } if pattern == "Polka Dots"));
    // A different pattern under the name: the library's comes in numbered, with its swatch.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    s.edit("Pattern", |d, _| {
        let dot = vectorcraft_doc::Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        d.patterns.push(vectorcraft_doc::PatternDef::new("Polka Dots", vec![std::sync::Arc::new(dot)]));
        d.swatches.push(vectorcraft_color::Swatch {
            name: "Polka Dots".into(),
            paint: vectorcraft_doc::pattern::pattern_paint("Polka Dots"),
            global: false,
            spot: false,
        });
        Ok(())
    })
    .unwrap();
    let r = run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "apply": "fill"}));
    let added: Vec<&str> = r["added"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!((added.len(), added[0], r["applied"].as_str()), (swatches.len(), "Polka Dots 2", Some("Polka Dots 2")));
    let d = doc(&s);
    assert!(added.iter().all(|n| d.pattern(n).is_some() && d.swatch(n).is_some()), "{added:?}");
    assert!(matches!(d.node(id).unwrap().appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Polka Dots 2"));
    // A swatch of the pattern moved in its space is not the pattern's own swatch: a new one is added
    // and applied, and no second pattern.
    s.edit("Move", |d, _| {
        if let Some(w) = d.swatches_iter_mut().find(|w| w.name == "Polka Dots 2") {
            w.paint = Paint::Pattern { pattern: "Polka Dots 2".into(), xf: kurbo::Affine::translate((3.0, 0.0)) };
        }
        Ok(())
    })
    .unwrap();
    let patterns = doc(&s).patterns.len();
    let r = run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "fill"}));
    let applied = r["applied"].as_str().unwrap().to_string();
    assert_ne!(applied, "Polka Dots 2");
    let d = doc(&s);
    assert_eq!(
        (d.patterns.len(), d.swatch(&applied).map(|w| w.paint.clone())),
        (patterns, Some(vectorcraft_doc::pattern::pattern_paint("Polka Dots 2")))
    );
    assert_eq!(d.node(id).unwrap().appearance.fill_paint(), vectorcraft_doc::pattern::pattern_paint("Polka Dots 2"));
    // A pattern library has no colours to limit to, and is built in.
    assert!(s.execute("swatch.library.copyToUser", &json!({"library": "geometric-patterns"})).is_err());
}

/// The built-in pattern libraries: unique, tiling patterns with art, whose names no two libraries
/// share. Each library's own swatches draw from it; a swatch of the same name elsewhere does not.
#[test]
fn built_in_pattern_libraries_hold_tiling_patterns_with_unique_names() {
    use crate::cmd::patternlib::{PATTERN_LIBRARIES, library, library_doc, swatch_source};
    let mut names = std::collections::HashSet::new();
    for b in PATTERN_LIBRARIES {
        let d = library_doc(b.id).unwrap();
        assert!(!d.patterns.is_empty(), "{}", b.id);
        for p in &d.patterns {
            assert!(names.insert(p.name.clone()), "{} is in two libraries", p.name);
            assert!(!p.art.is_empty() && p.width() > 0.0 && p.height() > 0.0, "{}", p.name);
            assert!(vectorcraft_render::render_pattern_swatch(&d, &p.name, 16).is_some(), "{}", p.name);
        }
        let (_, lib) = library(b.id).unwrap();
        for w in &lib.swatches {
            assert!(std::sync::Arc::ptr_eq(&swatch_source(w).unwrap(), &d), "{}", w.name);
            assert!(swatch_source(&w.clone()).is_none(), "a copy of {} is another library's swatch", w.name);
        }
    }
}

/// Listing and reading a pattern library add nothing to the document. A pattern added from it
/// undoes and redoes with its swatch, and both stay after a save and reopen.
#[test]
fn a_pattern_library_adds_only_the_picked_pattern_and_it_undoes_and_saves() {
    let mut s = session();
    let counts = |d: &vectorcraft_doc::Document| (d.patterns.len(), d.swatches_iter().count());
    let empty = counts(doc(&s));
    run(&mut s, "swatch.library.list", json!({}));
    run(&mut s, "swatch.library.get", json!({"library": "geometric-patterns"}));
    assert_eq!(counts(doc(&s)), empty, "reading a library adds no pattern or swatch");
    run(&mut s, "swatch.library.add", json!({"library": "geometric-patterns", "names": ["Checkerboard"]}));
    assert_eq!(counts(doc(&s)), (empty.0 + 1, empty.1 + 1), "only the picked pattern and its swatch");
    let has = |d: &vectorcraft_doc::Document| d.pattern("Checkerboard").is_some() && d.swatch("Checkerboard").is_some();
    assert!(has(doc(&s)));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(counts(doc(&s)), empty);
    assert!(doc(&s).pattern("Checkerboard").is_none() && doc(&s).swatch("Checkerboard").is_none());
    run(&mut s, "edit.redo", json!({}));
    assert!(has(doc(&s)));
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc(&s), false)).unwrap();
    assert_eq!(back.patterns, doc(&s).patterns);
    assert!(has(&back));
    assert_eq!(back.swatch("Checkerboard").map(|w| &w.paint), doc(&s).swatch("Checkerboard").map(|w| &w.paint));
}

/// Grit Textures is listed after Geometric Patterns. One of its patterns comes in with its swatch
/// once, as one undo step that also takes both away, and both stay after a save and reopen.
#[test]
fn a_grit_texture_adds_once_undoes_and_saves() {
    let mut s = session();
    let list = run(&mut s, "swatch.library.list", json!({}));
    let ids: Vec<&str> =
        list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "patterns").map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["geometric-patterns", "grit-textures", "optical-effects"]);
    let got = run(&mut s, "swatch.library.get", json!({"library": "Grit Textures"}));
    let names: Vec<&str> = got["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Fine Grain", "Coarse Grit", "Sand", "Speckle", "Stipple", "Scratches", "Sparse Flecks", "Dense Flecks"]);
    let counts = |d: &vectorcraft_doc::Document| (d.patterns.len(), d.swatches_iter().count());
    let empty = counts(doc(&s));
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": "grit-textures", "names": ["Stipple"]}));
    assert_eq!(r["added"], json!(["Stipple"]));
    assert_eq!((counts(doc(&s)), undo_len(&s)), ((empty.0 + 1, empty.1 + 1), undo + 1));
    let def = doc(&s).pattern("Stipple").expect("the pattern comes with its swatch").clone();
    assert!(def.art.len() >= 144, "{} marks", def.art.len());
    assert!(matches!(doc(&s).swatch("Stipple").map(|w| &w.paint), Some(Paint::Pattern { pattern, .. }) if pattern == "Stipple"));
    let r = run(&mut s, "swatch.library.add", json!({"library": "grit-textures", "names": ["Stipple"]}));
    assert_eq!((r["added"].clone(), r["existing"].clone()), (json!([]), json!(["Stipple"])));
    assert_eq!((counts(doc(&s)), undo_len(&s)), ((empty.0 + 1, empty.1 + 1), undo + 1), "added once");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(counts(doc(&s)), empty);
    assert!(doc(&s).pattern("Stipple").is_none() && doc(&s).swatch("Stipple").is_none());
    run(&mut s, "edit.redo", json!({}));
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc(&s), false)).unwrap();
    assert_eq!(back.pattern("Stipple"), Some(&def));
    assert_eq!(back.swatch("Stipple").map(|w| &w.paint), doc(&s).swatch("Stipple").map(|w| &w.paint));
}

/// Optical Effects is listed after Grit Textures, and reading it adds nothing. Clicking one of
/// its patterns brings it with its swatch and fills the selection with it, once, as one undo step
/// that also takes both away, and both stay after a save and reopen.
#[test]
fn an_optical_effect_adds_once_fills_undoes_and_saves() {
    let mut s = session();
    let counts = |d: &vectorcraft_doc::Document| (d.patterns.len(), d.swatches_iter().count());
    let empty = counts(doc(&s));
    let list = run(&mut s, "swatch.library.list", json!({}));
    let ids: Vec<&str> =
        list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "patterns").map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["geometric-patterns", "grit-textures", "optical-effects"]);
    let got = run(&mut s, "swatch.library.get", json!({"library": "Optical Effects"}));
    let names: Vec<&str> = got["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["Sine Bands", "Ripple Lines", "Interference Rings", "Offset Rings", "Warped Checks", "Pinched Stripes", "Chevron Pulse", "Radiating Lenses"]
    );
    assert_eq!(counts(doc(&s)), empty, "reading a library adds no pattern or swatch");
    let id = vectorcraft_doc::NodeId(run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap());
    let undo = undo_len(&s);
    let r = run(&mut s, "swatch.library.add", json!({"library": "optical-effects", "names": ["Warped Checks"], "apply": "fill"}));
    assert_eq!((r["added"].clone(), r["applied"].clone()), (json!(["Warped Checks"]), json!("Warped Checks")));
    assert_eq!((counts(doc(&s)), undo_len(&s)), ((empty.0 + 1, empty.1 + 1), undo + 1));
    let def = doc(&s).pattern("Warped Checks").expect("the pattern comes with its swatch").clone();
    assert_eq!(def.art.len(), 32, "the black cells of an 8 × 8 checkerboard");
    assert!(matches!(doc(&s).swatch("Warped Checks").map(|w| &w.paint), Some(Paint::Pattern { pattern, .. }) if pattern == "Warped Checks"));
    let filled = |d: &vectorcraft_doc::Document| matches!(d.node(id).unwrap().appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Warped Checks");
    assert!(filled(doc(&s)));
    let r = run(&mut s, "swatch.library.add", json!({"library": "optical-effects", "names": ["Warped Checks"]}));
    assert_eq!((r["added"].clone(), r["existing"].clone()), (json!([]), json!(["Warped Checks"])));
    assert_eq!((counts(doc(&s)), undo_len(&s)), ((empty.0 + 1, empty.1 + 1), undo + 1), "added once");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(counts(doc(&s)), empty);
    assert!(doc(&s).pattern("Warped Checks").is_none() && doc(&s).swatch("Warped Checks").is_none() && !filled(doc(&s)));
    run(&mut s, "edit.redo", json!({}));
    assert!(filled(doc(&s)));
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc(&s), false)).unwrap();
    assert_eq!(back.pattern("Warped Checks"), Some(&def));
    assert_eq!(back.swatch("Warped Checks").map(|w| &w.paint), doc(&s).swatch("Warped Checks").map(|w| &w.paint));
    assert!(filled(&back));
}

/// A device name is saved with a `-` after it, which can be another library's own name: neither
/// library replaces the other, and saving either again replaces only itself.
#[test]
fn a_library_named_like_a_device_keeps_the_library_with_its_file_name() {
    for (first, second) in [("COM¹", "COM¹-"), ("COM¹-", "COM¹"), ("com¹", "COM¹-")] {
        let dir = temp_dir("device-collision");
        let mut s = session();
        s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
        let save =
            |s: &mut Session, name: &str| run(s, "swatch.library.save", json!({"user": true, "name": name}))["library"].as_str().unwrap().to_string();
        let a = save(&mut s, first);
        let b = save(&mut s, second);
        assert_ne!(a, b);
        assert_eq!(save(&mut s, first), a, "saving {first} again replaces {first}");
        assert_eq!(save(&mut s, second), b, "saving {second} again replaces {second}");
        assert_eq!(s.swatch_libraries.get(&a).unwrap().1.name, first);
        assert_eq!(s.swatch_libraries.get(&b).unwrap().1.name, second);
        // The name of the numbered file the second one got is a third library's own name.
        let third = b.strip_prefix("user/").unwrap().strip_suffix(".vcswatches").unwrap().to_string();
        let c = save(&mut s, &third);
        assert!(c != a && c != b, "{third}: {c}");
        assert_eq!(save(&mut s, &third), c, "saving {third} again replaces {third}");
        assert_eq!(s.swatch_libraries.get(&b).unwrap().1.name, second);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `.ase` keeps no title, so a library's name comes back from its file name. Whichever is saved
/// first, `COM¹` and `COM¹-` keep a file each, and saving either again replaces only itself. After
/// a restart neither can be told from the other, so each gets a new file and replaces neither.
#[test]
fn device_named_libraries_without_a_title_keep_their_own_files() {
    for (first, second) in [("COM¹", "COM¹-"), ("COM¹-", "COM¹")] {
        let dir = temp_dir("device-ase");
        let mut s = session();
        s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
        let save = |s: &mut Session, name: &str| {
            run(s, "swatch.library.save", json!({"user": true, "name": name, "format": "ase"}))["library"].as_str().unwrap().to_string()
        };
        let a = save(&mut s, first);
        assert_eq!(save(&mut s, first), a, "saving {first} again replaces {first}");
        let b = save(&mut s, second);
        assert_ne!(a, b);
        assert_eq!(save(&mut s, first), a, "saving {first} again replaces {first}");
        assert_eq!(save(&mut s, second), b, "saving {second} again replaces {second}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // The next time the app starts.
        s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
        for (name, count) in [(first, 3), (second, 4)] {
            let again = save(&mut s, name);
            assert!(again != a && again != b, "{name}: {again}");
            assert_eq!(save(&mut s, name), again, "saving {name} again replaces {name}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), count);
        }
        // The numbered file is as unknown as the first.
        s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
        let numbered = b.strip_prefix("user/").unwrap().strip_suffix(".ase").unwrap().to_string();
        assert_ne!(save(&mut s, &numbered), b);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 5);
        // Any other name goes on replacing its own file after a restart.
        let other = save(&mut s, "Greys");
        s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
        assert_eq!(save(&mut s, "Greys"), other);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A file this session saved for `COM¹`, then replaced, is not written over. The next save goes to
/// a new file and stays there. That holds for `.ase` and `.gpl`, for bytes that still read as a
/// library and for bytes that don't, including the file the library moved to. A file removed and
/// put back is still its library's when the bytes are the ones written, and is kept when they are
/// not. A name that is not a device name still replaces a file that cannot be read.
#[test]
fn a_replaced_device_library_file_is_kept() {
    for format in ["ase", "gpl"] {
        let other: Vec<u8> = if format == "ase" {
            vectorcraft_testkit::ase::ase(&[vectorcraft_testkit::ase::Block::Color("Only", b"RGB ", &[1.0, 0.0, 0.0], 2)])
        } else {
            b"GIMP Palette\nName: Other\n0 0 0 Black\n".to_vec()
        };
        let save = |s: &mut Session| run(s, "swatch.library.save", json!({"user": true, "name": "COM¹", "format": format}));
        let open = |name: &str| {
            let dir = temp_dir(name);
            let mut s = session();
            s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
            (dir, s)
        };

        // Replaced with another library.
        let (dir, mut s) = open(&format!("replaced-lib-{format}"));
        let first = save(&mut s);
        let first_id = first["library"].as_str().unwrap().to_string();
        let first_path = first["path"].as_str().unwrap().to_string();
        assert_ne!(std::fs::read(&first_path).unwrap(), other);
        std::fs::write(&first_path, &other).unwrap();
        let moved = save(&mut s);
        let moved_id = moved["library"].as_str().unwrap().to_string();
        assert_ne!(moved_id, first_id);
        assert_eq!(std::fs::read(&first_path).unwrap(), other, "{format}: the replaced file is left as it is");
        assert_eq!(save(&mut s)["library"].as_str(), Some(moved_id.as_str()), "{format}: saving again replaces the new file");
        let _ = std::fs::remove_dir_all(&dir);

        // Replaced with bytes that are not a library, first the file it had, then the one it moved to.
        let (dir, mut s) = open(&format!("replaced-unread-{format}"));
        let first = save(&mut s);
        let first_path = first["path"].as_str().unwrap().to_string();
        std::fs::write(&first_path, b"not a library").unwrap();
        let moved = save(&mut s);
        let moved_id = moved["library"].as_str().unwrap().to_string();
        let first_id = first["library"].as_str().unwrap();
        assert_ne!(moved_id, first_id);
        assert_eq!(std::fs::read(&first_path).unwrap(), b"not a library");
        assert_eq!(save(&mut s)["library"].as_str(), Some(moved_id.as_str()), "{format}: saving again stays on the new file");
        let moved_path = moved["path"].as_str().unwrap().to_string();
        std::fs::write(&moved_path, b"still not").unwrap();
        let again = save(&mut s);
        let again_id = again["library"].as_str().unwrap().to_string();
        assert!(again_id != moved_id && again_id != first_id);
        assert_eq!(std::fs::read(&moved_path).unwrap(), b"still not");
        assert_eq!(save(&mut s)["library"].as_str(), Some(again_id.as_str()));
        let _ = std::fs::remove_dir_all(&dir);

        // Removed, the folder listed again, then put back: the hash is checked when it reappears.
        let (dir, mut s) = open(&format!("replaced-reappear-{format}"));
        let first = save(&mut s);
        let first_id = first["library"].as_str().unwrap().to_string();
        let first_path = first["path"].as_str().unwrap().to_string();
        let written = std::fs::read(&first_path).unwrap();
        std::fs::remove_file(&first_path).unwrap();
        run(&mut s, "swatch.library.list", json!({}));
        std::fs::write(&first_path, &written).unwrap();
        assert_eq!(save(&mut s)["library"].as_str(), Some(first_id.as_str()), "{format}: the same bytes are still this library");
        std::fs::remove_file(&first_path).unwrap();
        run(&mut s, "swatch.library.list", json!({}));
        std::fs::write(&first_path, &other).unwrap();
        let moved = save(&mut s);
        let moved_id = moved["library"].as_str().unwrap().to_string();
        assert_ne!(moved_id, first_id);
        assert_eq!(std::fs::read(&first_path).unwrap(), other, "{format}: different bytes put back are kept");
        assert_eq!(save(&mut s)["library"].as_str(), Some(moved_id.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    let dir = temp_dir("replaced-ordinary");
    let mut s = session();
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let first = run(&mut s, "swatch.library.save", json!({"user": true, "name": "Greys", "format": "gpl"}));
    let path = first["path"].as_str().unwrap().to_string();
    std::fs::write(&path, b"not a library").unwrap();
    let again = run(&mut s, "swatch.library.save", json!({"user": true, "name": "Greys", "format": "gpl"}));
    assert_eq!(again["library"], first["library"], "a name that is not a device name replaces its own unreadable file");
    assert!(std::fs::read(&path).unwrap().starts_with(b"GIMP Palette"));
    let _ = std::fs::remove_dir_all(&dir);
}
