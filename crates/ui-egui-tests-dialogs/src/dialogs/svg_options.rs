use std::sync::Arc;

use serde_json::json;
use vectorcraft_render::effects::stroke::with_trim_inner_lobes;
use vectorcraft_ui_egui::{
    VectorcraftApp,
    testing::steps::dialogs::svg_options::{Mode, open_with},
};

mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use vectorcraft_engine::Session;

    use super::super::tests_export::{confirm, frame, set};
    use super::super::tests_raster_formats::fields;
    use super::*;
    use crate::Services;

    include!("../../../ui-egui/src/tests/support/dialogs/svg_options/tests.rs");

    #[test]
    fn svg_options_write_and_remember_units_and_decimals() {
        let (mut app, written) = app();
        start(&mut app, Mode::Export, "/tmp/out.svg", false);
        set(&mut app, "responsive", json!(false));
        set(&mut app, "units", json!("mm"));
        set(&mut app, "decimals", json!(1));
        confirm(&mut app);
        let svg = text(&written, 0);
        assert!(svg.contains("mm\"") && svg.contains("viewBox=\"0 0 120 80\""), "{svg}");
        assert_eq!(app.ui.svg_options["decimals"], 1);
        start(&mut app, Mode::Export, "/tmp/out.svg", false);
        assert_eq!(fields(&app).text("units"), Some("mm"));
        set(&mut app, "responsive", json!(true));
        confirm(&mut app);
        let svg = text(&written, 2);
        assert!(!svg.contains("mm\"") && svg.contains("viewBox=\"0 0 120 80\""), "{svg}");
    }

    #[test]
    fn legacy_svg_saves_keep_document_units() {
        for mode in [Mode::Save, Mode::SaveCopy] {
            for last in [json!({"responsive": false}), json!({"responsive": false, "units": "px"})] {
                let (mut app, written) = app();
                let original = std::env::temp_dir().join("vc-original.svg").to_string_lossy().replace('\\', "/");
                let path = std::env::temp_dir().join("vc-saved.svg").to_string_lossy().replace('\\', "/");
                app.run("document.setUnits", json!({"units": "millimeters"})).unwrap();
                app.run("file.saveAs", json!({"path": original, "svg": {"responsive": false}})).unwrap();
                let before = vectorcraft_svg::import(&text(&written, 0)).unwrap();
                app.ui.svg_options = last;
                start(&mut app, mode, &path, false);
                confirm(&mut app);
                let after = vectorcraft_svg::import(&text(&written, 1)).unwrap();
                assert_eq!(after.units, vectorcraft_doc::Unit::Millimeters, "{mode:?}: {}", text(&written, 1));
                let (a, b) = (before.artboards[0].rect, after.artboards[0].rect);
                assert!((a.width() - b.width()).abs() < 1e-6 && (a.height() - b.height()).abs() < 1e-6, "{mode:?}: {a:?} -> {b:?}");
                let expected = if mode == Mode::SaveCopy { &original } else { &path };
                assert_eq!(app.session.active().unwrap().path.as_deref(), Some(expected.as_str()));
            }
        }
    }

    #[test]
    fn standard_open_svg_save_options_keep_physical_size_after_a_responsive_export() {
        for mode in [Mode::Save, Mode::SaveCopy] {
            for pathless in [false, true] {
                let (mut app, written) = app();
                let source = std::env::temp_dir().join("vc-standard-source.svg").to_string_lossy().replace('\\', "/");
                let path = std::env::temp_dir().join("vc-standard-saved.svg").to_string_lossy().replace('\\', "/");
                let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48"/></svg>"#;
                vectorcraft_engine::cmd::fileio::open_bytes_with(
                    &mut app.session,
                    &source,
                    svg,
                    (!pathless).then(|| source.clone()),
                    &json!({"svgSizing": "standard"}),
                )
                .unwrap();
                app.ui.svg_options = json!({"responsive": true, "units": "px"});
                start(&mut app, mode, &path, false);
                assert_eq!(fields(&app).bool("responsive"), Some(false));
                assert_eq!(fields(&app).text("units"), Some("pt"));
                confirm(&mut app);
                let bytes = text(&written, 0);
                let (doc, _, _) = vectorcraft_svg::import_finding_with_sizing(
                    &bytes,
                    &Default::default(),
                    &Default::default(),
                    vectorcraft_svg::ImportSizing::Standard,
                )
                .unwrap();
                assert_eq!(doc.artboards[0].rect.width(), 72.0);
            }
        }
    }

    #[test]
    fn svg_saves_keep_explicit_units_and_allow_pixel_overrides() {
        for mode in [Mode::Save, Mode::SaveCopy] {
            let (mut app, written) = app();
            let path = std::env::temp_dir().join("vc-explicit.svg").to_string_lossy().replace('\\', "/");
            app.run("document.setUnits", json!({"units": "millimeters"})).unwrap();
            app.run("file.saveAs", json!({"path": path, "svg": {"responsive": false, "units": "in"}})).unwrap();
            app.ui.svg_options = json!({"responsive": false, "units": "px"});
            start(&mut app, mode, &path, false);
            confirm(&mut app);
            assert_eq!(vectorcraft_svg::import(&text(&written, 1)).unwrap().units, vectorcraft_doc::Unit::Inches);
            start(&mut app, mode, &path, false);
            set(&mut app, "units", json!("px"));
            confirm(&mut app);
            assert_eq!(vectorcraft_svg::import(&text(&written, 2)).unwrap().units, vectorcraft_doc::Unit::Pixels);
        }
    }

    /// A pixel document saved at a physical size: a plain save reopens in the root's units, and
    /// with Preserve Editing the preview and the file both keep the document's pixels for an
    /// import as plain art.
    #[test]
    fn pixel_document_at_a_physical_size_keeps_its_units_only_with_preserve_editing() {
        for mode in [Mode::Save, Mode::SaveCopy] {
            for preserve in [false, true] {
                let (mut app, written) = app();
                app.run("file.new", json!({"width": 144, "height": 72})).unwrap();
                app.run("document.setUnits", json!({"units": "pixels"})).unwrap();
                start(&mut app, mode, "/tmp/pixel-physical.svg", false);
                set(&mut app, "responsive", json!(false));
                set(&mut app, "units", json!("in"));
                set(&mut app, "preserveEditing", json!(preserve));
                set(&mut app, "showCode", json!(true));
                let preview = code(&mut app, None);
                confirm(&mut app);
                let saved = text(&written, 0);
                for svg in [&preview, &saved] {
                    assert!(svg.contains("width=\"2in\""), "{mode:?}: {svg}");
                    assert_eq!(svg.contains("<vectorcraft:settings"), preserve, "{mode:?}, preserve {preserve}: {svg}");
                    let back = vectorcraft_svg::import(svg).unwrap();
                    let units = if preserve { vectorcraft_doc::Unit::Pixels } else { vectorcraft_doc::Unit::Inches };
                    assert_eq!(back.units, units, "{mode:?}, preserve {preserve}");
                    assert!((back.artboards[0].rect.width() - 144.0).abs() < 1e-6, "{mode:?}: {svg}");
                }
            }
        }
    }

    #[test]
    fn restored_standard_svg_save_dialog_keeps_root_units_after_an_export() {
        for physical in [false, true] {
            for pathless in [false, true] {
                for mode in [Mode::Save, Mode::SaveCopy] {
                    let (mut app, written) = app();
                    app.run("file.new", json!({"width": 96, "height": 48})).unwrap();
                    let source = std::env::temp_dir().join("vc-restored-source.svg").to_string_lossy().replace('\\', "/");
                    let path = std::env::temp_dir().join("vc-restored-saved.svg").to_string_lossy().replace('\\', "/");
                    app.run("document.setUnits", json!({"units": "pixels"})).unwrap();
                    let rect = app.session.doc().unwrap().doc.artboards[0].rect;
                    app.run("file.saveAs", json!({"path": source, "svg": {"preserveEditing": true, "units": if physical { "pt" } else { "px" }}}))
                        .unwrap();
                    let svg = text(&written, 0);
                    let result = vectorcraft_engine::cmd::fileio::open_bytes_with(
                        &mut app.session,
                        &source,
                        svg.as_bytes(),
                        (!pathless).then(|| source.clone()),
                        &json!({"svgSizing": "standard"}),
                    )
                    .unwrap();
                    assert_eq!(result["restored"], true);
                    app.ui.svg_options = json!({"responsive": true, "units": "pt"});
                    let history = app.session.doc().unwrap().history.undo.len();
                    for index in 1..=2 {
                        start(&mut app, mode, &path, false);
                        assert_eq!(fields(&app).text("units"), Some(if physical { "pt" } else { "document" }));
                        assert_eq!(fields(&app).bool("preserveEditing"), Some(true));
                        let journal = app.session.journal.len();
                        confirm(&mut app);
                        assert_eq!(app.session.doc().unwrap().history.undo.len(), history);
                        assert_eq!(app.session.journal.len(), journal + 1);
                        let svg = text(&written, index);
                        let (external, _, _) = vectorcraft_svg::import_finding_with_sizing(
                            &svg,
                            &Default::default(),
                            &Default::default(),
                            if physical { vectorcraft_svg::ImportSizing::Standard } else { vectorcraft_svg::ImportSizing::Legacy },
                        )
                        .unwrap();
                        assert_eq!(external.artboards[0].rect, rect, "{mode:?}: {svg}");
                    }
                }
            }
        }
    }

    #[test]
    fn svg_export_normalizes_save_only_document_units() {
        for save_mode in [Mode::Save, Mode::SaveCopy] {
            for selection in [false, true] {
                for unit in ["document", "mm"] {
                    let (mut app, written) = app();
                    app.run("document.setUnits", json!({"units": "millimeters"})).unwrap();
                    start(&mut app, save_mode, "/tmp/saved.svg", false);
                    set(&mut app, "responsive", json!(false));
                    set(&mut app, "units", json!(unit));
                    confirm(&mut app);
                    assert_eq!(app.ui.svg_options["units"], unit);
                    start(&mut app, Mode::Export, "/tmp/exported.svg", selection);
                    let expected = if unit == "document" { "px" } else { unit };
                    assert_eq!(fields(&app).text("units"), Some(expected));
                    confirm(&mut app);
                    let doc = vectorcraft_svg::import(&text(&written, 1)).unwrap();
                    let expected = if unit == "document" { vectorcraft_doc::Unit::Pixels } else { vectorcraft_doc::Unit::Millimeters };
                    assert_eq!(doc.units, expected);
                }
            }
        }
    }

    #[test]
    fn svg_export_keeps_pixels_when_legacy_options_omit_units() {
        let (mut app, written) = app();
        let path = std::env::temp_dir().join("vc-export.svg").to_string_lossy().replace('\\', "/");
        app.run("document.setUnits", json!({"units": "millimeters"})).unwrap();
        app.ui.svg_options = json!({"responsive": false});
        start(&mut app, Mode::Export, &path, false);
        confirm(&mut app);
        assert_eq!(vectorcraft_svg::import(&text(&written, 0)).unwrap().units, vectorcraft_doc::Unit::Pixels);
    }

    /// Show Code rewrites a tight arc's wide stroke when trimming changes without a document edit.
    #[test]
    fn show_code_refreshes_when_stroke_trimming_changes() {
        let (mut app, _) = app();
        let k = 10.0 * 0.552_284_749_8;
        app.run(
            "path.create",
            json!({"anchors": [
                {"x": 80, "y": 40, "out": [80, 40.0 + k]},
                {"x": 70, "y": 50, "in": [70.0 + k, 50], "out": [70.0 - k, 50]},
                {"x": 60, "y": 40, "in": [60, 40.0 + k], "out": [60, 40.0 - k]},
                {"x": 70, "y": 30, "in": [70.0 - k, 30]}
            ]}),
        )
        .unwrap();
        app.run("paint.setFill", json!({"none": true})).unwrap();
        app.run("stroke.set", json!({"weight": 50, "cap": "butt"})).unwrap();
        start(&mut app, Mode::Export, "/tmp/code.svg", false);
        set(&mut app, "styling", json!("presentation"));
        set(&mut app, "showCode", json!(true));
        let revision = app.session.active().unwrap().revision;
        let full = with_trim_inner_lobes(false, || code(&mut app, None));
        let trimmed = with_trim_inner_lobes(true, || code(&mut app, None));
        assert!(full.contains("stroke-width=\"50\""), "{full}");
        assert!(trimmed.contains("<svg ") && !trimmed.contains("stroke-width=\"50\""), "{trimmed}");
        assert_eq!(app.session.active().unwrap().revision, revision);
    }

    /// Show Code under read roots draws no SVG of a document that links a JavaScript file outside
    /// them: it shows the error, which names no file or folder. Without roots it shows the link.
    #[test]
    fn show_code_leaves_out_a_linked_javascript_file_outside_the_read_roots() {
        let tmp = std::env::temp_dir();
        let root = tmp.join(format!("vc-svg-code-root-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let script = tmp.join(format!("vc-svg-code-away-{}", std::process::id())).join("menu.js").to_string_lossy().into_owned();
        let (mut app, _) = app();
        app.run("svgInteractivity.addFile", json!({"file": script})).unwrap();
        start(&mut app, Mode::Export, "/tmp/code.svg", false);
        set(&mut app, "showCode", json!(true));
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap().unwrap();
        let confined = code(&mut app, Some(&roots));
        assert!(confined.contains("a linked JavaScript file is outside the read roots"), "{confined}");
        assert!(!confined.contains("menu.js") && !confined.contains("vc-svg-code"), "{confined}");
        let shown = code(&mut app, None);
        assert!(shown.contains(&format!("<script xlink:href=\"{script}\"/>")), "{shown}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Show Code under read roots draws no SVG that would name a linked image's file outside them
    /// (Images: Link): it shows the error, which names no file or folder. Embedded pixels are
    /// shown, and without roots the link is shown.
    #[test]
    fn show_code_leaves_out_a_linked_image_file_outside_the_read_roots() {
        let tmp = std::env::temp_dir();
        let root = tmp.join(format!("vc-svg-image-root-{}", std::process::id()));
        let away = tmp.join(format!("vc-svg-image-away-{}", std::process::id()));
        for dir in [&root, &away] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let photo = away.join("photo.png").to_string_lossy().into_owned();
        let mut png = vec![];
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 40, 40, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&photo, png).unwrap();
        let (mut app, _) = app();
        app.run("file.place", json!({"path": photo, "link": true, "at": [50, 50]})).unwrap();
        start(&mut app, Mode::Export, "/tmp/code.svg", false);
        set(&mut app, "showCode", json!(true));
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&root], &[]).unwrap().unwrap();
        let embedded = code(&mut app, Some(&roots));
        assert!(embedded.contains("data:image/png;base64,") && !embedded.contains(&photo), "{embedded}");
        set(&mut app, "images", json!("link"));
        let confined = code(&mut app, Some(&roots));
        assert!(confined.contains("a linked image file is outside the read roots"), "{confined}");
        assert!(!confined.contains("photo.png") && !confined.contains("vc-svg-image"), "{confined}");
        let shown = code(&mut app, None);
        assert!(shown.contains(&format!("xlink:href=\"{photo}\"")), "{shown}");
        for dir in [root, away] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Show Code under Export Selection shows the SVG that OK writes: the selection alone, cropped
    /// to it with what its effects draw, not the whole document.
    #[test]
    fn show_code_under_export_selection_shows_the_selection() {
        let (mut app, written) = app();
        app.run("shape.rectangle", json!({"x": 70, "y": 40, "width": 20, "height": 20})).unwrap();
        app.run("effect.apply", json!({"effect": "stylize.dropShadow"})).unwrap();
        start(&mut app, Mode::Export, "/tmp/selection.svg", true);
        set(&mut app, "showCode", json!(true));
        let code = code(&mut app, None);
        confirm(&mut app);
        let svg = text(&written, 0);
        assert_eq!(written.borrow()[0].0, "/tmp/selection.svg");
        assert_eq!(code, svg, "Show Code shows what OK writes");
        // The shadow reaches past the 21-point square, and the other rectangle is left out.
        assert!(!svg.contains("viewBox=\"0 0 120 80\"") && !svg.contains("viewBox=\"0 0 21 21\""), "{svg}");
        assert!(!svg.contains("width=\"40\""), "{svg}");
        assert_eq!(svg.matches("<rect").count(), 1, "{svg}");
        assert!(svg.contains("width=\"20\" height=\"20\"") && svg.contains("<feOffset"), "{svg}");
    }

    #[test]
    fn all_artboards_export_one_file_each() {
        let (mut app, written) = app();
        start(&mut app, Mode::Export, "/tmp/set.svg", false);
        confirm(&mut app);
        let names: Vec<String> = written.borrow().iter().map(|(p, _)| p.clone()).collect();
        assert_eq!(names, ["/tmp/set-Artboard-1.svg", "/tmp/set-Artboard-2.svg"]);
    }

    /// #4646: Save As SVG through the dialog keeps the units and a ruler guide only with Preserve
    /// Editing, in Show Code and in the file alike; Export As, even after that save, writes a plain
    /// SVG.
    #[test]
    fn save_as_svg_keeps_units_and_guides_only_with_preserve_editing() {
        let (mut app, written) = app();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        app.run("guide.add", json!({"vertical": true, "pos": 50})).unwrap();
        for (i, preserve) in [false, true].into_iter().enumerate() {
            app.run("file.saveAs", json!({"path": "/tmp/doc.svg"})).unwrap();
            frame(&mut app);
            set(&mut app, "preserveEditing", json!(preserve));
            set(&mut app, "showCode", json!(true));
            let preview = code(&mut app, None);
            confirm(&mut app);
            let saved = text(&written, i);
            for svg in [&preview, &saved] {
                let kept = svg.contains("units=\"millimeters\"") && svg.contains("<vectorcraft:guide orientation=\"vertical\"");
                assert_eq!(kept, preserve, "preserve {preserve}: {svg}");
                assert_eq!(svg.contains("vectorcraft:settings"), preserve, "preserve {preserve}: {svg}");
                let back = vectorcraft_svg::import(svg).unwrap();
                let guides = back.ruler_guides();
                assert_eq!(guides.len(), usize::from(preserve));
                if preserve {
                    assert!(guides[0].vertical && (guides[0].pos - 50.0).abs() < 0.05, "{guides:?}");
                }
            }
        }
        start(&mut app, Mode::Export, "/tmp/export.svg", false);
        frame(&mut app);
        confirm(&mut app);
        let exported = written.borrow().iter().skip(2).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).collect::<Vec<_>>();
        assert!(!exported.is_empty() && exported.iter().all(|e| !e.contains("vectorcraft:settings")));
    }

    #[test]
    fn save_as_svg_leaves_out_a_remembered_artboard_the_document_no_longer_has() {
        let (mut app, written) = app();
        app.run("file.saveAs", json!({"path": "/tmp/doc.svg", "svg": {"artboard": 1}})).unwrap();
        assert_eq!(app.session.active().unwrap().save_options["artboard"], 1);
        app.run("artboard.delete", json!({"index": 1})).unwrap();
        app.run("file.saveAs", json!({"path": "/tmp/doc.svg"})).unwrap();
        frame(&mut app);
        assert!(fields(&app).get("artboard").is_none());
        confirm(&mut app);
        assert_eq!((written.borrow().len(), written.borrow()[1].0.as_str()), (2, "/tmp/doc.svg"));
    }

    /// Include Variable Data starts off, draws in the dialog, and writes the text variables and
    /// data sets into the saved SVG when it is on.
    #[test]
    fn include_variable_data_reaches_the_file() {
        let (mut app, written) = app();
        let id = app.run("text.create", json!({"x": 10, "y": 60, "text": "Alice"})).unwrap()["id"].clone();
        app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
        app.run("variable.bind", json!({"variable": "Name", "ids": [id]})).unwrap();
        app.run("dataset.new", json!({"name": "Row", "values": {"Name": "Bob"}})).unwrap();
        app.run("file.saveAs", json!({"path": "/tmp/vars.svg"})).unwrap();
        frame(&mut app);
        assert_ne!(fields(&app).bool("variableData"), Some(true), "off at first");
        set(&mut app, "variableData", json!(true));
        confirm(&mut app);
        let svg = text(&written, 0);
        assert!(svg.contains("<variable varName=\"Name\"") && svg.contains("dataSetName=\"Row\"") && svg.contains("<p>Bob</p>"), "{svg}");
    }

    #[test]
    fn profile_encoding_and_embedded_fonts_reach_the_file() {
        let (mut app, written) = app();
        app.run("text.create", json!({"x": 10, "y": 60, "text": "Grüße €"})).unwrap();
        start(&mut app, Mode::Export, "/tmp/tiny.svg", false);
        set(&mut app, "profile", json!("tiny12"));
        set(&mut app, "encoding", json!("latin1"));
        set(&mut app, "showCode", json!(true));
        // Tiny shows Presentation Attributes (disabled) and greys out Embed Fonts; the code view
        // reads the Latin-1 file.
        frame(&mut app);
        confirm(&mut app);
        let bytes = written.borrow()[0].1.clone();
        assert!(bytes.starts_with(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>"));
        let svg = vectorcraft_svg::text_of(&bytes).unwrap();
        assert!(svg.contains("baseProfile=\"tiny\"") && !svg.contains("<style>") && svg.contains("&#x20AC;"), "{svg}");
        // SVG 1.1 with embedded fonts: an @font-face rule for the type.
        start(&mut app, Mode::Export, "/tmp/tiny.svg", false);
        set(&mut app, "profile", json!("svg11"));
        set(&mut app, "embedFonts", json!(true));
        confirm(&mut app);
        // Two artboards: two files each time; the type is on the first.
        assert_eq!(written.borrow().len(), 4);
        assert!(String::from_utf8_lossy(&written.borrow()[2].1).contains("@font-face{"));
    }
}
