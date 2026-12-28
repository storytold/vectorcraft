//! The font picker's glue: previews, picks, recents and the saved preferences.

use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_text::FontDb;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/font_menu.rs");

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
