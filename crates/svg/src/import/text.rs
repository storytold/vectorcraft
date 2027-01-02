//! `<text>` import.
//!
//! usvg only converts text when it has fonts, and a font database is too expensive to load (and
//! unavailable on wasm), so text is read from the XML. Before usvg runs, [`prepare`] replaces each
//! `<text>` element with a placeholder `<g>` that carries the element's id, transform, conditional
//! attributes, opacity, blending, clip, mask and filter. The group holds a rectangle over the text's
//! bounds (id `{prefix}{i}`, filled with colour `i` so it is still found inside `<use>` instances,
//! where usvg drops ids), followed by one rectangle per `url(#…)` paint with id `{prefix}paint-{i}-{k}`.
//! usvg keeps the text's z-order, parent groups, clips, masks and `<use>` instances and resolves its
//! gradients and patterns in the text's user space. The importer swaps each placeholder for its
//! [`PendingText`].
//!
//! usvg accepts only shapes, `<text>` and `<use>` as the children of a `<clipPath>`, so a `<text>`
//! there (and a `<use>` there that shows one) becomes a placeholder path instead, which the importer
//! finds by its id (`{prefix}{i}-…`). The importer clips by the text's glyph outlines, or uses the
//! text itself as live type. A `<text>` in a clip path that has an id also gets the usual
//! placeholder group after its path, and a `<use>` there with an id keeps a copy in a `<defs>`
//! after its path, for `<use>` elements outside the clip path.
//!
//! Characters keep SVG's per-character `x`/`y`/`dx`/`dy`/`rotate` lists: a character with an
//! absolute `x` that moves down by at least half a line starts a new line (the leading becomes the
//! line spacing), other vertical moves become baseline shift, horizontal moves become kerning (an
//! absolute `x` is measured against the laid-out text), and rotations become character rotation.
//! Type placed by another baseline than the alphabetic one (`dominant-baseline`,
//! `alignment-baseline`) moves by the distance between them, and characters whose distance differs
//! from their line's first take the difference as baseline shift.
//! `<textPath>` becomes type on a path; vertical `writing-mode` becomes type on a vertical path.
//!
//! Positions, `textLength` and stroke lengths in percent are of the viewport around the text where it
//! shows: that of the root, a nested `<svg>`, or a `<symbol>` sized by its `<use>` ([`Ctx::viewport`]).
//!
//! Type takes the size it draws at: the scale of the transforms and `viewBox` above a `<text>`
//! moves into its sizes ([`size_scale`], [`fold_scale`]), and the rest (a stretch, skew,
//! rotation or reflection) stays its transform.

use craft_svg::tree::usvg;
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;
use std::str::FromStr;

use craft_geom::kurbo::ParamCurveArclen;
use craft_geom::{Affine, BezPath, PathData, Point, Rect};
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::setup::LANGUAGES;
use vectorcraft_doc::{CharStyle, Dash, GlyphForm, Justify, LineCap, LineJoin, ParaDirection, ParaStyle, StrokeLayer, TextKind, TextObject, TextRun};
use vectorcraft_text::{
    FontDb, FontMatch, LayoutOptions, OtFeatures, PositionedGlyph, TextLayout, css_style_name, ligatures_suppressed_by, spacing_scale,
};

pub(super) use copies::{needs_inline_styles, uses_of_texts};

use super::budget::first_ids;
use super::convert::made_up;
use super::css::{self, Styles, XNode};
use super::foreign_object::{self, Placement, is_foreign, usvg_reads};
use super::{DEFAULT_FONT_SIZE, Edits, PT_PER_IN, budget, circles, depth, href, links, vector_effect};
use crate::chunks::{self, Past};
use crate::xml_escape;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// Most line breaks one absolutely positioned character adds before itself.
const MAX_LINE_GAP: f64 = 10_000.0;

/// Most blank lines (breaks past the first newline of each gap) the absolutely positioned
/// characters of one text add in all: past it, a gap is one break as wide as the gap.
const MAX_LINE_BREAKS: usize = 10_000;

/// A whitespace/comma separated list.
fn list(v: &str) -> impl Iterator<Item = &str> {
    v.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty())
}

/// The CSS string (a family name, a font feature's tag) that `v` starts with, its escapes decoded, and
/// what follows it.
fn quoted_family(v: &str) -> Option<(String, &str)> {
    let mut chars = v.char_indices().peekable();
    let (_, quote) = chars.next().filter(|(_, c)| matches!(c, '\'' | '"'))?;
    let mut name = String::new();
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return Some((name, &v[i + c.len_utf8()..]));
        }
        if c != '\\' {
            name.push(c);
            continue;
        }
        let (_, escaped) = chars.next()?;
        if let Some(mut value) = escaped.to_digit(16) {
            for _ in 1..6 {
                let Some(digit) = chars.peek().and_then(|(_, c)| c.to_digit(16)) else { break };
                chars.next();
                value = value * 16 + digit;
            }
            if matches!(chars.next_if(|(_, c)| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')), Some((_, '\r'))) {
                chars.next_if(|(_, c)| *c == '\n');
            }
            name.push(char::from_u32(value).filter(|c| *c != '\0').unwrap_or('\u{fffd}'));
        } else if matches!(escaped, '\n' | '\r' | '\x0c') {
            if escaped == '\r' {
                chars.next_if(|(_, c)| *c == '\n');
            }
        } else {
            name.push(escaped);
        }
    }
    None
}

/// Attribute our export writes on type whose `font-family` lists a face's own names before its
/// family, or only the family of a face that the weight and slant don't lead back to: the first
/// name, family and style as three CSS strings, then the declared weight and slant.
pub(crate) const FACE: &str = "data-vc-face";

/// The face and the list, weight and slant it was written for.
struct ExportedFace {
    /// The first name of the list it was written for.
    first: String,
    family: String,
    style: String,
    weight: u16,
    italic: bool,
}

/// Longest name of a font family or style read, in bytes: every character of a text holds a copy of
/// the names of its font.
const MAX_FAMILY_BYTES: usize = 1024;

/// Longest [`FACE`] attribute read, in bytes: every element that inherits its list reads it again.
const MAX_FACE_LEN: usize = 4096;

/// Reads a [`FACE`] attribute with three nonempty strings, a valid weight and a slant. `None` for
/// one longer than [`MAX_FACE_LEN`] or with a string longer than [`MAX_FAMILY_BYTES`].
fn exported_face(v: &str) -> Option<ExportedFace> {
    if v.len() > MAX_FACE_LEN {
        return None;
    }
    let (first, rest) = quoted_family(v.trim_start())?;
    let (family, rest) = quoted_family(rest.trim_start().strip_prefix(',')?.trim_start())?;
    let (style, rest) = quoted_family(rest.trim_start().strip_prefix(',')?.trim_start())?;
    let mut values = rest.trim_start().strip_prefix(',')?.split_ascii_whitespace();
    let weight = values.next()?.parse::<u16>().ok().filter(|w| (1..=1000).contains(w))?;
    let italic = match values.next()? {
        "normal" => false,
        "italic" => true,
        _ => return None,
    };
    if values.next().is_some() {
        return None;
    }
    let face = ExportedFace { first, family, style, weight, italic };
    [&face.first, &face.family, &face.style].iter().all(|s| (1..=MAX_FAMILY_BYTES).contains(&s.len())).then_some(face)
}

/// The letters and digits of `name` in lowercase, each with the byte offset it is read at.
fn letters(name: &str) -> impl Iterator<Item = (usize, char)> {
    let read = name.char_indices().inspect(|_| {
        #[cfg(test)]
        LETTERS_READ.set(LETTERS_READ.get() + 1);
    });
    read.filter(|(_, c)| c.is_alphanumeric()).flat_map(|(i, c)| c.to_lowercase().map(move |l| (i, l)))
}

/// Whether `name` starts with `start`, their letters and digits compared ([`letters`]).
fn starts_like(name: &str, start: &str) -> bool {
    let mut name = letters(name);
    letters(start).all(|(_, c)| name.next().is_some_and(|(_, n)| n == c))
}

/// The style in PostScript name `postscript`: what follows the first hyphen after a start that
/// reads as `family`. `None` when it starts otherwise or nothing follows. The name is read once.
fn postscript_style<'a>(postscript: &'a str, family: &str) -> Option<&'a str> {
    let mut own = letters(postscript);
    let mut last = None;
    for (_, c) in letters(family) {
        last = Some(own.next().filter(|(_, n)| *n == c)?.0);
    }
    let after = postscript.get(last?..)?;
    let rest = after.get(after.chars().next()?.len_utf8()..)?;
    let (between, style) = rest.split_once('-')?;
    (!style.is_empty() && !between.contains(char::is_alphanumeric)).then_some(style)
}

/// The family a `font-family` list gives type: its first, installed or not. The list can hold a
/// face's own names before its family, as export writes them (`Mathlete Skinny, Mathlete-Skinny,
/// Mathlete`). If `face`, what export says the names are of, was written for this list, the family
/// and style are its, unless the first name is one of another installed family. A PostScript name
/// that only reads as another family's name without the spaces and hyphens isn't. Without it, when
/// the first name isn't installed and the family is, they are the family and the style its
/// PostScript name gives. Names longer than [`MAX_FAMILY_BYTES`] are left out of the list. `None` when
/// the first of the others is empty or there is none.
fn listed_family(v: &str, face: Option<ExportedFace>) -> Option<(String, Option<String>)> {
    let mut families: Vec<String> = Vec::new();
    let mut rest = v;
    // The first four names, those left out as too long among them: every element that inherits the
    // list reads it again.
    for _ in 0..4 {
        if let Some((name, tail)) = quoted_family(rest.trim_start()) {
            let tail = tail.trim_start();
            if tail.is_empty() || tail.starts_with(',') {
                families.extend(Some(name).filter(|name| name.len() <= MAX_FAMILY_BYTES));
                let Some(next) = tail.strip_prefix(',') else { break };
                rest = next;
                continue;
            }
        }
        let (name, next) = rest.split_once(',').map_or((rest, None), |(name, next)| (name, Some(next)));
        let name = name.trim().trim_matches(['\'', '"']);
        families.extend(Some(name).filter(|name| name.len() <= MAX_FAMILY_BYTES).map(str::to_string));
        let Some(next) = next else { break };
        rest = next;
    }
    let first = families.first().filter(|f| !f.is_empty())?;
    let db = FontDb::global();
    let missing = !db.has_family(first);
    // Another face of the family can share the first name: it is no sign that this face is installed.
    if let Some(face) = face
        && face.first == *first
        && families.iter().any(|f| f.eq_ignore_ascii_case(&face.family))
        && (missing
            || db.canonical(first, "").0.eq_ignore_ascii_case(&db.canonical(&face.family, "").0)
            || (db.respelled_family(first).is_some() && db.exact_postscript(first).is_none()))
    {
        return Some((face.family, Some(face.style)));
    }
    if missing {
        for (postscript, family) in families.iter().zip(families.iter().skip(1)) {
            if postscript.contains(char::is_whitespace) {
                continue;
            }
            if let Some(style) =
                postscript_style(postscript, family).filter(|_| starts_like(first, family) && starts_like(postscript, first) && db.has_family(family))
            {
                return Some((family.clone(), Some(style.to_string())));
            }
        }
    }
    Some((first.to_string(), None))
}

/// How far the baseline named `keyword` is above the alphabetic one, as shares of the font's ascent,
/// descent and x-height: where Chromium and Firefox put it (SVG 1.1 §10.9.2,
/// https://www.w3.org/TR/SVG11/text.html#BaselineAlignmentProperties, and CSS Inline 3 §4.2,
/// https://www.w3.org/TR/css-inline-3/#dominant-baseline-property). `None` for the values that name
/// no baseline of their own (`auto`, `baseline`) and those CSS ignores.
fn baseline_height(keyword: &str) -> Option<[f64; 3]> {
    Some(match keyword {
        "alphabetic" => [0.0, 0.0, 0.0],
        "middle" => [0.0, 0.0, 0.5],
        "central" => [0.5, -0.5, 0.0],
        "mathematical" => [0.5, 0.0, 0.0],
        "hanging" => [0.8, 0.0, 0.0],
        "text-before-edge" | "text-top" => [1.0, 0.0, 0.0],
        "text-after-edge" | "text-bottom" | "ideographic" => [0.0, -1.0, 0.0],
        _ => return None,
    })
}

/// Longest `font-feature-settings` or `font-variation-settings` value read, in bytes: every element
/// that inherits it reads it again.
const MAX_SETTINGS_LEN: usize = 4096;

/// The settings of a `font-feature-settings` or `font-variation-settings` value, by tag, each value
/// read by `read`: none for `normal` and `initial`, and the last one of a tag given twice. `None` for
/// one longer than [`MAX_SETTINGS_LEN`] and when an item isn't a CSS string of four printable ASCII
/// characters with a value that `read` takes after it, as CSS then ignores the declaration.
fn settings<T>(v: &str, read: impl Fn(&str) -> Option<T>) -> Option<std::collections::BTreeMap<String, T>> {
    let mut out = std::collections::BTreeMap::new();
    if v.len() > MAX_SETTINGS_LEN {
        return None;
    }
    if ["normal", "initial"].iter().any(|k| v.trim().eq_ignore_ascii_case(k)) {
        return Some(out);
    }
    let mut rest = Some(v);
    while let Some(item) = rest {
        let (tag, after) = quoted_family(item.trim_start())?;
        let (value, next) = after.split_once(',').map_or((after, None), |(value, next)| (value, Some(next)));
        let value = read(value.trim())?;
        if tag.len() != 4 || !tag.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            return None;
        }
        out.insert(tag, value);
        rest = next;
    }
    Some(out)
}

/// The axis settings of a `font-variation-settings` value (`"wght" 650, "wdth" 87.5`), by tag, each a
/// finite number ([`settings`]).
fn variation_settings(v: &str) -> Option<std::collections::BTreeMap<String, f64>> {
    settings(v, |value| value.parse::<f64>().ok().filter(|v| v.is_finite()))
}

/// Whether `v` is a keyword that leaves an inherited property the value it inherits.
fn inherits(v: &str) -> bool {
    ["inherit", "unset", "revert", "revert-layer"].iter().any(|k| v.trim().eq_ignore_ascii_case(k))
}

/// Whether `v` is one of `keywords` or a function (`calc(1px + 1em)`), which CSS may read where import
/// doesn't.
fn is_keyword_or_function(v: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|k| v.eq_ignore_ascii_case(k)) || v.contains('(')
}

/// The units of a CSS length (<https://www.w3.org/TR/css-values-4/#lengths>, and
/// <https://www.w3.org/TR/css-conditional-5/#container-lengths> for those of a container), import reads only
/// some of which.
const LENGTH_UNITS: [&str; 49] = [
    "em", "rem", "ex", "rex", "cap", "rcap", "ch", "rch", "ic", "ric", "lh", "rlh", "vw", "svw", "lvw", "dvw", "vh", "svh", "lvh", "dvh", "vi",
    "svi", "lvi", "dvi", "vb", "svb", "lvb", "dvb", "vmin", "svmin", "lvmin", "dvmin", "vmax", "svmax", "lvmax", "dvmax", "cqw", "cqh", "cqi", "cqb",
    "cqmin", "cqmax", "cm", "mm", "q", "in", "pt", "pc", "px",
];

/// Whether `v` is a `font-size` (<https://www.w3.org/TR/css-fonts-4/#font-size-prop>): a number from 0
/// counts with one of [`LENGTH_UNITS`] or a `%`, and without a unit, as in an attribute.
fn is_font_size(v: &str) -> bool {
    const SIZES: [&str; 12] =
        ["initial", "xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large", "smaller", "larger", "math"];
    let number = v.strip_suffix('%').unwrap_or_else(|| v.trim_end_matches(|c: char| c.is_ascii_alphabetic()));
    let unit = v.strip_prefix(number).unwrap_or_default();
    let is_unit = ["", "%"].contains(&unit) || LENGTH_UNITS.iter().any(|u| unit.eq_ignore_ascii_case(u));
    // `inf` is a number to `parse` alone.
    let is_number = || number.ends_with(|c: char| c.is_ascii_digit()) && number.parse::<f64>().is_ok_and(|n| n >= 0.0);
    is_keyword_or_function(v, &SIZES) || (is_unit && is_number())
}

/// Whether `v` is a `font-weight` (<https://www.w3.org/TR/css-fonts-4/#font-weight-prop>).
fn is_font_weight(v: &str) -> bool {
    is_keyword_or_function(v, &["initial", "normal", "bold", "bolder", "lighter"]) || v.parse::<f64>().is_ok_and(|w| (1.0..=1000.0).contains(&w))
}

/// Whether `v` is a `font-style` (<https://www.w3.org/TR/css-fonts-4/#font-style-prop>). The angle that
/// may follow `oblique` isn't checked.
fn is_font_style(v: &str) -> bool {
    let style = v.split_whitespace().next().unwrap_or_default();
    is_keyword_or_function(v, &["initial", "normal", "italic"]) || style.eq_ignore_ascii_case("oblique")
}

/// Whether CSS reads `v` as a value of `property`. Only `font-size`, `font-weight`, `font-style`,
/// `font-feature-settings`, `font-variation-settings`, `font-optical-sizing`, `fill-opacity` and
/// `stroke-opacity` are checked: any value of another property is taken to be one.
pub(super) fn is_value(property: &str, v: &str) -> bool {
    let is_own = match property {
        "font-size" => is_font_size(v.trim()),
        "font-weight" => is_font_weight(v.trim()),
        "font-style" => is_font_style(v.trim()),
        "font-feature-settings" => feature_settings(v).is_some(),
        "font-variation-settings" => variation_settings(v).is_some(),
        "font-optical-sizing" => optical_sizing(v).is_some(),
        "fill-opacity" | "stroke-opacity" => paint_opacity(v).is_some(),
        _ => return true,
    };
    is_own || (v.len() <= MAX_SETTINGS_LEN && inherits(v))
}

/// Whether a `font-optical-sizing` value asks for the optical size that suits the font size: `auto` and
/// `initial` do, and `none` doesn't. `None` for a value that is none of them.
fn optical_sizing(v: &str) -> Option<bool> {
    let is = |keyword: &str| v.trim().eq_ignore_ascii_case(keyword);
    if is("none") { Some(false) } else { (is("auto") || is("initial")).then_some(true) }
}

/// The optical size axis (`opsz`) of an installed font.
#[derive(Clone, Copy)]
struct OpticalAxis {
    min: f64,
    max: f64,
    /// The size the face draws at without a setting: that of its named instance (`10pt Bold`), else
    /// the font's default one.
    own: f64,
}

impl OpticalAxis {
    /// The axis of the font of `st`. `None` for a font without one and for one that isn't installed.
    fn of(st: &CharStyle) -> Option<Self> {
        let (face, _) = FontDb::global().resolve(&st.font_family, &st.font_style).filter(|(_, found)| *found != FontMatch::Missing)?;
        let axis = face.axes().into_iter().find(|a| a.tag == *b"opsz")?;
        let own = face.axis_value(*b"opsz")?;
        Some(Self { min: axis.min.min(axis.max).into(), max: axis.max.max(axis.min).into(), own: own.into() })
    }
}

/// The features of a `font-feature-settings` value (`"liga" 0, "salt" 2`), by tag, 0 for one that is
/// off: each has nothing, `on`, `off` or a whole number from 0 after its tag ([`settings`],
/// <https://www.w3.org/TR/css-fonts-4/#font-feature-settings-prop>).
fn feature_settings(v: &str) -> Option<std::collections::BTreeMap<String, u32>> {
    settings(v, |value| match value {
        "" => Some(1),
        on if on.eq_ignore_ascii_case("on") => Some(1),
        off if off.eq_ignore_ascii_case("off") => Some(0),
        n => n.parse::<u32>().ok(),
    })
}

/// Whether element `n` has characters of its own, spaces aside, and All Caps would show all of them
/// as they are.
fn all_capitals(n: XNode) -> bool {
    let mut any = false;
    for c in n.children().filter(XNode::is_text).filter_map(|t| t.text()).flat_map(str::chars) {
        if !c.to_uppercase().eq([c]) {
            return false;
        }
        any |= !c.is_whitespace();
    }
    any
}

/// Whether the `clig` of a file's font features (`settings`) turns the ligatures of type in style `st` on
/// or off, and not their `liga`. Type has one setting for both, and export writes the features that the
/// font has: `clig` decides where the font, an available one, has its ligatures under `clig` alone.
fn clig_sets_ligatures(st: &CharStyle, settings: &std::collections::BTreeMap<String, u32>) -> bool {
    if !settings.contains_key("clig") {
        return false;
    }
    let face = FontDb::global().own_face_version(&st.font_family, &st.font_style, st.font_version.as_deref());
    face.is_some_and(|f| f.has_substitution_feature(*b"clig") && !f.has_substitution_feature(*b"liga"))
}

/// Give `st`, whose font and tracking are known, the settings of a file's font features (`settings`)
/// that type has: its OpenType features, Proportional Metrics, an East Asian glyph form and, for the capital
/// forms (`case`) of characters that are all capitals (`capitals`), All Caps. A ligature or
/// alternates setting that type has without asking is left out, and so is a feature type has no
/// setting for. Either `liga` or `clig` gives the ligature setting ([`clig_sets_ligatures`]). The
/// caller reads `kern`, which gives manual kerning.
fn set_features(st: &mut CharStyle, settings: &std::collections::BTreeMap<String, u32>, capitals: impl Fn() -> bool) {
    for (tag, value) in settings {
        let on = *value != 0;
        match tag.as_str() {
            "liga" | "clig" if on == ligatures_suppressed_by(st.tracking) && (tag == "clig") == clig_sets_ligatures(st, settings) => {
                st.features.push(String::from(if on { "liga" } else { "-liga" }));
            }
            "liga" | "clig" => {}
            "calt" if !on => st.features.push("-calt".into()),
            "calt" => {}
            "case" => st.all_caps = on && capitals(),
            "palt" => st.proportional_metrics = on,
            _ if !on => {}
            _ => {
                let form = GlyphForm::ALL.into_iter().find(|f| f.feature().is_some_and(|t| t.as_slice() == tag.as_bytes()));
                // A feature without alternates is on with any value from 1.
                let numbered = *value > 1 && OtFeatures::known_tag(&format!("{tag}=1"));
                let listed = if numbered { format!("{tag}={value}") } else { tag.clone() };
                if let Some(form) = form {
                    st.glyph_form = form;
                } else if OtFeatures::known_tag(&listed) {
                    st.features.push(listed);
                }
            }
        }
    }
}

