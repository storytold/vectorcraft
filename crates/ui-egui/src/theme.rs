//! The user's interface choices (brightness, accent, colour scheme) and how they select the root theme.

use craft::theme::{AppSizes, ModeChoice, Rgba, ThemeId, palettes};
use craft::ui::runtime::env::RootEnv;
use egui::{FontFamily, FontId};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    sync::{Arc, LazyLock},
};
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
    pub(crate) fn seed_hex(self, dark: bool) -> u32 {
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

/// User Interface › Color Scheme: Classic remains the default, with neutral greys and a blue accent.
/// Modern keeps its chosen accent; Flat and Quiet use the framework's shared palettes and corner
/// scale. All four keep the app's layout and type sizes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    Modern,
    #[default]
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
    let sizes = palette_sizes(scheme, &root.sizes);
    let mut root = root.library_theme(palettes::definition(scheme, brightness.palette()));
    root.sizes = sizes;
    root
}

struct PaletteSizes {
    base: Arc<AppSizes>,
    sizes: Arc<AppSizes>,
}

thread_local! {
    static FLAT_SIZES: RefCell<Option<PaletteSizes>> = const { RefCell::new(None) };
    static QUIET_SIZES: RefCell<Option<PaletteSizes>> = const { RefCell::new(None) };
}

/// Retain one overlay per scheme on this UI thread. The token cache compares sizes by identity:
/// unchanged incoming metrics reuse their overlay; scoped or host metrics replace only that slot.
fn palette_sizes(scheme: palettes::Scheme, base: &Arc<AppSizes>) -> Arc<AppSizes> {
    let cache = match scheme {
        palettes::Scheme::Flat => &FLAT_SIZES,
        palettes::Scheme::Quiet => &QUIET_SIZES,
    };
    cache.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(entry) = cache.as_ref()
            && Arc::ptr_eq(&entry.base, base)
        {
            return Arc::clone(&entry.sizes);
        }
        let mut sizes = (**base).clone();
        palettes::apply_corners(scheme, &mut sizes);
        let sizes = Arc::new(sizes);
        *cache = Some(PaletteSizes { base: Arc::clone(base), sizes: Arc::clone(&sizes) });
        sizes
    })
}

/// The app's sizes over the framework's size sets (`sizes.json`): push buttons have the app's 4-point corners
/// where the sets give pills, the Home title is 24-point on a 29-point line (its nominal 26 points on 32 at the 92%
/// the body type below is set at) with a 36-point call to action, 28-point New and Open with 16
/// points beside their labels and 24-point link rows. Icons draw their lines 1/16 of their side wide (1.5 units on
/// the 24-unit icon grid), so a 16-point glyph has 1-point lines: one pixel at 1x and two at 2x. Home's margin and the
/// gaps between its title, actions, sections, headings and links use the framework's page tokens. The compact page
/// gaps for actions, headings and links are set explicitly because otherwise they follow the larger stack gap.
/// Its outer margin gives two points back to the content so the wider template grid inset fits the default view.
/// Both densities use the framework's comfortable inline and stack gaps. The compact set also uses the comfortable
/// row gap and takes the reference app's other metrics:
/// 26-point fields and spinners, 24-point push buttons, 10 points inside panels, 16-point glyphs in
/// icon buttons, 5-point control corners, 8-point menus and 10-point windows, 33-point panel tabs, 310-point dock
/// columns with 14-point column bars and 38-point icon columns, and dialogs 22 points inside their edge with 28-point
/// buttons at least 72 points wide. Compact menu rows use the framework's row height independently of field height.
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
        "size.page.link": 24,
        "space.gap.inline": 6,
        "space.gap.stack": 8
    },
    "comfortable": {
        "size.icon.lg": 22
    },
    "compact": {
        "size.page.gap.actions": 6,
        "size.page.gap.heading": 6,
        "size.page.gap.link": 6,
        "size.page.margin": 38,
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
        "space.gap.row": 6,
        "radius.control": 5,
        "radius.surface": 8,
        "radius.window": 10,
        "size.dialog.button": 72,
        "size.dialog.button_height": 28,
        "size.row.menu": 24,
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
    #[cfg(test)]
    if let Some(sizes) = SIZES_IN_TEST.with(|sizes| sizes.borrow().clone()) {
        return sizes;
    }
    Arc::clone(&SHARED)
}

