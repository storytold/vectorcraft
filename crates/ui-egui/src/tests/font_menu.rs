//! The font picker's glue: previews, picks, recents and the saved preferences.

use craft::behavior::{CancelReason, EditEvent, GestureId, Mixed, Preview};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_text::FontDb;

use crate::VectorcraftApp;
use crate::font_menu::{
    PickerHold, apply_family, apply_font, apply_preview, end_previews, family_picker, family_sets, hold, picker_settings, sample_text, selected_text,
};
use crate::panels::Live;

include!("../tests/support/tests/font_menu.rs");

/// The owner every test preview is made by.
fn owner() -> egui::Id {
    egui::Id::unique("font-test")
}

/// A pick of `after` over `before`, as the picker raises it.
fn set(before: &str, after: &str) -> EditEvent<String> {
    EditEvent::set(Mixed::Same(before.to_string()), after.to_string(), "Font Family".into(), None)
}

/// Recently used means applied, including an edited character range, never just hovered.
#[test]
fn recent_fonts_follow_committed_choices_and_the_count_preference() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Recent fonts", "font": "Inter"})).unwrap()["id"].clone();
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    assert!(app.recent_fonts().is_empty());
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert!(app.recent_fonts().is_empty());
    apply_font(&mut app, "Inter", Some("Medium"), Live::Released);
    assert_eq!(first_style(&app, id.as_u64().unwrap()).font_style, "Medium");
    assert!(app.recent_fonts().is_empty(), "the text is in that family already");
    apply_family(&mut app, set("Inter", "Source Serif 4"), None);
    assert_eq!(app.recent_fonts(), ["Source Serif 4"], "a pick in a font field");
    app.run("text.setStyle", json!({"font": "Inter"})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 6, "font": "Source Serif 4"})).unwrap();
    assert_eq!(app.recent_fonts(), ["Source Serif 4", "Inter"]);
    assert_eq!(picker_settings(&app).recent, ["Source Serif 4", "Inter"]);
    // A failed command must leave history alone.
    assert!(app.run("text.setRangeStyle", json!({"id": 999999, "font": "Missing"})).is_err());
    assert_eq!(app.recent_fonts(), ["Source Serif 4", "Inter"]);
    app.run("prefs.set", json!({"values": {"recentFontsCount": 1}})).unwrap();
    assert_eq!(picker_settings(&app).recent, ["Source Serif 4"]);
    let restored: crate::state::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(restored.recent_fonts, ["Source Serif 4", "Inter"]);
}

#[test]
fn the_font_sample_text_choice_is_shared_and_saved() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let before = picker_settings(&app);
    assert!(before.sample_text.is_none());
    let mut after = before.clone();
    after.sample_text = Some("alphabet".to_owned());
    crate::font_menu::store_picker_settings(&mut app, &before, after);
    assert_eq!(picker_settings(&app).sample_text.as_deref(), Some("alphabet"));
    let restored: crate::state::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
    assert_eq!(restored.font_sample_text.as_deref(), Some("alphabet"));
}

/// Text the face cannot draw is shown as the generic sample, not as glyphs from another font.
#[test]
fn samples_show_the_text_in_the_family_or_a_generic_sample() {
    use craft::behavior::keyed;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::list::{List, ListRow, ThumbAspect, ThumbSize};
    use craft::ui::testing::Fixture;

    let mut fixture = Fixture::new(|ui| {
        let requests = [(0, Some("雅楽")), (1, None)];
        let source = keyed(&requests, |(index, _)| *index);
        List::<usize>::new("Example Font List").show_items(ui, &source, &mut |index, row| {
            let text = requests.get(*index).and_then(|(_, text)| *text);
            let text = crate::font_menu::covered_sample(row, "Source Serif 4", "Regular", text);
            ListRow::new(format!("Row {index}")).thumb_aspect(ThumbSize::Medium, ThumbAspect::new(8, 1), move |cx, rect| {
                crate::font_menu::paint_family_sample(cx, rect, "Source Serif 4", "Regular", text, false);
            })
        });
    });
    let info = craft::host::AppInfo { id: "font-sample-test", name: "Font Sample Test", version: "1" };
    fixture.host(std::sync::Arc::new(craft::host::Host::builder(info).jobs(std::sync::Arc::new(craft::host::InlineJobs)).build()));
    fixture.settle();
    let texts = fixture.texts();
    assert!(!texts.iter().any(|t| t.text == "雅楽"), "no glyphs from another font: {texts:?}");
    assert_eq!(texts.iter().filter(|t| t.text == "Sample").count(), 2, "both runs are the generic sample: {texts:?}");
}

/// A variable face whose axis tag starts with a space (` wgh`, against the OpenType tag rules) draws its sample at its
/// own coordinates on that axis: the font lists draw each family's sample as they open, and such a tag closed the app
/// (#12440). The Bold instance's sample is wider than the Regular one's, since the face widens `l` towards its heaviest
/// weight.
#[test]
fn a_sample_draws_in_a_face_whose_axis_tag_starts_with_a_space() {
    use craft::ui::primitives::ContentPainterCx;
    use craft::ui::runtime::env::Env;
    use craft::ui::style::SurfaceKind;
    use craft::ui::testing::Fixture;
    use vectorcraft_text::test_fonts::{SPACE_AXIS_TAG_FAMILY, space_axis_tag_font};

    if !crate::testing::in_own_process("tests::font_menu::a_sample_draws_in_a_face_whose_axis_tag_starts_with_a_space") {
        return;
    }
    let db = FontDb::global();
    db.add_font(space_axis_tag_font().expect("the test font builds"));
    let bold = db.face(SPACE_AXIS_TAG_FAMILY, "Bold").expect("the Bold instance is listed");
    assert_eq!(bold.variations(), [(*b" wgh", 700.0)], "the sample's face is set on the axis with the odd tag");
    assert!(db.face(SPACE_AXIS_TAG_FAMILY, "Regular").expect("the Regular face").variations().is_empty(), "Regular is the default");
    let rows = [
        egui::Rect::from_min_size(egui::pos2(10.0, 60.0), egui::vec2(300.0, 24.0)),
        egui::Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(300.0, 24.0)),
    ];
    let mut fixture = Fixture::new(move |ui| {
        let env = Env::of(ui);
        let cx = ContentPainterCx::new(ui.painter().clone(), &env, SurfaceKind::Panel.ink());
        crate::font_menu::paint_family_sample(&cx, rows[0], SPACE_AXIS_TAG_FAMILY, "Regular", None, false);
        crate::font_menu::paint_family_sample(&cx, rows[1], SPACE_AXIS_TAG_FAMILY, "Bold", None, false);
    });
    fixture.settle();
    let samples: Vec<(f32, egui::Rect)> = fixture
        .frame_clipped_shapes()
        .into_iter()
        .filter_map(|(_, shape)| match shape {
            egui::Shape::Text(text) if text.galley.text() == "Sample" => Some((text.pos.y, text.galley.mesh_bounds)),
            _ => None,
        })
        .collect();
    let [(regular_y, regular), (bold_y, bold)] = samples[..] else { panic!("both rows draw the sample: {samples:?}") };
    assert!(regular_y < bold_y, "the Regular sample is in the first row: {samples:?}");
    assert!(regular.is_positive() && bold.is_positive(), "the samples are drawn with glyphs: {samples:?}");
    assert!(bold.width() > regular.width(), "the Bold sample is drawn at 700 on ` wgh`: {samples:?}");
}

