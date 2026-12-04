//! The app's interface font stack: the craft faces it embeds (Japanese, Georgian, Devanagari,
//! Gujarati), JetBrains Mono for monospace, and the framework's loader for every other script.
//! The stack is installed once by the shell (`embed::install`).

use std::sync::Arc;

use craft::ui::fonts::{Family, I18nScripts, SEMIBOLD, UiFonts};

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

/// Turns font hinting off for all text `ctx` draws, in both themes. With hinting on, egui hints a TrueType face that
/// has no hinting instructions (no `fpgm`, no `prep` and no glyph instructions) with skrifa 0.44's automatic hinter,
/// whose blue-zone search never ends for some glyphs, such as a tall narrow Hebrew letter, so the font list stops
/// responding when a row draws such a face. The font list and the samples get their faces through craft-libs, which
/// sets no hinting option per face, so the switch covers every face of the context. Hinting stays off until the
/// skrifa blue-zone exit (storytold/craft-libs#5222) is in the build; the craft-libs pin that brings it removes this
/// function and its call.
pub(crate) fn hinting_off(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| style.visuals.text_options.font_hinting = false);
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

    #[test]
    fn japanese_renders_with_the_craft_fonts_without_installed_fonts() {
        if !embeds("Jpan") {
            eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            return;
        }
        assert_covers(&ui_fonts().stack(), [Sample::new("ja", "japanese", JAPANESE)]);
    }

    #[test]
    fn the_ui_works_without_the_craft_fonts() {
        let stack = UiFonts::new(&I18nScripts).stack();
        let family = FontRef::proportional();
        assert!(missing_glyphs(&stack, &family, [Sample::new("en", "latin", "Layer 1")], false).is_empty());
        assert!(!missing_glyphs(&stack, &family, [Sample::new("ja", "japanese", JAPANESE)], false).is_empty());
    }
}
