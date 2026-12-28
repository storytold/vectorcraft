use crate::io;
use craft::host::PickKind;
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::dxf_import::*;

pub(crate) mod tests {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::doc::NodeKind;

    use super::super::text_import::test_support as host;
    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/dxf_import/tests.rs");

    /// In a translated interface the Unit menu and the drawing's declared unit under the preview show the unit in that
    /// language, and the field keeps the English name. The caption keeps the drawing's unit when another is chosen.
    #[test]
    fn the_unit_menu_shows_the_units_in_the_interface_language() {
        use crate::i18n::LangExt as _;
        let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
        let [millimeters, centimeters] = ["Millimeters", "Centimeters"].map(|w| crate::i18n::tr(pt, w));
        assert_ne!([millimeters, centimeters], ["Millimeters", "Centimeters"], "pt-br translates both units");
        crate::i18n::set_current(pt);
        let mut panel = actual_dialog();
        let shown = (panel.shows_value(millimeters), panel.shows_value("Millimeters"));
        set(&panel.app(), "unit", json!("Centimeters"));
        panel.frame();
        let picked = (panel.shows_value(centimeters), panel.shows_value("Centimeters"));
        let texts: Vec<String> = panel.texts().into_iter().map(|(t, _)| t).collect();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!([shown, picked], [(true, false); 2], "{:?}", panel.values());
        let declared: Vec<&String> = texts.iter().filter(|t| t.starts_with("DXF ") && t.contains(" · ")).collect();
        assert!(matches!(declared[..], [d] if d.ends_with(&format!("· {millimeters}"))), "{texts:?}");
        assert_eq!(host::fields(&panel.app(), KIND)["unit"], "Centimeters");
    }

