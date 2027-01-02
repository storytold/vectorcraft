//! Swatch library files: the native `.vcswatches` JSON (colour models, global, spot, gradients
//! and colour groups exactly, and pattern swatches with the document that holds their patterns), `.gpl` palettes (8-bit RGB; colour groups as `# Group:` comment
//! headers), swatch exchange `.ase` files (binary: solid colors in their own model, global, spot
//! and process colors, color groups), color books `.acb` (read only: the books a user owns, such
//! as a Pantone book) and CSS custom properties (written only).

use std::collections::{HashMap, HashSet};

pub use craft_cms::palette::css_property;
use craft_cms::palette::{self as cms_palette, Palette, PaletteColor, PaletteError, PaletteGroup, PaletteSwatch};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gradient::{ExpandedStop, MAX_SPREAD_STOPS, premultiplied_stops};
use crate::{Color, Gradient, GradientKind, Paint, Swatch, SwatchGroup, SwatchLibrary};

/// A swatch library file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteFormat {
    /// `.vcswatches`: JSON, lossless.
    Native,
    /// `.gpl`: a plain-text RGB palette many paint and design tools read.
    Gpl,
    /// `.ase`: a swatch exchange file (binary): solid colors in their own model, global, spot or
    /// process, and color groups.
    Ase,
    /// `.css`: custom properties on `:root` (colours and gradients; written only).
    Css,
}

impl PaletteFormat {
    pub const ALL: [PaletteFormat; 4] = [PaletteFormat::Native, PaletteFormat::Gpl, PaletteFormat::Ase, PaletteFormat::Css];

    /// The format's id, which is also its extension.
    pub fn id(self) -> &'static str {
        match self {
            PaletteFormat::Native => "vcswatches",
            PaletteFormat::Gpl => "gpl",
            PaletteFormat::Ase => "ase",
            PaletteFormat::Css => "css",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PaletteFormat::Native => "VectorCraft Swatches (.vcswatches)",
            PaletteFormat::Gpl => "GPL Palette (.gpl)",
            PaletteFormat::Ase => "Swatch Exchange (.ase)",
            PaletteFormat::Css => "CSS Custom Properties (.css)",
        }
    }
    /// The format with id or extension `s` (any case, leading dot allowed).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim_start_matches('.').to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.id() == s)
    }
    /// Can libraries be read back from this format?
    pub fn readable(self) -> bool {
        self != PaletteFormat::Css
    }
    /// Are files of this format binary rather than text?
    pub fn binary(self) -> bool {
        self == PaletteFormat::Ase
    }
    /// Does [`write`] keep a swatch with `paint` in a file of this format? It writes neither None nor
    /// patterns, which only [`write_native`] writes, with their document; `.gpl` and `.ase` hold solid colors only, and CSS holds no freeform gradients.
    pub fn holds(self, paint: &Paint) -> bool {
        match paint {
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => match self {
                PaletteFormat::Native => true,
                PaletteFormat::Css => !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour),
                PaletteFormat::Gpl | PaletteFormat::Ase => false,
            },
            Paint::None | Paint::Pattern { .. } => false,
        }
    }
}

/// The native file as it is written: a header around the library, which is without its pattern
/// swatches, then the pattern swatches with their places and the document that holds their patterns.
/// A reader that doesn't know the last two reads the rest.
#[derive(Serialize)]
struct NativeOut<'a> {
    format: &'a str,
    version: u32,
    #[serde(flatten)]
    library: SwatchLibrary,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    patterns: Vec<PlacedSwatch<Swatch>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<&'a str>,
}

/// The native file as it is read. What is wrong in `patterns` and `document` leaves the library
/// readable.
#[derive(Deserialize)]
struct NativeFile {
    format: String,
    #[serde(rename = "version")]
    _version: u32,
    #[serde(flatten)]
    library: SwatchLibrary,
    #[serde(default)]
    patterns: Value,
    #[serde(default)]
    document: Value,
}

/// A pattern swatch of a native file and its place in the library.
#[derive(Serialize, Deserialize)]
struct PlacedSwatch<S> {
    /// Its position in the list it belongs to, pattern swatches counted.
    at: usize,
    /// The position of its color group. `None`: it is ungrouped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<usize>,
    swatch: S,
}

