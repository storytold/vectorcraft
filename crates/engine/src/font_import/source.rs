//! Editable [UFO 3](https://unifiedfontobject.org/versions/ufo3/) sources for `document.importFontOutlines`: a UFOZ
//! archive or a UFO folder becomes a drawing with the font's outlines, components, metrics, kerning and information.

use super::vertical::{self, Vertical};
use super::{
    FontGlyph, GlyphSheet, MAX_FONT_IMPORT_BYTES, MAX_IMPORT_ELEMENTS, MAX_OUTLINE_ELEMENTS, check_character, common_baseline, family_name,
    visible_contours,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::cmd::fileio;
use crate::font_export::{Features, FontMetadata, GlyphMetrics, KerningClass, KerningClasses, PairAdjustment, Style};
use crate::font_kerning::{MAX_CLASS_NAME, MAX_CLASSES};
use crate::font_metadata::{LocalizedField, LocalizedName, windows_language};
pub(super) use craft_font_source::FontSource;
use craft_font_source::{Contour, Error, Glyph, Limits, OutlineElement, PointKind};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape, Vec2};
use craft_plist::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

#[cfg(test)]
mod tests;

/// What an import of a font source leaves out.
pub(super) const LIMITATIONS: &str = "The drawing contains the chosen glyphs with their components, metrics, kerning and font information. Component offsets are rounded to whole font units. Import omits anchors, OpenType features, guidelines, images, other layers, the kerning of glyphs without a character, and values that Create Font cannot store.";

/// The most bytes of rules in one feature field.
const MAX_RULE_BYTES: usize = 4096;
/// The most localized names that an import tries to add. A font project holds 256.
const MAX_NAME_RECORDS: usize = 1024;
/// The most components in a recipe, and the most levels of recipes that build on each other.
const MAX_COMPONENTS: usize = 8;
/// The advances and coordinates that a font project holds.
const UNITS: RangeInclusive<f64> = 0. ..=16000.;

/// A parsed font source and the hash of what was read.
pub(super) struct ReadSource {
    /// The parsed font.
    pub font: FontSource,
    /// The SHA-256 of the archive, or of the names, lengths and bytes of the files read from a folder.
    pub sha256: String,
    /// The expanded size of the archive entries, or the bytes read from a folder.
    pub size: usize,
}

/// The source in `bytes`, or `None` when they are not a ZIP archive.
pub(super) fn from_archive(bytes: &[u8]) -> Option<Result<ReadSource, String>> {
    let archive = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06");
    let limits = Limits { max_archive_bytes: MAX_FONT_IMPORT_BYTES, ..Limits::default() };
    archive.then(|| {
        let font = craft_font_source::read_ufoz(bytes, limits).map_err(|error| unreadable(&error))?;
        // An archive whose sizes cannot be listed counts the most bytes it can expand to.
        let size = expanded_size(bytes, limits).unwrap_or(limits.max_total_bytes);
        Ok(ReadSource { font, sha256: craft_font_store::sha256_hex(bytes), size })
    })
}

/// The sizes that the files of the ZIP archive `bytes` expand to, as the archive gives them, added up.
fn expanded_size(bytes: &[u8], limits: Limits) -> Option<usize> {
    let limits = craft_zip::Limits { max_entries: limits.max_archive_entries, max_total_bytes: limits.max_total_bytes as u64 };
    let mut archive = craft_zip::Archive::open(bytes, limits).ok()?;
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let (size, _) = archive.entry_sizes(index).ok()??;
        total = total.checked_add(size)?;
    }
    usize::try_from(total).ok()
}

fn unreadable(error: &Error) -> String {
    format!("The font source could not be read.\n{error}")
}

/// The path in `params` when it names a folder.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn folder(params: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    if params.get("name").is_some() || params.get("dataBase64").is_some() {
        return None;
    }
    let path = params.get("path")?.as_str()?;
    fileio::file_metadata(path)?.is_dir().then_some(path)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn folder(_: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    None
}

/// The source in the UFO folder at `path`. A file that a link leads to outside the folder is an error.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn read_folder(path: &str) -> Result<ReadSource, String> {
    use sha2::{Digest as _, Sha256};

    fileio::may_read(path).map_err(|error| error.to_string())?;
    let root = std::fs::canonicalize(path).map_err(|error| format!("{path}: {error}"))?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let read = |name: &str, max: usize| {
        vectorcraft_doc::cancel::check().map_err(|error| Error::Read(error.to_string()))?;
        let file = match std::fs::canonicalize(root.join(name)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Error::Read(format!("{name}: {error}"))),
        };
        if !file.starts_with(&root) {
            return Err(Error::Read(format!("{name}: outside the font folder")));
        }
        let file = file.to_str().ok_or_else(|| Error::Read(format!("{name}: unsupported path")))?;
        let bytes = fileio::with_read_limit(max, || fileio::read_file(file)).map_err(|error| {
            let error = error.to_string();
            if error == fileio::READ_TOO_LARGE { Error::Limit("file or total bytes") } else { Error::Read(error) }
        })?;
        hash.update((name.len() as u64).to_be_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(&bytes);
        size += bytes.len();
        Ok(Some(bytes))
    };
    let font = craft_font_source::read_package(read, Limits::default()).map_err(|error| unreadable(&error))?;
    Ok(ReadSource { font, sha256: vectorcraft_engine_base::to_hex(&hash.finalize()), size })
}

