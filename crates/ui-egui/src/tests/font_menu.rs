//! The font picker's glue: previews, picks, recents and the saved preferences.

use craft::behavior::{EditEvent, GestureId, Mixed, Preview};
use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_text::FontDb;

use crate::VectorcraftApp;
use crate::font_menu::{
    PickerHold, apply_family, apply_preview, end_previews, family_picker, family_sets, hold, picker_settings, sample_text, selected_text,
};

/// The owner every test preview is made by.
fn owner() -> egui::Id {
    egui::Id::unique("font-test")
}

/// A pick of `after` over `before`, as the picker raises it.
fn set(before: &str, after: &str) -> EditEvent<String> {
    EditEvent::set(Mixed::Same(before.to_string()), after.to_string(), "Font Family".into(), None)
}

/// The family of the first run of the type `id`.
fn font_of(app: &VectorcraftApp, id: u64) -> String {
    first_style(app, id).font_family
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
    apply_family(&mut app, set("Inter", "Source Serif 4"), None);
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

/// A font that no character takes is not a recent font: the text has it already, or Missing Glyph Protection keeps
/// every letter in its font. A font chosen for empty text is one, since the text is then typed in it, and so is one
/// that draws the capitals of All Caps. New type records a font when its family changes.
#[test]
fn a_font_no_character_takes_is_not_recent() {
    const SHORT: &str = "Recent Fonts Without Letters 5207";
    let outline = craft_geom::Shape::to_path(&craft_geom::Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    let info = vectorcraft_text::FileFontInfo { family: SHORT.into(), style: "Regular".into(), ..Default::default() };
    let glyphs = ['7', 'Q', ' '].map(|ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 500.0 });
    FontDb::global().add_font(vectorcraft_text::build_file_font(&info, &glyphs).expect("the test font builds"));

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    // A private use character that neither font has, and a zero-width space.
    let text = "no letters\nhere\u{200b} \u{f8a7}";
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": text, "font": "Inter"})).unwrap()["id"].clone();
    let empty = app.run("text.create", json!({"x": 20, "y": 150, "text": "a", "font": "Inter"})).unwrap()["id"].clone();
    app.run("text.setText", json!({"ids": [empty], "text": ""})).unwrap();
    for (command, params) in [
        ("text.setStyle", json!({"ids": [id], "font": SHORT})),
        ("text.setStyle", json!({"ids": [id, empty], "font": SHORT})),
        ("text.setRangeStyle", json!({"id": id, "font": SHORT})),
        ("text.keepFont", json!({"id": id, "font": SHORT})),
        ("text.setStyle", json!({"ids": [id], "font": "Inter"})),
        ("text.setStyle", json!({"ids": [id], "font": "Inter", "style": "Bold"})),
        ("text.setRangeStyle", json!({"id": id, "font": "Inter"})),
        ("text.keepFont", json!({"id": id, "font": "Inter"})),
    ] {
        // Protection leaves the spaces in the new font, so each command starts from text all in Inter.
        app.session.execute("text.setStyle", &json!({"ids": [id, empty], "font": "Inter", "style": "Regular"})).unwrap();
        assert_eq!(app.run(command, params.clone()).unwrap()["fontChanged"], false, "{command} {params}");
        assert!(app.recent_fonts().is_empty(), "{command} {params}: {:?}", app.recent_fonts());
    }

    app.run("text.editRange", json!({"id": id, "start": 0, "end": 0, "insert": "7"})).unwrap();
    assert_eq!(app.run("text.setStyle", json!({"ids": [id], "font": SHORT})).unwrap()["fontChanged"], true);
    assert_eq!(app.recent_fonts(), [SHORT], "one character took it");
    app.run("text.setText", json!({"ids": [id], "text": ""})).unwrap();
    assert_eq!(app.run("text.setRangeStyle", json!({"id": id, "font": "Source Serif 4"})).unwrap()["fontChanged"], true);
    assert_eq!(app.recent_fonts(), ["Source Serif 4", SHORT]);
    assert!(app.run("text.setStyle", json!({"ids": [id], "size": 20})).unwrap().get("fontChanged").is_none(), "no font given");

    app.run("text.setText", json!({"ids": [id], "text": "q-"})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "allCaps": true})).unwrap();
    assert_eq!(app.run("text.setStyle", json!({"ids": [id], "font": SHORT})).unwrap()["fontChanged"], true, "the font draws the capital");
    assert_eq!(app.recent_fonts(), [SHORT, "Source Serif 4"]);

    app.run("select.none", json!({})).unwrap();
    assert_eq!(app.run("text.newTypeStyle", json!({"font": "Inter"})).unwrap()["fontChanged"], true);
    assert_eq!(app.recent_fonts(), ["Inter", SHORT, "Source Serif 4"]);
    app.run("text.newTypeStyle", json!({"font": "JetBrains Mono"})).unwrap();
    app.ui.recent_fonts.clear();
    assert_eq!(app.run("text.newTypeStyle", json!({"font": "JetBrains Mono", "style": "Bold"})).unwrap()["fontChanged"], false);
    assert!(app.recent_fonts().is_empty(), "another style of the same family");
}