/// The paint of color `c` in a fill or stroke of `opacity`, and that opacity with the color's own alpha.
fn solid(c: svgtypes::Color, opacity: f32) -> (Paint, Option<String>, f32) {
    (Paint::solid(Color::rgb8(c.red, c.green, c.blue)), None, opacity * (f32::from(c.alpha) / 255.0))
}

/// An SVG paint opacity is a unitless number or percentage. Invalid values leave inheritance intact.
fn paint_opacity(value: &str) -> Option<f32> {
    if value.trim().eq_ignore_ascii_case("initial") {
        return Some(1.0);
    }
    let length = svgtypes::Length::from_str(value.trim()).ok()?;
    let amount = match length.unit {
        svgtypes::LengthUnit::None => length.number,
        svgtypes::LengthUnit::Percent => length.number / 100.0,
        _ => return None,
    };
    amount.is_finite().then(|| amount.clamp(0.0, 1.0) as f32)
}

fn parse_transform(s: Option<&str>) -> Affine {
    s.and_then(|s| svgtypes::Transform::from_str(s).ok()).map(|t| Affine::new([t.a, t.b, t.c, t.d, t.e, t.f])).unwrap_or(Affine::IDENTITY)
}

/// The longest language tag read from a file, in bytes: what BCP 47 asks readers with a limit to
/// take at least (RFC 5646 §4.4.1, https://www.rfc-editor.org/rfc/rfc5646#section-4.4.1). Every
/// character of a text holds its language while the text is read.
const MAX_LANGUAGE_TAG: usize = 35;

/// The language element `n` sets itself: its `xml:lang`, else its `lang` in no namespace, which an
/// `xml:lang` on the same element overrides (SVG 2 §5.11.3,
/// https://www.w3.org/TR/SVG2/struct.html#LangSpaceAttrs).
fn own_language<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    // A lookup by local name alone also finds the `lang` of other namespaces.
    let plain = || n.attributes().find(|a| a.namespace().is_none() && a.name() == "lang").map(|a| a.value());
    n.attribute((roxmltree::NS_XML_URI, "lang")).or_else(plain)
}

/// The irregular language tags: old registrations that the grammar lists one by one, as they don't
/// have the form of the others (RFC 5646 §2.1, https://www.rfc-editor.org/rfc/rfc5646#section-2.1).
const IRREGULAR_TAGS: [&str; 17] = [
    "en-GB-oed",
    "i-ami",
    "i-bnn",
    "i-default",
    "i-enochian",
    "i-hak",
    "i-klingon",
    "i-lux",
    "i-mingo",
    "i-navajo",
    "i-pwn",
    "i-tao",
    "i-tay",
    "i-tsu",
    "sgn-BE-FR",
    "sgn-BE-NL",
    "sgn-CH-DE",
];

/// Whether `tag` has the form of a language tag (RFC 5646 §2.1,
/// https://www.rfc-editor.org/rfc/rfc5646#section-2.1): a language, then optional extended
/// languages, script, region, variants, extensions and private use, or private use alone; or one of
/// [`IRREGULAR_TAGS`]. A language of four to eight letters is none: the grammar sets them aside and
/// no language has one (§2.2.1), so a name such as `German` is not taken for a tag.
fn is_language_tag(tag: &str) -> bool {
    if IRREGULAR_TAGS.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
        return true;
    }
    let alpha = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let payload = |s: &str, min: usize| (min..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric());
    let private = |s: &str| s.eq_ignore_ascii_case("x");
    let mut subtags = tag.split('-').peekable();
    let Some(language) = subtags.next() else { return false };
    if private(language) {
        return subtags.peek().is_some() && subtags.all(|s| payload(s, 1));
    }
    if !(2..=3).contains(&language.len()) || !alpha(language) {
        return false;
    }
    for _ in 0..3 {
        subtags.next_if(|s| s.len() == 3 && alpha(s));
    }
    subtags.next_if(|s| s.len() == 4 && alpha(s));
    subtags.next_if(|s| (s.len() == 2 && alpha(s)) || (s.len() == 3 && digits(s)));
    while subtags.next_if(|s| payload(s, 5) || (payload(s, 4) && s.starts_with(|c: char| c.is_ascii_digit()))).is_some() {}
    // Each extension is one character and its subtags; private use takes the rest.
    while let Some(singleton) = subtags.next() {
        if private(singleton) {
            return subtags.peek().is_some() && subtags.all(|s| payload(s, 1));
        }
        if singleton.len() != 1 || !payload(singleton, 1) || subtags.next_if(|s| payload(s, 2)).is_none() {
            return false;
        }
        while subtags.next_if(|s| payload(s, 2)).is_some() {}
    }
    true
}

/// Language tag `tag` of a file as [`CharStyle::language`] holds it: a language of the Character
/// panel's list by its tag there (`None` for the default one, and for English with no region), and
/// another tag as the file writes it. `None` for an empty tag, which names no language, for one
/// that isn't a language tag and for one longer than [`MAX_LANGUAGE_TAG`].
fn char_language(tag: &str) -> Option<String> {
    let tag = tag.trim();
    if tag.len() > MAX_LANGUAGE_TAG || tag.eq_ignore_ascii_case("en") || !is_language_tag(tag) {
        return None;
    }
    match LANGUAGES.iter().position(|(_, t, _)| t.eq_ignore_ascii_case(tag)) {
        Some(0) => None,
        Some(i) => LANGUAGES.get(i).map(|(_, t, _)| t.to_string()),
        None => Some(tag.to_string()),
    }
}

/// Character attributes an element gives its text.
struct ElemStyle {
    style: CharStyle,
    /// `url(#…)` fill and stroke paints (resolved by usvg).
    fill: Option<String>,
    stroke: Option<String>,
    /// Extra space after each space character (`word-spacing`).
    word_spacing: f64,
    /// How far the alphabetic baseline is below the point the characters are placed at
    /// ([`Ctx::drop`]); `None` where no baseline is asked for.
    drop: Option<f64>,
    /// `paint-order` paints the stroke before the fill.
    stroke_first: bool,
    /// What its characters' Character Direction ([`Ctx::elem`]) leaves out of the file's
    /// `unicode-bidi`, for the import's warnings.
    bidi_notes: Vec<&'static str>,
}

/// An override (`unicode-bidi="bidi-override"`) read as an embedding.
const BIDI_OVERRIDE: &str = "unicode-bidi=\"bidi-override\" imported as an embedding; directional override is not supported";
/// An isolate (`unicode-bidi="isolate"`) read as an embedding.
const BIDI_ISOLATE: &str = "unicode-bidi=\"isolate\" imported as an embedding; isolation is not supported";
/// `unicode-bidi="isolate-override"` read as an embedding.
const BIDI_ISOLATE_OVERRIDE: &str = "unicode-bidi=\"isolate-override\" imported as an embedding; isolation and override are not supported";
/// `unicode-bidi="plaintext"` read as an embedding in the direction of its first strong character.
const BIDI_PLAINTEXT: &str =
    "unicode-bidi=\"plaintext\" imported as an embedding in the direction of its first strong character; isolation is not supported";
/// An embedding inside another, kept as an embedding of its own.
const BIDI_NESTED: &str = "a unicode-bidi embedding inside another imported one level deep; its characters may be ordered differently";
/// An override on the `<text>` itself, which keeps only its paragraph direction.
const BIDI_TEXT_OVERRIDE: &str = "unicode-bidi override on the text imported as its paragraph direction; directional override is not supported";

/// One character of a text and the adjustments its position needs.
#[derive(Clone)]
struct Cell {
    ch: char,
    style: CharStyle,
    fill: Option<usize>,
    stroke: Option<usize>,
    /// Space added after the character, in points (becomes manual kerning).
    kern: f64,
    /// Its stroke paints before its fill (`paint-order`).
    stroke_first: bool,
}

impl Cell {
    fn final_style(&self) -> CharStyle {
        let mut st = self.style.clone();
        st.baseline_shift = finite(st.baseline_shift);
        if self.kern.is_finite() && self.kern.abs() > 1e-9 && st.size > 0.0 {
            st.kerning = Some(st.kerning.unwrap_or(0.0) + self.kern / st.size * 1000.0);
        }
        st
    }
}

/// The characters of a `<text>` after white-space processing.
struct Chars<'a, 'i> {
    /// Each character and the element it comes from.
    chars: Vec<(char, XNode<'a, 'i>)>,
    /// Every element in tree order with the range of characters inside it.
    spans: Vec<(XNode<'a, 'i>, Range<usize>)>,
    /// Is a collapsible space left out here: at the start and after another one?
    collapses: bool,
    /// The first `<textPath>`.
    path: Option<XNode<'a, 'i>>,
}

/// A line break before character `at`: `count` newlines, `leading` apart.
struct Break {
    at: usize,
    count: usize,
    leading: f64,
}

/// A `<text>` element read from the XML, waiting for usvg to place it.
#[derive(Clone)]
pub(super) struct PendingText {
    /// The element's `id`.
    pub name: String,
    /// The text; `xf` maps text space into the element's user space.
    pub obj: TextObject,
    /// For each run, the index of its fill's and stroke's `url(#…)` paint, if any.
    pub servers: Vec<(Option<usize>, Option<usize>)>,
    /// The other point type objects of a text whose absolutely placed characters one object cannot
    /// put on their x ([`split`]), after `obj` in text order, each with its runs' paint indices.
    pub rest: Vec<(TextObject, Vec<Key>)>,
    /// Number of `url(#…)` paints (the placeholder paths after the main one, in order).
    pub paints: usize,
    /// `vector-effect="non-scaling-stroke"`: the character strokes keep their width on screen.
    pub non_scaling: bool,
    /// The character stroke `paint-order` puts under the characters (in text space; it becomes
    /// the object's own stroke below the Characters row) and the index of its `url(#…)` paint.
    pub under: Option<(StrokeLayer, Option<usize>)>,
    /// The placeholder rectangle in the element's user space.
    marker: Rect,
    /// Visible XHTML text that overrides inherited visibility.
    force_visible: bool,
}

/// The texts [`prepare`] replaced, by placeholder index.
#[derive(Default)]
pub(super) struct TextSlots {
    prefix: String,
    pub texts: Vec<PendingText>,
    /// The transform between a clip placeholder path's user space and its text's, by placeholder
    /// id, where the placeholder leaves it out (see [`clip_uses`]).
    inner: HashMap<String, Affine>,
    /// The glyph outlines of each text laid out so far, in text space, by index.
    outlines: RefCell<HashMap<usize, Rc<BezPath>>>,
    /// Were elements that hold a text copied for the `<use>` elements that show them?
    has_copies: bool,
}

impl TextSlots {
    /// The text a placeholder's main path stands for: by its id (`{prefix}{index}`, or
    /// `{prefix}{index}-{k}` for the clip placeholders), or inside `<use>` instances (where usvg
    /// drops ids) by its colour (the index) and its rectangle.
    pub fn find(&self, p: &usvg::Path) -> Option<usize> {
        if !p.id().is_empty() {
            let rest = p.id().strip_prefix(&self.prefix)?;
            return rest.split_once('-').map_or(rest, |(i, _)| i).parse().ok();
        }
        let Some(usvg::Paint::Color(c)) = p.fill().map(|f| f.paint()) else { return None };
        if p.stroke().is_some() || p.data().segments().count() != 5 {
            return None;
        }
        let i = (c.red as usize) << 16 | (c.green as usize) << 8 | c.blue as usize;
        let m = self.texts.get(i)?.marker;
        let b = p.data().bounds();
        let near = |a: f32, b: f64| (a as f64 - b).abs() <= 1e-3 * b.abs().max(1.0);
        (near(b.left(), m.x0) && near(b.top(), m.y0) && near(b.right(), m.x1) && near(b.bottom(), m.y1)).then_some(i)
    }

    /// The transform from the user space of clip placeholder path `p` to the space of the text it
    /// stands for (the identity unless [`clip_uses`] left the text's transform out of it).
    pub fn inner(&self, p: &usvg::Path) -> Affine {
        self.inner.get(p.id()).copied().unwrap_or(Affine::IDENTITY)
    }

    /// The glyph outlines of text `i` in text space, laid out once however many clips use it.
    pub fn outlines(&self, i: usize) -> Option<Rc<BezPath>> {
        if let Some(bp) = self.outlines.borrow().get(&i) {
            return Some(bp.clone());
        }
        let t = self.texts.get(i)?;
        let mut bp = vectorcraft_text::layout(FontDb::global(), &t.obj).to_bezpath();
        // The other objects of a split text, in the first one's text space.
        for (o, _) in &t.rest {
            let mut more = vectorcraft_text::layout(FontDb::global(), o).to_bezpath();
            more.apply_affine(t.obj.xf.inverse() * o.xf);
            bp.extend(more.elements().iter().copied());
        }
        let bp = Rc::new(bp);
        self.outlines.borrow_mut().insert(i, bp.clone());
        Some(bp)
    }
}

/// Replace every `<text>` usvg would draw by a placeholder group (see the module docs).
/// `original_xml` supplies text styles; `xml` supplies placeholder positions and tracking IDs.
pub(super) fn prepare<'s>(
    svg: &'s str,
    xml: &roxmltree::Document,
    original_xml: Option<&roxmltree::Document>,
    dpi: f64,
    foreign: &[Placement],
    warnings: &mut Vec<String>,
) -> (Cow<'s, str>, TextSlots) {
    let mut found = vec![];
    let mut made = replaced(svg, xml, original_xml, dpi, foreign, true, &mut found);
    // The copies can take an SVG past the limits on what usvg makes of it: it opens without them.
    if made.1.has_copies && !is_within_limits(&made.0) {
        found = vec![copies::LIMIT.to_string()];
        made = replaced(svg, xml, original_xml, dpi, foreign, false, &mut found);
    }
    warnings.append(&mut found);
    made
}

/// Is what usvg would make of `svg` within the limits the import refuses an SVG past?
fn is_within_limits(svg: &str) -> bool {
    let Ok(xml) = super::parse(svg) else { return false };
    let Ok(mut spent) = budget::check(&xml, budget::Cost::limits(), usize::MAX) else { return false };
    let mut reuse = circles::measure(&xml);
    // The import opens a circle of links before usvg reads the SVG, and measures what that leaves.
    let mut edits = Edits::default();
    if let Err(lost) = &reuse
        && !links::open_circles(svg, &xml, lost, &mut edits)
    {
        return false;
    }
    if let Cow::Owned(opened) = edits.apply(svg) {
        let Ok(opened) = super::parse(&opened) else { return false };
        let Ok(left) = budget::check(&opened, budget::Cost::limits(), usize::MAX) else { return false };
        (spent, reuse) = (left, circles::measure(&opened));
    }
    let Ok(reuse) = reuse else { return false };
    let spent = spent.add(reuse.cost(spent.elements, circles::Usage::ONCE));
    spent.conversions_within(vectorcraft_render::installed_memory()).is_ok() && depth::height(&xml, depth::MAX_ELEMENT_DEPTH).is_some()
}

/// [`prepare`], with copies of the elements that hold a text for the `<use>` elements that show them
/// only when `copying`.
fn replaced<'s>(
    svg: &'s str,
    xml: &roxmltree::Document,
    original_xml: Option<&roxmltree::Document>,
    dpi: f64,
    foreign: &[Placement],
    copying: bool,
    warnings: &mut Vec<String>,
) -> (Cow<'s, str>, TextSlots) {
    let mut prefix = String::from("vectorcraft-text-");
    while xml.descendants().any(|n| n.attribute("id").is_some_and(|id| id.starts_with(&prefix))) {
        prefix.insert(0, '_');
    }
    let mut slots = TextSlots { prefix, ..TextSlots::default() };
    let style_xml = original_xml.unwrap_or(xml);
    let cx = Ctx::new(style_xml, dpi);
    // The replacements, in source order: each element's range and what takes its place.
    let mut edits: Vec<(Range<usize>, String)> = vec![];
    let mut copied = 0;
    // The slot of each text, by element, for the `<use>` elements below.
    let mut slot_of = HashMap::new();
    let mut switches = HashMap::new();
    let mut inst = Instances::default();
    let mut missing = foreign.iter().filter(|v| **v != Placement::Hidden).count();
    let mut shown = foreign.iter();
    for (t, style_t) in xml.descendants().filter(is_text).zip(style_xml.descendants().filter(is_text)) {
        let html = is_foreign(t);
        let placement = if html { shown.next().copied().unwrap_or(Placement::Hidden) } else { Placement::Inline };
        if html && (placement == Placement::Hidden || t.ancestors().skip(1).any(|a| a.is_element() && !usvg_reads(a))) {
            continue;
        }
        let label = text_label(t);
        // CSS Masking Module Level 1 §6.1 (https://www.w3.org/TR/css-masking-1/#ClipPathElement):
        // text is clip path content only as a child of the `<clipPath>`.
        let clip_child = in_clip_path(t);
        if !clip_child && t.ancestors().skip(1).any(|a| a.is_element() && a.tag_name().name() == "clipPath") {
            warnings.push(format!("{label} in a clip path ignored"));
            continue;
        }
        let r = t.range();
        let Some(q) = qualifier(svg, t) else { continue };
        let flowed = t.tag_name().name() == "flowRoot";
        if cx.css.own(style_t, "display").as_deref() == Some("none") || r.start < copied {
            continue;
        }
        let built = if html {
            let Some((text, simplified)) = cx.label(style_t) else { continue };
            if text.label_overflows() {
                // A reference can supply a smaller font or a larger viewport.
                // Keep the template, but never emit it as a fitted source.
                let visible = text.force_visible || !matches!(cx.prop(style_t, "visibility").as_deref(), Some("hidden" | "collapse"));
                inst.templates.insert(slots.texts.len(), visible);
            } else if simplified {
                inst.simplified.insert(slots.texts.len());
            }
            missing -= 1;
            Some((text, vec![]))
        } else if flowed {
            cx.build_flow(style_t, &label, warnings)
        } else {
            cx.build(style_xml, style_t, &label, warnings)
        };
        let Some((text, paints)) = built else { continue };
        let mut out = String::new();
        let index = slots.texts.len();
        let inline = if let Placement::Switch(selection) = placement {
            let selected = cx.selects_label(style_t, selection);
            switches.insert(t.id(), (selection, selected));
            selected
        } else {
            true
        };
        let template = inst.templates.get(&index);
        if inline && template == Some(&true) && !t.ancestors().any(|a| a.has_tag_name("defs") || a.has_tag_name("symbol")) {
            inst.omitted.insert(index);
        }
        let inline = inline && template.is_none();
        if clip_child && template.is_none() {
            let id = format!("{}{index}-c", slots.prefix);
            let props = clip_props(&cx.css, Some(style_t), None);
            clip_placeholder(&mut out, q, &id, &own_transform(&cx.css, style_t), &props, t, text.marker);
            // A `<use>` elsewhere can still show the text by its id: the clip path leaves out this
            // group (a group isn't clip path content), but the `<use>` finds it.
            if t.attribute("id").is_some() {
                placeholder(&mut out, q, &cx.css, t, style_t, &slots.prefix, index, &text, &paints, true);
            }
        } else if inline {
            placeholder(&mut out, q, &cx.css, t, style_t, &slots.prefix, index, &text, &paints, true);
        }
        copied = r.end;
        if inline {
            edits.push((r, out));
        }
        slot_of.insert(t.id(), index);
        // Where a `<use>` passes on the same as is passed on here, this slot serves.
        if template.is_none()
            && let Some(around) = style_t.parent_element()
        {
            inst.memo.insert((index, cx.environment(around)), Some(index));
        }
        slots.texts.push(text);
        inst.paints.push(paints);
    }
    if !slots.texts.is_empty() {
        clip_uses(svg, xml, style_xml, &cx, &slot_of, &mut slots, &mut inst, &mut edits, warnings);
        copies::text_uses(svg, xml, style_xml, &cx, copying, &slot_of, switches, &mut slots, &mut inst, &mut edits, warnings);
    }
    warnings.extend(foreign_object::warning(missing + inst.omitted.len()));
    match inst.simplified.len() {
        0 => {}
        1 => warnings.push("1 HTML label (foreignObject) was imported with simplified HTML styling".into()),
        n => warnings.push(format!("{n} HTML labels (foreignObject) were imported with simplified HTML styling")),
    }
    if slots.texts.is_empty() {
        return (Cow::Borrowed(svg), slots);
    }
    quote_for_entities(svg, &mut edits);
    (Cow::Owned(edited(svg, 0..svg.len(), edits)), slots)
}

/// Write the attributes that `edits` puts in the value of an entity in the quotes that don't end it: a `"`
/// would end one in double quotes. Their values hold no quote ([`xml_escape`]).
pub(super) fn quote_for_entities(svg: &str, edits: &mut [(Range<usize>, String)]) {
    let values = depth::in_double_quotes(svg);
    if values.is_empty() {
        return;
    }
    for (r, text) in edits {
        let value = values.get(values.partition_point(|value| value.end <= r.start));
        if value.is_some_and(|value| holds(value, r)) {
            *text = text.replace('"', "'");
        }
    }
}