#[cfg(target_arch = "wasm32")]
pub(super) fn read_folder(_: &str) -> Result<ReadSource, String> {
    Err("Choose a UFOZ archive.".into())
}

/// The first characters of `source` in code-point order, up to `most`, and whether it has more.
pub(super) fn characters(source: &FontSource, most: usize) -> (Vec<char>, bool) {
    let characters: BTreeSet<char> = source.glyphs.values().flat_map(|glyph| glyph.unicodes.iter().copied()).collect();
    let partial = characters.len() > most;
    (characters.into_iter().take(most).collect(), partial)
}

/// The names of the glyphs of `source` without a character.
pub(super) fn unencoded(source: &FontSource) -> Vec<String> {
    source.glyphs.iter().filter(|(_, glyph)| glyph.unicodes.is_empty()).map(|(name, _)| name.clone()).collect()
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Integer(value) => Some(*value as f64),
        Value::Real(value) => Some(*value),
        _ => None,
    }
    .filter(|value| value.is_finite())
}

/// A glyph that gets an artboard.
struct Chosen<'a> {
    /// The character, or `None` for a glyph that is known by its name.
    character: Option<char>,
    name: &'a str,
    path: BezPath,
    bounds: Rect,
    advance: u16,
    /// The metrics for vertical lines, in a source that has them.
    vertical: Option<Vertical>,
    /// Whether components on other artboards build the glyph, so its own artboard stays empty.
    composed: bool,
}

impl Chosen<'_> {
    fn label(&self) -> String {
        self.character.map_or_else(|| self.name.to_owned(), String::from)
    }

    /// Adds the vertical metrics of a character to `metrics`. A font project has none for a named glyph.
    fn add_vertical(&self, metrics: &mut vertical::Import) -> Result<(), String> {
        match (self.character, self.vertical) {
            (Some(ch), Some(vertical)) => metrics.add(ch, self.advance, vertical, (!self.composed).then_some(&self.path)),
            _ => Ok(()),
        }
    }
}

/// The chosen glyphs of one font source, scaled to 1,000 units per em.
pub(super) struct SourcePart<'a> {
    source: &'a FontSource,
    scale: f64,
    /// The chosen characters by the name of their glyph.
    selected: BTreeMap<&'a str, Vec<char>>,
    glyphs: std::vec::IntoIter<Chosen<'a>>,
}

/// Reads the glyphs of `source` that `characters` and `names` choose. `elements` counts the path elements of the whole
/// import, and `rules` collects its component rules.
pub(super) fn read<'a>(
    source: &'a FontSource,
    characters: &str,
    names: &[String],
    elements: &mut usize,
    rules: &mut String,
) -> Result<SourcePart<'a>, String> {
    let scale = scale(source);
    let mapped = chosen_characters(source, characters)?;
    let mut selected: BTreeMap<&str, Vec<char>> = BTreeMap::new();
    for &(ch, name) in &mapped {
        selected.entry(name).or_default().push(ch);
    }
    let mut glyphs = Vec::new();
    for (ch, name) in mapped {
        glyphs.push(read_glyph(source, name, Some(ch), scale, elements)?);
    }
    for name in names {
        let (name, glyph) = source.glyphs.get_key_value(name).ok_or_else(|| format!("The font source has no glyph of this name.\n{name}"))?;
        if !glyph.unicodes.is_empty() {
            return Err(format!("Import this glyph by its character.\n{name}"));
        }
        if !can_name(name) {
            return Err(format!(
                "Use a glyph name of 1 to 63 ASCII letters, digits, underscores or periods. Start with a letter, digit or underscore and avoid reserved names.\n{name}"
            ));
        }
        glyphs.push(read_glyph(source, name, None, scale, elements)?);
    }
    compose(source, &mut glyphs, &selected, scale, rules);
    Ok(SourcePart { source, scale, selected, glyphs: glyphs.into_iter() })
}

