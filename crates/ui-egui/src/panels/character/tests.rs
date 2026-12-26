use super::*;
use crate::i18n::LangExt;
use craft::behavior::{EditEvent, Mixed};
use craft::text::ui::character::{BaselinePosition, Caps, CharacterChange, CharacterRows, CharacterValues, Kerning, Leading};
use craft::text::ui::type_options::TextAntiAlias;
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{CharStyle, NodeId, NodeKind};
use vectorcraft_engine::Session;

/// The different values in `items`, in the order they first appear: `[v]` when every item is `v`,
/// and empty when there are no items.
fn distinct<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// `value` is `want` (the panel's fields are single precision).
fn near(value: Option<f32>, want: f64) -> bool {
    value.is_some_and(|v| (f64::from(v) - want).abs() < 1e-6)
}

/// A change the Character controls raise, applied as one step the way the framework delivers it.
fn change(app: &mut VectorcraftApp, change: CharacterChange) {
    apply_character_event(app, EditEvent::set(Mixed::Mixed, change, "Character".into(), None));
}

/// The commands the panel menu lists, the rows of its submenus included.
fn listed(app: &VectorcraftApp) -> Vec<CommandRef> {
    fn walk(rows: &[PanelRow], out: &mut Vec<CommandRef>) {
        for row in rows {
            match row {
                PanelRow::Command(c) | PanelRow::Alternated(c, _) => out.push(c.clone()),
                PanelRow::Submenu(_, rows) => walk(rows, out),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(&menu_rows(app), &mut out);
    out
}

/// What the menu says of a row: (enabled, checked).
fn state(app: &VectorcraftApp, command: &CommandRef) -> (bool, bool) {
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    let s = states.get(command).unwrap_or_else(|| panic!("no state for {}", command.key()));
    (s.is_enabled(), s.is_checked() == Some(true))
}

/// Runs a menu row the way the app does: the panel's own `run`, else the engine command of that id.
fn fire(app: &mut VectorcraftApp, command: &CommandRef) {
    let params = if command.params.is_null() { json!({}) } else { command.params.clone() };
    let done = run(app, &command.id, &params).unwrap_or_else(|| app.run(&command.id, params.clone()).map_err(|e| e.to_string()));
    assert!(done.is_ok(), "{}: {done:?}", command.key());
}

#[test]
fn scaled_dimensions_do_not_show_false_mixed_values_from_roundoff() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 50, "text": "Axis", "size": 12})).unwrap()["id"].clone();
    app.run("object.scale", json!({"sx": 120, "sy": 110})).unwrap();
    let b = app.run("text.create", json!({"x": 20, "y": 90, "text": "Label", "size": 24})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("text.setStyle", json!({"size": 7, "leading": 9})).unwrap();
    app.run("text.setFormat", json!({"hScale": 130, "baselineShift": 3})).unwrap();
    for (actual, expected) in [
        (shared_effective(&app, |s| s.size), 7.0),
        (shared_effective(&app, CharStyle::effective_leading), 9.0),
        (shared_effective(&app, |s| s.h_scale), 130.0),
        (shared_effective(&app, |s| s.baseline_shift), 3.0),
    ] {
        assert!((actual.expect("equal dimensions must not be mixed") - expected).abs() < 1e-8);
    }
}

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

/// Auto leading shows the leading the paragraph's Justification › Auto Leading sets.
#[test]
fn leading_field_shows_the_paragraph_auto_leading() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "One\nTwo", "size": 10})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert!((shared_leading(&app).unwrap() - 12.0).abs() < 1e-9);
    app.run("text.setFormat", json!({"autoLeading": 200, "start": 5, "end": 5})).unwrap();
    assert_eq!(shared_leading(&app), None, "the paragraphs differ");
    assert_eq!(shared(&app, |s| s.leading.is_none()), Some(true), "still Auto");
    app.run("text.setFormat", json!({"autoLeading": 200})).unwrap();
    assert!((shared_leading(&app).unwrap() - 20.0).abs() < 1e-9);
    app.run("text.setStyle", json!({"leading": 15})).unwrap();
    assert!((shared_leading(&app).unwrap() - 15.0).abs() < 1e-9, "a set leading is its own");
}

#[test]
fn scaled_collapsed_text_keeps_nondimensional_controls_available() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("text.create", json!({"x": 20, "y": 50, "text": "Axis", "size": 12})).unwrap();
    app.run("object.transform", json!({"matrix": [0, 0, 0, 0, 0, 0]})).unwrap();
    assert!(text_style(&app).is_some());
    assert_eq!(shared(&app, |s| s.tracking), Some(0.0));
    assert_eq!(shared_effective(&app, |s| s.size), None);
    app.run("text.setStyle", json!({"tracking": 40})).unwrap();
    app.run("text.setFormat", json!({"leftIndent": 4})).unwrap();
    assert_eq!(shared(&app, |s| s.tracking), Some(40.0));
    assert_eq!(text_style(&app).unwrap().1.left_indent, 4.0);
    let v = values(&mut app);
    assert_eq!(v.size, None, "a collapsed scaled object has no size to show");
    assert_eq!(v.tracking, Some(40.0));
}

#[test]
fn scaled_character_fields_show_document_sizes_and_mixed_group_values() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 50, "text": "Axis", "size": 12})).unwrap()["id"].clone();
    app.run("object.scale", json!({"sx": 200})).unwrap();
    assert_eq!(shared_effective(&app, |s| s.size), Some(24.0));
    assert_eq!(text_style(&app).unwrap().0.size, 12.0, "style definitions keep stored attributes");
    let b = app.run("text.create", json!({"x": 20, "y": 90, "text": "Label", "size": 24})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert_eq!(shared_effective(&app, |s| s.size), Some(24.0), "different local sizes, same displayed size");
    app.run("object.scale", json!({"sx": 200, "sy": 100})).unwrap();
    assert_eq!(shared_effective(&app, |s| s.h_scale), Some(200.0));
    app.run("text.setStyle", json!({"size": 10})).unwrap();
    assert_eq!(shared_effective(&app, |s| s.size), Some(10.0));
    app.run("text.setFormat", json!({"hScale": 100})).unwrap();
    assert_eq!(shared_effective(&app, |s| s.h_scale), Some(100.0));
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

/// Selected area type of two equal lines with Dynamic Text (Block) on and a Line Gap of 7 pt.
fn block_app() -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let id =
        app.run("text.create", json!({"x": 20, "y": 20, "size": 12, "area": {"width": 300, "height": 2000}, "text": "Hello\nHello"})).unwrap()["id"]
            .as_u64()
            .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("type.dynamicText", json!({"on": true, "lineGap": 7})).unwrap();
    let leading = shared_leading(&app).expect("both lines share a leading");
    assert!((leading - block_text(&app, NodeId(id)).runs[0].style.size - 7.0).abs() < 1e-9);
    (app, NodeId(id))
}

fn block_text(app: &VectorcraftApp, id: NodeId) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("text"),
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

/// Reset Panel resets the leading to Auto and leaves Block's Line Gap, which belongs to the frame.
#[test]
fn reset_panel_with_block_on_keeps_the_line_gap() {
    let (mut app, id) = block_app();
    app.run("text.setFormat", json!({"baselineShift": 3})).unwrap();
    let reset = CommandRef::with_params("ui.character.reset", json!({}));
    assert!(listed(&app).contains(&reset), "the panel menu lists Reset Panel");
    fire(&mut app, &reset);
    let t = block_text(&app, id);
    assert_eq!(t.area.line_gap, 7.0);
    assert_eq!(t.runs[0].style.baseline_shift, 0.0, "the reset ran");
}

#[test]
fn scaled_range_fields_follow_the_type_tool_selection() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Axis label", "size": 12})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    assert!(text_editing(&app).is_some());
    app.run("object.scale", json!({"sx": 200})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 4, "size": 10})).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    assert_eq!(shared_effective(&app, |s| s.size), None);
    app.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
    assert_eq!(shared_effective(&app, |s| s.size), Some(10.0));
    assert_eq!(text_style(&app).unwrap().0.size, 5.0);
}

/// The Kerning field at a caret kerns that pair, not the whole text (#2217).
#[test]
fn kerning_at_a_caret_sets_the_pair_not_the_whole_text() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AVAX", "size": 12})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    set_kerning(&mut app, json!(-50));
    let kerning = |app: &VectorcraftApp, at: usize| {
        let st = app.session.active().unwrap();
        let Some(NodeKind::Text(t)) = st.doc.node(NodeId(id.as_u64().unwrap())).map(|n| &n.kind) else { panic!("text") };
        vectorcraft_text::edit::style_at(&t.runs, at + 1).kerning // the character at `at`
    };
    assert_eq!(kerning(&app, 1), Some(-50.0), "the character before the caret");
    assert_eq!(kerning(&app, 3), None, "the rest is untouched");
    assert_eq!(kerning(&app, 0), None);
    // A selected range still takes it whole.
    app.session.set_tool_option("select", &json!({"start": 2, "end": 4}));
    set_kerning(&mut app, json!(30));
    assert_eq!((kerning(&app, 1), kerning(&app, 2), kerning(&app, 3)), (Some(-50.0), Some(30.0), Some(30.0)));
}

/// The automatic pair value at a caret is laid out once per (document, revision, object, caret): the
/// memo is what keeps a repaint from laying the text out again, and a stale one would show another
/// edit's value.
#[test]
fn character_kerning_setter_and_automatic_pair_value() {
    let german = crate::i18n::Lang::from_code("de").unwrap();
    assert!(crate::i18n::has(german, "Optical"));
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "III", "size": 100, "font": "JetBrains Mono"})).unwrap()["id"].as_u64().unwrap();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    set_kerning(&mut app, json!("optical"));
    assert!(text_style(&app).unwrap().0.optical_kerning);
    let key = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (st.uid, st.revision, NodeId(id), 1usize)
    };
    let (value, automatic) = caret_kerning(&mut app).unwrap();
    assert!(automatic && value != 0.0);
    assert_eq!(app.canvas.caret_kerning, Some((key(&app), value)));
    assert_eq!(caret_kerning(&mut app), Some((value, true)), "a second read keeps the value");
    assert_eq!(app.canvas.caret_kerning, Some((key(&app), value)));
    let revision = key(&app).1;
    app.run("text.setFormat", json!({"autoLeading": 150})).unwrap();
    assert_ne!(key(&app).1, revision);
    let (again, _) = caret_kerning(&mut app).unwrap();
    assert_eq!(app.canvas.caret_kerning, Some((key(&app), again)), "an edit makes a new key");
    set_kerning(&mut app, json!(50));
    assert_eq!(caret_kerning(&mut app), Some((50.0, false)));
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    assert_eq!(shared(&app, |s| (s.optical_kerning, s.kerning)), None, "a mixed range shows a blank Kerning field");
}

/// An app with a document that holds one type object, "Ab" at 12 pt, and nothing selected; its id.
fn nothing_selected() -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, id)
}

/// The character style of the type a click of the Type tool at (300, 300) makes.
fn style_of_clicked_type(app: &mut VectorcraftApp) -> CharStyle {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let view = app.view_info();
    app.session.select_tool("type", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 300.0, 300.0), view).unwrap();
    }
    let (id, _, _) = text_editing(app).expect("the click makes type to edit");
    story_frame(app, id.0).first_style()
}

/// With nothing selected, or art that is not type, the Character panel shows its fields, and a value
/// typed there leaves the document alone and reaches the type made next. Selected type still takes
/// the values itself.
#[test]
fn values_typed_with_no_type_selected_reach_the_next_type() {
    for with_art in [false, true] {
        let (mut app, id) = nothing_selected();
        if with_art {
            let art = app.run("shape.rectangle", json!({"x": 10, "y": 100, "width": 50, "height": 50})).unwrap()["id"].clone();
            app.run("select.set", json!({ "ids": [art] })).unwrap();
        }
        let (doc, undo) = (app.session.active().unwrap().doc.clone(), undo_steps(&app));
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.type_into("Tracking", "50");
        assert_eq!(shared(&panel.app(), |s| s.tracking), Some(50.0), "the field shows it");
        {
            let mut app = panel.app();
            assert_eq!(app.session.active().unwrap().doc, doc);
            assert_eq!(undo_steps(&app), undo);
            assert_eq!(style_of_clicked_type(&mut app).tracking, 50.0, "with art selected: {with_art}");
            app.session.select_tool("selection", Default::default()).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
        }
        panel.type_into("Tracking", "20");
        let mut app = panel.app();
        assert_eq!(story_frame(&app, id).first_style().tracking, 20.0);
        app.run("select.none", json!({})).unwrap();
        assert_eq!(shared(&app, |s| s.tracking), Some(50.0), "selected type leaves new type's settings alone");
    }
}

/// Type › Font, Type › Size, the recent fonts, Bold and Underline set new type with no type selected,
/// and a row that sets more than the font or size still asks for type.
#[test]
fn type_menu_rows_set_new_type_with_no_type_selected() {
    let (mut app, id) = nothing_selected();
    let before = story_frame(&app, id).first_style();
    let undo = undo_steps(&app);
    crate::menus::invoke(&mut app, "text.setStyle", json!({"font": "Inter"}));
    crate::menus::invoke(&mut app, "text.setStyle", json!({"size": 36}));
    let s = char_style(&app).unwrap();
    assert_eq!((s.font_family.as_str(), s.size), ("Inter", 36.0));
    assert_eq!(app.recent_fonts().first().map(String::as_str), Some("Inter"));
    app.run("text.newTypeStyle", json!({"font": "Source Sans 3"})).unwrap();
    app.run("type.recentFont2", json!({})).unwrap();
    assert_eq!(char_style(&app).unwrap().font_family, "Inter");
    app.run("text.newTypeStyle", json!({"font": "Source Sans 3"})).unwrap();
    app.run("type.bold", json!({})).unwrap();
    assert_eq!(app.run("type.underline", json!({})), Ok(json!(true)));
    let s = char_style(&app).unwrap();
    assert_eq!((s.font_style.as_str(), s.underline), ("Bold", true));
    assert_eq!(app.run("type.underline", json!({})), Ok(json!(false)), "a second press turns it off");
    assert!(app.run("type.superscript", json!({})).is_err(), "its keys zoom in with no type selected");
    assert_eq!(undo_steps(&app), undo);
    assert_eq!(story_frame(&app, id).first_style(), before);
}

/// A font row under the pointer shows in new type's settings until the menu leaves it, the panel's
/// fields keep the font chosen before, and a pick keeps the row's font.
#[test]
fn a_font_hover_over_new_type_goes_back() {
    use craft::behavior::Preview;
    let (mut app, _) = nothing_selected();
    let undo = undo_steps(&app);
    app.run("text.newTypeStyle", json!({"font": "Inter"})).unwrap();
    let family = |app: &VectorcraftApp| app.session.active().unwrap().new_type_attrs.get("font_family").cloned();
    let owner = egui::Id::unique("font hover");
    font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(family(&app), Some(json!("Source Serif 4")));
    assert_eq!(char_style(&app).unwrap().font_family, "Inter");
    font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
    assert_eq!(family(&app), Some(json!("Inter")));
    assert!(!app.session.in_interaction());
    let pick = craft::behavior::GestureId::new(3);
    font_menu::apply_family(&mut app, EditEvent::begin(pick, Mixed::Same("Inter".into()), "Font".into(), None), None);
    font_menu::apply_family(&mut app, EditEvent::commit(pick, Mixed::Same("Inter".into()), "Source Serif 4".into()), None);
    assert_eq!(char_style(&app).unwrap().font_family, "Source Serif 4");
    assert_eq!(undo_steps(&app), undo);
}

/// Reset Panel with no type selected puts new type's character settings back, records no undo step
/// and leaves its OpenType features, which the panel does not show.
#[test]
fn reset_panel_resets_new_type_with_no_type_selected() {
    let (mut app, _) = nothing_selected();
    let undo = undo_steps(&app);
    app.run("text.newTypeStyle", json!({"tracking": 50, "hScale": 80, "features": ["salt"]})).unwrap();
    app.run("ui.character.reset", json!({})).unwrap();
    let s = char_style(&app).unwrap();
    assert_eq!((s.tracking, s.h_scale, s.features), (0.0, 100.0, vec!["salt".to_string()]));
    assert_eq!(undo_steps(&app), undo);
    assert!(app.session.active().unwrap().undo_group.is_none());
}

/// The panel menu's rows for a type object or for selected characters are dimmed while the panel sets
/// new type, and the anti-aliasing row is left out; the character rows stay on.
#[test]
fn rows_of_a_type_object_are_off_for_new_type() {
    let (mut app, id) = nothing_selected();
    for selected in [false, true] {
        for command in ["type.superscript", "type.subscript", "type.fractionalWidths"] {
            assert_eq!(state(&app, &CommandRef::new(command)).0, selected, "{command}, type selected: {selected}");
        }
        assert!(state(&app, &CommandRef::with_params("ui.character.reset", json!({}))).0);
        assert_eq!(rows(&app).contains(CharacterRows::ANTI_ALIAS), selected);
        app.run("select.set", json!({"ids": [id]})).unwrap();
    }
}

/// Highlight Font Name, Font Size, Kerning and Tracking ask the framework to focus the field by its
/// document key, with type selected and with none. Without a document they fail, and nothing takes the focus.
#[test]
fn highlight_commands_ask_the_framework_to_focus_the_field_by_key() {
    use crate::tests::panel_harness::Panel;
    let fields = [(Field::FontName, "Font family"), (Field::FontSize, "Font size"), (Field::Kerning, "Kerning"), (Field::Tracking, "Tracking")];
    let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
    for (field, name) in fields {
        assert!(highlight(&mut panel.app(), field).is_err(), "{field:?} without a document");
        panel.frame();
        // Without a document the panel shows its empty state, so the field may not be there at all.
        assert!(!(panel.shows(name) && panel.focused(name)), "{name} took the focus without a document");
        assert_eq!(panel.app().character_focus, None);
    }
    panel.app().run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = panel.app().run("text.create", json!({"x": 20, "y": 50, "text": "AVAX", "size": 12})).unwrap()["id"].clone();
    for ids in [json!([id]), json!([])] {
        panel.app().run("select.set", json!({ "ids": ids })).unwrap();
        for (field, name) in fields {
            highlight(&mut panel.app(), field).unwrap();
            panel.frame();
            assert!(panel.focused(name), "{name} has the focus with {ids} selected");
            assert_eq!(panel.app().character_focus, None, "{field:?}: the request is taken");
        }
    }
}

/// A Highlight command focuses its field where the panel's container measures the panel first.
#[test]
fn a_measured_panel_focuses_the_highlighted_field() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AVAX", "size": 12})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::measured(app, show);
    assert!(!panel.focused("Tracking"));
    highlight(&mut panel.app(), Field::Tracking).unwrap();
    panel.frame();
    assert!(panel.focused("Tracking"), "the Tracking field has the focus");
    assert_eq!(panel.app().character_focus, None, "the request is taken");
}

/// Type opened from a file in a regional language shows that language's name in the Language menu.
#[test]
fn opened_type_shows_its_regional_language() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    for (tag, name) in [
        ("en-CA", "English: Canadian"),
        ("fr-CA", "French: Canadian"),
        ("pt-BR", "Portuguese: Brazilian"),
        ("nn", "Norwegian: Nynorsk"),
        ("fr", "French"),
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="200"><text x="20" y="50" font-size="12" xml:lang="{tag}">type</text></svg>"#
        );
        crate::io::open_bytes(&mut app, "type.svg", svg.as_bytes(), None).unwrap();
        app.run("select.all", json!({})).unwrap();
        let panel = Panel::new(app, show);
        assert_eq!(panel.value_role("Language", Role::COMBO_BOX).as_deref(), Some(name), "{tag}");
    }
}