/// Does `outer` hold all of `inner`?
fn holds(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// A candidate for editable text, including XHTML labels that can be shown by a `<use>`.
fn is_text(n: &XNode) -> bool {
    is_foreign(*n)
        || n.is_element()
            && matches!(n.tag_name().name(), "text" | "flowRoot")
            && n.tag_name().namespace() == Some(SVG_NS)
            && !n.ancestors().any(|a| a.has_tag_name("style"))
}

/// The part `within` of `svg` with `edits` made: what takes the place of each range, an empty range
/// inserting. One that starts inside another is left out.
fn edited(svg: &str, within: Range<usize>, mut edits: Vec<(Range<usize>, String)>) -> String {
    // What is inserted where another edit starts goes before it.
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(within.len());
    let mut copied = within.start;
    for (r, s) in edits {
        if r.start < copied {
            continue;
        }
        out.push_str(svg.get(copied..r.start).unwrap_or(""));
        out.push_str(&s);
        copied = r.end;
    }
    out.push_str(svg.get(copied..within.end).unwrap_or(""));
    out
}

/// What warnings call text element `t`: by its id, unless that is made up.
fn text_label(t: XNode) -> String {
    t.attribute("id").filter(|id| !made_up(id)).map_or_else(|| "a text".to_string(), |id| format!("text '{id}'"))
}

/// Is `n` a child of a `<clipPath>`?
fn in_clip_path(n: XNode) -> bool {
    n.parent_element().is_some_and(|p| p.tag_name().name() == "clipPath" && p.tag_name().namespace() == Some(SVG_NS))
}

/// The namespace prefix of element `n` as the source writes it (empty, or `svg:` and the like), so
/// what replaces it lands in the same namespace. `None` when its source range isn't the element
/// itself (entity expansions).
pub(super) fn qualifier<'s>(svg: &'s str, n: XNode) -> Option<&'s str> {
    let r = n.range();
    let qname = svg
        .get(r.start..r.end)
        .and_then(|s| s.strip_prefix('<'))
        .map(|s| s.split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or(""))?;
    qname.strip_suffix(n.tag_name().name()).filter(|q| q.is_empty() || q.ends_with(':'))
}

/// The declaration that what takes the place of element `n`, written with namespace prefix `q`, needs
/// on its outermost elements: empty where the elements around `n` bind the prefix, as only `n` itself
/// may.
fn binding(q: &str, n: XNode) -> String {
    let prefix = q.strip_suffix(':');
    if n.parent_element().is_some_and(|p| p.lookup_namespace_uri(prefix) == Some(SVG_NS)) {
        return String::new();
    }
    format!(" xmlns{}=\"{SVG_NS}\"", prefix.map_or_else(String::new, |p| format!(":{p}")))
}

/// Replace each `<use>` in a clip path that shows a text by the clip placeholder of that text,
/// placed by the `<use>` (usvg drops ids and paints clip path content black, so the text a
/// placeholder group stands for couldn't be found again inside one).
#[allow(clippy::too_many_arguments)]
fn clip_uses(
    svg: &str,
    xml: &roxmltree::Document,
    style_xml: &roxmltree::Document,
    cx: &Ctx,
    slot_of: &HashMap<roxmltree::NodeId, usize>,
    slots: &mut TextSlots,
    inst: &mut Instances,
    edits: &mut Vec<(Range<usize>, String)>,
    warnings: &mut Vec<String>,
) {
    let is_use = |n: &XNode| n.is_element() && n.tag_name().name() == "use" && n.tag_name().namespace() == Some(SVG_NS) && in_clip_path(*n);
    if !xml.descendants().any(|n| is_use(&n)) {
        return;
    }
    let (ids, style_ids) = (first_ids(xml), first_ids(style_xml));
    for (k, (u, style_u)) in xml.descendants().filter(is_use).zip(style_xml.descendants().filter(is_use)).enumerate() {
        let Some(id) = href(u).and_then(|h| h.strip_prefix('#')) else { continue };
        let Some(t) = ids.get(id) else { continue };
        let Some(&shared) = slot_of.get(&t.id()) else { continue };
        let Some(q) = qualifier(svg, u) else { continue };
        // An undisplayed `<use>`, and one whose conditions or whose text's don't hold, add nothing to the
        // clip (usvg leaves them out as they are).
        if cx.css.own(style_u, "display").is_some_and(|d| d.trim() == "none") || !usvg_reads(u) || !usvg_reads(*t) {
            continue;
        }
        let style_t = style_ids.get(id).copied().filter(|s| s.tag_name() == t.tag_name());
        let Some(i) = style_t.map_or(Some(shared), |s| use_slot(cx, style_xml, slots, inst, shared, s, style_u, warnings)) else {
            edits.push((u.range(), String::new()));
            continue;
        };
        let Some(marker) = slots.texts.get(i).map(|text| text.marker) else { continue };
        let placed = use_placement(cx, u, style_u);
        let text_xf = match style_t {
            Some(s) => own_transform(&cx.css, s),
            None => t.attribute("transform").unwrap_or("").to_string(),
        };
        // One element can carry one clip path. The text's own clip path is in the text's user space;
        // a clip path of the `<use>` is in the `<use>`'s. With only the `<use>`'s, the text's
        // transform moves to the importer. With both, the placeholder's clip path is one that
        // holds both ([`both_clips`]).
        let clipped = |n: XNode| cx.css.own(n, "clip-path").filter(|v| v.trim() != "none");
        let id = format!("{}{i}-{k}", slots.prefix);
        let props = clip_props(&cx.css, style_t, Some(style_u));
        let mut out = String::new();
        match (style_t.and_then(clipped), clipped(style_u)) {
            (Some(text_clip), Some(use_clip)) => {
                let both = both_clips(&mut out, q, u, &id, [&text_clip, &use_clip], parse_transform(Some(&text_xf)), marker);
                let props = match (both, props.split_once(';')) {
                    (Some(both), Some((_, rest))) => format!("clip-path:url(#{both});{rest}"),
                    _ => props,
                };
                clip_placeholder(&mut out, q, &id, &format!("{placed} {text_xf}"), &props, u, marker);
            }
            (Some(_), None) => clip_placeholder(&mut out, q, &id, &format!("{placed} {text_xf}"), &props, u, marker),
            (None, _) => {
                slots.inner.insert(id.clone(), parse_transform(Some(&text_xf)));
                clip_placeholder(&mut out, q, &id, &placed, &props, u, marker);
            }
        }
        // Another `<use>` can still show this one by its id: a copy of it stays in a `<defs>`, which
        // the clip path leaves out, with the properties style rules gave it written out.
        if u.attribute("id").is_some() {
            use_copy(&mut out, q, &cx.css, u, style_u);
        }
        edits.push((u.range(), out));
    }
}

/// The slots made for texts as `<use>` elements show them ([`instance_slot`]).
#[derive(Default)]
struct Instances {
    /// Count a simplified XHTML label only once, even through multiple uses.
    simplified: HashSet<usize>,
    /// Like the source warning, count a label with omitted copies only once.
    omitted: HashSet<usize>,
    /// Overflowing source slots and whether they are visible in their original styles.
    /// Even a hidden template may fit and be visible in a differently styled use.
    templates: HashMap<usize, bool>,
    /// The `url(#…)` paints of each slot, by index.
    paints: Vec<Vec<String>>,
    /// The slot made for each text's slot and what the text inherits ([`Ctx::environment`]);
    /// `None` where reusing the text's own slot would show different content.
    memo: HashMap<(usize, usize), Option<usize>>,
    /// The nodes, text bytes and text path elements of the texts built so far, up to
    /// [`Instances::most`].
    work: usize,
    /// Why no more [`Instances::work`] is done: `None` while more may fit.
    past: Option<Past>,
}

/// The most [`Instances::work`] done for the texts of all `<use>` elements together, for each chunk of the
/// drawing being imported (the file is untrusted). Past it, a `<use>` shows its text with the text's own
/// properties.
const MAX_INSTANCE_WORK: usize = 1 << 20;

/// About the most bytes that a text built for a `<use>` takes for each unit of [`Instances::work`]: a character
/// has a style of its own while the text is built, and may have another in a list of runs that grows.
const INSTANCE_BYTES: u64 = 4 << 10;

/// The warning about the texts that aren't built for a `<use>` because there isn't the memory for them.
const NO_ROOM_FOR_INSTANCES: &str =
    "there isn't enough memory for more text shown through <use> elements: the rest show their text without the properties the <use> passes on";

impl Instances {
    /// The most [`Instances::work`] in the drawing being imported.
    fn most() -> usize {
        chunks::count(MAX_INSTANCE_WORK)
    }

    /// Whether `work` more fits in [`Instances::most`], and past the limit of one chunk in the free memory.
    /// Once some doesn't, nothing more does, and `warnings` says what that leaves out.
    fn takes(&mut self, work: usize, warnings: &mut Vec<String>) -> bool {
        let (total, most) = (self.work.saturating_add(work), Self::most());
        let past = if self.work < most {
            match chunks::fits(total as u64, MAX_INSTANCE_WORK as u64, (work as u64).saturating_mul(INSTANCE_BYTES)) {
                Ok(()) => {
                    self.work = total;
                    return true;
                }
                Err(past) => past,
            }
        } else {
            self.past.unwrap_or(Past::Limit)
        };
        self.work = most;
        self.past = Some(past);
        let w = match past {
            Past::Memory => NO_ROOM_FOR_INSTANCES.to_owned(),
            Past::Limit => format!(
                "more than {} KiB of text and text paths shown through <use> elements: the rest show their text without the properties the <use> passes on",
                most >> 10
            ),
        };
        if !warnings.contains(&w) {
            warnings.push(w);
        }
        false
    }
}

/// The slot of text `style_t` (slot `shared`) as `<use>` `style_u` shows it, the `<use>` in the
/// styles `cx`. The text inherits from the `<use>` there ([`Ctx::instance`]).
#[allow(clippy::too_many_arguments)]
fn use_slot(
    cx: &Ctx,
    style_xml: &roxmltree::Document,
    slots: &mut TextSlots,
    inst: &mut Instances,
    shared: usize,
    style_t: XNode,
    style_u: XNode,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    // A `<use>` inside the text it shows would make the text inherit from itself.
    if cx.lineage(style_u).any(|a| a == style_t) {
        return Some(shared);
    }
    instance_slot(&cx.instance(style_t, style_u), style_xml, slots, inst, shared, style_t, warnings)
}

