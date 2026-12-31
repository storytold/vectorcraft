//! Export for Screens rows of plots (HP-GL), CAD drawings (DXF, DWG) and metafiles (EMF, WMF, PICT,
//! CMX): what each file holds, how it is cropped, and the images a drawing links to.

use serde_json::{Value, json};

use super::*;

/// The formats whose files are the same bytes each time they are written.
const DRAWINGS: [&str; 6] = ["hpgl", "dxf", "emf", "wmf", "pict", "cmx"];

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"))
}

fn id(r: &Value) -> u64 {
    r["id"].as_u64().unwrap()
}

/// Two 100 pt artboards, a square on each and one that is half off the first.
fn two_boards() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "artboards": 2}));
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    for (x, y, side) in [(10.0, 10.0, 30.0), (second + 20.0, 40.0, 25.0), (-10.0, 60.0, 20.0)] {
        run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": side, "height": side}));
    }
    s
}

/// `(name, bytes)` of each returned file.
fn files(r: &Value) -> Vec<(String, Vec<u8>)> {
    r["files"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap().to_string(), b64(f))).collect()
}

fn names(r: &Value) -> Vec<String> {
    files(r).into_iter().map(|(name, _)| name).collect()
}

/// A format row for each of `formats`.
fn rows(formats: &[&str]) -> Value {
    formats.iter().map(|format| json!({ "format": format })).collect()
}

#[test]
fn a_row_writes_the_art_of_each_artboard() {
    let mut s = two_boards();
    for format in DRAWINGS {
        let r = run(&mut s, "document.exportForScreens", json!({"formats": rows(&[format])}));
        let written = files(&r);
        assert_eq!(written.len(), 2, "{format}: {r}");
        // The size suffix of a picture row is none of these formats'.
        let extension = super::format(format).unwrap().extensions[0];
        assert_eq!(written[1].0, format!("Artboard-2.{extension}"));
        for (board, (name, bytes)) in written.iter().enumerate() {
            // A drawing of a chosen artboard holds the art over it only when it is asked to.
            let crop = if format == "dxf" { json!(true) } else { Value::Null };
            let alone = run(&mut s, "document.export", json!({"format": format, "artboard": board, "useArtboards": crop}));
            assert_eq!(*bytes, b64(&alone), "{format}: {name}");
        }
        assert_ne!(written[0].1, written[1].1, "{format}: each file holds its own artboard");
    }
}

#[test]
fn a_dwg_row_writes_a_drawing_of_each_artboard() {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = two_boards();
    if !vectorcraft_cad::dwg::DECODES {
        let e = s.execute("document.exportForScreens", &json!({"formats": rows(&["dwg"])})).unwrap_err().to_string();
        assert!(e.contains("Export for Screens writes ") && !e.contains("dwg,"), "{e}");
        return;
    }
    let r = run(&mut s, "document.exportForScreens", json!({"formats": [{"format": "dwg", "version": "2000", "suffix": "@2x"}]}));
    assert_eq!(names(&r), ["Artboard-1.dwg", "Artboard-2.dwg"]);
    let versions: Vec<Vec<u8>> = files(&r).iter().map(|(_, bytes)| bytes[..6].to_vec()).collect();
    assert_eq!(versions, [b"AC1015", b"AC1015"]);
    let e = s.execute("document.exportForScreens", &json!({"formats": [{"format": "dwg", "version": "r12"}]})).unwrap_err().to_string();
    assert!(e.contains("r12"), "{e}");
}

/// Export Selection and Asset Export write the objects alone. A plot has the part of a clipped object that
/// shows, and formats without clips have the whole object, each with a page of its own size, also when one
/// export writes them all.
#[test]
fn each_row_of_a_selection_and_an_asset_is_cropped_as_its_format_draws_it() {
    let mut s = two_boards();
    let member = id(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 60})));
    let clip = id(&run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 20, "height": 20})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, member]}));
    run(&mut s, "select.set", json!({"ids": [member]}));
    let mut all = vec!["png"];
    all.extend(DRAWINGS);
    let selected = files(&run(&mut s, "document.exportForScreens", json!({"selection": "one", "formats": rows(&all)})));
    assert_eq!(selected.len(), all.len());
    for (format, (name, bytes)) in DRAWINGS.iter().zip(&selected[1..]) {
        let alone = run(&mut s, "document.exportSelection", json!({ "format": format }));
        assert_eq!(*bytes, b64(&alone), "{name}");
    }
    let bounds = |s: &mut Session, format: &str| run(s, "document.exportSelection", json!({ "format": format }))["bounds"].clone();
    assert_ne!(bounds(&mut s, "hpgl"), bounds(&mut s, "wmf"), "the clip crops the plot alone");

    run(&mut s, "assets.add", json!({"ids": [member]}));
    let asset = files(&run(&mut s, "assets.export", json!({"formats": rows(&["hpgl"])})));
    let [(name, bytes)] = asset.as_slice() else { panic!("one plot") };
    assert!(name.ends_with(".plt"), "{name}");
    assert_eq!(*bytes, selected[1].1, "the asset's plot is the plot of its object");
}