/// What a library file holds ([`read_parts`]): the library without its pattern swatches, and the parts
/// of a `.vcswatches` file with those.
pub struct LibraryParts {
    library: SwatchLibrary,
    /// The pattern swatches. `None` is one that can't be read, whose place is known.
    patterns: Vec<PlacedSwatch<Option<Swatch>>>,
    /// The document that holds the patterns and graph designs, a native file in Base64.
    pub document: Option<String>,
    /// Whether some of the pattern swatches or the document can't be read.
    pub damaged: bool,
}

impl LibraryParts {
    /// The library, with the pattern swatches whose pattern `holds` has in their places. → the library,
    /// and whether pattern swatches are missing from it or can't have the places the file gives them.
    pub fn into_library(self, holds: impl Fn(&str) -> bool) -> (SwatchLibrary, bool) {
        let (mut library, mut missing) = (self.library, false);
        let mut lists: Vec<Vec<(usize, Option<Swatch>)>> = Vec::new();
        lists.resize_with(library.groups.len() + 1, Vec::new);
        for PlacedSwatch { at, group, swatch } in self.patterns {
            let swatch = swatch.filter(|w| matches!(&w.paint, Paint::Pattern { pattern, .. } if holds(pattern)));
            missing |= swatch.is_none();
            match group.map_or(Some(0), |g| g.checked_add(1)).and_then(|i| lists.get_mut(i)) {
                Some(list) => list.push((at, swatch)),
                None => missing = true,
            }
        }
        let own = std::iter::once(&mut library.swatches).chain(library.groups.iter_mut().map(|g| &mut g.swatches));
        for (list, added) in own.zip(lists) {
            missing |= !put_in_places(list, added);
        }
        (library, missing)
    }
}

/// Put each of `added` into `list` at its position in the result, or at the end when that is past it.
/// `None` is a swatch that is missing: the positions after it count it, and the result closes the gap.
/// → whether each has the position given for it: two can't share one, and none can be past the end.
fn put_in_places(list: &mut Vec<Swatch>, mut added: Vec<(usize, Option<Swatch>)>) -> bool {
    if added.is_empty() {
        return true;
    }
    added.sort_by_key(|(at, _)| *at);
    let mut rest = std::mem::take(list).into_iter();
    let (mut gaps, mut placed) = (0, true);
    for (at, swatch) in added {
        list.extend(rest.by_ref().take(at.saturating_sub(list.len() + gaps)));
        placed &= list.len() + gaps == at;
        match swatch {
            Some(swatch) => list.push(swatch),
            None => gaps += 1,
        }
    }
    list.extend(rest);
    placed
}

const NATIVE_FORMAT: &str = "vcswatches";
/// What a `.gpl` file starts with.
const GPL_HEADER: &str = "GIMP Palette";
const ASE_SIGNATURE: &[u8] = b"ASEF";
const ACB_SIGNATURE: &[u8] = b"8BCB";
#[cfg(test)]
const ASE_GROUP_START: u16 = 0xC001;
#[cfg(test)]
const ASE_MAX_ENTRIES: usize = 100_000;

fn color_to_cms(c: Color) -> PaletteColor {
    match c {
        Color::Rgb { r, g, b } => PaletteColor::Rgb { r, g, b },
        Color::Cmyk { c, m, y, k } => PaletteColor::Cmyk { c, m, y, k },
        Color::Lab { l, a, b } => PaletteColor::Lab { l, a, b },
        Color::Gray { k } => PaletteColor::Gray { k },
    }
}

fn color_from_cms(c: PaletteColor) -> Color {
    match c {
        PaletteColor::Rgb { r, g, b } => Color::rgb(r, g, b),
        PaletteColor::Cmyk { c, m, y, k } => Color::cmyk(c, m, y, k),
        PaletteColor::Lab { l, a, b } => Color::lab(l, a, b),
        PaletteColor::Gray { k } => Color::gray(k),
    }
}

// GPL must retain the app-managed display conversion; ASE preserves authoring models.
fn swatches_to_cms(list: &[Swatch], rgb_only: bool) -> Vec<PaletteSwatch> {
    list.iter()
        .filter_map(|w| {
            w.paint.color().map(|c| PaletteSwatch {
                name: w.name.clone(),
                color: if rgb_only {
                    let [r, g, b, _] = c.to_rgba8(1.0);
                    PaletteColor::rgb8(r, g, b)
                } else {
                    color_to_cms(c)
                },
                global: w.global,
                spot: w.spot,
            })
        })
        .collect()
}