/// A number field of the character controls, by name, and the attribute of a character it sets.
type CharacterField = (&'static str, fn(&CharStyle) -> f64);

/// The Character panel's number fields with its options and the East Asian and Middle Eastern
/// options shown. Properties shows the first four.
const CHARACTER_FIELDS: [CharacterField; 13] = [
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
    [("Character", show, &CHARACTER_FIELDS), ("Properties", super::super::properties::show, &CHARACTER_FIELDS[..4])]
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

/// The attribute `read` of each run of the text `id`.
fn run_values(app: &VectorcraftApp, id: u64, read: fn(&CharStyle) -> f64) -> Vec<(String, f64)> {
    block_text(app, NodeId(id)).runs.iter().map(|r| (r.text.clone(), read(&r.style))).collect()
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
    let ctx = app.ui_ctx.clone().unwrap();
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

/// Settling typing in progress keeps an unfinished Character value for the Select All range.
#[test]
fn an_unfinished_character_value_survives_select_all_typing_settling() {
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
    let ctx = app.ui_ctx.clone().unwrap();
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("Cd".into())]);
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let tracking = |s: &CharStyle| s.tracking;
    assert_eq!(run_values(&app, id, tracking), [("AbCd".to_string(), 0.0)]);
    app.run("select.all", json!({})).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    let mut p = Panel::new(app, show);
    type_unfinished(&mut p, "Tracking");
    end_typing(&mut p.app());
    assert_eq!(run_values(&p.app(), id, tracking), [("AbCd".to_string(), 0.0)], "the typing is kept");
    finish_typing(&mut p);
    assert_eq!(run_values(&p.app(), id, tracking), [("AbCd".to_string(), 4.0)], "settling the typing keeps 3+");
}

/// The slider list and its gestures are the framework's. What the app decides: which axes the selection
/// shares, that a change carries only the axes that moved (so a mixed axis stays as it is), the
/// command (the object, or the Type tool's range) and that Reset Panel leaves the settings.
#[test]
fn variable_fonts_get_a_slider_per_axis() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let plain = app.run("text.create", json!({"x": 20, "y": 50, "text": "Static"})).unwrap()["id"].clone();
    let id = app.run("text.create", json!({"x": 20, "y": 120, "text": "lIn", "font": TWO_AXIS_FAMILY})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    assert!(face_axes(&app).is_none() && values(&mut app).axes.is_none(), "a static font has no sliders");
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let tags = face_axes(&app).map(|(axes, _)| axes.iter().map(|a| a.tag).collect::<Vec<_>>()).unwrap_or_default();
    assert!(tags.contains(b"wght") && tags.contains(b"wdth"), "{tags:?}");
    let axes = |app: &VectorcraftApp| shared(app, |s| s.font_axes.clone()).unwrap();
    change(&mut app, CharacterChange::Axes(vec![(*b"wght", 700.0)]));
    assert_eq!(axes(&app).into_iter().collect::<Vec<_>>(), [("wght".to_string(), 700.0)]);
    app.run("edit.undo", json!({})).unwrap();
    assert!(axes(&app).is_empty(), "one undo step");
    // Reset Panel leaves the settings, as it leaves the font and style.
    app.run("text.setFormat", json!({"fontAxes": {"wght": 650}})).unwrap();
    reset_panel(&mut app).unwrap();
    assert_eq!(axes(&app).into_iter().collect::<Vec<_>>(), [("wght".to_string(), 650.0)]);
    // Weights differ across the selection, widths agree: a change of the width leaves the weights alone.
    let bold =
        app.run("text.create", json!({"x": 20, "y": 160, "text": "lIn", "font": TWO_AXIS_FAMILY, "style": "Bold"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id, bold]})).unwrap();
    let mixed = values(&mut app).mixed_axes;
    assert!(mixed.contains(b"wght") && !mixed.contains(b"wdth"), "{mixed:?}");
    change(&mut app, CharacterChange::Axes(vec![(*b"wdth", 90.0)]));
    let font_axes = |app: &VectorcraftApp, id: u64| {
        story_frame(app, id).runs.iter().map(|r| (r.style.font_axes.get("wght").copied(), r.style.font_axes.get("wdth").copied())).collect::<Vec<_>>()
    };
    assert_eq!(font_axes(&app, id), [(Some(650.0), Some(90.0))], "the mixed axis is untouched");
    assert_eq!(font_axes(&app, bold), [(None, Some(90.0))]);
    // The Type tool's range takes the change, not the whole object.
    app.run("select.set", json!({"ids": [bold]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    change(&mut app, CharacterChange::Axes(vec![(*b"wght", 500.0)]));
    assert_eq!(shared(&app, |s| s.font_axes.get("wght").copied()), Some(Some(500.0)));
    app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
    assert_eq!(shared(&app, |s| s.font_axes.get("wght").copied()), Some(None), "only the selected range changed");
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

/// Bold and Italic pick the family's own faces by name, and toggle back (#724).
#[test]
fn bold_and_italic_pick_the_familys_own_faces() {
    let styles: Vec<String> =
        ["Light", "Narrow", "Regular", "Italic", "Narrow Italic", "SemiBold", "Bold", "Bold Condensed", "Narrow Bold", "Bold Italic", "Black"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    assert_eq!(pick_face(&styles, true, false, "Regular"), Some("Bold"), "not Bold Condensed, Narrow Bold or SemiBold");
    assert_eq!(pick_face(&styles, true, true, "Italic"), Some("Bold Italic"));
    assert_eq!(pick_face(&styles, false, true, "Regular"), Some("Italic"));
    assert_eq!(pick_face(&styles, false, false, "Italic"), Some("Regular"), "upright again, not Narrow");
    assert_eq!(pick_face(&styles, true, false, "Narrow"), Some("Narrow Bold"), "a Narrow face stays Narrow");
    assert_eq!(pick_face(&styles, false, true, "Narrow"), Some("Narrow Italic"));
    let oblique: Vec<String> = ["Book", "Oblique", "Bold-Oblique"].iter().map(|s| s.to_string()).collect();
    assert_eq!(pick_face(&oblique, true, true, "Oblique"), Some("Bold-Oblique"));
    assert_eq!(pick_face(&oblique, false, false, "Oblique"), None, "Book has a weight word: no regular face");
    assert_eq!(face_of("Bold Italic"), (true, false, true, vec![]));
    assert_eq!(face_of("SemiBold"), (false, false, false, vec![]));
    assert_eq!(face_of("Narrow Italic"), (false, true, true, vec!["narrow".to_string()]));
    // Without a document: a message, nothing changed.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(toggle_face(&mut app, Face::Bold).is_err());
    assert!(!crate::menus::enabled(&app, "type.bold"));
}

/// Each run's (small caps, position).
fn scripts(app: &VectorcraftApp, id: &Value) -> Vec<(Option<f64>, &'static str)> {
    match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.style.small_caps, r.style.position.id())).collect(),
        _ => panic!("text"),
    }
}

/// Superscript and Subscript decide from the characters they change. At a Type tool caret they
/// change every character of the text, so text that is only partly superscript turns superscript
/// everywhere, with the caret after a superscript character too, and the field there shows off.
/// Superscripts in different proportions count as superscript, so a press turns them off.
#[test]
fn superscript_and_subscript_decide_from_the_characters_they_change() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "x2", "size": 12})).unwrap()["id"].clone();
    app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "position": "superscript"})).unwrap();
    app.run("select.set", json!({"ids": [id.clone()]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    assert_eq!(text_editing(&app).map(|(_, a, b)| (a, b)), Some((2, 2)));
    assert_ne!(values(&mut app).position, Some(BaselinePosition::Superscript), "the text is not all superscript");
    assert_eq!(app.run("type.superscript", json!({})).unwrap(), json!("superscript"));
    assert!(scripts(&app, &id).iter().all(|(_, p)| *p == "superscript"), "{:?}", scripts(&app, &id));
    app.run("type.superscript", json!({})).unwrap();
    assert!(scripts(&app, &id).iter().all(|(_, p)| *p == "normal"), "{:?}", scripts(&app, &id));

    // A file whose two superscript runs have different proportions.
    app.select_tool("selection");
    app.run("text.setRangeStyle", json!({"id": id, "position": "superscript"})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "underline": true})).unwrap();
    let mut d = (*app.session.active().unwrap().doc).clone();
    if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(id.as_u64().unwrap())).map(|n| &mut n.kind) {
        assert_eq!(t.runs.len(), 2);
        t.runs[0].style.position = vectorcraft_doc::CharPosition::Superscript(vectorcraft_doc::ScriptMetrics { size: 50.0, position: 40.0 });
    }
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    app.run("document.open", json!({"name": "scripts.vectorcraft", "dataBase64": data})).unwrap();
    app.run("select.set", json!({"ids": [id.clone()]})).unwrap();
    let runs = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| r.style.position).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    let before = runs(&app);
    assert!(before.len() == 2 && before[0] != before[1] && before.iter().all(|p| p.id() == "superscript"), "{before:?}");
    assert_eq!(values(&mut app).position, Some(BaselinePosition::Superscript), "the field shows superscript");
    assert_eq!(app.run("type.superscript", json!({})).unwrap(), json!("normal"));
    assert!(scripts(&app, &id).iter().all(|(_, p)| *p == "normal"), "{:?}", scripts(&app, &id));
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
        let ctx = app.ui_ctx.clone().unwrap();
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

/// Each change the controls raise runs its commands with the panel's params: the size, Auto leading,
/// the caps and position choices, the anti-aliasing method, kerning, and the East Asian and Middle
/// Eastern values clamped to their ranges. Each takes one undo step, on the selected type and on the
/// Type tool's range.
#[test]
fn a_change_runs_its_commands_with_the_panels_params() {
    use vectorcraft_doc::text::{MAX_AKI, MAX_DIACRITIC_POSITION, MAX_TSUME};
    type Check = fn(&CharacterValues) -> bool;
    let table: [(&str, CharacterChange, Check); 9] = [
        ("Size", CharacterChange::Size(24.0), |v| near(v.size, 24.0)),
        ("Leading(Auto)", CharacterChange::Leading(Leading::Auto), |v| matches!(v.leading, Some(Leading::Auto))),
        ("Caps(SmallCaps)", CharacterChange::Caps(Caps::SmallCaps), |v| matches!(v.caps, Some(Caps::SmallCaps))),
        ("Position(Superscript)", CharacterChange::Position(BaselinePosition::Superscript), |v| {
            matches!(v.position, Some(BaselinePosition::Superscript))
        }),
        ("AntiAlias(Crisp)", CharacterChange::AntiAlias(TextAntiAlias::Crisp), |v| matches!(v.anti_alias, Some(TextAntiAlias::Crisp))),
        ("Kerning(Optical)", CharacterChange::Kerning(Kerning::Optical), |v| matches!(v.kerning, Some(Kerning::Optical))),
        ("AkiLeft past the maximum", CharacterChange::AkiLeft(2000.0), |v| near(v.aki_left, MAX_AKI)),
        ("Tsume past the maximum", CharacterChange::Tsume(500.0), |v| near(v.tsume, MAX_TSUME)),
        ("DiacriticX past the maximum", CharacterChange::DiacriticX(5000.0), |v| near(v.diacritic_x, MAX_DIACRITIC_POSITION)),
    ];
    let new_app = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "（日本）", "size": 12})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.setStyle", json!({"leading": 30})).unwrap();
        app
    };
    for (label, c, check) in table {
        let mut app = new_app();
        assert!(!check(&values(&mut app)), "{label}: not set yet");
        let undo = undo_steps(&app);
        change(&mut app, c);
        assert!(check(&values(&mut app)), "{label}");
        assert_eq!(undo_steps(&app), undo + 1, "{label}: one undo step");
    }
    // Pressing the pressed position again is Position(Normal): back to normal.
    let mut app = new_app();
    change(&mut app, CharacterChange::Position(BaselinePosition::Superscript));
    change(&mut app, CharacterChange::Position(BaselinePosition::Normal));
    assert_eq!(values(&mut app).position, Some(BaselinePosition::Normal));
    // The Type tool's selection takes it, the rest of the text does not.
    let mut app = new_app();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 3}));
    change(&mut app, CharacterChange::Caps(Caps::SmallCaps));
    assert_eq!(values(&mut app).caps, Some(Caps::SmallCaps));
    app.session.set_tool_option("select", &json!({"start": 3, "end": 6}));
    assert_eq!(values(&mut app).caps, Some(Caps::Normal), "the rest of the text is unchanged");
    // The method belongs to the object: another with a different one leaves the field blank.
    let mut app = new_app();
    change(&mut app, CharacterChange::AntiAlias(TextAntiAlias::Crisp));
    let first = story_selected_ids(&app);
    // A new object is selected once made: the change above went to the first one alone, as production's steps did.
    let other = app.run("text.create", json!({"x": 20, "y": 120, "text": "Bremen", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [first[0], other]})).unwrap();
    assert!(values(&mut app).anti_alias.is_none(), "the methods differ");
}

/// The ids of the selected objects.
fn story_selected_ids(app: &VectorcraftApp) -> Vec<u64> {
    app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect()
}

/// The panel menu's rows run their commands and check by state: the toggles on the text and the
/// document, the East Asian and Middle Eastern rows only with their preferences, the dialogs, and the
/// submenus' checks (none for a mixed selection).
#[test]
fn the_panel_menu_rows_run_their_commands_and_check_by_state() {
    use craft::ui::dialog::dialog_id;
    use craft::ui::patterns::form_dialogs::HostedParamDialog;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    // The settings rows open their dialogs on the window's host.
    app = crate::testing::windowed(app);
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "ABC", "size": 13})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    // PLAN: assumed row ids and params (type-w10's table): `ui.character.toggle {key}` and `ui.character.set {key, value}`.
    let toggle = |key: &str| CommandRef::with_params("ui.character.toggle", json!({"key": key}));
    let set = |key: &str, value: &str| CommandRef::with_params("ui.character.set", json!({"key": key, "value": value}));
    type On = fn(&VectorcraftApp, u64) -> bool;
    let rows: [(CommandRef, bool, On); 9] = [
        (toggle("smallCaps"), false, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.small_caps.is_some())),
        (CommandRef::new("type.superscript"), false, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.position.id() == "superscript")),
        (CommandRef::new("type.subscript"), false, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.position.id() == "subscript")),
        (CommandRef::new("type.systemLayout"), false, |a, id| {
            a.session.active().unwrap().doc.setup.system_layout && story_frame(a, id).system_layout
        }),
        (CommandRef::new("type.fractionalWidths"), false, |a, id| story_frame(a, id).fractional_widths),
        (toggle("tateChuYoko"), true, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.tate_chu_yoko)),
        (toggle("warichu"), true, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.warichu)),
        (toggle("standardVerticalRoman"), true, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.standard_vertical_roman)),
        (toggle("noBreak"), false, |a, id| story_frame(a, id).runs.iter().all(|r| r.style.no_break)),
    ];
    for (command, east_asian, _) in &rows {
        assert_eq!(listed(&app).contains(command), !east_asian, "{}: East Asian rows only with their preference", command.key());
    }
    let (alignment, settings) = (set("charAlign", "emBoxTop"), CommandRef::new("ui.tateChuYokoSettings"));
    let (digits, direction) = (set("digits", "tamil"), set("charDirection", "rightToLeft"));
    let (kashidas, warichu_settings) = (toggle("kashidas"), CommandRef::new("ui.warichuSettings"));
    for hidden in [&alignment, &settings, &warichu_settings, &digits, &direction, &kashidas] {
        assert!(!listed(&app).contains(hidden), "{} needs its preference", hidden.key());
    }
    app.session.prefs.show_east_asian_options = true;
    app.session.prefs.show_indic_options = true;
    for (command, _, on) in &rows {
        assert!(listed(&app).contains(command), "{}", command.key());
        let start = on(&app, id);
        assert_eq!(state(&app, command), (true, start), "{}", command.key());
        fire(&mut app, command);
        assert_eq!(on(&app, id), !start, "{}: run", command.key());
        assert_eq!(state(&app, command).1, !start, "{}: checked after", command.key());
        fire(&mut app, command);
        assert_eq!(on(&app, id), start, "{}: run again", command.key());
    }
    // The settings rows open their dialogs.
    for (row, kind) in [(&settings, crate::dialogs::tate_chu_yoko::KIND), (&warichu_settings, crate::dialogs::warichu::KIND)] {
        assert!(listed(&app).contains(row), "{}", row.key());
        fire(&mut app, row);
        let opened = app.dialogs().is_some_and(|d| d.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(kind)).is_some()));
        assert!(opened, "{}", row.key());
    }
    // Submenus check the value the selected characters share, and none when they differ.
    for row in [&alignment, &digits, &direction] {
        assert!(listed(&app).contains(row), "{}", row.key());
        assert!(!state(&app, row).1, "{}", row.key());
    }
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "charAlign": "emBoxTop", "digits": "tamil"})).unwrap();
    assert!(!state(&app, &alignment).1 && !state(&app, &digits).1, "the characters differ");
    app.run("text.setRangeStyle", json!({"id": id, "charAlign": "emBoxTop", "digits": "tamil"})).unwrap();
    assert!(state(&app, &alignment).1 && state(&app, &digits).1, "the characters share them");
    fire(&mut app, &set("digits", "hindi"));
    assert!(state(&app, &set("digits", "hindi")).1 && !state(&app, &digits).1, "a pick moves the check");
}

/// The panel's rows follow the East Asian and Middle Eastern preferences and the Font Height option,
/// which Hide Options leaves alone.
#[test]
fn the_panels_rows_follow_the_preferences_and_hide_options() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Hx", "size": 12})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let has = |app: &VectorcraftApp, group: CharacterRows| rows(app).contains(group);
    assert!(!has(&app, CharacterRows::EAST_ASIAN) && !has(&app, CharacterRows::MIDDLE_EASTERN) && !has(&app, CharacterRows::FONT_HEIGHT));
    app.session.prefs.show_east_asian_options = true;
    assert!(has(&app, CharacterRows::EAST_ASIAN) && !has(&app, CharacterRows::MIDDLE_EASTERN));
    app.session.prefs.show_indic_options = true;
    assert!(has(&app, CharacterRows::EAST_ASIAN) && has(&app, CharacterRows::MIDDLE_EASTERN));
    // PLAN: assumed row id and params (type-w10's table).
    let font_height = CommandRef::with_params("ui.character.show", json!({"option": "fontHeight"}));
    assert!(listed(&app).contains(&font_height));
    fire(&mut app, &font_height);
    assert!(app.ui.character_font_height && has(&app, CharacterRows::FONT_HEIGHT), "Show Font Height Options");
    app.ui.character_hide_options = true;
    assert!(has(&app, CharacterRows::FONT_HEIGHT), "Hide Options keeps the font height reference");
    app.ui.character_hide_options = false;
    fire(&mut app, &font_height);
    assert!(!app.ui.character_font_height && !has(&app, CharacterRows::FONT_HEIGHT), "Hide Font Height Options");
}