impl SourcePart<'_> {
    fn drawn(&self) -> impl Iterator<Item = &Chosen<'_>> {
        self.glyphs.as_slice().iter().filter(|glyph| !glyph.composed)
    }

    /// The lowest and the highest edge of each drawn glyph.
    pub(super) fn heights(&self) -> impl Iterator<Item = (f64, f64)> {
        self.drawn().map(|glyph| (glyph.bounds.y0, glyph.bounds.y1))
    }

    pub(super) fn ascender(&self) -> f64 {
        ascender(self.source, self.scale)
    }

    /// The gap between two vertical lines and the advance of the space in them, at 1,000 units per em.
    pub(super) fn vertical_lines(&self) -> Option<(f64, Option<f64>)> {
        self.glyphs
            .as_slice()
            .iter()
            .any(|glyph| glyph.character.is_some() && glyph.vertical.is_some())
            .then(|| vertical_lines(self.source, self.scale))
    }

    pub(super) fn family(&self) -> String {
        family_name(self.source.font_info.get("familyName").and_then(Value::as_str).unwrap_or_default())
    }

    /// The embedding that the font allows. A source lists the numbers of the bits that are set.
    pub(super) fn fs_type(&self) -> u16 {
        let bits = self.source.font_info.get("openTypeOS2Type").and_then(Value::as_array).unwrap_or_default();
        let bit = |value: &Value| value.as_int().and_then(|bit| u32::try_from(bit).ok()).and_then(|bit| 1_u16.checked_shl(bit));
        bits.iter().filter_map(bit).fold(0, |all, bit| all | bit)
    }

    /// The first glyph that a drawing with this `ascender` cannot hold, with the reason. `error` is the reason for a glyph
    /// without a baseline.
    pub(super) fn misplaced(&self, ascender: f64, error: &str) -> Option<String> {
        self.drawn().find_map(|glyph| {
            if let Err(outline_error) = crate::font_formats::cff_glyph(&glyph.path, glyph.advance, 0) {
                return Some(format!("{outline_error}\n{}", glyph.label()));
            }
            let lost = common_baseline(std::iter::once(glyph.bounds.center().y), ascender).is_err();
            lost.then(|| format!("{error}\n{}", glyph.label()))
        })
    }

    /// Draws the next glyph and saves its metrics.
    pub(super) fn place(
        &mut self,
        sheet: &mut GlyphSheet,
        metrics: &mut BTreeMap<char, GlyphMetrics>,
        vertical_metrics: &mut vertical::Import,
    ) -> Result<(), String> {
        let Some(glyph) = self.glyphs.next() else { return Ok(()) };
        let label = glyph.label();
        glyph.add_vertical(vertical_metrics).map_err(|error| format!("{error}\n{label}"))?;
        metrics.extend(place(sheet, glyph).map_err(|error| format!("{error}\n{label}"))?);
        Ok(())
    }

    /// Adds the kerning of the chosen characters to `pairs` and `classes`.
    pub(super) fn kern(&self, pairs: &mut String, classes: &mut KerningClasses) -> Result<(), String> {
        let (more, own) = kerning(self.source, &self.selected, self.scale, classes)?;
        if !pairs.is_empty() && !more.is_empty() {
            pairs.push_str(", ");
        }
        pairs.push_str(&more);
        add_classes(classes, own);
        Ok(())
    }

    /// Sets the style, the names and the vertical metrics of a font that is this source with this `baseline`.
    pub(super) fn describe(&self, features: &mut Features, baseline: u16) {
        let info = &self.source.font_info;
        features.style = style(info);
        if features.style.italic() {
            features.italic_angle = within(number(info.get("italicAngle")), -45. ..=45.).unwrap_or(0) as i8;
        }
        features.metadata = metadata(info);
        features.font_metrics = font_metrics(self.source, baseline, self.scale);
    }
}

/// Adds the classes and pairs of another font. A class whose name is taken on its side gets a number.
fn add_classes(classes: &mut KerningClasses, mut more: KerningClasses) {
    let KerningClasses { left, right, pairs } = &mut more;
    rename_taken(&classes.left, left, |old, new| {
        for pair in pairs.iter_mut().filter(|pair| pair.left == old) {
            pair.left = new.to_owned();
        }
    });
    rename_taken(&classes.right, right, |old, new| {
        for pair in pairs.iter_mut().filter(|pair| pair.right == old) {
            pair.right = new.to_owned();
        }
    });
    classes.left.append(left);
    classes.right.append(right);
    classes.pairs.append(pairs);
}

fn rename_taken(taken: &[KerningClass], added: &mut [KerningClass], mut renamed: impl FnMut(&str, &str)) {
    let mut names: BTreeSet<String> = taken.iter().chain(added.iter()).map(|class| class.name.clone()).collect();
    for class in added.iter_mut().filter(|class| taken.iter().any(|other| other.name == class.name)) {
        let name = (2_usize..).find_map(|number| {
            let number = format!(" {number}");
            let start: String = class.name.chars().take(MAX_CLASS_NAME - number.len()).collect();
            Some(format!("{}{number}", start.trim_end())).filter(|name| !names.contains(name))
        });
        let Some(name) = name else { continue };
        renamed(&class.name, &name);
        names.insert(name.clone());
        class.name = name;
    }
}

/// The scale from the units of `source` to 1,000 units per em.
fn scale(source: &FontSource) -> f64 {
    1000. / number(source.font_info.get("unitsPerEm")).unwrap_or(1000.)
}

fn can_name(name: &str) -> bool {
    crate::font_export::is_glyph_name(name) && !crate::font_design::is_reserved_glyph_name(name)
}

/// The names of the glyphs of `source` that have each character.
fn names_by_character(source: &FontSource) -> BTreeMap<char, Vec<&str>> {
    let mut names: BTreeMap<char, Vec<&str>> = BTreeMap::new();
    for (name, glyph) in &source.glyphs {
        for &ch in &glyph.unicodes {
            names.entry(ch).or_default().push(name);
        }
    }
    names
}

/// The name of the one glyph of `source` with the character `ch`.
pub(super) fn glyph_of(source: &FontSource, ch: char) -> Option<&str> {
    let mut names = source.glyphs.iter().filter(|(_, glyph)| glyph.unicodes.contains(&ch)).map(|(name, _)| name.as_str());
    names.next().filter(|_| names.next().is_none())
}

/// The visible outline of a glyph at 1,000 units per em, or `None` when it is blank.
pub(super) fn picture(source: &FontSource, name: &str) -> Result<Option<BezPath>, String> {
    let glyph = source.glyphs.get(name).ok_or_else(|| format!("The font source has no glyph of this name.\n{name}"))?;
    let mut path = BezPath::new();
    append_outline(source, glyph, Affine::scale(scale(source)), &mut path).map_err(|error| format!("{error}\n{name}"))?;
    let (path, _) = visible_contours(&path);
    Ok(super::face::visible_bounds(&path)?.map(|_| path))
}