/// The slot of text `style_t` (slot `shared`) in the styles `shown` of what a `<use>` shows. When
/// what it inherits there changes it, it gets a new slot; otherwise the result is `shared`. Copies
/// of the text that inherit the same share one. None omits a copy that cannot safely use the source.
fn instance_slot(
    shown: &Ctx,
    style_xml: &roxmltree::Document,
    slots: &mut TextSlots,
    inst: &mut Instances,
    shared: usize,
    style_t: XNode,
    warnings: &mut Vec<String>,
) -> Option<usize> {
    let Some(around) = shown.parent(style_t) else { return Some(shared) };
    let key = (shared, shown.environment(around));
    if let Some(slot) = inst.memo.get(&key) {
        return *slot;
    }
    let label = text_label(style_t);
    let work = if inst.work < Instances::most() {
        // Each build lays the text out along the path its `<textPath>` follows, so the path counts too.
        style_t
            .descendants()
            .map(|n| if n.is_text() { n.text().map_or(0, str::len) } else { shown.path_elements(n).saturating_add(1) })
            .fold(0, usize::saturating_add)
    } else {
        1
    };
    if !inst.takes(work, warnings) {
        if is_foreign(style_t) {
            inst.omitted.insert(shared);
            return None;
        }
        return Some(shared);
    }
    let mut found = vec![];
    let built = if is_foreign(style_t) {
        // A visible descendant can override a hidden use. Falling back to the
        // source when the copy overflows must preserve visible text and geometry.
        let built = match shown.label(style_t) {
            Some((text, _)) if text.label_overflows() => {
                if inst.templates.contains_key(&shared)
                    || slots.texts.get(shared).is_none_or(|s| s.marker != text.marker || s.obj.plain_text() != text.obj.plain_text())
                {
                    inst.omitted.insert(shared);
                    inst.memo.insert(key, None);
                    return None;
                }
                None
            }
            None if inst.templates.contains_key(&shared) => return None,
            other => other,
        };
        if built.as_ref().map_or_else(
            || {
                slots.texts.get(shared).is_some_and(|t| t.force_visible)
                    || !matches!(shown.prop(style_t, "visibility").as_deref(), Some("hidden" | "collapse"))
            },
            |(_, simplified)| *simplified,
        ) {
            inst.simplified.insert(shared);
        }
        built.map(|(text, _)| (text, vec![]))
    } else if style_t.tag_name().name() == "flowRoot" {
        shown.build_flow(style_t, &label, &mut found)
    } else {
        shown.build(style_xml, style_t, &label, &mut found)
    };
    let differs = |(text, paints): &(PendingText, Vec<String>)| {
        slots.texts.get(shared).is_none_or(|old| {
            old.force_visible != text.force_visible
                || old.obj != text.obj
                || old.servers != text.servers
                || old.rest != text.rest
                || old.under != text.under
        }) || inst.paints.get(shared) != Some(paints)
    };
    let slot = built.filter(differs).map(|(text, paints)| {
        for w in found {
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        slots.texts.push(text);
        inst.paints.push(paints);
        slots.texts.len() - 1
    });
    let slot = Some(slot.unwrap_or(shared));
    inst.memo.insert(key, slot);
    slot
}

/// The transform `<use>` `u` places what it shows with: its own, then its `x`/`y` offset (in its
/// font size). `style_u` supplies its styles.
fn use_placement(cx: &Ctx, u: XNode, style_u: XNode) -> String {
    let em = cx.font_size(style_u);
    let length = |a: &str, pct: f64| u.attribute(a).and_then(|v| cx.length(v, em, pct)).unwrap_or(0.0);
    let (width, height) = cx.viewport(style_u);
    let (x, y) = (length("x", width), length("y", height));
    format!("{} translate({x} {y})", own_transform(&cx.css, style_u))
}

/// The attributes of `n` usvg reads, the first of each name ([`budget::value`]).
fn svg_attributes<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = roxmltree::Attribute<'a, 'i>> {
    let mut names = HashSet::new();
    n.attributes().filter(move |a| budget::reads_namespace(a.namespace()) && names.insert(a.name()))
}

/// Write the start tag of the group that takes `<use>` `u`'s place: its attributes ([`svg_attributes`])
/// other than its link, place and size, and as its `style` the properties rules and its `style` set
/// on it (from `style_u`), then its placement ([`use_placement`]) and its non-inherited properties
/// and `visibility`, so no rule that matches the group changes it. The group's id is `id`.
fn use_group(out: &mut String, q: &str, cx: &Ctx, u: XNode, style_u: XNode, id: Option<&str>) {
    let _ = write!(out, "<{q}g{}", binding(q, u));
    if let Some(id) = id {
        let _ = write!(out, " id=\"{}\"", xml_escape(id));
    }
    let placing = |name: &str| matches!(name, "id" | "style" | "href" | "x" | "y" | "width" | "height" | "transform");
    for a in svg_attributes(u).filter(|a| !placing(a.name())) {
        let _ = write!(out, " {}=\"{}\"", a.name(), xml_escape(a.value()));
    }
    let declared = cx.css.declared(style_u);
    let mut props: Vec<_> = declared.iter().filter(|(k, _)| k.as_str() != "transform").collect();
    props.sort();
    let mut style: String = props.into_iter().map(|(k, v)| format!("{k}:{v};")).collect();
    let _ = write!(style, "transform:{};", use_placement(cx, u, style_u));
    for (p, initial) in
        [("opacity", "1"), ("clip-path", "none"), ("mask", "none"), ("filter", "none"), ("mix-blend-mode", "normal"), ("isolation", "auto")]
    {
        let _ = write!(style, "{p}:{};", cx.css.own(style_u, p).as_deref().unwrap_or(initial));
    }
    let _ = write!(style, "display:{};", cx.css.display_in_usvg(style_u));
    let _ = write!(style, "visibility:{}", cx.prop(style_u, "visibility").as_deref().unwrap_or("visible"));
    let _ = write!(out, " style=\"{}\">", xml_escape(&style));
}

/// Write a copy of `<use>` `u` in a `<defs>`: its attributes ([`svg_attributes`]), its link as `href`,
/// and the properties set on it by rules and its `style` (from `style_u`) as its `style`.
fn use_copy(out: &mut String, q: &str, css: &Styles, u: XNode, style_u: XNode) {
    let _ = write!(out, "<{q}defs{}><{q}use", binding(q, u));
    for a in svg_attributes(u).filter(|a| !matches!(a.name(), "style" | "href")) {
        let _ = write!(out, " {}=\"{}\"", a.name(), xml_escape(a.value()));
    }
    if let Some(h) = href(u) {
        let _ = write!(out, " href=\"{}\"", xml_escape(h));
    }
    let declared = css.declared(style_u);
    let mut props: Vec<_> = declared.iter().collect();
    props.sort();
    let style: String = props.into_iter().map(|(k, v)| format!("{k}:{v};")).collect();
    let _ = write!(out, " style=\"{}\"/></{q}defs>", xml_escape(&style));
}

/// The identity transform, as a `transform` value usvg reads.
const IDENTITY: &str = "matrix(1 0 0 1 0 0)";

/// The transform of element `n`: a `transform` declaration in a rule or its `style` (which the
/// prepass has written in SVG syntax), else its `transform` attribute; empty when it has none.
fn own_transform(css: &Styles, n: XNode) -> String {
    css.own(n, "transform").filter(|v| !v.eq_ignore_ascii_case("none")).unwrap_or_default()
}

/// The properties of clip path content that the placeholder of text `t` keeps, as a `style` value:
/// its `clip-path` (or that of the `<use>` `u` showing it, when the text has none), and its
/// computed `clip-rule` and `visibility`, inherited from `u` when there is one. Every value is
/// written out, so no style rule that matches the placeholder path applies to it.
fn clip_props(css: &Styles, t: Option<XNode>, u: Option<XNode>) -> String {
    let set = |n: XNode, p: &str| css.own(n, p).filter(|v| v.trim() != "inherit");
    let clip = |n: XNode| css.own(n, "clip-path").filter(|v| v.trim() != "none");
    let mut style = format!("clip-path:{};", t.and_then(clip).or_else(|| u.and_then(clip)).unwrap_or_else(|| "none".into()));
    for (p, initial) in [("clip-rule", "nonzero"), ("visibility", "visible")] {
        let v = t.and_then(|t| set(t, p)).or_else(|| u.or(t).and_then(|n| css.prop(n, p))).unwrap_or_else(|| initial.into());
        let _ = write!(style, "{p}:{v};");
    }
    style
}

/// Write the conditions of element `n` that usvg reads ([`budget::value`]) as attributes.
fn conditions(out: &mut String, n: XNode) {
    for a in ["systemLanguage", "requiredFeatures", "requiredExtensions"] {
        if let Some(v) = budget::value(n, a) {
            let _ = write!(out, " {a}=\"{}\"", xml_escape(v));
        }
    }
}

/// Write the placeholder of a text in a clip path: a path over the text's bounds `b` with id `id`,
/// transform `transform`, properties `props` ([`clip_props`]) and the conditions of element `n`.
/// usvg drops a group in a clip path and paints clip path content black whatever its fill, so the
/// placeholder is a path, and the importer finds it by its id ([`TextSlots::find`]).
fn clip_placeholder(out: &mut String, q: &str, id: &str, transform: &str, props: &str, n: XNode, b: Rect) {
    let _ = write!(out, "<{q}path{} id=\"{}\"", binding(q, n), xml_escape(id));
    conditions(out, n);
    // In `style`, so no rule that matches the path moves it.
    let transform = if transform.trim().is_empty() { IDENTITY } else { transform };
    let _ = write!(out, " style=\"transform:{};{}display:inline\"", xml_escape(transform), xml_escape(props));
    let _ = write!(out, " d=\"M{} {}H{}V{}H{}Z\"/>", b.x0, b.y0, b.x1, b.y1, b.x0);
}

/// Write, in a `<defs>` (which a clip path leaves out), a clip path for the placeholder `id` of a
/// text with bounds `b` and transform `text_xf` shown by `<use>` `u`, when both have a clip path:
/// it clips by the text's clip path `text_clip` in the text's user space and by the `<use>`'s
/// `use_clip` in the `<use>`'s, each on a rectangle over the text's bounds there, so a clip path in
/// bounding box units measures the text. Its id, or `None` when `text_xf` can't be inverted (the
/// text then draws nothing).
fn both_clips(out: &mut String, q: &str, u: XNode, id: &str, [text_clip, use_clip]: [&str; 2], text_xf: Affine, b: Rect) -> Option<String> {
    let det = text_xf.determinant();
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    let [a, b2, c, d, e, f] = text_xf.inverse().as_coeffs();
    let ub = text_xf.transform_rect_bbox(b);
    let (id_u, id_t) = (format!("{id}-u"), format!("{id}-t"));
    let rect = |out: &mut String, clip: &str, r: Rect| {
        let _ = write!(
            out,
            "<{q}path style=\"transform:{IDENTITY};clip-path:{};display:inline\" d=\"M{} {}H{}V{}H{}Z\"/>",
            xml_escape(clip),
            r.x0,
            r.y0,
            r.x1,
            r.y1,
            r.x0
        );
    };
    // The `<use>`'s clip path, moved back by the inverse of the text's transform from the
    // placeholder's user space to the `<use>`'s.
    let _ = write!(out, "<{q}defs{}>", binding(q, u));
    let _ = write!(out, "<{q}clipPath id=\"{}\" style=\"transform:matrix({a} {b2} {c} {d} {e} {f})\">", xml_escape(&id_u));
    rect(out, use_clip, ub);
    let _ = write!(out, "</{q}clipPath><{q}clipPath id=\"{}\" style=\"clip-path:url(#{})\">", xml_escape(&id_t), xml_escape(&id_u));
    rect(out, text_clip, b);
    let _ = write!(out, "</{q}clipPath></{q}defs>");
    Some(id_t)
}

/// Write the placeholder group for text `t` (namespace prefix `q`), slot `index`, with the text's
/// id when `with_id`.
#[allow(clippy::too_many_arguments)]
fn placeholder(
    out: &mut String,
    q: &str,
    css: &Styles,
    t: XNode,
    style_t: XNode,
    prefix: &str,
    index: usize,
    text: &PendingText,
    paints: &[String],
    with_id: bool,
) {
    let _ = write!(out, "<{q}g{}", binding(q, t));
    if let Some(id) = t.attribute("id").filter(|_| with_id) {
        let _ = write!(out, " id=\"{}\"", xml_escape(id));
    }
    // The browser conditions have already been checked for an XHTML label. Its native
    // replacement no longer needs the XHTML extension.
    if !super::foreign_object::is_foreign(t) {
        conditions(out, t);
    }
    // The text's own non-inherited properties, overriding any rule that matches the `<g>`. The
    // transform too: a `transform` declaration in a rule or `style` beats the attribute.
    let transform = own_transform(css, style_t);
    let mut style = format!("transform:{};", if transform.is_empty() { IDENTITY } else { &transform });
    for (p, initial) in
        [("opacity", "1"), ("clip-path", "none"), ("mask", "none"), ("filter", "none"), ("mix-blend-mode", "normal"), ("isolation", "auto")]
    {
        let _ = write!(style, "{p}:{};", css.own(style_t, p).as_deref().unwrap_or(initial));
    }
    // Only explicit visibility inside the label overrides a hidden ancestor. Other
    // placeholders must still inherit visibility from each use.
    if text.force_visible {
        style.push_str("visibility:visible;");
    } else if let Some(v) = css.own(style_t, "visibility") {
        let _ = write!(style, "visibility:{v};");
    }
    let _ = write!(out, " style=\"{}display:inline\">", xml_escape(&style));
    let b = text.marker;
    let d = format!("M{} {}H{}V{}H{}Z", b.x0, b.y0, b.x1, b.y1, b.x0);
    // The character style carries fill opacity. The paths only identify text or resolve paint servers.
    const REST: &str = "stroke:none;fill-opacity:1;opacity:1;display:inline;marker:none;clip-path:none;mask:none;filter:none";
    let _ = write!(out, "<{q}path id=\"{prefix}{index}\" style=\"fill:#{:06x};{REST}\" d=\"{d}\"/>", index & 0xff_ffff);
    // Match the main path's ID presence for author rules. The paint prefix cannot parse as a slot.
    for (k, p) in paints.iter().enumerate() {
        let _ = write!(out, "<{q}path id=\"{prefix}paint-{index}-{k}\" style=\"fill:{};{REST}\" d=\"{d}\"/>", xml_escape(p));
    }
    let _ = write!(out, "</{q}g>");
}

/// [`Ctx::is_inline_child`], in the styles `css` of the document of `c`.
fn is_inline(css: &Styles, c: XNode) -> bool {
    c.is_element()
        && c.tag_name().namespace() == Some(SVG_NS)
        && matches!(c.tag_name().name(), "tspan" | "textPath" | "a")
        && css.own(c, "display").as_deref() != Some("none")
}

/// Computed text properties of the document's elements.
struct Ctx {
    css: Rc<Styles>,
    /// Pixels per inch absolute lengths convert at ([`super::RootUnits::dpi`]).
    dpi: f64,
    /// The size in user units of the viewport that the root element makes.
    root_viewport: (f64, f64),
    /// The size of the viewport of what is in each element read so far ([`Self::viewport_in`]).
    viewports: RefCell<HashMap<roxmltree::NodeId, (f64, f64)>>,
    /// Does a length in percent of a viewport place or stroke a text ([`measures_viewports`])?
    measures_viewports: bool,
    /// For the styles of one `<use>` instance: the element the `<use>` shows and the `<use>`, and
    /// the same for each `<use>` whose copy holds that one. The shown element inherits from the
    /// `<use>` rather than from its parent (SVG 2 §5.6,
    /// https://www.w3.org/TR/SVG2/struct.html#UseElement).
    hosts: Hosts,
    /// What each element read so far passes on ([`Self::styles_passed_on`]).
    environments: RefCell<HashMap<roxmltree::NodeId, usize>>,
    /// The numbers of [`Self::environment`]. The styles of a `<use>` instance share them.
    numbers: Rc<RefCell<Numbers>>,
    sizes: RefCell<HashMap<roxmltree::NodeId, f64>>,
    weights: RefCell<HashMap<roxmltree::NodeId, u16>>,
    elems: RefCell<HashMap<roxmltree::NodeId, Rc<ElemStyle>>>,
    /// The first strong characters of each `<text>` read so far, by the `<text>`
    /// ([`Self::first_strong_rtl`]).
    strong: RefCell<HashMap<roxmltree::NodeId, Rc<FirstStrong>>>,
    /// The language each element read so far sets ([`Self::language`]), by the element that sets
    /// it. The styles of a `<use>` instance share it, so each value is read once however many
    /// elements inherit it.
    languages: Rc<RefCell<HashMap<roxmltree::NodeId, Option<String>>>>,
    /// The path each `<textPath>` read so far follows ([`Self::text_path`]); `None` where it has
    /// no usable one. The styles of a `<use>` instance share it, so each path is found and parsed
    /// once however many `<use>` elements show its text.
    paths: Rc<RefCell<HashMap<roxmltree::NodeId, Option<Rc<FollowedPath>>>>>,
    /// Each element id in the document and the first element in document order that carries it
    /// ([`Self::element`]). It is built when the first `<textPath>` names an element, and the
    /// styles of a `<use>` instance share it.
    ids: Rc<OnceCell<HashMap<Box<str>, roxmltree::NodeId>>>,
    /// The family and style of the face each name asked for so far is one of
    /// ([`Self::named_face`]). The styles of a `<use>` instance share it.
    named_faces: Rc<RefCell<NamedFaces>>,
    /// The optical size axis of each font asked for so far, by family and style
    /// ([`Self::set_optical_size`]). The styles of a `<use>` instance share it.
    optical_axes: Rc<RefCell<OpticalAxes>>,
}

/// The elements that `<use>`s show, each with its `<use>` ([`Ctx::hosts`]).
type Hosts = Vec<(roxmltree::NodeId, roxmltree::NodeId)>;

/// The numbers [`Ctx::environment`] gives.
#[derive(Default)]
struct Numbers {
    /// The number of what each element read so far sets itself; `None` where it sets nothing.
    own: HashMap<roxmltree::NodeId, Option<usize>>,
    sets: HashMap<Vec<(String, String)>, usize>,
    /// The number of each environment, by that of the element around and what the element sets.
    environments: HashMap<(Option<usize>, Option<usize>), usize>,
    /// The number of each environment in a viewport, by its own and the bits of the viewport's sides.
    in_viewports: HashMap<(usize, [u64; 2]), usize>,
}

impl Numbers {
    /// The number for element `n` in an element with the number `around`: the same when `n` sets
    /// nothing.
    fn of(&mut self, around: Option<usize>, n: XNode, css: &Styles) -> usize {
        let own = match self.own.get(&n.id()) {
            Some(own) => *own,
            None => {
                let set = passed_on(n, css);
                let next = self.sets.len();
                let own = if set.is_empty() { None } else { Some(*self.sets.entry(set).or_insert(next)) };
                self.own.insert(n.id(), own);
                own
            }
        };
        if let (Some(around), None) = (around, own) {
            return around;
        }
        let next = self.environments.len();
        *self.environments.entry((around, own)).or_insert(next)
    }

    /// The number for the environment `styles` in a viewport of the size `(width, height)`.
    fn in_viewport(&mut self, styles: usize, (width, height): (f64, f64)) -> usize {
        let next = self.in_viewports.len();
        *self.in_viewports.entry((styles, [width.to_bits(), height.to_bits()])).or_insert(next)
    }
}

/// Does `xml` have a text, or a `<use>`, with a length in percent of the viewport around it: one that places it,
/// or that its stroke takes? Without one, a text is the same in each viewport.
fn measures_viewports(xml: &roxmltree::Document) -> bool {
    // The name of a property can have capitals in a style.
    let sets_stroke = |css: &str| css.contains('%') && css.to_ascii_lowercase().contains("stroke");
    xml.descendants().any(|n| {
        if n.is_text() {
            return n.parent().is_some_and(|p| p.has_tag_name("style")) && n.text().is_some_and(sets_stroke);
        }
        // An XHTML label may take its percentage frame from a style sheet.
        if is_foreign(n) {
            return true;
        }
        let in_region = n.parent_element().is_some_and(|p| p.tag_name().name() == "flowRegion");
        let is_placed = in_region || matches!(n.tag_name().name(), "text" | "tspan" | "textPath" | "a" | "use");
        n.attributes().filter(|a| a.value().contains('%')).any(|a| match a.name() {
            "x" | "y" | "dx" | "dy" | "textLength" => is_placed,
            "width" | "height" => in_region,
            "style" => sets_stroke(a.value()),
            name => matches!(name, "stroke-width" | "stroke-dasharray" | "stroke-dashoffset"),
        })
    })
}

/// The size of the `viewBox` of element `n`, if it has one with sides above zero.
pub(super) fn view_box_size(n: XNode) -> Option<(f64, f64)> {
    let view_box = svgtypes::ViewBox::from_str(budget::value(n, "viewBox")?).ok()?;
    sized(view_box.w, view_box.h)
}

/// `width` and `height`, if both are finite and above zero.
fn sized(width: f64, height: f64) -> Option<(f64, f64)> {
    [width, height].iter().all(|side| side.is_finite() && *side > 0.0).then_some((width, height))
}

/// What a length in percent of a viewport with the sides `width` and `height` is of, when it is one of neither
/// side, such as a radius or the width of a stroke (SVG 2 §8.9, https://www.w3.org/TR/SVG2/coords.html#Units).
fn diagonal((width, height): (f64, f64)) -> f64 {
    ((width * width + height * height) / 2.0).sqrt()
}

/// The attributes and properties element `n` sets, sorted, without those known to change nothing in
/// a text that inherits from it.
fn passed_on(n: XNode, css: &Styles) -> Vec<(String, String)> {
    let stays = |name: &str| {
        matches!(name, "id" | "class" | "style" | "x" | "y" | "width" | "height" | "href" | "viewBox" | "transform")
            || matches!(name, "opacity" | "clip-path" | "mask" | "filter" | "mix-blend-mode" | "isolation" | "display")
            || (name.starts_with("data-") && name != FACE)
    };
    // Each value a text reads: [`budget::value`] takes the first of a name, and these two have their own rules.
    let mut own: Vec<(String, String)> = own_language(n).map(|v| ("lang".to_string(), v.to_string())).into_iter().collect();
    own.extend(n.attribute((roxmltree::NS_XML_URI, "space")).map(|v| ("space".to_string(), v.to_string())));
    let mut names = HashSet::from(["lang", "space"]);
    for a in n.attributes().filter(|a| budget::reads_namespace(a.namespace()) && !stays(a.name())) {
        if names.insert(a.name()) {
            own.push((a.name().to_string(), a.value().to_string()));
        }
    }
    own.extend(css.declared(n).iter().filter(|(k, _)| !stays(k)).map(|(k, v)| (format!("style {k}"), v.clone())));
    own.sort();
    own
}

/// Font names with the weight, slant and Variable Font settings asked of each, their values as bits,
/// and the family and style of the face each is one of.
type NamedFaces = HashMap<(String, u16, bool, Vec<(String, u64)>), Option<(String, String)>>;

/// The optical size axis of fonts, by family and style; `None` for one without it.
type OpticalAxes = HashMap<(String, String), Option<OpticalAxis>>;

/// The path a `<textPath>` follows ([`Ctx::text_path`]).
struct FollowedPath {
    path: BezPath,
    /// The `pathLength` of the element the `<textPath>` points at, 0 or greater; `None` when the
    /// `<textPath>` has its own `path` or the element has no such value.
    author_length: Option<f64>,
}

#[cfg(test)]
thread_local! {
    /// How many times [`Ctx::read_text_path`] has read a `<textPath>`'s path on this thread.
    static TEXT_PATH_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many times [`Ctx::language`] has read an element's language tag on this thread.
    static LANGUAGE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many characters of font names [`letters`] has read on this thread.
    static LETTERS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many font names [`Ctx::named_face`] has looked up on this thread.
    static NAMED_FACE_LOOKUPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many times [`Ctx::element`] has walked a document's elements on this thread.
    static ID_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// When set, [`Ctx::element`] walks the document for each id instead of using the map, so
    /// tests can compare the two.
    static LINEAR_IDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Ctx {
    fn new(xml: &roxmltree::Document, dpi: f64) -> Self {
        let mut cx = Self {
            css: Rc::new(Styles::new(xml)),
            dpi,
            root_viewport: (100.0, 100.0),
            viewports: RefCell::default(),
            measures_viewports: measures_viewports(xml),
            hosts: vec![],
            environments: RefCell::default(),
            numbers: Rc::default(),
            sizes: RefCell::default(),
            weights: RefCell::default(),
            elems: RefCell::default(),
            strong: RefCell::default(),
            languages: Rc::default(),
            paths: Rc::default(),
            ids: Rc::default(),
            named_faces: Rc::default(),
            optical_axes: Rc::default(),
        };
        let root = xml.root_element();
        let dim = |a: &str| root.attribute(a).and_then(|v| cx.length(v, DEFAULT_FONT_SIZE, 0.0)).filter(|v| *v > 0.0);
        cx.root_viewport = view_box_size(root).unwrap_or_else(|| (dim("width").unwrap_or(100.0), dim("height").unwrap_or(100.0)));
        cx
    }

    /// The styles of element `shown` as `<use>` `u`, itself in these styles, shows it.
    fn instance(&self, shown: XNode, u: XNode) -> Self {
        let mut hosts = self.hosts.clone();
        hosts.push((shown.id(), u.id()));
        let cx = self.with_hosts(hosts);
        // The `<use>` stands in the same place in both, so the elements around it are not read again.
        cx.environments.borrow_mut().insert(u.id(), self.styles_passed_on(u));
        cx.viewports.borrow_mut().insert(u.id(), self.viewport_in(u));
        cx
    }

    /// The styles of the document's elements, with each element in `hosts` shown by its `<use>` there. With no
    /// `hosts`, each element has the styles of its own place in the document.
    fn with_hosts(&self, hosts: Hosts) -> Self {
        Self {
            css: self.css.clone(),
            dpi: self.dpi,
            root_viewport: self.root_viewport,
            viewports: RefCell::default(),
            measures_viewports: self.measures_viewports,
            hosts,
            environments: RefCell::default(),
            numbers: self.numbers.clone(),
            sizes: RefCell::default(),
            weights: RefCell::default(),
            elems: RefCell::default(),
            strong: RefCell::default(),
            languages: self.languages.clone(),
            paths: self.paths.clone(),
            ids: self.ids.clone(),
            named_faces: self.named_faces.clone(),
            optical_axes: self.optical_axes.clone(),
        }
    }

    /// The family and style of the face that `st`'s family is another name of
    /// ([`FontDb::css_named_face`]), looked up once for each name, weight, slant and settings.
    fn named_face(&self, st: &CharStyle, weight: u16, italic: bool) -> Option<(String, String)> {
        let axes = st.font_axes.iter().map(|(tag, v)| (tag.clone(), v.to_bits())).collect();
        let mut faces = self.named_faces.borrow_mut();
        let face = faces.entry((st.font_family.clone(), weight, italic, axes)).or_insert_with(|| {
            #[cfg(test)]
            NAMED_FACE_LOOKUPS.set(NAMED_FACE_LOOKUPS.get() + 1);
            FontDb::global().css_named_face(&st.font_family, weight, italic, &st.font_axes)
        });
        face.clone()
    }

    /// Give `st`, the font, size and Variable Font settings of element `n`'s characters, the optical size
    /// a browser draws them at, where the font has that axis: the one the settings hold, else, unless
    /// `font-optical-sizing` is `none`, the font size within the axis
    /// (<https://www.w3.org/TR/css-fonts-4/#font-optical-sizing-def>). The font size is the one in the
    /// text's user units, whatever its transform. One that is the size the face has by itself is no setting,
    /// and neither is a setting of that size beside `font-optical-sizing: none`, which export writes for a
    /// named instance (`10pt Bold`). A size set on the type is written without `none`, and stays a setting.
    fn set_optical_size(&self, n: XNode, st: &mut CharStyle) {
        let known = self.optical_axes.borrow().get(&(st.font_family.clone(), st.font_style.clone())).copied();
        let axis = known.unwrap_or_else(|| {
            let axis = OpticalAxis::of(st);
            self.optical_axes.borrow_mut().insert((st.font_family.clone(), st.font_style.clone()), axis);
            axis
        });
        let Some(axis) = axis else { return };
        // It is no presentation attribute.
        let sizing = |a: XNode| self.css.declared(a).get("font-optical-sizing").and_then(|v| optical_sizing(v));
        let follows = self.lineage(n).find_map(sizing).unwrap_or(true);
        // Export writes three decimals.
        let is_own = |size: f64| (size - axis.own).abs() < 1e-3;
        match st.font_axes.get("opsz").copied() {
            Some(set) if !follows && is_own(set) => {
                st.font_axes.remove("opsz");
            }
            None if follows => {
                let size = st.size.clamp(axis.min, axis.max);
                if !is_own(size) {
                    st.font_axes.insert("opsz".into(), size);
                }
            }
            _ => {}
        }
    }

    /// The element `n` inherits from: its parent, or the `<use>` for the element it shows.
    fn parent<'a, 'i>(&self, n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        match self.hosts.iter().find(|(shown, _)| *shown == n.id()) {
            Some(&(_, u)) => n.document().get_node(u),
            None => n.parent_element(),
        }
    }

    /// A number for what element `n` passes on to what is in it, or to what it shows if it is a
    /// `<use>`: elements with the same number give a text the same styles and, in a document where that
    /// matters to one, the same viewport.
    fn environment(&self, n: XNode) -> usize {
        let styles = self.styles_passed_on(n);
        if !self.measures_viewports {
            return styles;
        }
        let viewport = self.viewport_in(n);
        self.numbers.borrow_mut().in_viewport(styles, viewport)
    }

    /// [`Self::environment`] without the viewport.
    fn styles_passed_on(&self, n: XNode) -> usize {
        if let Some(e) = self.environments.borrow().get(&n.id()) {
            return *e;
        }
        let around = self.parent(n).map(|p| self.styles_passed_on(p));
        let e = self.numbers.borrow_mut().of(around, n, &self.css);
        self.environments.borrow_mut().insert(n.id(), e);
        e
    }

    /// The size in user units of the viewport around element `n`, or around the `<use>` that shows it: what the
    /// lengths of `n` in percent are of (SVG 2 §8.9, https://www.w3.org/TR/SVG2/coords.html#Units).
    fn viewport(&self, n: XNode) -> (f64, f64) {
        self.parent(n).map_or(self.root_viewport, |p| self.viewport_in(p))
    }

    /// The size of the viewport around the elements in `n`, or around the element that `n` shows if it is a `<use>`:
    /// that around `n`, unless `n` makes one itself ([`Self::made_viewport`]). An `<svg>` or `<symbol>` that a
    /// `<use>` shows makes its own, so what is in it has that one.
    fn viewport_in(&self, n: XNode) -> (f64, f64) {
        if let Some(size) = self.viewports.borrow().get(&n.id()) {
            return *size;
        }
        let around = self.viewport(n);
        let size = if n.parent_element().is_some() { self.made_viewport(n, around).unwrap_or(around) } else { around };
        self.viewports.borrow_mut().insert(n.id(), size);
        size
    }

    /// The size of the viewport that element `n` makes inside one of the size `around`
    /// (https://www.w3.org/TR/SVG2/coords.html#EstablishingANewSVGViewport): that of the `viewBox` of a nested
    /// `<svg>` or a `<symbol>`, else the one the `<use>` that shows it gives it, and the size of the `<svg>` itself
    /// for a side the `<use>` leaves out. A missing or unreadable side takes the whole side of `around`.
    /// `None` for another element or a size that isn't above zero. As usvg, this leaves out a `<symbol>`'s own size.
    fn made_viewport(&self, n: XNode, around: (f64, f64)) -> Option<(f64, f64)> {
        let name = budget::svg_name(n).filter(|name| matches!(*name, "svg" | "symbol"))?;
        if let Some(size) = view_box_size(n) {
            return Some(size);
        }
        let host = self.parent(n).filter(|p| budget::svg_name(*p) == Some("use"));
        let sizes: Vec<XNode> = host.into_iter().chain((name == "svg").then_some(n)).collect();
        let side = |attribute: &str, whole: f64| {
            sizes
                .iter()
                .find_map(|&e| Some((e, budget::value(e, attribute)?)))
                .and_then(|(e, value)| self.length(value, self.font_size(e), whole))
                .unwrap_or(whole)
        };
        sized(side("width", around.0), side("height", around.1))
    }

    /// Element `n` and the elements it inherits from, nearest first.
    fn lineage<'a, 'i>(&self, n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
        std::iter::successors(Some(n), |a| self.parent(*a))
    }

    fn selects_label(&self, label: XNode, selection: foreign_object::Selection) -> bool {
        label.parent_element().is_some_and(|switch| selection.selects(|name| self.prop(switch, name)))
    }

    /// An inherited property: the nearest specified value other than `inherit`.
    fn prop(&self, n: XNode, name: &str) -> Option<String> {
        self.lineage(n).find_map(|a| self.css.own(a, name).filter(|v| v != "inherit"))
    }

    /// A length in user units: absolute units convert at [`Self::dpi`], `em` and `ex` are relative
    /// to `em` (the font size) and percentages to `pct`.
    fn length(&self, v: &str, em: f64, pct: f64) -> Option<f64> {
        use svgtypes::LengthUnit as L;
        let l = svgtypes::Length::from_str(v.trim()).ok()?;
        let n = l.number;
        let v = match l.unit {
            L::None | L::Px => n,
            L::Pt => n * self.dpi / PT_PER_IN,
            L::Pc => n * self.dpi / 6.0,
            L::In => n * self.dpi,
            L::Cm => n * self.dpi / 2.54,
            L::Mm => n * self.dpi / 25.4,
            L::Em => n * em,
            L::Ex => n * em / 2.0,
            L::Percent => n / 100.0 * pct,
        };
        v.is_finite().then_some(v)
    }

    /// A `font-size` value given the parent's computed size (CSS keywords are relative to `medium`).
    fn parse_font_size(&self, v: &str, parent: f64) -> Option<f64> {
        let k = match v.trim() {
            "xx-small" => 3.0 / 5.0,
            "x-small" => 3.0 / 4.0,
            "small" => 8.0 / 9.0,
            "medium" => 1.0,
            "large" => 6.0 / 5.0,
            "x-large" => 3.0 / 2.0,
            "xx-large" => 2.0,
            "larger" => return Some(parent * 1.2),
            "smaller" => return Some(parent / 1.2),
            v => return self.length(v, parent, parent).filter(|s| *s > 0.0),
        };
        Some(DEFAULT_FONT_SIZE * k)
    }

    /// Computed `font-size` of an element.
    fn font_size(&self, n: XNode) -> f64 {
        if let Some(s) = self.sizes.borrow().get(&n.id()) {
            return *s;
        }
        let parent = self.parent(n).map_or(DEFAULT_FONT_SIZE, |p| self.font_size(p));
        let s = self.css.own(n, "font-size").and_then(|v| self.parse_font_size(&v, parent)).unwrap_or(parent);
        self.sizes.borrow_mut().insert(n.id(), s);
        s
    }

    /// Computed `font-weight` of an element (100–900).
    fn weight(&self, n: XNode) -> u16 {
        if let Some(w) = self.weights.borrow().get(&n.id()) {
            return *w;
        }
        let parent = self.parent(n).map_or(400, |p| self.weight(p));
        let w = match self.css.own(n, "font-weight").as_deref() {
            Some("normal") => 400,
            Some("bold") => 700,
            Some("bolder") => match parent {
                ..=349 => 400,
                350..=549 => 700,
                _ => 900,
            },
            Some("lighter") => match parent {
                ..=549 => 100,
                550..=749 => 400,
                _ => 700,
            },
            Some(v) => v.parse::<f64>().ok().filter(|w| (1.0..=1000.0).contains(w)).map_or(parent, |w| w.round() as u16),
            None => parent,
        };
        self.weights.borrow_mut().insert(n.id(), w);
        w
    }

    /// A fill or stroke and its opacity, 1 for no paint. usvg resolves any `url(#…)` paint separately.
    fn paint(&self, n: XNode, prop: &str, opacity_prop: &str) -> (Paint, Option<String>, f32) {
        let opacity = self.lineage(n).find_map(|a| self.css.own_as(a, opacity_prop, paint_opacity)).unwrap_or(1.0);
        let initial = if prop == "fill" { Paint::solid(Color::BLACK) } else { Paint::None };
        let Some(v) = self.prop(n, prop) else { return (initial, None, opacity) };
        match svgtypes::Paint::from_str(&v) {
            Ok(svgtypes::Paint::None) => (Paint::None, None, 1.0),
            Ok(svgtypes::Paint::Color(c)) => solid(c, opacity),
            Ok(svgtypes::Paint::CurrentColor) => self
                .prop(n, "color")
                .and_then(|c| svgtypes::Color::from_str(&c).ok())
                .map_or((Paint::solid(Color::BLACK), None, opacity), |c| solid(c, opacity)),
            Ok(svgtypes::Paint::FuncIRI(..)) => (Paint::None, Some(v), opacity),
            _ => (initial, None, opacity),
        }
    }

    /// Character attributes of an element inside `<text>` (cached).
    fn elem(&self, n: XNode) -> Rc<ElemStyle> {
        if let Some(e) = self.elems.borrow().get(&n.id()) {
            return e.clone();
        }
        let css = &self.css;
        let mut st = CharStyle::default();
        let mut listed_style = None;
        let italic = self.prop(n, "font-style").is_some_and(|s| s == "italic" || s == "oblique");
        let weight = self.weight(n);
        // The element that gives the list is the one whose attribute says what it names.
        let listed = self.lineage(n).find_map(|a| {
            let families = css.own(a, "font-family").filter(|v| v != "inherit")?;
            let face = budget::value(a, FACE).and_then(exported_face).filter(|f| f.weight == weight && f.italic == italic);
            Some((families, face))
        });
        if let Some((family, style)) = listed.and_then(|(families, face)| listed_family(&families, face)) {
            (st.font_family, listed_style) = (family, style);
        }
        let size = self.font_size(n);
        st.size = size;
        let style_known = listed_style.is_some();
        st.font_style = listed_style.unwrap_or_else(|| css_style_name(weight, italic));
        // Inherited: `inherit`, `unset`, `revert` and a value CSS ignores leave the one inherited.
        let own = |a: XNode| css.own_as(a, "font-variation-settings", variation_settings);
        st.font_axes = self.lineage(n).find_map(own).unwrap_or_default();
        // A name of one face (its PostScript name or legacy family name), as export writes for a
        // style the weight and slant don't lead to: that face's own family and style.
        if !style_known && let Some((family, style)) = self.named_face(&st, weight, italic) {
            (st.font_family, st.font_style) = (family, style);
        }
        self.set_optical_size(n, &mut st);
        let (fill, mut fill_url, fill_opacity) = self.paint(n, "fill", "fill-opacity");
        st.fill = fill;
        st.fill_opacity = fill_opacity;
        let (stroke, mut stroke_url, stroke_opacity) = self.paint(n, "stroke", "stroke-opacity");
        if !stroke.is_none() || stroke_url.is_some() {
            // The lengths of a stroke in percent are of the viewport (SVG 2 §13.5.2,
            // https://www.w3.org/TR/SVG2/painting.html#StrokeWidth).
            let across = diagonal(self.viewport(n));
            st.stroke = stroke;
            st.stroke_opacity = stroke_opacity;
            st.stroke_width = self.prop(n, "stroke-width").and_then(|w| self.length(&w, size, across)).unwrap_or(1.0);
            st.stroke_cap = match self.prop(n, "stroke-linecap").as_deref() {
                Some("round") => LineCap::Round,
                Some("square") => LineCap::Square,
                _ => LineCap::Butt,
            };
            st.stroke_join = match self.prop(n, "stroke-linejoin").as_deref() {
                Some("round") => LineJoin::Round,
                Some("bevel") => LineJoin::Bevel,
                _ => LineJoin::Miter,
            };
            st.stroke_miter_limit =
                self.prop(n, "stroke-miterlimit").and_then(|m| m.trim().parse::<f64>().ok()).filter(|m| m.is_finite()).map_or(4.0, |m| m.max(1.0));
            let pattern: Vec<f64> =
                self.prop(n, "stroke-dasharray").map_or(vec![], |d| list(&d).filter_map(|v| self.length(v, size, across)).collect());
            let offset = self.prop(n, "stroke-dashoffset").and_then(|o| self.length(&o, size, across)).unwrap_or(0.0);
            st.stroke_dash = Some(Dash { pattern, offset, align_corners: false }).filter(Dash::is_dashed);
        }
        if let Some(v) = self.prop(n, "letter-spacing").and_then(|v| self.length(&v, size, size))
            && size > 0.0
        {
            st.tracking = v / size * 1000.0;
        }
        if let Some(v) = self.prop(n, "kerning").and_then(|v| self.length(&v, size, size))
            && size > 0.0
        {
            st.kerning = Some(v / size * 1000.0);
        }
        // `font-kerning: none` turns the font's kerning off, which manual kerning of 0 does here. It
        // is no presentation attribute, and a value CSS ignores leaves the one inherited. A `kern` of
        // `font-feature-settings` takes precedence over it
        // (<https://www.w3.org/TR/css-fonts-4/#feature-variation-precedence>).
        let font_kerning = |a: XNode| match css.declared(a).get("font-kerning")?.to_ascii_lowercase().as_str() {
            "none" => Some(false),
            "auto" | "normal" | "initial" => Some(true),
            _ => None,
        };
        let own = |a: XNode| css.own_as(a, "font-feature-settings", feature_settings);
        let settings = self.lineage(n).find_map(own).unwrap_or_default();
        let kern = settings.get("kern").map(|v| *v != 0).or_else(|| self.lineage(n).find_map(font_kerning));
        if st.kerning.is_none() && kern == Some(false) {
            st.kerning = Some(0.0);
        }
        set_features(&mut st, &settings, || all_capitals(n));
        if let Some(d) = self.prop(n, "text-decoration") {
            st.underline = d.contains("underline");
            st.strikethrough = d.contains("line-through");
        }
        // `baseline-shift` isn't inherited but nests: each element shifts its parent's baseline.
        let own = match css.own(n, "baseline-shift").as_deref().map(str::trim) {
            Some("sub") => -0.2 * size,
            Some("super") => 0.4 * size,
            Some(v) => self.length(v, size, size).unwrap_or(0.0),
            None => 0.0,
        };
        let parent = if n.tag_name().name() == "text" { 0.0 } else { n.parent_element().map_or(0.0, |p| self.elem(p).style.baseline_shift) };
        st.baseline_shift = parent + own;
        let (char_direction, bidi_notes) = self.char_direction(n);
        st.char_direction = char_direction;
        st.language = self.language(n);
        if self.prop(n, "visibility").is_some_and(|v| v == "hidden" || v == "collapse") {
            (st.fill, st.stroke, fill_url, stroke_url) = (Paint::None, Paint::None, None, None);
            (st.fill_opacity, st.stroke_opacity) = (1.0, 1.0);
        }
        let word_spacing = self.prop(n, "word-spacing").and_then(|v| self.length(&v, size, size)).unwrap_or(0.0);
        let order = self.prop(n, "paint-order").and_then(|v| svgtypes::PaintOrder::from_str(&v).ok()).unwrap_or_default().order;
        let at = |k| order.iter().position(|o| *o == k);
        let stroke_first = at(svgtypes::PaintOrderKind::Stroke) < at(svgtypes::PaintOrderKind::Fill);
        let drop = self.drop(n, &st);
        let e = Rc::new(ElemStyle { style: st, fill: fill_url, stroke: stroke_url, word_spacing, drop, stroke_first, bidi_notes });
        self.elems.borrow_mut().insert(n.id(), e.clone());
        e
    }

    /// The language of element `n`'s characters: the nearest element that sets one decides, also
    /// with a value that names none.
    fn language(&self, n: XNode) -> Option<String> {
        let (setter, tag) = self.lineage(n).find_map(|a| Some((a.id(), own_language(a)?)))?;
        if let Some(known) = self.languages.borrow().get(&setter) {
            return known.clone();
        }
        #[cfg(test)]
        LANGUAGE_READS.set(LANGUAGE_READS.get() + 1);
        let language = char_language(tag);
        self.languages.borrow_mut().insert(setter, language.clone());
        language
    }

    /// How far the alphabetic baseline of the characters of element `n`, in style `st`, is below the
    /// point they are placed at: the height of the baseline its `alignment-baseline` or
    /// `dominant-baseline` puts there ([`Self::baseline`]). `None` when they name none.
    fn drop(&self, n: XNode, st: &CharStyle) -> Option<f64> {
        let [ascent, descent, x_height] = self.baseline(n)?;
        // Without the font, the proportions the layout gives its box.
        let (a, d, x) = FontDb::global().style_face(st).map_or((0.8, 0.2, 0.5), |f| {
            let ((a, d), em) = (f.vertical_metrics(), f.units_per_em());
            (a / em, d / em, f.x_height() / em)
        });
        Some((ascent * a + descent * d + x_height * x) * st.size)
    }

    /// The baseline ([`baseline_height`]) of element `n` that sits where its characters are placed:
    /// the one its own `alignment-baseline` names, else that of its `dominant-baseline`, which is
    /// inherited. Each element's characters are placed by its own values, as Chromium does. `auto` is
    /// the alphabetic baseline on the `<text>` and around it, and the parent's inside it.
    fn baseline(&self, n: XNode) -> Option<[f64; 3]> {
        // An attribute in another application's namespace (`x:dominant-baseline`) is none of these.
        let own = |a: XNode, name: &str| self.css.own(a, name).map(|v| v.trim().to_ascii_lowercase());
        let aligned = self.lineage(n).map(|a| own(a, "alignment-baseline")).find(|v| v.as_deref() != Some("inherit")).flatten();
        let aligned = match aligned.as_deref() {
            // SVG 1.1's names for the edges of the line box.
            Some("before-edge") => baseline_height("text-before-edge"),
            Some("after-edge") => baseline_height("text-after-edge"),
            v => v.and_then(baseline_height),
        };
        if aligned.is_some() {
            return aligned;
        }
        let mut inside = true;
        for a in self.lineage(n) {
            inside &= a.tag_name().name() != "text";
            let Some(v) = own(a, "dominant-baseline") else { continue };
            let height = baseline_height(&v);
            if height.is_some() || (!inside && matches!(v.as_str(), "auto" | "initial")) {
                return height;
            }
        }
        None
    }

    /// The computed `unicode-bidi` of element `n`, in lowercase. It is not inherited: `normal`
    /// unless `n` sets it, and its parent's value for `inherit`.
    fn unicode_bidi(&self, n: XNode) -> String {
        let mut at = Some(n);
        while let Some(a) = at {
            match self.css.own(a, "unicode-bidi").map(|v| v.trim().to_ascii_lowercase()) {
                Some(v) if v == "inherit" => at = self.parent(a),
                Some(v) => return v,
                None => break,
            }
        }
        "normal".into()
    }

    /// Whether the computed `direction` of element `n` is `rtl`, in any letter case (CSS keywords
    /// are ASCII case-insensitive, https://www.w3.org/TR/css-values-3/#keywords).
    fn is_rtl(&self, n: XNode) -> bool {
        self.prop(n, "direction").is_some_and(|d| d.trim().eq_ignore_ascii_case("rtl"))
    }

    /// The Character Direction of the characters of element `n` inside a `<text>`, and what it
    /// leaves out (SVG 1.1 §10.7.4,
    /// https://www.w3.org/TR/SVG11/text.html#RelationshipWithBi-directionality, and CSS Writing
    /// Modes 3 §2.2, https://www.w3.org/TR/css-writing-modes-3/#unicode-bidi). A `<tspan>`,
    /// `<textPath>` or `<a>` whose `unicode-bidi` opens an embedding gives its characters an
    /// embedding in its `direction`; one that opens none (`normal`) leaves them in its parent's.
    /// The text model holds one level of embedding and no override or isolation: overrides and
    /// isolates become embeddings, `plaintext` an embedding in the direction of its first strong
    /// character, and an embedding inside another an embedding of its own, each with a note. The
    /// `<text>` itself sets the paragraph direction ([`pin_direction`]) and no Character Direction.
    fn char_direction(&self, n: XNode) -> (Option<ParaDirection>, Vec<&'static str>) {
        let name = n.tag_name().name();
        let bidi = self.unicode_bidi(n);
        if !matches!(name, "tspan" | "textPath" | "a") {
            let notes =
                if name == "text" && matches!(bidi.as_str(), "bidi-override" | "isolate-override") { vec![BIDI_TEXT_OVERRIDE] } else { vec![] };
            return (None, notes);
        }
        let parent = n.parent_element().map(|p| self.elem(p));
        let inherited = parent.as_ref().and_then(|p| p.style.char_direction);
        let mut notes = parent.map_or_else(Vec::new, |p| p.bidi_notes.clone());
        let rtl = |rtl: bool| Some(if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight });
        let own = || rtl(self.is_rtl(n));
        let (dir, note) = match bidi.as_str() {
            "embed" => (own(), None),
            "bidi-override" => (own(), Some(BIDI_OVERRIDE)),
            "isolate" => (own(), Some(BIDI_ISOLATE)),
            "isolate-override" => (own(), Some(BIDI_ISOLATE_OVERRIDE)),
            "plaintext" => (rtl(self.first_strong_rtl(n) == Some(true)), Some(BIDI_PLAINTEXT)),
            // `normal`, and a value CSS ignores.
            _ => return (inherited, notes),
        };
        for note in note.into_iter().chain(inherited.map(|_| BIDI_NESTED)) {
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
        (dir, notes)
    }

    /// Whether the first strong character (UAX #9 P2) of the characters [`Self::collect`] reads
    /// from element `n` is right to left; `None` when they hold none. The characters of the whole
    /// `<text>` are read once, as one sequence, so an isolate that opens in one text node and
    /// closes in a later one is skipped whole ([`FirstStrong`]).
    fn first_strong_rtl(&self, n: XNode) -> Option<bool> {
        // The `<text>` (or outermost element) whose characters hold those of `n`.
        let mut root = n;
        while let Some(p) = root.parent_element().filter(|_| root.tag_name().name() != "text" && self.is_inline_child(root)) {
            root = p;
        }
        let strong = self.strong.borrow().get(&root.id()).cloned();
        let strong = strong.unwrap_or_else(|| {
            let mut chars = vec![];
            let mut spans = HashMap::new();
            self.inline_chars(root, &mut chars, &mut spans);
            let s = Rc::new(FirstStrong::new(&chars, spans));
            self.strong.borrow_mut().insert(root.id(), s.clone());
            s
        });
        strong.of(n.id())
    }

    /// Appends the characters of element `n` and of its shown inline children to `chars`, in
    /// document order, and the range each of those elements holds to `spans`.
    fn inline_chars(&self, n: XNode, chars: &mut Vec<char>, spans: &mut HashMap<roxmltree::NodeId, Range<usize>>) {
        let start = chars.len();
        for c in n.children() {
            if c.is_text() {
                chars.extend(c.text().unwrap_or("").chars());
            } else if self.is_inline_child(c) {
                self.inline_chars(c, chars, spans);
            }
        }
        spans.insert(n.id(), start..chars.len());
    }

    /// Whether child `c` of a `<text>` content element holds characters of the text: a shown
    /// `<tspan>`, `<textPath>` or `<a>`.
    fn is_inline_child(&self, c: XNode) -> bool {
        is_inline(&self.css, c)
    }

    /// Whether element `n` itself says that runs of spaces are kept: its `white-space`, else its
    /// `xml:space` (SVG 2 §11.10.3). `None` means that it inherits.
    fn keeps_spaces(&self, n: XNode) -> Option<bool> {
        let kept = |word: &str| matches!(word, "pre" | "pre-wrap" | "break-spaces" | "preserve" | "preserve-spaces");
        match self.css.own(n, "white-space").map(|v| v.to_ascii_lowercase()).as_deref() {
            // The parent's setting, also where this element has an `xml:space`.
            Some("inherit" | "unset") => None,
            Some(value) if !value.starts_with("revert") && css::is_white_space(value) => Some(value.split_ascii_whitespace().any(kept)),
            _ => n.attribute((roxmltree::NS_XML_URI, "space")).map(|v| v == "preserve"),
        }
    }

    /// Characters of `el` and its `<tspan>`, `<textPath>` and `<a>` children (newlines and tabs
    /// become spaces; runs of spaces collapse unless `preserve`d or the child keeps them).
    fn collect<'b, 'i>(&self, el: XNode<'b, 'i>, preserve: bool, out: &mut Chars<'b, 'i>) {
        let start = out.chars.len();
        let slot = out.spans.len();
        out.spans.push((el, start..start));
        for c in el.children() {
            if c.is_text() {
                for ch in c.text().unwrap_or("").chars() {
                    let ch = if matches!(ch, '\n' | '\r' | '\t') { ' ' } else { ch };
                    let collapsible = !preserve && ch == ' ';
                    if collapsible && out.collapses {
                        continue;
                    }
                    out.collapses = collapsible;
                    out.chars.push((ch, el));
                }
            } else if self.is_inline_child(c) {
                if c.tag_name().name() == "textPath" {
                    out.path.get_or_insert(c);
                }
                self.collect(c, self.keeps_spaces(c).unwrap_or(preserve), out);
            }
        }
        out.spans[slot].1 = start..out.chars.len();
    }

    /// `textLength` and `lengthAdjust` (SVG 1.1 §10.9.1,
    /// https://www.w3.org/TR/SVG11/text.html#TextElementTextLengthAttribute): the characters of
    /// each element with a `textLength` are fitted to that advance, by adding the difference evenly
    /// between them (`spacing`, the default; it becomes kerning) or by stretching them
    /// (`spacingAndGlyphs`; it becomes horizontal scale, kept within 1–10000%). Innermost elements
    /// first, so an element's length takes in its children's. Vertical type is spaced out only.
    fn fit_lengths(&self, spans: &[(XNode, Range<usize>)], cells: &mut [Cell], vertical: bool, label: &str, warnings: &mut Vec<String>) {
        let n = cells.len();
        for (el, r) in spans.iter().rev() {
            let given = el.attribute("textLength").and_then(|v| self.length(v, self.font_size(*el), self.viewport(*el).0));
            let Some(want) = given.filter(|w| *w >= 0.0) else { continue };
            // Past the largest coordinate, the characters would only be out of reach.
            let want = want.min(vectorcraft_doc::MAX_COORD);
            let Some(part) = cells.get_mut(r.start.min(n)..r.end.min(n)) else { continue };
            let Some(gaps) = part.len().checked_sub(1) else { continue };
            let stretch = el.attribute("lengthAdjust").map(str::trim) == Some("spacingAndGlyphs");
            if stretch && vertical {
                warnings.push(format!("{label}: lengthAdjust=\"spacingAndGlyphs\" on vertical text spaces the characters out instead"));
            }
            // Kerning and scale change shaping (manual kerning turns pair kerning off): measure again.
            for _ in 0..4 {
                let have = advance(&point_text(part));
                if !have.is_finite() || (want - have).abs() < 0.01 {
                    break;
                }
                if stretch && !vertical {
                    let k = want / have;
                    if !k.is_finite() || k <= 0.0 {
                        break;
                    }
                    for c in part.iter_mut() {
                        c.style.h_scale = (c.style.h_scale * k).clamp(1.0, 10_000.0);
                    }
                } else if gaps > 0 {
                    let d = (want - have) / gaps as f64;
                    for c in part.iter_mut().take(gaps) {
                        c.kern += d;
                    }
                } else {
                    break;
                }
            }
        }
    }

    /// The path a `<textPath>` follows, in the text's user space. It is read from the file once
    /// ([`Self::paths`]).
    fn text_path(&self, xml: &roxmltree::Document, tp: XNode) -> Option<Rc<FollowedPath>> {
        if let Some(known) = self.paths.borrow().get(&tp.id()) {
            return known.clone();
        }
        let path = self.read_text_path(xml, tp).map(Rc::new);
        self.paths.borrow_mut().insert(tp.id(), path.clone());
        path
    }

    /// How many elements the path of `<textPath>` `tp` has, when a text built so far follows it
    /// ([`Self::text_path`]); 0 for any other node.
    fn path_elements(&self, tp: XNode) -> usize {
        self.paths.borrow().get(&tp.id()).and_then(|p| p.as_deref()).map_or(0, |p| p.path.elements().len())
    }

    /// Find and parse the path `<textPath>` `tp` follows.
    fn read_text_path(&self, xml: &roxmltree::Document, tp: XNode) -> Option<FollowedPath> {
        #[cfg(test)]
        TEXT_PATH_READS.set(TEXT_PATH_READS.get() + 1);
        let mut author_length = None;
        let mut bp = match tp.attribute("path") {
            Some(d) => crate::parse_svg_path(d).ok()?,
            None => {
                let id = href(tp)?.trim().strip_prefix('#')?;
                let el = self.element(xml, id)?;
                let mut bp = match el.tag_name().name() {
                    "path" => crate::parse_svg_path(el.attribute("d")?).ok()?,
                    _ => crate::parse_svg_path(&self.shape_path(el)?).ok()?,
                };
                bp.apply_affine(parse_transform(el.attribute("transform")));
                if !bp.is_finite() {
                    return None;
                }
                author_length =
                    el.attribute("pathLength").and_then(|v| v.trim().parse::<f64>().ok()).filter(|l| l.is_finite() && *l >= 0.0).map(f64::abs);
                bp
            }
        };
        if tp.attribute("side") == Some("right") {
            bp = bp.reverse_subpaths();
        }
        let usable = bp.segments().next().is_some();
        usable.then_some(FollowedPath { path: bp, author_length })
    }

    /// The first element in document order whose `id` is `id`, as the DOM's `getElementById`
    /// finds it (https://dom.spec.whatwg.org/#dom-nonelementparentnode-getelementbyid). The first
    /// call walks `xml` once to build [`Self::ids`]; later calls look the id up there. `xml` is
    /// the document [`Self::new`] read.
    fn element<'a, 'i>(&self, xml: &'a roxmltree::Document<'i>, id: &str) -> Option<XNode<'a, 'i>> {
        #[cfg(test)]
        if LINEAR_IDS.get() {
            ID_WALKS.set(ID_WALKS.get() + 1);
            return xml.descendants().find(|n| n.is_element() && n.attribute("id") == Some(id));
        }
        let ids = self.ids.get_or_init(|| {
            #[cfg(test)]
            ID_WALKS.set(ID_WALKS.get() + 1);
            let mut ids = HashMap::new();
            for n in xml.descendants().filter(|n| n.is_element()) {
                if let Some(id) = n.attribute("id") {
                    ids.entry(Box::from(id)).or_insert(n.id());
                }
            }
            ids
        });
        let el = xml.get_node(*ids.get(id)?)?;
        debug_assert_eq!(el.attribute("id"), Some(id), "the id map was built from another document");
        Some(el)
    }

    /// The equivalent path of a basic shape (SVG 2 › Basic Shapes), as path data: what a
    /// `<textPath>` that points at it follows. Circles and ellipses start at 3 o'clock and rounded
    /// rects at the end of the top-left corner, all running clockwise; lines and polylines follow
    /// their points. `None` for other elements and for shapes that render nothing. The shape has the
    /// font size and the viewport of its own place in the document, whatever `<use>` shows the text.
    fn shape_path(&self, el: XNode) -> Option<String> {
        let in_place = self.with_hosts(vec![]);
        let ((vw, vh), em) = (in_place.viewport(el), in_place.font_size(el));
        let len = |a: &str, pct: f64| el.attribute(a).and_then(|v| self.length(v, em, pct));
        let x = |a: &str| len(a, vw).unwrap_or(0.0);
        let y = |a: &str| len(a, vh).unwrap_or(0.0);
        let points = || -> Vec<f64> { el.attribute("points").map(|v| list(v).map_while(|t| t.parse().ok()).collect()).unwrap_or_default() };
        let ellipse = |cx: f64, cy: f64, rx: f64, ry: f64| {
            (rx > 0.0 && ry > 0.0).then(|| {
                format!(
                    "M{} {} A{rx} {ry} 0 0 1 {cx} {} A{rx} {ry} 0 0 1 {} {cy} A{rx} {ry} 0 0 1 {cx} {} A{rx} {ry} 0 0 1 {} {cy}Z",
                    cx + rx,
                    cy,
                    cy + ry,
                    cx - rx,
                    cy - ry,
                    cx + rx
                )
            })
        };
        match el.tag_name().name() {
            "circle" => {
                let r = len("r", diagonal((vw, vh)))?;
                ellipse(x("cx"), y("cy"), r, r)
            }
            "ellipse" => {
                let (rx, ry) = (len("rx", vw), len("ry", vh));
                let (rx, ry) = (rx.or(ry)?, ry.or(rx)?);
                ellipse(x("cx"), y("cy"), rx, ry)
            }
            "rect" => {
                let (x0, y0, w, h) = (x("x"), y("y"), len("width", vw)?, len("height", vh)?);
                if w <= 0.0 || h <= 0.0 {
                    return None;
                }
                let (rx, ry) = (len("rx", vw).filter(|v| *v > 0.0), len("ry", vh).filter(|v| *v > 0.0));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0).min(w / 2.0), ry.or(rx).unwrap_or(0.0).min(h / 2.0));
                if rx <= 0.0 || ry <= 0.0 {
                    return Some(format!("M{x0} {y0} H{} V{} H{x0}Z", x0 + w, y0 + h));
                }
                let (x1, y1) = (x0 + w, y0 + h);
                Some(format!(
                    "M{} {y0} H{} A{rx} {ry} 0 0 1 {x1} {} V{} A{rx} {ry} 0 0 1 {} {y1} H{} A{rx} {ry} 0 0 1 {x0} {} V{} A{rx} {ry} 0 0 1 {} {y0}Z",
                    x0 + rx,
                    x1 - rx,
                    y0 + ry,
                    y1 - ry,
                    x1 - rx,
                    x0 + rx,
                    y1 - ry,
                    y0 + ry,
                    x0 + rx
                ))
            }
            "line" => Some(format!("M{} {} L{} {}", x("x1"), y("y1"), x("x2"), y("y2"))),
            tag @ ("polyline" | "polygon") => {
                let pts = points();
                let mut d = String::new();
                for (i, [x, y]) in pts.as_chunks::<2>().0.iter().enumerate() {
                    let _ = write!(d, "{}{x} {y} ", if i == 0 { 'M' } else { 'L' });
                }
                if d.is_empty() {
                    return None;
                }
                if tag == "polygon" {
                    d.push('Z');
                }
                Some(d)
            }
            _ => None,
        }
    }

    /// Read one Inkscape `<flowRoot>` (SVG 1.2 flowed text, which browsers don't draw but
    /// Inkscape writes) as area type: its frame the first `<rect>` of its `<flowRegion>`, a
    /// paragraph per `<flowPara>`, styled as `<text>` is. Other regions are left out with a warning.
    fn build_flow(&self, t: XNode, label: &str, warnings: &mut Vec<String>) -> Option<(PendingText, Vec<String>)> {
        let (vw, vh) = self.viewport(t);
        let region = t.children().find(|c| c.is_element() && c.tag_name().name() == "flowRegion");
        let rect = region.and_then(|r| r.children().find(|c| c.is_element() && c.tag_name().name() == "rect"));
        let size = |n: XNode, a: &str, pct: f64| n.attribute(a).and_then(|v| self.length(v, self.font_size(n), pct));
        let frame = rect.and_then(|r| {
            let (w, h) = (size(r, "width", vw)?, size(r, "height", vh)?);
            (w > 0.0 && h > 0.0).then(|| (r, Rect::new(0.0, 0.0, w, h)))
        });
        let Some((r, frame)) = frame else {
            warnings.push(format!("{label}: flowed text (flowRoot) without a rectangle region was left out"));
            return None;
        };
        let origin = Affine::translate((size(r, "x", vw).unwrap_or(0.0), size(r, "y", vh).unwrap_or(0.0)));
        let paras: Vec<XNode> = t.descendants().filter(|n| n.is_element() && n.tag_name().name() == "flowPara").collect();
        // Every run takes the first paragraph's style, with the language of its own characters. That
        // paragraph's characters can be all capitals where the others' aren't.
        let style = CharStyle { all_caps: false, ..self.elem(paras.first().copied().unwrap_or(t)).style.clone() };
        let mut runs = vec![TextRun::new("", style)];
        let mut blank = true;
        for (i, p) in paras.iter().enumerate() {
            if i > 0
                && let Some(r) = runs.last_mut()
            {
                r.text.push('\n');
            }
            // White space collapses to one space between words, across the paragraph's spans. The
            // space has the language of its first character, as in [`Self::collect`].
            let mut started = false;
            let mut space: Option<Option<String>> = None;
            for c in p.descendants().filter(XNode::is_text) {
                let language = self.language(c.parent_element().unwrap_or(*p));
                for ch in c.text().unwrap_or("").chars() {
                    if ch.is_whitespace() {
                        if started && space.is_none() {
                            space = Some(language.clone());
                        }
                        continue;
                    }
                    if std::mem::take(&mut blank)
                        && let Some(first) = runs.last_mut()
                    {
                        first.style.language.clone_from(&language);
                    }
                    if let Some(of_space) = space.take() {
                        push_in_language(&mut runs, ' ', of_space.as_deref());
                    }
                    started = true;
                    push_in_language(&mut runs, ch, language.as_deref());
                }
            }
        }
        if blank {
            return None;
        }
        let mut obj = with_runs(runs);
        obj.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(frame) };
        obj.xf = parse_transform(r.attribute("transform")) * origin;
        let servers = vec![(None, None); obj.runs.len()];
        let b = obj.xf.transform_rect_bbox(frame);
        // A size, place or transform past what numbers hold (`width="1e999"`) has no frame to set type in.
        if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) {
            warnings.push(format!("{label}: flowed text (flowRoot) with a region too large to place was left out"));
            return None;
        }
        let marker = Rect::new(b.x0, b.y0, b.x1.max(b.x0 + 1.0), b.y1.max(b.y0 + 1.0));
        let name = t.attribute("id").unwrap_or("").to_string();
        Some((PendingText { name, obj, servers, rest: vec![], paints: 0, non_scaling: false, under: None, marker, force_visible: false }, Vec::new()))
    }

    /// Read one `<text>`: the pending text and its `url(#…)` paints.
    fn build(&self, xml: &roxmltree::Document, t: XNode, label: &str, warnings: &mut Vec<String>) -> Option<(PendingText, Vec<String>)> {
        let preserve = self.lineage(t).find_map(|a| self.keeps_spaces(a)).unwrap_or(false);
        let mut cs = Chars { chars: vec![], spans: vec![], collapses: true, path: None };
        self.collect(t, preserve, &mut cs);
        if cs.collapses {
            cs.chars.pop();
        }
        let n = cs.chars.len();
        if n == 0 {
            return None;
        }

        // Positioning lists, applied in tree order so descendants override their ancestors.
        let (vw, vh) = self.viewport(t);
        let (mut x, mut y, mut dx, mut dy, mut rot) = (vec![None; n], vec![None; n], vec![0.0; n], vec![0.0; n], vec![None; n]);
        for (el, r) in &cs.spans {
            let r = r.start.min(n)..r.end.min(n);
            let em = self.font_size(*el);
            let apply = |name: &str, pct: f64, put: &mut dyn FnMut(usize, f64)| {
                if let Some(v) = el.attribute(name) {
                    for (i, l) in r.clone().zip(list(v).filter_map(|t| self.length(t, em, pct))) {
                        put(i, l);
                    }
                }
            };
            apply("x", vw, &mut |i, v| x[i] = Some(v));
            apply("y", vh, &mut |i, v| y[i] = Some(v));
            apply("dx", vw, &mut |i, v| dx[i] = v);
            apply("dy", vh, &mut |i, v| dy[i] = v);
            // A shorter rotate list repeats its last value.
            let angles: Vec<f64> =
                el.attribute("rotate").map(|v| list(v).filter_map(|t| t.parse().ok()).filter(|a: &f64| a.is_finite()).collect()).unwrap_or_default();
            if let Some(&last) = angles.last() {
                for (k, i) in r.enumerate() {
                    rot[i] = Some(*angles.get(k).unwrap_or(&last));
                }
            }
        }

        let mut paints: Vec<String> = vec![];
        let mut paint_index = |url: &Option<String>| {
            url.as_ref().map(|u| {
                paints.iter().position(|p| p == u).unwrap_or_else(|| {
                    paints.push(u.clone());
                    paints.len() - 1
                })
            })
        };
        let mut cells: Vec<Cell> = cs
            .chars
            .iter()
            .zip(&rot)
            .map(|((ch, el), r)| {
                let e = self.elem(*el);
                let mut style = e.style.clone();
                if let Some(r) = r {
                    style.rotation = -r;
                }
                Cell {
                    ch: *ch,
                    style,
                    fill: paint_index(&e.fill),
                    stroke: paint_index(&e.stroke),
                    kern: if *ch == ' ' { e.word_spacing } else { 0.0 },
                    stroke_first: e.stroke_first,
                }
            })
            .collect();
        // What the Character Direction leaves out of the file's `unicode-bidi`, once for the text.
        let mut bidi_notes: Vec<&str> = vec![];
        for (el, _) in cs.spans.iter().filter(|(_, r)| !r.is_empty() && r.start < n) {
            for note in &self.elem(*el).bidi_notes {
                if !bidi_notes.contains(note) {
                    bidi_notes.push(note);
                }
            }
        }
        warnings.extend(bidi_notes.into_iter().map(|note| format!("{label}: {note}")));
        let under = stroke_under(&mut cells, label, warnings);
        // How far each character's alphabetic baseline is below its place.
        let mut drops: Vec<Option<f64>> = cs.chars.iter().map(|(_, el)| self.elem(*el).drop).collect();
        // White space that asks for no baseline, as between two `<tspan>`s that do, goes with the
        // character before it.
        for i in 1..n {
            if drops[i].is_none() && cs.chars[i].0.is_whitespace() {
                drops[i] = drops[i - 1];
            }
        }
        let drop: Vec<f64> = drops.iter().map(|d| d.unwrap_or(0.0)).collect();

        let path = cs.path.and_then(|tp| match self.text_path(xml, tp) {
            Some(p) => Some((tp, p)),
            None => {
                warnings.push(format!("{label}: textPath has no usable path; imported as point type"));
                None
            }
        });
        let vertical = self.prop(t, "writing-mode").is_some_and(|m| m.starts_with("tb") || m.starts_with("vertical"));
        // With `unicode-bidi: plaintext`, the text runs in the direction of its first strong
        // character, and each paragraph in that of its own ([`pin_first_strong`]).
        let plaintext = self.unicode_bidi(t) == "plaintext";
        let rtl = if plaintext { self.first_strong_rtl(t) == Some(true) } else { self.is_rtl(t) };
        let pin = |obj: &mut TextObject| {
            pin_direction(obj, rtl);
            if plaintext {
                pin_first_strong(obj);
            }
        };
        // Where the chunk starting at character `i` sits on its anchor: 0 its left (or top) edge,
        // 0.5 its middle, 1 its right (or bottom) edge; on a path, its edge toward the path's
        // start, its middle or its edge toward the path's end. In horizontal type `start` and
        // `end` follow the `direction` of the element holding that character: right-to-left text
        // starts at its right edge, and on a path at the edge toward the path's end (type on a
        // path lays its glyphs out in visual order from its start).
        let anchor_of = |i: usize| {
            let Some(&(_, el)) = cs.chars.get(i) else { return 0.0 };
            let a = match self.prop(el, "text-anchor").as_deref() {
                Some("middle") => 0.5,
                Some("end") => 1.0,
                _ => 0.0,
            };
            // With `unicode-bidi: plaintext` on the `<text>`, a chunk runs in the direction of its
            // first strong character, left to right without one ([`pin_first_strong`]).
            let chunk_rtl = || {
                let end = (i + 1..n).find(|&j| x[j].is_some() || y[j].is_some()).unwrap_or(n);
                let chunk: String = cs.chars[i..end].iter().map(|c| c.0).collect();
                text_first_strong_rtl(&chunk) == Some(true)
            };
            let rtl = if plaintext { chunk_rtl() } else { self.is_rtl(el) };
            if !vertical && rtl { 1.0 - a } else { a }
        };
        let anchor = anchor_of(0);
        self.fit_lengths(&cs.spans, &mut cells, vertical, label, warnings);
        let mut obj = TextObject::point(Point::ZERO, "", CharStyle::default());
        let mut breaks: Vec<Break> = vec![];
        let mut para_styles: Vec<ParaStyle> = vec![];
        let mut placed = false;
        let mut rest = vec![];
        if let Some((tp, followed)) = path {
            let bp = &followed.path;
            // Along the path: dx is extra advance, dy shifts off the path.
            let mut off = 0.0;
            for i in 0..n {
                off -= dy[i];
                cells[i].style.baseline_shift += off - drop[i];
                if i > 0 {
                    cells[i - 1].kern += dx[i];
                }
            }
            let len: f64 = bp.segments().map(|s| s.arclen(1e-4)).sum();
            let em = self.font_size(tp);
            // `startOffset` as a share of the path's length. A percentage is of the path's computed
            // length. Any other length is in the units of the referenced element's `pathLength`
            // when it has one, and a `pathLength` of 0 puts any offset other than 0 infinitely far
            // along (SVG 2 › Paths › The pathLength attribute). An offset infinitely far along
            // starts as far past the path's end, or before its start, as type may go.
            let share = tp
                .attribute("startOffset")
                .and_then(|v| {
                    let o = self.length(v, em, len)?;
                    let share = match followed.author_length {
                        Some(p) if !v.trim().ends_with('%') => {
                            if o == 0.0 {
                                0.0
                            } else {
                                o / p
                            }
                        }
                        _ => o / len,
                    };
                    Some(if share.is_infinite() { vectorcraft_doc::PATH_LEAD_MAX.copysign(share) } else { share })
                })
                .unwrap_or(0.0);
            let width = if anchor > 0.0 { advance(&point_text(&cells)) } else { 0.0 };
            // On a path of one closed subpath, text that starts before the path's start or past its
            // end wraps around the path. On an open path text may start before the path's start,
            // and its characters before the start are not drawn; text that starts past the end
            // starts at the end. Other paths start it at the path's start or end.
            let path = PathData::from_bezpath(bp);
            let wraps = path.subpaths.len() == 1 && path.is_closed();
            let open = !path.is_closed();
            let wrap = |s: f64| {
                // `rem_euclid` can round a tiny negative value up to 1.
                let s = s.rem_euclid(1.0);
                if s < 1.0 { s } else { 0.0 }
            };
            let start = Some(share + (dx[0] - anchor * width) / len).filter(|s| s.is_finite()).map_or(0.0, |s| {
                if wraps {
                    wrap(s)
                } else if open {
                    s.clamp(-vectorcraft_doc::PATH_LEAD_MAX, 1.0)
                } else {
                    s.clamp(0.0, 1.0)
                }
            });
            // A centred or right-aligned line on an open path that runs past the path's end only by
            // the tracking after its last character, as VectorCraft writes tracked type it aligns
            // without that tracking, reads back aligned as it was: the layout leaves that tracking
            // out again, so the line starts where the reader starts it (`s0`) and keeps its last
            // character. Right aligned, its span ends where the line does less that tracking;
            // centred, its span starts as far before the line as it ends past it. Left-to-right
            // horizontal type only, whose last character is drawn last.
            let left_to_right = !vertical && !rtl && cells.iter().all(|c| text_first_strong_rtl(&c.ch.to_string()) != Some(true));
            let s0 = start * len;
            let trailing = || measure(&point_text(&cells)).lines.last().map_or(0.0, |l| l.trailing);
            let aligned = if anchor > 0.0 && open && left_to_right && len > 0.0 && s0 + width > len + 1e-6 {
                let t = trailing();
                let end = s0 + width - t;
                // The end is met within the offset's precision, which the span takes up so that the
                // line fits it as the layout judges (with that tracking) and doesn't start before
                // the path for rounding alone. A centred line fits its span (it ends past the path by
                // at most half that tracking); a right-aligned one's span starts before the path
                // where the line would not fit it otherwise (nothing is drawn there).
                let tolerance = len * 1e-5 + 1e-4;
                (t > 0.0 && end <= len + tolerance && (anchor >= 1.0 || s0 + width - len <= t / 2.0 + tolerance)).then(|| {
                    if anchor < 1.0 {
                        let from = 2.0 * s0 + width - t - len;
                        let from = if from.abs() <= tolerance { 0.0 } else { from };
                        (Justify::Center, from.min(len - width) / len, None)
                    } else {
                        let end = end.min(len);
                        let end = if end < width && width - end <= tolerance && width <= len { width } else { end };
                        (Justify::Right, ((end - width) / len).min(0.0), Some(end / len))
                    }
                })
            } else {
                None
            };
            obj.kind = match aligned {
                Some((justify, from, end)) => {
                    obj.para.justify = justify;
                    TextKind::OnPath { path, start: from.max(-vectorcraft_doc::PATH_LEAD_MAX), end }
                }
                None => TextKind::OnPath { path, start, end: None },
            };
            // Glyphs whose middle lies before the path's start are not drawn, and the spacing that
            // keeps turned glyphs in place moves that middle.
            let before = matches!(obj.kind, TextKind::OnPath { start, .. } if start < 0.0);
            let straight = matches!(bp.elements(), [kurbo::PathEl::MoveTo(_), kurbo::PathEl::LineTo(_)]);
            if !vertical && (before || !straight) && cells.iter().any(|c| c.style.rotation != 0.0) {
                warnings.push(format!("{label}: rotated text on this textPath may shift from its original positions"));
            }
            obj.xf = Affine::IDENTITY;
        } else if vertical {
            // Type on a vertical path: dy is extra advance, dx shifts across the column.
            let mut off = 0.0;
            for i in 0..n {
                off += dx[i];
                cells[i].style.baseline_shift += off;
                if i > 0 {
                    cells[i - 1].kern += dy[i];
                }
            }
            let lay = measure(&point_text(&cells));
            let width: f64 = lay.glyphs.iter().map(|g| g.advance).sum();
            // Glyphs turn 90° clockwise; centre the em box on the column (SVG's central baseline).
            let centre = lay.lines.first().map_or(0.0, |l| (l.ascent - l.descent) / 2.0);
            // Unless another baseline is asked for: its characters then sit across from the first's.
            let first = drops[0].unwrap_or(centre);
            for (c, d) in cells.iter_mut().zip(&drops) {
                c.style.baseline_shift += first - d.unwrap_or(centre);
            }
            let (x0, y0) = (finite(x[0].unwrap_or(0.0) - first), finite(y[0].unwrap_or(0.0) + dy[0] - anchor * width));
            let mut bp = BezPath::new();
            bp.move_to((x0, y0));
            bp.line_to((x0, y0 + width + 1.0));
            obj.kind = TextKind::OnPath { path: PathData::from_bezpath(&bp), start: 0.0, end: None };
            obj.xf = Affine::IDENTITY;
        } else {
            let whole = cells.clone();
            let mut ys = vec![];
            let (b, p, unplaced) = place(&mut cells, &x, &y, &dx, &dy, &drop, &anchor_of, &pin, &mut obj, &mut ys);
            placed = places_characters(&x, &b);
            (breaks, para_styles) = (b, p);
            if !unplaced.is_empty() {
                // One object cannot put every absolutely placed character on its x: the text becomes
                // several, the first of them `obj`.
                let mut pieces = split(&whole, &x, &y, &dx, &dy, &drop, &ys, &anchor_of, &pin, unplaced).into_iter();
                if let Some(first) = pieces.next() {
                    (obj, cells, breaks, para_styles, placed) = (first.obj, first.cells, first.breaks, first.paras, first.placed);
                }
                rest = pieces
                    .map(|mut p| {
                        let servers = finish(&mut p.obj, &mut p.cells, &p.breaks, p.paras, &pin, p.placed);
                        (p.obj, servers)
                    })
                    .collect();
                warnings.push(format!(
                    "{label}: imported as {} point type objects in a group, since one object cannot put every character on its own x",
                    rest.len() + 1
                ));
            }
        }
        let servers = finish(&mut obj, &mut cells, &breaks, para_styles, &pin, placed);
        // The placeholder covers the text (laid out when a paint server needs its bounding box).
        let bounds = |o: &TextObject| {
            if paints.is_empty() { o.bounds() } else { Some(o.xf.transform_rect_bbox(vectorcraft_text::layout(FontDb::global(), o).bounds)) }
        };
        let b = rest.iter().filter_map(|(o, _)| bounds(o)).fold(bounds(&obj), |all, b| Some(all.map_or(b, |a| a.union(b)))).unwrap_or_default();
        let marker = Rect::new(b.x0, b.y0, b.x1.max(b.x0 + 1.0), b.y1.max(b.y0 + 1.0));
        let name = t.attribute("id").unwrap_or("").to_string();
        let non_scaling = vector_effect::is_non_scaling(&self.css, t);
        Some((PendingText { name, obj, servers, rest, paints: paints.len(), non_scaling, under, marker, force_visible: false }, paints))
    }
}