/// Reset Panel closes only the undo group it opens: in an undo group that is already open,
/// the reset is part of that group's step, and an undo group open in another document stays
/// open, with that document's later edits part of its step.
#[test]
fn reset_panel_closes_only_its_own_undo_group() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 50, "text": "A"})).unwrap()["id"].clone();
    let steps = |st: &vectorcraft_engine::DocState| (st.history.undo.len(), st.history.undo.last().map(|e| e.label.clone()));
    // An undo group open in the same document (MCP `command_batch` with `atomic`).
    app.run("edit.undoGroup.begin", json!({"label": "Batch"})).unwrap();
    app.run("text.setFormat", json!({"id": a, "antiAlias": "crisp"})).unwrap();
    reset_panel(&mut app).unwrap();
    assert!(app.session.active().unwrap().undo_group.is_some(), "the batch's undo group stays open");
    app.run("text.setFormat", json!({"id": a, "antiAlias": "strong"})).unwrap();
    app.run("edit.undoGroup.end", json!({})).unwrap();
    let a_steps = steps(app.session.active().unwrap());
    assert_eq!(a_steps.1, Some("Batch".to_string()), "the reset is part of the Batch step");
    // An undo group open in another document. The second document is open before the group
    // begins, so switching to it opens no group there.
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    assert_eq!(app.session.active_index(), Some(1));
    let b = app.run("text.create", json!({"x": 20, "y": 50, "text": "B"})).unwrap()["id"].clone();
    // A reset that changes nothing records no step, so B starts away from the panel's defaults.
    app.run("text.setFormat", json!({"id": b, "antiAlias": "crisp"})).unwrap();
    app.session.set_active(0);
    app.run("edit.undoGroup.begin", json!({"label": "Batch"})).unwrap();
    app.run("text.setFormat", json!({"id": a, "antiAlias": "none"})).unwrap();
    let a_steps = steps(app.session.active().unwrap());
    app.session.set_active(1);
    assert!(app.session.active().unwrap().undo_group.is_none());
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let b_steps = steps(app.session.active().unwrap()).0;
    reset_panel(&mut app).unwrap();
    assert_eq!(steps(app.session.active().unwrap()), (b_steps + 1, Some("Reset Panel".to_string())));
    assert!(app.session.active().unwrap().undo_group.is_none());
    assert!(app.session.documents()[0].undo_group.is_some(), "the other document's undo group stays open");
    app.session.set_active(0);
    app.run("text.setFormat", json!({"id": a, "antiAlias": "crisp"})).unwrap();
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!(steps(app.session.active().unwrap()), a_steps, "the later edit is part of the Batch step");
}

/// Reset Panel sets the Warichu Settings Line Breaking Options back to their defaults.
#[test]
fn reset_panel_resets_the_warichu_line_breaking_options() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "abcd"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("text.setFormat", json!({"warichuCharsBefore": 3, "warichuCharsAfter": 4})).unwrap();
    let breaks = |app: &VectorcraftApp| {
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text") };
        t.runs.iter().map(|r| (r.style.warichu_chars_before, r.style.warichu_chars_after)).collect::<Vec<_>>()
    };
    assert_eq!(breaks(&app), [(3, 4)]);
    reset_panel(&mut app).unwrap();
    let d = CharStyle::default();
    assert_eq!(breaks(&app), [(d.warichu_chars_before, d.warichu_chars_after)]);
}

#[test]
fn shared_text_flag_optical_margin_three_object_selections() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let a = app.run("text.create", json!({"x": 10, "y": 40, "text": "a"})).unwrap()["id"].clone();
    let b = app.run("text.create", json!({"x": 10, "y": 80, "text": "b"})).unwrap()["id"].clone();
    let c = app.run("text.create", json!({"x": 10, "y": 120, "text": "c"})).unwrap()["id"].clone();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": a})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": false, "id": b})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": false, "id": c})).unwrap();
    app.run("select.set", json!({"ids": [a.clone(), b.clone(), c.clone()]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.optical_margin), None);
    app.run("type.opticalMarginAlignment", json!({"on": false, "id": a})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": b})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": c})).unwrap();
    app.run("select.set", json!({"ids": [a.clone(), b.clone(), c.clone()]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.optical_margin), None);
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": a})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": b})).unwrap();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": c})).unwrap();
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.optical_margin), Some(true));
}

#[test]
fn shared_text_flag_vertical_three_object_selections() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let v0 = app.run("text.create", json!({"x": 10, "y": 40, "text": "v0", "vertical": true})).unwrap()["id"].clone();
    let h1 = app.run("text.create", json!({"x": 10, "y": 80, "text": "h1"})).unwrap()["id"].clone();
    let h2 = app.run("text.create", json!({"x": 10, "y": 120, "text": "h2"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [v0.clone(), h1.clone(), h2.clone()]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.vertical), None);
    let h0 = app.run("text.create", json!({"x": 10, "y": 160, "text": "h0"})).unwrap()["id"].clone();
    let v1 = app.run("text.create", json!({"x": 10, "y": 200, "text": "v1", "vertical": true})).unwrap()["id"].clone();
    let v2 = app.run("text.create", json!({"x": 10, "y": 240, "text": "v2", "vertical": true})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [h0.clone(), v1.clone(), v2.clone()]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.vertical), None);
    app.run("select.set", json!({"ids": [v0.clone(), v1.clone(), v2.clone()]})).unwrap();
    assert_eq!(shared_text_flag(&app, |t| t.vertical), Some(true));
}

/// `type.underline` does what the Underline button does: with only some of the selected characters
/// underlined it underlines all of them, and with all of them underlined it turns underlining off.
#[test]
fn underline_command_underlines_a_mixed_selection() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AB", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "underline": true})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    // The underlined characters, in order.
    let underlined = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().filter(|r| r.style.underline).map(|r| r.text.as_str()).collect::<String>(),
        _ => panic!("text"),
    };
    assert_eq!(underlined(&app), "A");
    assert_eq!(super::toggle_underline(&mut app), Ok(json!(true)));
    assert_eq!(underlined(&app), "AB");
    assert_eq!(super::toggle_underline(&mut app), Ok(json!(false)));
    assert_eq!(underlined(&app), "");
}

/// At a caret in text the Type tool edits, with no characters selected, the Character
/// Direction rows are disabled: running one leaves the direction of every character as it was.
#[test]
fn character_direction_does_nothing_at_an_empty_caret() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_indic_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "שלום 21 10 2026"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    let directions = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.char_direction)).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    let before = directions(&app);
    // PLAN: assumed row id and params (type-w10's table).
    let rtl = CommandRef::with_params("ui.character.set", json!({"key": "charDirection", "value": "rightToLeft"}));
    assert!(listed(&app).contains(&rtl));
    assert!(!state(&app, &rtl).0, "disabled at an empty caret");
    // The result is not the point: a disabled row must leave the text as it was.
    let _ = run(&mut app, &rtl.id, &rtl.params);
    assert_eq!(directions(&app), before);
    // With characters selected, the same row sets their direction.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
    assert!(state(&app, &rtl).0);
    fire(&mut app, &rtl);
    assert_ne!(directions(&app), before);
}

/// Kashidas appears with Middle Eastern options, starts checked, and a mixed selection is
/// unchecked until the user enables all of its characters.
#[test]
fn kashidas_menu_item_handles_default_and_mixed_ranges() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.show_indic_options = true;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "AB"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    // PLAN: assumed row id and params (type-w10's table).
    let row = CommandRef::with_params("ui.character.toggle", json!({"key": "kashidas"}));
    assert!(listed(&app).contains(&row));
    assert!(state(&app, &row).1);
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "kashidas": false})).unwrap();
    assert!(!state(&app, &row).1);
    fire(&mut app, &row);
    assert!(state(&app, &row).1);
    let kashidas = |app: &VectorcraftApp| distinct(story_frame(app, id).runs.iter().map(|r| r.style.kashidas));
    assert_eq!(kashidas(&app), [true]);
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    assert!(!state(&app, &row).0, "disabled at an empty caret");
    // The result is not the point: a disabled row must leave the text as it was.
    let _ = run(&mut app, &row.id, &row.params);
    assert_eq!(kashidas(&app), [true], "an empty caret leaves all characters unchanged");
}

/// Reset Panel sets every character attribute the panel shows, except the font family, style
/// and size, back to its default (Small Caps, the position, Character Alignment, Proportional
/// Metrics, Tate-chu-yoko and its settings, No Break, Character Direction, Digits and the font height reference
/// included), in the selected type and in the text the Type tool has selected while it edits.
#[test]
fn reset_panel_resets_every_attribute_but_the_font() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "One 12"})).unwrap()["id"].as_u64().unwrap();
    let runs = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.clone())).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    let differs = |s: &CharStyle, d: &CharStyle| {
        [
            s.tracking != d.tracking,
            s.leading != d.leading,
            s.kerning != d.kerning,
            s.baseline_shift != d.baseline_shift,
            s.h_scale != d.h_scale,
            s.v_scale != d.v_scale,
            s.rotation != d.rotation,
            s.underline != d.underline,
            s.strikethrough != d.strikethrough,
            s.all_caps != d.all_caps,
            s.small_caps != d.small_caps,
            s.position != d.position,
            s.char_align != d.char_align,
            s.proportional_metrics != d.proportional_metrics,
            s.tate_chu_yoko != d.tate_chu_yoko,
            s.tcy_up_down != d.tcy_up_down,
            s.tcy_left_right != d.tcy_left_right,
            s.aki_left != d.aki_left,
            s.aki_right != d.aki_right,
            s.tsume != d.tsume,
            s.standard_vertical_roman != d.standard_vertical_roman,
            s.no_break != d.no_break,
            s.char_direction != d.char_direction,
            s.digits != d.digits,
            s.font_height_reference != d.font_height_reference,
            s.diacritic_horizontal != d.diacritic_horizontal,
            s.diacritic_vertical != d.diacritic_vertical,
        ]
    };
    let custom = |app: &mut VectorcraftApp| {
        app.run(
            "text.setRangeStyle",
            json!({
                "id": id, "tracking": 50, "leading": 30, "kerning": 20, "baselineShift": 3, "hScale": 120, "vScale": 90, "rotation": 15,
                "underline": true, "strikethrough": true, "allCaps": true, "smallCaps": true, "position": "superscript",
                "charAlign": "emBoxCenter", "proportionalMetrics": true, "tateChuYoko": true, "tcyUpDown": 2, "tcyLeftRight": -3,
                "akiLeft": 250, "akiRight": 500, "tsume": 50, "standardVerticalRoman": true, "noBreak": true, "charDirection": "rightToLeft", "digits": "hindi", "fontHeightReference": "capHeight",
                "diacriticHorizontal": 120, "diacriticVertical": -80
            }),
        )
        .unwrap();
    };
    let plain = runs(&app)[0].1.clone();
    assert_eq!(differs(&plain, &CharStyle::default()), [false; 27]);
    custom(&mut app);
    let styled = runs(&app)[0].1.clone();
    assert_eq!(differs(&styled, &CharStyle::default()), [true; 27]);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    reset_panel(&mut app).unwrap();
    assert_eq!(runs(&app), [("One 12".to_string(), plain.clone())]);
    // While the Type tool edits text, Reset Panel resets only its selection.
    custom(&mut app);
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 4, "end": 6}));
    assert!(text_editing(&app).is_some());
    reset_panel(&mut app).unwrap();
    assert_eq!(runs(&app), [("One ".to_string(), styled), ("12".to_string(), plain)]);
}

#[test]
fn ruby_params_set_and_remove_the_reading() {
    let id = NodeId(7);
    let f = RubyFields {
        reading: " かんじ ".into(),
        position: "below".into(),
        align: "end".into(),
        size: 40.0,
        overhang: false,
        ..RubyFields::default()
    };
    let p = ruby_params(id, 3, 9, &f, false);
    assert_eq!(p["id"], 7);
    assert_eq!((p["start"].as_u64(), p["end"].as_u64()), (Some(3), Some(9)));
    assert_eq!(p["text"], "かんじ", "the reading is trimmed");
    assert_eq!(p["position"], "below");
    assert_eq!(p["align"], "end");
    assert_eq!(p["size"], 40.0);
    assert_eq!(p["overhang"], false);
    let r = ruby_params(id, 3, 9, &f, true);
    assert_eq!(r["remove"], true);
    assert!(r.get("text").is_none());
}

#[test]
fn ruby_fields_load_the_ruby_under_the_selection() {
    let mut t = TextObject::point(craft_geom::Point::ZERO, "漢字です", CharStyle::default());
    let span =
        RubySpan { position: RubyPosition::Below, align: RubyAlign::End, size_percent: 40.0, overhang: false, ..RubySpan::new(0, 6, "かんじ") };
    t.ruby = vec![span];
    let found = ruby_in(&t, 0, 6).expect("the ruby under the selection");
    let f = RubyFields::from_span(Some(found));
    assert_eq!(f.reading, "かんじ");
    assert_eq!((f.position.as_str(), f.align.as_str()), ("below", "end"));
    assert!((f.size - 40.0).abs() < 1e-9 && !f.overhang);
    assert_eq!(ruby_position_id(found.position), "below");
    assert_eq!(ruby_align_id(found.align), "end");
    // A selection outside it has none; no span is the defaults.
    assert!(ruby_in(&t, 9, 12).is_none());
    assert_eq!(RubyFields::from_span(None), RubyFields::default());
    // The fields reload when the selection or its ruby changes.
    assert_ne!(ruby_sync_key(1, 0, NodeId(1), 0, 6, Some(found)), ruby_sync_key(1, 0, NodeId(1), 0, 3, Some(found)));
    assert_ne!(ruby_sync_key(1, 0, NodeId(1), 0, 6, Some(found)), ruby_sync_key(1, 0, NodeId(1), 0, 6, None));
    // Another document, or the same document after a Revert, does not share the key even with the
    // same id, range and ruby.
    assert_ne!(ruby_sync_key(1, 0, NodeId(1), 0, 6, Some(found)), ruby_sync_key(2, 0, NodeId(1), 0, 6, Some(found)));
    assert_ne!(ruby_sync_key(1, 0, NodeId(1), 0, 6, Some(found)), ruby_sync_key(1, 1, NodeId(1), 0, 6, Some(found)));
    // A partial selection still finds the reading, and two readings under the selection are both
    // there: an option edit goes to each of them rather than replacing them with one.
    assert!(ruby_in(&t, 0, 3).is_some(), "the selection is only part of the span");
    t.ruby.push(RubySpan::new(3, 6, "じ"));
    assert_eq!(t.ruby_in(0, 6).count(), 2, "two readings under the selection");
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

/// #4232: the panel menu's Show Snap to Glyph Options shows the Snap to Glyph section (with no
/// type selected too) and Hide Snap to Glyph Options hides it; its checkboxes, dimmed while View ›
/// Snap to Glyph is off, run `view.snapToGlyph.options`.
#[test]
fn snap_to_glyph_options_show_from_the_menu_and_set_the_options() {
    use crate::tests::panel_harness::Panel;
    // PLAN: assumed row id and params (type-w10's table).
    let toggle = CommandRef::with_params("ui.character.show", json!({"option": "snapToGlyph"}));
    let labels = ["Baseline", "x-height", "Glyph Bounds", "Proximity Guides", "Angular Guides", "Anchor Point"];
    let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
    panel.frame();
    assert!(!panel.shows("Proximity Guides"), "hidden at first");
    fire(&mut panel.app(), &toggle);
    assert!(panel.app().ui.snap_to_glyph_options);
    panel.frame();
    assert!(labels.iter().all(|l| panel.shows(l)), "every option of the block shows");
    assert!(!panel.enabled("Angular Guides"), "dimmed while Snap to Glyph is off");
    panel.click("Angular Guides");
    assert!(panel.app().session.prefs.glyph_snap.angular, "a dimmed checkbox does nothing");
    panel.app().ui.view.snap_to_glyph = true;
    panel.frame();
    assert!(panel.enabled("Angular Guides"));
    panel.click("Angular Guides");
    panel.click("x-height");
    let o = panel.app().session.prefs.glyph_snap;
    assert!(!o.angular && !o.x_height && o.baseline && o.bounds && o.proximity && o.anchors, "{o:?}");
    panel.click("Angular Guides");
    assert!(panel.app().session.prefs.glyph_snap.angular);
    fire(&mut panel.app(), &toggle);
    panel.frame();
    assert!(!panel.shows("Proximity Guides"));
}

/// #5273: the Snap to Glyph options come after every character attribute, so showing them from the
/// panel menu asks the panel to scroll to them; showing them does not turn Snap to Glyph on, their
/// first checkbox does.
#[test]
fn snap_to_glyph_options_scroll_into_view_and_turn_snapping_on() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 40, "text": "Glyphs"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, show);
    // PLAN: assumed row id and params (type-w10's table).
    fire(&mut panel.app(), &CommandRef::with_params("ui.character.show", json!({"option": "snapToGlyph"})));
    assert!(panel.app().ui.snap_to_glyph_reveal, "the menu asks for the scroll");
    panel.frame();
    assert!(!panel.app().ui.view.snap_to_glyph, "showing the options leaves snapping off");
    panel.click("Snap to Glyph");
    assert!(panel.app().ui.view.snap_to_glyph, "the first checkbox turns Snap to Glyph on");
    panel.click("Anchor Point");
    assert!(!panel.app().session.prefs.glyph_snap.anchors, "the options take clicks once it is on");
}

/// Copy and Cut take a selected story after a frame threaded in before the edited one took its whole
/// text.
#[test]
fn copy_and_cut_take_a_story_that_left_the_edited_frame() {
    for cut in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
        let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
        let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("text.thread.create", json!({})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();
        let c = app.run("text.thread.add", json!({"from": a, "before": true, "rect": [700, 10, 400, 600]})).unwrap()["id"].as_u64().unwrap();
        let text = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        };
        assert_eq!((text(&app, a), text(&app, b), text(&app, c)), (String::new(), String::new(), story.clone()));
        assert!(intercept_text_command(&mut app, if cut { "edit.cut" } else { "edit.copy" }).is_some());
        let copied: Vec<String> = app
            .session
            .clipboard
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Text(t) => Some(t.plain_text()),
                _ => None,
            })
            .collect();
        assert_eq!(copied, std::slice::from_ref(&story), "cut: {cut}");
        assert_eq!(text(&app, c).is_empty(), cut);
        if cut {
            // A story that holds no text has nothing to copy, so Cut does not run its delete.
            app.run("select.all", json!({})).unwrap();
            assert_eq!(text_story(&app).map(|frames| frames.len()), Some(3));
            assert!(!text_copy(&mut app, false));
        }
    }
}

/// After Select All in a frame of threaded text, the Character and Paragraph panels and Copy act on
/// the text of every frame of the story.
#[test]
fn select_all_in_threaded_text_formats_and_copies_the_whole_story() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    assert_eq!(text_story(&app), Some(vec![NodeId(a), NodeId(b)]));
    let frame = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    format(&mut app, json!({"size": 9}));
    crate::panels::paragraph::run_on_paragraphs(&mut app, "text.setFormat", json!({"spaceBefore": 4})).unwrap();
    for id in [a, b] {
        let t = frame(&app, id);
        assert_eq!(distinct(t.runs.iter().map(|r| r.style.size)), [9.0], "every character of frame {id} is 9 pt");
        assert!((t.para_at(0).space_before - 4.0).abs() < 1e-9, "frame {id}'s paragraphs take the space");
    }
    assert!(intercept_text_command(&mut app, "edit.copy").is_some());
    let copied: Vec<String> = app
        .session
        .clipboard
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.plain_text()),
            _ => None,
        })
        .collect();
    assert_eq!(copied, [story]);
}