/// Whether a drawing can have `glyph` alone.
pub(super) fn draws(source: &FontSource, glyph: &FontGlyph) -> bool {
    let (name, character) = match glyph {
        FontGlyph::Character(ch) => (glyph_of(source, *ch), Some(*ch)),
        FontGlyph::Named(name) => {
            let named = source.glyphs.get(name).is_some_and(|glyph| glyph.unicodes.is_empty()) && can_name(name);
            (named.then_some(name.as_str()), None)
        }
    };
    let drawn = |name| -> Result<_, String> {
        let scale = scale(source);
        let glyph = read_glyph(source, name, character, scale, &mut 0)?;
        let mut vertical = vertical::Import::default();
        glyph.add_vertical(&mut vertical)?;
        crate::font_formats::cff_glyph(&glyph.path, glyph.advance, 0)?;
        let baseline = common_baseline(std::iter::once(glyph.bounds.center().y), ascender(source, scale))?;
        if glyph.character.is_some() && glyph.vertical.is_some() {
            let (gap, space) = vertical_lines(source, scale);
            vertical.set_lines(gap, space)?;
        }
        vertical.settings(baseline, None).map_err(|(_, error)| error)?;
        place(&mut GlyphSheet::new(baseline, 0.)?, glyph)
    };
    name.is_some_and(|name| drawn(name).is_ok())
}

/// The characters and the glyphs without a character of `source`, in code-point and name order.
pub(super) fn glyphs(source: &FontSource) -> impl Iterator<Item = FontGlyph> {
    let characters = names_by_character(source).into_keys().map(FontGlyph::Character);
    characters.chain(unencoded(source).into_iter().map(FontGlyph::Named))
}

/// The family and the style of `source`.
pub(super) fn names(source: &FontSource) -> (Option<String>, Option<String>) {
    let text = |key: &str| source.font_info.get(key).and_then(Value::as_str).filter(|name| !name.trim().is_empty()).map(str::to_owned);
    (text("familyName"), text("styleName"))
}

/// Each character of `characters` with the name of its glyph.
fn chosen_characters<'a>(source: &'a FontSource, characters: &str) -> Result<Vec<(char, &'a str)>, String> {
    let names = names_by_character(source);
    let mut seen = BTreeSet::new();
    characters
        .chars()
        .map(|ch| {
            check_character(ch, !seen.insert(ch))?;
            match names.get(&ch).map(Vec::as_slice) {
                None | Some([]) => Err(format!("The font does not map this character.\n{ch}")),
                Some([name]) => Ok((ch, *name)),
                Some(_) => Err(format!("More than one glyph of the font source has this character.\n{ch}")),
            }
        })
        .collect()
}

/// The vertical line metrics of a source that supplies vertical metrics for a chosen character.
fn vertical_lines(source: &FontSource, scale: f64) -> (f64, Option<f64>) {
    let metric = |key| number(source.font_info.get(key)).map(|value| value * scale);
    let ascender = metric("openTypeVheaVertTypoAscender");
    let descender = metric("openTypeVheaVertTypoDescender");
    let span = if (ascender, descender) == (Some(0.), Some(0.)) { 1000. } else { ascender.unwrap_or(500.) - descender.unwrap_or(-500.) };
    let gap = span + metric("openTypeVheaVertTypoLineGap").unwrap_or(0.) - 1000.;
    let described = has_vertical_metrics(source);
    let space = source
        .glyphs
        .values()
        .find(|glyph| glyph.unicodes.contains(&' '))
        .filter(|space| described || space.height > 0. || has_own_vertical_metrics(space));
    (gap, space.map(|space| space.height * scale))
}

/// Whether the font information of `source` describes vertical lines, so that the height of every glyph is its advance.
fn has_vertical_metrics(source: &FontSource) -> bool {
    ["openTypeVheaVertTypoAscender", "openTypeVheaVertTypoDescender", "openTypeVheaVertTypoLineGap"]
        .into_iter()
        .any(|key| number(source.font_info.get(key)).is_some())
}

/// Whether `glyph` has a vertical origin of its own. Its height is the vertical advance, including zero.
fn has_own_vertical_metrics(glyph: &Glyph) -> bool {
    number(glyph.lib.get("public.verticalOrigin")).is_some()
}

fn ascender(source: &FontSource, scale: f64) -> f64 {
    number(source.font_info.get("ascender")).map_or(800., |value| value * scale)
}

fn read_glyph<'a>(source: &'a FontSource, name: &'a str, character: Option<char>, scale: f64, elements: &mut usize) -> Result<Chosen<'a>, String> {
    vectorcraft_doc::cancel::check().map_err(|error| error.to_string())?;
    let mut chosen = Chosen { character, name, path: BezPath::new(), bounds: Rect::ZERO, advance: 0, vertical: None, composed: false };
    let label = chosen.label();
    let glyph = source.glyphs.get(name).ok_or_else(|| format!("The font source has no glyph of this name.\n{name}"))?;
    let mut path = BezPath::new();
    append_outline(source, glyph, Affine::scale(scale), &mut path).map_err(|error| format!("{error}\n{label}"))?;
    *elements += path.elements().len();
    if *elements > MAX_IMPORT_ELEMENTS {
        return Err("Import fewer or simpler glyphs.".into());
    }
    (chosen.path, _) = visible_contours(&path);
    let bounds = chosen.path.bounding_box();
    if !bounds.is_finite() || bounds.is_zero_area() || !crate::font_design::has_fill(&chosen.path)? {
        return Err(format!("The font has no outline for this glyph.\n{label}"));
    }
    chosen.bounds = bounds;
    let advance = (glyph.width * scale).round();
    let most = *UNITS.end();
    if !UNITS.contains(&advance) || bounds.x0 < -most || bounds.x1 > most || bounds.width() + 40. > most {
        return Err(format!("The imported glyph exceeds the editor's coordinate limit.\n{label}"));
    }
    chosen.advance = advance as u16;
    if has_vertical_metrics(source) || has_own_vertical_metrics(glyph) {
        // A glyph without an origin of its own starts at the ascender.
        let origin = number(glyph.lib.get("public.verticalOrigin")).map_or_else(|| ascender(source, scale), |origin| origin * scale);
        chosen.vertical = Some(Vertical { advance: glyph.height * scale, origin });
    }
    Ok(chosen)
}