/// A color has one pen in all the plots of an export, as in the plots of Use Artboards.
#[test]
fn a_color_has_the_same_pen_in_every_plot() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "artboards": 2}));
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    let mut ids = vec![];
    for (x, color) in [(10.0, "#ff0000"), (second + 10.0, "#0000ff")] {
        ids.push(id(&run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30}))));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({ "color": color }));
    }
    let pens = |s: &mut Session, p: Value| -> Vec<String> {
        let plots = files(&run(s, "document.exportForScreens", p));
        plots.iter().map(|(_, plot)| String::from_utf8_lossy(plot).split(';').filter(|c| c.starts_with("SP") && *c != "SP0").collect()).collect()
    };
    assert_eq!(pens(&mut s, json!({"formats": rows(&["hpgl"])})), ["SP1", "SP2"]);
    run(&mut s, "select.set", json!({ "ids": ids }));
    assert_eq!(pens(&mut s, json!({"selection": "each", "formats": rows(&["hpgl"])})), ["SP1", "SP2"]);
    // A given table is used as it is.
    let given = json!({"formats": [{"format": "hpgl", "pens": ["#0000ff", "#ff0000"]}]});
    assert_eq!(pens(&mut s, given), ["SP2", "SP1"]);
}

/// Colors past the last pen are plotted with the pen of the nearest color, and the reply says so once.
#[test]
fn more_colors_than_pens_in_an_export_are_noted() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 400, "height": 400, "artboards": 2}));
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    for i in 0..260u32 {
        let x = if i % 2 == 0 { 10.0 } else { second + 10.0 };
        run(&mut s, "shape.rectangle", json!({"x": x, "y": f64::from(i), "width": 30, "height": 30}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"color": format!("#{:02x}{:02x}00", i % 16 * 16, i / 16 * 8)}));
    }
    let r = run(&mut s, "document.exportForScreens", json!({"formats": rows(&["hpgl"])}));
    assert_eq!(r["warnings"], json!([vectorcraft_cad::hpgl::write::MANY_COLORS]));
}

/// The export picks the art of each file, so a row's own choices of art are not used.
#[test]
fn a_row_cannot_widen_or_narrow_the_art_of_its_files() {
    let mut s = two_boards();
    for format in DRAWINGS {
        let plain = run(&mut s, "document.exportForScreens", json!({"formats": rows(&[format])}));
        let wide = run(&mut s, "document.exportForScreens", json!({"formats": [{"format": format, "useArtboards": false}]}));
        assert_eq!(files(&wide), files(&plain), "{format}");
        let narrow = json!({"formats": [{"format": format}, {"format": format, "rect": [10, 10, 20, 20]}]});
        let narrow = run(&mut s, "document.exportForScreens", narrow);
        assert_eq!(files(&narrow), files(&plain), "{format}");
        let label = super::format(format).unwrap().label;
        let note = json!(format!("`formats[1].rect` was not used: {label} files don't read it"));
        assert!(narrow["warnings"].as_array().unwrap().contains(&note), "{format}: {}", narrow["warnings"]);
    }
    let row = json!({"formats": [{"format": "dxf", "selectedOnly": true}], "settings": {"dxf": {"selectedOnly": true}}});
    let r = run(&mut s, "document.exportForScreens", row);
    let note = |place: &str| format!("`{place}.selectedOnly` was not used: `selection` exports the selected objects alone");
    assert_eq!(r["warnings"], json!([note("formats[0]"), note("settings.dxf")]));
    let null = json!({"formats": [{"format": "dxf", "selectedOnly": null}], "settings": {"dxf": {"selectedOnly": null}}});
    let r = run(&mut s, "document.exportForScreens", null);
    assert_eq!(r["warnings"], json!([]));
}

