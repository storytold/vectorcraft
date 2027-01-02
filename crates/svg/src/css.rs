//! CSS. SVG export's style attributes and sheets, and the CSS web pages style objects with
//! ([`css_rules`]: the CSS Properties panel and its exports), write each property they share in
//! the same way: the declarations of transparency, fonts and type spacing come from the functions
//! here, colours are `#rrggbb` (or `rgba()` where CSS has no separate opacity), gradients take the
//! stops SVG export writes, and numbers go through [`fmt_num`].

use std::collections::{HashMap, HashSet};

use craft_geom::shapes::{self, CornerKind};
use craft_geom::{Affine, PathData, Point, Rect};
use serde::{Deserialize, Serialize};
use vectorcraft_color::gradient::{ExpandedStop, MAX_SPREAD_STOPS, PremultipliedStops, premultiplied_stops};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Document, Justify, LineCap, LiveShape, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer, TextKind};
use vectorcraft_effects::RasterFx;
use vectorcraft_text::{CssFaceGap, DecorationMetrics};

use crate::export::sanitize_id;
use crate::fmt_num;

/// CSS declarations, in order: (property, value).
pub(crate) type Props = Vec<(&'static str, String)>;

/// A declaration block: `property:value;property:value`.
pub(crate) fn declarations<'a>(props: impl IntoIterator<Item = &'a (&'static str, String)>) -> String {
    props.into_iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(";")
}

/// A CSS string.
pub(crate) fn css_string(s: &str) -> String {
    craft_svg::simple_css::quote_css_string(s, '"')
}

pub(crate) fn blend_css(b: BlendMode) -> &'static str {
    match b {
        BlendMode::Normal => "normal",
        BlendMode::Darken => "darken",
        BlendMode::Multiply => "multiply",
        BlendMode::ColorBurn => "color-burn",
        BlendMode::Lighten => "lighten",
        BlendMode::Screen => "screen",
        BlendMode::ColorDodge => "color-dodge",
        BlendMode::Overlay => "overlay",
        BlendMode::SoftLight => "soft-light",
        BlendMode::HardLight => "hard-light",
        BlendMode::Difference => "difference",
        BlendMode::Exclusion => "exclusion",
        BlendMode::Hue => "hue",
        BlendMode::Saturation => "saturation",
        BlendMode::Color => "color",
        BlendMode::Luminosity => "luminosity",
    }
}

/// `image-rendering` for an image whose pixels stay hard at any scale, each value for the viewers
/// that know it, the last one a viewer supports winning: `optimizeSpeed` (SVG 1.1's own value,
/// which resvg draws with nearest sampling), `pixelated` (CSS Images 3, which Chromium had before
/// `crisp-edges`), then `crisp-edges`. `crisp-edges` last: at a scale that isn't a whole number, a
/// viewer may smooth a `pixelated` image after scaling it up by a whole number, which adds partly
/// covered pixels. The CSS values go in a style ([`hard_pixels_in_style`]). SVG Tiny 1.2 has
/// `optimizeSpeed` alone.
pub(crate) fn hard_pixels(tiny: bool) -> Props {
    let mut p = vec![("image-rendering", "optimizeSpeed".to_string())];
    if !tiny {
        p.push(("image-rendering", "pixelated".to_string()));
        p.push(("image-rendering", "crisp-edges".to_string()));
    }
    p
}

/// Whether `(k, v)` of `props` is one of [`hard_pixels`]' CSS values, which viewers ignore as an
/// attribute: `crisp-edges`, and `pixelated` before it. A `pixelated` alone (the node's Pixelated
/// setting) stays an attribute.
pub(crate) fn hard_pixels_in_style(props: &[(&'static str, String)], (k, v): &(&'static str, String)) -> bool {
    let hard = props.iter().any(|(k, v)| *k == "image-rendering" && v == "crisp-edges");
    *k == "image-rendering" && (v == "crisp-edges" || (hard && v == "pixelated"))
}

/// An object's opacity, blend mode and isolation, and `display: none` when it is hidden (written
/// only when hidden objects are kept).
pub(crate) fn transparency(n: &Node) -> Props {
    let mut p = Props::new();
    if !n.visible {
        p.push(("display", "none".into()));
    }
    if n.opacity < 1.0 {
        p.push(("opacity", fmt_num(n.opacity as f64, 3)));
    }
    if n.blend != BlendMode::Normal {
        p.push(("mix-blend-mode", blend_css(n.blend).into()));
    }
    if n.isolate {
        p.push(("isolation", "isolate".into()));
    }
    p
}

/// How a character style's face is named: what embedded fonts' `@font-face` rules and the
/// characters using them say, so each face is told apart (Semibold from Bold).
pub(crate) struct FaceNames {
    /// The weight of its style name, or its Variable Font `wght` setting.
    pub(crate) weight: u16,
    pub(crate) italic: bool,
    /// The families to list, the first one first: the face's own names when the weight, slant and
    /// width don't lead to it in its family ([`vectorcraft_text::FontDb::css_face`]), then the family.
    pub(crate) families: Vec<String>,
    /// The warning for a face that viewers can take another face of the family for.
    pub(crate) warning: Option<String>,
    /// Whether SVG records the family and style beside the families ([`crate::import::FACE`]). It
    /// does when a face's own name is listed, which says neither once the face isn't installed, and
    /// when only the family is listed and import would read another of its styles.
    pub(crate) recorded: bool,
    /// The width written beside the names ([`font_stretch`]), as bits; `None` for the normal width.
    pub(crate) stretch: Option<u64>,
    /// The font that draws the type, by its id; `None` without one.
    face: Option<u32>,
    /// Which of [`OWN_FEATURES`] that font has.
    features: Vec<&'static str>,
    /// The optical size that font draws at and the one it draws at by default, when it has an
    /// optical size axis that the type doesn't set.
    optical_size: Option<(f32, f32)>,
}

/// The features that a reader turns on or off by its own rules, or the layout by the type's settings.
const OWN_FEATURES: [&str; 4] = ["liga", "clig", "calt", "case"];

/// Whether font `face` has feature `tag`, as substitutions or as positions.
pub(crate) fn has_feature(face: &vectorcraft_text::FontFace, tag: &str) -> bool {
    <[u8; 4]>::try_from(tag.as_bytes()).is_ok_and(|tag| face.has_substitution_feature(tag) || face.has_positioning_feature(tag))
}

/// Whether a reader takes `a` and `b` for one font family: their case doesn't tell them apart
/// (<https://www.w3.org/TR/css-fonts-4/#font-family-casing>).
pub(crate) fn same_family(a: &str, b: &str) -> bool {
    folded_family(a).eq(folded_family(b))
}

/// The letters of a font family's name without their case, the same for every name [`same_family`]
/// takes for one family.
pub(crate) fn folded_family(name: &str) -> impl Iterator<Item = char> {
    // Letters with several lowercase forms (`σ`, `ς`) and those written as two (`ß`) have one each this way.
    // That is Unicode's default case folding but for `ı`, a letter other than `i` whose capital is `I`.
    name.split_inclusive('ı').flat_map(|part| {
        let (rest, dotless) = part.strip_suffix('ı').map_or((part, None), |rest| (rest, Some('ı')));
        rest.chars().flat_map(char::to_lowercase).flat_map(char::to_uppercase).flat_map(char::to_lowercase).chain(dotless)
    })
}

impl FaceNames {
    /// The names of the face style `st` asks for.
    pub(crate) fn of(st: &CharStyle) -> Self {
        Self::drawn_in(st, vectorcraft_text::FontDb::global().style_face(st))
    }

    /// The names of the face style `st` asks for, whose type the font `drawn` draws.
    pub(crate) fn drawn_in(st: &CharStyle, drawn: Option<std::sync::Arc<vectorcraft_text::FontFace>>) -> Self {
        let style = st.font_style.to_ascii_lowercase();
        let weight =
            st.font_axes.get("wght").copied().filter(|w| w.is_finite()).unwrap_or_else(|| f64::from(vectorcraft_text::style_weight(&st.font_style)));
        let weight = weight.round().clamp(1.0, 1000.0) as u16;
        let face = vectorcraft_text::FontDb::global().css_face(st, weight, style.contains("italic") || style.contains("oblique"));
        let mut families = face.names;
        if !families.iter().any(|n| n.eq_ignore_ascii_case(&st.font_family)) {
            families.push(st.font_family.clone());
        }
        let name = format!("{} {}", st.font_family, st.font_style);
        let warning = face.gap.map(|gap| match gap {
            CssFaceGap::Shared => {
                format!("the font {name} has no name that tells it from another style of its family: viewers can draw its type in that style")
            }
            CssFaceGap::PostscriptOnly => {
                format!("the font {name} is told from another style of its family only by its PostScript name: viewers that don't use that name can draw its type in that style")
            }
            CssFaceGap::NotInstalled => {
                format!(
                    "the font {name} isn't installed, so only its family, weight and slant are written: viewers can draw its type in another style"
                )
            }
        });
        let recorded = families.len() > 1 || face.style_unsaid;
        let features = drawn.as_ref().map_or_else(Vec::new, |f| OWN_FEATURES.into_iter().filter(|tag| has_feature(f, tag)).collect());
        let unset = !st.font_axes.get("opsz").is_some_and(|v| v.is_finite());
        let optical_size = drawn.as_ref().filter(|_| unset).and_then(|f| {
            let default = f.axes().into_iter().find(|axis| axis.tag == *b"opsz")?.default;
            Some((f.axis_value(*b"opsz")?, default))
        });
        let stretch = font_stretch(st).map(f64::to_bits);
        Self { weight, italic: face.italic, families, warning, recorded, stretch, face: drawn.map(|f| f.id()), features, optical_size }
    }

    /// The first family listed: the name an embedded copy of the face goes by.
    pub(crate) fn first(&self) -> &str {
        self.families.first().map_or("", String::as_str)
    }

    /// What an embedded copy of the face is found by: its family, weight, slant and width.
    pub(crate) fn description(&self) -> (&str, u16, bool, Option<u64>) {
        (self.first(), self.weight, self.italic, self.stretch)
    }

    /// Whether `other` would name another font by the same description if its first family were `first`.
    pub(crate) fn clashes(&self, other: &Self, first: &str) -> bool {
        self.face != other.face
            && (self.weight, self.italic, self.stretch) == (other.weight, other.italic, other.stretch)
            && same_family(self.first(), first)
    }

    /// List `own`, a name for an embedded copy of the face alone, before the others.
    pub(crate) fn go_by(&mut self, own: String) {
        self.families.insert(0, own);
        self.recorded = true;
    }
}

/// The width character style `st` asks for, in percent of the normal width: its Variable Font
/// `wdth` setting (an axis in those units), which `font-stretch` writes; `None` without one.
pub(crate) fn font_stretch(st: &CharStyle) -> Option<f64> {
    st.font_axes.get("wdth").copied().filter(|w| w.is_finite() && *w > 0.0)
}

/// The generic family to list after `family`, with its leading comma, so a viewer without the font draws
/// the kind of face it was (the font's class, as the font menu's filters know it) rather than its default
/// serif. Nothing when `family` is a generic family itself. `own` is the installed font's name when
/// `family` is another spelling of it, which a composite font of that name does not change.
fn generic_fallback(family: &str, own: Option<&str>) -> &'static str {
    const GENERIC: [&str; 5] = ["serif", "sans-serif", "monospace", "cursive", "fantasy"];
    if GENERIC.iter().any(|g| family.trim().eq_ignore_ascii_case(g)) {
        return "";
    }
    let db = vectorcraft_text::FontDb::global();
    match own.map_or_else(|| db.family_traits(family), |own| db.installed_family_traits(own)).class {
        vectorcraft_text::FontClass::Serif => ", serif",
        vectorcraft_text::FontClass::Monospaced => ", monospace",
        vectorcraft_text::FontClass::Script => ", cursive",
        _ => ", sans-serif",
    }
}