fn swatches_from_cms(list: Vec<PaletteSwatch>) -> Vec<Swatch> {
    list.into_iter().map(|w| Swatch { name: w.name, paint: Paint::solid(color_from_cms(w.color)), global: w.global, spot: w.spot }).collect()
}

fn to_cms_palette(lib: &SwatchLibrary, rgb_only: bool) -> Palette {
    Palette {
        name: lib.name.clone(),
        swatches: swatches_to_cms(&lib.swatches, rgb_only),
        groups: lib.groups.iter().map(|g| PaletteGroup { name: g.name.clone(), swatches: swatches_to_cms(&g.swatches, rgb_only) }).collect(),
    }
}

fn from_cms_palette(p: Palette) -> SwatchLibrary {
    SwatchLibrary {
        name: p.name,
        swatches: swatches_from_cms(p.swatches),
        groups: p.groups.into_iter().map(|g| SwatchGroup { name: g.name, swatches: swatches_from_cms(g.swatches) }).collect(),
    }
}

/// Maps structured shared palette errors to VectorCraft's translatable messages.
fn palette_error(err: PaletteError) -> String {
    match err {
        PaletteError::UnsupportedFormat => "not a supported palette (.gpl, .ase, or .acb)".into(),
        PaletteError::TruncatedAse => "the swatch exchange file is cut short".into(),
        PaletteError::TruncatedAcb => "the color book is cut short".into(),
        PaletteError::AseWriteEntryLimit { limit, entries } => format!(
            "VectorCraft reads at most {ASE_MAX_ENTRIES} colors and groups from a swatch exchange file, and this library has {entries}",
            ASE_MAX_ENTRIES = limit
        ),
        PaletteError::AseReadEntryLimit { limit } => {
            format!("the swatch exchange file holds more than {ASE_MAX_ENTRIES} colors and groups", ASE_MAX_ENTRIES = limit)
        }
        PaletteError::AseBlockCount => "too many swatch exchange blocks".into(),
        PaletteError::AseBlockLength => "a swatch exchange block is too long".into(),
        PaletteError::AseNameLength => "a swatch exchange name is too long".into(),
        PaletteError::AseVersion { major, minor } => format!("swatch exchange version {major}.{minor} isn't supported (only 1.x)"),
        PaletteError::AcbVersion { version } => format!("color book version {version} isn't supported (only 1)"),
        PaletteError::AcbEntryLimit { limit } => format!("the color book holds more than {ASE_MAX_ENTRIES} colors", ASE_MAX_ENTRIES = limit),
        PaletteError::AcbColorSpace { space: other } => format!("color books in color space {other} aren't supported (only RGB, CMYK and Lab)"),
        PaletteError::AcbNameBytes { limit } => format!("the color book's names take more than {} MB", limit >> 20),
    }
}

/// Write `lib` in `format` → the file's bytes. Pattern swatches (their tiles live in a document, see
/// [`write_native`]) and None are left out; `.gpl` keeps solid colours only, as 8-bit RGB, and `.ase` keeps solid
/// colors in their own model. Writing `.ase` fails for a library with more colors and groups than
/// [`read_bytes`] reads from one file.
pub fn write(lib: &SwatchLibrary, format: PaletteFormat) -> Result<Vec<u8>, String> {
    write_noting(lib, format).map(|written| written.bytes)
}

/// A library file that [`write_noting`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenLibrary {
    /// The file's bytes.
    pub bytes: Vec<u8>,
    /// The positions in [`SwatchLibrary::iter`] of gradient swatches whose stops were cut to
    /// fit [`MAX_SPREAD_STOPS`]. Only `.css` files have any.
    pub limited: Vec<usize>,
}

/// Like [`write()`], also reporting the positions of any gradient swatches whose stops were cut to
/// fit the CSS stop limit.
pub fn write_noting(lib: &SwatchLibrary, format: PaletteFormat) -> Result<WrittenLibrary, String> {
    let mut limited = Vec::new();
    let bytes = write_bytes(lib, format, &mut limited)?;
    Ok(WrittenLibrary { bytes, limited })
}