/// A story threaded through three frames in order, the first `height` tall.
fn three_frame_story(height: u32) -> (VectorcraftApp, u64, u64, u64) {
    three_frames_of(&"The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(6), height)
}

/// `story` threaded through three frames in order, the first `height` tall.
fn three_frames_of(story: &str, height: u32) -> (VectorcraftApp, u64, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": height}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    let c = app.run("text.thread.add", json!({"from": b, "rect": [400, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    (app, a, b, c)
}

/// Select All with the Type tool in frame `id` of a story.
fn select_all_from(app: &mut VectorcraftApp, id: u64) {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
}

fn story_frame(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn story_sizes(app: &VectorcraftApp, id: u64) -> Vec<f64> {
    story_frame(app, id).runs.iter().map(|r| r.style.size).collect()
}

/// `read` of the style of each byte of the story threaded through `frames`, in reading order.
fn story_bytes(app: &VectorcraftApp, frames: &[u64], read: fn(&CharStyle) -> f64) -> Vec<f64> {
    let mut values = Vec::new();
    for id in frames {
        for run in &story_frame(app, *id).runs {
            values.extend(std::iter::repeat_n(read(&run.style), run.text.len()));
        }
    }
    values
}

/// The bytes of `values` that do not hold what a scrub to `value` over bytes `range` leaves, where the other bytes
/// keep `rest`.
fn off(values: &[f64], range: std::ops::Range<usize>, value: f64, rest: f64) -> Vec<(usize, f64)> {
    values.iter().copied().enumerate().filter(|&(i, v)| v != if range.contains(&i) { value } else { rest }).collect()
}

/// Edits bytes `start..end` of the text in frame `id` with the Type tool.
fn edit_range(app: &mut VectorcraftApp, id: u64, start: usize, end: usize) {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": start, "caret": end}));
}

/// The gesture of the scrubs below.
fn scrub() -> craft::behavior::GestureId {
    craft::behavior::GestureId::new(1)
}

fn begin_scrub(app: &mut VectorcraftApp, from: CharacterChange) {
    apply_character_event(app, EditEvent::begin(scrub(), Mixed::Same(from), "Character".into(), None));
}

fn scrub_to(app: &mut VectorcraftApp, to: CharacterChange) {
    apply_character_event(app, EditEvent::update(scrub(), to));
}

fn release_scrub(app: &mut VectorcraftApp, from: CharacterChange, to: CharacterChange) {
    apply_character_event(app, EditEvent::commit(scrub(), Mixed::Same(from), to));
}

fn cancel_scrub(app: &mut VectorcraftApp) {
    apply_character_event(app, EditEvent::cancel(scrub(), craft::behavior::CancelReason::Escape, None));
}

/// One scrub of a Character field over a Type tool range that reaches the end of a frame that threads on sets each of
/// its values on the whole range and nothing else, though the value before it moved part of the range, or all of it, on
/// to the next frame. The scrub is one undo step, named as one value's step is, and one command in the journal.
#[test]
fn a_scrub_over_a_threaded_frames_end_sets_each_value_on_the_whole_range() {
    let size = CharacterChange::Size;
    for whole in [false, true] {
        let (mut app, a, b, c) = three_frame_story(60);
        let len = story_frame(&app, a).plain_text().len();
        let start = if whole { len - 6 } else { len / 2 };
        edit_range(&mut app, a, start, len);
        let target = character_target(&app, true);
        let (undo, journal) = (undo_steps(&app), app.session.journal.len());
        let sizes = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.size);
        begin_scrub(&mut app, size(12.0));
        scrub_to(&mut app, size(24.0));
        let held = story_frame(&app, a).plain_text().len();
        assert!(held < if whole { start + 1 } else { len }, "the larger type moves selected characters on (whole {whole}): {held} of {len}");
        for value in [26.0, 30.0] {
            scrub_to(&mut app, size(value));
            assert_eq!(off(&sizes(&app), start..len, f64::from(value), 12.0), [], "{value} pt is on the selected characters only (whole {whole})");
            assert_eq!(values(&mut app).size, Some(value), "the field shows the selected characters' size (whole {whole})");
            assert_eq!(character_target(&app, true), target, "the field keeps its edit target (whole {whole})");
        }
        release_scrub(&mut app, size(12.0), size(28.0));
        assert_eq!(off(&sizes(&app), start..len, 28.0, 12.0), [], "the last value is on the selected characters only (whole {whole})");
        assert!(!app.session.in_interaction(), "no preview stays open (whole {whole})");
        assert_eq!(app.session.journal.len(), journal + 1, "the journal keeps the last value's command (whole {whole})");
        assert_eq!(undo_steps(&app), undo + 1, "the scrub is one undo step (whole {whole})");
        assert_eq!(app.session.active().unwrap().history.undo.last().unwrap().label, "Character");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(distinct(sizes(&app)), [12.0], "one undo takes the scrub back (whole {whole})");
    }
}

/// At a caret a field sets all the text its frame holds: each value of a scrub sets the text the frame held when the
/// scrub began.
#[test]
fn a_scrub_at_a_caret_in_a_threaded_frame_sets_each_value_on_the_text_it_began_with() {
    let size = CharacterChange::Size;
    for at_end in [false, true] {
        let (mut app, a, b, c) = three_frame_story(60);
        let len = story_frame(&app, b).plain_text().len();
        let start = story_frame(&app, a).plain_text().len();
        let caret = if at_end { len } else { 0 };
        edit_range(&mut app, b, caret, caret);
        let sizes = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.size);
        begin_scrub(&mut app, size(12.0));
        for value in [24.0, 30.0, 18.0] {
            scrub_to(&mut app, size(value));
            assert!(story_frame(&app, b).plain_text().len() < len, "the larger type moves characters on");
            assert_eq!(off(&sizes(&app), start..start + len, f64::from(value), 12.0), [], "{value} pt (at the end {at_end})");
            assert_eq!(values(&mut app).size, Some(value), "the field shows the size it set (at the end {at_end})");
        }
        release_scrub(&mut app, size(12.0), size(18.0));
        assert_eq!(off(&sizes(&app), start..start + len, 18.0, 12.0), [], "the last value (at the end {at_end})");
    }
}

/// A tracking scrub at the start of a paragraph shows that paragraph's Auto Leading.
#[test]
fn a_tracking_scrub_keeps_the_carets_paragraph_leading() {
    let first = "First paragraph\n";
    let story = format!("{first}{}", "The second paragraph flows into another frame. ".repeat(4));
    let (mut app, a, b, _) = three_frames_of(&story, 60);
    let caret = first.len();
    assert!(!story_frame(&app, b).plain_text().is_empty());
    app.run("text.setFormat", json!({"id": a, "start": caret, "end": caret + 1, "autoLeading": 150})).unwrap();
    edit_range(&mut app, a, 0, 0);
    let first_leading = shared_leading(&app);
    edit_range(&mut app, a, caret, caret);
    let second_leading = shared_leading(&app);
    assert!(second_leading.is_some());
    assert_ne!(second_leading, first_leading);

    let tracking = CharacterChange::Tracking;
    begin_scrub(&mut app, tracking(0.0));
    scrub_to(&mut app, tracking(100.0));
    assert_eq!(shared(&app, |s| s.tracking), Some(100.0));
    assert_eq!(shared_leading(&app), second_leading);
}

/// Cancel takes a scrub in threaded text back. A cancel that arrives when the scrub has no preview open, as after a
/// press on the canvas kept it, leaves another gesture's preview open.
#[test]
fn canceling_a_scrub_in_threaded_text_takes_back_its_own_values_only() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    edit_range(&mut app, a, len / 2, len);
    let sizes = |app: &VectorcraftApp| distinct(story_bytes(app, &[a, b, c], |s| s.size));
    let undo = undo_steps(&app);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    cancel_scrub(&mut app);
    assert_eq!(sizes(&app), [12.0], "the cancel takes the values back");
    assert_eq!(undo_steps(&app), undo, "the cancel leaves no undo step");
    assert!(!app.session.in_interaction());
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    app.session.commit_interaction().unwrap();
    app.begin_interaction("Move").unwrap();
    cancel_scrub(&mut app);
    assert!(app.session.in_interaction(), "the other gesture goes on");
    assert_eq!(sizes(&app), [12.0, 24.0], "the kept value stays");
}

/// Undo of an unrelated edit preserves the Type selection after a canceled size scrub.
/// Undo of a kept scrub places the caret where the frame text changes.
#[test]
fn undo_tracks_a_threaded_size_scrub_only_when_it_is_kept() {
    let size = CharacterChange::Size;
    for read_preview in [false, true] {
        let (mut app, a, _, _) = three_frame_story(60);
        let other = app.run("shape.rectangle", json!({"x": 10, "y": 250, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let len = story_frame(&app, a).plain_text().len();
        edit_range(&mut app, a, len / 2, len);
        let range = Some((NodeId(a), len / 2, len));
        let undo = undo_steps(&app);
        app.run("object.transform", json!({"ids": [other], "matrix": [1, 0, 0, 1, 10, 0]})).unwrap();
        assert_eq!(text_editing(&app), range);

        begin_scrub(&mut app, size(12.0));
        scrub_to(&mut app, size(24.0));
        assert!(story_frame(&app, a).plain_text().len() < len, "the scrub reflows the frame");
        if read_preview {
            app.session.execute("document.info", &json!({})).unwrap();
        }
        cancel_scrub(&mut app);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(undo_steps(&app), undo);
        assert_eq!(text_editing(&app), range, "undoing the move preserves the range (document.info: {read_preview})");

        begin_scrub(&mut app, size(12.0));
        scrub_to(&mut app, size(24.0));
        app.session.commit_interaction().unwrap();
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(text_editing(&app), Some((NodeId(a), len, len)), "undoing the kept reflow places the caret at the restored text's end");
    }
}

/// A size scrub moves the opening Bold text into the previous frame.
/// Bold reads the Regular text that stays selected and changes that same text.
#[test]
fn bold_reads_the_range_left_by_a_kept_size_scrub() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
    let text = "Lead\nBold\nRegular\nRegular\nRegular";
    let area = json!({"x": 10, "y": 10, "text": text, "font": TWO_AXIS_FAMILY, "size": 80, "area": {"width": 150, "height": 34}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": a, "start": 0, "end": 5, "size": 12})).unwrap();
    app.run("text.setRangeStyle", json!({"id": a, "start": 5, "end": 10, "style": "Bold"})).unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    let before = story_frame(&app, b);
    assert!(before.plain_text().starts_with("Bold\n"));
    assert_eq!(before.first_style().font_style, "Bold");
    edit_range(&mut app, b, 0, before.plain_text().len());

    let size = CharacterChange::Size;
    begin_scrub(&mut app, size(80.0));
    scrub_to(&mut app, size(12.0));
    let shown = story_frame(&app, b);
    assert!(shown.plain_text().starts_with("Regular"));
    assert_eq!(shown.first_style().font_style, "Regular");
    let split = story_frame(&app, a).plain_text().len();
    let bold_bytes = |app: &VectorcraftApp| story_bytes(app, &[a, b], |s| f64::from(u8::from(s.font_style == "Bold")));
    let before = bold_bytes(&app);
    assert_eq!(toggle_face(&mut app, Face::Bold).unwrap(), json!({"style": "Bold"}));
    let after = bold_bytes(&app);
    assert_eq!(after[..split], before[..split]);
    assert_eq!(distinct(after[split..].iter().copied()), [1.0]);
}

/// A size scrub in threaded text uses an undo scope during another preview.
/// Cancel and commit leave the original interaction open with its label and preview command.
#[test]
fn a_size_scrub_leaves_another_preview_open() {
    let size = CharacterChange::Size;
    for cancel in [true, false] {
        let (mut app, a, _, _) = three_frame_story(60);
        edit_range(&mut app, a, 0, 3);
        app.begin_interaction("3D").unwrap();
        app.session.preview("text.setRangeStyle", &json!({"id": a, "start": 0, "end": 3, "tracking": 100})).unwrap();
        let interaction = app.session.active().unwrap().interaction.as_ref().unwrap();
        let id = interaction.id;
        let preview = interaction.preview.clone().unwrap();

        begin_scrub(&mut app, size(12.0));
        scrub_to(&mut app, size(24.0));
        assert!(app.edit_scopes.contains_key(&scrub()));
        assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().label, "3D");
        assert_eq!(story_sizes(&app, a)[0], 24.0);
        if cancel {
            cancel_scrub(&mut app);
        } else {
            release_scrub(&mut app, size(12.0), size(30.0));
            assert_eq!(story_sizes(&app, a)[0], 30.0);
        }
        assert!(!app.edit_scopes.contains_key(&scrub()));
        let interaction = app.session.active().unwrap().interaction.as_ref().unwrap();
        assert_eq!(interaction.id, id);
        assert_eq!(interaction.label, "3D");
        assert_eq!(interaction.preview.as_ref(), Some(&preview));
    }
}

/// Copy leaves the size preview open and the scrub can still cancel it.
#[test]
fn copy_leaves_a_size_scrub_open() {
    let size = CharacterChange::Size;
    let (mut app, a, _, _) = three_frame_story(60);
    edit_range(&mut app, a, 0, 3);
    let before = app.session.active().unwrap().doc.clone();
    let undo = undo_steps(&app);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    app.run("edit.copy", json!({})).unwrap();
    assert_eq!(app.session.clipboard.text().as_deref(), Some("The"));
    assert!(app.session.in_interaction());
    assert_eq!(story_sizes(&app, a)[0], 24.0);
    cancel_scrub(&mut app);
    assert!(!app.session.in_interaction());
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(undo_steps(&app), undo);
}

#[test]
fn cut_during_a_font_hover_copies_the_text_it_deletes() {
    let (mut app, a, b, c) = three_frame_story(60);
    let doc = &app.session.doc().unwrap().doc;
    let before = doc.story_text(NodeId(a));
    let end = story_frame(&app, a).plain_text().len();
    let start = end / 2;
    edit_range(&mut app, a, start, end);
    font_menu::apply_style_preview(
        &mut app,
        egui::Id::unique("font hover"),
        craft::behavior::Preview::Shows(json!({"font": "Source Serif 4", "size": 24})),
    );
    assert!(font_menu::owns_preview(&app));
    assert!(story_frame(&app, a).plain_text().len() < end, "the hover moves selected text into the next frame");

    assert_eq!(app.run("edit.cut", json!({})), Ok(Value::Null));
    assert_eq!(app.session.clipboard.text().as_deref(), Some(&before[start..end]));
    let after: String = [a, b, c].into_iter().map(|id| story_frame(&app, id).plain_text()).collect();
    assert_eq!(after, before[..start].to_owned() + &before[end..]);
}

#[test]
fn text_edits_during_a_panel_preview_refuse_a_range_that_spans_baseline_frames() {
    let message = vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME;
    for hover in [true, false] {
        let (mut app, a, end) = if hover {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
            let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
            let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
            app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap();
            let end = story_frame(&app, a).plain_text().len();
            edit_range(&mut app, a, 1, 1);
            font_menu::apply_style_preview(
                &mut app,
                egui::Id::unique("font hover"),
                craft::behavior::Preview::Shows(json!({"font": "Source Serif 4", "story": true, "size": 4})),
            );
            assert!(font_menu::owns_preview(&app));
            (app, a, end)
        } else {
            let (mut app, a, _, _) = three_frame_story(60);
            let end = story_frame(&app, a).plain_text().len();
            edit_range(&mut app, a, 0, end);
            let size = CharacterChange::Size;
            begin_scrub(&mut app, size(12.0));
            scrub_to(&mut app, size(4.0));
            assert!(gesture_base(app.session.doc().unwrap()).is_some());
            (app, a, end)
        };
        assert!(story_frame(&app, a).plain_text().len() > end);
        app.session.set_tool_option("select", &json!({"start": 1, "end": end + 1}));
        assert!(text_editing_for_preview(&app).is_none());
        let shown = app.session.doc().unwrap().doc.clone();
        let interaction = app.session.doc().unwrap().interaction.as_ref().unwrap().id;
        let preview_count = app.session.preview_count();
        let selection = text_editing_shown(&app);
        app.session.clipboard = Clipboard::of_type(app.session.doc().unwrap(), NodeId(a), Some(0..1)).unwrap();
        let clipboard = app.session.clipboard.clone();

        app.status("");
        assert_eq!(text_key_result(&mut app, ToolKey::Backspace, Mods::default()), Err(message.to_owned()));
        assert_eq!(app.ui.status, message);
        assert_eq!(app.session.doc().unwrap().doc, shown);
        assert_eq!(app.session.preview_count(), preview_count);

        for id in ["edit.cut", "edit.clear", "edit.paste", "edit.pasteWithoutFormatting"] {
            app.status("");
            assert_eq!(app.run(id, json!({})), Err(message.to_owned()), "{id}");
            assert_eq!(app.ui.status, message, "{id}");
            assert_eq!(app.session.doc().unwrap().interaction.as_ref().unwrap().id, interaction, "{id}");
            assert_eq!(app.session.preview_count(), preview_count, "{id}");
            assert_eq!(text_editing_shown(&app), selection, "{id}");
            assert_eq!(app.session.doc().unwrap().doc, shown, "{id}");
            assert_eq!(app.session.clipboard, clipboard, "{id}");
        }
        if hover {
            app.status("");
            font_menu::apply_font(&mut app, "Source Serif 4", None, Live::Released);
            assert_eq!(app.ui.status, message);
            assert!(font_menu::owns_preview(&app));
            assert_eq!(app.session.doc().unwrap().doc, shown);
        }
    }
}

/// Cut at a collapsed caret leaves the size preview open and the scrub can still apply values.
#[test]
fn cut_at_a_caret_leaves_a_size_scrub_open() {
    let size = CharacterChange::Size;
    let (mut app, a, _, _) = three_frame_story(60);
    edit_range(&mut app, a, 0, 0);
    let undo = undo_steps(&app);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    app.run("edit.cut", json!({})).unwrap();
    assert!(app.session.in_interaction());
    assert_eq!(undo_steps(&app), undo);
    scrub_to(&mut app, size(30.0));
    assert_eq!(story_sizes(&app, a)[0], 30.0);
}

#[test]
fn reset_panels_keep_a_threaded_size_scrub_as_a_separate_undo_step() {
    for panel in ["character", "paragraph"] {
        let (mut app, a, b, c) = three_frames_of("First\u{2028}line\nSecond\nThird", 70);
        app.run("text.setFormat", json!({"id": a, "underline": true, "spaceBefore": 8})).unwrap();
        let original = app.session.active().unwrap().doc.clone();
        let original_text = story_frame(&app, a).plain_text();
        let len = original_text.len();
        assert!(original_text.contains("Second"), "both paragraphs start in the edited frame");
        edit_range(&mut app, a, 0, len);
        begin_scrub(&mut app, CharacterChange::Size(12.0));
        scrub_to(&mut app, CharacterChange::Size(36.0));
        let shown = story_frame(&app, a).plain_text();
        let split = shown.len();
        assert!(!shown.is_empty() && !shown.contains("Second"), "the second paragraph moves out of the edited frame");
        let underlined = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| f64::from(u8::from(s.underline)));
        let shown_underline = underlined(&app);
        assert_eq!(shown_underline[split], 1.0, "the moved text is underlined before reset");
        let second_spacing = |app: &VectorcraftApp| {
            [a, b, c].into_iter().map(|id| story_frame(app, id)).find_map(|text| {
                let at = text.plain_text().find("Second")?;
                Some(text.para_at(text.paragraphs_in(at, at).start).space_before)
            })
        };
        assert_eq!(second_spacing(&app), Some(8.0), "the moved paragraph has spacing before reset");
        let before_reset = app.session.active().unwrap().doc.clone();

        app.run(&format!("ui.{panel}.reset"), json!({})).unwrap();
        if panel == "character" {
            let after = underlined(&app);
            assert_eq!(distinct(after[..split].iter().copied()), [0.0], "the edited frame's underline was reset");
            assert_eq!(after[split..], shown_underline[split..], "the moved text keeps its underline");
        } else {
            assert_eq!(story_frame(&app, a).para_at(0).space_before, 0.0, "the edited paragraph's spacing was reset");
            assert_eq!(second_spacing(&app), Some(8.0), "the moved paragraph keeps its spacing");
        }
        assert!(!app.session.in_interaction(), "{panel}: the size preview was kept");
        assert!(app.session.active().unwrap().undo_group.is_none());
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, before_reset, "{panel}: the first Undo leaves the preview's size and restores formatting");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, original, "{panel}: the second Undo restores the original size");
    }
}

#[test]
fn reset_panels_keep_a_font_family_wheel_as_a_separate_undo_step() {
    for panel in ["character", "paragraph"] {
        let (mut app, a) = formatted_text_for_font_reset();
        let original = app.session.active().unwrap().doc.clone();
        let steps = undo_steps(&app);
        let wheel = craft::behavior::GestureId::new(2);
        font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font".into(), None), None);
        font_menu::apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
        assert_eq!(story_frame(&app, a).first_style().font_family, "Source Serif 4");
        assert_eq!(undo_steps(&app), steps, "{panel}: the wheel is still previewing");
        let font = app.session.active().unwrap().doc.clone();

        app.run(&format!("ui.{panel}.reset"), json!({})).unwrap();
        assert_eq!(undo_steps(&app), steps + 2, "{panel}: the font and reset have separate undo steps");
        assert!(!app.session.in_interaction());
        let reset = app.session.active().unwrap().doc.clone();
        font_menu::apply_family(&mut app, EditEvent::update(wheel, "Inter".into()), None);
        font_menu::apply_family(&mut app, EditEvent::commit(wheel, Mixed::Same("Inter".into()), "Inter".into()), None);
        assert_eq!(app.session.active().unwrap().doc, reset, "{panel}: later wheel events leave the reset in place");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, font, "{panel}: the first Undo restores pre-reset formatting");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, original, "{panel}: the second Undo restores the original font");
    }
}