/// Whether `word` is a keyword that CSS keeps for itself, so that a name written bare can't be it: one that
/// every property takes, or `default` (<https://www.w3.org/TR/css-values-4/#custom-idents>).
pub(crate) fn is_css_wide(word: &str) -> bool {
    const CSS_WIDE: [&str; 7] = ["inherit", "initial", "unset", "revert", "revert-layer", "revert-rule", "default"];
    CSS_WIDE.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// A family name in a `font-family` list. Only a plain identifier (no leading digit) can be written
/// bare; anything else is quoted, with `\`, `'` and line breaks, which would otherwise end the
/// string early, escaped. A name that CSS gives a meaning of its own (`initial`) is quoted too: bare,
/// it would make the list invalid. So is a generic family's (`serif`) unless type asks for that
/// generic family (`generic`), as a face's own name can read the same.
fn family_css(family: &str, generic: bool) -> String {
    let reserved = is_css_wide(family) || (!generic && vectorcraft_text::is_generic_family(family));
    let bare = !reserved
        && family.chars().next().is_some_and(|c| !c.is_ascii_digit() && c != '-')
        && family.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'));
    if bare { family.to_string() } else { craft_svg::simple_css::quote_css_string(family, '\'') }
}

/// The font of character style `st`, whose face `face` names: families, size (the vertical scale;
/// writers stretch the horizontal one), weight and style, and its Variable Font settings, lengths
/// written by `len`. The weight is the style's number (600 for Semibold, 300 for Light) or the
/// `wght` setting, `bold` for 700 and left out for 400. The settings are `font-variation-settings`
/// (`"wght" 650`), and the `wdth` setting is `font-stretch` too ([`font_stretch`]).
///
/// A reader takes an optical size that isn't set from the font size
/// (<https://www.w3.org/TR/css-fonts-4/#font-optical-sizing-def>), and the layout draws the font at
/// its default one, which `font-optical-sizing: none` asks for, or at the one of the font's named
/// instance, written as a setting beside it. A setting takes precedence
/// (<https://www.w3.org/TR/css-fonts-4/#feature-variation-precedence>), and import takes one without
/// `font-optical-sizing: none` for the type's own.
pub(crate) fn font_props(st: &CharStyle, face: &FaceNames, len: &dyn Fn(f64) -> String) -> Props {
    let mut p = Props::new();
    let generic = vectorcraft_text::is_generic_family(&st.font_family);
    let mut families: Vec<String> = face.families.iter().map(|f| family_css(f, generic)).collect();
    // A viewer compares a family's name as written: another spelling of an installed font's name is
    // followed by the font's own.
    let own = vectorcraft_text::FontDb::global().respelled_family(&st.font_family);
    if let Some(own) = own.as_deref().filter(|own| !face.families.iter().any(|f| f.eq_ignore_ascii_case(own))) {
        families.push(family_css(own, generic));
    }
    p.push(("font-family", format!("{}{}", families.join(", "), generic_fallback(&st.font_family, own.as_deref()))));
    p.push(("font-size", len(st.size * st.v_scale / 100.0)));
    match face.weight {
        400 => {}
        700 => p.push(("font-weight", "bold".into())),
        w => p.push(("font-weight", w.to_string())),
    }
    if face.italic {
        p.push(("font-style", "italic".into()));
    }
    if let Some(w) = font_stretch(st) {
        p.push(("font-stretch", format!("{}%", fmt_num(w, 3))));
    }
    let mut axes: Vec<String> =
        st.font_axes.iter().filter(|(_, v)| v.is_finite()).map(|(tag, v)| format!("{} {}", css_string(tag), fmt_num(*v, 3))).collect();
    if let Some((size, default)) = face.optical_size {
        p.push(("font-optical-sizing", "none".into()));
        if size != default {
            axes.push(format!("\"opsz\" {}", fmt_num(f64::from(size), 3)));
        }
    }
    if !axes.is_empty() {
        p.push(("font-variation-settings", axes.join(", ")));
    }
    p
}

/// The spacing, kerning, OpenType features, and decorations of a character style.
/// `separate` disables ligatures to match the source layout.
pub(crate) fn type_props(st: &CharStyle, face: &FaceNames, lines: Option<DecorationMetrics>, len: &dyn Fn(f64) -> String, separate: bool) -> Props {
    let mut p = Props::new();
    // Tracking and manual kerning both add space after every character, in thousandths of the em
    // of the font size written (the vertical scale, see `font_props`). The canvas spaces them by
    // the horizontal scale: a uniform scale is the same, and `textLength` stretches type scaled
    // horizontally alone, glyphs and spacing together, from the one to the other.
    let spacing = st.tracking + st.kerning.unwrap_or(0.0);
    if spacing != 0.0 {
        p.push(("letter-spacing", len(spacing / 1000.0 * st.size * st.v_scale / 100.0)));
    }
    if st.kerning.is_some() || st.glyph_form.is_width() {
        // Manual kerning replaces the font's pair kerning, and a monospaced width form turns it off.
        p.push(("font-kerning", "none".into()));
    }
    let mut listed = listed_features(st);
    let differing = differing_features(st, &listed, separate);
    listed.extend(differing.into_iter().filter(|(tag, _)| face.features.contains(tag)));
    if separate {
        // The file's glyph boundaries take precedence over the run's ligature settings.
        let ligatures = ["liga", "clig", "dlig"];
        listed.retain(|(tag, _)| !ligatures.contains(tag));
        listed.extend(ligatures.map(|tag| (tag, 0)));
    }
    if !listed.is_empty() {
        let settings: Vec<String> = listed.iter().map(|(tag, value)| format!("\"{tag}\" {value}")).collect();
        p.push(("font-feature-settings", settings.join(", ")));
    }
    p.extend(decoration_props(st, lines));
    p
}

/// The underline and strikethrough of character style `st`. `lines` is how the canvas draws them,
/// `None` where it draws none or the declarations aren't kept.
///
/// The thickness and the underline's distance from the baseline are percentages of the font size
/// written ([`font_props`]), which the canvas measures them by too. A browser that lays SVG text out at
/// its size on the screen scales percentages with it, and not lengths in `em`. The distance is to the
/// line's edge nearest the text, down from the alphabetic baseline
/// (<https://www.w3.org/TR/css-text-decor-4/#line-offset-zero>), and the thickness is that of every
/// line of the style (<https://www.w3.org/TR/css-text-decor-4/#text-decoration-thickness-property>).
/// A browser that rounds the thickness to whole pixels draws no line for one under half a pixel, so
/// that is the least. Where the canvas draws an underline and a strikethrough of different
/// thicknesses, a reader chooses. It also chooses the height of a strikethrough, which has no
/// property.
fn decoration_props(st: &CharStyle, lines: Option<DecorationMetrics>) -> Props {
    let mut p = Props::new();
    match (st.underline, st.strikethrough) {
        (true, true) => p.push(("text-decoration", "underline line-through".into())),
        (true, false) => p.push(("text-decoration", "underline".into())),
        (false, true) => p.push(("text-decoration", "line-through".into())),
        (false, false) => return p,
    }
    if st.underline {
        // The canvas draws the underline through the letters that cross it, where a reader breaks it
        // (https://www.w3.org/TR/css-text-decor-4/#text-decoration-skip-ink-property).
        p.push(("text-decoration-skip-ink", "none".into()));
    }
    let Some(lines) = lines else { return p };
    let percent = |ems: f64| format!("{}%", fmt_num(ems * 100.0, 4));
    let (under, through) = (percent(lines.underline_thickness), percent(lines.strikethrough_thickness));
    let thickness = if st.underline { &under } else { &through };
    if !st.strikethrough || *thickness == through {
        p.push(("text-decoration-thickness", format!("max({thickness}, 0.5px)")));
    }
    if st.underline {
        p.push(("text-underline-offset", percent(lines.underline_offset)));
    }
    p
}

/// The feature settings that character style `st` has by its OpenType features, Proportional Metrics
/// and East Asian glyph form, the last one of a tag deciding.
fn listed_features(st: &CharStyle) -> Vec<(&str, u32)> {
    let mut listed: Vec<(&str, u32)> = st
        .features
        .iter()
        .map(|t| match t.strip_prefix('-') {
            Some(off) => (off, 0),
            // `tag=N` picks the font's alternate N: CSS takes the number as the feature's value.
            None => {
                let on = t.strip_prefix('+').unwrap_or(t);
                match on.split_once('=').map(|(tag, n)| (tag, n.parse::<u32>())) {
                    Some((tag, Ok(n))) => (tag, n),
                    _ => (on, 1),
                }
            }
        })
        // A feature tag is four letters or digits: anything else could end the CSS string.
        .filter(|(tag, _)| tag.len() == 4 && tag.bytes().all(|b| b.is_ascii_alphanumeric()))
        .collect();
    // Proportional Metrics: `palt` (SVG writes vertical type as outlines), not with a monospaced
    // width form, which sets the characters on a fixed width.
    if st.proportional_metrics && !st.glyph_form.is_width() {
        listed.push(("palt", 1));
    }
    // The East Asian glyph form: its one feature.
    if let Some(tag) = st.glyph_form.feature().and_then(|t| std::str::from_utf8(t).ok()) {
        listed.push((tag, 1));
    }
    listed
}

/// The settings of [`OWN_FEATURES`] that type in style `st` needs beside its own (`listed`), in a font
/// that has them: those of the features a reader would otherwise turn on or off differently from the
/// layout.
///
/// The layout turns on the capital forms of All Caps (`case`), which a reader only does when asked.
/// Standard ligatures and contextual alternates are on by default. A reader turns them off in
/// letter-spaced type, and the layout only turns off the ligatures, past a tracking of its own
/// ([`vectorcraft_text::ligatures_suppressed_by`]). A setting takes precedence over the reader's rule
/// (<https://www.w3.org/TR/css-fonts-4/#feature-variation-precedence>).
fn differing_features(st: &CharStyle, listed: &[(&str, u32)], separate: bool) -> Vec<(&'static str, u32)> {
    let spaced = st.tracking + st.kerning.unwrap_or(0.0) != 0.0;
    let (own, explicit) = vectorcraft_text::OtFeatures::for_style(st, false);
    let ligatures = own.ligatures && (explicit || !vectorcraft_text::ligatures_suppressed_by(st.tracking));
    let drawn = [ligatures, ligatures, own.contextual, st.all_caps];
    let default = [!spaced, !spaced, !spaced, false];
    let features = OWN_FEATURES.into_iter().zip(drawn).zip(default);
    let differing = features.filter_map(|((tag, drawn), default)| {
        if separate && matches!(tag, "liga" | "clig") {
            return None;
        }
        let read = listed.iter().rev().find(|(t, _)| *t == tag).map_or(default, |(_, value)| *value != 0);
        (read != drawn).then_some((tag, u32::from(drawn)))
    });
    differing.collect()
}

/// Whether the settings written for type in style `st`, whose own font is `own`, are also those that
/// font `other`, which the file holds whole, needs for the characters it draws of the type: `other` has
/// no feature that needs a setting and that `own` lacks, and a reader draws it at its default axis values
/// ([`axes_suit`]). A style of a variable font with other values is a static font in the file, without axes.
pub(crate) fn settings_suit(
    st: &CharStyle,
    own: Option<&std::sync::Arc<vectorcraft_text::FontFace>>,
    other: &vectorcraft_text::FontFace,
    separate: bool,
) -> bool {
    let needed = differing_features(st, &listed_features(st), separate);
    needed.into_iter().all(|(tag, _)| own.is_some_and(|own| has_feature(own, tag)) || !has_feature(other, tag))
        && (!other.variations().is_empty() || axes_suit(st, own, other))
}

/// Whether a reader draws font `other` at the default values of its axes, as the layout does, in type in
/// style `st`, whose own font is `own`. The type's axis settings apply to `other` too. Without one, a
/// reader takes the weight, width and slant from those of the type, upright type having a slant of 0
/// (<https://www.w3.org/TR/css-fonts-4/#feature-variation-precedence>). Unless `font-optical-sizing: none`
/// is written for `own`, it takes an optical size near the font size, and may count the pixel density of
/// the screen too, so that no size suits
/// (<https://www.w3.org/TR/css-fonts-4/#font-optical-sizing-def>).
fn axes_suit(st: &CharStyle, own: Option<&std::sync::Arc<vectorcraft_text::FontFace>>, other: &vectorcraft_text::FontFace) -> bool {
    let axes = other.axes();
    if axes.is_empty() {
        return true;
    }
    let names = FaceNames::drawn_in(st, own.cloned());
    axes.iter().all(|axis| {
        let default = f64::from(axis.default);
        let set = std::str::from_utf8(&axis.tag).ok().and_then(|tag| st.font_axes.get(tag)).copied().filter(|v| v.is_finite());
        let read = set.or_else(|| match &axis.tag {
            b"wght" => Some(f64::from(names.weight)),
            b"wdth" => Some(100.0),
            b"opsz" => names.optical_size.map(|(size, own)| if size == own { default } else { f64::from(size) }),
            b"ital" | b"slnt" => (!names.italic).then_some(0.0),
            _ => Some(default),
        });
        read.is_some_and(|v| (v.max(f64::from(axis.min)).min(f64::from(axis.max)) - default).abs() < 1e-3)
    })
}

/// The decimals, at least `least` and at most 12, for numbers that place a period of length
/// `period` repeated out to `reach` (in the same units): each period then rounds by at most
/// 10^-decimals, and over the `reach / period` periods that adds up to at most a hundredth of one.
fn period_decimals(period: f64, reach: f64, least: u8) -> u8 {
    let d = (100.0 * reach / (period * period)).log10().ceil();
    if d.is_nan() || d == f64::INFINITY { 12 } else { d.clamp(f64::from(least), 12.0) as u8 }
}

/// The decimals of the CSS percentages `positions`, at least `decimals`. Where stops were added for a mix
/// (`mixes`) between the stops at `ends`, all positions stay distinct and in place in their fade
/// ([`crate::fade_decimals`]).
fn mix_decimals<I: Iterator<Item = f64>>(mixes: bool, positions: impl Fn() -> I, ends: impl Iterator<Item = f64>, decimals: u8) -> u8 {
    if mixes { crate::stop_decimals(positions, decimals.max(crate::fade_decimals(ends)), 12) } else { decimals }
}

/// The stops of `gradient` ([`Gradient::expanded_stops`]) with the offsets in order, for the same colors and
/// opacities as [`Gradient::sample`] gives. CSS moves a stop that lies before an earlier one up to that one and
/// mixes from there, while the canvas starts such a fade partway: a stop with the mix at that place stands for it.
fn stops_in_order(gradient: &Gradient) -> Vec<ExpandedStop> {
    let (Some(first), Some(last)) = (gradient.stops.first(), gradient.stops.last()) else { return vec![] };
    if !gradient.stops.windows(2).any(|w| w[1].offset < w[0].offset) {
        return gradient.expanded_stops();
    }
    let mut placed = vec![(first.offset, first.color, first.opacity)];
    let add = |placed: &mut Vec<ExpandedStop>, stop: ExpandedStop| {
        if placed.last() != Some(&stop) {
            placed.push(stop);
        }
    };
    let alone = Gradient { stops: vec![], midpoints: gradient.painted_midpoints(), ..gradient.clone() };
    let mut reach = f32::NEG_INFINITY;
    for pair in gradient.stops.windows(2) {
        reach = reach.max(pair[0].offset);
        if pair[1].offset <= reach {
            continue;
        }
        // Each fade with its own midpoint, also where that lies in the part that an earlier fade covers.
        let fade = Gradient { stops: pair.to_vec(), ..alone.clone() }.expanded_stops();
        for w in fade.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b.0 <= reach {
                continue;
            }
            let v = (reach - a.0) / (b.0 - a.0);
            add(&mut placed, if v > 0.0 { (reach, a.1.lerp(&b.1, v), a.2 + (b.2 - a.2) * v) } else { a });
            add(&mut placed, b);
            reach = b.0;
        }
    }
    // The last stop colors what is after all of them.
    add(&mut placed, (reach.max(last.offset), last.color, last.opacity));
    placed
}

