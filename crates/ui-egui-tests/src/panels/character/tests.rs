use super::*;
use vectorcraft_doc::{CharStyle, NodeId, NodeKind};
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/character/tests.rs");

/// A final empty paragraph counts: with the object selected, its Auto Leading differing from
/// the paragraph before it shows Leading as mixed.
#[test]
fn leading_field_counts_the_final_empty_paragraph() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "One\n", "size": 10})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert!((shared_leading(&app).unwrap() - 12.0).abs() < 1e-9);
    app.run("text.setFormat", json!({"autoLeading": 200, "start": 4, "end": 4})).unwrap();
    assert_eq!(shared_leading(&app), None, "the empty last paragraph differs");
}

/// The Leading field shows the Auto leading the characters are set with, their paragraph's Auto
/// Leading share (120% by default) of their em size: 20 pt type measuring a 0.7 em cap height
/// is set at 20 / 0.7 pt. Paragraphs whose Auto leading differs show a blank field, and an
/// explicit leading shows as it is.
#[test]
fn leading_shows_the_auto_leading_of_the_em_size() {
    use vectorcraft_text::test_fonts::{HEIGHT_CAP, HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Hx", "size": 20, "font": HEIGHT_FAMILY})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let near = |l: Option<f64>, want: f64| l.is_some_and(|l| (l - want).abs() < 1e-9);
    assert!(near(shared_leading(&app), 24.0), "{:?}", shared_leading(&app));
    app.run("text.setFormat", json!({"fontHeightReference": "capHeight"})).unwrap();
    let cap = f64::from(HEIGHT_CAP) / 1000.0;
    assert!(near(shared_leading(&app), 1.2 * 20.0 / cap), "{:?}", shared_leading(&app));
    app.run("text.setFormat", json!({"autoLeading": 150})).unwrap();
    assert!(near(shared_leading(&app), 1.5 * 20.0 / cap), "{:?}", shared_leading(&app));
    // The second paragraph ends in a two-byte character.
    let two = app.run("text.create", json!({"x": 20, "y": 120, "text": "Hx\nHé", "size": 20, "font": HEIGHT_FAMILY})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [two]})).unwrap();
    assert!(near(shared_leading(&app), 24.0), "{:?}", shared_leading(&app));
    app.run("text.setFormat", json!({"id": two, "start": 3, "end": 6, "autoLeading": 150})).unwrap();
    assert_eq!(shared_leading(&app), None, "the second paragraph's Auto leading is 30 pt");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("text.setStyle", json!({"leading": 30})).unwrap();
    assert!(near(shared_leading(&app), 30.0), "{:?}", shared_leading(&app));
}

/// An inline graphic keeps its size whatever the font height reference, so the Leading field
/// shows 120% of that size for it: blank for 20 pt Cap Height type with a graphic in it, and
/// 24 pt for the graphic alone.
#[test]
fn leading_of_an_inline_graphic_follows_its_own_size() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("shape.ellipse", json!({"x": 200, "y": 150, "width": 10, "height": 10})).unwrap();
    app.run("symbol.new", json!({"name": "Dot"})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Hx", "size": 20, "font": HEIGHT_FAMILY})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.run("text.insertInline", json!({"id": id, "at": 2, "symbol": "Dot"})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 5, "fontHeightReference": "capHeight"})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 5}));
    assert_eq!(shared_leading(&app), None, "the type is set with 34.3 pt Auto leading and the graphic with 24 pt");
    app.session.set_tool_option("select", &json!({"start": 2, "end": 5}));
    assert_eq!(text_editing(&app).map(|(_, a, b)| (a, b)), Some((2, 5)));
    let shown = shared_leading(&app);
    assert!(shown.is_some_and(|l| (l - 24.0).abs() < 1e-9), "{shown:?}");
}

/// A selected text object that ends in a line break has an empty last paragraph, which the
/// Leading field takes in; a Type tool selection of all the text does not.
#[test]
fn leading_of_a_whole_object_takes_in_the_empty_last_paragraph() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Ab\n", "size": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let near = |l: Option<f64>, want: f64| l.is_some_and(|l| (l - want).abs() < 1e-9);
    assert!(near(shared_leading(&app), 24.0), "{:?}", shared_leading(&app));
    app.run("text.setFormat", json!({"id": id, "start": 3, "end": 3, "autoLeading": 150})).unwrap();
    assert_eq!(shared_leading(&app), None, "the empty last paragraph's Auto leading is 30 pt");
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 3}));
    assert_eq!(text_editing(&app).map(|(_, a, b)| (a, b)), Some((0, 3)));
    assert!(near(shared_leading(&app), 24.0), "a line break belongs to the paragraph it ends: {:?}", shared_leading(&app));
}

/// With the Type tool, the Leading field shows the Auto leading of the paragraphs the selection
/// covers (a line break belongs to the paragraph it ends), and at a caret that of the caret's
/// paragraph.
#[test]
fn leading_follows_the_paragraphs_the_type_tool_selection_covers() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    // é is two bytes, 4..6.
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Ab\nCé", "size": 20})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 3, "end": 6, "autoLeading": 150})).unwrap();
    let ranges = [((0, 2), Some(24.0)), ((0, 3), Some(24.0)), ((3, 6), Some(30.0)), ((1, 4), None), ((1, 6), None), ((4, 4), Some(30.0))];
    for ((start, end), want) in ranges {
        app.session.set_tool_option("select", &json!({"start": start, "end": end}));
        assert_eq!(text_editing(&app).map(|(_, a, b)| (a, b)), Some((start, end)));
        let shown = shared_leading(&app);
        assert_eq!(shown.is_some(), want.is_some(), "{start}..{end}: {shown:?}");
        assert!(shown.zip(want).is_none_or(|(l, w)| (l - w).abs() < 1e-9), "{start}..{end}: {shown:?}");
    }
}

