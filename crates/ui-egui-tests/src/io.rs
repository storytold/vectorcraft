use serde_json::Value;
use vectorcraft_engine::cmd::{fileio, fileio::SaveMode};
use vectorcraft_ui_egui::{VectorcraftApp, background};

pub(crate) use vectorcraft_ui_egui::io::*;

pub(crate) mod export;

mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::Services;
    use crate::tests::picks::{open_dialogs, poll, scripted};
    use vectorcraft_doc::NodeKind;

    include!("../../ui-egui/src/tests/support/io/tests.rs");

    /// #1693: a browser download that can't be started is a failed save: the document stays
    /// modified and without a file, and Save Changes doesn't close it.
    #[test]
    fn a_download_that_cannot_start_leaves_the_document_unsaved_and_open() {
        let started = Rc::new(RefCell::new(false));
        let ok = started.clone();
        let download: crate::DownloadFn =
            Box::new(move |_: &str, _: &[u8]| if *ok.borrow() { Ok(()) } else { Err("the browser refused the download".into()) });
        let mut app = windowed(Services { download: Some(download), ..Default::default() });
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        let unsaved = |app: &VectorcraftApp| {
            let st = app.session.doc().unwrap();
            (st.is_dirty(), st.path.clone())
        };
        let e = save(&mut app, SaveMode::Save, &json!({"path": "Poster.vectorcraft"}), false).unwrap_err();
        assert!(e.contains("the browser refused the download"), "{e}");
        assert_eq!(unsaved(&app), (true, None));
        // Save Changes › Save: not saved, so not closed.
        let i = app.session.active_index().unwrap();
        app.session.doc_mut().unwrap().path = Some("Poster.vectorcraft".into());
        let ctx = app.ui_ctx().clone().expect("a window context");
        crate::unsaved::close(&mut app, i).unwrap();
        let question = open_dialogs(&app).last().map(|d| d.id).expect("Save Changes asks");
        crate::tests::picks::answer_dialog(&mut app, question, &[("choice", json!("save"))], true);
        crate::unsaved::pump(&mut app, &ctx);
        assert!(app.ui.status.contains("the browser refused the download"), "{}", app.ui.status);
        assert_eq!((app.session.documents().len(), app.session.doc().unwrap().is_dirty()), (1, true));
        // Once the download starts, the save counts.
        *started.borrow_mut() = true;
        save(&mut app, SaveMode::Save, &json!({}), false).unwrap();
        assert!(!app.session.doc().unwrap().is_dirty());
    }

    /// A `.ai` file saved from the app names the view's active artboard as its active one, in
    /// the editing copy other apps read.
    #[test]
    fn a_saved_ai_file_names_the_views_active_artboard() {
        let (mut app, written) = app();
        app.run("file.new", json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.sync_views();
        let opts = fileio::LoadOptions { native: false, ..Default::default() };
        for artboard in [2, 0] {
            if let Some(v) = app.view_mut() {
                v.artboard = artboard;
            }
            save(&mut app, SaveMode::Copy, &json!({"path": "Art.ai"}), false).unwrap();
            let bytes = written.borrow_mut().pop().map(|(_, b)| b).unwrap();
            let l = fileio::load_with("Art.ai", &bytes, &opts).unwrap();
            assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
            let active = l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id)).unwrap_or(0);
            assert_eq!(active, artboard);
        }
    }

    /// A `.ai` file a command exports names the view's active artboard as its active one: an
    /// index past the last artboard names the last, as the Artboards panel shows it.
    #[test]
    fn an_exported_ai_file_names_the_views_active_artboard() {
        let (mut app, _) = app();
        app.run("file.new", json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.sync_views();
        let opts = fileio::LoadOptions { native: false, ..Default::default() };
        for (artboard, active) in [(1, 1), (99, 2)] {
            if let Some(v) = app.view_mut() {
                v.artboard = artboard;
            }
            let out = app.run("document.serialize", json!({"format": "ai"})).unwrap();
            let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
            let l = fileio::load_with("Art.ai", &bytes, &opts).unwrap();
            assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
            assert_eq!(l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id)), Some(active), "{artboard}");
        }
    }

    /// A `.ai` file exported to a path (File › Export As, its dialog, a control request) names the
    /// view's active artboard as its active one, and the open document is unchanged.
    #[test]
    fn an_ai_file_exported_to_a_path_names_the_views_active_artboard() {
        let (mut app, written) = app();
        app.run("file.new", json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
        app.sync_views();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let opts = fileio::LoadOptions { native: false, ..Default::default() };
        let active = |app: &VectorcraftApp| {
            let bytes = written.borrow_mut().pop().map(|(_, b)| b).unwrap();
            let l = fileio::load_with("Art.ai", &bytes, &opts).unwrap();
            assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
            assert_eq!(app.session.doc().unwrap().doc.opened_artboard, None, "the document is unchanged");
            l.doc.opened_artboard.and_then(|id| l.doc.artboards.iter().position(|a| a.id == id))
        };
        for artboard in [2, 1] {
            if let Some(v) = app.view_mut() {
                v.artboard = artboard;
            }
            app.run("file.exportAs", json!({"format": "ai", "path": "Art.ai"})).unwrap();
            assert_eq!(active(&app), Some(artboard), "File › Export As");
            export(&mut app, Some("ai"), Some("Art.ai".into()), &json!({})).unwrap();
            assert_eq!(active(&app), Some(artboard), "the Export As dialog");
        }
    }

    fn bytes_of(app: &mut VectorcraftApp, cmd: &str, p: Value) -> Vec<u8> {
        let v = app.session.execute(cmd, &p).unwrap();
        vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
    }

    fn image_size(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> (u32, u32) {
        match &app.session.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Image(im) => (im.width, im.height),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn webp_opens_and_places_at_its_pixel_size() {
        let (mut app, _) = app();
        app.session.execute("file.new", &json!({"width": 3, "height": 2})).unwrap();
        let webp = bytes_of(&mut app, "document.serialize", json!({"format": "webp"}));
        open_bytes(&mut app, "tiny.webp", &webp, None).unwrap();
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.views.len(), 2, "views follow the documents");
        let first = app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        assert_eq!(image_size(&app, first), (3, 2));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        place_bytes(&mut app, "tiny.webp", &webp).unwrap();
        let placed = app.session.doc().unwrap().selection.objects[0];
        assert_eq!(image_size(&app, placed), (3, 2));
        assert!(place_bytes(&mut app, "x.xyz", b"hello").is_err());
    }

    #[test]
    fn templates_open_untitled() {
        let (mut app, _) = app();
        app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
        let pdf = bytes_of(&mut app, "document.serialize", json!({"format": "pdf"}));
        open_bytes(&mut app, "brochure.ait", &pdf, Some("/tmp/brochure.ait".into())).unwrap();
        let st = app.session.active().unwrap();
        assert!(st.title().starts_with("Untitled-"), "{}", st.title());
        assert_eq!(st.path, None);
    }

    #[test]
    fn export_uses_the_engine_options_and_keeps_the_path() {
        let (mut app, written) = app();
        app.session.execute("file.new", &json!({"width": 100, "height": 50, "artboards": 2})).unwrap();
        app.session.execute("artboard.setProps", &json!({"index": 1, "width": 40})).unwrap();
        app.session.doc_mut().unwrap().path = Some("/tmp/doc.vectorcraft".into());
        export(&mut app, None, Some("/tmp/b.png".into()), &json!({"artboard": 1, "scale": 2})).unwrap();
        export(&mut app, None, Some("/tmp/copy.vectorcraft".into()), &Value::Null).unwrap();
        let w = written.borrow();
        assert_eq!(&w[0].1[16..20], 80u32.to_be_bytes(), "artboard 1 (40 pt) at scale 2");
        assert!(vectorcraft_format::sniff(&w[1].1));
        assert_eq!(app.session.active().unwrap().path.as_deref(), Some("/tmp/doc.vectorcraft"));
        drop(w);
        assert!(export(&mut app, None, Some("/tmp/x.pmd".into()), &Value::Null).is_err(), "PageMaker can't be written");
    }

    #[test]
    fn export_for_screens_with_params_runs_the_engine() {
        let (mut app, _) = app();
        app.session.execute("file.new", &json!({"width": 60, "height": 40, "artboards": 3})).unwrap();
        let r = app.run("file.exportForScreens", json!({"range": "2-3", "formats": [{"format": "pdf"}]})).unwrap();
        let files = r["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["name"], "Artboard-2.pdf");
        assert!(open_dialogs(&app).is_empty());
        app.run("file.exportForScreens", Value::Null).unwrap();
        assert!(open_dialogs(&app).iter().any(|d| d.key.as_deref() == Some("exportForScreens")));
    }

    #[test]
    fn export_selection_takes_its_format_from_the_picked_path() {
        let (mut app, written) = app();
        app.session.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
        let picker = scripted(&mut app);
        let ctx = app.ui_ctx().clone().expect("a window context");
        let r = app.run("document.exportSelection", json!({})).unwrap();
        assert_eq!(r["pending"], "fileDialog", "the format comes from the picked path: the panel asks first");
        picker.answer_saved("/tmp/sel.svg", None);
        poll(&mut app, &ctx);
        let options = open_dialogs(&app).into_iter().rfind(|d| d.key.as_deref() == Some("svgOptions")).expect("the picked format's options follow");
        crate::tests::picks::answer_dialog(&mut app, options.id, &[], true);
        assert_eq!(written.borrow()[0].0, "/tmp/sel.svg");
        app.run("document.exportSelection", json!({"path": "/tmp/sel.png"})).unwrap();
        let w = written.borrow();
        assert!(String::from_utf8_lossy(&w[0].1).contains("<svg"), "SVG from the picked name");
        assert_eq!(&w[1].1[1..4], b"PNG", "PNG from the given path");
    }

    /// An option skips the options dialog, but without `path` the save panel still picks the file.
    #[test]
    fn export_selection_with_an_option_and_no_path_asks_for_the_file_only() {
        let (mut app, written) = app();
        app.session.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
        let picker = scripted(&mut app);
        let ctx = app.ui_ctx().clone().expect("a window context");
        let r = app.run("document.exportSelection", json!({"scale": 2})).unwrap();
        assert_eq!(r["pending"], "fileDialog");
        assert_eq!(picker.requests().len(), 1, "the save panel picks the file");
        picker.answer_saved("/tmp/sel.png", None);
        poll(&mut app, &ctx);
        assert!(open_dialogs(&app).is_empty(), "no options dialog follows");
        assert_eq!(&written.borrow()[0].1[1..4], b"PNG");
        app.run("document.exportSelection", json!({"path": "/tmp/sel2.png", "scale": 2})).unwrap();
        assert_eq!(picker.requests().len(), 1, "a path writes without the save panel");
        let w = written.borrow();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, "/tmp/sel.png", "the picked file");
        assert_eq!(w[1].0, "/tmp/sel2.png", "the given path");
    }

    #[test]
    fn control_export_without_path_returns_bytes() {
        let (mut app, written) = app();
        app.session.execute("file.new", &json!({"width": 30, "height": 20})).unwrap();
        let (req, _) = craft::automation::control::ControlRequest::new("app.export", json!({"format": "png", "scale": 2}));
        let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &crate::testing::ui_context(), &req) else { panic!("not done") };
        assert_eq!(r["ok"], true, "{r}");
        let png = vectorcraft_format::base64_decode(r["result"]["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(&png[16..20], 60u32.to_be_bytes(), "30 pt at scale 2");
        assert!(written.borrow().is_empty(), "no file and no save dialog");
    }

    /// A presets file, a Libraries panel file or a graphic style library that is opened or dropped
    /// goes to its importer as the file's bytes: a byte that is not UTF-8 is refused instead of
    /// read as a replacement character.
    #[test]
    fn opened_preset_and_library_files_keep_their_bytes() {
        let (mut app, _) = app();
        app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
        app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}})).unwrap();
        let presets = app.run("document.exportPresets.export", json!({"names": ["Pack"]})).unwrap()["data"].as_str().unwrap().to_string();
        let lib = app.run("library.create", json!({"name": "Brand"})).unwrap()["id"].as_str().unwrap().to_string();
        let library = app.run("library.export", json!({ "library": lib })).unwrap()["data"].as_str().unwrap().to_string();
        let styles = app.run("graphicStyle.saveLibrary", json!({"name": "Kit"})).unwrap()["data"].as_str().unwrap().to_string();
        for (file, text, name) in [("pack.vcexportpresets", presets, "Pack"), ("brand.vclibrary", library, "Brand"), ("kit.vcstyles", styles, "Kit")]
        {
            let mut bytes = text.as_bytes().to_vec();
            bytes.insert(text.find(name).unwrap() + 2, 0xFF);
            assert!(open_bytes(&mut app, file, &bytes, None).is_err(), "{file}: {}", app.ui.status);
            // The file as it was still opens.
            open_bytes(&mut app, file, text.as_bytes(), None).unwrap();
        }
        assert_eq!(app.session.prefs.screen_export_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Pack", "Pack 2"]);
    }

    /// Open Recent lists a file once when it is opened again by another spelling of its path; other
    /// files stay listed, what each entry resolved to is kept with the UI state, and a file that no
    /// longer exists matches only its own spelling.
    #[test]
    fn open_recent_lists_one_file_once_under_another_spelling() {
        let (mut app, _) = app();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::create_dir(dir.path().join("other")).unwrap();
        let file = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let (a, b) = (file("a.svg"), file("b.svg"));
        std::fs::write(&a, "<svg/>").unwrap();
        std::fs::write(&b, "<svg/>").unwrap();
        app.ui.recent_files = vec![file("c.svg")];
        note_recent(&mut app, &a);
        note_recent(&mut app, &b);
        assert_eq!(app.ui.recent_files, [b.clone(), a.clone(), file("c.svg")]);
        app.ui.recent_files.pop();

        let dotted = file("./a.svg");
        note_recent(&mut app, &dotted);
        assert_eq!(app.ui.recent_files, [dotted.clone(), b.clone()]);
        let up = file("sub/../a.svg");
        note_recent(&mut app, &up);
        assert_eq!(app.ui.recent_files, [up.clone(), b.clone()]);
        // Neither spelling is the resolved path: the entry matches by what it resolved to when noted.
        let over = file("other/../a.svg");
        note_recent(&mut app, &over);
        assert_eq!(app.ui.recent_files, [over.clone(), b.clone()]);
        // What the entries resolved to is saved with the UI state, so the next session matches too.
        app.ui = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        note_recent(&mut app, &up);
        assert_eq!(app.ui.recent_files, [up.clone(), b.clone()]);

        let gone = file("gone.svg");
        note_recent(&mut app, &gone);
        note_recent(&mut app, &file("sub/../gone.svg"));
        assert_eq!(app.ui.recent_files.len(), 4, "a missing file is not resolved: {:?}", app.ui.recent_files);
        note_recent(&mut app, &gone);
        assert_eq!(app.ui.recent_files[1..], [file("sub/../gone.svg"), up, b]);
        assert_eq!(app.ui.recent_keys.len(), 2, "a missing file has no resolved path: {:?}", app.ui.recent_keys);
        app.run("file.clearRecent", json!({})).unwrap();
        assert!(app.ui.recent_keys.is_empty());
    }

    /// With Open Recent full, an entry a lookup still runs for keeps the oldest entry listed: when the
    /// lookup removes it as another spelling of the opened file, the oldest entry stays. Settings
    /// saved meanwhile keep the newest entries up to the limit.
    #[test]
    fn open_recent_keeps_the_oldest_entry_while_a_lookup_may_remove_another() {
        let (mut app, held, dir, a, up, _b) = legacy_recent();
        let fillers: Vec<String> = (0..MAX_RECENT_FILES - 1).map(|i| dir.path().join(format!("{i}.svg")).to_string_lossy().into_owned()).collect();
        app.ui.recent_files = std::iter::once(up).chain(fillers.iter().cloned()).collect();
        note_recent(&mut app, &a);
        assert_eq!(app.ui.recent_files.len(), MAX_RECENT_FILES + 1, "{:?}", app.ui.recent_files);
        let saved = crate::settings::from_app(&app).ui;
        assert_eq!(saved.recent_files[..], app.ui.recent_files[..MAX_RECENT_FILES], "settings saved meanwhile");
        let want: Vec<String> = std::iter::once(a).chain(fillers).collect();
        assert!(saved.recent_keys.keys().all(|p| saved.recent_files.contains(p)), "{:?}", saved.recent_keys);
        assert_eq!(held.run_all(), 1);
        background::poll(&mut app);
        assert_eq!(app.ui.recent_files, want);
    }

    /// The entry that falls off the end of Open Recent takes its resolved path with it.
    #[test]
    fn open_recent_drops_the_resolved_path_when_an_entry_is_evicted() {
        let (mut app, _) = app();
        let dir = tempfile::tempdir().unwrap();
        let file = |i| {
            let path = dir.path().join(format!("{i}.svg")).to_string_lossy().into_owned();
            std::fs::write(&path, "<svg/>").unwrap();
            path
        };
        let oldest = file(0);
        note_recent(&mut app, &oldest);
        for i in 1..MAX_RECENT_FILES {
            note_recent(&mut app, &file(i));
        }
        assert!(app.ui.recent_keys.contains_key(&oldest));

        let newest = file(MAX_RECENT_FILES);
        note_recent(&mut app, &newest);
        assert_eq!(app.ui.recent_files.len(), MAX_RECENT_FILES);
        assert!(!app.ui.recent_files.contains(&oldest));
        assert!(!app.ui.recent_keys.contains_key(&oldest));
        assert!(app.ui.recent_keys.contains_key(&newest));
    }

    /// A link in Open Recent that now leads to another file stays listed when the file it led to
    /// before is opened.
    #[cfg(unix)]
    #[test]
    fn open_recent_keeps_a_link_that_leads_elsewhere_now() {
        let (mut app, _) = app();
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let (a, b, link) = (file("a.svg"), file("b.svg"), file("link.svg"));
        std::fs::write(&a, "<svg/>").unwrap();
        std::fs::write(&b, "<svg/>").unwrap();
        std::os::unix::fs::symlink(&a, &link).unwrap();
        note_recent(&mut app, &link);
        note_recent(&mut app, &a);
        assert_eq!(app.ui.recent_files, std::slice::from_ref(&a), "the link led to the same file");

        note_recent(&mut app, &link);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&b, &link).unwrap();
        note_recent(&mut app, &a);
        assert_eq!(app.ui.recent_files, [a, link]);
    }
}

mod tests_read_only_save;