/// A drawing whose image can't be written is not written either.
#[test]
fn a_drawing_is_not_written_without_its_images() {
    let mut s = super::tests_svg::image_session();
    let formats = rows(&["dxf"]);
    let image = names(&run(&mut s, "document.exportForScreens", json!({ "formats": formats }))).remove(1);
    let dir = vectorcraft_testkit::TempDir::new("screens-drawing-blocked");
    std::fs::create_dir(dir.join(&image)).unwrap();
    let p = json!({"folder": dir.to_string_lossy(), "formats": formats});
    s.execute("document.exportForScreens", &p).unwrap_err();
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1, "only the folder in the image's place");
}

/// A preset in a row sets its options over the settings of the format, which the dialog keeps for every option.
#[test]
fn a_row_with_a_drawing_preset_has_the_options_of_that_preset() {
    let mut s = two_boards();
    let settings = json!({"dxf": {"dxfPreset": "custom", "version": "2018", "includeHatches": true, "groupBlocks": true}});
    let row = json!({"format": "dxf", "dxfPreset": "cnc", "unit": "in"});
    let r = run(&mut s, "document.exportForScreens", json!({"artboard": 0, "settings": settings, "formats": [row]}));
    let wanted = json!({"format": "dxf", "artboard": 0, "useArtboards": true, "dxfPreset": "cnc", "unit": "in", "groupBlocks": true});
    assert_eq!(files(&r)[0].1, b64(&run(&mut s, "document.export", wanted)));
}

/// A clip that hides a whole object leaves nothing of it in a picture or a plot, and a DXF drawing still
/// has it, so each format has a file of the objects it shows. The dialog's count of files goes by the same rule.
#[test]
fn an_object_its_clip_hides_has_a_file_only_in_the_formats_without_clips() {
    let mut s = two_boards();
    let hidden = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})));
    let shown = id(&run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 10, "height": 10})));
    let clip = id(&run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 40, "height": 40})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, hidden, shown]}));
    run(&mut s, "select.set", json!({"ids": [hidden, shown]}));
    for (formats, count) in [(rows(&["dxf"]), 2), (rows(&["hpgl"]), 1), (rows(&["png"]), 1), (rows(&["png", "dxf"]), 3)] {
        let p = json!({"selection": "each", "formats": formats});
        let written = names(&run(&mut s, "document.exportForScreens", p.clone()));
        assert_eq!(written.len(), count, "{p}: {written:?}");
        assert_eq!(super::screen_file_names(&s, &p).unwrap(), written, "{p}");
        assert_eq!(super::screens::first_file(&s, &p).unwrap(), written[0], "{p}");
    }
}

/// A file per object leaves out the formats that draw nothing of it: a placed image, clipped or not, and an
/// Intertwine group of one have no plot, no CMX file, no DXF drawing without images and none of R12, which
/// has no images. As one file, the selection keeps its plot, with the warning.
#[test]
fn an_image_has_no_file_in_the_formats_that_leave_images_out() {
    for held in ["alone", "clipped", "intertwined"] {
        let mut s = super::tests_svg::image_session();
        if held == "clipped" {
            run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 2, "height": 2}));
            run(&mut s, "select.all", json!({}));
            run(&mut s, "object.clippingMask.make", json!({}));
        } else if held == "intertwined" {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let id = d.alloc_id();
            let members = std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
            let children = std::mem::take(members);
            members.push(std::sync::Arc::new(vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Intertwine { children })));
        }
        run(&mut s, "select.all", json!({}));
        let png = json!({"format": "png"});
        for (row, count) in [
            (json!({"format": "hpgl"}), 1),
            (json!({"format": "cmx"}), 1),
            (json!({"format": "dxf", "includeImages": false}), 1),
            (json!({"format": "dxf", "version": "R12"}), 1),
            (json!({"format": "wmf"}), 2),
        ] {
            let p = json!({"selection": "each", "formats": [png, row]});
            let written = names(&run(&mut s, "document.exportForScreens", p.clone()));
            assert_eq!(written.len(), count, "{held}, {p}: {written:?}");
            assert_eq!(super::screen_file_names(&s, &p).unwrap(), written, "{held}, {p}");
            let alone = json!({"selection": "each", "formats": [row]});
            assert_eq!(s.execute("document.exportForScreens", &alone).is_ok(), count == 2, "{held}, {alone}");
            assert_eq!(super::screen_first_file(&s, &alone).is_ok(), count == 2, "{held}, {alone}");
        }
        let one = run(&mut s, "document.exportForScreens", json!({"selection": "one", "formats": rows(&["hpgl"])}));
        assert_eq!(names(&one).len(), 1, "{one}");
    }
}