/// A face whose line box sits far from its glyphs (an ascent of 0.8 em over a descent of 3.2 em, so the baseline is near
/// the top of a line box four times its glyphs' height) draws its sample with the glyphs in the middle of its row, on
/// the interface's background and on white paper, and clips the sample to the row.
#[test]
fn a_sample_is_centered_in_its_row_whatever_its_faces_metrics() {
    use craft::ui::primitives::ContentPainterCx;
    use craft::ui::runtime::env::Env;
    use craft::ui::style::SurfaceKind;
    use craft::ui::testing::Fixture;
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    const FAMILY: &str = "Deepdescent Sample";
    if !crate::testing::in_own_process("tests::font_menu::a_sample_is_centered_in_its_row_whatever_its_faces_metrics") {
        return;
    }
    // Each letter of the generic sample is a box from the baseline to 0.7 em.
    let glyphs: Vec<FileGlyph> = "Sample"
        .chars()
        .map(|ch| {
            let mut glyph = FileGlyph { ch, outline: Default::default(), advance: 500.0 };
            glyph.outline.move_to((50.0, 0.0));
            glyph.outline.line_to((50.0, 700.0));
            glyph.outline.line_to((450.0, 700.0));
            glyph.outline.line_to((450.0, 0.0));
            glyph.outline.close_path();
            glyph
        })
        .collect();
    let info = FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ascent: 800.0, descent: -3200.0, ..Default::default() };
    assert_eq!(FontDb::global().add_font(build_file_font(&info, &glyphs).expect("the test font builds")), 1);
    let rows = [
        egui::Rect::from_min_size(egui::pos2(10.0, 60.0), egui::vec2(160.0, 24.0)),
        egui::Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(160.0, 24.0)),
    ];
    let mut fixture = Fixture::new(move |ui| {
        let env = Env::of(ui);
        let cx = ContentPainterCx::new(ui.painter().clone(), &env, SurfaceKind::Panel.ink());
        crate::font_menu::paint_family_sample(&cx, rows[0], FAMILY, "Regular", None, false);
        crate::font_menu::paint_family_sample(&cx, rows[1], FAMILY, "Regular", None, true);
    });
    fixture.settle();
    let samples: Vec<(egui::Rect, egui::Rect)> = fixture
        .frame_clipped_shapes()
        .into_iter()
        .filter_map(|(clip, shape)| match shape {
            egui::Shape::Text(text) if text.galley.text() == "Sample" => Some((clip, text.galley.mesh_bounds.translate(text.pos.to_vec2()))),
            _ => None,
        })
        .collect();
    assert_eq!(samples.len(), 2, "both rows draw the sample: {samples:?}");
    for (row, (clip, ink)) in rows.iter().zip(&samples) {
        assert!(ink.is_positive(), "the sample has glyphs: {ink:?}");
        assert!((ink.center().y - row.center().y).abs() <= 1.0, "the glyphs {ink:?} are in the middle of the row {row:?}");
        assert!(row.expand(0.5).contains_rect(*ink), "the glyphs {ink:?} stay in the row {row:?}");
        assert!(row.expand(0.5).contains_rect(*clip), "the sample is clipped to the row {row:?}: {clip:?}");
    }
}

/// The text samples are drawn from is the selected type's, in a group too, and never a whole long story.
#[test]
fn the_selected_text_reads_into_a_group_and_stops_after_a_sample() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Grouped"})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 2, "end": 4, "tracking": 40})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.group", json!({})).unwrap();
    assert_eq!(selected_text(&app).as_deref(), Some("Grouped"));

    let long = "é".repeat(10_000);
    let id = app.run("text.create", json!({"x": 20, "y": 80, "text": long})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let sample = selected_text(&app).unwrap();
    assert!(!sample.is_empty() && sample.len() < long.len() && long.starts_with(&sample));
}

#[test]
fn preview_changes_the_text_live_and_only_a_choice_is_a_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Gagaku", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    assert_eq!(sample_text(&app).as_deref(), Some("Gagaku"));
    let before = steps(&app);
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(font_of(&app, id), "Source Serif 4", "previewed on the text");
    assert_eq!(
        crate::panels::character::values(&mut app).family.as_deref(),
        Some("Inter"),
        "the picker must still be able to commit the previewed row"
    );
    apply_preview(&mut app, owner(), Preview::Shows("Source Sans 3".into()), None);
    assert_eq!(font_of(&app, id), "Source Sans 3");
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert_eq!((font_of(&app, id), steps(&app)), ("Inter".to_string(), before), "the preview leaves nothing behind");
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    apply_family(&mut app, set("Inter", "Source Serif 4"), None);
    assert_eq!((font_of(&app, id), steps(&app)), ("Source Serif 4".to_string(), before + 1), "one step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(font_of(&app, id), "Inter");
}

/// #10798: a style row under the pointer previews the type in that style; the family row after it previews the family
/// in its own style, and the end of the preview puts the type back.
#[test]
fn a_style_row_previews_its_style_on_the_text() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let styles = FontDb::global().styles("Inter");
    let style = styles.iter().find(|s| *s != "Regular").unwrap_or_else(|| panic!("Inter has a style besides Regular: {styles:?}"));
    apply_preview(&mut app, owner(), Preview::Shows("Inter".into()), Some(style));
    let s = first_style(&app, id);
    assert_eq!((s.font_family.as_str(), s.font_style.as_str()), ("Inter", style.as_str()), "the hovered style shows on the text");
    apply_preview(&mut app, owner(), Preview::Shows("Inter".into()), None);
    assert_eq!(first_style(&app, id).font_style, "Regular", "the family row shows the type's own style");
    apply_preview(&mut app, owner(), Preview::Shows("Inter".into()), Some(style));
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert_eq!(first_style(&app, id).font_style, "Regular", "the preview leaves nothing behind");
}

/// A preview whose picker isn't shown any more (the text was deselected, the panel closed) is undone.
#[test]
fn a_preview_left_open_by_a_menu_that_is_gone_is_undone() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Gagaku", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let steps = app.session.active().unwrap().history.undo.len();
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    assert!(app.session.in_interaction());
    let previewer = app.font_preview_owner.expect("the app records who previews").widget;
    end_previews(&mut app, &[previewer]);
    assert!(!app.session.in_interaction(), "the picker is gone: the preview is undone");
    assert_eq!((font_of(&app, id).as_str(), app.session.active().unwrap().history.undo.len()), ("Inter", steps));
    // With nothing previewed it does nothing.
    end_previews(&mut app, &[previewer]);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
}