/// A conic stop's percentage clockwise from the seam.
fn conic_percent(t: f32, mirrored: bool, mixes: bool) -> f64 {
    let turn = match (mirrored, mixes) {
        (true, true) => 1.0 - f64::from(t),
        (true, false) => f64::from(1.0 - t),
        _ => f64::from(t),
    };
    turn * 100.0
}

/// A colour at `opacity`: `#rrggbb` when opaque, else `rgba()`.
fn color_css(c: &Color, opacity: f32) -> String {
    if opacity >= 1.0 {
        return c.to_hex();
    }
    let [r, g, b, _] = c.to_rgba8(1.0);
    format!("rgba({r}, {g}, {b}, {})", fmt_num(opacity.clamp(0.0, 1.0) as f64, 3))
}

// ---------- CSS for objects ----------

/// The units of the lengths [`css_rules`] writes (CSS Properties → Units). One CSS pixel is one
/// point, as in SVG export; the other units keep the document's physical sizes (72 points to the
/// inch).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CssUnits {
    #[default]
    Px,
    Pt,
    Mm,
    Cm,
    In,
}

impl CssUnits {
    pub const ALL: [CssUnits; 5] = [CssUnits::Px, CssUnits::Pt, CssUnits::Mm, CssUnits::Cm, CssUnits::In];