/// Full Document measures a plot by what it draws: a placed image, which a plot leaves out, does not move
/// its origin.
#[test]
fn a_plot_of_the_full_document_has_the_page_of_the_art_it_draws() {
    let mut s = super::tests_svg::image_session();
    run(&mut s, "shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20}));
    let r = run(&mut s, "document.exportForScreens", json!({"fullDocument": true, "formats": rows(&["png", "hpgl"])}));
    let alone = run(&mut s, "document.export", json!({"format": "hpgl", "useArtboards": false}));
    assert_eq!(files(&r)[1].1, b64(&alone));
}

#[test]
fn the_warnings_of_a_plot_are_in_the_reply() {
    let mut s = super::tests_svg::image_session();
    run(&mut s, "select.all", json!({}));
    let alone = run(&mut s, "document.exportSelection", json!({"format": "hpgl"}));
    assert!(alone["warnings"].to_string().contains("placed images are left out"), "{alone}");
    let r = run(&mut s, "document.exportForScreens", json!({"selection": "one", "formats": rows(&["hpgl"])}));
    assert_eq!(r["warnings"], alone["warnings"]);
}

/// A drawing links to its images by name, so they are written into its folder, once for the drawings in
/// that folder that show them.
#[test]
fn a_drawing_brings_the_images_it_links_to() {
    let mut s = super::tests_svg::image_session();
    let dir = vectorcraft_testkit::TempDir::new("screens-drawing-images");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let formats = json!([{"format": "dxf"}, {"format": "dxf", "version": "2000", "suffix": "-old"}]);
    let p = json!({"folder": folder, "subfolders": true, "formats": formats});
    let r = run(&mut s, "document.exportForScreens", p.clone());
    let written: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    let images: Vec<&str> = written.iter().copied().filter(|f| f.ends_with(".png")).collect();
    let [image] = images.as_slice() else { panic!("one image: {written:?}") };
    let name = image.strip_prefix(&format!("{folder}/DXF/")).unwrap_or_else(|| panic!("{image}"));
    assert!(std::fs::read(image).unwrap().starts_with(b"\x89PNG"));
    let drawings: Vec<&str> = written.iter().copied().filter(|f| f.ends_with(".dxf")).collect();
    assert_eq!(drawings.len(), 2, "{written:?}");
    for drawing in drawings {
        assert!(std::fs::read_to_string(drawing).unwrap().contains(name), "{drawing}");
    }
    // Written again, the image that is there already is left as it is and is still listed.
    let before = std::fs::metadata(image).unwrap().modified().unwrap();
    let again = run(&mut s, "document.exportForScreens", p);
    assert_eq!(again["files"], r["files"]);
    assert_eq!(std::fs::metadata(image).unwrap().modified().unwrap(), before);

    let r = run(&mut s, "document.exportForScreens", json!({"zip": true, "formats": formats}));
    let zipped = r["files"].as_array().unwrap();
    assert_eq!((zipped.len(), &zipped[1]), (3, &json!(name)), "the image follows the first drawing that shows it");
    let r = run(&mut s, "document.exportForScreens", json!({"formats": [{"format": "dxf", "includeImages": false}]}));
    assert_eq!(names(&r).len(), 1, "a drawing without images comes alone");
}

/// In the settings of a drawing, `scale` is the drawing's own option. A row's `scale` is the size of a
/// picture, which a drawing does not have, and so is a `scale` in the settings of another format.
#[test]
fn the_settings_of_a_drawing_take_its_scale() {
    let mut s = two_boards();
    let settings = json!({"dxf": {"scale": 10, "unit": "cm"}, "hpgl": {"scale": 10}});
    let formats = json!([{"format": "dxf", "scale": "2x"}, {"format": "hpgl"}]);
    let r = run(&mut s, "document.exportForScreens", json!({"artboard": 0, "settings": settings, "formats": formats}));
    let scaled = run(&mut s, "document.export", json!({"format": "dxf", "artboard": 0, "useArtboards": true, "scale": 10, "unit": "cm"}));
    assert_eq!(files(&r)[0].1, b64(&scaled));
    let notes: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("scale")).collect();
    assert_eq!(notes, ["`settings.hpgl.scale` was not used: only a row of `formats` sets it"]);
}