/// The steps of a batch, which is also how an action plays, list the fonts that text took, the last step's first. A
/// discarded batch lists none.
#[test]
fn a_batch_lists_the_fonts_its_steps_applied() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let id = app.run("text.create", json!({"x": 20, "y": 50, "text": "Batch", "font": "Inter"})).unwrap()["id"].clone();

    let discarded = json!({"discard": true, "commands": [{"command": "text.setStyle", "params": {"ids": [id], "font": "Source Serif 4"}}]});
    assert_eq!(app.run("command.batch", discarded).unwrap()["results"][0]["fontChanged"], true);
    assert_eq!(font_of(&app, id.as_u64().unwrap()), "Inter");
    assert!(app.recent_fonts().is_empty(), "{:?}", app.recent_fonts());

    let steps = json!({"commands": [
        {"command": "text.setStyle", "params": {"ids": [id], "font": "Source Serif 4"}},
        {"command": "text.keepFont", "params": {"id": id, "font": "JetBrains Mono"}},
        {"command": "text.setRangeStyle", "params": {"id": id, "font": "Inter"}},
        {"command": "text.setStyle", "params": {"ids": [id], "font": "Inter", "style": "Bold"}},
        {"command": "select.none"},
        {"command": "text.newTypeStyle", "params": {"font": "Source Serif 4"}},
    ]});
    let reply = app.run("command.batch", steps).unwrap();
    assert_eq!(reply["results"][3]["fontChanged"], false, "{reply}");
    assert_eq!(app.recent_fonts(), ["Source Serif 4", "Inter", "JetBrains Mono"]);

    app.ui.recent_fonts.clear();
    let unchanged = json!({"commands": [{"command": "text.setStyle", "params": {"ids": [id], "font": "Inter"}}]});
    app.run("command.batch", unchanged).unwrap();
    assert!(app.recent_fonts().is_empty(), "the text is in that font already");

    // A composite font is available only while its document is in front.
    const COMPOSITE: &str = "Recent Fonts Composite 5207";
    let parts = json!({"name": COMPOSITE, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "JetBrains Mono"}}});
    app.run("type.compositeFonts.set", json!({"fonts": [parts]})).unwrap();
    let switches = json!({"commands": [
        {"command": "text.replaceFont", "params": {"from": {"family": "Inter"}, "to": {"family": COMPOSITE}}},
        {"command": "file.new"},
    ]});
    app.run("command.batch", switches).unwrap();
    assert_eq!(FontDb::global().stored_family(COMPOSITE, "Regular"), None);
    assert_eq!(app.recent_fonts(), [COMPOSITE]);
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

