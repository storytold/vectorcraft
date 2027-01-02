//! Effect › SVG Filters (`svgFilter.*`): the filters a document holds, applying one as a live
//! `svg.filter` effect, and what SVG export and the native format keep of them.

use serde_json::{Value, json};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap()
}

fn err(s: &mut Session, id: &str, p: Value) -> String {
    s.execute(id, &p).unwrap_err().to_string()
}

fn rect(s: &mut Session, x: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30}))["id"].as_u64().unwrap())
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn names(s: &mut Session) -> Vec<String> {
    run(s, "svgFilter.list", json!({}))["filters"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect()
}

const BLUR: &str = r#"<filter id="Soft"><feGaussianBlur stdDeviation="2"/></filter>"#;
const SHIFT: &str = r#"<filter id="Shift"><feOffset dx="3" dy="3"/></filter>"#;

#[test]
fn byte_import_keeps_svg_encodings_and_uses_one_undo_step() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><filter id="café"><feOffset dx="3"/></filter></svg>"#;
    let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(svg.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    let latin1: Vec<u8> = format!("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>{svg}").chars().map(|c| c as u8).collect();
    for bytes in [svg.as_bytes().to_vec(), utf16, latin1] {
        let mut s = session();
        let out = run(&mut s, "svgFilter.import", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)}));
        assert_eq!(out["added"], json!(["café"]));
        assert_eq!(names(&mut s), ["café"]);
        assert_eq!(steps(&s), 1);
        run(&mut s, "edit.undo", json!({}));
        assert!(names(&mut s).is_empty());
    }
}

/// The encoding an XML declaration names is that of a file's bytes. SVG given as text stays as it is.
#[test]
fn import_reads_bytes_in_the_named_encoding_and_keeps_text() {
    let svg = |name: &str| {
        format!(
            "<?xml version='1.0' encoding='windows-1253'?><svg xmlns='http://www.w3.org/2000/svg'><filter id='{name}'><feOffset dx='3'/></filter></svg>"
        )
    };
    let file = |name: &[u8]| {
        let (start, end) = svg("@").split_once('@').map(|(start, end)| (start.to_owned(), end.to_owned())).unwrap();
        json!({"dataBase64": vectorcraft_format::base64_encode(&[start.as_bytes(), name, end.as_bytes()].concat())})
    };
    for (given, name, warned) in [
        (json!({"svg": svg("caf\u{e9}")}), "caf\u{e9}", 0),
        (json!({"svg": format!("\u{feff}{}", svg("caf\u{e9}"))}), "caf\u{e9}", 0),
        (file(b"\xc1\xe1"), "\u{391}\u{3b1}", 0),
        (file(b"\xc1\xaa"), "\u{391}\u{fffd}", 1),
    ] {
        let out = run(&mut session(), "svgFilter.import", given);
        assert_eq!(out["added"], json!([name]));
        let warnings = out["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("U+FFFD")).count(), warned, "{warnings:?}");
    }
}

#[test]
fn byte_import_refuses_invalid_oversized_and_compressed_files_without_an_edit() {
    let mut s = session();
    assert!(err(&mut s, "svgFilter.import", json!({"dataBase64": "!"})).contains("dataBase64"));
    assert!(err(&mut s, "svgFilter.import", json!({"dataBase64": 3})).contains("must be a string"));
    let mut inline = "é".repeat(8 << 20);
    inline.push(' ');
    assert!(err(&mut s, "svgFilter.import", json!({"svg": inline})).contains("larger than 16777216 bytes"));
    assert!(names(&mut s).is_empty());
    assert_eq!(steps(&s), 0);
    for bytes in [vec![0xff], vec![b' '; (16 << 20) + 1], vectorcraft_svg::compress("<svg/>")] {
        assert!(s.execute("svgFilter.import", &json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)})).is_err());
        assert!(names(&mut s).is_empty());
        assert_eq!(steps(&s), 0);
    }
}