#[test]
fn reset_panels_cancel_a_font_hover_preview() {
    use craft::behavior::Preview;

    for panel in ["character", "paragraph"] {
        let (mut app, a) = formatted_text_for_font_reset();
        let original = app.session.active().unwrap().doc.clone();
        let steps = undo_steps(&app);
        let owner = egui::Id::unique("font hover");
        font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
        assert_eq!(story_frame(&app, a).first_style().font_family, "Source Serif 4");

        app.run(&format!("ui.{panel}.reset"), json!({})).unwrap();
        assert_eq!(story_frame(&app, a).first_style().font_family, "Inter", "{panel}: the hover font was discarded");
        assert_eq!(undo_steps(&app), steps + 1, "{panel}: only reset adds an undo step");
        assert!(!app.session.in_interaction());
        font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, original, "{panel}: Undo restores the document before the hover");
    }
}

fn formatted_text_for_font_reset() -> (VectorcraftApp, u64) {
    let (mut app, a, _, _) = three_frame_story(60);
    app.run("text.setRangeStyle", json!({"id": a, "font": "Inter"})).unwrap();
    app.run("text.setFormat", json!({"id": a, "underline": true, "spaceBefore": 8})).unwrap();
    edit_range(&mut app, a, 0, 3);
    (app, a)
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

#[test]
fn a_text_edit_does_not_keep_a_font_wheel_preview_replaced_by_another_write() {
    let (mut app, a, _, _) = three_frame_story(60);
    edit_range(&mut app, a, 0, 3);
    let before = app.session.active().unwrap().doc.clone();
    let steps = undo_steps(&app);
    let wheel = craft::behavior::GestureId::new(2);
    let original_family = font_field_style(&app).unwrap().font_family;
    font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same(original_family), "Font".into(), None), None);
    font_menu::apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    app.session.preview("text.setRangeStyle", &json!({"id": a, "start": 0, "end": 3, "tracking": 100})).unwrap();

    text_editing_kept(&mut app).unwrap();
    assert!(app.session.in_interaction(), "the wheel no longer owns the last preview");
    assert_eq!(undo_steps(&app), steps);
    app.session.cancel_interaction().unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
}

#[test]
fn text_edit_preparation_leaves_a_preview_that_replaced_a_font_hover_open() {
    let (mut app, a) = formatted_text_for_font_reset();
    let original = app.session.active().unwrap().doc.clone();
    let steps = undo_steps(&app);
    let owner = egui::Id::unique("font hover");
    font_menu::apply_preview(&mut app, owner, craft::behavior::Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(story_frame(&app, a).first_style().font_family, "Source Serif 4");
    app.session.preview("text.setRangeStyle", &json!({"id": a, "start": 0, "end": 3, "tracking": 100})).unwrap();
    let replacement = app.session.active().unwrap().doc.clone();
    assert_ne!(replacement, original);

    text_editing_kept(&mut app).unwrap();
    assert!(app.session.in_interaction(), "text edit preparation leaves the replacement interaction open");
    assert_eq!(app.session.active().unwrap().doc, replacement);
    assert_eq!(undo_steps(&app), steps);
    app.session.cancel_interaction().unwrap();
    assert_eq!(app.session.active().unwrap().doc, original);
}

#[test]
fn canceling_a_font_wheel_leaves_its_replacement_preview_open() {
    use craft::behavior::Preview;

    let (mut app, a) = formatted_text_for_font_reset();
    let original = app.session.active().unwrap().doc.clone();
    let wheel = craft::behavior::GestureId::new(2);
    let steps = undo_steps(&app);
    let picker = egui::Id::unique("font hover");
    font_menu::apply_preview(&mut app, picker, Preview::Shows("Source Sans 3".into()), None);
    font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font".into(), None), None);
    font_menu::apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    font_menu::apply_preview(&mut app, picker, Preview::Ended, None);
    assert_eq!(story_frame(&app, a).first_style().font_family, "Source Serif 4");
    font_menu::apply_family(&mut app, EditEvent::cancel(wheel, CancelReason::Escape, None), None);
    assert!(!app.session.in_interaction(), "cancel rolls back the wheel's own preview");
    assert_eq!(app.session.active().unwrap().doc, original);

    let wheel = wheel.next();
    font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font".into(), None), None);
    font_menu::apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    app.session.preview("text.setRangeStyle", &json!({"id": a, "start": 0, "end": 3, "tracking": 100})).unwrap();
    let replacement = app.session.active().unwrap().doc.clone();

    font_menu::apply_family(&mut app, EditEvent::cancel(wheel, CancelReason::Escape, None), None);
    assert!(app.session.in_interaction(), "the wheel no longer owns the last preview");
    assert_eq!(app.session.active().unwrap().doc, replacement);
    assert_eq!(undo_steps(&app), steps);
}

/// A character toggle keeps the size preview before applying to the selected characters.
/// The scrub's later values leave both edits in place.
#[test]
fn a_character_toggle_settles_a_scrub_in_threaded_text() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    edit_range(&mut app, a, 0, len);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    let shown = story_frame(&app, a).plain_text().len();
    assert!(shown > 0 && shown < len, "part of the selected range moves on");
    let underlines = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| f64::from(u8::from(s.underline)));
    assert_eq!(toggle_underline(&mut app).unwrap(), json!(true));
    assert!(!app.session.in_interaction());
    release_scrub(&mut app, size(12.0), size(30.0));
    assert_eq!(off(&underlines(&app), 0..shown, 1.0, 0.0), [], "the selected characters are underlined");
    assert_eq!(off(&story_bytes(&app, &[a, b, c], |s| s.size), 0..len, 24.0, 12.0), [], "the kept size stays");

    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    app.run("text.setRangeStyle", json!({"id": a, "start": 0, "end": shown, "underline": true})).unwrap();
    edit_range(&mut app, a, 0, len);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    assert_eq!(story_frame(&app, a).plain_text().len(), shown);
    assert!(shown < len, "part of the selected range moves on");
    let underlines = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| f64::from(u8::from(s.underline)));
    assert_eq!(off(&underlines(&app), 0..shown, 1.0, 0.0), [], "only the characters that stay are underlined");
    assert_eq!(run(&mut app, "ui.character.toggle", &json!({"key": "underline"})), Some(Ok(json!(false))));
    assert!(!app.session.in_interaction());
    assert_eq!(distinct(underlines(&app)), [0.0], "the toggle removes the underline from the characters that stay");
}

/// An unavailable Bold face leaves the size scrub open, so Escape restores the text with no undo step.
#[test]
fn unavailable_bold_leaves_a_size_scrub_open_in_threaded_text() {
    use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};
    vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap());
    let family = HEIGHT_FAMILY;
    let size = CharacterChange::Size;
    let (mut app, a, _, _) = three_frame_story(60);
    app.run("text.setRangeStyle", json!({"id": a, "story": true, "font": family, "style": "Regular"})).unwrap();
    let len = story_frame(&app, a).plain_text().len();
    edit_range(&mut app, a, 0, len);
    let before = app.session.active().unwrap().doc.clone();
    let undo = undo_steps(&app);

    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    let preview = app.session.active().unwrap().doc.clone();
    assert_ne!(preview, before);
    assert_eq!(app.run("type.bold", json!({})), Err(format!("{family} has no Bold style")));
    assert!(app.session.in_interaction());
    assert_eq!(app.session.active().unwrap().doc, preview);
    assert_eq!(undo_steps(&app), undo);

    cancel_scrub(&mut app);
    assert!(!app.session.in_interaction());
    assert_eq!(app.session.active().unwrap().doc, before);
    assert_eq!(undo_steps(&app), undo);
}

/// A scrub in threaded text keeps the edit another caller makes while it runs, as its own undo step, and goes on from
/// it: its next value, its release and the removal of its field each leave both.
#[test]
fn a_scrub_in_threaded_text_keeps_another_callers_edit() {
    let scale = CharacterChange::HorizontalScale;
    for (update, remove) in [(false, false), (true, false), (false, true)] {
        let case = format!("update {update}, remove {remove}");
        let (mut app, a, b, c) = three_frame_story(60);
        let len = story_frame(&app, b).plain_text().len();
        edit_range(&mut app, b, 0, len);
        let original = app.session.active().unwrap().doc.clone();
        let start = story_frame(&app, a).plain_text().len();
        let scales = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.h_scale);
        begin_scrub(&mut app, scale(100.0));
        scrub_to(&mut app, scale(150.0));
        assert!(story_frame(&app, b).plain_text().len() < len, "selected characters move to the next frame");
        app.run("paint.setFill", json!({"ids": [a], "color": "#ff0000"})).unwrap();
        let fill = |app: &VectorcraftApp| distinct(story_frame(app, a).runs.iter().map(|run| run.style.fill.clone()));
        let filled = fill(&app);
        assert_eq!(filled.len(), 1, "the filled frame has one fill");
        assert_eq!(off(&scales(&app), start..start + len, 150.0, 100.0), [], "the scrub's value stays on show ({case})");
        let mut value = 150.0;
        if update {
            value = 160.0;
            scrub_to(&mut app, scale(160.0));
            assert_eq!(off(&scales(&app), start..start + len, 160.0, 100.0), [], "the scrub goes on ({case})");
        }
        if remove {
            crate::edits::end_removed(&mut app, &[scrub()]);
        } else {
            value = 170.0;
            release_scrub(&mut app, scale(100.0), scale(170.0));
        }
        assert!(!app.session.in_interaction(), "no preview stays open ({case})");
        assert_eq!(off(&scales(&app), start..start + len, value, 100.0), [], "the scrub keeps its last value ({case})");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(distinct(scales(&app)), [100.0], "one undo removes the scrub ({case})");
        assert_eq!(fill(&app), filled, "the other caller's edit stays ({case})");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, original, "the other caller's edit has its own undo step ({case})");
    }
}

/// A scrub's later values leave the text alone when another caller reflows the edited story.
#[test]
fn a_scrub_in_threaded_text_ignores_later_values_after_its_frame_reflows() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let before = story_frame(&app, a).plain_text();
    edit_range(&mut app, b, 0, 6);
    let sizes = |app: &VectorcraftApp| distinct(story_bytes(app, &[a, b, c], |s| s.size));
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    assert!(sizes(&app).contains(&24.0));
    app.run("text.reshapeArea", json!({"id": a, "anchors": [[0, 1], [0, 2]], "dx": -110, "dy": 0})).unwrap();
    assert_ne!(story_frame(&app, a).plain_text(), before, "the narrower frame holds less of the story");
    scrub_to(&mut app, size(28.0));
    assert_eq!(sizes(&app), [12.0], "the update leaves every character at 12 pt");
    release_scrub(&mut app, size(12.0), size(30.0));
    assert_eq!(sizes(&app), [12.0], "the commit leaves every character at 12 pt");
}

/// A scrub whose frame another caller reflowed stays over after another field's edit, and leaves later typing open.
#[test]
fn another_field_edit_keeps_a_scrub_settled_after_its_frame_reflows() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let before = story_frame(&app, a).plain_text();
    edit_range(&mut app, b, 0, 6);
    let sizes = |app: &VectorcraftApp| distinct(story_bytes(app, &[a, b, c], |s| s.size));
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    assert!(sizes(&app).contains(&24.0));
    app.run("text.reshapeArea", json!({"id": a, "anchors": [[0, 1], [0, 2]], "dx": -110, "dy": 0})).unwrap();
    assert_ne!(story_frame(&app, a).plain_text(), before, "the narrower frame holds less of the story");
    change(&mut app, CharacterChange::Tracking(10.0));
    scrub_to(&mut app, size(28.0));
    assert_eq!(sizes(&app), [12.0], "the update leaves every character at 12 pt");
    app.session.tool_text("x", vectorcraft_engine::ViewInfo::default()).unwrap();
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    release_scrub(&mut app, size(12.0), size(30.0));
    assert_eq!(sizes(&app), [12.0], "the commit leaves every character at 12 pt");
    assert_eq!(app.session.tool_options()["typing"], json!(true), "the commit leaves typing open");
}

/// A command that changes no text, such as a selection of other art, leaves a scrub in threaded text running, and the
/// removal of its field then keeps its value.
#[test]
fn a_scrub_in_threaded_text_goes_on_after_a_selection_command() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    let start = len - 6;
    edit_range(&mut app, a, start, len);
    let sizes = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.size);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    app.run("paint.toggleActive", json!({})).unwrap();
    scrub_to(&mut app, size(26.0));
    assert_eq!(off(&sizes(&app), start..len, 26.0, 12.0), [], "the scrub goes on after a command that edits nothing");
    app.run("select.set", json!({"ids": [a, c]})).unwrap();
    assert_eq!(off(&sizes(&app), start..len, 26.0, 12.0), [], "the value stays on show");
    crate::edits::end_removed(&mut app, &[scrub()]);
    assert!(!app.session.in_interaction(), "no preview stays open");
    assert_eq!(off(&sizes(&app), start..len, 26.0, 12.0), [], "the removed field's value stays");
}

/// Select All keeps the size on show on the scrub's original range as one undo step.
/// An update or release leaves the rest of the story alone.
#[test]
fn a_scrub_in_threaded_text_keeps_its_range_when_select_all_runs() {
    let size = CharacterChange::Size;
    for update in [true, false] {
        let (mut app, a, b, c) = three_frame_story(60);
        let len = story_frame(&app, a).plain_text().len();
        let start = len / 2;
        edit_range(&mut app, a, start, len);
        let before = app.session.active().unwrap().doc.clone();
        let undo = undo_steps(&app);
        begin_scrub(&mut app, size(12.0));
        scrub_to(&mut app, size(24.0));
        assert_eq!(off(&story_bytes(&app, &[a, b, c], |s| s.size), start..len, 24.0, 12.0), []);
        let shown = app.session.active().unwrap().doc.clone();

        app.run("select.all", json!({})).unwrap();
        assert_eq!(text_story(&app), Some(vec![NodeId(a), NodeId(b), NodeId(c)]));
        assert!(app.session.in_interaction());
        if update {
            scrub_to(&mut app, size(26.0));
            assert_eq!(app.session.active().unwrap().doc, shown);
            assert_eq!(undo_steps(&app), undo + 1);
        }
        release_scrub(&mut app, size(12.0), size(28.0));
        assert_eq!(app.session.active().unwrap().doc, shown);
        assert!(!app.session.in_interaction());
        assert_eq!(undo_steps(&app), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc, before);
    }
}

/// A drag on a field's mark goes on after its first value moves selected characters to the next frame.
#[test]
fn a_label_scrub_goes_on_after_it_moves_selected_characters_to_the_next_frame() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    let start = len / 2;
    edit_range(&mut app, a, start, len);
    let scales = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.h_scale);
    let mut panel = Panel::new(app, show);
    panel.frame();
    let mark = panel.painted("↔T").first().copied().unwrap_or_else(|| panic!("no Horizontal scale mark in {:?}", panel.texts())).center();
    panel.drag_hold_between(mark, mark + egui::vec2(200.0, 0.0));
    let first = scales(&panel.app())[start];
    assert!(first > 100.0, "the first pointer move widens the selected text");
    assert!(story_frame(&panel.app(), a).plain_text().len() < len, "selected text moves on to the next frame");
    panel.frame();
    let at = panel.ctx().input(|input| input.pointer.latest_pos()).unwrap();
    panel.frame_with(vec![egui::Event::PointerMoved(at + egui::vec2(200.0, 0.0))]);
    let last = scales(&panel.app())[start];
    assert!(last > first, "the second pointer move goes on with the scrub: {first}, then {last}");
    panel.release();
    assert_eq!(off(&scales(&panel.app()), start..len, last, 100.0), [], "the release keeps the last value on the selected text");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(distinct(scales(&panel.app())), [100.0], "one undo takes the scrub back");
}

/// Each notch of a wheel run over the Font Size field steps from the size the notch before it set, though that size
/// moved the whole selected word on to the next frame.
#[test]
fn a_font_size_wheel_run_goes_on_after_it_moves_its_range_to_the_next_frame() {
    use crate::tests::panel_harness::Panel;
    // A frame height at which one more point of size moves the frame's last word on.
    let probe = |height: u32| {
        let (mut app, a, b, c) = three_frame_story(height);
        let text = story_frame(&app, a).plain_text();
        let start = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
        app.run("text.setRangeStyle", json!({"id": a, "start": start, "end": text.len(), "size": 13})).unwrap();
        let moves_on = story_frame(&app, a).plain_text().len() <= start;
        app.run("edit.undo", json!({})).unwrap();
        edit_range(&mut app, a, start, text.len());
        moves_on.then_some((app, a, b, c, start, text.len()))
    };
    let found = (30..=90).find_map(probe);
    let (app, a, b, c, start, len) = found.unwrap_or_else(|| panic!("no frame height moves the last word on to the next frame"));
    let sizes = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.size);
    let undo = undo_steps(&app);
    let mut panel = Panel::new(app, |app, ui| size_field(app, ui, "Font Size"));
    panel.focus("Font Size");
    let at = panel.rect("Font Size").center();
    panel.frame_with(vec![egui::Event::PointerMoved(at)]);
    for size in [13.0, 14.0, 15.0] {
        panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(1.0)]);
        panel.frame();
        panel.frame();
        assert_eq!(off(&sizes(&panel.app()), start..len, size, 12.0), [], "the notch to {size} pt");
        assert!(story_frame(&panel.app(), a).plain_text().len() <= start, "the range is in the next frame at {size} pt");
    }
    panel.advance(1.0);
    panel.frame();
    panel.frame();
    assert_eq!(undo_steps(&panel.app()), undo + 1, "the run is one undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(distinct(sizes(&panel.app())), [12.0], "one undo takes the run back");
}

/// A scrub of the Kerning field at a caret sets the pair it began at, and the field shows that pair's kerning after it
/// moves on to the next frame.
#[test]
fn a_kerning_scrub_at_a_threaded_frames_end_stays_on_its_pair() {
    let (mut app, a, b, c) = three_frame_story(60);
    let len = story_frame(&app, a).plain_text().len();
    // The caret before the last letter of the frame's last word.
    edit_range(&mut app, a, len - 2, len - 2);
    let kerning = |v: f32| CharacterChange::Kerning(Kerning::Manual(v));
    begin_scrub(&mut app, kerning(0.0));
    for value in [4000.0, 5000.0] {
        scrub_to(&mut app, kerning(value));
        assert!(story_frame(&app, a).plain_text().len() < len - 2, "the wider pair moves on");
        let set = story_bytes(&app, &[a, b, c], |s| s.kerning.unwrap_or(0.0));
        assert_eq!(off(&set, len - 3..len - 2, f64::from(value), 0.0), [], "the pair at the caret takes the value");
        assert_eq!(caret_kerning(&mut app), Some((f64::from(value), false)), "the field shows the pair's kerning");
    }
    release_scrub(&mut app, kerning(0.0), kerning(5000.0));
    assert_eq!(off(&story_bytes(&app, &[a, b, c], |s| s.kerning.unwrap_or(0.0)), len - 3..len - 2, 5000.0, 0.0), []);
}