fn pick_leading(panel: &mut crate::tests::panel_harness::Panel, entry: &str) {
    panel.focus("Leading");
    panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
    panel.click_role(entry, craft::ui::contract::Role::LIST_BOX_OPTION);
}

/// Area type with Dynamic Text (Block) on: a leading typed into the Leading field moves the
/// frame's Line Gap, so the field then shows the leading typed and the lines are spaced by it.
#[test]
fn leading_typed_with_block_on_moves_the_line_gap() {
    use crate::tests::panel_harness::Panel;
    let (app, id) = block_app();
    let size = block_text(&app, id).runs[0].style.size;
    let mut panel = Panel::new(app, show);
    panel.type_into("Leading", "200");
    let app = panel.app();
    let t = block_text(&app, id);
    assert!((t.area.line_gap - (200.0 - size)).abs() < 1e-6, "line gap {} for size {size}", t.area.line_gap);
    assert!(shared_leading(&app).is_some_and(|l| (l - 200.0).abs() < 1e-6), "the field shows {:?}", shared_leading(&app));
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!((lay.lines[1].baseline - lay.lines[0].baseline - 200.0).abs() < 1e-6, "the lines are 200 pt apart");
}

/// The Properties panel's Leading field does the same on Block text.
#[test]
fn leading_typed_in_properties_with_block_on_moves_the_line_gap() {
    use crate::tests::panel_harness::Panel;
    let (app, id) = block_app();
    let size = block_text(&app, id).runs[0].style.size;
    let mut panel = Panel::new(app, super::super::properties::show);
    panel.type_into("Leading", "150");
    let t = block_text(&panel.app(), id);
    assert!((t.area.line_gap - (150.0 - size)).abs() < 1e-6, "line gap {} for size {size}", t.area.line_gap);
}

/// A pick from the Leading field's list on Block text: a preset, then Auto, each moves the Line Gap.
#[test]
fn leading_picked_from_the_list_with_block_on_moves_the_line_gap() {
    use crate::tests::panel_harness::Panel;
    let (app, id) = block_app();
    let size = block_text(&app, id).runs[0].style.size;
    let preset = vectorcraft_doc::Unit::Points.format(72.0);
    let mut panel = Panel::new(app, show);
    pick_leading(&mut panel, &preset);
    let gap = block_text(&panel.app(), id).area.line_gap;
    assert!((gap - (72.0 - size)).abs() < 1e-6, "{preset}: line gap {gap} for size {size}");
    pick_leading(&mut panel, tl!("Auto"));
    let gap = block_text(&panel.app(), id).area.line_gap;
    assert!(gap > 0.0 && gap < size * 0.5, "Auto: line gap {gap} for size {size}");
}

/// A number field of the character controls, by name, and the attribute of a character it sets.
type CharacterField = (&'static str, fn(&CharStyle) -> f64);

/// The Character panel's number fields with its options and the East Asian and Middle Eastern
/// options shown. Properties shows the first four.
const CHARACTER_FIELDS: &[CharacterField] = &[
    ("Font size", |s| s.size),
    ("Leading", |s| s.leading.unwrap_or(0.0)),
    ("Kerning", |s| s.kerning.unwrap_or(0.0)),
    ("Tracking", |s| s.tracking),
    ("Vertical scale", |s| s.v_scale),
    ("Horizontal scale", |s| s.h_scale),
    ("Baseline shift", |s| s.baseline_shift),
    ("Rotation", |s| s.rotation),
    ("Insert Aki Left", |s| s.aki_left),
    ("Insert Aki Right", |s| s.aki_right),
    ("Tsume", |s| s.tsume),
    ("Horizontal Diacritic Position", |s| s.diacritic_horizontal),
    ("Vertical Diacritic Position", |s| s.diacritic_vertical),
];

/// A panel that shows the character controls: its name, how it draws and the fields it shows.
type CharacterDraw = (&'static str, fn(&mut VectorcraftApp, &mut egui::Ui), &'static [CharacterField]);

/// The Character panel and Properties with the fields each shows.
fn character_draws() -> [CharacterDraw; 2] {
    [("Character", show, CHARACTER_FIELDS), ("Properties", super::super::properties::show, &CHARACTER_FIELDS[..4])]
}

/// A document with two text objects, `Ab` and `Cd`, at 12 pt with a leading of 20 pt and a tracking
/// of 10, and the East Asian and Middle Eastern options shown.
fn two_styled_texts() -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.session.prefs.show_indic_options = true;
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.create", json!({"x": 20, "y": 140, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setStyle", json!({"ids": [a, b], "leading": 20, "tracking": 10})).unwrap();
    (app, a, b)
}

