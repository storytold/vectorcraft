//! Illustrator EPS, `.ai` and PDF files open from the editing data they carry: layers, groups,
//! names, hidden objects, artboards, colours and images as they were; what the reader doesn't read
//! yet opens as before, with a warning saying why.

use std::io::Write as _;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_testkit::ai;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use super::*;

include!("../../tests/support/cmd/fileio/tests_aiimport.rs");

/// A `.ai` save names the view's active artboard in its editing copy, else the one the document
/// opened on, else the first; the file read from that copy opens on it.
#[test]
fn an_ai_save_names_its_active_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let ids: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    let opts = LoadOptions { native: false, ..Default::default() };
    let active = |s: &mut Session, format: &str| {
        let cmd = if format == "ait" { "file.saveAsTemplate" } else { "file.saveCopy" };
        let saved = s.execute(cmd, &json!({"format": format})).unwrap();
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        let l = load::load_with(&format!("a.{format}"), &bytes, &opts).unwrap();
        assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
        assert_eq!(l.doc.artboards.len(), 3);
        l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id)).unwrap_or(0)
    };
    assert_eq!(active(&mut s, "ai"), 0);
    // The view's.
    s.doc_mut().unwrap().active_artboard = Some(ids[2]);
    assert_eq!((active(&mut s, "ai"), active(&mut s, "ait")), (2, 2));
    // The one the document opened on, when the view names none or an artboard it doesn't have.
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).opened_artboard = Some(ids[1]);
    for view in [None, Some(99)] {
        s.doc_mut().unwrap().active_artboard = view;
        assert_eq!(active(&mut s, "ai"), 1, "{view:?}");
    }
    // The view's first artboard over the one the document opened on.
    s.doc_mut().unwrap().active_artboard = Some(ids[0]);
    assert_eq!(active(&mut s, "ai"), 0);
    assert_eq!(s.doc().unwrap().doc.opened_artboard, Some(ids[1]), "the document is unchanged");
}

/// A `.ai` export (`document.serialize`, `document.export`, with or without `selectedOnly`) names
/// the view's active artboard in its editing copy, as a save does.
#[test]
fn an_ai_export_names_its_active_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let ids: Vec<u32> = s.doc().unwrap().doc.artboards.iter().map(|a| a.id).collect();
    s.doc_mut().unwrap().active_artboard = Some(ids[2]);
    let opts = LoadOptions { native: false, ..Default::default() };
    for (cmd, selected) in [("document.serialize", false), ("document.serialize", true), ("document.export", false)] {
        let out = s.execute(cmd, &json!({"format": "ai", "selectedOnly": selected})).unwrap();
        let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
        let l = load::load_with("a.ai", &bytes, &opts).unwrap();
        assert!(l.editing_data && !l.restored, "{cmd}: {:?}", l.warnings);
        let active = l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id));
        assert_eq!(active, Some(2), "{cmd} {selected}");
    }
    assert_eq!(s.doc().unwrap().doc.opened_artboard, None, "the document is unchanged");
}

#[test]
fn an_interactive_ai_open_can_choose_editable_layers_after_a_visual_mismatch() {
    // Two non-overlapping rectangles authored for this test, one in each part of the file.
    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(8.0, 8.0, 95.0, 92.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Editable artwork", &art));
    let mut bytes = ai::ai(&compressed(data.as_bytes()), "1 0 0 rg 105 8 87 84 re f");
    let params = json!({});
    let read = || super::read_for_open_asking("art.ai", &bytes, None, &params, false, false, true).unwrap();

    let mut pdf = read();
    assert!(pdf.has_editable_alternative());
    pdf.choose_editable_layers(false).unwrap();
    assert!(!names(&pdf.document().layers).iter().any(|name| name == "Editable artwork"));

    let mut editable = read();
    let headless = super::read_for_open("art.ai", &bytes, None, &params, false, false).unwrap();
    assert!(!headless.has_editable_alternative());
    assert!(!names(&headless.document().layers).iter().any(|name| name == "Editable artwork"));

    bytes.fill(0);
    editable.choose_editable_layers(true).unwrap();
    assert!(names(&editable.document().layers).iter().any(|name| name == "Editable artwork"));
}

/// The editable layers chosen for a `.ai` stay when the working CMYK space changes before the file opens. The file, whose
/// PDF part has a luminosity mask in CMYK, is decoded again for that, as the choice says.
#[test]
fn chosen_editable_layers_stay_after_a_change_of_the_cmyk_space() {
    use vectorcraft_color::cms;

    let art = format!("0 0 0 1 k\n{}f\n", ai::rect(8.0, 8.0, 95.0, 92.0));
    let data = ai::editing_data(200.0, 100.0, &ai::layer("Editable artwork", &art));
    let mask_art = "1 0 0 0 k 105 8 40 84 re f";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 200 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let group = format!("<< {form} /Length {} >>\nstream\n{mask_art}\nendstream", mask_art.len());
    // The resources of the page have the graphics state after their color spaces. Object 7 is the first extra one.
    // The transfer function is what turns the inks of the mask into grays as the file is read.
    let mask = "/Type /Mask /S /Luminosity /TR << /FunctionType 2 /Domain [0 1] /N 2 >> /G 7 0 R";
    let resources = &format!("/CS0 /DeviceRGB >> /ExtGState << /GS0 << /SMask << {mask} >> >>");
    let file = ai::ai_with_color_spaces(&compressed(data.as_bytes()), "/GS0 gs 1 0 0 rg 105 8 87 84 re f", resources, &[&group]);
    let under = |cmyk: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
    for editable in [false, true] {
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), || {
            let mut read = super::read_for_open_asking("art.ai", &file, None, &json!({}), false, false, true).unwrap();
            assert!(read.has_editable_alternative());
            read.choose_editable_layers(editable).unwrap();
            read
        });
        let chosen = names(&read.document().layers);
        assert_eq!(chosen.iter().any(|name| name == "Editable artwork"), editable, "{chosen:?}");
        load::DECODES.set(0);
        cms::with_active(under(cms::DEVICE_CMYK), || read.finish_read()).unwrap();
        assert_eq!(names(&read.document().layers), chosen);
        assert_eq!(load::DECODES.get(), 1, "decoded again, editable: {editable}");
    }
    // Where the layers are decoded again and only the PDF part can be read by then, the first read stays.
    let [part, layers] = [false, true].map(|trust_editing_data| {
        let opts = LoadOptions { trust_editing_data, ..Default::default() };
        load::load_with("art.ai", &file, &opts).unwrap()
    });
    let kept = [(&part, &part), (&part, &layers), (&layers, &part), (&layers, &layers)].map(|(again, first)| again.has_layers_of(first));
    assert_eq!(kept, [true, false, true, true]);
}

