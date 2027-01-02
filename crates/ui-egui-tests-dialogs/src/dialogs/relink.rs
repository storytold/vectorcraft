use craft::ui::dialog::HeldOk;
use serde_json::{Value, json};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::relink::KEY};

mod tests {
    use super::*;
    use crate::tests::picks::{answer_dialog, open_dialogs, scripted};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/relink/tests.rs");

    fn link_path(app: &VectorcraftApp, id: u64) -> String {
        let st = app.session.active().unwrap();
        match st.doc.node(vectorcraft_doc::NodeId(id)).map(|n| &n.kind) {
            Some(vectorcraft_doc::NodeKind::Image(im)) => im.link.as_ref().map(|l| l.path.clone()).unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn new_file(dir: &std::path::Path, name: &str) -> String {
        let p = dir.join("new").join(name);
        std::fs::write(&p, png([0, 0, 200])).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn ctx(app: &VectorcraftApp) -> egui::Context {
        app.ui_ctx().clone().expect("a window")
    }

    /// One frame of the dialogs, the held-OK pump, and the frame that closes an accepted dialog.
    fn pass(app: &mut VectorcraftApp) {
        let ctx = ctx(app);
        let dialogs = app.dialogs().expect("a window");
        for _ in 0..2 {
            // With the app's frame input, as the hosts give it: the dialog takes its pick's answer from the host there.
            crate::testing::part_frame(app, &ctx, egui::RawInput::default(), |_, ui| dialogs.with(|host| host.run(ui)));
            crate::dialogs::host::pump(app, &ctx);
        }
    }

    fn relink_dialog(app: &VectorcraftApp) -> craft::ui::dialog::OpenDialog {
        open_dialogs(app).into_iter().find(|d| d.key.as_deref() == Some(KEY)).expect("the relink dialog")
    }

    fn fields(app: &VectorcraftApp) -> Value {
        relink_dialog(app).fields.expect("fields")
    }

    /// Sets `set` and presses OK of the open Relink dialog.
    fn ok(app: &mut VectorcraftApp, set: &[(&str, Value)]) {
        let id = relink_dialog(app).id;
        answer_dialog(app, id, set, true);
        pass(app);
    }

    fn check_relink_stays_in_opening_drawing(native_picker: bool) {
        let (mut app, dir) = setup(if native_picker { "opening-picker" } else { "opening-path" }, &["source.png", "destination.png"]);
        let picker = scripted(&mut app);
        let original = dir.join("source.png");
        let destination = dir.join("destination.png");
        let source_id = place(&mut app, &original);
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let destination_id = place(&mut app, &destination);
        assert_eq!(source_id, destination_id, "linked objects may have the same local ID");
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("ui.relinkDialog", json!({"ids": [source_id]})).unwrap();
        if native_picker {
            ok(&mut app, &[]);
        }

        let selected = new_file(&dir, "replacement.png");
        app.run("document.activate", json!({"index": 1})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        if native_picker {
            picker.answer(&[&selected]);
            pass(&mut app);
        } else {
            ok(&mut app, &[("path", json!(selected))]);
        }
        assert_eq!(link_path(&app, destination_id), destination.to_string_lossy());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.ui.status, "Relink can only change links in the document where it was opened.");
        let dialog = relink_dialog(&app).id;
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(HeldOk::Refused(_))));

        app.run("document.activate", json!({"index": 0})).unwrap();
        ok(&mut app, &[("path", json!(selected))]);
        assert!(open_dialogs(&app).is_empty());
        assert_eq!(link_path(&app, source_id), selected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relink_opening_drawing_is_required_for_a_path_confirmation() {
        check_relink_stays_in_opening_drawing(false);
    }

    #[test]
    fn relink_opening_drawing_is_required_when_the_file_picker_answers() {
        check_relink_stays_in_opening_drawing(true);
    }

    /// Opens Relink on a saved document's linked image and chooses a replacement (in `path`, or from the file picker
    /// with `native_picker`) around File > Revert, then presses OK: the restored image keeps its link, no undo step is
    /// recorded and the status line reports the revert. Reopened on the restored document, Relink relinks again.
    fn check_relink_refused_after_file_revert(native_picker: bool) {
        use crate::tests::panel_harness::Panel;

        let (mut app, dir) = setup(if native_picker { "revert-picker" } else { "revert-path" }, &["photo.png"]);
        let picker = scripted(&mut app);
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let original = dir.join("photo.png").to_string_lossy().into_owned();
        let id = place(&mut app, &dir.join("photo.png"));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let chosen = new_file(&dir, "replacement.png");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 700.0));
        panel.app().run("ui.relinkDialog", json!({"ids": [id]})).unwrap();
        panel.frame();
        if native_picker {
            panel.click("Relink…");
            assert_eq!(picker.requests().len(), 1);
        } else {
            let dialog = relink_dialog(&panel.app()).id;
            answer_dialog(&mut panel.app(), dialog, &[("path", json!(chosen))], false);
        }
        panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();

        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(link_path(&panel.app(), id), original, "the same id names the restored image");
        let undo = panel.app().session.active().unwrap().history.undo.len();
        if native_picker {
            picker.answer(&[&chosen]);
            panel.frame();
            panel.frame();
        } else {
            panel.click("Relink…");
            panel.frame();
        }
        {
            let app = panel.app();
            assert_eq!(link_path(&app, id), original, "OK leaves the restored image's link unchanged");
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
            assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
            let dialog = relink_dialog(&app).id;
            assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(HeldOk::Refused(_))));
        }