/// Adds the contours of `glyph` and of its components to `path`. The reader has bounded the nesting and the size of the
/// components.
fn append_outline(source: &FontSource, glyph: &Glyph, transform: Affine, path: &mut BezPath) -> Result<(), String> {
    for element in &glyph.outline {
        match element {
            OutlineElement::Contour(contour) => {
                let contour = transform * contour_path(contour)?;
                // A mirrored contour keeps its winding, so that it still adds to the contours it overlaps.
                if transform.determinant() < 0. {
                    path.extend(contour.reverse_subpaths());
                } else {
                    path.extend(contour);
                }
                if path.elements().len() > MAX_OUTLINE_ELEMENTS {
                    return Err("Import fewer or simpler glyphs.".into());
                }
            }
            OutlineElement::Component(component) => {
                let base = source.glyphs.get(&component.base).ok_or("The font source has no glyph for a component.")?;
                append_outline(source, base, transform * Affine::new(component.transform), path)?;
            }
            _ => return Err("The font source has an unsupported outline.".into()),
        }
    }
    Ok(())
}

/// A closed contour as a path. A single point draws nothing: older sources store anchors that way.
fn contour_path(contour: &Contour) -> Result<BezPath, String> {
    let points = &contour.points;
    let count = points.len();
    let at = |index: usize| {
        let point = &points[index % count];
        Point::new(point.x, point.y)
    };
    let mut path = BezPath::new();
    if count < 2 {
        return Ok(path);
    }
    if points[0].kind == PointKind::Move {
        return Err("Close every contour of this glyph in the font source.".into());
    }
    let Some(start) = points.iter().position(|point| point.kind != PointKind::OffCurve) else {
        // A quadratic contour without an on-curve point starts halfway between two control points.
        path.move_to(at(count - 1).midpoint(at(0)));
        for index in 0..count {
            path.quad_to(at(index), at(index).midpoint(at(index + 1)));
        }
        path.close_path();
        return Ok(path);
    };
    path.move_to(at(start));
    let mut controls = Vec::new();
    for step in 1..=count {
        let to = at(start + step);
        let kind = points[(start + step) % count].kind;
        if kind == PointKind::OffCurve {
            controls.push(to);
            continue;
        }
        match (kind, controls.as_slice()) {
            (_, []) if step == count => {}
            (_, []) => path.line_to(to),
            (PointKind::Curve, &[first, second]) => path.curve_to(first, second, to),
            (PointKind::Curve | PointKind::QCurve, &[control]) => path.quad_to(control, to),
            (PointKind::QCurve, controls) => {
                for pair in controls.windows(2) {
                    path.quad_to(pair[0], pair[0].midpoint(pair[1]));
                }
                path.quad_to(controls[controls.len() - 1], to);
            }
            _ => return Err("The font source has an unsupported outline.".into()),
        }
        controls.clear();
    }
    path.close_path();
    Ok(path)
}