    #[test]
    fn escape_while_typing_a_scale_cancels_the_import() {
        let mut panel = actual_dialog();
        let count = panel.app().session.documents().len();
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 2.0);
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(!host::is_open(&panel.app(), KIND));
        assert_eq!(panel.app().session.documents().len(), count);
        io::open_bytes(&mut panel.app(), "plan.dxf", &drawing(), None).unwrap();
        panel.frame();
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 1.0);
    }

    #[test]
    fn a_scale_the_field_refuses_on_tab_imports_the_scale_it_restores() {
        let mut panel = actual_dialog();
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 2.0);
        panel.type_text("*");
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(host::is_open(&panel.app(), KIND));
        assert_eq!(host::fields(&panel.app(), KIND)["scale"], 1.0, "the refused text restores the scale from before the edit");
        accept_and_check_width(&mut panel, Unit::Millimeters, 100.0 * Unit::Millimeters.points());
    }

    #[test]
    fn actual_layout_and_unit_enter_and_scale_blur_import_the_accepted_choices() {
        let mut panel = actual_dialog();
        for field in ["Layout", "Unit"] {
            panel.click_role(field, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
        }
        panel.click("Scale");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("2");
        panel.key(Key::Tab, Modifiers::NONE);
        let choices = host::fields(&panel.app(), KIND);
        assert_eq!(choices["layout"], "Layout1");
        assert_eq!(choices["unit"], "Centimeters");
        assert_eq!(choices["scale"], 2.0);
        accept_and_check_width(&mut panel, Unit::Centimeters, 10.0 * Unit::Centimeters.points() / 2.0);
    }

    #[test]
    fn opening_a_drawing_asks_for_the_import_options() {
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["mode"], &f["layout"], &f["unit"]), (&json!("open"), &json!("Model"), &json!("Millimeters")));
        assert_eq!(f["layouts"], json!(["Model", "Layout1"]));
        // A paper layout with its layers merged opens.
        set(&app, "fit", json!(true));
        set(&app, "layout", json!("Layout1"));
        set(&app, "mergeLayers", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let st = app.session.doc().unwrap();
        let mut circles = 0;
        st.doc.walk(|n| circles += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(circles, 1, "the paper layout's circle");
        assert_eq!(st.doc.layers.len(), 1);
        // The next drawing starts from these choices, its own scale.
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        let f = host::fields(&app, KIND);
        assert!(f["fit"] == true && f["mergeLayers"] == true);
        assert_eq!(f["layout"], "Model");
    }

    #[test]
    fn bad_options_keep_the_dialog_open() {
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
        set(&app, "layout", json!("Sheet 9"));
        assert!(host::confirm(&mut app, KIND).is_err());
        assert!(host::is_open(&app, KIND));
        assert_eq!(host::fields(&app, KIND)["layout"], "Sheet 9", "the typed values stay");
        set(&app, "layout", json!("Model"));
        set(&app, "unit", json!("Points"));
        set(&app, "scale", json!(1));
        host::confirm(&mut app, KIND).unwrap();
        let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
        assert_eq!(w, 100.0, "1 pt = 1 unit");
    }

    /// craft-dwg reads and writes DWG everywhere but wasm32 and FreeBSD on aarch64.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_opens_and_places_through_the_dialog() {
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let mut app = host::app();
        io::open_bytes(&mut app, "plan.dwg", &dwg, None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["mode"], &f["layout"], &f["unit"]), (&json!("open"), &json!("Model"), &json!("Millimeters")));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
        assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        crate::place::run(&mut app, &json!({"name": "plan.dwg", "dataBase64": vectorcraft_format::base64_encode(&dwg)})).unwrap();
        assert_eq!(host::fields(&app, KIND)["mode"], "place");
    }

    #[test]
    fn placing_a_drawing_asks_then_places_one_group() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let p = json!({"name": "plan.dxf", "dataBase64": vectorcraft_format::base64_encode(&drawing()), "template": false});
        crate::place::run(&mut app, &p).unwrap();
        assert_eq!(host::fields(&app, KIND)["mode"], "place");
        set(&app, "fit", json!(true));
        let undo = app.session.doc().unwrap().history.undo.len();
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let st = app.session.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        let id = st.selection.objects[0];
        let b = st.doc.node(id).unwrap().geometric_bounds().unwrap();
        assert!((b.width() - 600.0).abs() < 1.0, "fitted to the artboard: {b:?}");
        // Params with dxf options place without asking.
        let mut p = p.clone();
        p["dxf"] = json!({});
        crate::place::run(&mut app, &p).unwrap();
        assert!(!host::is_open(&app, KIND));
    }

    /// OK given inside automation roots on a dialog the person opened reads no reference outside those roots.
    #[test]
    fn ok_reads_references_in_the_scope_of_the_caller_that_gives_it() {
        let (host_path, moved, _gone) = missing_reference("scope-ok");
        let allowed = std::path::Path::new(&host_path).parent().unwrap().join("allowed");
        std::fs::create_dir_all(&allowed).unwrap();
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        set(&app, "xrefPaths", json!({"Plan": moved}));
        vectorcraft_engine::file_access::confine(Some(&roots), || host::confirm(&mut app, KIND)).unwrap();
        assert!(app.session.active().unwrap().doc.symbols.is_empty(), "OK leaves out the reference outside the roots");
    }

    #[test]
    fn a_request_that_reads_what_the_dialog_reads_locates_references_whatever_it_may_write() {
        let (host_path, moved, _gone) = missing_reference("editor-writes");
        let dir = std::path::Path::new(&host_path).parent().unwrap().to_path_buf();
        let both = vectorcraft_engine::file_access::AutomationRoots::new(&[&dir], &[&dir]).unwrap().unwrap();
        let reads = vectorcraft_engine::file_access::AutomationRoots::new(&[&dir], &[]).unwrap().unwrap();
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        vectorcraft_engine::file_access::confine(Some(&both), || io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone()))).unwrap();
        let r = vectorcraft_engine::file_access::confine(Some(&reads), || host::try_set(&app, KIND, "xrefPaths", json!({"Plan": moved})));
        assert!(r.is_ok(), "{r:?}");
    }

    #[test]
    fn xref_paths_match_reference_names_in_any_case() {
        let (host_path, moved, _gone) = missing_reference("xref-case");
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        set(&app, "xrefPaths", json!({"PLAN": moved}));
        assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({"Plan": moved}), "the row's own name is kept");
        assert!(host::try_set(&app, KIND, "xrefPaths", json!({"Door": moved})).is_err());
        // Two paths for one reference are refused, and the paths given before stay.
        let other = format!("{moved}.other");
        assert!(host::try_set(&app, KIND, "xrefPaths", json!({"PLAN": moved, "plan": other})).is_err());
        assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({"Plan": moved}));
    }

    #[test]
    fn ok_takes_the_drawing_a_locate_picker_gave_and_waits_while_it_is_open() {
        let (host_path, moved, _gone) = missing_reference("locate-ok");
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 900.0));
        let picker = crate::tests::picks::scripted(&mut panel.app());
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut panel.app(), &host_path, &bytes, Some(host_path.clone())).unwrap();
        panel.frame();
        panel.click("Locate…");
        panel.frame();
        assert_eq!(host::confirm(&mut panel.app(), KIND), Err("OK was not filed".into()), "OK waits while the picker is open");
        assert!(host::is_open(&panel.app(), KIND));
        // The picker answers, and OK comes before the dialog has shown again.
        picker.answer(&[&moved]);
        host::confirm(&mut panel.app(), KIND).unwrap();
        assert!(!host::is_open(&panel.app(), KIND));
        let app = panel.app();
        let names: Vec<&str> = app.session.active().unwrap().doc.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Plan"], "the located drawing comes in");
    }

    #[test]
    fn every_warning_of_a_place_read_on_the_ui_thread_stays_in_the_status_bar() {
        let dxf = |pairs: &[(i32, &str)]| pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes();
        let xref = |name: &'static str, path: &'static str| [(0, "BLOCK"), (2, name), (70, "4"), (10, "0"), (20, "0"), (1, path), (0, "ENDBLK")];
        let insert = |name: &'static str| [(0, "INSERT"), (2, name), (10, "0"), (20, "0")];
        let mut pairs = vec![(0, "SECTION"), (2, "BLOCKS")];
        pairs.extend(xref("Plan", "absent-plan.dxf"));
        pairs.extend(xref("Door", "absent-door.dxf"));
        pairs.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
        pairs.extend(insert("Plan"));
        pairs.extend(insert("Door"));
        pairs.extend([(0, "LINE"), (10, "0"), (20, "0"), (11, "5"), (21, "5"), (0, "ENDSEC"), (0, "EOF")]);
        let bytes = dxf(&pairs);
        let mut app = host::app();
        assert!(!crate::placing::available(&app));
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let p = json!({"name": "host.dxf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "template": false, "dxf": {}});
        crate::place::run_for_user(&mut app, &p).unwrap();
        assert!(app.ui.status.starts_with("Placed with 2 notes:"), "{}", app.ui.status);
        let (_, notes) = app.ui.status_notes.clone().unwrap();
        for name in ["`Plan`", "`Door`"] {
            assert!(notes.iter().any(|n| n.contains(name) && n.contains("wasn't found")), "{name}: {notes:?}");
        }
    }

    #[test]
    fn locate_picks_the_drawing_of_a_reference_not_found_and_ok_opens_it() {
        let (host_path, moved, _gone) = missing_reference("locate");
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 900.0));
        let picker = crate::tests::picks::scripted(&mut panel.app());
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut panel.app(), &host_path, &bytes, Some(host_path.clone())).unwrap();
        panel.frame();
        let f = host::fields(&panel.app(), KIND);
        assert_eq!(f["xrefs"], json!([{"name": "Plan", "path": "plan.dxf", "found": null, "checked": true}]));
        panel.click("Locate…");
        panel.frame();
        let requests = picker.requests();
        let [request] = &requests[..] else { panic!("one pick: {requests:?}") };
        assert_eq!(request.kind, PickKind::Open);
        picker.answer(&[&moved]);
        panel.frame();
        panel.frame();
        assert_eq!(host::fields(&panel.app(), KIND)["xrefPaths"], json!({"Plan": moved}));
        panel.click("OK");
        panel.frame();
        assert!(!host::is_open(&panel.app(), KIND));
        let app = panel.app();
        let names: Vec<&str> = app.session.active().unwrap().doc.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Plan"], "the located drawing comes in");
    }

    #[test]
    fn xref_paths_take_only_the_drawings_references() {
        let (host_path, moved, _gone) = missing_reference("fields");
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        for bad in [json!({"Other": moved}), json!({"Plan": ""}), json!(["Plan"])] {
            assert!(host::try_set(&app, KIND, "xrefPaths", bad.clone()).is_err(), "{bad}");
        }
        // A relative path is read from the working folder, in the preview as in the import.
        set(&app, "xrefPaths", json!({"Plan": "moved/plan.dxf"}));
        let relative = std::env::current_dir().unwrap().join("moved").join("plan.dxf");
        assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({"Plan": relative.to_string_lossy()}));
        set(&app, "xrefPaths", json!({"Plan": moved}));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(app.session.active().unwrap().doc.symbols.len(), 1);
    }
}