/// A `.ai` whose document data has a variable library opens with its variables, data sets, active
/// data set and lock, whether its layers are read or it comes in as its PDF part: `variable.list`
/// and `dataset.list` report them. A variable of unknown kind can't be bound. What of the library
/// can't be read is noted. With its layers read, the object a variable is bound to comes in bound,
/// and selecting a data set changes it; the bindings to objects the file doesn't have are noted.
#[test]
fn an_ai_file_opens_its_variable_library() {
    let library = ai::variable_library_data(&ai::sample_variable_sets("variableAndTypes", &[]));
    let square = format!("0 1 1 0 1 0 0 Xa\n{}f\n{}", ai::rect(10.0, 50.0, 40.0, 90.0), ai::named("path_x5F_1"));
    let notes = |r: &Value| {
        r["warnings"].as_array().map_or(vec![], |w| w.iter().filter(|w| w.as_str().unwrap().contains("variable")).cloned().collect::<Vec<_>>())
    };
    let skipped = |n: usize| {
        json!(format!("the file's variable bindings weren't all read (bindings skipped: {n}): those objects aren't bound to their variables"))
    };
    let check = |s: &mut Session, bound: usize| {
        let r = s.execute("variable.list", &json!({})).unwrap();
        assert_eq!(
            r,
            json!({"variables": [
                {"name": "v_text", "kind": "text", "bindings": 0},
                {"name": "v_visible", "kind": "visibility", "bindings": bound},
                {"name": "v_file", "kind": "image", "bindings": 0},
                {"name": "v_graph", "kind": "graph", "bindings": 0},
                {"name": "v_unbound", "kind": "unknown", "bindings": 0},
            ], "locked": true, "sort": {"by": "none", "descending": false}})
        );
        let r = s.execute("dataset.list", &json!({})).unwrap();
        assert_eq!(r["active"], "ds_two", "{r}");
        let names: Vec<&str> = r["datasets"].as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["ds_one", "ds_two", "ds_three"]);
        assert_eq!(
            r["datasets"][1]["values"],
            json!({"v_text": {"text": "line one\nline two & < é"}, "v_visible": {"visible": false}, "v_file": {"image": ai::SAMPLE_MISSING_FILE}})
        );
    };
    let mut s = Session::new();
    let layered = ai::editing_data(200.0, 100.0, &format!("{library}{}", ai::layer("Art", &square)));
    let file = ai::ai(&compressed(layered.as_bytes()), "1 0 0 rg 10 50 30 40 re f");
    let r = open(&mut s, "variables.ai", &file, json!({})).unwrap();
    assert_eq!(names(&s.doc().unwrap().doc.layers), ["Art"], "{r}");
    // The library's text and image variables are bound to objects the file doesn't have.
    assert_eq!(notes(&r), [skipped(2)], "{r}");
    check(&mut s, 1);
    let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    assert_eq!(s.doc().unwrap().doc.variables.objects_of("v_visible"), [id]);
    s.execute("dataset.select", &json!({"name": "ds_two"})).unwrap();
    assert!(!s.doc().unwrap().doc.node(id).unwrap().visible, "ds_two hides the square");
    s.execute("dataset.select", &json!({"name": "ds_one"})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().visible, "ds_one shows it");
    let e = s.execute("variable.bind", &json!({"variable": "v_unbound", "ids": [id.0]})).unwrap_err();
    assert!(e.to_string().contains("a variable of unknown kind can't be bound to objects"), "{e}");
    // Its layers can't be read (a symbol): it comes in as its PDF part, with the library and none
    // of its bindings.
    let symbols = ai::editing_data(200.0, 100.0, &format!("{library}{}", ai::layer("Art", "/SymbolInstance :\n(Dot) /SymbolRef ,\n;\n")));
    let r = open(&mut s, "symbols.ai", &ai::ai(&compressed(symbols.as_bytes()), ai::page_pdf()), json!({})).unwrap();
    assert!(r["warnings"].to_string().contains("PDF part"), "{r}");
    assert_eq!(notes(&r), [skipped(3)], "{r}");
    check(&mut s, 0);
    // A graph value that is text isn't read: the note says how many entries were left out.
    let graph = ai::xml_element("v_graph", &[], &[ai::xml_text(ai::XmlValue::Str("a,b"))]);
    let partly = ai::variable_library_data(&ai::sample_variable_sets("none", &[graph]));
    let layered = ai::editing_data(200.0, 100.0, &format!("{partly}{}", ai::layer("Art", &square)));
    let r = open(&mut s, "graph.ai", &ai::ai(&compressed(layered.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert_eq!(
        notes(&r),
        [json!("the file's variable library was partly read (entries skipped: 1): the Variables panel lists the rest"), skipped(2)],
        "{r}"
    );
    // Without a library, no note and no variables.
    let plain = ai::editing_data(200.0, 100.0, &ai::layer("Art", &square));
    let r = open(&mut s, "plain.ai", &ai::ai(&compressed(plain.as_bytes()), "1 0 0 rg 10 50 30 40 re f"), json!({})).unwrap();
    assert!(notes(&r).is_empty(), "{r}");
    assert_eq!(s.execute("variable.list", &json!({})).unwrap()["variables"], json!([]));
}

/// The data sets captured from a bound graph come back from a `.ai` save's editing copy with their
/// graph values: each redraws the graph with its data and then shows as holding what the graph does.
/// A variable library saved from the document holds the same graph data.
#[test]
fn an_ai_save_keeps_the_graph_values_of_its_data_sets() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let first = ",Sales,\"Costs, all\"\n\"North \"\"A\"\"\",1,2.5\nSouth,,-3\n";
    let second = ",Sales,\"Costs, all\"\n2024 é,10,20\n\"2025\",30,40\nTotal,40,60\n";
    let r = s.execute("graph.create", &json!({"type": "column", "x": 40, "y": 40, "width": 200, "height": 150, "csv": first})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("variable.define", &json!({"name": "Chart", "kind": "graph"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Chart", "ids": [id]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "First"})).unwrap();
    s.execute("graph.setData", &json!({"id": id, "csv": second})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Second"})).unwrap();
    let datasets = s.doc().unwrap().doc.variables.datasets.clone();
    let value = |csv: &str| Some(vectorcraft_doc::DataValue::Graph(csv.into()));
    assert_eq!([datasets[0].values.get("Chart").cloned(), datasets[1].values.get("Chart").cloned()], [value(first), value(second)]);

    let saved = s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let l = load_with("graph.ai", &bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
    assert_eq!(l.doc.variables.datasets, datasets);

    let mut t = Session::new();
    t.add_document(l.doc, None);
    let [graph] = t.doc().unwrap().doc.variables.objects_of("Chart")[..] else { panic!("one graph is bound to Chart") };
    let drawn = |t: &Session| t.doc().unwrap().doc.node(graph).unwrap().extras().graph.as_ref().map(|g| g.to_csv());
    for (row, (name, csv)) in [("First", first), ("Second", second)].into_iter().enumerate() {
        t.execute("dataset.select", &json!({"name": name})).unwrap();
        assert_eq!(drawn(&t).as_deref(), Some(csv));
        let listed = t.execute("dataset.list", &json!({})).unwrap();
        assert_eq!((&listed["active"], &listed["datasets"][row]["matches"]), (&json!(name), &json!(true)), "{listed}");
        assert_eq!(listed["datasets"][1 - row]["matches"], json!(false), "{listed}");
    }

    // The library reader leaves the line break at the end out.
    let library = s.execute("variable.saveLibrary", &json!({})).unwrap();
    s.execute("variable.loadLibrary", &json!({"xml": library["xml"]})).unwrap();
    for (set, csv) in s.doc().unwrap().doc.variables.datasets.iter().zip([first, second]) {
        assert_eq!(set.values.get("Chart").cloned(), value(csv.trim_end()), "{}", set.name);
    }
    assert_eq!(s.doc().unwrap().doc.variables.datasets.len(), 2);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_face_does_not_discard_an_imported_subset() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    // A package that a test beside this one makes keeps the fonts registered for any document, and
    // the fonts change for every session of the process when it lets go of them.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::a_document_folder_face_does_not_discard_an_imported_subset") {
        return;
    }
    let family = "Import Folder Precedence";
    let postscript = "ImportFolderPrecedence-Regular";
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(20.0, 0.0, 300.0, 650.0), 0.1);
    let build = |postscript: &str, chars: &[char]| {
        let info = FileFontInfo { family: family.into(), style: "Regular".into(), postscript: postscript.into(), ..Default::default() };
        let glyphs: Vec<_> = chars.iter().map(|&ch| FileGlyph { ch, outline: outline.clone(), advance: 400.0 }).collect();
        build_file_font(&info, &glyphs).unwrap()
    };
    // With an art box: a `.ai` page of type alone without one is the notice of a file saved
    // without its PDF part.
    let art = Some([0.0, 0.0, 100.0, 100.0]);
    let file = carried_font_pdf(CARRIED_FONT_TEXT, art, &typed_document(postscript), &build(postscript, &['H', 'i']), &"400 ".repeat(95), postscript);
    let dir = vectorcraft_testkit::temp_dir("import-font-folder-precedence");
    let db = FontDb::global();
    // Open documents count their font users from 1.
    let user = u64::MAX;
    let opts = LoadOptions::default();
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    for name in [postscript, "ImportFolderPrecedenceOther-Regular"] {
        let path = dir.join(format!("{name}.ttf"));
        std::fs::write(&path, build(name, &['x'])).unwrap();
        assert!(db.use_document_fonts(user, db.read_unloaded_file(&path, u64::MAX).faces), "{name}");
        let page = super::pdfimport::import(&file, &opened, &opts, true, None);
        let editing = load_with("carried.ai", &file, &opts);
        db.release_document_fonts(user);

        let page = page.unwrap().document;
        let editing = editing.unwrap();
        assert!(editing.editing_data, "{name}");
        for doc in [&page, &editing.doc] {
            let mut kept = false;
            doc.walk(|node| {
                if let NodeKind::Text(t) = &node.kind {
                    kept |= t.plain_text().trim() == "Hi" && !t.file_fonts_in_use().is_empty();
                }
            });
            assert!(kept, "{name}");
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn an_unused_embedded_font_resource_leaves_the_first_editing_read_as_it_is() {
    let file = carried_font_ai("0.5 g 10 10 20 20 re f", None);
    let opts = LoadOptions::default();
    let first = load_with("unused.ai", &file, &LoadOptions { embedded_fonts: false, ..opts.clone() }).unwrap();
    assert!(first.editing_data);
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    assert!(vectorcraft_eps::PageFonts::wanted_by(&first.doc, opened.page_widths().embedded()));
    let page = super::pdfimport::import(&file, &opened, &opts, true, None).unwrap().document;

    let refitted = load::refit_ai_layers(&first.doc, &page, |_| panic!("the unused font must not trigger a second read"));

    assert!(refitted.is_none());
}

#[test]
fn a_kept_subset_missing_a_glyph_leaves_the_first_editing_read_as_it_is() {
    let file = built_carried_font_ai("BT /F1 14 Tf 50 50 Td (H) Tj ET", Some([0.0, 0.0, 100.0, 100.0]), &typed_document("Zyxwvu-Serif"), &['H']);
    let opts = LoadOptions::default();
    let first = load_with("partial.ai", &file, &LoadOptions { embedded_fonts: false, ..opts.clone() }).unwrap();
    assert!(first.editing_data);
    let opened = vectorcraft_pdf::open_pdf(&file, None).unwrap();
    assert!(vectorcraft_eps::PageFonts::wanted_by(&first.doc, opened.page_widths().embedded()));
    let page = super::pdfimport::import(&file, &opened, &opts, true, None).unwrap().document;
    let mut kept = false;
    page.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            kept |= t.plain_text() == "H" && !t.file_fonts_in_use().is_empty();
        }
    });
    assert!(kept, "the PDF import must keep the subset for H");

    let refitted = load::refit_ai_layers(&first.doc, &page, |_| panic!("a subset missing i must not trigger a second read"));

    assert!(refitted.is_none());

    let default_open = load_with("partial.ai", &file, &opts).unwrap();
    assert!(default_open.editing_data);
    assert_eq!(default_open.doc, first.doc);
}

/// A placed `.ai` saved without its PDF part has type or outlines as `document.open` gives it with
/// the same options: `textAs` decides and `textAsDefault` doesn't apply.
#[test]
fn a_file_saved_without_its_pdf_part_places_its_type_as_it_opens() {
    let file = ai::ai(&typed_data(), PLACEHOLDER);
    for (options, outlined) in [
        (json!({}), false),
        (json!({"textAs": "text"}), false),
        (json!({"textAs": "outlines"}), true),
        (json!({"textAsDefault": "outlines"}), false),
        (json!({"textAsDefault": "outlines", "textAsDefaultForAi": true}), false),
        (json!({"textAs": "outlines", "textAsDefault": "text"}), true),
    ] {
        let mut opened = Session::new();
        open(&mut opened, "typed.ai", &file, options.clone()).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let mut p = json!({"name": "typed.ai", "dataBase64": vectorcraft_format::base64_encode(&file), "link": false, "crop": "bounding"});
        p.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
        let r = s.execute("file.place", &p).unwrap();
        for (how, (texts, paths)) in [("opened", texts_and_paths(&opened)), ("placed", texts_and_paths(&s))] {
            assert_eq!((texts, paths > 0), if outlined { (0, true) } else { (1, false) }, "{how} with {options}: {r}");
        }
    }
}

/// The preview of a page to place shows the type of a `.ai` saved without its PDF part as the
/// place brings it in.
#[test]
fn the_preview_of_a_file_saved_without_its_pdf_part_outlines_its_type_when_asked() {
    let file = ai::ai(&typed_data(), PLACEHOLDER);
    for (text_as, want) in [(vectorcraft_pdf::TextAs::Text, 1), (vectorcraft_pdf::TextAs::Outlines, 0)] {
        let opts = LoadOptions { text_as, crop: vectorcraft_pdf::CropTo::Bounding, ..Default::default() };
        let doc = crate::cmd::place::pdf_preview_document("typed.ai", &file, None, 0, &opts).unwrap();
        let mut texts = 0;
        doc.walk(|n| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
        assert_eq!(texts, want, "{text_as:?}");
    }
}

/// A file whose pages are only a placeholder and that carries a VectorCraft document gives that
/// document's type as `textAs` asks, read with the password given.
#[test]
fn a_placeholder_file_with_a_vectorcraft_document_gives_its_type_as_asked() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi"})).unwrap();
    let ai = s.execute("document.export", &json!({"format": "ai", "pdfCompatible": false})).unwrap();
    let locked = s.execute("document.exportPdf", &json!({"security": {"openPassword": "open"}})).unwrap();
    for (name, saved, password) in [("typed.ai", ai, None), ("locked.pdf", locked, Some("open"))] {
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        for (text_as, outlined) in [(vectorcraft_pdf::TextAs::Text, false), (vectorcraft_pdf::TextAs::Outlines, true)] {
            let opts = LoadOptions { text_as, password: password.map(String::from), ..Default::default() };
            let placeholder = load::err(vectorcraft_pdf::PdfError::PlaceholderOnly);
            let (doc, _, whole) = page_or_editing_data(name, (&bytes).into(), None, &opts, 0, Err(placeholder)).unwrap();
            assert!(whole, "{name}: the document, not a page");
            let (mut texts, mut paths) = (0, 0);
            doc.walk(|n| {
                texts += usize::from(matches!(n.kind, NodeKind::Text(_)));
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
            });
            assert_eq!((texts, paths > 0), if outlined { (0, true) } else { (1, false) }, "{name} {text_as:?}");
        }
    }
}

/// The boxes of the paths of `doc`, which holds no type.
fn outline_boxes(doc: &Document) -> Vec<craft_geom::Rect> {
    let (mut texts, mut boxes) = (0, vec![]);
    doc.walk(|n| {
        texts += usize::from(matches!(n.kind, NodeKind::Text(_)));
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            boxes.extend(n.geometric_bounds());
        }
    });
    assert_eq!(texts, 0, "no type left");
    boxes
}

/// Checks that a file carrying `doc` places its type as the outlines of the text and the fonts that
/// `frames` have in `shown`, whether the file's page reads or is only a placeholder.
fn check_places_outlines_of(doc: Document, shown: &Document, frames: [NodeId; 2]) {
    let mut outlined = shown.clone();
    for id in frames {
        let work = &mut crate::cmd::flatten::LiveClipWork::default();
        assert!(crate::cmd::flatten::outline_text_in_place(&mut outlined, id, work, &|_| false, &|_| {}).unwrap().is_some());
    }
    let want = outline_boxes(&outlined);
    assert!(want.len() >= 2, "each frame's outlines: {want:?}");
    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.export", &json!({"format": "ai", "pdfCompatible": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let pdf = vectorcraft_pdf::open_pdf(&bytes, None).unwrap();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let placeholder = load::err(vectorcraft_pdf::PdfError::PlaceholderOnly);
    for (page, read) in [("a page", Ok((Document::new(600.0, 300.0), vec![]))), ("a placeholder", Err(placeholder))] {
        let (doc, _, whole) = page_or_editing_data("threaded.ai", (&bytes).into(), Some(&pdf), &opts, 0, read).unwrap();
        assert!(whole, "{page}: the document, not a page");
        let got = outline_boxes(&doc);
        assert_eq!(got.len(), want.len(), "{page}: {got:?} {want:?}");
        for (g, w) in got.iter().zip(&want) {
            let off = [g.x0 - w.x0, g.y0 - w.y0, g.x1 - w.x1, g.y1 - w.y1];
            assert!(off.iter().fold(0.0_f64, |most, d| most.max(d.abs())) < 0.01, "{page}: {g:?} {w:?}");
        }
    }
}

/// Threaded type of a VectorCraft document that a file carries, set in a font the document keeps,
/// places as outlines in that font. Text its first frame has no room for shows in the next one.
#[test]
fn a_vectorcraft_documents_threaded_type_places_as_outlines_in_its_carried_font() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (full, a, b) = thread_with_carried_font(&story);
    let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(&full, a));
    assert!(first.overflow, "the first frame has no room for its text in the carried font");
    let mut flowed = full.clone();
    load::initialize_file_threads(&mut flowed, false, true);
    check_places_outlines_of(full, &flowed, [a, b]);
    check_places_outlines_of(flowed.clone(), &flowed, [a, b]);
}

/// Threaded type whose frames each keep a font of their own places as outlines with each frame's
/// text in its font, though the first frame has room for more.
#[test]
fn threaded_type_places_as_outlines_with_each_frames_text_in_its_own_font() {
    let (doc, a, b) = thread_with_two_subsets("X\n", "iiii", 700.0);
    check_places_outlines_of(doc.clone(), &doc, [a, b]);
}

/// Two threaded frames that each keep their own subset of one font, `X` and `H i`, the first with
/// room for one of its two lines.
fn full_thread_with_two_subsets() -> (Document, NodeId, NodeId) {
    let (mut doc, a, b) = thread_with_two_subsets("X\nX", "iiii", 700.0);
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
        t.area.first_baseline_min = 20.0;
        t.runs[0].style.leading = Some(100.0);
    }
    let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(&doc, a));
    assert!(first.overflow, "the first frame has no room for its second line");
    (doc, a, b)
}

/// The id of the face that frame `id` of `doc` keeps for its type.
fn kept_face(doc: &Document, id: NodeId) -> u32 {
    let faces = vectorcraft_text::FontDb::global().file_faces(imported_frame(doc, id));
    faces[0].as_ref().unwrap().id()
}

/// Text that moves to the next frame of a thread places as outlines in the subset of the frame it
/// comes from, beside text in the next frame's own subset of the same font.
#[test]
fn text_that_flows_to_a_frame_with_another_subset_places_as_outlines_in_its_own() {
    let (doc, a, b) = full_thread_with_two_subsets();
    let faces = [a, b].map(|id| kept_face(&doc, id));
    assert_ne!(faces[0], faces[1]);
    let mut shown = doc.clone();
    for (id, parts) in [(a, vec![("X\n", faces[0])]), (b, vec![("X", faces[0]), ("iiii", faces[1])])] {
        let NodeKind::Text(t) = &mut shown.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = t.runs[0].style.clone();
        let run = |(text, face)| vectorcraft_doc::TextRun::new(text, vectorcraft_doc::CharStyle { file_font_id: Some(face), ..style.clone() });
        t.runs = parts.into_iter().map(run).collect();
        t.file_fonts = None;
        t.first_para_continues = false;
    }
    check_places_outlines_of(doc, &shown, [a, b]);
}

/// A frame that stays type after its thread flowed is bound to the subset that draws its text, and
/// its runs name no face, which a saved document can't hold.
#[test]
fn type_left_after_its_thread_flowed_is_bound_to_the_subset_that_draws_it() {
    let (mut doc, a, b) = full_thread_with_two_subsets();
    let [first, second] = [a, b].map(|id| kept_face(&doc, id));
    let flowed = load::reflow_threads_out_of_room(&mut doc);
    let named = |doc: &Document, id| imported_frame(doc, id).runs.iter().map(|r| (r.text.clone(), r.style.file_font_id)).collect::<Vec<_>>();
    assert_eq!(named(&doc, a), [("X\n".to_string(), Some(first))]);
    assert_eq!(named(&doc, b), [("X".to_string(), Some(first)), ("iiii".to_string(), Some(second))]);

    load::bind_type_left_in_flow(&mut doc, &flowed);
    assert_eq!(named(&doc, a), [("X\n".to_string(), None)]);
    assert_eq!(kept_face(&doc, a), first, "the first frame keeps its subset");
    // Neither subset draws all of the second frame's type.
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Xiiii");
    assert_eq!(last.runs.iter().find_map(|r| r.style.file_font_id), None);
    assert!(last.file_fonts_in_use().is_empty());

    // A frame whose text all names its own subset is bound to it, not to the thread's first one that
    // covers the text too.
    let (mut doc, a, b) = thread_with_two_subsets("i\nH\n", "iiii", 700.0);
    let own = kept_face(&doc, b);
    assert_ne!(kept_face(&doc, a), own);
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    let flowed = load::reflow_threads_out_of_room(&mut doc);
    assert_eq!(imported_frame(&doc, a).plain_text(), "i\n");
    // The frame holds only the text that names its own subset.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs.retain(|r| r.style.file_font_id == Some(own));
    assert_eq!(t.plain_text(), "iiii");
    load::bind_type_left_in_flow(&mut doc, &flowed);
    assert_eq!(kept_face(&doc, b), own);
}