/// The number fields of the Character panel and Properties keep a value typed and not yet committed
/// while the text it was typed for stays selected, and drop it when other text with the same value
/// is selected.
#[test]
fn an_unfinished_character_value_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    for (panel, draw, fields) in character_draws() {
        for &(name, read) in fields {
            let (mut app, a, b) = two_styled_texts();
            let before = run_values(&app, a, read);
            app.run("select.set", json!({"ids": [a]})).unwrap();
            let mut p = Panel::new(app, draw);
            type_unfinished(&mut p, name);
            finish_typing(&mut p);
            assert_eq!(run_values(&p.app(), a, read), [("Ab".to_string(), 4.0)], "{panel} {name}: an unchanged selection keeps 3+");
            p.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(run_values(&p.app(), a, read), before, "{panel} {name}: undone");

            type_unfinished(&mut p, name);
            p.app().run("select.set", json!({"ids": [b]})).unwrap();
            finish_typing(&mut p);
            let app = p.app();
            assert_eq!(
                (run_values(&app, a, read), run_values(&app, b, read)),
                (before, vec![("Cd".to_string(), 1.0)]),
                "{panel} {name}: b takes 1, not 3+1"
            );
        }
    }
}

/// While the Type tool edits text, a value typed into the Character panel belongs to the selected
/// characters: another range in the same text drops it.
#[test]
fn an_unfinished_character_value_does_not_reach_another_text_range() {
    use crate::tests::panel_harness::Panel;
    for (panel, draw, _) in character_draws() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Abcd", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        let mut p = Panel::new(app, draw);
        type_unfinished(&mut p, "Tracking");
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
        finish_typing(&mut p);
        let want = vec![("Ab".to_string(), 0.0), ("cd".to_string(), 1.0)];
        assert_eq!(run_values(&p.app(), id, |s| s.tracking), want, "{panel}: the second range takes 1, not 3+1");
    }
}

/// While the Type tool edits text, a range dragged over the whole text and Select All select the same
/// characters, so a value typed with one selected is kept when the other replaces it.
#[test]
fn an_unfinished_character_value_survives_select_all_over_the_same_characters() {
    use crate::tests::panel_harness::Panel;
    for (panel, draw, _) in character_draws() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Abcd", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 4}));
        let mut p = Panel::new(app, draw);
        type_unfinished(&mut p, "Tracking");
        p.app().run("select.all", json!({})).unwrap();
        finish_typing(&mut p);
        assert_eq!(run_values(&p.app(), id, |s| s.tracking), [("Abcd".to_string(), 4.0)], "{panel}: Select All keeps 3+");
    }
}

/// At a caret the Kerning field sets the pair at the caret, so a value typed there does not reach
/// the pair at another caret position in the same text, though both pairs have the same kerning.
#[test]
fn an_unfinished_kerning_does_not_reach_another_caret_position() {
    use crate::tests::panel_harness::Panel;
    for (panel, draw, _) in character_draws() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Abcd", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "kerning": 10})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        let mut p = Panel::new(app, draw);
        type_unfinished(&mut p, "Kerning");
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 3, "caret": 3}));
        finish_typing(&mut p);
        let kernings: Vec<f64> = run_values(&p.app(), id, |s| s.kerning.unwrap_or(0.0)).into_iter().map(|(_, k)| k).collect();
        assert!(kernings.contains(&1.0) && !kernings.contains(&4.0), "{panel}: the pair at the second caret takes 1, not 3+1: {kernings:?}");
    }
}

/// Another document whose text has the same id and tracking drops the value.
#[test]
fn an_unfinished_character_value_does_not_reach_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_styled_texts();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let other = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(other, a, "both documents' texts have the same id");
    app.run("text.setStyle", json!({"ids": [a], "tracking": 10})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    finish_typing(&mut p);
    let tracking = |s: &CharStyle| s.tracking;
    let second = run_values(&p.app(), a, tracking);
    p.app().run("document.activate", json!({"index": 0})).unwrap();
    let first = run_values(&p.app(), a, tracking);
    assert_eq!((first, second), (vec![("Ab".to_string(), 10.0)], vec![("Ab".to_string(), 1.0)]), "the other document takes 1");
}

/// File › Revert drops the value, though the restored text has the same id and tracking.
#[test]
fn an_unfinished_character_value_is_dropped_by_file_revert() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_styled_texts();
    let dir = vectorcraft_testkit::TempDir::new("character-value-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Type.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the text as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(run_values(&p.app(), a, |s| s.tracking), [("Ab".to_string(), 1.0)], "Revert drops the unfinished value");
}

/// Undo drops the value, though the text it takes away and the text made and selected after it
/// have the same id and tracking.
#[test]
fn an_unfinished_character_value_is_dropped_by_undo() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
    p.app().run("edit.undo", json!({})).unwrap();
    let b = p.app().run("text.create", json!({"x": 20, "y": 40, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(b, a, "the new text has the undone text's id");
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    finish_typing(&mut p);
    assert_eq!(run_values(&p.app(), b, |s| s.tracking), [("Cd".to_string(), 1.0)], "Undo drops the unfinished value");
}

/// Canceling a preview that made text frees its id without a history restore, and drops the value,
/// though the text made and selected after it has the same id and tracking.
#[test]
fn an_unfinished_character_value_does_not_reach_text_that_takes_a_canceled_previews_id() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let params = json!({"x": 20, "y": 40, "text": "Ab", "size": 12});
    app.session.begin_interaction("Type").unwrap();
    let first = app.session.preview("text.create", &params).unwrap()["id"].as_u64().unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.as_slice(), [NodeId(first)], "the previewed text is selected");
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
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
    assert_eq!(run_values(&p.app(), second, |s| s.tracking), [("Ab".to_string(), 1.0)], "the new text takes 1, not 3+1");
}