/// A document font that arrives while a row of the font menu shows on the type does not lay the documents
/// out under the preview. The end of the preview asks for the frame that does.
#[test]
fn a_font_that_arrives_during_a_preview_waits_for_its_end() {
    use std::sync::atomic::Ordering;

    if !crate::testing::in_own_process("tests::font_menu::a_font_that_arrives_during_a_preview_waits_for_its_end") {
        return;
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    app.note_document_fonts_changed();
    app.follow_fonts();
    assert!(app.fonts_changed.load(Ordering::Acquire), "the font waits for the preview");
    assert!(crate::font_menu::owns_preview(&app));
    assert_eq!(font_of(&app, id), "Source Serif 4");

    for _ in 0..8 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the window settles");
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert!(ctx.has_requested_repaint(), "the end of the preview asks for a frame");
    assert_eq!(font_of(&app, id), "Inter");
    app.follow_fonts();
    assert!(!app.fonts_changed.load(Ordering::Acquire), "the documents take up the font");
}

/// A document font that arrives between two steps of a wheel run over a font field waits for the end of the run. The
/// frames go on meanwhile, so the one after the run lays the documents out.
#[test]
fn a_font_that_arrives_during_a_wheel_run_waits_for_its_end() {
    use std::sync::atomic::Ordering;

    if !crate::testing::in_own_process("tests::font_menu::a_font_that_arrives_during_a_wheel_run_waits_for_its_end") {
        return;
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    let wheel = GestureId::new(1);
    apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font Family".into(), None), None);
    apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    let next_frame = |app: &mut VectorcraftApp| {
        let mut frame = ctx.run_ui(Default::default(), |_| app.follow_fonts());
        frame.textures_delta.clear();
        frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    assert!((0..8).any(|_| next_frame(&mut app) == std::time::Duration::MAX), "the window settles");
    app.note_document_fonts_changed();
    assert!(next_frame(&mut app) <= std::time::Duration::from_millis(100), "a frame looks for the end of the run");
    assert!(app.fonts_changed.load(Ordering::Acquire), "the font waits for the run");
    apply_family(&mut app, EditEvent::update(wheel, "JetBrains Mono".into()), None);
    app.follow_fonts();
    assert!(app.fonts_changed.load(Ordering::Acquire), "the font waits for the next step too");

    apply_family(&mut app, EditEvent::commit(wheel, Mixed::Same("Inter".into()), "JetBrains Mono".into()), None);
    assert_eq!(font_of(&app, id), "JetBrains Mono");
    app.follow_fonts();
    assert!(!app.fonts_changed.load(Ordering::Acquire), "the documents take up the font");
}

#[test]
fn a_wheel_run_with_a_replaced_preview_does_not_hold_arriving_fonts() {
    use std::sync::atomic::Ordering;

    if !crate::testing::in_own_process("tests::font_menu::a_wheel_run_with_a_replaced_preview_does_not_hold_arriving_fonts") {
        return;
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let wheel = GestureId::new(1);
    apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font Family".into(), None), None);
    apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    assert!(crate::font_menu::wheel_previews(&app));
    app.session.preview("text.setStyle", &json!({"ids": [id], "font": "Source Sans 3"})).unwrap();
    assert_eq!(font_of(&app, id), "Source Sans 3");
    assert!(app.session.in_interaction());

    app.note_document_fonts_changed();
    app.follow_fonts();
    assert!(!app.fonts_changed.load(Ordering::Acquire), "the documents take up the font");
}

#[test]
fn picker_events_leave_a_preview_that_replaced_a_font_hover_open() {
    for event in ["leave row", "remove picker", "hover another row"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let id = selected_inter(&mut app);
        let picker = owner();
        apply_preview(&mut app, picker, Preview::Shows("Source Serif 4".into()), None);
        assert_eq!(font_of(&app, id), "Source Serif 4");
        app.session.preview("text.setRangeStyle", &json!({"id": id, "font": "Source Sans 3"})).unwrap();
        assert_eq!(font_of(&app, id), "Source Sans 3");

        match event {
            "leave row" => apply_preview(&mut app, picker, Preview::Ended, None),
            "remove picker" => end_previews(&mut app, &[picker]),
            _ => apply_preview(&mut app, picker, Preview::Shows("Source Serif 4".into()), None),
        }
        assert!(app.session.in_interaction(), "{event}: the replacement interaction is still open");
        assert_eq!(font_of(&app, id), "Source Sans 3", "{event}: the replacement is still visible");
        assert!(app.font_preview_owner.is_none(), "{event}: the stale picker is released");
        app.session.cancel_interaction().unwrap();
        assert_eq!(font_of(&app, id), "Inter");
    }
}

#[test]
fn leaving_a_row_closes_the_interaction_after_a_failed_font_hover() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let picker = owner();
    let steps = app.session.active().unwrap().history.undo.len();
    apply_preview(&mut app, picker, Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(font_of(&app, id), "Source Serif 4");

    crate::font_menu::apply_style_preview(&mut app, picker, Preview::Shows(json!({})));
    assert!(app.ui.status.contains("nothing to change"));
    assert_eq!(font_of(&app, id), "Inter", "the failed row restores the starting font");
    apply_preview(&mut app, picker, Preview::Ended, None);
    assert!(!app.session.in_interaction(), "the picker still owns the empty interaction");
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
}

/// A document with point type in Inter, selected; its id.
fn selected_inter(app: &mut VectorcraftApp) -> u64 {
    // These tests exercise font picking, including system fonts without Latin glyphs. Missing
    // glyph protection would intentionally keep the sample text in its previous font.
    selected_type(app, "Gagaku", false)
}

/// Selects `text` in Inter on a new document, with Missing Glyph Protection on or off.
fn selected_type(app: &mut VectorcraftApp, text: &str, protect: bool) -> u64 {
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app.run("prefs.set", json!({"key": "missingGlyphProtection", "value": protect})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": text, "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    if !crate::panel_docking::showing(&app.ui, "character") {
        app.run("window.panel", json!({"panel": "character"})).unwrap();
    }
    id
}

/// #5253: a wheel run over the closed family field steps the selected type one family per notch down the
/// menu's order, and the whole run is one undo step.
#[test]
fn the_wheel_over_the_family_field_steps_the_selected_type_through_the_families() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    // Other tests add fonts to the process-wide database meanwhile: the two families below Inter as listed now.
    let list = FontDb::global().menu_family_list();
    let at = list.iter().position(|f| f == "Inter").expect("Inter is listed");
    let [one, two]: [String; 2] = list.iter().skip(at + 1).take(2).cloned().collect::<Vec<_>>().try_into().expect("two families below Inter");
    let before = steps(&app);
    let gesture = GestureId::new(1);
    apply_family(&mut app, EditEvent::begin(gesture, Mixed::Same("Inter".into()), "Font Family".into(), None), None);
    apply_family(&mut app, EditEvent::update(gesture, one.clone()), None);
    assert_eq!(font_of(&app, id), one, "a notch applies the next family at once");
    assert!(app.session.in_interaction(), "the run is still open");
    apply_family(&mut app, EditEvent::update(gesture, two.clone()), None);
    assert_eq!(font_of(&app, id), two);
    apply_family(&mut app, EditEvent::commit(gesture, Mixed::Same("Inter".into()), two.clone()), None);
    assert!(!app.session.in_interaction());
    assert_eq!((font_of(&app, id), steps(&app)), (two, before + 1), "one undo step for the run");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(font_of(&app, id), "Inter");
}

/// The family a wheel run leaves the type in is a recent font, whatever ends the run. A family the run passed is none,
/// and a canceled run adds none.
#[test]
fn a_wheel_run_the_document_keeps_adds_its_family_to_the_recent_fonts() {
    type End = fn(&mut VectorcraftApp, GestureId);
    fn release(app: &mut VectorcraftApp, run: GestureId) {
        apply_family(app, EditEvent::commit(run, Mixed::Same("Inter".into()), "Source Serif 4".into()), None);
    }
    let ends: [(&str, End, &[&str]); _] = [
        ("its release", release, &["Source Serif 4"]),
        (
            "a press on the canvas",
            |app, run| {
                crate::edits::commit_panel_preview(app, None).unwrap();
                app.sync_views();
                app.canvas.committed_preview = true;
                release(app, run);
            },
            &["Source Serif 4"],
        ),
        ("an edit in another field", crate::edits::settle_open_preview, &["Source Serif 4"]),
        ("another document", |app, _| _ = app.run("file.new", json!({})).unwrap(), &["Source Serif 4"]),
        ("Escape", |app, run| apply_family(app, EditEvent::cancel(run, CancelReason::Escape, None), None), &[]),
        (
            "a last value that fails",
            |app, _| {
                let failed = crate::panels::try_live_run(app, "Font", "text.setStyle", json!({"font": 5}), Live::Dragging);
                assert!(failed.is_err(), "the family is a text");
                crate::edits::commit_panel_preview(app, None).unwrap();
                app.sync_views();
            },
            &[],
        ),
        (
            "another preview in its place",
            |app, _| {
                app.session.preview("text.setStyle", &json!({"size": 30})).unwrap();
                crate::edits::commit_panel_preview(app, None).unwrap();
                app.sync_views();
            },
            &[],
        ),
    ];
    for (end, finish, recent) in ends {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        selected_inter(&mut app);
        let run = GestureId::new(1);
        apply_family(&mut app, EditEvent::begin(run, Mixed::Same("Inter".into()), "Font Family".into(), None), None);
        for family in ["Source Sans 3", "Source Serif 4"] {
            apply_family(&mut app, EditEvent::update(run, family.into()), None);
            assert!(app.recent_fonts().is_empty(), "{end}: the run can still be canceled at {family}");
        }
        finish(&mut app, run);
        assert_eq!(app.recent_fonts(), recent, "{end}");
    }
}

/// Applies an arrow or wheel step from the closed family field.
fn step_family(app: &mut VectorcraftApp, event: EditEvent<String>) {
    app.font_step(|app| apply_family(app, event, None));
}

/// A wheel run previews a family on the selected type while a command sets another one for new type. Both are recent fonts
/// once the run is kept, also when a change of document keeps it. With Missing Glyph Protection the first character stays
/// in Inter when the previewed family lacks it, and the family counts for the characters that took it.
#[test]
fn a_wheel_commit_preserves_a_font_recorded_during_the_preview() {
    for (text, protect, first, switch_document) in [
        ("Gagaku", false, "Source Serif 4", false),
        ("Gagaku", false, "Source Serif 4", true),
        ("⌘K", true, "Inter", false),
        ("⌘K", true, "Inter", true),
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let id = selected_type(&mut app, text, protect);
        let run = GestureId::new(1);
        step_family(&mut app, EditEvent::begin(run, Mixed::Same("Inter".into()), "Font Family".into(), None));
        step_family(&mut app, EditEvent::update(run, "Source Serif 4".into()));
        assert!(crate::font_menu::wheel_previews(&app));

        app.run("text.newTypeStyle", json!({"font": "JetBrains Mono"})).unwrap();
        assert!(app.session.in_interaction());
        assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);
        if switch_document {
            app.run("file.new", json!({})).unwrap();
        } else {
            crate::edits::commit_panel_preview(&mut app, None).unwrap();
            app.sync_views();
        }
        assert_eq!(app.recent_fonts(), ["Source Serif 4", "JetBrains Mono"], "{text}, switch document: {switch_document}");
        if switch_document {
            app.run("document.activate", json!({"index": 0})).unwrap();
        }
        assert_eq!(font_of(&app, id), first, "{text}");
    }
}

/// A command that overwrites a wheel preview's family for new type leaves only the command's family in Recent Fonts.
#[test]
fn a_wheel_commit_leaves_out_the_previewed_family_overwritten_for_new_type() {
    use crate::panels::character::char_style;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let run = GestureId::new(1);
    let start = Mixed::Same(char_style(&app).unwrap().font_family);
    step_family(&mut app, EditEvent::begin(run, start, "Font Family".into(), None));
    step_family(&mut app, EditEvent::update(run, "Source Serif 4".into()));
    assert!(crate::font_menu::wheel_previews(&app));
    assert_eq!(char_style(&app).unwrap().font_family, "Source Serif 4");
    assert!(app.recent_fonts().is_empty());

    app.run("text.newTypeStyle", json!({"font": "JetBrains Mono"})).unwrap();
    assert!(app.session.in_interaction());
    crate::edits::commit_panel_preview(&mut app, None).unwrap();
    app.sync_views();
    assert_eq!(char_style(&app).unwrap().font_family, "JetBrains Mono");
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);
}

/// A batch that shows another document and comes back, or that edits the selected type, keeps an open wheel run. The next
/// step begins another run.
#[test]
fn a_batch_switching_documents_or_editing_type_ends_an_open_wheel_run() {
    for commands in [
        json!([
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "document.activate", "params": {"index": 0}}
        ]),
        json!([{"command": "text.setStyle", "params": {"size": 36}}]),
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let id = selected_inter(&mut app);
        app.run("file.new", json!({})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        let run = GestureId::new(1);
        step_family(&mut app, EditEvent::begin(run, Mixed::Same("Inter".into()), "Font Family".into(), None));
        step_family(&mut app, EditEvent::update(run, "JetBrains Mono".into()));
        assert!(crate::font_menu::wheel_previews(&app));

        app.run("command.batch", json!({"commands": commands})).unwrap();
        assert!(!app.session.in_interaction());
        assert_eq!(font_of(&app, id), "JetBrains Mono");
        if let Some(size) = commands[0]["params"]["size"].as_f64() {
            assert_eq!(first_style(&app, id).size, size);
        }
        assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);

        step_family(&mut app, set("JetBrains Mono", "Source Serif 4"));
        assert_eq!(app.recent_fonts(), ["Source Serif 4", "JetBrains Mono"], "{commands}");
    }
}

/// A wheel run that ends at the family it began with leaves the recent fonts as they were, and the steps after it go on
/// with the run of the step before it.
#[test]
fn a_wheel_run_back_to_its_starting_family_preserves_the_previous_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    step_family(&mut app, set("Inter", "JetBrains Mono"));
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);

    let run = GestureId::new(1);
    let start = Mixed::Same("JetBrains Mono".into());
    step_family(&mut app, EditEvent::begin(run, start.clone(), "Font Family".into(), None));
    step_family(&mut app, EditEvent::update(run, "Source Serif 4".into()));
    assert_eq!(font_of(&app, id), "Source Serif 4");
    step_family(&mut app, EditEvent::update(run, "JetBrains Mono".into()));
    assert_eq!(font_of(&app, id), "JetBrains Mono");
    assert!(app.session.in_interaction());
    step_family(&mut app, EditEvent::commit(run, start, "JetBrains Mono".into()));
    assert!(!app.session.in_interaction());
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);

    step_family(&mut app, set("JetBrains Mono", "Source Sans 3"));
    assert_eq!(font_of(&app, id), "Source Sans 3");
    assert_eq!(app.recent_fonts(), ["Source Sans 3"]);
}

