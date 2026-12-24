//! The app's own icon set, registered beside the framework's catalog, and the map from tool names to icons.

use craft::ui::primitives::{AppIcons, icon_names};

use crate::icon_data::{DC_ARROW_FILL, ICONS, LUCIDE_ICONS};

/// The fills of the Selection and Direct Selection arrows: black and white whatever the theme, as users
/// know them, under an outline in the theme's colour.
const FILLS: &[(&str, &[u8], [u8; 4])] = &[("dc-selection", DC_ARROW_FILL, [0, 0, 0, 255]), ("dc-direct", DC_ARROW_FILL, [255, 255, 255, 255])];

/// The app's own icons, for `register_app_icons`. The stroke width is the documents' own, so the framework redraws
/// their strokes at the width it draws the catalog's.
pub static APP_ICONS: AppIcons = AppIcons::new("vectorcraft", Some(1.5), ICONS).with_fills(FILLS);

/// The Lucide icons the catalog lacks, with Lucide's own stroke width.
pub static LUCIDE_APP_ICONS: AppIcons = AppIcons::new("vectorcraft-lucide", Some(2.0), LUCIDE_ICONS);

/// Original Quiet drawings with names of their own, so registering them cannot replace a catalog or app icon.
/// Their documents draw 1.6-unit strokes; the framework scales them to the current icon stroke.
pub static QUIET_ICONS: AppIcons = AppIcons::new("vectorcraft-quiet", Some(1.6), crate::icon_data_quiet::ICONS);

/// Registers the app's icon sets beside the framework's catalog.
pub fn register() {
    craft::ui::primitives::register_app_icons(&APP_ICONS);
    craft::ui::primitives::register_app_icons(&LUCIDE_APP_ICONS);
    craft::ui::primitives::register_app_icons(&QUIET_ICONS);
}

/// The Classic tool icons whose names the framework's catalog also has: the app's own drawings, as 0.24 drew
/// them, under names of their own (the catalog's icon of the same name would be drawn in their place). The
/// Enclosing Lasso and Slice Selection tools, which shared the Lasso's and the Slice's icon in 0.24, have Classic
/// drawings of their own.
const CLASSIC: &[(&str, &[u8])] = &[
    ("classic-brush", include_bytes!("../../../assets/icons/brush.svg")),
    ("classic-eraser", include_bytes!("../../../assets/icons/eraser.svg")),
    ("classic-hand", include_bytes!("../../../assets/icons/hand.svg")),
    ("classic-lasso", include_bytes!("../../../assets/icons/lasso.svg")),
    ("classic-lasso-enclosing", include_bytes!("../../../assets/icons/lasso-enclosing.svg")),
    ("classic-pencil", include_bytes!("../../../assets/icons/pencil.svg")),
    ("classic-ruler", include_bytes!("../../../assets/icons/ruler.svg")),
    ("classic-scaling", include_bytes!("../../../assets/icons/scaling.svg")),
    ("classic-scissors", include_bytes!("../../../assets/icons/scissors.svg")),
    ("classic-slice-select", include_bytes!("../../../assets/icons/slice-select.svg")),
    ("classic-spline", include_bytes!("../../../assets/icons/spline.svg")),
    ("classic-square", include_bytes!("../../../assets/icons/square.svg")),
    ("classic-star", include_bytes!("../../../assets/icons/star.svg")),
];

/// The Classic tool icons the app's set does not hold, for `register_app_icons`, with Lucide's own stroke width.
pub static CLASSIC_ICONS: AppIcons = AppIcons::new("vectorcraft-classic", Some(2.0), CLASSIC);

/// The pictures the tools are shown with (Preferences › User Interface › Tool Icons, `uiToolIcons`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToolIcons {
    /// The tool icons of this version.
    Current,
    /// The tool icons of version 0.24 where available, with the shared Spiral icon and Classic icons of their own for
    /// the Enclosing Lasso and Slice Selection tools. Every tool shows an icon no other tool shows: the tools that
    /// showed another tool's icon in 0.24 (the Symbolism tools other than the Symbol Sprayer, the Graph tools other
    /// than the Column Graph, the Perspective Selection tool and the Path Precision Tools add-on's Corner, Slide Anchor
    /// and Shared Edge tools) show their current icons.
    #[default]
    Classic,
}

impl ToolIcons {
    /// The set `prefs` choose: Current for `current`, else Classic.
    pub fn of(prefs: &vectorcraft_engine::Prefs) -> Self {
        if prefs.ui_tool_icons == "current" { ToolIcons::Current } else { ToolIcons::Classic }
    }