#[test]
fn filters_are_defined_edited_and_deleted_in_one_undo_step_each() {
    let mut s = session();
    assert_eq!(run(&mut s, "svgFilter.list", json!({}))["filters"], json!([]));
    assert_eq!(run(&mut s, "svgFilter.define", json!({"xml": format!(" {BLUR} ")}))["name"], "Soft");
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    assert_eq!(names(&mut s), ["Soft", "Shift"], "in the order they were added");
    assert_eq!(run(&mut s, "svgFilter.list", json!({}))["filters"][0]["xml"], BLUR, "the XML trimmed");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(names(&mut s), ["Soft"], "one step");
    run(&mut s, "edit.redo", json!({}));
    // A name another filter has is refused; replace edits one in place, and it keeps its name.
    assert!(err(&mut s, "svgFilter.define", json!({"xml": BLUR})).contains("already has an SVG filter named \"Soft\""));
    let renamed = r#"<filter id="Softer"><feGaussianBlur stdDeviation="4"/></filter>"#;
    run(&mut s, "svgFilter.define", json!({"xml": renamed, "replace": "Soft"}));
    assert_eq!(names(&mut s), ["Soft", "Shift"]);
    assert!(err(&mut s, "svgFilter.define", json!({"xml": SHIFT, "replace": "Nope"})).contains("no SVG filter named \"Nope\""));
    // The same filter again changes nothing and makes no undo step.
    let before = steps(&s);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT, "replace": "Shift"}));
    assert_eq!(steps(&s), before);
    assert_eq!(run(&mut s, "svgFilter.delete", json!({"name": "Soft"}))["filters"].as_array().unwrap().len(), 1);
    assert!(err(&mut s, "svgFilter.delete", json!({"name": "Soft"})).contains("no SVG filter named"));
    assert!(err(&mut s, "svgFilter.delete", json!({"name": " "})).contains("give `name`"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(names(&mut s), ["Soft", "Shift"]);
}

#[test]
fn define_refuses_what_is_not_one_filter() {
    let mut s = session();
    for (p, why) in [
        (json!({}), "give `xml`"),
        (json!({"xml": 3}), "`xml` must be a string"),
        (json!({"xml": "<filter><feOffset/></filter>"}), "needs an id"),
        (json!({"xml": "<filter id=\"a\"/>"}), "no primitives"),
        (json!({"xml": "<g/>"}), "give one <filter> element"),
        (json!({"xml": SHIFT, "replace": 1}), "`replace` must be a string"),
    ] {
        let e = err(&mut s, "svgFilter.define", p.clone());
        assert!(e.contains(why), "{p}: {e}");
    }
    assert_eq!(steps(&s), 0, "nothing recorded");
}

#[test]
fn a_document_holds_at_most_64_filters() {
    let mut s = session();
    for i in 0..64 {
        run(&mut s, "svgFilter.define", json!({"xml": format!("<filter id=\"f{i}\"><feOffset/></filter>")}));
    }
    assert!(err(&mut s, "svgFilter.define", json!({"xml": SHIFT})).contains("at most 64 SVG filters"));
    run(&mut s, "svgFilter.define", json!({"xml": "<filter id=\"g0\"><feOffset dx=\"1\"/></filter>", "replace": "f0"}));
    assert_eq!(names(&mut s).len(), 64, "a replacement still fits");
}

#[test]
fn import_adds_the_files_filters_it_does_not_have() {
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><defs>{BLUR}<filter id=\"Shift\"><feOffset dx=\"9\"/></filter><filter id=\"Bad\"/></defs><rect width=\"1\" height=\"1\"/></svg>"
    );
    let path = std::env::temp_dir().join(format!("vc-svgfilters-{}.svg", std::process::id()));
    std::fs::write(&path, &svg).unwrap();
    let r = run(&mut s, "svgFilter.import", json!({"path": path.to_string_lossy()}));
    std::fs::remove_file(&path).ok();
    assert_eq!(r["added"], json!(["Soft"]));
    assert_eq!(r["skipped"], 2, "a name the document has, and a filter without primitives");
    assert_eq!(names(&mut s), ["Shift", "Soft"]);
    assert_eq!(run(&mut s, "svgFilter.list", json!({}))["filters"][0]["xml"], SHIFT, "the document's own filter stays");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(names(&mut s), ["Shift"], "one step");
    // Nothing new: no undo step.
    let before = steps(&s);
    assert_eq!(run(&mut s, "svgFilter.import", json!({"svg": "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"}))["added"], json!([]));
    assert_eq!(steps(&s), before);
    assert!(err(&mut s, "svgFilter.import", json!({"svg": "<svg"})).contains("isn't valid SVG"));
    // Read with SVG import's limits: elements nested past them are refused before parsing.
    let deep = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{}{BLUR}{}</svg>", "<g>".repeat(5000), "</g>".repeat(5000));
    let e = vectorcraft_testkit::with_stack(1 << 20, || err(&mut session(), "svgFilter.import", json!({"svg": deep})));
    assert!(e.contains("isn't valid SVG"), "{e}");
    assert!(err(&mut s, "svgFilter.import", json!({})).contains("give `path`"));
    let svg_text = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{BLUR}</svg>");
    assert!(err(&mut s, "svgFilter.import", json!({"path": 3, "svg": svg_text})).contains("`path` must be a string"));
    assert!(err(&mut s, "svgFilter.import", json!({"svg": ["x"]})).contains("`svg` must be a string"));
    assert!(err(&mut s, "svgFilter.delete", json!({"name": 3})).contains("`name` must be a string"));
    let svgz = std::env::temp_dir().join(format!("vc-svgfilters-{}.svgz", std::process::id()));
    std::fs::write(&svgz, vectorcraft_svg::compress(&format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{BLUR}</svg>"))).unwrap();
    let e = err(&mut s, "svgFilter.import", json!({"path": svgz.to_string_lossy()}));
    std::fs::remove_file(&svgz).ok();
    assert!(e.contains("not SVGZ"), "{e}");
    let missing = std::env::temp_dir().join("vc-no-such-svgfilter-file (1).svg");
    assert!(s.execute("svgFilter.import", &json!({"path": missing.to_string_lossy()})).is_err());
}

#[test]
fn apply_adds_the_filter_as_a_live_effect_in_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let b = rect(&mut s, 50.0);
    run(&mut s, "svgFilter.define", json!({"xml": BLUR}));
    let before = steps(&s);
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let r = run(&mut s, "svgFilter.apply", json!({"name": "Soft"}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 2);
    assert_eq!(steps(&s), before + 1, "one step for both objects");
    for id in [a, b] {
        let fx = s.doc().unwrap().doc.node(id).unwrap().appearance.effects.clone();
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].id, "svg.filter");
        assert_eq!((fx[0].params["name"].as_str(), fx[0].params["xml"].as_str()), (Some("Soft"), Some(BLUR)));
    }
    run(&mut s, "svgFilter.delete", json!({"name": "Soft"}));
    assert!(err(&mut s, "svgFilter.apply", json!({"name": "Soft"})).contains("no SVG filter named"));
    assert!(err(&mut s, "svgFilter.apply", json!({})).contains("give `name`"));
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(s.execute("svgFilter.apply", &json!({"name": "Shift"})).is_err(), "nothing selected");
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [b.0]}));
    assert_eq!(s.doc().unwrap().doc.node(b).unwrap().appearance.effects.len(), 2, "given ids, nothing selected");
}

/// The xml the first effect of `id` draws with.
fn drawn(s: &Session, id: NodeId) -> Value {
    s.doc().unwrap().doc.node(id).unwrap().appearance.effects[0].params["xml"].clone()
}

const SHIFT_MORE: &str = r#"<filter id="Shift"><feOffset dx="9" dy="9"/></filter>"#;

