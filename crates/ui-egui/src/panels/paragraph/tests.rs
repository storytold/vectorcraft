use super::*;
use vectorcraft_doc::Kinsoku;
use vectorcraft_doc::Mojikumi;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

/// The alignments the panel shows selected: none while the paragraphs differ or no type is selected.
fn selected(app: &VectorcraftApp) -> Vec<Justify> {
    let row = values(app).align.and_then(|a| TEXT_ALIGNS.iter().position(|&t| t == a)).and_then(|i| ALIGNMENTS.get(i));
    row.map(|r| r.0).into_iter().collect()
}

/// Whether `states` holds `r` with the enabled and checked flags `state(enabled, checked)` makes. The row's name is
/// checked in `tests_menu_names`.
fn has_state(states: &CommandStates, r: &CommandRef, enabled: bool, checked: Option<bool>) -> bool {
    let want = state(enabled, checked);
    states.get(r).is_some_and(|s| s.is_enabled() == want.is_enabled() && s.is_checked() == want.is_checked())
}

fn editing_text(text: &str) -> (VectorcraftApp, Value) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": text})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(super::super::character::text_editing(&app).is_some());
    (app, id)
}

/// The text frame `id`.
fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// `text` threaded from a frame `height` tall into a second one that holds the rest, both 150 wide.
fn two_frames(text: &str, height: u32) -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": height}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 280]})).unwrap()["id"].as_u64().unwrap();
    (app, a, b)
}

/// Edits bytes `start..end` of the text in frame `id` with the Type tool.
fn edit_range(app: &mut VectorcraftApp, id: u64, start: usize, end: usize) {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": start, "caret": end}));
}

/// The gesture of the scrubs below.
fn scrub() -> craft::behavior::GestureId {
    craft::behavior::GestureId::new(1)
}

/// A scrub of a Paragraph field over a Type tool range that reaches the end of a frame that threads on sets each of
/// its values on every paragraph the range touches, though the value before it moved some or all of them on to the
/// next frame, and the field shows those paragraphs' value.
#[test]
fn a_scrub_over_a_threaded_frames_end_sets_each_value_on_every_paragraph_of_the_range() {
    let space = ParagraphChange::SpaceBefore;
    // The range's first paragraph, with the paragraphs the first value moves on: two of three, or the only one.
    for first in [1, 2] {
        let (mut app, a, b) = two_frames("a\nb\nc\nd", 60);
        edit_range(&mut app, a, first * 2, 5);
        let spaces = |app: &VectorcraftApp| -> Vec<(char, f64)> {
            let mut spaces = Vec::new();
            for text in [frame(app, a), frame(app, b)] {
                for (i, line) in text.plain_text().split('\n').enumerate() {
                    spaces.extend(line.chars().map(|c| (c, text.para_at(i).space_before)));
                }
            }
            spaces
        };
        let target = paragraph_target(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        apply_paragraph_event(&mut app, &EditEvent::begin(scrub(), Mixed::Same(space(0.0)), "Paragraph".into(), None));
        for value in [60.0, 70.0, 80.0] {
            apply_paragraph_event(&mut app, &EditEvent::update(scrub(), space(value)));
            assert!(frame(&app, a).plain_text().len() <= first * 2, "the paragraphs move on to the next frame");
            let set = |i: usize| if (first..=2).contains(&i) { f64::from(value) } else { 0.0 };
            assert_eq!(spaces(&app), [('a', set(0)), ('b', set(1)), ('c', set(2)), ('d', set(3))], "{value} pt from paragraph {first}");
            assert_eq!(shared_para_field(&app, |p| p.space_before), Some(f64::from(value)), "the field shows the paragraphs' value");
            assert_eq!(paragraph_target(&app), target, "the field keeps its edit target");
        }
        apply_paragraph_event(&mut app, &EditEvent::commit(scrub(), Mixed::Same(space(0.0)), space(80.0)));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the scrub is one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(spaces(&app), [('a', 0.0), ('b', 0.0), ('c', 0.0), ('d', 0.0)], "one undo takes the scrub back");
    }
}

/// A size preview moves the paragraph with hyphenation on into the next frame.
fn hyphenate_size_preview() -> (VectorcraftApp, u64, u64) {
    use super::super::character::range_style;

    let (mut app, a, b) = two_frames("A\u{2028}A\nB\nC", 60);
    let caret = frame(&app, a).plain_text().find('B').unwrap();
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "hyphenate": false})).unwrap();
    app.run("text.setFormat", json!({"id": a, "start": caret, "end": caret, "hyphenate": true})).unwrap();
    edit_range(&mut app, a, caret, caret);
    let size = |app: &mut VectorcraftApp, size: &f64| range_style(app, json!({"size": size}));
    apply_text_event(&mut app, &EditEvent::begin(scrub(), Mixed::Same(12.0), "Character".into(), None), size);
    apply_text_event(&mut app, &EditEvent::update(scrub(), 36.0), size);

    let first = frame(&app, a);
    let plain = first.plain_text();
    assert!(plain.starts_with('A') && !plain.contains('\n'), "the first frame ends within the first paragraph");
    assert!(!first.para_at(0).hyphenate);
    assert_eq!(shared_hyphenate(&app), Some(true), "the preview reads the paragraph that moves to the next frame");
    (app, a, b)
}

/// When a size scrub moves the caret's paragraph into the next frame, Hyphenate reads and changes the
/// paragraph at the clamped caret in the original frame.
#[test]
fn hyphenate_toggles_the_paragraph_at_the_caret_after_keeping_a_size_scrub() {
    let (mut app, a, b) = hyphenate_size_preview();
    assert_eq!(app.run("type.hyphenate", json!({})).unwrap(), json!(true));
    assert!(!app.session.in_interaction());
    assert!(frame(&app, a).para_at(0).hyphenate);
    let next = frame(&app, b);
    let moved = next.plain_text().find('B').unwrap();
    assert!(next.para_at(next.paragraphs_in(moved, moved).start).hyphenate);
}

/// Both Hyphenate checkboxes turn on hyphenation at the caret after keeping the size preview.
#[test]
fn hyphenate_checkboxes_toggle_the_paragraph_at_the_caret_after_keeping_a_size_scrub() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for draw in [show, crate::panels::properties::type_sections] {
        let (app, a, _) = hyphenate_size_preview();
        let mut panel = Panel::new(app, draw);
        assert!(panel.app().session.in_interaction());
        panel.click_role("Hyphenate", Role::CHECK_BOX);
        let app = panel.app();
        assert!(!app.session.in_interaction());
        assert!(frame(&app, a).para_at(0).hyphenate);
    }
}

/// A Space Before scrub at a frame-ending newline includes the next frame's first paragraph in the panel readout.
#[test]
fn a_scrub_at_a_threaded_frames_final_newline_shows_mixed_space_after() {
    let space = ParagraphChange::SpaceBefore;
    let (mut app, a, b) = two_frames("A\nB\nC", 35);
    app.run("text.setFormat", json!({"ids": [b], "start": 0, "end": 0, "spaceAfter": 8})).unwrap();
    assert_eq!(frame(&app, a).plain_text(), "A\nB\n");
    assert_eq!(frame(&app, b).plain_text(), "C");
    edit_range(&mut app, a, 0, 4);
    assert_eq!(shared_para_field(&app, |p| p.space_after), None);

    apply_paragraph_event(&mut app, &EditEvent::begin(scrub(), Mixed::Same(space(0.0)), "Paragraph".into(), None));
    apply_paragraph_event(&mut app, &EditEvent::update(scrub(), space(1.0)));
    assert_eq!(shared_para_field(&app, |p| p.space_after), None);

    apply_paragraph_event(&mut app, &EditEvent::commit(scrub(), Mixed::Same(space(0.0)), space(1.0)));
    let next = frame(&app, b);
    assert_eq!(next.plain_text(), "C");
    assert_eq!(next.para_at(0).space_before, 1.0);
}

/// A Space Before scrub at a caret stays on the caret's paragraph when its value moves that paragraph into the frame
/// before, where another paragraph takes its place: the panel shows the first paragraph's spacing, alignment and
/// direction.
#[test]
fn a_space_before_scrub_follows_its_paragraph_into_the_previous_frame() {
    let space = ParagraphChange::SpaceBefore;
    let (mut app, a, b) = two_frames("A\nB\nC", 35);
    assert_eq!(frame(&app, a).plain_text(), "A\nB\n");
    app.run("text.setStyle", json!({"id": b, "justify": "right"})).unwrap();
    app.run("text.setStyle", json!({"id": a, "start": 2, "end": 2, "justify": "center"})).unwrap();
    app.run("text.setFormat", json!({"id": a, "start": 2, "end": 2, "direction": "rightToLeft", "spaceBefore": 40})).unwrap();
    assert_eq!((frame(&app, a).plain_text().as_str(), frame(&app, b).plain_text().as_str()), ("A\n", "B\nC"));
    edit_range(&mut app, b, 0, 0);
    apply_paragraph_event(&mut app, &EditEvent::begin(scrub(), Mixed::Same(space(40.0)), "Paragraph".into(), None));
    for value in [4.0, 2.0, 0.0] {
        apply_paragraph_event(&mut app, &EditEvent::update(scrub(), space(value)));
        let first = frame(&app, a);
        assert_eq!(first.plain_text(), "A\nB\n", "the paragraph moves into the first frame");
        assert_eq!([first.para_at(0).space_before, first.para_at(1).space_before], [0.0, f64::from(value)]);
        assert_eq!(frame(&app, b).para_at(0).space_before, 0.0, "the paragraph that takes its place keeps its spacing");
        assert_eq!(shared_para_field(&app, |p| p.space_before), Some(f64::from(value)), "the field shows the value just set");
        assert_eq!(selected(&app), [Justify::Center]);
        assert_eq!(values(&app).direction, Some(ParagraphDirection::RightToLeft));
    }
    apply_paragraph_event(&mut app, &EditEvent::commit(scrub(), Mixed::Same(space(40.0)), space(0.0)));
    assert_eq!(frame(&app, a).para_at(1).space_before, 0.0);
}

/// A scrub that splits a paragraph between two frames leaves the direction the panel shows for it: Auto takes it from
/// the whole paragraph the scrub began with, not from the part a frame holds.
#[test]
fn a_scrub_that_splits_a_paragraph_keeps_the_direction_it_shows() {
    let indent = ParagraphChange::StartIndent;
    // Digits have no direction of their own, so the paragraph takes it from the Hebrew word at its end.
    let (mut app, a, _) = two_frames(&format!("{}שלום\nlast", "12 ".repeat(12)), 45);
    let len = frame(&app, a).plain_text().find('\n').unwrap_or_else(|| panic!("the first frame holds the paragraph"));
    edit_range(&mut app, a, 0, len);
    assert_eq!(values(&app).direction, Some(ParagraphDirection::RightToLeft));
    apply_paragraph_event(&mut app, &EditEvent::begin(scrub(), Mixed::Same(indent(0.0)), "Paragraph".into(), None));
    apply_paragraph_event(&mut app, &EditEvent::update(scrub(), indent(120.0)));
    assert!(!frame(&app, a).plain_text().contains('ש'), "the Hebrew word moves on to the next frame");
    assert_eq!(values(&app).direction, Some(ParagraphDirection::RightToLeft));
}