/// A paragraph that two frames share takes the style of the first frame's part when the thread
/// flows. Text whose font that changes flows and is drawn in the subset the file carries for its new
/// font, so what a frame has no room for in that subset shows in the next one.
#[test]
fn text_restyled_as_its_thread_flows_takes_the_subset_of_its_new_font() {
    let (first_part, second_part) = ("wide letters fill the frame ".repeat(3), "letters ".repeat(40));
    let (doc, a, b) = thread_with_carried_font(&first_part);
    let (style, font) = (imported_frame(&doc, a).runs[0].style.clone(), imported_frame(&doc, a).file_fonts_in_use()[0].clone());
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    let other = vectorcraft_doc::CharStyle { font_family: "Zyxwvu Other".into(), ..style.clone() };
    for (id, text, name, style) in [(a, first_part.as_str(), "First", &style), (b, second_part.as_str(), "Second", &other), (c, "", "Second", &other)]
    {
        if id != c {
            doc.para_styles.push(serde_json::from_value(json!({"name": name, "char_attrs": {"font_family": style.font_family}})).unwrap());
        }
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style.clone())];
        t.set_all_paras(vectorcraft_doc::ParaStyle { style_name: Some(name.into()), ..Default::default() });
        t.file_fonts = (id == a).then(|| Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));
    }
    let carried = kept_face(&doc, a);

    load::reflow_threads_out_of_room(&mut doc);
    let frames = [a, b, c].map(|id| imported_frame(&doc, id));
    assert_eq!(frames.map(|t| t.plain_text()).concat(), format!("{first_part}{second_part}"));
    for t in frames {
        assert!(!t.plain_text().is_empty(), "each frame shows some of the text");
        for r in &t.runs {
            assert_eq!((&r.style.font_family, r.style.file_font_id), (&font.family, Some(carried)), "{:?}", r.text);
        }
    }
    for t in &frames[..2] {
        assert!(!vectorcraft_text::layout(db, t).overflow, "a frame before the last has room for its text");
    }
}

/// Type of the editing data outlined keeps its transparency, opacity mask and effects, and is
/// shown and locked as the type was.
#[test]
fn outlined_type_of_the_editing_data_keeps_its_transparency_and_effects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
    {
        let t = doc.node_mut(id).unwrap();
        t.opacity = 0.5;
        t.blend = vectorcraft_color::BlendMode::Multiply;
        t.isolate = true;
        t.locked = true;
        t.name = Some("Title".into());
        t.appearance.effects = vec![shadow.clone()];
    }
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut outlines = vec![];
    doc.walk(|n| {
        if n.extras().type_outlines {
            outlines.push(n.clone());
        }
    });
    let [o] = &outlines[..] else { panic!("one group of outlines: {outlines:?}") };
    assert_eq!((o.opacity, o.blend, o.isolate), (0.5, vectorcraft_color::BlendMode::Multiply, true));
    assert_eq!(o.appearance.effects, [shadow]);
    assert!(o.locked && o.visible);
    assert_eq!(o.name.as_deref(), Some("Title"));
}

/// Type of the editing data on a perspective plane, outlined: clipping type keeps the region it
/// clips to on the canvas, and other type keeps its place on the plane.
#[test]
fn outlined_type_in_perspective_of_the_editing_data_clips_and_draws_as_it_did() {
    use craft_geom::Shape;
    use vectorcraft_render::effects;

    let (mut s, rect) = crate::tests_persp_select::persp_session();
    let mut text = |y: f64| {
        let id = s.execute("text.create", &json!({"x": 430, "y": y, "text": "HELLO", "size": 48})).unwrap()["id"].as_u64().unwrap();
        s.execute("perspective.attach", &json!({"ids": [id], "plane": "right"})).unwrap();
        id
    };
    let (clip, drawn) = (text(400.0), text(300.0));
    let mask = s.execute("object.clippingMask.make", &json!({"ids": [rect.0, clip]})).unwrap()["id"].as_u64().unwrap();
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let region = |d: &vectorcraft_doc::Document| effects::clip_outline(d.node(NodeId(mask)).unwrap()).unwrap().0.bounding_box();
    let want = region(&doc);
    let place = effects::bake_document(&doc).unwrap().node(NodeId(drawn)).unwrap().geometric_bounds().unwrap();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut on_plane = vec![];
    doc.walk(|n| {
        assert!(!matches!(n.kind, NodeKind::Text(_)), "outlined");
        if n.geometric_bounds().is_some_and(|b| (b.x0 - place.x0).abs() < 1e-6 && (b.y1 - place.y1).abs() < 1e-6) {
            on_plane.push(n.id);
        }
    });
    assert!(!on_plane.is_empty(), "the outlines at {place:?}");
    let got = region(&doc);
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 0.01), "{got:?}, clipped to {want:?}");
}

/// Type in a clipping repeat that makes more objects than live evaluation allows stays type, and one
/// warning tells so.
#[test]
fn outlined_type_in_a_clipping_repeat_past_the_object_limit_stays_type_with_a_warning() {
    let _fonts = crate::adding_fonts();
    let clip = crate::tests_typeclip::type_clips().into_iter().find(|c| c.name.contains("repeat")).unwrap();
    let doc = clip.session.doc().unwrap().doc.as_ref().clone();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, warnings) = vectorcraft_doc::live::with_generation_budget(1, || load::outlined_if_asked(doc, vec![], &opts));
    assert_eq!(warnings, ["type in a clipping path that makes too many objects was not converted to outlines"]);
    let mut types = 0;
    doc.walk(|n| types += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(types, 1, "the repeat keeps its type");
}

/// Clipping type of the editing data, outlined: the group or layer it clips looks as it did, its
/// underline, strikethrough, color glyph art, strokes and frame left out of the region it clips to,
/// and the layer's ruler guides stay last.
#[test]
fn outlined_clipping_type_of_the_editing_data_keeps_its_region_and_paint() {
    use crate::tests_typeclip::{TypeClip, as_clipping_layer, picture, same_look, type_clips};

    let _fonts = crate::adding_fonts();
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let mut wrong = vec![];
    for TypeClip { name, session: s, mask } in type_clips() {
        for layer in [false, true] {
            let mut doc = Document::clone(&s.doc().unwrap().doc);
            let guide = layer.then(|| as_clipping_layer(&mut doc, mask));
            let mut type_id = None;
            doc.walk(|n| type_id = type_id.or(matches!(n.kind, NodeKind::Text(_)).then_some(n.id)));
            doc.node_mut(type_id.unwrap()).unwrap().locked = true;
            let before = picture(&doc);
            let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
            doc.walk(|n| assert!(!matches!(n.kind, NodeKind::Text(_)), "{name}: outlined"));
            vectorcraft_testkit::invariants::check_document(&doc).unwrap();
            if name.contains("in None") {
                let mut locked = false;
                doc.walk(|n| locked |= n.is_clipping_path() && n.locked);
                assert!(locked, "{name}: the clipping path stays locked");
            }
            if layer {
                assert_eq!(doc.layers[0].children().unwrap().last().map(|n| n.id), guide, "{name}: the ruler guide stays last");
            }
            wrong.extend(same_look(&format!("{name}, layer {layer}"), &before, &picture(&doc)).err());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Threaded type of the editing data whose first frame is turned a quarter turn and whose second
/// isn't: the pattern and the gradient of the story, which the first frame holds in its own space,
/// stay where the document has them in the type that flows into the second frame.
#[test]
fn a_threads_pattern_and_gradient_keep_their_places_in_a_frame_turned_otherwise() {
    use craft_geom::{Affine, Point};
    use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "x", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let (a, b) = (NodeId(a), NodeId(b));

    // Where the document has the pattern's tile and the gradient's ends.
    let tile = Affine::translate((40.0, 70.0));
    let (from, to) = (Point::new(20.0, 30.0), Point::new(320.0, 90.0));
    let turn = Affine::translate((90.0, 20.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2);
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.xf = turn;
    let to_text = turn.inverse();
    let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
    let geom = GradientGeom { start: to_text * from, end: to_text * to, aspect: 1.0, focal: None };
    let mut style = t.runs[0].style.clone();
    style.fill = Paint::Pattern { pattern: "Dots".into(), xf: to_text * tile };
    style.stroke = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }));
    style.stroke_width = 1.0;
    t.runs = vec![vectorcraft_doc::TextRun::new(story.clone(), style)];
    load::initialize_file_threads(&mut doc, false, true);

    let (first, second) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert_eq!(format!("{}{}", first.plain_text(), second.plain_text()), story);
    assert!(!first.plain_text().is_empty() && !second.plain_text().is_empty(), "both frames hold text");
    assert_ne!(first.xf, second.xf);
    for (name, t) in [("first", first), ("second", second)] {
        for r in &t.runs {
            let Paint::Pattern { xf, .. } = &r.style.fill else { panic!("{name}: {:?}", r.style.fill) };
            for corner in [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)] {
                assert!((t.xf * *xf * corner - tile * corner).hypot() < 1e-6, "{name}: the tile is placed by {:?}", t.xf * *xf);
            }
            let Paint::Gradient(g) = &r.style.stroke else { panic!("{name}: {:?}", r.style.stroke) };
            let geom = g.geom.unwrap();
            assert!((t.xf * geom.start - from).hypot() < 1e-6 && (t.xf * geom.end - to).hypot() < 1e-6, "{name}: the gradient is placed by {geom:?}");
        }
    }
}

/// Threaded type of the editing data, its story all in its first frame as the editing data gives
/// it, outlined: each frame's outlines show the text that flows into it.
#[test]
fn outlined_threaded_type_of_the_editing_data_shows_the_text_of_every_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    // As the editing data gives it: the first frame holds the story, the second nothing yet.
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let runs = |id: u64| match &doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.clone(),
        _ => panic!("area type"),
    };
    let (shown, flowed) = (runs(a), runs(b));
    let empty: Vec<_> = flowed.iter().take(1).map(|r| vectorcraft_doc::TextRun { text: String::new(), ..r.clone() }).collect();
    for (id, put) in [(a, [shown, flowed].concat()), (b, empty)] {
        if let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind {
            t.runs = put;
            t.cached_bounds = None;
            t.cached_baselines.clear();
        }
    }
    let opts = LoadOptions { text_as: vectorcraft_pdf::TextAs::Outlines, ..Default::default() };
    let (doc, _) = load::outlined_if_asked(doc, vec![], &opts);
    let mut right = 0;
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.geometric_bounds().is_some_and(|r| r.x0 >= 190.0) {
            right += 1;
        }
    });
    assert!(right > 0, "the second frame's text is outlined where it flows");
    assert!(doc.text_threads.is_empty(), "outlined frames are in no thread: {:?}", doc.text_threads);
}

/// Two threaded frames whose story is set in a wide font the file carries for the first frame.
fn thread_with_carried_font(story: &str) -> (Document, NodeId, NodeId) {
    thread_with_named_carried_font(story, "Zyxwvu Carried")
}

fn thread_with_named_carried_font(story: &str, family: &str) -> (Document, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let (a, b) = (NodeId(a), NodeId(b));
    // Glyphs twice as wide as most fonts draw them.
    let mut chars: Vec<char> = story.chars().collect();
    chars.sort_unstable();
    chars.dedup();
    let glyphs: Vec<vectorcraft_text::FileGlyph> = chars
        .iter()
        .map(|&ch| vectorcraft_text::FileGlyph {
            ch,
            outline: kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 950.0, 700.0), 0.1),
            advance: 1000.0,
        })
        .collect();
    let style = "Regular";
    let info = vectorcraft_text::FileFontInfo {
        family: family.into(),
        style: style.into(),
        postscript: format!("{}-Regular", family.replace(' ', "")),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let blob = vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
    doc.images.insert("carried".into(), blob);
    let images = std::mem::take(&mut doc.images);
    let db = vectorcraft_text::FontDb::global();
    for id in [a, b] {
        let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
        for r in &mut t.runs {
            (r.style.font_family, r.style.font_style) = (family.into(), style.into());
        }
        if id == a {
            let font = vectorcraft_doc::FileFont { family: family.into(), style: style.into(), key: "carried".into() };
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
            assert!(db.bind_file_fonts(t, |k| images.get(k)));
        }
    }

    (with_bound_images(doc, images, &[a]), a, b)
}

/// `doc` with `images`, whose fonts its threaded type is bound to, put back. Type holds only a weak
/// reference to a font that its image resource owns, so a document returned without the images its
/// type was bound through would draw in a substitute. `bound` lists the frames bound to such fonts.
fn with_bound_images(mut doc: Document, images: std::collections::BTreeMap<String, vectorcraft_doc::ImageBlob>, bound: &[NodeId]) -> Document {
    doc.images = images;
    for id in bound {
        let t = imported_frame(&doc, *id);
        let faces = vectorcraft_text::FontDb::global().file_faces(t);
        assert_eq!(faces.iter().flatten().count(), t.runs.len(), "each run of frame {id:?} draws in a font the document carries");
        for font in t.file_fonts_in_use() {
            let owned = doc.images[&font.key].file_font.lock().unwrap().as_ref().map(|face| face.id());
            let drawn = t.file_fonts.as_ref().and_then(|fonts| fonts.face(&font.key)).map(|face| face.id());
            assert!(owned.is_some(), "the document owns the font {}", font.key);
            assert_eq!(drawn, owned, "frame {id:?} draws in the document's font {}", font.key);
        }
    }
    doc
}

fn imported_frame(doc: &Document, id: NodeId) -> &vectorcraft_doc::TextObject {
    match &doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t,
        _ => panic!("not text"),
    }
}