/// The bytes of [`write_noting`]. The positions of the swatches the stop limit cut go into `limited`.
fn write_bytes(lib: &SwatchLibrary, format: PaletteFormat, limited: &mut Vec<usize>) -> Result<Vec<u8>, String> {
    let keep = |w: &&Swatch| format.holds(&w.paint);
    let text = match format {
        PaletteFormat::Native => return Ok(write_native(lib, None)),
        PaletteFormat::Gpl => {
            return cms_palette::write_palette_typed(&to_cms_palette(lib, true), cms_palette::PaletteFormat::Gpl).map_err(palette_error);
        }
        PaletteFormat::Ase => {
            return cms_palette::write_palette_typed(&to_cms_palette(lib, false), cms_palette::PaletteFormat::Ase).map_err(palette_error);
        }
        PaletteFormat::Css => write_css(lib, keep, limited),
    };
    Ok(text.into_bytes())
}

/// Write `lib` as a `.vcswatches` file. `document` is the document that holds the patterns of its
/// pattern swatches, a native file in Base64; without it the pattern swatches are left out. None is
/// always left out.
pub fn write_native(lib: &SwatchLibrary, document: Option<&str>) -> Vec<u8> {
    let mut patterns = vec![];
    let mut split = |list: &[Swatch], group: Option<usize>| {
        let mut kept = vec![];
        for (at, w) in list.iter().filter(|w| !matches!(w.paint, Paint::None)).enumerate() {
            if !matches!(w.paint, Paint::Pattern { .. }) {
                kept.push(w.clone());
            } else if document.is_some() {
                patterns.push(PlacedSwatch { at, group, swatch: w.clone() });
            }
        }
        kept
    };
    let swatches = split(&lib.swatches, None);
    let groups = lib.groups.iter().enumerate().map(|(i, g)| SwatchGroup { name: g.name.clone(), swatches: split(&g.swatches, Some(i)) }).collect();
    let library = SwatchLibrary { name: lib.name.clone(), swatches, groups };
    let file = NativeOut { format: NATIVE_FORMAT, version: 1, library, patterns, document };
    serde_json::to_vec_pretty(&file).unwrap_or_default()
}

/// One line of text: no line breaks or tabs.
fn one_line(s: &str) -> String {
    s.split(['\n', '\r', '\t']).collect::<Vec<_>>().join(" ").trim().to_string()
}