/// A face with no hinting instructions draws a sample in a context the app has adopted, as the font list and the
/// font picker draw each family's sample in its own face (a document face of the context): a Hebrew letter that is a
/// bar 20 by 700 thousandths of an em. The context hints text in both themes, so the sample goes through skrifa's
/// automatic hinter, whose long blue-zone search for such a letter ends with the vendored skrifa 0.44 from craft-libs
/// (the `skrifa` entry in the workspace's `[patch.crates-io]`). The face is served to the fixture's context only, so the font database other tests read does not change. The
/// sample is one rasterized glyph from that face. It is drawn on a thread of its own, and the test fails when it has
/// not ended after 300 s.
#[test]
fn a_face_without_hinting_instructions_draws_its_sample() {
    use std::sync::{Arc, Mutex};

    use craft::ui::fonts::{FaceBytes, FaceState};
    use craft::ui::primitives::{ContentPainterCx, DocRun, DocText, FacesCx as _};
    use craft::ui::runtime::env::Env;
    use craft::ui::style::{DataColor, SurfaceKind};
    use craft::ui::testing::Fixture;
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut glyph = FileGlyph { ch: '\u{5d1}', outline: Default::default(), advance: 300.0 };
    glyph.outline.move_to((0.0, 0.0));
    glyph.outline.line_to((0.0, 700.0));
    glyph.outline.line_to((20.0, 700.0));
    glyph.outline.line_to((20.0, 0.0));
    glyph.outline.close_path();
    let info = FileFontInfo { family: "Unhinted Bar".into(), style: "Regular".into(), ..Default::default() };
    let bytes: Arc<[u8]> = Arc::from(build_file_font(&info, &[glyph]).unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let sample = Arc::new(Mutex::new((false, false)));
        let drawn_sample = Arc::clone(&sample);
        let mut fixture = Fixture::new(move |ui| {
            *drawn_sample.lock().unwrap() = (false, false);
            let env = Env::of(ui);
            let cx = ContentPainterCx::new(ui.painter().clone(), &env, SurfaceKind::Panel.ink());
            let state = cx.document_face("font-sample/Unhinted Bar/Regular", || {
                let bytes = Arc::clone(&bytes);
                move || Some(FaceBytes::new(bytes, 0))
            });
            let FaceState::Ready(font) = state else { return };
            let color = DataColor::new(egui::Color32::BLACK);
            let runs = [DocRun::new("\u{5d1}", font, 16.0, color)];
            let layout = cx.layout(&DocText::new(&runs));
            let fixture_has_glyph = layout
                .galley
                .job
                .sections
                .first()
                .is_some_and(|section| ui.ctx().fonts_mut(|fonts| fonts.has_glyph(&section.format.font_id, '\u{5d1}')));
            let mut glyphs = layout.galley.rows.iter().flat_map(|row| row.glyphs.iter());
            let nonempty_glyph =
                glyphs.next().is_some_and(|glyph| glyph.chr == '\u{5d1}' && glyph.uv_rect.size.x > 0.0 && glyph.uv_rect.size.y > 0.0)
                    && glyphs.next().is_none();
            *drawn_sample.lock().unwrap() = (fixture_has_glyph, nonempty_glyph);
            cx.painter.galley(ui.max_rect().min, layout.galley.clone(), color.0);
        });
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.adopt_context(fixture.ctx());
        fixture.settle();
        let texts = fixture.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        let (fixture_has_glyph, nonempty_glyph) = *sample.lock().unwrap();
        let ctx = fixture.ctx();
        let hinting = [
            ctx.global_style().visuals.text_options.font_hinting,
            ctx.style_of(egui::Theme::Light).visuals.text_options.font_hinting,
            ctx.style_of(egui::Theme::Dark).visuals.text_options.font_hinting,
        ];
        tx.send((texts, hinting, fixture_has_glyph, nonempty_glyph)).ok()
    });
    let (texts, [hinting, light_hinting, dark_hinting], fixture_has_glyph, nonempty_glyph) =
        rx.recv_timeout(std::time::Duration::from_secs(300)).unwrap_or_else(|e| panic!("drawing the sample: {e}"));
    assert!(texts.iter().any(|t| t == "\u{5d1}"), "the sample is the letter, in the face: {texts:?}");
    assert!(hinting, "a context the app adopts hints text");
    assert!(light_hinting, "the light theme hints text");
    assert!(dark_hinting, "the dark theme hints text");
    assert!(fixture_has_glyph, "the sample's face maps U+05D1");
    assert!(nonempty_glyph, "the sample is one rasterized glyph for U+05D1");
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
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    // These tests exercise font picking, including system fonts without Latin glyphs. Missing
    // glyph protection would intentionally keep the sample text in its previous font.
    app.run("prefs.set", json!({"key": "missingGlyphProtection", "value": false})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Gagaku", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    if !crate::panel_docking::showing(&app.ui, "character") {
        app.run("window.panel", json!({"panel": "character"})).unwrap();
    }
    id
}

fn first_style(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::CharStyle {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.first_style(),
        _ => panic!("not type"),
    }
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