/// The component rules of the chosen characters whose glyphs only place other chosen characters. The other glyphs keep
/// their outlines. Adds the rules to those in `rules`.
fn compose(source: &FontSource, glyphs: &mut [Chosen<'_>], selected: &BTreeMap<&str, Vec<char>>, scale: f64, rules: &mut String) {
    let indices: BTreeMap<_, _> = glyphs.iter().enumerate().map(|(index, glyph)| (glyph.name, index)).collect();
    let mut order: Vec<_> = glyphs
        .iter()
        .enumerate()
        .filter_map(|(index, glyph)| {
            glyph.character?;
            let source_glyph = source.glyphs.get(glyph.name)?;
            if source_glyph.outline.len() > MAX_COMPONENTS {
                return None;
            }
            let depth = component_levels(source, source_glyph);
            (depth > 0 && depth <= MAX_COMPONENTS).then_some((depth, index))
        })
        .collect();
    // Check source recipes first, then save the rules in the original selection order.
    order.sort_unstable();
    let mut recipes: Vec<Option<(String, Rect)>> = vec![None; glyphs.len()];
    for (_, index) in order {
        let get_part = |name: &str| {
            let part = *indices.get(name)?;
            let glyph = &glyphs[part];
            let controls = recipes[part].as_ref().map_or_else(|| glyph.path.control_box(), |(_, controls)| *controls);
            Some((&glyph.path, glyph.bounds, controls))
        };
        recipes[index] = recipe(source, &glyphs[index], selected, get_part, scale);
    }
    for (glyph, recipe) in glyphs.iter_mut().zip(recipes) {
        let (Some(ch), Some((recipe, _))) = (glyph.character, recipe) else { continue };
        let rule = format!("{}={recipe}", rule_character(ch));
        let separator = if rules.is_empty() { "" } else { ", " };
        if rules.len() + separator.len() + rule.len() <= MAX_RULE_BYTES {
            rules.push_str(separator);
            rules.push_str(&rule);
            glyph.composed = true;
        }
    }
}

/// Returns a recipe and a box enclosing the control points of either the drawn or the composed outline.
fn recipe<'a>(
    source: &FontSource,
    chosen: &Chosen<'_>,
    selected: &BTreeMap<&str, Vec<char>>,
    get_part: impl Fn(&str) -> Option<(&'a BezPath, Rect, Rect)>,
    scale: f64,
) -> Option<(String, Rect)> {
    let glyph = source.glyphs.get(chosen.name)?;
    // A part can use either its recipe or its drawn outline if the recipe does not fit in the rules field.
    let mut controls = chosen.path.control_box();
    let mut parts = Vec::new();
    let mut outlines = Vec::new();
    for element in &glyph.outline {
        let OutlineElement::Component(component) = element else { return None };
        let [x_scale, xy_scale, yx_scale, y_scale, x, y] = component.transform;
        if [x_scale, xy_scale, yx_scale, y_scale] != [1., 0., 0., 1.] {
            return None;
        }
        let part = *selected.get(component.base.as_str())?.first()?;
        let (path, bounds, part_controls) = get_part(&component.base)?;
        let translation = Vec2::new(x * scale, y * scale);
        outlines.push((path, translation, bounds + translation));
        let offset = |value: f64| within(Some(value * scale), -16000. ..=16000.);
        let (x, y) = (offset(x)?, offset(y)?);
        controls = controls.union(part_controls + Vec2::new(f64::from(x), f64::from(y)));
        if parts.is_empty() {
            let advance = |glyph: &Glyph| (glyph.width * scale).round();
            let first = advance(source.glyphs.get(&component.base)?);
            if first != advance(glyph) || first <= 0. {
                return None;
            }
        }
        let part = rule_character(part);
        parts.push(if (x, y) == (0, 0) { part } else { format!("{part}@{x}:{y}") });
    }
    if [controls.x0, controls.y0, controls.x1, controls.y1].into_iter().any(|edge| !UNITS.contains(&edge.abs())) {
        return None;
    }
    crate::font_formats::cff_glyph(&chosen.path, chosen.advance, 0).ok()?;
    let overlaps =
        outlines.iter().enumerate().any(|(i, (_, _, bounds))| outlines[..i].iter().any(|(_, _, other)| bounds.intersect(*other).area() > 0.));
    if overlaps {
        let mut paths = vec![PathData::from_bezpath(&chosen.path)];
        paths.extend(outlines.into_iter().map(|(path, translation, _)| PathData::from_bezpath(&(Affine::translate(translation) * path))));
        let fills: Vec<_> = paths.iter().map(|path| (path, FillRule::NonZero)).collect();
        let difference = craft_pathops::try_boolean_n(&fills, |inside| inside.contains(&0) != inside.iter().any(|&index| index != 0)).ok()?;
        // Allow up to one square font unit at 1,000 units per em.
        let area = difference.to_bezpath().area().abs();
        if !area.is_finite() || area > 1. {
            return None;
        }
    }
    Some((parts.join("+"), controls))
}

/// The most components between `glyph` and an outline. The reader has bounded the component references.
fn component_levels(source: &FontSource, glyph: &Glyph) -> usize {
    let levels = glyph.outline.iter().filter_map(|element| {
        let OutlineElement::Component(component) = element else { return None };
        Some(1 + source.glyphs.get(&component.base).map_or(0, |base| component_levels(source, base)))
    });
    levels.max().unwrap_or(0)
}

/// `ch` as a component rule names it. A code stands in for a character that the rules use themselves.
fn rule_character(ch: char) -> String {
    if ch.is_alphanumeric() { ch.to_string() } else { format!("\\u{{{:x}}}", u32::from(ch)) }
}

/// Gives `glyph` an artboard and draws it there. Returns the metrics to save for a drawn character. The artboard of a
/// named glyph is as wide as its advance.
fn place(sheet: &mut GlyphSheet, glyph: Chosen<'_>) -> Result<Option<(char, GlyphMetrics)>, String> {
    let Chosen { character, name, mut path, bounds, advance, vertical: _, composed } = glyph;
    let width = f64::from(advance);
    let Some(ch) = character else {
        if !(0. ..width).contains(&bounds.center().x) {
            return Err("Move the outline of this glyph inside its advance width in the font source.".into());
        }
        let rect = sheet.board(format!("glyph:{name}"), width, (-bounds.x0).max(0.), (bounds.x1 - width).max(0.));
        path.apply_affine(sheet.font_to_artboard(rect, 0.));
        let drawn = sheet.draw(rect, path)?;
        crate::font_formats::cff_glyph(&drawn, advance, 0)?;
        return Ok(None);
    };
    let board = format!("U+{:04X}", u32::from(ch));
    if composed {
        sheet.board(board, width.max(80.), 0., 0.);
        return Ok(None);
    }
    // A whole number of units keeps whole coordinates whole.
    let shift = 20. - bounds.x0.floor();
    let rect = sheet.board(board, (bounds.x1 + shift + 20.).max(80.), 0., 0.);
    path.apply_affine(sheet.font_to_artboard(rect, shift));
    let drawn = sheet.draw(rect, path)?;
    let shift = shift as i32;
    let left = i32::from(crate::font_formats::cubic_bounds(&drawn)?.x_min) - shift;
    crate::font_formats::cff_glyph(&drawn, advance, -shift)?;
    let left_bearing = i16::try_from(left).map_err(|_| "The imported glyph exceeds the editor's coordinate limit.")?;
    Ok(Some((ch, GlyphMetrics { advance, left_bearing })))
}

/// The chosen characters in a kerning group, by the key of the group.
struct Group {
    characters: BTreeSet<char>,
    /// The name of the kerning class that stands for the group. `None` turns its kerning into individual pairs.
    class: Option<String>,
}

/// The kerning groups of one side. `slots` is how many classes that side has room for.
fn kerning_groups<'a>(source: &'a FontSource, selected: &BTreeMap<&str, Vec<char>>, prefix: &str, slots: usize) -> BTreeMap<&'a str, Group> {
    let mut groups = BTreeMap::new();
    for (key, members) in &source.groups {
        let Some(name) = key.strip_prefix(prefix) else { continue };
        let characters: BTreeSet<char> = members.iter().filter_map(|member| selected.get(member.as_str())).flatten().copied().collect();
        let usable = !name.is_empty()
            && name.trim() == name
            && name.chars().count() <= MAX_CLASS_NAME
            && !name.chars().any(|ch| ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}'));
        if !characters.is_empty() {
            groups.insert(key.as_str(), Group { characters, class: usable.then(|| name.to_owned()) });
        }
    }
    // Classes with several chosen characters get the slots first, then the others, both in key order.
    let mut free = slots;
    for several in [true, false] {
        for group in groups.values_mut().filter(|group| group.class.is_some() && (group.characters.len() >= 2) == several) {
            match free.checked_sub(1) {
                Some(rest) => free = rest,
                None => group.class = None,
            }
        }
    }
    groups
}

