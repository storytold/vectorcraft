//! The app's interface font stack: the craft faces it embeds (Japanese, Georgian, Devanagari,
//! Gujarati, Hebrew), JetBrains Mono for monospace, and the framework's loader for every other script.
//! The shell installs the stack at startup and refreshes it when the interface language changes.

use std::sync::Arc;

use craft::ui::fonts::{Family, FontFetcher, I18nScripts, SEMIBOLD, UiFonts};

use crate::i18n::{Lang, LangExt};

/// The interface fonts configuration. Characters no face covers are looked up in the installed
/// system fonts on native; the web build has the faces its server offers instead.
pub fn ui_fonts() -> UiFonts<'static> {
    let fonts =
        UiFonts::new(&I18nScripts).craft_faces(vectorcraft_text::CRAFT_FONTS).family(Family::monospace()).family(Family::named(SEMIBOLD).weight(600));
    #[cfg(not(target_arch = "wasm32"))]
    {
        fonts.on_demand(Arc::new(craft::ui::fonts::SystemCandidates))
    }
    #[cfg(target_arch = "wasm32")]
    {
        // The fetcher (`BrowserFetcher`) lives in the web app and is added by the web shell's install.
        fonts.on_demand(Arc::new(craft::ui::fonts::NoCandidates)).served_faces(vectorcraft_text::SERVED_FONTS)
    }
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

#[cfg(test)]
mod tests {
    use craft::ui::fonts::{FontRef, Sample, UiFonts, assert_covers, missing_glyphs};

    use super::*;

    const HINDI: &str = "हिन्दी क्षि त्रि क्रि प्रिंट फ़ाइल लेयर RGB 123";
    const JAPANESE: &str = "日本語の文字";

    fn embeds(script: &str) -> bool {
        vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script(script))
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

    /// A saved `he` preference draws the interface in Hebrew, and the craft face for Hebrew (Noto
    /// Sans Hebrew) draws every Hebrew character of the Hebrew catalog on its own, without installed
    /// fonts.
    #[test]
    fn hebrew_ui_draws_with_the_craft_hebrew_face() {
        if !embeds("Hebr") {
            eprintln!("skipped: built without craft-fonts, or one without a Hebrew face");
            return;
        }
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.prefs.interface_language = "he".into();
        let he = app.ui_language();
        assert_eq!(he.code(), "he");
        let label = crate::i18n::tr(he, "Layers");
        assert_eq!(label, "שכבות");
        let faces: Vec<_> = vectorcraft_text::CRAFT_FONTS.iter().filter(|f| f.has_script("Hebr")).copied().collect();
        assert!(faces.iter().any(|f| f.family == "Noto Sans Hebrew"), "{:?}", faces.iter().map(|f| f.family).collect::<Vec<_>>());
        let hebrew: String = include_str!("i18n/he.tsv").chars().filter(|c| ('\u{0590}'..='\u{05FF}').contains(c)).collect();
        assert!(!hebrew.is_empty());
        let stack = UiFonts::new(&I18nScripts).craft_faces(&faces).stack();
        assert_covers(&stack, [Sample::new("he", "label", label), Sample::new("he", "he.tsv", &hebrew)]);
    }

    /// The face the web serves for Hebrew (a `demand` line of `crates/text/web-fonts.txt`) draws
    /// every Hebrew character of the Hebrew catalog on its own, as on the web, which has no other
    /// Hebrew face.
    #[test]
    fn web_hebrew_face_covers_the_hebrew_catalog() {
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
        let hebrew: String = include_str!("i18n/he.tsv").chars().filter(|c| ('\u{0590}'..='\u{05FF}').contains(c)).collect();
        assert!(!hebrew.is_empty());
        assert_covers(&UiFonts::new(&I18nScripts).craft_faces(&served).stack(), [Sample::new("he", "he.tsv", &hebrew)]);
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