/// The minimum-width Paragraph dock keeps translated alignment and spacing controls usable.
#[test]
fn compact_paragraph_dock_keeps_localized_alignment_and_spacing_usable() {
    use craft::behavior::dock::{DockEdge, Node, Workspace};
    use egui::accesskit::Role;
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};
    use std::sync::Arc;

    let width = crate::panel_docking::PANEL_MIN_WIDTH;
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0));
    let mut untranslated = Vec::new();
    for lang in ["en", "de", "fr", "pt-br"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.interface_language = lang.into();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id =
            app.run("text.create", json!({"x": 20, "y": 50, "text": "First\nSecond", "area": {"width": 180, "height": 100}})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("window.panel", json!({"panel": "paragraph"})).unwrap();
        app.run("window.panel.dock", json!({"panel": "paragraph", "column": true})).unwrap();
        app.run("window.panel.activate", json!({"panel": "paragraph"})).unwrap();

        let ws = &app.ui.dock_workspace;
        let mut layout = ws.layout().clone();
        let path = layout.dock_path(DockEdge::End).unwrap();
        let mut node = layout.root.as_mut().unwrap();
        for second_child in path {
            let Node::Split { first, second, .. } = node else { panic!("end dock path") };
            node = if second_child { second } else { first };
        }
        let Node::Dock { columns, .. } = node else { panic!("end dock") };
        let column = columns.iter_mut().find(|column| column.groups.iter().any(|group| group.panels.iter().any(|p| p == "paragraph"))).unwrap();
        assert!(!column.iconic);
        column.width = Some(width);
        let next = Workspace::from_parts(layout, ws.hidden().to_vec(), ws.floated().to_vec());
        Arc::make_mut(&mut app.ui.dock_workspace).replace(next);

        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, mut events: Vec<Event>, modifiers| {
            time += 0.05;
            events.insert(0, Event::ModifiersChanged(modifiers));
            let input = egui::RawInput { time: Some(time), events, screen_rect: Some(screen), ..Default::default() };
            crate::testing::app_frame(app, &ctx, input).platform_output.accesskit_update.map_or_else(Vec::new, |update| update.nodes)
        };
        for _ in 0..7 {
            frame(&mut app, Vec::new(), Modifiers::NONE);
        }
        let nodes = frame(&mut app, Vec::new(), Modifiers::NONE);
        let rect =
            |node: &egui::accesskit::Node| node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        let title = crate::i18n::t("Paragraph");
        let (_, body_node) = nodes.iter().find(|(_, node)| node.role() == Role::TabPanel && node.label() == Some(title)).unwrap();
        let body = rect(body_node).unwrap();
        assert!((body.width() - width).abs() < 1.0, "{lang}: {body:?}");

        let mut descendants = Vec::new();
        let mut todo = body_node.children().to_vec();
        while let Some(id) = todo.pop() {
            let Some((_, node)) = nodes.iter().find(|(key, _)| *key == id) else { continue };
            todo.extend(node.children());
            if let (Some(label), Some(bounds)) = (node.label(), rect(node)) {
                descendants.push((label, node.role(), bounds));
            }
        }
        let mut control = |names: [&str; 2], role: Option<Role>| {
            let (label, _, bounds) = descendants
                .iter()
                .find(|(label, kind, _)| {
                    role.is_none_or(|expected| *kind == expected) && names.iter().any(|name| *label == *name || *label == crate::i18n::t(name))
                })
                .unwrap_or_else(|| panic!("{lang}: no {names:?} with role {role:?}"));
            assert!(bounds.is_positive() && body.expand(0.5).contains_rect(*bounds), "{lang}: {label} {bounds:?} outside {body:?}");
            let expected = crate::i18n::t(names[1]);
            if expected != names[1] && *label != expected {
                untranslated.push(format!("{lang}: {label:?}, expected {expected:?}"));
            }
            bounds.center()
        };
        for names in [
            ["Left align text", "Align left"],
            ["Right align text", "Align right"],
            ["Justify last left", "Justify with last line aligned left"],
            ["Justify last centered", "Justify with last line aligned center"],
            ["Justify last right", "Justify with last line aligned right"],
            ["Justify all", "Justify all lines"],
        ] {
            control(names, None);
        }
        let center = control(["Center text", "Align center"], None);
        let before = control(["Add space before paragraph", "Space Before Paragraph"], Some(Role::SpinButton));
        let after = control(["Add space after paragraph", "Space After Paragraph"], Some(Role::SpinButton));
        let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let key = |key, modifiers, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        frame(&mut app, vec![Event::PointerMoved(center), button(center, true)], Modifiers::NONE);
        frame(&mut app, vec![button(center, false)], Modifiers::NONE);
        frame(&mut app, Vec::new(), Modifiers::NONE);
        assert_eq!(selected(&app), [Justify::Center], "{lang}: pointer changed alignment");
        for (at, input) in [(before, "12"), (after, "18")] {
            frame(&mut app, vec![Event::PointerMoved(at), button(at, true)], Modifiers::NONE);
            frame(&mut app, vec![button(at, false)], Modifiers::NONE);
            frame(&mut app, vec![key(Key::A, Modifiers::COMMAND, true)], Modifiers::COMMAND);
            frame(&mut app, vec![key(Key::A, Modifiers::COMMAND, false), Event::Text(input.to_owned())], Modifiers::NONE);
            frame(&mut app, vec![key(Key::Enter, Modifiers::NONE, true)], Modifiers::NONE);
            frame(&mut app, vec![key(Key::Enter, Modifiers::NONE, false)], Modifiers::NONE);
        }
        assert_eq!(shared_para_field(&app, |p| p.space_before), Some(12.0), "{lang}: keyboard updated before");
        assert_eq!(shared_para_field(&app, |p| p.space_after), Some(18.0), "{lang}: keyboard updated after");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }
    assert!(untranslated.is_empty(), "lost Paragraph translations: {untranslated:?}");
}

fn select_range(app: &mut VectorcraftApp, start: usize, end: usize) {
    app.session.set_tool_option("select", &json!({"start": start, "end": end}));
}

#[test]
fn canceling_paragraph_dropdown_choices_preserves_text_and_undo_history() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    enum Setting {
        Kashida,
        Mojikumi,
        Kinsoku,
    }

    for (label, setting) in [("Insert Kashidas", Setting::Kashida), ("Mojikumi Set", Setting::Mojikumi), ("Kinsoku Set", Setting::Kinsoku)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "One\nTwo"})).unwrap()["id"].clone();
        app.run("text.setFormat", json!({"id": id, "kashida": "none", "mojikumi": "none", "kinsoku": "none"})).unwrap();
        app.session.prefs.show_indic_options = true;
        app.session.prefs.show_east_asian_options = true;
        app.ui.paragraph_hide_options = false;
        let original = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.click_role(label, Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original, "highlighting {label} does not apply formatting");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        {
            let app = panel.app();
            let state = app.session.active().unwrap();
            assert_eq!(state.doc, original, "canceling {label} keeps the text");
            assert_eq!(state.revision, revision);
            assert_eq!(state.history.undo.len(), undo);
        }
        panel.click_role(label, Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        {
            let app = panel.app();
            match setting {
                Setting::Kashida => assert_eq!(shared_para(&app, |para| para.kashida), Some(Kashida::Short)),
                Setting::Mojikumi => assert_eq!(shared_para(&app, |para| para.mojikumi), Some(Mojikumi::YakumonoHankaku)),
                Setting::Kinsoku => assert_eq!(shared_para(&app, |para| para.kinsoku), Some(Kinsoku::Hard)),
            }
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "accepting {label} is one formatting edit");
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, original, "one Undo restores the original paragraph after {label}");
    }
}

