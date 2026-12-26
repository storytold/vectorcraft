//! A panel's display sizes: the double triangle in its group's header steps through them
//! (`window.panel.cycleOptions`). A size is a set of the panel's Hide Options, Hide Thumbnails
//! and Show Options states, the ones its panel menu already sets, so the menu and the control
//! always agree. The sizes go from the largest to the smallest, and the smallest is followed by
//! the largest again. A panel whose parts are in no size's states goes to its largest size.

use craft::ui::contract::TooltipSpec;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::panels::{part_hidden, set_part_hidden};

/// A part of a panel that can be hidden.
#[derive(Clone, Copy, Debug)]
enum Part {
    /// A Hide flag of the panels' hidden parts ([`part_hidden`]), true while hidden.
    Hide(&'static str),
    /// The Character panel's rendered Hide Options state.
    CharacterOptions,
    /// The Paragraph panel's rendered Hide Options state.
    ParagraphOptions,
    /// The Stroke panel's rendered Hide Options state.
    StrokeOptions,
    /// The Transparency panel's rendered Hide Options state.
    TransparencyOptions,
    /// The Transparency panel's rendered Hide Thumbnails state.
    TransparencyThumbnails,
    /// The Color panel's Hide Options, kept with its panel state.
    ColorOptions,
    /// The Info panel's Hide Options, which its panel menu flips too.
    InfoOptions,
    /// The Flattener Preview panel's Show Options.
    FlattenerOptions,
}

/// A panel that has display sizes: its parts, and the parts each size hides, largest first.
struct Sizes {
    panel: &'static str,
    parts: &'static [Part],
    sizes: &'static [&'static [bool]],
}

/// Options shown, then hidden.
const OPTIONS: &[&[bool]] = &[&[false], &[true]];

/// The panels with display sizes.
const PANELS: &[Sizes] = &[
    Sizes { panel: "align", parts: &[Part::Hide("align-hide-options")], sizes: OPTIONS },
    Sizes { panel: "attributes", parts: &[Part::Hide("attr-hide-options")], sizes: OPTIONS },
    Sizes { panel: "character", parts: &[Part::CharacterOptions], sizes: OPTIONS },
    Sizes { panel: "color", parts: &[Part::ColorOptions], sizes: OPTIONS },
    Sizes { panel: crate::panels::flattener_preview::ID, parts: &[Part::FlattenerOptions], sizes: OPTIONS },
    Sizes { panel: "gradient", parts: &[Part::Hide("gradient-hide-options")], sizes: OPTIONS },
    Sizes { panel: "info", parts: &[Part::InfoOptions], sizes: OPTIONS },
    Sizes { panel: "paragraph", parts: &[Part::ParagraphOptions], sizes: OPTIONS },
    Sizes { panel: "stroke", parts: &[Part::StrokeOptions], sizes: OPTIONS },
    Sizes { panel: "transform", parts: &[Part::Hide("xf-hide-options")], sizes: OPTIONS },
    // Thumbnails and options, then thumbnails alone, then neither.
    Sizes {
        panel: "transparency",
        parts: &[Part::TransparencyThumbnails, Part::TransparencyOptions],
        sizes: &[&[false, false], &[false, true], &[true, true]],
    },
];

fn sizes_of(panel: &str) -> Option<&'static Sizes> {
    PANELS.iter().find(|s| s.panel == panel)
}

/// Whether `panel` has display sizes, whether or not it can change size in the current context.
pub(crate) fn has_sizes(panel: &str) -> bool {
    sizes_of(panel).is_some()
}

/// Why the panel cannot change display size in the current context.
fn unavailable(app: &VectorcraftApp, panel: &str) -> Option<&'static str> {
    use crate::panels::{character, flattener_preview, paragraph, transform};

    match panel {
        "character" if !character::has_text(app) => Some(tl!("Select text to change this panel's size")),
        "paragraph" if paragraph::shows_only_empty_state(app) => Some(tl!("Select text to change this panel's size")),
        "transform" | flattener_preview::ID if app.session.active().is_none() => Some(tl!("Open a document to change this panel's size")),
        "transform" if !transform::has_object_options(app) => Some(tl!("Switch to object controls to change this panel's size")),
        _ => None,
    }
}

