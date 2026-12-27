use serde_json::json;
use vectorcraft_doc::{JustificationOptions, SingleWordJustify};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::justification::*;

mod tests {
    use super::super::warichu::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{NodeId, NodeKind, ParaStyle};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/justification/tests.rs");

    /// `ui.justification` opens the dialog on the selected type's values; OK sets the paragraphs'
    /// justification options in one undo step.
    #[test]
    fn justification_dialog_sets_the_paragraphs_options() {
        let (mut app, id) = app();
        app.run("ui.justification", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.number("wordMin"), f.number("wordDesired"), f.number("wordMax")), (Some(80.0), Some(100.0), Some(133.0)));
        assert_eq!((f.number("glyphDesired"), f.number("autoLeading"), f.text("singleWord")), (Some(100.0), Some(120.0), Some("fullJustify")));
        driver::set(&mut app, "wordMax", json!(150));
        driver::set(&mut app, "letterMax", json!(5));
        driver::set(&mut app, "glyphMin", json!(97));
        driver::set(&mut app, "autoLeading", json!(140));
        driver::set(&mut app, "singleWord", json!("alignRight"));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        let want = JustificationOptions {
            word_spacing: [80.0, 100.0, 150.0],
            letter_spacing: [0.0, 0.0, 5.0],
            glyph_scaling: [97.0, 100.0, 100.0],
            auto_leading: 140.0,
            single_word: SingleWordJustify::AlignRight,
        };
        for p in [paras(&app, id).0, paras(&app, id).1] {
            assert_eq!(p.justification, want);
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn justification_minimum_input_updates_validation_and_paragraphs() {
        use egui::accesskit::Role;
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        for lang in ["en", "de", "fr", "el"] {
            for height in [700.0, 500.0] {
                let (mut app, id) = app();
                app.session.prefs.interface_language = lang.into();
                let ctx = app.ui_ctx().clone().unwrap();
                ctx.enable_accesskit();
                let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, height));
                let undo = app.session.active().unwrap().history.undo.len();
                let mut time = 0.0;
                let mut draw = |app: &mut VectorcraftApp, events| {
                    time += 0.25;
                    crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
                };
                let control = |out: egui::FullOutput, role, name: &str| {
                    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
                    let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, node)| (*id, node)).collect();
                    let dialog = nodes.iter().find(|(_, node)| node.role() == Role::Dialog).expect("Justification modal").0;
                    let mut pending = vec![dialog];
                    let mut matches = Vec::new();
                    while let Some(id) = pending.pop() {
                        let Some(node) = by_id.get(&id) else { continue };
                        pending.extend_from_slice(node.children());
                        if node.role() == role
                            && node.label() == Some(name)
                            && let Some(bounds) = node.bounds()
                        {
                            let at = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
                            let text = node
                                .children()
                                .iter()
                                .filter_map(|id| by_id.get(id))
                                .find(|child| child.role() == Role::TextInput)
                                .and_then(|child| child.bounds());
                            let target = text.map_or(at, |text| pos2(((text.x0 + text.x1) * 0.5) as f32, ((text.y0 + text.y1) * 0.5) as f32));
                            if screen.contains(target) {
                                matches.push((at, target, node.is_disabled()));
                            }
                        }
                    }
                    // Word Spacing is the first Minimum control in the modal.
                    let (_, target, disabled) = matches
                        .into_iter()
                        .min_by(|a, b| a.0.y.total_cmp(&b.0.y))
                        .unwrap_or_else(|| panic!("{lang} 800x{height}: missing {role:?} {name:?}"));
                    (target, disabled)
                };
                let click = |draw: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> egui::FullOutput, app: &mut VectorcraftApp, at| {
                    draw(app, vec![Event::PointerMoved(at)]);
                    for pressed in [true, false] {
                        draw(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                    }
                };
                let key = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };

