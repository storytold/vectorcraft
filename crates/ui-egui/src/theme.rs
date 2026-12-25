//! The user's interface choices (brightness, accent, colour scheme) and how they select the root theme.

use craft::theme::{AppSizes, Contrast, ContrastChoice, ModeChoice, Rgba, ThemeId};
use craft::ui::buttons::ActiveLook;
use craft::ui::runtime::env::system_appearance;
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

/// User Interface › Color Scheme: Modern (slate greys and the chosen accent) or Classic (the
/// default: neutral greys and a blue accent). Both keep the same layout, cards and corners; only
/// the colours differ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    Modern,
    #[default]
    Classic,
}

impl Scheme {
    pub const ALL: [Scheme; 2] = [Scheme::Modern, Scheme::Classic];
    pub fn id(self) -> &'static str {
        match self {
            Scheme::Modern => "modern",
            Scheme::Classic => "classic",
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
/// brightness levels decide light or dark, never the system) and the accent seed. Classic keeps its
/// own blue and Modern's coral is in its theme files, so both return no seed there.
pub fn root_theme(prefs: &Prefs) -> (ThemeId, ModeChoice, Option<Rgba>) {
    let brightness = Brightness::parse(&prefs.ui_brightness).unwrap_or_default();
    let accent = Accent::parse(&prefs.ui_accent).unwrap_or_default();
    let scheme = Scheme::parse(&prefs.ui_color_scheme).unwrap_or_default();
    let dark = matches!(brightness, Brightness::Dark | Brightness::MediumDark);
    let mode = if dark { ModeChoice::Dark } else { ModeChoice::Light };
    match scheme {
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

/// User Interface › Contrast. Any saved value that is not one of its choices is Standard.
pub(crate) fn contrast_choice(prefs: &Prefs) -> ContrastChoice {
    match prefs.ui_contrast.as_str() {
        "high" => ContrastChoice::High,
        "system" => ContrastChoice::System,
        _ => ContrastChoice::Standard,
    }
}

/// Whether the interface shows High contrast: User Interface › Contrast is High, or it is System and the reader
/// installed on `ctx` says the system asks for more contrast. System is Standard without a context or an answer.
pub(crate) fn high_contrast(prefs: &Prefs, ctx: Option<&egui::Context>) -> bool {
    match contrast_choice(prefs) {
        ContrastChoice::Standard => false,
        ContrastChoice::High => true,
        ContrastChoice::System => ctx.is_some_and(|ctx| system_appearance(ctx).appearance.contrast == Some(Contrast::High)),
    }
}

/// How an icon button that is on (the current tool, Snap, Guides, a panel toggle) shows it: production's pressed fill
/// with no edge, or with High contrast ([`high_contrast`]) the accent's fill and edge. The picked segment of a segmented
/// control takes the pressed fill, or with High the selection fill, and keeps its neutral edge.
pub(crate) fn active_look(prefs: &Prefs, ctx: Option<&egui::Context>) -> ActiveLook {
    if high_contrast(prefs, ctx) { ActiveLook::Accent } else { ActiveLook::Pressed }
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

/// The app's sizes for the given `compact_tabs` preference. With `compact_tabs` on, panel tabs
/// (`size.panel_header`) shrink from 33 pt to 22 pt and standard document tabs (`size.bar.tab`)
/// shrink from 35 pt to 24 pt (22 pt with `DocumentTabHeight::Compact`), leaving Large Tabs unchanged.
/// Kept as one shared `Arc` so the token cache pointer stays stable across frames.
pub fn app_sizes_for(compact_tabs: bool) -> Arc<AppSizes> {
    if !compact_tabs {
        return app_sizes();
    }
    static COMPACT_TABS: LazyLock<Arc<AppSizes>> = LazyLock::new(|| {
        let mut sizes: serde_json::Value = serde_json::from_slice(SIZES).unwrap_or_default();
        if let Some(compact) = sizes.get_mut("compact").and_then(serde_json::Value::as_object_mut) {
            compact.insert("size.panel_header".into(), serde_json::json!(22));
            compact.insert("size.bar.tab".into(), serde_json::json!(24));
        }
        Arc::new(AppSizes::parse_or_default(&serde_json::to_vec(&sizes).unwrap_or_default()))
    });
    Arc::clone(&COMPACT_TABS)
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

    /// `app_sizes_for(false)` shares `app_sizes()`, and `app_sizes_for(true)` shrinks only
    /// `size.panel_header` (22 pt) and `size.bar.tab` (24 pt) with a stable pointer.
    #[test]
    fn compact_tabs_shrinks_panel_header_only() {
        use craft::theme::SizeValue;
        let standard = app_sizes();
        assert!(Arc::ptr_eq(&app_sizes_for(false), &standard));
        let compact = app_sizes_for(true);
        assert!(Arc::ptr_eq(&compact, &app_sizes_for(true)));
        assert_eq!(standard.compact.get("size.panel_header"), Some(&SizeValue::Number(33.0)));
        assert_eq!(compact.compact.get("size.panel_header"), Some(&SizeValue::Number(22.0)));
        assert_eq!(standard.compact.get("size.bar.tab"), Some(&SizeValue::Number(35.0)));
        assert_eq!(compact.compact.get("size.bar.tab"), Some(&SizeValue::Number(24.0)));
        let mut rest = compact.compact.clone();
        rest.remove("size.panel_header");
        rest.remove("size.bar.tab");
        let mut std_rest = standard.compact.clone();
        std_rest.remove("size.panel_header");
        std_rest.remove("size.bar.tab");
        assert_eq!(rest, std_rest);
        assert_eq!((&compact.all, &compact.comfortable), (&standard.all, &standard.comfortable));
    }
}
