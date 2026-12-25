//! The app's interface font stack: the craft faces it embeds (Japanese, Georgian, Devanagari,
//! Gujarati), JetBrains Mono for monospace, the bundled Inter for the letters and symbols the
//! framework's Inter subset leaves out, and the framework's loader for every other script.
//! The shell installs the stack at startup and refreshes it when the interface language changes.

use std::sync::Arc;

use craft::ui::fonts::{EmbeddedFace, Family, FontFetcher, I18nScripts, SEMIBOLD, ServedFace, UiFonts};

use crate::i18n::{Lang, LangExt};

/// The interface fonts configuration. Characters no face covers are looked up in the installed
/// system fonts on native; the web build has the faces its server offers instead.
pub fn ui_fonts() -> UiFonts<'static> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        embedded_fonts(&vectorcraft_text::CRAFT_FONTS).on_demand(Arc::new(craft::ui::fonts::SystemCandidates))
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_fonts(&vectorcraft_text::CRAFT_FONTS, vectorcraft_text::SERVED_FONTS)
    }
}

/// The families the interface draws in, with the faces of the build: the bundled Inter and `craft`.
fn embedded_fonts(craft: &[EmbeddedFace]) -> UiFonts<'static> {
    UiFonts::new(&I18nScripts)
        .craft_faces(&vectorcraft_text::INTERFACE_FACES)
        .craft_faces(craft)
        .family(Family::monospace())
        .family(Family::named(SEMIBOLD).weight(600))
}

/// The web build's stack: the compiled-in `craft` faces and the `served` ones its server offers.
/// The small face for the language names comes last, so that it never takes the place of a served
/// face: it only keeps the language names from asking for one. The fetcher (`BrowserFetcher`) lives
/// in the web app and is added by the web shell's install.
#[cfg(any(test, target_arch = "wasm32"))]
fn web_fonts(craft: &[EmbeddedFace], served: &[ServedFace]) -> UiFonts<'static> {
    embedded_fonts(craft).on_demand(Arc::new(craft::ui::fonts::NoCandidates)).served_faces(served).craft_faces(vectorcraft_text::LANGUAGE_NAME_FACES)
}

#[derive(Clone)]
struct FontSelection {
    language: Lang,
    fetcher: Option<Arc<dyn FontFetcher>>,
}

impl FontSelection {
    fn fonts(&self) -> UiFonts<'static> {
        let fonts = ui_fonts().ui_language(self.language.code());
        match &self.fetcher {
            Some(fetcher) => fonts.fetcher(Arc::clone(fetcher)),
            None => fonts,
        }
    }
}

fn font_selection_id() -> egui::Id {
    egui::Id::unique("vectorcraft-interface-font-selection")
}

/// Builds the shell's initial font configuration and keeps its language and font fetcher with
/// this context so they can be reused when the interface language changes.
pub fn configure_ui_fonts(ctx: &egui::Context, language: Lang, fetcher: Option<Arc<dyn FontFetcher>>) -> UiFonts<'static> {
    if fetcher.is_some() {
        crate::i18n::new_face_context();
    }
    let selection = FontSelection { language, fetcher };
    let fonts = selection.fonts();
    ctx.data_mut(|data| data.insert_temp(font_selection_id(), Some(selection)));
    fonts
}

pub(crate) fn follow_language(ctx: &egui::Context, language: Lang) {
    let changed = ctx.data_mut(|data| {
        let selection = data.get_temp_mut_or_default::<Option<FontSelection>>(font_selection_id()).as_mut()?;
        if selection.language == language {
            return None;
        }
        selection.language = language;
        Some(selection.clone())
    });
    if let Some(selection) = changed {
        selection.fonts().install(ctx);
    }
}