#[test]
fn paragraph_mixed_direction_buttons_show_neither() {
    let (mut app, id) = editing_text("A\nB");
    app.session.prefs.show_indic_options = true;
    app.run("text.setFormat", json!({"id": id, "direction": "leftToRight"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 2, "end": 3, "direction": "rightToLeft"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    let para = text_style(&app).unwrap().1;
    assert_eq!(selected_paragraph_direction(&app, &para), None);
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("text.setFormat", json!({"id": id, "direction": "leftToRight"})).unwrap();
    assert_eq!(selected_paragraph_direction(&app, &para), Some(false));
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("text.setFormat", json!({"id": id, "direction": "rightToLeft"})).unwrap();
    assert_eq!(selected_paragraph_direction(&app, &para), Some(true));
}

/// Cmd+Alt+Shift+C switches between Single-line and Every-line and keeps what each paragraph's
/// composer does with complex scripts: a Standard composer toggles to the other Standard one.
#[test]
fn toggling_the_line_composer_keeps_the_shaping() {
    let (mut app, id) = editing_text("A\nB\n");
    for (from, first, second) in [
        ("standardEveryLine", "standardSingleLine", "standardEveryLine"),
        ("everyLine", "singleLine", "everyLine"),
        ("standardSingleLine", "standardEveryLine", "standardSingleLine"),
    ] {
        app.run("text.setFormat", json!({"id": id, "composer": from})).unwrap();
        app.session.set_tool_option("selectAll", &json!(true));
        assert_eq!(toggle_composer(&mut app).unwrap(), json!(first), "{from}");
        assert_eq!(toggle_composer(&mut app).unwrap(), json!(second), "{from} again");
    }
    // Paragraphs that break differently take Every-line, as before the Standard composers existed.
    app.run("text.setFormat", json!({"id": id, "composer": "standardSingleLine"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 2, "end": 3, "composer": "singleLine"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(toggle_composer(&mut app).unwrap(), json!("everyLine"));
    // Paragraphs that both break every-line but differ in shaping: Single-line, Middle Eastern & South Asian.
    app.run("text.setFormat", json!({"id": id, "composer": "everyLine"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 2, "end": 3, "composer": "standardEveryLine"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(toggle_composer(&mut app).unwrap(), json!("singleLine"));
}

/// The Paragraph panel menu lists the six composers, and ticks the one every selected paragraph has.
#[test]
fn the_paragraph_menu_sets_each_of_the_six_composers() {
    let (mut app, _) = editing_text("A\nB\n");
    app.session.set_tool_option("selectAll", &json!(true));
    // Each composer row sets its composer, and the menu checks that row (and only it).
    for (_, chosen) in composers() {
        let key = composer_id(chosen);
        run(&mut app, "ui.paragraph.set", &json!({"key": "composer", "value": key})).unwrap().unwrap();
        app.session.set_tool_option("selectAll", &json!(true));
        assert_eq!(shared_composer(&app), Some(chosen), "{key}");
        let mut states = CommandStates::new();
        menu_states(&app, &mut states);
        for (_, row) in composers() {
            assert!(has_state(&states, &set_ref("composer", composer_id(row)), true, Some(row == chosen)), "{key}: row {}", composer_id(row));
        }
    }
    assert!(run(&mut app, "ui.paragraph.set", &json!({"key": "composer"})).unwrap().is_err(), "a row without its value is refused");
    assert!(run(&mut app, "ui.other", &json!({})).is_none());
}

/// Kinsoku Set shows a custom set by its name, a blank when the paragraphs' sets differ, even when
/// each has Hard under it; Bunri-Kinshi is available with a custom set.
#[test]
fn kinsoku_set_shows_a_custom_set_by_name() {
    let (mut app, id) = editing_text("A\nB\n");
    app.run("type.kinsokuSets.set", json!({"sets": [{"name": "Tight", "cannotStart": "」"}]})).unwrap();
    app.run("text.setFormat", json!({"id": id, "kinsoku": "hard"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 2, "end": 3, "kinsoku": "tight"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(shared_para(&app, |p| p.kinsoku), Some(Kinsoku::Hard));
    assert_eq!(shared_kinsoku_name(&app), None);
    app.run("text.setFormat", json!({"id": id, "kinsoku": "Tight"})).unwrap();
    assert_eq!(shared_kinsoku_name(&app).as_deref(), Some("Tight"));
    assert!(bunri_kinshi_item(&app).0);
    app.run("text.setFormat", json!({"id": id, "kinsoku": "none"})).unwrap();
    assert_eq!(shared_kinsoku_name(&app).as_deref(), Some("None"));
    assert!(!bunri_kinshi_item(&app).0);
}

/// The Mojikumi Set menu shows a paragraph's custom set as the document's entry only when the two
/// are the same: not for another document's set of the same name.
#[test]
fn mojikumi_menu_shows_no_entry_for_another_set_of_the_same_name() {
    let (mut app, id) = editing_text("A1");
    app.run("type.mojikumiSets.set", json!({"sets": [{"name": "Editorial", "base": "none"}]})).unwrap();
    app.run("text.setFormat", json!({"id": id, "mojikumi": "Editorial"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    let own = app.session.active().unwrap().doc.mojikumi_sets.clone();
    assert_eq!(current_mojikumi_entry(&app, &own), Some(mojikumi_sets().len()));
    let other = [vectorcraft_doc::MojikumiSet::new("Editorial".into(), Mojikumi::LineEndHalf)];
    assert_eq!(current_mojikumi_entry(&app, &other), None);
}

/// The Mojikumi Set menu lists None, the seven other predefined sets and Line-end Punctuation Half
/// Width, each under its own label in English and in Japanese. Each entry sets the selected
/// paragraphs' set in one undo step and is shown as the current set; paragraphs with different
/// sets show a blank menu, and Reset Panel gives them Line-end Punctuation Half Width.
#[test]
fn mojikumi_menu_offers_and_sets_every_predefined_set() {
    let keys: Vec<&str> = mojikumi_sets().iter().map(|s| s.2).collect();
    assert_eq!(
        keys,
        [
            "none",
            "yakumonoHankaku",
            "gyomatsuYakumonoHankaku",
            "gyomatsuYakumonoZenkaku",
            "yakumonoZenkaku",
            "gyomatsuYakumonoZenkakuOrHankaku",
            "tsumeGumi",
            "betaGumi",
            "lineEndHalf"
        ]
    );
    use crate::i18n::LangExt as _;
    for lang in [crate::i18n::Lang::EN, crate::i18n::Lang::from_code("ja").expect("ja registered")] {
        crate::i18n::set_current(lang);
        let labels: std::collections::BTreeSet<&str> = mojikumi_sets().iter().map(|s| s.0).collect();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(labels.len(), keys.len(), "{}: {labels:?}", lang.code());
    }
    let (mut app, id) = editing_text("「あ」。\nい、");
    app.session.prefs.show_east_asian_options = true;
    app.session.set_tool_option("selectAll", &json!(true));
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    for (_, set, key) in mojikumi_sets() {
        app.session.set_tool_option("selectAll", &json!(true));
        let before = (shared_para(&app, |p| p.mojikumi), steps(&app));
        format(&mut app, json!({"mojikumi": key}));
        assert_eq!(shared_para(&app, |p| p.mojikumi), Some(set), "{key}");
        if before.0 == Some(set) {
            continue;
        }
        assert_eq!(steps(&app), before.1 + 1, "{key}: one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(shared_para(&app, |p| p.mojikumi), before.0, "{key}: undone");
        app.run("edit.redo", json!({})).unwrap();
    }
    app.run("text.setFormat", json!({"id": id, "start": 0, "end": 0, "mojikumi": "yakumonoHankaku"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 13, "end": 13, "mojikumi": "gyomatsuYakumonoZenkaku"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(shared_para(&app, |p| p.mojikumi), None, "mixed sets");
    format(&mut app, json!({"mojikumiBeforeRoman": 10, "mojikumiAfterRoman": 70.5}));
    assert_eq!(shared_para(&app, ParaStyle::mojikumi_roman_spacing), Some((100, 705)));
    reset_panel(&mut app).unwrap();
    assert_eq!(shared_para(&app, |p| p.mojikumi), Some(Mojikumi::LineEndHalf), "Reset Panel");
    assert_eq!(shared_para(&app, ParaStyle::mojikumi_roman_spacing), Some((250, 250)), "Reset Panel restores preset spacing");
}

/// The three presets that space the characters inside a line follow YakumonoZenkaku in the Paragraph
/// panel's Mojikumi Set menu, and picking one sets it.
#[test]
fn mojikumi_menu_picks_the_presets_that_space_a_line() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (steps, set) in [(5, Mojikumi::GyomatsuYakumonoZenkakuOrHankaku), (6, Mojikumi::TsumeGumi), (7, Mojikumi::BetaGumi)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "「あ」。"})).unwrap()["id"].clone();
        app.run("text.setFormat", json!({"id": id, "mojikumi": "none"})).unwrap();
        app.session.prefs.show_east_asian_options = true;
        app.ui.paragraph_hide_options = false;
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.click_role("Mojikumi Set", Role::COMBO_BOX);
        for _ in 0..steps {
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        }
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(shared_para(&panel.app(), |p| p.mojikumi), Some(set));
    }
}

/// The Mojikumi Set menu marks a document's own set that is named as a built-in set's label reads, in
/// any case, and shows every other set by its name.
#[test]
fn mojikumi_menu_marks_a_custom_set_with_a_presets_label() {
    for (name, _, _) in mojikumi_sets() {
        assert_eq!(custom_mojikumi_label(name), format!("{name} (custom)"));
        assert_eq!(custom_mojikumi_label(&name.to_uppercase()), format!("{} (custom)", name.to_uppercase()));
    }
    assert_eq!(custom_mojikumi_label("Editorial"), "Editorial");
}

/// In a document with a custom set named as a built-in set's value is, the Mojikumi Set menu's entry
/// for each has its own label and sets that one.
#[test]
fn mojikumi_menu_tells_a_custom_set_from_the_preset_of_its_name() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let own = vectorcraft_doc::MojikumiSet::new("betaGumi".into(), Mojikumi::YakumonoHankaku);
    for (steps, want) in [(7, (Mojikumi::BetaGumi, None)), (mojikumi_sets().len(), (Mojikumi::YakumonoHankaku, Some(own.clone())))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
        std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).mojikumi_sets.push(own.clone());
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "「あ」。"})).unwrap()["id"].clone();
        app.run("text.setFormat", json!({"id": id, "mojikumi": "none"})).unwrap();
        app.session.prefs.show_east_asian_options = true;
        app.ui.paragraph_hide_options = false;
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(400.0, 1000.0));
        panel.click_role("Mojikumi Set", Role::COMBO_BOX);
        for label in ["BetaGumi", "betaGumi (custom)"] {
            assert!(panel.shows_role(label, Role::LIST_BOX_OPTION), "{label}");
        }
        for _ in 0..steps {
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        }
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(shared_para(&panel.app(), |p| (p.mojikumi, p.mojikumi_set.as_deref().cloned())), Some(want), "{steps} steps");
    }
}

/// Kinsoku Shori Type: the menu's item sets the type of the paragraphs the Type tool's selection
/// touches in one undo step, and none is checked while the selected paragraphs differ.
#[test]
fn kinsoku_shori_type_sets_the_selected_paragraphs_in_one_undo_step() {
    let (mut app, id) = editing_text("あ\nい\n");
    app.session.prefs.show_east_asian_options = true;
    let types = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).kinsoku_type, text.para_at(1).kinsoku_type)
    };
    select_range(&mut app, 0, 3);
    let history = app.session.active().unwrap().history.undo.len();
    set_kinsoku_type(&mut app, "pushInFirst");
    assert_eq!(types(&app), (KinsokuShoriType::PushInFirst, KinsokuShoriType::PushOutOnly));
    assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(shared_para(&app, |p| p.kinsoku_type), None, "mixed: no item checked");
    set_kinsoku_type(&mut app, "pushOutFirst");
    assert_eq!(types(&app), (KinsokuShoriType::PushOutFirst, KinsokuShoriType::PushOutFirst));
    assert_eq!(shared_para(&app, |p| p.kinsoku_type), Some(KinsokuShoriType::PushOutFirst));
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(types(&app), (KinsokuShoriType::PushOutOnly, KinsokuShoriType::PushOutOnly));
}

/// Korean Line Break Anywhere: new type has it off; the menu item turns it on for the paragraphs
/// the Type tool's selection touches in one undo step, is unchecked while the selected paragraphs
/// differ, turns it on for all of them then and off again once they all have it. Reset Panel turns
/// it off.
#[test]
fn korean_line_break_anywhere_toggles_the_selected_paragraphs_in_one_undo_step() {
    let (mut app, id) = editing_text("가나\n다라\n");
    app.session.prefs.show_east_asian_options = true;
    let flags = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).korean_line_break_anywhere, text.para_at(1).korean_line_break_anywhere)
    };
    assert_eq!(flags(&app), (false, false), "new type has it off");
    select_range(&mut app, 0, 3);
    let history = app.session.active().unwrap().history.undo.len();
    toggle_korean_line_break_anywhere(&mut app);
    assert_eq!(flags(&app), (true, false));
    assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(shared_para(&app, |p| p.korean_line_break_anywhere), None, "mixed: unchecked");
    toggle_korean_line_break_anywhere(&mut app);
    assert_eq!(flags(&app), (true, true));
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_korean_line_break_anywhere(&mut app);
    assert_eq!(flags(&app), (false, false));
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_korean_line_break_anywhere(&mut app);
    app.session.set_tool_option("selectAll", &json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(flags(&app), (false, false), "Reset Panel turns it off");
}

/// Bunri-Kinshi: new type has it off; the menu item turns it on for the paragraphs the Type tool's
/// selection touches in one undo step, is unchecked while the selected paragraphs differ, and is
/// unavailable while any of them has kinsoku None, which keeps the setting. Reset Panel turns it off.
#[test]
fn bunri_kinshi_toggle_follows_kinsoku_and_the_selected_paragraphs() {
    let (mut app, id) = editing_text("あ——い\nう……え\n");
    app.session.prefs.show_east_asian_options = true;
    let flags = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).bunri_kinshi, text.para_at(1).bunri_kinshi)
    };
    assert_eq!(flags(&app), (false, false), "new type has it off");
    select_range(&mut app, 0, 3);
    assert_eq!(bunri_kinshi_item(&app), (true, false));
    let history = app.session.active().unwrap().history.undo.len();
    toggle_bunri_kinshi(&mut app);
    assert_eq!(flags(&app), (true, false));
    assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    assert_eq!(bunri_kinshi_item(&app), (true, true));
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(bunri_kinshi_item(&app), (true, false), "mixed: unchecked");
    toggle_bunri_kinshi(&mut app);
    assert_eq!(flags(&app), (true, true));
    // Kinsoku None on one paragraph: the item is unavailable and the setting stays.
    let second = "あ——い\n".len();
    app.run("text.setFormat", json!({"id": id, "start": second, "end": second, "kinsoku": "none"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(bunri_kinshi_item(&app), (false, true));
    assert_eq!(flags(&app), (true, true));
    app.run("text.setFormat", json!({"id": id, "kinsoku": "soft"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(bunri_kinshi_item(&app), (true, true));
    toggle_bunri_kinshi(&mut app);
    assert_eq!(flags(&app), (false, false));
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_bunri_kinshi(&mut app);
    app.session.set_tool_option("selectAll", &json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(flags(&app), (false, false), "Reset Panel turns it off");
}

/// Kurikaeshi Moji Shori: new type has it off; the menu item turns it on for the paragraphs the Type
/// tool's selection touches in one undo step, a click while the selected paragraphs differ turns it
/// on for all of them, and a click while all have it turns it off. Reset Panel turns it off.
#[test]
fn kurikaeshi_moji_shori_toggle_follows_the_selected_paragraphs() {
    let (mut app, id) = editing_text("時々\nすゝ\n");
    app.session.prefs.show_east_asian_options = true;
    let flags = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).kurikaeshi_moji_shori, text.para_at(1).kurikaeshi_moji_shori)
    };
    assert_eq!(flags(&app), (false, false), "new type has it off");
    select_range(&mut app, 0, 3);
    let history = app.session.active().unwrap().history.undo.len();
    run(&mut app, "ui.paragraph.toggle", &json!({"key": "kurikaeshiMojiShori"})).unwrap().unwrap();
    assert_eq!(flags(&app), (true, false));
    assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_kurikaeshi_moji_shori(&mut app);
    assert_eq!(flags(&app), (true, true), "mixed: a click turns it on for all");
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_kurikaeshi_moji_shori(&mut app);
    assert_eq!(flags(&app), (false, false), "all on: a click turns it off");
    app.session.set_tool_option("selectAll", &json!(true));
    toggle_kurikaeshi_moji_shori(&mut app);
    app.session.set_tool_option("selectAll", &json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(flags(&app), (false, false), "Reset Panel turns it off");
}

#[test]
fn paragraph_mixed_alignment_click_center_and_undo() {
    let (mut app, id) = editing_text("é\nאב\n終");
    app.run("text.setStyle", json!({"id": id, "justify": "left"})).unwrap();
    app.run("text.setStyle", json!({"id": id, "start": 3, "end": 7, "justify": "right"})).unwrap();
    app.run("text.setStyle", json!({"id": id, "start": 8, "end": 11, "justify": "justifyAll"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 3, "end": 7, "leftIndent": 17, "spaceAfter": 9})).unwrap();
    select_range(&mut app, 0, 7);
    let before = app.session.active().unwrap().doc.clone();
    let history = app.session.active().unwrap().history.undo.len();
    assert!(selected(&app).is_empty(), "mixed paragraphs must not light one alignment");
    apply(&mut app, &ParagraphChange::Align(TextAlign::Center));
    assert_eq!(selected(&app), [Justify::Center]);
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
    let NodeKind::Text(text) = &node.kind else { panic!("text") };
    assert_eq!((text.para_at(0).justify, text.para_at(1).justify, text.para_at(2).justify), (Justify::Center, Justify::Center, Justify::JustifyAll));
    let NodeKind::Text(old) = &before.node(node.id).unwrap().kind else { panic!("text") };
    for i in 0..3 {
        let mut expected = old.para_at(i).clone();
        if i < 2 {
            expected.justify = Justify::Center;
        }
        assert_eq!(text.para_at(i), &expected, "other paragraph fields stay unchanged");
    }
    assert_eq!(text.runs, old.runs);
    assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
    assert!(selected(&app).is_empty());
}

#[test]
fn paragraph_mixed_alignment_caret_unicode_boundaries_and_uniform_controls() {
    let (mut app, id) = editing_text("é\nאב\n");
    app.run("text.setStyle", json!({"id": id, "justify": "left"})).unwrap();
    app.run("text.setStyle", json!({"id": id, "start": 3, "end": 7, "justify": "right"})).unwrap();
    app.run("text.setStyle", json!({"id": id, "start": 8, "end": 8, "justify": "justifyAll"})).unwrap();
    for (start, end, expected) in [
        (0, 2, vec![Justify::Left]),
        (2, 2, vec![Justify::Left]), // newline belongs to the preceding paragraph
        (3, 3, vec![Justify::Right]),
        (4, 6, vec![Justify::Right]),          // byte offsets inside multi-byte characters
        (0, 3, vec![]),                        // ending at the next paragraph's start touches both
        (7, 0, vec![]),                        // reversed selection
        (8, 8, vec![Justify::JustifyAll]),     // empty trailing paragraph
        (100, 100, vec![Justify::JustifyAll]), // existing selection clamping
    ] {
        select_range(&mut app, start, end);
        assert_eq!(selected(&app), expected, "range {start}..{end}");
    }
    for (expected, _, _, key) in ALIGNMENTS {
        app.run("text.setStyle", json!({"id": id, "justify": key})).unwrap();
        app.session.set_tool_option("selectAll", &json!(true));
        assert_eq!(selected(&app), [expected]);
    }
}

#[test]
fn paragraph_mixed_alignment_auto_direction_and_split_runs() {
    let (mut app, id) = editing_text("é\nאב");
    // Character formatting splits the RTL paragraph across runs.
    app.run("text.setRangeStyle", json!({"id": id, "start": 3, "end": 5, "size": 24})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert!(selected(&app).is_empty(), "Auto resolves separately per paragraph");
    select_range(&mut app, 3, 7);
    assert_eq!(selected(&app), [Justify::Right]);
    app.run("text.setFormat", json!({"id": id, "start": 3, "end": 7, "direction": "leftToRight"})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(selected(&app), [Justify::Left]);
    app.run("text.setStyle", json!({"id": id, "start": 0, "end": 2, "justify": "left"})).unwrap();
    assert_eq!(selected(&app), [Justify::Left], "explicit Left and resolved Auto agree");
    app.run("text.setFormat", json!({"id": id, "start": 0, "end": 2, "direction": "rightToLeft"})).unwrap();
    assert_eq!(selected(&app), [Justify::Left], "explicit alignment ignores direction");
}

#[test]
fn paragraph_mixed_alignment_explicit_rtl_and_empty_controls() {
    let (mut app, id) = editing_text("Latin\nאב\n\n");
    app.run("text.setStyle", json!({"id": id, "justify": "auto"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "direction": "rightToLeft"})).unwrap();
    // Auto with an explicit direction still needs the real, possibly split, paragraph text.
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 2, "size": 24})).unwrap();
    for (start, end, expected) in [
        (0, 5, Justify::Right),   // nonempty Latin with explicit RTL
        (6, 10, Justify::Right),  // nonempty Hebrew with explicit RTL
        (11, 11, Justify::Right), // an empty paragraph runs in its set direction
        (12, 12, Justify::Right), // empty trailing paragraph
    ] {
        select_range(&mut app, start, end);
        assert_eq!(selected(&app), [expected], "explicit RTL range {start}..{end}");
    }
    app.run("text.setStyle", json!({"id": id, "start": 0, "end": 5, "justify": "left"})).unwrap();
    select_range(&mut app, 0, 10);
    assert!(selected(&app).is_empty(), "explicit Left and Auto/RTL differ");
    let (mut empty, id) = editing_text("");
    empty.run("text.setStyle", json!({"id": id, "justify": "auto"})).unwrap();
    empty.run("text.setFormat", json!({"id": id, "direction": "rightToLeft"})).unwrap();
    assert_eq!(selected(&empty), [Justify::Right]);
}

fn type_of(app: &VectorcraftApp, id: &Value) -> vectorcraft_doc::TextObject {
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    (**t).clone()
}

/// Where the first line of `id` starts on the page.
fn start(app: &VectorcraftApp, id: &Value) -> f64 {
    let t = type_of(app, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    (t.xf * craft_geom::Point::new(lay.lines[0].x0, 0.0)).x
}

/// Keep Point Type in Place When Changing Alignment: each way to set an alignment leaves the text of point type where it
/// is while the preference is on, and moves it about its anchor while it is off, as by default. Each is one undo step.
#[test]
fn alignment_keeps_point_type_in_place_only_with_the_preference_on() {
    use crate::tests::panel_harness::Panel;

    type Route = (&'static str, fn(VectorcraftApp) -> Panel);
    let routes: [Route; 4] = [
        ("Paragraph panel", |app| {
            let mut p = Panel::new(app, show);
            p.click("Center text");
            p
        }),
        ("Control bar", |app| {
            let mut p = Panel::new(app, |app, ui| {
                control_bar(app, ui);
            });
            p.click("Align center");
            p
        }),
        ("Properties panel", |app| {
            let mut p = Panel::new(app, crate::panels::properties::type_sections);
            p.click("Align center");
            p
        }),
        ("shortcut command", |mut app| {
            crate::menus::run_ui_command(&mut app, "type.alignCenter", &json!({})).unwrap().unwrap();
            Panel::new(app, show)
        }),
    ];
    for (route, center) in routes {
        for (editing, on) in [(false, false), (false, true), (true, true)] {
            let (mut app, id) = editing_text("One line");
            if !editing {
                app.session.set_tool_option("stopEditing", &json!(true));
            }
            assert!(!app.session.prefs.keep_point_type_in_place, "off by default");
            if on {
                app.run("prefs.set", json!({"key": "keepPointTypeInPlace", "value": true})).unwrap();
            }
            let (before, x) = (type_of(&app, &id), start(&app, &id));
            let steps = app.session.active().unwrap().history.undo.len();
            let p = center(app);
            let mut app = p.app();
            assert_eq!(type_of(&app, &id).para_at(0).justify, Justify::Center, "{route}");
            assert_eq!((start(&app, &id) - x).abs() < 1e-6, on, "{route}, editing: {editing}");
            assert_eq!(type_of(&app, &id).xf == before.xf, !on, "{route}: the anchor stays only with the preference off");
            assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1, "{route}");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(type_of(&app, &id), before, "{route}: one undo step");
        }
    }
}

/// With the preference on, Reset Panel's return to Auto alignment keeps point type in place too, also when the reset takes
/// off the direction that Auto follows, as one undo step; a reset with nothing to reset is none. The command run without
/// `keepPosition` moves the text about its anchor.
#[test]
fn reset_panel_keeps_point_type_in_place_and_the_command_ignores_the_preference() {
    for (justify, direction) in [("right", "auto"), ("right", "rightToLeft"), ("center", "auto")] {
        let (mut app, id) = editing_text("One line");
        app.session.set_tool_option("stopEditing", &json!(true));
        app.run("prefs.set", json!({"key": "keepPointTypeInPlace", "value": true})).unwrap();
        let (anchor, placed) = (type_of(&app, &id).xf, start(&app, &id));
        app.run("text.setFormat", json!({"id": id, "direction": direction})).unwrap();
        app.run("text.setStyle", json!({"id": id, "justify": justify})).unwrap();
        assert_eq!(type_of(&app, &id).xf, anchor);
        let x = start(&app, &id);
        assert!(x < placed - 1.0, "the command moves the text: {justify} {direction}");
        let (before, steps) = (type_of(&app, &id), app.session.active().unwrap().history.undo.len());
        reset_panel(&mut app).unwrap();
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(type_of(&app, &id), before);
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!((selected(&app), type_of(&app, &id).para_at(0).direction), (vec![Justify::Left], None));
        assert!((start(&app, &id) - x).abs() < 1e-6, "{justify} {direction}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
        reset_panel(&mut app).unwrap();
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1, "nothing left to reset");
    }
}

/// Reset Panel on type whose alignment is Auto already leaves the same object with the preference on as with it off: an
/// indent on the side the line is not aligned to and a tab stop, in right-to-left type.
#[test]
fn reset_panel_without_an_alignment_to_change_does_the_same_with_the_preference_on_and_off() {
    let reset = |on: bool| {
        let (mut app, id) = editing_text("שלום\tעולם");
        app.session.set_tool_option("stopEditing", &json!(true));
        app.run("text.setFormat", json!({"id": id, "leftIndent": 30})).unwrap();
        app.run("text.tabs.set", json!({"id": id, "stops": [{"position": 200}]})).unwrap();
        app.run("prefs.set", json!({"key": "keepPointTypeInPlace", "value": on})).unwrap();
        let before = type_of(&app, &id);
        assert_eq!(before.para_at(0).justify, Justify::Auto);
        reset_panel(&mut app).unwrap();
        let after = type_of(&app, &id);
        assert!(after.para_at(0).tabs.is_empty() && after.para_at(0).left_indent == 0.0);
        assert_eq!(after.xf, before.xf);
        after
    };
    assert_eq!(reset(true), reset(false));
}

#[test]
fn paragraph_mixed_alignment_object_group_and_no_text_controls() {
    let (mut app, id) = editing_text("A\nB");
    app.run("text.setStyle", json!({"id": id, "justify": "left"})).unwrap();
    app.run("text.setStyle", json!({"id": id, "start": 2, "end": 3, "justify": "right"})).unwrap();
    app.session.set_tool_option("stopEditing", &json!(true));
    assert!(selected(&app).is_empty(), "whole object covers every paragraph");
    app.run("object.group", json!({})).unwrap();
    assert!(selected(&app).is_empty(), "group descendant has mixed paragraphs");
    app.run("text.setStyle", json!({"justify": "center"})).unwrap();
    assert_eq!(selected(&app), [Justify::Center]);
    let group = app.session.active().unwrap().selection.objects.clone();
    let other = app.run("text.create", json!({"x": 20, "y": 100, "text": "C"})).unwrap()["id"].clone();
    let mut ids: Vec<Value> = group.iter().map(|id| json!(id.0)).collect();
    ids.push(other);
    app.run("select.set", json!({"ids": ids})).unwrap();
    assert!(selected(&app).is_empty(), "different selected objects");
    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(text_style(&app).is_none(), "no text: the panel shows its empty state");
    assert!(selected(&app).is_empty());
    let (empty, _) = editing_text("");
    assert_eq!(selected(&empty), [Justify::Left]);
}

/// New Hebrew type aligns to the start of its direction (Align Right shows), an explicit
/// alignment stays as chosen, and Paragraph Direction (with the Indic options) sets the
/// direction: Auto then follows it.
#[test]
fn alignment_buttons_show_the_resolved_alignment_and_direction_sets_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    app.session.execute("text.create", &json!({"x": 200, "y": 50, "text": "שלום"})).unwrap();
    let shown = |app: &VectorcraftApp| {
        let para = text_style(app).unwrap().1;
        shown_alignment(para.justify, resolved_rtl(app, &para))
    };
    assert_eq!(shown(&app), Justify::Right);
    app.session.execute("object.group", &json!({})).unwrap();
    assert_eq!(shown(&app), Justify::Right, "group controls resolve the same text descendant's direction");
    app.session.execute("text.setStyle", &json!({"justify": "left"})).unwrap();
    assert_eq!(shown(&app), Justify::Left);
    app.session.execute("text.setStyle", &json!({"justify": "auto"})).unwrap();
    app.session.execute("text.setFormat", &json!({"direction": "leftToRight"})).unwrap();
    assert_eq!(shown(&app), Justify::Left);
    // The direction buttons set the paragraph's direction and the panel shows it.
    apply(&mut app, &ParagraphChange::Direction(ParagraphDirection::RightToLeft));
    assert_eq!(text_style(&app).unwrap().1.direction, Some(ParaDirection::RightToLeft));
    assert_eq!(values(&app).direction, Some(ParagraphDirection::RightToLeft));
    apply(&mut app, &ParagraphChange::Direction(ParagraphDirection::LeftToRight));
    assert_eq!(values(&app).direction, Some(ParagraphDirection::LeftToRight));
}

/// Insert Kashidas is in the panel with the Middle Eastern (Indic) options only, shows the
/// paragraph's setting, and Reset Panel sets it back to None.
#[test]
fn insert_kashidas_shows_with_the_indic_options_and_reset_panel_turns_it_off() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "كتب محمد"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let kashida = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        text.para_at(0).kashida
    };
    assert_eq!(shared_para(&app, |p| p.kashida), None.or(Some(vectorcraft_doc::text::Kashida::None)));
    format(&mut app, json!({"kashida": "medium"}));
    assert_eq!(kashida(&app), vectorcraft_doc::text::Kashida::Medium);
    assert_eq!(shared_para(&app, |p| p.kashida), Some(vectorcraft_doc::text::Kashida::Medium));
    reset_panel(&mut app).unwrap();
    assert_eq!(kashida(&app), vectorcraft_doc::text::Kashida::None);
}

#[test]
fn insert_kashidas_shows_mixed_when_the_selected_paragraphs_differ() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _) = editing_text("One\nTwo");
    app.session.prefs.show_indic_options = true;
    app.ui.paragraph_hide_options = false;
    select_range(&mut app, 0, 0);
    format(&mut app, json!({"kashida": "short"}));
    select_range(&mut app, 4, 4);
    format(&mut app, json!({"kashida": "long"}));
    select_range(&mut app, 0, 7);
    assert_eq!(shared_para(&app, |p| p.kashida), None);
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 1000.0));
    let shown = panel.value_role("Insert Kashidas", Role::COMBO_BOX);
    assert_eq!(shown.as_deref(), Some("Mixed"), "mixed selection must not display any one preset");
    panel.click_role("Insert Kashidas", Role::COMBO_BOX);
    panel.click("Medium");
    assert_eq!(shared_para(&panel.app(), |p| p.kashida), Some(Kashida::Medium));
}