/// Objects name the document's filter: an edit changes what every one of them draws, in one undo
/// step, and a later application takes the edited filter.
#[test]
fn editing_a_filter_changes_every_object_that_uses_it() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let b = rect(&mut s, 50.0);
    let c = rect(&mut s, 90.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0, b.0]}));
    let before = steps(&s);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT_MORE, "replace": "Shift"}));
    assert_eq!(steps(&s), before + 1);
    assert_eq!((drawn(&s, a), drawn(&s, b)), (json!(SHIFT_MORE), json!(SHIFT_MORE)));
    // One undo puts both back.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((drawn(&s, a), drawn(&s, b)), (json!(SHIFT), json!(SHIFT)));
    run(&mut s, "edit.redo", json!({}));
    // Applied after the edit: the edited filter.
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [c.0]}));
    assert_eq!(drawn(&s, c), json!(SHIFT_MORE));
    // An edit whose code names another id keeps the filter's name.
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="Renamed"><feOffset dx="1"/></filter>"#, "replace": "Shift"}));
    assert_eq!(names(&mut s), ["Shift"]);
    assert_eq!(drawn(&s, a), json!(r#"<filter id="Shift"><feOffset dx="1"/></filter>"#));
}

/// Deleting a filter that objects use leaves their effects, which draw nothing until a filter of
/// that name exists again.
#[test]
fn deleting_a_filter_in_use_leaves_the_effect_drawing_nothing() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    run(&mut s, "svgFilter.delete", json!({"name": "Shift"}));
    let fx = s.doc().unwrap().doc.node(a).unwrap().appearance.effects.clone();
    assert_eq!((fx.len(), fx[0].params["name"].as_str()), (1, Some("Shift")), "the effect stays, named");
    assert!(vectorcraft_render::effects::raster_effects(&fx).is_empty(), "drawn without the filter");
    // Imported again: the effect draws with it.
    run(&mut s, "svgFilter.import", json!({"svg": format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{SHIFT_MORE}</svg>")}));
    assert_eq!(drawn(&s, a), json!(SHIFT_MORE));
}

/// The `(name, xml)` of every `svg.filter` effect on the document's objects.
fn filter_effects(s: &Session) -> Vec<(String, String)> {
    let mut out = vec![];
    s.doc().unwrap().doc.walk(|n| {
        for e in n.appearance.effects.iter().filter(|e| e.id == vectorcraft_render::effects::SVG_FILTER) {
            out.push((e.params["name"].as_str().unwrap().to_string(), e.params["xml"].as_str().unwrap().to_string()));
        }
    });
    out
}

/// Pasted art whose filter has a name the document gives another filter keeps its own filter
/// under a free name, so editing or deleting the document's filter leaves it alone. Pasted back
/// into the document it came from, it takes the document's filter as it is now.
#[test]
fn pasted_art_keeps_a_filter_another_of_its_name_would_replace() {
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{SHIFT_MORE}</defs><rect width="30" height="30" filter="url(#Shift)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let pasted = filter_effects(&s);
    assert_eq!(pasted.len(), 1);
    assert_eq!(pasted[0].0, "Shift 2", "renamed: {pasted:?}");
    assert!(pasted[0].1.contains("id=\"Shift 2\"") && pasted[0].1.contains("dx=\"9\""), "its own filter: {pasted:?}");
    assert_eq!(names(&mut s), ["Shift"]);
    run(&mut s, "svgFilter.delete", json!({"name": "Shift"}));
    assert_eq!(filter_effects(&s), pasted, "the document's filter leaves it alone");
    // The same filter as the document's keeps its name.
    let mut t = session();
    run(&mut t, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{SHIFT}</defs><rect width="30" height="30" filter="url(#Shift)"/></svg>"#
    );
    run(&mut t, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut t, "edit.pasteInPlace", json!({}));
    assert_eq!(filter_effects(&t), [("Shift".to_string(), SHIFT.to_string())]);
    // Copied, then the filter edited: pasted back, the copy draws the edited filter.
    let mut u = session();
    let a = rect(&mut u, 10.0);
    run(&mut u, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut u, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    run(&mut u, "select.set", json!({"ids": [a.0]}));
    run(&mut u, "edit.copy", json!({}));
    run(&mut u, "svgFilter.define", json!({"xml": SHIFT_MORE, "replace": "Shift"}));
    run(&mut u, "edit.pasteInPlace", json!({}));
    let both = filter_effects(&u);
    assert_eq!(both, [("Shift".to_string(), SHIFT_MORE.to_string()), ("Shift".to_string(), SHIFT_MORE.to_string())]);
}

/// Pasted again, art whose filter was renamed takes the name the first paste gave it, so the
/// same filter does not come in under a new name each time.
#[test]
fn pasting_a_renamed_filter_again_reuses_its_name() {
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{SHIFT_MORE}</defs><rect width="30" height="30" filter="url(#Shift)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let pasted = filter_effects(&s);
    assert_eq!(pasted.len(), 2);
    assert_eq!(pasted[0], pasted[1], "{pasted:?}");
    assert_ne!(pasted[0].0, "Shift", "{pasted:?}");
}

/// A pasted filter at the size limit, which "Shift 2" would make too long to draw, keeps its own
/// definition under a free name no longer than its own (a free letter for a one-letter name), and
/// its id is that name.
#[test]
fn pasted_art_with_a_filter_at_the_size_limit_still_draws_when_renamed() {
    for (name, held, renamed) in [("Shift", SHIFT, "Shif"), ("S", r#"<filter id="S"><feOffset dx="3" dy="3"/></filter>"#, "a")] {
        let mut s = session();
        run(&mut s, "svgFilter.define", json!({"xml": held}));
        let (open, close) = (format!(r#"<filter id="{name}"><feOffset dx="9" dy="9" result=""#), r#""/></filter>"#);
        let big = format!("{open}{}{close}", "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - open.len() - close.len()));
        assert!(vectorcraft_render::effects::svg_filter::check(&big).is_ok());
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{big}</defs><rect width="30" height="30" filter="url(#{name})"/></svg>"#
        );
        run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
        run(&mut s, "edit.pasteInPlace", json!({}));
        let pasted = filter_effects(&s);
        assert_eq!(pasted.len(), 1);
        assert_eq!(pasted[0].0, renamed, "renamed: {}", pasted[0].0);
        assert_eq!(vectorcraft_render::effects::svg_filter::check(&pasted[0].1), Ok(renamed.to_string()), "the pasted filter draws under its name");
        assert!(pasted[0].1.contains("dx=\"9\""), "its own filter");
        assert_eq!(names(&mut s), [name]);
    }
}

/// A pasted filter is not renamed to a name an effect in the document already gives, even one whose
/// filter was deleted, so defining a filter of that name later changes only that effect.
#[test]
fn pasted_art_takes_no_name_the_documents_effects_use() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="Shift 2"><feOffset dx="1" dy="1"/></filter>"#}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift 2", "ids": [a.0]}));
    run(&mut s, "svgFilter.delete", json!({"name": "Shift 2"}));
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{SHIFT_MORE}</defs><rect width="30" height="30" filter="url(#Shift)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let names: Vec<String> = filter_effects(&s).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["Shift 2", "Shift 3"]);
}

/// A pasted filter is not renamed to a name an effect in a brush's art gives either.
#[test]
fn pasted_art_takes_no_name_the_documents_brushes_use() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="Shift 2"><feOffset dx="1" dy="1"/></filter>"#}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift 2", "ids": [a.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Fx"}));
    run(&mut s, "edit.clear", json!({"ids": [a.0]}));
    run(&mut s, "svgFilter.delete", json!({"name": "Shift 2"}));
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{SHIFT_MORE}</defs><rect width="30" height="30" filter="url(#Shift)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let names: Vec<String> = filter_effects(&s).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["Shift 3"]);
}

/// A pasted filter at the size limit with a one-letter name takes a free capital letter when every
/// lowercase letter and digit is in use.
#[test]
fn a_renamed_paste_takes_a_free_capital_letter() {
    let mut s = session();
    for n in ('a'..='z').chain('0'..='9') {
        run(&mut s, "svgFilter.define", json!({"xml": one_char_filter(n)}));
    }
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="S"><feOffset dx="3" dy="3"/></filter>"#}));
    let (open, close) = (r#"<filter id="S"><feOffset dx="9" dy="9" result=""#, r#""/></filter>"#);
    let big = format!("{open}{}{close}", "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - open.len() - close.len()));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{big}</defs><rect width="30" height="30" filter="url(#S)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let pasted = filter_effects(&s);
    assert_eq!(pasted.len(), 1);
    assert_eq!(pasted[0].0, "A");
    assert_eq!(vectorcraft_render::effects::svg_filter::check(&pasted[0].1), Ok("A".to_string()));
    assert!(pasted[0].1.contains("dx=\"9\""), "its own filter");
}

/// A filter named `n`, with the characters a quoted attribute value cannot hold escaped.
fn one_char_filter(n: char) -> String {
    let id = match n {
        '"' => "&quot;".to_string(),
        '&' => "&amp;".to_string(),
        '<' => "&lt;".to_string(),
        c => c.to_string(),
    };
    format!(r#"<filter id="{id}"><feOffset dx="1" dy="1"/></filter>"#)
}

/// A pasted filter at the size limit with a one-letter name takes a free punctuation character when
/// every letter and digit is in use.
#[test]
fn a_renamed_paste_takes_a_free_punctuation_character() {
    let mut s = session();
    for n in ('a'..='z').chain('0'..='9').chain('A'..='Z') {
        run(&mut s, "svgFilter.define", json!({"xml": one_char_filter(n)}));
    }
    let (open, close) = (r#"<filter id="S"><feOffset dx="9" dy="9" result=""#, r#""/></filter>"#);
    let big = format!("{open}{}{close}", "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - open.len() - close.len()));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{big}</defs><rect width="30" height="30" filter="url(#S)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let pasted = filter_effects(&s);
    assert_eq!(pasted.len(), 1);
    assert_eq!(pasted[0].0, "!");
    assert_eq!(vectorcraft_render::effects::svg_filter::check(&pasted[0].1), Ok("!".to_string()));
    assert!(pasted[0].1.contains("dx=\"9\""), "its own filter");
}

/// A pasted filter at the size limit with a one-letter name, when every free name it could take is
/// in use, is refused rather than pasted under the name of the document's filter.
#[test]
fn a_paste_with_no_free_name_for_its_filter_is_refused() {
    let mut s = session();
    for n in ('a'..='z').chain('0'..='9').chain('A'..='Z') {
        run(&mut s, "svgFilter.define", json!({"xml": one_char_filter(n)}));
    }
    // A document holds at most 64 filters: the other one-character names are taken by effects
    // whose filters were deleted.
    for n in ('!'..='~').filter(|c| !c.is_ascii_alphanumeric()) {
        let a = rect(&mut s, 10.0);
        let name = run(&mut s, "svgFilter.define", json!({"xml": one_char_filter(n)}))["name"].as_str().unwrap().to_string();
        assert_eq!(name, n.to_string());
        run(&mut s, "svgFilter.apply", json!({"name": name, "ids": [a.0]}));
        run(&mut s, "svgFilter.delete", json!({"name": name}));
    }
    let (open, close) = (r#"<filter id="S"><feOffset dx="9" dy="9" result=""#, r#""/></filter>"#);
    let big = format!("{open}{}{close}", "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - open.len() - close.len()));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{big}</defs><rect width="30" height="30" filter="url(#S)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    let (before, effects) = (steps(&s), filter_effects(&s).len());
    assert_eq!(effects, 32);
    assert!(err(&mut s, "edit.pasteInPlace", json!({})).contains("no free name"));
    assert_eq!(filter_effects(&s).len(), effects, "nothing pasted");
    assert_eq!(steps(&s), before);
}

/// A pasted filter whose name holds a tab, a line feed or a carriage return keeps those characters
/// in its id under its new name.
#[test]
fn a_renamed_paste_keeps_whitespace_characters_in_its_id() {
    for c in ["&#9;", "&#10;", "&#13;"] {
        let mut s = session();
        run(&mut s, "svgFilter.define", json!({"xml": format!(r#"<filter id="S{c}t"><feOffset dx="3" dy="3"/></filter>"#)}));
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="S{c}t"><feOffset dx="9" dy="9"/></filter></defs><rect width="30" height="30" filter="url(#S{c}t)"/></svg>"#
        );
        run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
        run(&mut s, "edit.pasteInPlace", json!({}));
        let pasted = filter_effects(&s);
        assert_eq!(pasted.len(), 1);
        assert_ne!(pasted[0].0, names(&mut s)[0], "renamed");
        assert_eq!(vectorcraft_render::effects::svg_filter::check(&pasted[0].1), Ok(pasted[0].0.clone()), "{c}: its id is its name");
    }
}

/// Art in a symbol's definition that uses a filter follows its edits too.
#[test]
fn a_symbols_art_follows_a_filter_edit() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "symbol.new", json!({"name": "Mark"}));
    let in_symbol = |s: &Session| {
        let mut xml = vec![];
        s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| xml.extend(n.appearance.effects.iter().map(|e| e.params["xml"].clone())));
        xml
    };
    assert_eq!(in_symbol(&s), [json!(SHIFT)]);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT_MORE, "replace": "Shift"}));
    assert_eq!(in_symbol(&s), [json!(SHIFT_MORE)]);
}

/// A graphic style that holds a filter follows its edits, so applying it later gives the edited
/// filter.
#[test]
fn a_graphic_style_follows_a_filter_edit() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let b = rect(&mut s, 50.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    run(&mut s, "graphicStyle.new", json!({"name": "Shifted", "id": a.0}));
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT_MORE, "replace": "Shift"}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Shifted", "ids": [b.0]}));
    assert_eq!(drawn(&s, b), json!(SHIFT_MORE));
}

/// An edited filter keeps its name, characters XML escapes included.
#[test]
fn an_edit_keeps_a_name_with_escaped_characters() {
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="a&amp;b"><feOffset/></filter>"#}));
    assert_eq!(names(&mut s), ["a&b"]);
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="x"><feOffset dx="2"/></filter>"#, "replace": "a&b"}));
    assert_eq!(names(&mut s), ["a&b"]);
}

#[test]
fn effect_apply_takes_a_filter_and_names_it_by_its_id() {
    let mut s = session();
    rect(&mut s, 10.0);
    let r = run(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": SHIFT}}));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.effects[0].params["name"], "Shift");
    assert!(err(&mut s, "effect.apply", json!({"effect": "svg.filter"})).contains("give `xml`"));
    for scale in [json!(0), json!(1001), json!("2")] {
        let e = err(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": SHIFT, "scale": scale}}));
        assert!(e.contains("`scale` must be a number"), "{scale}: {e}");
    }
    assert!(err(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": "<g/>"}})).contains("give one <filter> element"));
    assert!(err(&mut s, "effect.setParams", json!({"index": 0, "params": {"xml": "<filter/>"}})).contains("needs an id"));
    assert!(err(&mut s, "effect.setParams", json!({"index": 0, "params": {"scale": 0}})).contains("`scale` must be a number from 0.001"));
    assert!(err(&mut s, "effect.setParams", json!({"index": 0, "params": {"name": "Other"}})).contains("give `xml` with `name`"));
    // Another filter renames the effect.
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"xml": BLUR}}));
    let p = &s.doc().unwrap().doc.node(id).unwrap().appearance.effects[0].params;
    assert_eq!((p["name"].as_str(), p["xml"].as_str()), (Some("Soft"), Some(BLUR)));
}

/// An effect names the document's filter, so effect.apply and effect.setParams refuse XML that
/// differs from the document's filter of the same id, and take XML that matches it.
#[test]
fn effect_commands_refuse_another_definition_of_a_document_filter() {
    let mut s = session();
    rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": BLUR}));
    let other = r#"<filter id="Soft"><feGaussianBlur stdDeviation="9"/></filter>"#;
    let before = steps(&s);
    let e = err(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": other}}));
    assert!(e.contains("another SVG filter named \"Soft\""), "{e}");
    assert_eq!(steps(&s), before, "nothing recorded");
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": format!(" {BLUR} ")}}));
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "params": {"xml": SHIFT}}));
    let e = err(&mut s, "effect.setParams", json!({"index": 1, "params": {"xml": other}}));
    assert!(e.contains("another SVG filter named \"Soft\""), "{e}");
    run(&mut s, "effect.setParams", json!({"index": 1, "params": {"xml": BLUR}}));
}

/// An effect whose filter `check` refuses (put there by an opened file or a script, not by a
/// command) is neither drawn nor written to SVG.
#[test]
fn svg_export_leaves_out_a_filter_that_fails_the_check() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let bad = r#"<filter id="Bad"><feOffset/><script>alert(1)</script></filter>"#;
    assert!(err(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": bad}})).contains("<script>"));
    let effect = vectorcraft_doc::Effect { id: "svg.filter".into(), params: json!({"name": "Bad", "xml": bad}), visible: true };
    s.edit("Plant", |d, _| {
        d.node_mut(a).unwrap().appearance.effects.push(effect);
        Ok(())
    })
    .unwrap();
    let out = svg(&mut s);
    assert!(!out.contains("script") && !out.contains("<filter"), "{out}");
}

/// A user-space region in percentages is measured against what the filter runs on: SVG export keeps
/// the filter only when it runs on the object alone, and otherwise writes the object as an image.
#[test]
fn svg_export_keeps_a_measured_region_only_on_the_object_alone() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let measured = r#"<filter id="M" filterUnits="userSpaceOnUse" x="-50%" y="-50%" width="200%" height="200%"><feOffset dx="3"/></filter>"#;
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": measured}}));
    let alone = svg(&mut s);
    assert!(alone.contains("<feOffset dx=\"3\"/>") && !alone.contains("<image"), "{alone}");
    // On a second object, after a blur: an image.
    let mut t = session();
    let b = rect(&mut t, 10.0);
    run(&mut t, "effect.apply", json!({"effect": "blur.gaussian", "ids": [b.0], "params": {"radius": 1}}));
    run(&mut t, "effect.apply", json!({"effect": "svg.filter", "ids": [b.0], "params": {"xml": measured}}));
    let after = svg(&mut t);
    assert!(after.contains("<image") && !after.contains("<feOffset dx=\"3\""), "{after}");
}

/// SVG export keeps a filter live only in a user space SVG import stores again: `scale` 1000 with
/// `axes` that double it scales the user space 2000 times, past what import holds, so the object is
/// written as an image instead of a filter that would be left out when the file is opened.
#[test]
fn svg_export_writes_an_image_for_a_user_space_import_cannot_store() {
    let hue = r#"<filter id="Hue"><feColorMatrix type="hueRotate" values="90"/></filter>"#;
    for (scale, axes, live) in [(2.0, json!([2, 0, 0, 2]), true), (1000.0, json!([2, 0, 0, 2]), false)] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": hue, "scale": scale, "axes": axes}}));
        let out = svg(&mut s);
        assert_eq!((out.contains("<feColorMatrix"), out.contains("<image")), (live, !live), "scale {scale}: {out}");
        let (back, warnings) = vectorcraft_svg::import_with_report(&out).unwrap();
        assert!(warnings.is_empty(), "scale {scale}: {warnings:?}");
        let mut kept = 0;
        back.walk(|n| kept += n.appearance.effects.iter().filter(|e| e.id == "svg.filter").count());
        assert_eq!(kept, usize::from(live), "scale {scale}: {out}");
    }
}

/// SVG export writes a filter rebuilt from its filter elements and filter attributes, not the XML
/// the effect holds.
#[test]
fn svg_export_writes_the_filter_rebuilt() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    let noted = r#"<filter id="Noted" data-x="1"><!-- <script>x</script> --><desc>&lt;b&gt;note</desc><feOffset dx="3" dy="3" foo="bar"/></filter>"#;
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": noted}}));
    let out = svg(&mut s);
    assert!(out.contains("<feOffset dx=\"3\" dy=\"3\"/></filter>"), "{out}");
    assert!(!out.contains("script") && !out.contains("note") && !out.contains("data-x") && !out.contains("foo"), "{out}");
}

/// The filter's user space moves with the object: its `origin` follows a move.
#[test]
fn moving_the_object_moves_the_filters_origin() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": SHIFT, "origin": [3, 4]}}));
    run(&mut s, "object.move", json!({"ids": [a.0], "dx": 5, "dy": -2}));
    let p = &s.doc().unwrap().doc.node(a).unwrap().appearance.effects[0].params;
    assert_eq!(p["origin"], json!([8.0, 2.0]));
}

/// `axes` turns or skews the filter's user space; a move moves only its origin. Axes the effect
/// can't measure are refused.
#[test]
fn axes_turn_the_filters_user_space_and_bad_axes_are_refused() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": SHIFT, "axes": [0, 1, -1, 0]}}));
    run(&mut s, "object.move", json!({"ids": [a.0], "dx": 5, "dy": -2}));
    let p = &s.doc().unwrap().doc.node(a).unwrap().appearance.effects[0].params;
    assert_eq!((&p["axes"], &p["origin"]), (&json!([0, 1, -1, 0]), &json!([5.0, -2.0])));
    for axes in [json!([0, 0, 0, 0]), json!([1, 0, 0]), json!([1, 0, 0, "1"]), json!([1001, 0, 0, 1]), json!(null), json!("x")] {
        let e = err(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": SHIFT, "axes": axes}}));
        assert!(e.contains("`axes` must be [a, b, c, d]"), "{axes}: {e}");
    }
    assert!(err(&mut s, "effect.setParams", json!({"ids": [a.0], "index": 0, "params": {"axes": [0.01, 0, 0, 0.01]}})).contains("`axes` must be"));
}

#[test]
fn filters_survive_a_native_round_trip() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": BLUR}));
    run(&mut s, "svgFilter.apply", json!({"name": "Soft", "ids": [a.0]}));
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.svg_filters, doc.svg_filters);
    assert_eq!(back.node(a).unwrap().appearance.effects, doc.node(a).unwrap().appearance.effects);
}

/// A filter with a picture whose data URL is longer than 64 KB is applied, copied, pasted under a free name
/// and saved like a short one.
#[test]
fn a_filter_with_a_long_picture_is_kept_everywhere() {
    let mut png = vec![];
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    // Bytes after the end of a PNG file, which readers skip.
    png.resize(vectorcraft_doc::SvgFilter::MAX_XML, 0);
    let image = format!(r#"<feImage href="data:image/png;base64,{}"/>"#, vectorcraft_format::base64_encode(&png));
    let photo = |dx: u32| format!(r#"<filter id="Photo">{image}<feOffset dx="{dx}"/></filter>"#);
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": photo(1)}));
    run(&mut s, "svgFilter.apply", json!({"name": "Photo", "ids": [a.0]}));
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let other = photo(2);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{other}<rect width="30" height="30" filter="url(#Photo)"/></svg>"#
    );
    run(&mut s, "clipboard.importSvg", json!({"svg": svg}));
    run(&mut s, "edit.pasteInPlace", json!({}));
    let renamed = other.replacen("Photo", "Photo 2", 1);
    let doc = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(back.svg_filters, doc.svg_filters);
    s.doc_mut().unwrap().doc = std::sync::Arc::new(back);
    let held = filter_effects(&s);
    let expected = [("Photo", photo(1)), ("Photo", photo(1)), ("Photo 2", renamed)].map(|(name, xml)| (name.to_string(), xml));
    assert_eq!(
        held.iter().map(|(name, xml)| (name, xml.len())).collect::<Vec<_>>(),
        expected.iter().map(|(name, xml)| (name, xml.len())).collect::<Vec<_>>()
    );
    assert!(held == expected, "the filters are the same");
}

const RED: &str = r##"<filter id="Red"><feFlood flood-color="#ff0000"/><feComposite in2="SourceGraphic" operator="in"/></filter>"##;

/// A blue square with no stroke, 100 pt at (50, 50) in a 200 pt document.
fn blue_square() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = rect_at(&mut s, 50.0, 100.0);
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [id.0]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [id.0]}));
    (s, id)
}