    /// The unit's CSS name.
    pub fn name(self) -> &'static str {
        match self {
            CssUnits::Px => "px",
            CssUnits::Pt => "pt",
            CssUnits::Mm => "mm",
            CssUnits::Cm => "cm",
            CssUnits::In => "in",
        }
    }

    /// `points` in these units (`0` without a unit).
    fn len(self, points: f64) -> String {
        self.len_to(points, 3)
    }

    /// One point in these units.
    fn per_point(self) -> f64 {
        match self {
            CssUnits::Px | CssUnits::Pt => 1.0,
            CssUnits::Mm => 25.4 / 72.0,
            CssUnits::Cm => 2.54 / 72.0,
            CssUnits::In => 1.0 / 72.0,
        }
    }

    /// [`Self::len`] with `decimals` decimals.
    fn len_to(self, points: f64, decimals: u8) -> String {
        match fmt_num(points * self.per_point(), decimals) {
            zero if zero == "0" => zero,
            v => format!("{v}{}", self.name()),
        }
    }
}

/// The warning of [`css_rules_with`] about rasterized art without a picture.
pub const WITHOUT_PICTURE: &str = "art that paints nothing, or that its clips hide, is written as its box without a picture";

/// What [`css_rules`] writes (CSS Properties → Export Options). Deserializes from camelCase JSON
/// with every field optional.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CssOptions {
    pub units: CssUnits,
    /// `position: absolute` with `left` and `top` from the top-left corner of the object's
    /// artboard (the one its centre is on, its edges included, else the first).
    pub position: bool,
    /// `width` and `height`.
    pub dimensions: bool,
    /// Rules for unnamed objects too, named after their kind (`.rectangle`); else unnamed objects
    /// are left out ([`CssSheet::skipped`]).
    pub unnamed: bool,
    /// Art CSS can't describe ([`CssRule::unsupported`]) as a `background-image` of its own
    /// picture ([`CssRule::image`]); else it is described as the box it sits in.
    pub rasterize: bool,
}

impl Default for CssOptions {
    fn default() -> Self {
        Self { units: CssUnits::Px, position: false, dimensions: true, unnamed: true, rasterize: false }
    }
}

/// The CSS rule of one object.
#[derive(Clone, Debug, PartialEq)]
pub struct CssRule {
    pub id: NodeId,
    /// `.name`: the object's name made a class name, else (unnamed) its kind's, unique in the sheet.
    pub selector: String,
    pub props: Vec<(&'static str, String)>,
    /// Why CSS can't describe the object exactly (other shapes, images, patterns, live effects…).
    pub unsupported: Option<&'static str>,
    /// With [`CssOptions::rasterize`], the file name of the PNG `background-image` refers to for
    /// unsupported art: the writer of the CSS file writes the object's picture under it at
    /// 1 px per point. `left`/`top`/`width`/`height` describe the picture's bounds. `None` for
    /// art that draws nothing.
    pub image: Option<String>,
}

impl CssRule {
    /// The rule as written: `.name {` and one declaration a line.
    pub fn text(&self) -> String {
        let mut s = format!("{} {{\n", self.selector);
        for (k, v) in &self.props {
            s.push_str(&format!("  {k}: {v};\n"));
        }
        s.push('}');
        s
    }
}

/// The CSS of a set of objects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CssSheet {
    pub rules: Vec<CssRule>,
    /// Unnamed objects left out (without [`CssOptions::unnamed`]).
    pub skipped: usize,
    /// What the rules leave out or approximate (once each).
    pub warnings: Vec<String>,
}

impl CssSheet {
    /// The style sheet: the rules, a blank line between them.
    pub fn text(&self) -> String {
        self.rules.iter().map(CssRule::text).collect::<Vec<_>>().join("\n\n")
    }
}

/// The CSS of objects `ids` of `doc` (back to front) as web pages style elements: one rule per
/// object. Layers and unnamed groups without transparency or effects stand for the objects in
/// them; hidden objects, guides and template layers are left out.
///
/// A rectangle, rounded rectangle or ellipse gives its fill as `background-color` (gradients as
/// `linear-gradient()`/`radial-gradient()`), its stroke as `border` and its corners as
/// `border-radius`; type gives its first character style's font, colour and spacing and its
/// paragraph's alignment; shadows and glows give `box-shadow` (`text-shadow`), a Gaussian blur
/// `filter: blur()`. Other art is described as its box (see [`CssOptions::rasterize`]).
pub fn css_rules(doc: &Document, ids: &[NodeId], opts: &CssOptions) -> CssSheet {
    let symbols = doc.symbol_boxes();
    css_rules_with(doc, ids, opts, &|n| n.visual_bounds_with(&symbols).map(|b| (b, b)))
}

/// As [`css_rules`], using `picture` for the pictures the caller writes for rasterized art: the
/// bounds of the object's picture, and those of its art without brush art, whose center picks the
/// artboard the rule is positioned from. Art for which it gives `None` has no picture: its rule is
/// its visual bounds, a symbol instance's those of its symbol's art, and a warning says so.
pub fn css_rules_with(doc: &Document, ids: &[NodeId], opts: &CssOptions, picture: &dyn Fn(&Node) -> Option<(Rect, Rect)>) -> CssSheet {
    let mut w = Rules {
        doc,
        opts,
        picture,
        sheet: CssSheet::default(),
        seen: HashSet::new(),
        names: HashSet::new(),
        next_suffix: HashMap::new(),
        in_mask: false,
    };
    for n in ids.iter().filter_map(|id| doc.node(*id)) {
        w.object(n);
    }
    w.sheet
}

struct Rules<'a> {
    doc: &'a Document,
    opts: &'a CssOptions,
    picture: &'a dyn Fn(&Node) -> Option<(Rect, Rect)>,
    sheet: CssSheet,
    /// Objects written (an object and a group holding it may both be asked for).
    seen: HashSet<NodeId>,
    /// Class names given, lower case.
    names: HashSet<String>,
    /// The next suffix to try for each base class name, lower case.
    next_suffix: HashMap<String, usize>,
    /// Whether the current object's art is on the opacity mask editing layer.
    in_mask: bool,
}

/// The CSS of one object's art, and why it is approximate.
#[derive(Default)]
struct Art {
    props: Props,
    unsupported: Option<&'static str>,
}

impl Art {
    /// Note that CSS can't describe the art exactly (the first reason stays).
    fn unsupported(&mut self, why: &'static str) {
        self.unsupported.get_or_insert(why);
    }
}