/// The Bullets button makes the paragraphs the Type tool's selection touches a bulleted list
/// with the dot and shows pressed; the arrow's presets pick another bullet, None turns the list
/// off, Type › Bullets and Numbering › Apply Bullets applies a list, and Reset Panel turns it
/// off.
#[test]
fn the_bullets_button_and_its_presets_set_the_list_and_reset_panel_clears_it() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, id) = editing_text("One\nTwo");
    select_range(&mut app, 0, 0);
    let lists = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).list, text.para_at(1).list)
    };
    toggle_list(&mut app, ListKind::Bullets);
    assert_eq!(lists(&app), (Some(ParaList::bulleted(Bullet::Dot)), None), "the caret's paragraph");
    assert_eq!(bullets_shown(&app), Some(Some(Bullet::Dot)), "the button shows pressed");
    // None, the first preset, is picked last.
    for (_, key, bullet) in bullet_presets().into_iter().rev() {
        set_bullet(&mut app, key);
        assert_eq!(lists(&app), (bullet.map(ParaList::bulleted), None), "{key}");
    }
    assert_eq!(bullets_shown(&app), Some(None), "None turned the list off");
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyBullets", json!({})).unwrap();
    assert_eq!(lists(&app), (Some(ParaList::bulleted(Bullet::Dot)), Some(ParaList::bulleted(Bullet::Dot))));
    app.run("type.applyBullets", json!({"bullet": "dash"})).unwrap();
    assert_eq!(lists(&app).0, Some(ParaList::bulleted(Bullet::Dash)));
    app.session.set_tool_option("selectAll", &json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(lists(&app), (None, None));
}