/// `paint-order` with the stroke first: the characters' stroke moves under all of them, as the
/// object's own stroke (returned with its `url(#…)` paint index), and their own strokes go. Only
/// when every character has that same stroke under a fill; otherwise a warning.
fn stroke_under(cells: &mut [Cell], label: &str, warnings: &mut Vec<String>) -> Option<(StrokeLayer, Option<usize>)> {
    let stroked = |c: &Cell| (c.stroke.is_some() || !c.style.stroke.is_none()) && c.style.stroke_width > 0.0;
    let filled = |c: &Cell| c.fill.is_some() || !c.style.fill.is_none();
    // Spaces paint nothing.
    let mut ink = cells.iter().filter(|c| !c.ch.is_whitespace());
    if !ink.clone().any(|c| c.stroke_first && stroked(c) && filled(c)) {
        return None;
    }
    let key = |c: &Cell| (c.stroke_first && stroked(c)).then(|| (c.style.stroke_layer(), c.stroke));
    let first = ink.next().and_then(key);
    if first.is_none() || !ink.all(|c| key(c) == first) {
        warnings.push(format!("paint-order on {label} ignored: its characters' strokes differ"));
        return None;
    }
    let none = CharStyle::default().stroke_layer();
    for c in cells.iter_mut() {
        c.style.set_stroke_layer(&none);
        c.stroke = None;
    }
    first
}