impl Rules<'_> {
    fn len(&self, points: f64) -> String {
        self.opts.units.len(points)
    }

    /// Solid color `c` at `opacity` ([`color_css`]), as the canvas shows it
    /// ([`vectorcraft_doc::inks::shown_solid`]).
    fn solid(&self, c: &Color, opacity: f32) -> String {
        let shown = if self.in_mask { *c } else { vectorcraft_doc::inks::shown_solid(self.doc, c) };
        color_css(&shown, opacity)
    }

    fn warn(&mut self, w: &str) {
        if !self.sheet.warnings.iter().any(|x| x == w) {
            self.sheet.warnings.push(w.to_string());
        }
    }

    fn object(&mut self, n: &Node) {
        if !n.visible {
            return;
        }
        let plain_group =
            n.name.is_none() && transparency(n).is_empty() && !n.appearance.effects.iter().any(|e| e.visible) && n.extras().mask.is_none();
        match &n.kind {
            NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. } => {}
            NodeKind::Layer { children, clip: false, .. } => children.iter().for_each(|c| self.object(c)),
            NodeKind::Group { children, clip: false } if plain_group => children.iter().for_each(|c| self.object(c)),
            _ => self.rule(n),
        }
    }

    /// A class name for `name` (an object's, or its kind's), unique in the sheet.
    fn class_name(&mut self, name: &str) -> String {
        let base = sanitize_id(name).replace('.', "_");
        if self.names.insert(base.to_lowercase()) {
            return base;
        }
        // Each base goes on from the suffix it last gave: objects sharing a name take linear work.
        let next = self.next_suffix.entry(base.to_lowercase()).or_insert(2);
        loop {
            let cand = format!("{base}-{next}");
            *next += 1;
            if self.names.insert(cand.to_lowercase()) {
                return cand;
            }
        }
    }

    fn rule(&mut self, n: &Node) {
        if !self.seen.insert(n.id) {
            return;
        }
        let name = match n.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => name.to_string(),
            None if self.opts.unnamed => n.kind_label().to_lowercase().replace(' ', "-"),
            None => {
                self.sheet.skipped += 1;
                return;
            }
        };
        let class = self.class_name(&name);
        self.in_mask = self.doc.mask_edit.is_some_and(|edit| self.doc.ancestry(n.id).is_some_and(|ids| ids.contains(&edit.layer)));
        let warned = self.sheet.warnings.len();
        let art = self.art(n);
        let rasterized = self.opts.rasterize && art.unsupported.is_some();
        if rasterized {
            // They are about properties that a rasterized object's rule does not have.
            self.sheet.warnings.truncate(warned);
        }
        let picture = if rasterized { (self.picture)(n) } else { None };
        let image = picture.map(|_| format!("{class}.png"));
        // The rule's box matches the bounds of the picture the caller writes. Brush art can take that
        // box's center to another artboard than the object's.
        let own = |b: Rect| (b, b);
        let boxes =
            if rasterized { picture.or_else(|| n.visual_bounds_with(&self.doc.symbol_boxes()).map(own)) } else { n.geometric_bounds().map(own) };
        let mut props = boxes.map(|(b, art)| self.box_props(b, art.center())).unwrap_or_default();
        match &image {
            None if rasterized => {
                props.extend(transparency(n));
                self.warn(WITHOUT_PICTURE);
            }
            Some(file) => {
                props.push(("background-image", format!("url({file})")));
                // The picture has the object's opacity; its blend mode stays a property.
                props.extend(transparency(n).into_iter().filter(|(k, _)| *k != "opacity"));
            }
            None => {
                props.extend(art.props);
                props.extend(transparency(n));
                if art.unsupported.is_some() {
                    self.warn("art CSS can't describe exactly is written as its box (rasterize writes it as a picture)");
                }
            }
        }
        self.sheet.rules.push(CssRule { id: n.id, selector: format!(".{class}"), props, unsupported: art.unsupported, image });
    }

    /// Position and dimensions of a box (as the options ask), from the top-left of the artboard that
    /// holds `center`, the center of the object's art.
    fn box_props(&self, b: Rect, center: Point) -> Props {
        let mut p = Props::new();
        if self.opts.position {
            let ab = self.doc.artboard_holding(center, false).and_then(|i| self.doc.artboards.get(i)).or_else(|| self.doc.artboards.first());
            let origin = ab.map_or(Point::ZERO, |a| Point::new(a.rect.x0, a.rect.y0));
            p.push(("position", "absolute".into()));
            p.push(("left", self.len(b.x0 - origin.x)));
            p.push(("top", self.len(b.y0 - origin.y)));
        }
        if self.opts.dimensions {
            p.push(("width", self.len(b.width())));
            p.push(("height", self.len(b.height())));
        }
        p
    }

    /// The art of `n` as CSS: paints, corners, type and effects.
    fn art(&mut self, n: &Node) -> Art {
        let mut art = Art::default();
        let mut radius = None;
        let text = match &n.kind {
            NodeKind::Path { path, live, .. } => {
                match corners(path, live.as_deref()) {
                    Some(Corners::Square) => {}
                    Some(Corners::Round(r)) => radius = Some(r.iter().map(|r| self.len(*r)).collect::<Vec<_>>().join(" ")),
                    Some(Corners::Ellipse) => radius = Some("50%".into()),
                    None => art.unsupported("a shape other than a rectangle or an ellipse"),
                }
                false
            }
            NodeKind::Compound { .. } => {
                art.unsupported("a compound path");
                false
            }
            NodeKind::Text(t) => {
                self.type_art(n, t, &mut art);
                true
            }
            _ => {
                art.unsupported("art other than shapes and type");
                false
            }
        };
        if !text {
            self.paints(n, &mut art);
        }
        art.props.extend(radius.map(|r| ("border-radius", r)));
        self.effects(n, text, &mut art);
        if n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            art.unsupported("an opacity mask");
        }
        art
    }

    /// A shape's fill (`background-*`) and stroke (`border*`).
    fn paints(&mut self, n: &Node, art: &mut Art) {
        let bounds = n.geometric_bounds().unwrap_or_default();
        let shown = |i: &&AppearanceItem| i.visible() && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
        let items: Vec<&AppearanceItem> = n.appearance.items.iter().filter(shown).collect();
        let fills: Vec<_> = items.iter().filter_map(|i| if let AppearanceItem::Fill(f) = i { Some(f) } else { None }).collect();
        let strokes: Vec<_> = items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None }).collect();
        if fills.len() > 1 || strokes.len() > 1 {
            art.unsupported("several fills or strokes");
        }
        if items.iter().any(|i| i.blend() != BlendMode::Normal || i.effects().iter().any(|e| e.visible)) {
            art.unsupported("blend modes or effects on a fill or stroke");
        }
        // The topmost of each, as the canvas shows it on top.
        if let Some(f) = fills.last() {
            match &f.paint {
                Paint::Solid { color, .. } => art.props.push(("background-color", self.solid(color, f.opacity))),
                Paint::Gradient(g) => match self.gradient(g, bounds, f.opacity) {
                    Some(css) => art.props.push(("background-image", css)),
                    None => art.unsupported(if g.gradient.kind == GradientKind::Contour { "a contour gradient" } else { "a freeform gradient" }),
                },
                Paint::Pattern { .. } => art.unsupported("a pattern"),
                Paint::None => {}
            }
        }
        if let Some(s) = strokes.last() {
            self.border(s, bounds, art);
        }
    }

    /// A stroke as a border: weight, style (dashed; dotted for round dots) and colour.
    fn border(&mut self, s: &StrokeLayer, bounds: Rect, art: &mut Art) {
        // Aligned strokes still draw as borders, and evenly spaced round dots as `dotted`;
        // arrowheads, profiles, brushes and fitted dashes don't.
        let dots = s.dash.as_ref().is_some_and(|d| d.is_dashed() && s.cap == LineCap::Round && !d.align_corners && even_dots(&d.pattern));
        let dash = if dots { None } else { s.dash.clone() };
        if !vectorcraft_effects::stroke::is_plain(&StrokeLayer { align: StrokeAlign::Center, dash, ..s.clone() }) {
            art.unsupported("arrowheads, width profiles, brushes or dashes fitted to corners");
        }
        let style = match &s.dash {
            Some(d) if d.is_dashed() && s.cap == LineCap::Round && d.pattern.first() == Some(&0.0) => "dotted",
            Some(d) if d.is_dashed() => "dashed",
            _ => "solid",
        };
        let width = self.len(s.width);
        match &s.paint {
            Paint::Solid { color, .. } => art.props.push(("border", format!("{width} {style} {}", self.solid(color, s.opacity)))),
            Paint::Gradient(g) => match self.gradient(g, s.paint_bounds(bounds), s.opacity) {
                Some(css) => {
                    // A border image takes the place of the border's style
                    // (https://www.w3.org/TR/css-backgrounds-3/#border-images).
                    if style != "solid" {
                        art.unsupported("dashes or dots on a gradient border");
                    }
                    art.props.push(("border", format!("{width} {style}")));
                    art.props.push(("border-image", format!("{css} 1")));
                }
                None => art.unsupported(if g.gradient.kind == GradientKind::Contour { "a contour gradient" } else { "a freeform gradient" }),
            },
            Paint::Pattern { .. } => art.unsupported("a pattern"),
            Paint::None => {}
        }
    }

    /// A linear, radial, conic or diamond gradient over `b` at `opacity`, with the stops SVG export
    /// writes (midpoints as stops of their own) and the ones CSS needs where color and opacity both
    /// change ([`premultiplied_stops`]). `None` for freeform and contour gradients.
    fn gradient(&mut self, g: &GradientPaint, b: Rect, opacity: f32) -> Option<String> {
        let kind = g.gradient.kind;
        if matches!(kind, GradientKind::Freeform | GradientKind::Contour) {
            return None;
        }
        let geom = g.resolve(b);
        // A linear, radial or diamond gradient that repeats or reflects: a repeating gradient of
        // one cycle (a run, or a run and its mirror) over that cycle's placement
        // (https://www.w3.org/TR/css-images-3/#repeating-gradients). A conic one: its stops
        // repeated around the turn. CSS holds no swatches, so the stops need no links.
        let shown = crate::export::shown_gradient(self.doc, &g.gradient, self.in_mask);
        let mixes = matches!(shown, std::borrow::Cow::Owned(_));
        let shown = shown.without_links();
        let cycle = if kind == GradientKind::Conic { None } else { shown.cycle() };
        let (gradient, geom, repeating) = match cycle {
            Some((cycle, runs)) => {
                // CSS radials start at their center: the cycle is scaled about it.
                let centered = GradientGeom { focal: None, ..geom };
                let cycle_geom = centered.period(kind, g.gradient.repeat_count()).levels_scaled(kind, f64::from(runs));
                let geom = GradientGeom { focal: geom.focal, ..cycle_geom };
                (std::borrow::Cow::Owned(cycle), geom, "repeating-")
            }
            None => {
                let (unrolled, thinned) = shown.unrolled_thinned();
                if thinned {
                    self.warn("a conic gradient that repeats needs too many stops: some were left out");
                }
                (unrolled, geom, "")
            }
        };
        // A repeating gradient's period is the span from its first stop to its last, repeated
        // across the box (from 0% to `reach`%): its positions get at least four decimals, and more
        // when the box holds so many periods that their rounding would add up to more than a
        // hundredth of one ([`period_decimals`]).
        let span = gradient.expanded().next().zip(gradient.expanded().last()).map(|(a, z)| (a.0, z.0));
        let decimals = |pos: &dyn Fn(f32) -> f64, reach: f64| match span {
            Some((a, z)) if !repeating.is_empty() => {
                let (p0, p1) = (pos(a) * 100.0, pos(z) * 100.0);
                period_decimals((p1 - p0).abs(), p0.abs().max((reach - p0).abs()), 4)
            }
            _ => 2,
        };
        // The stops at the opacity they are written with. CSS mixes colors premultiplied by it, so
        // stops are added between two that differ in color and opacity.
        let expanded: Vec<_> = stops_in_order(&gradient).into_iter().map(|(t, c, o)| (t, c, o * opacity)).collect();
        let PremultipliedStops { stops: placed, limited } = premultiplied_stops(&expanded, MAX_SPREAD_STOPS);
        if limited {
            self.warn("a gradient has too many stops to match the canvas where color and opacity both change");
        }
        // The added stops are close together: their positions get at least four decimals, so rounding
        // them doesn't shift the colors.
        let added = matches!(placed, std::borrow::Cow::Owned(_));
        let (mixes, least) = (mixes || added, if added { 4 } else { 2 });
        let stops = |pos: &dyn Fn(f32) -> f64, decimals: u8| {
            let percent = |t| pos(t) * 100.0;
            let ends = expanded.iter().map(|s| percent(s.0));
            let decimals = mix_decimals(mixes, || placed.iter().map(|s| percent(s.0)), ends, decimals.max(least));
            let stops: Vec<String> = placed.iter().map(|(t, c, o)| format!("{} {}%", color_css(c, *o), fmt_num(percent(*t), decimals))).collect();
            stops.join(", ")
        };
        match g.gradient.kind {
            GradientKind::Linear => {
                // CSS runs the gradient along a line through the box's centre at its angle (0deg up,
                // 90deg right), long enough for the corners: the stops are placed on it.
                let v = geom.end - geom.start;
                let length = v.hypot();
                let (dir, angle) = if length > 1e-9 {
                    (v / length, v.x.atan2(-v.y).to_degrees().rem_euclid(360.0))
                } else {
                    (craft_geom::Vec2::new(1.0, 0.0), 90.0)
                };
                let line = (b.width() * dir.x).abs() + (b.height() * dir.y).abs();
                let from = (geom.start - b.center()).dot(dir);
                let pos = |t: f32| if line > 1e-9 { (from + t as f64 * length) / line + 0.5 } else { t as f64 };
                Some(format!("{repeating}linear-gradient({}deg, {})", fmt_num(angle, 2), stops(&pos, decimals(&pos, 100.0))))
            }
            // CSS has no diamond gradient: the ellipse through the square's corners stands in.
            GradientKind::Radial | GradientKind::Diamond => {
                let r = (geom.end - geom.start).hypot();
                if g.gradient.kind == GradientKind::Diamond {
                    self.warn("diamond gradients are written as radial gradients through their corners");
                } else if geom.focal.is_some() {
                    self.warn("radial gradients start at their centre (an off-centre focal point is left out)");
                }
                // The positions are a share of the radius, and the box reaches out to its farthest
                // corner. A repeating gradient's period scales with its radius, so the radius gets
                // the decimals that keep the periods in place out to that corner too.
                let units = self.opts.units;
                let small = r * geom.aspect.abs().min(1.0);
                let far = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)]
                    .into_iter()
                    .map(|(x, y)| (Point::new(x, y) - geom.start).hypot())
                    .fold(0.0, f64::max);
                let reach = if small > 1e-12 { 100.0 * far / small } else { 0.0 };
                let pos = |t: f32| t as f64;
                let len = match span {
                    Some((a, z)) if !repeating.is_empty() => {
                        period_decimals(small * f64::from(z - a).abs() * units.per_point(), far * units.per_point(), 3)
                    }
                    _ => 3,
                };
                let shape = if (geom.aspect - 1.0).abs() < 1e-9 {
                    format!("circle {}", units.len_to(r, len))
                } else {
                    format!("ellipse {} {}", units.len_to(r, len), units.len_to(r * geom.aspect, len))
                };
                let at = format!("at {} {}", self.len(geom.start.x - b.x0), self.len(geom.start.y - b.y0));
                Some(format!("{repeating}radial-gradient({shape} {at}, {})", stops(&pos, decimals(&pos, reach))))
            }
            GradientKind::Conic => {
                // CSS sweeps clockwise from the `from` angle, 0deg straight up
                // (https://www.w3.org/TR/css-images-4/#conic-gradients): the vector's direction is
                // where the sweep starts. A mirrored sweep turns the other way, so its stops are
                // written mirrored about the seam; CSS has no elliptical sweep.
                let frame = geom.conic_frame();
                let v = frame * Point::new(1.0, 0.0) - frame * Point::ORIGIN;
                let from = v.x.atan2(-v.y).to_degrees().rem_euclid(360.0);
                if (geom.aspect.abs() - 1.0).abs() > 1e-9 && geom.unit_frame().is_some() {
                    self.warn("conic gradients are written circular (an elliptical sweep is left out)");
                }
                let mut stops = placed.to_vec();
                let mirrored = geom.is_mirrored();
                if mirrored {
                    stops.reverse();
                }
                let percent = |t| conic_percent(t, mirrored, mixes);
                let ends = expanded.iter().map(|s| percent(s.0));
                let decimals = mix_decimals(mixes, || stops.iter().map(|s| percent(s.0)), ends, least);
                let stops: Vec<String> = stops.iter().map(|(t, c, o)| format!("{} {}%", color_css(c, *o), fmt_num(percent(*t), decimals))).collect();
                let at = format!("at {} {}", self.len(geom.start.x - b.x0), self.len(geom.start.y - b.y0));
                Some(format!("conic-gradient(from {}deg {at}, {})", fmt_num(from, 2), stops.join(", ")))
            }
            GradientKind::Freeform | GradientKind::Contour => None,
        }
    }

    /// Type: its first character style's font, colour and spacing, its paragraph's alignment. The
    /// font size is the em size the characters are drawn at
    /// ([`vectorcraft_text::FontDb::font_heights_resolved`]).
    fn type_art(&mut self, n: &Node, t: &vectorcraft_doc::TextObject, art: &mut Art) {
        let resolved = vectorcraft_text::FontDb::global().font_heights_resolved(t);
        let t = &*resolved;
        if matches!(t.kind, TextKind::OnPath { .. }) {
            art.unsupported("type on a path");
        }
        if n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) {
            art.unsupported("fills or strokes on the type object");
        }
        let separate = t.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
        // Type that Shrink Text to Fit or Dynamic Text scales is written in the styles it draws in.
        let fitted = vectorcraft_text::drawn(t);
        let t = &*fitted;
        let st = t.first_style();
        // The values type was made with ([`CharStyle::new_type`]) are no part of its look.
        if t.runs.iter().any(|r| CharStyle { new_type: st.new_type, ..r.style.clone() } != st) {
            self.warn("type with several character styles is written in its first one");
        }
        let face = FaceNames::of(&st);
        if let Some(warning) = &face.warning {
            self.warn(warning);
        }
        let len = |v: f64| self.len(v);
        art.props.extend(font_props(&st, &face, &len));
        match &st.fill {
            Paint::Solid { color, .. } => art.props.push(("color", self.solid(color, st.fill_opacity))),
            Paint::None => art.props.push(("color", "transparent".into())),
            _ => art.unsupported("type painted with a gradient or a pattern"),
        }
        if st.has_stroke() {
            match &st.stroke {
                Paint::Solid { color, .. } => {
                    let color = self.solid(color, st.stroke_opacity);
                    art.props.push(("-webkit-text-stroke", format!("{} {color}", self.len(st.stroke_width))));
                }
                _ => art.unsupported("type painted with a gradient or a pattern"),
            }
        }
        // One element has one thickness and place for all its lines: those of the font the style names.
        // Turned characters have neither, as in SVG export.
        let lined = (st.underline || st.strikethrough) && st.rotation == 0.0;
        let lines = lined.then(|| vectorcraft_text::FontDb::global().style_face(&st)).flatten();
        art.props.extend(type_props(&st, &face, lines.map(|f| f.decoration_metrics()), &len, separate));
        if let Some(l) = st.leading {
            art.props.push(("line-height", self.len(l)));
        }
        // One element: the first paragraph's alignment.
        if (1..t.paragraph_count()).any(|i| t.para_at(i).justify != t.para.justify) {
            art.unsupported("paragraphs aligned differently");
        }
        let align = match t.para.justify {
            Justify::Auto | Justify::Left => None,
            Justify::Center => Some("center"),
            Justify::Right => Some("right"),
            Justify::JustifyLeft | Justify::JustifyCenter | Justify::JustifyRight | Justify::JustifyAll => Some("justify"),
        };
        art.props.extend(align.map(|a| ("text-align", a.to_string())));
        if st.all_caps {
            art.props.push(("text-transform", "uppercase".into()));
        }
    }

    /// Shadows and glows as `box-shadow` (type: `text-shadow`), and Gaussian blurs as `filter`, which
    /// blurs the shadows listed before it too. A shadow or outer glow listed after a blur is a
    /// `drop-shadow()` in the filter, cast from the blurred art. The glow is fainter there than on the
    /// canvas, where it falls from the blurred art's whole shape. A drop shadow with Darkness or an
    /// Inner Glow with positive opacity listed after a shadow, glow or blur marks the art unsupported, and
    /// so does an Inner Glow on a shape with a stroke, where the inset shadow starts inside the border.
    fn effects(&mut self, n: &Node, text: bool, art: &mut Art) {
        let fx = &n.appearance.effects;
        if fx.iter().any(|e| e.visible && !vectorcraft_effects::is_raster(&e.id)) {
            art.unsupported("live effects");
        }
        let mut shadows = vec![];
        let mut filter = vec![];
        let (mut painted, mut blurred) = (false, false);
        for f in vectorcraft_effects::raster_effects_of(fx, n.id.0) {
            let follows_paint = painted;
            painted = vectorcraft_effects::paints_silhouette(painted, std::slice::from_ref(&f));
            let below = match f {
                RasterFx::DropShadow { darkness: Some(_), .. } => {
                    art.unsupported("drop shadows with Darkness");
                    continue;
                }
                RasterFx::DropShadow { opacity, dx, dy, blur, color, .. } => {
                    (format!("{} {}", self.len(dx), self.len(dy)), blur, self.solid(&color, opacity))
                }
                RasterFx::OuterGlow { opacity, blur, color, .. } => {
                    if blurred && opacity > 0.0 {
                        art.unsupported("an outer glow on blurred art");
                    }
                    ("0 0".into(), blur, self.solid(&color, opacity))
                }
                RasterFx::InnerGlow { opacity, blur, color, center: false, .. } if !text && !follows_paint => {
                    // An inset shadow starts inside the border, and the glow at the path of the stroke.
                    if opacity > 0.0 && art.props.iter().any(|(name, _)| *name == "border") {
                        art.unsupported("an inner glow on a shape with a stroke");
                    }
                    shadows.push(format!("inset 0 0 {} {}", self.len(blur), self.solid(&color, opacity)));
                    continue;
                }
                RasterFx::GaussianBlur { radius, .. } => {
                    filter.push(format!("blur({})", self.len(radius / 2.0)));
                    blurred |= radius > 0.0;
                    continue;
                }
                RasterFx::InnerGlow { opacity: 0.0, .. } => continue,
                RasterFx::InnerGlow { .. } | RasterFx::Feather { .. } => {
                    art.unsupported("inner glows or feathering");
                    continue;
                }
                RasterFx::Pixel(_) | RasterFx::Rasterize(_) => {
                    art.unsupported("pixel effects");
                    continue;
                }
            };
            let (offset, blur, color) = below;
            if blurred {
                // `drop-shadow()` takes a standard deviation, which is half the blur of a `box-shadow`.
                filter.push(format!("drop-shadow({offset} {} {color})", self.len(blur / 2.0)));
            } else {
                shadows.push(format!("{offset} {} {color}", self.len(blur)));
            }
        }
        if !shadows.is_empty() {
            art.props.push((if text { "text-shadow" } else { "box-shadow" }, shadows.join(", ")));
        }
        if !filter.is_empty() {
            art.props.push(("filter", filter.join(" ")));
        }
    }
}