/// The Numbered List button makes the paragraphs the Type tool's selection touches a numbered
/// list 1, 2, 3 and shows pressed; the arrow's presets, each shown by its first three numbers,
/// pick another style, None turns the list off, Type › Bullets and Numbering › Apply Numbers
/// applies a numbered list, and Reset Panel turns it off.
#[test]
fn the_numbered_list_button_and_its_presets_set_the_list_and_reset_panel_clears_it() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, id) = editing_text("One\nTwo");
    select_range(&mut app, 0, 0);
    let lists = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.para_at(0).list, text.para_at(1).list)
    };
    let numbered = |style| Some(ParaList::numbered(style));
    toggle_list(&mut app, ListKind::Numbers);
    assert_eq!(lists(&app), (numbered(NumberStyle::Arabic), None), "the caret's paragraph");
    assert_eq!(numbers_shown(&app), Some(Some(NumberStyle::Arabic)), "the button shows pressed");
    assert_eq!(number_sample(NumberStyle::UpperRoman, 3), "I, II, III");
    set_number_style(&mut app, Some(NumberStyle::UpperRoman));
    assert_eq!(lists(&app), (numbered(NumberStyle::UpperRoman), None), "a preset picks its style");
    set_number_style(&mut app, None);
    assert_eq!(lists(&app), (None, None));
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyNumbers", json!({})).unwrap();
    assert_eq!(lists(&app), (numbered(NumberStyle::Arabic), numbered(NumberStyle::Arabic)));
    // The Numbered List button shows pressed and the Bullets button doesn't, and the other way
    // round for a bulleted list.
    let pressed = |app: &VectorcraftApp| (matches!(bullets_shown(app), Some(Some(_))), matches!(numbers_shown(app), Some(Some(_))));
    assert_eq!(pressed(&app), (false, true));
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyBullets", json!({})).unwrap();
    assert_eq!(pressed(&app), (true, false));
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyNumbers", json!({})).unwrap();
    app.run("type.applyNumbers", json!({"number": "upperLetters"})).unwrap();
    assert_eq!(lists(&app).0, numbered(NumberStyle::UpperLetters));
    app.session.set_tool_option("selectAll", &json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(lists(&app), (None, None));
}

/// More Options at the end of the Bullets presets opens Bullets and Numbering on its Bullets
/// tab, and at the end of the Numbered List presets on its Numbers tab.
#[test]
fn more_options_opens_bullets_and_numbering_on_its_tab() {
    use crate::dialogs::bullets_numbering::BulletsDialog;
    use craft::ui::dialog::StackDialog as _;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _) = editing_text("One\nTwo");
    app = crate::testing::windowed(app);
    select_range(&mut app, 0, 0);
    let shown_tab = |app: &VectorcraftApp| {
        app.dialogs().expect("a window").with(|host| host.get::<BulletsDialog>().map(|d| d.json_fields().unwrap_or_default()["tab"].clone()))
    };
    for tab in ["bullets", "numbers"] {
        more_options(&mut app, tab);
        assert_eq!(shown_tab(&app), Some(json!(tab)), "More Options opens the dialog on {tab}");
    }
    app.run("ui.bulletsAndNumbering", json!({})).unwrap();
    assert!(shown_tab(&app).is_some());
}

/// Bullets and Numbering draws every preset of each tab, and its buttons.
#[test]
fn bullets_and_numbering_draws_every_preset_and_its_buttons() {
    use vectorcraft_doc::text::NumberStyle;
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (app, _) = editing_text("One\nTwo");
    let mut p = crate::tests::panel_harness::Panel::new(crate::testing::windowed(app), crate::tests::picks::dialogs);
    select_range(&mut p.app(), 0, 0);
    let last_number = NumberStyle::ALL.last().map(|&style| crate::panels::paragraph::number_sample(style, 3)).unwrap_or_default();
    for (tab, last) in [("bullets", "Filled Square".to_owned()), ("numbers", last_number)] {
        p.app().run("ui.bulletsAndNumbering", json!({ "tab": tab })).unwrap();
        p.frame();
        for name in ["None", last.as_str(), "OK", "Cancel"] {
            assert!(p.shows(name), "{name} is drawn on {tab}");
        }
    }
}

/// Type › Bullets and Numbering › Convert to Text (`type.convertListToText`) acts on the
/// paragraphs the Type tool's selection touches: their numbers become characters of the text
/// and their list goes, while the other paragraphs stay in the list, and the Type tool's caret
/// stays next to the characters it was next to. The menu item is there and is enabled while
/// type is selected or edited.
#[test]
fn convert_to_text_makes_the_selected_paragraphs_numbers_characters() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, id) = editing_text("One\nTwo");
    let text = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        (text.plain_text(), text.para_at(0).list, text.para_at(1).list)
    };
    app.session.set_tool_option("selectAll", &json!(true));
    app.run("type.applyNumbers", json!({})).unwrap();
    let numbered = Some(ParaList::numbered(NumberStyle::Arabic));
    assert_eq!(text(&app), ("One\nTwo".to_string(), numbered, numbered));
    assert!(crate::menus::enabled(&app, "type.convertListToText"));
    select_range(&mut app, 5, 5);
    app.run("type.convertListToText", json!({})).unwrap();
    assert_eq!(text(&app), ("One\n2.\tTwo".to_string(), numbered, None), "the caret's paragraph");
    let options = app.session.tool_options();
    assert_eq!((options["anchor"].as_u64(), options["caret"].as_u64()), (Some(8), Some(8)), "the caret stays after the T of Two");
    let typemenu = crate::menus::menu_tree().into_iter().find(|(title, _)| *title == "Type").map(|(_, items)| items).unwrap_or_default();
    let found = typemenu.iter().any(|item| {
        matches!(item, crate::menus::Node::Submenu { label, children, .. } if label == "Bullets and Numbering"
            && children.iter().any(|n| matches!(n, crate::menus::Node::Item(i) if i.label == "Convert to Text" && i.command.id == "type.convertListToText")))
    });
    assert!(found, "Type › Bullets and Numbering › Convert to Text");
}

/// Convert to Text in threaded type: when the converted paragraph breaks its lines at other
/// places and its text moves to the frame before, the Type tool's caret goes with the
/// character it was next to, and that frame becomes the selection when it was not selected.
#[test]
fn convert_to_text_keeps_the_caret_by_its_character_in_threaded_type() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let long = "The quick brown fox jumps over the lazy dog. ".repeat(4);
    let text = format!("One\nTwo\n{long}\nFour");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "list": "number"})).unwrap();
    let plain = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("text"),
    };
    assert!(plain(&app, b).starts_with("dog. "), "the second frame starts with the dog: {:?}", plain(&app, b));
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    // The caret after the d of dog, at the start of the second frame.
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": 1}));
    assert_eq!(super::super::character::text_editing(&app).map(|(id, _, _)| id), Some(NodeId(b)));
    app.run("type.convertListToText", json!({})).unwrap();
    let first = plain(&app, a);
    assert!(first.ends_with("lazy dog. "), "the dog moved to the first frame: {first:?}");
    let options = app.session.tool_options();
    let after_d = first.len() - "og. ".len();
    assert_eq!(
        (options["editing"].as_u64(), options["anchor"].as_u64(), options["caret"].as_u64()),
        (Some(a), Some(after_d as u64), Some(after_d as u64)),
        "the caret is after the d of dog in the first frame"
    );
    assert_eq!(app.session.active().unwrap().selection.objects, vec![NodeId(a)], "the first frame is selected");
    // The next command keeps the Type tool editing the first frame.
    app.run("text.setFormat", json!({"ids": [a], "composer": "singleLine"})).unwrap();
    assert_eq!(super::super::character::text_editing(&app).map(|(id, _, _)| id), Some(NodeId(a)));
}

/// With the Selection tool, Convert to Text takes the same story as Apply Numbers: the numbers
/// of every frame of the selected story, its locked and hidden frames included, become characters
/// of the text in one undo step, and other type keeps its list.
#[test]
fn selection_tool_convert_to_text_takes_every_frame_of_the_story() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog.\n".repeat(12);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    let c = app.run("text.thread.add", json!({"from": b, "rect": [400, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    let other = app.run("text.create", json!({"x": 10, "y": 250, "text": "Other", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [other], "list": "bullet"})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let frame = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (t.plain_text(), (0..t.paragraph_count()).map(|i| t.para_at(i).list.is_some()).collect::<Vec<_>>()),
        _ => panic!("not text"),
    };
    let undo_steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    app.run("type.applyNumbers", json!({})).unwrap();
    for id in [a, b, c] {
        let (_, lists) = frame(&app, id);
        assert!(!lists.is_empty() && lists.iter().all(|l| *l), "Apply Numbers numbers frame {id}");
    }
    let before = frame(&app, c);

    let steps = undo_steps(&app);
    app.run("type.convertListToText", json!({})).unwrap();
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    for id in [a, b, c] {
        let (plain, lists) = frame(&app, id);
        assert!(lists.iter().all(|l| !*l), "frame {id} leaves the list");
        assert!(plain.contains(".\tThe quick"), "frame {id} holds its numbers as text: {plain:?}");
    }
    assert_eq!(frame(&app, other), ("Other".to_string(), vec![true]), "other type keeps its list");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(frame(&app, c), before, "undo restores the hidden frame");
}

/// Reset Panel turns Hyphenate and Roman Hanging Punctuation off and sets the Hyphenation and
/// Justification options back to their defaults in every paragraph it acts on, so the paragraphs
/// save neither.
#[test]
fn reset_panel_resets_the_hyphenation_options() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "First\nSecond"})).unwrap()["id"].clone();
    app.run(
        "text.setFormat",
        json!({
            "hyphenate": true, "wordsLongerThan": 8, "afterFirst": 2, "beforeLast": 4, "hyphenLimit": 2, "hyphenationZone": 18, "hyphenateCapitalized": false,
            "wordSpacing": [60, 90, 200], "letterSpacing": [-5, 0, 5], "glyphScaling": [95, 100, 105], "autoLeading": 150, "singleWordJustification": "alignLeft", "romanHangingPunctuation": true
        }),
    )
    .unwrap();
    let paras = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        [text.para_at(0).clone(), text.para_at(1).clone()]
    };
    for para in paras(&app) {
        assert!(para.hyphenate);
        assert_ne!(para.hyphenation, HyphenationOptions::default());
        assert!(para.roman_hanging);
        assert_ne!(para.justification, vectorcraft_doc::JustificationOptions::default());
    }
    reset_panel(&mut app).unwrap();
    for para in paras(&app) {
        assert!(!para.hyphenate);
        assert_eq!(para.hyphenation, HyphenationOptions::default());
        assert_eq!(serde_json::to_value(&para).unwrap().get("hyphenation"), None, "saves no hyphenation options");
        assert!(!para.roman_hanging, "Roman Hanging Punctuation off");
        assert_eq!(serde_json::to_value(&para).unwrap().get("justification"), None, "saves no justification options");
    }
}