/// The type sizes the Character panel takes, in points.
const SIZES: RangeInclusive<f64> = 0.1..=1296.0;

/// How much of `xf` (text space → document) [`fold_scale`] makes the type's size: the scale
/// across the baseline for point type (a stretch along it, a skew, a rotation and a reflection
/// stay in the transform), the mean scale for type on a path, whose baseline turns. Not past the
/// Character panel's sizes (the rest stays in the transform); 1 when `xf` collapses the text.
pub(super) fn size_scale(t: &TextObject, xf: Affine) -> f64 {
    let [a, b, ..] = xf.as_coeffs();
    let det = xf.determinant().abs();
    let k = match t.kind {
        TextKind::OnPath { .. } => det.sqrt(),
        _ => det / a.hypot(b),
    };
    // To 6 significant digits: usvg's transforms are single precision, and `rotate(30) scale(2)`
    // makes 7 pt type 14 pt, not 13.9999998 pt (the type draws the same either way).
    let p = 10f64.powi((5.0 - k.log10().floor()) as i32);
    let k = (k * p).round() / p;
    if !(k.is_finite() && k > 0.0) {
        return 1.0;
    }
    let (lo, hi) = t.runs.iter().map(|r| r.style.size).fold((f64::INFINITY, 0.0f64), |(lo, hi), s| (lo.min(s), hi.max(s)));
    // Sizes already outside the range don't move further out.
    if k > 1.0 { k.min((SIZES.end() / hi).max(1.0)) } else { k.max((SIZES.start() / lo).min(1.0)) }
}