/// The Character panel's controls, as wide as a docked panel.
fn character_controls(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    ui.set_width(super::panel_harness::ROOM.x);
    crate::panels::character::controls(app, ui, craft::text::ui::character::CharacterRows::PROPERTIES);
}

/// The arrow keys and the wheel step a closed family field through the families, and each step sets the type. Steps with
/// no other edit between them add one recent font, the family they end at. A family picked from the open list is an entry
/// of its own.
#[test]
fn a_run_of_steps_through_the_families_adds_one_recent_font() {
    use egui::{Event, Key, Modifiers};

    use super::panel_harness::Panel;

    type Draw = fn(&mut VectorcraftApp, &mut egui::Ui);
    let fields: [(&str, Draw); _] = [("Font Family", crate::font_menu::font_fields), ("Font family", character_controls)];
    for (field, draw) in fields {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let id = selected_inter(&mut app);
        // The Document filter gives the steps a fixed order: Inter, JetBrains Mono, Source Sans 3, Source Serif 4.
        for font in ["JetBrains Mono", "Source Sans 3", "Source Serif 4"] {
            app.run("text.create", json!({"x": 20, "y": 100, "text": "Ab", "font": font, "size": 12})).unwrap();
        }
        app.ui.font_filters.sets = vec!["document".into()];
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, draw);
        let state = |panel: &Panel| {
            let app = panel.app();
            (font_of(&app, id), app.recent_fonts().to_vec())
        };
        let listed = |family: &str, recent: &[&str]| (family.to_owned(), recent.iter().map(|&font| font.to_owned()).collect::<Vec<_>>());
        let arrow_down = |panel: &mut Panel| {
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.frame();
            panel.frame();
        };

        panel.focus(field);
        arrow_down(&mut panel);
        assert_eq!(state(&panel), listed("JetBrains Mono", &["JetBrains Mono"]), "{field}: the first step");
        let at = panel.rect(field).center();
        panel.frame_with(vec![Event::PointerMoved(at)]);
        panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(-1.0)]);
        panel.end_wheel();
        assert_eq!(state(&panel), listed("Source Sans 3", &["Source Sans 3"]), "{field}: a step by the wheel goes on with the run");

        panel.app().run("text.setStyle", json!({"size": 30})).unwrap();
        arrow_down(&mut panel);
        let recent = ["Source Serif 4", "Source Sans 3"];
        assert_eq!(state(&panel), listed("Source Serif 4", &recent), "{field}: another edit ends the run");

        panel.app().ui.font_filters.sets.clear();
        panel.type_into(field, "JetBrains Mono");
        panel.type_into(field, "Source Sans 3");
        let recent = ["Source Sans 3", "JetBrains Mono", "Source Serif 4"];
        assert_eq!(state(&panel), listed("Source Sans 3", &recent), "{field}: picks from the list");
    }
}