/// Runs in a frame without a binding fit as they would with the same font bound on every frame.
#[test]
fn a_threaded_story_in_a_font_the_file_carries_flows_and_stays_in_it() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    for (id, part) in [(a, &story[..5]), (b, &story[5..])] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = t.runs[0].style.clone();
        t.runs = vec![vectorcraft_doc::TextRun::new(part, style)];
        if id == a {
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], part)));
            assert!(db.bind_file_fonts(t, |k| images.get(k)));
        }
    }
    let mut fully_bound = doc.clone();
    let NodeKind::Text(t) = &mut fully_bound.node_mut(b).unwrap().kind else { panic!("not text") };
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    load::initialize_file_threads(&mut fully_bound, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let (first, second) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert_eq!(first.plain_text(), imported_frame(&fully_bound, a).plain_text(), "the same face fits both versions of the story");
    assert_eq!(format!("{}{}", first.plain_text(), second.plain_text()), story);
    for t in [first, second] {
        assert!(!t.plain_text().is_empty());
        assert!(!t.file_fonts_in_use().is_empty(), "each frame is drawn in the carried font: {:?}", t.plain_text());
        assert!(t.runs.iter().all(|r| r.style.file_font_id.is_none()));
        let laid = vectorcraft_text::layout(db, t);
        // The caches are measured in the faces the frame is drawn in.
        assert_eq!(t.cached_baselines, laid.baselines(), "{:?}", t.plain_text());
        assert_eq!(t.cached_ink.map(|(b, _)| b), Some(laid.bounds), "{:?}", t.plain_text());
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{:?}", t.plain_text());
    }
    // The first frame holds what fits it in the carried font, measured in that font.
    assert!(!vectorcraft_text::layout(db, first).overflow, "{:?}", first.plain_text());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_font_does_not_replace_a_threads_embedded_font() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    // Its font is registered for a document, as in the test above of a font in the document's folder.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::a_document_folder_font_does_not_replace_a_threads_embedded_font") {
        return;
    }
    let family = "Thread Folder Precedence Fixture";
    let story = "wide letters fill the frame ".repeat(6);
    let (mut expected, a, b) = thread_with_named_carried_font(&story, family);
    let mut doc = expected.clone();
    load::initialize_file_threads(&mut expected, false, true);
    let parts = [a, b].map(|id| imported_frame(&expected, id).plain_text());

    let dir = vectorcraft_testkit::temp_dir("thread-font-folder-precedence");
    let path = dir.join("Folder.ttf");
    let info = FileFontInfo { family: family.into(), style: "Regular".into(), ..Default::default() };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 250.0, 700.0), 0.1);
    std::fs::write(&path, build_file_font(&info, &[FileGlyph { ch: 'x', outline, advance: 300.0 }]).unwrap()).unwrap();
    let db = FontDb::global();
    // Open documents count their font users from 1.
    let user = u64::MAX;
    assert!(db.use_document_fonts(user, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();

    load::initialize_file_threads(&mut doc, false, true);
    let actual = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    let mut session = Session::new();
    session.add_document(doc, None);
    let fonts = session.execute("text.fonts", &json!({})).unwrap();
    db.release_document_fonts(user);

    assert_eq!(actual, parts);
    let row = fonts.as_array().unwrap().iter().find(|f| f["family"] == family).unwrap();
    assert_eq!(row["missingGlyphs"], 0, "{row}");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_installed_thread_font_keeps_a_subset_with_the_composed_letter_as_a_fallback() {
    use vectorcraft_text::{FontDb, test_fonts::limited_font};

    // The font it adds stays installed for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_installed_thread_font_keeps_a_subset_with_the_composed_letter_as_a_fallback") {
        return;
    }
    let family = "Thread Composed Fallback Fixture";
    let (mut doc, a, _) = thread_with_named_carried_font("eé", family);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let db = FontDb::global();
    let carried = db.keep_file_font(&doc.images[&font.key]).unwrap();
    assert!(carried.covers('é') && !carried.covers('\u{301}'));

    let text = "e\u{301}";
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs = vec![vectorcraft_doc::TextRun::new(text, t.runs[0].style.clone())];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));

    assert_eq!(db.add_font(limited_font(family, "ThreadComposedFallbackFixture-Installed", "eé").unwrap()), 1);
    assert!(db.overrides_file_font(family, "Regular"));
    load::initialize_file_threads(&mut doc, false, true);

    let frame = imported_frame(&doc, a);
    assert_eq!(frame.plain_text(), text);
    assert_eq!(frame.file_fonts_in_use(), &[font]);
    assert_eq!(db.file_faces(frame).len(), 0, "the installed font draws the type");
}

/// An edit that moves type of an installed font between frames keeps the copy the file carries with
/// each of them. A frame with typed text that the copy lacks does not name it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_edited_thread_in_an_installed_font_keeps_the_copy_the_file_carries() {
    use vectorcraft_text::{FontDb, test_fonts::limited_font};

    // The font it adds stays installed for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_edited_thread_in_an_installed_font_keeps_the_copy_the_file_carries") {
        return;
    }
    let family = "Thread Edited Fallback Fixture";
    let story = "wide letters fill the frame ".repeat(12);
    let (mut doc, a, b) = thread_with_named_carried_font(&story, family);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let db = FontDb::global();
    assert_eq!(db.add_font(limited_font(family, "ThreadEditedFallbackFixture-Installed", " adefhilmnrstwz").unwrap()), 1);
    assert!(db.overrides_file_font(family, "Regular"));
    load::initialize_file_threads(&mut doc, false, true);
    for id in [a, b] {
        assert_eq!(imported_frame(&doc, id).file_fonts_in_use(), std::slice::from_ref(&font));
    }

    let before = doc.clone();
    halve_frame(&mut doc, a);
    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), story);
    for id in [a, b] {
        let frame = imported_frame(&doc, id);
        assert_ne!(frame.plain_text(), imported_frame(&before, id).plain_text(), "the text of {id:?} changes");
        assert!(!frame.plain_text().is_empty(), "{id:?} holds text");
        assert_eq!(frame.file_fonts_in_use(), std::slice::from_ref(&font), "{id:?}");
        assert_eq!(db.file_faces(frame).len(), 0, "the installed font draws {id:?}");
    }

    // The copy has no z. The last frame takes it, and the first one is as it was.
    let before = doc.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs.last_mut().unwrap().text.push('z');
    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);
    assert_eq!(imported_frame(&doc, b).plain_text(), format!("{}z", imported_frame(&before, b).plain_text()));
    assert_eq!(imported_frame(&doc, b).file_fonts_in_use().len(), 0, "the copy has no z");
    assert_eq!(imported_frame(&doc, a), imported_frame(&before, a));
}

/// A thread in an installed font and in a missing one whose copy lacks a character: each frame that an
/// edit changes keeps both references as saved, for the text they were made for.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_edited_thread_keeps_its_saved_references_beside_a_copy_that_cannot_measure() {
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, TextRun};
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font, test_fonts::limited_font};

    // The font it adds stays installed for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_edited_thread_keeps_its_saved_references_beside_a_copy_that_cannot_measure") {
        return;
    }
    let (family, missing) = ("Thread Saved Fallback Fixture", "Thread Saved Missing Fixture");
    let story = "wide letters fill the frame ".repeat(12);
    let (mut doc, a, b) = thread_with_named_carried_font(&story, family);
    let installed = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let info = FileFontInfo {
        family: missing.into(),
        style: "Regular".into(),
        postscript: "ThreadSavedMissingFixture-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let copy = build_file_font(&info, &[FileGlyph { ch: 'm', outline, advance: 500.0 }]).unwrap();
    doc.images.insert("partial".into(), ImageBlob::new(FILE_FONT_MIME, copy));
    let partial = FileFont { family: missing.into(), style: "Regular".into(), key: "partial".into() };
    let saved = vec![installed, partial];
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        if id == b {
            let style = vectorcraft_doc::CharStyle { font_family: missing.into(), ..t.runs[0].style.clone() };
            t.runs.push(TextRun::new("mn", style));
        }
        t.file_fonts = Some(Box::new(FileFonts::new(saved.clone(), &t.plain_text())));
    }
    let db = FontDb::global();
    assert_eq!(db.add_font(limited_font(family, "ThreadSavedFallbackFixture-Installed", " adefhilmnrstwz").unwrap()), 1);
    assert_eq!([family, missing].map(|name| db.overrides_file_font(name, "Regular")), [true, false]);

    let before = doc.clone();
    halve_frame(&mut doc, a);
    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), format!("{story}mn"));
    for id in [a, b] {
        let (frame, was) = (imported_frame(&doc, id), imported_frame(&before, id));
        assert_ne!(frame.plain_text(), was.plain_text(), "the text of {id:?} changes");
        assert_eq!(frame.file_fonts_in_use().len(), 0, "{id:?} has other text than the references were made for");
        let [now, then] = [frame, was].map(|t| t.file_fonts.as_deref().map(|f| (&f.fonts, f.text)).unwrap());
        assert_eq!(now, then, "{id:?}");
        assert_eq!(now.0, &saved, "{id:?}");
    }

    // So does a frame that takes the text of the others in its thread.
    let parts = [a, b].map(|id| imported_frame(&before, id));
    let mut whole = parts[0].clone();
    whole.runs.extend(parts[1].runs.iter().cloned());
    let taken = load::in_story_fonts(&before, &parts, parts[0], whole);
    assert_eq!(taken.plain_text(), format!("{story}mn"));
    assert_eq!(taken.file_fonts_in_use().len(), 0, "the frame has other text than the references were made for");
    assert_eq!(taken.file_fonts, parts[0].file_fonts);
}

/// A subset that has é only as a part of its éf ligature does not take a story with é alone from the
/// subset that draws it.
#[test]
fn a_thread_is_not_measured_in_a_subset_with_an_empty_glyph_for_an_accented_letter() {
    let (mut doc, a, b) = thread_with_carried_font("éf e");
    let whole = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let ligature = vectorcraft_doc::FileFont { key: "ligature".into(), ..whole.clone() };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 950.0, 700.0), 0.1);
    let info = vectorcraft_text::FileFontInfo {
        family: whole.family.clone(),
        style: whole.style.clone(),
        postscript: "ZyxwvuCarried-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let glyphs = [' ', 'e'].map(|ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 1000.0 });
    let ligatures = [vectorcraft_text::FileLigature { text: "éf".into(), outline, advance: 1000.0 }];
    let bytes = vectorcraft_text::build_merged_file_font(&info, &[], &glyphs, &ligatures).unwrap();
    doc.images.insert(ligature.key.clone(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
    let images = std::mem::take(&mut doc.images);
    let db = vectorcraft_text::FontDb::global();
    for (id, text, font) in [(a, "éf ", &ligature), (b, "e\u{301}", &whole)] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, t.runs[0].style.clone())];
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));
    }
    let mut doc = with_bound_images(doc, images, &[a, b]);

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), "éf e\u{301}");
    assert_frame_in_carried_font(imported_frame(&doc, a));
}

/// A native save of an imported thread keeps its frame breaks and carried font on reopen.
#[test]
fn an_imported_thread_reopens_in_its_carried_font_after_a_native_save() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    load::initialize_file_threads(&mut doc, false, true);
    let parts = [a, b].map(|id| imported_frame(&doc, id).plain_text());

    let mut without_carrying = doc.clone();
    crate::cmd::threads::reflow(&Document::new(1.0, 1.0), &mut without_carrying);
    assert_ne!(imported_frame(&without_carrying, a).plain_text(), parts[0], "reflow alone changes the first frame break");

    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.serialize", &json!({"format": "vectorcraft", "preview": false})).unwrap();
    s.execute("document.open", &json!({"name": "carried.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let db = vectorcraft_text::FontDb::global();
    for (id, part) in [a, b].into_iter().zip(parts) {
        let t = imported_frame(doc, id);
        assert_eq!(t.plain_text(), part);
        assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&font), "{part:?}");
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty(), "{part:?}");
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{part:?}");
    }
}

/// Text Wrap shapes rebuilt after the type is measured reflow an imported thread in its carried font.
#[test]
fn an_imported_thread_keeps_its_carried_font_when_wrap_shapes_change_after_measuring() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (doc, a, b) = thread_with_carried_font(&story);
    let mut s = Session::new();
    s.add_document(doc, None);
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 70, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    // The wrap edit reflowed the story: bind the carried font to the first frame's new text, as
    // an import does.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    let font = vectorcraft_doc::FileFont { family: "Zyxwvu Carried".into(), style: "Regular".into(), key: "carried".into() };
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
    // The story flows first as if the file saved no wrap shapes for the first frame.
    assert!(!t.wrap.is_empty(), "the rectangle wraps the first frame");
    t.wrap.clear();
    load::initialize_file_threads(&mut doc, false, true);
    let unwrapped = imported_frame(&doc, a).plain_text();
    assert!(!imported_frame(&doc, a).file_fonts_in_use().is_empty());

    assert!(crate::cmd::textwrap::refresh_after_measurement(&mut doc).is_none());

    assert!(!imported_frame(&doc, a).wrap.is_empty(), "the wrap shapes were rebuilt");
    let wrapped = imported_frame(&doc, a).plain_text();
    assert!(wrapped.len() < unwrapped.len(), "the wrap takes room from the first frame: {wrapped:?} {unwrapped:?}");
    let db = vectorcraft_text::FontDb::global();
    for id in [a, b] {
        let t = imported_frame(&doc, id);
        if t.plain_text().is_empty() {
            continue;
        }
        assert!(!t.file_fonts_in_use().is_empty(), "{:?}", t.plain_text());
        let laid = vectorcraft_text::layout(db, t);
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{:?}", t.plain_text());
    }
    assert_eq!(format!("{}{}", imported_frame(&doc, a).plain_text(), imported_frame(&doc, b).plain_text()), story);
}

/// Frames in a carried font leave their thread when they are placed, which keeps their text and font;
/// in an installed font they stay threaded.
#[test]
fn placed_threads_in_a_carried_font_become_separate_frames() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    assert!(!imported_frame(&doc, a).file_fonts_in_use().is_empty());
    let nodes: Vec<_> = doc.layers[0].children().unwrap().iter().map(|n| (**n).clone()).collect();

    assert!(imported_frame(&doc, b).first_para_continues, "the second frame starts inside the paragraph");

    let (copies, threads) = crate::cmd::place::copies(&mut Document::new(600.0, 300.0), &doc, &nodes, &doc.text_threads);
    assert!(threads.is_empty(), "{threads:?}");
    let continues = |node: &Node| matches!(&node.kind, NodeKind::Text(t) if t.first_para_continues);
    assert!(!copies.iter().any(|copy| continues(copy)), "each separate frame starts a paragraph");

    let mut installed = nodes;
    for node in &mut installed {
        let NodeKind::Text(t) = &mut node.kind else { panic!("not text") };
        t.file_fonts = None;
    }
    let (copies, threads) = crate::cmd::place::copies(&mut Document::new(600.0, 300.0), &doc, &installed, &[vec![a, b]]);
    assert_eq!(threads, [copies.iter().map(|n| n.id).collect::<Vec<_>>()]);
}

/// A thread in a carried font whose frames did not change is left as it is by a reflow.
#[test]
fn an_unchanged_thread_in_a_carried_font_is_left_alone_by_reflow() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    let before = doc.clone();

    crate::cmd::fileio::reflow_threads_keeping_file_fonts(&before, &mut doc);

    for id in [a, b] {
        assert!(std::ptr::eq(before.node(id).unwrap(), doc.node(id).unwrap()), "frame {id:?} was rebuilt");
    }
    assert_eq!(doc.text_threads, before.text_threads);
}

