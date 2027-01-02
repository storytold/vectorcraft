//! The app's own icon set, registered beside the framework's catalog, and the map from tool names to icons.

use craft::ui::primitives::{AppIcons, icon_names};

use crate::icon_data::{DC_ARROW_FILL, DC_SHARED_POINTS_FILL, ICONS, LUCIDE_ICONS};

/// The fills of the Selection arrow, black, and of the Direct Selection and Shared Points arrows, white, whatever the
/// theme, as users know them, under an outline in the theme's colour.
const FILLS: &[(&str, &[u8], [u8; 4])] = &[
    ("dc-selection", DC_ARROW_FILL, [0, 0, 0, 255]),
    ("dc-direct", DC_ARROW_FILL, [255, 255, 255, 255]),
    ("dc-shared-points", DC_SHARED_POINTS_FILL, [255, 255, 255, 255]),
];

/// The app's own icons, for `register_app_icons`. The stroke width is the documents' own, so the framework redraws
/// their strokes at the width it draws the catalog's.
pub static APP_ICONS: AppIcons = AppIcons::new("vectorcraft", Some(1.5), ICONS).with_fills(FILLS);

/// The icons after Lucide's that the catalog lacks, redrawn with the stroke width of the app's own.
pub static LUCIDE_APP_ICONS: AppIcons = AppIcons::new("vectorcraft-lucide", Some(1.5), LUCIDE_ICONS);

/// Registers the app's icon sets beside the framework's catalog.
pub fn register() {
    craft::ui::primitives::register_app_icons(&APP_ICONS);
    craft::ui::primitives::register_app_icons(&LUCIDE_APP_ICONS);
    craft::ui::primitives::register_app_icons(&CLASSIC_ICONS);
    craft::ui::primitives::register_app_icons(&HALO_ICONS);
}

/// Panel icon for Shortcut Halo Settings, registered separately so `CLASSIC_ICONS` holds only `classic-*` drawings.
const HALO: &[(&str, &[u8])] = &[
    ("dc-shortcut-halo", br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="2"/><circle cx="12" cy="4.2" r="1.8"/><circle cx="18.8" cy="8.1" r="1.8"/><circle cx="18.8" cy="15.9" r="1.8"/><circle cx="12" cy="19.8" r="1.8"/><circle cx="5.2" cy="15.9" r="1.8"/><circle cx="5.2" cy="8.1" r="1.8"/><path d="M12 10V6"/></svg>"#),
];

/// Shortcut Halo's own icon set, for `register_app_icons`.
pub static HALO_ICONS: AppIcons = AppIcons::new("vectorcraft-halo", Some(1.5), HALO);

/// Tool icons under names of their own: the framework's catalog has a `star` too and would draw it in place of the
/// app's file, which both sets show. The Enclosing Lasso and Slice Selection tools have Classic drawings of their own.
const CLASSIC: &[(&str, &[u8])] = &[
    ("classic-lasso-enclosing", include_bytes!("../../../assets/icons/lasso-enclosing.svg")),
    ("classic-slice-select", include_bytes!("../../../assets/icons/slice-select.svg")),
    ("classic-star", include_bytes!("../../../assets/icons/star.svg")),
];

/// The tool icons the app's set does not hold, for `register_app_icons`.
pub static CLASSIC_ICONS: AppIcons = AppIcons::new("vectorcraft-classic", Some(1.5), CLASSIC);

/// The pictures the tools are shown with (Preferences › User Interface › Tool Icons, `uiToolIcons`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToolIcons {
    /// The tool icons of this version.
    Current,
    /// Version 0.24's choice of tool icons, redrawn with more detail. Tools whose redrawn icon serves both sets, such as
    /// Rectangle, Zoom and Artboard, show it here too. Every tool shows an icon no other tool shows: the
    /// tools that showed another tool's icon in 0.24 (the Symbolism tools other than the Symbol Sprayer, the Graph tools
    /// other than the Column Graph, the Perspective Selection tool and the Path Precision Tools add-on's Corner, Slide
    /// Anchor and Shared Edge tools) show their current icons.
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

    /// The icon this set shows for the tool with the id `tool`.
    pub fn of_tool(self, tool: &str) -> &'static str {
        vectorcraft_tools::tool_info(tool).map_or("square-dashed", |info| self.tool_icon(info.icon))
    }
}