/// How a box's corners round.
enum Corners {
    Square,
    /// Top-left, top-right, bottom-right, bottom-left (one value when all are the same).
    Round(Vec<f64>),
    Ellipse,
}

/// The corners of a path that is an upright rectangle (a live one keeps its radii) or a whole,
/// upright live ellipse of 4 anchors or more; `None` for other shapes.
fn corners(path: &PathData, live: Option<&LiveShape>) -> Option<Corners> {
    let upright = |xf: &Affine| {
        let [_, b, c, _, _, _] = xf.as_coeffs();
        b.abs() < 1e-9 && c.abs() < 1e-9
    };
    // Sizes and radii in document units.
    match live.map(LiveShape::folded).as_ref() {
        // CSS rounds corners only: an inverted round or chamfered corner has no border radius.
        Some(LiveShape::Rectangle { w, h, radii, kinds, radii_relative, xf })
            if upright(xf) && radii.iter().zip(kinds).all(|(r, k)| *r <= 0.0 || *k == CornerKind::Round) =>
        {
            // The radii as drawn: no two neighbours' cuts add up to more than their side, so CSS
            // draws them as they are.
            let base = shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, *w, *h));
            let resolved = vectorcraft_doc::corners::resolve_stored_radii(&base, radii, *radii_relative);
            let stored = std::array::from_fn(|i| resolved.get(i).copied().unwrap_or(0.0));
            let radii = shapes::fitted_corner_radii(*w, *h, stored);
            if radii.iter().all(|r| *r <= 0.0) {
                Some(Corners::Square)
            } else if radii.iter().all(|r| (r - radii[0]).abs() < 1e-9) {
                Some(Corners::Round(vec![radii[0]]))
            } else {
                Some(Corners::Round(radii.to_vec()))
            }
        }
        // The curves of 2 or 3 anchors stray visibly from the ellipse a border radius draws.
        Some(LiveShape::Ellipse { pie, xf, anchors: 4.., .. }) if upright(xf) => {
            let sweep = (pie.1 - pie.0).abs();
            (sweep < 1e-6 || (sweep - 360.0).abs() < 1e-6).then_some(Corners::Ellipse)
        }
        Some(
            LiveShape::Rectangle { .. }
            | LiveShape::Ellipse { .. }
            | LiveShape::Polygon { .. }
            | LiveShape::Star { .. }
            | LiveShape::Line { .. }
            | LiveShape::Path { .. },
        ) => None,
        None => is_upright_rectangle(path).then_some(Corners::Square),
    }
}