fn rect_at(s: &mut Session, at: f64, size: f64) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": at, "y": at, "width": size, "height": size}))["id"].as_u64().unwrap())
}

fn render(s: &Session) -> vectorcraft_render::Rendered {
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

#[test]
fn the_canvas_and_pdf_draw_the_filter() {
    let (mut s, id) = blue_square();
    assert_eq!(&render(&s).pixel(100, 100)[..3], &[0, 0, 255]);
    run(&mut s, "svgFilter.define", json!({"xml": RED}));
    run(&mut s, "svgFilter.apply", json!({"name": "Red", "ids": [id.0]}));
    let r = render(&s);
    assert_eq!(&r.pixel(100, 100)[..3], &[255, 0, 0], "the flood, cut to the square");
    assert_eq!(r.pixel(20, 20), render(&session_without_art()).pixel(20, 20), "outside the square: nothing");
    // PDF writes the effected square as an image that reads back as the canvas shows it.
    let doc = s.doc().unwrap().doc.clone();
    let out = crate::cmd::rasterfx::export_pdf_with_report(&doc, &Default::default()).unwrap();
    let back = vectorcraft_pdf::import(&out.bytes).unwrap();
    let again = vectorcraft_render::Renderer::new().render_region(&back, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    let px = again.pixel(100, 100);
    assert!(px[0] > 240 && px[1] < 15 && px[2] < 15, "{px:?}");
}

/// An SVG glow from the art's own colors (its blur merged under it), on art a fraction of a point
/// wide, stays an SVG filter on import, and drawn at 30 pixels a point the art keeps its own
/// pixels although the filter runs at the document's 72 ppi raster effects resolution.
#[test]
fn imported_glow_keeps_the_art_sharp_when_zoomed_in() {
    let src = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><filter id="glow" x="-20%" y="-40%" width="140%" height="180%"><feGaussianBlur stdDeviation="0.18" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter><g filter="url(#glow)"><rect x="5.25" y="5" width="0.5" height="4" fill="#ffdca6"/></g></svg>"##;
    let (doc, warnings) = vectorcraft_svg::import_with_report(src).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut kept = 0;
    doc.walk(|n| kept += n.appearance.effects.iter().filter(|e| e.id == "svg.filter").count());
    assert_eq!((kept, doc.raster_effects_ppi), (1, 72.0));
    let r = vectorcraft_render::Renderer::new().render_region(&doc, craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0), 30.0, true);
    assert_eq!(&r.pixel(165, 210)[..3], &[0xff, 0xdc, 0xa6], "the bar's own color at 5.5 pt");
    // The filter's region ends at 5.85 pt.
    let glow = r.pixel(174, 210);
    assert!(glow[..3] != [0xff, 0xdc, 0xa6] && glow[..3] != [255, 255, 255], "the glow beside the bar at 5.8 pt: {glow:?}");
}

fn session_without_art() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

/// The SVG `document.serialize` writes.
fn svg(s: &mut Session) -> String {
    run(s, "document.serialize", json!({"format": "svg"}))["text"].as_str().unwrap().to_string()
}

/// SVG export writes the filter listed before a Transform effect that makes copies on the object and
/// on each copy, all as vector art, and import reads each one back. Expand Appearance leaves no
/// effects on them.
#[test]
fn each_copy_of_a_transform_effect_exports_and_expands_with_its_own_filter() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": SHIFT}}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [a.0], "params": {"moveV": 40, "copies": 1}}));
    let out = svg(&mut s);
    assert_eq!(out.matches("filter=\"url(#").count(), 2, "{out}");
    assert!(!out.contains("<image"), "the copies stay vector art: {out}");
    let (back, warnings) = vectorcraft_svg::import_with_report(&out).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut kept = 0;
    back.walk(|n| kept += n.appearance.effects.iter().filter(|e| e.id == "svg.filter").count());
    assert_eq!(kept, 2, "{out}");
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    run(&mut s, "effect.expandAppearance", json!({}));
    let mut left = 0;
    s.doc().unwrap().doc.walk(|n| left += n.appearance.effects.len());
    assert_eq!(left, 0);
}