/// A Type tool range that reaches into the typing in progress is another range than the text it
/// starts in, with Real-time Drawing off too.
#[test]
fn an_unfinished_character_value_does_not_reach_a_range_with_new_typing() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx().clone().unwrap();
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("Cd".into())]);
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let tracking = |s: &CharStyle| s.tracking;
    assert_eq!(run_values(&app, id, tracking), [("AbCd".to_string(), 0.0)]);
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
    p.app().session.set_tool_option("select", &json!({"start": 0, "end": 4}));
    finish_typing(&mut p);
    assert_eq!(run_values(&p.app(), id, tracking), [("AbCd".to_string(), 1.0)], "the longer range takes 1, not 3+1");
}

/// A variable font with an `opsz` axis shows its Optical size slider and numeric field with the
/// selected instance's value in both the Character panel and Properties panel, and editing it sets
/// `fontAxes.opsz` without disturbing the other axes.
#[test]
fn variable_font_popover_shows_and_edits_optical_size() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_text::test_fonts::{OPTICAL_SIZE_FAMILY, optical_size_font};
    vectorcraft_text::FontDb::global().add_font(optical_size_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 80, "text": "Opt", "font": OPTICAL_SIZE_FAMILY, "style": "10pt Bold"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();

    // Properties panel shows the same Character controls and Variable Font popover.
    let mut props = Panel::new(app, crate::panels::properties::show);
    props.click("Variable Font");
    assert!(props.shows_role("Optical size", Role::SLIDER), "Properties Variable Font popover shows the Optical size slider");
    assert!(props.shows_role("Optical size", Role::SPIN_BUTTON), "Properties Variable Font popover shows the Optical size field");
    assert_eq!(props.numeric_role("Optical size", Role::SPIN_BUTTON).and_then(|n| n.value), Some(10.0));

    // Character panel shows Optical size and commits an edit to `fontAxes.opsz` alone.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 80, "text": "Opt", "font": OPTICAL_SIZE_FAMILY, "style": "10pt Bold"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click("Variable Font");
    assert!(p.shows_role("Optical size", Role::SLIDER), "Character Variable Font popover shows the Optical size slider");
    assert_eq!(p.numeric_role("Optical size", Role::SPIN_BUTTON).and_then(|n| n.value), Some(10.0));
    assert_eq!(p.numeric_role("Weight", Role::SPIN_BUTTON).and_then(|n| n.value), Some(700.0));
    p.click_role("Optical size", Role::SPIN_BUTTON);
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("24");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
    let axes = story_frame(&p.app(), id).runs[0].style.font_axes.clone();
    assert_eq!(axes.get("opsz").copied(), Some(24.0), "editing Optical size sets fontAxes.opsz");
    assert_eq!(axes.get("wght").copied(), None, "other axes keep the instance's setting");
    assert_eq!(p.numeric_role("Optical size", Role::SPIN_BUTTON).and_then(|n| n.value), Some(24.0));
}