/// Make text space `k` times larger and the transform `1 / k` times smaller, so the type draws
/// the same at `k` times its size (and leading, baseline shift, indents, character strokes and
/// path): the size the Character panel shows is the size it draws at. The character strokes'
/// numbers, now at their last scale, are kept within the ranges a document takes.
pub(super) fn fold_scale(t: &mut TextObject, k: f64) {
    // The indents that put lines on their own anchors ([`place`], [`keep_reader_anchors`]).
    for p in std::iter::once(&mut t.para).chain(&mut t.paras) {
        p.left_indent *= k;
        p.right_indent *= k;
    }
    for r in &mut t.runs {
        let st = &mut r.style;
        st.size *= k;
        st.leading = st.leading.map(|l| l * k);
        st.baseline_shift *= k;
    }
    t.scale_char_strokes(k);
    t.runs.iter_mut().for_each(|r| r.style.keep_stroke_in_range());
    let up = Affine::scale(k);
    match &mut t.kind {
        TextKind::OnPath { path, .. } | TextKind::Area { frame: path } => path.transform(up),
        TextKind::Point => {}
    }
    t.cached_bounds = t.cached_bounds.map(|b| up.transform_rect_bbox(b));
    t.xf *= Affine::scale(1.0 / k);
}

/// `v`, or 0 when far-off positions added up past f64's range.
fn finite(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// The alignment of an SVG text chunk anchored at `anchor` (0 left edge, 0.5 middle, 1 right edge).
fn justify_of(anchor: f64) -> Justify {
    match anchor {
        a if a >= 1.0 => Justify::Right,
        a if a > 0.0 => Justify::Center,
        _ => Justify::Left,
    }
}

/// How far a line's leading may differ from its spacing and still count as it: 0.01 absolute, but
/// never more than a thousandth of the spacing itself (tiny type has tiny gaps).
fn leading_tolerance(spacing: f64) -> f64 {
    0.01_f64.min(spacing.abs() * 1e-3)
}

/// Point type `obj` of `cells` placed by the positioning lists ([`lines`]): sets its justification
/// and transform, and returns its line breaks, its paragraph styles and the absolutely placed
/// characters kerning cannot put on their x. `drop` is how far each character's baseline is below its
/// y ([`Ctx::drop`]). `ys` takes each character's line baseline and y, without it.
#[allow(clippy::too_many_arguments)]
fn place(
    cells: &mut [Cell],
    x: &[Option<f64>],
    y: &[Option<f64>],
    dx: &[f64],
    dy: &[f64],
    drop: &[f64],
    anchor_of: &dyn Fn(usize) -> f64,
    pin: &dyn Fn(&mut TextObject),
    obj: &mut TextObject,
    ys: &mut Vec<(f64, f64)>,
) -> (Vec<Break>, Vec<ParaStyle>, Vec<usize>) {
    let mut breaks = vec![];
    let mut para_styles = vec![];
    let origin = Point::new(x[0].unwrap_or(0.0) + dx[0], line_y(&cells[0], y[0], y[0].unwrap_or(0.0) + dy[0], dy_moves_lines(x, y, dy)));
    let (justify, left, starts, unplaced) = lines(cells, x, y, dx, dy, drop, anchor_of, pin, origin.x, &mut breaks, ys);
    obj.para.justify = justify;
    obj.xf = Affine::translate((finite(left), finite(origin.y + drop[0])));
    // Lines anchored differently or at different x (paragraphs aligned or indented
    // differently): each line's paragraph takes its alignment, and indents that put it
    // where it was.
    if starts.iter().any(|&(_, a, ax)| a != starts[0].1 || ax != starts[0].2) {
        for (k, &(_, a, ax)) in starts.iter().enumerate() {
            let d = finite(ax - left);
            let mut pa = ParaStyle { justify: justify_of(a), ..ParaStyle::default() };
            match pa.justify {
                Justify::Center if d >= 0.0 => pa.left_indent = 2.0 * d,
                Justify::Center => pa.right_indent = -2.0 * d,
                Justify::Right => pa.right_indent = -d,
                _ => pa.left_indent = d,
            }
            let count = if k == 0 { 1 } else { breaks.get(k - 1).map_or(1, |b| b.count) };
            para_styles.extend(std::iter::repeat_n(pa, count));
        }
    }
    (breaks, para_styles, unplaced)
}

/// Does `dy` move the lines of the text? It does when a character with an x of its own has a `dy`
/// and no y, or goes back to the first character's position.
fn dy_moves_lines(x: &[Option<f64>], y: &[Option<f64>], dy: &[f64]) -> bool {
    (1..x.len()).any(|i| x[i].is_some() && dy[i] != 0.0 && (y[i].is_none() || (x[i] == x[0] && y[i] == y[0])))
}

/// The baseline that a character drawn at `pen` gives its line. A turned character's own `y` is
/// that baseline, and its `dy` (its turn and baseline shift) moves only the character, unless
/// `by_dy` ([`dy_moves_lines`]).
fn line_y(cell: &Cell, y: Option<f64>, pen: f64, by_dy: bool) -> f64 {
    y.filter(|_| cell.style.rotation != 0.0 && !by_dy && pen.is_finite()).unwrap_or(pen)
}

/// Gives `obj` the runs of `cells` with `breaks`, its paragraph styles and its paragraph
/// directions; returns the paint indices of its runs. `placed`: its characters are placed on their
/// own ([`places_characters`]), so [`lines`] put each line where a reader draws it.
fn finish(
    obj: &mut TextObject,
    cells: &mut [Cell],
    breaks: &[Break],
    para_styles: Vec<ParaStyle>,
    pin: &dyn Fn(&mut TextObject),
    placed: bool,
) -> Vec<Key> {
    let ((runs, mut servers), bytes) = assemble(cells, breaks);
    obj.runs = runs;
    if !para_styles.is_empty() {
        obj.set_paragraph_styles(para_styles);
    }
    pin(obj);
    if !placed {
        keep_reader_anchors(obj);
    }
    if !obj.vertical && cells.iter().any(|c| c.style.rotation != 0.0) {
        restore_turns(obj, cells, breaks, &bytes);
        (obj.runs, servers) = assemble(cells, breaks).0;
    }
    servers
}

/// Match the reader's drawn cluster origins.
fn restore_turns(obj: &mut TextObject, cells: &mut [Cell], breaks: &[Break], bytes: &[usize]) {
    let on_path = matches!(obj.kind, TextKind::OnPath { .. });
    let mut point = TextObject { kind: TextKind::Point, ..obj.clone() };
    if on_path {
        point.edit_paras(None, |p| p.justify = Justify::Left);
    }
    let reference = measure(&point);
    let targets: HashMap<usize, Point> = reference.glyphs.iter().filter(|g| g.len > 0).rev().map(|g| (g.byte, g.xf * Point::ZERO)).collect();
    let cell_at: HashMap<usize, usize> = bytes.iter().copied().enumerate().map(|(i, b)| (b, i)).collect();
    let plain = point.plain_text();
    let mut styles = point.paragraph_styles();
    for pass in 0..4 {
        if pass > 0 {
            point.runs = assemble(cells, breaks).0.0;
        }
        let turned = vectorcraft_text::layout(FontDb::global(), &point);
        let mut worst = 0.0f64;
        let (mut para, mut counted) = (0, 0);
        for (now, want) in turned.lines.iter().zip(&reference.lines) {
            para += plain.get(counted..now.start).unwrap_or_default().matches('\n').count();
            counted = now.start;
            let style = styles.get_mut(para);
            let glyphs = &turned.glyphs[now.glyph_start..now.glyph_end];
            let total = |gs: &[PositionedGlyph]| gs.iter().map(|g| g.advance).sum::<f64>();
            let width = total(&reference.glyphs[want.glyph_start..want.glyph_end]) - total(glyphs);
            let anchor = style.as_deref().map_or(0.0, |p| match p.justify {
                Justify::Center => 0.5,
                Justify::Right => 1.0,
                _ => 0.0,
            });
            let mut previous: Option<(&PositionedGlyph, Range<usize>, f64)> = None;
            let mut indent = 0.0;
            for cluster in glyphs.chunk_by(|a, b| a.byte == b.byte && (a.len == 0) == (b.len == 0)) {
                let Some(g) = cluster.first() else { continue };
                let (Some(&i), Some(&target)) = (cell_at.get(&g.byte), targets.get(&g.byte)) else { continue };
                // A soft hyphen takes no spacing, so the character before it takes the correction.
                if g.len == 0 || plain.get(g.byte..).is_some_and(|rest| rest.starts_with(['\u{ad}', '\u{2028}'])) {
                    continue;
                }
                let source = i..bytes.partition_point(|&b| b < g.byte + g.len);
                let miss = target - g.xf * Point::ZERO;
                let dx = finite(miss.x);
                let dy = finite(miss.y);
                worst = worst.max(dx.hypot(dy));
                if dy.abs() > 1e-9 {
                    for cell in &mut cells[source.clone()] {
                        cell.style.baseline_shift = finite(cell.style.baseline_shift - dy);
                    }
                }
                if let Some((p, prior, last_dx)) = previous.as_ref() {
                    let gap = dx - *last_dx;
                    if !p.rtl {
                        add_turn_kern(&mut cells[prior.clone()], gap);
                    } else if g.rtl {
                        add_turn_kern(&mut cells[source.clone()], gap);
                    } else if vectorcraft_text::edit::starts_line(&plain, p.byte) {
                        add_turn_before(&mut cells[prior.clone()], gap);
                    } else if vectorcraft_text::edit::starts_line(&plain, g.byte) {
                        add_turn_before(&mut cells[source.clone()], gap);
                    } else {
                        // Tracking moves the gap at the right edge of the right-to-left glyph.
                        add_turn_tracking(&mut cells[prior.clone()], gap);
                    }
                } else {
                    let start = dx + anchor * width;
                    if g.rtl {
                        add_turn_kern(&mut cells[source.clone()], start);
                    } else if vectorcraft_text::edit::starts_line(&plain, g.byte) {
                        add_turn_before(&mut cells[source.clone()], start);
                    } else if !on_path {
                        indent = finite(start);
                    }
                }
                previous = Some((g, source, dx));
            }
            if let Some((g, source, dx)) = previous {
                let end = (1.0 - anchor) * width - dx + indent;
                if !g.rtl {
                    add_turn_kern(&mut cells[source], end);
                } else if vectorcraft_text::edit::starts_line(&plain, g.byte) {
                    add_turn_before(&mut cells[source], end);
                } else {
                    add_turn_tracking(&mut cells[source], end);
                }
            }
            if let Some(p) = style {
                p.left_indent = finite(p.left_indent + indent);
                p.right_indent = finite(p.right_indent - indent);
            }
            worst = worst.max(finite(width).abs());
        }
        if !on_path {
            point.set_paragraph_styles(styles.clone());
        }
        if worst < 0.01 {
            break;
        }
    }
    if !on_path {
        obj.set_paragraph_styles(styles);
    }
}

// Apply the same correction to every cell so the cluster can still shape as one.
fn add_turn_kern(cells: &mut [Cell], gap: f64) {
    if gap.is_finite() && gap.abs() > 1e-9 {
        for cell in cells {
            cell.style.kerning.get_or_insert(0.0);
            cell.kern = finite(cell.kern + gap / spacing_scale(&cell.style, false));
        }
    }
}

fn add_turn_before(cells: &mut [Cell], gap: f64) {
    for cell in cells {
        let em = cell.style.size * spacing_scale(&cell.style, false);
        cell.style.kerning_before = finite(cell.style.kerning_before + gap / em * 1000.0);
    }
}

fn add_turn_tracking(cells: &mut [Cell], gap: f64) {
    for cell in cells {
        let st = &mut cell.style;
        st.tracking = finite(st.tracking + gap / (st.size * spacing_scale(st, false)) * 1000.0);
    }
}

/// One point type object of a text [`split`] into several, before [`finish`].
struct Piece {
    obj: TextObject,
    cells: Vec<Cell>,
    breaks: Vec<Break>,
    paras: Vec<ParaStyle>,
    /// [`places_characters`] of the piece.
    placed: bool,
}

/// How many times [`split`] cuts a piece before the characters kerning cannot place; a piece that
/// still has such characters is then cut before each of its chunks.
const MAX_SPLITS: usize = 3;

/// Point type objects, in text order, that together put every absolutely placed character of
/// `cells` (before [`place`] kerned them) on its x. SVG anchors each chunk on its own and reorders
/// right-to-left characters only within a chunk (SVG 2 › Text, https://www.w3.org/TR/SVG2/text.html),
/// while one object reorders the whole
/// line: a left-to-right character drawn right before a right-to-left one has no kerning between
/// them. The text is cut before each character `unplaced` lists, and each piece placed again. `ys`
/// holds each character's line baseline and y, so that a piece keeps its characters' baselines.
#[allow(clippy::too_many_arguments)]
fn split(
    cells: &[Cell],
    x: &[Option<f64>],
    y: &[Option<f64>],
    dx: &[f64],
    dy: &[f64],
    drop: &[f64],
    ys: &[(f64, f64)],
    anchor_of: &dyn Fn(usize) -> f64,
    pin: &dyn Fn(&mut TextObject),
    unplaced: Vec<usize>,
) -> Vec<Piece> {
    let piece = |r: Range<usize>| {
        let s = r.start;
        let mut cells = cells[r.clone()].to_vec();
        let (base, cur) = ys.get(s).copied().unwrap_or((0.0, 0.0));
        // The piece starts on its line's baseline, and its first character keeps its own y.
        cells[0].style.baseline_shift += base - cur;
        let py: Vec<Option<f64>> = r
            .clone()
            .map(|i| match i - s {
                0 => Some(base),
                1 => y[i].or(Some(cur)),
                _ => y[i],
            })
            .collect();
        let mut pdy = dy[r.clone()].to_vec();
        pdy[0] = 0.0;
        let mut obj = TextObject::point(Point::ZERO, "", CharStyle::default());
        let px = &x[r.clone()];
        let (breaks, paras, unplaced) = place(&mut cells, px, &py, &dx[r.clone()], &pdy, &drop[r], &|j| anchor_of(s + j), pin, &mut obj, &mut vec![]);
        let placed = places_characters(px, &breaks);
        (Piece { obj, cells, breaks, paras, placed }, unplaced.into_iter().map(|j| s + j).collect::<Vec<_>>())
    };
    let mut done = vec![];
    let mut todo = vec![(0..cells.len(), unplaced, 0)];
    while let Some((range, failed, round)) = todo.pop() {
        // Past the last round every chunk of the piece is a piece of its own, and so has no
        // characters to place.
        let mut cuts: Vec<usize> = if round < MAX_SPLITS { failed } else { (range.start + 1..range.end).filter(|&i| x[i].is_some()).collect() };
        cuts.sort_unstable();
        cuts.dedup();
        let mut from = range.start;
        for to in cuts.into_iter().chain([range.end]) {
            if to <= from || to > range.end {
                continue;
            }
            match piece(from..to) {
                (p, failed) if failed.is_empty() => done.push((from, p)),
                (_, failed) => todo.push((from..to, failed, round + 1)),
            }
            from = to;
        }
    }
    done.sort_by_key(|p| p.0);
    done.into_iter().map(|p| p.1).collect()
}

/// A line's first character, alignment (as for [`justify_of`]) and anchor x.
type LineStart = (usize, f64, f64);

/// Point type: line breaks, baseline shifts and kerning from the positioning lists. Returns the
/// justification, the x of the first line's left (or anchor) edge and each line's first
/// character, alignment (as for [`justify_of`]) and anchor x. `anchor_of` gives where the chunk
/// starting at a character sits on its anchor, and `pin` sets the paragraph directions of the
/// text ([`pin_direction`]). When characters are placed on their own, every line is left-aligned
/// and its anchor x is its left edge. Also returns the absolutely placed characters kerning cannot
/// put on their x. `drop` is how far each character's baseline is below its y ([`Ctx::drop`]). `ys`
/// takes each character's line baseline and y, without it.
#[allow(clippy::too_many_arguments)]
fn lines(
    cells: &mut [Cell],
    x: &[Option<f64>],
    y: &[Option<f64>],
    dx: &[f64],
    dy: &[f64],
    drop: &[f64],
    anchor_of: &dyn Fn(usize) -> f64,
    pin: &dyn Fn(&mut TextObject),
    x0: f64,
    breaks: &mut Vec<Break>,
    ys: &mut Vec<(f64, f64)>,
) -> (Justify, f64, Vec<LineStart>, Vec<usize>) {
    let n = cells.len();
    let y0 = y[0].unwrap_or(0.0) + dy[0];
    let by_dy = dy_moves_lines(x, y, dy);
    let (mut base, mut cur) = (line_y(&cells[0], y[0], y0, by_dy), y0);
    cells[0].style.baseline_shift += finite(base - cur);
    ys.clear();
    ys.push((base, cur));
    // Line starts (first character, anchor x) and absolutely placed characters (index, x).
    let mut lines = vec![(0, x0)];
    let mut targets: Vec<(usize, f64)> = vec![];
    let mut added = 0usize;
    // The baseline of the line's first character is the line's.
    let mut line_drop = drop[0];
    for i in 1..n {
        let ny = y[i].unwrap_or(cur) + dy[i];
        let lead = cells[i].style.effective_leading();
        let next = line_y(&cells[i], y[i], ny, by_dy);
        // From baseline to baseline. A character placed far enough below the line starts another,
        // unless its baseline isn't below the line's, as a line can't have that leading.
        let gap = next - base + (drop[i] - line_drop);
        if let Some(ax) = x[i].filter(|_| gap.is_finite() && gap > 0.0 && next - base > lead * 0.5) {
            // Whole multiples of the auto leading add blank lines (not without limit: a far-off y
            // mustn't ask for billions); other spacing is one break.
            let count = (gap / lead).round().clamp(1.0, MAX_LINE_GAP);
            // The first newline just ends the previous line: only the others are blank lines.
            let count = if (gap / count - lead).abs() <= lead * 0.05 && added + (count as usize - 1) <= MAX_LINE_BREAKS { count } else { 1.0 };
            added += count as usize - 1;
            breaks.push(Break { at: i, count: count as usize, leading: gap / count });
            lines.push((i, ax + dx[i]));
            (base, cur) = (next, ny);
            cells[i].style.baseline_shift += finite(base - cur);
            line_drop = drop[i];
            ys.push((base, cur));
            continue;
        }
        cur = ny;
        ys.push((base, cur));
        match x[i] {
            Some(ax) => targets.push((i, ax + dx[i])),
            None => cells[i - 1].kern += dx[i],
        }
        cells[i].style.baseline_shift += base - cur - (drop[i] - line_drop);
    }
    // A line's characters take its spacing as leading unless it is their auto leading.
    for (k, b) in breaks.iter().enumerate() {
        let end = breaks.get(k + 1).map_or(n, |nb| nb.at);
        let tolerance = leading_tolerance(b.leading);
        if cells[b.at..end].iter().any(|c| (c.style.effective_leading() - b.leading).abs() > tolerance) {
            for c in &mut cells[b.at..end] {
                c.style.leading = Some(b.leading);
            }
        }
    }
    if targets.is_empty() {
        let starts = lines.iter().map(|&(s, lx)| (s, anchor_of(s), lx)).collect();
        return (justify_of(anchor_of(0)), x0, starts, vec![]);
    }
    // Absolutely placed characters: lay the text out left-aligned and kern each one onto its x.
    // SVG anchors every absolutely placed chunk on its own, so a chunk not anchored at its left
    // edge moves back by its share of its own width. A chunk's edges are those of its glyphs as
    // they are drawn: the first character of a right-to-left chunk is at its right.
    let line_of = |i: usize| lines.partition_point(|(s, _)| *s <= i) - 1;
    // Chunk starts in order: line starts and absolutely placed characters.
    let mut starts: Vec<usize> = lines.iter().map(|l| l.0).chain(targets.iter().map(|t| t.0)).collect();
    starts.sort_unstable();
    // The left and right edges of the chunk starting at character `s`, and the character drawn at its left.
    let edges = |s: usize, pens: &[Option<Pen>]| {
        let e = starts.get(starts.partition_point(|&c| c <= s)).copied().unwrap_or(n);
        let (mut left, mut right, mut at) = (f64::INFINITY, f64::NEG_INFINITY, s);
        for (j, p) in pens.iter().enumerate().take(e).skip(s) {
            let Some(p) = p else { continue };
            if p.start < left {
                (left, at) = (p.start, j);
            }
            right = right.max(p.end);
        }
        (left.is_finite() && right.is_finite()).then_some((left, right, at))
    };
    let mut line_left: Vec<f64> = lines.iter().map(|l| l.1).collect();
    // Absolutely placed characters drawn right next to a placed neighbor with no kerning between
    // them (a left-to-right character between right-to-left ones): they stay where the layout puts them.
    let mut unplaced = vec![];
    // The kerning this placement has added to each character's `kern`.
    let mut added = vec![0.0f64; n];
    // Kerning changes shaping (pair kerning is off for manually kerned characters): repeat until
    // every character sits on its x.
    for _ in 0..4 {
        let (runs, bytes) = assemble(cells, breaks);
        let mut text = with_runs(runs.0);
        pin(&mut text);
        let pens = pens(&measure(&text), &bytes, cells);
        // The edges of each line's first chunk, found once a round.
        let first: Vec<Option<(f64, f64, usize)>> = lines.iter().map(|&(s, _)| edges(s, &pens)).collect();
        // The chunks as they lie without the kerning added so far, but shaped as they are now: a
        // kerned character has lost its pair kerning, which changes the width of its own chunk.
        let bare = added.iter().any(|&a| a != 0.0).then(|| {
            let mut bare = cells.to_vec();
            for ((c, &a), kerned) in bare.iter_mut().zip(&added).zip(cells.iter()) {
                if a != 0.0 {
                    if kerned.final_style().kerning.is_some() {
                        c.style.kerning.get_or_insert(0.0);
                    }
                    c.kern -= a;
                }
            }
            let (runs, bytes) = assemble(&bare, breaks);
            let mut text = with_runs(runs.0);
            pin(&mut text);
            self::pens(&measure(&text), &bytes, &bare)
        });
        let natural = bare.as_deref().unwrap_or(&pens);
        // Each chunk's left edge on its anchor.
        let left_at = |s: usize, x: f64, chunk: Option<(f64, f64, usize)>| chunk.map_or(x, |(left, right, _)| x - anchor_of(s) * (right - left));
        // Where each line's first chunk's left edge goes.
        let first_left: Vec<f64> = lines.iter().map(|&(s, lx)| left_at(s, lx, edges(s, natural))).collect();
        // Where each absolutely placed character's pen goes, from the left edge of its line's first chunk.
        let wants: Vec<(usize, f64)> = targets
            .iter()
            .map(|&(i, x)| {
                let chunk = edges(i, natural);
                // The pen of a right-to-left chunk's first character is right of the chunk's left edge.
                let pen = natural[i].zip(chunk).map_or(0.0, |(p, (left, ..))| p.start - left);
                (i, left_at(i, x, chunk) + pen - first_left[line_of(i)])
            })
            .collect();
        // A line's layout starts at the line's left edge, and its first chunk's left edge is `left`
        // from there (right-to-left kerning can move that chunk).
        line_left = first_left.iter().zip(&first).map(|(&x, chunk)| x - chunk.map_or(0.0, |(left, ..)| left)).collect();
        // Kerning a character widens its advance to the right: the glyphs drawn right of it move
        // right, and so does a right-to-left glyph's own left edge (its kerning is at its left). In
        // drawing order the kerning before an absolutely placed character is a cut after the
        // character before it (before that character when it runs right to left), and what is drawn
        // after the cut moves. Places in drawing order are doubled (from 2) to put cuts between them.
        // Each gap between two placed characters drawn one after the other takes the kerning of one
        // cut in it, so placing a character moves none placed before it. Kerning is drawn at the
        // character's horizontal scale, so each correction is divided by it.
        let mut worst = 0.0f64;
        let mut from = 0;
        unplaced.clear();
        while from < wants.len() {
            let l = line_of(wants[from].0);
            let to = from + wants[from..].partition_point(|&(i, _)| line_of(i) == l);
            let on_line = &wants[from..to];
            from = to;
            let Some((p0, _, at)) = first[l] else { continue };
            let Some(home) = pens[at].map(|p| 2 * p.rank + 2) else { continue };
            // A character drawn as part of the glyph before it (a mark) is kerned where that glyph is.
            // The kerning stays on the character just before the placed one: a mark whose kerning
            // differs from its base's is drawn as a glyph of its own, and kerning the base would put
            // the space between the base and its mark.
            // Each search stops at the nearest earlier character with a glyph, at the latest the
            // placed character before it, so the searches of a line read each character once.
            let mut cuts: Vec<(usize, usize)> = on_line
                .iter()
                .filter(|&&(i, _)| pens[i].is_some())
                .filter_map(|&(i, _)| (lines[l].0..i).rev().find_map(|j| pens[j]).map(|k| (2 * k.rank + if k.rtl { 1 } else { 3 }, i - 1)))
                .collect();
            cuts.sort_unstable();
            let mut points: Vec<(usize, f64, f64, usize)> =
                on_line.iter().filter_map(|&(i, want)| pens[i].map(|p| (2 * p.rank + 2, p.start, want, i))).collect();
            points.sort_by_key(|p| p.0);
            // The character kerned at the first cut between places `a` and `b`.
            let cut = |a: usize, b: usize| cuts.get(cuts.partition_point(|c| c.0 <= a)).filter(|c| c.0 < b).map(|c| c.1);
            let split = points.partition_point(|p| p.0 < home);
            // Drawn right of the line's first chunk: kerning moves the character away from it.
            let (mut prev, mut moved) = (home, 0.0);
            for &(place, start, want, i) in &points[split..] {
                if let Some(k) = cut(prev, place) {
                    let d = want - (start - p0 + moved);
                    let kern = d / spacing_scale(&cells[k].style, false);
                    cells[k].kern += kern;
                    added[k] += kern;
                    moved += d;
                    worst = worst.max(d.abs());
                } else {
                    unplaced.push(i);
                }
                prev = place;
            }
            // Drawn left of it: kerning moves the chunk (and what lies between) away from the character.
            (prev, moved) = (home, 0.0);
            for &(place, start, want, i) in points[..split].iter().rev() {
                if let Some(k) = cut(place, prev) {
                    let d = start - p0 - moved - want;
                    let kern = d / spacing_scale(&cells[k].style, false);
                    cells[k].kern += kern;
                    added[k] += kern;
                    moved += d;
                    worst = worst.max(d.abs());
                } else {
                    unplaced.push(i);
                }
                prev = place;
            }
        }
        if worst < 0.01 {
            break;
        }
    }
    let starts = lines.iter().zip(&line_left).map(|(&(s, _), &lx)| (s, 0.0, lx)).collect();
    (Justify::Left, line_left[0], starts, unplaced)
}

/// Whether text with these `x` positions and line `breaks` has characters placed on their own
/// inside a line: each line after the first starts at an x of its own, and any other x is one.
fn places_characters(x: &[Option<f64>], breaks: &[Break]) -> bool {
    x.iter().skip(1).flatten().count() > breaks.len()
}

/// Lines of point type `obj` where a reader draws them. `text-anchor` aligns a line's whole
/// advance, with the spaces at its end and the letter spacing after its last character (SVG
/// export anchors lines so). VectorCraft leaves that tracking out
/// ([`vectorcraft_text::LineInfo::trailing`]), and also the spaces at the end of a right-to-left
/// line, which it draws left of the line, or after a right-to-left character. Each line moves by
/// how far the edge or middle it is aligned by is from that of its advance: the type moves when
/// every line moves alike, otherwise each paragraph's indent takes the move (a line of imported
/// point type is a paragraph). Browsers add the letter spacing after the last character
/// today; CSS WG issue 1518 and Firefox bugs 1907305 and 1913554 may drop it at a line's end.
fn keep_reader_anchors(obj: &mut TextObject) {
    if !matches!(obj.kind, TextKind::Point) || obj.vertical {
        return;
    }
    let aligned = |j: Justify| matches!(j, Justify::Center | Justify::Right);
    let plain = obj.plain_text();
    let mut styles = obj.paragraph_styles();
    // Laid out only when a line may move: a centered or right-aligned one that is tracked or ends in
    // a space, or a right-to-left one that ends in a space. A line separator (U+2028) ends a line too.
    let tracked = obj.runs.iter().any(|r| r.style.tracking != 0.0);
    let space = |c: char| c.is_whitespace() || c == '\u{200B}';
    let may_move = plain.split('\n').zip(&styles).any(|(para, style)| {
        let spaced = para.split('\u{2028}').any(|line| line.ends_with(space));
        (aligned(style.justify) && (tracked || spaced)) || (spaced && vectorcraft_text::paragraph_is_rtl(para, style.direction))
    });
    if !may_move {
        return;
    }
    let lay = measure(obj);
    // Each line's paragraph and how far right the line moves. A blank line or one of only spaces
    // draws nothing, so it needs no move and no indent of its own.
    // The lines are in text order, so each one's paragraph is counted on from the line before.
    let (mut para, mut counted) = (0, 0);
    let mut lines: Vec<(usize, f64)> = lay
        .lines
        .iter()
        .filter(|l| plain.get(l.start..l.end).is_some_and(|line| !line.chars().all(space)))
        .filter_map(|l| {
            para += plain.get(counted..l.start)?.matches('\n').count();
            counted = l.start;
            // A line's glyphs are laid out in the order they are drawn, from the left.
            let glyphs = lay.glyphs.get(l.glyph_start..l.glyph_end)?;
            let (first, last) = (glyphs.first()?, glyphs.last()?);
            let left = l.x0 - first.origin.x;
            let right = l.x1 - l.trailing - (last.origin.x + last.advance);
            let moves = match styles.get(para)?.justify {
                Justify::Center => (left + right) / 2.0,
                Justify::Right => right,
                _ => left,
            };
            Some((para, finite(moves)))
        })
        .collect();
    // A line separator (U+2028) breaks a paragraph into several lines, which share its indents: its
    // first line keeps its anchor.
    lines.dedup_by_key(|l| l.0);
    let Some(&(_, first)) = lines.first() else { return };
    // Less than this is rounding.
    const EPS: f64 = 1e-9;
    if lines.iter().all(|l| l.1.abs() < EPS) {
        return;
    }
    if lines.iter().all(|l| (l.1 - first).abs() < EPS) {
        obj.xf *= Affine::translate((first, 0.0));
        return;
    }
    for &(para, moves) in lines.iter().filter(|l| l.1.abs() >= EPS) {
        let Some(style) = styles.get_mut(para) else { continue };
        match style.justify {
            Justify::Center => style.right_indent -= 2.0 * moves,
            Justify::Right => style.right_indent -= moves,
            _ => style.left_indent += moves,
        }
    }
    obj.set_paragraph_styles(styles);
}

/// SVG text runs left to right unless `direction: rtl` on the `<text>` says otherwise (`rtl`),
/// whatever its first strong character: pinned (on every paragraph of `obj`) when that would read
/// as right to left.
fn pin_direction(obj: &mut TextObject, rtl: bool) {
    if rtl {
        obj.edit_paras(None, |pa| pa.direction = Some(ParaDirection::RightToLeft));
    } else if obj.plain_text().split('\n').any(|p| vectorcraft_text::paragraph_is_rtl(p, None)) {
        obj.edit_paras(None, |pa| pa.direction = Some(ParaDirection::LeftToRight));
    }
}

/// `unicode-bidi: plaintext` on a `<text>` (CSS Writing Modes 3 §2.2,
/// https://www.w3.org/TR/css-writing-modes-3/#unicode-bidi): each paragraph of `obj` is pinned to
/// the direction of its first strong character, and left to right without one (UAX #9 P2, P3).
fn pin_first_strong(obj: &mut TextObject) {
    let text = obj.plain_text();
    let mut styles = obj.paragraph_styles();
    for (para, style) in text.split('\n').zip(styles.iter_mut()) {
        let rtl = text_first_strong_rtl(para) == Some(true);
        style.direction = Some(if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight });
    }
    obj.set_paragraph_styles(styles);
}