/// A Variable Font slider's scrub sets each value on the whole range, and one that ends at the value it began with
/// leaves no undo step.
#[test]
fn an_axis_scrub_over_a_threaded_frames_end_sets_each_value_on_the_whole_range() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    // The font's heaviest weight widens these letters.
    let (mut app, a, b, c) = three_frames_of(&"Inn Ill nil ".repeat(30), 60);
    app.run("text.setRangeStyle", json!({"id": a, "story": true, "font": TWO_AXIS_FAMILY, "fontAxes": {"wght": 500}})).unwrap();
    let len = story_frame(&app, a).plain_text().len();
    let start = len / 2;
    edit_range(&mut app, a, start, len);
    let weights = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.font_axes["wght"]);
    let axes = |value| CharacterChange::Axes(vec![(*b"wght", value)]);
    let undo = undo_steps(&app);
    begin_scrub(&mut app, axes(500.0));
    for value in [700.0, 600.0, 500.0, 650.0] {
        scrub_to(&mut app, axes(value));
        assert!(value < 700.0 || story_frame(&app, a).plain_text().len() < len, "the heaviest weight moves characters on");
        assert_eq!(off(&weights(&app), start..len, f64::from(value), 500.0), [], "weight {value}");
    }
    release_scrub(&mut app, axes(500.0), axes(500.0));
    assert_eq!(distinct(weights(&app)), [500.0], "the scrub can end where it began");
    assert_eq!(undo_steps(&app), undo, "a scrub that ends where it began is no undo step");
}

/// Typing in progress is kept before a scrub in threaded text previews, whether the scrub ends or is canceled, and the
/// scrub sets the typed characters selected since.
#[test]
fn a_scrub_in_threaded_text_keeps_the_typing_before_it() {
    let size = CharacterChange::Size;
    for (real_time, cancel) in [(true, false), (true, true), (false, false), (false, true)] {
        let case = format!("real time {real_time}, cancel {cancel}");
        let (mut app, a, b, c) = three_frame_story(60);
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        edit_range(&mut app, a, 0, 0);
        app.session.tool_text("Wow ", vectorcraft_engine::ViewInfo::default()).unwrap();
        assert_eq!(app.session.tool_options()["typing"], json!(true));
        app.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
        begin_scrub(&mut app, size(12.0));
        for value in [24.0, 30.0] {
            scrub_to(&mut app, size(value));
            assert!(app.session.in_interaction(), "{value} pt is a preview ({case})");
            assert!(story_frame(&app, a).plain_text().starts_with("Wow The "), "the typing stays at {value} pt ({case})");
        }
        if cancel {
            cancel_scrub(&mut app);
        } else {
            release_scrub(&mut app, size(12.0), size(30.0));
        }
        assert_eq!(&story_frame(&app, a).plain_text()[..8], "Wow The ", "the typing stays ({case})");
        let set = if cancel { 12.0 } else { 30.0 };
        assert_eq!(off(&story_bytes(&app, &[a, b, c], |s| s.size), 0..4, set, 12.0), [], "the typed characters take the value ({case})");
    }
}

/// Characters typed on the canvas while a wheel run's preview is open stay when the run goes on, ends or is canceled.
#[test]
fn a_scrub_in_threaded_text_keeps_the_typing_during_it() {
    let size = CharacterChange::Size;
    for real_time in [true, false] {
        for end in ["update", "release", "cancel"] {
            let case = format!("real time {real_time}, {end}");
            let (mut app, a, b, c) = three_frame_story(60);
            app.run("prefs.set", json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
            edit_range(&mut app, a, 0, 3);
            begin_scrub(&mut app, size(12.0));
            scrub_to(&mut app, size(24.0));
            app.session.tool_text("Wow", vectorcraft_engine::ViewInfo::default()).unwrap();
            assert_eq!(app.session.tool_options()["typing"], json!(true));
            match end {
                "update" => scrub_to(&mut app, size(30.0)),
                "release" => release_scrub(&mut app, size(12.0), size(30.0)),
                _ => cancel_scrub(&mut app),
            }
            assert_eq!(app.session.tool_options()["typing"], json!(true), "typing stays open ({case})");
            end_typing(&mut app);
            let text: String = [a, b, c].iter().map(|&id| story_frame(&app, id).plain_text()).collect();
            assert!(text.starts_with("Wow quick"), "the typing stays ({case}): {}", &text[..12]);
            let sizes = story_bytes(&app, &[a, b, c], |s| s.size);
            assert_eq!(distinct(sizes[3..].iter().copied()), [12.0], "the text after Wow keeps 12 pt ({case})");
        }
    }
}

/// With Real-time Drawing off, two keystrokes on a blank line survive a Kerning scrub that has no pair to adjust.
/// Releasing the scrub leaves typing open and adds no undo step.
#[test]
fn a_kerning_scrub_at_a_blank_line_keeps_typing() {
    let (mut app, a, b, c) = three_frames_of("First\n\nLast", 100);
    app.run("prefs.set", json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let caret = "First\n".len();
    edit_range(&mut app, a, caret, caret);
    assert_eq!(caret_kerning(&mut app), None);
    let undo = undo_steps(&app);
    let before = app.session.active().unwrap().doc.clone();
    let kerning = |value| CharacterChange::Kerning(Kerning::Manual(value));
    begin_scrub(&mut app, kerning(0.0));
    scrub_to(&mut app, kerning(50.0));
    assert!(Arc::ptr_eq(&before, &app.session.active().unwrap().doc));

    for key in ["x", "y"] {
        app.session.tool_text(key, vectorcraft_engine::ViewInfo::default()).unwrap();
    }
    release_scrub(&mut app, kerning(0.0), kerning(75.0));
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    end_typing(&mut app);
    let text: String = [a, b, c].iter().map(|&id| story_frame(&app, id).plain_text()).collect();
    assert_eq!(text, "First\nxy\nLast");
    assert_eq!(undo_steps(&app), undo + 1);
}

/// Alt+Right with the Type tool during a size scrub keeps the size on show and changes the tracking, each as its own
/// undo step, and the scrub's later values leave the text alone.
#[test]
fn a_scrub_in_threaded_text_keeps_the_tracking_step_during_it() {
    use vectorcraft_tools::{Mods, ToolKey};

    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frame_story(60);
    let frames = [a, b, c];
    edit_range(&mut app, a, 0, 3);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));

    app.session.tool_key(ToolKey::Right, Mods { alt: true, ..Mods::default() }, vectorcraft_engine::ViewInfo::default()).unwrap();
    let tracking = app.session.prefs.tracking_increment;
    let check = |app: &VectorcraftApp, tracking: f64, size: f64, when: &str| {
        assert_eq!(off(&story_bytes(app, &frames, |s| s.tracking), 0..3, tracking, 0.0), [], "tracking {when}");
        assert_eq!(off(&story_bytes(app, &frames, |s| s.size), 0..3, size, 12.0), [], "size {when}");
    };
    check(&app, tracking, 24.0, "after the key");
    scrub_to(&mut app, size(28.0));
    check(&app, tracking, 24.0, "after the update");
    release_scrub(&mut app, size(12.0), size(28.0));
    check(&app, tracking, 24.0, "after the release");
    app.run("edit.undo", json!({})).unwrap();
    check(&app, 0.0, 24.0, "after one undo");
    app.run("edit.undo", json!({})).unwrap();
    check(&app, 0.0, 12.0, "after two");
}

/// Dismissing a font hover preview keeps an open size scrub as its own undo step.
/// The scrub's later commit leaves the size and font in place.
#[test]
fn a_font_hover_preview_keeps_the_open_size_scrub() {
    use craft::behavior::Preview;

    let size = CharacterChange::Size;
    let (mut app, a, _, _) = three_frame_story(60);
    app.run("text.setRangeStyle", json!({"id": a, "font": "Inter"})).unwrap();
    edit_range(&mut app, a, 0, 3);
    let undo = undo_steps(&app);
    let before = app.session.active().unwrap().doc.clone();
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    assert!(app.session.in_interaction());
    assert_eq!(story_sizes(&app, a)[0], 24.0);
    let sized = app.session.active().unwrap().doc.clone();

    let owner = egui::Id::unique("font hover");
    font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(story_frame(&app, a).runs[0].style.font_family, "Source Serif 4");
    assert_eq!(undo_steps(&app), undo + 1);
    font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
    assert_eq!(app.session.active().unwrap().doc, sized);
    assert!(!app.session.in_interaction());

    release_scrub(&mut app, size(12.0), size(30.0));
    assert_eq!(app.session.active().unwrap().doc, sized);
    assert_eq!(undo_steps(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
}

/// A direct font pick during a size scrub keeps the size and the font as separate undo steps.
#[test]
fn a_direct_font_pick_keeps_the_open_size_scrub() {
    let size = CharacterChange::Size;
    let (mut app, a, _, _) = three_frame_story(60);
    app.run("text.setRangeStyle", json!({"id": a, "font": "Inter"})).unwrap();
    edit_range(&mut app, a, 0, 3);
    let before = app.session.active().unwrap().doc.clone();
    let undo = undo_steps(&app);
    begin_scrub(&mut app, size(12.0));
    scrub_to(&mut app, size(24.0));
    let sized = app.session.active().unwrap().doc.clone();

    font_menu::apply_font(&mut app, "Source Serif 4", Some("Regular"), Live::Released);
    assert_eq!(story_frame(&app, a).runs[0].style.font_family, "Source Serif 4");
    assert_eq!(story_sizes(&app, a)[0], 24.0);
    assert_eq!(undo_steps(&app), undo + 2);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, sized);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
}

/// A size scrub keeps the font-family wheel preview as its own undo step.
/// Each size applies to the whole selected range as it flows across the frames.
#[test]
fn a_size_scrub_keeps_the_range_after_a_font_family_wheel_run() {
    let size = CharacterChange::Size;
    let (mut app, a, b, c) = three_frames_of("One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight\nNine\nTen", 60);
    let end = "One\nTwo".len();
    edit_range(&mut app, a, 0, end);
    let undo = undo_steps(&app);
    let family = "Source Serif 4";
    let wheel = craft::behavior::GestureId::new(2);
    let original_family = font_field_style(&app).unwrap().font_family;
    assert_ne!(original_family, family);
    font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same(original_family), "Font".into(), None), None);
    font_menu::apply_family(&mut app, EditEvent::update(wheel, family.into()), Some("Regular".into()));
    assert!(app.session.in_interaction());
    assert_eq!(undo_steps(&app), undo);
    let font_preview = app.session.active().unwrap().doc.clone();

    begin_scrub(&mut app, size(12.0));
    assert_eq!(undo_steps(&app), undo + 1);
    assert_eq!(text_editing(&app), Some((NodeId(a), 0, end)));
    let sizes = |app: &VectorcraftApp| story_bytes(app, &[a, b, c], |s| s.size);
    for value in [48.0, 54.0] {
        scrub_to(&mut app, size(value));
        assert!(story_frame(&app, a).plain_text().len() < end);
        assert_eq!(off(&sizes(&app), 0..end, f64::from(value), 12.0), []);
        assert_eq!(shared(&app, |s| s.font_family.clone()).as_deref(), Some(family));
    }
    release_scrub(&mut app, size(12.0), size(54.0));
    assert_eq!(off(&sizes(&app), 0..end, 54.0, 12.0), []);
    assert_eq!(story_frame(&app, a).runs[0].style.font_family, family);
    assert_eq!(undo_steps(&app), undo + 2);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, font_preview);
}

/// A size scrub dismisses the font hover, and its preview stays open when the picker ends.
/// Cancel restores the original style, and release keeps the size as one undo step.
#[test]
fn a_size_scrub_owns_its_preview_after_a_font_hover() {
    use craft::behavior::Preview;

    for (update, cancel) in [(true, true), (true, false), (false, false)] {
        let size = CharacterChange::Size;
        let (mut app, a, _, _) = three_frame_story(60);
        app.run("text.setRangeStyle", json!({"id": a, "font": "Inter"})).unwrap();
        edit_range(&mut app, a, 0, 3);
        let before = app.session.active().unwrap().doc.clone();
        let undo = undo_steps(&app);
        let owner = egui::Id::unique("font hover");
        font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
        assert_eq!(story_frame(&app, a).runs[0].style.font_family, "Source Serif 4");

        begin_scrub(&mut app, size(12.0));
        if update {
            scrub_to(&mut app, size(24.0));
            font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
            assert!(app.session.in_interaction());
            assert_eq!(story_sizes(&app, a)[0], 24.0);
        }
        if cancel {
            cancel_scrub(&mut app);
            assert_eq!(undo_steps(&app), undo);
        } else {
            release_scrub(&mut app, size(12.0), size(30.0));
            font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
            assert_eq!(story_sizes(&app, a)[0], 30.0);
            assert_eq!(story_frame(&app, a).runs[0].style.font_family, "Inter");
            assert_eq!(undo_steps(&app), undo + 1);
            app.run("edit.undo", json!({})).unwrap();
        }
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().doc, before);
    }
}

/// The frames that Select All saved are not the frames of the story once the first of them has
/// left the thread: the edited frame's story takes the change.
#[test]
fn story_changes_follow_the_edited_frames_thread_after_the_first_saved_frame_leaves() {
    // The first frame is too short for a line, so Select All edits the second.
    let (mut app, a, b, c) = three_frame_story(1);
    select_all_from(&mut app, c);
    assert_eq!(app.session.tool_options()["story"], json!([a, b, c]));
    assert_eq!(text_editing(&app).unwrap().0, NodeId(b));
    app.run("text.thread.break", json!({"id": a, "port": "out"})).unwrap();
    assert_eq!(text_editing(&app).unwrap().0, NodeId(b));

    assert_eq!(text_story(&app), Some(vec![NodeId(b), NodeId(c)]));
    format(&mut app, json!({"size": 9}));
    assert_eq!(distinct(story_sizes(&app, a)), [12.0], "the frame that left keeps its size");
    for id in [b, c] {
        assert_eq!(distinct(story_sizes(&app, id)), [9.0], "frame {id} takes the size");
    }
}

/// A story of three empty frames, the whole of it selected by Select All with the Type tool in its first frame.
fn empty_story_selected() -> (VectorcraftApp, [u64; 3]) {
    let (mut app, a, b, c) = three_frames_of("Text", 60);
    select_all_from(&mut app, a);
    text_key(&mut app, ToolKey::Delete, Mods::default());
    end_typing(&mut app);
    app.run("select.all", json!({})).unwrap();
    let frames = [a, b, c];
    for id in frames {
        assert_eq!(story_frame(&app, id).plain_text(), "", "frame {id} is empty");
    }
    assert_eq!(text_story(&app), Some(frames.map(NodeId).to_vec()));
    assert_eq!(text_editing(&app), Some((NodeId(a), 0, 0)));
    (app, frames)
}

/// `read` of the style of every run in `frames`, those of empty frames included.
fn frame_values<T>(app: &VectorcraftApp, frames: &[u64], read: fn(&CharStyle) -> T) -> Vec<T> {
    frames.iter().flat_map(|&id| story_frame(app, id).runs).map(|run| read(&run.style)).collect()
}

/// After Select All in an empty threaded story, Kerning sets every frame in one undo step, and the same value again
/// adds none. At a caret in the same empty frame there is no pair to kern, so it sets nothing.
#[test]
fn kerning_after_select_all_sets_an_empty_story() {
    let (mut app, frames) = empty_story_selected();
    let undo = undo_steps(&app);
    set_kerning(&mut app, json!(-50));
    assert_eq!(frame_values(&app, &frames, |s| s.kerning), [Some(-50.0); 3], "every frame takes the kerning");
    assert_eq!(undo_steps(&app), undo + 1, "one undo step");
    assert_eq!(values(&mut app).kerning, Some(Kerning::Manual(-50.0)), "the field shows it");
    set_kerning(&mut app, json!(-50));
    assert_eq!(undo_steps(&app), undo + 1, "nothing changed, so there is no new step");

    app.session.set_tool_option("textSelection", &json!({"editing": frames[0], "anchor": 0, "caret": 0}));
    assert_eq!(text_story(&app), None, "a caret, not the story");
    set_kerning(&mut app, json!(30));
    assert_eq!(frame_values(&app, &frames, |s| s.kerning), [Some(-50.0); 3], "a caret in empty text has no pair");
    assert_eq!(undo_steps(&app), undo + 1);
}

/// After Select All in an empty threaded story, the fields read every frame, also while a font from the picker shows,
/// and a value they set reaches every frame. At a caret they read the edited frame. The font field always does: it
/// shows the font that typed text takes.
#[test]
fn fields_after_select_all_read_every_frame_of_an_empty_story() {
    let (mut app, frames) = empty_story_selected();
    let [a, b, _] = frames;
    let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let NodeKind::Text(text) = &mut doc.node_mut(NodeId(b)).unwrap().kind else { panic!("not text") };
    for run in &mut text.runs {
        run.style.size = 24.0;
        run.style.font_family = "Source Serif 4".into();
    }
    assert_eq!(frame_values(&app, &frames, |s| s.size), [12.0, 24.0, 12.0]);
    assert_eq!(shared_effective(&app, |s| s.size), None, "the second frame's size differs");
    let edited = story_frame(&app, a).runs[0].style.font_family.clone();
    assert_ne!(edited, "Source Serif 4", "the second frame's font differs");
    assert_eq!(values(&mut app).family, Some(edited), "the font field shows the edited frame's font");
    assert_eq!(shared(&app, |s| s.tracking), Some(0.0), "the frames share their tracking");

    let owner = egui::Id::unique("font hover");
    font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert!(font_menu::owns_preview(&app));
    assert_eq!(shared_effective(&app, |s| s.size), None, "the sizes still differ while a font previews");
    font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
    assert!(!font_menu::owns_preview(&app));

    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    assert_eq!(shared_effective(&app, |s| s.size), Some(12.0), "a caret reads its own frame");

    app.run("select.all", json!({})).unwrap();
    format(&mut app, json!({"size": 9}));
    assert_eq!(frame_values(&app, &frames, |s| s.size), [9.0; 3]);
    assert_eq!(shared_effective(&app, |s| s.size), Some(9.0));
}