/// The names the Control bar's Paragraph section shows, from the second of two headless frames.
fn bar_names(app: &mut VectorcraftApp) -> Vec<String> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    // PLAN: assumed `testing::ui_context()` (hub-w1, S-SH4) returns an `egui::Context` with the framework installed.
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut names = Vec::new();
    for _ in 0..2 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            control_bar(app, ui);
        });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        names = nodes.iter().flat_map(|(_, n)| [n.label(), n.value()]).flatten().map(str::to_string).collect();
    }
    names
}

/// #5372: with type selected the Control bar shows a Paragraph section: the Paragraph: link and the
/// Align left, Align center and Align right buttons (the justifying four are in the panel the link
/// opens); with no type selected it shows none of them.
#[test]
fn the_control_bar_shows_its_paragraph_section_for_selected_type_only() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 400})).unwrap();
    let section = ["Paragraph:", "Align left", "Align center", "Align right"];
    let names = bar_names(&mut app);
    assert!(section.iter().all(|s| !names.iter().any(|n| n == s)), "nothing without type: {names:?}");
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "One"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let names = bar_names(&mut app);
    assert!(section.iter().all(|s| names.iter().any(|n| n == s)), "the link and three alignments: {names:?}");
    assert!(!names.iter().any(|n| n.starts_with("Justify")), "the justifying alignments are in the panel: {names:?}");
}

/// Reset Panel gives the paragraphs it acts on new type's Mojikumi Set (Line-end Punctuation
/// Half Width) and no tab stops, as one undo step named Reset Panel: while the Type tool edits,
/// the paragraph at its caret (the typing before it stays a step of its own), and then the
/// selected type's paragraphs. In an undo group that is already open, the reset is part of
/// that group's step.
#[test]
fn reset_panel_resets_the_mojikumi_set_and_tab_stops_in_one_step() {
    let (mut app, id) = editing_text("First\nSecond");
    app.run("text.setFormat", json!({"id": id, "mojikumi": "none"})).unwrap();
    app.run("text.tabs.set", json!({"id": id, "stops": [{"position": 36}, {"position": 90, "align": "right"}]})).unwrap();
    let text = |app: &VectorcraftApp| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        text.as_ref().clone()
    };
    let paras = |app: &VectorcraftApp| {
        let text = text(app);
        [text.para_at(0), text.para_at(1)].map(|p| (p.mojikumi, p.tabs.len()))
    };
    let custom = (Mojikumi::None, 2);
    let reset = (Mojikumi::LineEndHalf, 0);
    assert_eq!(paras(&app), [custom, custom]);
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let last_step = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().map(|e| e.label.clone());
    // Type over the second paragraph's text: the typing session is still open.
    select_range(&mut app, 6, 12);
    let before = steps(&app);
    let ctx = crate::testing::ui_context();
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("X".into())]);
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    reset_panel(&mut app).unwrap();
    assert_eq!(paras(&app), [custom, reset], "only the paragraph at the caret");
    assert_eq!((steps(&app), last_step(&app)), (before + 2, Some("Reset Panel".to_string())));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(paras(&app), [custom, custom]);
    assert_eq!(text(&app).plain_text(), "First\nX", "the typing stays");
    app.run("edit.redo", json!({})).unwrap();
    app.session.set_tool_option("stopEditing", &json!(true));
    let doc = app.session.active().unwrap().doc.clone();
    let before = steps(&app);
    reset_panel(&mut app).unwrap();
    assert_eq!(paras(&app), [reset, reset]);
    assert_eq!((steps(&app), last_step(&app)), (before + 1, Some("Reset Panel".to_string())));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, doc, "one Undo takes the whole reset back");
    // In an undo group that is already open (MCP `command_batch` with `atomic`), the reset is
    // part of that group's step.
    app.run("edit.undoGroup.begin", json!({"label": "Batch"})).unwrap();
    let before = steps(&app);
    reset_panel(&mut app).unwrap();
    assert_eq!(paras(&app), [reset, reset]);
    app.run("text.setFormat", json!({"id": id, "mojikumi": "none"})).unwrap();
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!((steps(&app), last_step(&app)), (before + 1, Some("Batch".to_string())));
}

/// Reset Panel gives paragraphs that start with different Mojikumi Sets and tab stops the same
/// Mojikumi Set and no tab stops, as one undo step, and one Undo gives each paragraph its own
/// values back: while the Type tool edits, the paragraphs the selection touches, and then the
/// paragraphs of every selected type object.
#[test]
fn reset_panel_resets_paragraphs_with_different_values_in_one_step() {
    let (mut app, id) = editing_text("First\nSecond\nThird");
    app.run("text.setFormat", json!({"id": id, "start": 0, "end": 1, "mojikumi": "none"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 6, "end": 7, "mojikumi": "lineEndHalf"})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 13, "end": 14, "mojikumi": "none"})).unwrap();
    app.run("text.tabs.set", json!({"id": id, "start": 0, "end": 1, "stops": [{"position": 36}, {"position": 90, "align": "right"}]})).unwrap();
    app.run("text.tabs.set", json!({"id": id, "start": 6, "end": 7, "stops": [{"position": 120, "align": "decimal", "leader": "."}]})).unwrap();
    let paras = |app: &VectorcraftApp, id: &Value| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("text") };
        text.paragraph_styles().into_iter().map(|p| (p.mojikumi, p.tabs.iter().map(|t| t.position).collect::<Vec<_>>())).collect::<Vec<_>>()
    };
    let first = (Mojikumi::None, vec![36.0, 90.0]);
    let second = (Mojikumi::LineEndHalf, vec![120.0]);
    let third = (Mojikumi::None, vec![]);
    let reset = (Mojikumi::LineEndHalf, vec![]);
    assert_eq!(paras(&app, &id), [first.clone(), second.clone(), third.clone()]);
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let last_step = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.last().map(|e| e.label.clone());
    // A selection from the first paragraph into the second.
    select_range(&mut app, 2, 8);
    let doc = app.session.active().unwrap().doc.clone();
    let before = steps(&app);
    reset_panel(&mut app).unwrap();
    assert_eq!(paras(&app, &id), [reset.clone(), reset.clone(), third.clone()], "only the paragraphs the selection touches");
    assert_eq!((steps(&app), last_step(&app)), (before + 1, Some("Reset Panel".to_string())));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, doc, "one Undo takes the whole reset back");
    assert_eq!(paras(&app, &id), [first.clone(), second.clone(), third.clone()]);
    // Two selected type objects.
    app.session.set_tool_option("stopEditing", &json!(true));
    let other = app.run("text.create", json!({"x": 40, "y": 120, "text": "Other"})).unwrap()["id"].clone();
    app.run("text.setFormat", json!({"id": other, "mojikumi": "none"})).unwrap();
    app.run("text.tabs.set", json!({"id": other, "stops": [{"position": 48, "align": "center"}]})).unwrap();
    let other_values = (Mojikumi::None, vec![48.0]);
    app.run("select.set", json!({"ids": [id, other]})).unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let before = steps(&app);
    reset_panel(&mut app).unwrap();
    assert_eq!(paras(&app, &id), [reset.clone(), reset.clone(), reset.clone()]);
    assert_eq!(paras(&app, &other), [reset]);
    assert_eq!((steps(&app), last_step(&app)), (before + 1, Some("Reset Panel".to_string())));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, doc, "one Undo takes the whole reset back");
    assert_eq!(paras(&app, &id), [first, second, third]);
    assert_eq!(paras(&app, &other), [other_values]);
}

/// Reset Panel closes only the undo group it opens: an undo group open in another document
/// stays open, and that document's later edits stay part of its step.
#[test]
fn reset_panel_leaves_an_undo_group_open_in_another_document() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 50, "text": "A"})).unwrap()["id"].clone();
    // The second document is open before the group begins, so switching to it opens no group in it.
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
    let b = app.run("text.create", json!({"x": 20, "y": 50, "text": "B"})).unwrap()["id"].clone();
    // A reset that changes nothing records no step, so B starts away from the panel's defaults.
    app.run("text.setFormat", json!({"id": b, "mojikumi": "none"})).unwrap();
    app.session.set_active(0);
    app.run("edit.undoGroup.begin", json!({"label": "Batch"})).unwrap();
    app.run("text.setFormat", json!({"id": a, "mojikumi": "none"})).unwrap();
    let steps = |st: &vectorcraft_engine::DocState| (st.history.undo.len(), st.history.undo.last().map(|e| e.label.clone()));
    let a_steps = steps(&app.session.documents()[0]);
    assert_eq!(a_steps.1, Some("Batch".to_string()));
    app.session.set_active(1);
    assert!(app.session.active().unwrap().undo_group.is_none());
    let b_steps = steps(app.session.active().unwrap()).0;
    reset_panel(&mut app).unwrap();
    assert_eq!(steps(app.session.active().unwrap()), (b_steps + 1, Some("Reset Panel".to_string())));
    assert!(app.session.active().unwrap().undo_group.is_none());
    assert!(app.session.documents()[0].undo_group.is_some(), "the other document's undo group stays open");
    app.session.set_active(0);
    app.run("text.setFormat", json!({"id": a, "mojikumi": "lineEndHalf"})).unwrap();
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!(steps(app.session.active().unwrap()), a_steps, "the later edit is part of the Batch step");
}

/// With the Selection tool a selected frame of a threaded story stands for the whole story: the
/// Paragraph panel's changes and Reset Panel reach its locked and hidden frames, each in one undo
/// step, other type keeps its paragraphs, and the alignment buttons read every frame.
#[test]
fn selection_tool_paragraph_changes_reach_every_frame_of_the_story() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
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
    let paragraphs = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (0..t.paragraph_count()).map(|i| t.para_at(i).clone()).collect::<Vec<_>>(),
        _ => panic!("not text"),
    };
    let undo_steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    for id in [a, b, c] {
        assert!(!paragraphs(&app, id).is_empty(), "frame {id} holds text");
    }

    let steps = undo_steps(&app);
    format(&mut app, json!({"spaceBefore": 4}));
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    for id in [a, b, c] {
        assert!(paragraphs(&app, id).iter().all(|p| (p.space_before - 4.0).abs() < 1e-9), "frame {id} takes the space");
    }
    assert!(paragraphs(&app, other).iter().all(|p| p.space_before.abs() < 1e-9), "other type keeps its paragraphs");
    assert_eq!(shared_para_field(&app, |p| p.space_before), Some(4.0));

    align(&mut app, "center").unwrap();
    for id in [a, b, c] {
        assert!(paragraphs(&app, id).iter().all(|p| p.justify == Justify::Center), "frame {id} is centered");
    }
    assert!(paragraphs(&app, other).iter().all(|p| p.justify != Justify::Center));
    assert_eq!(selected_alignment(&app, &ParaStyle::default()), Some(Justify::Center));
    // A hidden frame aligned otherwise leaves no alignment button on.
    app.run("text.setStyle", json!({"ids": [c], "justify": "right"})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(selected_alignment(&app, &ParaStyle::default()), None);

    let steps = undo_steps(&app);
    reset_panel(&mut app).unwrap();
    assert_eq!(undo_steps(&app), steps + 1, "Reset Panel is one undo step");
    for id in [a, b, c] {
        assert!(paragraphs(&app, id).iter().all(|p| p.space_before.abs() < 1e-9 && p.justify == Justify::Auto), "frame {id} is reset");
    }
}

/// A number field of the Paragraph panel, by name, with the `text.setFormat` key and the attribute of
/// a paragraph it sets.
type ParagraphField = (&'static str, &'static str, fn(&ParaStyle) -> f64);

/// The Paragraph panel's number fields.
const PARAGRAPH_FIELDS: [ParagraphField; 5] = [
    ("Indent left margin", "leftIndent", |p| p.left_indent),
    ("Indent right margin", "rightIndent", |p| p.right_indent),
    ("Indent first line", "firstLineIndent", |p| p.first_line_indent),
    ("Add space before paragraph", "spaceBefore", |p| p.space_before),
    ("Add space after paragraph", "spaceAfter", |p| p.space_after),
];

/// The attribute `read` of each paragraph of the text `id`.
fn para_values(app: &VectorcraftApp, id: u64, read: fn(&ParaStyle) -> f64) -> Vec<f64> {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (0..t.paragraph_count()).map(|i| read(t.para_at(i))).collect(),
        _ => panic!("not text"),
    }
}