/// The number fields of the Variable Font popover keep a value typed and not yet committed while the
/// text it was typed for stays selected, and drop it when other text with the same settings is
/// selected.
#[test]
fn an_unfinished_axis_value_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    // (field, axis tag, typed before the selection changes, typed after it, the value of both typed together,
    // a value typed whole afterward)
    for (name, tag, first, rest, joined, whole) in [("Weight", "wght", "5", "50", 550.0, 600.0), ("Width", "wdth", "8", "0", 80.0, 90.0)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.create", json!({"x": 20, "y": 140, "text": "Cd", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
        let axis = |app: &VectorcraftApp, id: u64| story_frame(app, id).runs.iter().map(|r| r.style.font_axes.get(tag).copied()).collect::<Vec<_>>();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, show);
        p.click("Variable Font");
        let type_first = |p: &mut Panel| {
            p.click_role(name, Role::SPIN_BUTTON);
            p.key(egui::Key::A, egui::Modifiers::COMMAND);
            p.type_text(first);
        };
        let finish = |p: &mut Panel| {
            p.frame();
            p.type_text(rest);
            p.key(egui::Key::Enter, egui::Modifiers::NONE);
        };
        type_first(&mut p);
        finish(&mut p);
        assert_eq!(axis(&p.app(), a), [Some(joined)], "{name}: an unchanged selection keeps {first}");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(axis(&p.app(), a), [None], "{name}: undone");

        type_first(&mut p);
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        finish(&mut p);
        {
            let app = p.app();
            assert_eq!(axis(&app, a), [None], "{name}: a is untouched");
            assert!(axis(&app, b) != [Some(joined)], "{name}: b took {first}{rest}, the value begun for a: {:?}", axis(&app, b));
        }
        // The popover stays open and the field keeps the focus: a value typed now goes to b.
        p.key(egui::Key::A, egui::Modifiers::COMMAND);
        p.type_text(&whole.to_string());
        p.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(axis(&p.app(), b), [Some(whole)], "{name}: the field still takes typing for b");

        // Enter alone after the selection changes commits nothing to the newly selected text.
        let c = p.app().run("text.create", json!({"x": 20, "y": 240, "text": "Ef", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
        p.app().run("select.set", json!({"ids": [a]})).unwrap();
        p.frame();
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(egui::Key::A, egui::Modifiers::COMMAND);
        p.type_text(&whole.to_string());
        p.app().run("select.set", json!({"ids": [c]})).unwrap();
        p.frame();
        p.key(egui::Key::Enter, egui::Modifiers::NONE);
        let app = p.app();
        assert_eq!((axis(&app, a), axis(&app, c)), (vec![None], vec![None]), "{name}: Enter after the change commits nothing");
    }
}

/// Discard Empty Type drops a value typed and not yet committed in the Variable Font popover when it
/// takes back the step that made the empty text, though the text made and selected after it has the
/// same id and the same settings.
#[test]
fn an_unfinished_axis_value_is_dropped_by_discard_empty_type() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    for (name, tag, typed) in [("Weight", "wght", "600"), ("Width", "wdth", "90")] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, show);
        p.click("Variable Font");
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(egui::Key::A, egui::Modifiers::COMMAND);
        p.type_text(typed);
        p.app().run("text.discardEmpty", json!({"id": a})).unwrap();
        let b = p.app().run("text.create", json!({"x": 20, "y": 140, "text": "Gh", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(b, a, "{name}: the new text has the discarded text's id");
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        p.frame();
        p.key(egui::Key::Enter, egui::Modifiers::NONE);
        let axis = story_frame(&p.app(), b).runs.iter().map(|r| r.style.font_axes.get(tag).copied()).collect::<Vec<_>>();
        assert_eq!(axis, [None], "{name}: Discard Empty Type drops the unfinished {typed}");
    }
}

/// Superscript, Subscript and Underline decide from the text with the typing in progress, with
/// Real-time Drawing off too: after a Backspace takes out the one plain character, the rest is
/// all superscript (or underlined), so a press turns it off.
#[test]
fn superscript_and_underline_decide_from_the_text_with_the_typing() {
    for (command, set, off) in
        [("type.superscript", json!({"position": "superscript"}), json!("normal")), ("type.underline", json!({"underline": true}), json!(false))]
    {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "x2", "size": 12})).unwrap()["id"].clone();
        let mut range = set.clone();
        range["id"] = id.clone();
        range["start"] = json!(1);
        range["end"] = json!(2);
        app.run("text.setRangeStyle", range).unwrap();
        app.run("select.set", json!({"ids": [id.clone()]})).unwrap();
        app.select_tool("type");
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
        let mut app = crate::testing::windowed(app);
        let ctx = app.ui_ctx().clone().unwrap();
        let backspace =
            |pressed| egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        // The keymap builds in the first pass.
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![backspace(true), backspace(false)]);
        assert_eq!(app.session.tool_options()["typing"], json!(true), "{command}");
        let node = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
            NodeKind::Text(t) => (t.plain_text(), t.runs.iter().map(|r| (r.style.position.id(), r.style.underline)).collect::<Vec<_>>()),
            _ => panic!("text"),
        };
        assert_eq!(node(&app).0, "2", "{command}: the Backspace takes out the first character");
        assert_eq!(app.run(command, json!({})).unwrap(), off, "{command}");
        assert_eq!(node(&app), ("2".to_string(), vec![("normal", false)]), "{command}");
    }
}

/// The Overhang checkbox keeps its whole label in a narrow panel and in a wide one.
#[test]
fn ruby_overhang_label_is_whole_at_every_width() {
    use crate::tests::panel_harness::Panel;
    for width in [200.0, 300.0, 420.0] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.show_east_asian_options = true;
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字です", "size": 12})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(width, 1200.0));
        panel.frame();
        panel.frame();
        panel.assert_whole(&["Overhang"], width);
    }
}

/// The reading typed into the panel is applied to the selected text through `type.ruby`, shown
/// as applied, and removable again; Undo brings it back (one step per action).
#[test]
fn ruby_panel_applies_and_removes_the_reading() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字です", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    for name in ["Ruby", "Reading:", "Position:", "Align:", "Size:", "Overhang", "Apply", "Remove"] {
        assert!(panel.shows(name), "`{name}` not drawn");
    }
    assert_eq!(panel.value("Position:").as_deref(), Some("Above"), "the default position");
    assert_eq!(panel.value("Align:").as_deref(), Some("Center"), "the default align");
    // Type the reading into its field, then Apply.
    panel.type_into("Reading:", "かんじ");
    panel.click("Apply");
    let ruby = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.clone(),
        _ => panic!("text"),
    };
    let r = ruby(&panel.app());
    assert_eq!((r.len(), r[0].start, r[0].end, r[0].text.as_str()), (1, 0, 12, "かんじ"), "the whole selected text (12 bytes)");
    assert_eq!(r[0].position, RubyPosition::Above);
    assert!(r[0].overhang);
    // The panel shows it as applied, and Remove takes it off; Undo puts it back.
    panel.frame();
    assert!(panel.shows("applied"), "the applied mark shows");
    assert_eq!(panel.value("Reading:").as_deref(), Some("かんじ"), "the reading stays in the field");
    panel.click("Remove");
    assert!(ruby(&panel.app()).is_empty());
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(ruby(&panel.app()).len(), 1);
}

/// With the Type tool, the section acts on the selected characters only, not the whole text.
#[test]
fn ruby_panel_acts_on_the_type_tools_selection() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字です", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 3}));
    let mut panel = Panel::new(app, show);
    panel.type_into("Reading:", "かん");
    panel.click("Apply");
    let app = panel.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(t.ruby.len(), 1);
    assert_eq!((t.ruby[0].start, t.ruby[0].end, t.ruby[0].text.as_str()), (0, 3, "かん"), "only the selected character");
}

