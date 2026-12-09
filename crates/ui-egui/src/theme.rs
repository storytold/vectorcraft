//! The user's interface choices (brightness, accent, colour scheme) and how they select the root theme.

use craft::theme::{AppSizes, ModeChoice, Rgba, ThemeId, palettes};
use craft::ui::runtime::env::RootEnv;
use egui::{FontFamily, FontId};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, LazyLock};
use vectorcraft_engine::Prefs;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Brightness {
    Dark,
    #[default]
    MediumDark,
    MediumLight,
    Light,
}

impl Brightness {
    pub const ALL: [Brightness; 4] = [Brightness::Dark, Brightness::MediumDark, Brightness::MediumLight, Brightness::Light];
    pub fn label(self) -> &'static str {
        match self {
            Brightness::Dark => "Dark",
            Brightness::MediumDark => "Medium Dark",
            Brightness::MediumLight => "Medium Light",
            Brightness::Light => "Light",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Brightness::Dark => "dark",
            Brightness::MediumDark => "mediumDark",
            Brightness::MediumLight => "mediumLight",
            Brightness::Light => "light",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id().eq_ignore_ascii_case(s) || b.label().eq_ignore_ascii_case(s))
    }

    fn palette(self) -> palettes::Brightness {
        match self {
            Self::Dark => palettes::Brightness::Dark,
            Self::MediumDark => palettes::Brightness::MediumDark,
            Self::MediumLight => palettes::Brightness::MediumLight,
            Self::Light => palettes::Brightness::Light,
        }
    }
}

/// User Interface › Accent Color: the one colour for what is on, chosen or focused. Coral, the
/// default, is the app icon's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Coral,
    Blue,
    Violet,
    Green,
    Amber,
    Pink,
}

impl Accent {
    pub const ALL: [Accent; 6] = [Accent::Coral, Accent::Blue, Accent::Violet, Accent::Green, Accent::Amber, Accent::Pink];
    pub fn id(self) -> &'static str {
        match self {
            Accent::Coral => "coral",
            Accent::Blue => "blue",
            Accent::Violet => "violet",
            Accent::Green => "green",
            Accent::Amber => "amber",
            Accent::Pink => "pink",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id().eq_ignore_ascii_case(s))
    }
    /// The accent's seed colour (`0xRRGGBB`) on dark panels and on light ones.
    fn seed_hex(self, dark: bool) -> u32 {
        match (self, dark) {
            (Accent::Coral, true) => 0xf06a52,
            (Accent::Coral, false) => 0xd9472f,
            (Accent::Blue, true) => 0x5b96ff,
            (Accent::Blue, false) => 0x2563eb,
            (Accent::Violet, true) => 0xa98bff,
            (Accent::Violet, false) => 0x7146dc,
            (Accent::Green, true) => 0x3fcf8e,
            (Accent::Green, false) => 0x16955a,
            (Accent::Amber, true) => 0xf5b544,
            (Accent::Amber, false) => 0xb06d06,
            (Accent::Pink, true) => 0xf36aa3,
            (Accent::Pink, false) => 0xcc3672,
        }
    }
}

/// Modern remains the default. Classic keeps its built-in theme; Flat and Quiet use the framework's
/// shared palettes and corner scale without changing the app's layout or type sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    Modern,
    Classic,
    Flat,
    Quiet,
}

impl Scheme {
    pub const ALL: [Scheme; 4] = [Scheme::Modern, Scheme::Classic, Scheme::Flat, Scheme::Quiet];
    pub fn id(self) -> &'static str {
        match self {
            Scheme::Modern => "modern",
            Scheme::Classic => "classic",
            Scheme::Flat => "flat",
            Scheme::Quiet => "quiet",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id().eq_ignore_ascii_case(s))
    }
}

/// A built-in theme's id; the ids are constants, so the fallback never shows.
fn theme_id(id: &str) -> ThemeId {
    ThemeId::parse(id).unwrap_or_else(|_| ThemeId::suite_default())
}

