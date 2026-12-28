//! What the dialogs and panels of this crate use of the app's `dialogs::svg_options`.

use super::png_options::{check, choice};
use craft::ui::patterns::form_dialogs::{Param, ParamKind};
use serde_json::{Map, Value, json};

/// What OK does: Export As SVG, Save As or Save a Copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Export As SVG.
    Export,
    /// Save As.
    Save,
    /// Save a Copy.
    SaveCopy,
}

/// (option value, label) for each choice list.
const STYLING: [(&str, &str); 4] = [
    ("css", "Internal CSS"),
    ("presentation", "Presentation Attributes"),
    ("style", "Style Attributes"),
    ("entities", "Style Attributes (Entity References)"),
];

const FONTS: [(&str, &str); 2] = [("false", "SVG"), ("true", "Convert To Outlines")];

const IMAGES: [(&str, &str); 2] = [("embed", "Embed"), ("link", "Link")];

const OBJECT_IDS: [(&str, &str); 3] = [("layerNames", "Layer Names"), ("minimal", "Minimal"), ("unique", "Unique")];

const PROFILES: [(&str, &str); 2] = [("svg11", "SVG 1.1"), ("tiny12", "SVG Tiny 1.2")];

const ENCODINGS: [(&str, &str); 3] = [("utf8", "Unicode (UTF-8)"), ("utf16", "Unicode (UTF-16)"), ("latin1", "ISO 8859-1")];

const UNITS: [(&str, &str); 6] =
    [("document", "Document"), ("px", "Pixels"), ("pt", "Points"), ("mm", "Millimeters"), ("cm", "Centimeters"), ("in", "Inches")];

/// The options a first SVG export starts from: the engine's defaults with Pixels,
/// Internal CSS and Responsive on. Saves use Document or physical sizing from the open tab.
/// Hidden layers are left to the command (Save keeps them, Export leaves them out).
pub fn first_use() -> Map<String, Value> {
    let opts = vectorcraft_svg::ExportOptions { units: Some(vectorcraft_svg::SizeUnit::Px), ..Default::default() };
    let mut m = serde_json::to_value(opts).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    m.remove("hiddenLayers");
    m.insert("styling".into(), json!("css"));
    m.insert("responsive".into(), json!(true));
    m.insert("useArtboards".into(), json!(true));
    m
}

/// A choice row over `(value, label)` pairs.
fn pairs(key: &str, label: &'static str, choices: &[(&str, &'static str)]) -> Param {
    let ids: Vec<&str> = choices.iter().map(|(v, _)| *v).collect();
    let labels: Vec<&'static str> = choices.iter().map(|(_, l)| *l).collect();
    choice(key, label, &ids, &labels)
}

/// The SVG options: profile, styling, fonts, images, object ids, decimals, encoding, minify,
/// responsive, `<tspan>`s and metadata. `screens` (Export for Screens' Format Settings) leaves out
/// Images and Variable Data: a linked image is another file. `tiny`: SVG Tiny has presentation
/// attributes alone and no web fonts.
pub fn svg_params(mode: Mode, screens: bool, tiny: bool) -> Vec<Param> {
    let styling = pairs("styling", tl!("Styling:"), &STYLING);
    let fonts = ParamKind::radio(FONTS.iter().map(|(v, l)| ((*v).to_string(), tl!(*l).into())).collect(), Some("false".into()));
    let (lo, hi) = (*vectorcraft_svg::DECIMALS.start() as f64, *vectorcraft_svg::DECIMALS.end() as f64);
    let mut rows = vec![
        pairs("profile", tl!("SVG Profile:"), &PROFILES),
        if tiny { styling.disabled_options(["css", "style", "entities"]) } else { styling },
        Param::new("outlineText", tl!("Font:"), fonts),
    ];
    if !screens {
        rows.push(pairs("images", tl!("Images:"), &IMAGES));
    }
    rows.push(pairs("objectIds", tl!("Object IDs:"), &OBJECT_IDS));
    rows.push(Param::number("decimals", tl!("Decimal:"), 3.0, 1.0, 0).bounds(Some(lo), Some(hi)));
    rows.push(pairs("encoding", tl!("Encoding:"), &ENCODINGS));
    // Responsive omits width and height, so the unit has nothing to act on.
    let units = if mode == Mode::Export { &UNITS[1..] } else { &UNITS[..] };
    rows.push(pairs("units", tl!("Units:"), units).enabled_when("responsive", false));
    rows.push(check("minify", tl!("Minify"), false));
    rows.push(check("responsive", tl!("Responsive"), true));
    // Embedded fonts need SVG 1.1 and text that stays text.
    let embed = check("embedFonts", tl!("Embed Fonts (Glyphs Used)"), false);
    rows.push(if tiny { embed.enabled_when("profile", "svg11") } else { embed.enabled_when("outlineText", "false") });
    rows.push(check("fewerTspans", tl!("Fewer <tspan> Elements"), false).enabled_when("outlineText", "false"));
    rows.push(check("metadata", tl!("Include Metadata"), true));
    if !screens {
        rows.push(check("variableData", tl!("Include Variable Data"), false));
    }
    super::form::paired(rows, &[("minify", "responsive"), ("embedFonts", "fewerTspans"), ("metadata", "variableData")])
}