#[cfg(test)]
thread_local! {
    /// The sizes [`app_sizes`] gives on this thread while [`with_comfortable_gaps`] runs.
    static SIZES_IN_TEST: std::cell::RefCell<Option<Arc<AppSizes>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `test` with [`app_sizes`] giving the app's sizes with the compact set's gaps between items on a line
/// (`space.gap.inline`) and between stacked rows (`space.gap.stack`) at the framework's comfortable values, so a
/// layout test checks that a dialog or a panel still shows its labels whole and its controls in reach with the wider
/// gaps. The sizes in force before the call come back when `test` returns or panics.
#[cfg(test)]
pub(crate) fn with_comfortable_gaps<R>(test: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<AppSizes>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            SIZES_IN_TEST.with(|sizes| *sizes.borrow_mut() = before);
        }
    }
    let comfortable = craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap;
    let mut sizes: serde_json::Value = serde_json::from_slice(SIZES).unwrap_or_default();
    if let Some(compact) = sizes.get_mut("compact").and_then(serde_json::Value::as_object_mut) {
        compact.insert("space.gap.inline".into(), serde_json::json!(comfortable.inline));
        compact.insert("space.gap.stack".into(), serde_json::json!(comfortable.stack));
    }
    let sizes = Arc::new(AppSizes::parse_or_default(&serde_json::to_vec(&sizes).unwrap_or_default()));
    let _restore = Restore(SIZES_IN_TEST.with(|cell| cell.borrow_mut().replace(sizes)));
    test()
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

    /// Two field rows in a compact panel body stand at least as far apart as the framework's comfortable rows.
    #[test]
    fn compact_form_rows_have_room() {
        use craft::theme::Size;
        use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
        use craft::ui::layout_components::Stack;
        use craft::ui::runtime::env::RootEnv;
        use craft::ui::testing::Fixture;
        use craft::ui::text::NumberField;
        use std::cell::Cell;
        use std::rc::Rc;
        // The gap between two stacked field rows in `density` with `sizes`, and the two rows.
        let gap = |sizes: Arc<AppSizes>, density: Size| {
            let seen = Rc::new(Cell::new(None));
            let seen_in = Rc::clone(&seen);
            let mut fixture = Fixture::new(move |ui| {
                Stack::new().show(ui, |ui, _| {
                    let width = NumberField::new("Width", Bind::given(Some(12.0))).id_salt("w").show(ui).response.rect;
                    let height = NumberField::new("Height", Bind::given(Some(34.0))).id_salt("h").show(ui).response.rect;
                    seen_in.set(Some((height.min.y - width.max.y, width, height)));
                });
            });
            let mut root = RootEnv::new().density(density);
            root.sizes = sizes;
            fixture.root(root);
            fixture.frame(vec![]).frame(vec![]);
            seen.get().expect("the fixture drew the fields")
        };
        let (row, width, height) = gap(app_sizes(), Size::Compact);
        let (comfortable, ..) = gap(Arc::new(AppSizes::default()), Size::Comfortable);
        assert!(comfortable > 0.0, "the comfortable rows stand apart: {comfortable}");
        assert!(row >= comfortable - 0.01, "compact rows {row} apart, the framework's comfortable rows {comfortable}: {width:?} {height:?}");
    }

    /// While a test runs in [`with_comfortable_gaps`], the compact set's inline and stack gaps are the framework's
    /// comfortable ones and its other sizes stay the app's. The sizes in force before the call come back afterwards,
    /// after a nested call and after a panic too.
    #[test]
    fn comfortable_gaps_widen_only_the_compact_gaps_while_the_test_runs() {
        use craft::theme::{Size, SizeValue};
        let comfortable = craft::theme::sizes::builtin(Size::Comfortable).base.space.gap;
        let own = app_sizes();
        let (wide, after_nested) = with_comfortable_gaps(|| {
            let wide = app_sizes();
            with_comfortable_gaps(|| ());
            (wide, app_sizes())
        });
        assert_eq!(wide.compact.get("space.gap.inline"), Some(&SizeValue::Number(comfortable.inline)));
        assert_eq!(wide.compact.get("space.gap.stack"), Some(&SizeValue::Number(comfortable.stack)));
        let mut rest = wide.compact.clone();
        rest.remove("space.gap.inline");
        rest.remove("space.gap.stack");
        assert_eq!(rest, own.compact, "the other compact sizes stay the app's");
        assert_eq!((&wide.all, &wide.comfortable), (&own.all, &own.comfortable), "the other sets stay the app's");
        assert!(Arc::ptr_eq(&after_nested, &wide), "a nested call gives back the outer call's sizes");
        assert!(Arc::ptr_eq(&app_sizes(), &own), "the app's sizes come back after the test");
        let panicked = std::panic::catch_unwind(|| with_comfortable_gaps(|| panic!("a failing layout test")));
        assert!(panicked.is_err());
        assert!(Arc::ptr_eq(&app_sizes(), &own), "the app's sizes come back after a panic");
    }

    /// Home keeps the framework's page gaps for each density even as the app widens the general gaps. Compact
    /// Home's margin gives its content two more points to fit the template grid's wider inset.
    #[test]
    fn home_keeps_its_page_gaps_with_the_larger_form_gaps() {
        use craft::theme::Size;
        use craft::ui::runtime::env::{Env, RootEnv};
        use craft::ui::testing::Fixture;
        use std::cell::Cell;
        use std::rc::Rc;
        for density in [Size::Compact, Size::Comfortable] {
            let seen = Rc::new(Cell::new(None));
            let seen_in = Rc::clone(&seen);
            let mut fixture = Fixture::new(move |ui| seen_in.set(Some(Env::of(ui).tokens.size.page)));
            let mut root = RootEnv::new().density(density);
            root.sizes = app_sizes();
            fixture.root(root);
            fixture.frame(vec![]);
            let page = seen.get().expect("the fixture drew a frame");
            let framework = &craft::theme::sizes::builtin(density).base;
            assert_eq!(page.gap, framework.size.page.gap, "{density:?} page gaps");
            let wider_inset = craft::theme::sizes::builtin(Size::Comfortable).base.space.gap.inline - framework.space.gap.inline;
            let margin = framework.size.page.margin - wider_inset;
            assert_eq!(page.margin, margin, "{density:?} page margin");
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
        assert_eq!(Scheme::default(), Scheme::Classic);
        assert_eq!(Prefs::default().ui_color_scheme, "classic");
        for brightness in Brightness::ALL {
            let (modern, classic, mode) = match brightness {
                Brightness::Dark => ("craft.vectorcraft-modern", "craft.pro", ModeChoice::Dark),
                Brightness::MediumDark => ("craft.vectorcraft-modern-medium", "craft.artcraft", ModeChoice::Dark),
                Brightness::MediumLight => ("craft.vectorcraft-modern-medium", "craft.pro-light-gray", ModeChoice::Light),
                Brightness::Light => ("craft.vectorcraft-modern", "craft.pro", ModeChoice::Light),
            };
            for (saved_scheme, id) in [("modern", modern), ("classic", classic), ("unknown-saved-scheme", classic)] {
                let mut production = RootEnv::new().theme(theme_id(id)).mode(mode);
                production.sizes = app_sizes();
                let expected = resolved(production);
                let prefs = Prefs { ui_color_scheme: saved_scheme.into(), ui_brightness: brightness.id().into(), ..Default::default() };
                let print = crate::state::print_ppi(prefs.display_print_size, None);
                let root = crate::app::root_env(&prefs, 1.0, print);
                assert!(Arc::ptr_eq(&root.sizes, &app_sizes()), "the production size cache remains unchanged");
                let actual = resolved(root);
                assert_eq!(actual.tokens().color, expected.tokens().color, "{brightness:?} {saved_scheme}: production colours");
                assert_eq!(actual.tokens().shape, expected.tokens().shape, "{brightness:?} {saved_scheme}: production corners and edges");
                assert_eq!(actual.tokens().size, expected.tokens().size, "{brightness:?} {saved_scheme}: production geometry");
                assert_eq!(actual.tokens().typography, expected.tokens().typography, "{brightness:?} {saved_scheme}: production type");
            }
        }
    }

    #[test]
    fn shared_schemes_keep_root_metrics_across_scoped_layout_overrides() {
        use craft::theme::{Size, SizeValue};
        // A fresh UI thread covers first use inside an override, without a test-only cache reset.
        for scoped_first in [false, true] {
            std::thread::spawn(move || {
                for (scheme, shared) in [(Scheme::Flat, palettes::Scheme::Flat), (Scheme::Quiet, palettes::Scheme::Quiet)] {
                    let prefs = Prefs { ui_color_scheme: scheme.id().into(), ..Default::default() };
                    let check = |base: Arc<AppSizes>| {
                        let incoming = || {
                            let mut root = RootEnv::new().mode(ModeChoice::Dark).density(Size::Compact);
                            root.sizes = Arc::clone(&base);
                            root
                        };
                        let root = apply_scheme(incoming(), &prefs);
                        let next = apply_scheme(incoming(), &prefs);
                        assert!(Arc::ptr_eq(&root.sizes, &next.sizes), "unchanged incoming metrics reuse their overlay");
                        let mut expected_sizes = (*base).clone();
                        palettes::apply_corners(shared, &mut expected_sizes);
                        let mut expected = RootEnv::new()
                            .library_theme(palettes::definition(shared, palettes::Brightness::MediumDark))
                            .mode(ModeChoice::Dark)
                            .density(Size::Compact);
                        expected.sizes = Arc::new(expected_sizes);
                        let expected = resolved(expected);
                        let actual = resolved(root);
                        assert_eq!(actual.tokens().space, expected.tokens().space, "{scheme:?}: incoming layout gaps");
                        assert_eq!(actual.tokens().size, expected.tokens().size, "{scheme:?}: incoming geometry");
                        assert_eq!(actual.tokens().typography, expected.tokens().typography, "{scheme:?}: incoming type");
                        assert_eq!(actual.tokens().shape, expected.tokens().shape, "{scheme:?}: shared corners");
                    };
                    if !scoped_first {
                        check(app_sizes());
                    }
                    with_comfortable_gaps(|| {
                        check(app_sizes());
                        let mut incoming = (*app_sizes()).clone();
                        incoming.compact.insert("space.gap.inline".into(), SizeValue::Number(29.0));
                        incoming.compact.insert("typography.body.size".into(), SizeValue::Number(19.0));
                        incoming.compact.insert("typography.body.line_height".into(), SizeValue::Number(26.0));
                        check(Arc::new(incoming));
                    });
                    check(app_sizes());
                }
            })
            .join()
            .expect("the isolated UI thread preserves scoped and incoming root metrics");
        }
    }

    #[test]
    fn choosing_quiet_in_the_preferences_applies_it() {
        use craft::theme::{ContrastChoice, Size};
        let app = || crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        for (scheme, shared) in [(Scheme::Flat, palettes::Scheme::Flat), (Scheme::Quiet, palettes::Scheme::Quiet)] {
            for (brightness, shared_brightness, contrast) in [
                (Brightness::Dark, palettes::Brightness::Dark),
                (Brightness::MediumDark, palettes::Brightness::MediumDark),
                (Brightness::MediumLight, palettes::Brightness::MediumLight),
                (Brightness::Light, palettes::Brightness::Light),
            ]
            .into_iter()
            .flat_map(|(brightness, shared)| ["standard", "high"].map(move |contrast| (brightness, shared, contrast)))
            {
                let mut chosen = app();
                chosen.run("prefs.set", serde_json::json!({"key": "uiAccent", "value": "pink"})).unwrap();
                crate::prefs_dialog::open(&mut chosen, Some("User Interface"));
                crate::prefs_dialog::set_field(&mut chosen, "uiColorScheme", serde_json::json!(scheme.id())).unwrap();
                crate::prefs_dialog::set_field(&mut chosen, "uiBrightness", serde_json::json!(brightness.id())).unwrap();
                crate::prefs_dialog::set_field(&mut chosen, "uiContrast", serde_json::json!(contrast)).unwrap();
                crate::prefs_dialog::confirm(&mut chosen).unwrap();
                assert_eq!(chosen.ui.engine_prefs["uiColorScheme"], scheme.id(), "OK saves the selected scheme");
                let saved = serde_json::to_vec(&chosen.ui).unwrap();
                let mut restored = app();
                restored.ui = serde_json::from_slice::<crate::UiState>(&saved).unwrap().sanitized();
                crate::prefs_dialog::restore(&mut restored);
                assert_eq!(restored.session.prefs.ui_color_scheme, scheme.id());
                assert_eq!(restored.session.prefs.ui_brightness, brightness.id());
                assert_eq!(restored.session.prefs.ui_contrast, contrast);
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
                    let contrast = if contrast == "high" { ContrastChoice::High } else { ContrastChoice::Standard };
                    let mut expected = RootEnv::new().library_theme(definition).mode(mode).density(density).contrast(contrast);
                    expected.sizes = Arc::new(sizes);
                    let expected = resolved(expected);
                    let actual = resolved(root);
                    let baseline = resolved(crate::app::root_env(&modern, 1.0, print).density(density));
                    assert_eq!(actual.tokens().color, expected.tokens().color, "{scheme:?} {brightness:?} {density:?}: shared colours");
                    assert_eq!(actual.tokens().shape, expected.tokens().shape, "{scheme:?} {brightness:?} {density:?}: shared corners");
                    if contrast == ContrastChoice::Standard {
                        assert_ne!(actual.tokens().color, baseline.tokens().color, "the selected scheme changes the rendered colours");
                    }
                    assert_eq!(actual.tokens().size, baseline.tokens().size, "the current app's geometry is preserved");
                    assert_eq!(actual.tokens().typography, baseline.tokens().typography, "the current app's type is preserved");
                }
            }
        }
    }
}