/// The root theme the saved interface preferences select: its id, its fixed mode (the four
/// brightness levels decide light or dark, never the system) and the accent seed. Classic, Flat
/// and Quiet keep their own blue; Modern keeps the user's accent.
pub fn root_theme(prefs: &Prefs) -> (ThemeId, ModeChoice, Option<Rgba>) {
    let brightness = Brightness::parse(&prefs.ui_brightness).unwrap_or_default();
    let accent = Accent::parse(&prefs.ui_accent).unwrap_or_default();
    let scheme = Scheme::parse(&prefs.ui_color_scheme).unwrap_or_default();
    let dark = matches!(brightness, Brightness::Dark | Brightness::MediumDark);
    let mode = if dark { ModeChoice::Dark } else { ModeChoice::Light };
    match scheme {
        Scheme::Flat => (palettes::definition(palettes::Scheme::Flat, brightness.palette()).id.clone(), mode, None),
        Scheme::Quiet => (palettes::definition(palettes::Scheme::Quiet, brightness.palette()).id.clone(), mode, None),
        Scheme::Classic => {
            let id = match brightness {
                Brightness::MediumDark => "craft.artcraft",
                Brightness::MediumLight => "craft.pro-light-gray",
                Brightness::Dark | Brightness::Light => "craft.pro",
            };
            (theme_id(id), mode, None)
        }
        Scheme::Modern => {
            let id = match brightness {
                Brightness::Dark | Brightness::Light => "craft.vectorcraft-modern",
                Brightness::MediumDark | Brightness::MediumLight => "craft.vectorcraft-modern-medium",
            };
            let seed = (accent != Accent::Coral).then(|| {
                let h = accent.seed_hex(dark);
                Rgba::rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
            });
            (theme_id(id), mode, seed)
        }
    }
}

/// Register the shared definition after the app's root values; built-in schemes keep that root.
pub(crate) fn apply_scheme(root: RootEnv, prefs: &Prefs) -> RootEnv {
    let scheme = match Scheme::parse(&prefs.ui_color_scheme).unwrap_or_default() {
        Scheme::Modern | Scheme::Classic => return root,
        Scheme::Flat => palettes::Scheme::Flat,
        Scheme::Quiet => palettes::Scheme::Quiet,
    };
    let brightness = Brightness::parse(&prefs.ui_brightness).unwrap_or_default();
    let mut root = root.library_theme(palettes::definition(scheme, brightness.palette()));
    root.sizes = palette_sizes(scheme);
    root
}

/// The token cache compares sizes by identity. Overlay only the shared corners, once per scheme.
fn palette_sizes(scheme: palettes::Scheme) -> Arc<AppSizes> {
    fn build(scheme: palettes::Scheme) -> Arc<AppSizes> {
        let mut sizes = (*app_sizes()).clone();
        palettes::apply_corners(scheme, &mut sizes);
        Arc::new(sizes)
    }
    static FLAT: LazyLock<Arc<AppSizes>> = LazyLock::new(|| build(palettes::Scheme::Flat));
    static QUIET: LazyLock<Arc<AppSizes>> = LazyLock::new(|| build(palettes::Scheme::Quiet));
    Arc::clone(match scheme {
        palettes::Scheme::Flat => &FLAT,
        palettes::Scheme::Quiet => &QUIET,
    })
}