#[test]
fn svg_export_writes_the_filter_when_it_is_the_last_effect() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    let out = svg(&mut s);
    assert!(out.contains("<feOffset dx=\"3\" dy=\"3\"/></filter>"), "{out}");
    assert!(out.contains("<g filter=\"url(#"), "{out}");
    assert!(!out.contains("<image"), "the object stays vector art: {out}");
    // SVG import reads it back as the same filter.
    let (back, warnings) = vectorcraft_svg::import_with_report(&out).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut kept = vec![];
    back.walk(|n| kept.extend(n.appearance.effects.iter().filter(|e| e.id == "svg.filter").cloned()));
    assert_eq!(kept.len(), 1);
    assert!(kept[0].params["xml"].as_str().unwrap().ends_with("<feOffset dx=\"3\" dy=\"3\"/></filter>"), "{kept:?}");
    // SVG Tiny 1.2 has no filters: the object is written as an image.
    let tiny = run(&mut s, "document.export", json!({"format": "svg", "profile": "tiny12"}));
    let tiny = String::from_utf8(vectorcraft_format::base64_decode(tiny["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(tiny.contains("<image") && !tiny.contains("<filter"), "{tiny}");
    // An artboard away from the origin: the object keeps the document's coordinates, which the
    // filter's user space measures, in a group that moves it.
    let user = r#"<filter id="Here" filterUnits="userSpaceOnUse" x="0" y="0" width="60" height="60"><feOffset dx="1"/></filter>"#;
    let mut t = session();
    run(&mut t, "artboard.setProps", json!({"index": 0, "x": 5, "y": 5}));
    let b = rect(&mut t, 10.0);
    run(&mut t, "effect.apply", json!({"effect": "svg.filter", "ids": [b.0], "params": {"xml": user}}));
    let moved = svg(&mut t);
    let at = moved.find("<g transform=\"matrix(1 0 0 1 -5 -5)\">").unwrap_or_else(|| panic!("{moved}"));
    assert!(moved[at..].contains("10"), "the object in document coordinates: {moved}");
    assert!(!moved[at..].contains(" 5 5 ") && moved.contains("x=\"0\" y=\"0\" width=\"60\""), "the filter as written: {moved}");
    // Opened again, the filter's user space starts where the group places it.
    let (back, warnings) = vectorcraft_svg::import_with_report(&moved).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut kept = vec![];
    back.walk(|n| kept.extend(n.appearance.effects.iter().filter(|e| e.id == "svg.filter").cloned()));
    assert_eq!(kept.len(), 1, "{moved}");
    assert_eq!(kept[0].params["origin"], json!([-5.0, -5.0]));
    assert!(err(&mut t, "effect.setParams", json!({"ids": [b.0], "index": 0, "params": {"origin": [1]}})).contains("`origin` must be [x, y]"));
    // An effect after it: the object is drawn as an image.
    run(&mut s, "effect.apply", json!({"effect": "blur.gaussian", "ids": [a.0], "params": {"radius": 1}}));
    let out = svg(&mut s);
    assert!(out.contains("<image"), "{out}");
    assert!(!out.contains("<feOffset dx=\"3\""), "{out}");
}

/// A filter at the size limit whose written form, with the id SVG export gives it, would be longer
/// than SVG import reads is exported as an image, which opens again as the canvas draws it.
#[test]
fn svg_export_draws_a_filter_too_long_to_read_back_as_an_image() {
    let (mut s, id) = blue_square();
    let (open, close) =
        (r##"<filter id="r"><feFlood flood-color="#ff0000" result=""##, r#""/><feComposite in2="SourceGraphic" operator="in"/></filter>"#);
    let xml = format!("{open}{}{close}", "a".repeat(vectorcraft_doc::SvgFilter::MAX_XML - open.len() - close.len()));
    run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [id.0], "params": {"xml": xml}}));
    assert_eq!(&render(&s).pixel(100, 100)[..3], &[255, 0, 0]);
    let out = svg(&mut s);
    assert!(out.contains("<image") && !out.contains("<filter"), "{} bytes", out.len());
    let (back, warnings) = vectorcraft_svg::import_with_report(&out).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let again = vectorcraft_render::Renderer::new().render_region(&back, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    let px = again.pixel(100, 100);
    assert!(px[0] > 240 && px[1] < 15 && px[2] < 15, "{px:?}");
}

/// A filter SVG 1.1 can't hold (a blend mode SVG 1.1 lacks) is exported as an image, as the canvas
/// draws it; an SVG 1.1 one stays a filter.
#[test]
fn svg_export_draws_a_filter_svg_1_1_lacks_as_an_image() {
    for (mode, image) in [("overlay", true), ("multiply", false)] {
        let mut s = session();
        let a = rect(&mut s, 10.0);
        let xml = format!(r#"<filter id="B"><feFlood flood-color="red"/><feBlend in2="SourceGraphic" mode="{mode}"/></filter>"#);
        run(&mut s, "effect.apply", json!({"effect": "svg.filter", "ids": [a.0], "params": {"xml": xml}}));
        let out = svg(&mut s);
        assert_eq!((out.contains("<image"), out.contains("<feBlend")), (image, !image), "{mode}: {out}");
    }
}

/// The `defaults` of `svgFilter.list`: each one's name and whether the document holds it.
fn defaults(s: &mut Session) -> Vec<(String, bool)> {
    let listed = run(s, "svgFilter.list", json!({}))["defaults"].as_array().cloned().unwrap_or_default();
    listed.iter().map(|f| (f["name"].as_str().unwrap().to_string(), f["inDocument"].as_bool().unwrap())).collect()
}

/// Every document lists the default filters without holding them; applying one adds the effect and
/// the document's copy in one undo step.
#[test]
fn a_default_filter_is_listed_and_copied_into_the_document_when_applied() {
    use vectorcraft_render::effects::svg_filter::defaults::DEFAULT_FILTERS;
    let mut s = session();
    let listed = defaults(&mut s);
    assert_eq!(listed.len(), DEFAULT_FILTERS.len());
    assert!(listed.iter().all(|(_, held)| !held), "a new document holds none of them");
    assert!(names(&mut s).is_empty());
    let soft = DEFAULT_FILTERS.iter().find(|f| f.name == "Soft Shadow").unwrap();
    assert_eq!(run(&mut s, "svgFilter.list", json!({}))["defaults"][2], json!({"name": "Soft Shadow", "xml": soft.xml, "inDocument": false}));
    let (a, b) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let before = steps(&s);
    let r = run(&mut s, "svgFilter.apply", json!({"name": "Soft Shadow"}));
    assert_eq!((r["ids"].as_array().unwrap().len(), &r["index"]), (2, &json!(0)));
    assert_eq!(steps(&s), before + 1, "the effect and the copy are one step");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "SVG Filter");
    assert_eq!(names(&mut s), ["Soft Shadow"]);
    assert_eq!(drawn(&s, a), json!(soft.xml));
    assert!(defaults(&mut s).contains(&("Soft Shadow".to_string(), true)));
    // Applied again, the document's copy is the filter: nothing more is added.
    run(&mut s, "svgFilter.apply", json!({"name": "Soft Shadow", "ids": [a.0]}));
    assert_eq!(names(&mut s), ["Soft Shadow"]);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(names(&mut s).is_empty(), "undo takes the copy back with the effect");
    assert!(s.doc().unwrap().doc.node(a).unwrap().appearance.effects.is_empty());
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((names(&mut s), drawn(&s, b)), (vec!["Soft Shadow".to_string()], json!(soft.xml)));
    // Nothing to apply it to: no copy and no step.
    let mut s = session();
    assert!(s.execute("svgFilter.apply", &json!({"name": "Glow"})).is_err(), "nothing selected");
    assert!(names(&mut s).is_empty());
    assert_eq!(steps(&s), 0);
    assert!(err(&mut s, "svgFilter.apply", json!({"name": "glow", "ids": []})).contains("no SVG filter named \"glow\""), "names match exactly");
}

/// With a full history, applying a default lets one old step go, as any edit does: the copy joins
/// the step that applied it, and one Undo takes both back.
#[test]
fn a_default_applied_with_a_full_history_is_still_one_step() {
    let mut s = session();
    s.active_mut().unwrap().history.limit = 3;
    let a = rect(&mut s, 10.0);
    rect(&mut s, 30.0);
    rect(&mut s, 50.0);
    assert_eq!(steps(&s), 3);
    run(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0]}));
    // The application takes one place in the history: only the oldest step went.
    assert_eq!(steps(&s), 3);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "SVG Filter");
    run(&mut s, "edit.undo", json!({}));
    assert!(names(&mut s).is_empty(), "the copy is undone with the effect");
    assert!(s.doc().unwrap().doc.node(a).unwrap().appearance.effects.is_empty());
}

