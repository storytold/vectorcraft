use crate::io;
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::psd_import::*;

pub(crate) mod tests {
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::NodeKind;

    use super::super::text_import::test_support as host;
    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/psd_import/tests.rs");

    fn set(app: &VectorcraftApp, k: &str, v: Value) {
        host::set(app, KIND, k, v);
    }

    fn layer_names(app: &VectorcraftApp) -> Vec<(String, bool)> {
        app.session.doc().unwrap().doc.layers.iter().map(|l| (l.name.clone().unwrap_or_default(), l.visible)).collect()
    }

    #[test]
    fn opening_a_layered_file_asks_for_the_import_options() {
        let psd = layered();
        let mut app = host::app();
        io::open_bytes(&mut app, "poster.psd", &psd, None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["convert"], &f["hiddenLayers"], &f["hasSlices"]), (&json!("objects"), &json!(false), &json!(false)));
        assert!(app.session.active().is_none(), "nothing opens before OK");
        // Layers as objects, hidden ones left out.
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!(layer_names(&app), [("Back".to_string(), true), ("Front".to_string(), true)]);
        // With Import Hidden Layers the hidden layer comes in hidden.
        io::open_bytes(&mut app, "poster.psd", &psd, None).unwrap();
        set(&app, "hiddenLayers", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(layer_names(&app), [("Back".to_string(), true), ("Middle".to_string(), false), ("Front".to_string(), true)]);
        // Flatten opens one image, and the next file starts from the choices made last.
        io::open_bytes(&mut app, "poster.psd", &psd, None).unwrap();
        assert_eq!(host::fields(&app, KIND)["hiddenLayers"], true, "remembered");
        set(&app, "convert", json!("flatten"));
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.layers.len(), 1);
        assert!(matches!(st.doc.layers[0].children().map(Vec::as_slice), Some([one]) if matches!(one.kind, NodeKind::Image(_))));
        io::open_bytes(&mut app, "poster.psd", &psd, None).unwrap();
        assert_eq!(host::fields(&app, KIND)["convert"], "flatten");
    }

    #[test]
    fn files_with_fewer_than_two_layers_open_without_asking() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        let one = s.execute("document.export", &json!({"format": "psd"})).unwrap();
        let flat = s.execute("document.export", &json!({"format": "psd", "layers": false})).unwrap();
        for r in [one, flat] {
            let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
            let mut app = host::app();
            io::open_bytes(&mut app, "one.psd", &bytes, None).unwrap();
            assert!(!host::is_open(&app, KIND));
            assert!(app.session.active().is_some());
        }
    }

    #[test]
    fn normal_psd_place_options_wait_for_the_original_drawing() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let encoded = vectorcraft_format::base64_encode(&layered());
        let params = json!({"name": "poster.psd", "dataBase64": encoded, "at": [50, 50]});
        assert_eq!(crate::place::run_for_user(&mut app, &params).unwrap()["dialog"], KIND);
        set(&app, "convert", json!("flatten"));
        app.run("file.new", json!({"width": 300, "height": 150})).unwrap();
        let error = host::confirm(&mut app, KIND).expect_err("the other drawing must not receive the file");
        assert!(error.contains("original drawing"), "{error}");
        assert!(app.session.active().unwrap().history.undo.is_empty());
        assert_eq!(host::fields(&app, KIND)["convert"], "flatten");
        app.run("document.activate", json!({"index": 0})).unwrap();
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.active().unwrap();
        assert!(matches!(st.doc.layers[0].children().map(Vec::as_slice), Some([node]) if matches!(node.kind, NodeKind::Image(_))));
    }

    #[test]
    fn placing_without_link_asks_and_places_the_layers_as_a_group() {
        let b64 = vectorcraft_format::base64_encode(&layered());
        let mut app = host::app();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let r = crate::place::run_for_user(&mut app, &json!({"name": "poster.psd", "dataBase64": b64, "at": [50, 50]})).unwrap();
        assert_eq!(r["dialog"], KIND);
        assert!(host::is_open(&app, KIND));
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is selected") };
        let g = st.doc.node(id).unwrap();
        assert!(matches!(g.kind, NodeKind::Group { .. }));
        let names: Vec<&str> = g.children().unwrap().iter().filter_map(|c| c.name.as_deref()).collect();
        assert_eq!(names, ["Back", "Front"]);
        // Flatten places the merged image.
        crate::place::run_for_user(&mut app, &json!({"name": "poster.psd", "dataBase64": b64})).unwrap();
        set(&app, "convert", json!("flatten"));
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is selected") };
        assert!(matches!(st.doc.node(id).unwrap().kind, NodeKind::Image(_)));
    }

    /// The OK of the dialog a drop on a canvas opened places in the document the file was dropped
    /// on, made active again, even when another document became active meanwhile; it doesn't
    /// place when that document has been reverted or closed since.
    #[test]
    fn a_dropped_files_ok_places_in_the_document_it_was_dropped_on() {
        use crate::place::{DropAt, DropTarget};
        let psd = layered();
        let mut app = host::app();
        for _ in 0..2 {
            app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        }
        let drop_on_first = |app: &mut VectorcraftApp| {
            app.session.set_active(0);
            let st = app.session.doc().unwrap();
            let target = DropTarget::Place(DropAt { doc: st.uid, reverts: st.reverts, at: craft_geom::Point::new(50.0, 50.0), embed: true });
            crate::place::drop_files(app, vec![(target, ("poster.psd".into(), None, psd.clone()))]);
            assert!(host::is_open(app, KIND));
            // Another document becomes active while the dialog is open.
            app.session.set_active(1);
        };
        let objects =
            |app: &VectorcraftApp, i: usize| app.session.documents()[i].doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum::<usize>();
        drop_on_first(&mut app);
        host::confirm(&mut app, KIND).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!((objects(&app, 0), objects(&app, 1)), (1, 0), "placed in the document it was dropped on");
        assert_eq!(app.session.active_index(), Some(0), "which is active again");
        // Reverted meanwhile: the dialog stays open with the reason, and nothing is placed.
        drop_on_first(&mut app);
        let first = app.session.documents()[0].uid;
        app.session.document_mut(first).unwrap().reverts += 1;
        assert!(host::confirm(&mut app, KIND).is_err());
        assert!(host::is_open(&app, KIND));
        assert_eq!((objects(&app, 0), objects(&app, 1)), (1, 0));
        // Closed meanwhile.
        host::cancel(&app, KIND);
        drop_on_first(&mut app);
        app.session.close_document(0);
        assert!(host::confirm(&mut app, KIND).is_err());
        assert_eq!(objects(&app, 0), 0);
    }

    fn slice_names(app: &VectorcraftApp) -> Vec<String> {
        app.session.doc().unwrap().doc.slices.iter().map(|s| s.options.name.clone()).collect()
    }

    #[test]
    fn a_file_with_slices_asks_with_import_slices_on_either_conversion() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
        let r = s.execute("document.export", &json!({"format": "psd"})).unwrap();
        // One layer: without slices it opens at once, with them it asks.
        let psd = sliced(&vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap());
        let mut app = host::app();
        io::open_bytes(&mut app, "one.psd", &psd, None).unwrap();
        let f = host::fields(&app, KIND);
        assert_eq!((&f["hasSlices"], &f["importSlices"]), (&json!(true), &json!(true)));
        // Flatten keeps Import Slices: the choice is offered, and the merged image opens with the slice.
        set(&app, "convert", json!("flatten"));
        set(&app, "importSlices", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(slice_names(&app), ["cell"]);
        // Left off, the slice stays out, and the next file starts from that choice.
        io::open_bytes(&mut app, "one.psd", &psd, None).unwrap();
        set(&app, "importSlices", json!(false));
        host::confirm(&mut app, KIND).unwrap();
        assert!(slice_names(&app).is_empty());
        io::open_bytes(&mut app, "one.psd", &psd, None).unwrap();
        assert_eq!(host::fields(&app, KIND)["importSlices"], false, "remembered");
        // A layered file without slices takes no Import Slices choice and keeps the one made last.
        host::cancel(&app, KIND);
        io::open_bytes(&mut app, "poster.psd", &layered(), None).unwrap();
        assert_eq!(host::fields(&app, KIND)["hasSlices"], false);
        assert!(host::try_set(&app, KIND, "importSlices", json!(true)).is_err(), "the row takes no input");
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(app.ui.psd_import["importSlices"], json!(false));
    }

    #[test]
    fn placing_a_sliced_file_without_link_brings_its_slices_with_the_art() {
        let b64 = vectorcraft_format::base64_encode(&sliced(&layered()));
        let mut app = host::app();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        crate::place::run_for_user(&mut app, &json!({"name": "poster.psd", "dataBase64": b64, "at": [50, 50]})).unwrap();
        assert_eq!(host::fields(&app, KIND)["importSlices"], true);
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.slices.len(), 1);
        assert_eq!(st.doc.slices[0].rect, craft_geom::Rect::new(40.0, 40.0, 50.0, 50.0));
        // Several files placed together take the choice made last.
        let mut q = json!({});
        app.ui.psd_import = json!({"layers": true, "importSlices": false});
        queue_options(&app, &mut q);
        assert_eq!(q["importSlices"], json!(false));
    }

    #[test]
    fn placing_with_show_import_options_off_takes_the_last_choices() {
        let b64 = vectorcraft_format::base64_encode(&sliced(&layered()));
        let mut app = host::app();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        // The file's bytes carry the Place dialog's Link, which they have no file for.
        let place = |app: &mut VectorcraftApp, slices: Option<bool>| {
            let mut p = json!({"name": "poster.psd", "dataBase64": b64, "link": true, "showImportOptions": false});
            if let Some(s) = slices {
                p["importSlices"] = json!(s);
            }
            crate::place::run_for_user(app, &p).unwrap();
            assert!(!host::is_open(app, KIND), "placed without asking");
            let st = app.session.doc().unwrap();
            let [id] = st.selection.objects[..] else { panic!("one object is selected") };
            (st.doc.node(id).unwrap().kind.clone(), st.doc.slices.len())
        };
        // At first, Convert Layers to Objects with Import Slices.
        let (kind, slices) = place(&mut app, None);
        assert!(matches!(kind, NodeKind::Group { .. }));
        assert_eq!(slices, 1);
        // An `importSlices` the params give is kept.
        let (kind, slices) = place(&mut app, Some(false));
        assert!(matches!(kind, NodeKind::Group { .. }));
        assert_eq!(slices, 1, "no new slice");
        // Then the choices made last.
        app.ui.psd_import = json!({"layers": false, "importSlices": false});
        let (kind, slices) = place(&mut app, None);
        assert!(matches!(kind, NodeKind::Image(_)));
        assert_eq!(slices, 1, "no new slice");
        let (_, slices) = place(&mut app, Some(true));
        assert_eq!(slices, 2, "the given importSlices brings the slice in");
    }

    /// A descriptor value of the synthetic file's layer comps.
    enum D {
        Long(i32),
        Bool(bool),
        Text(&'static str),
        Obj(Vec<(&'static str, D)>),
        List(Vec<D>),
    }

    /// A version (16), then a descriptor of `items`: an empty class name, the class ID, the count,
    /// then each item's key, type and value.
    fn descriptor(items: &[(&'static str, D)]) -> Vec<u8> {
        fn text(s: &str) -> Vec<u8> {
            let units: Vec<u16> = s.encode_utf16().collect();
            let mut b = (units.len() as u32).to_be_bytes().to_vec();
            b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
            b
        }
        fn key(k: &str) -> Vec<u8> {
            let mut b = if k.len() == 4 { 0u32 } else { k.len() as u32 }.to_be_bytes().to_vec();
            b.extend(k.as_bytes());
            b
        }
        fn object(items: &[(&'static str, D)]) -> Vec<u8> {
            let mut b = text("");
            b.extend(key("null"));
            b.extend((items.len() as u32).to_be_bytes());
            for (k, v) in items {
                b.extend(key(k));
                b.extend(value(v));
            }
            b
        }
        fn value(v: &D) -> Vec<u8> {
            match v {
                D::Long(n) => [&b"long"[..], &n.to_be_bytes()].concat(),
                D::Bool(on) => [&b"bool"[..], &[u8::from(*on)]].concat(),
                D::Text(t) => [&b"TEXT"[..], &text(t)].concat(),
                D::Obj(items) => [&b"Objc"[..], &object(items)].concat(),
                D::List(items) => {
                    let mut b = b"VlLs".to_vec();
                    b.extend((items.len() as u32).to_be_bytes());
                    for i in items {
                        b.extend(value(i));
                    }
                    b
                }
            }
        }
        [&16u32.to_be_bytes()[..], &object(items)].concat()
    }

    /// An 8-bit RGB PSD file of 4 × 4 px with layers One (red) and Two (green), each over the whole
    /// canvas, and the layer comps "Hide Two" (id 1, with a comment), which hides Two, and "Show
    /// Both" (id 2), each recording the layers' visibility.
    fn with_comps() -> Vec<u8> {
        let list = vec![
            D::Obj(vec![("Nm  ", D::Text("Hide Two")), ("compID", D::Long(1)), ("capturedInfo", D::Long(1)), ("comment", D::Text("front only"))]),
            D::Obj(vec![("Nm  ", D::Text("Show Both")), ("compID", D::Long(2)), ("capturedInfo", D::Long(1))]),
        ];
        with_comp_descriptor(&descriptor(&[("list", D::List(list))]))
    }

    fn with_comp_descriptor(data: &[u8]) -> Vec<u8> {
        let mut out = b"8BPS".to_vec();
        out.extend(1u16.to_be_bytes());
        out.extend([0; 6]);
        out.extend(4u16.to_be_bytes());
        out.extend([4u32, 4].iter().flat_map(|v| v.to_be_bytes()));
        out.extend([8u16, 3].iter().flat_map(|v| v.to_be_bytes()));
        out.extend(0u32.to_be_bytes());
        // Image resource 1065.
        let mut resource = b"8BIM".to_vec();
        resource.extend(1065u16.to_be_bytes());
        resource.extend([0, 0]);
        resource.extend((data.len() as u32).to_be_bytes());
        resource.extend(data);
        resource.resize(resource.len().next_multiple_of(2), 0);
        out.extend((resource.len() as u32).to_be_bytes());
        out.extend(resource);
        // The layer records, bottom first, then their channels.
        let (mut records, mut channels) = (vec![], vec![]);
        for (name, rgb, hidden_in_1) in [("One", [255u8, 0, 0], false), ("Two", [0, 255, 0], true)] {
            records.extend([0i32, 0, 4, 4].iter().flat_map(|v| v.to_be_bytes()));
            records.extend(4u16.to_be_bytes());
            for (id, v) in [(-1i16, 255u8), (0, rgb[0]), (1, rgb[1]), (2, rgb[2])] {
                records.extend(id.to_be_bytes());
                records.extend(18u32.to_be_bytes());
                channels.extend([0, 0]);
                channels.extend([v; 16]);
            }
            records.extend(b"8BIMnorm");
            records.extend([255, 0, 0x08, 0]);
            let mut extra = vec![0; 8];
            extra.push(name.len() as u8);
            extra.extend(name.as_bytes());
            extra.resize(extra.len().next_multiple_of(4), 0);
            let setting = |comp: i32, shown: bool| D::Obj(vec![("enab", D::Bool(shown)), ("compList", D::List(vec![D::Long(comp)]))]);
            let cmls = descriptor(&[("layerSettings", D::List(vec![setting(1, !hidden_in_1), setting(2, true)]))]);
            let mut shmd = 1u32.to_be_bytes().to_vec();
            shmd.extend(b"8BIMcmls");
            shmd.extend([0; 4]);
            shmd.extend((cmls.len() as u32).to_be_bytes());
            shmd.extend(cmls);
            shmd.resize(shmd.len().next_multiple_of(2), 0);
            extra.extend(b"8BIMshmd");
            extra.extend((shmd.len() as u32).to_be_bytes());
            extra.extend(shmd);
            records.extend((extra.len() as u32).to_be_bytes());
            records.extend(extra);
        }
        let mut info = (-2i16).to_be_bytes().to_vec();
        info.extend(records);
        info.extend(channels);
        info.resize(info.len().next_multiple_of(2), 0);
        let mut section = (info.len() as u32).to_be_bytes().to_vec();
        section.extend(info);
        section.extend(0u32.to_be_bytes());
        out.extend((section.len() as u32).to_be_bytes());
        out.extend(section);
        // The merged image: raw, mid gray, opaque.
        out.extend([0, 0]);
        out.extend([128u8; 48]);
        out.extend([255u8; 16]);
        out
    }

    #[test]
    fn a_file_with_layer_comps_asks_which_comp_its_layers_come_in_as() {
        let psd = with_comps();
        let mut app = host::app();
        io::open_bytes(&mut app, "comps.psd", &psd, None).unwrap();
        assert_eq!(host::fields(&app, KIND)["layerComp"], json!(""), "Last Document State");
        // Last Document State: the layers as the file stores them.
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(layer_names(&app), [("One".to_string(), true), ("Two".to_string(), true)]);
        // A comp: its layers, with hidden layers left out or brought in hidden.
        io::open_bytes(&mut app, "comps.psd", &psd, None).unwrap();
        set(&app, "layerComp", json!("1"));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(layer_names(&app), [("One".to_string(), true)]);
        io::open_bytes(&mut app, "comps.psd", &psd, None).unwrap();
        assert_eq!(host::fields(&app, KIND)["layerComp"], json!(""), "the comp isn't remembered for the next file");
        set(&app, "layerComp", json!("1"));
        set(&app, "hiddenLayers", json!(true));
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(layer_names(&app), [("One".to_string(), true), ("Two".to_string(), false)]);
        // Placed without Link.
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let b64 = vectorcraft_format::base64_encode(&psd);
        crate::place::run_for_user(&mut app, &json!({"name": "comps.psd", "dataBase64": b64})).unwrap();
        set(&app, "layerComp", json!("1"));
        set(&app, "hiddenLayers", json!(false));
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is selected") };
        let names: Vec<&str> = st.doc.node(id).unwrap().children().unwrap().iter().filter_map(|c| c.name.as_deref()).collect();
        assert_eq!(names, ["One"]);
        // Flatten opens the merged image, whatever the comp.
        io::open_bytes(&mut app, "comps.psd", &psd, None).unwrap();
        set(&app, "convert", json!("flatten"));
        assert!(host::try_set(&app, KIND, "layerComp", json!("1")).is_err(), "Layer Comp takes no input with Flatten");
        host::confirm(&mut app, KIND).unwrap();
        assert_eq!(app.session.doc().unwrap().doc.layers.len(), 1);
    }

    #[test]
    fn the_layer_comp_list_offers_the_files_comps_with_their_comments() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        use crate::tests::panel_harness::Panel;

        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        io::open_bytes(&mut panel.app(), "comps.psd", &with_comps(), None).unwrap();
        panel.frame();
        assert!(panel.shows_value("Last Document State"));
        assert!(!panel.shows("front only"), "Last Document State has no comments");
        panel.click_role("Layer Comp", Role::COMBO_BOX);
        panel.frame();
        for comp in ["Last Document State", "Hide Two", "Show Both"] {
            assert!(panel.shows(comp), "{comp} is listed");
        }
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        set(&panel.app(), "layerComp", json!("1"));
        panel.frame();
        assert!(panel.shows("front only"), "the chosen comp's comments show");
        assert!(panel.announces("front only"), "and are announced");
        assert!(host::try_set(&panel.app(), KIND, "compComments", json!("x")).is_err());
        panel.take_said();
        set(&panel.app(), "layerComp", json!(""));
        panel.frame();
        assert_eq!(panel.take_said(), ["No comments"]);
        set(&panel.app(), "layerComp", json!("1"));
        panel.frame();
        panel.take_said();
        host::cancel(&panel.app(), KIND);
        io::open_bytes(&mut panel.app(), "second.psd", &with_comps(), None).unwrap();
        panel.frame();
        assert!(panel.shows_value("Last Document State"));
        assert!(panel.take_said().is_empty());
        // A file without comps has no Layer Comp row.
        host::cancel(&panel.app(), KIND);
        io::open_bytes(&mut panel.app(), "poster.psd", &layered(), None).unwrap();
        panel.frame();
        let note = "This file's layer comps can't be read: its layers come in as the file stores them.";
        assert!(!panel.shows("Layer Comp"));
        assert!(!panel.shows_value(note));
        host::cancel(&panel.app(), KIND);
        io::open_bytes(&mut panel.app(), "damaged.psd", &with_comp_descriptor(&16u32.to_be_bytes()), None).unwrap();
        panel.frame();
        assert!(!panel.shows("Layer Comp"));
        assert!(panel.shows_value(note), "{:?}", panel.values());
        host::confirm(&mut panel.app(), KIND).unwrap();
        assert_eq!(layer_names(&panel.app()), [("One".to_string(), true), ("Two".to_string(), true)]);
    }

    #[test]
    fn scripted_places_and_places_that_give_layers_dont_ask() {
        let b64 = vectorcraft_format::base64_encode(&layered());
        let mut app = host::app();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        // `file.place` run as a command places at once, as before.
        let r = crate::place::run(&mut app, &json!({"name": "poster.psd", "dataBase64": b64})).unwrap();
        assert!(!host::is_open(&app, KIND));
        assert_eq!(r["format"], "psd");
        // The user's place with `layers` given doesn't ask either.
        crate::place::run_for_user(&mut app, &json!({"name": "poster.psd", "dataBase64": b64, "layers": false})).unwrap();
        assert!(!host::is_open(&app, KIND));
    }
}