/// Steps set new type while no type is selected. Two steps with nothing between them are one run, which adds one recent
/// font. Anything that comes between them ends the run, and both families are recent fonts.
#[test]
fn a_run_of_steps_ends_at_anything_between_two_steps() {
    use crate::edits::{EditPath, apply_event};

    type Between = fn(&mut VectorcraftApp);
    let both: &[&str] = &["Source Serif 4", "JetBrains Mono"];
    let cases: [(&str, Between, &[&str]); _] = [
        ("nothing", |_| (), &["Source Serif 4"]),
        ("another setting for new type", |app| _ = app.run("text.newTypeStyle", json!({"size": 30})).unwrap(), both),
        (
            "an edit that is still open in another field",
            |app| {
                let size = EditEvent::update(GestureId::new(9), 30.0);
                apply_event(app, &size, &EditPath::Preview, &mut |app, size, phase| {
                    crate::panels::live_run(app, "Font Size", "text.newTypeStyle", json!({"size": size}), phase);
                });
                assert!(app.session.in_interaction(), "the edit is open");
            },
            both,
        ),
        (
            "another document and back",
            |app| {
                app.run("file.new", json!({})).unwrap();
                app.run("document.activate", json!({"index": 0})).unwrap();
            },
            both,
        ),
    ];
    for (between, happens, recent) in cases {
        for by_wheel in [false, true] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            step_family(&mut app, set("Source Sans 3", "JetBrains Mono"));
            assert_eq!(app.recent_fonts(), ["JetBrains Mono"], "{between}: the first step");
            happens(&mut app);
            if by_wheel {
                let (run, before) = (GestureId::new(1), Mixed::Same("JetBrains Mono".to_string()));
                step_family(&mut app, EditEvent::begin(run, before.clone(), "Font Family".into(), None));
                for family in ["Inter", "Source Serif 4"] {
                    step_family(&mut app, EditEvent::update(run, family.into()));
                }
                step_family(&mut app, EditEvent::commit(run, before, "Source Serif 4".into()));
            } else {
                step_family(&mut app, set("JetBrains Mono", "Source Serif 4"));
            }
            assert_eq!(app.recent_fonts(), recent, "{between}, by the wheel: {by_wheel}");
        }
    }

    // A change of document keeps an open run of the wheel, and the first step in the new document begins another run.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let run = GestureId::new(1);
    step_family(&mut app, EditEvent::begin(run, Mixed::Same("Source Sans 3".into()), "Font Family".into(), None));
    step_family(&mut app, EditEvent::update(run, "JetBrains Mono".into()));
    app.run("file.new", json!({})).unwrap();
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"], "the run the first document keeps");
    step_family(&mut app, set("Source Sans 3", "Source Serif 4"));
    assert_eq!(app.recent_fonts(), both, "a step in the new document");
}

/// Moving the caret away and restoring the same Type selection ends a run of font steps.
#[test]
fn restoring_the_same_type_range_starts_a_new_font_run() {
    use crate::panels::character::text_editing_for_preview;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    app.session.select_tool("type", Default::default()).unwrap();
    let select = |app: &mut VectorcraftApp, anchor: usize, caret: usize| {
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
        app.sync_views();
        assert_eq!(text_editing_for_preview(app), Some((vectorcraft_doc::NodeId(id), anchor, caret)));
    };

    select(&mut app, 0, 2);
    step_family(&mut app, set("Inter", "JetBrains Mono"));
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);
    select(&mut app, 4, 4);
    select(&mut app, 0, 2);
    step_family(&mut app, set("JetBrains Mono", "Source Serif 4"));
    assert_eq!(app.recent_fonts(), ["Source Serif 4", "JetBrains Mono"]);
}

/// #5253: a family stepped to keeps the type's style when it has that style, else takes the closest it has.
#[test]
fn a_family_stepped_to_keeps_the_style_it_has() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let id = selected_inter(&mut app);
    let db = FontDb::global();
    let bold: Vec<String> = db.menu_family_list().iter().filter(|f| db.styles(f).iter().any(|s| s == "Bold")).take(2).cloned().collect();
    let [from, to] = bold.as_slice() else { panic!("two families with a Bold style: {bold:?}") };
    app.run("text.setStyle", json!({"font": from, "style": "Bold"})).unwrap();
    apply_family(&mut app, set(from, to), None);
    let s = first_style(&app, id);
    assert_eq!((&s.font_family, s.font_style.as_str()), (to, "Bold"));
}

/// The pick `pick_only` saw, kept for the test to read.
fn picked_id() -> egui::Id {
    egui::Id::unique("font-menu-test-pick")
}