/// A document with two text objects, `Ab` and `Cd`, whose indents and spaces are all 10 pt.
fn two_spaced_texts() -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.create", json!({"x": 20, "y": 140, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let mut p = json!({"ids": [a, b]});
    for (_, key, _) in PARAGRAPH_FIELDS {
        p[key] = json!(10);
    }
    app.run("text.setFormat", p).unwrap();
    (app, a, b)
}

/// One text object `Ab` and `Cd` in two paragraphs, edited by the Type tool with the caret at
/// `caret`.
fn two_paragraphs_at(caret: usize) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab\nCd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": caret, "caret": caret}));
    (app, id)
}

/// Types `3+` into the field `name` without committing it.
fn type_unfinished(p: &mut crate::tests::panel_harness::Panel, name: &str) {
    p.focus(name);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("3+");
}

/// Draws a frame, then types `1` and Enter into the focused field.
fn finish_typing(p: &mut crate::tests::panel_harness::Panel) {
    p.frame();
    p.type_text("1");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
}

/// The number fields of the Paragraph panel keep a value typed and not yet committed while the text
/// it was typed for stays selected, and drop it when other text with the same value is selected.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    for (name, _, read) in PARAGRAPH_FIELDS {
        let (mut app, a, b) = two_spaced_texts();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, name);
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), a, read), [4.0], "{name}: an unchanged selection keeps 3+");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(para_values(&p.app(), a, read), [10.0], "{name}: undone");

        type_unfinished(&mut p, name);
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        finish_typing(&mut p);
        let app = p.app();
        assert_eq!((para_values(&app, a, read), para_values(&app, b, read)), (vec![10.0], vec![1.0]), "{name}: b takes 1, not 3+1");
    }
}

/// While the Type tool edits text, a value typed into the Paragraph panel belongs to the paragraphs
/// the selection touches: a caret in another paragraph of the same text drops it, and another caret
/// in the same paragraph keeps it.
#[test]
fn an_unfinished_paragraph_value_follows_the_paragraph_of_the_caret() {
    use crate::tests::panel_harness::Panel;
    for (to, want) in [(4, [0.0, 1.0]), (1, [4.0, 0.0])] {
        let (app, id) = two_paragraphs_at(0);
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": to, "caret": to}));
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "a caret moved to {to}");
    }
}

/// Another document whose text has the same id and indent drops the value.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let other = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(other, a, "both documents' texts have the same id");
    app.run("text.setFormat", json!({"ids": [a], "leftIndent": 10})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    finish_typing(&mut p);
    let left = |s: &ParaStyle| s.left_indent;
    let second = para_values(&p.app(), a, left);
    p.app().run("document.activate", json!({"index": 0})).unwrap();
    let first = para_values(&p.app(), a, left);
    assert_eq!((first, second), (vec![10.0], vec![1.0]), "the other document takes 1");
}

/// File › Revert drops the value, though the restored text has the same id and indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_file_revert() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    let dir = vectorcraft_testkit::TempDir::new("paragraph-value-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Type.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the text as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), a, |s| s.left_indent), [1.0], "Revert drops the unfinished value");
}

/// Undo drops the value, though the text it takes away and the text made and selected after it
/// have the same id and indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_undo() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("edit.undo", json!({})).unwrap();
    let b = p.app().run("text.create", json!({"x": 20, "y": 40, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(b, a, "the new text has the undone text's id");
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), b, |s| s.left_indent), [1.0], "Undo drops the unfinished value");
}

/// Undo and Redo drop the value, though they leave the same text selected with the same indent.
#[test]
fn an_unfinished_paragraph_value_is_dropped_by_undo_and_redo() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_spaced_texts();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("text.setFormat", json!({"ids": [a], "spaceAfter": 5})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    p.app().run("edit.undo", json!({})).unwrap();
    p.app().run("edit.redo", json!({})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_typing(&mut p);
    let app = p.app();
    assert_eq!(para_values(&app, a, |s| s.space_after), [5.0], "Redo restored the space after");
    assert_eq!(para_values(&app, a, |s| s.left_indent), [1.0], "Undo and Redo drop the unfinished value");
}

/// Canceling a preview that made text frees its id without a history restore, and drops the value,
/// though the text made and selected after it has the same id and indent.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_text_that_takes_a_canceled_previews_id() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let params = json!({"x": 20, "y": 40, "text": "Ab", "size": 12});
    app.session.begin_interaction("Type").unwrap();
    let first = app.session.preview("text.create", &params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.as_slice(), [NodeId(first)], "the previewed text is selected");
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Indent left margin");
    {
        let mut app = p.app();
        let st = app.session.active().unwrap();
        let (rollbacks, restores) = (st.rollbacks, st.history_restores);
        app.session.cancel_interaction().unwrap();
        let st = app.session.active().unwrap();
        assert!(st.rollbacks > rollbacks, "canceling the preview advances the rollback count");
        assert_eq!(st.history_restores, restores, "canceling the preview leaves the history restore count unchanged");
    }
    let second = p.app().run("text.create", params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(second, first, "the new text takes the canceled preview's id");
    p.app().run("select.set", json!({"ids": [second]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), second, |s| s.left_indent), [1.0], "the new text takes 1, not 3+1");
}

/// A caret in a paragraph that the typing in progress starts is in another paragraph than the text
/// before it, with Real-time Drawing off too.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_of_new_typing() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    let view = vectorcraft_engine::ViewInfo::default();
    app.session.tool_text("\nCd", view).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0, 0.0]);
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the new paragraph takes 1, not 3+1");
}

/// In a frame of threaded text, moving the caret into a paragraph of the typing in progress drops
/// the value.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_of_new_typing_in_threaded_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Ab", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": id, "rect": [200, 10, 150, 100]})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("\nCd", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0, 0.0]);
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the new paragraph takes 1, not 3+1");
}

/// In a frame of threaded text, applying the typing can reflow it to other frames, so while the
/// typing isn't in the document the Type tool's offsets are part of the paragraph target: moving
/// the caret within a paragraph of the typing changes the target.
#[test]
fn a_paragraph_target_follows_the_caret_during_unapplied_typing_in_threaded_text() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A", "size": 12, "area": {"width": 150, "height": 20}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let second = app.run("text.thread.add", json!({"from": id, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id, second], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    app.session.tool_text("\nB\nCd", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    crate::tests::synthetic::unapply_typing(&mut app);
    app.session.set_tool_option("select", &json!({"start": 5, "end": 5}));
    let target = super::super::character::paragraph_target(&app);
    app.session.set_tool_option("select", &json!({"start": 6, "end": 6}));
    assert_ne!(super::super::character::paragraph_target(&app), target, "the caret moved in threaded typing is another target");
}

/// When the typing's preview is not a text edit the panel can read, the stored text does not hold
/// the typing, so the Type tool's offsets are part of the paragraph target: moving the caret into
/// the typing changes the target, though the offsets fall in the same stored paragraph.
#[test]
fn a_paragraph_target_follows_the_caret_when_the_typing_preview_cannot_be_read() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("\nCd", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    crate::tests::synthetic::unapply_typing(&mut app);
    let unreadable = json!({"id": id, "start": 0, "end": 99, "runs": []});
    app.session.doc_mut().unwrap().interaction.as_mut().unwrap().preview = Some(("text.editRange".into(), unreadable));
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    let target = super::super::character::paragraph_target(&app);
    app.session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    assert_ne!(super::super::character::paragraph_target(&app), target, "the caret in the typing is another target");
}

/// Reflow that brings another paragraph to the same caret in threaded text drops the unfinished
/// value, though both paragraphs have the same space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_reflow() {
    use crate::tests::panel_harness::Panel;
    fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "spaceBefore": 0})).unwrap();
    assert_eq!(story_frame(&app, a).plain_text(), "A\n");
    assert_eq!(story_frame(&app, b).plain_text(), "B\nC");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": a, "start": 0, "end": 0, "insert": "The quick brown fox jumps over the lazy dog. "})).unwrap();
    assert!(!story_frame(&p.app(), a).plain_text().contains('\n'), "the first paragraph continues into the second frame");
    assert!(story_frame(&p.app(), b).plain_text().ends_with("A\nB\nC"));
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(b), 0, 0)), "the caret stays at the start of the second frame");
    finish_typing(&mut p);
    assert_eq!(story_frame(&p.app(), b).para_at(0).space_before, 1.0, "the paragraph now at the caret takes 1, not 3+1");
}

/// Reflow that brings an earlier paragraph with identical text to the same caret drops the
/// unfinished value, though the frame-local paragraph index, text hash and space before stay the same.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_reflow() {
    use crate::tests::panel_harness::Panel;
    fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "X\nX\nX\nZ", "size": 12, "area": {"width": 150, "height": 35}});
    let first = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let second = app.run("text.thread.add", json!({"from": first, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [first, second], "spaceBefore": 0})).unwrap();
    assert_eq!(story_frame(&app, first).plain_text(), "X\nX\n");
    assert_eq!(story_frame(&app, second).plain_text(), "X\nZ");
    app.run("select.set", json!({"ids": [second]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": second, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.setFormat", json!({"id": first, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(story_frame(&p.app(), first).plain_text(), "X\n");
    assert_eq!(story_frame(&p.app(), second).plain_text(), "X\nX\nZ");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(second), 0, 0)), "the caret stays at the start of the second frame");
    finish_typing(&mut p);
    assert_eq!(story_frame(&p.app(), second).para_at(0).space_before, 1.0, "the paragraph now at the caret takes 1, not 3+1");
}

/// Deleting text that brings another paragraph to the same caret drops the unfinished value,
/// though both paragraphs have the same index and space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_deleting_text() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    assert_eq!(para_values(&app, id, |s| s.space_before), [0.0, 0.0, 0.0]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    assert_eq!(frame(&p.app(), id).plain_text(), "B\nC");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2 in C");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0], "C takes 1, not 3+1, and B keeps 0");
}

/// Deleting text before the caret so that an identical paragraph takes the caret's place drops
/// a value typed and not yet committed.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_deleting_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nB\nC", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2 in the second B");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0, 0.0], "the second B takes 1, not 3+1");
}

/// Deleting text before the caret drops a value typed and not yet committed, even when the text
/// from the start of the story through the caret's paragraph reads the same afterward.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_an_identical_paragraph_after_an_edit_before_it() {
    use crate::tests::panel_harness::Panel;
    for (text, start, end, insert, caret, want) in [("X\nX\nX\nZ", 0, 2, "", 2, vec![0.0, 1.0, 0.0]), ("A\nB", 0, 0, "A\n", 0, vec![1.0, 0.0, 0.0])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 100}});
        let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": caret, "caret": caret}));
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        p.app().run("text.editRange", json!({"id": id, "start": start, "end": end, "insert": insert})).unwrap();
        assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), caret, caret)), "{text}: the caret stays");
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "{text}: the caret's paragraph takes 1, not 3+1");
    }
}

/// Two edits between panel draws that leave the story's text as it was, deleting the first
/// paragraph and typing an identical one back after the caret's, drop a value typed and not yet
/// committed: the caret is in another paragraph now.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_after_edits_that_cancel_out_in_the_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "X\nX\nX\nZ", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
    p.app().run("text.editRange", json!({"id": id, "start": 4, "end": 4, "insert": "X\n"})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 2, 2)), "the caret stays at byte 2");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [0.0, 1.0, 0.0, 0.0], "the caret's paragraph takes 1, not 3+1");
}

/// Two edits between panel draws after the caret's paragraph that leave the story's text as it was
/// keep a value typed and not yet committed: the text through the caret's paragraph never changed.
#[test]
fn an_unfinished_paragraph_value_survives_edits_after_its_paragraph_that_cancel_out_in_the_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 2, "end": 3, "insert": "C"})).unwrap();
    p.app().run("text.editRange", json!({"id": id, "start": 2, "end": 3, "insert": "B"})).unwrap();
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "the caret stays at byte 0");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [4.0, 0.0], "A takes 3+1 and B keeps 0");
    // Reading the story in the undo steps between the draws builds no lookup table in them.
    let app = p.app();
    let st = app.session.doc().unwrap();
    for e in &st.history.undo {
        assert!(!e.doc.has_lookup_cache(), "step {} keeps a lookup table", e.label);
    }
}