/// A story whose accents are typed as combining marks stays in a carried font that has the composed
/// letters and no glyph for the marks.
#[test]
fn a_thread_with_combining_marks_stays_in_a_carried_font_with_the_composed_letters() {
    let composed = "wide létters fill thé frame long béfore the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&composed);
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        for r in &mut t.runs {
            r.text = r.text.replace('é', "e\u{301}");
        }
        if id == a {
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], &t.plain_text())));
            assert!(db.bind_file_fonts(t, |key| images.get(key)));
        }
    }

    load::initialize_file_threads(&mut doc, false, true);

    let frames = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(frames.map(|t| t.plain_text()).concat(), composed.replace('é', "e\u{301}"));
    for t in frames {
        assert_frame_in_carried_font(t);
    }
}

#[test]
fn a_combining_mark_across_frames_stays_in_the_carried_font() {
    let composed = "wide létters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&composed);
    let story = composed.replace('é', "e\u{301}");
    let split = story.find('\u{301}').unwrap();
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let images = doc.images.clone();
    for (id, part) in [(a, &story[..split]), (b, &story[split..])] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs.truncate(1);
        t.runs[0].text = part.to_owned();
        if id == a {
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], part)));
            assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
        }
    }

    load::initialize_file_threads(&mut doc, false, true);

    let frames = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(frames.map(|t| t.plain_text()).concat(), story);
    for t in frames {
        assert_frame_in_carried_font(t);
    }
}

/// A carried font that has `f` only as a part of its `fi` draws a story whose `f`s all stand before an
/// `i`, even when the file ends the first frame between the two. A story with another `f` takes the
/// substitute.
#[test]
fn a_thread_leaves_a_carried_font_that_has_a_letter_only_in_a_ligature() {
    let db = vectorcraft_text::FontDb::global();
    let (joined, lone) = ("fine letters fill all the lines there and then ", "fine letters fill all the frames there and then ");
    for (words, split, carried) in [(joined, false, true), (joined, true, true), (lone, false, false)] {
        let story = words.repeat(4);
        let (mut doc, a, b) = thread_with_carried_font(&story);
        let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
        let mut chars: Vec<char> = story.chars().filter(|&c| c != 'f').collect();
        chars.sort_unstable();
        chars.dedup();
        let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 950.0, 700.0), 0.1);
        let glyphs: Vec<_> = chars.iter().map(|&ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 1000.0 }).collect();
        let ligature = vectorcraft_text::FileLigature { text: "fi".into(), outline, advance: 1500.0 };
        let info = vectorcraft_text::FileFontInfo {
            family: font.family.clone(),
            style: font.style.clone(),
            postscript: "LigatureCarried-Regular".into(),
            ascent: 800.0,
            descent: -200.0,
            fs_type: None,
        };
        let bytes = vectorcraft_text::build_merged_file_font(&info, &[], &glyphs, &[ligature]).unwrap();
        doc.images.insert("carried".into(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
        let images = doc.images.clone();
        if split {
            for (id, part) in [(a, &story[..1]), (b, &story[1..])] {
                let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
                t.runs.truncate(1);
                t.runs[0].text = part.to_owned();
            }
        }
        let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], &t.plain_text())));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));

        load::initialize_file_threads(&mut doc, false, true);

        let frames = [a, b].map(|id| imported_frame(&doc, id));
        assert_eq!(frames.map(|t| t.plain_text()).concat(), story);
        for t in frames.into_iter().filter(|t| !t.plain_text().is_empty()) {
            if carried {
                assert_frame_in_carried_font(t);
            } else {
                let laid = vectorcraft_text::layout(db, t);
                assert!(!laid.glyphs.is_empty());
                let in_file_font = laid.glyphs.iter().find(|g| db.is_file_font(g.font_id));
                assert!(in_file_font.is_none(), "{:?} is drawn in the substitute", t.plain_text());
            }
        }
    }
}

/// A session with a story opened in two frames in the wide font its file carries, the frames, and the
/// text each holds.
fn session_with_carried_thread() -> (Session, [NodeId; 2], [String; 2]) {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    load::initialize_file_threads(&mut doc, false, true);
    let parts = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(parts.concat(), story);
    let mut s = Session::new();
    s.add_document(doc, None);
    assert_in_carried_font(&s, [a, b], &parts);
    (s, [a, b], parts)
}

/// Each of `frames` holds its text of `parts` and draws all of it in the font the file carries.
fn assert_in_carried_font(s: &Session, frames: [NodeId; 2], parts: &[String; 2]) {
    let doc = &s.doc().unwrap().doc;
    for (id, part) in frames.into_iter().zip(parts) {
        assert_eq!(&imported_frame(doc, id).plain_text(), part, "frame {id:?}");
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
}

fn assert_frame_in_carried_font(t: &vectorcraft_doc::TextObject) {
    let keys: Vec<&str> = t.file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", t.plain_text());
    for r in &t.runs {
        assert_eq!(r.style.file_font_id, None, "{:?}", r.text);
    }
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, t);
    assert!(!laid.glyphs.is_empty(), "{:?}", t.plain_text());
    for g in &laid.glyphs {
        assert!(db.is_file_font(g.font_id), "{:?}", t.plain_text());
    }
    assert_eq!(t.cached_ink.map(|(b, _)| b), Some(laid.bounds), "{:?}", t.plain_text());
}

/// None of the type in frame `id` draws in a font the file carries.
fn assert_frame_in_named_font(doc: &Document, id: NodeId) {
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, imported_frame(doc, id));
    assert!(!laid.glyphs.is_empty(), "frame {id:?}");
    for g in &laid.glyphs {
        assert!(!db.is_file_font(g.font_id), "frame {id:?}");
    }
}

fn run_on(s: &mut Session, ids: &[NodeId], cmd: &str, params: &Value) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute(cmd, params).unwrap();
}

/// Moving a frame leaves the lines and the font of the thread as the file has them, and the other
/// frame as the same node. So do undo and redo.
#[test]
fn moving_a_frame_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    for (id, other) in [(a, b), (b, a)] {
        let before = Arc::clone(&s.doc().unwrap().doc);
        run_on(&mut s, &[id], "object.move", &json!({"dx": 7, "dy": 5}));
        assert_in_carried_font(&s, [a, b], &parts);
        assert!(std::ptr::eq(before.node(other).unwrap(), s.doc().unwrap().doc.node(other).unwrap()), "frame {other:?} was rebuilt");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
        s.execute("edit.redo", &json!({})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
    }
}

/// Each step of a drag shows the thread in the font the file carries, as the finished drag does.
#[test]
fn dragging_a_frame_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.begin_interaction("Move").unwrap();
    for dx in [4, 9] {
        s.preview("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        assert_in_carried_font(&s, [a, b], &parts);
    }
    s.commit_interaction().unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Resizing the second frame keeps the first frame's lines, and both frames draw in the carried font.
#[test]
fn resizing_a_later_frame_keeps_the_lines_before_it_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    run_on(&mut s, &[b], "object.setBounds", &json!({"width": 120}));
    assert_in_carried_font(&s, [a, b], &parts);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Resizing the middle frame redistributes the tail of the story and keeps the first node shared.
#[test]
fn resizing_the_middle_frame_keeps_an_unchanged_first_frame_shared() {
    let (mut s, [a, b], _) = session_with_carried_thread();
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let before = s.doc().unwrap().doc.as_ref();
    let mut doc = before.clone();
    halve_frame(&mut doc, b);
    let edited = doc.clone();

    crate::cmd::fileio::reflow_edited_threads(before, &mut doc);

    assert!(imported_frame(&doc, b).plain_text().len() < imported_frame(&edited, b).plain_text().len());
    assert!(imported_frame(&doc, c).plain_text().len() > imported_frame(&edited, c).plain_text().len());
    assert_eq!(imported_frame(&doc, a), imported_frame(&edited, a));
    assert!(std::ptr::eq(doc.node(a).unwrap(), edited.node(a).unwrap()), "the first frame was rebuilt");
}

/// An edit of other art leaves the thread's frames as they are.
#[test]
fn an_edit_of_other_art_leaves_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    let other = s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    run_on(&mut s, &[NodeId(other)], "object.move", &json!({"dx": 7, "dy": 5}));
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Deleting a frame pours its text into the frame that stays, in the font the file carries.
#[test]
fn deleting_a_frame_keeps_its_story_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    run_on(&mut s, &[a], "edit.clear", &json!({}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(a).is_none(), "the frame is deleted");
    assert_eq!(imported_frame(doc, b).plain_text(), parts.concat());
    assert_frame_in_carried_font(imported_frame(doc, b));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// The text of a deleted frame flows into two frames in the font the file carries: the first of them
/// has room for the text it gets.
#[test]
fn deleting_a_frame_flows_its_text_through_the_others_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let copied = crate::cmd::threads::copied_stories();
    run_on(&mut s, &[a], "edit.clear", &json!({}));
    assert_eq!(crate::cmd::threads::copied_stories() - copied, 1, "the story flows once");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(a).is_none(), "the frame is deleted");
    assert_eq!([b, c].map(|id| imported_frame(doc, id).plain_text()).concat(), parts.concat());
    for id in [b, c] {
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), imported_frame(doc, b)).overflow);
}

/// Releasing a frame leaves the story in the font the file carries, in the frames that stay threaded
/// and in a frame left alone. So does breaking the thread.
#[test]
fn releasing_a_frame_or_breaking_a_thread_keeps_the_story_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    run_on(&mut s, &[b], "text.thread.releaseSelection", &json!({}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.text_threads.is_empty(), "one frame is left");
    assert_eq!(imported_frame(doc, a).plain_text(), parts.concat());
    assert_frame_in_carried_font(imported_frame(doc, a));
    s.execute("edit.undo", &json!({})).unwrap();

    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    run_on(&mut s, &[b], "text.thread.releaseSelection", &json!({}));
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.text_threads, [vec![a, c]]);
    assert_eq!([a, c].map(|id| imported_frame(doc, id).plain_text()).concat(), parts.concat());
    for id in [a, c] {
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("text.thread.break", &json!({"id": c.0, "port": "in"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads, [vec![a, b]]);
    assert_in_carried_font(&s, [a, b], &parts);
}

/// The text that an outlined last frame has no room for goes to the frame before it in the font the
/// file carries.
#[test]
fn the_overflow_of_an_outlined_frame_stays_in_the_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.edit("Smaller", |d, _| {
        for _ in 0..3 {
            halve_frame(d, b);
        }
        Ok(())
    })
    .unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
    run_on(&mut s, &[b], "type.createOutlines", &json!({}));
    let first = imported_frame(&s.doc().unwrap().doc, a);
    let text = first.plain_text();
    let Some(rest) = text.strip_prefix(&parts[0]) else { panic!("the frame keeps its text: {text:?}") };
    assert!(!rest.is_empty() && rest.len() < parts[1].len() && parts[1].ends_with(rest), "the frame takes the overflow: {rest:?}");
    assert_frame_in_carried_font(first);
}

/// When two frames stay threaded after the last one is outlined, both keep the font the file carries
/// with the text that the outlined frame had no room for.
#[test]
fn frames_that_stay_threaded_take_overflow_in_the_carried_font() {
    let (mut s, [a, b], _) = session_with_carried_thread();
    s.edit("Smaller", |d, _| {
        for _ in 0..3 {
            halve_frame(d, b);
        }
        Ok(())
    })
    .unwrap();
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let texts = [a, b, c].map(|id| imported_frame(&s.doc().unwrap().doc, id).plain_text());
    run_on(&mut s, &[c], "type.createOutlines", &json!({}));
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.text_threads, [vec![a, b]]);
    assert_eq!(imported_frame(doc, a).plain_text(), texts[0]);
    let text = imported_frame(doc, b).plain_text();
    let Some(rest) = text.strip_prefix(&texts[1]) else { panic!("the frame keeps its text: {text:?}") };
    assert!(!rest.is_empty() && rest.len() < texts[2].len() && texts[2].ends_with(rest), "the frame takes the overflow: {rest:?}");
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(doc, id));
    }
}

/// Clearing a frame edits the story: the text that fills the frame is set in the font it names, or
/// its substitute, as after the deletion of a part of the frame's text.
#[test]
fn clearing_a_frame_of_a_thread_in_a_carried_font_sets_it_in_the_font_it_names() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": a.0, "start": 0, "end": parts[0].len(), "insert": ""})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!([a, b].map(|id| imported_frame(doc, id).plain_text()).concat(), parts[1]);
    for id in [a, b] {
        assert_frame_in_named_font(doc, id);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
}

/// A frame whose text an edit of another frame leaves as it was stays in the font the file carries,
/// also when it moves afterwards.
#[test]
fn a_frame_that_keeps_its_text_stays_in_its_carried_font_when_another_is_cleared() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": b.0, "start": 0, "end": parts[1].len(), "insert": ""})).unwrap();
    for _ in 0..2 {
        let doc = &s.doc().unwrap().doc;
        assert_eq!(imported_frame(doc, a).plain_text(), parts[0]);
        assert_eq!(imported_frame(doc, b).plain_text(), "");
        assert_frame_in_carried_font(imported_frame(doc, a));
        run_on(&mut s, &[a], "object.move", &json!({"dx": 7, "dy": 5}));
    }
}

/// Deleting only the type that a frame sets in the carried font edits that type's story, when type
/// in another font stays in the frame.
#[test]
fn deleting_a_frames_type_in_its_carried_font_sets_the_thread_in_the_font_it_names() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut before = (*s.doc().unwrap().doc).clone();
    let images = before.images.clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    let plain = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), ..t.runs[0].style.clone() };
    t.runs[0].text = "wide ".into();
    t.runs.truncate(1);
    t.runs.push(vectorcraft_doc::TextRun::new("plain ", plain));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, "wide plain ")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    let mut doc = before.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.remove(0);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), format!("plain {}", parts[1]));
    assert!(held[0].len() > "plain ".len(), "the next frame's text fills the room: {:?}", held[0]);
    for id in [a, b] {
        assert_frame_in_named_font(&doc, id);
    }
}

/// An edit of a frame without type in the carried font leaves the thread's type in that font, also the
/// type that moves into the edited frame.
#[test]
fn an_edit_of_type_in_another_font_keeps_the_carried_font_of_the_thread() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut before = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    let plain = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), ..t.runs[0].style.clone() };
    t.runs = vec![vectorcraft_doc::TextRun::new("plain plain ", plain)];
    t.file_fonts = None;
    let mut doc = before.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs[0].text = "plain ".into();

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), format!("plain {}", parts[1]));
    assert!(held[0].len() > "plain ".len(), "the next frame's text fills the room: {:?}", held[0]);
    let keys: Vec<&str> = imported_frame(&doc, a).file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", held[0]);
    assert_frame_in_carried_font(imported_frame(&doc, b));
}