/// A frame threaded in before the edited one can take a selected story's whole text: the fields still read that text,
/// and Kerning still sets it.
#[test]
fn fields_and_kerning_follow_a_selected_story_that_left_the_edited_frame() {
    let (mut app, a, ..) = three_frame_story(60);
    app.run("text.setRangeStyle", json!({"id": a, "start": 0, "end": 4, "size": 8})).unwrap();
    select_all_from(&mut app, a);
    let first = app.run("text.thread.add", json!({"from": a, "before": true, "rect": [700, 10, 400, 600]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(text_editing(&app), Some((NodeId(a), 0, 0)), "the edited frame is empty");
    assert_eq!(text_story(&app).map(|story| story.len()), Some(4), "the story stays selected");

    assert_eq!(shared_effective(&app, |s| s.size), None, "the text has two sizes");
    set_kerning(&mut app, json!(-50));
    assert_eq!(distinct(frame_values(&app, &[first], |s| s.kerning)), [Some(-50.0)], "all of the text takes the kerning");
}

/// The Character Direction and Kashidas rows work after Select All in an empty threaded story, and are disabled at a
/// caret in it.
#[test]
fn direction_and_kashidas_after_select_all_set_an_empty_story() {
    let (mut app, frames) = empty_story_selected();
    app.session.prefs.show_indic_options = true;
    let rtl = CommandRef::with_params("ui.character.set", json!({"key": "charDirection", "value": "rightToLeft"}));
    assert!(state(&app, &rtl).0, "enabled while the story is selected");
    fire(&mut app, &rtl);
    let set = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    assert_eq!(frame_values(&app, &frames, |s| s.char_direction), [set; 3]);
    let kashidas = CommandRef::with_params("ui.character.toggle", json!({"key": "kashidas"}));
    assert_eq!(state(&app, &kashidas), (true, true), "on by default, and enabled while the story is selected");
    fire(&mut app, &kashidas);
    assert_eq!(frame_values(&app, &frames, |s| s.kashidas), [false; 3]);

    app.session.set_tool_option("textSelection", &json!({"editing": frames[0], "anchor": 0, "caret": 0}));
    assert!(!state(&app, &rtl).0, "Character Direction is disabled at a caret");
    assert!(!state(&app, &kashidas).0, "Kashidas is disabled at a caret");
}

/// A frame that left the thread after Select All takes no change, and a frame added to it does.
#[test]
fn story_changes_leave_out_a_frame_that_left_and_take_in_a_frame_that_joined() {
    let (mut app, a, b, c) = three_frame_story(60);
    select_all_from(&mut app, c);
    assert_eq!(text_editing(&app).unwrap().0, NodeId(a));
    app.run("text.thread.break", json!({"id": b, "port": "out"})).unwrap();
    assert_eq!(text_story(&app), Some(vec![NodeId(a), NodeId(b)]));
    let d = app.run("text.thread.add", json!({"from": a, "rect": [600, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(text_story(&app), Some(vec![NodeId(a), NodeId(d), NodeId(b)]));

    crate::panels::paragraph::run_on_paragraphs(&mut app, "text.setFormat", json!({"spaceBefore": 4})).unwrap();
    for id in [a, d, b] {
        assert!((story_frame(&app, id).para_at(0).space_before - 4.0).abs() < 1e-9, "frame {id} takes the space");
    }
    assert!(story_frame(&app, c).para_at(0).space_before.abs() < 1e-9, "the frame that left keeps its paragraphs");
}

/// With the thread gone, the selection is in the one edited frame.
#[test]
fn story_changes_stay_in_the_edited_frame_once_its_thread_is_removed() {
    let (mut app, a, b, c) = three_frame_story(60);
    select_all_from(&mut app, c);
    assert_eq!(text_editing(&app).unwrap().0, NodeId(a));
    app.run("text.thread.remove", json!({})).unwrap();
    assert_eq!(text_story(&app), None);

    crate::panels::paragraph::run_on_paragraphs(&mut app, "text.setFormat", json!({"spaceBefore": 4})).unwrap();
    assert!((story_frame(&app, a).para_at(0).space_before - 4.0).abs() < 1e-9);
    for id in [b, c] {
        assert!(story_frame(&app, id).para_at(0).space_before.abs() < 1e-9, "frame {id} keeps its paragraphs");
    }
}

/// A selected story is one text: its locked and hidden frames take the change too.
#[test]
fn story_changes_take_in_locked_and_hidden_frames() {
    let (mut app, a, b, c) = three_frame_story(60);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    select_all_from(&mut app, a);
    assert_eq!(text_story(&app), Some(vec![NodeId(a), NodeId(b), NodeId(c)]));

    format(&mut app, json!({"size": 9}));
    for id in [a, b, c] {
        assert_eq!(story_sizes(&app, id).iter().filter(|s| (**s - 9.0).abs() > 1e-9).count(), 0, "frame {id} takes the size");
    }
}

/// [`three_frame_story`] with its second frame locked and its third hidden, a type object of its own
/// below it, and the first frame selected with the Selection tool → the app, the frames and the
/// other type object.
fn story_selected_in_its_first_frame() -> (VectorcraftApp, [u64; 3], u64) {
    let (mut app, a, b, c) = three_frame_story(60);
    let other = app.run("text.create", json!({"x": 10, "y": 250, "text": "Other", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(text_editing(&app), None);
    (app, [a, b, c], other)
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// With the Selection tool, a selected frame of a threaded story stands for the whole story: the
/// panel's changes reach its locked and hidden frames, each in one undo step, and leave other type
/// alone.
#[test]
fn selection_tool_changes_reach_every_frame_of_the_story() {
    let (mut app, frames, other) = story_selected_in_its_first_frame();
    assert_eq!(selected_stories(&app), frames.map(NodeId).to_vec());

    let steps = undo_steps(&app);
    style(&mut app, json!({"size": 9}));
    assert_eq!(undo_steps(&app), steps + 1, "one undo step");
    for id in frames {
        assert_eq!(distinct(story_sizes(&app, id)), [9.0], "frame {id} takes the size");
    }
    assert_eq!(distinct(story_sizes(&app, other)), [12.0], "other type keeps its size");
    app.run("edit.undo", json!({})).unwrap();
    for id in frames {
        assert_eq!(distinct(story_sizes(&app, id)), [12.0], "undo gives frame {id} its size back");
    }

    format(&mut app, json!({"underline": true}));
    let underline = |app: &VectorcraftApp, id: u64| distinct(story_frame(app, id).runs.iter().map(|r| r.style.underline));
    for id in frames {
        assert_eq!(underline(&app, id), [true], "frame {id} is underlined");
    }
    assert_eq!(underline(&app, other), [false]);

    // Tate-chu-yoko Settings and Warichu Settings set their values through `run_format`.
    run_format(&mut app, json!({"tcyUpDown": 2})).unwrap();
    let up_down = |app: &VectorcraftApp, id: u64| distinct(story_frame(app, id).runs.iter().map(|r| r.style.tcy_up_down));
    for id in frames {
        assert_eq!(up_down(&app, id), [2.0], "frame {id} takes Up/Down");
    }
    assert_eq!(up_down(&app, other), [0.0]);
}

/// The fields show a value only when every frame of the selected story has it: a hidden frame that
/// differs leaves them blank.
#[test]
fn selection_tool_fields_read_every_frame_of_the_story() {
    let (mut app, [a, b, c], _) = story_selected_in_its_first_frame();
    assert_eq!(shared(&app, |s| s.size), Some(12.0));
    assert_eq!(shared_anti_alias(&app), Some(TypeAntiAlias::Sharp));
    app.run("text.setStyle", json!({"ids": [c], "size": 20})).unwrap();
    app.run("text.setFormat", json!({"ids": [b], "antiAlias": TypeAntiAlias::Crisp.id()})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(shared(&app, |s| s.size), None, "the hidden frame's size differs");
    assert_eq!(shared_anti_alias(&app), None, "the locked frame's anti-aliasing differs");
}

/// Two frames of one story, or a frame in a selected group, count once; an unthreaded type
/// object is a story of its own.
#[test]
fn selected_stories_list_each_frame_once() {
    let (mut app, [a, b, c], other) = story_selected_in_its_first_frame();
    app.run("object.unlockAll", json!({})).unwrap();
    app.run("select.set", json!({"ids": [b, a]})).unwrap();
    assert_eq!(selected_stories(&app), [a, b, c].map(NodeId).to_vec(), "thread order, each once");
    app.run("select.set", json!({"ids": [other, a]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let mut listed = selected_stories(&app);
    listed.sort_by_key(|id| id.0);
    let mut expected = [a, b, c, other].map(NodeId).to_vec();
    expected.sort_by_key(|id| id.0);
    assert_eq!(listed, expected);
    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(selected_stories(&app).is_empty());
}

/// Check that the kept list of the selected stories, and the type objects it resolves to, are the
/// ones a fresh build works out.
fn assert_stories_are_fresh(app: &VectorcraftApp, what: &str) {
    let st = app.session.active().unwrap();
    let fresh = build_selected_stories(st);
    assert_eq!(selected_stories(app), fresh, "{what}");
    let texts = selected_story_texts(app);
    let expected: Vec<_> = fresh
        .iter()
        .filter_map(|id| match &st.doc.node(*id)?.kind {
            NodeKind::Text(t) => Some(t.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), expected.len(), "{what}: type objects");
    assert!(texts.iter().zip(&expected).all(|(t, e)| std::ptr::eq(*t, *e)), "{what}: the current document's type objects, in order");
}

/// The kept list of the selected stories follows every change it is worked out from: an edit, a
/// new selection (in another order, or as long with other objects, also without a new revision),
/// a selected group and a switch to another document at the same revision.
#[test]
fn kept_selected_stories_follow_the_document_and_the_selection() {
    let (mut app, [a, b, c], other) = story_selected_in_its_first_frame();
    assert_stories_are_fresh(&app, "a frame of a story");
    let builds = STORY_BUILDS.get();
    assert_eq!(selected_stories(&app), [a, b, c].map(NodeId).to_vec());
    assert_eq!(STORY_BUILDS.get(), builds, "a second read keeps the list");

    app.run("text.setStyle", json!({"size": 9})).unwrap();
    assert_stories_are_fresh(&app, "after an edit");
    app.run("select.set", json!({"ids": [other, a]})).unwrap();
    assert_stories_are_fresh(&app, "two stories");
    app.run("select.set", json!({"ids": [a, other]})).unwrap();
    assert_stories_are_fresh(&app, "the same objects in another order");
    app.run("select.set", json!({"ids": [other, b]})).unwrap();
    assert_stories_are_fresh(&app, "as many other objects");
    app.session.doc_mut().unwrap().selection.objects = vec![NodeId(other)];
    assert_stories_are_fresh(&app, "a new selection at the same revision");
    assert_eq!(selected_stories(&app), vec![NodeId(other)]);

    app.run("select.set", json!({"ids": [other, a]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    assert_stories_are_fresh(&app, "a selected group");

    let revision = app.session.active().unwrap().revision;
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let only = app.run("text.create", json!({"x": 20, "y": 50, "text": "Only", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let st = app.session.doc_mut().unwrap();
    st.selection.objects = vec![NodeId(group)];
    st.revision = revision;
    assert_stories_are_fresh(&app, "another document with the first one's selection and revision");
    assert_ne!(selected_stories(&app), [a, b, c, other].map(NodeId).to_vec());
    app.run("select.set", json!({"ids": [only]})).unwrap();
    assert_stories_are_fresh(&app, "the other document's own type");
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_stories_are_fresh(&app, "back in the first document");

    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(selected_stories(&app).is_empty());
    assert!(selected_story_texts(&app).is_empty());
}

/// The values of the Character and Paragraph panels, and of their fields, with the list of the
/// selected stories kept and with it built for every read.
fn panels_kept_and_unkept(app: &mut VectorcraftApp) -> [(String, String); 2] {
    let read = |app: &mut VectorcraftApp, unkept: bool| {
        STORIES_UNKEPT.set(unkept);
        // PLAN: assumed pub(crate) fn values(&VectorcraftApp) -> ParagraphValues in panels/paragraph.rs (type-w12)
        let panels = format!("{:?}", (values(app), crate::panels::paragraph::values(app)));
        let fields = format!(
            "{:?} {:?}",
            [
                shared_effective(app, |s| s.size),
                shared_effective(app, |s| s.h_scale),
                shared_effective(app, |s| s.v_scale),
                shared_effective(app, |s| s.baseline_shift),
                shared_leading(app),
                shared(app, |s| s.tracking),
            ],
            (
                shared(app, |s| (s.font_family.clone(), s.font_style.clone())),
                shared(app, |s| (s.all_caps, s.underline, s.strikethrough, s.position)),
                selected_fonts(app),
                any_style(app, |s| s.underline),
                selected_stories(app),
                selected_story_texts(app).len(),
                text_style(app).map(|(c, p)| (c.size, p.left_indent)),
            )
        );
        STORIES_UNKEPT.set(false);
        (panels, fields)
    };
    [read(app, true), read(app, false)]
}

/// The panels show the same thing whether the list of the selected stories is kept or worked out
/// for each field: with nothing selected, one story, several stories with mixed values and a
/// Type tool selection inside one story.
#[test]
fn panels_show_the_same_with_the_kept_selected_stories() {
    let (mut app, [a, b, c], other) = story_selected_in_its_first_frame();
    let same = |app: &mut VectorcraftApp, what: &str| {
        let [unkept, kept] = panels_kept_and_unkept(app);
        assert_eq!(unkept.1, kept.1, "{what}: field values");
        assert_eq!(unkept.0, kept.0, "{what}: what the panels show");
        unkept.1
    };
    app.run("select.set", json!({"ids": []})).unwrap();
    same(&mut app, "nothing selected");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let one = same(&mut app, "one story");
    app.run("text.setStyle", json!({"ids": [c], "size": 20, "tracking": 50})).unwrap();
    app.run("text.setFormat", json!({"ids": [b], "underline": true, "hScale": 120})).unwrap();
    app.run("select.set", json!({"ids": [other, a]})).unwrap();
    let mixed = same(&mut app, "several stories with mixed values");
    assert_ne!(one, mixed);
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 4, "caret": 15}));
    assert_eq!(text_editing(&app), Some((NodeId(a), 4, 15)));
    same(&mut app, "a Type tool selection inside one story");
}

/// One frame of the Character and Paragraph panels works out the selected stories once, though
/// many of their fields read them; a change to the document works them out again.
#[test]
fn panels_work_out_the_selected_stories_once_per_frame() {
    let (mut app, [a, ..], other) = story_selected_in_its_first_frame();
    app.run("select.set", json!({"ids": [other, a]})).unwrap();
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp| {
        let builds = STORY_BUILDS.get();
        super::super::tests_appearance::frame_events(&ctx, app, vec![], |app, ui| {
            show(app, ui);
            crate::panels::paragraph::show(app, ui);
        });
        STORY_BUILDS.get() - builds
    };
    frame(&mut app);
    app.run("text.setStyle", json!({"size": 9})).unwrap();
    assert_eq!(frame(&mut app), 1, "one build after an edit");
    assert_eq!(frame(&mut app), 0, "nothing changed");
    STORIES_UNKEPT.set(true);
    let reads = frame(&mut app);
    STORIES_UNKEPT.set(false);
    assert!(reads > 1, "the fields read the list {reads} times");
}

/// A drawing of controls over the app.
type Draw = fn(&mut VectorcraftApp, &mut egui::Ui);

/// The Control bar's and the Contextual Task Bar's type controls, each drawn alone.
const BARS: [(&str, Draw); 2] = [
    ("Control bar", |app, ui| {
        control_bar(app, ui);
    }),
    ("Contextual Task Bar", task_bar),
];

const STYLE_PANELS: [(&str, Draw); 2] = [("Character", show), ("Properties", |app, ui| controls(app, ui, CharacterRows::PROPERTIES))];

fn style_chooser_text(family: &str, style: &str, preview: bool) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("prefs.set", json!({"key": "fontPreview", "value": preview})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 90, "text": "Ab", "font": family, "style": style})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

fn style_chooser_state(panel: &crate::tests::panel_harness::Panel, id: u64) -> (Vec<String>, usize) {
    let app = panel.app();
    let styles = distinct(block_text(&app, NodeId(id)).runs.iter().map(|run| run.style.font_style.clone()));
    (styles, app.session.doc().unwrap().history.undo.len())
}

#[test]
fn style_navigation_waits_for_acceptance_with_or_without_hover_preview() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let family = "Source Sans 3";
    let styles = vectorcraft_text::FontDb::global().styles(family);
    assert!(styles.len() >= 2, "{styles:?}");
    for (name, draw) in STYLE_PANELS {
        for preview in [false, true] {
            let (app, id) = style_chooser_text(family, &styles[0], preview);
            let mut panel = Panel::new(app, draw);
            let before = style_chooser_state(&panel, id);
            panel.click_role(tl!("Style"), Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            assert_eq!(style_chooser_state(&panel, id), before, "{name}, preview {preview}: navigation is not an edit");
            panel.key(Key::Enter, Modifiers::NONE);
            assert_eq!(style_chooser_state(&panel, id), (vec![styles[1].clone()], before.1 + 1), "{name}, preview {preview}");
        }
    }
}

#[test]
fn the_checked_style_previews_only_the_change_its_picker_can_commit() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let family = "Source Sans 3";
    let styles = vectorcraft_text::FontDb::global().styles(family);
    assert!(styles.len() >= 2, "{styles:?}");
    let surfaces = [
        (true, STYLE_PANELS[0]),
        (true, STYLE_PANELS[1]),
        (false, ("Control and Contextual Task bar fields", crate::font_menu::font_fields as Draw)),
    ];
    for (commits_checked_style, (name, draw)) in surfaces {
        let (mut app, id) = style_chooser_text(family, &styles[0], true);
        app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "font": family, "style": styles[1]})).unwrap();
        let mut panel = Panel::new(app, draw);
        let before = style_chooser_state(&panel, id);
        assert_eq!(before.0, styles[..2], "{name}: both original styles are present");
        let checked = if commits_checked_style { (vec![styles[0].clone()], before.1) } else { before.clone() };
        panel.click_role(tl!("Style"), Role::COMBO_BOX);
        panel.hover(&styles[0]);
        panel.frame();
        assert_eq!(style_chooser_state(&panel, id), checked, "{name}: preview the checked style only if it can be applied");
        panel.hover(&styles[1]);
        panel.frame();
        assert_eq!(style_chooser_state(&panel, id), (vec![styles[1].clone()], before.1), "{name}: the other style still previews");
        panel.hover(&styles[0]);
        panel.frame();
        assert_eq!(style_chooser_state(&panel, id), checked, "{name}: returning to the checked style replaces the other preview");
        panel.click_role(&styles[0], Role::LIST_BOX_OPTION);
        let after = (checked.0, before.1 + usize::from(commits_checked_style));
        assert_eq!(style_chooser_state(&panel, id), after, "{name}: picking the checked style agrees with its preview");
    }
}

/// Types `3+` into the bar's Font Size field without committing it.
fn unfinished_size(p: &mut crate::tests::panel_harness::Panel) {
    p.focus(tl!("Font Size"));
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("3+");
}

/// Draws a frame, then types `1` and Enter into the Font Size field.
fn finish_size(p: &mut crate::tests::panel_harness::Panel) {
    p.frame();
    p.type_text("1");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
}

/// The bars' Font Size field shows a size with the type unit's decimals, three in points and four in millimeters, and
/// takes a typed change that small.
#[test]
fn the_bars_font_size_shows_the_type_units_decimals() {
    use crate::tests::panel_harness::Panel;
    for (bar, draw) in BARS {
        let (mut app, a, _) = two_texts();
        app.run("text.setStyle", json!({"ids": [a], "size": 10.125})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, draw);
        let size = |p: &Panel| p.value(tl!("Font Size"));
        let type_size = |p: &mut Panel, text: &str| {
            p.focus(tl!("Font Size"));
            p.key(egui::Key::A, egui::Modifiers::COMMAND);
            p.type_text(text);
            p.key(egui::Key::Enter, egui::Modifiers::NONE);
        };
        assert_eq!(size(&p), Some("10.125 pt".to_owned()), "{bar}: points show three decimals");
        type_size(&mut p, "10.126");
        assert_eq!(run_sizes(&p.app(), a), [("Ab".to_string(), 10.126)], "{bar}: a typed size of three decimals");

        p.app().run("text.setStyle", json!({"ids": [a], "size": 100})).unwrap();
        p.app().run("prefs.set", json!({"key": "unitsType", "value": "millimeters"})).unwrap();
        p.frame();
        assert_eq!(size(&p), Some("35.2778 mm".to_owned()), "{bar}: millimeters show four decimals");
        type_size(&mut p, "35.2788");
        let typed = run_sizes(&p.app(), a)[0].1;
        assert!((typed - 35.2788 * 72.0 / 25.4).abs() < 1e-6, "{bar}: a 0.001 mm change sets the size: {typed}");
    }
}

/// A preset picked from the bars' Font Size list sets that size, in points and in another type unit.
#[test]
fn a_bars_font_size_preset_sets_its_size_in_any_type_unit() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    for (unit, label) in [("points", "72"), ("millimeters", "25.4")] {
        for (bar, draw) in BARS {
            let (mut app, a, _) = two_texts();
            app.run("prefs.set", json!({"key": "unitsType", "value": unit})).unwrap();
            app.run("select.set", json!({"ids": [a]})).unwrap();
            let mut p = Panel::new(app, draw);
            p.focus(tl!("Font Size"));
            p.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
            p.frame();
            p.click_role(label, Role::LIST_BOX_OPTION);
            assert_eq!(run_sizes(&p.app(), a), [("Ab".to_string(), 72.0)], "{bar}: {unit}");
        }
    }
}

#[test]
fn a_bars_font_size_previews_the_selected_text_before_the_pick() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (_, draw) = BARS[0];
    let (mut app, selected, other) = two_texts();
    app.run("prefs.set", json!({"key": "unitsType", "value": "millimeters"})).unwrap();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    let mut panel = Panel::new(app, draw);
    let depth = |panel: &Panel| panel.app().session.doc().unwrap().history.undo.len();
    let undo_before = depth(&panel);
    let open = |panel: &mut Panel| {
        panel.focus(tl!("Font Size"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.frame();
    };
    open(&mut panel);
    panel.hover("25.4");
    assert_eq!(run_sizes(&panel.app(), selected), [("Ab".to_string(), 72.0)], "the hovered preset changes the selected text's preview");
    assert_eq!(run_sizes(&panel.app(), other), [("Cd".to_string(), 12.0)], "the other text keeps its size");
    assert_eq!(depth(&panel), undo_before, "hover adds no undo step");
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(run_sizes(&panel.app(), selected), [("Ab".to_string(), 12.0)], "Escape restores the committed size");
    open(&mut panel);
    panel.hover("25.4");
    panel.click_role("25.4", Role::LIST_BOX_OPTION);
    assert_eq!(run_sizes(&panel.app(), selected), [("Ab".to_string(), 72.0)], "the picked size remains after closing the popup");
    assert_eq!(depth(&panel), undo_before + 1, "the pick adds one undo step");
}

/// Each run of the text `id` with its size.
fn run_sizes(app: &VectorcraftApp, id: u64) -> Vec<(String, f64)> {
    block_text(app, NodeId(id)).runs.iter().map(|r| (r.text.clone(), r.style.size)).collect()
}

/// A document with two text objects at 12 pt: `Ab` and `Cd`.
fn two_texts() -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.create", json!({"x": 20, "y": 140, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    (app, a, b)
}

/// The bars' Font Size field keeps a value typed and not yet committed while the text it was typed
/// for stays selected, and drops it when other text with the same size is selected.
#[test]
fn an_unfinished_font_size_does_not_reach_other_selected_text() {
    use crate::tests::panel_harness::Panel;
    for (bar, draw) in BARS {
        let (mut app, a, b) = two_texts();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let mut p = Panel::new(app, draw);
        unfinished_size(&mut p);
        finish_size(&mut p);
        assert_eq!(run_sizes(&p.app(), a), [("Ab".to_string(), 4.0)], "{bar}: an unchanged selection keeps 3+");
        p.app().run("text.setStyle", json!({"ids": [a], "size": 12})).unwrap();

        unfinished_size(&mut p);
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        finish_size(&mut p);
        let app = p.app();
        assert_eq!(
            (run_sizes(&app, a), run_sizes(&app, b)),
            (vec![("Ab".to_string(), 12.0)], vec![("Cd".to_string(), 1.0)]),
            "{bar}: b takes 1 pt, not 3+1"
        );
    }
}

/// While the Type tool edits text, the field's value belongs to the selected characters: another
/// range in the same text drops it. At a caret it belongs to the whole text, so moving the caret
/// keeps it.
#[test]
fn an_unfinished_font_size_does_not_reach_another_text_range() {
    use crate::tests::panel_harness::Panel;
    for (bar, draw) in BARS {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Abcd", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        let mut p = Panel::new(app, draw);
        unfinished_size(&mut p);
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 3, "caret": 3}));
        finish_size(&mut p);
        assert_eq!(run_sizes(&p.app(), id), [("Abcd".to_string(), 4.0)], "{bar}: a caret moved in the same text keeps 3+");
        p.app().run("text.setStyle", json!({"ids": [id], "size": 12})).unwrap();

        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 2}));
        p.frame();
        unfinished_size(&mut p);
        p.app().run("select.all", json!({})).unwrap();
        finish_size(&mut p);
        assert_eq!(run_sizes(&p.app(), id), [("Abcd".to_string(), 4.0)], "{bar}: Select All after a caret keeps 3+");
        p.app().run("text.setStyle", json!({"ids": [id], "size": 12})).unwrap();

        // Select All over text whose characters are all selected selects the same characters.
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 4}));
        p.frame();
        unfinished_size(&mut p);
        p.app().run("select.all", json!({})).unwrap();
        finish_size(&mut p);
        assert_eq!(run_sizes(&p.app(), id), [("Abcd".to_string(), 4.0)], "{bar}: Select All over the same characters keeps 3+");
        p.app().run("text.setStyle", json!({"ids": [id], "size": 12})).unwrap();

        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 2}));
        p.frame();
        unfinished_size(&mut p);
        p.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
        finish_size(&mut p);
        let want = vec![("Ab".to_string(), 12.0), ("cd".to_string(), 1.0)];
        assert_eq!(run_sizes(&p.app(), id), want, "{bar}: the second range takes 1 pt, not 3+1");
    }
}

/// Another document whose text has the same id and size drops the value.
#[test]
fn an_unfinished_font_size_does_not_reach_another_document() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_texts();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let other = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(other, a, "both documents' texts have the same id");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, task_bar);
    unfinished_size(&mut p);
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    finish_size(&mut p);
    let second = run_sizes(&p.app(), a);
    p.app().run("document.activate", json!({"index": 0})).unwrap();
    let first = run_sizes(&p.app(), a);
    assert_eq!((first, second), (vec![("Ab".to_string(), 12.0)], vec![("Ab".to_string(), 1.0)]), "the other document takes 1 pt");
}

