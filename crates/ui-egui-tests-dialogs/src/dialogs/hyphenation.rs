use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::hyphenation::*;

mod tests {
    use super::super::warichu::driver;
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{HyphenationOptions, NodeId, NodeKind, ParaStyle};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    /// A selected area type object with two paragraphs.
    fn app() -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 10, "text": "One\nTwo", "area": {"width": 200, "height": 100}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        (app, id)
    }

    fn paras(app: &VectorcraftApp, id: u64) -> (ParaStyle, ParaStyle) {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (t.para_at(0).clone(), t.para_at(1).clone()),
            _ => panic!("not text"),
        }
    }

    /// Actual focused Hyphenation edits keep the hosted draft and apply to both selected paragraphs.
    #[test]
    fn hyphenation_keeps_focused_edits_until_cancel_or_ok() {
        use craft::automation::{ControlRequest, Reply};
        use egui::accesskit::{Node, Role, TreeUpdate};
        use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        fn control(tree: &TreeUpdate, source: &str, role: Role, scope: Option<Rect>) -> Rect {
            fn plain(s: &str) -> &str {
                s.trim_end().trim_end_matches([':', '：']).trim_end()
            }
            fn bounds(node: &Node) -> Option<Rect> {
                let b = node.bounds()?;
                Some(Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
            }
            let expected = crate::i18n::t(source);
            tree.nodes
                .iter()
                .map(|(_, n)| n)
                .filter(|n| n.role() == role && n.label().is_some_and(|label| plain(label) == plain(expected)))
                .filter_map(bounds)
                .find(|rect| scope.is_none_or(|scope| scope.contains(rect.center())))
                .unwrap_or_else(|| panic!("missing {role:?} {expected:?} in {scope:?}"))
        }

        fn draft(app: &VectorcraftApp, ctx: &egui::Context) -> Value {
            let ui = crate::control::inspect(app, ctx);
            ui["dialogs"].as_array().unwrap().iter().find(|dialog| dialog["key"] == KIND).expect("open Hyphenation dialog")["fields"].clone()
        }

        // The Japanese pass measures the controls once and clicks them frames later.
        crate::testing::wait_for_cjk_fonts();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let mut failures = Vec::new();
        for lang in ["en", "de", "fr", "ja"] {
            for answer in ["Cancel", "OK", "ui.dialog.confirm"] {
                let (mut app, id) = app();
                app.session.prefs.interface_language = lang.into();
                app.run("text.setFormat", json!({"ids": [id], "afterFirst": 2, "start": 5, "end": 5})).unwrap();
                let ctx = app.ui_ctx().clone().unwrap();
                let mut time = 0.0;
                let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                    time += 0.1;
                    let raw = RawInput { events, time: Some(time), screen_rect: Some(screen), focused: true, ..Default::default() };
                    crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.unwrap()
                };
                let settle = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate| {
                    for _ in 0..5 {
                        frame(app, vec![]);
                    }
                    frame(app, vec![])
                };
                let click = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate, pos| {
                    frame(app, vec![Event::PointerMoved(pos)]);
                    for pressed in [true, false] {
                        frame(app, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                    }
                    frame(app, vec![]);
                };
                let press = |app: &mut VectorcraftApp, frame: &mut dyn FnMut(&mut VectorcraftApp, Vec<Event>) -> TreeUpdate, key, modifiers| {
                    for pressed in [true, false] {
                        frame(
                            app,
                            vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }],
                        );
                    }
                };
                let original = paras(&app, id);
                let undo = app.session.active().unwrap().history.undo.len();
                settle(&mut app, &mut frame);
                let apply = answer != "Cancel";
                app.run("ui.hyphenation", json!({})).unwrap();
                let tree = settle(&mut app, &mut frame);
                let modal = control(&tree, "Hyphenation", Role::Dialog, None);
                let count = control(&tree, "Words Longer Than:", Role::SpinButton, Some(modal));
                let enabled = control(&tree, "Hyphenation", Role::CheckBox, Some(modal));
                let capitalized = control(&tree, "Hyphenate Capitalized Words", Role::CheckBox, Some(modal));
                let footer = control(&tree, if apply { "OK" } else { "Cancel" }, Role::Button, Some(modal));
                assert!(screen.expand(0.5).contains_rect(modal));
                for bounds in [count, enabled, capitalized, footer] {
                    assert!(bounds.is_positive() && modal.expand(0.5).contains_rect(bounds), "{lang}: {bounds:?} outside {modal:?}");
                }
                let before = driver::fields(&app);
                assert_eq!(before.number("wordsLongerThan"), Some(5.0));
                assert_eq!(before.bool("hyphenate"), Some(false));
                assert!(before.is_mixed("afterFirst"));
                assert_eq!(before.bool("hyphenateCapitalized"), Some(true));
                // The counts take input once Hyphenation is on.
                click(&mut app, &mut frame, enabled.center());
                settle(&mut app, &mut frame);
                let checked = draft(&app, &ctx)["hyphenate"].as_bool();
                click(&mut app, &mut frame, count.center());
                press(&mut app, &mut frame, Key::A, Modifiers::COMMAND);
                frame(&mut app, vec![Event::ModifiersChanged(Modifiers::NONE), Event::Text("8".into())]);
                press(&mut app, &mut frame, Key::Tab, Modifiers::NONE);
                settle(&mut app, &mut frame);
                let inspected = draft(&app, &ctx);
                let kept = (inspected["wordsLongerThan"].as_f64(), inspected["hyphenate"].as_bool());
                eprintln!("{lang}, {answer}: {modal:?}; ui.inspect after checkbox {checked:?}, after typing {kept:?}");
                if checked != Some(true) || kept != (Some(8.0), Some(true)) || !driver::fields(&app).is_mixed("afterFirst") {
                    failures.push(format!("{lang} {answer}: {checked:?}, {kept:?}"));
                }
                // Clicking another option after typing keeps the typed count.
                click(&mut app, &mut frame, capitalized.center());
                settle(&mut app, &mut frame);
                let inspected = draft(&app, &ctx);
                let other = (inspected["wordsLongerThan"].as_f64(), inspected["hyphenateCapitalized"].as_bool());
                eprintln!("{lang}, {answer}: ui.inspect after the second checkbox {other:?}");
                if other != (Some(8.0), Some(false)) {
                    failures.push(format!("{lang} {answer}: after the second checkbox {other:?}"));
                }
                assert_eq!(paras(&app, id), original, "{lang}: only the draft changes while open");
                if answer == "ui.dialog.confirm" {
                    let (request, sent) = ControlRequest::new(answer, json!({}));
                    let reply = crate::control::handle(&mut app, &ctx, &request);
                    assert!(matches!(reply, Reply::AfterHeldOk { .. }), "the confirm waits for the app's answer to the held OK");
                    let reply = crate::testing::settled_reply(&mut app, &ctx, request, &sent, reply);
                    assert_eq!(reply["ok"], true, "{reply}");
                } else {
                    click(&mut app, &mut frame, footer.center());
                }
                settle(&mut app, &mut frame);
                assert!(!driver::is_open(&app), "{lang}: footer closed the dialog");
                let actual = paras(&app, id);
                let undo_delta = app.session.active().unwrap().history.undo.len() - undo;
                eprintln!(
                    "{lang}, {answer}: committed counts {}/{}, hyphenation {}/{}, after first {}/{}, undo {undo_delta}",
                    actual.0.hyphenation.words_longer_than,
                    actual.1.hyphenation.words_longer_than,
                    actual.0.hyphenate,
                    actual.1.hyphenate,
                    actual.0.hyphenation.after_first,
                    actual.1.hyphenation.after_first
                );
                if apply {
                    let mut expected = original.clone();
                    for p in [&mut expected.0, &mut expected.1] {
                        p.hyphenation.words_longer_than = 8;
                        p.hyphenate = true;
                        p.hyphenation.capitalized = false;
                    }
                    if actual != expected || undo_delta != 1 {
                        failures.push(format!(
                            "{lang} {answer}: left {:?} and {:?}, undo delta {undo_delta}",
                            actual.0.hyphenation, actual.1.hyphenation
                        ));
                    }
                } else {
                    assert_eq!(actual, original, "{lang}: Cancel discards both edits");
                    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
                }
            }
            crate::i18n::set_current(crate::i18n::Lang::EN);
        }
        assert!(failures.is_empty(), "Hyphenation lost physical edits: {failures:?}");
    }

    /// `ui.hyphenation` opens the dialog on the selected type; OK sets the paragraphs' hyphenation
    /// options in one undo step.
    #[test]
    fn hyphenation_dialog_sets_the_paragraphs_options() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"ids": [id], "composer": "singleLine"})).unwrap();
        app.run("ui.hyphenation", json!({})).unwrap();
        let f = driver::fields(&app);
        assert_eq!((f.bool("hyphenate"), f.number("wordsLongerThan"), f.number("hyphenLimit")), (Some(false), Some(5.0), Some(0.0)));
        assert_eq!(f.bool("hyphenateCapitalized"), Some(true));
        driver::set(&mut app, "hyphenate", json!(true));
        driver::set(&mut app, "wordsLongerThan", json!(8));
        driver::set(&mut app, "hyphenLimit", json!(2));
        // A length row holds points (1 in), whatever unit its field shows.
        driver::set(&mut app, "hyphenationZone", json!(72));
        driver::set(&mut app, "hyphenateCapitalized", json!(false));
        let undo = app.session.active().unwrap().history.undo.len();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        let want = HyphenationOptions { words_longer_than: 8, hyphen_limit: 2, zone: 72.0, capitalized: false, ..HyphenationOptions::default() };
        for p in [paras(&app, id).0, paras(&app, id).1] {
            assert!(p.hyphenate);
            assert_eq!(p.hyphenation, want);
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    /// OK sends only the values that changed: paragraphs whose other options differ keep them, and
    /// OK with nothing edited adds no undo step.
    #[test]
    fn hyphenation_dialog_leaves_unchanged_values_alone() {
        let (mut app, id) = app();
        app.run("text.setFormat", json!({"ids": [id], "afterFirst": 2, "start": 5, "end": 5})).unwrap();
        app.run("ui.hyphenation", json!({})).unwrap();
        assert!(driver::fields(&app).is_mixed("afterFirst"));
        driver::set(&mut app, "hyphenate", json!(true));
        driver::set(&mut app, "beforeLast", json!(4));
        driver::ok(&mut app);
        let (first, second) = paras(&app, id);
        assert_eq!((first.hyphenation.after_first, first.hyphenation.before_last), (3, 4));
        assert_eq!((second.hyphenation.after_first, second.hyphenation.before_last), (2, 4));
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::ok(&mut app);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        // With no type selected the dialog does not open.
        app.run("select.set", json!({"ids": []})).unwrap();
        assert!(app.run("ui.hyphenation", json!({})).is_err());
        assert!(!driver::is_open(&app));
    }

    /// The options below the checkbox take input only while Hyphenation is on, on screen and through
    /// automation, including while the paragraphs in scope disagree on Hyphenation.
    #[test]
    fn hyphenation_options_take_input_only_with_hyphenation_on() {
        let options = [
            ("Words Longer Than", "wordsLongerThan", json!(8)),
            ("After First", "afterFirst", json!(2)),
            ("Before Last", "beforeLast", json!(4)),
            ("Hyphen Limit", "hyphenLimit", json!(2)),
            ("Hyphenation Zone", "hyphenationZone", json!(12)),
            ("Hyphenate Capitalized Words", "hyphenateCapitalized", json!(false)),
        ];
        for mixed in [false, true] {
            let (mut app, id) = app();
            app.run("text.setFormat", json!({"ids": [id], "composer": "singleLine"})).unwrap();
            if mixed {
                app.run("text.setFormat", json!({"ids": [id], "hyphenate": true, "start": 5, "end": 5})).unwrap();
            }
            let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
            panel.app().run("ui.hyphenation", json!({})).unwrap();
            panel.frame();
            assert_eq!(driver::fields(&panel.app()).is_mixed("hyphenate"), mixed);
            for (label, key, value) in &options {
                assert!(!panel.enabled(label), "mixed {mixed}: {label} takes input with Hyphenation off");
                assert!(driver::try_set(&mut panel.app(), key, value.clone()).is_err(), "mixed {mixed}: automation set {key}");
            }
            driver::set(&mut panel.app(), "hyphenate", json!(true));
            panel.frame();
            for (label, key, value) in &options {
                assert!(panel.enabled(label), "mixed {mixed}: {label} is disabled with Hyphenation on");
                driver::try_set(&mut panel.app(), key, value.clone()).unwrap_or_else(|e| panic!("mixed {mixed}: {key} refused: {e}"));
            }
            driver::ok(&mut panel.app());
            let want = HyphenationOptions { words_longer_than: 8, after_first: 2, before_last: 4, hyphen_limit: 2, zone: 12.0, capitalized: false };
            let (first, second) = paras(&panel.app(), id);
            for p in [first, second] {
                assert!(p.hyphenate && p.hyphenation == want, "mixed {mixed}: {p:?}");
            }
        }
    }

    /// Hyphenation Zone applies only to a single-line composer: it is disabled while every paragraph
    /// in scope uses another composer, and takes input when any of them uses a single-line one. The
    /// other options stay available either way.
    #[test]
    fn hyphenation_zone_takes_input_only_with_a_single_line_composer() {
        let cases = [
            (["everyLine", "everyLine"], false),
            (["standardEveryLine", "everyLine"], false),
            (["singleLine", "singleLine"], true),
            (["standardSingleLine", "standardSingleLine"], true),
            (["everyLine", "standardSingleLine"], true),
        ];
        for (composers, zone) in cases {
            let (mut app, id) = app();
            app.run("text.setFormat", json!({"ids": [id], "hyphenate": true})).unwrap();
            for (at, composer) in [0, 5].into_iter().zip(composers) {
                app.run("text.setFormat", json!({"ids": [id], "composer": composer, "start": at, "end": at})).unwrap();
            }
            let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
            panel.app().run("ui.hyphenation", json!({})).unwrap();
            panel.frame();
            assert_eq!(panel.enabled("Hyphenation Zone"), zone, "{composers:?}: Hyphenation Zone on screen");
            assert!(panel.enabled("Words Longer Than"), "{composers:?}");
            let set = driver::try_set(&mut panel.app(), "hyphenationZone", json!(36));
            assert_eq!(set.is_ok(), zone, "{composers:?}: automation set the zone: {set:?}");
            driver::set(&mut panel.app(), "wordsLongerThan", json!(7));
            driver::ok(&mut panel.app());
            let want = if zone { 36.0 } else { 0.0 };
            let (first, second) = paras(&panel.app(), id);
            for p in [first, second] {
                assert_eq!((p.hyphenation.zone, p.hyphenation.words_longer_than), (want, 7), "{composers:?}");
            }
        }
    }

    #[test]
    fn hyphenation_confirm_keeps_the_opening_selection() {
        let (mut app, first) = app();
        let second = app.run("text.create", json!({"x": 10, "y": 150, "text": "Other text"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));
        app.run("select.set", json!({"ids": [second]})).unwrap();
        driver::ok(&mut app);
        assert_eq!((paras(&app, first).0.hyphenate, paras(&app, second).0.hyphenate), (true, false));
    }

    #[test]
    fn hyphenation_confirm_keeps_the_opening_caret_paragraph() {
        let (mut app, id) = app();
        app.session.select_tool("type", Default::default()).unwrap();
        let caret = |at| json!({"editing": id, "anchor": at, "caret": at});
        app.session.set_tool_option("textSelection", &caret(0));
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));
        app.session.set_tool_option("textSelection", &caret(5));
        driver::ok(&mut app);
        let (first, second) = paras(&app, id);
        assert_eq!((first.hyphenate, second.hyphenate), (true, false));
    }

    #[test]
    fn hyphenation_confirms_the_caret_paragraph_after_typing() {
        let (mut app, id) = app();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let view = Default::default();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 7, "caret": 7}));
        app.session.tool_text("\nThree", view).unwrap();
        let text = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind;
        assert!(matches!(text, NodeKind::Text(t) if t.plain_text() == "One\nTwo\nThree"));

        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));
        driver::ok(&mut app);
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        assert_eq!(t.plain_text(), "One\nTwo\nThree");
        assert_eq!([t.para_at(0).hyphenate, t.para_at(1).hyphenate, t.para_at(2).hyphenate], [false, false, true]);
    }

    #[test]
    fn hyphenation_confirm_leaves_the_other_drawing_unchanged() {
        let (mut app, id) = app();
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let second = app.run("text.create", json!({"x": 10, "y": 10, "text": "Other drawing"})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(id, second, "local text IDs may match between drawings");
        app.run("select.set", json!({"ids": [second]})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));
        app.run("document.activate", json!({"index": 1})).unwrap();
        driver::ok(&mut app);
        assert!(!paras(&app, second).0.hyphenate);
        assert!(driver::is_open(&app));
        assert_eq!(driver::fields(&app).bool("hyphenate"), Some(true));

        app.run("document.activate", json!({"index": 0})).unwrap();
        driver::ok(&mut app);
        assert!(!driver::is_open(&app));
        assert!(paras(&app, id).0.hyphenate);
    }

    #[test]
    fn hyphenation_approval_refuses_to_change_restored_text() {
        let (mut app, id) = app();
        let dir = vectorcraft_testkit::TempDir::new("hyphenation-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let before = paras(&app, id);
        app.run("text.setFormat", json!({"ids": [id], "afterFirst": 2})).unwrap();
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let dialog = craft::ui::dialog::dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert_eq!(paras(&app, id), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("document was reverted")
        ));

        driver::cancel(&mut app);
        app.run("ui.hyphenation", json!({})).unwrap();
        driver::set(&mut app, "hyphenate", json!(true));
        driver::ok(&mut app);
        assert!(paras(&app, id).0.hyphenate);
    }
}