/// Typing in a frame sets the thread in the font its runs name, or its substitute, as typing in one
/// type object does. Moving a frame afterwards leaves it there.
#[test]
fn typing_in_a_thread_in_a_carried_font_sets_it_in_the_font_it_names() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.editRange", &json!({"id": b.0, "start": 0, "end": 0, "insert": "wide "})).unwrap();
    let typed = [a, b].map(|id| imported_frame(&s.doc().unwrap().doc, id).plain_text());
    assert_eq!(typed.concat(), format!("{}wide {}", parts[0], parts[1]));
    assert!(typed[0].len() > parts[0].len(), "the narrower substitute fits more text: {:?}", typed[0]);
    run_on(&mut s, &[a], "object.move", &json!({"dx": 7, "dy": 5}));
    let doc = &s.doc().unwrap().doc;
    assert_eq!([a, b].map(|id| imported_frame(doc, id).plain_text()), typed);
    for id in [a, b] {
        assert_frame_in_named_font(doc, id);
    }
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_in_carried_font(&s, [a, b], &parts);
}

/// Setting an installed font on one frame sets that frame in it. The other frame stays in the font
/// the file carries.
#[test]
fn a_font_set_on_one_frame_leaves_the_other_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("text.setStyle", &json!({"ids": [a.0], "font": "Source Sans 3"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let (first, last) = (imported_frame(doc, a), imported_frame(doc, b));
    assert_eq!(first.runs[0].style.font_family, "Source Sans 3");
    assert_eq!(format!("{}{}", first.plain_text(), last.plain_text()), parts.concat());
    let last_run = last.runs.last().unwrap();
    assert_eq!(last_run.style.font_family, "Zyxwvu Carried");
    let keys: Vec<&str> = last.file_fonts_in_use().iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, ["carried"], "{:?}", last.plain_text());
}

/// A data set that holds the text a thread shows leaves the thread in the font the file carries, and
/// applying it is no undo step.
#[test]
fn applying_the_shown_data_set_keeps_a_thread_in_its_carried_font() {
    let (mut s, [a, b], parts) = session_with_carried_thread();
    s.execute("variable.define", &json!({"name": "Story", "kind": "text"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Story", "ids": [a.0]})).unwrap();
    s.execute("dataset.capture", &json!({"name": "Shown"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("dataset.select", &json!({"name": "Shown"})).unwrap();
    assert_in_carried_font(&s, [a, b], &parts);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// A thread that carries no fonts flows after an edit as [`crate::cmd::threads::reflow`] flows it.
#[test]
fn a_thread_without_carried_fonts_flows_as_before() {
    let (mut before, a, b) = thread_with_carried_font("letters fill the frame in an installed font ".repeat(6).as_str());
    for id in [a, b] {
        let NodeKind::Text(t) = &mut before.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
        for r in &mut t.runs {
            r.style.font_family = "Source Sans 3".into();
            r.style.size *= 2.0;
        }
    }
    let (mut plain, mut edited) = (before.clone(), before.clone());
    // Any frame that is another node than before flows its thread.
    for doc in [&mut plain, &mut edited] {
        let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
        t.cached_ink = None;
    }
    crate::cmd::threads::reflow(&before, &mut plain);
    crate::cmd::fileio::reflow_edited_threads(&before, &mut edited);
    assert_ne!(imported_frame(&edited, a).plain_text(), imported_frame(&before, a).plain_text(), "larger type moves text to the next frame");
    for id in [a, b] {
        assert_eq!(imported_frame(&edited, id), imported_frame(&plain, id), "frame {id:?}");
    }
}

/// Giving a restored thread one writing direction flows it in the font its file carries.
#[test]
fn a_thread_turned_to_one_direction_stays_in_its_carried_font() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.vertical = true;
    crate::cmd::threads::share_orientation(&mut doc);
    assert!(imported_frame(&doc, b).vertical);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), parts.concat());
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// Giving a restored thread one writing direction uses the named font or its substitute when a
/// frame has no binding for that font.
#[test]
fn a_thread_turned_to_one_direction_with_an_unbound_frame_stays_in_the_named_font() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.vertical = true;
    t.file_fonts = None;

    crate::cmd::threads::share_orientation(&mut doc);

    assert!(!imported_frame(&doc, b).vertical);
    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), parts.concat());
    for id in [a, b] {
        assert_frame_in_named_font(&doc, id);
    }
}

/// Make the area frame `id` half as tall.
fn halve_frame(doc: &mut Document, id: NodeId) {
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind else { panic!("not area type") };
    frame.transform(craft_geom::Affine::scale_non_uniform(1.0, 0.5));
}

/// Text that an edit moves between frames in the carried font leaves the font database's generation
/// as it was, so every other layout stays valid.
#[test]
fn an_edit_of_a_thread_in_a_carried_font_keeps_other_layouts() {
    // Other tests change the generation this one reads.
    if !crate::tests::in_own_process("cmd::fileio::tests_aiimport::an_edit_of_a_thread_in_a_carried_font_keeps_other_layouts") {
        return;
    }
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let (s, [a, b], parts) = session_with_carried_thread();
    let before = (*s.doc().unwrap().doc).clone();
    let mut doc = before.clone();
    halve_frame(&mut doc, a);
    let inputs = vectorcraft_text::layout_inputs();
    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);
    assert_eq!(vectorcraft_text::layout_inputs(), inputs);
    let first = imported_frame(&doc, a);
    assert!(first.plain_text().len() < parts[0].len(), "half the frame holds less: {:?}", first.plain_text());
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// Type that takes the carried font from the paragraph style of the frame before it is measured in
/// that font, as the type that had it from the start.
#[test]
fn type_restyled_into_the_carried_font_as_a_thread_flows_is_measured_in_it() {
    let (s, [a, b], parts) = session_with_carried_thread();
    let story = parts.concat();
    let mut doc = (*s.doc().unwrap().doc).clone();
    for (name, family) in [("Carried", "Zyxwvu Carried"), ("Plain", "Source Sans 3")] {
        let font = json!({"font_family": family, "font_style": "Regular"});
        let mut style = vectorcraft_doc::TextStyleDef::new(name, serde_json::Map::new());
        style.char_attrs = font.as_object().cloned().unwrap();
        doc.para_styles.push(style);
    }
    let images = doc.images.clone();
    for (id, text, name, family) in [(a, &story[..5], "Carried", "Zyxwvu Carried"), (b, &story[5..], "Plain", "Source Sans 3")] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let mut style = t.runs[0].style.clone();
        style.font_family = family.into();
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        t.para.style_name = Some(name.into());
        t.file_fonts = None;
        if id == a {
            let font = vectorcraft_doc::FileFont { family: family.into(), style: "Regular".into(), key: "carried".into() };
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
            assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
        }
    }
    let mut before = doc.clone();
    let NodeKind::Text(t) = &mut before.node_mut(a).unwrap().kind else { panic!("not text") };
    t.para.style_name = Some("Plain".into());

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    for (id, part) in [a, b].into_iter().zip(&parts) {
        let t = imported_frame(&doc, id);
        assert_eq!(&t.plain_text(), part);
        assert_frame_in_carried_font(t);
    }
}

/// A frame that keeps its text can return to the font its file carries after a family change.
#[test]
fn a_restyled_frame_can_return_to_its_carried_font() {
    let (mut doc, a, b) = thread_with_carried_font("wide\nw");
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    for (id, text) in [(a, "wide\n"), (b, "w")] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let mut style = t.runs[0].style.clone();
        if id == b {
            // The last paragraph's line is taller than the first frame.
            style.size = 130.0;
        }
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
    }
    load::initialize_file_threads(&mut doc, false, true);
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }

    for family in ["Source Sans 3", font.family.as_str()] {
        let before = doc.clone();
        let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
        for r in &mut t.runs {
            r.style.font_family = family.into();
        }

        crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

        assert_eq!(imported_frame(&doc, a).plain_text(), "wide\n");
        assert_eq!(imported_frame(&doc, b).plain_text(), "w");
        if family == "Source Sans 3" {
            assert_frame_in_named_font(&doc, b);
        }
    }
    for id in [a, b] {
        assert_frame_in_carried_font(imported_frame(&doc, id));
    }
}

/// A frame whose paragraph ends where the next frame, point type now, leaves the thread stays in the font its
/// file carries, also when the frame after it holds type of that family that the file carries no font for.
#[test]
fn a_frame_that_gets_a_paragraph_break_stays_in_its_carried_font_when_the_next_one_leaves() {
    let (doc, a, b) = thread_with_carried_font("wide wide\nw");
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    let images = doc.images.clone();
    for (id, text) in [(a, "wide "), (b, "wide\n"), (c, "w")] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = vectorcraft_doc::CharStyle {
            font_family: font.family.clone(),
            font_style: font.style.clone(),
            // The line of the last frame's letter is taller than the first frame.
            size: if id == c { 130.0 } else { 12.0 },
            ..t.runs[0].style.clone()
        };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        t.file_fonts = None;
        if id != c {
            t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], text)));
            assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
        }
    }
    crate::cmd::threads::mark_continued(&mut doc);
    let before = doc.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.kind = vectorcraft_doc::TextKind::Point;

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    assert_eq!(doc.text_threads, [[a, c]]);
    assert_eq!([a, c].map(|id| imported_frame(&doc, id).plain_text()), ["wide \n", "w"]);
    assert_frame_in_carried_font(imported_frame(&doc, a));
    assert_frame_in_named_font(&doc, c);
}

/// Give the frames of `parts` their text in the carried font, the first frame's in capitals by its
/// paragraph style. Returns the document as it was before the first frame took that style.
fn style_first_frame_in_capitals(doc: &mut Document, parts: &[(NodeId, &str)]) -> Document {
    let first = parts[0].0;
    for (name, all_caps) in [("Caps", true), ("Plain", false)] {
        let mut style = vectorcraft_doc::TextStyleDef::new(name, serde_json::Map::new());
        style.char_attrs.insert("all_caps".into(), json!(all_caps));
        doc.para_styles.push(style);
    }
    let images = doc.images.clone();
    for &(id, text) in parts {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        let style = vectorcraft_doc::CharStyle { all_caps: id == first, font_family: "Zyxwvu Carried".into(), ..t.runs[0].style.clone() };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, style)];
        let name = if id == first { "Caps" } else { "Plain" };
        t.set_all_paras(vectorcraft_doc::ParaStyle { style_name: Some(name.into()), ..Default::default() });
        let font = vectorcraft_doc::FileFont { family: "Zyxwvu Carried".into(), style: "Regular".into(), key: "carried".into() };
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
        assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |k| images.get(k)));
    }
    crate::cmd::threads::mark_continued(doc);
    let mut before = doc.clone();
    let NodeKind::Text(t) = &mut before.node_mut(first).unwrap().kind else { panic!("not text") };
    t.para.style_name = Some("Plain".into());
    before
}

/// Type that a paragraph style sets in capitals as its thread flows leaves a carried font without
/// them, which covers it as typed: the thread takes the substitute.
#[test]
fn type_restyled_into_capitals_its_carried_font_lacks_takes_the_substitute() {
    let story = format!("WIDE {}", "wide letters fill the frame ".repeat(4));
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let before = style_first_frame_in_capitals(&mut doc, &[(a, &story[..5]), (b, &story[5..])]);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    assert_eq!([a, b].map(|id| imported_frame(&doc, id).plain_text()).concat(), story);
    for id in [a, b] {
        for r in &imported_frame(&doc, id).runs {
            assert!(r.style.all_caps, "{:?}", r.text);
        }
        assert_frame_in_named_font(&doc, id);
    }
}

/// Three frames in a carried font with the first paragraph restyled in capitals.
fn thread_with_first_paragraph_restyled() -> (Document, Document, [NodeId; 3]) {
    let (doc, a, b) = thread_with_carried_font("WIDE wide letters w");
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    // Only the last frame has room for its letter: the first is 60 points tall, the second 100.
    halve_frame(&mut doc, b);
    let NodeKind::Text(t) = &mut doc.node_mut(c).unwrap().kind else { panic!("not text") };
    t.runs[0].style.size = 130.0;
    let before = style_first_frame_in_capitals(&mut doc, &[(a, "WIDE "), (b, "wide letters\n"), (c, "w")]);
    (before, doc, [a, b, c])
}

/// A frame with a paragraph of its own that keeps its text stays in the carried font when a paragraph
/// before it is set in capitals the font lacks.
#[test]
fn a_frame_that_keeps_its_text_stays_in_its_carried_font_when_another_is_restyled() {
    let (before, mut doc, [a, b, c]) = thread_with_first_paragraph_restyled();

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let held = [a, b, c].map(|id| imported_frame(&doc, id).plain_text());
    assert_eq!(held.concat(), "WIDE wide letters\nw");
    assert_eq!(held[2], "w");
    assert_frame_in_named_font(&doc, a);
    assert_frame_in_carried_font(imported_frame(&doc, c));
}

/// A resized frame uses the substitute even when it keeps its text and styles.
#[test]
fn a_resized_frame_that_keeps_its_text_takes_the_substitute() {
    let (before, mut doc, [_, _, c]) = thread_with_first_paragraph_restyled();
    let NodeKind::Text(t) = &mut doc.node_mut(c).unwrap().kind else { panic!("not text") };
    let vectorcraft_doc::TextKind::Area { frame } = &mut t.kind else { panic!("not area type") };
    frame.transform(craft_geom::Affine::scale_non_uniform(1.0, 0.99));

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    assert_eq!(imported_frame(&doc, c).plain_text(), "w");
    assert_frame_in_named_font(&doc, c);
}

/// A frame that keeps its text and takes a new paragraph style uses the substitute when the story
/// gives up the carried font.
#[test]
fn a_restyled_frame_that_keeps_its_text_takes_the_substitute() {
    let (before, mut doc, [_, b, c]) = thread_with_first_paragraph_restyled();
    // The edited style after the break applies to the paragraph that starts in the last frame.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    let caps = vectorcraft_doc::ParaStyle { style_name: Some("Caps".into()), ..Default::default() };
    t.set_paragraph_styles(vec![t.para.clone(), caps]);

    crate::cmd::fileio::reflow_edited_threads(&before, &mut doc);

    let last = imported_frame(&doc, c);
    assert_eq!(last.plain_text(), "w");
    assert_eq!(last.para_at(0).style_name.as_deref(), Some("Caps"));
    assert!(last.runs[0].style.all_caps);
    assert!(last.file_fonts_in_use().is_empty());
}

/// Put the art of `doc`'s first layer in a symbol, and open the symbol for editing on that layer.
fn open_in_symbol(doc: &mut Document) {
    let art = Node::group(doc.alloc_id(), doc.layers[0].children().unwrap().to_vec());
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Threaded".into(), dynamic: false, art: Arc::new(art) });
    doc.symbol_edit = Some(vectorcraft_doc::SymbolEdit {
        symbol: "Threaded".into(),
        layer: doc.layers[0].id,
        instance: None,
        xf: craft_geom::Affine::IDENTITY,
        group: true,
        changed: false,
        back_isolation: None,
        back_layer: None,
    });
}