fn hidden(app: &VectorcraftApp, part: Part) -> bool {
    match part {
        Part::Hide(key) => part_hidden(app, key),
        Part::CharacterOptions => app.ui.character_hide_options,
        Part::ParagraphOptions => app.ui.paragraph_hide_options,
        Part::StrokeOptions => app.ui.stroke_panel.hide_options,
        Part::TransparencyOptions => app.ui.transparency_panel.hide_options,
        Part::TransparencyThumbnails => app.ui.transparency_panel.hide_thumbs,
        Part::ColorOptions => app.ui.color_panel.hide_options,
        Part::InfoOptions => app.ui.info_hide_options,
        Part::FlattenerOptions => !app.ui.flattener_preview.show_options,
    }
}

fn set_hidden(app: &mut VectorcraftApp, part: Part, hide: bool) {
    match part {
        Part::Hide(key) => set_part_hidden(app, key, hide),
        Part::CharacterOptions => app.ui.character_hide_options = hide,
        Part::ParagraphOptions => app.ui.paragraph_hide_options = hide,
        Part::StrokeOptions => app.ui.stroke_panel.hide_options = hide,
        Part::TransparencyOptions => app.ui.transparency_panel.hide_options = hide,
        Part::TransparencyThumbnails => app.ui.transparency_panel.hide_thumbs = hide,
        Part::ColorOptions => app.ui.color_panel.hide_options = hide,
        Part::InfoOptions => app.ui.info_hide_options = hide,
        Part::FlattenerOptions => app.ui.flattener_preview.show_options = !hide,
    }
}

/// The size `panel` shows now (0 is the largest), or `None` when its parts match no size.
fn current(app: &VectorcraftApp, sizes: &Sizes) -> Option<usize> {
    let now: Vec<bool> = sizes.parts.iter().map(|&part| hidden(app, part)).collect();
    sizes.sizes.iter().position(|size| *size == now.as_slice())
}

fn next_size(app: &VectorcraftApp, sizes: &Sizes) -> usize {
    current(app, sizes).map_or(0, |i| (i + 1) % sizes.sizes.len())
}

/// The button's availability and the action its tooltip previews.
pub(crate) fn button(app: &VectorcraftApp, panel: &str) -> Option<(bool, TooltipSpec)> {
    let (enabled, text) = button_state(app, panel)?;
    let tooltip = TooltipSpec::new(text);
    Some((enabled, if enabled { tooltip } else { tooltip.disabled_text(text) }))
}

/// What [`button`] shows: whether it is enabled, and its tooltip's text (the reason it is not, or the action it
/// previews).
pub(crate) fn button_state(app: &VectorcraftApp, panel: &str) -> Option<(bool, &'static str)> {
    let sizes = sizes_of(panel)?;
    if let Some(reason) = unavailable(app, panel) {
        return Some((false, reason));
    }
    let action = match (panel, next_size(app, sizes)) {
        (_, 0) => tl!("Show all options"),
        ("transparency", 2) => tl!("Hide thumbnails"),
        (_, _) => tl!("Show fewer options"),
    };
    Some((true, action))
}

/// `window.panel.cycleOptions {panel}`: show `panel` at its next display size, as the double
/// triangle in its group's header does. If the button is unavailable or the panel has no display
/// sizes, return an error and leave the size alone. → {panel, size, sizes}: the size shown now
/// (0 is the largest) and how many sizes the panel has.
pub(crate) fn command(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    let raw = params.get("panel").and_then(Value::as_str).unwrap_or_default();
    let panel = super::normalize(raw).ok_or_else(|| format!("unknown panel `{raw}`"))?;
    let sizes = sizes_of(panel).ok_or_else(|| format!("`{panel}` has no display sizes to cycle"))?;
    if let Some(reason) = unavailable(app, panel) {
        return Err(reason.into());
    }
    let next = next_size(app, sizes);
    let size = sizes.sizes.get(next).copied().unwrap_or_default();
    for (&part, &hide) in sizes.parts.iter().zip(size) {
        set_hidden(app, part, hide);
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    Ok(json!({"panel": panel, "size": next, "sizes": sizes.sizes.len()}))
}