/// Request failed languages' glyphs without drawing them. When the loader's retry timer forgets
/// missing glyphs and requests a frame, these glyph requests start the next fetch independently of
/// the displayed language, document contents and picker options.
pub(crate) fn retry_failed_languages(ctx: &egui::Context, served: &[ServedFace]) {
    let texts = crate::i18n::retry_language_texts(served);
    if texts.is_empty() {
        return;
    }
    ctx.fonts_mut(|fonts| {
        let font = egui::FontId::default();
        for c in texts.iter().flat_map(|text| text.chars()) {
            let _ = fonts.has_glyph(&font, c);
        }
    });
}

/// The interface's font stack as a build without craft-fonts has it.
#[cfg(test)]
pub(crate) fn stack_without_craft_fonts() -> craft::ui::fonts::Stack {
    let mut stack = ui_fonts().stack();
    for face in vectorcraft_text::CRAFT_FONTS.iter() {
        stack.remove(&face.name());
    }
    stack
}

#[cfg(test)]
mod tests {
    use craft::ui::fonts::{FontRef, Sample, UiFonts, assert_covers, missing_glyphs};

    use super::*;

    /// A blank English interface still asks the provider for the hidden language after each
    /// retry wake, and stops asking once the face has loaded.
    #[test]
    fn failed_language_retries_without_visible_text() {
        use std::sync::Mutex;
        const URL: &str = "test://retry-hidden-gujarati";
        const ARABIC: &str = "test://retry-hidden-arabic";
        let served = [
            ServedFace { family: "Test Gujarati", style: "Regular", scripts: &["Gujr"], index: 0, url: URL, size: 0, integrity: "", coverage: &[] },
            ServedFace { family: "Test Arabic", style: "Regular", scripts: &["Arab"], index: 0, url: ARABIC, size: 0, integrity: "", coverage: &[] },
        ];
        let ctx = egui::Context::default();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let provider = Arc::new(move |request: &egui::FallbackRequest<'_>| {
            recorded.lock().unwrap().push(request.cluster.to_string());
            None
        });
        ctx.add_font_provider(provider.clone());
        let measure = || {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| retry_failed_languages(ui.ctx(), &served));
            output.textures_delta.clear();
        };
        measure();
        assert!(requests.lock().unwrap().is_empty(), "no failure needs a retry");
        crate::i18n::note_served_face(URL, false);
        crate::i18n::note_served_face(ARABIC, false);
        for _ in 0..2 {
            requests.lock().unwrap().clear();
            // The loader's timer reloads providers before requesting the next frame.
            ctx.set_font_providers(vec![provider.clone()]);
            measure();
            assert!(requests.lock().unwrap().iter().any(|s| s.chars().any(|c| ('\u{0a80}'..='\u{0aff}').contains(&c))));
            assert!(requests.lock().unwrap().iter().any(|s| s.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c))));
            crate::i18n::note_served_face(URL, false);
        }
        crate::i18n::note_served_face(URL, true);
        requests.lock().unwrap().clear();
        ctx.set_font_providers(vec![provider.clone()]);
        measure();
        assert!(!requests.lock().unwrap().iter().any(|s| s.chars().any(|c| ('\u{0a80}'..='\u{0aff}').contains(&c))));
        assert!(requests.lock().unwrap().iter().any(|s| s.chars().any(|c| ('\u{0600}'..='\u{06ff}').contains(&c))));
        crate::i18n::note_served_face(ARABIC, true);
        requests.lock().unwrap().clear();
        ctx.set_font_providers(vec![provider]);
        measure();
        assert!(requests.lock().unwrap().is_empty(), "a loaded face needs no retry");
    }

    const HINDI: &str = "हिन्दी क्षि त्रि क्रि प्रिंट फ़ाइल लेयर RGB 123";
    const JAPANESE: &str = "日本語の文字";
    /// Every Hebrew-block character the Hebrew interface strings use (letters with their final
    /// forms, maqaf, geresh and gershayim), in words, plus a word with points.
    const HEBREW: &str = "עברית קובץ שכבות גזור הדבק ־ ט״ו צ׳ ךםןףץ אבגדהוזחטיכלמנסעפצקרשת שָׁלוֹם";

    fn embeds(script: &str) -> bool {
        vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script(script))
    }

    /// The names that the bundled Source Sans 3 gives its stylistic sets, which the Glyphs and OpenType
    /// panels list as the font gives them ("Serifed I (▲ i)"), draw in every weight of the interface
    /// without installed fonts, in a build without craft-fonts too.
    #[test]
    fn the_ui_draws_the_bundled_fonts_stylistic_set_names() {
        let face = vectorcraft_text::FontDb::global().face("Source Sans 3", "Regular").expect("the bundled Source Sans 3");
        let names: Vec<String> = face.stylistic_sets().into_iter().filter_map(|set| set.name).collect();
        assert!(names.iter().any(|name| name.contains('▲')) && names.iter().any(|name| name.contains('▼')), "{names:?}");
        let stack = stack_without_craft_fonts();
        for family in [FontRef::proportional(), FontRef::named(SEMIBOLD)] {
            let missing = missing_glyphs(&stack, &family, names.iter().map(|name| Sample::new("en", "stylistic set", name)), false);
            assert!(missing.is_empty(), "{family:?}: {missing:?}");
        }
    }

    #[test]
    fn hindi_ui_covers_devanagari_from_the_craft_faces() {
        if !embeds("Deva") {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        assert_covers(&ui_fonts().stack(), [Sample::new("hi", "hindi", HINDI)]);
    }

    /// The face the web serves for Gujarati (a `demand` line of `crates/text/web-fonts.txt`) draws
    /// every Gujarati character of the Gujarati catalog on its own, as on the web, which has no
    /// other Gujarati face.
    #[test]
    fn web_gujarati_face_covers_the_gujarati_catalog() {
        if !embeds("Gujr") {
            eprintln!("skipped: built without craft-fonts, or one without a Gujarati face");
            return;
        }
        let served: Vec<_> = vectorcraft_text::CRAFT_FONTS
            .iter()
            .filter(|f| {
                vectorcraft_text::WEB_FONTS.iter().any(|w| w.demand && w.scripts.contains(&"Gujr") && w.family == f.family && w.style == f.style)
            })
            .copied()
            .collect();
        assert!(!served.is_empty(), "the web serves a Gujarati face (a `demand` line of web-fonts.txt)");
        let gujarati: String = include_str!("i18n/gu.tsv").chars().filter(|c| ('\u{0A80}'..='\u{0AFF}').contains(c)).collect();
        assert!(!gujarati.is_empty());
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("gu", "gu.tsv", &gujarati)]);
    }

    /// Noto Sans Arabic, which craft-fonts embeds on the desktop and the web loads at startup (a
    /// `startup` line of `crates/text/web-fonts.txt`), draws every Arabic-script character of the
    /// Persian catalog on its own, and the Persian interface's stack draws them without installed fonts.
    #[test]
    fn persian_ui_draws_the_persian_catalog_with_noto_sans_arabic() {
        if !embeds("Arab") {
            eprintln!("skipped: built without craft-fonts, or one without an Arabic face");
            return;
        }
        let arabic: Vec<_> = vectorcraft_text::CRAFT_FONTS.iter().filter(|f| f.family == "Noto Sans Arabic").copied().collect();
        assert!(!arabic.is_empty(), "craft-fonts has Noto Sans Arabic");
        assert!(vectorcraft_text::WEB_FONTS.iter().any(|w| w.startup && w.family == "Noto Sans Arabic"), "the web loads it at startup");
        let persian: std::collections::BTreeSet<char> =
            include_str!("i18n/fa.tsv").chars().filter(|c| ('\u{0600}'..='\u{06FF}').contains(c)).collect();
        let persian: String = persian.into_iter().collect();
        assert!(persian.contains('پ') && persian.contains('ی') && persian.contains('ک'), "{persian}");
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&arabic).stack(), [Sample::new("fa", "fa.tsv", &persian)]);
        assert_covers(&ui_fonts().ui_language("fa").stack(), [Sample::new("fa", "fa.tsv", &persian)]);
    }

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
            .copied()
            .collect();
        assert!(!served.is_empty(), "the web serves a Lao face (a `demand` line of web-fonts.txt)");
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("lo", "Lao", "ພາສາລາວ ເປີດ ບັນທຶກ ໄຟລ໌")]);
    }

    /// With the interface in Hebrew, the desktop stack draws Hebrew with the craft faces alone: no
    /// installed font is looked up for it.
    #[test]
    fn hebrew_ui_draws_hebrew_with_the_craft_faces() {
        if !embeds("Hebr") {
            eprintln!("skipped: built without craft-fonts, or one without a Hebrew face");
            return;
        }
        let stack = ui_fonts().ui_language("he").stack();
        assert!(stack.covers_language("he", false));
        assert_covers(&stack, [Sample::new("he", "Hebrew", HEBREW)]);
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
            .copied()
            .collect();
        assert!(!served.is_empty(), "the web serves a Hebrew face (a `demand` line of web-fonts.txt)");
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("he", "Hebrew", HEBREW)]);
    }

    /// The web's faces, BIZ UDPGothic Regular (compiled in) and the faces that
    /// `crates/text/web-fonts.txt` serves to the interface, draw every Chinese character and
    /// full-width mark of the two Chinese catalogs.
    #[test]
    fn web_faces_cover_the_chinese_catalogs() {
        if !embeds("Hans") || !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts, or one without a Simplified Chinese face");
            return;
        }
        let web: Vec<_> = vectorcraft_text::CRAFT_FONTS
            .iter()
            .filter(|f| {
                (f.family == "BIZ UDPGothic" && f.style == "Regular")
                    || vectorcraft_text::WEB_FONTS.iter().any(|w| (w.startup || w.demand) && w.family == f.family && w.style == f.style)
            })
            .copied()
            .collect();
        for (code, catalog) in [("zh-hans", include_str!("i18n/zh-hans.tsv")), ("zh-hant", include_str!("i18n/zh-hant.tsv"))] {
            let used: std::collections::BTreeSet<char> = catalog
                .lines()
                .filter(|line| !line.starts_with('#'))
                .filter_map(|line| line.rsplit('\t').next())
                .flat_map(str::chars)
                .filter(|c| *c >= '\u{2E80}')
                .collect();
            let used: String = used.into_iter().collect();
            assert!(used.contains('文'), "{code}: {used}");
            assert_covers(&UiFonts::new(&I18nScripts).ui_language(code).craft_faces(&web).stack(), [Sample::new(code, "catalog", &used)]);
        }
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

    /// The faces the web compiles in, and those it serves to the interface as its build lists them.
    fn web_build_faces() -> (Vec<EmbeddedFace>, Vec<ServedFace>) {
        let faces = &*vectorcraft_text::CRAFT_FONTS;
        let compiled_in = faces.iter().filter(|f| f.family == "BIZ UDPGothic" && f.style == "Regular").copied().collect();
        let served = vectorcraft_text::WEB_FONTS.iter().filter(|w| w.startup || w.demand).filter_map(|w| {
            let face = faces.iter().find(|f| f.family == w.family && f.style == w.style)?;
            Some(ServedFace {
                family: face.family,
                style: face.style,
                scripts: face.scripts,
                index: face.index,
                url: w.url,
                size: face.bytes.len() as u64,
                integrity: w.integrity,
                coverage: craft_fonts_build::coverage::of_face(face.bytes, face.index)?.leak(),
            })
        });
        (compiled_in, served.collect())
    }

    /// The first served face that each character of `text` without an installed glyph asks for, with
    /// `None` for one that no served face has.
    fn asked_for<'s>(stack: &'s craft::ui::fonts::Stack, family: &FontRef, text: &str) -> Vec<(char, Option<&'s ServedFace>)> {
        let missing = missing_glyphs(stack, family, [Sample::new("en", "text", text)], false);
        missing.into_iter().map(|m| (m.character, stack.downloads_for(family, m.character).first().copied())).collect()
    }

    /// Preferences › User Interface and the Language menu list every language by its own name. In an
    /// English interface on the web that asks for no face of a megabyte or more, and every name is
    /// drawn once the small faces it does ask for have arrived.
    #[test]
    fn listing_the_languages_on_the_web_asks_for_no_large_face() {
        if !embeds("Hans") || !embeds("Hang") || !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts, or one without a Chinese or Korean face");
            return;
        }
        let (compiled_in, served) = web_build_faces();
        let stack = web_fonts(&compiled_in, &served).ui_language("en").stack();
        assert!(stack.ui_downloads().is_empty(), "an English interface fetches nothing at once");
        let names: String = Lang::for_picker().into_iter().map(LangExt::name).collect();
        assert!(names.contains("简体中文") && names.contains("한국어"), "{names}");
        for family in [FontRef::proportional(), FontRef::named(SEMIBOLD)] {
            for (c, face) in asked_for(&stack, &family, &names) {
                let face = face.unwrap_or_else(|| panic!("{family:?}: no face draws {c}"));
                assert!(face.size < 1 << 20, "{family:?}: {c} fetches {}, {} bytes", face.name(), face.size);
            }
        }
    }

    /// The small face for the language names stands in for no other text: a Chinese or Korean
    /// interface still fetches its own face at once and draws with it first, and in an English
    /// interface any other Chinese or Korean text asks for that face, as retrying a failed one does.
    #[test]
    fn the_language_name_face_replaces_no_served_face() {
        if !embeds("Hans") || !embeds("Hang") || !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts, or one without a Chinese or Korean face");
            return;
        }
        let (compiled_in, served) = web_build_faces();
        let [names_face] = vectorcraft_text::LANGUAGE_NAME_FACES else { panic!("the build cuts one face for the language names") };
        let english = web_fonts(&compiled_in, &served).ui_language("en").stack();
        for (code, face) in [("zh-hans", "Noto Sans CJK SC"), ("zh-hant", "Noto Sans CJK SC"), ("ko", "NanumGothic")] {
            let stack = web_fonts(&compiled_in, &served).ui_language(code).stack();
            assert!(stack.ui_downloads().iter().any(|f| f.family == face), "{code}: {:?}", stack.ui_downloads());
            for stack in [&stack, &english] {
                let chain = stack.chain(&FontRef::proportional());
                let place = |name: &str| chain.iter().position(|f| f.starts_with(name)).unwrap_or_else(|| panic!("{code}: no {name} in {chain:?}"));
                assert!(place(&format!("{face} Regular")) < place(names_face.family), "{code}: {chain:?}");
            }
            let lang = Lang::for_picker().into_iter().find(|l| LangExt::code(*l) == code).unwrap();
            let probe = crate::i18n::retry_text(lang);
            let asked: Vec<_> = asked_for(&english, &FontRef::proportional(), probe).into_iter().map(|(_, f)| f.map(|f| f.family)).collect();
            assert_eq!(asked, [Some(face)], "{code}: {probe}");
        }
    }

    #[test]
    fn japanese_renders_with_the_craft_fonts_without_installed_fonts() {
        if !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        assert_covers(&ui_fonts().stack(), [Sample::new("ja", "japanese", JAPANESE)]);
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
                    let index = |family: &str| {
                        chain.iter().position(|face| face.starts_with(family)).unwrap_or_else(|| panic!("missing {family} in {chain:?}"))
                    };
                    assert!(index(preferred) < index(alternate), "expected {preferred} before {alternate} in {chain:?}");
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