/// A typed size commits on Enter and goes to the reading under the selection there and then, as
/// scrubbing the value does, keeping the reading itself.
#[test]
fn ruby_panel_typing_a_size_sets_it_on_the_reading() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("type.ruby", json!({"text": "かんじ"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.type_into("Size:", "40");
    let app = panel.app();
    let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("text") };
    assert_eq!(t.ruby.len(), 1);
    assert_eq!(t.ruby[0].text, "かんじ");
    assert!((t.ruby[0].size_percent - 40.0).abs() < 1e-9, "the typed size is applied: {:?}", t.ruby[0]);
}

/// An option edit sets that option on every reading under the selection, each keeping its reading
/// and its range: the readings stay apart instead of collapsing into the one Apply writes.
#[test]
fn ruby_panel_option_edits_do_not_merge_overlapping_readings() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.prefs.show_east_asian_options = true;
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("type.ruby", json!({"start": 0, "end": 3, "text": "かん"})).unwrap();
    app.run("type.ruby", json!({"start": 3, "end": 6, "text": "じ"})).unwrap();
    let readings = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.iter().map(|r| (r.start, r.end, r.text.clone(), r.position)).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    let aligns = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.iter().map(|r| r.align).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    let mut panel = Panel::new(app, show);
    // Open Position: a Select opens its list on a click on the field.
    panel.click("Position:");
    // Pick Below: both readings take it, and both keep their own range and reading.
    panel.click_menu_item("Below");
    assert_eq!(
        readings(&panel.app()),
        [(0, 3, "かん".to_string(), RubyPosition::Below), (3, 6, "じ".to_string(), RubyPosition::Below)],
        "the option reaches every reading and no reading merges with another"
    );
    // A second option, Align, does the same, and leaves the position just set alone.
    panel.click("Align:");
    panel.click_menu_item("End");
    assert_eq!(aligns(&panel.app()), [RubyAlign::End, RubyAlign::End], "the option reaches every reading");
    assert_eq!(
        readings(&panel.app()),
        [(0, 3, "かん".to_string(), RubyPosition::Below), (3, 6, "じ".to_string(), RubyPosition::Below)],
        "an option edit keeps the readings and their ranges"
    );
    // Apply still replaces the ruby over the whole selection with the one reading it shows.
    panel.click("Apply");
    assert_eq!(readings(&panel.app()), [(0, 6, "かん".to_string(), RubyPosition::Below)]);
}

/// Ruby a file can carry readings that overlap, which `type.ruby` itself never makes (a new reading
/// replaces the ones it runs into). An option edit leaves such a pair as it is and only sets the
/// option on both; Apply is what merges them into one.
#[test]
fn ruby_panel_option_edits_keep_overlapping_readings_apart() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.prefs.show_east_asian_options = true;
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    // A reading over the first character and another over the first two, as a file can carry them.
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("text") };
    t.ruby = vec![RubySpan::new(0, 3, "かん"), RubySpan { align: RubyAlign::Start, ..RubySpan::new(0, 6, "かんじ") }];
    let readings = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.iter().map(|r| (r.start, r.end, r.text.clone(), r.position)).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    assert_eq!(readings(&app).len(), 2, "two overlapping readings to start with");
    let mut panel = Panel::new(app, show);
    panel.click("Position:");
    panel.click_menu_item("Below");
    assert_eq!(
        readings(&panel.app()),
        [(0, 3, "かん".to_string(), RubyPosition::Below), (0, 6, "かんじ".to_string(), RubyPosition::Below)],
        "both readings stay, ranges and readings intact, with the new position"
    );
}

#[test]
fn reset_panels_with_no_type_selected_record_no_undo_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let steps = app.session.active().unwrap().history.undo.len();
    // With no type selected, the Character panel resets new type, which has no undo step.
    for (command, runs) in [("ui.character.reset", true), ("ui.paragraph.reset", false)] {
        assert_eq!(app.run(command, json!({})).is_ok(), runs, "{command}");
        let state = app.session.active().unwrap();
        assert!(state.undo_group.is_none(), "{command}: no group opened");
        assert_eq!(state.history.undo.len(), steps, "{command}: no step recorded");
    }
}

/// The Ruby section follows Hide Options and Show East Asian Options, as the East Asian rows do:
/// shown only with both on (Hide Options off, Show East Asian Options on).
#[test]
fn ruby_section_follows_the_east_asian_options() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字です", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    for (hide, east_asian, shown) in [(false, false, false), (false, true, true), (true, false, false), (true, true, false)] {
        panel.app().ui.character_hide_options = hide;
        panel.app().session.prefs.show_east_asian_options = east_asian;
        panel.frame();
        assert_eq!(panel.shows("Ruby"), shown, "Hide Options {hide}, Show East Asian Options {east_asian}");
        assert_eq!(panel.shows("Reading:"), shown, "Hide Options {hide}, Show East Asian Options {east_asian}");
    }
}