/// The app's sizes over the framework's size sets (`sizes.json`): push buttons have the app's 4-point corners
/// where the sets give pills, the Home title is 24-point on a 29-point line (its nominal 26 points on 32 at the 92%
/// the body type below is set at) with a 36-point call to action, 28-point New and Open with 16
/// points beside their labels and 24-point link rows. Icons draw their lines 1/16 of their side wide (1.5 units on
/// the 24-unit icon grid), so a 16-point glyph has 1-point lines: one pixel at 1x and two at 2x. Home's margin and the
/// gaps between its title, actions, sections, headings and links are the framework's page tokens, which follow its spacing scale (`space.gap.*`). The compact set
/// takes the reference app's metrics:
/// 26-point fields and spinners, 24-point push buttons, 10 points inside panels, 5 between rows, 16-point glyphs in
/// icon buttons, 5-point control corners, 8-point menus and 10-point windows, 33-point panel tabs, 310-point dock
/// columns with 14-point column bars and 38-point icon columns, 29-point menu rows, and dialogs 22 points inside their
/// edge with 28-point buttons at least 72 points wide.
/// Tool rail and icon column glyphs (`size.icon.lg`) are 20 points in the compact set and 22 in the comfortable set, in
/// the framework's rail buttons (28-point tool buttons and 30-point icon cells in the compact set).
/// Its type is the size the reference app draws: it set Inter at 92% of its nominal 13-point body, 12.5-point labels
/// and 11.5-point captions, so they read at 12, 11.5 and 10.5 points, on the rows those nominal sizes gave.
const SIZES: &[u8] = br#"{
    "all": {
        "radius.button": 4,
        "stroke.icon": 0.0625,
        "typography.display.size": 24,
        "typography.display.line_height": 29,
        "size.page.action": 36,
        "size.page.button": 28,
        "size.page.button_side": 16,
        "size.page.link": 24
    },
    "comfortable": {
        "size.icon.lg": 22
    },
    "compact": {
        "size.control.md": 26,
        "size.button": 24,
        "size.icon.glyph_md": 16,
        "size.icon.lg": 20,
        "size.rail.width": 38,
        "size.dock.column": 310,
        "size.bar.column": 14,
        "size.panel_header": 33,
        "size.bar.tab": 35,
        "size.bar.tab_large": 44,
        "space.pad.regular": 10,
        "space.gap.row": 5,
        "radius.control": 5,
        "radius.surface": 8,
        "radius.window": 10,
        "size.dialog.button": 72,
        "size.dialog.button_height": 28,
        "size.row.menu": 29,
        "space.pad.dialog": 22,
        "typography.body.size": 12,
        "typography.body.line_height": 17,
        "typography.body_strong.size": 12,
        "typography.body_strong.line_height": 17,
        "typography.label.size": 11.5,
        "typography.label.line_height": 17,
        "typography.caption.size": 10.5,
        "typography.caption.line_height": 15
    }
}"#;