    /// The icon this set shows for the tool-catalogue icon name `name`.
    pub fn tool_icon(self, name: &str) -> &'static str {
        match self {
            ToolIcons::Current => tool_icon(name),
            ToolIcons::Classic => classic_tool_icon(name).unwrap_or_else(|| tool_icon(name)),
        }
    }
}

/// The toolbar's artwork selection. Other surfaces keep [`ToolIcons`] and the saved Current/Classic preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ToolbarIcons {
    shared: ToolIcons,
    quiet: bool,
}

impl ToolbarIcons {
    pub(crate) fn of(prefs: &vectorcraft_engine::Prefs) -> Self {
        Self {
            shared: ToolIcons::of(prefs),
            quiet: crate::theme::Scheme::parse(&prefs.ui_color_scheme) == Some(crate::theme::Scheme::Quiet),
        }
    }

    /// An override only where Quiet has a drawing; a rail keeps its command's shared icon otherwise.
    pub(crate) fn quiet_icon(self, name: &str) -> Option<&'static str> {
        if self.quiet { quiet_tool_icon(name) } else { None }
    }

    /// The same choice for a toolbar's tool card, whose image does not come from a command.
    pub(crate) fn tool_icon(self, name: &str) -> &'static str {
        self.quiet_icon(name).unwrap_or_else(|| self.shared.tool_icon(name))
    }
}

/// Match the current tool roles to the original drawings, not the historical aliases that several tools shared.
fn quiet_tool_icon(name: &str) -> Option<&'static str> {
    let drawing = match name {
        "tool-magic-wand" => "wand-sparkles",
        "tool-lasso" => "lasso",
        "tool-spiral" => "tornado",
        "tool-rect" => "square",
        "tool-blob-brush" => "brush",
        "tool-shaper" => "shapes",
        "tool-rotate" => "rotate-ccw",
        "tool-scale" => "scaling",
        "tool-warp" => "waves",
        "tool-eyedropper" => "pipette",
        "tool-artboard" => "frame",
        "tool-print-tiling" => "printer",
        "tool-zoom" => "zoom-in",
        "tool-perspective-select" => "proposal-perspective-select",
        "tool-slice" => "slice",
        "tool-slice-select" => "proposal-slice-select",
        "tool-graph" => "chart-column",
        "tool-graph-stacked-column" => "proposal-graph-stacked-column",
        "tool-graph-bar" => "proposal-graph-bar",
        "tool-graph-stacked-bar" => "proposal-graph-stacked-bar",
        "tool-graph-line" => "proposal-graph-line",
        "tool-graph-area" => "proposal-graph-area",
        "tool-graph-scatter" => "proposal-graph-scatter",
        "tool-graph-pie" => "proposal-graph-pie",
        "tool-graph-radar" => "proposal-graph-radar",
        "tool-symbol-shifter" => "proposal-symbol-shift",
        "tool-symbol-scruncher" => "proposal-symbol-scrunch",
        "tool-symbol-sizer" => "proposal-symbol-size",
        "tool-symbol-spinner" => "proposal-symbol-spin",
        "tool-symbol-stainer" => "proposal-symbol-stain",
        "tool-symbol-screener" => "proposal-symbol-screen",
        "tool-symbol-styler" => "proposal-symbol-style",
        "dc-corner-tool" => "proposal-corner-tool",
        "dc-slide-anchor" => "proposal-slide-anchor",
        "dc-shared-edge" => "proposal-shared-edge",
        "dc-cube" => "proposal-box3d",
        "dc-measure-inspect" => "ruler",
        "dc-parametric-shape" => "hexagon",
        _ => tool_icon(name),
    };
    QUIET_ICONS.icons.iter().map(|(name, _)| *name).find(|name| name.strip_prefix("quiet-") == Some(drawing))
}