/// A draft reading typed for one document's text does not follow a same-numbered node into another
/// document: switching documents reloads the fields, so Apply there writes nothing from the first.
#[test]
fn ruby_draft_does_not_follow_into_another_document() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let other = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(id, other, "both documents' first text get the same node id");
    // Back in the first document, with its text selected (a selection belongs to a document, so
    // selecting after the switch).
    app.session.set_active(0);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    // Typed, not applied yet: a draft in the first document's fields.
    panel.type_into("Reading:", "かんじ");
    assert_eq!(panel.value("Reading:").as_deref(), Some("かんじ"), "the draft is in the field");
    // The second document has the same node id, range and no ruby: its fields are its own.
    panel.app().session.set_active(1);
    panel.app().run("select.set", json!({"ids": [other.0]})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Reading:").as_deref(), Some(""), "the draft does not move to the other document");
    assert!(!panel.enabled("Apply"), "nothing to apply in the other document");
    // Back in the first, Apply with the draft writes it only there.
    // Back in the first document, its fields are reloaded with its own ruby (none) and the draft is
    // gone: a click on Apply there writes nothing from the first document's typing.
    panel.app().session.set_active(0);
    panel.app().run("select.set", json!({"ids": [id.0]})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Reading:").as_deref(), Some(""), "the first document's fields show its own (empty) reading");
    assert!(!panel.enabled("Apply"), "nothing typed is left to apply");
    // A fresh reading typed in the first document applies to it, and only to it.
    panel.type_into("Reading:", "かんじ");
    panel.click("Apply");
    let ruby = |index: usize| {
        let app = panel.app();
        let doc = &app.session.documents()[index].doc;
        match &doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.ruby.clone(),
            _ => panic!("text"),
        }
    };
    assert_eq!(ruby(0).len(), 1, "the first document gets its reading");
    assert!(ruby(1).is_empty(), "the second document's same-numbered text stays without ruby");
}

/// A Revert of the document (same open document, content replaced) also reloads the fields: the
/// reverted document's same-numbered node does not carry the draft.
#[test]
fn ruby_draft_does_not_follow_a_revert() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.type_into("Reading:", "かんじ");
    assert_eq!(panel.value("Reading:").as_deref(), Some("かんじ"));
    let (uid, reverts) = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        (st.uid, st.reverts)
    };
    // As File › Revert replaces the content: the same open document, one revert more, and a text
    // with the same id and length (a 6-byte text, so the range is the same as the draft's).
    let mut replaced = Document::new(300.0, 200.0);
    let mut t = TextObject::point(craft_geom::Point::new(20.0, 50.0), "漢字", CharStyle::default());
    t.ruby.clear();
    let node = vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Text(Box::new(t)));
    let layer = replaced.layers[0].id;
    replaced.insert(Some(layer), 0, node).unwrap();
    panel.app().session.replace_document(0, replaced);
    {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((st.uid, st.reverts), (uid, reverts + 1), "same uid, one more revert");
        let len = match st.doc.node(id).map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => t.plain_text().len(),
            _ => panic!("the reverted document has a text with the same id"),
        };
        assert_eq!(len, 6, "and the same length");
    }
    panel.app().run("select.set", json!({"ids": [id.0]})).unwrap();
    // The reverted document's same-numbered text is selected: its fields are its own, so the draft
    // from before the revert is gone.
    panel.frame();
    assert!(panel.shows("Ruby"), "the section is drawn for the reverted document's text");
    assert_eq!(panel.value("Reading:").as_deref(), Some(""), "the draft does not follow the revert");
    assert!(!panel.enabled("Apply"), "nothing typed is left to apply");
}

/// A reading or size typed in the Ruby section and not yet applied belongs to the selected text:
/// moving the selection to other text drops the draft, so Enter there applies nothing from the
/// first text.
#[test]
fn an_unfinished_ruby_value_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    for field in ["Reading:", "Size:"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.show_east_asian_options = true;
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let a = NodeId(app.run("text.create", json!({"x": 20, "y": 40, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
        let b = NodeId(app.run("text.create", json!({"x": 20, "y": 140, "text": "かな", "size": 12})).unwrap()["id"].as_u64().unwrap());
        for id in [a, b] {
            let mut span = RubySpan::new(0, 6, "かんじ");
            span.size_percent = 50.0;
            if let Some(NodeKind::Text(t)) = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).node_mut(id).map(|n| &mut n.kind) {
                t.ruby = vec![span];
            }
        }
        app.run("select.set", json!({"ids": [a.0]})).unwrap();
        let mut panel = Panel::new(app, show);
        let ruby = |app: &VectorcraftApp, id: NodeId| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.ruby.clone(),
            _ => panic!("text"),
        };
        let before = ruby(&panel.app(), a);
        // Typed, not applied: a draft in the fields.
        panel.focus(field);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(if field == "Size:" { "40" } else { "あいう" });
        // The selection moves to other text whose ruby has the same values, then Enter commits.
        panel.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        panel.frame();
        assert_eq!(
            panel.value(field).as_deref(),
            Some(if field == "Size:" { "50%" } else { "かんじ" }),
            "{field}: the other text's fields are its own"
        );
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        assert_eq!(ruby(&panel.app(), b), before, "{field}: the other text's ruby is untouched");
        assert_eq!(ruby(&panel.app(), a), before, "{field}: the first text's ruby is untouched");
    }
}

/// Type on a path: Apply is disabled with a short note, Remove stays available for a reading the
/// file may carry, and the section sends nothing to `type.ruby` for the path type.
#[test]
fn ruby_section_disables_apply_but_keeps_remove_on_type_on_a_path() {
    use crate::tests::panel_harness::Panel;
    use vectorcraft_doc::NodeKind as K;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.prefs.show_east_asian_options = true;
    let line = {
        use craft_geom::Shape as _;
        craft_geom::Line::new((0.0, 100.0), (600.0, 100.0)).into_path(0.1)
    };
    let mut t = TextObject::point(craft_geom::Point::ZERO, "漢字", CharStyle::default());
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    let id = NodeId(9001);
    let node = vectorcraft_doc::Node::new(id, K::Text(Box::new(t)));
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Ruby"), "the section is drawn for type on a path");
    assert!(panel.shows("Ruby is not drawn on type on a path."), "the note is shown");
    assert!(!panel.shows("applied"), "not shown as applied");
    for name in ["Reading:", "Position:", "Align:", "Size:", "Overhang"] {
        assert!(!panel.enabled(name), "`{name}` is disabled for type on a path");
    }
    panel.type_into("Reading:", "かんじ");
    assert!(!panel.enabled("Apply"), "Apply is disabled for type on a path");
    assert!(!panel.enabled("Remove"), "Remove has nothing to take off");
    // A reading the file carries there can still be removed; Remove stays enabled.
    {
        let mut app = panel.app();
        let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        if let Some(K::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) {
            t.ruby = vec![RubySpan::new(0, 6, "かんじ")];
        }
    }
    panel.frame();
    assert!(panel.enabled("Remove"), "Remove is available when a reading is there");
    panel.click("Remove");
    let ruby = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.clone(),
        _ => panic!("text"),
    };
    assert!(ruby(&panel.app()).is_empty(), "Remove took the reading off");
    // Undo puts it back, showing the reading there is one to remove again.
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.frame();
    assert_eq!(ruby(&panel.app()).len(), 1);
    assert!(panel.enabled("Remove"));
}