/// The individual pairs and the kerning classes of the chosen characters, for a drawing that already has the classes
/// `taken`.
fn kerning(
    source: &FontSource,
    selected: &BTreeMap<&str, Vec<char>>,
    scale: f64,
    taken: &KerningClasses,
) -> Result<(String, KerningClasses), String> {
    let slots = |classes: &[KerningClass]| MAX_CLASSES.saturating_sub(classes.len());
    let left = kerning_groups(source, selected, "public.kern1.", slots(&taken.left));
    let right = kerning_groups(source, selected, "public.kern2.", slots(&taken.right));
    let mut classes = KerningClasses { left: kerning_classes(&left), right: kerning_classes(&right), pairs: Vec::new() };
    // The amount of each pair with the rank of its rule: a pair of two glyphs comes before a glyph and a group, a group
    // and a glyph, and two groups.
    let mut pairs: BTreeMap<(char, char), (u8, i16)> = BTreeMap::new();
    for (first, seconds) in &source.kerning {
        let first_group = left.get(first.as_str());
        let firsts = members(first, first_group, selected);
        if firsts.is_empty() {
            continue;
        }
        for (second, value) in seconds {
            let second_group = right.get(second.as_str());
            let seconds = members(second, second_group, selected);
            if seconds.is_empty() {
                continue;
            }
            let amount = within(Some(value * scale), f64::from(i16::MIN)..=f64::from(i16::MAX))
                .ok_or_else(|| format!("The font source has a kerning value outside the supported range.\n{first} {second}"))?;
            if let (Some(left), Some(right)) = (first_group.and_then(|g| g.class.as_ref()), second_group.and_then(|g| g.class.as_ref())) {
                classes.pairs.push(PairAdjustment { left: left.clone(), right: right.clone(), amount });
                continue;
            }
            let rank = match (first_group, second_group) {
                (None, None) => 3,
                (None, Some(_)) => 2,
                (Some(_), None) => 1,
                (Some(_), Some(_)) => 0,
            };
            for &a in &firsts {
                for &b in &seconds {
                    let pair = pairs.entry((a, b)).or_insert((rank, amount));
                    if rank >= pair.0 {
                        *pair = (rank, amount);
                    }
                }
            }
        }
    }
    Ok((pairs.into_iter().map(|((a, b), (_, amount))| format!("{a}{b} {amount}")).collect::<Vec<_>>().join(", "), classes))
}

fn kerning_classes(groups: &BTreeMap<&str, Group>) -> Vec<KerningClass> {
    let class = |group: &Group| Some(KerningClass { name: group.class.clone()?, glyphs: group.characters.iter().map(char::to_string).collect() });
    groups.values().filter_map(class).collect()
}

/// The chosen characters that `key` of a kerning pair names: those of its group, or those of one glyph.
fn members(key: &str, group: Option<&Group>, selected: &BTreeMap<&str, Vec<char>>) -> Vec<char> {
    match group {
        Some(group) => group.characters.iter().copied().collect(),
        None => selected.get(key).cloned().unwrap_or_default(),
    }
}

/// `value` as a whole number of font units, or `None` outside `range`.
fn within(value: Option<f64>, range: RangeInclusive<f64>) -> Option<i16> {
    value.map(f64::round).filter(|value| range.contains(value)).map(|value| value as i16)
}