/// Edit SVG Filter on a default saves the edited copy in the document under the default's name;
/// the document's filter then stands in the default's place, and deleting it lists the default again.
#[test]
fn an_edited_default_is_saved_in_the_document_and_delete_restores_the_default() {
    use vectorcraft_render::effects::svg_filter::defaults::default_filter;
    let mut s = session();
    let glow = default_filter("Glow").unwrap();
    // Saved with its own code: nothing to keep, and no undo step.
    run(&mut s, "svgFilter.define", json!({"xml": glow.xml, "replace": "Glow"}));
    assert_eq!((names(&mut s).len(), steps(&s)), (0, 0));
    let edited = r#"<filter id="Renamed"><feGaussianBlur stdDeviation="9"/></filter>"#;
    assert_eq!(run(&mut s, "svgFilter.define", json!({"xml": edited, "replace": "Glow"}))["name"], "Glow");
    assert_eq!((names(&mut s), steps(&s)), (vec!["Glow".to_string()], 1));
    assert_eq!(s.doc().unwrap().history.undo[0].label, "Edit SVG Filter");
    let kept = r#"<filter id="Glow"><feGaussianBlur stdDeviation="9"/></filter>"#;
    assert_eq!(run(&mut s, "svgFilter.list", json!({}))["filters"][0]["xml"], kept, "it keeps the default's name");
    // Applying the name now applies the document's filter.
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.apply", json!({"name": "Glow", "ids": [a.0]}));
    assert_eq!(drawn(&s, a), json!(kept));
    // Deleting the copy leaves the effect drawing nothing, as for any filter, and lists the default.
    run(&mut s, "svgFilter.delete", json!({"name": "Glow"}));
    assert_eq!(drawn(&s, a), json!(""));
    assert!(defaults(&mut s).contains(&("Glow".to_string(), false)));
    // The default itself is not deleted.
    let before = steps(&s);
    assert!(err(&mut s, "svgFilter.delete", json!({"name": "Glow"})).contains("is a default SVG filter"));
    assert!(err(&mut s, "svgFilter.delete", json!({"name": "Nope"})).contains("no SVG filter named"));
    assert_eq!(steps(&s), before);
    // Applied again, the default is copied back, and the object that named it draws with it.
    let b = rect(&mut s, 50.0);
    run(&mut s, "svgFilter.apply", json!({"name": "Glow", "ids": [b.0]}));
    assert_eq!((drawn(&s, a), drawn(&s, b)), (json!(glow.xml), json!(glow.xml)));
    assert_eq!(steps(&s), before + 2, "the rectangle and one step for the application");
    // A new filter may take a default's name the document does not hold.
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": r#"<filter id="Invert"><feOffset dx="1"/></filter>"#}));
    assert!(defaults(&mut s).contains(&("Invert".to_string(), true)));
    // An unknown name is still refused.
    assert!(err(&mut s, "svgFilter.define", json!({"xml": SHIFT, "replace": "Nope"})).contains("no SVG filter named \"Nope\""));
}