/// The icon 0.24 showed for the tool-catalogue icon name `name`, where it differs from [`tool_icon`]'s or the
/// framework's catalog now draws it. `None` for a tool that shows the same icon in both sets, and for the tools added
/// since 0.24 and the 3D Box tool, which had no icon of its own then. Spiral uses the shared icon, and the Enclosing
/// Lasso and Slice Selection tools have Classic icons of their own. `None` also for a tool whose 0.24 icon was
/// another tool's, such as the Symbol Shifter's (the Symbol Sprayer's) or the Bar Graph's (the Column Graph's), so
/// that each tool shows an icon of its own.
fn classic_tool_icon(name: &str) -> Option<&'static str> {
    Some(match name {
        "tool-magic-wand" => "wand-sparkles",
        "tool-lasso" => "classic-lasso",
        "tool-lasso-enclosing" => "classic-lasso-enclosing",
        "tool-curvature" => "classic-spline",
        "tool-rect" => "classic-square",
        "tool-star" => "classic-star",
        "tool-blob-brush" => "classic-brush",
        "tool-shaper" => "shapes",
        "tool-pencil" => "classic-pencil",
        "tool-eraser" => "classic-eraser",
        "tool-scissors" => "classic-scissors",
        "tool-rotate" => "rotate-ccw",
        "tool-scale" => "classic-scaling",
        "tool-warp" => "waves",
        "tool-eyedropper" => "pipette",
        "tool-graph" => "chart-column",
        "tool-artboard" => "frame",
        "tool-slice" => "slice",
        "tool-slice-select" => "classic-slice-select",
        "tool-hand" => "classic-hand",
        "tool-print-tiling" => "printer",
        "tool-zoom" => "zoom-in",
        // The app's own drawings as 0.24 drew them, where the current set has since redrawn them.
        "tool-path-eraser" => "dc-path-eraser-classic",
        "tool-mirror-cut" => "dc-mirror-cut-classic",
        "tool-rect-cut" => "dc-rect-cut-classic",
        "tool-reshape" => "dc-reshape-classic",
        "tool-free-transform" => "dc-free-transform-classic",
        "tool-shape-builder" => "dc-shape-builder-classic",
        "tool-bucket" => "dc-live-bucket-classic",
        "tool-live-select" => "dc-live-select-classic",
        "tool-blend" => "dc-blend-classic",
        "tool-objects-on-path" => "dc-objects-on-path-classic",
        "tool-width" => "dc-width-classic",
        // The Path Precision Tools add-on's tools.
        "dc-measure-inspect" => "classic-ruler",
        "dc-parametric-shape" => "hexagon",
        _ => return None,
    })
}