/// The app's sizes ([`SIZES`]) as one shared value: the token cache tells a change of sizes by its pointer, so a
/// new value each frame would resolve the tokens again each frame.
pub fn app_sizes() -> Arc<AppSizes> {
    static SHARED: LazyLock<Arc<AppSizes>> = LazyLock::new(|| Arc::new(AppSizes::parse_or_default(SIZES)));
    Arc::clone(&SHARED)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(craft::ui::fonts::SEMIBOLD.into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preferences saves a brightness by its id, and old settings files hold its label, in any
    /// case; any other text is not a brightness.
    #[test]
    fn brightness_reads_saved_ids_and_old_labels() {
        assert_eq!(Brightness::MediumDark.id(), "mediumDark", "the id Preferences saves");
        assert_eq!(Brightness::parse("mediumDark"), Some(Brightness::MediumDark));
        assert_eq!(Brightness::parse("Medium Light"), Some(Brightness::MediumLight));
        assert_eq!(Brightness::parse("LIGHT"), Some(Brightness::Light));
        assert_eq!(Brightness::parse("medium"), None);
        assert_eq!(Brightness::parse(""), None);
    }

    /// A size `app_sizes` cannot read is only logged and dropped, which brings the pill buttons back unnoticed.
    #[test]
    fn the_app_sizes_are_read_whole() {
        assert!(AppSizes::parse(SIZES).is_ok_and(|sizes| !sizes.is_empty()));
    }

    /// Icons draw lighter lines than the framework's in both size sets, and the compact set's 16-point icon-button
    /// glyph gets lines of a whole point, so they cover whole pixels at 1x and 2x. No line gets thinner than half a
    /// point at the smallest glyph.
    #[test]
    fn icon_lines_are_lighter_and_whole_points_at_the_compact_glyph() {
        use craft::theme::Size;
        use craft::ui::runtime::env::{Env, RootEnv};
        use craft::ui::testing::Fixture;
        use std::cell::Cell;
        use std::rc::Rc;
        let icons = |sizes: Arc<AppSizes>, density: Size| {
            let seen = Rc::new(Cell::new(None));
            let seen_in = Rc::clone(&seen);
            let mut fixture = Fixture::new(move |ui| {
                let env = Env::of(ui);
                let t = env.tokens.tokens();
                seen_in.set(Some((t.stroke.icon, t.size.icon.glyph_md, t.size.icon.glyph_sm)));
            });
            let mut root = RootEnv::new().density(density);
            root.sizes = sizes;
            fixture.root(root);
            fixture.frame(vec![]);
            seen.get().expect("the fixture drew a frame")
        };
        for density in [Size::Compact, Size::Comfortable] {
            let (app, _, smallest) = icons(app_sizes(), density);
            let (framework, _, _) = icons(Arc::new(AppSizes::default()), density);
            assert!(app < framework, "{density:?}: icon lines {app} of the side, the framework's {framework}");
            assert!(app * smallest >= 0.5, "{density:?}: a {smallest}-point glyph draws {}-point lines", app * smallest);
        }
        let (stroke, glyph, _) = icons(app_sizes(), Size::Compact);
        let line = stroke * glyph;
        for ppp in [1.0_f32, 2.0] {
            let pixels = line * ppp;
            assert!((pixels - pixels.round()).abs() < 1e-3 && pixels >= 1.0, "a {glyph}-point glyph draws {pixels}-pixel lines at {ppp}x");
        }
    }

    /// The Home title (the display type) is set at the same scale as the compact body type, so it keeps the nominal
    /// 26-point title over a 13-point body proportion, and its line keeps the framework's display line proportion.
    #[test]
    fn the_home_title_is_scaled_with_the_body_type() {
        use craft::theme::Size;
        use craft::ui::runtime::env::{Env, RootEnv};
        use craft::ui::testing::Fixture;
        use std::cell::Cell;
        use std::rc::Rc;
        const NOMINAL_TITLE_OVER_BODY: f32 = 26.0 / 13.0;
        let typography = |sizes: Arc<AppSizes>| {
            let seen = Rc::new(Cell::new(None));
            let seen_in = Rc::clone(&seen);
            let mut fixture = Fixture::new(move |ui| {
                let t = Env::of(ui).tokens.tokens().typography;
                seen_in.set(Some((t.display, t.body)));
            });
            let mut root = RootEnv::new().density(Size::Compact);
            root.sizes = sizes;
            fixture.root(root);
            fixture.frame(vec![]);
            seen.get().expect("the fixture drew a frame")
        };
        let (display, body) = typography(app_sizes());
        let ratio = display.size / body.size;
        assert!((ratio - NOMINAL_TITLE_OVER_BODY).abs() < 0.05, "a {}-point title over a {}-point body", display.size, body.size);
        let (framework, _) = typography(Arc::new(AppSizes::default()));
        let (line, framework_line) = (display.line_height / display.size, framework.line_height / framework.size);
        assert!((line - framework_line).abs() < 0.05, "a {}-point line for a {}-point title", display.line_height, display.size);
    }

    /// Home's margin and gaps are the framework's page tokens: no size set gives them points of its own, so they follow
    /// the framework's spacing scale.
    #[test]
    fn home_spacing_follows_the_framework_tokens() {
        let sets: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(SIZES).unwrap();
        for (set, sizes) in &sets {
            let keys = sizes.as_object().map(|o| o.keys().collect::<Vec<_>>()).unwrap_or_default();
            for key in keys {
                assert!(!key.starts_with("size.page.gap.") && key != "size.page.margin", "{set} sets {key}");
            }
        }
    }

    fn resolved(root: RootEnv) -> Arc<craft::ui::style::UiTokens> {
        use craft::ui::runtime::{
            env::Env,
            frame::{FrameInput, set_input},
        };
        let ctx = crate::testing::ui_context();
        set_input(&ctx, FrameInput::new(root));
        let mut tokens = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tokens = Some(Arc::clone(&Env::of(ui).tokens)));
        out.textures_delta.clear();
        tokens.expect("the frame resolves its root theme")
    }

    #[test]
    fn the_default_look_has_no_quiet_lines_or_corners() {
        assert_eq!(Scheme::default(), Scheme::Modern);
        assert_eq!(Prefs::default().ui_color_scheme, "modern");
        for brightness in Brightness::ALL {
            let (id, mode) = match brightness {
                Brightness::Dark => ("craft.vectorcraft-modern", ModeChoice::Dark),
                Brightness::MediumDark => ("craft.vectorcraft-modern-medium", ModeChoice::Dark),
                Brightness::MediumLight => ("craft.vectorcraft-modern-medium", ModeChoice::Light),
                Brightness::Light => ("craft.vectorcraft-modern", ModeChoice::Light),
            };
            let mut production = RootEnv::new().theme(theme_id(id)).mode(mode);
            production.sizes = app_sizes();
            let expected = resolved(production);
            for saved_scheme in ["modern", "unknown-saved-scheme"] {
                let prefs = Prefs { ui_color_scheme: saved_scheme.into(), ui_brightness: brightness.id().into(), ..Default::default() };
                let print = crate::state::print_ppi(prefs.display_print_size, None);
                let root = crate::app::root_env(&prefs, 1.0, print);
                assert!(Arc::ptr_eq(&root.sizes, &app_sizes()), "the production size cache remains unchanged");
                let actual = resolved(root);
                assert_eq!(actual.tokens().color, expected.tokens().color, "{brightness:?} {saved_scheme}: production colours");
                assert_eq!(actual.tokens().shape, expected.tokens().shape, "{brightness:?} {saved_scheme}: production corners and edges");
            }
        }
    }

    #[test]
    fn choosing_quiet_in_the_preferences_applies_it() {
        use craft::theme::Size;
        let app = || crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        for (scheme, shared) in [(Scheme::Flat, palettes::Scheme::Flat), (Scheme::Quiet, palettes::Scheme::Quiet)] {
            for (brightness, shared_brightness) in [
                (Brightness::Dark, palettes::Brightness::Dark),
                (Brightness::MediumDark, palettes::Brightness::MediumDark),
                (Brightness::MediumLight, palettes::Brightness::MediumLight),
                (Brightness::Light, palettes::Brightness::Light),
            ] {
                let mut chosen = app();
                chosen.run("prefs.set", serde_json::json!({"key": "uiAccent", "value": "pink"})).unwrap();
                crate::prefs_dialog::open(&mut chosen, Some("User Interface"));
                crate::prefs_dialog::set_field(&mut chosen, "uiColorScheme", serde_json::json!(scheme.id())).unwrap();
                crate::prefs_dialog::set_field(&mut chosen, "uiBrightness", serde_json::json!(brightness.id())).unwrap();
                crate::prefs_dialog::confirm(&mut chosen).unwrap();
                assert_eq!(chosen.ui.engine_prefs["uiColorScheme"], scheme.id(), "OK saves the selected scheme");
                let saved = serde_json::to_vec(&chosen.ui).unwrap();
                let mut restored = app();
                restored.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
                crate::prefs_dialog::restore(&mut restored);
                assert_eq!(restored.session.prefs.ui_color_scheme, scheme.id());
                assert_eq!(restored.session.prefs.ui_brightness, brightness.id());
                let modern = Prefs { ui_color_scheme: "modern".into(), ..restored.session.prefs.clone() };
                let print = restored.print_ppi();
                for density in [Size::Compact, Size::Comfortable] {
                    let root = crate::app::root_env(&restored.session.prefs, 1.0, print).density(density);
                    let next = crate::app::root_env(&restored.session.prefs, 1.0, print).density(density);
                    assert!(Arc::ptr_eq(&root.sizes, &next.sizes), "unchanged preferences reuse the size cache");
                    let definition = palettes::definition(shared, shared_brightness);
                    assert_eq!(root.theme_id(), &definition.id, "the saved brightness selects its shared palette");
                    let mode = match brightness {
                        Brightness::Dark | Brightness::MediumDark => ModeChoice::Dark,
                        Brightness::MediumLight | Brightness::Light => ModeChoice::Light,
                    };
                    assert_eq!(root.mode, mode);
                    let mut sizes = (*app_sizes()).clone();
                    palettes::apply_corners(shared, &mut sizes);
                    let mut expected = RootEnv::new().library_theme(definition).mode(mode).density(density);
                    expected.sizes = Arc::new(sizes);
                    let expected = resolved(expected);
                    let actual = resolved(root);
                    let baseline = resolved(crate::app::root_env(&modern, 1.0, print).density(density));
                    assert_eq!(actual.tokens().color, expected.tokens().color, "{scheme:?} {brightness:?} {density:?}: shared colours");
                    assert_eq!(actual.tokens().shape, expected.tokens().shape, "{scheme:?} {brightness:?} {density:?}: shared corners");
                    assert_ne!(actual.tokens().color, baseline.tokens().color, "the selected scheme changes the rendered colours");
                    assert_eq!(actual.tokens().size, baseline.tokens().size, "the current app's geometry is preserved");
                    assert_eq!(actual.tokens().typography, baseline.tokens().typography, "the current app's type is preserved");
                }
            }
        }
    }
}