        let ctx = ctx(&panel.app());
        let dialogs = panel.app().dialogs().expect("a window");
        let dialog = relink_dialog(&panel.app()).id;
        dialogs.with(|host| host.cancel_by_id(&ctx, dialog));
        panel.frame();
        assert!(open_dialogs(&panel.app()).is_empty());
        panel.app().run("ui.relinkDialog", json!({"ids": [id]})).unwrap();
        panel.frame();
        let dialog = relink_dialog(&panel.app()).id;
        answer_dialog(&mut panel.app(), dialog, &[("path", json!(chosen))], false);
        panel.click("Relink…");
        panel.frame();
        let app = panel.app();
        assert!(open_dialogs(&app).is_empty());
        assert_eq!(link_path(&app, id), chosen, "reopened, Relink relinks the restored image");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn relink_is_refused_after_file_revert_for_a_path_confirmation() {
        check_relink_refused_after_file_revert(false);
    }

    #[test]
    fn relink_is_refused_after_file_revert_when_the_file_picker_answers() {
        check_relink_refused_after_file_revert(true);
    }

    #[test]
    fn replace_popup_cancel_preserves_selected_instances_and_enter_relinks_all() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        for commit in [false, true] {
            let (mut app, dir) = setup(if commit { "popup-commit" } else { "popup-cancel" }, &["photo.png", "other.png"]);
            let _scratch = Scratch(dir.clone());
            let a = place(&mut app, &dir.join("photo.png"));
            let b = place(&mut app, &dir.join("photo.png"));
            let c = place(&mut app, &dir.join("other.png"));
            let picker = scripted(&mut app);
            let chosen = new_file(&dir, "replacement.png");
            let original_path = dir.join("photo.png").to_string_lossy().into_owned();
            let other_path = link_path(&app, c);
            let original = app.session.active().unwrap().doc.clone();
            let revision = app.session.active().unwrap().revision;
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(900.0, 700.0));
            panel.app().run("ui.relinkDialog", json!({"ids": [a]})).unwrap();
            panel.frame();
            let before = fields(&panel.app());
            panel.click_role("Replace:", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            assert_eq!(fields(&panel.app())["scope"], "all", "the open popup previews All Instances");
            panel.key(if commit { Key::Enter } else { Key::Escape }, Modifiers::NONE);
            assert_eq!(fields(&panel.app())["scope"], if commit { "all" } else { "selected" });
            if !commit {
                assert_eq!(fields(&panel.app()), before, "Escape preserves all pending Relink fields");
            }
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().revision, revision);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            panel.click("Relink…");
            assert_eq!(picker.requests().len(), 1);
            picker.answer(&[&chosen]);
            panel.frame();
            panel.frame();
            assert!(open_dialogs(&panel.app()).is_empty());
            {
                let app = panel.app();
                assert_eq!(link_path(&app, a), chosen);
                assert_eq!(link_path(&app, b), if commit { chosen.clone() } else { original_path.clone() });
                assert_eq!(link_path(&app, c), other_path);
                assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
            }
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }

    #[test]
    fn relink_opens_with_the_replace_choice_and_all_instances_relinks_every_copy() {
        let (mut app, dir) = setup("all", &["photo.png", "other.png"]);
        let (a, b, c) = (place(&mut app, &dir.join("photo.png")), place(&mut app, &dir.join("photo.png")), place(&mut app, &dir.join("other.png")));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.relinkDialog"), "Relink… is dimmed without a picker");
        crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
        assert!(crate::menus::enabled(&app, "ui.relinkDialog"));
        app.run("ui.relinkDialog", json!({})).unwrap();
        let f = fields(&app);
        assert_eq!((f["scope"].as_str(), f["links"].as_array().map(Vec::len)), (Some("selected"), Some(1)));
        let picked = new_file(&dir, "blue.png");
        ok(&mut app, &[("scope", json!("all")), ("path", json!(picked))]);
        assert!(open_dialogs(&app).is_empty());
        assert_eq!((link_path(&app, a), link_path(&app, b)), (picked.clone(), picked.clone()));
        assert_eq!(link_path(&app, c), dir.join("other.png").to_string_lossy());
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(link_path(&app, b), dir.join("photo.png").to_string_lossy(), "one undo step");
        // Nothing selected and no ids: nothing to relink.
        app.run("select.set", json!({"ids": []})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.relinkDialog"));
        assert!(app.run("ui.relinkDialog", json!({})).is_err());
        assert!(app.run("ui.relinkDialog", json!({"ids": 3})).is_err(), "ids is a list");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The web build's picks give no path to relink to: Relink… is dimmed there and refuses to open, with a file
    /// service and a selected image, while the desktop with the same service offers it.
    #[test]
    fn relink_is_dimmed_and_refused_in_the_web_build() {
        let (mut app, dir) = setup("web", &["photo.png"]);
        let a = place(&mut app, &dir.join("photo.png"));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
        assert!(crate::menus::enabled(&app, "ui.relinkDialog"), "the desktop offers Relink…");
        app.services.download = Some(Box::new(|_, _| Ok(())));
        assert!(!crate::menus::enabled(&app, "ui.relinkDialog"), "Relink… is dimmed in the web build");
        assert!(app.run("ui.relinkDialog", json!({"ids": [a]})).is_err(), "Relink… refuses to open in the web build");
        assert!(open_dialogs(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn each_link_separately_asks_for_a_file_for_each_link_then_relinks_them_all() {
        let (mut app, dir) = setup("each", &["one.png", "two.png"]);
        let picker = scripted(&mut app);
        let (a, b) = (place(&mut app, &dir.join("one.png")), place(&mut app, &dir.join("two.png")));
        let (x, y) = (new_file(&dir, "x.png"), new_file(&dir, "y.png"));
        app.run("ui.relinkDialog", json!({"ids": [a, b]})).unwrap();
        ok(&mut app, &[("scope", json!("each"))]);
        picker.answer(&[&x]);
        pass(&mut app);
        assert_eq!(fields(&app)["paths"], json!([x]), "asks for the next link's file");
        assert_eq!(link_path(&app, a), dir.join("one.png").to_string_lossy(), "nothing relinked yet");
        ok(&mut app, &[]);
        picker.answer(&[&y]);
        pass(&mut app);
        assert!(open_dialogs(&app).is_empty());
        assert_eq!((link_path(&app, a), link_path(&app, b)), (x.clone(), y.clone()));
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(
            (link_path(&app, a), link_path(&app, b)),
            (dir.join("one.png").to_string_lossy().into_owned(), dir.join("two.png").to_string_lossy().into_owned()),
            "one undo step"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn each_link_separately_lets_the_user_choose_new_paths_after_a_refusal() {
        let (mut app, dir) = setup("each-after-refusal", &["one.png", "two.png"]);
        let picker = scripted(&mut app);
        let ids = [place(&mut app, &dir.join("one.png")), place(&mut app, &dir.join("two.png"))];
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("ui.relinkDialog", json!({"ids": ids})).unwrap();
        ok(&mut app, &[("scope", json!("each"))]);
        picker.answer(&[&new_file(&dir, "old-one.png")]);
        pass(&mut app);
        ok(&mut app, &[]);
        app.run("document.activate", json!({"index": 1})).unwrap();
        picker.answer(&[&new_file(&dir, "old-two.png")]);
        pass(&mut app);
        let dialog = relink_dialog(&app).id;
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(HeldOk::Refused(_))));

        app.run("document.activate", json!({"index": 0})).unwrap();
        let paths = [new_file(&dir, "new-one.png"), new_file(&dir, "new-two.png")];
        for (i, path) in paths.iter().enumerate() {
            ok(&mut app, &[]);
            picker.answer(&[path]);
            pass(&mut app);
            if i == 0 {
                assert_eq!(fields(&app)["paths"], json!([path]), "the second link still needs its new file");
            }
        }
        assert!(open_dialogs(&app).is_empty());
        assert_eq!(ids.map(|id| link_path(&app, id)), paths);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An embedded image in the selection gets a row of its own, so Each Link Separately asks for
    /// its file too.
    #[test]
    fn embedded_images_get_their_own_rows() {
        let (mut app, dir) = setup("embedded", &["one.png"]);
        let (a, b) = (place(&mut app, &dir.join("one.png")), place(&mut app, &dir.join("one.png")));
        app.run("links.embed", json!({"ids": [b]})).unwrap();
        app.run("ui.relinkDialog", json!({"ids": [a, b, b]})).unwrap();
        let f = fields(&app);
        let rows = f["links"].as_array().unwrap();
        assert_eq!((rows.len(), &rows[0]["ids"], &rows[1]["ids"]), (2, &json!([a]), &json!([b])));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The text under each row's name in the dialog opened on `ids`, sorted. Every row has the same name.
    fn row_details(app: VectorcraftApp, ids: &[u64]) -> Vec<String> {
        use crate::tests::panel_harness::Panel;
        use craft::ui::runtime::windows::WindowHost;

        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 700.0));
        panel.app().run("ui.relinkDialog", json!({"ids": ids})).unwrap();
        panel.frame();
        let links = fields(&panel.app())["links"].clone();
        let name = links[0]["name"].as_str().unwrap();
        let tree = WindowHost::of(panel.ctx()).access_tree(egui::ViewportId::ROOT).expect("an accessibility tree");
        let mut details: Vec<String> = tree
            .keys()
            .into_iter()
            .filter(|&key| tree.name_of(key) == Some(name))
            .filter_map(|key| tree.description_of(key).map(str::to_owned))
            .collect();
        details.sort_unstable();
        details
    }

    #[test]
    fn rows_for_embedded_images_of_one_name_show_where_each_image_is() {
        let (mut app, dir) = setup("embedded-places", &["one.png"]);
        app.run("view.globalRulers", json!({"global": true})).unwrap();
        app.run("artboard.new", json!({"x": 500, "y": 0, "width": 200, "height": 200, "name": "Back"})).unwrap();
        let front = app.session.active().unwrap().doc.layers[0].id.0;
        app.run("layer.setProps", json!({"id": front, "name": "Front"})).unwrap();
        let photos = app.run("layer.new", json!({"name": "Photos"})).unwrap()["id"].as_u64().unwrap();
        let path = dir.join("one.png");
        let ids = [(100, 100, front), (250, 200, front), (600, 100, front), (100, 200, photos)].map(|(x, y, layer)| {
            let placed = app.run("file.place", json!({"path": path.to_string_lossy(), "at": [x, y], "parent": layer})).unwrap();
            placed["ids"][0].as_u64().unwrap()
        });
        app.run("links.embed", json!({"ids": ids})).unwrap();
        // Two images on one layer and artboard also show the positions the Transform panel gives them.
        let shown = ["Front, Artboard 1, X: 100 pt, Y: 100 pt", "Front, Artboard 1, X: 250 pt, Y: 200 pt", "Front, Back", "Photos, Artboard 1"];
        assert_eq!(row_details(app, &ids), shown);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With Use Preview Bounds on, the position of an image with a drop shadow counts the shadow, as in the Transform panel.
    #[test]
    fn rows_for_embedded_images_show_the_positions_of_the_transform_panel() {
        let (mut app, dir) = setup("embedded-preview-bounds", &["one.png"]);
        let ids = [100, 250].map(|x| {
            let placed = app.run("file.place", json!({"path": dir.join("one.png").to_string_lossy(), "at": [x, 100]})).unwrap();
            placed["ids"][0].as_u64().unwrap()
        });
        app.run("links.embed", json!({"ids": ids})).unwrap();
        app.run("effect.apply", json!({"effect": "stylize.dropShadow", "ids": [ids[0]], "params": {"x": 20, "y": 0, "blur": 0}})).unwrap();
        app.run("prefs.set", json!({"key": "usePreviewBounds", "value": true})).unwrap();
        app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
        let center = app.selection_page_box().unwrap().rect.center();
        assert!(center.x > 100.5, "the shadow widens the box to the right: {center:?}");
        let shown = format!("X: {}, Y: {}", app.session.general_unit().format(center.x), app.session.general_unit().format(center.y));
        let details = row_details(app, &ids);
        assert!(details.iter().any(|detail| detail.ends_with(&shown)), "{shown}: {details:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rows_for_embedded_images_outside_the_layers_show_what_holds_them() {
        let (mut app, dir) = setup("embedded-holders", &["one.png"]);
        let path = dir.join("one.png");
        let front = app.session.active().unwrap().doc.layers[0].id.0;
        app.run("layer.setProps", json!({"id": front, "name": "Front"})).unwrap();
        for name in ["Leaf", "Mark"] {
            let id = place(&mut app, &path);
            app.run("links.embed", json!({"ids": [id]})).unwrap();
            app.run("symbol.new", json!({"name": name, "ids": [id]})).unwrap();
        }
        let id = place(&mut app, &path);
        app.run("links.embed", json!({"ids": [id]})).unwrap();
        app.run("brush.new", json!({"type": "scatter", "name": "Contact Sheet", "ids": [id]})).unwrap();
        app.run("edit.clear", json!({"ids": [id]})).unwrap();
        let [below, square] = [80, 60]
            .map(|side| app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
        app.run("object.setProps", json!({"id": square, "name": "Square"})).unwrap();
        let mask = app.run("file.place", json!({"path": path.to_string_lossy(), "at": [40, 40]})).unwrap()["ids"][0].as_u64().unwrap();
        app.run("links.embed", json!({"ids": [mask]})).unwrap();
        app.run("transparency.makeOpacityMask", json!({"ids": [square, mask]})).unwrap();
        // The masked square is the opacity mask of another object, which is on the canvas.
        app.run("transparency.makeOpacityMask", json!({"ids": [below, square]})).unwrap();
        let list = app.run("links.list", json!({})).unwrap();
        let ids: Vec<u64> = list["links"].as_array().unwrap().iter().map(|row| row["id"].as_u64().unwrap()).collect();
        assert_eq!(row_details(app, &ids), ["Brushes: Contact Sheet", "Opacity Mask: Square, Front, Artboard 1", "Symbols: Leaf", "Symbols: Mark"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two images of one symbol read the same but for their numbers, which count from the front whatever the order of the
    /// rows. An embedded image with a name of its own shows no place.
    #[test]
    fn rows_for_stacked_embedded_images_are_numbered_from_the_front() {
        use crate::tests::panel_harness::Panel;

        let (mut app, dir) = setup("embedded-stacked", &["one.png", "two.png"]);
        let pair = [(); 2].map(|()| place(&mut app, &dir.join("one.png")));
        app.run("links.embed", json!({"ids": pair})).unwrap();
        app.run("symbol.new", json!({"name": "Pair", "ids": pair})).unwrap();
        let single = place(&mut app, &dir.join("two.png"));
        app.run("links.embed", json!({"ids": [single]})).unwrap();
        let doc = app.session.active().unwrap().doc.clone();
        let mut stored = vec![];
        doc.visit_stored(|node, place| {
            if !place.in_layers() && matches!(node.kind, vectorcraft_doc::NodeKind::Image(_)) {
                stored.push(node.id.0);
            }
        });
        // A definition stores the backmost object first.
        let [back, front] = stored[..] else { panic!("the symbol holds two images: {stored:?}") };
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 700.0));
        panel.app().run("ui.relinkDialog", json!({"ids": [back, front, single]})).unwrap();
        panel.frame();
        let row = |text: &str| panel.painted(text).first().unwrap_or_else(|| panic!("no {text}: {:?}", panel.texts())).center().y;
        assert!(row("Symbols: Pair, 2/2") < row("Symbols: Pair, 1/2"), "the row of the back image is first");
        assert!(!panel.texts().iter().any(|(text, _)| text.contains("Artboard 1")), "a name of its own shows no place");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unknown_id_prevents_the_relink_dialog_from_opening() {
        let (mut app, dir) = setup("unknown-id", &["one.png"]);
        let id = place(&mut app, &dir.join("one.png"));
        let unknown = 987_654_321_u64;
        let error = app.run("ui.relinkDialog", json!({"ids": [id, unknown]})).unwrap_err();
        assert!(error.to_string().contains(&unknown.to_string()), "{error}");
        assert!(open_dialogs(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn different_files_found_from_one_stored_path_get_separate_rows() {
        let (mut app, dir) = setup("found-per-relative", &[]);
        let [a, b] = ["a/x.png", "b/x.png"].map(|relative| {
            let path = dir.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, png([200, 0, 0])).unwrap();
            let id = place(&mut app, &path);
            let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
            let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(vectorcraft_doc::NodeId(id)).map(|n| &mut n.kind) else {
                panic!("expected a linked image");
            };
            let link = im.link.as_mut().unwrap();
            link.path = r"\\192.0.2.1\share\x.png".into();
            link.relative = Some(relative.into());
            id
        });
        app.session.active_mut().unwrap().path = Some(dir.join("doc.vectorcraft").to_string_lossy().into_owned());
        app.run("ui.relinkDialog", json!({"ids": [a, b]})).unwrap();
        assert_eq!(fields(&app)["links"], json!([{"name": "x.png", "ids": [a]}, {"name": "x.png", "ids": [b]}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn different_hidden_stored_paths_that_find_one_file_get_separate_rows() {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let (mut app, dir) = setup("hidden-paths-one-found", &["new/x.png"]);
        let found = dir.join("new/x.png");
        let ids = ["a/x.png", "b/x.png"].map(|stored| {
            let id = place(&mut app, &found);
            let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
            let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(vectorcraft_doc::NodeId(id)).map(|n| &mut n.kind) else {
                panic!("expected a linked image");
            };
            let link = im.link.as_mut().unwrap();
            link.path = dir.join(stored).to_string_lossy().into_owned();
            link.relative = Some("new/x.png".into());
            id
        });
        app.session.active_mut().unwrap().path = Some(dir.join("doc.vectorcraft").to_string_lossy().into_owned());
        let roots = AutomationRoots::new(&[&dir.join("new")], &[]).unwrap().unwrap();
        confine(Some(&roots), || {
            let check = app.run("links.check", json!({"ids": ids})).unwrap();
            let links = check["links"].as_array().unwrap();
            assert_eq!(links.len(), ids.len());
            for link in links {
                assert_eq!(link.get("path"), None);
                let path = std::path::Path::new(link["found"].as_str().unwrap());
                assert_eq!(path.canonicalize().unwrap(), found.canonicalize().unwrap());
            }
            app.run("ui.relinkDialog", json!({"ids": ids})).unwrap();
        });
        let [a, b] = ids;
        assert_eq!(fields(&app)["links"], json!([{"name": "x.png", "ids": [a]}, {"name": "x.png", "ids": [b]}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A document with two linked images named x.png, in the folders `a` and `b` → (app, folder, ids).
    fn two_of_one_name(name: &str) -> (VectorcraftApp, std::path::PathBuf, [u64; 2]) {
        let (mut app, dir) = setup(name, &[]);
        let ids = ["a", "b"].map(|folder| {
            let path = dir.join(folder).join("x.png");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, png([200, 0, 0])).unwrap();
            place(&mut app, &path)
        });
        (app, dir, ids)
    }

    #[test]
    fn rows_for_files_of_one_name_show_their_folders() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::runtime::windows::WindowHost;

        let (mut app, dir, [a, b]) = two_of_one_name("folders");
        let other = new_file(&dir, "y.png");
        let c = place(&mut app, std::path::Path::new(&other));
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 700.0));
        panel.app().run("ui.relinkDialog", json!({"ids": [a, b, c]})).unwrap();
        panel.frame();
        let (names, folders) = (panel.painted("x.png"), [panel.painted("a"), panel.painted("b")]);
        assert_eq!((names.len(), folders[0].len(), folders[1].len()), (2, 1, 1));
        let middles = [names[0], folders[0][0], names[1], folders[1][0]].map(|text| text.center().y);
        assert!(middles.is_sorted_by(|above, below| above < below), "each folder is under its name: {middles:?}");
        assert_eq!((panel.painted("y.png").len(), panel.painted("new").len()), (1, 0), "a name of its own shows no folder");
        let tree = WindowHost::of(panel.ctx()).access_tree(egui::ViewportId::ROOT).expect("an accessibility tree");
        let mut descriptions: Vec<_> =
            tree.keys().into_iter().filter(|&key| tree.name_of(key) == Some("x.png")).map(|key| tree.description_of(key)).collect();
        descriptions.sort_unstable();
        assert_eq!(descriptions, [Some("a"), Some("b")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Under a read root that leaves the files out, each has a row of its own that shows no folder.
    #[test]
    fn files_outside_the_read_roots_keep_their_rows_and_show_no_folder() {
        use crate::tests::panel_harness::Panel;
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let (mut app, dir, [a, b]) = two_of_one_name("outside-roots");
        let path = dir.join("a").join("x.png");
        std::fs::write(&path, png([0, 200, 0])).unwrap();
        let a_again = place(&mut app, &path);
        let roots = AutomationRoots::new(&[&dir.join("new")], &[]).unwrap().unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 700.0));
        confine(Some(&roots), || panel.app().run("ui.relinkDialog", json!({"ids": [a, b, a_again]}))).unwrap();
        panel.frame();
        assert_eq!(fields(&panel.app())["links"], json!([{"name": "x.png", "ids": [a, a_again]}, {"name": "x.png", "ids": [b]}]));
        assert_eq!([panel.painted("x.png").len(), panel.painted("a").len(), panel.painted("b").len()], [2, 0, 0]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn placed_documents_outside_the_read_roots_share_a_row_by_stored_path() {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let (mut app, dir) = setup("placed-outside-roots", &[]);
        let source = dir.join("a/card.vectorcraft");
        let other = dir.join("b/card.vectorcraft");
        for path in [&source, &other] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        }
        let mut writer = Session::new();
        writer.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        writer.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        writer.execute("document.save", &json!({"path": source})).unwrap();
        let a = place(&mut app, &source);
        writer.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 30, "height": 30})).unwrap();
        writer.execute("document.save", &json!({"path": source})).unwrap();
        let b = place(&mut app, &source);
        writer.execute("document.save", &json!({"path": other})).unwrap();
        let c = place(&mut app, &other);

        let doc = &app.session.active().unwrap().doc;
        let [first, second, _] = [a, b, c].map(|id| {
            let node = doc.node(vectorcraft_doc::NodeId(id)).unwrap();
            let vectorcraft_doc::NodeKind::PlacedDocument(placed) = &node.kind else {
                panic!("expected a linked placed document");
            };
            placed.key.clone()
        });
        assert_ne!(first, second);

        let roots = AutomationRoots::new(&[&dir.join("new")], &[]).unwrap().unwrap();
        confine(Some(&roots), || app.run("ui.relinkDialog", json!({"ids": [a, b, c]}))).unwrap();
        assert_eq!(fields(&app)["links"], json!([{"name": "card.vectorcraft", "ids": [a, b]}, {"name": "card.vectorcraft", "ids": [c]}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_layer_and_a_brush_share_one_row_for_a_file_outside_the_read_roots() {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};

        let (mut app, dir) = setup("brush-outside-roots", &["photo.png"]);
        let path = dir.join("photo.png");
        let source = place(&mut app, &path);
        app.run("brush.new", json!({"type": "scatter", "name": "Photo", "ids": [source]})).unwrap();
        app.run("edit.clear", json!({"ids": [source]})).unwrap();
        std::fs::write(&path, png([0, 200, 0])).unwrap();
        place(&mut app, &path);

        let list = app.run("links.list", json!({})).unwrap();
        let rows = list["links"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["owner"]["kind"], "brush");
        let ids = [0, 1].map(|i| rows[i]["id"].as_u64().unwrap());
        let roots = AutomationRoots::new(&[&dir.join("new")], &[]).unwrap().unwrap();
        confine(Some(&roots), || {
            let check = app.run("links.check", json!({"ids": ids})).unwrap();
            let links = check["links"].as_array().unwrap();
            assert_eq!(links.len(), 2);
            assert!(links.iter().all(|link| link["path"].is_null() && link["found"].is_null()));
            app.run("ui.relinkDialog", json!({"ids": ids})).unwrap();
        });
        assert_eq!(fields(&app)["links"], json!([{"name": "photo.png", "ids": ids}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Objects showing different content of one file share its row, so Each Link Separately asks
    /// for that file once.
    #[test]
    fn one_file_with_two_contents_is_one_row() {
        let (mut app, dir) = setup("one-file", &["photo.png"]);
        let a = place(&mut app, &dir.join("photo.png"));
        std::fs::write(dir.join("photo.png"), png([0, 200, 0])).unwrap();
        let b = place(&mut app, &dir.join("photo.png"));
        app.run("ui.relinkDialog", json!({"ids": [a, b]})).unwrap();
        assert_eq!(fields(&app)["links"], json!([{"name": "photo.png", "ids": [a, b]}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_links_from_this_folder_relinks_the_others_found_there() {
        let (mut app, dir) = setup("missing", &["a.png", "b.png"]);
        let (a, b) = (place(&mut app, &dir.join("a.png")), place(&mut app, &dir.join("b.png")));
        let doc = dir.join("doc.vectorcraft").to_string_lossy().into_owned();
        app.run("document.save", json!({"path": doc})).unwrap();
        for n in ["a.png", "b.png"] {
            std::fs::remove_file(dir.join(n)).unwrap();
        }
        app.run("file.close", json!({})).unwrap();
        crate::io::open_path(&mut app, &doc).unwrap();
        // The Linked File Not Found question is left for the Links panel.
        let (ctx, dialogs) = (ctx(&app), app.dialogs().expect("a window"));
        for open in open_dialogs(&app) {
            dialogs.with(|host| host.cancel_by_id(&ctx, open.id));
        }
        let chosen = new_file(&dir, "renamed.png");
        let found = new_file(&dir, "b.png");
        app.run("ui.relinkDialog", json!({"ids": [a]})).unwrap();
        ok(&mut app, &[("scope", json!("missingInFolder")), ("path", json!(chosen))]);
        assert!(open_dialogs(&app).is_empty());
        assert_eq!((link_path(&app, a), link_path(&app, b)), (chosen, found));
        let _ = std::fs::remove_dir_all(dir);
    }
}
