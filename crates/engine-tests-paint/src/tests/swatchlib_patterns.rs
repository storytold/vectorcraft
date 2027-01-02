//! Pattern swatches in saved swatch libraries: `swatch.library.save` and `swatch.library.copyToUser`
//! write them with their patterns, and another document gets them with `swatch.library.add`.

use std::path::Path;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, Swatch, SwatchGroup, SwatchLibrary};
use vectorcraft_doc::Document;

use super::menucmds::place_png_sized;
use crate::cmd::swatchlib::{UNREAD_PATTERNS, library, pattern_source};
use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn swatch(name: &str, paint: Paint) -> Swatch {
    Swatch { name: name.into(), paint, global: false, spot: false }
}

fn pattern(name: &str, xf: craft_geom::Affine) -> Paint {
    Paint::Pattern { pattern: name.into(), xf }
}

/// The names of the pattern swatches of [`patterned`], in the order of a library.
static PATTERN_SWATCHES: [&str; 4] = ["First", "Inner", "Outer", "Small outer"];

/// A document with pattern Inner and pattern Outer, whose tile holds a square filled with Inner, an
/// instance of symbol Badge, which is painted with the global color Ink, and an image. Besides the
/// swatches of the two patterns there is First, the second swatch of the list, and Small outer, which
/// is in the color group Textures with a color.
fn patterned() -> Session {
    let mut s = session();
    run(&mut s, "swatch.spotOptions", json!({"useLab": false}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#3366cc", "global": true}));
    let square = |s: &mut Session, size: u32, fill: Option<&str>| {
        let id = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": size, "height": size}))["id"].clone();
        if let Some(fill) = fill {
            run(s, "paint.setFill", json!({"swatch": fill, "ids": [id]}));
        }
        id
    };
    let make = |s: &mut Session, name: &str, ids: Value| {
        run(s, "select.set", json!({ "ids": ids }));
        run(s, "object.pattern.make", json!({"name": name, "width": 12, "height": 12}));
        run(s, "object.pattern.done", json!({}));
    };
    let dot = square(&mut s, 4, None);
    make(&mut s, "Inner", json!([dot]));
    let tile = square(&mut s, 10, Some("Inner"));
    let mark = square(&mut s, 3, Some("Ink"));
    let badge = run(&mut s, "symbol.new", json!({"ids": [mark], "name": "Badge"}))["id"].clone();
    let photo = place_png_sized(&mut s, 8, 6).0;
    make(&mut s, "Outer", json!([tile, badge, photo]));
    s.edit("Swatches", |d, _| {
        d.swatches.insert(1, swatch("First", pattern("Inner", craft_geom::Affine::IDENTITY)));
        let small = swatch("Small outer", pattern("Outer", craft_geom::Affine::scale(0.5)));
        let paper = swatch("Paper", Paint::solid(Color::rgb8(250, 240, 230)));
        d.swatch_groups.push(SwatchGroup { name: "Textures".into(), swatches: vec![small, paper] });
        Ok(())
    })
    .unwrap();
    s
}

/// The swatches of `d` as a library named Kit.
fn kit_of(d: &Document) -> SwatchLibrary {
    SwatchLibrary {
        name: "Kit".into(),
        swatches: d.swatches.iter().filter(|w| !matches!(w.paint, Paint::None)).cloned().collect(),
        groups: d.swatch_groups.to_vec(),
    }
}

/// `lib` without its pattern swatches.
fn without_patterns(lib: &SwatchLibrary) -> SwatchLibrary {
    let mut lib = lib.clone();
    lib.swatches.retain(|w| !matches!(w.paint, Paint::Pattern { .. }));
    lib.groups.iter_mut().for_each(|g| g.swatches.retain(|w| !matches!(w.paint, Paint::Pattern { .. })));
    lib
}

fn pattern_swatches(lib: &SwatchLibrary) -> Vec<&str> {
    lib.iter().filter(|w| matches!(w.paint, Paint::Pattern { .. })).map(|w| w.name.as_str()).collect()
}

/// [`patterned`] saved as library Kit, as JSON.
fn saved_kit() -> Value {
    let saved = run(&mut patterned(), "swatch.library.save", json!({"name": "Kit"}));
    serde_json::from_str(saved["data"].as_str().unwrap()).unwrap()
}

/// A way for the swatches of the first session's document to become a library of the second session:
/// with the user library folder, and → the library's id.
type Way = fn(&mut Session, &mut Session, &Path) -> Value;

fn use_folder(s: &mut Session, dir: &Path) {
    s.swatch_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
}

fn as_data(s: &mut Session, t: &mut Session, _: &Path) -> Value {
    let saved = run(s, "swatch.library.save", json!({"name": "Kit"}));
    let loaded = run(t, "swatch.library.load", json!({"data": saved["data"], "name": "Any.vcswatches"}));
    assert_eq!((&saved["count"], &saved["warnings"]), (&loaded["count"], &json!([])));
    assert_eq!((&loaded["graphDesigns"], &loaded["warnings"]), (&json!(0), &json!([])));
    loaded["library"].clone()
}

fn as_file(s: &mut Session, t: &mut Session, dir: &Path) -> Value {
    let path = dir.join("Saved.vcswatches").to_string_lossy().to_string();
    run(s, "swatch.library.save", json!({"name": "Kit", "path": path}));
    run(t, "swatch.library.load", json!({ "path": path }))["library"].clone()
}

/// Saved in the user library folder under another name, and renamed there.
fn as_user_defined(s: &mut Session, t: &mut Session, dir: &Path) -> Value {
    use_folder(s, dir);
    run(s, "swatch.library.save", json!({"name": "Draft", "user": true}));
    use_folder(t, dir);
    let renamed = run(t, "swatch.library.rename", json!({"library": "user/Draft.vcswatches", "name": "Kit"}));
    renamed["library"].clone()
}

/// The document loaded as a library and copied to User Defined, which a second time finds the copy.
fn as_copy(s: &mut Session, t: &mut Session, dir: &Path) -> Value {
    use_folder(s, dir);
    let bytes = run(s, "document.serialize", json!({}))["dataBase64"].clone();
    let mut copied = vec![];
    for _ in 0..2 {
        let loaded = run(s, "swatch.library.load", json!({"dataBase64": bytes, "name": "Kit.vectorcraft"}))["library"].clone();
        let copy = run(s, "swatch.library.copyToUser", json!({ "library": loaded }));
        copied.push((copy["library"].clone(), copy["copied"].clone()));
    }
    let id = json!("user/Kit.vcswatches");
    assert_eq!(copied, [(id.clone(), json!(true)), (id.clone(), json!(false))]);
    use_folder(t, dir);
    id
}

/// A saved or copied library has every swatch in its place, and adding a pattern swatch to another
/// document brings the pattern with the nested pattern, the symbol, the image and the global color of
/// its tile.
#[test]
fn a_library_brings_its_pattern_swatches_to_another_document() {
    let ways: [(&str, Way); _] = [("data", as_data), ("file", as_file), ("user", as_user_defined), ("copy", as_copy)];
    for (name, way) in ways {
        let dir = vectorcraft_testkit::TempDir::new(&format!("swatchlib-patterns-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut s, mut t) = (patterned(), session());
        let want = kit_of(doc(&s));
        assert_eq!(pattern_swatches(&want), PATTERN_SWATCHES);
        let id = way(&mut s, &mut t, &dir);
        let id = id.as_str().unwrap();
        let (info, lib) = library(&t, id).unwrap();
        assert_eq!((info.name.as_str(), &*lib), ("Kit", &want), "{name}");
        let drawn = lib.iter().filter(|w| pattern_source(&t, w).is_some()).count();
        assert_eq!(drawn, PATTERN_SWATCHES.len(), "{name}: the library panel draws each from the library");
        assert!(!t.swatch_libraries.pattern_doc(id).unwrap().spot_use_lab, "{name}: the patterns keep the Spot Colors option");

        let added = run(&mut t, "swatch.library.add", json!({"library": id, "names": ["Small outer"]}));
        assert!(added["warning"].is_null(), "{name}: {added}");
        let d = doc(&t);
        assert_eq!(d.swatch("Small outer").map(|w| &w.paint), want.groups.last().map(|g| &g.swatches[0].paint), "{name}");
        let outer = d.pattern("Outer").unwrap();
        let source = doc(&s).pattern("Outer").unwrap();
        assert_eq!((outer.tile, outer.art.len()), (source.tile, source.art.len()), "{name}");
        let mut nested = 0;
        for art in &outer.art {
            art.walk(&mut |n| nested += usize::from(matches!(n.appearance.fill_paint(), Paint::Pattern { pattern, .. } if pattern == "Inner")));
        }
        assert_eq!(nested, 1, "{name}: the square in the tile is filled with the nested pattern");
        assert_eq!(d.pattern("Inner").map(|p| p.tile), doc(&s).pattern("Inner").map(|p| p.tile), "{name}");
        assert_eq!(d.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Badge"], "{name}");
        assert_eq!(d.images.values().map(|i| &i.bytes).collect::<Vec<_>>(), doc(&s).images.values().map(|i| &i.bytes).collect::<Vec<_>>(), "{name}");
        let ink = d.swatch("Ink").unwrap();
        assert_eq!((ink.global, ink.paint.color()), (true, Some(Color::rgb8(0x33, 0x66, 0xcc))), "{name}");
    }
}

/// A reader that doesn't know the pattern part of a file finds the other swatches and the groups in
/// it, and a file without that part loads as it is.
#[test]
fn a_file_without_the_pattern_part_is_the_library_without_its_pattern_swatches() {
    let mut file = saved_kit();
    let want = without_patterns(&kit_of(doc(&patterned())));
    assert_eq!(serde_json::from_value::<SwatchLibrary>(file.clone()).unwrap(), want);
    let parts = file.as_object_mut().unwrap();
    assert!(parts.remove("patterns").is_some() && parts.remove("document").is_some());
    let mut s = session();
    let loaded = run(&mut s, "swatch.library.load", json!({"data": file.to_string(), "name": "Old.vcswatches"}));
    assert_eq!(loaded["warnings"], json!([]));
    assert_eq!(*library(&s, loaded["library"].as_str().unwrap()).unwrap().1, want);
}

/// A file whose pattern part is damaged loads with the swatches that can be read and a warning, which
/// the command that adds swatches from it repeats when it is a User Defined library.
#[test]
fn a_damaged_pattern_part_leaves_the_rest_of_the_library() {
    type Damage = fn(&mut Value);
    let blank: Damage = |f| f["document"] = json!(vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&Document::new(10.0, 10.0))));
    let rows: [(&str, Damage, &[&str]); _] = [
        ("the document is not Base64", |f| f["document"] = json!("?"), &[]),
        ("the document is not a document", |f| f["document"] = json!(vectorcraft_format::base64_encode(b"{}")), &[]),
        ("the document has no patterns", blank, &[]),
        ("the document is a number", |f| f["document"] = json!(7), &[]),
        ("there is no document", |f| f["document"] = Value::Null, &[]),
        ("the swatches are not a list", |f| f["patterns"] = json!({"at": 1}), &[]),
        ("a swatch is missing", |f| f["patterns"][0]["swatch"] = Value::Null, &PATTERN_SWATCHES[1..]),
        ("a swatch paints with a color", |f| f["patterns"][0]["swatch"]["paint"] = f["swatches"][0]["paint"].clone(), &PATTERN_SWATCHES[1..]),
        ("a group is missing", |f| f["patterns"][3]["group"] = json!(99), &PATTERN_SWATCHES[..3]),
    ];
    let saved = saved_kit();
    let kit = kit_of(doc(&patterned()));
    for (name, damage, left) in rows {
        // The swatches that are left keep their order.
        let mut want = kit.clone();
        let keep = |w: &Swatch| !matches!(w.paint, Paint::Pattern { .. }) || left.contains(&w.name.as_str());
        want.swatches.retain(keep);
        want.groups.iter_mut().for_each(|g| g.swatches.retain(keep));
        let mut file = saved.clone();
        damage(&mut file);
        let mut s = session();
        let loaded = run(&mut s, "swatch.library.load", json!({"data": file.to_string(), "name": "Kit.vcswatches"}));
        assert_eq!(loaded["warnings"], json!([UNREAD_PATTERNS]), "{name}");
        let (_, lib) = library(&s, loaded["library"].as_str().unwrap()).unwrap();
        assert_eq!(*lib, want, "{name}");

        let dir = vectorcraft_testkit::TempDir::new("swatchlib-patterns-damaged");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Kit.vcswatches"), file.to_string()).unwrap();
        use_folder(&mut s, &dir);
        let added = run(&mut s, "swatch.library.add", json!({"library": "user/Kit.vcswatches", "names": ["Ink"]}));
        assert_eq!((&added["added"], &added["warning"]), (&json!(["Ink"]), &json!(UNREAD_PATTERNS)), "{name}");
    }
}

/// A format that can't hold patterns names the pattern swatches it leaves out, among the swatches
/// that are saved.
#[test]
fn a_format_without_patterns_names_the_pattern_swatches_it_leaves_out() {
    let mut s = patterned();
    for format in ["gpl", "ase", "css"] {
        for (names, left_out) in [(json!([]), "First, Inner, Outer, Small outer"), (json!(["Textures"]), "Small outer"), (json!(["Ink"]), "")] {
            let saved = run(&mut s, "swatch.library.save", json!({"format": format, "names": names}));
            let want = match left_out {
                "" => json!([]),
                list => json!([format!("pattern swatches were left out because .{format} files can't hold them: {list}")]),
            };
            assert_eq!(saved["warnings"], want, "{format} {names}");
        }
    }
}

/// A library holds the ICC file of the profile that its document's own file carried, and its patterns
/// keep that profile in another document.
#[test]
fn a_library_keeps_the_profile_its_documents_file_carried() {
    // The profiles are those of the whole process.
    if !crate::tests::in_own_process("tests::swatchlib_patterns::a_library_keeps_the_profile_its_documents_file_carried") {
        return;
    }
    use vectorcraft_color::cms;
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Profile LIB");
    let (info, owner) = cms::register_document_icc(&icc, "Profile LIB").unwrap();
    let mut s = patterned();
    s.edit("Profile", |d, _| {
        d.color_profiles.cmyk = Some(info.name.clone());
        d.profile_owners.extend(owner);
        Ok(())
    })
    .unwrap();
    let data = run(&mut s, "swatch.library.save", json!({"name": "Kit"}))["data"].clone();
    drop(s);
    let file: Value = serde_json::from_str(data.as_str().unwrap()).unwrap();
    let held = vectorcraft_format::base64_decode(file["document"].as_str().unwrap()).unwrap();
    assert_eq!(vectorcraft_format::load_file(&held).unwrap().profiles.get(&info.name), Some(&icc));

    let mut t = session();
    let loaded = run(&mut t, "swatch.library.load", json!({"data": data, "name": "Kit.vcswatches"}));
    assert_eq!(loaded["warnings"], json!([]));
    let source = t.swatch_libraries.pattern_doc(loaded["library"].as_str().unwrap()).unwrap();
    assert_eq!(source.color_profiles.cmyk.as_ref(), Some(&info.name));
    assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), icc.as_slice());
}

/// Makes pattern `name` of object `id`.
fn make_pattern(s: &mut Session, name: &str, id: &Value) {
    run(s, "select.set", json!({ "ids": [id] }));
    run(s, "object.pattern.make", json!({"name": name, "width": 40, "height": 40}));
    run(s, "object.pattern.done", json!({}));
}

/// The document that the saved swatches `names` of `s` come with, and the library's pattern swatches.
fn saved_document(s: &mut Session, names: Value) -> (std::sync::Arc<Document>, Vec<String>) {
    let saved = run(s, "swatch.library.save", json!({"name": "Kit", "names": names}));
    let mut t = session();
    let loaded = run(&mut t, "swatch.library.load", json!({"data": saved["data"], "name": "Kit.vcswatches"}));
    assert_eq!(loaded["warnings"], json!([]));
    let id = loaded["library"].as_str().unwrap();
    let (_, lib) = library(&t, id).unwrap();
    (t.swatch_libraries.pattern_doc(id).unwrap(), pattern_swatches(&lib).into_iter().map(str::to_string).collect())
}

/// A tile with a plug-in effect that gives paints of its own is saved with every pattern and swatch the
/// effect can name, and only the chosen pattern swatch is in the library.
#[test]
fn a_library_holds_what_a_plug_in_effect_of_a_tile_can_paint_with() {
    let manifest = r#"{"id":"test.engine.tilepaint","name":"Test tilepaint","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{}}"#;
    let wasm = wat::parse_str(vectorcraft_plugins::wat::returning(manifest, r#"{"objects":[]}"#)).unwrap();
    let mut s = patterned();
    run(&mut s, "plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    run(&mut s, "effect.apply", json!({"ids": [id], "effect": "plugin.test.engine.tilepaint", "params": {}}));
    make_pattern(&mut s, "Painted", &id);
    let rows: [(&str, &[&str], bool); _] = [("Inner", &["Inner"], false), ("Painted", &["Inner", "Outer", "Painted"], true)];
    for (name, patterns, swatches) in rows {
        let (d, listed) = saved_document(&mut s, json!([name]));
        assert_eq!(listed, [name]);
        assert_eq!(d.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), patterns, "{name}");
        // Ink is global, and Paper is a plain color in a color group.
        for swatch in ["Ink", "Paper"] {
            assert_eq!(d.swatch(swatch).map(|w| &w.paint), doc(&s).swatch(swatch).map(|w| &w.paint).filter(|_| swatches), "{name}: {swatch}");
        }
    }
}

/// A document with pattern Letter, whose tile is type in a font that the document carries as `font`.
fn lettered(font: Vec<u8>) -> Session {
    use vectorcraft_doc::{CharStyle, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, Node, NodeKind, TextObject};
    let mut s = session();
    let mut text = TextObject::point(
        craft_geom::Point::new(5.0, 30.0),
        "x",
        CharStyle { font_family: "Carried Letters".into(), font_style: "Regular".into(), size: 20.0, ..Default::default() },
    );
    let carried = FileFont { family: "Carried Letters".into(), style: "Regular".into(), key: "carried".into() };
    text.file_fonts = Some(Box::new(FileFonts::new(vec![carried], "x")));
    let mut id = Value::Null;
    s.edit("Type", |d, _| {
        d.images.insert("carried".into(), ImageBlob::new(FILE_FONT_MIME, font));
        let node = d.alloc_id();
        id = json!(node.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, Node::new(node, NodeKind::Text(Box::new(text))))?;
        Ok(())
    })
    .unwrap();
    make_pattern(&mut s, "Letter", &id);
    s
}

/// The type in a library's tile is drawn in the font that the file carries.
#[test]
fn a_library_draws_the_type_of_a_tile_in_the_font_it_carries() {
    use kurbo::Shape;
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};
    let info = FileFontInfo { family: "Carried Letters".into(), style: "Regular".into(), ..Default::default() };
    let glyph = FileGlyph { ch: 'x', outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
    let (d, _) = saved_document(&mut lettered(build_file_font(&info, &[glyph]).unwrap()), json!(["Letter"]));
    let mut bound = vec![];
    for art in &d.pattern("Letter").unwrap().art {
        art.walk(&mut |n| {
            if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
                let fonts = t.file_fonts.as_ref().unwrap();
                bound.push(fonts.face(&fonts.fonts[0].key).is_some());
            }
        });
    }
    assert_eq!(bound, [true]);
}

/// A font in a User Defined library that can't be used is named once by the command that adds the
/// pattern, which reads the font again for the document.
#[test]
fn a_damaged_font_of_a_library_is_named_once() {
    let dir = vectorcraft_testkit::TempDir::new("swatchlib-patterns-font");
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, mut t) = (lettered(b"no font".to_vec()), session());
    use_folder(&mut s, &dir);
    run(&mut s, "swatch.library.save", json!({"name": "Kit", "user": true}));
    use_folder(&mut t, &dir);
    let added = run(&mut t, "swatch.library.add", json!({"library": "user/Kit.vcswatches", "names": ["Letter"]}));
    let named = added["warningDetails"].as_array().into_iter().flatten().filter_map(Value::as_str);
    assert_eq!(named.filter(|w| w.starts_with("the file font Carried Letters Regular could not be used")).count(), 1, "{added}");
}

/// A pattern swatch whose pattern the document lacks can't be saved in any format, and Copy to User
/// Defined leaves it out with the same warning.
#[test]
fn a_pattern_swatch_without_its_pattern_is_left_out_with_a_warning() {
    let mut s = patterned();
    s.edit("Swatch", |d, _| {
        d.swatches.push(swatch("Ghost", pattern("Gone", craft_geom::Affine::IDENTITY)));
        Ok(())
    })
    .unwrap();
    let saved = run(&mut s, "swatch.library.save", json!({"names": ["Ghost", "Inner"]}));
    let warning = "pattern swatches whose pattern is missing from the document were left out: Ghost";
    assert_eq!((&saved["count"], &saved["warnings"]), (&json!(1), &json!([warning])));
    let loaded = run(&mut s, "swatch.library.load", json!({"data": saved["data"], "name": "Kit.vcswatches"}));
    assert_eq!((&loaded["count"], &loaded["warnings"]), (&json!(1), &json!([])));

    let dir = vectorcraft_testkit::TempDir::new("swatchlib-patterns-ghost");
    use_folder(&mut s, &dir);
    let bytes = run(&mut s, "document.serialize", json!({}))["dataBase64"].clone();
    let loaded = run(&mut s, "swatch.library.load", json!({"dataBase64": bytes, "name": "Ghosts.vectorcraft"}));
    let copy = run(&mut s, "swatch.library.copyToUser", json!({"library": loaded["library"]}));
    assert_eq!((&copy["copied"], &copy["warning"]), (&json!(true), &json!(warning)));
    assert_eq!(copy["count"].as_u64(), loaded["count"].as_u64().map(|n| n - 1));
}