/// The icon Classic shows for the tool-catalogue icon name `name`, where it differs from [`tool_icon`]'s. `None` for a
/// tool that shows the same icon in both sets, and for the tools added since 0.24 and the 3D Box tool, which had no icon
/// of its own then. `None` also for a tool whose 0.24 icon was another tool's, such as the Symbol Shifter's (the Symbol
/// Sprayer's) or the Bar Graph's (the Column Graph's), so that each tool shows an icon of its own.
fn classic_tool_icon(name: &str) -> Option<&'static str> {
    Some(match name {
        "tool-lasso" => "dc-lasso-tool",
        "tool-lasso-enclosing" => "classic-lasso-enclosing",
        "tool-blob-brush" => "dc-blob-brush-tool",
        "tool-rotate" => "dc-rotate-tool",
        "tool-scale" => "dc-scale-tool",
        "tool-graph" => "dc-graph-column-tool",
        "tool-slice" => "dc-slice-tool",
        "tool-slice-select" => "classic-slice-select",
        "tool-print-tiling" => "dc-print-tiling-tool",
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
        "dc-arrow-extend" => "dc-arrow-extend-classic",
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
        "tool-shared-points" => "dc-shared-points",
        "tool-magic-wand" => "dc-magic-wand",
        "tool-lasso" => "dc-lasso",
        "tool-lasso-enclosing" => "dc-lasso-enclosing",
        "tool-pen" => "dc-pen",
        "tool-pen-add" => "dc-pen-add",
        "tool-pen-delete" => "dc-pen-delete",
        "tool-anchor" => "dc-pen-convert",
        "tool-quick-pen" => "dc-quick-pen",
        "tool-curvature" => "dc-curvature",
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
        "tool-star" => "classic-star",
        "tool-flare" => "dc-flare",
        "tool-brush" => "dc-paintbrush",
        "tool-blob-brush" => "dc-blob-brush",
        "tool-shaper" => "dc-shaper",
        "tool-pencil" => "dc-pencil",
        "tool-smooth" => "dc-smooth",
        "tool-path-eraser" => "dc-path-eraser",
        "tool-join" => "dc-join",
        "tool-eraser" => "dc-eraser",
        "tool-scissors" => "dc-scissors",
        "tool-knife" => "dc-knife",
        "tool-mirror-cut" => "dc-mirror-cut",
        "tool-line-cut" => "dc-line-cut",
        "tool-rect-cut" => "dc-rect-cut",
        "tool-rotate" => "dc-rotate",
        "tool-reflect" => "dc-reflect",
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
        "tool-eyedropper" => "pipette",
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
        "tool-hand" => "dc-hand",
        "tool-rotate-view" => "dc-rotate-view",
        "tool-print-tiling" => "dc-print-tiling",
        "tool-zoom" => "dc-zoom",
        // The icon a plug-in's tool draws itself goes by the tool's id (`crate::plugin_icons`).
        own if vectorcraft_tools::plugin_tool::plugin_id(own).is_some() => vectorcraft_plugins::registry::intern(own),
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
        for set in [&APP_ICONS, &LUCIDE_APP_ICONS, &CLASSIC_ICONS, &HALO_ICONS, &crate::custom_toolbars::icons::COMMAND_ICONS] {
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

    /// The coverage, 0 to 255, of the drawn icon `name` at a point of its 24-unit box.
    fn icon_coverage(name: &str) -> impl Fn(f32, f32) -> i32 {
        const SCALE: f32 = 10.0;
        let svg = APP_ICONS.icons.iter().chain(crate::custom_toolbars::icons::COMMAND_ICONS.icons).find(|(n, _)| *n == name);
        let svg = svg.unwrap_or_else(|| panic!("{name} isn't an app icon")).1;
        let side = (24.0 * SCALE) as u32;
        let image = craft::ui::primitives::svg_tree::rasterise(svg, side, side).unwrap_or_else(|| panic!("{name} does not draw"));
        move |x, y| i32::from(image[((x * SCALE) as usize, (y * SCALE) as usize)].a())
    }

    /// The least difference in coverage at which a line stands out from what is beside it.
    const STANDS_OUT: i32 = 64;

    /// The app paints an icon in one ink by its coverage, so a white line drawn to part two shapes would show as ink.
    /// The arrow has a real gap to the dashed line it reaches. The box's fold lines run over its tint, which shows
    /// lighter between their dashes.
    #[test]
    fn the_gaps_in_an_icon_are_lighter_than_its_lines() {
        let arrow = icon_coverage("dc-arrow-extend");
        let (dash, gap, head) = (arrow(14.64, 4.02), arrow(14.64, 6.68), arrow(15.55, 12.0));
        assert_eq!(gap, 0, "the arrow and the dashed line it reaches run together");
        assert!(dash >= STANDS_OUT && head >= STANDS_OUT, "the arrow ({head}) and the dashed line ({dash}) are drawn");
        let net = icon_coverage("dc-check-fold-lines");
        let (dash, between) = (net(7.56, 6.03), net(9.2, 6.03));
        assert!(dash >= between + STANDS_OUT, "the fold line's dashes ({dash}) stand out from the tint between them ({between})");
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

    /// An id that no set has draws nothing and raises no error at build time. Every icon id the code of this crate and
    /// of the dialogs' crate writes as a literal or a `const`, and every icon panel's and dock tab's icon, resolves in the catalog or the
    /// app's set. The ids in `cursors.rs` can also name the pointers of `CURSOR_ICONS`. Other ids built in match arms and
    /// tuple tables are not scanned.
    #[test]
    fn every_icon_id_literal_and_panel_icon_resolves() {
        register();
        let cursors: std::collections::HashSet<&str> = crate::cursors::CURSOR_ICONS.icons.iter().map(|(name, _)| *name).collect();
        // The set of the custom toolbars' buttons is registered only when a toolbar holds one of them, so its icons do not
        // count here, whether or not another test has registered it.
        let commands: std::collections::HashSet<&str> = crate::custom_toolbars::icons::COMMAND_ICONS.icons.iter().map(|(name, _)| *name).collect();
        let resolves = |id: &str| !commands.contains(id) && has_icon(&IconId::from(std::borrow::Cow::Owned(id.to_owned())));
        let (mut seen, mut unknown) = (0, Vec::new());
        let here = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR"));
        let mut stack = vec![here.join("src"), here.join("../ui-dialogs/src")];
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
                    // A button of the Contextual Task Bar: `items.push((tl!("Label"), "<id>", …`.
                    let task_bar = line.trim_start().strip_prefix("items.push((tl!(").and_then(|rest| rest.split_once("\"), \""));
                    // An empty id is a button that shows its label alone.
                    let task_bar = task_bar.and_then(|(_, rest)| rest.split('"').next()).filter(|id| !id.is_empty());
                    for id in FORMS.iter().flat_map(literal).chain(const_icon(line, code)).chain(task_bar) {
                        seen += 1;
                        let cursor = path == here.join("src/cursors.rs") && cursors.contains(id);
                        if !cursor && !resolves(id) {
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

    /// The Symbols panel showed a spray can, the picture of the Symbol Sprayer tool, and the Glyphs panel showed a text
    /// cursor (storytold/vectorcraft#13988).
    #[test]
    fn symbols_and_glyphs_panel_icons_are_not_a_spray_can_or_a_text_cursor() {
        let panel = |id: &str| crate::state::rail_panel(id).unwrap_or_else(|| panic!("{id} is a panel")).2;
        let symbols = panel("symbols");
        assert!(resolves(symbols), "{symbols} is not an icon");
        assert!(!symbols.contains("spray"), "{symbols} pictures a spray can, as the Symbol Sprayer tool does");
        assert_ne!(app_svg(symbols), app_svg(tool_icon("tool-symbol")), "the panel and the Symbol Sprayer tool share a drawing");
        let glyphs = panel("glyphs");
        assert!(resolves(glyphs), "{glyphs} is not an icon");
        assert!(!glyphs.contains("cursor"), "{glyphs} pictures a text cursor");
    }

    // Regression test for storytold/vectorcraft#9229: the Stroke panel's three cap icons looked
    // almost the same. The end-of-path line sat at a different x in Round, and the stroke bar was
    // as opaque as the line, so the line vanished where it crossed the bar.
    #[test]
    fn the_cap_icons_mark_the_path_end_in_one_place_over_a_lighter_stroke() {
        // Above the stroke an icon has the line alone, so the middle of its ink there is where the path ends.
        let end_of = |icon: &dyn Fn(f32, f32) -> i32| {
            let inked: Vec<f32> = (0..240).map(|x| x as f32 / 10.0).filter(|&x| icon(x, 4.5) > 0).collect();
            (inked[0] + inked[inked.len() - 1]) / 2.0
        };
        let end = end_of(&icon_coverage("dc-cap-butt"));
        // The line runs past the stroke above and below, and through it.
        for name in ["dc-cap-butt", "dc-cap-round", "dc-cap-square"] {
            let icon = icon_coverage(name);
            assert!((end_of(&icon) - end).abs() < 0.1, "{name} ends the path at {}, the butt cap at {end}", end_of(&icon));
            for (y, place) in [(4.5, "above the stroke"), (10.2, "in the stroke"), (19.5, "below the stroke")] {
                let (line, beside) = (icon(end, y), icon(end - 2.65, y));
                assert!(line >= beside + STANDS_OUT, "{name}: the end-of-path line ({line}) does not stand out {place} ({beside})");
            }
            assert!(icon(end - 2.65, 10.2) > 0, "{name} draws no stroke up to the end of the path");
        }
        // Past the end of the path: nothing for Butt, a full corner for Square, and Round's curve inside that corner.
        let past = |name: &str| (icon_coverage(name)(end + 2.85, 10.2) > 0, icon_coverage(name)(end + 4.35, 7.5) > 0);
        assert_eq!([past("dc-cap-butt"), past("dc-cap-round"), past("dc-cap-square")], [(false, false), (true, false), (true, true)]);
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
            "parallelOffset",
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
    // the Pen tool's, so the tools didn't read as one family. The Pen's icon is a nib alone, and every
    // other pen tool shows the same nib with a badge of its own beside it.
    #[test]
    fn the_pen_tools_show_the_pen_icon_with_a_badge_each() {
        // The nib is the icon's turned group; the badge follows it.
        let split = |tool: &str| -> (String, String) {
            let svg = app_svg(tool_icon(tool));
            let (nib, badge) = svg.split_once("</g>").unwrap_or_else(|| panic!("{tool}'s icon has a nib group"));
            let nib = nib.split_once("<g ").unwrap_or_else(|| panic!("{tool}'s icon has a nib group")).1;
            (nib.to_owned(), badge.trim().trim_end_matches("</svg>").to_owned())
        };
        let (pen, no_badge) = split("tool-pen");
        assert!(pen.matches("<path").count() == 2, "the nib has a light and a shaded half: {pen}");
        assert_eq!(no_badge, "", "the Pen shows the nib alone");
        let mut badges = std::collections::HashSet::new();
        for tool in ["tool-pen-add", "tool-pen-delete", "tool-anchor", "tool-curvature", "tool-quick-pen", "dc-smart-pen"] {
            let (nib, badge) = split(tool);
            assert_eq!(nib, pen, "{tool} shows the Pen's nib");
            assert!(!badge.is_empty(), "{tool} has a badge");
            assert!(badges.insert(badge), "{tool} shares its badge with another pen tool");
        }
        assert_eq!((tool_icon("tool-pen-add"), tool_icon("tool-pen-delete")), ("dc-pen-add", "dc-pen-delete"), "each tool shows its own badge");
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

    /// In both tool icon sets, every cataloged tool, the add-ons' included, maps to an existing icon that is not the
    /// dashed placeholder and that no other tool uses.
    #[test]
    fn every_tool_has_an_icon_no_other_tool_uses() {
        register();
        for set in [ToolIcons::Current, ToolIcons::Classic] {
            let mut users: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
            for tool in vectorcraft_tools::catalog::all_tools() {
                let name = set.tool_icon(tool.icon);
                assert!(resolves(name) && name != "rect_dashed", "{set:?}: {} maps to {name}, which isn't an icon of its own", tool.id);
                users.entry(name).or_default().push(tool.id);
            }
            let shared: Vec<_> = users.iter().filter(|(_, tools)| tools.len() > 1).collect();
            assert!(shared.is_empty(), "{set:?}: tools that share an icon: {shared:?}");
        }
    }

    /// Both sets draw every tool from the app's own files. A name the framework's catalog holds would draw the
    /// framework's picture instead.
    #[test]
    fn both_sets_draw_every_tool_from_the_apps_own_icons() {
        let own = |name: &str| APP_ICONS.icons.iter().chain(LUCIDE_APP_ICONS.icons).chain(CLASSIC_ICONS.icons).any(|(n, _)| *n == name);
        let catalog = icon_names();
        for set in [ToolIcons::Current, ToolIcons::Classic] {
            for tool in vectorcraft_tools::catalog::all_tools() {
                let name = set.tool_icon(tool.icon);
                assert!(own(name) && !catalog.contains(&name), "{set:?}: {} shows {name}, which isn't the app's own drawing", tool.id);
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
        for (name, _) in APP_ICONS.icons.iter().chain(LUCIDE_APP_ICONS.icons) {
            assert!(!catalog.contains(name), "{name} is in the catalog: the app's copy is refused");
        }
        // The command icon set registers after the others, so a name they have would refuse its icon.
        let earlier = || {
            APP_ICONS
                .icons
                .iter()
                .chain(LUCIDE_APP_ICONS.icons)
                .chain(CLASSIC_ICONS.icons)
                .chain(HALO_ICONS.icons)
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
        for tool in vectorcraft_tools::catalog::all_tools() {
            let name = ToolIcons::Classic.tool_icon(tool.icon);
            assert!(resolves(name) && name != "rect_dashed" && name != "square-dashed", "{} has no Classic icon: {name}", tool.id);
        }
        let catalog = icon_names();
        for (name, _) in CLASSIC_ICONS.icons {
            assert!(!catalog.contains(name) && !APP_ICONS.icons.iter().any(|(n, _)| n == name), "{name} would be refused");
        }
    }

    /// Classic is the default and has drawings of its own for tools such as Lasso and Rotate; Current keeps this
    /// version's icons. Tools such as Rectangle, Zoom and Spiral, and the tools added since 0.24, show the same icon in
    /// both sets.
    #[test]
    fn classic_has_drawings_of_its_own_and_is_the_default() {
        assert_eq!(ToolIcons::default(), ToolIcons::Classic);
        assert_eq!(ToolIcons::of(&vectorcraft_engine::Prefs::default()), ToolIcons::Classic);
        let current = vectorcraft_engine::Prefs { ui_tool_icons: "current".into(), ..Default::default() };
        assert_eq!(ToolIcons::of(&current), ToolIcons::Current);
        let icon = |set: ToolIcons, id: &str| set.tool_icon(vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon);
        let classic = [("lasso", "dc-lasso-tool"), ("rotate", "dc-rotate-tool"), ("columnGraph", "dc-graph-column-tool")];
        for (id, own) in classic {
            assert_eq!(icon(ToolIcons::Classic, id), own, "{id}");
            assert_ne!(icon(ToolIcons::Current, id), own, "{id}");
        }
        for id in [
            "selection",
            "pen",
            "magicWand",
            "zoom",
            "eyedropper",
            "hand",
            "star",
            "rectangle",
            "warp",
            "measureInspect",
            "spiral",
            "circle",
            "fillArea",
            "box3d",
            "symbolSprayer",
            "symbolSizer",
            "barGraph",
            "perspectiveSelection",
        ] {
            assert_eq!(icon(ToolIcons::Classic, id), icon(ToolIcons::Current, id), "{id}");
        }
        // The Classic set's own icons are the app's drawings of the same name.
        for (name, svg) in CLASSIC_ICONS.icons {
            let file = name.strip_prefix("classic-").unwrap_or_else(|| panic!("{name}"));
            let path = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join(format!("../../assets/icons/{file}.svg"));
            assert_eq!(std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())), *svg, "{name}");
        }
    }

    /// In Classic the Enclosing Lasso and Slice Selection tools no longer borrow the Lasso's and the Slice's icon:
    /// each shows a drawing of its own, and the Lasso and Slice keep theirs.
    #[test]
    fn classic_enclosing_lasso_and_slice_selection_have_their_own_icons() {
        register();
        let icon = |id: &str| ToolIcons::Classic.tool_icon(vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon);
        for (tool, shared) in [("enclosingLasso", "lasso"), ("sliceSelection", "slice")] {
            assert_ne!(icon(tool), icon(shared), "{tool} borrows {shared}'s Classic icon");
            assert!(resolves(icon(tool)), "{tool} maps to {}, which isn't an icon", icon(tool));
        }
        assert_eq!(icon("lasso"), "dc-lasso-tool");
        assert_eq!(icon("slice"), "dc-slice-tool");
    }

    /// A tool with a Classic drawing in the app's set does not show the current one in Classic: Classic and Current name
    /// different icons, and the Classic one's document is not the current one's.
    #[test]
    fn classic_and_current_draw_these_tools_differently() {
        let svg = |name: &str| APP_ICONS.icons.iter().find(|(n, _)| *n == name).map(|(_, svg)| *svg);
        for id in ["blend", "pathEraser", "width", "extendPath"] {
            let icon = vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool")).icon;
            let (classic, current) = (ToolIcons::Classic.tool_icon(icon), ToolIcons::Current.tool_icon(icon));
            assert_ne!(classic, current, "{id} shows the redrawn icon in Classic");
            let (classic_svg, current_svg) = (svg(classic), svg(current));
            assert!(classic_svg.is_some() && current_svg.is_some(), "{id}: {classic} and {current} are app icons");
            assert_ne!(classic_svg, current_svg, "{id}: {classic} is a copy of {current}");
        }
    }
}