/// With several type objects selected the section says so and sends no action: it never edits
/// only the first of them.
#[test]
fn ruby_section_is_disabled_for_several_selected_type_objects() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.prefs.show_east_asian_options = true;
    let a = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    let b = NodeId(app.run("text.create", json!({"x": 20, "y": 90, "text": "かな", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Ruby"), "the section is drawn");
    assert!(panel.shows("Select a single text object to edit its ruby."), "the note is shown");
    for name in ["Apply", "Remove", "Reading:", "Position:"] {
        assert!(!panel.shows(name), "`{name}` is not drawn for several type objects");
    }
    // Selecting one type object again brings the section back, editing only that one.
    panel.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    panel.frame();
    assert!(panel.shows("Reading:"), "the section acts on the one selected type");
    panel.type_into("Reading:", "かな");
    panel.click("Apply");
    let ruby = |id: NodeId, app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.ruby.clone(),
        _ => panic!("text"),
    };
    assert!(ruby(a, &panel.app()).is_empty(), "the unselected type is left alone");
    assert_eq!(ruby(b, &panel.app()).len(), 1, "the selected type gets the reading");
}

/// The helper a path type for the Ruby tests: a straight line with `text` on it.
fn path_type(app: &mut VectorcraftApp, id: u64, text: &str) {
    use vectorcraft_doc::NodeKind as K;
    let line = {
        use craft_geom::Shape as _;
        craft_geom::Line::new((0.0, 100.0), (600.0, 100.0)).into_path(0.1)
    };
    let mut t = TextObject::point(craft_geom::Point::ZERO, text, CharStyle::default());
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    let node = vectorcraft_doc::Node::new(NodeId(id), K::Text(Box::new(t)));
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
}

/// Type on a path with a range of its characters selected by the Type tool: the section checks the
/// edited text's kind first, so Apply is still disabled with the note, not left enabled.
#[test]
fn ruby_section_disables_apply_on_type_on_a_path_with_a_selected_range() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.prefs.show_east_asian_options = true;
    path_type(&mut app, 9001, "漢字");
    let id = NodeId(9001);
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Ruby is not drawn on type on a path."), "the note is shown");
    // The Type tool selects the characters 0..1 of the path type.
    panel.app().session.select_tool("type", Default::default()).unwrap();
    panel.app().session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 0, "caret": 1}));
    assert_eq!(crate::panels::character::text_editing(&panel.app()), Some((NodeId(9001), 0, 1)), "the Type tool edits the range");
    panel.frame();
    assert!(panel.shows("Ruby is not drawn on type on a path."), "the note stays with a range selected");
    assert!(!panel.shows("applied"), "not shown as applied");
    panel.type_into("Reading:", "かんじ");
    assert!(!panel.enabled("Apply"), "Apply is disabled for type on a path even with a range selected");
}

/// Two groups, each with one type object: the selection holds two type objects, so the section
/// says so and edits neither (the type of the second group is not skipped for the first).
#[test]
fn ruby_section_is_disabled_for_two_groups_with_one_type_each() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let a = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let g1 = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    let b = NodeId(app.run("text.create", json!({"x": 20, "y": 90, "text": "かな", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    let g2 = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [g1, g2]})).unwrap();
    let panel = Panel::new(app, show);
    assert!(panel.shows("Select a single text object to edit its ruby."), "two groups' type objects count as two");
    for name in ["Apply", "Remove", "Reading:", "Position:"] {
        assert!(!panel.shows(name), "`{name}` is not drawn");
    }
}

/// A type object and a group holding another: two type objects in the selection, so the section is
/// disabled; a type object selected directly does not hide the group's type.
#[test]
fn ruby_section_is_disabled_for_a_type_object_and_a_group_with_type() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_east_asian_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let b = NodeId(app.run("text.create", json!({"x": 20, "y": 90, "text": "かな", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [b.0]})).unwrap();
    let g = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    let a = NodeId(app.run("text.create", json!({"x": 20, "y": 50, "text": "漢字", "size": 12})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0, g]})).unwrap();
    let panel = Panel::new(app, show);
    assert!(panel.shows("Select a single text object to edit its ruby."), "the type object and the group count as two");
    for name in ["Apply", "Remove", "Reading:", "Position:"] {
        assert!(!panel.shows(name), "`{name}` is not drawn");
    }
}