/// Halve frame `id` of the symbol that `doc` edits, and lay out the editing layer and the stored art
/// as an edit does.
fn halve_frame_in_symbol(doc: &mut Document, id: NodeId) {
    let before = doc.clone();
    halve_frame(doc, id);
    crate::cmd::fileio::reflow_edited_threads(&before, doc);
    assert_ne!(imported_frame(doc, id).plain_text(), imported_frame(&before, id).plain_text(), "half the frame holds less");
    let mut wrap = crate::cmd::textwrap::WrapRefreshBudget::new();
    assert!(crate::cmd::symboledit::sync_text_layout(&before, &before, doc, &mut wrap).unwrap());
}

/// While a symbol is edited, its stored art takes the split and the font of the editing layer.
#[test]
fn a_thread_edited_in_a_symbol_stays_in_its_carried_font_in_the_definition() {
    let (s, [a, b], _) = session_with_carried_thread();
    let mut doc = (*s.doc().unwrap().doc).clone();
    open_in_symbol(&mut doc);
    halve_frame_in_symbol(&mut doc, a);

    let stored = doc.symbols[0].art.children().unwrap();
    assert_eq!(stored.iter().map(|n| n.id).collect::<Vec<_>>(), [a, b]);
    for node in stored {
        let NodeKind::Text(t) = &node.kind else { panic!("not text") };
        assert_eq!(t.plain_text(), imported_frame(&doc, node.id).plain_text());
        assert_frame_in_carried_font(t);
    }
}

/// A symbol's story in more carried fonts than one frame draws in is stored in all of them, as the
/// editing layer shows it, while no frame needs more.
#[test]
fn a_story_in_many_fonts_edited_in_a_symbol_keeps_them_in_the_definition() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    // Line breaks in the first frame's last font fill it, so the story in the wide font starts in the second.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.last_mut().unwrap().text.push_str(&"\n".repeat(5));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    load::initialize_file_threads(&mut doc, false, true);
    let mut s = Session::new();
    s.add_document(doc, None);
    let c = NodeId(s.execute("text.thread.add", &json!({"from": b.0, "at": [400, 10]})).unwrap()["id"].as_u64().unwrap());
    let mut doc = (*s.doc().unwrap().doc).clone();
    open_in_symbol(&mut doc);
    halve_frame_in_symbol(&mut doc, b);

    assert_eq!(imported_frame(&doc, a).file_fonts_in_use().len(), most);
    for id in [b, c] {
        assert!(imported_frame(&doc, id).file_fonts_in_use().contains(&last), "frame {id:?}");
    }
    let stored = doc.symbols[0].art.children().unwrap();
    assert_eq!(stored.len(), 3);
    for node in stored {
        let NodeKind::Text(t) = &node.kind else { panic!("not text") };
        let shown = imported_frame(&doc, node.id);
        assert_eq!(t.plain_text(), shown.plain_text());
        assert_eq!(t.file_fonts_in_use(), shown.file_fonts_in_use(), "{:?}", t.plain_text());
    }
}

/// A frame keeps only the thread's fonts that its final runs use.
#[test]
fn threaded_frames_keep_only_the_carried_fonts_they_use() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let images = doc.images.clone();
    let db = vectorcraft_text::FontDb::global();
    let font = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs = vec![vectorcraft_doc::TextRun::new(story, t.runs[0].style.clone())];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    let mut other = font.clone();
    other.family = "Zyxwvu Other Carried".into();
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    let mut style = t.runs[0].style.clone();
    style.font_family = other.family.clone();
    t.runs = vec![vectorcraft_doc::TextRun::new("wide", style)];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![other.clone()], "wide")));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));

    let mut short = doc.clone();
    let NodeKind::Text(t) = &mut short.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs = vec![vectorcraft_doc::TextRun::new("wide ", t.runs[0].style.clone())];
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font.clone()], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    load::initialize_file_threads(&mut doc, false, true);
    load::initialize_file_threads(&mut short, false, true);

    let first = imported_frame(&doc, a);
    let last = imported_frame(&doc, b);
    assert!(first.runs.iter().all(|r| r.style.font_family == font.family));
    assert_eq!(first.file_fonts_in_use(), [font]);
    assert!(last.plain_text().ends_with("wide"));
    assert!(last.file_fonts_in_use().contains(&other));
    let empty = imported_frame(&short, b);
    assert!(empty.plain_text().is_empty());
    assert!(empty.file_fonts.is_none());
}

/// Create a two-frame story with independently embedded subsets of the same font.
fn thread_with_two_subsets(first_part: &str, second_part: &str, advance: f64) -> (Document, NodeId, NodeId) {
    let (mut doc, a, b) = thread_with_carried_font(first_part);
    let first = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let second = vectorcraft_doc::FileFont { key: "second-subset".into(), ..first.clone() };
    let glyphs: Vec<_> = "H i"
        .chars()
        .map(|ch| vectorcraft_text::FileGlyph {
            ch,
            outline: kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, advance - 50.0, 700.0), 0.1),
            advance,
        })
        .collect();
    let info = vectorcraft_text::FileFontInfo {
        family: first.family.clone(),
        style: first.style.clone(),
        postscript: "ZyxwvuCarried-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let bytes = vectorcraft_text::build_file_font(&info, &glyphs).unwrap();
    doc.images.insert(second.key.clone(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
    let images = std::mem::take(&mut doc.images);
    let db = vectorcraft_text::FontDb::global();
    for (id, text, font) in [(a, first_part, first), (b, second_part, second)] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = vec![vectorcraft_doc::TextRun::new(text, t.runs[0].style.clone())];
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![font], text)));
        assert!(db.bind_file_fonts(t, |key| images.get(key)));
    }
    (with_bound_images(doc, images, &[a, b]), a, b)
}

/// An empty frame's subset of the same font leaves the story in the one its type is set in, and stays
/// on the frame.
#[test]
fn an_unused_saved_subset_does_not_veto_an_edits_carried_font() {
    let (doc, a, b) = thread_with_two_subsets("Hi", "", 400.0);
    let texts = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(texts[1].file_fonts_in_use()[0].key, "second-subset");

    let (_, fonts) = load::fit_in_edited_fonts(&doc, &texts, |_| vec![]);
    assert_eq!(fonts.len(), 1);

    let mut resized = doc.clone();
    halve_frame(&mut resized, a);
    crate::cmd::fileio::reflow_edited_threads(&doc, &mut resized);
    assert_eq!(imported_frame(&resized, a).plain_text(), "Hi");
    assert_frame_in_carried_font(imported_frame(&resized, a));
    let empty = imported_frame(&resized, b);
    assert!(empty.plain_text().is_empty());
    assert_eq!(empty.file_fonts_in_use(), texts[1].file_fonts_in_use());
}

/// An empty first frame that names the story's font by another key leaves the story in it.
#[test]
fn an_empty_frames_other_key_for_the_same_font_leaves_the_story_in_it() {
    let (mut doc, a, b) = thread_with_two_subsets("Hi", "", 400.0);
    let same = doc.images["carried"].clone();
    doc.images.insert("second-subset".into(), same);
    let [last, first] = [a, b].map(|id| imported_frame(&doc, id));
    assert_eq!(first.file_fonts_in_use()[0].key, "second-subset");

    let (_, fonts) = load::fit_in_edited_fonts(&doc, &[first, last], |_| vec![]);
    assert_eq!(fonts.len(), 1);
}

#[test]
fn a_native_thread_reopens_with_each_frames_saved_subset() {
    assert_native_thread_keeps_saved_subsets("X\n", "iiii", 1000.0);
}

#[test]
fn a_native_thread_keeps_different_saved_subsets_that_both_cover_the_story() {
    assert_native_thread_keeps_saved_subsets("Hi\n", "iiii", 400.0);
}

fn assert_native_thread_keeps_saved_subsets(first_part: &str, second_part: &str, advance: f64) {
    let (mut doc, a, b) = thread_with_two_subsets(first_part, second_part, advance);
    let subsets = [a, b].map(|id| imported_frame(&doc, id).file_fonts_in_use()[0].clone());
    // Put the first baseline inside the frame and the second line beyond its bottom.
    for id in [a, b] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
        t.area.first_baseline_min = 20.0;
        t.runs[0].style.leading = Some(100.0);
    }

    let mut s = Session::new();
    s.add_document(doc, None);
    let saved = s.execute("document.serialize", &json!({"format": "vectorcraft", "preview": false})).unwrap();
    s.execute("document.open", &json!({"name": "subsets.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();

    let doc = &s.doc().unwrap().doc;
    let db = vectorcraft_text::FontDb::global();
    for ((id, part), subset) in [(a, first_part), (b, second_part)].into_iter().zip(subsets) {
        let t = imported_frame(doc, id);
        assert_eq!(t.plain_text(), part);
        assert_eq!(t.file_fonts_in_use(), std::slice::from_ref(&subset), "{part:?} keeps its saved subset");
        let bytes = &doc.images[&subset.key].bytes;
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty(), "{part:?}");
        for g in laid.glyphs {
            assert!(db.is_file_font(g.font_id), "{part:?}");
            assert_eq!(db.face_by_id(g.font_id).unwrap().file_data(), bytes.as_slice(), "{part:?}");
        }
    }
}

#[test]
fn a_native_thread_keeps_a_partial_subset_when_reflow_leaves_a_frames_text_unchanged() {
    let (mut doc, a, b) = thread_with_two_subsets("HiX", "", 400.0);
    let complete = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let partial = vectorcraft_doc::FileFont { family: "Zyxwvu Partial Carried".into(), style: "Italic".into(), key: "second-subset".into() };
    let NodeKind::Text(last) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    last.file_fonts = None;

    let images = doc.images.clone();
    let NodeKind::Text(first) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    let base = first.runs[0].style.clone();
    let mut alternate = base.clone();
    alternate.font_family = partial.family.clone();
    alternate.font_style = partial.style.clone();
    // The partial subset has i but lacks X.
    first.runs = vec![vectorcraft_doc::TextRun::new("H", base), vectorcraft_doc::TextRun::new("iX", alternate)];
    first.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![complete.clone(), partial.clone()], &first.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(first, |key| images.get(key)));
    assert!(first.file_fonts_in_use().contains(&partial));

    let before = doc.clone();
    // The second frame changes, so the story flows again; all of it still fits the first frame.
    let _ = doc.node_mut(b);
    assert!(crate::cmd::threads::frames_changed(&before, &doc, &[b]));
    crate::cmd::fileio::reflow_threads_keeping_file_fonts(&before, &mut doc);

    let first = imported_frame(&doc, a);
    assert_eq!(first.plain_text(), "HiX");
    assert!(first.file_fonts_in_use().contains(&complete));
    assert!(first.file_fonts_in_use().contains(&partial));
}

#[test]
fn a_native_thread_drops_a_stale_reference_when_rebinding_a_covering_subset() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut stale = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    stale.family = "Zyxwvu Stale Carried".into();

    // The second line's own leading puts it past the bottom of the first frame.
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    let mut style = t.runs[0].style.clone();
    style.font_family = stale.family.clone();
    t.runs.push(vectorcraft_doc::TextRun::new("X", style.clone()));
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![chosen.clone()], &t.plain_text())));

    // The saved subset covers this frame's i until reflow brings in X in the same family.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs[0].style = style;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![stale.clone()], &t.plain_text())));

    load::initialize_file_threads(&mut doc, false, false);

    assert_eq!(imported_frame(&doc, a).plain_text(), "H\n");
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "HXi");
    assert!(last.runs.iter().any(|r| r.style.font_family == stale.family && r.text.contains('X')));
    assert_eq!(last.file_fonts_in_use(), [chosen], "the changed frame keeps only its measuring subset");
}

#[test]
fn a_native_thread_drops_a_locally_covering_subset_when_the_frames_text_changes() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 1000.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut partial = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    partial.family = "Zyxwvu Locally Covered".into();

    // Only the first line fits here. The partial subset covers i on the second line but lacks X on the first.
    let NodeKind::Text(first) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    first.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    first.area.first_baseline_min = 20.0;
    let mut base = first.runs[0].style.clone();
    base.leading = Some(100.0);
    let mut alternate = base.clone();
    alternate.font_family = partial.family.clone();
    first.runs = vec![
        vectorcraft_doc::TextRun::new("H", base.clone()),
        vectorcraft_doc::TextRun::new("X", alternate.clone()),
        vectorcraft_doc::TextRun::new("\nH", base),
        vectorcraft_doc::TextRun::new("i", alternate.clone()),
    ];
    first.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![chosen.clone()], &first.plain_text())));

    let NodeKind::Text(last) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    last.runs[0].style = alternate;
    last.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![partial.clone()], &last.plain_text())));
    assert_eq!(last.file_fonts_in_use(), std::slice::from_ref(&partial));

    load::initialize_file_threads(&mut doc, false, false);

    assert_eq!(imported_frame(&doc, a).plain_text(), "HX\n");
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hii");
    assert_eq!(last.file_fonts_in_use(), [chosen], "the changed frame drops the subset that only covers its own slice");
}

#[test]
fn an_inactive_saved_subset_does_not_veto_a_native_threads_covering_subset() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    let inactive = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    assert_ne!(inactive.key, chosen.key);
    assert_eq!((&inactive.family, &inactive.style), (&chosen.family, &chosen.style));

    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![inactive], "HH")));
    assert!(t.file_fonts_in_use().is_empty());

    load::initialize_file_threads(&mut doc, false, false);

    let first = imported_frame(&doc, a);
    assert_eq!(first.plain_text(), "H\n");
    assert_eq!(first.file_fonts_in_use(), std::slice::from_ref(&chosen));
    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hi");
    assert_eq!(last.file_fonts_in_use(), std::slice::from_ref(&chosen));
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, first);
    assert!(!laid.glyphs.is_empty());
    for glyph in laid.glyphs {
        assert_eq!(db.face_by_id(glyph.font_id).unwrap().file_data(), doc.images[&chosen.key].bytes.as_slice());
    }
}