                draw(&mut app, vec![]);
                app.run("ui.justification", json!({})).unwrap();
                for _ in 0..8 {
                    draw(&mut app, vec![]);
                }
                for (typed, value, invalid) in [("120", 120.0, true), ("85", 85.0, false)] {
                    let (min, _) = control(draw(&mut app, vec![]), Role::SpinButton, crate::i18n::t("Minimum"));
                    click(&mut draw, &mut app, min);
                    draw(&mut app, vec![key(Key::A, Modifiers::COMMAND)]);
                    draw(&mut app, vec![Event::Text(typed.into())]);
                    draw(&mut app, vec![key(Key::Tab, Modifiers::NONE)]);
                    draw(&mut app, vec![]);
                    assert_eq!(driver::fields(&app).number("wordMin"), Some(value));
                    let (ok, disabled) = control(draw(&mut app, vec![]), Role::Button, crate::i18n::t("OK"));
                    assert_eq!(disabled, invalid);
                    click(&mut draw, &mut app, ok);
                    for _ in 0..3 {
                        draw(&mut app, vec![]);
                    }
                    assert_eq!(driver::is_open(&app), invalid);
                    if invalid {
                        assert_eq!(paras(&app, id).0.justification.word_spacing, [80.0, 100.0, 133.0]);
                    }
                }
                assert_eq!(paras(&app, id).0.justification.word_spacing, [85.0, 100.0, 133.0]);
                assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
                crate::i18n::set_current(crate::i18n::Lang::EN);
            }
        }
    }

    /// Preview shows the values on the canvas; Cancel rolls them back.
    #[test]
    fn justification_dialog_previews_and_cancel_restores() {
        let (mut app, id) = app();
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(200));
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert!(app.session.in_interaction(), "the preview runs");
        assert_eq!(paras(&app, id).0.justification.auto_leading, 200.0);
        driver::cancel(&mut app);
        assert!(!driver::is_open(&app));
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
    }

    /// A threaded story of three frames, first selected with the Type tool and Select All; a
    /// frame joined or left while the dialog is open is read at OK.
    fn threaded(frames: usize) -> (VectorcraftApp, Vec<u64>) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame.\n".repeat(6);
        let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
        let mut ids = vec![app.run("text.create", area).unwrap()["id"].as_u64().unwrap()];
        for i in 1..frames {
            let rect = json!([200 * i, 10, 150, if i + 1 == frames { 200 } else { 60 }]);
            let from = ids[i - 1];
            ids.push(app.run("text.thread.add", json!({"from": from, "rect": rect})).unwrap()["id"].as_u64().unwrap());
        }
        app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": ids[0], "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();
        (app, ids)
    }

    /// After Select All in threaded text, OK changes the frames in the edited frame's thread when OK
    /// is pressed: not a frame that left the thread while the dialog was open, and a frame that
    /// joined it.
    #[test]
    fn justification_dialog_follows_the_story_thread_at_ok() {
        let (mut app, ids) = threaded(3);
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        app.run("ui.justification", json!({})).unwrap();
        app.run("text.thread.break", json!({"id": b, "port": "out"})).unwrap();
        let d = app.run("text.thread.add", json!({"from": a, "rect": [600, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
        driver::set(&mut app, "autoLeading", json!(140));
        driver::ok(&mut app);
        for id in [a, d, b] {
            assert_eq!(paras(&app, id).0.justification.auto_leading, 140.0, "frame {id} takes the change");
        }
        assert_eq!(paras(&app, c).0.justification.auto_leading, 120.0, "the frame that left keeps its paragraphs");
    }

    /// After Select All in threaded text, a thread broken after the edited frame while the dialog is
    /// open leaves the whole story in that frame, and OK changes every paragraph it now holds.
    #[test]
    fn justification_dialog_takes_the_story_into_a_frame_that_left_its_thread() {
        let (mut app, ids) = threaded(2);
        let a = ids[0];
        app.run("ui.justification", json!({})).unwrap();
        app.run("text.thread.break", json!({"id": a, "port": "out"})).unwrap();
        driver::set(&mut app, "autoLeading", json!(140));
        driver::ok(&mut app);
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(a)).unwrap().kind else { panic!("not text") };
        assert!(t.paragraph_count() >= 6, "the story flows into the frame: {} paragraphs", t.paragraph_count());
        for i in 0..t.paragraph_count() {
            assert_eq!(t.para_at(i).justification.auto_leading, 140.0, "paragraph {i}");
        }
    }

    /// A threaded story of three frames, its second frame locked and its third hidden, a type object
    /// of its own, and the first frame selected with the Selection tool → the app, the frames and
    /// the other type object.
    fn story_selected_in_its_first_frame() -> (VectorcraftApp, [u64; 3], u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
        let story = "The quick brown fox jumps over the lazy dog.\n".repeat(12);
        let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
        let c = app.run("text.thread.add", json!({"from": b, "rect": [400, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
        let other = app.run("text.create", json!({"x": 10, "y": 250, "text": "Other", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.run("object.lock", json!({})).unwrap();
        app.run("select.set", json!({"ids": [c]})).unwrap();
        app.run("object.hide", json!({})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        (app, [a, b, c], other)
    }

    /// Every paragraph's Auto Leading in `id`.
    fn auto_leadings(app: &VectorcraftApp, id: u64) -> Vec<f64> {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (0..t.paragraph_count()).map(|i| t.para_at(i).justification.auto_leading).collect(),
            _ => panic!("not text"),
        }
    }

    /// With the Selection tool a selected frame of threaded text stands for its whole story: the
    /// dialog opens blank where a locked or hidden frame differs, previews on every frame, Cancel
    /// restores them, and OK changes every frame of the story as it was when the dialog opened, in
    /// one undo step, leaving other type and a selection made later alone.
    #[test]
    fn selection_tool_justification_reaches_every_frame_of_the_story() {
        let (mut app, frames, other) = story_selected_in_its_first_frame();
        let [a, _, c] = frames;
        for id in frames {
            assert!(!auto_leadings(&app, id).is_empty(), "frame {id} holds text");
        }
        app.run("text.setFormat", json!({"ids": [c], "autoLeading": 150})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("ui.justification", json!({})).unwrap();
        assert!(driver::fields(&app).is_mixed("autoLeading"), "the hidden frame differs");
        driver::set(&mut app, "autoLeading", json!(200));
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        for id in frames {
            assert!(auto_leadings(&app, id).iter().all(|l| *l == 200.0), "the preview shows on frame {id}");
        }
        driver::cancel(&mut app);
        assert!(auto_leadings(&app, a).iter().all(|l| *l == 120.0));
        assert!(auto_leadings(&app, c).iter().all(|l| *l == 150.0), "Cancel restores the hidden frame");

        app.run("ui.justification", json!({})).unwrap();
        // A selection made while the dialog is open does not change what it acts on.
        app.run("select.set", json!({"ids": [other]})).unwrap();
        driver::set(&mut app, "autoLeading", json!(140));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "one undo step");
        for id in frames {
            assert!(auto_leadings(&app, id).iter().all(|l| *l == 140.0), "frame {id} takes the change");
        }
        assert!(auto_leadings(&app, other).iter().all(|l| *l == 120.0), "other type keeps its paragraphs");
        app.run("edit.undo", json!({})).unwrap();
        assert!(auto_leadings(&app, c).iter().all(|l| *l == 150.0), "undo restores the hidden frame");
    }

    fn two_drawings() -> (VectorcraftApp, u64) {
        let (mut app, id) = app();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let second = app.run("text.create", json!({"x": 10, "y": 10, "text": "Other drawing"})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(id, second, "local text IDs may match between drawings");
        app.run("document.activate", json!({"index": 0})).unwrap();
        (app, id)
    }

    #[test]
    fn justification_approval_leaves_text_in_the_other_drawing_unchanged() {
        let (mut app, id) = two_drawings();
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(180));
        app.run("document.activate", json!({"index": 1})).unwrap();
        driver::ok(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
        assert!(driver::is_open(&app));
        assert_eq!(driver::fields(&app).number("autoLeading"), Some(180.0));
        app.run("document.activate", json!({"index": 0})).unwrap();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert_eq!(paras(&app, id).0.justification.auto_leading, 180.0);
    }

    #[test]
    fn justification_preview_leaves_text_in_the_other_drawing_unchanged() {
        let (mut app, id) = two_drawings();
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(180));
        app.run("document.activate", json!({"index": 1})).unwrap();
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        driver::pump(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 180.0);
        driver::cancel(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
    }

    #[test]
    fn cancelling_justification_keeps_the_other_drawings_new_interaction() {
        let (mut app, id) = two_drawings();
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(180));
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 180.0);
        app.run("document.activate", json!({"index": 1})).unwrap();
        app.begin_interaction("New text edit").unwrap();
        app.session.preview("text.setFormat", &json!({"ids": [id], "autoLeading": 190})).unwrap();
        driver::cancel(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 190.0);
        assert!(app.session.in_interaction());
    }

    #[test]
    fn justification_does_not_preview_or_apply_after_revert() {
        let (mut app, id) = app();
        let dir = vectorcraft_testkit::TempDir::new("justification-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("text.setFormat", json!({"ids": [id], "autoLeading": 145})).unwrap();
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(180));
        driver::set(&mut app, "preview", json!(true));
        driver::pump(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 180.0);

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        driver::pump(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 120.0);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Refused(_))));

        driver::cancel(&mut app);
        app.run("ui.justification", json!({})).unwrap();
        driver::set(&mut app, "autoLeading", json!(180));
        driver::ok(&mut app);
        assert_eq!(paras(&app, id).0.justification.auto_leading, 180.0);
    }
}