/// With `index`, the filter takes the place of an applied SVG filter, a default with its copy in
/// the same undo step; any other effect keeps its place.
#[test]
fn apply_with_an_index_replaces_an_applied_filter() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0]}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "ids": [a.0]}));
    let before = steps(&s);
    let r = run(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0], "index": 0, "item": null}));
    assert_eq!(r["ids"], json!([a.0]));
    assert_eq!(steps(&s), before + 1, "one step");
    let fx = s.doc().unwrap().doc.node(a).unwrap().appearance.effects.clone();
    assert_eq!((fx.len(), fx[0].params["name"].as_str(), fx[1].id.as_str()), (2, Some("Invert"), "stylize.feather"));
    assert_eq!(names(&mut s), ["Shift", "Invert"]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(names(&mut s), ["Shift"]);
    assert_eq!(s.doc().unwrap().doc.node(a).unwrap().appearance.effects[0].params["name"], "Shift");
    // Not an SVG filter, no effect there, or not an index: refused, and the default is not copied.
    let before = steps(&s);
    for (index, why) in [
        (json!(1), "applied SVG filter"),
        (json!(7), "applied SVG filter"),
        (json!("x"), "`index`"),
        (json!(-1), "`index`"),
        (json!(null), "`index`"),
    ] {
        let e = err(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0], "index": index, "item": null}));
        assert!(e.contains(why), "{index}: {e}");
    }
    assert_eq!((names(&mut s), steps(&s)), (vec!["Shift".to_string()], before));
}