/// Edits between panel draws that replace the caret's paragraph with an identical one, mixed with
/// edits after it, and leave the story's text as it was, drop a value typed and not yet committed.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_replaced_paragraph_after_edits_that_cancel_out() {
    use crate::tests::panel_harness::Panel;
    // The story's text, the edits as (start, end, insert), and each paragraph's space before.
    type Case = (&'static str, &'static [(u64, u64, &'static str)], &'static [f64]);
    let cases: &[Case] = &[
        ("A\nB", &[(2, 3, "C"), (0, 0, "A\n"), (2, 4, ""), (2, 3, "B")], &[1.0, 0.0]),
        ("A\nB", &[(0, 3, "XYZ"), (0, 3, "A\nB")], &[1.0, 0.0]),
        ("A\nA\nB", &[(0, 5, "A\nC"), (0, 3, "A\nA\nB")], &[1.0, 0.0, 0.0]),
    ];
    for &(text, edits, want) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 100}});
        let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
        let mut p = Panel::new(app, show);
        type_unfinished(&mut p, "Add space before paragraph");
        for &(start, end, insert) in edits {
            p.app().run("text.editRange", json!({"id": id, "start": start, "end": end, "insert": insert})).unwrap();
        }
        assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "{edits:?}: the caret stays at byte 0");
        finish_typing(&mut p);
        assert_eq!(para_values(&p.app(), id, |s| s.space_before), want, "{edits:?}: the first paragraph takes 1, not 3+1");
    }
}

/// Inserting text that brings another paragraph to the same caret drops the unfinished value,
/// though both paragraphs have the same index and space before.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_another_paragraph_after_inserting_text() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [id], "spaceBefore": 0})).unwrap();
    assert_eq!(para_values(&app, id, |s| s.space_before), [0.0, 0.0]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "New\n"})).unwrap();
    assert_eq!(frame(&p.app(), id).plain_text(), "New\nA\nB");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(id), 0, 0)), "the caret stays at byte 0 in New");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, |s| s.space_before), [1.0, 0.0, 0.0], "New takes 1, not 3+1, and A and B keep 0");
}

/// Space after that moves a later paragraph to the next frame keeps the edited paragraph's target.
#[test]
fn a_paragraph_target_survives_space_after_reflow_in_threaded_text() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 35}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(frame(&app, a).plain_text(), "A\nB\n");
    assert_eq!(frame(&app, b).plain_text(), "C");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    let target = super::super::character::paragraph_target(&app);
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(frame(&app, a).plain_text(), "A\n");
    assert_eq!(frame(&app, b).plain_text(), "B\nC");
    assert_eq!(super::super::character::paragraph_target(&app), target, "space after keeps the same paragraph target");
}

/// Reflow that moves an earlier paragraph into the caret's frame keeps the target of the
/// paragraph the caret is in.
#[test]
fn a_paragraph_target_survives_an_earlier_paragraph_reflowing_into_the_frame() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nCDEF", "size": 12, "area": {"width": 150, "height": 35}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(frame(&app, b).plain_text(), "CDEF");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    let target = super::super::character::paragraph_target(&app);
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(frame(&app, b).plain_text(), "B\nCDEF");
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 2, "caret": 2}));
    assert_eq!(super::super::character::paragraph_target(&app), target, "the caret still targets CDEF");
}

/// Reflow that moves the caret's paragraph into the next frame keeps its target, and moving the
/// caret to another paragraph of that frame changes it.
#[test]
fn a_paragraph_target_survives_its_paragraph_reflowing_into_the_next_frame() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nCDEF", "size": 12, "area": {"width": 150, "height": 35}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(frame(&app, a).plain_text(), "A\nB\n");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 2, "caret": 2}));
    let target = super::super::character::paragraph_target(&app);
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(frame(&app, b).plain_text(), "B\nCDEF");
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    assert_eq!(super::super::character::paragraph_target(&app), target, "the caret still targets B");
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 2, "caret": 2}));
    assert_ne!(super::super::character::paragraph_target(&app), target, "a caret in CDEF targets another paragraph");
}

/// With the whole story targeted, inserting a paragraph changes the target, and reflow that only
/// moves unchanged text between the story's frames does not.
#[test]
fn a_story_paragraph_target_follows_the_story_text_and_not_its_frame_breaks() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "A\nB\nC", "size": 12, "area": {"width": 150, "height": 35}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    let story = |app: &VectorcraftApp| {
        let target = super::super::character::paragraph_target(app);
        assert!(matches!(target, Some((.., super::super::character::FormatTarget::Story(_)))), "the whole story is targeted");
        target
    };
    let target = story(&app);
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "spaceAfter": 30})).unwrap();
    assert_eq!(frame(&app, b).plain_text(), "B\nC");
    assert_eq!(story(&app), target, "reflow between frames keeps the story target");
    app.run("text.editRange", json!({"id": b, "start": 0, "end": 0, "insert": "New\n"})).unwrap();
    assert_ne!(story(&app), target, "an inserted paragraph is another story target");
}

/// An indent change that reflows a paragraph into the next frame keeps the edited paragraph's target.
#[test]
fn a_paragraph_target_survives_indent_reflow_in_threaded_text() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let text = "The quick brown fox jumps over the lazy dog. ".repeat(3);
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    let before = frame(&app, a).plain_text();
    assert!(!before.is_empty() && !before.contains('\n'), "the first frame ends inside the paragraph");
    assert!(!frame(&app, b).plain_text().is_empty(), "the paragraph continues into the second frame");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    let target = super::super::character::paragraph_target(&app);
    assert!(target.is_some());
    app.run("text.setFormat", json!({"id": a, "start": 0, "end": 0, "leftIndent": 60})).unwrap();
    let after = frame(&app, a).plain_text();
    assert_ne!(after, before, "the indent change reflows the first frame's text");
    assert!(after.len() < before.len(), "less of the paragraph fits in the first frame");
    assert_eq!(
        super::super::character::paragraph_target(&app),
        target,
        "an indent change that reflows the paragraph keeps the same paragraph target"
    );
}

/// An indent or spacing change that reflows a paragraph begun in the previous frame keeps the
/// target of a caret in the frame that holds the paragraph's continuation.
#[test]
fn a_paragraph_target_survives_reflow_in_the_continuation_frame() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    // Space before does not apply to a story's first paragraph, so the spacing case puts a short
    // paragraph first.
    for (lead, height, key, value) in [("", 20, "leftIndent", 60), ("A\n", 40, "spaceBefore", 12)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
        let text = format!("{lead}{}", "The quick brown fox jumps over the lazy dog. ".repeat(3));
        let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": height}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
        let first = frame(&app, a).plain_text();
        assert!(first.len() > lead.len() && first.starts_with(lead), "the paragraph begins in the first frame");
        let before = frame(&app, b).plain_text();
        assert!(!before.is_empty(), "the paragraph continues into the second frame");
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
        let target = super::super::character::paragraph_target(&app);
        assert!(target.is_some());
        app.run("text.setFormat", json!({"id": b, key: value})).unwrap();
        assert_ne!(frame(&app, b).plain_text(), before, "the {key} change reflows the second frame's text");
        assert_eq!(
            super::super::character::paragraph_target(&app),
            target,
            "a {key} change that reflows the paragraph keeps the continuation frame's paragraph target"
        );
    }
}

/// A change to the earlier frame's part of a paragraph that continues into the edited frame changes
/// the target of a caret in a later paragraph of that frame, as any edit before the targeted
/// paragraphs does: the edit can bring an identical paragraph to the caret.
#[test]
fn a_paragraph_target_follows_an_untargeted_continuation_in_the_previous_frame() {
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let text = format!("{}\nNext", "The quick brown fox jumps over the lazy dog. ".repeat(3));
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    let first = frame(&app, a).plain_text();
    let start = first.find("quick").unwrap();
    let continuation = frame(&app, b).plain_text();
    let next = continuation.find("Next").unwrap();
    assert!(first.contains("quick") && !first.contains('\n'), "the first frame holds words of the first paragraph");
    assert!(
        continuation[..next].trim_end_matches('\n').chars().any(char::is_alphabetic),
        "the second frame starts with words of the first paragraph's continuation, not only its newline"
    );
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": next, "caret": next}));
    let target = super::super::character::paragraph_target(&app);
    assert!(target.is_some());
    app.run("text.editRange", json!({"id": a, "start": start, "end": start + "quick".len(), "insert": "quiet"})).unwrap();
    assert_ne!(frame(&app, a).plain_text(), first, "the first frame's text changes");
    assert_eq!(frame(&app, b).plain_text(), continuation, "the second frame's text stays byte-identical");
    assert_ne!(
        super::super::character::paragraph_target(&app),
        target,
        "a change to the text before the targeted paragraph, in the previous frame, changes the paragraph target"
    );
}

/// Changing a paragraph only in its second frame drops the unfinished value while the first
/// frame's text and caret stay the same.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_changed_in_the_next_frame() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let text = "The quick brown fox jumps over the lazy dog. ".repeat(3);
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "spaceBefore": 0})).unwrap();
    let before = frame(&app, a).plain_text();
    assert!(!before.is_empty() && !before.contains('\n'), "the first frame ends inside the original paragraph");
    let continuation = frame(&app, b).plain_text();
    let start = continuation.rfind("lazy dog").unwrap();
    assert!(start > 0, "the changed words lie inside the second frame");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    let target = super::super::character::paragraph_target(&app);
    assert!(target.is_some());
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": b, "start": start, "end": start + "lazy dog".len(), "insert": "calm cat"})).unwrap();
    assert_eq!(frame(&p.app(), a).plain_text(), before, "the first frame's text stays byte-identical");
    assert_ne!(frame(&p.app(), b).plain_text(), continuation, "the paragraph changes in the second frame");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(a), 0, 0)), "the caret stays at byte 0");
    assert_ne!(super::super::character::paragraph_target(&p.app()), target, "a paragraph that changes in the next frame is another target");
    finish_typing(&mut p);
    assert_eq!(frame(&p.app(), a).para_at(0).space_before, 1.0, "the changed paragraph takes 1, not 3+1");
}

/// Changing a paragraph only in its previous frame drops the unfinished value while the edited
/// frame's text and caret stay the same.
#[test]
fn an_unfinished_paragraph_value_does_not_reach_a_paragraph_changed_in_the_previous_frame() {
    use crate::tests::panel_harness::Panel;
    fn frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
        match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => (**t).clone(),
            _ => panic!("not text"),
        }
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let text = "The quick brown fox jumps over the lazy dog. ".repeat(3);
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "spaceBefore": 0})).unwrap();
    let first = frame(&app, a).plain_text();
    assert!(!first.is_empty() && !first.contains('\n'), "the first frame ends inside the original paragraph");
    let start = first.find("quick").unwrap();
    let continuation = frame(&app, b).plain_text();
    assert!(!continuation.is_empty(), "the paragraph continues into the second frame");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    let target = super::super::character::paragraph_target(&app);
    assert!(target.is_some());
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().run("text.editRange", json!({"id": a, "start": start, "end": start + "quick".len(), "insert": "quiet"})).unwrap();
    assert_ne!(frame(&p.app(), a).plain_text(), first, "the paragraph changes in the first frame");
    assert_eq!(frame(&p.app(), b).plain_text(), continuation, "the second frame's text stays byte-identical");
    assert_eq!(super::super::character::text_editing(&p.app()), Some((NodeId(b), 0, 0)), "the caret stays at byte 0");
    assert_ne!(super::super::character::paragraph_target(&p.app()), target, "a paragraph that changes in the previous frame is another target");
    finish_typing(&mut p);
    assert_eq!(frame(&p.app(), b).para_at(0).space_before, 1.0, "the changed paragraph takes 1, not 3+1");
}

/// Replacing the typing in progress with a newline in threaded text drops a paragraph field's unfinished
/// value when the caret enters another paragraph at the same byte offset.
#[test]
fn an_unfinished_paragraph_value_does_not_follow_a_newline_at_the_same_offset_in_threaded_text() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "AbCd", "size": 12, "area": {"width": 150, "height": 100}});
    let id = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": id, "rect": [200, 10, 150, 100]})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("x", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&app, id, before), [0.0]);
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    p.app().session.set_tool_option("select", &json!({"start": 2, "end": 3}));
    p.app().session.tool_text("\n", vectorcraft_engine::ViewInfo::default()).unwrap();
    p.app().session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 1.0], "the second paragraph takes 1, not 3+1");
}

/// A value typed for a paragraph of typing not in the document yet stays when the typing is applied:
/// the caret is in the same paragraph before and after.
#[test]
fn an_unfinished_paragraph_value_survives_its_typing_being_applied() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    app.session.tool_text("\nCd", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    crate::tests::synthetic::unapply_typing(&mut app);
    app.session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Add space before paragraph");
    super::super::character::end_typing(&mut p.app());
    let before = |s: &ParaStyle| s.space_before;
    assert_eq!(para_values(&p.app(), id, before), [0.0, 0.0], "the typing is applied");
    finish_typing(&mut p);
    assert_eq!(para_values(&p.app(), id, before), [0.0, 4.0], "applying the typing keeps 3+");
}