/// Whether the first strong character (UAX #9 P2) of `text` is right to left; `None` when it holds
/// none. Paragraph separators count as spaces, so all of `text` is searched.
fn text_first_strong_rtl(text: &str) -> Option<bool> {
    let line: String = text.chars().map(|c| if matches!(c, '\n' | '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}') { ' ' } else { c }).collect();
    if vectorcraft_text::paragraph_is_rtl(&line, None) {
        return Some(true);
    }
    // Without a strong character of its own, a right-to-left letter after it is the first one.
    (!vectorcraft_text::paragraph_is_rtl(&format!("{line}\u{5D0}"), None)).then_some(false)
}

/// The first strong characters (UAX #9 P2) of the elements of one `<text>`, found for each element
/// in constant time from one pass over the text's characters. An isolate initiator is skipped to
/// its matching PDI (UAX #9 BD9), and one without a matching PDI to the end; paragraph separators
/// count as spaces, as in [`text_first_strong_rtl`].
struct FirstStrong {
    /// The characters each element holds: a range of indices into `next`.
    spans: HashMap<roxmltree::NodeId, Range<usize>>,
    /// For each character and for the end: the index of the first strong character from there on,
    /// isolates skipped, and whether it is right to left; `None` when there is none.
    next: Vec<Option<(usize, bool)>>,
}

impl FirstStrong {
    fn new(chars: &[char], spans: HashMap<roxmltree::NodeId, Range<usize>>) -> Self {
        use unicode_bidi::BidiClass::{AL, FSI, L, LRI, PDI, R, RLI};
        let class = |c: char| unicode_bidi::bidi_class(c);
        // The matching PDI of each isolate initiator.
        let mut pdi = vec![None; chars.len()];
        let mut open = vec![];
        for (i, &c) in chars.iter().enumerate() {
            match class(c) {
                LRI | RLI | FSI => open.push(i),
                PDI => {
                    if let Some(at) = open.pop() {
                        pdi[at] = Some(i);
                    }
                }
                _ => {}
            }
        }
        let mut next = vec![None; chars.len() + 1];
        for (i, &c) in chars.iter().enumerate().rev() {
            next[i] = match class(c) {
                L => Some((i, false)),
                R | AL => Some((i, true)),
                LRI | RLI | FSI => pdi[i].and_then(|p| next[p + 1]),
                _ => next[i + 1],
            };
        }
        Self { spans, next }
    }

    /// Whether the first strong character of element `n` is right to left; `None` when it holds
    /// none. An isolate that opens inside `n` and closes after it hides the rest of `n`.
    fn of(&self, n: roxmltree::NodeId) -> Option<bool> {
        let span = self.spans.get(&n)?;
        self.next.get(span.start).copied().flatten().filter(|&(at, _)| at < span.end).map(|(_, rtl)| rtl)
    }
}

/// Add `ch` to the last of `runs`, or in a new run of the same style where its language differs.
fn push_in_language(runs: &mut Vec<TextRun>, ch: char, language: Option<&str>) {
    let Some(last) = runs.last_mut() else { return };
    if last.style.language.as_deref() == language {
        last.text.push(ch);
    } else {
        let style = CharStyle { language: language.map(str::to_string), ..last.style.clone() };
        runs.push(TextRun::new(ch.to_string(), style));
    }
}

/// A left-aligned point text of `runs` at the origin (for measuring).
fn with_runs(runs: Vec<TextRun>) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.runs = runs;
    t
}

fn point_text(cells: &[Cell]) -> TextObject {
    with_runs(assemble(cells, &[]).0.0)
}

/// Measure SVG placement with rotation about the pen.
fn measure(t: &TextObject) -> TextLayout {
    let options = LayoutOptions { features: OtFeatures { pen_rotation: true, ..Default::default() }, ..Default::default() };
    vectorcraft_text::layout_with(FontDb::global(), t, &options)
}

/// Total advance of a laid-out single line.
fn advance(t: &TextObject) -> f64 {
    measure(t).glyphs.iter().map(|g| g.advance).sum()
}

/// Where the glyph that starts a character is drawn on a line of point type.
#[derive(Clone, Copy)]
struct Pen {
    /// Its left edge. Manual kerning on a right-to-left glyph is at its left, and the glyph is
    /// drawn right of it: its left edge is past that kerning.
    start: f64,
    /// The right edge of its advance.
    end: f64,
    /// Its place in the order its line is drawn in, from the left.
    rank: usize,
    rtl: bool,
}

/// The [`Pen`] of the glyph that starts at each character's byte offset (`bytes`, parallel to `cells`).
fn pens(lay: &TextLayout, bytes: &[usize], cells: &[Cell]) -> Vec<Option<Pen>> {
    // A line's glyphs are laid out in the order they are drawn.
    let mut at: HashMap<usize, (usize, &PositionedGlyph)> = HashMap::with_capacity(lay.glyphs.len());
    for (rank, g) in lay.glyphs.iter().enumerate() {
        at.entry(g.byte).or_insert((rank, g));
    }
    bytes
        .iter()
        .zip(cells)
        .map(|(b, c)| {
            let &(rank, g) = at.get(b)?;
            let mut start = g.origin.x;
            if g.rtl {
                let st = c.final_style();
                let kern = st.kerning.unwrap_or(0.0) / 1000.0 * st.size * spacing_scale(&st, false);
                start += finite(kern);
            }
            Some(Pen { start, end: g.origin.x + g.advance, rank, rtl: g.rtl })
        })
        .collect()
}

/// The indices of a run's fill and stroke `url(#…)` paints.
pub(super) type Key = (Option<usize>, Option<usize>);
type Runs = (Vec<TextRun>, Vec<Key>);

/// Runs (and their paint indices) from the characters, with `breaks` inserted; also the byte offset
/// of each character in the text.
fn assemble(cells: &[Cell], breaks: &[Break]) -> (Runs, Vec<usize>) {
    fn push((runs, keys): &mut Runs, ch: char, style: CharStyle, key: Key) {
        if let Some(r) = runs.last_mut()
            && keys.last() == Some(&key)
            && r.style == style
        {
            r.text.push(ch);
            return;
        }
        runs.push(TextRun { text: ch.into(), style, inline: None });
        keys.push(key);
    }
    let mut out: Runs = (vec![], vec![]);
    let mut bytes = Vec::with_capacity(cells.len());
    let mut off = 0;
    let mut next = breaks.iter().peekable();
    for (i, c) in cells.iter().enumerate() {
        if let Some(b) = next.next_if(|b| b.at == i)
            && let Some(prev) = i.checked_sub(1).map(|p| &cells[p])
        {
            // The first newline ends the previous line; the others are blank lines `leading` apart.
            let key = (prev.fill, prev.stroke);
            push(&mut out, '\n', prev.final_style(), key);
            let mut blank = prev.final_style();
            if (blank.effective_leading() - b.leading).abs() > leading_tolerance(b.leading) {
                blank.leading = Some(b.leading);
            }
            for _ in 1..b.count {
                push(&mut out, '\n', blank.clone(), key);
            }
            off += b.count;
        }
        bytes.push(off);
        off += c.ch.len_utf8();
        push(&mut out, c.ch, c.final_style(), (c.fill, c.stroke));
    }
    (out, bytes)
}

mod copies;
mod labels;
#[cfg(test)]
mod tests;