/// The names of the SVG filters in the own effects of `id`, in order.
fn own_filters(s: &Session, id: NodeId) -> Vec<String> {
    let effects = &s.doc().unwrap().doc.node(id).unwrap().appearance.effects;
    effects.iter().map(|e| e.params["name"].as_str().unwrap().to_string()).collect()
}

/// Three rectangles: one with `Shift`, one with `Soft` and then `Shift`, one without effects.
fn shared_filter() -> (Session, [NodeId; 3]) {
    let mut s = session();
    run(&mut s, "svgFilter.define", json!({"xml": SHIFT}));
    run(&mut s, "svgFilter.define", json!({"xml": BLUR}));
    let [a, b, c] = [10.0, 20.0, 30.0].map(|x| rect(&mut s, x));
    for (id, name) in [(a, "Shift"), (b, "Soft"), (b, "Shift")] {
        run(&mut s, "svgFilter.apply", json!({"name": name, "ids": [id.0], "item": null}));
    }
    (s, [a, b, c])
}

/// With `aligned`, the filter at `index` of the first object is also replaced in an object that has it at another
/// index, and an object without it is left out, in one undo step with a default's copy. Without `aligned`, `index` is
/// each object's.
#[test]
fn an_aligned_apply_replaces_the_shared_filter_in_every_object() {
    let (mut s, [a, b, c]) = shared_filter();
    let before = s.doc().unwrap().doc.clone();
    let r = run(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0, b.0, c.0], "index": 0, "item": null, "aligned": true}));
    assert_eq!(r["ids"], json!([a.0, b.0]));
    assert_eq!((own_filters(&s, a), own_filters(&s, b)), (vec!["Invert".into()], vec!["Soft".into(), "Invert".into()]));
    assert!(own_filters(&s, c).is_empty());
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc == before, "one undo restores every object");

    run(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0, b.0, c.0], "index": 0, "item": null}));
    assert_eq!((own_filters(&s, a), own_filters(&s, b)), (vec!["Invert".into()], vec!["Invert".into(), "Shift".into()]));
}

/// The aligned rows are the first of `ids`' or the first selected object's, whatever is at the back.
#[test]
fn an_aligned_apply_reads_the_index_in_the_first_object() {
    for select in [false, true] {
        let (mut s, [a, b, _]) = shared_filter();
        let mut p = json!({"name": "Invert", "index": 1, "item": null, "aligned": true});
        if select {
            run(&mut s, "select.set", json!({"ids": [b.0, a.0]}));
        } else {
            p["ids"] = json!([b.0, a.0]);
        }
        run(&mut s, "svgFilter.apply", p);
        assert_eq!((own_filters(&s, a), own_filters(&s, b)), (vec!["Invert".into()], vec!["Soft".into(), "Invert".into()]), "by selection: {select}");
    }
}

/// On a fill's filters, `aligned` finds the equal fill: another fill at the same place keeps its own filter.
#[test]
fn an_aligned_apply_on_a_fill_finds_the_equal_fill() {
    let (mut s, [a, b, _]) = shared_filter();
    run(&mut s, "svgFilter.apply", json!({"name": "Shift", "ids": [a.0, b.0], "item": 0}));
    s.edit("Fill below", |d, _| {
        let items = &mut d.node_mut(b).unwrap().appearance.items;
        let mut below = items[0].clone();
        below.effects_mut()[0].params = json!({"name": "Soft", "xml": BLUR});
        items.insert(0, below);
        Ok(())
    })
    .unwrap();
    run(&mut s, "svgFilter.apply", json!({"name": "Invert", "ids": [a.0, b.0], "index": 0, "item": 0, "aligned": true}));
    let on = |id: NodeId, item: usize| s.doc().unwrap().doc.node(id).unwrap().appearance.items[item].effects()[0].params["name"].clone();
    assert_eq!((on(a, 0), on(b, 0), on(b, 1)), (json!("Invert"), json!("Soft"), json!("Invert")));
}

#[test]
fn apply_refuses_an_aligned_that_is_not_a_boolean() {
    let (mut s, [a, ..]) = shared_filter();
    let before = steps(&s);
    for index in [json!({}), json!({"index": 0})] {
        let mut p = json!({"name": "Invert", "ids": [a.0], "item": null, "aligned": "yes"});
        p.as_object_mut().unwrap().extend(index.as_object().unwrap().clone());
        let e = err(&mut s, "svgFilter.apply", p);
        assert!(e.contains("`aligned` must be"), "{e}");
    }
    assert_eq!(steps(&s), before);
}

/// A default needs room in the document: at 64 filters applying one is refused, and a filter the
/// document holds still applies.
#[test]
fn a_full_document_refuses_a_default_it_does_not_hold() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    for i in 0..64 {
        run(&mut s, "svgFilter.define", json!({"xml": format!("<filter id=\"f{i}\"><feOffset/></filter>")}));
    }
    let before = steps(&s);
    assert!(err(&mut s, "svgFilter.apply", json!({"name": "Glow", "ids": [a.0]})).contains("at most 64 SVG filters"));
    let edited = r#"<filter id="Glow"><feOffset dx="2"/></filter>"#;
    assert!(err(&mut s, "svgFilter.define", json!({"xml": edited, "replace": "Glow"})).contains("at most 64 SVG filters"));
    assert_eq!(steps(&s), before);
    assert!(s.doc().unwrap().doc.node(a).unwrap().appearance.effects.is_empty());
    run(&mut s, "svgFilter.apply", json!({"name": "f3", "ids": [a.0]}));
}

/// A default applied in one document is written to SVG as a filter and read back from the native
/// format with the document's copy.
#[test]
fn an_applied_default_survives_svg_export_and_a_native_round_trip() {
    let mut s = session();
    let a = rect(&mut s, 10.0);
    run(&mut s, "svgFilter.apply", json!({"name": "Grayscale", "ids": [a.0]}));
    let out = svg(&mut s);
    assert!(out.contains("<feColorMatrix") && out.contains("saturate"), "{out}");
    let (back, warnings) = vectorcraft_svg::import_with_report(&out).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(back.any_node(|n| n.appearance.effects.iter().any(|e| e.id == "svg.filter")), "SVG import reads the filter back");
    let doc = s.doc().unwrap().doc.clone();
    let again = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    assert_eq!(again.svg_filters, doc.svg_filters);
    assert_eq!(again.svg_filters[0].name, "Grayscale");
}