/// A picker that only picks, as Composite Fonts uses it: over the app's picker settings, which it writes back. It waits
/// for the scan of the installed fonts that the app starts, because the picker is disabled and takes no click until then.
pub(crate) fn pick_only(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::contract::{Bind, Show as _};
    let _ = FontDb::global().catalog().families();
    let mut held = hold(app);
    let before = held.settings.clone();
    let out = {
        let PickerHold { settings, filters, document, recently_added, library } = &mut held;
        let sets = family_sets(document.as_deref(), recently_added, library);
        family_picker("Font", Bind::given("Inter".to_owned()), Bind::bound(settings), Bind::bound(filters), &sets).show(ui)
    };
    held.store(app, &before);
    if let Some(family) = out.picked {
        ui.ctx().data_mut(|d| d.insert_temp(picked_id(), (family, out.picked_style)));
    }
}

/// Find Font's Replace With and the Glyphs panel only pick a font: a choice is just returned, the document and its
/// history stay as they are, and a star is still toggled.
#[test]
fn menus_that_only_pick_a_font_leave_the_document_alone() {
    use super::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Gagaku", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let before = steps(&app);
    let mut panel = Panel::new(app, pick_only);
    panel.type_into("Font", "Source Serif 4");
    let pick = panel.ctx().data_mut(|d| d.remove_temp::<(String, Option<String>)>(picked_id()));
    assert_eq!(pick.map(|(family, _)| family).as_deref(), Some("Source Serif 4"), "the pick comes back");
    {
        let app = panel.app();
        assert_eq!((font_of(&app, id), steps(&app)), ("Inter".to_string(), before), "nothing previewed or applied on the text");
    }
    assert!(panel.app().ui.favorite_fonts.is_empty());
    // The open list scrolls past its first rows: typing the family's name lists it.
    panel.click("Font");
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("Source Serif");
    panel.click("Favorite Source Serif 4");
    assert_eq!(panel.app().ui.favorite_fonts, ["Source Serif 4"], "a star is still toggled");
    assert_eq!(steps(&panel.app()), before);
}

/// A collection of the font library is chosen from the open list's Font Library dropdown and leaves its fonts, also
/// after the library changed. One without an installed font can't be chosen, and without a library there is no
/// dropdown.
#[test]
fn the_font_list_is_filtered_by_a_collection_of_the_font_library() {
    use super::panel_harness::Panel;
    use crate::font_library::library_of;
    let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), pick_only);
    panel.click("Font");
    assert!(!panel.shows("Font Library"), "no library");

    let library = |headings: &str| library_of(Some(&["Inter"]), &[("Headings", &[headings]), ("Lost", &[])], &[("Client", &["Inter"])]);
    panel.app().font_library.set_fonts(library("Source Serif 4"));
    panel.click("Font Library");
    panel.click("Lost");
    assert!(panel.app().ui.font_filters.sets.is_empty(), "none of its fonts are installed");
    panel.click("Headings");
    assert_eq!(panel.app().ui.font_filters.sets, ["library-collection:0"]);
    let listed = |panel: &Panel| ["Inter", "Source Serif 4"].map(|family| panel.shows(&format!("Favorite {family}")));
    assert_eq!(listed(&panel), [false, true]);

    panel.app().font_library.set_fonts(library("Inter"));
    panel.frame();
    assert_eq!(listed(&panel), [true, false], "the open list follows the library");
    assert!(panel.app().ui.favorite_fonts.is_empty(), "the library's favorites are not the app's stars");
}

/// In the Font Library dropdown, a collection the library holds no font in gives another reason than favorites whose
/// fonts are not installed.
#[test]
fn an_empty_collection_of_the_font_library_gives_its_own_reason() {
    use super::panel_harness::Panel;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.font_library.set_fonts(crate::font_library::library_of(Some(&[]), &[("New", &[])], &[]));
    let mut panel = Panel::new(app, pick_only);
    panel.click("Font");
    panel.click("Font Library");
    assert_eq!(panel.description("New").as_deref(), Some("It has no fonts"));
    assert_eq!(panel.description("Library Favorites").as_deref(), Some("None of its fonts are installed"));
}

/// The font lists of Compare Fonts and of the Dimension Tool Options offer the library's filters too, also those of a
/// library that was read after the dialog opened. The filter of a collection the library no longer has is turned off.
#[test]
fn the_font_lists_of_the_dialogs_offer_the_font_library() {
    use super::panel_harness::Panel;
    use craft::ui::contract::Role;
    let dialogs = [("Font 1", "type.compareFonts", json!({})), ("Font Family", "tool.options", json!({"tool": "dimension"}))];
    for (field, command, params) in dialogs {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let text = json!({"x": 20, "y": 60, "text": "Compare", "font": "Source Sans 3"});
        let id = app.run("text.create", text).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, super::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1600.0));
        panel.app().run(command, params).unwrap();
        panel.frame();
        panel.click_role(field, Role::COMBO_BOX);
        assert!(!panel.shows("Font Library"), "{command}: no library");
        let library = || crate::font_library::library_of(None, &[("Headings", &["Source Serif 4"])], &[]);
        panel.app().font_library.set_fonts(library());
        panel.frame();
        panel.click("Font Library");
        panel.click("Headings");
        let listed = ["Inter", "Source Serif 4"].map(|family| panel.shows(&format!("Favorite {family}")));
        assert_eq!(listed, [false, true], "{command}");
        let chosen = |panel: &Panel| panel.value_role("Font Library", Role::COMBO_BOX);
        assert_eq!(chosen(&panel).as_deref(), Some("Headings"), "{command}");
        // The collection is deleted, and one with its key comes later: the filter does not come back with it.
        for fonts in [crate::font_library::library_of(None, &[], &[("Client", &["Inter"])]), library()] {
            panel.app().font_library.set_fonts(fonts);
            panel.frame();
            panel.frame();
            assert_ne!(chosen(&panel).as_deref(), Some("Headings"), "{command}: the filter is off");
        }
    }
}

