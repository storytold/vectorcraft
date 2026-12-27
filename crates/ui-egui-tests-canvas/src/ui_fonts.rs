use craft::ui::fonts::{EmbeddedFace, I18nScripts, ServedFace};
use vectorcraft_ui_egui::configure_ui_fonts;

mod tests {
    use craft::ui::fonts::{FontRef, Sample, UiFonts, assert_covers, missing_glyphs};
    use vectorcraft_text::craft_fonts::with_bytes;

    use super::*;

    include!("../../ui-egui/src/tests/support/ui_fonts/tests.rs");

    /// The web serves a Lao face on demand (a `demand` line of `crates/text/web-fonts.txt`), and it
    /// draws Lao letters, vowels and tone marks on its own.
    #[test]
    fn web_lao_face_draws_lao_text() {
        if !embeds("Laoo") {
            eprintln!("skipped: built without craft-fonts, or one without a Lao face");
            return;
        }
        let served: Vec<_> = vectorcraft_text::CRAFT_FONTS
            .iter()
            .filter(|f| {
                vectorcraft_text::WEB_FONTS.iter().any(|w| w.demand && w.scripts.contains(&"Laoo") && w.family == f.family && w.style == f.style)
            })
            .map(with_bytes)
            .collect();
        assert!(!served.is_empty(), "the web serves a Lao face (a `demand` line of web-fonts.txt)");
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("lo", "Lao", "ພາສາລາວ ເປີດ ບັນທຶກ ໄຟລ໌")]);
    }

    /// The web serves a Hebrew face on demand (a `demand` line of `crates/text/web-fonts.txt`), and it
    /// draws Hebrew letters, final forms and points on its own, as on the web, which has no other
    /// Hebrew face.
    #[test]
    fn web_hebrew_face_draws_hebrew_text() {
        if !embeds("Hebr") {
            eprintln!("skipped: built without craft-fonts, or one without a Hebrew face");
            return;
        }
        let served: Vec<_> = vectorcraft_text::CRAFT_FONTS
            .iter()
            .filter(|f| {
                vectorcraft_text::WEB_FONTS.iter().any(|w| w.demand && w.scripts.contains(&"Hebr") && w.family == f.family && w.style == f.style)
            })
            .map(with_bytes)
            .collect();
        assert!(!served.is_empty(), "the web serves a Hebrew face (a `demand` line of web-fonts.txt)");
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("he", "Hebrew", HEBREW)]);
    }

    /// Beside the compiled-in Japanese face, a Chinese interface fetches the served Chinese face at
    /// once. A Japanese or an English one does not, and asks for it only when its text has a
    /// character that the Japanese face lacks.
    #[test]
    fn the_served_chinese_face_is_fetched_for_a_chinese_interface_only() {
        // U+4E00 to U+9FFF: the start, then the length less one, each as unsigned LEB128.
        const CJK_IDEOGRAPHS: &[u8] = &[0x80, 0x9C, 0x01, 0xFF, 0xA3, 0x01];
        let japanese = EmbeddedFace::new("Test Gothic", "Regular", &["Jpan", "Latn"], &[]);
        let served = [ServedFace {
            family: "Test CJK SC",
            style: "Regular",
            scripts: &["Hans", "Latn"],
            index: 0,
            url: "test://chinese",
            size: 0,
            integrity: "",
            coverage: CJK_IDEOGRAPHS,
        }];
        let at_once = |code: &str| {
            let stack = UiFonts::new(&I18nScripts).ui_language(code).craft_faces(&[japanese]).served_faces(&served).stack();
            stack.ui_downloads().iter().map(|f| f.url).collect::<Vec<_>>()
        };
        for code in ["zh-hans", "zh-hant"] {
            assert_eq!(at_once(code), ["test://chinese"], "{code}");
        }
        for code in ["ja", "en"] {
            assert!(at_once(code).is_empty(), "{code}");
        }
        let english = UiFonts::new(&I18nScripts).ui_language("en").craft_faces(&[japanese]).served_faces(&served).stack();
        let for_char = |c| english.downloads_for(&FontRef::proportional(), c).len();
        assert_eq!((for_char('简'), for_char('A')), (1, 0));
    }

    #[test]
    fn han_fonts_follow_the_interface_language() {
        if !embeds("Hans") || !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.session.prefs.interface_language = "zh-hans".into();
        configure_ui_fonts(&ctx, app.ui_language(), None).install(&ctx);

        for (language, preferred, alternate) in [
            (None, "Noto Sans CJK SC", "BIZ UDPGothic"),
            (Some("ja"), "BIZ UDPGothic", "Noto Sans CJK SC"),
            (Some("zh-hans"), "Noto Sans CJK SC", "BIZ UDPGothic"),
        ] {
            if let Some(language) = language {
                crate::menus::run_ui_command(&mut app, "app.language", &serde_json::json!({"lang": language})).unwrap().unwrap();
            }
            crate::testing::part_frame(&mut app, &ctx, egui::RawInput::default(), |_, ui| {
                ui.ctx().fonts(|fonts| {
                    let chain = &fonts.definitions().families[&egui::FontFamily::Proportional];
                    let index = |family: &str| chain.iter().position(|face| face.starts_with(family));
                    let first = index(preferred).unwrap_or_else(|| panic!("missing {preferred} in {chain:?}"));
                    // A face that is still packed is asked for after the listed ones.
                    assert!(index(alternate).is_none_or(|other| first < other), "expected {preferred} before {alternate} in {chain:?}");
                });
            });
        }
    }

    #[test]
    fn the_ui_works_without_the_craft_fonts() {
        let stack = UiFonts::new(&I18nScripts).stack();
        let family = FontRef::proportional();
        assert!(missing_glyphs(&stack, &family, [Sample::new("en", "latin", "Layer 1")], false).is_empty());
        assert!(!missing_glyphs(&stack, &family, [Sample::new("ja", "japanese", JAPANESE)], false).is_empty());
    }
}