/// File › Revert drops the value, though the restored text has the same id and size.
#[test]
fn an_unfinished_font_size_is_dropped_by_file_revert() {
    use crate::tests::panel_harness::Panel;
    let (mut app, a, _) = two_texts();
    let dir = vectorcraft_testkit::TempDir::new("font-size-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Type.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the text as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, task_bar);
    unfinished_size(&mut p);
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [a]})).unwrap();
    finish_size(&mut p);
    assert_eq!(run_sizes(&p.app(), a), [("Ab".to_string(), 1.0)], "Revert drops the unfinished value");
}

/// Undo drops the value, though the text it takes away and the text made and selected after it
/// have the same id and size.
#[test]
fn an_unfinished_font_size_is_dropped_by_undo() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let a = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut p = Panel::new(app, task_bar);
    unfinished_size(&mut p);
    p.app().run("edit.undo", json!({})).unwrap();
    let b = p.app().run("text.create", json!({"x": 20, "y": 40, "text": "Cd", "size": 12})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(b, a, "the new text has the undone text's id");
    p.app().run("select.set", json!({"ids": [b]})).unwrap();
    finish_size(&mut p);
    assert_eq!(run_sizes(&p.app(), b), [("Cd".to_string(), 1.0)], "Undo drops the unfinished value");
}

/// A Type tool range that reaches into the typing in progress is another range than the text it
/// starts in, with Real-time Drawing off too.
#[test]
fn an_unfinished_font_size_does_not_reach_a_range_with_new_typing() {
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
    let ctx = app.ui_ctx.clone().unwrap();
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("Cd".into())]);
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    assert_eq!(run_sizes(&app, id), [("AbCd".to_string(), 12.0)]);
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    let mut p = Panel::new(app, task_bar);
    unfinished_size(&mut p);
    p.app().session.set_tool_option("select", &json!({"start": 0, "end": 4}));
    finish_size(&mut p);
    assert_eq!(run_sizes(&p.app(), id), [("AbCd".to_string(), 1.0)], "the longer range takes 1 pt, not 3+1");
}

/// Deleting a paragraph break pulls text from the next frame as it is typed, with Real-time
/// Drawing off too. A different range drops the unfinished size.
#[test]
fn an_unfinished_font_size_does_not_reach_a_range_in_threaded_text_with_new_typing() {
    use crate::tests::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": false})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "a\nb", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(story_frame(&app, a).plain_text(), "a\n");
    assert_eq!(story_frame(&app, b).plain_text(), "b");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
    let mut app = crate::testing::windowed(app);
    let ctx = app.ui_ctx.clone().unwrap();
    // The first frame builds the keymap.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    let backspace = |pressed| egui::Event::Key {
        key: egui::Key::Backspace,
        physical_key: Some(egui::Key::Backspace),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![backspace(true), backspace(false)]);
    assert_eq!(app.session.tool_options()["typing"], json!(true));
    assert_eq!(story_frame(&app, a).plain_text(), "ab", "the deletion pulls the following text in");
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    let mut p = Panel::new(app, task_bar);
    unfinished_size(&mut p);
    p.app().session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    finish_size(&mut p);
    assert_eq!(run_sizes(&p.app(), a), [("ab".to_string(), 1.0)], "the longer range takes 1 pt, not 3+1");
    assert_eq!(story_frame(&p.app(), b).plain_text(), "", "the following text flows into the first frame");
}

#[test]
fn an_unfinished_font_size_stays_when_typing_is_kept() {
    use crate::tests::panel_harness::Panel;
    for real_time_drawing in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time_drawing})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 40, "text": "Ab", "size": 12})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.select_tool("type");
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
        let mut app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        // The keymap builds in the first pass.
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("Cd".into())]);
        assert_eq!(app.session.tool_options()["typing"], json!(true), "realTimeDrawing={real_time_drawing}");
        assert_eq!(run_sizes(&app, id), [("AbCd".to_string(), 12.0)], "typing before keeping, realTimeDrawing={real_time_drawing}");
        app.run("select.all", json!({})).unwrap();
        let mut p = Panel::new(app, task_bar);
        unfinished_size(&mut p);
        p.app().keep_typing().unwrap();
        assert_ne!(p.app().session.tool_options()["typing"], json!(true), "realTimeDrawing={real_time_drawing}");
        finish_size(&mut p);
        assert_eq!(run_sizes(&p.app(), id), [("AbCd".to_string(), 4.0)], "the kept typing keeps 3+, realTimeDrawing={real_time_drawing}");
    }
}

#[test]
fn successive_range_style_previews_style_the_same_characters_after_reflow() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc\nDddd\nEeee", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let frame = NodeId(b);
    let baseline = app.session.doc().unwrap().doc.clone();
    let at = story_frame(&app, a).plain_text().len() + 1;
    let mut after_cut = baseline.story_text(frame);
    after_cut.remove(at);
    let expected = {
        let NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(frame).unwrap().kind else { panic!("text frame") };
        text.plain_text()[1..2].to_owned()
    };
    app.session.select_tool("type", app.view_info()).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": 2}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    for leading in [120, 150] {
        let (id, start, end) = text_editing_for_preview(&app).unwrap();
        let batch = json!({"commands": [
            {"command": "text.setRangeStyle", "params": {"id": id.0, "start": start, "end": end, "underline": true}},
            {"command": "text.setFormat", "params": {"ids": [a, b], "autoLeading": leading}},
        ]});
        preview.run(&mut app, true, "Format", "command.batch", &batch).unwrap().unwrap();
        let (shown_frame, shown_start, _) = text_editing_shown(&app).unwrap();
        assert_eq!(shown_frame, frame);
        assert!(shown_start > 1);
        let NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(frame).unwrap().kind else { panic!("text frame") };
        let styled: String = text.runs.iter().filter(|run| run.style.underline).map(|run| run.text.as_str()).collect();
        assert_eq!(styled, expected);
    }
    assert!(copy_or_cut_text(&mut app, true).unwrap());
    assert_eq!(app.session.clipboard.text().as_deref(), Some(expected.as_str()));
    let clip = app.session.clipboard.type_range.as_ref().unwrap();
    assert!(clip.runs.iter().all(|run| !run.style.underline));
    assert_eq!(app.session.doc().unwrap().doc.story_text(frame), after_cut);
}

/// A panel's live run that takes a dialog's live preview over (a Color drag, or a Character field's gesture) fills the
/// characters the Type tool's range selects without that preview, and leaves the range on them.
#[test]
fn a_panel_taking_over_a_dialog_preview_fills_the_base_selection() {
    for (marked, field) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc\nDddd\nEeee", "size": 12, "area": {"width": 150, "height": 20}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20})).unwrap();
        let baseline = story_frame(&app, b).plain_text();
        app.session.select_tool("type", app.view_info()).unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": 2}));
        let mut preview = crate::dialogs::preview::LivePreview::default();
        preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap().unwrap();
        if marked {
            preview.keep_outside_edits(&mut app);
        }
        assert!(text_editing_shown(&app).unwrap().1 > 1);

        let label = if field {
            begin_gesture_preview(&mut app).unwrap();
            GESTURE_LABEL
        } else {
            "Color"
        };
        for phase in [Live::Dragging, Live::Released] {
            crate::panels::try_live_run(&mut app, label, "paint.setFill", json!({"color": "#ff0000"}), phase).unwrap();
            let text = story_frame(&app, b);
            assert_eq!(text.plain_text(), baseline);
            let red = |run: &vectorcraft_doc::TextRun| run.style.fill.color().is_some_and(|color| color.to_hex() == "#ff0000");
            assert_eq!(text.runs.iter().filter(|run| red(run)).map(|run| run.text.len()).sum::<usize>(), 1);
            assert!(vectorcraft_text::edit::slice_runs(&text.runs, 1, 2).iter().all(red));
            assert_eq!(text_editing_shown(&app), Some((NodeId(b), 1, 2)));
        }
        assert!(!app.session.in_interaction());
    }
}

/// Underline during a dialog's live preview that moved the selected characters underlines those characters: in the text
/// without the preview when the dialog keeps outside edits as steps of their own, else in the text on show.
#[test]
fn underline_targets_the_same_characters_after_a_dialog_preview_reflows_text() {
    for marked in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc\nDddd\nEeee", "size": 12, "area": {"width": 150, "height": 20}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
        app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20})).unwrap();
        let baseline = story_frame(&app, b).plain_text();
        app.session.select_tool("type", app.view_info()).unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": 2}));
        let target = format_target_kept(&mut app).unwrap();

        let mut preview = crate::dialogs::preview::LivePreview::default();
        preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap().unwrap();
        if marked {
            preview.keep_outside_edits(&mut app);
        }
        let (frame, start, end) = text_editing_shown(&app).unwrap();
        assert_eq!(frame, NodeId(b));
        assert!(start > 1);
        let shown = story_frame(&app, b).plain_text();
        assert_eq!(&shown[start..end], &baseline[1..2]);
        assert_eq!(text_editing(&app), Some((frame, start, end)));
        if marked {
            check_format_target(&app, &target).unwrap();
        }

        assert_eq!(toggle_underline(&mut app), Ok(json!(true)));
        let text = story_frame(&app, b);
        let (expected, start, end) = if marked { (&baseline, 1, 2) } else { (&shown, start, end) };
        assert_eq!(&text.plain_text(), expected);
        let underlined_bytes: usize = text.runs.iter().filter(|run| run.style.underline).map(|run| run.text.len()).sum();
        assert_eq!(underlined_bytes, end - start);
        let selected = vectorcraft_text::edit::slice_runs(&text.runs, start, end);
        assert!(!selected.is_empty(), "the selected character is still in the frame");
        assert!(selected.iter().all(|run| run.style.underline));
    }
}

#[test]
fn underline_refuses_a_selection_split_by_a_dialog_preview_that_keeps_outside_edits() {
    let (mut app, a, b, mut preview) = split_dialog_preview();
    preview.keep_outside_edits(&mut app);
    let shown = app.session.doc().unwrap().doc.clone();
    let message = vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME;
    let (frame, start, end) = app.session.preview_text_offsets().unwrap();
    let target = FormatTarget::Range(frame, start, end);

    assert_eq!(check_format_target(&app, &target), Err(message.to_owned()));
    assert_eq!(toggle_underline(&mut app), Err(message.to_owned()));
    assert_eq!(app.ui.status, message);
    assert_eq!(app.session.doc().unwrap().doc, shown);

    preview.cancel(&mut app);
    assert!(!app.session.in_interaction());
    for id in [a, b] {
        assert!(story_frame(&app, id).runs.iter().all(|run| !run.style.underline));
    }
}

#[test]
fn underline_formats_the_visible_range_when_the_dialog_preview_keeps_the_edit_inside_it() {
    let (mut app, a, b, _preview) = split_dialog_preview();
    let (frame, start, end) = text_editing_shown(&app).unwrap();
    assert_eq!(frame, NodeId(a));
    assert_eq!(toggle_underline(&mut app), Ok(json!(true)));
    let text = story_frame(&app, a);
    let underlined_bytes: usize = text.runs.iter().filter(|run| run.style.underline).map(|run| run.text.len()).sum();
    assert_eq!(underlined_bytes, end - start);
    let selected = vectorcraft_text::edit::slice_runs(&text.runs, start, end);
    assert!(!selected.is_empty(), "the selected characters are still in the frame");
    assert!(selected.iter().all(|run| run.style.underline));
    let other = &story_frame(&app, b).runs;
    assert!(!other.is_empty(), "the other frame still has text");
    assert!(other.iter().all(|run| !run.style.underline));
}

#[test]
fn anti_alias_changes_the_edited_frame_when_a_dialog_preview_splits_the_selection() {
    let (mut app, a, b, mut preview) = split_dialog_preview();
    preview.keep_outside_edits(&mut app);

    set_anti_alias(&mut app, TypeAntiAlias::Sharp);
    assert_eq!(story_frame(&app, a).anti_alias, TypeAntiAlias::Sharp);
    assert_eq!(story_frame(&app, b).anti_alias, TypeAntiAlias::Crisp);
    preview.cancel(&mut app);
    assert!(!app.session.in_interaction());
    assert_eq!(story_frame(&app, a).anti_alias, TypeAntiAlias::Sharp);
    assert_eq!(story_frame(&app, b).anti_alias, TypeAntiAlias::Crisp);
}

fn split_dialog_preview() -> (VectorcraftApp, u64, u64, crate::dialogs::preview::LivePreview) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20, "antiAlias": "crisp"})).unwrap();
    let end = story_frame(&app, a).plain_text().find('B').unwrap() + 2;
    app.session.select_tool("type", app.view_info()).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 2, "caret": end}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap().unwrap();
    let shown = story_frame(&app, a).plain_text().len();
    assert!(2 < shown && shown < end, "the preview splits the selection between the frames");
    (app, a, b, preview)
}

#[test]
fn refused_text_keys_and_pastes_show_the_status() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.session.select_tool("type", app.view_info()).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 2, "caret": 2}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap().unwrap();
    preview.keep_outside_edits(&mut app);
    app.session.set_tool_option("select", &json!({"start": 2, "end": 8}));
    let shown = app.session.doc().unwrap().doc.clone();

    assert_eq!(text_editing_for_preview(&app), None, "the baseline range spans two frames");
    font_menu::apply_font(&mut app, "Source Serif 4", None, Live::Released);
    assert_eq!(app.ui.status, vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
    app.text_preview = true;
    assert!(run_format(&mut app, json!({"underline": true})).is_err());
    app.text_preview = false;
    app.status("");
    assert_eq!(toggle_underline(&mut app), Err(vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME.to_owned()));
    assert_eq!(app.ui.status, vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
    assert_eq!(app.session.doc().unwrap().doc, shown, "the refused edit leaves the preview on show");

    let view = app.view_info();
    let status = app.session.tool_key(ToolKey::Delete, Mods::default(), view).unwrap_err().to_string();

    app.status("");
    text_key(&mut app, ToolKey::Delete, Mods::default());
    assert_eq!(app.ui.status, status);
    app.status("");
    assert_eq!(text_key_result(&mut app, ToolKey::Delete, Mods::default()), Err(status.clone()));
    assert_eq!(app.ui.status, status);

    app.status("");
    assert_eq!(text_paste(&mut app, Some("X".into()), true), Err(status.clone()));
    assert_eq!(app.ui.status, status);

    app.session.clipboard = Clipboard::of_type(app.session.doc().unwrap(), NodeId(a), Some(0..1)).unwrap();
    let clipboard = app.session.clipboard.clone();
    for id in ["edit.paste", "edit.clear", "edit.cut"] {
        app.status("");
        assert_eq!(intercept_text_command(&mut app, id), Some(Err(status.clone())), "{id}");
        assert_eq!(app.ui.status, status);
    }
    assert_eq!(app.session.clipboard, clipboard);
    assert_eq!(app.session.doc().unwrap().doc, shown);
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