/// Whether `pattern` (dash, gap, dash, gap…) draws evenly spaced dots: every dash has zero length
/// and every gap is the same. An odd-length pattern repeats with dashes and gaps swapped, so its
/// dashes can't all be zero unless the whole pattern is.
fn even_dots(pattern: &[f64]) -> bool {
    pattern.len().is_multiple_of(2) && pattern.chunks(2).all(|c| c.first() == Some(&0.0) && c.get(1) == pattern.get(1))
}

/// One closed subpath of four straight sides along the axes.
fn is_upright_rectangle(path: &PathData) -> bool {
    let ([sp], Some(b)) = (path.subpaths.as_slice(), path.bounds()) else { return false };
    let corner = |p: Point| ((p.x - b.x0).abs() < 1e-6 || (p.x - b.x1).abs() < 1e-6) && ((p.y - b.y0).abs() < 1e-6 || (p.y - b.y1).abs() < 1e-6);
    sp.closed
        && sp.anchors.len() == 4
        && (0..sp.segment_count()).all(|i| sp.segment_is_line(i))
        && sp.anchors.iter().all(|a| corner(a.p))
        && b.width() > 0.0
        && b.height() > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family(name: &str) -> String {
        let st = CharStyle { font_family: name.into(), ..CharStyle::default() };
        let p = font_props(&st, &FaceNames::of(&st), &|v| format!("{v}px"));
        p.into_iter().find(|(k, _)| *k == "font-family").unwrap().1
    }

    /// Case alone doesn't tell family names apart, in letters with more than one lowercase form too.
    #[test]
    fn family_names_match_in_any_case() {
        for (a, b) in [("Uppertest Sans", "UPPERTEST sans"), ("ΟΔΟΣ", "οδος"), ("Straße", "STRASSE"), ("STRAẞE", "straße")] {
            assert!(same_family(a, b), "{a}, {b}");
        }
        for (a, b) in [("Uppertest Sans", "Uppertest Sans 2"), ("Cafe", "Café"), ("Itest", "ıtest"), ("itest", "ıtest")] {
            assert!(!same_family(a, b), "{a}, {b}");
        }
        assert!(same_family("Kapı Sans", "KAPı sans"));
        assert!(!same_family("Uppertest Sans", "Uppertest Sans 2") && !same_family("Cafe", "Café"));
        // A dotless `ı` is a letter of its own.
        assert!(!same_family("IFont", "ıFont") && !same_family("iFont", "ıFont") && !same_family("Fontı", "FontI"));
        assert!(same_family("ıFONT ı", "ıfont ı") && same_family("IFont", "ifont"));
    }

    /// An embedded copy's own name goes before the names an installed copy of the face is found by.
    #[test]
    fn an_embedded_copy_keeps_the_names_of_its_face() {
        let mut names = FaceNames::of(&CharStyle::default());
        names.families = vec!["Sample Display".into(), "Sample-Display".into(), "Sample".into()];
        names.recorded = false;
        names.go_by("Sample Display 2".into());
        assert_eq!(names.families, ["Sample Display 2", "Sample Display", "Sample-Display", "Sample"]);
        assert!(names.recorded && names.first() == "Sample Display 2");
    }

    /// A whole variable font that draws some of the characters is drawn at its default axis values, and a
    /// reader does the same only when the type's weight and settings lead there.
    #[test]
    fn axis_settings_suit_another_variable_font_at_its_defaults_alone() {
        use vectorcraft_text::test_fonts::{OPTICAL_SIZE_FAMILY, optical_size_font};
        let db = vectorcraft_text::FontDb::global();
        db.add_font(optical_size_font().unwrap());
        let style = |family: &str, style: &str, axes: &[(&str, f64)]| CharStyle {
            font_family: family.into(),
            font_style: style.into(),
            font_axes: axes.iter().map(|(tag, v)| (tag.to_string(), *v)).collect(),
            ..CharStyle::default()
        };
        // Weight 400 to 700, 400 by default, and optical size 6 to 144, 12 by default.
        let variable = db.style_face(&style(OPTICAL_SIZE_FAMILY, "Regular", &[])).unwrap();
        let fixed = db.style_face(&style("Source Sans 3", "Regular", &[])).unwrap();
        assert!(variable.axes().len() == 2 && variable.variations().is_empty() && fixed.axes().is_empty());
        // The type's family, style and axis settings, and whether they suit.
        type Case = (&'static str, &'static str, &'static [(&'static str, f64)], bool);
        let cases: [Case; _] = [
            // `font-optical-sizing: none`.
            (OPTICAL_SIZE_FAMILY, "Regular", &[], true),
            // The named instance's size and weight.
            (OPTICAL_SIZE_FAMILY, "10pt Bold", &[], false),
            // A reader takes the optical size from the font size.
            ("Source Sans 3", "Regular", &[], false),
            ("Source Sans 3", "Regular", &[("opsz", 12.0)], true),
            ("Source Sans 3", "Regular", &[("opsz", 20.0)], false),
            ("Source Sans 3", "Bold", &[("opsz", 12.0)], false),
            ("Source Sans 3", "Bold", &[("opsz", 12.0), ("wght", 400.0)], true),
            // Below the axis's lowest weight.
            ("Source Sans 3", "Regular", &[("opsz", 12.0), ("wght", 300.0)], true),
        ];
        for (family, name, axes, suits) in cases {
            let st = style(family, name, axes);
            let own = db.style_face(&st);
            assert_eq!(axes_suit(&st, own.as_ref(), &variable), suits, "{family} {name}, {axes:?}");
            assert!(axes_suit(&st, own.as_ref(), &fixed), "{family} {name}, {axes:?}");
        }
        // The bold style is a static font in the file, so no axis setting of the type changes it.
        let bold = db.style_face(&style(OPTICAL_SIZE_FAMILY, "10pt Bold", &[])).unwrap();
        let st = style("Source Sans 3", "Regular", &[]);
        let own = db.style_face(&st);
        assert!(!bold.variations().is_empty() && !axes_suit(&st, own.as_ref(), &bold));
        assert!(settings_suit(&st, own.as_ref(), &bold, false) && !settings_suit(&st, own.as_ref(), &variable, false));
        // The same font with a slant axis in place of the optical size, in families of their own: one slanted by
        // 12 by default (6 to 144), and one upright (-20 to 144).
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let axis = |tag: &[u8; 4], least: i32, default: i32| [&tag[..], &(least << 16).to_be_bytes(), &(default << 16).to_be_bytes()].concat();
        for (family, least, default) in [("Slnttest", 6, 12), ("Slntzero", -20, 0)] {
            let mut slanted = optical_size_font().unwrap();
            for (from, to) in [(axis(b"opsz", 6, 12), axis(b"slnt", least, default)), (utf16("Opsztest"), utf16(family))] {
                while let Some(at) = slanted.windows(from.len()).position(|w| w == from) {
                    slanted[at..at + to.len()].copy_from_slice(&to);
                }
            }
            db.add_font(slanted);
            let slanted = db.style_face(&style(&format!("{family} Sans"), "Regular", &[])).unwrap();
            assert!(slanted.axes().iter().any(|axis| axis.tag == *b"slnt" && f64::from(axis.default) == f64::from(default)));
            // A reader draws upright type at a slant of 0, and italic type at one of its own.
            let set = Some(("slnt", f64::from(default)));
            for (name, axes, suits) in [("Regular", None, default == 0), ("Regular", set, true), ("Italic", None, false), ("Italic", set, true)] {
                let st = style("Source Sans 3", name, axes.as_slice());
                assert_eq!(axes_suit(&st, db.style_face(&st).as_ref(), &slanted), suits, "{family} {name}, {axes:?}");
            }
        }
    }

    #[test]
    fn font_family_quoted_unless_plain_identifier() {
        assert!(family("04b03").starts_with("'04b03'"), "{}", family("04b03"));
        assert!(family("a;b").starts_with("'a;b'"));
        assert!(family("a\"b").starts_with("'a\"b'"));
        assert!(family("a(b").starts_with("'a(b'"));
        assert!(family("Arial").starts_with("Arial,"));
    }

    /// A word CSS gives a meaning of its own is quoted as a font's name; type that asks for a
    /// generic family names it bare.
    #[test]
    fn font_names_that_are_css_words_are_quoted() {
        assert_eq!(family_css("serif", false), "'serif'");
        assert_eq!(family_css("Revert-Layer", false), "'Revert-Layer'");
        assert_eq!(family("monospace"), "monospace");
        assert!(family("Initial").starts_with("'Initial',"), "{}", family("Initial"));
    }

    /// A viewer does not know an installed font by another spelling of its name: the font's own
    /// name follows it, and the generic family is that font's, also when a composite font has the
    /// name. A name that is the font's own, or no installed font's, is written alone.
    #[test]
    fn another_spelling_of_a_font_is_followed_by_its_own_name() {
        assert_eq!(family("SourceSans3"), "SourceSans3, 'Source Sans 3', sans-serif");
        assert_eq!(family("Inter-"), "Inter-, Inter, sans-serif");
        let hides = vectorcraft_doc::CompositeFont::new("JetBrains Mono", "Inter", "Regular");
        let lent = vectorcraft_text::FontDb::global().lend_composite_fonts(std::slice::from_ref(&hides));
        assert_eq!(family("JetBrainsMono"), "JetBrainsMono, 'JetBrains Mono', monospace");
        drop(lent);
        assert_eq!(family("Source Sans 3"), "'Source Sans 3', sans-serif");
        assert_eq!(family("NoSuchFamilyCss"), "NoSuchFamilyCss, sans-serif");
    }

    #[test]
    fn class_names_sharing_a_base_take_the_next_free_suffix() {
        let doc = Document::new(10.0, 10.0);
        let opts = CssOptions::default();
        let mut w = Rules {
            doc: &doc,
            opts: &opts,
            picture: &|_| None,
            sheet: CssSheet::default(),
            seen: HashSet::new(),
            names: HashSet::new(),
            next_suffix: HashMap::new(),
            in_mask: false,
        };
        assert_eq!(w.class_name("a-3"), "a-3");
        let names: Vec<String> = (0..4).map(|_| w.class_name("A")).collect();
        assert_eq!(names, ["A", "A-2", "A-4", "A-5"]);
        // Many objects of one name: each suffix is tried once.
        for _ in 0..20_000 {
            w.class_name("b");
        }
        assert_eq!(w.next_suffix["b"], 20_001);
    }

    #[test]
    fn line_breaks_and_tags_cannot_end_a_string() {
        assert!(family("a\n} * {color:red").starts_with(r"'a\a } * {color:red'"), "{}", family("a\n} * {color:red"));
        assert_eq!(css_string("w\r\"</style>"), r#""w\d \"\3c /style\3e ""#);
        assert_eq!(css_string("wght"), "\"wght\"");
    }

    /// A monospaced width form sets the characters on a fixed width: Proportional Metrics' `palt`
    /// is not written with it and the font's pair kerning is turned off, and with the other forms
    /// `palt` is written and kerning stays.
    #[test]
    fn width_forms_leave_out_proportional_metrics() {
        use vectorcraft_doc::GlyphForm;
        let prop = |form, key: &str| {
            let st = CharStyle { proportional_metrics: true, glyph_form: form, ..CharStyle::default() };
            type_props(&st, &FaceNames::of(&st), None, &|v| format!("{v}px"), false).into_iter().find(|(k, _)| *k == key).map(|(_, v)| v)
        };
        assert_eq!(prop(GlyphForm::Default, "font-feature-settings").as_deref(), Some("\"palt\" 1"));
        assert_eq!(prop(GlyphForm::Jis78, "font-feature-settings").as_deref(), Some("\"palt\" 1, \"jp78\" 1"));
        assert_eq!(prop(GlyphForm::Jis78, "font-kerning"), None);
        for form in [GlyphForm::FullWidth, GlyphForm::HalfWidth, GlyphForm::ThirdWidth, GlyphForm::QuarterWidth] {
            let tag = std::str::from_utf8(form.feature().unwrap()).unwrap();
            assert_eq!(prop(form, "font-feature-settings"), Some(format!("\"{tag}\" 1")), "{form:?}");
            assert_eq!(prop(form, "font-kerning").as_deref(), Some("none"), "{form:?}");
        }
    }
}

#[cfg(test)]
#[test]
fn css_contour_fills_and_borders_report_their_own_unsupported_reason() {
    use vectorcraft_color::{Gradient, GradientPaint, GradientStop};
    use vectorcraft_doc::Appearance;

    for (kind, expected) in
        [(GradientKind::Contour, Some("a contour gradient")), (GradientKind::Freeform, Some("a freeform gradient")), (GradientKind::Linear, None)]
    {
        for stroke in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let gradient = Gradient::new(kind, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let appearance = if stroke { Appearance::basic(Paint::None, paint, 4.0) } else { Appearance::basic(paint, Paint::None, 0.0) };
            let id = d.alloc_id();
            let art = Node::path(id, craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), appearance);
            d.insert(d.default_layer(), 0, art).unwrap();
            assert_eq!(css_rules(&d, &[id], &CssOptions::default()).rules[0].unsupported, expected);
        }
    }
}