/// Map tool-catalogue icon names to the names of icons that resolve.
pub fn tool_icon(name: &str) -> &'static str {
    match name {
        "tool-selection" => "dc-selection",
        "tool-select-by-path" => "dc-select-by-path",
        "tool-direct" => "dc-direct",
        "tool-group-select" => "dc-group-select",
        "tool-magic-wand" => "wand_sparkles",
        "tool-lasso" => "dc-lasso",
        "tool-lasso-enclosing" => "dc-lasso-enclosing",
        "tool-pen" => "pen-tool",
        "tool-pen-add" => "pen-tool-add",
        "tool-pen-delete" => "pen-tool-delete",
        "tool-anchor" => "dc-anchor",
        "tool-quick-pen" => "dc-quick-pen",
        "tool-curvature" => "spline",
        "tool-type" => "dc-type",
        "tool-type-area" => "dc-type-area",
        "tool-type-path" => "dc-type-path",
        "tool-type-vertical" => "dc-type-vertical",
        "tool-type-vertical-area" => "dc-type-vertical-area",
        "tool-type-vertical-path" => "dc-type-vertical-path",
        "tool-touch-type" => "dc-touch-type",
        "tool-line" => "dc-line",
        "tool-connector" => "dc-connector",
        "tool-arc" => "dc-arc",
        "tool-three-point-arc" => "dc-arc-three-point",
        "tool-spiral" => "dc-spiral",
        "tool-rect-grid" => "dc-rect-grid",
        "tool-polar-grid" => "dc-polar-grid",
        "tool-rect" => "dc-rect",
        "tool-rounded-rect" => "dc-rounded-rect",
        "tool-ellipse" => "dc-ellipse",
        "tool-circle" => "dc-circle-points",
        "tool-curvature-circle" => "dc-curvature-circle",
        "tool-polygon" => "dc-polygon",
        "tool-star" => "star",
        "tool-flare" => "dc-flare",
        "tool-brush" => "paintbrush",
        "tool-blob-brush" => "dc-blob-brush",
        "tool-shaper" => "dc-shaper",
        "tool-pencil" => "pencil",
        "tool-smooth" => "dc-smooth",
        "tool-path-eraser" => "dc-path-eraser",
        "tool-join" => "dc-join",
        "tool-eraser" => "eraser",
        "tool-scissors" => "scissors",
        "tool-knife" => "dc-knife",
        "tool-mirror-cut" => "dc-mirror-cut",
        "tool-line-cut" => "dc-line-cut",
        "tool-rect-cut" => "dc-rect-cut",
        "tool-rotate" => "dc-rotate",
        "tool-reflect" => "flip-horizontal-2",
        "tool-scale" => "dc-scale",
        "tool-shear" => "dc-shear",
        "tool-reshape" => "dc-reshape",
        "tool-width" => "dc-width",
        "tool-warp" => "dc-warp",
        "tool-twirl" => "dc-twirl",
        "tool-pucker" => "dc-pucker",
        "tool-bloat" => "dc-bloat",
        "tool-scallop" => "dc-scallop",
        "tool-crystallize" => "dc-crystallize",
        "tool-wrinkle" => "dc-wrinkle",
        "tool-free-transform" => "dc-free-transform",
        "tool-puppet" => "dc-puppet",
        "tool-shape-builder" => "dc-shape-builder",
        "tool-bucket" => "dc-live-bucket",
        "tool-fill-area" => "dc-fill-area",
        "tool-live-select" => "dc-live-select",
        "tool-perspective" => "dc-perspective",
        "tool-perspective-select" => "dc-perspective-select",
        "tool-mesh" => "dc-mesh",
        "tool-gradient" => "dc-gradient",
        "tool-eyedropper" => "eyedropper",
        "tool-measure" => "dc-measure",
        "tool-dimension" => "dc-dimension",
        "tool-contour" => "dc-contour",
        "tool-blend" => "dc-blend",
        "tool-objects-on-path" => "dc-objects-on-path",
        "tool-symbol" => "dc-symbol-sprayer",
        "tool-symbol-shifter" => "dc-symbol-shifter",
        "tool-symbol-scruncher" => "dc-symbol-scruncher",
        "tool-symbol-sizer" => "dc-symbol-sizer",
        "tool-symbol-spinner" => "dc-symbol-spinner",
        "tool-symbol-stainer" => "dc-symbol-stainer",
        "tool-symbol-screener" => "dc-symbol-screener",
        "tool-symbol-styler" => "dc-symbol-styler",
        "tool-graph" => "dc-graph-column",
        "tool-graph-stacked-column" => "dc-graph-stacked-column",
        "tool-graph-bar" => "dc-graph-bar",
        "tool-graph-stacked-bar" => "dc-graph-stacked-bar",
        "tool-graph-line" => "dc-graph-line",
        "tool-graph-area" => "dc-graph-area",
        "tool-graph-scatter" => "dc-graph-scatter",
        "tool-graph-pie" => "dc-graph-pie",
        "tool-graph-radar" => "dc-graph-radar",
        "tool-artboard" => "dc-artboard",
        "tool-slice" => "dc-slice",
        "tool-slice-select" => "dc-slice-select",
        "tool-hand" => "hand",
        "tool-rotate-view" => "dc-rotate-view",
        "tool-print-tiling" => "dc-print-tiling",
        "tool-zoom" => "zoom_in",
        // A name that is already an icon maps to itself, as the `'static` name of the set that has it.
        other => icon_names()
            .iter()
            .copied()
            .chain(APP_ICONS.icons.iter().chain(LUCIDE_APP_ICONS.icons).map(|(n, _)| *n))
            .find(|n| *n == other)
            .unwrap_or("rect_dashed"),
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::primitives::has_icon;
    // PLAN: assumed the `craft` facade is a dependency of vectorcraft-ui-egui (Cargo.toml is not in this set's files; craft-ui does not re-export IconId)
    use craft::behavior::IconId;

    use super::*;

    fn resolves(name: &'static str) -> bool {
        register();
        has_icon(&IconId::new(name))
    }

    /// The SVG document of the app icon `name`, from either set.
    fn app_svg(name: &str) -> String {
        let (_, bytes) = ICONS.iter().chain(LUCIDE_ICONS).find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name} isn't an app icon"));
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// The `stroke-width` the document's root `<svg>` element sets, the width of every stroke that sets none of its
    /// own; `None` for a document drawn with fills.
    fn root_stroke_width(svg: &str) -> Option<f32> {
        let root = svg.split("<svg").nth(1)?.split('>').next()?;
        Some(root.split("stroke-width=\"").nth(1)?.split('"').next()?.parse().unwrap_or(f32::NAN))
    }

    // Regression test: the tool rail's icons drew uneven outlines. The app set declared a 1.6-unit stroke while its own icons drew 1.5 and
    // its Lucide copies drew 2, so the framework drew them 6% thinner and 25% heavier than the catalog's icons. The
    // Classic set (the default tool icons) declared 1.6 over documents that draw 2, so its tools drew 25% heavier.
    /// The framework scales every stroke in a set by the drawn width over the set's declared width, so an icon's
    /// outline matches the catalog's only when its root stroke width equals its set's declared width. Details with
    /// a width of their own keep their ratio to the outline.
    #[test]
    fn every_app_icon_draws_its_outline_at_the_catalog_width() {
        let mut off = Vec::new();
        for set in [&APP_ICONS, &LUCIDE_APP_ICONS, &CLASSIC_ICONS, &QUIET_ICONS, &crate::custom_toolbars::icons::COMMAND_ICONS] {
            let declared = set.stroke_width.unwrap_or_else(|| panic!("{} declares its stroke width", set.name));
            for (name, bytes) in set.icons {
                let Some(width) = root_stroke_width(&String::from_utf8_lossy(bytes)) else { continue };
                // The outline's drawn width relative to the catalog's.
                let relative = width / declared;
                if !(0.99..=1.01).contains(&relative) {
                    off.push(format!("{name} in {}: {width} draws at {relative:.3} of the catalog width", set.name));
                }
            }
        }
        assert!(off.is_empty(), "app icons whose outlines do not draw at the catalog width: {off:#?}");
    }

    /// The ways a source line writes an icon id as a literal; a `const` that holds one is read by `const_icon`.
    const FORMS: [&str; 3] = ["IconId::new(\"", "icon(\"", "icon = \""];

    /// The id a `const NAME: &str = "<id>"` line declares, when `NAME` ends in `ICON` or `code` passes it to
    /// `IconId::new(NAME)`.
    fn const_icon<'a>(line: &'a str, code: &str) -> Option<&'a str> {
        let rest = line.trim_start().trim_start_matches("pub ").trim_start_matches("pub(crate) ").strip_prefix("const ")?;
        let (name, after) = rest.split_once(':')?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
            return None;
        }
        if !name.ends_with("ICON") && !code.contains(&format!("IconId::new({name})")) {
            return None;
        }
        after.trim_start().strip_prefix("&str")?.split_once("= \"")?.1.split('"').next()
    }

    /// Source before the test module, with either checkout line ending.
    fn before_test_module(text: &str) -> &str {
        let mut lines = text.split_inclusive('\n').peekable();
        let mut offset = 0;
        while let Some(line) = lines.next() {
            if line.trim() == "#[cfg(test)]" && lines.peek().is_some_and(|next| next.trim_start().starts_with("mod ")) {
                return &text[..offset];
            }
            offset += line.len();
        }
        text
    }

    #[test]
    fn icon_source_scan_excludes_test_modules_with_either_line_ending() {
        for newline in ["\n", "\r\n"] {
            let production = format!("const ICON: &str = \"missing-production-icon\";{newline}");
            let text = format!("{production}#[cfg(test)]{newline}mod tests {{{newline}    let silicon = \"installer.dmg\";{newline}}}");
            let code = before_test_module(&text);
            assert_eq!(code, production, "test fixtures must not be scanned");
            assert_eq!(const_icon(code.trim(), code), Some("missing-production-icon"), "unknown production icons must still be checked");
            assert_eq!(before_test_module(&production), production, "source without a test module is kept");
            let other_cfg = text.replace("#[cfg(test)]", "#[cfg(unix)]");
            assert_eq!(before_test_module(&other_cfg), other_cfg, "non-test modules are kept");
            for tail in ["#[cfg(test)]", "#[cfg(test)]\nfn helper() {}"] {
                let source = format!("{production}{tail}");
                assert_eq!(before_test_module(&source), source, "an attribute without a module is kept");
            }
        }
    }

    /// An id that no set has draws nothing and raises no error at build time. Every icon id this crate's code
    /// writes as a literal or a `const`, and every icon panel's and dock tab's icon, resolves in the catalog or the
    /// app's set. Other ids built in match arms and tuple tables are not scanned.
    #[test]
    fn every_icon_id_literal_and_panel_icon_resolves() {
        register();
        let resolves = |id: &str| has_icon(&IconId::from(std::borrow::Cow::Owned(id.to_owned())));
        let (mut seen, mut unknown) = (0, Vec::new());
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            for entry in entries {
                let path = entry.unwrap_or_else(|e| panic!("{}: {e}", dir.display())).path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if path.is_dir() {
                    if name != "tests" {
                        stack.push(path);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name.starts_with("tests") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                // Code up to the test module: a test harness's `icon("..")` names a panel, not an icon.
                let code = before_test_module(&text);
                for (number, line) in code.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
                    let literal = |form: &&str| {
                        line.match_indices(*form).filter_map(|(at, form)| line[at + form.len()..].split('"').next()).collect::<Vec<_>>()
                    };
                    for id in FORMS.iter().flat_map(literal).chain(const_icon(line, code)) {
                        seen += 1;
                        if !resolves(id) {
                            unknown.push(format!("{}:{}: {id:?}", path.display(), number + 1));
                        }
                    }
                }
            }
        }
        assert!(seen > 50, "the source scan found only {seen} icon ids");
        let tabs = crate::state::DockTab::ALL.map(crate::state::DockTab::info);
        for (panel, _, icon) in crate::state::ICON_PANELS.iter().chain(tabs.iter()) {
            if !resolves(icon) {
                unknown.push(format!("panel {panel}: {icon:?}"));
            }
        }
        assert!(unknown.is_empty(), "icon ids that no set has: {unknown:#?}");
    }

    /// Appearance (effects) and Pathfinder both lived in the icon column; they used the same
    /// overlapping-squares motif (storytold/vectorcraft#2681).
    #[test]
    fn appearance_panel_icon_is_not_the_pathfinder_icon() {
        let appearance = String::from_utf8_lossy(include_bytes!("../../../assets/icons/dc-appearance.svg"));
        let pathfinder = String::from_utf8_lossy(include_bytes!("../../../assets/icons/dc-pathfinder.svg"));
        assert_ne!(appearance.as_bytes(), pathfinder.as_bytes());
        assert!(appearance.contains("<circle") && !pathfinder.contains("<circle"), "appearance should read as a list, not overlapping squares");
    }

    // Regression test for storytold/vectorcraft#9229: the Stroke panel's three cap icons looked
    // almost the same. The end-of-path line sat at a different x in Round, and the stroke bar was
    // as opaque as the line, so the line vanished where it crossed the bar.
    #[test]
    fn the_cap_icons_mark_the_path_end_in_one_place_over_a_lighter_stroke() {
        let svg = app_svg;
        // The end-of-path line is the icon's last shape, a vertical line `M{x} …V…`.
        let end_line = |icon: &str| -> String {
            let last = icon.rsplit("<path").next().unwrap_or_default();
            last.split('"').nth(1).unwrap_or_default().to_string()
        };
        let stroke_opacity = |icon: &str| -> f32 {
            icon.split(r#"fill-opacity=""#).nth(1).and_then(|s| s.split('"').next()).and_then(|v| v.parse().ok()).unwrap_or(1.0)
        };
        let icons = [("butt", svg("dc-cap-butt")), ("round", svg("dc-cap-round")), ("square", svg("dc-cap-square"))];
        let butt_end = end_line(&icons[0].1);
        assert!(butt_end.starts_with('M') && butt_end.contains('V'), "the butt cap icon ends with a vertical end-of-path line: {butt_end}");
        for (name, icon) in &icons {
            assert_eq!(end_line(icon), butt_end, "the {name} cap icon marks the end of the path where the butt cap icon does");
            assert!(stroke_opacity(icon) < 1.0, "the {name} cap icon's stroke is lighter than its end-of-path line");
        }
        // The stroke bar, everything before the end-of-path line, shows each cap differently.
        let bar = |icon: &str| -> String { icon.rsplit_once("<path").map(|(b, _)| b.to_string()).unwrap_or_default() };
        for (i, (a, icon_a)) in icons.iter().enumerate() {
            for (b, icon_b) in &icons[i + 1..] {
                assert_ne!(bar(icon_a), bar(icon_b), "the {a} and {b} cap icons draw the same stroke");
            }
        }
    }

    /// These tools used general-purpose library icons whose picture did not show the tool (a tornado
    /// for Spiral, waves for Warp, a printer for Print Tiling). Each has an icon drawn for
    /// VectorCraft that no other tool uses.
    #[test]
    fn tools_with_drawn_icons_do_not_fall_back_to_library_icons() {
        let tools = [
            "spiral",
            "rectangle",
            "blobBrush",
            "shaper",
            "rotate",
            "scale",
            "warp",
            "artboard",
            "printTiling",
            "measureInspect",
            "parametricShape",
            "tangentCircle",
        ];
        for id in tools {
            let name = tool_icon(vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon);
            assert!(name.starts_with("dc-"), "{id} maps to {name}, a library icon");
            assert!(resolves(name), "{id} maps to {name}, which isn't an icon");
            let shared: Vec<&str> =
                vectorcraft_tools::catalog::all_tools().filter(|t| t.id != id && tool_icon(t.icon) == name).map(|t| t.id).collect();
            assert!(shared.is_empty(), "{id} shares {name} with {shared:?}");
        }
    }

    // Regression test for #479: the Add and Delete Anchor Point tools' icons were drawn apart from
    // the Pen tool's, so the three tools didn't read as one family. They are the Pen's pen with a
    // plus or a minus beside it.
    #[test]
    fn the_add_and_delete_anchor_tool_icons_are_the_pen_icon_with_a_badge() {
        let svg = |tool: &str| app_svg(tool_icon(tool));
        let shapes =
            |svg: &str| svg.lines().map(|l| l.trim().to_string()).filter(|l| l.starts_with("<path") || l.starts_with("<circle")).collect::<Vec<_>>();
        let pen = shapes(&svg("tool-pen"));
        assert!(!pen.is_empty(), "the Pen's icon has shapes");
        let (add, delete) = (shapes(&svg("tool-pen-add")), shapes(&svg("tool-pen-delete")));
        for (tool, icon) in [("tool-pen-add", &add), ("tool-pen-delete", &delete)] {
            for shape in &pen {
                assert!(icon.contains(shape), "{tool}'s icon lacks the Pen's {shape}");
            }
            assert!(icon.len() > pen.len(), "{tool}'s icon has a badge of its own");
        }
        assert_ne!(add, delete, "plus and minus differ");
    }

    /// The seven type tools each have an icon of their own, drawn for VectorCraft (the vertical
    /// Area and Path tools used to borrow the horizontal ones' icons).
    #[test]
    fn every_type_tool_has_its_own_icon_with_the_same_t() {
        let tools = ["type", "areaType", "typeOnPath", "verticalType", "verticalAreaType", "verticalTypeOnPath", "touchType"];
        let names: Vec<&'static str> = tools.iter().map(|id| tool_icon(vectorcraft_tools::catalog::tool_info(id).unwrap().icon)).collect();
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), tools.len(), "{names:?}");
        for name in &names {
            assert!(name.starts_with("dc-"), "{name} is drawn for VectorCraft");
            assert!(resolves(name), "{name}");
        }
    }

    /// Every toolbar selection resolves every tool, the add-ons included, to a drawing of its own. Quiet's missing
    /// drawings fall back to the chosen shared set, never a blank or dashed placeholder.
    #[test]
    fn every_tool_has_an_icon_no_other_tool_uses() {
        register();
        craft::ui::primitives::register_app_icons(&CLASSIC_ICONS);
        for scheme in crate::theme::Scheme::ALL {
            for shared in ["current", "classic"] {
                let prefs = vectorcraft_engine::Prefs {
                    ui_color_scheme: scheme.id().into(),
                    ui_tool_icons: shared.into(),
                    ..Default::default()
                };
                let set = ToolbarIcons::of(&prefs);
                let mut users: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
                for tool in vectorcraft_tools::catalog::all_tools() {
                    let name = set.tool_icon(tool.icon);
                    assert!(resolves(name) && name != "rect_dashed", "{scheme:?}/{shared}: {} has no drawing of its own: {name}", tool.id);
                    users.entry(name).or_default().push(tool.id);
                }
                let duplicates: Vec<_> = users.iter().filter(|(_, tools)| tools.len() > 1).collect();
                assert!(duplicates.is_empty(), "{scheme:?}/{shared}: tools that share an icon: {duplicates:?}");
            }
        }
    }

    /// Each icon a plug-in's manifest may name for its tool is drawn as itself.
    #[test]
    fn every_icon_a_plugin_tool_may_name_resolves() {
        for name in vectorcraft_plugins::tool::ICONS {
            assert_eq!(tool_icon(name), *name);
            assert!(resolves(tool_icon(name)), "{name}");
        }
    }

    /// An unresolved name draws the fallback square silently, and the registration only logs a refused
    /// icon: this is what notices either, for the command icon set too.
    #[test]
    fn every_name_tool_icon_returns_resolves_and_no_app_icon_is_refused() {
        for tool in vectorcraft_tools::catalog::all_tools() {
            let name = tool_icon(tool.icon);
            assert!(resolves(name), "{} maps to {name}, which no icon set has", tool.icon);
        }
        let catalog = icon_names();
        for (name, _) in APP_ICONS.icons.iter().chain(LUCIDE_APP_ICONS.icons).chain(QUIET_ICONS.icons) {
            assert!(!catalog.contains(name), "{name} is in the catalog: the app's copy is refused");
        }
        // The command icon set registers after the others, so a name they have would refuse its icon.
        for (name, _) in QUIET_ICONS.icons {
            assert!(resolves(name), "{name}: the Quiet drawing was refused");
            assert!(!APP_ICONS.icons.iter().chain(LUCIDE_APP_ICONS.icons).chain(CLASSIC_ICONS.icons).any(|(other, _)| other == name));
        }
        let earlier = || {
            APP_ICONS.icons
                .iter()
                .chain(LUCIDE_APP_ICONS.icons)
                .chain(CLASSIC_ICONS.icons)
                .chain(QUIET_ICONS.icons)
                .chain(crate::cursors::CURSOR_ICONS.icons)
        };
        let mut seen = std::collections::HashSet::new();
        for (name, _) in crate::custom_toolbars::icons::COMMAND_ICONS.icons {
            assert!(!catalog.contains(name) && !earlier().any(|(n, _)| n == name), "{name} would be refused");
            assert!(seen.insert(name), "{name} is in the command icon set twice");
        }
    }

    /// Tool Icons › Classic has an icon for every tool the Current set has: one that resolves and is not a
    /// placeholder. None of the Classic set's own icons is refused for a name the catalog or the app's set has.
    #[test]
    fn the_classic_set_has_an_icon_for_every_tool() {
        register();
        craft::ui::primitives::register_app_icons(&CLASSIC_ICONS);
        for tool in vectorcraft_tools::catalog::all_tools() {
            let name = ToolIcons::Classic.tool_icon(tool.icon);
            assert!(resolves(name) && name != "rect_dashed" && name != "square-dashed", "{} has no Classic icon: {name}", tool.id);
        }
        let catalog = icon_names();
        for (name, _) in CLASSIC_ICONS.icons {
            assert!(!catalog.contains(name) && !APP_ICONS.icons.iter().any(|(n, _)| n == name), "{name} would be refused");
        }
    }

    /// Classic shows the tool icons of 0.24: the app's own drawings where the catalog now has an icon of the same
    /// name. Classic is the default; Current keeps this version's icons; Spiral and the tools added since 0.24 show
    /// the same icon in both sets.
    #[test]
    fn classic_shows_the_tool_icons_of_0_24_and_is_the_default() {
        assert_eq!(ToolIcons::default(), ToolIcons::Classic);
        assert_eq!(ToolIcons::of(&vectorcraft_engine::Prefs::default()), ToolIcons::Classic);
        let current = vectorcraft_engine::Prefs { ui_tool_icons: "current".into(), ..Default::default() };
        assert_eq!(ToolIcons::of(&current), ToolIcons::Current);
        let icon = |set: ToolIcons, id: &str| set.tool_icon(vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon);
        let then = [
            ("rectangle", "classic-square"),
            ("zoom", "zoom-in"),
            ("eyedropper", "pipette"),
            ("hand", "classic-hand"),
            ("warp", "waves"),
            ("measureInspect", "classic-ruler"),
            ("columnGraph", "chart-column"),
        ];
        for (id, icon_then) in then {
            assert_eq!(icon(ToolIcons::Classic, id), icon_then, "{id}");
            assert_ne!(icon(ToolIcons::Current, id), icon_then, "{id}");
        }
        for id in ["selection", "pen", "spiral", "circle", "fillArea", "box3d", "symbolSprayer", "symbolSizer", "barGraph", "perspectiveSelection"] {
            assert_eq!(icon(ToolIcons::Classic, id), icon(ToolIcons::Current, id), "{id}");
        }
        // The Classic set's own icons are the app's drawings of the same name.
        for (name, svg) in CLASSIC_ICONS.icons {
            let file = name.strip_prefix("classic-").unwrap_or_else(|| panic!("{name}"));
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../assets/icons/{file}.svg"));
            assert_eq!(std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())), *svg, "{name}");
        }
    }

    /// In Classic the Enclosing Lasso and Slice Selection tools no longer borrow the Lasso's and the Slice's icon:
    /// each shows a drawing of its own, and the Lasso and Slice keep theirs.
    #[test]
    fn classic_enclosing_lasso_and_slice_selection_have_their_own_icons() {
        register();
        craft::ui::primitives::register_app_icons(&CLASSIC_ICONS);
        let icon = |id: &str| ToolIcons::Classic.tool_icon(vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon);
        for (tool, shared) in [("enclosingLasso", "lasso"), ("sliceSelection", "slice")] {
            assert_ne!(icon(tool), icon(shared), "{tool} borrows {shared}'s Classic icon");
            assert!(resolves(icon(tool)), "{tool} maps to {}, which isn't an icon", icon(tool));
        }
        assert_eq!(icon("lasso"), "classic-lasso");
        assert_eq!(icon("slice"), "slice");
    }

    /// A tool whose current icon was redrawn after 0.24 keeps the 0.24 drawing in Classic: Classic and Current name
    /// different icons, and the Classic one's document is not the current one's.
    #[test]
    fn classic_keeps_the_0_24_drawing_of_a_redrawn_tool_icon() {
        let svg = |name: &str| APP_ICONS.icons.iter().find(|(n, _)| *n == name).map(|(_, svg)| *svg);
        for id in ["blend", "pathEraser", "width"] {
            let icon = vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon;
            let (classic, current) = (ToolIcons::Classic.tool_icon(icon), ToolIcons::Current.tool_icon(icon));
            assert_ne!(classic, current, "{id} shows the redrawn icon in Classic");
            let (classic_svg, current_svg) = (svg(classic), svg(current));
            assert!(classic_svg.is_some() && current_svg.is_some(), "{id}: {classic} and {current} are app icons");
            assert_ne!(classic_svg, current_svg, "{id}: {classic} is a copy of {current}");
        }
    }
}