/// A document with a story in Source Sans 3 threaded from area type `a` (`width` points wide) into a second
/// frame, the Type tool editing `a`; the two frames' ids.
fn threaded_story(app: &mut VectorcraftApp, width: u32) -> (u64, u64) {
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let area = json!({"x": 20, "y": 20, "text": text, "font": "Source Sans 3", "size": 12, "area": {"width": width, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    (a, b)
}

/// The text frame `id` holds now.
fn frame_text(app: &VectorcraftApp, id: u64) -> String {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not type"),
    }
}

/// The family of each byte of the story threaded through `frames`, in reading order.
fn story_families(app: &VectorcraftApp, frames: &[u64]) -> Vec<String> {
    let doc = &app.session.active().unwrap().doc;
    let mut families = Vec::new();
    for id in frames {
        let NodeKind::Text(t) = &doc.node(vectorcraft_doc::NodeId(*id)).unwrap().kind else { panic!("not type") };
        for run in &t.runs {
            families.extend(std::iter::repeat_n(run.style.font_family.clone(), run.text.len()));
        }
    }
    families
}

/// The indexes of `families` that are not `family`.
fn not_in(families: &[String], family: &str) -> Vec<usize> {
    families.iter().enumerate().filter(|(_, f)| *f != family).map(|(i, _)| i).collect()
}

/// Select All in a frame of threaded type whose text is all selected already selects the other frames too. A step before it
/// and one after it are two runs, though the Type tool's range in the frame is the same.
#[test]
fn selecting_the_whole_story_ends_a_font_run_on_one_frame() {
    use crate::panels::character::text_editing_for_preview;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let area = json!({
        "x": 20, "y": 20, "text": "One line\n".repeat(20), "font": "Source Sans 3", "size": 12,
        "attrs": {"leading": 20}, "area": {"width": 150, "height": 40}
    });
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let len = frame_text(&app, a).len();
    assert!(len > 0 && !frame_text(&app, b).is_empty());
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": len}));

    step_family(&mut app, set("Source Sans 3", "JetBrains Mono"));
    assert_eq!(app.recent_fonts(), ["JetBrains Mono"]);
    assert_eq!(font_of(&app, b), "Source Sans 3");
    let range = text_editing_for_preview(&app);
    assert_eq!(range, Some((vectorcraft_doc::NodeId(a), 0, len)));
    let place = |app: &VectorcraftApp| {
        let state = app.session.active().unwrap();
        (state.selections, state.history.step())
    };
    let before = place(&app);
    app.run("select.all", json!({})).unwrap();
    assert_eq!(text_editing_for_preview(&app), range);
    assert_eq!(place(&app), before);

    step_family(&mut app, set("JetBrains Mono", "Source Serif 4"));
    assert_eq!(font_of(&app, b), "Source Serif 4");
    assert_eq!(app.recent_fonts(), ["Source Serif 4", "JetBrains Mono"]);
}

/// A preview of a family over a Type tool range that reaches the end of a frame that threads on edits the whole
/// range, though the preview before it set wider type and the frame holds fewer characters while it shows.
#[test]
fn a_second_font_preview_edits_the_whole_range_at_a_threaded_frames_end() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = threaded_story(&mut app, 150);
    let len = frame_text(&app, a).len();
    let start = len / 2;
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": len}));
    apply_preview(&mut app, owner(), Preview::Shows("JetBrains Mono".into()), None);
    assert!(frame_text(&app, a).len() < len, "the wider preview moves type on to the next frame");
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    let families = story_families(&app, &[a, b]);
    assert_eq!(not_in(&families[start..len], "Source Serif 4"), Vec::<usize>::new(), "the second preview edits the whole selected range");
    assert_eq!(not_in(&families[..start], "Source Sans 3"), Vec::<usize>::new(), "the characters before the range keep their family");
    assert_eq!(not_in(&families[len..], "Source Sans 3"), Vec::<usize>::new(), "the characters after the range keep their family");
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert_eq!(not_in(&story_families(&app, &[a, b]), "Source Sans 3"), Vec::<usize>::new(), "the preview leaves nothing behind");
}

/// When a preview moves the whole selected range of a frame on to the next frame, the next preview still edits that
/// range only, not every character of the frame.
#[test]
fn a_second_font_preview_edits_a_range_the_first_moved_out_of_its_frame() {
    // The width at which the frame's last word, set wider, no longer fits its line and moves on.
    let found = (150..=260).find_map(|width| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (a, b) = threaded_story(&mut app, width);
        let text = frame_text(&app, a);
        let start = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": text.len()}));
        apply_preview(&mut app, owner(), Preview::Shows("JetBrains Mono".into()), None);
        (frame_text(&app, a).len() <= start).then_some((app, a, b, start, text.len()))
    });
    let (mut app, a, b, start, len) = found.unwrap_or_else(|| panic!("no frame width moves the last word on to the next frame"));
    let word: String = "Words that fill more than the frame holds. ".repeat(10)[start..len].trim().chars().take(12).collect();
    assert_eq!(sample_text(&app).as_deref(), Some(word.as_str()), "the sample is the selected word while the preview shows");
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    let families = story_families(&app, &[a, b]);
    assert_eq!(not_in(&families[..start], "Source Sans 3"), Vec::<usize>::new(), "the frame's other characters keep their family");
    assert_eq!(not_in(&families[start..len], "Source Serif 4"), Vec::<usize>::new(), "the second preview edits the selected range");
}

/// While a preview moves the selected range of a frame on to the next frame, the style the font fields show and
/// the picker compares a row click against is still the range's committed family.
#[test]
fn the_committed_style_is_the_ranges_while_a_preview_moves_it_out_of_its_frame() {
    // The width at which the frame's last word, in Source Serif 4, stays in the frame and, set wider, moves on.
    let found = (150..=260).find_map(|width| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (a, _) = threaded_story(&mut app, width);
        let text = frame_text(&app, a);
        let start = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
        app.run("text.setRangeStyle", json!({"id": a, "start": start, "end": text.len(), "font": "Source Serif 4"})).unwrap();
        if frame_text(&app, a) != text {
            return None;
        }
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": text.len()}));
        apply_preview(&mut app, owner(), Preview::Shows("JetBrains Mono".into()), None);
        (frame_text(&app, a).len() <= start).then_some(app)
    });
    let app = found.unwrap_or_else(|| panic!("no frame width moves the last word on to the next frame"));
    let family = crate::panels::character::text_style(&app).map(|(style, _)| style.font_family);
    assert_eq!(family.as_deref(), Some("Source Serif 4"), "the committed family of the selected range while the preview shows");
}

/// A wheel run over the family field that ends on wider type over a range at the end of a frame that threads on
/// commits that family to the whole range.
#[test]
fn a_wheel_run_over_a_threaded_frames_end_commits_the_whole_range() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = threaded_story(&mut app, 150);
    let len = frame_text(&app, a).len();
    let start = len / 2;
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": len}));
    let gesture = GestureId::new(1);
    apply_family(&mut app, EditEvent::begin(gesture, Mixed::Same("Source Sans 3".into()), "Font Family".into(), None), None);
    apply_family(&mut app, EditEvent::update(gesture, "Source Serif 4".to_string()), None);
    apply_family(&mut app, EditEvent::update(gesture, "JetBrains Mono".to_string()), None);
    assert!(frame_text(&app, a).len() < len, "the wider notch moves type on to the next frame");
    apply_family(&mut app, EditEvent::commit(gesture, Mixed::Same("Source Sans 3".into()), "JetBrains Mono".to_string()), None);
    assert!(!app.session.in_interaction());
    let families = story_families(&app, &[a, b]);
    assert_eq!(not_in(&families[start..len], "JetBrains Mono"), Vec::<usize>::new(), "the run commits to the whole selected range");
    assert_eq!(not_in(&families[..start], "Source Sans 3"), Vec::<usize>::new(), "the characters before the range keep their family");
}