fn font_metrics(source: &FontSource, baseline: u16, scale: f64) -> crate::font_opentype::FontMetrics {
    let units = |keys: &[&str], range: RangeInclusive<f64>| {
        keys.iter().find_map(|key| within(number(source.font_info.get(*key)).map(|value| value * scale), range.clone()))
    };
    let use_typo = source
        .font_info
        .get("openTypeOS2Selection")
        .and_then(Value::as_array)
        .is_some_and(|selection| selection.iter().any(|bit| bit.as_int() == Some(7)));
    let (ascent_keys, descent_keys, gap_keys) = if use_typo {
        (
            ["openTypeOS2TypoAscender", "openTypeHheaAscender", "ascender"],
            ["openTypeOS2TypoDescender", "openTypeHheaDescender", "descender"],
            ["openTypeOS2TypoLineGap", "openTypeHheaLineGap"],
        )
    } else {
        (
            ["openTypeHheaAscender", "openTypeOS2TypoAscender", "ascender"],
            ["openTypeHheaDescender", "openTypeOS2TypoDescender", "descender"],
            ["openTypeHheaLineGap", "openTypeOS2TypoLineGap"],
        )
    };
    let baseline = baseline as i16;
    // The drawing gives the ascent and the descent of a font that has the same ones.
    let mut ascent = units(&ascent_keys, UNITS).filter(|value| *value != baseline);
    let mut descent = units(&descent_keys, -16000. ..=0.).filter(|value| *value != baseline - 1000);
    if ascent.unwrap_or(baseline) == descent.unwrap_or(baseline - 1000) {
        (ascent, descent) = (None, None);
    }
    let space = source.glyphs.values().find(|glyph| glyph.unicodes.contains(&' ')).and_then(|glyph| within(Some(glyph.width * scale), UNITS));
    let default = crate::font_opentype::FontMetrics::default();
    crate::font_opentype::FontMetrics {
        ascent,
        descent,
        line_gap: units(&gap_keys, UNITS).unwrap_or(default.line_gap),
        cap_height: units(&["capHeight"], 1. ..=16000.),
        x_height: units(&["xHeight"], 1. ..=16000.),
        space_advance: space.map_or(default.space_advance, |space| space as u16),
    }
}

fn style(info: &BTreeMap<String, Value>) -> Style {
    // The style map names the role in its own family, which can have other faces than the family of the drawing.
    let named = |key: &str| match info.get(key)?.as_str()?.to_ascii_lowercase().as_str() {
        "regular" => Some(Style::Regular),
        "italic" | "oblique" => Some(Style::Italic),
        "bold" => Some(Style::Bold),
        "bold italic" | "bold oblique" => Some(Style::BoldItalic),
        _ => None,
    };
    named("styleName").or_else(|| named("styleMapStyleName")).unwrap_or_else(|| {
        let italic = match info.get("styleName") {
            Some(value) => value
                .as_str()
                .and_then(|name| name.split_whitespace().next_back())
                .is_some_and(|word| word.eq_ignore_ascii_case("italic") || word.eq_ignore_ascii_case("oblique")),
            None => number(info.get("italicAngle")).is_some_and(|angle| angle != 0.),
        };
        if italic { Style::Italic } else { Style::Regular }
    })
}

/// The names and links of the source, without those that a font project cannot store.
fn metadata(info: &BTreeMap<String, Value>) -> FontMetadata {
    type Field = fn(&mut FontMetadata) -> &mut String;
    let fields: [(&str, Field); 9] = [
        ("copyright", |metadata| &mut metadata.copyright),
        ("trademark", |metadata| &mut metadata.trademark),
        ("openTypeNameManufacturer", |metadata| &mut metadata.manufacturer),
        ("openTypeNameDesigner", |metadata| &mut metadata.designer),
        ("openTypeNameDescription", |metadata| &mut metadata.description),
        ("openTypeNameManufacturerURL", |metadata| &mut metadata.vendor_url),
        ("openTypeNameDesignerURL", |metadata| &mut metadata.designer_url),
        ("openTypeNameLicense", |metadata| &mut metadata.license),
        ("openTypeNameLicenseURL", |metadata| &mut metadata.license_url),
    ];
    let mut metadata = FontMetadata::default();
    let mut set = |field: Field, value: String| {
        *field(&mut metadata) = value;
        if metadata.validate().is_err() {
            field(&mut metadata).clear();
        }
    };
    let version = |key: &str| info.get(key).and_then(Value::as_int);
    if let Some(major) = version("versionMajor") {
        let minor = version("versionMinor").unwrap_or(0);
        set(|metadata| &mut metadata.version, format!("{major}.{minor:03}"));
    }
    for (key, field) in fields {
        if let Some(value) = info.get(key).and_then(Value::as_str) {
            set(field, value.to_owned());
        }
    }
    let records = info.get("openTypeNameRecords").and_then(Value::as_array).unwrap_or_default();
    let mut tries = MAX_NAME_RECORDS;
    // A name in the basic encoding (1) counts only when the full Unicode encoding (10) does not have it.
    for encoding in [10, 1] {
        for name in records.iter().filter_map(|record| localized_name(record, encoding)).filter(LocalizedName::is_valid) {
            let known = metadata.localized_names.iter().any(|other| other.field == name.field && other.language == name.language);
            if known || tries == 0 {
                continue;
            }
            tries -= 1;
            // A name that does not fit in the font's name table is left out.
            let _ = metadata.set_localized_name(name);
        }
    }
    metadata
}

/// The name in an entry of `openTypeNameRecords`, when it is a Windows name in this encoding and a known language.
fn localized_name(record: &Value, encoding: u16) -> Option<LocalizedName> {
    let number = |key: &str| record.get(key).and_then(Value::as_int).and_then(|value| u16::try_from(value).ok());
    if number("platformID")? != 3 || number("encodingID")? != encoding {
        return None;
    }
    Some(LocalizedName {
        language: windows_language(number("languageID")?)?.to_owned(),
        field: LocalizedField::from_name_id(number("nameID")?)?,
        text: record.get("string")?.as_str()?.to_owned(),
    })
}