/// An option that the format refuses stops the export before the folder is made.
#[test]
fn a_refused_option_leaves_no_files() {
    let mut s = two_boards();
    let dir = vectorcraft_testkit::TempDir::new("screens-refused-drawing");
    let folder = dir.join("out");
    let mut cases = vec![
        (json!({"format": "hpgl", "origin": "middle"}), Value::Null, "`origin` must be one of"),
        (json!({"format": "dxf", "unit": "furlong"}), Value::Null, "furlong"),
        (json!({"format": "txt"}), Value::Null, "Export for Screens writes "),
        (json!({"format": "pict", "useArtboards": "yes"}), Value::Null, "useArtboards must be true or false"),
        (json!({"format": "hpgl", "useArtboards": true}), json!({"hpgl": {"useArtboards": 1}}), "useArtboards must be true or false"),
    ];
    for format in ["dxf", "dwg"] {
        if format == "dwg" && !vectorcraft_cad::dwg::DECODES {
            continue;
        }
        let text = "`selectedOnly` must be true or false";
        cases.push((json!({"format": format, "selectedOnly": "yes"}), Value::Null, text));
        cases.push((json!({"format": format, "selectedOnly": false}), json!({(format): {"selectedOnly": 1}}), text));
    }
    for (row, settings, text) in cases {
        let p = json!({"folder": folder.to_string_lossy(), "formats": [{"format": "png"}, row], "settings": settings});
        let e = s.execute("document.exportForScreens", &p).unwrap_err().to_string();
        assert!(e.contains(text) && e.contains("document.exportForScreens"), "{e}");
        assert!(!folder.exists(), "{e}");
    }
}

#[test]
fn a_zero_width_artboard_is_refused_before_creating_the_folder() {
    let mut s = two_boards();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let rect = &mut doc.artboards[0].rect;
    rect.x1 = rect.x0;
    let dir = vectorcraft_testkit::TempDir::new("screens-zero-width");
    let folder = dir.join("out");
    for format in ["hpgl", "cmx", "emf"] {
        let p = json!({"folder": folder.to_string_lossy(), "artboard": 0, "formats": rows(&["svg", format])});
        let e = s.execute("document.exportForScreens", &p).unwrap_err().to_string();
        assert!(e.contains("the export region is empty") && e.contains("document.exportForScreens"), "{format}: {e}");
        assert!(!folder.exists(), "{format}");
    }
}

#[test]
fn full_document_writes_all_art_to_dxf_and_all_artboards_to_pdf() {
    let mut s = two_boards();
    let r = run(&mut s, "document.exportForScreens", json!({"fullDocument": true, "formats": rows(&["pdf", "dxf"])}));
    let written = files(&r);
    let [(pdf_name, pdf), (dxf_name, dxf)] = written.as_slice() else { panic!("expected one PDF and one DXF") };
    assert!(pdf_name.ends_with(".pdf") && dxf_name.ends_with(".dxf"));
    let drawing = run(&mut s, "document.export", json!({"format": "dxf", "useArtboards": false}));
    assert_eq!(*dxf, b64(&drawing));
    assert_eq!(vectorcraft_pdf::import(pdf).unwrap().artboards.len(), 2);
}

#[test]
fn an_oversized_pict_leaves_no_files() {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 32_768, "height": 100}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}));
    let dir = vectorcraft_testkit::TempDir::new("screens-oversized-pict");
    let folder = dir.join("out");
    let p = json!({"folder": folder.to_string_lossy(), "formats": rows(&["svg", "pict"])});
    let e = s.execute("document.exportForScreens", &p).unwrap_err().to_string();
    assert!(e.contains("32,767 points") && e.contains("document.exportForScreens"), "{e}");
    assert!(!folder.exists());
}