#[test]
fn a_native_thread_does_not_reactivate_a_saved_reference_with_a_stale_hash() {
    let (mut doc, a, b) = thread_with_two_subsets("H\nH", "i", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut inactive = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    inactive.family = "Zyxwvu Inactive Carried".into();

    // Move the second line into the frame with the inactive reference.
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.area.first_baseline = vectorcraft_doc::FirstBaseline::Fixed;
    t.area.first_baseline_min = 20.0;
    t.runs[0].style.leading = Some(100.0);

    // The saved face covers i, but the frame no longer has the saved text.
    let NodeKind::Text(t) = &mut doc.node_mut(b).unwrap().kind else { panic!("not text") };
    t.runs[0].style.font_family = inactive.family.clone();
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![inactive], "ii")));
    assert!(t.file_fonts_in_use().is_empty());

    load::initialize_file_threads(&mut doc, false, false);

    let last = imported_frame(&doc, b);
    assert_eq!(last.plain_text(), "Hi");
    assert_eq!(last.file_fonts_in_use(), [chosen], "the saved reference with a stale hash stays inactive");
}

/// With no subset covering the whole story, the substitute determines its flow and draws every frame.
#[test]
fn a_thread_no_subset_covers_stays_in_the_substitute() {
    let first_part = format!("X {}", "H ".repeat(120));
    let second_part = "iiii";
    let (mut doc, a, b) = thread_with_two_subsets(&first_part, second_part, 1000.0);
    let mut unbound = doc.clone();
    for id in [a, b] {
        let NodeKind::Text(t) = &mut unbound.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
    }

    load::initialize_file_threads(&mut unbound, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let (first, second) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert_eq!(first.plain_text(), imported_frame(&unbound, a).plain_text(), "the substitute determines where the first frame breaks");
    assert_eq!(format!("{}{}", first.plain_text(), second.plain_text()), format!("{first_part}{second_part}"));
    let db = vectorcraft_text::FontDb::global();
    for t in [first, second] {
        assert!(t.file_fonts_in_use().is_empty());
        let laid = vectorcraft_text::layout(db, t);
        assert!(!laid.glyphs.is_empty());
        assert!(laid.glyphs.iter().all(|g| !db.is_file_font(g.font_id)));
    }
}

/// A subset covering the whole story determines its flow and draws frames that use it.
#[test]
fn a_thread_measures_and_draws_in_the_subset_covering_the_story() {
    let first_part = "H ".repeat(120);
    let (mut doc, a, b) = thread_with_two_subsets(&first_part, "iiii", 1400.0);
    let second = imported_frame(&doc, b).file_fonts_in_use()[0].clone();
    let mut unbound = doc.clone();
    for id in [a, b] {
        let NodeKind::Text(t) = &mut unbound.node_mut(id).unwrap().kind else { panic!("not text") };
        t.file_fonts = None;
    }
    crate::cmd::threads::reflow(&Document::new(1.0, 1.0), &mut unbound);

    let mut only_complete = doc.clone();
    let NodeKind::Text(t) = &mut only_complete.node_mut(a).unwrap().kind else { panic!("not text") };
    t.file_fonts = None;
    load::initialize_file_threads(&mut only_complete, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let first = imported_frame(&doc, a);
    let flowed = first.plain_text();
    assert!(!flowed.is_empty() && flowed.chars().all(|ch| ch == 'H' || ch == ' '), "{flowed:?}");
    let substitute = imported_frame(&unbound, a).plain_text();
    assert!(flowed.len() < substitute.len(), "the wider subset fits less text in the first frame: {flowed:?} vs. {substitute:?}");
    assert_eq!(flowed, imported_frame(&only_complete, a).plain_text(), "the complete subset determines where the first frame breaks");
    assert_eq!(first.file_fonts_in_use(), [second], "the first frame draws in the same subset used to measure it");
}

/// Two threaded frames: the first sets a narrow letter in each of `families` fonts the file carries
/// for it, the second a story in one more, which flows back into the first. Returns the frames and
/// the second frame's font.
fn thread_in_many_fonts(families: usize) -> (Document, NodeId, NodeId, vectorcraft_doc::FileFont) {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let last = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let style = imported_frame(&doc, a).runs[0].style.clone();
    let mut fonts = vec![];
    let mut runs = vec![];
    for i in 0..families {
        let family = format!("Zyxwvu Narrow {i}");
        let info = vectorcraft_text::FileFontInfo {
            family: family.clone(),
            style: last.style.clone(),
            postscript: format!("ZyxwvuNarrow{i}-Regular"),
            ascent: 800.0,
            descent: -200.0,
            fs_type: None,
        };
        let outline = kurbo::Shape::to_path(&kurbo::Rect::new(5.0, 0.0, 45.0, 700.0), 0.1);
        let bytes = vectorcraft_text::build_file_font(&info, &[vectorcraft_text::FileGlyph { ch: 'n', outline, advance: 50.0 }]).unwrap();
        let key = format!("narrow-{i}");
        doc.images.insert(key.clone(), vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes));
        fonts.push(vectorcraft_doc::FileFont { family: family.clone(), style: last.style.clone(), key });
        runs.push(vectorcraft_doc::TextRun::new("n", vectorcraft_doc::CharStyle { font_family: family, ..style.clone() }));
    }
    let images = std::mem::take(&mut doc.images);
    for (id, runs, fonts) in [(a, runs, fonts), (b, vec![vectorcraft_doc::TextRun::new(format!(" {story}"), style)], vec![last.clone()])] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        t.runs = runs;
        t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
        assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    }
    (with_bound_images(doc, images, &[a, b]), a, b, last)
}

/// A frame draws in at most [`vectorcraft_doc::text::MAX_FILE_FONTS`] carried fonts, so a story that
/// puts type in one more there is fitted with that type in the substitute it is drawn in.
#[test]
fn a_frame_with_more_fonts_than_it_draws_in_is_fitted_as_it_is_drawn() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    let mut without_last = doc.clone();
    let NodeKind::Text(t) = &mut without_last.node_mut(b).unwrap().kind else { panic!("not text") };
    t.file_fonts = None;
    load::initialize_file_threads(&mut without_last, false, true);
    load::initialize_file_threads(&mut doc, false, true);

    let first = imported_frame(&doc, a);
    assert!(first.plain_text().len() > most + 1, "the story flows into the first frame: {:?}", first.plain_text());
    assert_eq!(first.plain_text(), imported_frame(&without_last, a).plain_text(), "the last font's type is fitted in the substitute");
    assert_eq!(first.file_fonts_in_use().len(), most);
    assert!(!imported_frame(&doc, b).file_fonts_in_use().contains(&last));

    // With one font fewer the first frame draws in all it needs, the wide one included.
    let (mut doc, a, b, last) = thread_in_many_fonts(most - 1);
    load::initialize_file_threads(&mut doc, false, true);
    assert!(imported_frame(&doc, a).plain_text().len() < first_len(&without_last, a), "the wide font fits less text");
    assert!([a, b].iter().all(|id| imported_frame(&doc, *id).file_fonts_in_use().contains(&last)));
}

fn first_len(doc: &Document, id: NodeId) -> usize {
    imported_frame(doc, id).plain_text().len()
}

/// A story in more carried fonts than one frame draws in keeps them all while no frame needs more.
#[test]
fn a_story_in_many_fonts_keeps_them_when_each_frame_draws_in_few() {
    let most = vectorcraft_doc::text::MAX_FILE_FONTS;
    let (mut doc, a, b, last) = thread_in_many_fonts(most);
    // Line breaks in the first frame's last font fill it, so the second frame's story stays there.
    let images = doc.images.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(a).unwrap().kind else { panic!("not text") };
    t.runs.last_mut().unwrap().text.push_str(&"\n".repeat(12));
    let fonts = t.file_fonts.take().unwrap().fonts;
    t.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(fonts, &t.plain_text())));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key)));
    // The same fonts in another thread, whose first frame needs one more than it draws in.
    let (other, c, d, _) = thread_in_many_fonts(most);
    let full = [c, d].map(|id| {
        let text = NodeKind::Text(Box::new(imported_frame(&other, id).clone()));
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, text)).unwrap();
        id
    });
    doc.text_threads.push(full.to_vec());

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(imported_frame(&doc, a).file_fonts_in_use().len(), most);
    let second = imported_frame(&doc, b);
    assert!(second.plain_text().contains("wide letters"));
    assert!(second.file_fonts_in_use().contains(&last), "{:?}", second.file_fonts_in_use());
    assert!(full.iter().all(|id| !imported_frame(&doc, *id).file_fonts_in_use().contains(&last)), "the other thread has no room for it");
}

#[test]
fn point_type_listed_in_a_thread_keeps_its_own_font_and_stays_out_of_the_story() {
    let (mut doc, a, b) = thread_with_two_subsets("H\n", "HH", 400.0);
    let chosen = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let (point_doc, source, _) = thread_with_carried_font("X");
    let mut point = imported_frame(&point_doc, source).clone();
    point.kind = vectorcraft_doc::TextKind::Point;
    let mut own_font = point.file_fonts_in_use()[0].clone();
    own_font.key = "point-type-font".into();
    doc.images.insert(own_font.key.clone(), point_doc.images["carried"].clone());
    point.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![own_font.clone()], "X")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(&mut point, |key| doc.images.get(key)));
    let id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, NodeKind::Text(Box::new(point)))).unwrap();
    doc.text_threads = vec![vec![a, id, b]];

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(doc.text_threads, [vec![a, b]]);
    let first = imported_frame(&doc, a);
    assert_eq!(format!("{}{}", first.plain_text(), imported_frame(&doc, b).plain_text()), "H\nHH");
    assert_eq!(first.file_fonts_in_use(), [chosen]);
    let point = imported_frame(&doc, id);
    assert_eq!(point.plain_text(), "X");
    assert_eq!(point.file_fonts_in_use(), [own_font]);
}

#[test]
fn a_repeated_frame_keeps_the_fonts_of_its_first_thread() {
    let story = "wide letters fill the frame long before the stand in font would ".repeat(4);
    let (mut doc, a, b) = thread_with_carried_font(&story);
    let first = imported_frame(&doc, a).file_fonts_in_use()[0].clone();
    let mut later = first.clone();
    later.key = "later-thread-font".into();
    let blob = doc.images[&first.key].clone();
    doc.images.insert(later.key.clone(), blob);

    let mut text = imported_frame(&doc, a).clone();
    text.runs = vec![vectorcraft_doc::TextRun::new("wide", text.runs[0].style.clone())];
    text.file_fonts = Some(Box::new(vectorcraft_doc::FileFonts::new(vec![later.clone()], "wide")));
    assert!(vectorcraft_text::FontDb::global().bind_file_fonts(&mut text, |key| doc.images.get(key)));
    let c = doc.alloc_id();
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, Node::new(c, NodeKind::Text(Box::new(text)))).unwrap();
    doc.text_threads = vec![vec![a, b, b], vec![c, b]];

    load::initialize_file_threads(&mut doc, false, true);

    assert_eq!(doc.text_threads, [vec![a, b]]);
    let (first_frame, repeated_frame) = (imported_frame(&doc, a), imported_frame(&doc, b));
    assert!(!repeated_frame.plain_text().is_empty());
    assert_eq!(format!("{}{}", first_frame.plain_text(), repeated_frame.plain_text()), story);
    assert_eq!(repeated_frame.file_fonts_in_use(), [first]);
    assert_eq!(imported_frame(&doc, c).file_fonts_in_use(), [later]);
}

/// Area type that keeps the lines its file laid it out in, in the Single-line Composer: saving and
/// opening it again keeps its lines and its composer, and typing in its last line leaves the lines
/// above alone.
#[test]
fn area_type_from_a_file_keeps_its_lines_through_saving_and_an_edit() {
    use vectorcraft_doc::{Composer, TextKind, TextObject};
    const TEXT: &str = "Small wooden boats leave the harbor twice a day and circle the outer lighthouse before lunch. Bring a warm jacket, \
                        because the afternoon wind can be surprisingly cold even when the morning looks perfectly calm and bright.";
    let db = vectorcraft_text::FontDb::global();
    let ends = |t: &TextObject| -> Vec<usize> { vectorcraft_text::layout(db, t).lines.iter().map(|l| l.end).collect() };
    let made = |width: f64, composer| {
        let mut t = TextObject::point(kurbo::Point::ZERO, TEXT, vectorcraft_doc::CharStyle::default());
        t.xf = kurbo::Affine::IDENTITY;
        t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, width, 400.0), 0.1)) };
        t.para.composer = composer;
        t
    };
    // At a width where the Every-line Composer, which new type has, breaks other lines.
    let (mut t, lines) = (150..260)
        .find_map(|w| {
            let t = made(f64::from(w), Composer::SingleLine);
            let lines = ends(&t);
            (lines != ends(&made(f64::from(w), Composer::EveryLine))).then_some((t, lines))
        })
        .expect("a width the composers differ at");
    t.keep_source_lines(lines.clone(), vec![]);
    let mut doc = Document::new(400.0, 500.0);
    let id = doc.alloc_id();
    let layer = Arc::make_mut(&mut doc.layers[0]);
    layer.children_mut().unwrap().push(Arc::new(Node::new(id, NodeKind::Text(Box::new(t)))));

    let mut s = Session::new();
    for round in 0..2 {
        let saved = vectorcraft_format::save(&doc, false);
        open(&mut s, "lines.vectorcraft", &saved, json!({})).unwrap();
        doc = (*s.doc().unwrap().doc).clone();
        let t = imported_frame(&doc, id);
        assert_eq!((t.para.composer, ends(t)), (Composer::SingleLine, lines.clone()), "opened {round}");
    }
    s.execute("text.setText", &json!({"id": id.0, "text": format!("{TEXT} Yes!")})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let t = imported_frame(doc, id);
    assert!(t.source_lines_in_use().is_none(), "its text isn't the file's any more");
    assert_eq!(ends(t)[..lines.len() - 1], lines[..lines.len() - 1]);

    // Type set in the Every-line Composer stays so, though the Single-line one finds its breaks.
    let mut every = Document::clone(doc);
    let Some(NodeKind::Text(t)) = every.node_mut(id).map(|n| &mut n.kind) else { panic!("type") };
    t.runs[0].text = TEXT.into();
    t.para.composer = Composer::EveryLine;
    t.keep_source_lines(lines.clone(), vec![]);
    open(&mut s, "every.vectorcraft", &vectorcraft_format::save(&every, false), json!({})).unwrap();
    let t = imported_frame(&s.doc().unwrap().doc, id);
    assert_eq!((t.para.composer, ends(t)), (Composer::EveryLine, lines.clone()));

    // From a file that gives no composer, it takes the one that finds them.
    let Some(NodeKind::Text(t)) = every.node_mut(id).map(|n| &mut n.kind) else { panic!("type") };
    t.source_lines.iter_mut().for_each(|kept| kept.composer_unset = true);
    open(&mut s, "unset.vectorcraft", &vectorcraft_format::save(&every, false), json!({})).unwrap();
    let t = imported_frame(&s.doc().unwrap().doc, id);
    assert_eq!((t.para.composer, ends(t)), (Composer::SingleLine, lines));
}