/// A colour as CSS (`#rrggbb`, or `#rrggbbaa` below full opacity).
fn css_color(c: &Color, opacity: f32) -> String {
    let [r, g, b, a] = c.to_rgba8(opacity);
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

/// A comment's text: `*/` can't end it early.
fn css_comment(s: &str) -> String {
    one_line(s).replace("*/", "* /")
}

/// The stops CSS shows gradient `g` with, and whether the stop limit left some out.
///
/// Stops that repeat or reflect run that many times across the box. CSS mixes hex colors evenly in
/// sRGB between two stops (<https://www.w3.org/TR/css-color-4/#interpolation-space>), so an
/// off-center midpoint and the curve of a Perceptual or hue gradient are written as stops of their
/// own, each with its color and opacity. A gradient that would need more than [`MAX_SPREAD_STOPS`]
/// stops that way is written with its own stops. CSS mixes colors premultiplied by their opacity,
/// so stops are added between two that differ in both, as many as the limit leaves room for.
fn css_stops(g: &Gradient) -> (Vec<ExpandedStop>, bool) {
    let shown = g.without_links();
    let (unrolled, thinned) = shown.unrolled_thinned();
    let mut curve = unrolled.expanded();
    let (expanded, own_only) = if curve.by_ref().nth(MAX_SPREAD_STOPS).is_none() {
        (unrolled.expanded_stops(), false)
    } else {
        let own: Vec<ExpandedStop> = unrolled.stops.iter().map(|s| (s.offset, s.color, s.opacity)).collect();
        // More than the limit of its own can be all that it needs: the curve goes on from the stop after the limit.
        let more = own.len().checked_sub(MAX_SPREAD_STOPS + 1).is_none_or(|rest| curve.nth(rest).is_some());
        (own, more)
    };
    let mixed = premultiplied_stops(&expanded, MAX_SPREAD_STOPS);
    let limited = thinned || own_only || mixed.limited;
    (mixed.stops.into_owned(), limited)
}

/// `lib` as CSS custom properties. The positions of the gradients the stop limit cut go into `limited`.
fn write_css(lib: &SwatchLibrary, keep: impl Fn(&&Swatch) -> bool, limited: &mut Vec<usize>) -> String {
    let mut out = format!("/* {} */\n:root {{\n", css_comment(&lib.name));
    let mut taken: HashSet<String> = HashSet::new();
    // The next number to try for each base, so repeated names don't search the ones used before.
    let mut next: HashMap<String, usize> = HashMap::new();
    let mut start = 0;
    let mut props = |out: &mut String, list: &[Swatch]| {
        for (i, w) in list.iter().enumerate().filter(|(_, w)| keep(w)) {
            let value = match &w.paint {
                Paint::Solid { color, .. } => css_color(color, 1.0),
                Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform => {
                    // A mirrored conic turns counterclockwise, and CSS only turns clockwise: its stops
                    // are written mirrored about the seam instead.
                    let mirrored = g.gradient.kind == GradientKind::Conic && g.geom.is_some_and(|geom| geom.is_mirrored());
                    let stop = |&(t, c, o): &ExpandedStop| {
                        let at = if mirrored { 1.0 - t } else { t };
                        format!("{} {}%", css_color(&c, o), at * 100.0)
                    };
                    let (expanded, cut) = css_stops(&g.gradient);
                    if cut {
                        limited.push(start + i);
                    }
                    let stops: Vec<String> = if mirrored { expanded.iter().rev().map(stop).collect() } else { expanded.iter().map(stop).collect() };
                    match g.gradient.kind {
                        GradientKind::Radial => format!("radial-gradient(circle, {})", stops.join(", ")),
                        // CSS sweeps clockwise from straight up; the angle is counted counterclockwise
                        // from the right.
                        GradientKind::Conic => {
                            format!("conic-gradient(from {}deg, {})", (90.0 - g.angle).rem_euclid(360.0).round(), stops.join(", "))
                        }
                        // CSS has no diamond gradient: four layers, each a quarter of the box with
                        // the stops running from the center out to its corner at a diagonal angle,
                        // make the diamond its fit gives a box of any shape: the level at a point
                        // is its distance from the center along both axes over the box's
                        // half-width plus half-height
                        // (https://www.w3.org/TR/css-images-3/#linear-gradients). Turned by an angle
                        // that is not a multiple of 90 degrees, its corners leave the box's axes,
                        // and a circle stands in for it, as for a radial swatch.
                        GradientKind::Diamond if (1e-9..90.0 - 1e-9).contains(&g.angle.rem_euclid(90.0)) => {
                            format!("radial-gradient(circle, {})", stops.join(", "))
                        }
                        GradientKind::Diamond => {
                            let stops = stops.join(", ");
                            [("top left", 315), ("top right", 45), ("bottom right", 135), ("bottom left", 225)]
                                .map(|(corner, deg)| format!("linear-gradient({deg}deg, {stops}) {corner} / 50% 50% no-repeat"))
                                .join(", ")
                        }
                        _ => format!("linear-gradient({}deg, {})", (90.0 - g.angle).rem_euclid(360.0).round(), stops.join(", ")),
                    }
                }
                _ => continue,
            };
            // Names differing only in case or punctuation map to one property: number the others.
            let base = css_property(&w.name);
            let name = if taken.insert(base.clone()) {
                base
            } else {
                let n = next.entry(base.clone()).or_insert(1);
                loop {
                    *n += 1;
                    let name = format!("{base}-{n}");
                    if taken.insert(name.clone()) {
                        break name;
                    }
                }
            };
            let note = if w.spot { " /* spot */" } else { "" };
            out.push_str(&format!("  {name}: {value};{note}\n"));
        }
        start += list.len();
    };
    props(&mut out, &lib.swatches);
    for g in &lib.groups {
        out.push_str(&format!("  /* {} */\n", css_comment(&g.name)));
        props(&mut out, &g.swatches);
    }
    out.push_str("}\n");
    out
}

/// `text` from its first character that is no byte order mark or white space.
fn content(text: &str) -> &str {
    text.trim_start_matches('\u{feff}').trim_start()
}

/// Does [`read`] take `text` for a `.gpl` palette?
pub fn is_gpl(text: &str) -> bool {
    content(text).starts_with(GPL_HEADER)
}

/// Read a `.vcswatches` or `.gpl` library (detected from its content), without pattern swatches.
/// `name` names it when the file doesn't.
pub fn read(text: &str, name: &str) -> Result<SwatchLibrary, String> {
    read_text_parts(text, name).map(|parts| parts.library)
}

/// [`read`], with the pattern swatches and the document of a `.vcswatches` file.
fn read_text_parts(text: &str, name: &str) -> Result<LibraryParts, String> {
    let text = content(text);
    if text.starts_with(GPL_HEADER) {
        return cms_palette::read_palette_typed(text.as_bytes(), name).map(|p| alone(from_cms_palette(p))).map_err(palette_error);
    }
    if text.starts_with('{') {
        let f: NativeFile = serde_json::from_str(text).map_err(|e| format!("not a swatch library: {e}"))?;
        if f.format != NATIVE_FORMAT {
            return Err(format!("not a swatch library (format `{}`)", f.format));
        }
        let mut lib = f.library;
        if lib.name.trim().is_empty() {
            lib.name = name.into();
        }
        let mut damaged = false;
        let list = match f.patterns {
            Value::Null => vec![],
            Value::Array(list) => list,
            _ => {
                damaged = true;
                vec![]
            }
        };
        let listed = list.len();
        let placed = list.into_iter().filter_map(|v| serde_json::from_value::<PlacedSwatch<Option<Value>>>(v).ok());
        let patterns: Vec<PlacedSwatch<Option<Swatch>>> = placed
            .map(|p| PlacedSwatch { at: p.at, group: p.group, swatch: p.swatch.and_then(|swatch| serde_json::from_value(swatch).ok()) })
            .collect();
        damaged |= patterns.iter().any(|p| p.swatch.is_none());
        damaged |= patterns.len() < listed;
        let document = match f.document {
            Value::Null => None,
            Value::String(document) => Some(document),
            _ => {
                damaged = true;
                None
            }
        };
        return Ok(LibraryParts { library: lib, patterns, document, damaged });
    }
    Err("not a swatch library (.vcswatches or .gpl)".into())
}

/// The parts of a file that holds `library` and nothing else.
fn alone(library: SwatchLibrary) -> LibraryParts {
    LibraryParts { library, patterns: vec![], document: None, damaged: false }
}

/// Is `text` a library [`read`] understands?
pub fn sniff(text: &str) -> bool {
    let t = content(text);
    t.starts_with(GPL_HEADER) || (t.starts_with('{') && t.contains(NATIVE_FORMAT))
}

/// Read the bytes of a library file: a swatch exchange `.ase` file, else a `.vcswatches` or
/// `.gpl` library ([`read`]), without pattern swatches. `name` names it when the file doesn't.
pub fn read_bytes(bytes: &[u8], name: &str) -> Result<SwatchLibrary, String> {
    read_parts(bytes, name).map(|parts| parts.library)
}

/// [`read_bytes`], with the pattern swatches and the document of a `.vcswatches` file.
pub fn read_parts(bytes: &[u8], name: &str) -> Result<LibraryParts, String> {
    if bytes.starts_with(ASE_SIGNATURE) || bytes.starts_with(ACB_SIGNATURE) {
        return cms_palette::read_palette_typed(bytes, name).map(|p| alone(from_cms_palette(p))).map_err(palette_error);
    }
    read_text_parts(&String::from_utf8_lossy(bytes), name)
}

/// Are `bytes` a library [`read_bytes`] understands? Text that isn't valid UTF-8 is checked as
/// [`read_bytes`] reads it, with the invalid bytes replaced (its first KiB is enough).
pub fn sniff_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(ASE_SIGNATURE)
        || bytes.starts_with(ACB_SIGNATURE)
        || std::str::from_utf8(bytes).is_ok_and(sniff)
        || sniff(&String::from_utf8_lossy(bytes.get(..1024).unwrap_or(bytes)))
}

#[cfg(test)]
mod tests;