/// A wheel run over the Control bar's family field, driven by wheel notches, stays one run over the selected characters,
/// though its first notch moves them on to the next frame: each notch previews on the whole range, and the run is
/// one undo step.
#[test]
fn a_wheel_run_that_moves_its_range_on_to_the_next_frame_stays_one_run() {
    use super::panel_harness::Panel;
    // The width at which the frame's last word, in Inter, stays in the frame and, in JetBrains Mono, moves on.
    let found = (150..=260).find_map(|width| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (a, b) = threaded_story(&mut app, width);
        let text = frame_text(&app, a);
        let start = text.trim_end().rfind(' ').map_or(0, |i| i + 1);
        app.run("text.setRangeStyle", json!({"id": a, "start": start, "end": text.len(), "font": "Inter"})).unwrap();
        if frame_text(&app, a) != text {
            return None;
        }
        // The Document filter gives the notches a fixed order: Inter, JetBrains Mono, Source Sans 3, Source Serif 4.
        for font in ["JetBrains Mono", "Source Serif 4"] {
            app.run("text.create", json!({"x": 20, "y": 100, "text": "Ab", "font": font, "size": 12})).unwrap();
        }
        app.ui.font_filters.sets = vec!["document".into()];
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": start, "caret": text.len()}));
        apply_preview(&mut app, owner(), Preview::Shows("JetBrains Mono".into()), None);
        let moves_on = frame_text(&app, a).len() <= start;
        apply_preview(&mut app, owner(), Preview::Ended, None);
        moves_on.then_some((app, a, b, start, text.len()))
    });
    let (app, a, b, start, len) = found.unwrap_or_else(|| panic!("no frame width moves the last word on to the next frame"));
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let before = steps(&app);
    let mut panel = Panel::new(app, crate::font_menu::font_fields);
    panel.focus("Font Family");
    let at = panel.rect("Font Family").center();
    panel.frame_with(vec![egui::Event::PointerMoved(at)]);
    for family in ["JetBrains Mono", "Source Sans 3", "Source Serif 4"] {
        panel.frame_with(vec![craft::ui::testing::pointer::wheel_lines(-1.0)]);
        panel.frame();
        panel.frame();
        let shown = panel.value("Font Family");
        let app = panel.app();
        assert!(app.session.in_interaction(), "{family} is a preview of the run");
        assert_eq!(steps(&app), before, "{family} adds no undo step");
        assert_eq!(shown.as_deref(), Some(family), "the field shows the notch's family");
        let style = crate::panels::character::font_field_style(&app).map(|style| style.font_family);
        assert_eq!(style.as_deref(), Some(family), "the Style menu lists the styles of {family}");
        let families = story_families(&app, &[a, b]);
        assert_eq!(not_in(&families[start..len], family), Vec::<usize>::new(), "{family} previews on the whole range");
        assert_eq!(not_in(&families[..start], "Source Sans 3"), Vec::<usize>::new(), "{family} leaves the characters before the range");
        assert_eq!(not_in(&families[len..], "Source Sans 3"), Vec::<usize>::new(), "{family} leaves the characters after the range");
        if family == "JetBrains Mono" {
            assert!(frame_text(&app, a).len() <= start, "the first notch moves the range on to the next frame");
        }
    }
    panel.advance(1.0);
    panel.frame();
    panel.frame();
    let mut app = panel.app();
    assert!(!app.session.in_interaction(), "the run ends once the wheel rests");
    assert_eq!(steps(&app), before + 1, "the run is one undo step");
    let families = story_families(&app, &[a, b]);
    assert_eq!(not_in(&families[start..len], "Source Serif 4"), Vec::<usize>::new(), "the run sets the last family on the whole range");
    assert_eq!(not_in(&families[..start], "Source Sans 3"), Vec::<usize>::new(), "the run leaves the characters before the range");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(not_in(&story_families(&app, &[a, b])[start..len], "Inter"), Vec::<usize>::new(), "one undo takes the run back");
}

/// A wheel run over the family field while typing is in progress previews and sets the family on the whole
/// selected range, the characters just typed included, with Real-time Drawing on and with it off. The
/// picker's sample reads the typed characters before the run starts.
#[test]
fn a_wheel_run_during_typing_reaches_the_typed_characters() {
    for real_time in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("prefs.set", json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Ab", "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.select_tool("type");
        app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
        let mut app = crate::testing::windowed(app);
        let ctx = app.ui_ctx.clone().unwrap();
        // The keymap builds in the first pass.
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
        crate::tests::synthetic::key_frame(&mut app, &ctx, vec![egui::Event::Text("Cd".into())]);
        assert_eq!(app.session.tool_options()["typing"], json!(true), "the typing is in progress");
        assert_eq!(frame_text(&app, id), "AbCd", "the document holds the typing (real-time drawing {real_time})");
        app.session.set_tool_option("select", &json!({"start": 0, "end": 4}));
        assert_eq!(sample_text(&app).as_deref(), Some("AbCd"), "the sample reads the typed characters (real-time drawing {real_time})");
        let gesture = GestureId::new(1);
        apply_family(&mut app, EditEvent::begin(gesture, Mixed::Same("Source Sans 3".into()), "Font Family".into(), None), None);
        apply_family(&mut app, EditEvent::update(gesture, "JetBrains Mono".to_string()), None);
        assert_eq!(frame_text(&app, id), "AbCd");
        let shown = not_in(&story_families(&app, &[id]), "JetBrains Mono");
        assert_eq!(shown, Vec::<usize>::new(), "the notch previews on every selected character (real-time drawing {real_time})");
        apply_family(&mut app, EditEvent::commit(gesture, Mixed::Same("Source Sans 3".into()), "JetBrains Mono".to_string()), None);
        let kept = not_in(&story_families(&app, &[id]), "JetBrains Mono");
        assert_eq!(kept, Vec::<usize>::new(), "the run commits to every selected character (real-time drawing {real_time})");
    }
}

/// Show samples on white is a Type preference, off by default, saved with the other preferences
/// and passed to the font menus.
#[test]
fn show_samples_on_white_is_a_saved_preference_the_menus_follow() {
    let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
    assert!(!picker_settings(&app).samples_on_white, "off by default");
    assert!(app.run("prefs.set", json!({"key": "fontSamplesOnWhite", "value": 1})).is_err(), "a value that is not a boolean is refused");
    assert!(!app.session.prefs.font_samples_on_white);
    app.run("prefs.set", json!({"key": "fontSamplesOnWhite", "value": true})).unwrap();
    assert!(picker_settings(&app).samples_on_white);
    let saved: vectorcraft_engine::Prefs = serde_json::from_str(&serde_json::to_string(&app.session.prefs).unwrap()).unwrap();
    assert!(saved.font_samples_on_white, "saved and read back");
    let older: vectorcraft_engine::Prefs = serde_json::from_str("{}").unwrap();
    assert!(!older.font_samples_on_white, "preferences saved before it read as off");
}

/// The Contextual Task Bar hangs under the selection, and a live font preview changes the selected type's width: the
/// bar, and the font list open from it, stay where they were while the preview shows, and follow the type again once it ends.
#[test]
fn the_task_bar_holds_its_place_while_a_font_previews() {
    use crate::canvas::task_bar::offered;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    selected_inter(&mut app);
    let view = app.view_mut().unwrap();
    view.rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let before = offered(&mut app).expect("the bar hangs under the selected type").anchor;
    apply_preview(&mut app, owner(), Preview::Shows("Source Serif 4".into()), None);
    let bounds = app.selection_bounds().unwrap();
    assert_ne!(bounds.x1, before[1].x, "the preview resized the type");
    assert_eq!(offered(&mut app).unwrap().anchor, before, "the bar stays under where the type was");
    apply_preview(&mut app, owner(), Preview::Shows("Source Sans 3".into()), None);
    assert_eq!(offered(&mut app).unwrap().anchor, before, "and through the next family's preview");
    apply_preview(&mut app, owner(), Preview::Ended, None);
    assert_eq!(offered(&mut app).unwrap().anchor, before, "the type is back as it was");
    apply_family(&mut app, set("Inter", "Source Serif 4"), None);
    assert_ne!(offered(&mut app).unwrap().anchor, before, "a pick moves the bar with the type");
}
