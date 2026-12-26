use crate::cmd::{
    bad, fileio,
    newdoc::{side_error, side_in_range},
};
pub use crate::font_audit::{GlyphFilter, MasterCompatibility, MasterOutline, NamedOutlineIssue, OutlineAudit, OutlineIssue, outline_audit};
use crate::font_design::{GLYPH_LIMIT_ERROR, empty_glyph};
pub use crate::font_design::{Letters, MAX_MAPPED_GLYPHS, error_subject};
pub use crate::font_import::MAX_FONT_IMPORT_BYTES;
pub use crate::font_metadata::FontMetadata;
pub use crate::font_opentype::{Features, GlyphMetrics, Style, VariationSequence};
pub use craft_font_metrics::{Link as MetricLink, Links as MetricLinks, Metric};
use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Range, RangeInclusive};
use vectorcraft_doc::{ARTBOARD_GAP, Appearance, ArtboardSide, Document, Node, NodeKind, SymbolBoxes};
use write_fonts::tables::glyf::SimpleGlyph;

pub const KEY: &str = "vectorcraftFontDesign";
/// The shared feature-file codec accepts at most 2 MiB of source text.
pub const MAX_FONT_FEATURE_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_KERNING_PAIRS: usize = crate::font_design::MAX_PAIRS;
pub(crate) const GLYPH_ADVANCE_RANGE: RangeInclusive<f64> = 1.0..=16000.;
pub const ARTBOARD_NAME_MAPPING_GUIDANCE: &str = "Rename each glyph artboard to match its character in the sequence, then clear the character sequence and save font settings before adding a glyph artboard.";

pub fn validate(letters: &Letters, family: &str, pairs: &str) -> Result<(), String> {
    crate::font_design::validate_settings(letters, family, pairs)
}

pub fn kerning_pairs(input: &str) -> Result<Vec<(char, char, i16)>, String> {
    crate::font_design::parse_pairs(input)
}

pub fn group_kerning(mapped: &[(char, usize)], input: &str, left: &str, right: &str, adjustment: i16) -> Result<String, String> {
    let is_mapped = |ch: char| mapped.binary_search_by_key(&ch, |(key, _)| *key).is_ok();
    let groups = |text: &str| -> Result<Vec<char>, String> {
        let mut members = std::collections::BTreeSet::new();
        for ch in text.chars() {
            if ch.is_whitespace()
                || ch.is_control()
                || matches!(ch, '\u{fffe}' | '\u{ffff}')
                || !is_mapped(ch)
                || !members.insert(ch)
                || members.len() > 64
            {
                return Err("Enter up to 64 distinct mapped characters per kerning group.".into());
            }
        }
        if members.is_empty() {
            return Err("Enter characters in both kerning groups.".into());
        }
        Ok(members.into_iter().collect())
    };
    let (left, right) = (groups(left)?, groups(right)?);
    let mut pairs = std::collections::BTreeMap::new();
    for (a, b, delta) in kerning_pairs(input)? {
        if !is_mapped(a) || !is_mapped(b) {
            return Err("Correct unmapped kerning characters before editing groups.".into());
        }
        if pairs.insert((a, b), delta).is_some() {
            return Err("Correct duplicate kerning rules before editing groups.".into());
        }
    }
    let mut changed = false;
    for a in left {
        for &b in &right {
            changed |= pairs.insert((a, b), adjustment) != Some(adjustment);
            if pairs.len() > MAX_KERNING_PAIRS {
                return Err("Use at most 10,920 kerning pairs.".into());
            }
        }
    }
    if !changed {
        return Ok(input.to_owned());
    }
    Ok(pairs.into_iter().map(|((a, b), delta)| format!("{a}{b} {delta}")).collect::<Vec<_>>().join(", "))
}

fn artboard_character(name: &str) -> Result<Option<char>, String> {
    let name = name.trim();
    if let Some(code) = name.strip_prefix("U+") {
        return u32::from_str_radix(code, 16).ok().and_then(char::from_u32).map(Some).ok_or_else(|| "Invalid Unicode artboard name.".into());
    }
    Ok(name.chars().next().filter(|_| name.chars().count() == 1))
}

/// Artboards with an explicit `glyph:` name identify glyphs independently of the Unicode cmap.
/// Such glyphs can be reused by several variation sequences without creating nominal mappings.
pub fn named_glyph_artboards(doc: &Document) -> Result<BTreeMap<&str, usize>, String> {
    let mut glyphs = BTreeMap::new();
    for (index, board) in doc.artboards.iter().enumerate() {
        let Some(name) = board.name.trim().strip_prefix("glyph:") else { continue };
        let name = name.trim();
        if name.is_empty()
            || name.len() > 63
            || name.starts_with('.')
            || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
        {
            return Err(format!("Use a glyph name of 1 to 63 letters, digits, underscores or periods, starting without a period.\n{name}"));
        }
        if glyphs.insert(name, index).is_some() {
            return Err(format!("Multiple artboards use this glyph name.\n{name}"));
        }
    }
    if !glyphs.is_empty() {
        let nominal = glyph_artboards(doc, "")?;
        crate::font_design::validate_named_glyph_names(nominal.into_iter().map(|(character, _)| character), glyphs.keys().copied())?;
    }
    Ok(glyphs)
}
pub fn parse_variation_sequence(base: &str, selector: &str, target: &str) -> Result<VariationSequence, String> {
    let base = artboard_character(base)?.ok_or("Enter one base character or Unicode code point.")?;
    let selector = artboard_character(selector)?.ok_or("Enter one Unicode variation selector code point.")?;
    if craft_font_cmap::is_variation_selector(base) || !craft_font_cmap::is_variation_selector(selector) {
        return Err("Use a base character and a Unicode variation selector.".into());
    }
    let target = target.trim();
    Ok(VariationSequence { base, selector, glyph: (!target.is_empty()).then(|| target.to_owned()) })
}
fn require_glyph_character(character: char) -> Result<(), String> {
    if !supported_glyph(character) {
        return Err(format!("Use a supported character for each glyph artboard.\nU+{:04X}", u32::from(character)));
    }
    Ok(())
}

pub fn glyph_artboards(doc: &Document, sequence: &str) -> Result<Vec<(char, usize)>, String> {
    if !sequence.is_empty() && doc.artboards.iter().any(|board| board.name.trim().starts_with("glyph:")) {
        return Err(ARTBOARD_NAME_MAPPING_GUIDANCE.into());
    }
    if !sequence.is_empty() && sequence.chars().count() != doc.artboards.len() {
        return Err("Enter one character for each artboard, in artboard order.".into());
    }
    let mut chars = sequence.chars();
    let mut glyphs = std::collections::BTreeMap::new();
    for (index, board) in doc.artboards.iter().enumerate() {
        let character = if let Some(ch) = chars.next() {
            ch
        } else if let Some(ch) = artboard_character(&board.name)? {
            ch
        } else {
            continue;
        };
        require_glyph_character(character)?;
        if glyphs.insert(character, index).is_some() {
            return Err(format!("Multiple artboards map to this character.\n{character}"));
        }
    }
    Ok(glyphs.into_iter().collect())
}

pub(crate) fn assign_glyphs(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.assignFontGlyphs";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify glyph assignment options."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "indices" | "characters" | "useArtboardNames" | "autoSpace")) {
        return Err(bad(CMD, "Unknown glyph assignment option."));
    }
    if session.tool_editing() {
        return Err(bad(CMD, "Finish the current tool edit before assigning glyphs."));
    }
    let use_names = p
        .get("useArtboardNames")
        .map(|value| value.as_bool().ok_or_else(|| bad(CMD, "useArtboardNames must be a boolean.")))
        .transpose()?
        .unwrap_or(false);
    let requested_auto_space = p.get("autoSpace").map(|value| value.as_bool().ok_or_else(|| bad(CMD, "autoSpace must be a boolean."))).transpose()?;
    let doc = &session.doc()?.doc;
    let saved = doc.unknown.get(KEY);
    let settings = saved.map(|saved| serde_json::from_value::<Settings>(saved.clone()).map_err(|error| bad(CMD, error.to_string()))).transpose()?;
    let sequence = settings.as_ref().map_or("", |settings| settings.sequence.as_str());
    let converting = !sequence.is_empty();
    if converting && !use_names {
        return Err(bad(CMD, "Choose to replace the saved character sequence with artboard names."));
    }
    let raw = p.get("indices").and_then(Value::as_array).ok_or_else(|| bad(CMD, "Specify the artboards to assign."))?;
    let count = doc.artboards.len();
    let valid_previous_sequence = sequence.chars().count() == count;
    let indices = raw
        .iter()
        .map(|value| value.as_u64().and_then(|index| usize::try_from(index).ok()).filter(|&index| index < count))
        .collect::<Option<BTreeSet<_>>>()
        .filter(|indices| !indices.is_empty() && indices.len() == raw.len())
        .ok_or_else(|| bad(CMD, "Specify distinct artboard indices in this document."))?;
    let characters = p.get("characters").and_then(Value::as_str).ok_or_else(|| bad(CMD, "Enter the characters to assign."))?;
    if characters.chars().count() != indices.len() {
        return Err(bad(CMD, "Enter one character for each selected artboard."));
    }
    let mut assigned: BTreeMap<_, _> = indices.iter().copied().zip(characters.chars()).collect();
    if converting && indices.len() != count {
        if !valid_previous_sequence {
            return Err(bad(CMD, "Assign characters to every artboard when the saved sequence has a different length."));
        }
        for (index, ch) in sequence.chars().enumerate() {
            assigned.entry(index).or_insert(ch);
        }
    }
    let mut seen = BTreeSet::new();
    let mut edits = Vec::new();
    let mut mapped = Vec::new();
    let mut advance_checks = Vec::new();
    let mut previous_sequence = sequence.chars();
    for (index, board) in doc.artboards.iter().enumerate() {
        let original = artboard_character(&board.name);
        let previous =
            if converting { previous_sequence.next().filter(|_| valid_previous_sequence) } else { original.as_ref().ok().copied().flatten() };
        let proposed = match assigned.get(&index) {
            Some(&ch) => Some(ch),
            None => original.clone().map_err(|error| bad(CMD, error))?,
        };
        let Some(ch) = proposed else { continue };
        require_glyph_character(ch).map_err(|error| bad(CMD, error))?;
        if !seen.insert(ch) {
            return Err(bad(CMD, format!("Multiple artboards map to this character.\n{ch}")));
        }
        mapped.push((index, ch));
        let rename = original.ok().flatten() != Some(ch);
        if previous != Some(ch) || rename {
            advance_checks.push((index, ch));
        }
        if rename {
            edits.push((index, format!("U+{:04X}", u32::from(ch))));
        }
    }
    if seen.len() > MAX_MAPPED_GLYPHS {
        return Err(bad(CMD, GLYPH_LIMIT_ERROR));
    }
    let changed = converting || !edits.is_empty();
    // A typing session ends here as `session.edit` would end it, so that the checks below read the typed artwork.
    if changed && !session.previewing && crate::cmd::typing_in_progress(session) {
        crate::cmd::settle_interaction(session)?;
        if crate::cmd::typing_in_progress(session) {
            return Err(bad(CMD, "Finish typing before assigning glyphs."));
        }
        return assign_glyphs(session, p);
    }
    let renamed: Vec<_> = edits.iter().map(|(index, _)| *index).collect();
    let saved_auto_space = settings.as_ref().map(|settings| settings.auto_space);
    let auto_space = requested_auto_space.or(saved_auto_space).unwrap_or(false);
    // A changed assignment saves the requested spacing mode, which changes the advance of every mapped glyph.
    let switch_spacing = changed && saved_auto_space.is_some_and(|saved| saved != auto_space);
    let checks = if switch_spacing { &mapped } else { &advance_checks };
    let custom_metrics = |ch: char| settings.as_ref().is_some_and(|settings| settings.features.glyph_metrics.contains_key(&ch));
    if !auto_space {
        for &(index, ch) in checks {
            let bounds = doc.artboards[index].rect;
            if !custom_metrics(ch) && !GLYPH_ADVANCE_RANGE.contains(&rounded_advance(bounds.width(), bounds.height())) {
                return Err(bad(CMD, "Resize each glyph artboard with an out-of-range advance before assigning characters."));
            }
        }
    }
    let renamed_doc;
    let proposed: &Document = if edits.is_empty() {
        doc
    } else {
        let mut renamed = doc.as_ref().clone();
        for (index, name) in &edits {
            renamed.artboards[*index].name.clone_from(name);
        }
        renamed_doc = renamed;
        &renamed_doc
    };
    let proposed = proposed.without_edit_modes();
    let mut unchecked_glyphs = String::new();
    if changed && auto_space {
        let checked: BTreeSet<char> = checks.iter().map(|&(_, ch)| ch).collect();
        let (baseline, margin) = settings.as_ref().map_or((default_baseline(), default_margin()), |settings| (settings.baseline, settings.margin));
        let features = settings.as_ref().map(|settings| &settings.features).cloned().unwrap_or_default();
        unchecked_glyphs = check_fitted_advances(&proposed, baseline, margin, &features, &checked).map_err(|error| bad(CMD, error))?;
    }
    if let Some(settings) = &settings {
        // The same draft checks as `document.setFontSettings`, on the renamed artboards. Advances were checked above.
        let ArtboardMapping { mut letters, boards, .. } =
            map_artboards(&proposed, "", settings.baseline, true, OutlineUse::Output("ttf"), &settings.features).map_err(|error| bad(CMD, error))?;
        let saved_mode = if switch_spacing { auto_space } else { settings.auto_space };
        settings.features.validate_draft(&mut letters, saved_mode).map_err(|error| bad(CMD, error))?;
        // Carets are checked against each fixed glyph's artboard advance, as `document.setFontSettings` checks them.
        // The drafted letters keep their placeholder advances, so the width checks below stay limited to changed glyphs.
        let artboard_advances: BTreeMap<char, u16> = boards.iter().map(|&(ch, r, _)| (ch, rounded_advance(r.width(), r.height()) as u16)).collect();
        let custom = |ch: char| settings.features.glyph_metrics.contains_key(&ch);
        let fixed_advance = |ch: char| if custom(ch) { letters[&ch].1 } else { artboard_advances.get(&ch).copied().unwrap_or(letters[&ch].1) };
        validate_draft_carets(&letters, &settings.features, saved_mode, fixed_advance).map_err(|error| bad(CMD, error))?;
        crate::font_design::validate_settings(&letters, &settings.family, &settings.pairs).map_err(|error| bad(CMD, error))?;
    }
    if changed {
        session.edit("Assign Glyph Artboards", move |doc, _| {
            for (index, name) in edits {
                doc.artboards[index].name = name;
            }
            if let Some(saved) = doc.unknown.get_mut(KEY) {
                if converting {
                    saved["sequence"] = "".into();
                }
                if switch_spacing {
                    saved["autoSpace"] = auto_space.into();
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({"renamed": renamed, "changed": changed, "uncheckedGlyphs": unchecked_glyphs}))
}

#[derive(Default, serde::Serialize)]
pub struct Coverage {
    pub missing: Vec<char>,
    pub unsupported: Vec<char>,
}

fn supported_glyph(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}')
}

pub fn glyph_coverage(mapped: &[(char, usize)], sample: &str) -> Coverage {
    let mut seen = std::collections::BTreeSet::new();
    let mut coverage = Coverage::default();
    for ch in sample.chars().filter(|ch| seen.insert(*ch)) {
        if matches!(ch, ' ' | '\r' | '\n') {
            continue;
        }
        if !supported_glyph(ch) {
            coverage.unsupported.push(ch);
        } else if mapped.binary_search_by_key(&ch, |(key, _)| *key).is_err() {
            coverage.missing.push(ch);
        }
    }
    coverage
}

/// Built-in character sets for glyph coverage, by name, as inclusive first and last code points.
pub const CHARACTER_SETS: [(&str, &[(char, char)]); 6] = [
    ("Basic Latin", &[('A', 'Z'), ('a', 'z')]),
    ("Western European", &[('\u{C0}', '\u{D6}'), ('\u{D8}', '\u{F6}'), ('\u{F8}', '\u{FF}')]),
    ("Central European", &[('\u{100}', '\u{17F}')]),
    ("Greek", &[('\u{386}', '\u{386}'), ('\u{388}', '\u{38A}'), ('\u{38C}', '\u{38C}'), ('\u{38E}', '\u{3A1}'), ('\u{3A3}', '\u{3CE}')]),
    ("Cyrillic", &[('\u{400}', '\u{45F}')]),
    ("Digits", &[('0', '9')]),
];
pub const MAX_CUSTOM_CHARACTER_SETS: usize = 32;
const MAX_CHARACTER_SET_NAME: usize = 64;
const MAX_CHARACTER_SET_LENGTH: usize = 4096;
pub const MAX_ADDED_GLYPH_ARTBOARDS: usize = 1000;

/// The characters of the built-in set `name`, in code point order.
pub fn builtin_character_set(name: &str) -> Option<String> {
    CHARACTER_SETS.iter().find(|(set, _)| *set == name).map(|&(_, ranges)| set_characters(ranges))
}

fn set_characters(ranges: &[(char, char)]) -> String {
    ranges.iter().flat_map(|&(first, last)| first..=last).collect()
}

/// Checks the name and characters of a custom character set.
pub fn validate_character_set(name: &str, characters: &str) -> Result<(), String> {
    let count = name.chars().count();
    if name.trim() != name || !(1..=MAX_CHARACTER_SET_NAME).contains(&count) {
        return Err("Name each character set with 1 to 64 characters and no leading or trailing spaces.".into());
    }
    if CHARACTER_SETS.iter().any(|(builtin, _)| builtin.eq_ignore_ascii_case(name)) {
        return Err(format!("A built-in character set already uses this name.\n{name}"));
    }
    if !(1..=MAX_CHARACTER_SET_LENGTH).contains(&characters.chars().count()) {
        return Err(format!("Enter 1 to 4,096 characters for each character set.\n{name}"));
    }
    if !characters.chars().all(supported_glyph) {
        return Err(format!("Use only characters that can have glyph artboards in a character set.\n{name}"));
    }
    Ok(())
}

/// The saved custom sets that pass [`validate_character_set`].
fn saved_character_sets(doc: &Document) -> BTreeMap<String, String> {
    let mut sets: BTreeMap<String, String> = doc
        .unknown
        .get(KEY)
        .and_then(|settings| settings.get("characterSets"))
        .and_then(|sets| serde_json::from_value(sets.clone()).ok())
        .unwrap_or_default();
    sets.retain(|name, characters| validate_character_set(name, characters).is_ok());
    sets
}

/// The characters a command checks: `characters`, or the built-in or saved set `characterSet`.
fn requested_characters(doc: &Document, p: &Value, cmd: &'static str) -> crate::Result<String> {
    match (p.get("characters"), p.get("characterSet")) {
        (Some(characters), None) => characters.as_str().map(str::to_owned).ok_or_else(|| bad(cmd, "Enter characters to check.")),
        (None, Some(set)) => {
            let name = set.as_str().ok_or_else(|| bad(cmd, "The character set must be a name."))?;
            builtin_character_set(name)
                .or_else(|| saved_character_sets(doc).remove(name))
                .ok_or_else(|| bad(cmd, format!("Unknown character set: {name}")))
        }
        (Some(_), Some(_)) => Err(bad(cmd, "Pass characters or characterSet, not both.")),
        (None, None) => Err(bad(cmd, "Enter characters to check.")),
    }
}

pub(crate) fn coverage(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.fontCoverage";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify font coverage options."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "characters" | "characterSet" | "sequence")) {
        return Err(bad(CMD, "Unknown font coverage option."));
    }
    let doc = &session.doc()?.doc;
    let sequence = coverage_sequence(doc, p, CMD)?;
    let characters = requested_characters(doc, p, CMD)?;
    let mapped = glyph_artboards(doc, sequence).map_err(|error| bad(CMD, error))?;
    let summary = glyph_coverage(&mapped, &characters);
    let glyphs: Vec<_> = mapped.iter().map(|(ch, index)| json!({"character": ch, "index": index})).collect();
    Ok(json!({"glyphs": glyphs, "missing": summary.missing, "unsupported": summary.unsupported}))
}

fn coverage_sequence<'a>(doc: &'a Document, p: &'a Value, cmd: &'static str) -> crate::Result<&'a str> {
    Ok(p.get("sequence")
        .or_else(|| doc.unknown.get(KEY).and_then(|settings| settings.get("sequence")))
        .map(|value| value.as_str().ok_or_else(|| bad(cmd, "The character sequence must be text.")))
        .transpose()?
        .unwrap_or(""))
}

/// One row of the character set coverage report.
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct SetCoverage {
    pub name: String,
    pub custom: bool,
    /// Distinct supported characters in the set.
    pub total: usize,
    pub mapped: usize,
    pub missing: usize,
}

/// The distinct characters of a character list that cannot be glyphs, in order. Unlike sample
/// text, a list counts spaces and line breaks among them.
fn listed_unsupported(characters: &str) -> Vec<char> {
    let mut seen = BTreeSet::new();
    characters.chars().filter(|&ch| !supported_glyph(ch) && seen.insert(ch)).collect()
}

/// Coverage of every built-in set and then every valid custom set in `custom`, by name.
pub fn character_set_coverage(mapped: &[(char, usize)], custom: &BTreeMap<String, String>) -> Vec<SetCoverage> {
    let builtin = CHARACTER_SETS.iter().map(|&(name, ranges)| (name.to_owned(), false, set_characters(ranges)));
    let custom = custom
        .iter()
        .filter(|(name, characters)| validate_character_set(name, characters).is_ok())
        .map(|(name, characters)| (name.clone(), true, characters.clone()));
    builtin
        .chain(custom)
        .map(|(name, custom, characters)| {
            let total = characters.chars().collect::<BTreeSet<_>>().len();
            let missing = glyph_coverage(mapped, &characters).missing.len();
            SetCoverage { name, custom, total, mapped: total - missing, missing }
        })
        .collect()
}

pub(crate) fn set_coverage(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.fontCharacterSetCoverage";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify character set coverage options."))?;
    if options.keys().any(|key| key != "sequence") {
        return Err(bad(CMD, "Unknown character set coverage option."));
    }
    let doc = &session.doc()?.doc;
    let mapped = glyph_artboards(doc, coverage_sequence(doc, p, CMD)?).map_err(|error| bad(CMD, error))?;
    Ok(json!({"sets": character_set_coverage(&mapped, &saved_character_sets(doc))}))
}

pub(crate) fn add_glyph_artboards(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.addGlyphArtboards";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify the characters to add."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "characters" | "characterSet" | "autoSpace")) {
        return Err(bad(CMD, "Unknown glyph artboard option."));
    }
    let doc = &session.doc()?.doc;
    let characters = requested_characters(doc, p, CMD)?;
    let auto_space = glyph_auto_space(doc, p, CMD)?;
    let unsupported = listed_unsupported(&characters);
    let mut planned = plan_glyph_artboards(doc, &characters, auto_space)?;
    // Nothing to add is never an error, even on a drawing already past the glyph limit.
    if planned.is_empty() {
        return Ok(json!({"indices": [], "unsupported": unsupported}));
    }
    // A typing session ends here as `session.edit` would end it, so that the places avoid what was typed.
    if !session.previewing && crate::cmd::typing_in_progress(session) {
        crate::cmd::settle_interaction(session)?;
        planned = plan_glyph_artboards(&session.doc()?.doc, &characters, auto_space)?;
    }
    let indices = session.edit("Add Glyph Artboards", move |d, _| {
        let first = d.artboards.len();
        for mut board in planned {
            board.id = d.next_artboard_id();
            d.artboards.push(board);
        }
        Ok((first..d.artboards.len()).collect::<Vec<_>>())
    })?;
    Ok(json!({"indices": indices, "unsupported": unsupported}))
}

/// The artboards that map the characters of `characters` that no artboard maps yet, placed in order.
fn plan_glyph_artboards(doc: &Document, characters: &str, auto_space: bool) -> crate::Result<Vec<vectorcraft_doc::Artboard>> {
    const CMD: &str = "document.addGlyphArtboards";
    let mut scratch = doc.without_edit_modes().into_owned();
    require_saved_artboard_name_mapping(&scratch).map_err(|error| bad(CMD, error))?;
    let mut mapped = glyph_artboards(&scratch, "").map_err(|error| bad(CMD, error))?;
    let missing = glyph_coverage(&mapped, characters).missing;
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    if missing.len() > MAX_ADDED_GLYPH_ARTBOARDS {
        return Err(bad(CMD, "Add at most 1,000 glyph artboards at a time."));
    }
    if mapped.len() + missing.len() > MAX_MAPPED_GLYPHS {
        return Err(bad(CMD, GLYPH_LIMIT_ERROR));
    }
    let artwork_bounds = glyph_artwork_bounds(&scratch);
    let mut planned = Vec::with_capacity(missing.len());
    for &ch in &missing {
        // Each artboard is placed as document.addGlyphArtboard would place it after the ones before it.
        let source = glyph_source(&scratch, &mapped);
        let (x, y, width) = glyph_artboard_place(&scratch, source, &artwork_bounds, auto_space, CMD)?;
        let rect = Rect::new(x, y, x + width, y + source.height());
        // The commit below assigns ids; next_artboard_id would advance the counter the clone shares.
        let board = new_glyph_artboard(0, ch, rect);
        let at = mapped.partition_point(|&(glyph, _)| glyph < ch);
        mapped.insert(at, (ch, scratch.artboards.len()));
        scratch.artboards.push(board.clone());
        planned.push(board);
    }
    Ok(planned)
}

fn new_glyph_artboard(id: u32, ch: char, rect: Rect) -> vectorcraft_doc::Artboard {
    vectorcraft_doc::Artboard {
        id,
        name: format!("U+{:04X}", u32::from(ch)),
        rect,
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    }
}

/// Adding an artboard would leave a saved positional mapping one character short.
pub fn require_saved_artboard_name_mapping(doc: &Document) -> Result<(), &'static str> {
    let sequence = doc.unknown.get(KEY).and_then(|settings| settings.get("sequence"));
    sequence.is_none_or(|value| value.as_str() == Some("")).then_some(()).ok_or(ARTBOARD_NAME_MAPPING_GUIDANCE)
}

pub(crate) fn add_glyph_artboard(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.addGlyphArtboard";
    let mut chars = p.get("character").and_then(Value::as_str).unwrap_or_default().chars();
    let ch =
        chars.next().filter(|&ch| supported_glyph(ch) && chars.next().is_none()).ok_or_else(|| bad(CMD, "Enter one supported glyph character."))?;
    let doc = &session.doc()?.doc;
    let auto_space = glyph_auto_space(doc, p, CMD)?;
    let mut params = plan_glyph_artboard(doc, ch, auto_space)?;
    // A typing session ends here as artboard.new would end it, so that the place avoids what was typed.
    if !session.previewing && crate::cmd::typing_in_progress(session) {
        crate::cmd::settle_interaction(session)?;
        params = plan_glyph_artboard(&session.doc()?.doc, ch, auto_space)?;
    }
    crate::cmd::layer::artboard_new(session, &params)
}

fn glyph_auto_space(doc: &Document, p: &Value, cmd: &'static str) -> crate::Result<bool> {
    Ok(match p.get("autoSpace") {
        Some(value) => value.as_bool().ok_or_else(|| bad(cmd, "Auto Space must be a boolean."))?,
        None => doc.unknown.get(KEY).and_then(|settings| settings.get("autoSpace")).and_then(Value::as_bool).unwrap_or_default(),
    })
}

fn plan_glyph_artboard(doc: &Document, ch: char, auto_space: bool) -> crate::Result<Value> {
    const CMD: &str = "document.addGlyphArtboard";
    let doc = &*doc.without_edit_modes();
    require_saved_artboard_name_mapping(doc).map_err(|error| bad(CMD, error))?;
    let mapped = glyph_artboards(doc, "").map_err(|error| bad(CMD, error))?;
    if mapped.binary_search_by_key(&ch, |&(glyph, _)| glyph).is_ok() {
        return Err(bad(CMD, "An artboard already maps to this character."));
    }
    if mapped.len() >= MAX_MAPPED_GLYPHS {
        return Err(bad(CMD, GLYPH_LIMIT_ERROR));
    }
    let source = glyph_source(doc, &mapped);
    let (x, y, width) = glyph_artboard_place(doc, source, &glyph_artwork_bounds(doc), auto_space, CMD)?;
    let name = format!("U+{:04X}", u32::from(ch));
    Ok(json!({"name": name, "x": x, "y": y, "width": width, "height": source.height()}))
}

/// The artboard a new glyph copies its size from: the first mapped character in Unicode order, or the first artboard.
fn glyph_source(doc: &Document, mapped: &[(char, usize)]) -> Rect {
    let index = mapped.first().map_or(0, |&(_, index)| index);
    doc.artboards.get(index).map_or(Rect::new(0., 0., 612., 792.), |board| board.rect)
}

/// The top-left corner and width of a new glyph artboard copied from `source`.
fn glyph_artboard_place(
    doc: &Document,
    source: Rect,
    artwork_bounds: &[Rect],
    auto_space: bool,
    cmd: &'static str,
) -> crate::Result<(f64, f64, f64)> {
    let rect = glyph_artboard_room(doc, source, artwork_bounds)?;
    let width = glyph_copy_width(doc, source, rect, artwork_bounds);
    // Check the rectangle the artboard is stored with, which can round away from the requested size far from the origin.
    let stored = Rect::new(rect.x0, rect.y0, rect.x0 + width, rect.y0 + source.height());
    if !auto_space && !GLYPH_ADVANCE_RANGE.contains(&rounded_advance(stored.width(), stored.height())) {
        return Err(bad(cmd, "Resize the source glyph artboard or turn on Fit margins to visible outlines."));
    }
    Ok((rect.x0, rect.y0, width))
}

fn glyph_copy_width(doc: &Document, source: Rect, rect: Rect, artwork_bounds: &[Rect]) -> f64 {
    let source_width = source.width();
    let target = rounded_advance(source_width, source.height());
    let stored = rounded_advance(rect.width(), rect.height());
    if !GLYPH_ADVANCE_RANGE.contains(&target) || stored == target {
        return source_width;
    }
    let edge = if stored < target { rect.x1.next_up() } else { rect.x1.next_down() };
    let width = edge - rect.x0;
    // Check the rectangle reconstructed by artboard.new from the supplied width.
    let adjusted = Rect::new(rect.x0, rect.y0, rect.x0 + width, rect.y1);
    let adjusted_advance = rounded_advance(adjusted.width(), adjusted.height());
    if !side_in_range(width) || !side_in_range(adjusted.width()) || adjusted.x1 > doc.coord_limit() || adjusted_advance != target {
        return source_width;
    }
    if adjusted.x1 > rect.x1
        && (doc.artboards.iter().any(|board| adjusted.intersect(board.rect).size().min_side() > 0.)
            || artwork_bounds.iter().any(|&bounds| adjusted.intersect(bounds).size().min_side() > 0.))
    {
        return source_width;
    }
    width
}

fn glyph_artwork_bounds(doc: &Document) -> Vec<Rect> {
    let mut obstacles = Vec::new();
    let mut container_bounds = Vec::new();
    let limit = doc.coord_limit();
    let canvas = Rect::new(-limit, -limit, limit, limit);
    let symbols = doc.symbol_boxes();
    let sources = outline_sources(
        doc,
        &symbols,
        |node| {
            if has_visible_outline_effects(node) {
                container_bounds.extend(vectorcraft_render::painted_bounds_with(&symbols, node).filter(Rect::is_finite));
            }
        },
        |source, strokes| {
            let mut paint = source.node.visual_bounds_with(&symbols);
            for appearance in strokes {
                paint = craft_geom::union_opt(paint, source.node.painted_by_container(appearance, Some(&symbols)));
            }
            (source.bounds, paint)
        },
    );
    for (bounds, paint) in sources {
        if !bounds.is_finite() {
            continue;
        }
        let center = bounds.center();
        // A line can have a zero-area geometric box and still supply artwork to the glyph.
        let bounds = if bounds.is_zero_area() { bounds.inflate(0.01, 0.01) } else { bounds };
        obstacles.push(paint.filter(Rect::is_finite).map_or(bounds, |paint| bounds.union(paint)));
        // Export uses half-open bounds and a center can round to the right or bottom edge.
        if !bounds.contains(center) && canvas.contains(center) {
            obstacles.push(Rect::new(center.x, center.y, center.x.next_up(), center.y.next_up()));
        }
    }
    obstacles.extend(container_bounds);
    obstacles
}

fn glyph_artboard_room(doc: &Document, source: Rect, artwork_bounds: &[Rect]) -> crate::Result<Rect> {
    let (width, height) = (source.width(), source.height());
    if !side_in_range(width) || !side_in_range(height) {
        return Err(side_error("artboard.new", doc.units));
    }
    let at = |x, y| Rect::new(x, y, x + width, y + height);
    let mut obstacles: Vec<_> = doc.artboards.iter().map(|board| board.rect).collect();
    let limit = doc.coord_limit();
    let canvas = Rect::new(-limit, -limit, limit, limit);
    obstacles.extend_from_slice(artwork_bounds);
    let usable = |r: Rect| {
        r.x0 >= canvas.x0 && r.y0 >= canvas.y0 && r.x1 <= canvas.x1 && r.y1 <= canvas.y1 && side_in_range(r.width()) && side_in_range(r.height())
    };
    let right = doc.artboards.iter().map(|board| board.rect.x1).reduce(f64::max).unwrap_or(source.x1);
    let preferred = at(right + ARTBOARD_GAP, source.y0);
    if usable(preferred) && obstacles.iter().all(|r| !(preferred.x0 < r.x1 && preferred.x1 > r.x0 && preferred.y0 < r.y1 && preferred.y1 > r.y0)) {
        return Ok(preferred);
    }
    let pasteboard = if doc.artboards.is_empty() { artwork_bounds.iter().copied().reduce(|a, b| a.union(b)) } else { None };
    let neighbors = doc.artboards.iter().map(|board| board.rect).chain(pasteboard).flat_map(|r| {
        ArtboardSide::ALL.into_iter().map(move |side| match side {
            ArtboardSide::Bottom => at(r.x0, r.y1 + ARTBOARD_GAP),
            ArtboardSide::Left => at(r.x0 - width - ARTBOARD_GAP, r.y0),
            ArtboardSide::Top => at(r.x0, r.y0 - height - ARTBOARD_GAP),
            ArtboardSide::Right => at(r.x1 + ARTBOARD_GAP, r.y0),
        })
    });
    first_free_neighbor(&obstacles, neighbors.filter(|&r| usable(r)), width, height)
        .or_else(|| {
            // Look within one glyph size and the usual gap of the source before sweeping the canvas.
            let nearby = source.inflate(width + ARTBOARD_GAP, height + ARTBOARD_GAP).intersect(canvas);
            first_free_artboard_rect(&obstacles, nearby, width, height).or_else(|| first_free_artboard_rect(&obstacles, canvas, width, height))
        })
        .ok_or_else(|| crate::EngineError::Other("There is no room on the canvas for the glyph artboard.".into()))
}

fn first_free_neighbor(obstacles: &[Rect], candidates: impl Iterator<Item = Rect>, width: f64, height: f64) -> Option<Rect> {
    let mut candidates: Vec<_> = candidates.enumerate().collect();
    if candidates.is_empty() {
        return None;
    }
    // Sweep in x order, then choose the free slot with the earliest original position.
    candidates.sort_unstable_by(|(_, a), (_, b)| a.x0.total_cmp(&b.x0));
    let xs: Vec<_> = candidates.iter().map(|(_, r)| r.x0).collect();
    let mut ys: Vec<_> = candidates.iter().map(|(_, r)| r.y0).collect();
    ys.sort_unstable_by(f64::total_cmp);
    ys.dedup();
    let mut sweep = GlyphColumnSweep::new(obstacles, &xs, &ys, width, height);
    candidates
        .into_iter()
        .enumerate()
        .filter_map(|(column, (order, rect))| {
            let top = ys.partition_point(|&y| y < rect.y0);
            let coverage = sweep.advance(column);
            GlyphTopCoverage::is_clear(coverage, 0..ys.len(), top).then_some((order, rect))
        })
        .min_by_key(|&(order, _)| order)
        .map(|(_, rect)| rect)
}

#[derive(Clone, Copy, Default)]
struct GlyphTopCoverage {
    // Obstacles that cover this entire span and were counted at this node.
    count: usize,
    covered: bool,
}

impl GlyphTopCoverage {
    fn update(tree: &mut [Self], node: usize, span: Range<usize>, blocked: &Range<usize>, entering: bool) {
        let leaf = span.len() == 1;
        if blocked.start <= span.start && span.end <= blocked.end {
            if entering {
                tree[node].count += 1;
            } else {
                tree[node].count -= 1;
            }
        } else {
            let mid = span.start + span.len() / 2;
            if blocked.start < mid {
                Self::update(tree, node * 2, span.start..mid, blocked, entering);
            }
            if blocked.end > mid {
                Self::update(tree, node * 2 + 1, mid..span.end, blocked, entering);
            }
        }
        tree[node].covered = tree[node].count > 0 || (!leaf && tree[node * 2].covered && tree[node * 2 + 1].covered);
    }

    fn first_clear(tree: &[Self], mut span: Range<usize>) -> Option<usize> {
        if tree[1].covered {
            return None;
        }
        let mut node = 1;
        while span.len() > 1 {
            let mid = span.start + span.len() / 2;
            node *= 2;
            if tree[node].covered {
                node += 1;
                span.start = mid;
            } else {
                span.end = mid;
            }
        }
        Some(span.start)
    }

    fn is_clear(tree: &[Self], mut span: Range<usize>, top: usize) -> bool {
        let mut node = 1;
        while !tree[node].covered && span.len() > 1 {
            let mid = span.start + span.len() / 2;
            node *= 2;
            if top < mid {
                span.end = mid;
            } else {
                node += 1;
                span.start = mid;
            }
        }
        !tree[node].covered
    }
}

struct GlyphColumnSweep {
    events: std::iter::Peekable<std::vec::IntoIter<(usize, bool, Range<usize>)>>,
    tree: Vec<GlyphTopCoverage>,
    tops: usize,
}

impl GlyphColumnSweep {
    fn new(obstacles: &[Rect], xs: &[f64], ys: &[f64], width: f64, height: f64) -> Self {
        // Each obstacle blocks a contiguous range of tops for a contiguous range of columns.
        // The strict comparisons allow edge contact and exclude artwork centers on the far edge.
        let mut events = Vec::new();
        for r in obstacles {
            let enter = xs.partition_point(|x| x + width <= r.x0);
            let leave = xs.partition_point(|&x| x < r.x1);
            let top = ys.partition_point(|y| y + height <= r.y0);
            let bottom = ys.partition_point(|&y| y < r.y1);
            if enter < leave && top < bottom {
                events.push((enter, true, top..bottom));
                events.push((leave, false, top..bottom));
            }
        }
        events.sort_unstable_by_key(|&(column, _, _)| column);
        Self { events: events.into_iter().peekable(), tree: vec![GlyphTopCoverage::default(); 2 * ys.len().next_power_of_two()], tops: ys.len() }
    }

    fn advance(&mut self, column: usize) -> &[GlyphTopCoverage] {
        while let Some((_, entering, blocked)) = self.events.next_if(|&(at, _, _)| at == column) {
            GlyphTopCoverage::update(&mut self.tree, 1, 0..self.tops, &blocked, entering);
        }
        &self.tree
    }
}

fn glyph_span_lower_bound(min: f64, size: f64) -> f64 {
    if min >= 0. || min + size > min {
        return min;
    }
    // A side can round up when it reaches at least half the gap to the next float.
    // That gap never grows as negative starts approach zero, so binary search
    // the ordered bit patterns of their magnitudes.
    let (mut low, mut high) = (0, (-min).to_bits());
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let x = -f64::from_bits(mid);
        if x.next_up() - x <= 2. * size {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    -f64::from_bits(low)
}

fn first_free_artboard_rect(obstacles: &[Rect], area: Rect, width: f64, height: f64) -> Option<Rect> {
    // Sweep the area and obstacle ends, advancing each start past any rounding collapse.
    let candidates = |min, max, edge: fn(&Rect) -> f64, size| {
        let lower = glyph_span_lower_bound(min, size);
        let mut starts: Vec<_> = std::iter::once(lower)
            .chain(obstacles.iter().map(edge).filter(|&x| x > lower))
            // At a midpoint, rounding to even can collapse one start and advance the next.
            .map(|x| if x + size == x { x.next_up() } else { x })
            .filter(|&x| x + size <= max && side_in_range((x + size) - x))
            .collect();
        starts.sort_unstable_by(f64::total_cmp);
        starts.dedup();
        starts
    };
    let xs = candidates(area.x0, area.x1, |r| r.x1, width);
    let ys = candidates(area.y0, area.y1, |r| r.y1, height);
    if xs.is_empty() || ys.is_empty() {
        return None;
    }

    let mut sweep = GlyphColumnSweep::new(obstacles, &xs, &ys, width, height);
    xs.into_iter().enumerate().find_map(|(column, x)| {
        GlyphTopCoverage::first_clear(sweep.advance(column), 0..ys.len()).map(|i| Rect::new(x, ys[i], x + width, ys[i] + height))
    })
}

pub(crate) fn kerning_group(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.groupKerning";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify kerning group options."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "left" | "right" | "adjustment" | "pairs" | "sequence")) {
        return Err(bad(CMD, "Unknown kerning group option."));
    }
    let doc = &session.doc()?.doc;
    let text = |key| -> crate::Result<Option<&str>> {
        p.get(key)
            .or_else(|| doc.unknown.get(KEY).and_then(|settings| settings.get(key)))
            .map(|value| value.as_str().ok_or_else(|| bad(CMD, format!("{key} must be text."))))
            .transpose()
    };
    let mapped = glyph_artboards(doc, text("sequence")?.unwrap_or("")).map_err(|error| bad(CMD, error))?;
    let delta = p
        .get("adjustment")
        .and_then(Value::as_i64)
        .and_then(|n| i16::try_from(n).ok())
        .ok_or_else(|| bad(CMD, "Enter an integer adjustment from -32,768 to 32,767."))?;
    let result = group_kerning(&mapped, text("pairs")?.unwrap_or(""), text("left")?.unwrap_or(""), text("right")?.unwrap_or(""), delta)
        .map_err(|error| bad(CMD, error))?;
    Ok(json!({"pairs": result}))
}

struct Pen(tiny_skia::PathBuilder);
impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

pub(crate) fn proof_instance(
    face: &mut ttf_parser::Face<'_>,
    hb: &harfrust::FontRef<'_>,
    letters: &Letters,
    features: &Features,
) -> Result<harfrust::ShaperInstance, String> {
    let mut set_variation = |tag: &[u8; 4], value| {
        let tag = ttf_parser::Tag::from_bytes(tag);
        if !face.variation_axes().into_iter().any(|axis| axis.tag == tag) {
            return Err("A variation axis is missing.");
        }
        face.set_variation(tag, value).ok_or("A variation axis is missing.")
    };
    if !letters.plan.masters.is_empty() {
        let weight = f32::from(features.preview_weight);
        let weight = if (400. ..900.).contains(&weight) && weight > 400. {
            let coordinate = f32::from(crate::font_opentype::normalized_weight(features.preview_weight).to_bits());
            400. + (coordinate + 0.25) * 500. / 16384.
        } else {
            weight
        };
        set_variation(b"wght", weight)?;
    }
    if features.width_axis {
        set_variation(b"wdth", f32::from(features.preview_width))?;
    }
    if features.slant_axis {
        set_variation(b"slnt", f32::from(features.preview_slant))?;
    }
    // Use the outline parser's normalized coordinates in axis order for shaping, too.
    let coords = face.variation_coordinates().iter().map(|coord| harfrust::NormalizedCoord::from_bits(coord.get()));
    Ok(harfrust::ShaperInstance::from_coords(hb, coords))
}

/// A glyph [`shape_line`] places: its id, its pen position and vertical offset in font units, and
/// its color.
pub(crate) type Placed = (ttf_parser::GlyphId, f32, f32, vectorcraft_color::Paint);

/// A glyph [`shape_glyphs`] places: a [`Placed`] glyph with a color only where the font gives it one.
pub(crate) type Shaped = (ttf_parser::GlyphId, f32, f32, Option<vectorcraft_color::Paint>);

type ProofLayers<'a> = BTreeMap<u16, (char, &'a [(char, [u8; 3])])>;

/// The font-wide data shared by the shapers for a face's instances.
pub(crate) struct ShapeData<'a> {
    data: harfrust::ShaperData,
    layers: ProofLayers<'a>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static SHAPE_DATA_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> ShapeData<'a> {
    pub(crate) fn new(face: &ttf_parser::Face<'_>, hb: &harfrust::FontRef<'_>, letters: &'a Letters) -> Self {
        #[cfg(test)]
        SHAPE_DATA_BUILDS.set(SHAPE_DATA_BUILDS.get() + 1);
        Self { data: harfrust::ShaperData::new(hb), layers: proof_layers(letters, face) }
    }

    pub(crate) fn shaper<'b>(&'b self, hb: &harfrust::FontRef<'b>, instance: &'b harfrust::ShaperInstance) -> harfrust::Shaper<'b> {
        self.data.shaper(hb).instance(Some(instance)).build()
    }
}

/// The glyphs [`shape_glyphs`] places, with the glyphs the font gives no color in black, and the line's advance in font
/// units.
pub(crate) fn shape_line(
    face: &ttf_parser::Face<'_>,
    shaper: &harfrust::Shaper<'_>,
    data: &ShapeData<'_>,
    bidi: &unicode_bidi::BidiInfo<'_>,
    line: std::ops::Range<usize>,
    letters: &Letters,
    features: &Features,
) -> Result<(Vec<Placed>, f32), String> {
    let (glyphs, advance, _) = shape_glyphs(face, shaper, data, bidi, line, letters, features)?;
    let black = || vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    Ok((glyphs.into_iter().map(|(glyph, x, y, paint)| (glyph, x, y, paint.unwrap_or_else(black))).collect(), advance))
}

/// The glyphs in `line` shaped by `shaper`, in visual order, with each
/// color glyph replaced by its layers in the preview palette, and the line's advance in font units.
/// `bidi` holds the paragraph analysis of the text that contains the line.
/// An error names the part of the text the font has no glyph for. In a preview those parts take the font's box and are
/// the last value.
pub(crate) fn shape_glyphs(
    face: &ttf_parser::Face<'_>,
    shaper: &harfrust::Shaper<'_>,
    data: &ShapeData<'_>,
    bidi: &unicode_bidi::BidiInfo<'_>,
    line: std::ops::Range<usize>,
    letters: &Letters,
    features: &Features,
) -> Result<(Vec<Shaped>, f32, String), String> {
    let mut positions = Vec::new();
    let mut missing = String::new();
    let x = shape_runs(face, shaper, bidi, line, features, |placement| {
        if letters.stand_ins.is_none() {
            placement.check()?;
        } else if placement.glyph.0 == 0 {
            missing.push_str(placement.cluster);
        }
        let origin = placement.x as f32;
        let offset = placement.y as f32;
        if let Some((base, colors)) = data.layers.get(&placement.glyph.0) {
            for (index, &(layer, color)) in colors.iter().enumerate() {
                let paint = crate::font_gradients::proof_paint(letters, features.preview_palette, *base, index, layer, color);
                positions.push((face.glyph_index(layer).ok_or("A color layer is missing.")?, origin, offset, Some(paint)));
            }
        } else {
            positions.push((placement.glyph, origin, offset, None));
        }
        Ok(())
    })?;
    Ok((positions, x as f32, missing))
}

struct Placement<'a> {
    glyph: ttf_parser::GlyphId,
    cluster: &'a str,
    x: i32,
    y: i32,
    advance: i32,
    nominal_advance: u16,
    gap_before: i16,
}

impl Placement<'_> {
    /// An error names the part of the text the font has no glyph for.
    fn check(&self) -> Result<(), String> {
        if self.glyph.0 == 0 {
            return Err(format!("The font cannot display this part of the sample.\n{}", self.cluster));
        }
        Ok(())
    }
}

#[derive(Default)]
struct ProofMetrics(std::collections::BTreeMap<u32, i32>);

impl harfrust::font::FontFuncs for ProofMetrics {
    fn advance_width(&mut self, builtin: &harfrust::font::BuiltinFontFuncs<'_>, glyph: harfrust::GlyphId) -> i32 {
        let advance = builtin.advance_width(glyph);
        self.0.insert(glyph.to_u32(), advance);
        advance
    }
}

fn proof_layers<'a>(letters: &'a Letters, face: &ttf_parser::Face<'_>) -> ProofLayers<'a> {
    letters.plan.layers.iter().filter_map(|(ch, colors)| Some((face.glyph_index(*ch)?.0, (*ch, colors.as_slice())))).collect()
}

fn shape_proof(
    hb: &harfrust::FontRef<'_>,
    instance: &harfrust::ShaperInstance,
    sample: &str,
    face: &ttf_parser::Face<'_>,
    features: &Features,
    mut visit: impl FnMut(Placement<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let data = harfrust::ShaperData::new(hb);
    let shaper = data.shaper(hb).instance(Some(instance)).build();
    let text: String = sample.chars().take(80).collect();
    let bidi = unicode_bidi::BidiInfo::new(&text, None);
    let visit = |placement: Placement<'_>| {
        placement.check()?;
        visit(placement)
    };
    shape_runs(face, &shaper, &bidi, 0..text.len(), features, visit).map(|_| ())
}

/// Shape `line` of the text `bidi` analyzes with `shaper`, passing each glyph to `visit` in visual
/// order → the line's advance in font units. Glyph 0 is a part of the text the font has no glyph for.
fn shape_runs<'t>(
    face: &ttf_parser::Face<'_>,
    shaper: &harfrust::Shaper<'_>,
    bidi: &unicode_bidi::BidiInfo<'t>,
    line: std::ops::Range<usize>,
    features: &Features,
    mut visit: impl FnMut(Placement<'t>) -> Result<(), String>,
) -> Result<i32, String> {
    let mut x = 0;
    let text = bidi.text;
    for paragraph in &bidi.paragraphs {
        let range = line.start.max(paragraph.range.start)..line.end.min(paragraph.range.end);
        if range.is_empty() {
            continue;
        }
        let mut previous = None;
        let (levels, ranges) = bidi.visual_runs(paragraph, range);
        let runs = ranges.into_iter().flat_map(|r| {
            let rtl = levels[r.start].is_rtl();
            crate::font_opentype::script_runs(text, r, rtl).into_iter().enumerate()
        });
        for (index, range) in runs {
            if index == 0 {
                previous = None;
            }
            let run = &text[range.clone()];
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str(run);
            buffer.set_direction(if levels[range.start].is_rtl() { harfrust::Direction::RightToLeft } else { harfrust::Direction::LeftToRight });
            buffer.guess_segment_properties();
            let mut options = vec![harfrust::Feature::new(harfrust::Tag::new(b"salt"), u32::from(features.preview_alternate), ..)];
            options.extend(features.preview_features.iter().filter_map(|tag| {
                let bytes: &[u8; 4] = tag.as_bytes().try_into().ok()?;
                Some(harfrust::Feature::new(harfrust::Tag::new(bytes), 1, ..))
            }));
            let mut metrics = ProofMetrics::default();
            let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new().features(&options).font_funcs(Some(&mut metrics)));
            // Kerning between runs pairs spacing glyphs and skips positioned marks.
            let kerning_glyph = |glyph: &&harfrust::GlyphInfo| {
                face.tables().gdef.and_then(|gdef| gdef.glyph_class(ttf_parser::GlyphId(glyph.glyph_id as u16)))
                    != Some(ttf_parser::gdef::GlyphClass::Mark)
            };
            let first_spacing = shaped.glyph_infos().iter().position(|glyph| kerning_glyph(&glyph)).unwrap_or(0);
            let gap_before = if let (Some(left_id), Some(first)) = (previous, shaped.glyph_infos().get(first_spacing))
                && let Some(kern) = face.tables().kern.and_then(|k| k.subtables.into_iter().next())
                && let Some(amount) = kern.glyphs_kerning(left_id, ttf_parser::GlyphId(first.glyph_id as u16))
            {
                amount
            } else {
                0
            };
            x += i32::from(gap_before);
            previous = shaped.glyph_infos().iter().rfind(kerning_glyph).map(|g| ttf_parser::GlyphId(g.glyph_id as u16));
            for (index, (info, pos)) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()).enumerate() {
                let id = ttf_parser::GlyphId(info.glyph_id as u16);
                let end = shaped.glyph_infos().iter().map(|g| g.cluster).filter(|&offset| offset > info.cluster).min();
                let cluster = run.get(info.cluster as usize..end.map_or(run.len(), |n| n as usize)).unwrap_or(run);
                let nominal_advance = metrics
                    .0
                    .get(&info.glyph_id)
                    .and_then(|&width| u16::try_from(width).ok())
                    .or_else(|| face.glyph_hor_advance(id))
                    .ok_or("The glyph has no horizontal advance.")?;
                visit(Placement {
                    glyph: id,
                    cluster,
                    x: x + pos.x_offset,
                    y: pos.y_offset,
                    advance: pos.x_advance,
                    nominal_advance,
                    gap_before: if index == first_spacing { gap_before } else { 0 },
                })?;
                x += pos.x_advance;
            }
        }
    }
    Ok(x)
}

pub fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
    let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
    let instance = proof_instance(&mut face, &hb, letters, features)?;
    let data = ShapeData::new(&face, &hb, letters);
    let shaper = data.shaper(&hb, &instance);
    let mut image = tiny_skia::Pixmap::new(840, 180).ok_or("Cannot allocate the preview.")?;
    image.fill(tiny_skia::Color::WHITE);
    let text: String = sample.chars().take(80).collect();
    let bidi = unicode_bidi::BidiInfo::new(&text, None);
    let (positions, _) = shape_line(&face, &shaper, &data, &bidi, 0..text.len(), letters, features)?;
    let mut left = 0.0_f32;
    let bounds = face.global_bounding_box();
    let mut top = f32::from(bounds.y_max.max(face.ascender()));
    let mut bottom = f32::from(bounds.y_min.min(face.descender()));
    for (glyph, origin, offset, _) in &positions {
        if let Some(b) = face.glyph_bounding_box(*glyph) {
            left = left.min(*origin + f32::from(b.x_min));
            top = top.max(*offset + f32::from(b.y_max));
            bottom = bottom.min(*offset + f32::from(b.y_min));
        }
    }
    let scale = 140. / (top - bottom);
    if positions.iter().any(|(_, _, _, paint)| matches!(paint, vectorcraft_color::Paint::Gradient(_))) {
        return crate::font_gradients::render_proof(&face, positions, scale, left, top);
    }
    for (id, position, offset, paint) in positions {
        let vectorcraft_color::Paint::Solid { color, .. } = paint else { continue };
        let [r, g, b] = color.to_rgb_uncalibrated().map(|value| (value.clamp(0., 1.) * 255.).round() as u8);
        let x = 12. + (position - left) * scale;
        let baseline = 20. + (top - offset) * scale;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(id, &mut pen);
        if let Some(path) = pen.0.finish() {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(r, g, b, 255);
            image.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::from_row(scale, 0., 0., -scale, x, baseline), None);
        }
    }
    Ok(image)
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacingGlyph {
    pub line: usize,
    pub text: String,
    pub glyph_id: u16,
    pub origin: i32,
    pub advance: u16,
    pub shaped_advance: i32,
    pub gap_before: i16,
    pub left_bearing: i32,
    pub right_bearing: i32,
    pub estimated_bearings: bool,
}

fn filled_layer_bounds(face: &ttf_parser::Face<'_>, layer: ttf_parser::GlyphId) -> (Option<(i32, i32)>, bool) {
    let mut pen = Pen(tiny_skia::PathBuilder::new());
    face.outline_glyph(layer, &mut pen);
    let Some(path) = pen.0.finish() else { return (None, false) };
    let mut outline = BezPath::new();
    let point = |p: tiny_skia::Point| (f64::from(p.x), f64::from(p.y));
    for segment in path.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => outline.move_to(point(p)),
            tiny_skia::PathSegment::LineTo(p) => outline.line_to(point(p)),
            tiny_skia::PathSegment::QuadTo(a, p) => outline.quad_to(point(a), point(p)),
            tiny_skia::PathSegment::CubicTo(a, b, p) => outline.curve_to(point(a), point(b), point(p)),
            tiny_skia::PathSegment::Close => outline.close_path(),
        }
    }
    let outline = PathData::from_bezpath(&outline);
    let filled = craft_pathops::try_boolean_checked(
        &outline,
        FillRule::NonZero,
        &PathData::default(),
        FillRule::NonZero,
        craft_pathops::BoolOp::Union,
        0.00001,
    );
    let estimated = filled.is_err();
    let bounds = filled
        .as_ref()
        .unwrap_or(&outline)
        .bounds()
        .filter(|bounds| bounds.width() > 0. && bounds.height() > 0.)
        .map(|bounds| (bounds.x0.round() as i32, bounds.x1.round() as i32));
    (bounds, estimated)
}

pub fn spacing_proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<Vec<SpacingGlyph>, String> {
    let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
    let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
    let instance = proof_instance(&mut face, &hb, letters, features)?;
    let layers = proof_layers(letters, &face);
    let default_face =
        if face.is_variable() && face.tables().hvar.is_none() { Some(ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?) } else { None };
    let lines = proof_lines(sample, false)?;
    let mut rows = Vec::new();
    let mut layer_bounds = std::collections::BTreeMap::new();
    for (index, line) in lines.into_iter().enumerate() {
        shape_proof(&hb, &instance, line, &face, features, |placement| {
            let glyph = placement.glyph;
            let advance = placement.nominal_advance;
            let mut left = i32::from(face.glyph_hor_side_bearing(glyph).ok_or("The glyph has no left side bearing.")?);
            let bounds = face.glyph_bounding_box(glyph);
            if let (Some(bounds), Some(default)) = (bounds, default_face.as_ref().and_then(|face| face.glyph_bounding_box(glyph))) {
                left += i32::from(bounds.x_min) - i32::from(default.x_min);
            }
            let mut width = bounds.map_or(0, |b| i32::from(b.x_max) - i32::from(b.x_min));
            let mut estimated_bearings = false;
            if let Some((_, colors)) = layers.get(&glyph.0) {
                let mut visible = None::<(i32, i32)>;
                for (ch, _) in colors.iter() {
                    let layer = face.glyph_index(*ch).ok_or("A color layer is missing.")?;
                    let (bounds, estimated) = *layer_bounds.entry(layer.0).or_insert_with(|| filled_layer_bounds(&face, layer));
                    estimated_bearings |= estimated;
                    if let Some((left, right)) = bounds {
                        let (min, max) = visible.unwrap_or((left, right));
                        visible = Some((min.min(left), max.max(right)));
                    }
                }
                let (min, max) = visible.unwrap_or_default();
                left = min;
                width = max - left;
            }
            rows.push(SpacingGlyph {
                line: index + 1,
                text: placement.cluster.to_owned(),
                glyph_id: glyph.0,
                origin: placement.x,
                advance,
                shaped_advance: placement.advance,
                gap_before: placement.gap_before,
                left_bearing: left,
                right_bearing: i32::from(advance) - left - width,
                estimated_bearings,
            });
            Ok(())
        })?;
    }
    Ok(rows)
}

pub fn spacing_csv(rows: &[SpacingGlyph]) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut output = String::from(
        "\u{feff}Line,Text,Glyph ID,Origin,Advance,Shaped advance,Gap before,Left bearing,Right bearing,Code points,Estimated bearings\r\n",
    );
    for row in rows {
        let protected;
        let text = if row.text.trim_start().starts_with(['=', '+', '-', '@']) || row.text.starts_with(['\t', '\r', '\n']) {
            protected = format!("'{}", row.text);
            &protected
        } else {
            &row.text
        };
        let text = crate::cmd::csv_escape(text);
        let codes = row.text.chars().map(|ch| format!("U+{:04X}", u32::from(ch))).collect::<Vec<_>>().join(" ");
        let _ = write!(
            output,
            "{},{text},{},{},{},{},{},{},{},{codes},{}\r\n",
            row.line,
            row.glyph_id,
            row.origin,
            row.advance,
            row.shaped_advance,
            row.gap_before,
            row.left_bearing,
            row.right_bearing,
            row.estimated_bearings,
        );
    }
    output.into_bytes()
}

pub(crate) fn proof_lines(sample: &str, truncate_single_line: bool) -> Result<Vec<&str>, String> {
    let lines: Vec<_> = sample.split('\n').take(21).map(|line| line.trim_end_matches('\r')).collect();
    if truncate_single_line && lines.len() == 1 {
        return Ok(lines);
    }
    if lines.len() > 20 || lines.iter().any(|line| line.chars().take(81).count() > 80) {
        return Err("Use 1 to 20 proof lines of up to 80 characters each.".into());
    }
    Ok(lines)
}

/// Checks the PNG proof's sample limits before a save destination is chosen.
pub fn validate_png_sample(sample: &str) -> Result<(), String> {
    proof_lines(sample, true).map(|_| ())
}

/// Checks the web font package's sample limits before a save destination is chosen.
pub fn validate_web_sample(sample: &str) -> Result<(), String> {
    web_sample_lines(sample).map(|_| ())
}

/// The specimen's lines. A line ends at a line feed, a carriage return or both, as it does in the
/// HTML page.
fn web_sample_lines(sample: &str) -> Result<Vec<&str>, String> {
    let error = || "Use 1 to 20 proof lines of up to 80 characters each.".to_owned();
    let mut lines = Vec::new();
    let mut rest = sample;
    loop {
        if lines.len() == 20 {
            return Err(error());
        }
        let end = rest.find(['\r', '\n']);
        let line = &rest[..end.unwrap_or(rest.len())];
        if line.chars().take(81).count() > 80 {
            return Err(error());
        }
        lines.push(line);
        let Some(end) = end else { break };
        rest = &rest[end + if rest[end..].starts_with("\r\n") { 2 } else { 1 }..];
    }
    Ok(lines)
}

pub fn proof_sample(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    let lines = proof_lines(sample, true)?;
    if lines.len() == 1 {
        return proof(bytes, lines[0], letters, features);
    }
    let mut sheet = tiny_skia::Pixmap::new(840, 180 * lines.len() as u32).ok_or("Cannot allocate the proof sheet.")?;
    for (index, line) in lines.iter().enumerate() {
        let row = proof(bytes, line, letters, features)?;
        let start = index * row.data().len();
        sheet.data_mut()[start..start + row.data().len()].copy_from_slice(row.data());
    }
    Ok(sheet)
}

/// The files of a web font package: the WOFF2 and WOFF fonts, a CSS file whose `@font-face` rule
/// lists the WOFF2 file first and the WOFF file as its fallback, and an HTML specimen that sets
/// each sample line in the font. The specimen repeats the rule with both fonts embedded, so it
/// opens from a local folder without a web server. The sample takes 1 to 20 lines of up to 80
/// characters each.
pub fn web_package_files(letters: &Letters, family: &str, pairs: &str, sample: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let lines = web_sample_lines(sample)?;
    let crate::font_formats::WebFonts { ttf, woff2, woff } = crate::font_formats::web_fonts(letters, family, pairs)?;
    let family = family.trim();
    let style = letters.plan.style;
    let stem = crate::cmd::library::file_stem_for(&format!("{family}-{}", style.label().replace(' ', "")));
    let face = WebFace::read(&ttf, style.italic())?;
    let url = url_path(&stem);
    let name = css_string(family);
    let rule = |src: &str| {
        format!(
            "@font-face {{\n  font-family: {name};\n  src: {src};\n  font-weight: {};\n{}  font-style: {};\n  font-display: swap;\n}}\n",
            face.weight, face.stretch, face.style
        )
    };
    let css = rule(&format!("url(\"{url}.woff2\") format(\"woff2\"), url(\"{url}.woff\") format(\"woff\")"));
    let embedded = rule(&format!(
        "url(\"data:font/woff2;base64,{}\") format(\"woff2\"), url(\"data:font/woff;base64,{}\") format(\"woff\")",
        vectorcraft_format::base64_encode(&woff2),
        vectorcraft_format::base64_encode(&woff)
    ));
    let title = vectorcraft_svg::xml_escape(&format!("{family} {}", style.label()));
    let mut specimen = String::new();
    for line in lines {
        let text = if line.is_empty() { "&#160;".to_owned() } else { vectorcraft_svg::xml_escape(line) };
        specimen.push_str(&format!("<p dir=\"auto\">{text}</p>\n"));
    }
    let shown_style = if style.italic() { "italic" } else { "normal" };
    let html = format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title}</title>\n<style>\n{embedded}.specimen {{ font-family: {name}; font-weight: {}; font-style: {shown_style}; font-size: 48px; line-height: 1.25; }}\n.specimen p {{ margin: 0; white-space: pre-wrap; }}\n</style>\n</head>\n<body>\n<h1>{title}</h1>\n<div class=\"specimen\">\n{specimen}</div>\n</body>\n</html>\n",
        face.default_weight
    );
    Ok(vec![
        (format!("{stem}.woff2"), woff2),
        (format!("{stem}.woff"), woff),
        (format!("{stem}.css"), css.into_bytes()),
        (format!("{stem}.html"), html.into_bytes()),
    ])
}

/// The web font package as one ZIP archive.
pub fn web_package(letters: &Letters, family: &str, pairs: &str, sample: &str) -> Result<Vec<u8>, String> {
    fileio::zip::store(&web_package_files(letters, family, pairs, sample)?)
}

/// The `@font-face` descriptors of a compiled face. A variable face lists its weight, width and
/// slant axis ranges.
struct WebFace {
    weight: String,
    stretch: String,
    style: String,
    default_weight: u16,
}

impl WebFace {
    fn read(ttf: &[u8], italic: bool) -> Result<Self, String> {
        use skrifa::{MetadataProvider, raw::TableProvider};
        let font = skrifa::FontRef::new(ttf).map_err(|e| e.to_string())?;
        let default_weight = font.os2().map_err(|e| e.to_string())?.us_weight_class();
        let axes = font.axes();
        let range = |tag: &[u8; 4]| axes.iter().find(|axis| axis.tag() == skrifa::Tag::new(tag)).map(|axis| (axis.min_value(), axis.max_value()));
        let weight = range(b"wght").map_or_else(|| default_weight.to_string(), |(min, max)| format!("{min:.0} {max:.0}"));
        let stretch = range(b"wdth").map_or_else(String::new, |(min, max)| format!("  font-stretch: {min:.0}% {max:.0}%;\n"));
        // A negative slnt value leans to the right, which CSS writes as a positive oblique angle.
        let style = match range(b"slnt") {
            _ if italic => "italic".to_owned(),
            Some((min, max)) => format!("oblique {:.0}deg {:.0}deg", 0. - max, 0. - min),
            None => "normal".to_owned(),
        };
        Ok(Self { weight, stretch, style, default_weight })
    }
}

/// A CSS string. Quotes, backslashes, angle brackets and control characters are escaped, so the
/// string can also appear inside an HTML `style` element.
fn css_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '<' | '>' => out.push_str(&format!("\\{:x} ", u32::from(ch))),
            _ if ch.is_control() => out.push_str(&format!("\\{:x} ", u32::from(ch))),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// A relative URL path for a file name, with every byte outside the unreserved set percent-encoded.
fn url_path(name: &str) -> String {
    let mut out = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) family: String,
    #[serde(default)]
    pub(crate) features: Features,
    #[serde(default, rename = "autoSpace")]
    pub(crate) auto_space: bool,
    #[serde(default = "default_margin")]
    pub(crate) margin: u16,
    #[serde(default)]
    pub(crate) sequence: String,
    #[serde(default = "default_baseline")]
    pub(crate) baseline: u16,
    #[serde(default)]
    pub(crate) pairs: String,
    /// The record of Auto Space and Kern, in the form of `pairs`. A pair that is not here with the same value was set by
    /// hand, and one that only the record has was deleted.
    #[serde(default, rename = "autoKerning", skip_serializing_if = "String::is_empty")]
    pub(crate) auto_kerning: String,
    #[serde(default)]
    sample: String,
    #[serde(default, rename = "characterSets", skip_serializing_if = "BTreeMap::is_empty")]
    character_sets: BTreeMap<String, String>,
}

pub(crate) fn default_margin() -> u16 {
    50
}

pub(crate) fn default_baseline() -> u16 {
    800
}

pub(crate) fn save_settings(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    Ok(json!({"changed": save(session, p, "document.setFontSettings", "Save Font Settings")?}))
}

/// Checks the font settings `p` for `cmd` and saves them as the undo step `step`. → whether they changed.
pub(crate) fn save(session: &mut crate::Session, p: &Value, cmd: &str, step: &str) -> crate::Result<bool> {
    if !p.is_object() || p.get("features").is_some_and(|v| !v.is_object()) {
        return Err(bad(cmd, "Use objects for font settings and features."));
    }
    let settings: Settings = serde_json::from_value(p.clone()).map_err(|e| bad(cmd, e.to_string()))?;
    if settings.baseline > 1000 {
        return Err(bad(cmd, "Use an integer baseline from 0 to 1,000."));
    }
    if settings.margin > 500 {
        return Err(bad(cmd, "Use an integer margin from 0 to 500."));
    }
    if settings.character_sets.len() > MAX_CUSTOM_CHARACTER_SETS {
        return Err(bad(cmd, "Save at most 32 custom character sets."));
    }
    for (name, characters) in &settings.character_sets {
        validate_character_set(name, characters).map_err(|e| bad(cmd, e))?;
    }
    crate::font_auto_kern::parse_record(&settings.auto_kerning).map_err(|e| bad(cmd, format!("autoKerning: {e}")))?;
    let st = session.doc()?;
    let letters =
        validated_draft_letters(&st.doc, &settings.sequence, settings.baseline, settings.auto_space, &settings.features).map_err(|e| bad(cmd, e))?;
    crate::font_design::validate_settings(&letters, &settings.family, &settings.pairs).map_err(|e| bad(cmd, e))?;
    if st.doc.unknown.get(KEY).and_then(|saved| serde_json::from_value::<Settings>(saved.clone()).ok()).as_ref() == Some(&settings) {
        return Ok(false);
    }
    let value = serde_json::to_value(&settings).map_err(|e| bad(cmd, e.to_string()))?;
    session.edit(step, move |doc, _| {
        doc.unknown.insert(KEY.into(), value);
        Ok(())
    })?;
    Ok(true)
}

/// Checks ligature carets of drafted `letters` against `fixed_advance` of each glyph that is not fitted.
/// Fitted glyphs without custom metrics use the largest fitted advance.
fn validate_draft_carets(letters: &Letters, features: &Features, auto_space: bool, fixed_advance: impl Fn(char) -> u16) -> Result<(), String> {
    let attaches = |ch| letters.plan.anchors.attaches(ch);
    let first_source = crate::font_components::first_sources_until(&features.components, attaches)?;
    let fitted = |ch: char| auto_space && !features.glyph_metrics.contains_key(&ch);
    let advance = |ch: char| {
        let source = first_source(ch);
        if attaches(source) {
            return 0;
        }
        if fitted(source) { crate::font_spacing::MAX_AUTO_ADVANCE } else { fixed_advance(source) }
    };
    crate::font_opentype::validate_ligature_caret_bounds(letters, advance)
}

/// The mapped and named glyphs of `doc` without their outlines, checked as Save Settings checks them.
pub(crate) fn validated_draft_letters(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    features: &Features,
) -> Result<Letters, String> {
    let ArtboardMapping { mut letters, .. } =
        map_artboards(&doc.without_edit_modes(), sequence, baseline, auto_space, OutlineUse::Output("ttf"), features)?;
    features.validate_draft(&mut letters, auto_space)?;
    validate_draft_carets(&letters, features, auto_space, |ch| letters[&ch].1)?;
    Ok(letters)
}

/// Validate exchanged layout fields against the same mapped outlines as saved font settings.
fn validate_feature_exchange(doc: &Document, options: &FontOptions<'_>, features: &Features, pairs: &str) -> Result<(), String> {
    let letters = validated_draft_letters(doc, options.sequence, options.baseline, options.auto_space, features)?;
    crate::font_design::validate_layout_settings(&letters, pairs)
}

fn feature_source(p: &Value, cmd: &str) -> crate::Result<String> {
    let limit = MAX_FONT_FEATURE_FILE_BYTES;
    let bytes = match (p.get("source"), p.get("path"), p.get("name"), p.get("dataBase64")) {
        (Some(source), None, None, None) => {
            let source = source.as_str().filter(|s| s.len() <= limit).ok_or_else(|| bad(cmd, "Use feature-file text of at most 2 MiB."))?;
            return Ok(source.strip_prefix('\u{feff}').unwrap_or(source).to_owned());
        }
        (None, Some(path), None, None) => {
            let path = path.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(cmd, "Choose a feature file."))?;
            fileio::with_read_limit(limit, || fileio::read_file(path))?
        }
        (None, None, Some(name), Some(data)) if name.as_str().is_some_and(|s| !s.trim().is_empty()) => {
            let encoded =
                data.as_str().filter(|s| s.len() <= limit.div_ceil(3) * 4).ok_or_else(|| bad(cmd, "Choose a feature file of at most 2 MiB."))?;
            vectorcraft_format::base64_decode(encoded).filter(|b| b.len() <= limit).ok_or_else(|| bad(cmd, "Invalid feature file data."))?
        }
        _ => return Err(bad(cmd, "Supply feature text, a path, or a file name and its bytes.")),
    };
    let source = String::from_utf8(bytes).map_err(|_| bad(cmd, "Use a UTF-8 feature file."))?;
    Ok(source.strip_prefix('\u{feff}').unwrap_or(&source).to_owned())
}

/// Recalculates the linked values in a draft; saving remains an explicit operation.
pub(crate) fn update_linked_metrics(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.updateLinkedFontMetrics";
    let st = session.doc()?;
    let FontOptions { sequence, baseline, auto_space, margin, mut features, .. } = parse_font_options(p, st.doc.unknown.get(KEY), CMD, true, false)?;
    let doc = &st.doc;
    let update = (|| -> Result<Features, String> {
        // Initial numeric metrics use the same source contour and master selection as Set custom metrics.
        for &ch in features.glyph_metric_links.keys() {
            if !features.glyph_metrics.contains_key(&ch) {
                let glyphs = collect_for_metric_defaults(doc, sequence, baseline, auto_space, margin, &features, ch)?;
                let (outline, advance) = glyphs.get(&ch).ok_or("Enter one mapped character.")?;
                if outline.is_empty() {
                    return Err("Draw the glyph before linking its metrics.".into());
                }
                let left_bearing = features.default_bearing(&glyphs, ch)?;
                features.glyph_metrics.insert(ch, GlyphMetrics { advance: *advance, left_bearing });
            }
        }
        let format = if features.true_type_bearings == Some(false) { "otf" } else { "ttf" };
        let mut letters = collect_with_metrics(doc, sequence, baseline, auto_space, margin, &features, format)?;
        features.glyph_metrics = features.updated_linked_metrics(&letters)?;
        features.apply(&mut letters)?;
        Ok(features)
    })()
    .map_err(|error| bad(CMD, error))?;
    Ok(json!({"features": update}))
}

/// Returns a validated draft without saving it, as the Create Font rule editors do.
pub(crate) fn import_feature_file(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.importFontFeatures";
    let source = feature_source(p, CMD)?;
    let st = session.doc()?;
    let options = parse_font_options(p, st.doc.unknown.get(KEY), CMD, true, false)?;
    let mapped = glyph_artboards(&st.doc, options.sequence).map_err(|e| bad(CMD, e))?.into_iter().map(|(ch, _)| ch).collect();
    let fields = crate::font_feature_io::import(&source, &options.features, options.pairs, &mapped).map_err(|e| bad(CMD, e))?;
    validate_feature_exchange(&st.doc, &options, &fields.features, &fields.pairs).map_err(|e| bad(CMD, e))?;
    Ok(json!({"features": fields.features, "pairs": fields.pairs}))
}

pub(crate) fn check_feature_file_options(p: &Value) -> crate::Result<()> {
    const CMD: &str = "document.exportFontFeatures";
    let options = parse_font_options(p, None, CMD, true, false)?;
    check_font_option_syntax(&FontOptions { family: None, ..options }, CMD)
}

/// Exports the supported feature rules from the current draft or saved font settings.
pub(crate) fn export_feature_file(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.exportFontFeatures";
    let st = session.doc()?;
    let options = parse_font_options(p, st.doc.unknown.get(KEY), CMD, true, false)?;
    let mapped = glyph_artboards(&st.doc, options.sequence).map_err(|e| bad(CMD, e))?.into_iter().map(|(ch, _)| ch).collect();
    let source = crate::font_feature_io::export(&options.features, options.pairs, &mapped).map_err(|e| bad(CMD, e))?;
    validate_feature_exchange(&st.doc, &options, &options.features, options.pairs).map_err(|e| bad(CMD, e))?;
    let Some(path) = p.get("path") else {
        let bytes = source.len();
        return Ok(json!({"source": source, "bytes": bytes}));
    };
    let path = path.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(CMD, "Choose a feature file destination."))?;
    crate::file_access::check_write_unrecorded(path).map_err(crate::EngineError::Other)?;
    if session.documents().iter().flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()]).flatten().any(|open| fileio::same_file(open, path))
    {
        return Err(bad(CMD, "Choose a feature file destination other than an open drawing."));
    }
    for doc in session.documents() {
        fileio::check_not_lossy_overwrite(doc, path, p, CMD)?;
    }
    let result = fileio::write_or_return(Some(path), source.as_bytes(), json!({}))?;
    session.journal_query();
    Ok(result)
}

pub fn export(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<Vec<u8>, String> {
    crate::font_formats::export(letters, family, pairs, format)
}

pub use crate::font_formats::export_with_warnings;

pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    let result = output(session, p, "document.exportFont", false)?;
    if result.get("path").is_some() {
        session.journal_query();
    }
    Ok(result)
}

pub(crate) fn suggest(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    if session.tool_editing() {
        return Err(bad("document.suggestKerning", "Wait for the current edit to finish before suggesting kerning."));
    }
    output(session, p, "document.suggestKerning", true)
}

/// Whether `document.exportFont` writes `format`.
pub(crate) fn is_export_format(format: &str) -> bool {
    matches!(format, "ttf" | "otf" | "woff" | "woff2" | "svg" | "ufoz" | "png" | "csv" | "web")
}

/// Refuse an `acknowledgeLoss` that is not a boolean.
pub(crate) fn check_acknowledge_loss(p: &Value, cmd: &str) -> crate::Result<()> {
    if p.get("acknowledgeLoss").is_some_and(|v| !v.is_boolean()) {
        return Err(bad(cmd, "acknowledgeLoss must be a boolean."));
    }
    Ok(())
}

fn parse_export_format<'a>(p: &'a Value, cmd: &str, suggest: bool) -> crate::Result<&'a str> {
    let params = p.as_object().ok_or_else(|| bad(cmd, "Specify font export options."))?;
    for key in params.keys() {
        let allowed = match key.as_str() {
            "sequence" | "baseline" | "pairs" | "sample" | "autoSpace" | "margin" | "features" => true,
            "gap" => suggest,
            "family" | "format" | "path" | "acknowledgeLoss" => !suggest,
            _ => false,
        };
        if !allowed {
            return Err(bad(cmd, format!("Unknown font export option {key}.")));
        }
    }
    check_acknowledge_loss(p, cmd)?;
    if suggest {
        return Ok("");
    }
    let format = p.get("format").and_then(Value::as_str).filter(|v| !v.is_empty()).ok_or_else(|| bad(cmd, "Specify a font format."))?;
    if !is_export_format(format) {
        return Err(bad(cmd, "Unknown font format."));
    }
    if !matches!(format, "png" | "csv" | "web") && p.get("sample").is_some() {
        return Err(bad(cmd, "Only PNG proofs, CSV proofs and web font packages accept sample text."));
    }
    Ok(format)
}

/// Check the `document.exportFont` params that do not depend on the document: option names,
/// format, and the font settings given in `p`.
pub(crate) fn check_explicit_options(p: &Value) -> crate::Result<()> {
    const C: &str = "document.exportFont";
    let format = parse_export_format(p, C, false)?;
    let options = parse_font_options(p, None, C, false, matches!(format, "png" | "csv" | "web"))?;
    // The sample limits the export applies to an explicit sample.
    if (format == "csv" && p.get("sample").is_some()) || !options.sample.is_empty() {
        let checked = match format {
            "png" => validate_png_sample(options.sample),
            "csv" => proof_lines(options.sample, false).map(|_| ()),
            "web" => validate_web_sample(options.sample),
            _ => Ok(()),
        };
        checked.map_err(|e| bad(C, e))?;
    }
    check_font_option_syntax(&options, C)
}

/// Check the family name, kerning pair syntax, preview settings, italic angle and metadata without a glyph mapping.
pub(crate) fn check_font_option_syntax(options: &FontOptions<'_>, cmd: &str) -> crate::Result<()> {
    if let Some(family) = options.family {
        crate::font_design::validate_family(family).map_err(|e| bad(cmd, e))?;
    }
    crate::font_design::parse_pairs(options.pairs).map_err(|e| bad(cmd, e))?;
    options.features.validate_values().map_err(|e| bad(cmd, e))
}

/// Refuse a blank or non-text `path` that an `action.batch` step of `cmd` keeps, as the command does
/// when it runs. A `destinationFolder` with Override Export on replaces the path.
pub(crate) fn check_batch_path(batch: &Value, p: &Value, cmd: &str) -> crate::Result<()> {
    let replaced =
        batch.get("destinationFolder").and_then(Value::as_str).is_some() && batch.get("overrideExport").and_then(Value::as_bool).unwrap_or(true);
    match p.get("path") {
        Some(path) if !replaced && !path.as_str().is_some_and(|s| !s.trim().is_empty()) => Err(bad(cmd, "Specify a nonempty path.")),
        _ => Ok(()),
    }
}

/// Font settings read from a command's params, falling back to the document's saved settings.
pub(crate) struct FontOptions<'a> {
    pub(crate) family: Option<&'a str>,
    pub(crate) sequence: &'a str,
    pub(crate) pairs: &'a str,
    pub(crate) sample: &'a str,
    pub(crate) baseline: u16,
    pub(crate) auto_space: bool,
    pub(crate) margin: u16,
    pub(crate) features: Features,
}

/// Read font settings, using saved values only when a document supplies them.
pub(crate) fn parse_font_options<'a>(
    p: &'a Value,
    saved: Option<&'a Value>,
    cmd: &str,
    ignore_saved_null: bool,
    use_sample: bool,
) -> crate::Result<FontOptions<'a>> {
    let option = |key: &str| p.get(key).or_else(|| saved.and_then(|s| s.get(key)).filter(|v| !ignore_saved_null || !v.is_null()));
    let text = |key: &str| -> crate::Result<Option<&str>> {
        option(key).map(|v| v.as_str().ok_or_else(|| bad(cmd, format!("{key} must be text.")))).transpose()
    };
    let baseline = p
        .get("baseline")
        .or_else(|| saved.and_then(|s| s.get("baseline")).filter(|v| !v.is_null()))
        .map(|v| v.as_u64().filter(|n| *n <= 1000).ok_or_else(|| bad(cmd, "Use an integer baseline from 0 to 1,000.")))
        .transpose()?;
    let auto_space = option("autoSpace").map(|v| v.as_bool().ok_or_else(|| bad(cmd, "autoSpace must be a boolean."))).transpose()?.unwrap_or(false);
    let margin =
        option("margin").map(|v| v.as_u64().filter(|n| *n <= 500).ok_or_else(|| bad(cmd, "Use an integer margin from 0 to 500."))).transpose()?;
    if option("features").is_some_and(|v| !v.is_object()) {
        return Err(bad(cmd, "Use an object for font features."));
    }
    let features =
        option("features").map(|v| serde_json::from_value(v.clone()).map_err(|e| bad(cmd, e.to_string()))).transpose()?.unwrap_or_default();
    Ok(FontOptions {
        family: if cmd == "document.suggestKerning" { None } else { text("family")? },
        sequence: text("sequence")?.unwrap_or_default(),
        pairs: text("pairs")?.unwrap_or_default(),
        sample: if use_sample { text("sample")?.unwrap_or_default() } else { "" },
        baseline: baseline.map_or_else(default_baseline, |n| n as u16),
        auto_space,
        margin: margin.map_or_else(default_margin, |n| n as u16),
        features,
    })
}

fn output(session: &crate::Session, p: &Value, cmd: &'static str, suggest: bool) -> crate::Result<Value> {
    let format = parse_export_format(p, cmd, suggest)?;
    let st = session.doc()?;
    let saved = st.doc.unknown.get(KEY);
    let path = p.get("path").map(|v| v.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(cmd, "Specify a nonempty path."))).transpose()?;
    if let Some(dest) = path {
        crate::file_access::check_write_unrecorded(dest).map_err(crate::EngineError::Other)?;
        // A drawing saved under a new name keeps the file it was read from in `links_from`.
        if session
            .documents()
            .iter()
            .flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()])
            .flatten()
            .any(|path| fileio::same_file(path, dest))
        {
            return Err(bad(cmd, "Choose a font destination other than an open drawing."));
        }
        for doc in session.documents() {
            fileio::check_not_lossy_overwrite(doc, dest, p, cmd)?;
        }
    }
    let FontOptions { family, sequence, pairs, sample, baseline, auto_space, margin, mut features } =
        parse_font_options(p, saved, cmd, false, suggest || matches!(format, "png" | "csv" | "web"))?;
    if suggest && p.get("features").is_none() {
        // Saved metrics for characters a sequence override leaves unmapped do not
        // affect the outlines; suggestions list those characters as unmapped.
        let mapped: BTreeSet<char> = glyph_artboards(&st.doc, sequence).map_err(|e| bad(cmd, e))?.into_iter().map(|(ch, _)| ch).collect();
        features.glyph_metrics.retain(|ch, _| mapped.contains(ch));
    }
    if suggest {
        // Suggestions check the font metrics as Save Settings and export check them.
        features.font_metrics.validate(baseline as i16).map_err(|e| bad(cmd, e))?;
    }
    let requested: Option<String> = suggest.then(|| sample.chars().take(80).collect());
    let use_for = requested.as_deref().map_or(OutlineUse::Output(format), OutlineUse::Kerning);
    let mut letters = collect_outlines(&st.doc, sequence, baseline, auto_space, margin, use_for, &features).map_err(|e| bad(cmd, e))?;
    if suggest {
        let gap = p
            .get("gap")
            .map(|v| v.as_u64().filter(|n| *n <= 500).ok_or_else(|| bad(cmd, "Use an integer gap from 0 to 500.")))
            .transpose()?
            .unwrap_or(50);
        let default: String = letters.keys().take(80).collect();
        let sample = if sample.is_empty() { &default } else { sample };
        let sample: String = sample.chars().take(80).collect();
        features.apply_kerning_metrics(&mut letters, &sample).map_err(|e| bad(cmd, e))?;
        if sample.char_indices().any(|(i, _)| vectorcraft_text::char_is_rtl(&sample, None, i)) {
            return Err(bad(cmd, "Kerning suggestions require a left-to-right sample."));
        }
        let anchors = &letters.plan.anchors;
        // Positioned marks attach to their base, so kerning skips them.
        let spacing_sample: String = if anchors.positions_marks() {
            sample.chars().filter(|&ch| !letters.contains_key(&ch) || !anchors.is_mark(ch)).collect()
        } else {
            sample.clone()
        };
        validate(&letters, "Proof", pairs).map_err(|e| bad(cmd, e))?;
        let pairs = crate::font_spacing::suggest_pairs(&letters, &spacing_sample, pairs, gap as u16).map_err(|e| bad(cmd, e))?;
        validate(&letters, "Proof", &pairs).map_err(|e| bad(cmd, e))?;
        // Exported fonts give the nonbreaking space the space glyph, so neither counts as unmapped.
        let unmapped: String =
            sample.chars().take(80).filter(|ch| !matches!(ch, ' ' | '\u{a0}' | '\n' | '\r') && !letters.contains_key(ch)).collect();
        let count = crate::font_design::parse_pairs(&pairs).map_err(|e| bad(cmd, e))?.len();
        return Ok(json!({"pairs":pairs, "unmapped":unmapped, "atCapacity":count == crate::font_design::MAX_PAIRS}));
    }
    let family = family.ok_or_else(|| bad(cmd, "Specify a font family."))?;
    features.apply(&mut letters).map_err(|e| bad(cmd, e))?;
    let (bytes, warnings) = if matches!(format, "png" | "csv" | "web") {
        let default: String = letters.keys().take(80).collect();
        let sample = if (format == "csv" && p.get("sample").is_some()) || !sample.is_empty() { sample } else { &default };
        if format == "web" {
            let files = web_package_files(&letters, family, pairs, sample).map_err(|e| bad(cmd, e))?;
            let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
            let zip = fileio::zip::store(&files).map_err(|e| bad(cmd, e))?;
            return fileio::write_or_return(path, &zip, json!({"format":format,"glyphs":letters.len()+letters.named_glyphs.len(),"files":names}));
        }
        let ttf = export(&letters, family, pairs, "ttf").map_err(|e| bad(cmd, e))?;
        let bytes = if format == "csv" {
            spacing_csv(&spacing_proof(&ttf, sample, &letters, &features).map_err(|e| bad(cmd, e))?)
        } else {
            proof_sample(&ttf, sample, &letters, &features).map_err(|e| bad(cmd, e))?.encode_png().map_err(|e| bad(cmd, e.to_string()))?
        };
        (bytes, Vec::new())
    } else {
        export_with_warnings(&letters, family, pairs, format).map_err(|e| bad(cmd, e))?
    };
    let glyph_count = letters.len() + if format == "csv" { 0 } else { letters.named_glyphs.len() };
    let mut result = json!({"format":format,"glyphs":glyph_count});
    if !warnings.is_empty() {
        result["warnings"] = json!(warnings);
    }
    fileio::write_or_return(path, &bytes, result)
}

/// The saved family name and style of a drawing, or `None` when it has no saved font settings.
pub fn saved_family_style(doc: &Document) -> Option<(String, Style)> {
    let settings: Settings = serde_json::from_value(doc.unknown.get(KEY)?.clone()).ok()?;
    Some((settings.family.trim().to_owned(), settings.features.style))
}

/// Exports a drawing with its saved font settings, as `document.exportFont` does without overrides.
pub(crate) fn export_saved(doc: &Document, format: &str) -> Result<Vec<u8>, String> {
    let settings: Settings = doc
        .unknown
        .get(KEY)
        .and_then(|saved| serde_json::from_value(saved.clone()).ok())
        .ok_or("Save font settings in each drawing of the collection.")?;
    let mut letters = collect_outlines(
        doc,
        &settings.sequence,
        settings.baseline,
        settings.auto_space,
        settings.margin,
        OutlineUse::Output(format),
        &settings.features,
    )?;
    settings.features.apply(&mut letters)?;
    export(&letters, &settings.family, &settings.pairs, format)
}

/// Colors available for palette replacement, including authored gradient stops.
pub fn color_layer_palette_colors(doc: &Document, sequence: &str, baseline: u16, features: &Features) -> Result<Vec<(String, [u8; 3])>, String> {
    let wanted = crate::font_gradients::sources(&features.layers)?;
    let mut colors: BTreeMap<_, _> = features.layer_colors().into_iter().collect();
    if !wanted.is_empty() {
        let doc = &*doc.without_edit_modes();
        let boards: Vec<_> = glyph_artboards(doc, sequence)?
            .into_iter()
            .filter(|(ch, _)| wanted.contains(ch))
            .map(|(ch, index)| {
                let rect = doc.artboards[index].rect;
                (ch, rect, artboard_to_font(rect, baseline, 1000. / rect.height()))
            })
            .collect();
        let gradients = crate::font_gradients::collect(doc, &boards, &wanted)?;
        for source in wanted {
            let paint = gradients.get(&source).ok_or_else(|| format!("Draw a gradient on the layer artboard.\n{source}"))?;
            let mut stops = crate::font_gradients::colors(paint).peekable();
            if stops.peek().is_none() {
                return Err("A gradient layer needs color stops.".into());
            }
            for rgb @ [r, g, b] in stops {
                colors.insert(format!("{r:02X}{g:02X}{b:02X}"), rgb);
            }
        }
    }
    Ok(colors.into_iter().collect())
}
pub fn collect(doc: &Document, sequence: &str, baseline: u16) -> Result<Letters, String> {
    collect_spaced(doc, sequence, baseline, false, default_margin())
}

pub fn collect_spaced(doc: &Document, sequence: &str, baseline: u16, auto_space: bool, margin: u16) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::Output("ttf"), &Default::default())
}

/// Collects outlines using the requested export format and the stored bearing convention.
pub fn collect_with_metrics(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
    format: &str,
) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::Output(format), features)
}

/// Collects the initial values offered when a glyph first gets custom metrics.
pub fn collect_for_metric_defaults(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
    character: char,
) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::MetricDefaults(character), features)
}

/// Collects outlines for a preview: a mapped glyph that is not drawn yet gets a box in place of its drawing
/// ([`Letters::drawn`]). Artwork that an export cannot use is an error here too.
pub fn collect_for_preview(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::Preview, features)
}

#[derive(Clone, Copy)]
pub(crate) enum OutlineUse<'a> {
    Output(&'a str),
    /// A TrueType font that glyphs may still be missing from.
    Preview,
    Kerning(&'a str),
    MetricDefaults(char),
}

impl OutlineUse<'_> {
    /// Whether every mapped glyph goes into the font, and not only those of a sample or a single one.
    fn whole_font(self) -> bool {
        matches!(self, Self::Output(_) | Self::Preview)
    }
}

type GlyphBoard<K = char> = (K, craft_geom::Rect, Affine);

pub(crate) fn rounded_advance(width: f64, height: f64) -> f64 {
    (width * (1000. / height)).round()
}

struct ArtboardMapping {
    letters: Letters,
    boards: Vec<GlyphBoard>,
    named_boards: Vec<GlyphBoard<String>>,
    sampled: Option<String>,
    families: Vec<Vec<char>>,
    /// The weight family drawings a sample or a single glyph needs, kept when the mapping leaves them out.
    master_boards: Vec<GlyphBoard>,
}

/// The boards of every weight family linked to a glyph of `focus`. Families that share a glyph
/// choose their contours together, so a family linked through another one is collected too.
fn linked_master_boards(features: &Features, boards: &[GlyphBoard], focus: &str) -> Vec<GlyphBoard> {
    let mut linked: BTreeSet<_> = focus.chars().collect();
    let mut pending = features.weight_master_families();
    let family_glyphs: BTreeSet<char> = pending.iter().flatten().copied().collect();
    loop {
        let count = pending.len();
        pending.retain(|family| {
            if !family.iter().any(|ch| linked.contains(ch)) {
                return true;
            }
            linked.extend(family);
            false
        });
        if pending.len() == count {
            break;
        }
    }
    boards.iter().filter(|(ch, _, _)| linked.contains(ch) && family_glyphs.contains(ch)).copied().collect()
}

fn needs_shared_outline(base: char, sample: Option<&str>) -> bool {
    sample.is_none_or(|sample| sample.contains(base))
}

fn metric_origin_families(features: &Features, format: MetricOutline, sample: Option<&str>, auto_space: bool) -> Result<Vec<Vec<char>>, String> {
    if !matches!(format, MetricOutline::TrueType) || features.glyph_metrics.is_empty() {
        return Ok(Vec::new());
    }
    let masters = features.metric_masters()?;
    let mut families: Vec<Vec<_>> = masters.into_iter().map(|(base, sources)| std::iter::once(base).chain(sources).collect()).collect();
    let Some(sample) = sample else { return Ok(families) };
    if !auto_space {
        families.retain(|family| needs_shared_outline(family[0], Some(sample)));
        return Ok(families);
    }
    let mut needed: BTreeSet<_> = sample.chars().collect();
    let mut selected = Vec::new();
    loop {
        let count = selected.len();
        families.retain(|family| {
            if !family.iter().any(|ch| needed.contains(ch)) {
                return true;
            }
            needed.extend(family.iter().copied().filter(|ch| features.glyph_metrics.contains_key(ch)));
            selected.push(family.clone());
            false
        });
        if selected.len() == count {
            selected.sort_unstable_by_key(|family| family[0]);
            return Ok(selected);
        }
    }
}

pub(crate) fn artboard_to_font(rect: craft_geom::Rect, baseline: u16, scale: f64) -> Affine {
    Affine::new([scale, 0., 0., -scale, -rect.x0 * scale, rect.y0 * scale + f64::from(baseline)])
}

fn map_artboards(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    use_for: OutlineUse<'_>,
    features: &Features,
) -> Result<ArtboardMapping, String> {
    let sample = match use_for {
        OutlineUse::Kerning(sample) => Some(sample),
        _ => None,
    };
    let metric_defaults = matches!(use_for, OutlineUse::MetricDefaults(_));
    if baseline > 1000 {
        return Err("Use an integer baseline from 0 to 1,000.".into());
    }
    let mut letters = Letters {
        baseline: baseline as i16,
        glyphs: Default::default(),
        named_glyphs: Default::default(),
        plan: Default::default(),
        fitted_offsets: Default::default(),
        stand_ins: matches!(use_for, OutlineUse::Preview).then(Default::default),
    };
    let mut boards = Vec::new();
    let mut mapped = glyph_artboards(doc, sequence)?;
    mapped.sort_unstable_by_key(|(_, index)| *index);
    for (ch, index) in mapped {
        let r = doc.artboards[index].rect;
        let scale = 1000. / r.height();
        if !r.is_finite() || r.height() <= 0. || r.width() <= 0. || !scale.is_finite() {
            return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
        }
        let width = rounded_advance(r.width(), r.height());
        let advance = if auto_space {
            1
        } else if metric_defaults {
            width.clamp(1., 16000.) as u16
        } else {
            width as u16
        };
        letters.glyphs.insert(ch, (BezPath::new(), advance));
        boards.push((ch, r, artboard_to_font(r, baseline, scale)));
    }
    let mut named_boards = Vec::new();
    if use_for.whole_font() {
        let named = named_glyph_artboards(doc)?;
        if letters.len() + named.len() > MAX_MAPPED_GLYPHS {
            return Err(GLYPH_LIMIT_ERROR.into());
        }
        for (name, index) in named {
            let rect = doc.artboards[index].rect;
            let scale = 1000. / rect.height();
            let advance = rounded_advance(rect.width(), rect.height());
            if !rect.is_finite()
                || rect.height() <= 0.
                || rect.width() <= 0.
                || !scale.is_finite()
                || (!auto_space && !GLYPH_ADVANCE_RANGE.contains(&advance))
            {
                return Err(format!("The glyph artboard has an invalid size.\n{name}"));
            }
            letters.named_glyphs.insert(name.to_owned(), (BezPath::new(), if auto_space { 1 } else { advance as u16 }));
            named_boards.push((name.to_owned(), rect, artboard_to_font(rect, baseline, scale)));
        }
    }
    if boards.is_empty() && named_boards.is_empty() {
        return Err("Name each glyph artboard with a character or a code such as U+0041.".into());
    }
    let sampled = sample
        .map(|text| {
            let text: String = if text.is_empty() { letters.keys().take(80).collect() } else { text.to_owned() };
            let masters = if features.kerning_uses_true_type_outlines(&letters) { features.metric_masters()? } else { BTreeMap::new() };
            let (_, required) = features.kerning_outline_sources(&text, &masters)?;
            Ok::<_, String>(required.into_iter().collect::<String>())
        })
        .transpose()?;
    // A sample or a single glyph can leave out drawings that decide which contours a weight family exports.
    let focus = if let OutlineUse::MetricDefaults(character) = use_for { Some(character.to_string()) } else { sampled.clone() };
    let mut master_boards = focus.map(|focus| linked_master_boards(features, &boards, &focus)).unwrap_or_default();
    let format = MetricOutline::for_use(use_for, features.true_type_bearings != Some(false));
    let families = if let OutlineUse::MetricDefaults(character) = use_for {
        let masters = if matches!(format, MetricOutline::TrueType) { features.character_masters(character)? } else { None };
        boards.retain(|(ch, _, _)| *ch == character || masters.as_ref().is_some_and(|masters| masters.contains(ch)));
        masters.into_iter().map(|masters| std::iter::once(character).chain(masters).collect()).collect()
    } else {
        let mapped_sample = sampled.as_ref().map(|sample| sample.chars().filter(|ch| letters.contains_key(ch)).collect::<String>());
        metric_origin_families(features, format, mapped_sample.as_deref(), auto_space)?
    };
    if let Some(sampled) = &sampled {
        let helpers: BTreeSet<_> = families.iter().flatten().copied().collect();
        boards.retain(|(ch, _, _)| sampled.contains(*ch) || helpers.contains(ch));
        for (ch, (_, advance)) in &mut letters.glyphs {
            if !sampled.contains(*ch) {
                *advance = 1;
            }
        }
    }
    if master_boards.iter().all(|(ch, _, _)| boards.iter().any(|(kept, _, _)| kept == ch)) {
        master_boards.clear();
    }
    if !auto_space && !metric_defaults {
        for (ch, r, _) in &boards {
            if sampled.as_ref().is_none_or(|sample| sample.contains(*ch))
                && !features.glyph_metrics.contains_key(ch)
                && !GLYPH_ADVANCE_RANGE.contains(&rounded_advance(r.width(), r.height()))
            {
                return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
            }
        }
    }
    Ok(ArtboardMapping { letters, boards, named_boards, sampled, families, master_boards })
}

pub(crate) struct OutlineSource<'a> {
    pub(crate) bounds: Rect,
    pub(crate) rule: Option<FillRule>,
    pub(crate) node: &'a Node,
    pub(crate) clipped: bool,
    pub(crate) filled: bool,
}

#[cfg(test)]
thread_local! {
    static OUTLINE_PATH_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn outline_path(node: &Node) -> Option<BezPath> {
    #[cfg(test)]
    OUTLINE_PATH_BUILDS.set(OUTLINE_PATH_BUILDS.get() + 1);
    node.stroke_path()
}

fn has_outline_fill(node: &Node) -> bool {
    node.appearance.items.iter().any(|item| {
        let vectorcraft_doc::AppearanceItem::Fill(fill) = item else { return false };
        if !fill.visible || fill.opacity <= 0. || fill.paint.is_none() {
            return false;
        }
        let vectorcraft_color::Paint::Gradient(gradient) = &fill.paint else { return true };
        if gradient.gradient.kind == vectorcraft_color::GradientKind::Freeform
            && let Some(mesh) = &gradient.freeform
            && !mesh.points.is_empty()
        {
            return mesh.points.iter().any(|point| point.opacity > 0.);
        }
        gradient.gradient.stops.is_empty() || gradient.gradient.stops.iter().any(|stop| stop.opacity > 0.)
    })
}

fn has_unsupported_outline_appearance(node: &Node) -> bool {
    node.clips()
        || node.is_compound_shape()
        || node.extras().trace.is_some()
        || node.extras().mask.as_ref().is_some_and(|mask| !mask.disabled)
        || has_visible_outline_effects(node)
}

fn has_visible_outline_effects(node: &Node) -> bool {
    node.appearance.effects.iter().any(|effect| effect.visible)
        || node.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|effect| effect.visible))
}

/// Artwork export can assign to a glyph, including objects that would produce an export error.
pub(crate) fn outline_sources<'a, T>(
    doc: &'a Document,
    symbols: &'a SymbolBoxes<'_>,
    mut visit_container: impl FnMut(&'a Node) + 'a,
    mut map: impl FnMut(OutlineSource<'a>, &[&Appearance]) -> T + 'a,
) -> impl Iterator<Item = T> + 'a {
    let mut stack: Vec<_> = doc.layers.iter().map(|node| (node, false, 0)).collect();
    let mut strokes: Vec<&Appearance> = Vec::new();
    std::iter::from_fn(move || {
        while let Some((node, clipped, stroke_depth)) = stack.pop() {
            // Restore the enclosing strokes when the traversal moves to a sibling.
            strokes.truncate(stroke_depth);
            if !node.visible || node.opacity <= 0. || node.is_guide() || node.is_template() {
                continue;
            }
            let clipped = clipped || has_unsupported_outline_appearance(node);
            let filled = has_outline_fill(node);
            if matches!(&node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                visit_container(node);
                let stroked = node.appearance.has_drawn_stroke();
                if stroked {
                    strokes.push(&node.appearance);
                }
                let unsupported = clipped || filled || stroked;
                stack.extend(node.drawn_children().map(|child| (child, unsupported, strokes.len())));
                continue;
            }
            let Some(bounds) = node.geometric_bounds_with(symbols) else { continue };
            let rule = match &node.kind {
                NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => Some(*rule),
                _ => None,
            };
            if !clipped && rule.is_some() && !filled && !node.appearance.has_drawn_stroke() {
                continue;
            }
            return Some(map(OutlineSource { bounds, rule, node, clipped, filled }, &strokes));
        }
        None
    })
}

#[derive(Clone, Copy)]
enum MetricOutline {
    TrueType,
    Cff,
    Source,
}

impl MetricOutline {
    fn for_use(use_for: OutlineUse<'_>, point_bearing: bool) -> Self {
        match use_for {
            OutlineUse::Output("svg" | "ufoz") => Self::Source,
            OutlineUse::Output("otf") => Self::Cff,
            OutlineUse::Kerning(_) | OutlineUse::MetricDefaults(_) if !point_bearing => Self::Cff,
            _ => Self::TrueType,
        }
    }

    fn validate(
        self,
        path: &BezPath,
        bearing: i16,
        point_bearing: bool,
        true_type: impl FnOnce() -> Result<SimpleGlyph, String>,
    ) -> Result<(), String> {
        use crate::font_design::{outline, translate_glyph};
        use crate::font_formats::{cubic_bounds, cubic_outline_and_bounds, position_outline};

        let offset = |reference| i32::from(bearing) - i32::from(reference);
        match self {
            Self::TrueType => {
                let glyph = true_type()?;
                let reference = if point_bearing { glyph.bbox.x_min } else { cubic_bounds(path)?.x_min };
                translate_glyph(glyph, offset(reference))?;
            }
            Self::Cff => {
                let (rounded, bounds) = cubic_outline_and_bounds(path)?;
                let reference = if point_bearing { outline(path)?.bbox.x_min } else { bounds.x_min };
                position_outline(&rounded, offset(reference))?;
            }
            Self::Source => {
                let reference = if point_bearing { outline(path)?.bbox.x_min } else { cubic_bounds(path)?.x_min };
                position_outline(path, offset(reference))?;
            }
        }
        Ok(())
    }
}

fn family_origins_valid(
    family: &[char],
    paths: &[&BezPath],
    features: &Features,
    format: MetricOutline,
    sample: Option<&str>,
    required: bool,
) -> bool {
    // Optional families can influence kerning only if they can supply an export outline.
    if !required && paths[1..].iter().any(|master| !crate::font_design::matching_master_winding(paths[0], master)) {
        return false;
    }
    let point_bearing = features.true_type_bearings != Some(false);
    let check = |index: usize| {
        let ch = family[index];
        !required || (sample.is_none_or(|sample| sample.contains(ch)) && (index == 0 || features.glyph_metrics.contains_key(&ch)))
    };
    crate::font_design::selected_master_outlines(paths, check).is_ok_and(|outlines| {
        outlines.into_iter().all(|(index, glyph)| {
            features
                .glyph_metrics
                .get(&family[index])
                .is_none_or(|metric| format.validate(paths[index], metric.left_bearing, point_bearing, || Ok(glyph)).is_ok())
        })
    })
}

fn family_origins_to_restore(
    family: &[char],
    letters: &Letters,
    fitted: &BTreeMap<char, BezPath>,
    features: &Features,
    format: MetricOutline,
    sample: Option<&str>,
) -> Vec<char> {
    if !family.iter().any(|ch| fitted.contains_key(ch)) {
        return Vec::new();
    }
    let sources: Option<Vec<_>> = family.iter().map(|ch| letters.get(ch).map(|(path, _)| path)).collect();
    let Some(sources) = sources else { return Vec::new() };
    let paths: Vec<_> = family.iter().zip(&sources).map(|(ch, &source)| fitted.get(ch).unwrap_or(source)).collect();
    let required = needs_shared_outline(family[0], sample);
    let sampled = |ch| sample.is_none_or(|sample| sample.contains(ch));
    let valid = |paths: &[&BezPath]| family_origins_valid(family, paths, features, format, sample, required);
    // Roll back an optional family only if its source origins work together.
    if valid(&paths) || (!required && !valid(&sources)) {
        return Vec::new();
    }
    // Several fitted helpers can break conversion at once. Try restoring their
    // source outlines together before rolling back the sampled origins.
    let has_fitted_helpers = family.iter().any(|ch| !sampled(*ch) && fitted.contains_key(ch));
    let restore_helpers = required && has_fitted_helpers && {
        let paths: Vec<_> =
            family.iter().zip(paths).zip(&sources).map(|((&ch, fitted), &source)| if sampled(ch) { fitted } else { source }).collect();
        valid(&paths)
    };
    family.iter().copied().filter(|ch| fitted.contains_key(ch) && (!restore_helpers || !sampled(*ch))).collect()
}

fn apply_fitted_metric_origins(
    letters: &mut Letters,
    mut fitted: BTreeMap<char, BezPath>,
    features: &Features,
    format: MetricOutline,
    families: &[Vec<char>],
    sample: Option<&str>,
) {
    if fitted.is_empty() {
        return;
    }
    let mut groups = BTreeMap::<char, Vec<(usize, usize)>>::new();
    for (family_index, family) in families.iter().enumerate() {
        for (index, &ch) in family.iter().enumerate() {
            if fitted.contains_key(&ch) {
                groups.entry(ch).or_default().push((family_index, index));
            }
        }
    }

    let mut keep_source = Vec::new();
    let point_bearing = features.true_type_bearings != Some(false);
    // Required families must convert for kerning, which only positions sampled
    // glyphs. Optional families compare their origins against export.
    let sampled = |ch| sample.is_none_or(|sample| sample.contains(ch));
    for (&ch, candidate) in &fitted {
        let source = &letters[&ch].0;
        let bearing = features.glyph_metrics.get(&ch).map(|metric| metric.left_bearing);
        let contexts = groups.get(&ch).map_or(&[][..], Vec::as_slice);
        let check_standalone = sampled(ch) || contexts.iter().any(|&(family, _)| !needs_shared_outline(families[family][0], sample));
        let standalone_failed = check_standalone
            && bearing.is_some_and(|bearing| {
                let valid = |path| format.validate(path, bearing, point_bearing, || crate::font_design::outline(path)).is_ok();
                !contexts.iter().any(|(_, index)| *index == 0) && !valid(candidate) && valid(source)
            });
        if sampled(ch) && standalone_failed {
            keep_source.push(ch);
            continue;
        }
        let shared_failed = contexts.iter().any(|&(family_index, index)| {
            let family = &families[family_index];
            let required = needs_shared_outline(family[0], sample);
            let bearing = bearing.filter(|_| !required || sampled(ch));
            let outlines: Option<Vec<_>> =
                family.iter().map(|member| fitted.get(member).or_else(|| letters.get(member).map(|(path, _)| path))).collect();
            let Some(mut outlines) = outlines else { return false };
            let glyph_valid = |outlines: &[&BezPath]| {
                if let Some(bearing) = bearing {
                    format.validate(outlines[index], bearing, point_bearing, || crate::font_design::master_outline(outlines, index)).is_ok()
                } else if required {
                    // An unsampled helper contributes to subdivision without being placed.
                    crate::font_design::selected_master_outlines(outlines, |_| false).is_ok()
                } else {
                    crate::font_design::master_outline(outlines, index).is_ok()
                }
            };
            if (required || !standalone_failed) && glyph_valid(&outlines) {
                return false;
            }
            outlines[index] = source;
            if required { glyph_valid(&outlines) } else { family_origins_valid(family, &outlines, features, format, sample, required) }
        });
        if shared_failed {
            keep_source.push(ch);
        }
    }
    // Keep the source origin when fitting breaks conversion or placement at the requested bearing.
    for ch in keep_source {
        fitted.remove(&ch);
    }

    // Individual fallbacks can leave a mix of origins that was never checked together.
    let mut pending: BTreeSet<_> = (0..families.len()).collect();
    while let Some(family_index) = pending.pop_first() {
        for ch in family_origins_to_restore(&families[family_index], letters, &fitted, features, format, sample) {
            // Each removed origin can invalidate only the families that share it.
            fitted.remove(&ch);
            pending.extend(groups[&ch].iter().map(|&(other, _)| other).filter(|&other| other != family_index));
        }
    }

    for (ch, path) in fitted {
        if let Some(glyph) = letters.glyphs.get_mut(&ch) {
            glyph.0 = path;
        }
    }
}

type GlyphShapes<K = char> = BTreeMap<K, Vec<(PathData, FillRule)>>;

/// The contours a weight master family exports.
enum FamilyContours {
    /// Every glyph keeps its drawn contours, which already match.
    Drawn,
    /// Every glyph uses its resolved fill, which matches only after combining overlaps.
    Resolved(BezPath),
}

pub(crate) fn resolved_fill(ch: impl std::fmt::Display, paths: &[(PathData, FillRule)]) -> Result<BezPath, String> {
    let refs: Vec<_> = paths.iter().map(|(p, r)| (p, *r)).collect();
    craft_pathops::try_boolean_n(&refs, |inside| !inside.is_empty())
        .map(|fill| fill.to_bezpath())
        .map_err(|e| format!("The glyph paths could not be combined.\n{ch} {e:?}"))
}

/// Whether every path has the first path's element count and element types.
fn matching_master_structure(paths: &[BezPath]) -> bool {
    let Some((first, rest)) = paths.split_first() else { return false };
    !first.is_empty()
        && rest.iter().all(|path| {
            path.elements().len() == first.elements().len()
                && path.elements().iter().zip(first.elements()).all(|(a, b)| std::mem::discriminant(a) == std::mem::discriminant(b))
        })
}

fn compatible_master_contours(paths: &[BezPath]) -> bool {
    let Some((first, rest)) = paths.split_first() else { return false };
    matching_master_structure(paths) && rest.iter().all(|path| crate::font_design::matching_master_winding(first, path))
}

/// Whether TrueType conversion keeps every drawn contour, which it can collapse where the combined fill
/// leaves it out. Each drawing is checked where export places it. Without `fitting`, the drawings stay
/// where their artboards put them. With `fitting`, the visible fills and margin of automatic margins,
/// each visible fill moves to the margin. A drawing marked in `custom` has custom metrics and can also
/// keep its artboard position, so both of its positions are checked.
fn drawn_masters_convert(drawn: &[BezPath], fitting: Option<(&[BezPath], u16)>, custom: &[bool]) -> bool {
    let converts = |placed: &[BezPath]| crate::font_design::masters(&placed.iter().collect::<Vec<_>>()).is_ok();
    let Some((visible, margin)) = fitting else { return converts(drawn) };
    let mut fitted = Vec::with_capacity(drawn.len());
    for ((path, fill), &custom) in drawn.iter().zip(visible).zip(custom) {
        let placed = if custom {
            crate::font_spacing::fit_origin(path, fill, margin)
        } else {
            crate::font_spacing::spacing_from_visible(path, fill, margin).map(|(placed, _)| placed)
        };
        match placed {
            Ok(placed) => fitted.push(placed),
            // A drawing with custom metrics that cannot be fitted keeps its artboard position.
            Err(_) if custom => fitted.push(path.clone()),
            // Export fits the visible fill of a drawing that cannot be fitted itself.
            Err(_) => return false,
        }
    }
    if !converts(&fitted) {
        return false;
    }
    if !custom.contains(&true) {
        return true;
    }
    let kept: Vec<_> = drawn.iter().zip(fitted).zip(custom).map(|((path, placed), &custom)| if custom { path.clone() } else { placed }).collect();
    converts(&kept)
}

/// Merges weight master families that share a glyph, since a glyph can be a master of one family and the base of another.
fn linked_families(families: Vec<Vec<char>>) -> Vec<BTreeSet<char>> {
    let mut groups: Vec<BTreeSet<char>> = Vec::new();
    for family in families {
        let mut group: BTreeSet<char> = family.into_iter().collect();
        groups.retain(|other| {
            if other.is_disjoint(&group) {
                return true;
            }
            group.extend(other);
            false
        });
        groups.push(group);
    }
    groups
}

/// Chooses one contour source for each group of weight master families whose glyphs are all drawn.
/// Drawn contours are kept when they match. When their structure differs or they do not convert,
/// the resolved fills are used if those match.
/// `shapes` holds every drawing of the families, including drawings that a kerning sample leaves out.
/// Without `keep_drawn`, families whose drawn contours match are left to the per-glyph choice.
/// `margin` is the automatic margin, if automatic margins are on.
/// `custom` tells which glyphs export places with custom metrics.
fn family_contours(
    shapes: &GlyphShapes,
    families: Vec<Vec<char>>,
    keep_drawn: bool,
    margin: Option<u16>,
    custom: impl Fn(char) -> bool,
) -> BTreeMap<char, FamilyContours> {
    let mut chosen = BTreeMap::new();
    for group in linked_families(families) {
        let Some(members) = group.iter().map(|ch| shapes.get(ch).map(|paths| (*ch, paths))).collect::<Option<Vec<_>>>() else { continue };
        let drawn: Option<Vec<_>> = members
            .iter()
            .map(|(_, paths)| match paths.as_slice() {
                [(p, FillRule::NonZero)] => Some(p.to_bezpath()),
                _ => None,
            })
            .collect();
        // The fills are combined only when the choice needs them.
        let resolve = || members.iter().map(|(ch, paths)| resolved_fill(*ch, paths).ok()).collect::<Option<Vec<_>>>();
        let mut resolved = None;
        if let Some(drawn) = &drawn
            && matching_master_structure(drawn)
        {
            if !compatible_master_contours(drawn) {
                // Drawings that differ only in winding keep the winding check of export.
                continue;
            }
            // Only automatic margins move the visible fill to a margin.
            let fitting = match margin {
                Some(margin) => match resolved.get_or_insert_with(resolve) {
                    Some(visible) => Some((visible.as_slice(), margin)),
                    // Export cannot fit drawings whose fills cannot be combined.
                    None => continue,
                },
                None => None,
            };
            let custom: Vec<_> = group.iter().map(|&ch| custom(ch)).collect();
            if drawn_masters_convert(drawn, fitting, &custom) {
                if keep_drawn {
                    chosen.extend(group.into_iter().map(|ch| (ch, FamilyContours::Drawn)));
                }
                continue;
            }
        }
        let Some(resolved) = resolved.unwrap_or_else(resolve) else { continue };
        if compatible_master_contours(&resolved) {
            chosen.extend(group.into_iter().zip(resolved).map(|(ch, fill)| (ch, FamilyContours::Resolved(fill))));
        }
    }
    chosen
}

/// Adds every glyph of each family that shares a glyph with `glyphs`, until no family adds more.
fn spread_to_families<'a>(glyphs: &mut BTreeSet<char>, families: impl Iterator<Item = &'a Vec<char>> + Clone) {
    if glyphs.is_empty() {
        return;
    }
    loop {
        let count = glyphs.len();
        for family in families.clone() {
            if family.iter().any(|ch| glyphs.contains(ch)) {
                glyphs.extend(family);
            }
        }
        if glyphs.len() == count {
            return;
        }
    }
}

fn required_shared_glyphs(families: &[Vec<char>], sample: Option<&str>, auto_space: bool, features: &Features) -> BTreeSet<char> {
    let required_families = families.iter().filter(|family| needs_shared_outline(family[0], sample));
    let mut required: BTreeSet<_> = required_families.clone().flatten().copied().collect();
    if !auto_space || sample.is_none() {
        return required;
    }

    // A retained contour can trigger the visible-fill fallback for a required
    // custom origin through a shared metric. A standalone origin has no such dependency.
    let mut connected: BTreeSet<_> = required_families.filter(|family| features.glyph_metrics.contains_key(&family[0])).flatten().copied().collect();
    loop {
        let count = connected.len();
        for family in families {
            if family.iter().any(|ch| connected.contains(ch) && features.glyph_metrics.contains_key(ch)) {
                connected.extend(family);
            }
        }
        if connected.len() == count {
            required.extend(connected);
            return required;
        }
    }
}

/// `required` glyphs report every artwork error; other glyphs with an error are left out as unfinished.
/// With `overlap_is_error`, artwork on overlapping artboards is an error for every glyph.
fn collect_glyph_shapes<K: Copy + Ord + std::fmt::Display>(
    doc: &Document,
    boards: &[GlyphBoard<K>],
    required: impl Fn(K) -> bool,
    overlap_is_error: bool,
) -> Result<GlyphShapes<K>, String> {
    let mut shapes = GlyphShapes::new();
    let mut unfinished = BTreeSet::new();
    for OutlineSource { bounds, rule, node, clipped, filled } in outline_sources(doc, &doc.symbol_boxes(), |_| {}, |source, _| source) {
        let center = bounds.center();
        let Some(&(ch, _, matrix)) = boards.iter().find(|(_, r, _)| r.contains(center)) else { continue };
        if doc.artboards.iter().filter(|board| board.rect.contains(center)).nth(1).is_some() {
            for &(ch, _, _) in boards.iter().filter(|(_, r, _)| r.contains(center)) {
                if overlap_is_error || required(ch) {
                    return Err(format!("Overlapping artboards make the mapping ambiguous.\n{ch}"));
                }
                unfinished.insert(ch);
                shapes.remove(&ch);
            }
            continue;
        }
        if unfinished.contains(&ch) {
            continue;
        }
        let glyph_shape = || {
            if clipped {
                return Err(format!(
                    "Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.\n{ch}"
                ));
            }
            let rule = rule.ok_or_else(|| format!("Convert the artwork to paths.\n{ch}"))?;
            if !filled {
                if node.appearance.has_drawn_stroke() {
                    return Err(format!("Apply a fill or expand strokes before exporting.\n{ch}"));
                }
                return Ok(None);
            }
            let p = outline_path(node).ok_or_else(|| format!("Convert the artwork to paths.\n{ch}"))?;
            let transformed = matrix * p;
            if !transformed.is_finite() {
                return Err(format!("The glyph outline is invalid.\n{ch}"));
            }
            let pd = PathData::from_bezpath(&transformed);
            if pd.subpaths.iter().any(|s| !s.closed) {
                return Err(format!("Close all paths on this artboard.\n{ch}"));
            }
            Ok(Some((pd, rule)))
        };
        match glyph_shape() {
            Ok(Some(shape)) => shapes.entry(ch).or_default().push(shape),
            Ok(None) => {}
            Err(error) if required(ch) => return Err(error),
            Err(_) => {
                unfinished.insert(ch);
                shapes.remove(&ch);
            }
        }
    }
    Ok(shapes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GlyphIdentity<'a> {
    Nominal(char),
    Named(&'a str),
}

impl std::fmt::Display for GlyphIdentity<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nominal(character) => std::fmt::Display::fmt(character, formatter),
            Self::Named(name) => formatter.write_str(name),
        }
    }
}

fn collect_named_and_nominal_shapes(
    doc: &Document,
    letters: &mut Letters,
    boards: &[GlyphBoard],
    named: &[GlyphBoard<String>],
    auto_space: bool,
    margin: u16,
) -> Result<GlyphShapes, String> {
    if named.is_empty() {
        return collect_glyph_shapes(doc, boards, |_| true, false);
    }
    let mut all_boards: Vec<_> = boards.iter().map(|&(character, rect, matrix)| (GlyphIdentity::Nominal(character), rect, matrix)).collect();
    all_boards.extend(named.iter().map(|(name, rect, matrix)| (GlyphIdentity::Named(name.as_str()), *rect, *matrix)));
    let shapes = collect_glyph_shapes(doc, &all_boards, |_| true, false)?;
    let mut nominal = GlyphShapes::new();
    let mut drawn = BTreeMap::new();
    for (identity, paths) in shapes {
        match identity {
            GlyphIdentity::Nominal(character) => {
                nominal.insert(character, paths);
            }
            GlyphIdentity::Named(name) => {
                let outline = resolved_fill(name, &paths)?;
                if !outline.is_empty() && crate::font_design::has_fill(&outline).map_err(|error| format!("{error}\n{name}"))? {
                    drawn.insert(name, outline);
                }
            }
        }
    }
    for (name, rect, _) in named {
        let outline = match (drawn.remove(name.as_str()), &mut letters.stand_ins) {
            (Some(outline), _) => outline,
            (None, Some(stand_ins)) => {
                stand_ins.named.insert(name.clone());
                stand_in(*rect, letters.baseline)
            }
            (None, None) => return Err(empty_glyph(name)),
        };
        let target = letters.named_glyphs.get_mut(name).ok_or_else(|| format!("Missing glyph artboard.\n{name}"))?;
        *target = if auto_space {
            crate::font_spacing::spacing_from_visible(&outline, &outline, margin).map_err(|error| format!("{error}\n{name}"))?
        } else {
            (outline, target.1)
        };
    }
    Ok(nominal)
}

/// Reports a `glyph:` artboard whose outline is too wide for `margin` on each side. One that is empty or not ready for
/// export, such as one with an open path or a too tall outline, passes, since it can be finished later.
pub(crate) fn check_named_margins(doc: &Document, baseline: u16, margin: u16) -> Result<(), String> {
    if named_glyph_artboards(doc)?.is_empty() {
        return Ok(());
    }
    let doc = &*doc.without_edit_modes();
    let ArtboardMapping { named_boards, .. } = map_artboards(doc, "", baseline, true, OutlineUse::Preview, &Features::default())?;
    let boards: Vec<_> = named_boards.iter().map(|(name, rect, matrix)| (name.as_str(), *rect, *matrix)).collect();
    for (name, paths) in collect_glyph_shapes(doc, &boards, |_| false, false)? {
        let Ok(outline) = resolved_fill(name, &paths) else { continue };
        if !outline.is_empty() && crate::font_design::has_fill(&outline).unwrap_or(false) {
            crate::font_spacing::fitted_advance(&outline, margin).map_err(|error| format!("{error}\n{name}"))?;
        }
    }
    Ok(())
}

/// The box that takes the place of a glyph that is not drawn yet on the artboard `rect`, in font units: about as high as
/// a capital letter, in the middle of the glyph's advance.
fn stand_in(rect: craft_geom::Rect, baseline: i16) -> BezPath {
    let advance = rounded_advance(rect.width(), rect.height());
    let half = (advance * 0.4).clamp(10., 500.);
    let top = f64::from(baseline.max(100)) * 0.875;
    Rect::new(advance / 2. - half, 0., advance / 2. + half, top).to_path(0.1)
}

/// Whether `paths` fill any area. Paths that cannot be combined count, so that the font reports them.
fn fills_area(paths: &[(PathData, FillRule)]) -> bool {
    paths.iter().any(|(path, rule)| *rule == FillRule::NonZero && path.to_bezpath().area().abs() > 0.001)
        || resolved_fill("", paths).map_or(true, |fill| !fill.is_empty() && crate::font_design::has_fill(&fill).unwrap_or(true))
}

/// Gives each glyph of a preview that is neither drawn nor built from others an outline in place of its drawing, and
/// notes every glyph that is missing for lack of a drawing.
fn fill_in_undrawn(letters: &mut Letters, shapes: &mut GlyphShapes, boards: &[GlyphBoard], features: &Features) -> Result<(), String> {
    let Some(stand_ins) = &mut letters.stand_ins else { return Ok(()) };
    let composed = crate::font_components::targets(&features.components)?;
    shapes.retain(|_, paths| fills_area(paths));
    let drawn: BTreeSet<char> = shapes.keys().copied().collect();
    for (ch, rect, _) in boards.iter().filter(|(ch, _, _)| !drawn.contains(ch) && !composed.contains(ch)) {
        shapes.insert(*ch, vec![(PathData::from_bezpath(&stand_in(*rect, letters.baseline)), FillRule::NonZero)]);
    }
    let mapped: Vec<_> = letters.glyphs.keys().map(|ch| (*ch, 0)).collect();
    let built = crate::font_components::built(&features.components, &mapped, drawn)?;
    stand_ins.characters = letters.glyphs.keys().copied().filter(|ch| !built.contains(ch)).collect();
    Ok(())
}

pub(crate) fn collect_outlines(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    use_for: OutlineUse<'_>,
    features: &Features,
) -> Result<Letters, String> {
    if margin > 500 {
        return Err("Use an integer margin from 0 to 500.".into());
    }
    let only = if let OutlineUse::MetricDefaults(character) = use_for { Some(character) } else { None };
    features.check_composed_metrics(only)?;
    let doc = &*doc.without_edit_modes();
    let ArtboardMapping { mut letters, boards, named_boards, sampled, mut families, master_boards } =
        map_artboards(doc, sequence, baseline, auto_space, use_for, features)?;
    let sample = sampled.as_deref();
    let required_helpers = required_shared_glyphs(&families, sample, auto_space, features);
    let required = |ch| sample.is_none_or(|sample| sample.contains(ch)) || required_helpers.contains(&ch);
    let mut shapes = if use_for.whole_font() {
        collect_named_and_nominal_shapes(doc, &mut letters, &boards, &named_boards, auto_space, margin)?
    } else {
        collect_glyph_shapes(doc, &boards, required, false)?
    };
    fill_in_undrawn(&mut letters, &mut shapes, &boards, features)?;
    if use_for.whole_font() {
        let wanted = crate::font_gradients::sources(&features.layers)?;
        letters.plan.gradient_sources = crate::font_gradients::collect(doc, &boards, &wanted)?;
    }
    if let Some(stand_ins) = &letters.stand_ins {
        // A color layer without a drawing has no gradient either. The sample shows a box in its place.
        for ch in &stand_ins.characters {
            letters.plan.gradient_sources.entry(*ch).or_insert_with(crate::font_gradients::stand_in);
        }
    }
    let preserve_metric_contours = if features.glyph_metrics.is_empty() || only.is_some() {
        BTreeSet::new()
    } else {
        let allow_incomplete = features.true_type_bearings == Some(false) && matches!(use_for, OutlineUse::Kerning(_));
        features.metric_contour_glyphs(allow_incomplete)?
    };
    // Weight masters export one contour structure for the whole family, whatever the metrics and spacing.
    let mut weight_families = features.weight_master_families();
    // The stand-ins of a preview match no drawn contours.
    let complete = |family: &Vec<char>| !family.iter().any(|&ch| letters.stands_in(ch));
    weight_families.retain(complete);
    families.retain(complete);
    // Drawings that the sample does not need cannot stop the suggestion, so their errors only skip the family.
    let master_shapes = if master_boards.is_empty() { None } else { Some(collect_glyph_shapes(doc, &master_boards, |_| false, false)?) };
    let build =
        OutlineBuild { use_for, auto_space, margin, sample, features, required: &required, preserve_metric_contours, weight_families, families };
    build_outlines(&mut letters, shapes, master_shapes.as_ref(), build, |_, error| Err(error))?;
    Ok(letters)
}

/// Builds the outlines a full TrueType export writes and passes each glyph's error to `report` instead of stopping.
/// `letters` holds each glyph's advance and `shapes` the drawings export can use. `families` lists each base glyph
/// with the weight masters that can be compared with it.
pub(crate) fn audit_outlines(
    letters: &mut Letters,
    shapes: BTreeMap<char, Vec<(PathData, FillRule)>>,
    families: Vec<Vec<char>>,
    auto_space: bool,
    margin: u16,
    features: &Features,
    mut report: impl FnMut(char, &str),
) {
    let custom_metrics = !features.glyph_metrics.is_empty();
    let build = OutlineBuild {
        use_for: OutlineUse::Output("ttf"),
        auto_space,
        margin,
        sample: None,
        features,
        required: &|_| true,
        // Rules that cannot be read name no family, so only the glyphs with custom metrics keep their contours.
        preserve_metric_contours: if custom_metrics {
            features.metric_contour_glyphs(true).unwrap_or_else(|_| features.glyph_metrics.keys().copied().collect())
        } else {
            BTreeSet::new()
        },
        families: if custom_metrics { families.clone() } else { Vec::new() },
        weight_families: families,
    };
    let Ok(()) = build_outlines(letters, shapes, None, build, |ch, error| {
        report(ch, &error);
        Ok::<_, std::convert::Infallible>(())
    });
}

/// How [`build_outlines`] turns drawings into glyph outlines.
struct OutlineBuild<'a> {
    use_for: OutlineUse<'a>,
    auto_space: bool,
    margin: u16,
    sample: Option<&'a str>,
    features: &'a Features,
    /// Glyphs that report their errors. Another glyph with an error is left out as unfinished.
    required: &'a dyn Fn(char) -> bool,
    /// Glyphs that keep their source contours because their weight family has custom metrics.
    preserve_metric_contours: BTreeSet<char>,
    /// Each base glyph with its weight masters.
    weight_families: Vec<Vec<char>>,
    /// The weight families whose fitted origins are checked together at their custom bearings.
    families: Vec<Vec<char>>,
}

/// Fills `letters` with the outlines of `shapes`. `master_shapes` holds the drawings of the weight families when a
/// sample leaves some of them out of `shapes`. A glyph whose error `report` accepts keeps an empty outline.
fn build_outlines<E>(
    letters: &mut Letters,
    shapes: GlyphShapes,
    master_shapes: Option<&GlyphShapes>,
    build: OutlineBuild<'_>,
    mut report: impl FnMut(char, String) -> Result<(), E>,
) -> Result<(), E> {
    let OutlineBuild { use_for, auto_space, margin, sample, features, required, preserve_metric_contours, weight_families, mut families } = build;
    let only = if let OutlineUse::MetricDefaults(character) = use_for { Some(character) } else { None };
    let metric_defaults = only.is_some();
    let point_bearing = features.true_type_bearings != Some(false);
    let metric_outline = MetricOutline::for_use(use_for, point_bearing);
    let preserve_unspaced = !auto_space && (sample.is_none() || !point_bearing || features.kerning_uses_true_type_outlines(letters));
    // Kerning without TrueType measurement compares these paths directly, so it keeps the visible fill there.
    // CFF kerning converts the outlines first and then resolves their fill, as export does.
    let kerning_ink = matches!(use_for, OutlineUse::Kerning(_)) && point_bearing && !features.kerning_uses_true_type_outlines(letters);
    let family_shapes = master_shapes.unwrap_or(&shapes);
    // The glyph that metric defaults are for gets custom metrics when they are saved, so it uses the contours export then chooses.
    let custom = |ch| only == Some(ch) || features.glyph_metrics.contains_key(&ch);
    let mut master_contours = family_contours(family_shapes, weight_families.clone(), !kerning_ink, auto_space.then_some(margin), custom);
    // The outline export uses for a glyph, and the visible fill that automatic margins fit.
    let source = |ch: char, paths: &[(PathData, FillRule)], family: Option<FamilyContours>| {
        let resolve_fill = || resolved_fill(ch, paths);
        let drawn_family = matches!(family, Some(FamilyContours::Drawn));
        match (family, paths) {
            (Some(FamilyContours::Resolved(fill)), _) => (Ok(fill), None),
            // The reference used to initialize a bearing must match the source contour
            // reference used once the glyph has explicit metrics. Fit the visible fill
            // and move the source contours by the same amount, including for weight masters.
            (_, [(p, FillRule::NonZero)]) if drawn_family || metric_defaults || preserve_metric_contours.contains(&ch) => {
                (Ok(p.to_bezpath()), auto_space.then(resolve_fill))
            }
            (_, [(p, FillRule::NonZero)]) if preserve_unspaced && p.to_bezpath().area() != 0. => (Ok(p.to_bezpath()), None),
            _ => (resolve_fill(), None),
        }
    };
    // Whether fitting the outline fails where fitting its visible fill succeeds.
    let needs_visible_fallback = |ch: char, outline: &BezPath, visible: &BezPath| {
        if let Some(metric) = features.glyph_metrics.get(&ch) {
            crate::font_spacing::fit_origin(outline, visible, margin).is_err()
                && metric_outline.validate(outline, metric.left_bearing, point_bearing, || crate::font_design::outline(outline)).is_err()
                && crate::font_spacing::fit_origin(visible, visible, margin).is_ok()
        } else {
            crate::font_spacing::spacing_from_visible(outline, visible, margin).is_err()
                && crate::font_spacing::spacing_from_visible(visible, visible, margin).is_ok()
        }
    };
    let mut outlines = BTreeMap::new();
    let mut visible_fallbacks = BTreeSet::new();
    for (ch, paths) in shapes {
        let (outline, visible_for_fit) = source(ch, &paths, master_contours.remove(&ch));
        let outline = match outline {
            Ok(outline) => outline,
            Err(error) if required(ch) => {
                report(ch, error)?;
                continue;
            }
            Err(_) => continue,
        };
        if let Some(Ok(visible)) = &visible_for_fit
            && !visible.is_empty()
            && needs_visible_fallback(ch, &outline, visible)
        {
            visible_fallbacks.insert(ch);
        }
        outlines.insert(ch, (outline, visible_for_fit));
    }
    // A family drawing that the sample leaves out still moves its family to the visible fill, as in a full export.
    for (ch, paths) in master_shapes.into_iter().flatten().filter(|(ch, _)| !outlines.contains_key(*ch)) {
        if let (Ok(outline), Some(Ok(visible))) = source(*ch, paths, master_contours.remove(ch))
            && !visible.is_empty()
            && needs_visible_fallback(*ch, &outline, &visible)
        {
            visible_fallbacks.insert(*ch);
        }
    }
    families.retain(|family| {
        needs_shared_outline(family[0], sample) || family.iter().all(|ch| outlines.get(ch).is_some_and(|(outline, _)| !outline.is_empty()))
    });
    // A drawn weight family falls back to its visible fill together, with or without custom metrics.
    spread_to_families(&mut visible_fallbacks, families.iter().chain(&weight_families));

    let mut fitted_origins = BTreeMap::new();
    let mut unexportable_helpers = BTreeSet::new();
    // Fitting only translates outlines. Anchors drawn on the artboard follow the same shift.
    let mut artboard_origins = BTreeMap::new();
    for (ch, (mut outline, mut visible_for_fit)) in outlines {
        let Some(glyph) = letters.glyphs.get_mut(&ch) else { continue };
        let in_sample = sample.is_none_or(|sample| sample.contains(ch));
        let metric = features.glyph_metrics.get(&ch);
        if visible_fallbacks.contains(&ch) {
            match visible_for_fit.take() {
                Some(Ok(visible)) => outline = visible,
                Some(Err(error)) if required(ch) => {
                    report(ch, error)?;
                    continue;
                }
                failed => visible_for_fit = failed,
            }
        }
        if auto_space && !outline.is_empty() {
            artboard_origins.insert(ch, outline.control_box().x0);
        }
        let fit = auto_space && in_sample && metric.is_none();
        if fit {
            let spaced = visible_for_fit.transpose().and_then(|visible| {
                let ink = visible.as_ref().unwrap_or(&outline);
                if ink.is_empty() {
                    return Ok(None);
                }
                crate::font_spacing::spacing_from_visible(&outline, ink, margin).map(Some).map_err(|e| format!("{e}\n{ch}"))
            });
            match spaced {
                Ok(Some(spaced)) => *glyph = spaced,
                Ok(None) => {}
                Err(error) => report(ch, error)?,
            }
            continue;
        }
        if auto_space && !outline.is_empty() {
            let visible = visible_for_fit.transpose().ok();
            let ink = visible.as_ref().map(|visible| visible.as_ref().unwrap_or(&outline));
            let mut fitted = None;
            if metric.is_none() {
                fitted = ink.and_then(|ink| crate::font_spacing::spacing_from_visible(&outline, ink, margin).ok()).map(|(path, _)| path);
                if fitted.is_none() {
                    unexportable_helpers.insert(ch);
                }
            }
            if let Some(fitted) = fitted.or_else(|| ink.and_then(|ink| crate::font_spacing::fit_origin(&outline, ink, margin).ok())) {
                fitted_origins.insert(ch, fitted);
            }
            // The comparison can use an unsampled helper that exceeds export limits.
            if !in_sample && crate::font_design::validate_coordinates(&outline).is_err() {
                let center = outline.control_box().center().x;
                outline.apply_affine(Affine::translate((-center, 0.)));
            }
        }
        glyph.0 = outline;
    }
    // A family that kerning needs can still use the geometry of an unsampled
    // helper. An optional family can influence placement only if export can fit it.
    families.retain(|family| needs_shared_outline(family[0], sample) || !family.iter().any(|ch| unexportable_helpers.contains(ch)));
    apply_fitted_metric_origins(letters, fitted_origins, features, metric_outline, &families, sample);
    for (ch, origin) in artboard_origins {
        // A glyph that could not be fitted has no outline, so nothing moved its anchors.
        if letters[&ch].0.is_empty() {
            continue;
        }
        let shift = letters[&ch].0.control_box().x0 - origin;
        if shift != 0. && shift.is_finite() {
            letters.fitted_offsets.insert(ch, shift);
        }
    }
    Ok(())
}

/// Checks the fitted advance of each `checked` glyph with a finished outline, no custom metrics and no component recipe.
/// Returns the checked glyphs it skipped because they have no finished outline, in artboard order.
fn check_fitted_advances(doc: &Document, baseline: u16, margin: u16, features: &Features, checked: &BTreeSet<char>) -> Result<String, String> {
    if margin > 500 {
        return Err("Use an integer margin from 0 to 500.".into());
    }
    let doc = &*doc.without_edit_modes();
    let ArtboardMapping { mut boards, .. } = map_artboards(doc, "", baseline, true, OutlineUse::Output("ttf"), &Features::default())?;
    // Overlap is still judged against every artboard in the document. A composed glyph takes its
    // first component's advance and its artboard stays empty, so only its sources are checked.
    let composed = crate::font_components::targets(&features.components)?;
    boards.retain(|(ch, _, _)| checked.contains(ch) && !features.glyph_metrics.contains_key(ch) && !composed.contains(ch));
    // Overlapping artboards need a layout change, not more drawing, so they are not reported as unfinished.
    let shapes = collect_glyph_shapes(doc, &boards, |_| false, true)?;
    let mut unchecked = String::new();
    for &(ch, _, _) in &boards {
        let Some(paths) = shapes.get(&ch) else {
            unchecked.push(ch);
            continue;
        };
        let refs: Vec<_> = paths.iter().map(|(p, r)| (p, *r)).collect();
        let outline = craft_pathops::try_boolean_n(&refs, |inside| !inside.is_empty())
            .map_err(|e| format!("The glyph paths could not be combined.\n{ch} {e:?}"))?
            .to_bezpath();
        if outline.is_empty() {
            unchecked.push(ch);
            continue;
        }
        crate::font_spacing::spacing_from_visible(&outline, &outline, margin).map_err(|e| format!("{e}\n{ch}"))?;
    }
    Ok(unchecked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::MAX_COORD;

    #[test]
    fn assignment_checks_new_mapping_even_when_name_is_unchanged() -> crate::Result<()> {
        let mut doc = Document::new(200., 10.);
        doc.artboards[0].name = "B".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "A", "autoSpace": true}))?;
        let command = "document.assignFontGlyphs";
        let mut args = json!({"indices": [0], "characters": "B", "useArtboardNames": true, "autoSpace": false});
        assert!(session.execute(command, &args).is_err());
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "A");
        args["autoSpace"] = true.into();
        let result = session.execute(command, &args)?;
        assert_eq!(result["changed"], true);
        assert_eq!(result["renamed"], json!([]));
        Ok(())
    }

    #[test]
    fn assignment_saves_fitted_spacing_with_the_repaired_mapping() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(200., 100.), None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "A"}))?;
        session.edit("Resize glyph artboard", |doc, _| {
            doc.artboards[0].rect.y1 = doc.artboards[0].rect.y0 + 10.;
            Ok(())
        })?;
        let args = json!({"indices": [0], "characters": "B", "useArtboardNames": true, "autoSpace": true});
        let result = session.execute("document.assignFontGlyphs", &args)?;
        assert_eq!(result["changed"], true);
        assert_eq!(result["uncheckedGlyphs"], "B");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], false);
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "A");
        Ok(())
    }

    #[test]
    fn assignment_checks_fitted_advances_when_fixed_glyphs_are_ready() -> crate::Result<()> {
        let mut doc = Document::new(16_000., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 100., 15_980., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| bad("document.assignFontGlyphs", error.to_string()))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment"}))?;
        let args = json!({"indices": [0], "characters": "B", "autoSpace": true});
        assert!(session.execute("document.assignFontGlyphs", &args).is_err());
        assert_eq!(session.doc()?.doc.artboards[0].name, "A");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], false);
        session.edit("Widen glyph artboard", |doc, _| {
            doc.artboards[0].rect.x1 += 20.;
            let mut board = doc.artboards[0].clone();
            board.id = 2;
            board.name = "C".into();
            board.rect = Rect::new(16_040., 0., 16_640., 1000.);
            doc.artboards.push(board);
            let mut sketch = BezPath::new();
            sketch.move_to((16_100., 100.));
            sketch.line_to((16_300., 150.));
            sketch.line_to((16_200., 300.));
            let layer = doc.layers[0].id;
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&sketch), Appearance::default_art());
            doc.insert(Some(layer), 1, node).map_err(|error| bad("document.assignFontGlyphs", error.to_string()))?;
            Ok(())
        })?;
        assert!(session.execute("document.assignFontGlyphs", &args).unwrap_err().to_string().contains("16,000-unit advance"));
        assert_eq!(session.doc()?.doc.artboards[0].name, "A");
        Ok(())
    }

    #[test]
    fn assignment_checks_new_mappings_when_fitted_spacing_is_saved() -> crate::Result<()> {
        let mut doc = Document::new(16_000., 1000.);
        doc.artboards[0].name = "Wide".into();
        let mut blank = doc.artboards[0].clone();
        blank.id = 2;
        blank.name = "Z".into();
        blank.rect = Rect::new(16_040., 0., 16_640., 1000.);
        doc.artboards.push(blank);
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 100., 15_980., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| bad("document.assignFontGlyphs", error.to_string()))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "autoSpace": true}))?;
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [0], "characters": "W"})).unwrap_err().to_string();
        assert!(error.contains("16,000-unit advance"), "{error}");
        assert_eq!(session.doc()?.doc.artboards[0].name, "Wide");
        let result = session.execute(command, &json!({"indices": [1], "characters": "B"}))?;
        assert_eq!(result["uncheckedGlyphs"], "B");
        Ok(())
    }

    #[test]
    fn assignment_keeps_saved_component_recipes() -> crate::Result<()> {
        let base = Some(Rect::new(0., 0., 200., 600.));
        let mut session = crate::Session::new();
        session.add_document(component_artboards(&[('A', base), ('C', None), ('E', None)])?, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "features": {"components": "C=A"}}))?;
        let result = session.execute("document.assignFontGlyphs", &json!({"indices": [2], "characters": "F"}))?;
        assert_eq!(result["renamed"], json!([2]));
        let error = session.execute("document.assignFontGlyphs", &json!({"indices": [0], "characters": "G"})).unwrap_err().to_string();
        assert!(error.contains("A"), "{error}");
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0041");
        Ok(())
    }

    #[test]
    fn assignment_rejects_artwork_on_overlapping_artboards() -> crate::Result<()> {
        // A's outline spans X=120 to 520, so its center at X=320 also lies on the spare artboard.
        let mut doc = component_artboards(&[('A', Some(Rect::new(0., 0., 400., 600.)))])?;
        let mut spare = doc.artboards[0].clone();
        spare.id = 2;
        spare.name = "Spare".into();
        spare.rect = Rect::new(300., 0., 900., 1000.);
        doc.artboards.push(spare);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment"}))?;
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [1], "characters": "S", "autoSpace": true})).unwrap_err().to_string();
        assert!(error.contains("Overlapping artboards make the mapping ambiguous."), "{error}");
        assert_eq!(session.doc()?.doc.artboards[1].name, "Spare");
        Ok(())
    }

    #[test]
    fn assignment_does_not_report_composed_glyphs_as_unfinished() -> crate::Result<()> {
        let base = Some(Rect::new(0., 0., 200., 600.));
        let mut session = crate::Session::new();
        session.add_document(component_artboards(&[('A', base), ('C', None), ('E', None)])?, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "features": {"components": "C=A"}}))?;
        // Switching to fitted spacing checks every mapped glyph; C stays empty and takes A's advance.
        let result = session.execute("document.assignFontGlyphs", &json!({"indices": [2], "characters": "F", "autoSpace": true}))?;
        assert_eq!(result["uncheckedGlyphs"], "F");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        Ok(())
    }

    #[test]
    fn assignment_saves_fixed_spacing_after_checking_every_advance() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut wide = doc.artboards[0].clone();
        wide.id = 2;
        wide.name = "W".into();
        wide.rect = Rect::new(640., 0., 20_640., 1000.);
        doc.artboards.push(wide);
        let mut spare = doc.artboards[0].clone();
        spare.id = 3;
        spare.name = "Spare".into();
        spare.rect = Rect::new(20_680., 0., 21_280., 1000.);
        doc.artboards.push(spare);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "autoSpace": true}))?;
        let command = "document.assignFontGlyphs";
        let fixed = json!({"indices": [2], "characters": "B", "autoSpace": false});
        let error = session.execute(command, &fixed).unwrap_err().to_string();
        assert!(error.contains("out-of-range advance"), "{error}");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        session.edit("Narrow glyph artboard", |doc, _| {
            doc.artboards[1].rect.x1 = 1240.;
            Ok(())
        })?;
        assert_eq!(session.execute(command, &fixed)?["changed"], true);
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], false);
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[2].name, "Spare");
        Ok(())
    }

    #[test]
    fn assignment_checks_weight_anchors_under_the_spacing_mode_it_saves() -> crate::Result<()> {
        let outline = Some(Rect::new(0., 0., 200., 600.));
        let mut session = crate::Session::new();
        session
            .add_document(component_artboards(&[('A', outline), ('B', outline), ('\u{301}', Some(Rect::new(0., 0., 60., 80.))), ('E', None)])?, None);
        let settings = |auto_space: bool| {
            json!({
                "family": "Assignment",
                "autoSpace": auto_space,
                "features": {"weightMasters": "A=B", "baseAnchors": "A=top:220:700,B=top:260:700", "markAnchors": "\u{301}=top:30:0"},
            })
        };
        // Fixed spacing compares the horizontal anchor positions of weight masters; fitted spacing does not.
        let error = session.execute("document.setFontSettings", &settings(false)).unwrap_err().to_string();
        assert!(error.contains("Use matching anchors on the glyph and its weight master"), "{error}");
        session.execute("document.setFontSettings", &settings(true))?;
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [3], "characters": "F", "autoSpace": false})).unwrap_err().to_string();
        assert!(error.contains("Use matching anchors on the glyph and its weight master"), "{error}");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[3].name, "U+0045");
        assert_eq!(session.execute(command, &json!({"indices": [3], "characters": "F", "autoSpace": true}))?["changed"], true);
        Ok(())
    }

    #[test]
    fn assignment_skips_fixed_advance_checks_for_custom_metrics() -> crate::Result<()> {
        let mut doc = Document::new(20_000., 1000.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let metrics = json!({"glyphMetrics": {"B": {"advance": 600, "leftBearing": 0}}});
        let args = json!({"indices": [0], "characters": "B"});
        assert!(session.execute("document.assignFontGlyphs", &args).is_err());
        session.execute("document.setFontSettings", &json!({"family": "Assignment", "sequence": "B", "features": metrics}))?;
        let args = json!({"indices": [0], "characters": "B", "useArtboardNames": true});
        assert_eq!(session.execute("document.assignFontGlyphs", &args)?["changed"], true);
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        Ok(())
    }

    #[test]
    fn assignment_keeps_the_mapped_glyph_limit() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards[0].clone();
        doc.artboards.clear();
        for index in 0..=MAX_MAPPED_GLYPHS {
            let mut board = template.clone();
            board.id = index as u32 + 1;
            board.name = if index < MAX_MAPPED_GLYPHS { format!("U+{:X}", 0xF0000 + index) } else { "Spare".into() };
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let args = json!({"indices": [MAX_MAPPED_GLYPHS], "characters": "A"});
        let error = session.execute("document.assignFontGlyphs", &args).unwrap_err().to_string();
        assert!(error.contains(GLYPH_LIMIT_ERROR), "{error}");
        assert_eq!(session.doc()?.doc.artboards[MAX_MAPPED_GLYPHS].name, "Spare");
        Ok(())
    }

    #[test]
    fn assign_font_glyphs_checks_collisions_and_renames_in_one_step() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "First".into();
        for (id, name) in [(2, "A"), (3, "Third")] {
            let mut board = doc.artboards[0].clone();
            board.id = id;
            board.name = name.into();
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let cmd = "document.assignFontGlyphs";
        for invalid in [
            json!({"indices": [0], "characters": "A"}),
            json!({"indices": [0, 2], "characters": "ZZ"}),
            json!({"indices": [0, 0], "characters": "BC"}),
            json!({"indices": [], "characters": ""}),
            json!({"indices": [3], "characters": "B"}),
            json!({"indices": [0], "characters": " "}),
            json!({"indices": [0], "characters": "B", "autoSpace": "yes"}),
            json!({"indices": [0], "characters": "B", "extra": true}),
        ] {
            assert!(session.execute(cmd, &invalid).is_err(), "{invalid}");
        }
        let args = json!({"indices": [2, 0], "characters": "B🖋"});
        assert_eq!(session.execute(cmd, &args)?["renamed"], json!([0, 2]));
        assert_eq!(session.doc()?.doc.artboards[0].name, "U+0042");
        assert_eq!(session.doc()?.doc.artboards[2].name, "U+1F58B");
        let unchanged = session.execute(cmd, &args)?;
        assert_eq!(unchanged["renamed"], json!([]));
        assert_eq!(unchanged["changed"], false);
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.artboards[0].name, "First");
        assert_eq!(session.doc()?.doc.artboards[1].name, "A");
        assert_eq!(session.doc()?.doc.artboards[2].name, "Third");
        let settings = json!({"family": "Assignment", "sequence": "ABC", "pairs": "AB -30"});
        session.execute("document.setFontSettings", &settings)?;
        let result = session.execute(cmd, &json!({"indices": [0], "characters": "D", "useArtboardNames": true}));
        assert!(result.is_err());
        assert_eq!(session.doc()?.doc.artboards[0].name, "First");
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "ABC");
        let result = session.execute(cmd, &json!({"indices": [2], "characters": "D", "useArtboardNames": true}))?;
        assert_eq!(result["renamed"], json!([0, 1, 2]));
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "");
        session.execute("edit.undo", &json!({}))?;
        assert_eq!(session.doc()?.doc.artboards[2].name, "Third");
        assert_eq!(session.doc()?.doc.unknown[KEY]["sequence"], "ABC");
        Ok(())
    }

    fn metric_artboards(outlines: impl IntoIterator<Item = (char, BezPath)>) -> crate::Result<Document> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (ch, outline)) in outlines.into_iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            if outline.is_empty() {
                continue;
            }
            let drawing = Affine::new([1., 0., 0., -1., x + 120., 800.]) * outline;
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&drawing), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.exportFont", error.to_string()))?;
        }
        Ok(doc)
    }

    #[test]
    fn named_artboards_keep_independent_outlines_and_advances() -> crate::Result<()> {
        let mut doc = metric_artboards([('A', Rect::new(0., 0., 100., 200.).to_path(0.1)), ('B', Rect::new(10., 20., 210., 320.).to_path(0.1))])?;
        doc.artboards[1].name = "glyph:A.alt".into();
        assert_eq!(named_glyph_artboards(&doc).map_err(|error| bad("font", error))?, BTreeMap::from([("A.alt", 1)]));
        assert_eq!(glyph_artboards(&doc, "").map_err(|error| bad("font", error))?, vec![('A', 0)]);
        assert!(glyph_artboards(&doc, "AB").is_err());
        for (auto_space, expected_advance) in [(false, 600), (true, 280)] {
            let letters = collect_outlines(&doc, "", 800, auto_space, 40, OutlineUse::Output("ttf"), &Features::default())
                .map_err(|error| bad("font", error))?;
            assert_eq!(letters.keys().copied().collect::<Vec<_>>(), vec!['A']);
            let (outline, advance) = letters.named_glyphs.get("A.alt").ok_or_else(|| bad("font", "Missing named glyph"))?;
            assert_eq!(*advance, expected_advance);
            assert_eq!(outline.bounding_box().width(), 200.);
            assert_eq!(outline.bounding_box().height(), 300.);
        }
        doc.artboards[0].name = "glyph:A.alt".into();
        assert!(named_glyph_artboards(&doc).is_err());
        for invalid in ["glyph:", "glyph:.notdef", "glyph:bad/name", "glyph:A alt"] {
            doc.artboards[0].name = invalid.into();
            assert!(named_glyph_artboards(&doc).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn reserved_named_glyphs_are_rejected_by_save_and_outline_audit() -> crate::Result<()> {
        let doc = metric_artboards([('A', Rect::new(0., 0., 100., 200.).to_path(0.1)), ('B', Rect::new(10., 20., 210., 320.).to_path(0.1))])?;
        for name in ["uni0041", "space", "uni0020"] {
            let mut doc = doc.clone();
            doc.artboards[1].name = format!("glyph:{name}");
            let features = Features {
                variation_sequences: vec![VariationSequence { base: 'A', selector: '\u{FE01}', glyph: Some(name.into()) }],
                ..Default::default()
            };
            assert!(outline_audit(&doc, "", 800, false, 50, &features).is_err(), "{name}");
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let result = session.execute("document.setFontSettings", &json!({"family":"Variation Test", "features":features}));
            assert!(result.is_err(), "{name}");
            assert!(!session.doc()?.doc.unknown.contains_key(KEY));
        }
        let mut doc = doc;
        doc.artboards[1].name = "glyph:uni0042".into();
        assert!(named_glyph_artboards(&doc).is_ok(), "An unused nominal-style name can identify an alternate");
        Ok(())
    }

    #[test]
    fn saved_unicode_variation_sequences_drive_native_font_export() -> crate::Result<()> {
        let mut doc = metric_artboards([('A', Rect::new(0., 0., 100., 200.).to_path(0.1)), ('B', Rect::new(10., 20., 210., 320.).to_path(0.1))])?;
        doc.artboards[1].name = "glyph:A.alt".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"variationSequences": [
            {"base":"A", "selector":"\u{FE00}"},
            {"base":"A", "selector":"\u{FE01}", "glyph":"A.alt"},
        ]});
        session.execute("document.setFontSettings", &json!({"family":"Variation Test", "features":features}))?;
        assert_eq!(session.doc()?.doc.unknown[KEY]["features"]["variationSequences"], features["variationSequences"]);
        let saved = (*session.doc()?.doc).clone();
        let mut reopened = crate::Session::new();
        reopened.add_document(saved, None);
        let result = reopened.execute("document.exportFont", &json!({"format":"ttf"}))?;
        assert_eq!(result["glyphs"], 2);
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad("font", "Missing font"))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad("font", error.to_string()))?;
        assert_eq!(face.glyph_variation_index('A', '\u{FE00}'), face.glyph_index('A'));
        let alternate = face.glyph_variation_index('A', '\u{FE01}').ok_or_else(|| bad("font", "Missing variation glyph"))?;
        assert_ne!(Some(alternate), face.glyph_index('A'));
        assert_eq!(face.glyph_bounding_box(alternate).map(|bounds| (bounds.x_min, bounds.x_max)), Some((130, 330)));
        assert!(reopened.execute("document.exportFont", &json!({"format":"svg"})).is_err());
        Ok(())
    }
    fn component_artboards(glyphs: &[(char, Option<Rect>)]) -> crate::Result<Document> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, &(ch, outline)) in glyphs.iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = format!("U+{:04X}", u32::from(ch));
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            if let Some(outline) = outline {
                let drawing = Affine::new([1., 0., 0., -1., x + 120., 800.]) * outline.to_path(0.1);
                let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&drawing), Appearance::default_art());
                doc.insert(Some(layer), index, node).map_err(|error| bad("document.exportFont", error.to_string()))?;
            }
        }
        Ok(doc)
    }

    #[test]
    fn components_and_anchors_follow_custom_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let base = Rect::new(0., 0., 200., 600.).to_path(0.1);
        let right = Rect::new(0., 0., 200., 594.).to_path(0.1);
        let accent = BezPath::from_svg("M0,-110 L120,-110 L174,-90 L174,80 L0,80 Z").map_err(|error| bad(command, error.to_string()))?;
        let doc = metric_artboards([('A', base), ('B', right), ('\u{301}', accent), ('Á', BezPath::new())])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({
            "components": "Á=A+\u{301}@anchor",
            "baseAnchors": "A=top:220:700,B=top:220:700",
            "markAnchors": "\u{301}=top:150:0",
            "glyphMetrics": {"A": {"advance": 400, "leftBearing": 30}, "B": {"advance": 400, "leftBearing": 30}},
        });
        let result = session.execute(command, &json!({"format":"ttf","family":"Composed","features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let bounds = |ch| face.glyph_index(ch).and_then(|id| face.glyph_bounding_box(id).map(|b| (b.x_min, b.y_min, b.x_max, b.y_max)));
        let advance = |ch| face.glyph_index(ch).and_then(|id| face.glyph_hor_advance(id));
        assert_eq!(bounds('A'), Some((30, 0, 230, 600)));
        // A sits at its custom bearing, and the accent meets A's moved top anchor.
        assert_eq!(bounds('Á'), Some((30, 0, 274, 780)));
        assert_eq!((advance('Á'), advance('\u{301}')), (Some(400), Some(0)));
        let font = harfrust::FontRef::from_index(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let data = harfrust::ShaperData::new(&font);
        let shaper = data.shaper(&font).build();
        // Shaping composes A and the acute into the mapped Á, so B carries the mark.
        let mut text = harfrust::UnicodeBuffer::new();
        text.push_str("B\u{301}");
        text.guess_segment_properties();
        let shaped = shaper.shape(text, harfrust::ShapeOptions::new());
        let mark = shaped.glyph_positions().get(1).ok_or_else(|| bad(command, "Missing mark."))?;
        // The offset is measured from the pen position after B's 400-unit advance.
        assert_eq!((mark.x_offset, mark.y_offset, mark.x_advance), (-20 - 400, 700, 0));

        // The accent crosses A's right edge at y=593.70. The exported join rounds that
        // vertex to y=594, where B ends. Joining the rounded sources leaves it below B's top.
        let composed_id = face.glyph_index('Á').ok_or_else(|| bad(command, "Missing composed glyph."))?;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(composed_id, &mut pen).ok_or_else(|| bad(command, "Missing composed outline."))?;
        let outline = pen.0.finish().ok_or_else(|| bad(command, "Missing composed outline."))?;
        let (left_b, bottom_b, _, top_b) = bounds('B').ok_or_else(|| bad(command, "Missing B outline."))?;
        let right_composed = outline
            .points()
            .iter()
            .filter(|point| (f32::from(bottom_b)..=f32::from(top_b)).contains(&point.y))
            .map(|point| point.x)
            .max_by(f32::total_cmp)
            .ok_or_else(|| bad(command, "Missing overlapping outline."))? as i32;
        let composed_advance = i32::from(advance('Á').ok_or_else(|| bad(command, "Missing composed advance."))?);
        let exported_gap = composed_advance + i32::from(left_b) - right_composed;
        let gap = 50;
        let suggested = session.execute("document.suggestKerning", &json!({"sample":"ÁB","gap":gap,"features":features}))?;
        assert_eq!(suggested["pairs"], format!("ÁB {}", gap - exported_gap));

        let zero = json!({"components": "Á=A+\u{301}@300:720", "glyphMetrics": {"A": {"advance": 0, "leftBearing": 30}}});
        let error = session.execute(command, &json!({"format":"ttf","family":"Composed","features":zero})).unwrap_err().to_string();
        assert!(error.contains("Start a spacing glyph with a component that has an advance"), "{error}");
        let master = json!({"components": "Á=A+\u{301}@300:720", "weightMasters": "B=Á", "glyphMetrics": {"B": {"advance": 400, "leftBearing": 30}}});
        let error = session.execute(command, &json!({"format":"ttf","family":"Composed","features":master})).unwrap_err().to_string();
        assert!(error.contains("Draw the weight masters"), "{error}");
        let composed = json!({"components": "Á=A+\u{301}@anchor", "glyphMetrics": {"Á": {"advance": 400, "leftBearing": 30}}});
        let error = session.execute(command, &json!({"format":"ttf","family":"Composed","features":composed})).unwrap_err().to_string();
        assert!(error.contains("first component instead of the composed glyph"), "{error}");
        let mark_advance = json!({
            "baseAnchors": "A=top:220:700",
            "markAnchors": "\u{301}=top:150:0",
            "glyphMetrics": {"\u{301}": {"advance": 60, "leftBearing": 0}},
        });
        let error = session.execute(command, &json!({"format":"ttf","family":"Composed","features":mark_advance})).unwrap_err().to_string();
        assert!(error.contains("advance of 0 for a positioned combining mark"), "{error}");
        let axis = json!({"baseAnchors": "A=top:220:700", "markAnchors": "\u{301}=top:150:0", "widthAxis": true});
        let error = session.execute(command, &json!({"format":"ttf","family":"Composed","features":axis})).unwrap_err().to_string();
        assert!(error.contains("Turn off the width and slant axes"), "{error}");
        Ok(())
    }

    #[test]
    fn kerning_collects_sources_used_only_by_a_composed_weight_master() -> crate::Result<()> {
        let base = Some(Rect::new(0., 0., 200., 600.));
        let doc = component_artboards(&[('A', base), ('B', base), ('E', base), ('C', None), ('D', None)])?;
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        let features = json!({
            "components": "C=A,D=B",
            "weightMasters": "C=D",
            "glyphMetrics": {"E": {"advance": 400, "leftBearing": 30}},
        });
        let command = "document.suggestKerning";
        let result = session.execute(command, &json!({"sample":"CC","features":features}))?;
        assert_eq!(result["pairs"], "CC -350");

        let mut features: Features = serde_json::from_value(features).map_err(|error| bad(command, error.to_string()))?;
        features.glyph_metrics.insert('B', GlyphMetrics { advance: 400, left_bearing: 45 });
        let mut letters = collect_outlines(&doc, "", 800, false, 50, OutlineUse::Kerning("CC"), &features).map_err(|error| bad(command, error))?;
        features.apply_kerning_metrics(&mut letters, "CC").map_err(|error| bad(command, error))?;
        assert_eq!(letters[&'D'].0.bounding_box().x0, 45.);
        Ok(())
    }

    #[test]
    fn save_font_settings_rejects_inherited_zero_advance_for_a_spacing_component() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(component_artboards(&[('A', None), ('\u{301}', None), ('Á', None)])?, None);
        for components in ["Á=A", "Á=\u{301},\u{301}=A"] {
            let features = json!({"components":components,"glyphMetrics":{"A":{"advance":0,"leftBearing":30}}});
            let error = session.execute("document.setFontSettings", &json!({"family":"Draft","features":features})).unwrap_err().to_string();
            assert!(error.contains("Start a spacing glyph with a component that has an advance.\nÁ"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn weight_anchors_are_compared_after_custom_bearings_move_them() -> crate::Result<()> {
        // A starts at X=120 and B at X=150. A left bearing of 30 moves both anchors to X=130.
        let doc = component_artboards(&[
            ('A', Some(Rect::new(0., 0., 200., 600.))),
            ('B', Some(Rect::new(30., 0., 230., 600.))),
            ('\u{301}', Some(Rect::new(0., 0., 60., 80.))),
        ])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = |b_anchor: &str| {
            json!({
                "weightMasters": "A=B",
                "baseAnchors": format!("A=top:220:700,B=top:{b_anchor}:700"),
                "markAnchors": "\u{301}=top:30:0",
                "glyphMetrics": {"A": {"advance": 400, "leftBearing": 30}, "B": {"advance": 400, "leftBearing": 30}},
            })
        };
        session.execute("document.setFontSettings", &json!({"family":"Draft","features":features("250")}))?;
        session.execute("document.exportFont", &json!({"format":"ttf","family":"Draft","features":features("250")}))?;
        let error =
            session.execute("document.exportFont", &json!({"format":"ttf","family":"Draft","features":features("260")})).unwrap_err().to_string();
        assert!(error.contains("Use matching anchors on the glyph and its weight master"), "{error}");
        Ok(())
    }

    #[test]
    fn save_settings_defers_anchors_of_a_glyph_composed_from_a_custom_bearing() -> crate::Result<()> {
        // A starts at X=120 and B at X=150. A left bearing of 30 on A moves the composed Á and its anchor from 220 to 130.
        let doc = component_artboards(&[
            ('A', Some(Rect::new(0., 0., 200., 600.))),
            ('B', Some(Rect::new(30., 0., 230., 600.))),
            ('\u{301}', Some(Rect::new(0., 0., 60., 80.))),
            ('Á', None),
        ])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = |b_anchor: &str| {
            json!({
                "components": "Á=A",
                "weightMasters": "Á=B",
                "baseAnchors": format!("Á=top:220:700,B=top:{b_anchor}:700"),
                "markAnchors": "\u{301}=top:30:0",
                "glyphMetrics": {"A": {"advance": 400, "leftBearing": 30}},
            })
        };
        session.execute("document.setFontSettings", &json!({"family":"Draft","features":features("130")}))?;
        session.execute("document.exportFont", &json!({"format":"ttf","family":"Draft","features":features("130")}))?;
        let error =
            session.execute("document.exportFont", &json!({"format":"ttf","family":"Draft","features":features("140")})).unwrap_err().to_string();
        assert!(error.contains("Use matching anchors on the glyph and its weight master"), "{error}");
        Ok(())
    }

    #[test]
    fn an_unanchored_combining_mark_keeps_no_custom_advance_when_marks_are_positioned() -> crate::Result<()> {
        let mark = Some(Rect::new(0., 0., 60., 80.));
        let doc = component_artboards(&[('A', Some(Rect::new(0., 0., 200., 600.))), ('\u{300}', mark), ('\u{301}', mark)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut features = json!({"baseAnchors": "A=top:220:700", "glyphMetrics": {"\u{300}": {"advance": 60, "leftBearing": 0}}});
        // Without positioned marks the font has no mark class, so the advance is kept.
        session.execute("document.exportFont", &json!({"format":"ttf","family":"Marks","features":features}))?;
        features["markAnchors"] = json!("\u{301}=top:30:0");
        let save = json!({"family":"Marks","features":features});
        let export = json!({"format":"ttf","family":"Marks","features":features});
        for (command, params) in [("document.setFontSettings", save), ("document.exportFont", export)] {
            let error = session.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains("Use an advance of 0 for a combining mark in a font that positions marks.\n\u{300}"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn fitted_margins_move_composed_glyphs_and_their_anchors() -> crate::Result<()> {
        let command = "document.exportFont";
        let base = Some(Rect::new(0., 0., 200., 600.));
        // The mark is drawn 30 units further right than the bases, so fitting moves it farther.
        let doc = component_artboards(&[('A', base), ('B', base), ('\u{301}', Some(Rect::new(30., 0., 90., 80.))), ('Á', None)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"components": "Á=A+\u{301}@anchor", "baseAnchors": "A=top:220:700,B=top:220:700", "markAnchors": "\u{301}=top:150:0"});
        let result = session.execute(command, &json!({"format":"ttf","family":"Fitted","autoSpace":true,"margin":40,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let bounds = |ch| face.glyph_index(ch).and_then(|id| face.glyph_bounding_box(id).map(|b| (b.x_min, b.y_min, b.x_max, b.y_max)));
        // A moves from 120 to the 40-unit margin, and its anchor moves with it to 140.
        // The mark moves from 150 to 40, so its anchor is at 40 and the accent starts at 140 - 40 + 40.
        assert_eq!(bounds('A'), Some((40, 0, 240, 600)));
        assert_eq!(bounds('Á'), Some((40, 0, 240, 780)));
        let advance = |ch| face.glyph_index(ch).and_then(|id| face.glyph_hor_advance(id));
        assert_eq!((advance('A'), advance('Á')), (Some(280), Some(280)));
        let font = harfrust::FontRef::from_index(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let data = harfrust::ShaperData::new(&font);
        let shaper = data.shaper(&font).build();
        let mut text = harfrust::UnicodeBuffer::new();
        text.push_str("B\u{301}");
        text.guess_segment_properties();
        let shaped = shaper.shape(text, harfrust::ShapeOptions::new());
        let mark = shaped.glyph_positions().get(1).ok_or_else(|| bad(command, "Missing mark."))?;
        // B's anchor at 140 less the mark's anchor at 40, measured from the pen after B's 280-unit advance.
        assert_eq!((mark.x_offset, mark.y_offset), (140 - 40 - 280, 700));
        Ok(())
    }

    #[test]
    fn component_kerning_ignores_an_unanchored_nonspacing_mark() -> crate::Result<()> {
        let doc = component_artboards(&[
            ('A', Some(Rect::new(-100., 80., 80., 650.))),
            ('V', Some(Rect::new(-100., 80., 80., 650.))),
            ('\u{300}', Some(Rect::new(-100., 80., 80., 650.))),
            ('\u{301}', Some(Rect::new(-100., 80., 80., 650.))),
        ])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"baseAnchors": "A=top:200:700", "markAnchors": "\u{301}=top:0:0"});
        let result = session.execute("document.suggestKerning", &json!({"sample": "A\u{300}V", "features": features}))?;
        let plain = session.execute("document.suggestKerning", &json!({"sample": "AV"}))?;
        assert_eq!(result["pairs"], plain["pairs"]);
        let result = session.execute("document.suggestKerning", &json!({"sample": "A\u{300}V", "pairs": "A\u{300} -20", "features": features}));
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    fn standalone_metrics_export_visible_glyphs_with_zero_signed_area() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut glyph = Rect::new(0., 0., 160., 200.).to_path(0.1);
        glyph.extend(Rect::new(260., 0., 420., 200.).to_path(0.1).reverse_subpaths());
        assert_eq!(glyph.area(), 0.);
        let doc = metric_artboards([('A', glyph)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [false, true] {
            let result = session.execute(
                command,
                &json!({"format":"ttf","family":"Visible Fill","autoSpace":auto_space,"features":{"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let glyph = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let bounds = face.glyph_bounding_box(glyph).ok_or_else(|| bad(command, "Missing A outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(glyph)), (30, 450, Some(600)), "auto spacing {auto_space}");
        }
        Ok(())
    }

    #[test]
    fn saved_font_metrics_reach_the_export_and_report_omitted_ufo_extents() -> crate::Result<()> {
        let command = "document.exportFont";
        let block = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        let low = Rect::new(0., 0., 200., 100.).to_path(0.1);
        session.add_document(metric_artboards([('A', block.clone()), ('H', block), ('x', low)])?, None);
        let metrics = json!({"ascent":950,"descent":-250,"lineGap":90,"spaceAdvance":420});
        assert!(
            session.execute("document.suggestKerning", &json!({"features":{"fontMetrics":{"ascent":-1}}})).is_err(),
            "suggestions reject the metrics that saving rejects"
        );
        assert!(
            session.execute("document.setFontSettings", &json!({"family":"Saved","features":{"fontMetrics":{"ascent":-1}}})).is_err(),
            "an ascent below zero is rejected"
        );
        assert!(
            session.execute("document.setFontSettings", &json!({"family":"Saved","features":{"fontMetrics":{"spaceAdvance":"wide"}}})).is_err(),
            "a space advance that is not a number is rejected"
        );
        session.execute("document.setFontSettings", &json!({"family":"Saved","features":{"fontMetrics":metrics}}))?;
        let result = session.execute(command, &json!({"format":"ttf"}))?;
        assert!(result.get("warnings").is_none());
        let bytes =
            result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert_eq!((face.ascender(), face.descender(), face.line_gap()), (950, -250, 90));
        assert_eq!(face.glyph_index(' ').and_then(|id| face.glyph_hor_advance(id)), Some(420));
        let top = |ch: char| face.glyph_index(ch).and_then(|id| face.glyph_bounding_box(id)).map(|b| b.y_max);
        assert!(top('x') < top('H'), "the x glyph is shorter than the H glyph");
        assert_eq!((face.capital_height(), face.x_height()), (top('H'), top('x')), "unset heights take the H and x glyph tops");
        let suggested = session.execute("document.suggestKerning", &json!({"sample":"A\u{a0}A B"}))?;
        assert_eq!(suggested["unmapped"], "B", "both spaces export with the space glyph");

        let mut tall = BezPath::new();
        tall.move_to((0., 0.));
        tall.quad_to((250., 110_000.), (500., 0.));
        tall.close_path();
        // A matching foot keeps the outline's center on the artboard while only the ascent overflows.
        tall.extend(Rect::new(0., -55_000., 500., -54_000.).to_path(0.1));
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', tall)])?, None);
        let result = session.execute(command, &json!({"format":"ufoz","family":"Tall"}))?;
        assert_eq!(result["warnings"], json!(["UFOZ omits Windows ascent above 65,535 font units."]));
        Ok(())
    }

    #[test]
    fn font_metric_suggestions_ignore_inherited_metrics_for_remapped_glyphs() -> crate::Result<()> {
        let block = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', block.clone()), ('V', block.clone()), ('B', block)])?, None);
        let features = json!({"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}});
        session.execute("document.setFontSettings", &json!({"family":"Remapped","sequence":"AVB","features":features}))?;
        let command = "document.suggestKerning";
        let original = session.execute(command, &json!({"sample":"AV"}))?;
        let remapped = session.execute(command, &json!({"sample":"AV","sequence":"AVC"}))?;
        assert_eq!(remapped["pairs"], original["pairs"]);
        let sampled = session.execute(command, &json!({"sample":"AVB","sequence":"AVC"}))?;
        assert_eq!(sampled["unmapped"], "B", "a remapped sampled character is skipped");
        assert_eq!(sampled["pairs"], original["pairs"]);
        assert!(
            session.execute(command, &json!({"sample":"AV","sequence":"AVC","features":features})).is_err(),
            "explicit invalid input is still rejected"
        );
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","sequence":"AVC"})).is_err(), "a full export validates every metric");
        Ok(())
    }

    struct ContourCount(usize);

    impl ttf_parser::OutlineBuilder for ContourCount {
        fn move_to(&mut self, _: f32, _: f32) {
            self.0 += 1;
        }
        fn line_to(&mut self, _: f32, _: f32) {}
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {}
    }

    /// The left edge of the contours wider than 10 units, which leaves out narrow canceled contours.
    struct VisibleLeft(f32, f32, f32);

    impl VisibleLeft {
        fn new() -> Self {
            Self(f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY)
        }
        fn point(&mut self, x: f32) {
            self.1 = self.1.min(x);
            self.2 = self.2.max(x);
        }
        fn finish(&mut self) {
            if self.2 - self.1 > 10. {
                self.0 = self.0.min(self.1);
            }
            (self.1, self.2) = (f32::INFINITY, f32::NEG_INFINITY);
        }
    }

    impl ttf_parser::OutlineBuilder for VisibleLeft {
        fn move_to(&mut self, x: f32, _: f32) {
            self.finish();
            self.point(x);
        }
        fn line_to(&mut self, x: f32, _: f32) {
            self.point(x);
        }
        fn quad_to(&mut self, x1: f32, _: f32, x: f32, _: f32) {
            self.point(x1);
            self.point(x);
        }
        fn curve_to(&mut self, x1: f32, _: f32, x2: f32, _: f32, x: f32, _: f32) {
            self.point(x1);
            self.point(x2);
            self.point(x);
        }
        fn close(&mut self) {
            self.finish();
        }
    }

    fn two_contours(first: Rect, second: Rect) -> BezPath {
        let mut path = first.to_path(0.1);
        path.extend(second.to_path(0.1).iter());
        path
    }

    #[test]
    fn weight_masters_keep_matching_drawn_contours_with_automatic_margins() -> crate::Result<()> {
        let command = "document.exportFont";
        // The light stem overlaps itself and the heavy stems do not, so only the drawn contours match.
        let light = two_contours(Rect::new(0., 0., 150., 200.), Rect::new(50., 0., 200., 200.));
        let heavy = two_contours(Rect::new(0., 0., 120., 200.), Rect::new(140., 0., 260., 200.));
        let doc = metric_artboards([('A', light), ('B', heavy), ('V', Rect::new(0., 0., 200., 200.).to_path(0.1))])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B"});
        let result = session.execute(command, &json!({"format":"ttf","family":"Drawn Masters","autoSpace":true,"margin":50,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert!(face.is_variable());
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let mut contours = ContourCount(0);
        let bounds = face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
        // Both drawn contours are kept, and the margins are measured from the visible fill.
        assert_eq!(contours.0, 2);
        assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(a)), (50, 250, Some(300)));
        let suggestions = session.execute("document.suggestKerning", &json!({"sample":"AV","autoSpace":true,"margin":50,"features":features}))?;
        assert_eq!(suggestions["pairs"], "AV -50");
        Ok(())
    }

    #[test]
    fn weight_masters_use_matching_combined_fills_with_custom_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        // The light drawing repeats its contour, so only the combined fills match the heavy drawing.
        let light = two_contours(Rect::new(0., 0., 200., 200.), Rect::new(0., 0., 200., 200.));
        let doc =
            metric_artboards([('A', light), ('B', Rect::new(0., 0., 260., 200.).to_path(0.1)), ('V', Rect::new(0., 0., 200., 200.).to_path(0.1))])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let metric = json!({"advance":600,"leftBearing":30});
        for (metrics, pair) in [(json!({"A":metric}), "AV -440"), (json!({"B":metric}), "AV -350"), (json!({"A":metric,"B":metric}), "AV -440")] {
            for true_type in [true, false] {
                let features = json!({"weightMasters":"A=B","trueTypeBearings":true_type,"glyphMetrics":metrics});
                let case = format!("metrics {metrics}, TrueType bearings {true_type}");
                let result = session
                    .execute(command, &json!({"format":"ttf","family":"Combined Masters","autoSpace":false,"margin":50,"features":features}))?;
                let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
                let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
                let mut contours = ContourCount(0);
                let bounds = face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
                assert_eq!(contours.0, 1, "{case}");
                if metrics.get("A").is_some() {
                    assert_eq!((bounds.x_min, face.glyph_hor_advance(a)), (30, Some(600)), "{case}");
                }
                let suggestions =
                    session.execute("document.suggestKerning", &json!({"sample":"AV","autoSpace":false,"margin":50,"features":features}))?;
                assert_eq!(suggestions["pairs"], pair, "{case}");
            }
        }
        Ok(())
    }

    /// Adds a rectangle and its reverse, which cancel under the nonzero rule.
    fn with_canceled(mut path: BezPath, canceled: Rect) -> BezPath {
        let canceled = canceled.to_path(0.1);
        path.extend(canceled.iter());
        path.extend(canceled.reverse_subpaths());
        path
    }

    fn av_suggestion(session: &mut crate::Session, params: &serde_json::Value) -> crate::Result<i16> {
        let command = "document.suggestKerning";
        let result = session.execute(command, params)?;
        let pairs = result["pairs"].as_str().ok_or_else(|| bad(command, "Missing suggestions."))?;
        crate::font_design::parse_pairs(pairs)
            .map_err(|error| bad(command, error))?
            .into_iter()
            .find_map(|(left, right, delta)| (left == 'A' && right == 'V').then_some(delta))
            .ok_or_else(|| bad(command, "Missing AV suggestion."))
    }

    #[test]
    fn kerning_uses_the_exported_family_contours_when_the_sample_leaves_out_a_master() -> crate::Result<()> {
        // Only the combined fills match, and the drawn light contours reach left of the visible fill.
        let light = with_canceled(Rect::new(100., 0., 300., 200.).to_path(0.1), Rect::new(0., 0., 50., 200.));
        let doc =
            metric_artboards([('A', light), ('B', Rect::new(0., 0., 260., 200.).to_path(0.1)), ('V', Rect::new(0., 0., 200., 200.).to_path(0.1))])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for true_type in [true, false] {
            let features = json!({"weightMasters":"A=B","trueTypeBearings":true_type,"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
            let params = |sample: &str| json!({"sample":sample,"autoSpace":false,"margin":50,"features":features});
            let without_master = av_suggestion(&mut session, &params("AV"))?;
            assert_eq!(without_master, av_suggestion(&mut session, &params("AVB"))?, "TrueType bearings {true_type}");
        }
        Ok(())
    }

    #[test]
    fn kerning_measures_the_visible_fill_of_drawn_weight_masters() -> crate::Result<()> {
        let suggestion = |light: BezPath, heavy: BezPath| -> crate::Result<i16> {
            let doc = metric_artboards([('A', light), ('B', heavy), ('V', Rect::new(0., 0., 200., 200.).to_path(0.1))])?;
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            av_suggestion(&mut session, &json!({"sample":"AV","autoSpace":true,"margin":50,"features":{"weightMasters":"A=B"}}))
        };
        let plain = suggestion(Rect::new(0., 0., 200., 200.).to_path(0.1), Rect::new(0., 0., 260., 200.).to_path(0.1))?;
        // The drawn contours match, and each drawing has canceled contours right of its visible fill.
        let light = with_canceled(Rect::new(0., 0., 200., 200.).to_path(0.1), Rect::new(300., 0., 350., 200.));
        let heavy = with_canceled(Rect::new(0., 0., 260., 200.).to_path(0.1), Rect::new(400., 0., 450., 200.));
        assert_eq!(suggestion(light, heavy)?, plain);
        Ok(())
    }

    #[test]
    fn weight_masters_use_combined_fills_when_drawn_contours_collapse() -> crate::Result<()> {
        let command = "document.exportFont";
        // The drawn contours match, but the narrow canceled contours collapse when they are rounded:
        // in place, or only once the margin moves the visible fill from x=0.25 to a whole unit.
        for (left, canceled) in [(0., 300.), (0.25, 300.4)] {
            let light = with_canceled(Rect::new(left, 0., left + 200., 200.).to_path(0.1), Rect::new(canceled, 0., canceled + 0.2, 200.));
            let heavy = with_canceled(Rect::new(left, 0., left + 260., 200.).to_path(0.1), Rect::new(canceled + 100., 0., canceled + 100.2, 200.));
            let doc = metric_artboards([('A', light), ('B', heavy)])?;
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let result = session.execute(
                command,
                &json!({"format":"ttf","family":"Collapsed Masters","autoSpace":true,"margin":50,"features":{"weightMasters":"A=B"}}),
            )?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let mut contours = ContourCount(0);
            let bounds = face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
            assert_eq!((contours.0, bounds.x_min, bounds.x_max), (1, 50, 250), "left edge {left}");
        }
        Ok(())
    }

    #[test]
    fn weight_masters_keep_drawn_contours_that_collapse_only_at_a_fitted_margin() -> crate::Result<()> {
        let command = "document.exportFont";
        // The narrow canceled contours survive rounding in place and collapse only once a margin moves the visible fill.
        let light = with_canceled(Rect::new(0.25, 0., 200.25, 200.).to_path(0.1), Rect::new(300.4, 0., 300.6, 200.));
        let heavy = with_canceled(Rect::new(0.25, 0., 260.25, 200.).to_path(0.1), Rect::new(400.4, 0., 400.6, 200.));
        let doc = metric_artboards([('A', light), ('B', heavy)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute(command, &json!({"format":"ttf","family":"In Place","autoSpace":false,"features":{"weightMasters":"A=B"}}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let mut contours = ContourCount(0);
        face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
        assert_eq!(contours.0, 3);
        Ok(())
    }

    #[test]
    fn weight_masters_keep_drawn_contours_that_collapse_only_at_their_artboard_position() -> crate::Result<()> {
        let command = "document.exportFont";
        // The narrow canceled contours round to one unit where the artboard puts them and survive once the margin moves the visible fill.
        let light = with_canceled(Rect::new(0.7, 0., 200.7, 200.).to_path(0.1), Rect::new(300.1, 0., 300.3, 200.));
        let heavy = with_canceled(Rect::new(0.7, 0., 260.7, 200.).to_path(0.1), Rect::new(400.1, 0., 400.3, 200.));
        let doc = metric_artboards([('A', light), ('B', heavy)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result =
            session.execute(command, &json!({"format":"ttf","family":"Fitted","autoSpace":true,"margin":50,"features":{"weightMasters":"A=B"}}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let mut contours = ContourCount(0);
        let bounds = face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
        assert_eq!((contours.0, bounds.x_min), (3, 50));
        Ok(())
    }

    #[test]
    fn weight_masters_keep_wide_drawn_contours_at_their_artboard_position() -> crate::Result<()> {
        let command = "document.exportFont";
        // The canceled contours span 16,300 units, which fits the coordinate limits only where the artboard places them.
        let wide = |ink: Rect| with_canceled(with_canceled(ink.to_path(0.1), Rect::new(-8000., 0., -7950., 200.)), Rect::new(8250., 0., 8300., 200.));
        let doc = metric_artboards([('A', wide(Rect::new(0., 0., 200., 200.))), ('B', wide(Rect::new(0., 0., 260., 200.)))])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute(command, &json!({"format":"ttf","family":"Wide","autoSpace":false,"features":{"weightMasters":"A=B"}}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let mut contours = ContourCount(0);
        face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
        assert_eq!(contours.0, 5);
        Ok(())
    }

    #[test]
    fn cff_kerning_converts_drawn_weight_masters_before_measuring_them() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let base = BezPath::from_svg("M0,0 L200,0 L200,4 L0,4 Z M150,0 L184,0 L224,4 L150,4 Z").map_err(|error| bad(command, error.to_string()))?;
        let right = Rect::new(0., 0., 200., 2.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', base.clone()), ('H', base), ('V', right)])?, None);
        // Auto Space moves the left edges to 50 and gives A an advance of 324. At the top of V,
        // A's sloped edge is at 254 after rounding its endpoints, as the exported CFF outline has it.
        let gap = 324 + 50 - 254;
        let features = json!({"trueTypeBearings":false,"weightMasters":"A=H"});
        let suggestion = session.execute(command, &json!({"sample":"AV","autoSpace":true,"margin":50,"gap":gap,"features":features}))?;
        assert_eq!(suggestion["pairs"], "");
        Ok(())
    }

    #[test]
    fn kerning_falls_back_to_visible_fill_for_a_master_the_sample_leaves_out() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        for (name, rect) in [("B", Rect::new(700., 0., 16720., 1000.)), ("V", Rect::new(16800., 0., 17400., 1000.))] {
            let mut board = doc.artboards[0].clone();
            board.id = doc.artboards.len() as u32 + 1;
            board.name = name.into();
            board.rect = rect;
            doc.artboards.push(board);
        }
        let layer = doc.layers[0].id;
        // A has canceled contours left of its ink. Fitting B's margin moves its canceled contour past the coordinate limit.
        let light = with_canceled(Rect::new(100., 500., 300., 700.).to_path(0.1), Rect::new(0., 500., 50., 700.));
        let heavy = with_canceled(Rect::new(710., 500., 970., 700.).to_path(0.1), Rect::new(700. + 15950., 500., 700. + 16000., 700.));
        let right = Rect::new(16800., 500., 17000., 700.).to_path(0.1);
        for (index, outline) in [light, heavy, right].into_iter().enumerate() {
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","trueTypeBearings":false,"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let params = |sample: &str| json!({"sample":sample,"autoSpace":true,"margin":50,"features":features});
        assert_eq!(av_suggestion(&mut session, &params("AV"))?, av_suggestion(&mut session, &params("AVB"))?);
        Ok(())
    }

    #[test]
    fn weight_masters_fall_back_to_visible_fill_together_without_custom_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id += 1;
        board.name = "B".into();
        board.rect = Rect::new(16100., 0., 32120., 1000.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        // Fitting the margin moves only the light canceled contour past the coordinate limit.
        for (index, shift, canceled) in [(0, 0., 15950.), (1, 16100., 15000.)] {
            let outline = with_canceled(
                Rect::new(shift + 10., 500., shift + 210., 700.).to_path(0.1),
                Rect::new(shift + canceled, 500., shift + canceled + 50., 700.),
            );
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute(command, &json!({"format":"ttf","family":"Fallback","autoSpace":true,"features":{"weightMasters":"A=B"}}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let mut contours = ContourCount(0);
        let bounds = face.outline_glyph(a, &mut contours).ok_or_else(|| bad(command, "Missing A outline."))?;
        assert_eq!((contours.0, bounds.x_min, bounds.x_max), (1, 50, 250));
        Ok(())
    }

    #[test]
    fn metric_defaults_for_a_weight_master_use_the_exported_family_contours() -> crate::Result<()> {
        // Only the combined fills match, and the heavy drawing has canceled contours left of its visible fill.
        let bearing = |heavy: BezPath| -> crate::Result<i16> {
            let doc = metric_artboards([('A', Rect::new(0., 0., 200., 200.).to_path(0.1)), ('B', heavy)])?;
            let features = Features { weight_masters: "A=B".into(), true_type_bearings: Some(false), ..Features::default() };
            let letters = collect_for_metric_defaults(&doc, "", 800, false, 50, &features, 'B').map_err(|error| bad("document.exportFont", error))?;
            features.default_bearing(&letters, 'B').map_err(|error| bad("document.exportFont", error))
        };
        let plain = bearing(Rect::new(100., 0., 360., 200.).to_path(0.1))?;
        assert_eq!(bearing(with_canceled(Rect::new(100., 0., 360., 200.).to_path(0.1), Rect::new(0., 0., 50., 200.)))?, plain);
        Ok(())
    }

    #[test]
    fn saved_metric_defaults_keep_weight_master_ink_in_place() -> crate::Result<()> {
        let command = "document.exportFont";
        // Both drawings have canceled contours left of the ink. The light ones convert at both positions. The narrow
        // heavy ones round to nothing where the artboard puts them and survive once the margin moves the visible fill.
        let light = with_canceled(Rect::new(100.7, 0., 300.7, 200.).to_path(0.1), Rect::new(0.1, 0., 0.9, 200.));
        let heavy = with_canceled(Rect::new(100.7, 0., 360.7, 200.).to_path(0.1), Rect::new(0.1, 0., 0.3, 200.));
        let doc = metric_artboards([('A', light), ('B', heavy)])?;
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        let mut features = Features { weight_masters: "A=B".into(), ..Features::default() };
        // The defaults of one glyph are saved while the other glyph keeps automatic margins.
        for ch in ['A', 'B'] {
            features.glyph_metrics.clear();
            let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, ch).map_err(|error| bad(command, error))?;
            let (_, advance) = letters.get(&ch).ok_or_else(|| bad(command, "Missing default metrics."))?;
            let left_bearing = features.default_bearing(&letters, ch).map_err(|error| bad(command, error))?;
            features.glyph_metrics.insert(ch, GlyphMetrics { advance: *advance, left_bearing });
            let result = session.execute(command, &json!({"format":"ttf","family":"Defaults","autoSpace":true,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let id = face.glyph_index(ch).ok_or_else(|| bad(command, "Missing glyph."))?;
            // The visible fill starts where automatic margins put it. Kept canceled contours are about one unit wide.
            let mut visible = VisibleLeft::new();
            face.outline_glyph(id, &mut visible).ok_or_else(|| bad(command, "Missing outline."))?;
            assert_eq!(visible.0, 50., "after saving {ch}");
        }
        Ok(())
    }

    #[test]
    fn font_metric_overrides_keep_a_fitted_wide_glyph_exportable_and_measurable() -> crate::Result<()> {
        let command = "document.exportFont";
        for (left, right, expected_advance, rounded_pair) in [(900., 920., 500, "AA -50"), (900.01, 920.03, 501, "AA -51")] {
            let mut doc = Document::new(1000., 50.);
            doc.artboards[0].name = "A".into();
            let layer = doc.layers[0].id;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(left, 5., right, 40.)), Appearance::default_art());
            doc.insert(Some(layer), 0, node).map_err(|error| bad(command, error.to_string()))?;
            let mut session = crate::Session::new();
            session.add_document(doc.clone(), None);
            for (format, bearing_model) in [("ttf", true), ("otf", false)] {
                let mut features = Features { true_type_bearings: Some(bearing_model), ..Default::default() };
                let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
                let (_, advance) = letters.get(&'A').ok_or_else(|| bad(command, "Missing default A metrics."))?;
                let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
                let fitted = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"features":features}))?;
                features.glyph_metrics.insert('A', GlyphMetrics { advance: *advance, left_bearing });
                let result = session.execute(command, &json!({"format":format,"family":"Wide","autoSpace":true,"features":features}))?;
                let bytes =
                    result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
                let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
                let bbox = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing ink."))?;
                assert_eq!((bbox.x_min, bbox.x_max, face.glyph_hor_advance(id)), (50, 450, Some(expected_advance)));
                let measured = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"features":features}))?;
                assert_eq!(fitted["pairs"], if bearing_model { "AA -50" } else { rounded_pair });
                assert_eq!(measured["pairs"], rounded_pair);
                features.glyph_metrics.get_mut(&'A').ok_or_else(|| bad(command, "Missing custom A metrics."))?.left_bearing = 15900;
                assert!(session.execute(command, &json!({"format":format,"family":"Wide","autoSpace":true,"features":features})).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn font_metric_defaults_ignore_canceled_contours_outside_the_fit() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut glyph = Rect::new(10., 100., 210., 300.).to_path(0.1);
        let canceled = Rect::new(15950., 100., 16000., 300.).to_path(0.1);
        glyph.extend(canceled.iter());
        glyph.extend(canceled.reverse_subpaths());
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&glyph), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| bad(command, error.to_string()))?;
        let mut features = Features::default();
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute(command, &json!({"format":"ttf","family":"Canceled","autoSpace":true,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let bbox = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing ink."))?;
        assert_eq!((bbox.x_min, bbox.x_max, face.glyph_hor_advance(id)), (50, 250, Some(300)));
        Ok(())
    }

    #[test]
    fn font_metric_master_pairs_resolve_compatible_visible_contours_when_needed() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id += 1;
        board.name = "B".into();
        board.rect = Rect::new(16100., 0., 32120., 1000.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        for (index, shift) in [0., 16100.].into_iter().enumerate() {
            let mut outline = Rect::new(shift + 10., 500., shift + 210., 700.).to_path(0.1);
            let canceled = Rect::new(shift + 15950., 500., shift + 16000., 700.).to_path(0.1);
            outline.extend(canceled.iter());
            outline.extend(canceled.reverse_subpaths());
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"B":{"advance":600,"leftBearing":60}}});
        let result = session.execute(command, &json!({"format":"ttf","family":"Master Limits","autoSpace":true,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert!(face.is_variable());
        for (character, expected) in [('A', (50, 250, Some(300))), ('B', (60, 260, Some(600)))] {
            let id = face.glyph_index(character).ok_or_else(|| bad(command, format!("Missing glyph {character}.")))?;
            let bounds = face.glyph_bounding_box(id).ok_or_else(|| bad(command, format!("Missing outline for {character}.")))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(id)), expected, "glyph {character}");
        }
        let suggestions = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"margin":50,"features":features}))?;
        assert_eq!(suggestions["pairs"], "AA -50");
        Ok(())
    }

    #[test]
    fn kerning_uses_exported_weight_master_fill_regardless_of_sample() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let mut doc = Document::new(16020., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (ch, left, canceled)) in [('A', 100., Some(10.)), ('B', 10., Some(15950.)), ('V', 10., None)].into_iter().enumerate() {
            let x = index as f64 * 16100.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 16020., 1000.);
            doc.artboards.push(board);
            let mut outline = Rect::new(x + left, 500., x + left + 200., 700.).to_path(0.1);
            if let Some(canceled) = canceled {
                let canceled = Rect::new(x + canceled, 500., x + canceled + 50., 700.).to_path(0.1);
                outline.extend(canceled.iter());
                outline.extend(canceled.reverse_subpaths());
            }
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let mut suggest_av = |sample| {
            let result = session.execute(command, &json!({"sample":sample,"autoSpace":true,"margin":50,"gap":50,"features":features}))?;
            let pairs = result["pairs"].as_str().ok_or_else(|| bad(command, "Missing suggestions."))?;
            crate::font_design::parse_pairs(pairs)
                .map_err(|error| bad(command, error))?
                .into_iter()
                .find_map(|(left, right, delta)| (left == 'A' && right == 'V').then_some(delta))
                .ok_or_else(|| bad(command, "Missing AV suggestion."))
        };
        let av = suggest_av("AV")?;
        assert_eq!(av, suggest_av("AVB")?, "adding B must preserve the AV suggestion");

        let result = session
            .execute("document.exportFont", &json!({"format":"ttf","family":"Master Fill","autoSpace":true,"margin":50,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let v = face.glyph_index('V').ok_or_else(|| bad(command, "Missing V."))?;
        let a_bounds = face.glyph_bounding_box(a).ok_or_else(|| bad(command, "Missing A outline."))?;
        let v_bounds = face.glyph_bounding_box(v).ok_or_else(|| bad(command, "Missing V outline."))?;
        let a_advance = face.glyph_hor_advance(a).ok_or_else(|| bad(command, "Missing A advance."))?;
        let exported_gap = i32::from(a_advance) + i32::from(v_bounds.x_min) - i32::from(a_bounds.x_max);
        assert_eq!(exported_gap + i32::from(av), 50, "the suggestion must reach the target gap in the exported font");
        Ok(())
    }

    #[test]
    fn cff_kerning_sample_skips_an_unneeded_open_weight_master() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, ch) in ['A', 'B', 'V'].into_iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let path = if ch == 'B' {
                let mut open = BezPath::new();
                open.move_to((x + 20., 150.));
                open.line_to((x + 210., 650.));
                open.line_to((x + 320., 150.));
                PathData::from_bezpath(&open)
            } else {
                shapes::rectangle(Rect::new(x + 20., 150., x + 340., 700.))
            };
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let params = |sample, true_type| {
            json!({"sample":sample,"autoSpace":true,"features":{
                "trueTypeBearings":true_type,"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}
            }})
        };
        let result = session.execute(command, &params("AV", false))?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "{result}");
        let mut mixed_metrics = params("AV", true);
        mixed_metrics["features"]["glyphMetrics"] = json!({"V":{"advance":600,"leftBearing":30}});
        for options in [params("AV", true), params("BV", false), mixed_metrics] {
            let error = session.execute(command, &options).expect_err("This output needs the open glyph B");
            assert!(error.to_string().contains("Close all paths"), "{error}");
        }
        let mut reverse_only = params("AV", true);
        reverse_only["features"]["glyphMetrics"] = json!({"V":{"advance":600,"leftBearing":30}});
        reverse_only["features"]["weightMasters"] = json!("");
        let standalone = session.execute(command, &reverse_only)?;
        for (heavy, intermediate) in [("B=A", json!({})), ("B=H", json!({"650":"B=A"})), ("B=A, A=V", json!({}))] {
            reverse_only["features"]["weightMasters"] = json!(heavy);
            reverse_only["features"]["intermediateMasters"] = intermediate;
            assert_eq!(session.execute(command, &reverse_only)?, standalone);
        }
        reverse_only["features"]["glyphMetrics"]["A"] = json!({"advance":600,"leftBearing":30});
        let error = session.execute(command, &reverse_only).expect_err("B can now trigger the shared fallback");
        assert!(error.to_string().contains("Close all paths"), "{error}");
        Ok(())
    }

    #[test]
    fn custom_metric_weight_masters_keep_compatible_contours_when_optional_fit_fails() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id += 1;
        board.name = "B".into();
        board.rect = Rect::new(16100., 0., 32120., 1000.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        for (index, offset, second, canceled) in [
            (0, 0., Rect::new(30., 520., 90., 580.), Rect::new(400., 500., 450., 700.)),
            (1, 16100., Rect::new(210., 500., 310., 700.), Rect::new(15950., 500., 16000., 700.)),
        ] {
            let mut outline = Rect::new(10., 500., 110., 700.).to_path(0.1);
            outline.extend(second.to_path(0.1).iter());
            let canceled = canceled.to_path(0.1);
            outline.extend(canceled.iter());
            outline.extend(canceled.reverse_subpaths());
            outline.apply_affine(Affine::translate((offset, 0.)));
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [false, true] {
            let result = session.execute(
                command,
                &json!({"format":"ttf","family":"Compatible Masters","autoSpace":auto_space,"margin":50,
                    "features":{"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":10},"B":{"advance":600,"leftBearing":10}}}}),
            )?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let glyph = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            assert_eq!(face.glyph_hor_advance(glyph), Some(600));
            assert!(face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).is_some());
            assert_eq!(face.glyph_hor_advance(glyph), Some(600));
        }
        Ok(())
    }

    #[test]
    fn accepting_true_type_metrics_keeps_fractional_auto_space_bounds() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(20.2 - 120., 0., 120.6 - 120., 200.).to_path(0.1);
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features::default();
        let defaults = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let metric =
            GlyphMetrics { advance: defaults[&'A'].1, left_bearing: features.default_bearing(&defaults, 'A').map_err(|error| bad(command, error))? };
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for explicit in [false, true] {
            if explicit {
                features.glyph_metrics.insert('A', metric);
            }
            let result =
                session.execute(command, &json!({"format":"ttf","family":"Fractional Bounds","autoSpace":true,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let glyph = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let bounds = face.glyph_bounding_box(glyph).ok_or_else(|| bad(command, "Missing outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(glyph)), (50, 150, Some(201)));
        }
        Ok(())
    }

    #[test]
    fn cff_kerning_matches_both_rounded_glyphs_with_explicit_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let left = Rect::new(20.25 - 120., 0., 120.25 - 120., 200.).to_path(0.1);
        let right = Rect::new(20.75 - 120., 0., 120.75 - 120., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', left), ('V', right)])?, None);
        let features = json!({"trueTypeBearings":false,"glyphMetrics":{"A":{"advance":200,"leftBearing":30},"V":{"advance":200,"leftBearing":30}}});
        let result = session.execute(command, &json!({"format":"otf","family":"Rounded Kerning","features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        for ch in ['A', 'V'] {
            let glyph = face.glyph_index(ch).ok_or_else(|| bad(command, "Missing glyph."))?;
            let bounds = face.glyph_bounding_box(glyph).ok_or_else(|| bad(command, "Missing outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(glyph)), (30, 130, Some(200)));
        }
        let result = session.execute("document.suggestKerning", &json!({"sample":"AV","gap":50,"features":features}))?;
        assert_eq!(result["pairs"], "AV -50");
        Ok(())
    }

    #[test]
    fn custom_metrics_export_when_optional_fill_exceeds_the_budget() -> crate::Result<()> {
        let command = "document.exportFont";
        let contour = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let mut glyph = BezPath::new();
        for _ in 0..2100 {
            glyph.extend(contour.iter());
        }
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        let mut export = |auto_space, features| {
            session.execute(command, &json!({"format":"ttf","family":"Overlapping","autoSpace":auto_space,"features":features}))
        };
        let Err(crate::EngineError::BadParams { msg, .. }) = export(true, json!({})) else {
            panic!("Fitting the advance must require a visible fill");
        };
        assert!(msg.contains("The glyph paths could not be combined."), "{msg}");
        let metrics = json!({"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        for auto_space in [false, true] {
            let result = export(auto_space, metrics.clone())?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let bounds = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(id)), (30, 230, Some(600)), "auto spacing {auto_space}");
        }
        Ok(())
    }

    #[test]
    fn custom_metrics_fit_origin_within_the_saved_advance() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(-7620.8, 0., 7479.6, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        let mut export = |margin, features| {
            session.execute(command, &json!({"format":"ttf","family":"Wide Glyph","autoSpace":true,"margin":margin,"features":features}))
        };
        let Err(crate::EngineError::BadParams { msg, .. }) = export(500, json!({})) else {
            panic!("The automatic advance must still fit within the limit");
        };
        assert!(msg.contains("16,000-unit advance"), "{msg}");
        let metrics = json!({"glyphMetrics":{"A":{"advance":15800,"leftBearing":900}}});
        for margin in [0, 500] {
            let result = export(margin, metrics.clone())?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let bounds = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(id)), (900, 16000, Some(15800)), "margin {margin}");
        }
        Ok(())
    }

    #[test]
    fn font_metric_defaults_keep_fractional_cff_ink() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(0.2, 0., 200.6, 200.).to_path(0.1);
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features { true_type_bearings: Some(false), ..Default::default() };
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut ink = |features: &Features| {
            let result = session.execute(command, &json!({"format":"otf","family":"Fractional","autoSpace":true,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink(&features)?;
        assert_eq!((fitted.0, fitted.2), (50, Some(301)));
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        assert_eq!(ink(&features)?, fitted, "setting the initial CFF metric preserves ink and advance");
        features.glyph_metrics.get_mut(&'A').unwrap().left_bearing = -25;
        assert_eq!(ink(&features)?.1 + 25, fitted.1 - fitted.0, "a bearing over the origin preserves width");
        Ok(())
    }

    #[test]
    fn true_type_metric_defaults_keep_fractional_fitted_ink() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(0.2, 0., 200.6, 200.).to_path(0.1);
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features::default();
        let defaults = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let metric =
            GlyphMetrics { advance: defaults[&'A'].1, left_bearing: features.default_bearing(&defaults, 'A').map_err(|error| bad(command, error))? };
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut ink = |features: &Features, auto_space| {
            let result =
                session.execute(command, &json!({"format":"ttf","family":"Fractional","autoSpace":auto_space,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink(&features, true)?;
        features.glyph_metrics.insert('A', metric);
        assert_eq!(ink(&features, true)?, fitted, "initializing metrics preserves fitted ink and advance");
        assert_ne!(ink(&features, false)?, fitted, "disabling Auto Space keeps the original rounding origin");
        features.glyph_metrics.clear();
        assert_eq!(ink(&features, false)?, (120, 321, Some(600)), "resetting with Auto Space off restores artboard metrics");
        assert_eq!(ink(&features, true)?, fitted, "resetting with Auto Space on restores fitted metrics");
        let wide = Rect::new(-7500., 0., 7600., 200.).to_path(0.1);
        let wide_doc = metric_artboards([('A', wide)])?;
        let defaults = collect_for_metric_defaults(&wide_doc, "", 800, true, 500, &features, 'A');
        assert!(defaults.is_err(), "the outline and both margins exceed the fitted advance limit");
        features.glyph_metrics.insert('A', GlyphMetrics { advance: 15300, left_bearing: -7400 });
        let explicit = collect_with_metrics(&wide_doc, "", 800, true, 500, &features, "ttf").map_err(|error| bad(command, error))?;
        assert_eq!(explicit[&'A'].0.bounding_box().width(), 15100., "the custom advance bypasses the failed fit");
        Ok(())
    }

    fn narrow_custom_metric_exports(format: &str) -> crate::Result<()> {
        let command = "document.exportFont";
        let mut session = crate::Session::new();
        let glyph = Rect::new(0.3, 0., 0.7, 200.).to_path(0.1);
        session.add_document(metric_artboards([('A', glyph)])?, None);
        let features = json!({"trueTypeBearings":format != "otf","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let mut ink = |auto_space| {
            let result =
                session.execute(command, &json!({"format":format,"family":"Narrow Glyph","autoSpace":auto_space,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let original = ink(false)?;
        assert_eq!(ink(true)?, original);
        assert_eq!(original, (30, 31, Some(600)));

        let suggestion =
            session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"margin":50,"gap":50,"features":features}))?;
        assert_eq!(suggestion["pairs"], "AA -549");
        Ok(())
    }

    #[test]
    fn true_type_custom_metrics_keep_narrow_ink_after_fitting() -> crate::Result<()> {
        narrow_custom_metric_exports("ttf")
    }

    #[test]
    fn cff_custom_metrics_keep_narrow_ink_after_fitting() -> crate::Result<()> {
        narrow_custom_metric_exports("otf")
    }

    #[test]
    fn custom_metrics_keep_source_origin_at_the_coordinate_limit() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(0.6, 0., 200.2, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        for (format, true_type_bearings) in [("ttf", true), ("otf", false)] {
            let features = json!({"trueTypeBearings":true_type_bearings,"glyphMetrics":{"A":{"advance":16000,"leftBearing":15801}}});
            let mut ink = |auto_space| -> crate::Result<_> {
                let result =
                    session.execute(command, &json!({"format":format,"family":"Coordinate Limit","autoSpace":auto_space,"features":features}))?;
                let bytes =
                    result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
                let glyph = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
                let bounds = face.glyph_bounding_box(glyph).ok_or_else(|| bad(command, "Missing A outline."))?;
                Ok((bounds.x_min, bounds.x_max, face.glyph_hor_advance(glyph)))
            };
            let source = ink(false)?;
            assert_eq!(source, (15801, 16000, Some(16000)));
            assert_eq!(ink(true)?, source, "{format} retains the valid positioned source outline");
            let mut params = json!({"sample":"AA","autoSpace":false,"gap":50,"features":features});
            let source = session.execute("document.suggestKerning", &params)?;
            params["autoSpace"] = true.into();
            assert_eq!(session.execute("document.suggestKerning", &params)?, source);
            params["features"]["glyphMetrics"]["A"]["leftBearing"] = 15802.into();
            let Err(crate::EngineError::BadParams { msg, .. }) = session.execute("document.suggestKerning", &params) else {
                panic!("{format} must reject placement outside the limit at both origins");
            };
            assert!(msg.contains("Keep outlines within 16,000 units of the origin."), "{msg}");
        }
        for format in ["woff", "woff2", "png"] {
            session.execute(
                command,
                &json!({"format":format,"family":"Coordinate Limit","autoSpace":true,
                    "features":{"glyphMetrics":{"A":{"advance":16000,"leftBearing":15801}}}}),
            )?;
        }
        Ok(())
    }

    #[test]
    fn source_exports_check_fractional_placement_at_the_coordinate_limit() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(0.7, 0., 200., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        for format in ["svg", "ufoz"] {
            let mut params = json!({"format":format,"family":"Fractional Limit","autoSpace":false,
                "features":{"glyphMetrics":{"A":{"advance":16000,"leftBearing":15801}}}});
            let source = session.execute(command, &params)?;
            params["autoSpace"] = true.into();
            assert_eq!(session.execute(command, &params)?, source);
        }
        Ok(())
    }

    #[test]
    fn cff_custom_metrics_keep_fitting_when_only_true_type_loses_a_contour() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut glyph = Rect::new(0.3, 0., 0.7, 200.).to_path(0.1);
        glyph.extend(Rect::new(2., 0., 200.5, 200.).to_path(0.1));
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        let mut ink = |format, auto_space, features| {
            let result = session.execute(command, &json!({"format":format,"family":"Thin Contour","autoSpace":auto_space,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink("otf", true, json!({}))?;
        let metrics = json!({"trueTypeBearings":false,"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let source = ink("otf", false, metrics.clone())?;
        let positioned = ink("otf", true, metrics.clone())?;
        assert_ne!(source.1 - source.0, fitted.1 - fitted.0);
        assert_eq!(positioned, (fitted.0 - 20, fitted.1 - 20, Some(600)));
        assert_eq!(ink("ttf", true, metrics.clone())?, ink("ttf", false, metrics.clone())?);
        let mut point_metrics = metrics;
        point_metrics["trueTypeBearings"] = true.into();
        assert_eq!(ink("otf", true, point_metrics.clone())?, ink("otf", false, point_metrics)?);
        Ok(())
    }

    #[test]
    fn custom_metrics_still_reject_ink_collapsed_at_both_origins() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut session = crate::Session::new();
        let glyph = Rect::new(0.1, 0., 0.3, 200.).to_path(0.1);
        session.add_document(metric_artboards([('A', glyph)])?, None);
        for format in ["ttf", "otf"] {
            let params = json!({
                "format":format,"family":"Collapsed Glyph","autoSpace":true,"margin":50,
                "features":{"trueTypeBearings":format != "otf","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}
            });
            let Err(crate::EngineError::BadParams { msg, .. }) = session.execute(command, &params) else {
                panic!("{format} must reject ink that collapses at both origins");
            };
            assert!(msg.contains("Remove stray points and collapsed contours."), "{msg}");
        }
        Ok(())
    }

    #[test]
    fn custom_metrics_keep_narrow_weight_master_after_fitting() -> crate::Result<()> {
        let command = "document.exportFont";
        let regular = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let heavy = Rect::new(0.3, 0., 0.7, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', heavy)])?, None);
        let result = session.execute(
            command,
            &json!({
                "format":"ttf","family":"Narrow Master","autoSpace":true,"margin":50,
                "features":{"weightMasters":"A=B","glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}
            }),
        )?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert_eq!(visible_ink_metrics(&face, 'A')?, (50, 250, Some(300)));
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).ok_or_else(|| bad(command, "Missing weight axis."))?;
        let heavy_ink = visible_ink_metrics(&face, 'A')?;
        assert_eq!((heavy_ink.0, heavy_ink.1), (30, 31));
        Ok(())
    }

    #[test]
    fn custom_metrics_keep_narrow_curves_after_shared_weight_conversion() -> crate::Result<()> {
        let command = "document.exportFont";
        let contour = |x, a, b| {
            let mut path = BezPath::new();
            path.move_to((x, 0.));
            path.curve_to((a, 100.), (b, 200.), (x, 300.));
            path.close_path();
            path
        };
        // The narrow cubic is an exact quadratic with a control 0.6 units from the
        // chord. The asymmetric master requires more quadratic segments.
        let narrow = contour(0.3, 0.7, 0.7);
        let wide = contour(0., 150., 5.);
        let symmetric = contour(0., 150., 150.);
        let fitted = crate::font_spacing::spacing_from_visible(&narrow, &narrow, 50).map_err(|error| bad(command, error))?.0;
        assert!(crate::font_design::outline(&fitted).is_ok());
        assert!(crate::font_design::masters(&[&fitted, &wide]).is_err());

        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', narrow), ('B', wide), ('C', symmetric)])?, None);
        for (base, weight, masters, intermediates) in
            [('A', 400., "A=B", json!({})), ('B', 900., "B=A", json!({})), ('A', 400., "A=C", json!({"650":"A=B"}))]
        {
            let features = json!({"weightMasters":masters,"intermediateMasters":intermediates,"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
            let mut params = json!({"format":"ttf","family":"Shared Curves","features":features});
            let mut export = |auto_space: bool| -> crate::Result<_> {
                params["autoSpace"] = auto_space.into();
                let result = session.execute(command, &params)?;
                let bytes =
                    result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
                let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
                face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or_else(|| bad(command, "Missing weight axis."))?;
                visible_ink_metrics(&face, base)
            };
            let source = export(false)?;
            assert_eq!((source.0, source.1), (30, 31));
            let fitted = export(true)?;
            assert_eq!((fitted.0, fitted.1), (source.0, source.1));
            if base == 'A' {
                assert_eq!(fitted.2, source.2);
                let mut params = json!({"sample":"AA","gap":50,"features":features});
                let original = session.execute("document.suggestKerning", &params)?;
                params["autoSpace"] = true.into();
                assert_eq!(session.execute("document.suggestKerning", &params)?, original);
            }
        }
        Ok(())
    }

    #[test]
    fn sampled_metric_families_follow_shared_custom_origins_only_when_fitting() -> Result<(), String> {
        let metric = GlyphMetrics { advance: 600, left_bearing: 0 };
        let mut features = Features {
            weight_masters: "A=B, C=D, E=F, X=Y".into(),
            intermediate_masters: BTreeMap::from([(650, "C=B, E=D".into())]),
            glyph_metrics: BTreeMap::from([('A', metric), ('B', metric), ('D', metric), ('X', metric)]),
            ..Default::default()
        };
        let families = metric_origin_families(&features, MetricOutline::TrueType, Some("DD"), true)?;
        assert_eq!(families, [vec!['A', 'B'], vec!['C', 'D', 'B'], vec!['E', 'F', 'D']]);
        assert!(metric_origin_families(&features, MetricOutline::TrueType, Some("BB"), false)?.is_empty());
        assert_eq!(metric_origin_families(&features, MetricOutline::TrueType, Some("AA"), false)?, [vec!['A', 'B']]);
        assert!(metric_origin_families(&features, MetricOutline::Cff, Some("BB"), true)?.is_empty());
        features.weight_masters.push_str(", invalid");
        assert!(metric_origin_families(&features, MetricOutline::TrueType, Some("BB"), true).is_err());
        Ok(())
    }

    #[test]
    fn weight_family_fallback_checks_the_origins_left_after_individual_fallbacks() -> Result<(), String> {
        let contour = |x, a, b, y| {
            let mut path = BezPath::new();
            path.move_to((x, y));
            path.curve_to((a, y + 100.), (b, y + 200.), (x, y + 300.));
            path.close_path();
            path
        };
        let mut regular = contour(0.3, 0.7, 0.7, 0.);
        regular.extend(contour(20., 40., 40., 400.));
        let mut heavy = contour(-15150., -15000., -15145., 0.);
        heavy.extend(contour(799., 799.9, 799.9, 400.));
        let fitted_regular = crate::font_spacing::fit_origin(&regular, &regular, 50)?;
        let fitted_heavy = crate::font_spacing::fit_origin(&heavy, &heavy, 50)?;
        // The fitted heavy drawing exceeds the quadratic control point limit. Its source
        // still needs enough subdivisions to collapse the fitted narrow regular contour.
        assert!(crate::font_design::outline(&fitted_heavy).is_err());
        assert!(crate::font_design::masters(&[&fitted_regular, &heavy]).is_err());
        crate::font_design::masters(&[&regular, &heavy])?;

        let metric = GlyphMetrics { advance: 600, left_bearing: 0 };
        let features = Features {
            weight_masters: "A=B, C=D".into(),
            glyph_metrics: BTreeMap::from([('A', metric), ('B', metric), ('C', metric), ('D', metric)]),
            ..Default::default()
        };
        let wide = Rect::new(10., 0., 200., 200.).to_path(0.1);
        let fitted_wide = crate::font_spacing::fit_origin(&wide, &wide, 50)?;
        let mut letters = Letters::from([('A', (regular.clone(), 600)), ('B', (heavy.clone(), 600)), ('C', (wide.clone(), 600)), ('D', (wide, 600))]);
        let fitted = BTreeMap::from([('A', fitted_regular), ('B', fitted_heavy), ('C', fitted_wide.clone()), ('D', fitted_wide.clone())]);
        let families = metric_origin_families(&features, MetricOutline::TrueType, None, true)?;
        apply_fitted_metric_origins(&mut letters, fitted, &features, MetricOutline::TrueType, &families, None);
        assert_eq!(letters[&'A'].0, regular);
        assert_eq!(letters[&'B'].0, heavy);
        assert_eq!(letters[&'C'].0, fitted_wide);
        assert_eq!(letters[&'D'].0, fitted_wide);
        features.apply(&mut letters)?;
        export(&letters, "Mixed Origins", "", "ttf")?;
        Ok(())
    }

    #[test]
    fn kerning_family_fallback_rechecks_sampled_masters_after_individual_fallbacks() -> Result<(), String> {
        let contour = |x, a, b, y| {
            let mut path = BezPath::new();
            path.move_to((x, y));
            path.curve_to((a, y + 100.), (b, y + 200.), (x, y + 300.));
            path.close_path();
            path
        };
        let mut regular = contour(-15150., -15000., -15145., 0.);
        regular.extend(contour(799., 799.9, 799.9, 400.));
        let mut heavy = contour(0.3, 0.7, 0.7, 0.);
        heavy.extend(contour(20., 40., 40., 400.));
        let fitted_regular = crate::font_spacing::fit_origin(&regular, &regular, 50)?;
        let fitted_heavy = crate::font_spacing::fit_origin(&heavy, &heavy, 50)?;

        let metric = GlyphMetrics { advance: 600, left_bearing: 0 };
        let features = Features { weight_masters: "A=B".into(), glyph_metrics: BTreeMap::from([('A', metric), ('B', metric)]), ..Default::default() };
        let source = [('A', (regular, 600)), ('B', (heavy, 600))];
        let fitted = BTreeMap::from([('A', fitted_regular), ('B', fitted_heavy)]);
        let mut exported = Letters::from(source.clone());
        let mut sampled = Letters::from(source);
        let families = metric_origin_families(&features, MetricOutline::TrueType, None, true)?;
        apply_fitted_metric_origins(&mut exported, fitted.clone(), &features, MetricOutline::TrueType, &families, None);
        let families = metric_origin_families(&features, MetricOutline::TrueType, Some("BB"), true)?;
        apply_fitted_metric_origins(&mut sampled, fitted, &features, MetricOutline::TrueType, &families, Some("BB"));
        assert_eq!(sampled.glyphs, exported.glyphs);
        Ok(())
    }

    #[test]
    fn kerning_pair_keeps_its_fitted_origin_when_sampling_an_unrounded_master() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let mut regular = Rect::new(0.75, 0., 10., 200.).to_path(0.1);
        regular.extend(Rect::new(20., 0., 40.3, 200.).to_path(0.1));
        let mut heavy = Rect::new(0.75, 0., 10., 200.).to_path(0.1);
        heavy.extend(Rect::new(20., 0., 20.125, 200.).to_path(0.1));
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', heavy)])?, None);
        let mut params = json!({"sample":"AA","autoSpace":true,"features":{"weightMasters":"A=B",
            "glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        params["autoSpace"] = false.into();
        assert_ne!(session.execute(command, &params)?["pairs"], fitted["pairs"]);
        params["autoSpace"] = true.into();
        params["sample"] = "AAB".into();
        let expanded = session.execute(command, &params)?;
        assert_eq!(expanded["pairs"].as_str().and_then(|pairs| pairs.split(", ").next()), fitted["pairs"].as_str());
        Ok(())
    }

    #[test]
    fn kerning_measures_the_regular_outline_when_an_unsampled_master_rounds_flat() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let mut regular = Rect::new(0.75, 0., 10., 200.).to_path(0.1);
        regular.extend(Rect::new(20.125, 0., 40., 200.).to_path(0.1));
        let mut heavy = Rect::new(0.75, 0., 10., 200.).to_path(0.1);
        heavy.extend(Rect::new(20.125, 0., 20.375, 200.).to_path(0.1));
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', heavy)])?, None);
        let metrics = json!({"A":{"advance":600,"leftBearing":30}});
        let standalone = session.execute(command, &json!({"sample":"AA","autoSpace":true,"features":{"glyphMetrics":metrics}}))?;
        assert!(standalone["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AA -")));
        let features = json!({"weightMasters":"A=B","glyphMetrics":metrics});
        let paired = session.execute(command, &json!({"sample":"AA","autoSpace":true,"features":features}))?;
        assert_eq!(paired, standalone);
        session.execute("document.exportFont", &json!({"family":"Narrow Weight","format":"ttf","autoSpace":true,"features":features}))?;

        let params = json!({"sample":"BB","features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}});
        let Err(crate::EngineError::BadParams { msg, .. }) = session.execute(command, &params) else {
            panic!("The sampled outline must still pass the rounded contour check");
        };
        assert!(msg.contains("Remove stray points and collapsed contours."), "{msg}");
        Ok(())
    }

    #[test]
    fn kerning_keeps_fitted_ink_with_an_unusable_unsampled_bearing() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let regular = Rect::new(0.625, 0., 1.375, 200.).to_path(0.1);
        let heavy = Rect::new(0., 0., 100., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', heavy)])?, None);
        let mut params = json!({"sample":"AA","autoSpace":true,"features":{"glyphMetrics":{"A":{"advance":100,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        assert!(fitted["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AA -")));
        params["features"]["weightMasters"] = "A=B".into();
        for bearing in [30, 16000] {
            params["features"]["glyphMetrics"]["B"] = json!({"advance":600,"leftBearing":bearing});
            assert_eq!(session.execute(command, &params)?, fitted);
        }
        params["sample"] = "BB".into();
        let error = session.execute(command, &params).expect_err("A sampled bearing must still fit");
        assert!(error.to_string().contains("Keep outlines within 16,000 units of the origin."), "{error}");
        Ok(())
    }

    #[test]
    fn kerning_restores_an_unsampled_helper_when_fitting_breaks_shared_conversion() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let contour = |x, a, b, y| {
            let mut path = BezPath::new();
            path.move_to((x, y));
            path.curve_to((a, y + 100.), (b, y + 200.), (x, y + 300.));
            path.close_path();
            path
        };
        let mut regular = contour(0., 150., 5., 0.);
        regular.extend(contour(20., 40., 40., 400.));
        // Center the artwork on its artboard. Fitting moves the narrow second
        // contour near the limit, where its quadratic controls exceed it.
        let mut heavy = contour(-7975., -7825., -7970., 0.);
        heavy.extend(contour(7974., 7974.9, 7974.9, 400.));
        let fitted_heavy = crate::font_spacing::fit_origin(&heavy, &heavy, 50).map_err(|error| bad(command, error))?;
        assert!(crate::font_design::master_outline(&[&regular, &heavy], 0).is_ok());
        assert!(crate::font_design::master_outline(&[&regular, &fitted_heavy], 0).is_err());

        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular.clone()), ('B', heavy), ('C', regular)])?, None);
        for features in [
            json!({"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}),
            json!({"weightMasters":"A=C","intermediateMasters":{"650":"A=B"},"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}),
        ] {
            let mut params = json!({"sample":"AA","features":features});
            let source = session.execute(command, &params)?;
            assert!(source["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AA -")));
            params["autoSpace"] = true.into();
            assert_eq!(session.execute(command, &params)?, source);
        }
        Ok(())
    }

    #[test]
    fn kerning_keeps_the_sampled_fit_when_two_helpers_need_restoring() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let contour = |x, control| {
            let mut path = BezPath::new();
            path.move_to((x, 400.));
            path.curve_to((control, 500.), (control, 600.), (x, 700.));
            path.close_path();
            path
        };
        let mut regular = Rect::new(0.625, 0., 1.375, 200.).to_path(0.1);
        regular.extend(contour(20., 40.));
        let mut helper = Rect::new(-7975., 0., -7875., 200.).to_path(0.1);
        helper.extend(contour(7974., 7974.9));
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', helper.clone()), ('C', helper)])?, None);
        let mut params = json!({"sample":"AA","autoSpace":true,"features":{"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        assert!(fitted["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AA -")));
        params["features"]["weightMasters"] = "A=B".into();
        params["features"]["intermediateMasters"] = json!({"650":"A=C"});
        assert_eq!(session.execute(command, &params)?, fitted);
        Ok(())
    }

    fn narrow_weight_master_outlines() -> (BezPath, BezPath) {
        let contour = |x, a, b| {
            let mut path = BezPath::new();
            path.move_to((x, 0.));
            path.curve_to((a, 100.), (b, 200.), (x, 300.));
            path.close_path();
            path
        };
        let mut regular = contour(0., 800., 0.);
        regular.extend(Rect::new(20., 400., 200., 600.).to_path(0.1));
        let mut heavy = contour(0.3, 0.7, 0.7);
        heavy.extend(Rect::new(20., 400., 200.6, 600.).to_path(0.1));
        (regular, heavy)
    }

    #[test]
    fn kerning_uses_the_export_origin_of_sampled_weight_masters() -> crate::Result<()> {
        let command = "document.exportFont";
        let (regular, heavy) = narrow_weight_master_outlines();
        let fit = |path| crate::font_spacing::fit_origin(path, path, 50).map_err(|error| bad(command, error));
        let fitted_regular = fit(&regular)?;
        let fitted_heavy = fit(&heavy)?;
        assert!(crate::font_design::outline(&fitted_heavy).is_ok());
        assert!(crate::font_design::master_outline(&[&fitted_regular, &fitted_heavy], 1).is_err());
        assert!(crate::font_design::master_outline(&[&fitted_regular, &heavy], 1).is_ok());

        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular), ('B', heavy)])?, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30},"B":{"advance":600,"leftBearing":30}}});
        let font = session.execute(command, &json!({"family":"Sampled Weight","format":"ttf","autoSpace":true,"features":features}))?;
        let bytes = font["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let id = face.glyph_index('B').ok_or_else(|| bad(command, "Missing B."))?;
        let bounds = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing B outline."))?;
        let advance = face.glyph_hor_advance(id).ok_or_else(|| bad(command, "Missing B advance."))?;
        // The rectangular contour sets the widest same-height span. Its left edge
        // is 20 units to the right of the rounded curve's left edge.
        let width = i32::from(bounds.x_max) - i32::from(bounds.x_min) - 20;
        let expected = 50 + width - i32::from(advance);
        let command = "document.suggestKerning";
        for sample in ["BB", "ABB"] {
            let result = session.execute(command, &json!({"sample":sample,"autoSpace":true,"gap":50,"features":features}))?;
            let pairs = kerning_pairs(result["pairs"].as_str().unwrap_or_default()).map_err(|error| bad(command, error))?;
            let measured = pairs.iter().find_map(|&(left, right, delta)| ((left, right) == ('B', 'B')).then_some(i32::from(delta)));
            assert_eq!(measured, Some(expected), "{sample}: {result}");
        }
        Ok(())
    }

    #[test]
    fn kerning_keeps_standalone_fit_when_an_optional_weight_bearing_cannot_be_placed() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let (regular, narrow) = narrow_weight_master_outlines();
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular.clone()), ('B', narrow), ('C', regular)])?, None);
        let mut params = json!({"sample":"BB","autoSpace":true,"gap":50,"features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        params["autoSpace"] = false.into();
        assert_ne!(session.execute(command, &params)?["pairs"], fitted["pairs"]);
        params["autoSpace"] = true.into();
        for (weight, intermediate, unusable) in [("A=B", json!({}), "A"), ("A=C", json!({"650":"A=B"}), "C"), ("A=B", json!({"650":"A=C"}), "C")] {
            let mut case = params.clone();
            case["features"]["weightMasters"] = weight.into();
            case["features"]["intermediateMasters"] = intermediate;
            case["features"]["glyphMetrics"][unusable] = json!({"advance":600,"leftBearing":16000});
            assert_eq!(session.execute(command, &case)?, fitted, "{case}");
        }
        Ok(())
    }

    #[test]
    fn kerning_keeps_standalone_fit_when_an_optional_weight_advance_exceeds_the_limit() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let (regular, narrow) = narrow_weight_master_outlines();
        let mut wide: BezPath = regular.iter().take(3).collect();
        wide.extend(Rect::new(20., 400., 15200., 600.).to_path(0.1));
        wide.apply_affine(Affine::translate((-7600., 0.)));
        for (base, helper, weight, intermediate) in
            [(&wide, &regular, "A=B", json!({})), (&regular, &wide, "A=C", json!({"650":"A=B"})), (&regular, &wide, "A=B", json!({"650":"A=C"}))]
        {
            let mut session = crate::Session::new();
            session.add_document(metric_artboards([('A', base.clone()), ('B', narrow.clone()), ('C', helper.clone())])?, None);
            let mut params = json!({"sample":"BB","autoSpace":true,"margin":500,"features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}});
            let fitted = session.execute(command, &params)?;
            params["features"]["weightMasters"] = weight.into();
            params["features"]["intermediateMasters"] = intermediate;
            let export = session.execute(
                "document.exportFont",
                &json!({"family":"Weight Advance","format":"ttf","autoSpace":true,"margin":500,"features":params["features"]}),
            );
            assert!(export.unwrap_err().to_string().contains("16,000-unit advance"));
            assert_eq!(session.execute(command, &params)?, fitted, "{params}");
        }
        Ok(())
    }

    #[test]
    fn kerning_keeps_standalone_fit_when_an_optional_family_has_mismatched_winding() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let (regular, narrow) = narrow_weight_master_outlines();
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', regular.reverse_subpaths()), ('B', narrow)])?, None);
        let mut params = json!({"sample":"BB","autoSpace":true,"gap":50,"features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        params["features"]["weightMasters"] = "A=B".into();
        assert_eq!(session.execute(command, &params)?, fitted);
        Ok(())
    }

    fn check_kerning_with_unfinished_weight_base(base: BezPath) -> crate::Result<()> {
        let command = "document.suggestKerning";
        let master = Rect::new(0.75, 0., 40.3, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', base), ('B', master)])?, None);
        let mut params = json!({"sample":"BB","autoSpace":true,"features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}}});
        let fitted = session.execute(command, &params)?;
        params["autoSpace"] = false.into();
        assert_ne!(session.execute(command, &params)?["pairs"], fitted["pairs"]);
        params["autoSpace"] = true.into();
        params["features"]["weightMasters"] = "A=B".into();
        assert_eq!(session.execute(command, &params)?, fitted);
        Ok(())
    }

    #[test]
    fn kerning_keeps_standalone_fit_with_an_open_unsampled_weight_base() -> crate::Result<()> {
        let mut base = Rect::new(0., 0., 100., 200.).to_path(0.1);
        base.truncate(base.elements().len() - 1);
        check_kerning_with_unfinished_weight_base(base)
    }

    #[test]
    fn kerning_keeps_standalone_fit_with_a_blank_unsampled_weight_base() -> crate::Result<()> {
        check_kerning_with_unfinished_weight_base(BezPath::new())
    }

    #[test]
    fn kerning_keeps_standalone_fit_with_an_incompatible_unsampled_weight_base() -> crate::Result<()> {
        let mut base = Rect::new(0., 0., 40., 200.).to_path(0.1);
        base.extend(Rect::new(60., 0., 100., 200.).to_path(0.1));
        check_kerning_with_unfinished_weight_base(base)
    }

    #[test]
    fn cff_kerning_quantizes_before_positioning_at_the_coordinate_limit() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let glyph = Rect::new(0.6, 0., 200.2, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph)])?, None);
        let mut suggest = |bearing| {
            session.execute(
                command,
                &json!({
                    "sample":"AA", "gap":50,
                    "features":{"trueTypeBearings":false,"glyphMetrics":{"A":{"advance":600,"leftBearing":bearing}}}
                }),
            )
        };
        assert_eq!(suggest(121)?["pairs"], "AA -351");
        assert_eq!(suggest(15801)?["pairs"], "AA -351");
        let Err(crate::EngineError::BadParams { msg, .. }) = suggest(15802) else {
            panic!("A rounded outline beyond the coordinate limit must fail");
        };
        assert!(msg.contains("Keep outlines within 16,000 units of the origin."), "{msg}");
        Ok(())
    }

    #[test]
    fn cff_default_bearing_accepts_an_unfinished_weight_rule() -> Result<(), String> {
        let glyph = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let doc = metric_artboards([('A', glyph.clone()), ('B', glyph)]).map_err(|error| error.to_string())?;
        let mut features = Features { true_type_bearings: Some(false), weight_masters: "B=".into(), ..Default::default() };
        let letters = collect_for_metric_defaults(&doc, "", 800, false, 50, &features, 'A')?;
        assert_eq!(features.default_bearing(&letters, 'A')?, 120);
        features.glyph_metrics.insert('B', GlyphMetrics { advance: 600, left_bearing: 120 });
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A')?;
        assert_eq!(features.default_bearing(&letters, 'A')?, 50);
        assert!(features.default_bearing(&letters, 'Z').is_err());
        features.true_type_bearings = Some(true);
        assert!(features.default_bearing(&letters, 'A').is_err());
        Ok(())
    }

    #[test]
    fn cff_kerning_accepts_an_unfinished_weight_rule_with_custom_metrics() -> crate::Result<()> {
        let glyph = Some(Rect::new(0., 0., 200., 200.));
        let mut session = crate::Session::new();
        session.add_document(component_artboards(&[('A', glyph), ('V', glyph), ('C', None)])?, None);
        let mut features = json!({"trueTypeBearings":false,"components":"C=V","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let expected = session.execute("document.suggestKerning", &json!({"sample":"AV","features":features}))?;
        assert_eq!(expected["pairs"], "AV -440");
        features["weightMasters"] = json!("B=");
        for auto_space in [false, true] {
            let params = json!({"sample":"AV","autoSpace":auto_space,"features":features});
            let result = session.execute("document.suggestKerning", &params)?;
            assert_eq!(result["pairs"], if auto_space { "AV -370" } else { "AV -440" });
        }
        assert!(session.execute("document.exportFont", &json!({"family":"Draft","format":"otf","features":features})).is_err());
        assert!(session.execute("document.setFontSettings", &json!({"family":"Draft","features":features})).is_err());
        features["glyphMetrics"]["A"]["advance"] = json!(16001);
        assert!(session.execute("document.suggestKerning", &json!({"sample":"AV","features":features})).is_err());
        Ok(())
    }

    #[test]
    fn true_type_kerning_matches_export_with_mixed_custom_metrics() -> crate::Result<()> {
        let glyph = Rect::new(0.2, 0., 400.6, 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph.clone()), ('V', glyph)])?, None);
        let without_metrics = session.execute("document.suggestKerning", &json!({"sample":"VA","autoSpace":true}))?;
        assert_eq!(without_metrics["pairs"], "VA -50");
        for character in ["A", "V"] {
            let mut features = json!({"glyphMetrics":{}});
            features["glyphMetrics"][character] = json!({"advance":501,"leftBearing":50});
            let result =
                session.execute("document.exportFont", &json!({"format":"ttf","family":"Mixed Metrics","autoSpace":true,"features":features}))?;
            let bytes = result["dataBase64"]
                .as_str()
                .and_then(vectorcraft_format::base64_decode)
                .ok_or_else(|| bad("document.exportFont", "Missing exported font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad("document.exportFont", error.to_string()))?;
            let (left, _, _) = visible_ink_metrics(&face, 'A')?;
            let (_, right, advance) = visible_ink_metrics(&face, 'V')?;
            assert_eq!((left, right, advance), (50, 450, Some(501)));
            let result = session.execute("document.suggestKerning", &json!({"sample":"VA","autoSpace":true,"features":features}))?;
            assert_eq!(result["pairs"], "VA -51", "{character}");
            features["glyphMetrics"][character]["leftBearing"] = json!(15900);
            assert!(session.execute("document.suggestKerning", &json!({"sample":"VA","autoSpace":true,"features":features})).is_err());
        }
        Ok(())
    }

    #[test]
    fn true_type_kerning_skips_masters_of_an_unmapped_sample_character() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let glyph = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let open = BezPath::from_svg("M0,0 L100,200 L200,0").map_err(|error| bad(command, error.to_string()))?;
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('B', open), ('V', glyph.clone()), ('W', glyph)])?, None);
        for auto_space in [false, true] {
            let mut params = json!({
                "sample":"VW","autoSpace":auto_space,
                "features":{"glyphMetrics":{"B":{"advance":600,"leftBearing":30},"V":{"advance":600,"leftBearing":30}}}
            });
            let expected = session.execute(command, &params)?;
            assert!(expected["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("VW -")), "{expected}");
            for (heavy, intermediate) in [("A=B", json!({})), ("A=H", json!({"650":"A=B"}))] {
                params["features"]["weightMasters"] = json!(heavy);
                params["features"]["intermediateMasters"] = intermediate;
                params["sample"] = json!("VWA");
                let result = session.execute(command, &params)?;
                assert_eq!(result["pairs"], expected["pairs"]);
                assert_eq!(result["unmapped"], "A");

                params["sample"] = json!("VWB");
                let error = session.execute(command, &params).expect_err("Sampled B still needs closed paths");
                assert!(error.to_string().contains("Close all paths"), "{error}");
            }
        }
        Ok(())
    }

    #[test]
    fn true_type_kerning_is_independent_of_unrelated_sample_glyphs() -> crate::Result<()> {
        let glyph = Rect::new(0.2, 0., 400.6, 200.).to_path(0.1);
        let command = "document.suggestKerning";
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph.clone()), ('V', glyph.clone()), ('X', glyph)])?, None);
        let features = json!({"glyphMetrics":{"X":{"advance":501,"leftBearing":50}}});
        let short = session.execute(command, &json!({"sample":"VA","autoSpace":true,"features":features}))?;
        for sample in ["VA X", "X VA", "VAAX"] {
            let result = session.execute(command, &json!({"sample":sample,"autoSpace":true,"features":features}))?;
            assert_eq!(result["pairs"].as_str().and_then(|pairs| pairs.split(", ").find(|pair| pair.starts_with("VA "))), short["pairs"].as_str());
        }
        assert_eq!(short["pairs"], "VA -51");
        Ok(())
    }

    #[test]
    fn cff_kerning_enforces_the_byte_limit_on_draft_weight_fields() -> crate::Result<()> {
        let glyph = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let command = "document.suggestKerning";
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', glyph.clone()), ('H', glyph.clone()), ('M', glyph.clone()), ('V', glyph)])?, None);
        let mut params = json!({
            "sample":"AV","features":{"trueTypeBearings":false,"weightMasters":"A=H","intermediateMasters":{"650":"A=M"},
                "glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}
        });
        let expected = session.execute(command, &params)?;
        for (field, complete) in [("/features/weightMasters", "A=H"), ("/features/intermediateMasters/650", "A=M")] {
            let draft = format!("{complete},{}x", "é".repeat(2045));
            assert_eq!(draft.len(), 4095);
            *params.pointer_mut(field).unwrap() = json!(format!("{draft}x"));
            assert_eq!(session.execute(command, &params)?, expected);
            *params.pointer_mut(field).unwrap() = json!(format!("{draft}xx"));
            let error = session.execute(command, &params).expect_err("The unfinished rule exceeds 4,096 bytes");
            assert!(error.to_string().contains("Use at most 4,096 bytes per feature field."), "{error}");
            *params.pointer_mut(field).unwrap() = json!(complete);
        }
        Ok(())
    }

    #[test]
    fn cff_kerning_matches_export_with_mixed_custom_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut session = crate::Session::new();
        let left = Rect::new(0., 0., 550.2, 200.).to_path(0.1);
        let right = Rect::new(79.8, 0., 200., 200.).to_path(0.1);
        session.add_document(metric_artboards([('A', left), ('B', right)])?, None);
        for glyph_metrics in [json!({"B":{"advance":600,"leftBearing":120}}), json!({"A":{"advance":600,"leftBearing":120}}), json!({})] {
            let features = json!({"trueTypeBearings":false,"glyphMetrics":glyph_metrics});
            let result = session.execute(command, &json!({"format":"otf","family":"Mixed Metrics","features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let metrics = |character| {
                let id = face.glyph_index(character).ok_or_else(|| bad(command, "Missing glyph."))?;
                let bbox = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing outline."))?;
                let advance = face.glyph_hor_advance(id).ok_or_else(|| bad(command, "Missing advance."))?;
                Ok::<_, crate::EngineError>((bbox, advance))
            };
            let (left, advance) = metrics('A')?;
            let (right, _) = metrics('B')?;
            let gap = i32::from(advance) + i32::from(right.x_min) - i32::from(left.x_max);
            let suggestion = session.execute("document.suggestKerning", &json!({"sample":"AB?","gap":gap,"features":features}))?;
            assert_eq!(suggestion, json!({"pairs":"","unmapped":"?","atCapacity":false}), "{glyph_metrics}");
            let suggestion = session.execute("document.suggestKerning", &json!({"sample":"AB","gap":gap + 2,"features":features}))?;
            assert_eq!(suggestion["pairs"], "AB 2", "{glyph_metrics}");
        }
        Ok(())
    }

    #[test]
    fn cff_kerning_measures_intersections_between_rounded_contours() -> crate::Result<()> {
        let command = "document.exportFont";
        let left = BezPath::from_svg("M0,0 L200,0 L200,4 L0,4 Z M150,0 L184,0 L224,4 L150,4 Z").map_err(|error| bad(command, error.to_string()))?;
        let right = Rect::new(0., 0., 200., 2.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', left), ('B', right)])?, None);
        for glyph_metrics in [json!({}), json!({"A":{"advance":600,"leftBearing":120}}), json!({"B":{"advance":600,"leftBearing":120}})] {
            let features = json!({"trueTypeBearings":false,"glyphMetrics":glyph_metrics});
            let result = session.execute(command, &json!({"format":"otf","family":"Crossing Outlines","features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let a = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let b = face.glyph_index('B').ok_or_else(|| bad(command, "Missing B."))?;
            let left_bounds = face.glyph_bounding_box(a).ok_or_else(|| bad(command, "Missing A outline."))?;
            let right_bounds = face.glyph_bounding_box(b).ok_or_else(|| bad(command, "Missing B outline."))?;
            let advance = face.glyph_hor_advance(a).ok_or_else(|| bad(command, "Missing advance."))?;
            // The stored sloped edge advances 10 units per unit of height. At B's
            // top it is 20 units inside A's right bound and 4 past the rectangle.
            let gap = i32::from(advance) + i32::from(right_bounds.x_min) - (i32::from(left_bounds.x_max) - 20);
            let suggestion = session.execute("document.suggestKerning", &json!({"sample":"AB","gap":gap,"features":features}))?;
            assert_eq!(suggestion["pairs"], "", "{glyph_metrics}");
            let suggestion = session.execute("document.suggestKerning", &json!({"sample":"AB","gap":gap + 2,"features":features}))?;
            assert_eq!(suggestion["pairs"], "AB 2", "{glyph_metrics}");
        }
        Ok(())
    }

    #[test]
    fn cff_kerning_preserves_autospaced_contours_for_weight_masters() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let base = BezPath::from_svg("M0,0 L200,0 L200,4 L0,4 Z M150,0 L184,0 L224,4 L150,4 Z").map_err(|error| bad(command, error.to_string()))?;
        let right = Rect::new(0., 0., 200., 2.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', base.clone()), ('H', base.clone()), ('M', base), ('V', right)])?, None);
        for master in ["H", "M"] {
            let mut features = json!({
                "trueTypeBearings":false, "weightMasters":"A=H", "intermediateMasters":{"650":"A=M"}, "glyphMetrics":{}
            });
            features["glyphMetrics"][master] = json!({"advance":324,"leftBearing":50});
            // Auto Space moves the left edges to 50 and gives A an advance of 324.
            // At the top of V, A's sloped edge is at 254 after rounding its original
            // endpoints. Rounding its fractional intersection would move that edge.
            let gap = 324 + 50 - 254;
            let params = json!({"sample":"AV","autoSpace":true,"margin":50,"gap":gap,"features":features});
            let suggestion = session.execute(command, &params)?;
            assert_eq!(suggestion["pairs"], "", "custom metrics on master {master}");
            for (heavy, intermediate) in [("A=H, B=", "A=M"), ("A=H", "A=M, B="), ("A=H,", "B=, A=M")] {
                let mut draft = params.clone();
                draft["features"]["weightMasters"] = json!(heavy);
                draft["features"]["intermediateMasters"]["650"] = json!(intermediate);
                assert_eq!(session.execute(command, &draft)?, suggestion, "custom metrics on {master}: {heavy}; {intermediate}");
            }
        }
        Ok(())
    }

    fn visible_ink_metrics(face: &ttf_parser::Face<'_>, character: char) -> crate::Result<(u32, u32, Option<u16>)> {
        let command = "document.exportFont";
        let glyph = face.glyph_index(character).ok_or_else(|| bad(command, format!("Missing {character}.")))?;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(glyph, &mut pen).ok_or_else(|| bad(command, "Missing exported outline."))?;
        let outline = pen.0.finish().ok_or_else(|| bad(command, "Missing exported ink."))?;
        let mut image = tiny_skia::Pixmap::new(600, 400).ok_or_else(|| bad(command, "Cannot allocate the test image."))?;
        image.fill_path(
            &outline,
            &tiny_skia::Paint { anti_alias: false, ..Default::default() },
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::from_translate(0., 300.),
            None,
        );
        let mut columns = (0..image.width()).filter(|&x| (0..image.height()).any(|y| image.pixel(x, y).is_some_and(|p| p.alpha() != 0)));
        let left = columns.next().ok_or_else(|| bad(command, "Missing visible ink."))?;
        Ok((left, columns.next_back().unwrap_or(left) + 1, face.glyph_hor_advance(glyph)))
    }

    #[test]
    fn initializing_custom_metrics_keeps_fitted_ink_and_advance() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut glyph = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let canceled = Rect::new(-100., 0., -50., 200.).to_path(0.1);
        glyph.extend(canceled.iter());
        glyph.extend(canceled.reverse_subpaths());
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features::default();
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut ink = |features: &Features| {
            let result =
                session.execute(command, &json!({"format":"ttf","family":"Initial metrics","autoSpace":true,"margin":50,"features":features}))?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink(&features)?;
        assert_eq!(fitted, (50, 250, Some(300)));
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        assert_eq!(ink(&features)?, fitted, "initializing metrics must preserve fitted ink");
        features.glyph_metrics.get_mut(&'A').unwrap().left_bearing += 20;
        assert_eq!(ink(&features)?, (70, 270, Some(300)), "changing the bearing still moves the ink");
        features.glyph_metrics.clear();
        assert_eq!(ink(&features)?, fitted, "resetting custom metrics restores the original fit");
        Ok(())
    }

    #[test]
    fn weight_base_auto_space_matches_export_when_only_its_master_has_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let visible = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let canceled = Rect::new(-100., 0., -50., 200.).to_path(0.1);
        let mut master = visible.clone();
        master.extend(canceled.iter());
        master.extend(canceled.reverse_subpaths());
        let doc = metric_artboards([('A', master.clone()), ('B', master), ('V', visible)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"B":{"advance":600,"leftBearing":30}}});
        let result = session.execute(command, &json!({"format":"ttf","family":"Master Spacing","autoSpace":true,"margin":50,"features":features}))?;
        let bytes =
            result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert_eq!(visible_ink_metrics(&face, 'A')?, (50, 250, Some(300)), "Auto Space fits only visible ink");
        let suggestions =
            session.execute("document.suggestKerning", &json!({"sample":"VA","autoSpace":true,"margin":50,"gap":50,"features":features}))?;
        assert_eq!(suggestions["pairs"].as_str(), Some("VA -50"));
        Ok(())
    }

    #[test]
    fn kerning_uses_the_visible_fill_fallback_across_connected_weight_masters() -> crate::Result<()> {
        let command = "document.exportFont";
        let visible = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let with_canceled = |x0, x1| {
            let mut outline = visible.clone();
            let canceled = Rect::new(x0, 0., x1, 200.).to_path(0.1);
            outline.extend(canceled.iter());
            outline.extend(canceled.reverse_subpaths());
            outline
        };
        // The narrow contours collapse when rounded. C's canceled contours exceed the fit limit,
        // so export uses the visible fill for the whole connected weight family.
        let narrow = with_canceled(300.1, 300.4);
        let far = with_canceled(15950., 16000.);
        let mut doc = metric_artboards([('A', narrow.clone()), ('B', narrow.clone()), ('H', narrow), ('V', visible.clone()), ('C', far)])?;
        doc.artboards[4].rect.x1 += 16000.;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for (rules, intermediates) in [("A=B, B=C", json!({})), ("A=B, C=B", json!({})), ("A=B, B=H", json!({"650":"B=C"}))] {
            let features = json!({
                "weightMasters":rules,"intermediateMasters":intermediates,
                "glyphMetrics":{"B":{"advance":600,"leftBearing":50},"V":{"advance":600,"leftBearing":50}}
            });
            let exported =
                session.execute(command, &json!({"format":"ttf","family":"Connected Weights","autoSpace":true,"margin":100,"features":features}))?;
            let bytes = exported["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let (_, right, advance) = visible_ink_metrics(&face, 'A')?;
            let (left, _, _) = visible_ink_metrics(&face, 'V')?;
            let gap = u32::from(advance.ok_or_else(|| bad(command, "Missing advance."))?) + left - right;
            let suggestion = session
                .execute("document.suggestKerning", &json!({"sample":"AV","autoSpace":true,"margin":100,"gap":gap + 1,"features":features}))?;
            assert_eq!(suggestion["pairs"], "AV 1", "{rules}");
        }
        Ok(())
    }

    #[test]
    fn standalone_font_metrics_align_kerning_and_exported_ink() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 Q-100,200 0,0 Z M-60,0 L0,0 L0,400 L-60,400 Z")
            .map_err(|error| bad(command, error.to_string()))?;
        let doc = metric_artboards([('A', glyph), ('V', Rect::new(0., 0., 220., 400.).to_path(0.1))])?;
        let settings = json!({"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let features: Features = serde_json::from_value(settings.clone()).map_err(|error| bad(command, error.to_string()))?;
        let mut positioned = collect_outlines(&doc, "", 800, true, 40, OutlineUse::Kerning("AV"), &features).map_err(|error| bad(command, error))?;
        features.apply_kerning_metrics(&mut positioned, "AV").map_err(|error| bad(command, error))?;
        let suggested_left = positioned[&'A'].0.bounding_box().x0;

        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let response = session.execute(command, &json!({"format":"ttf","family":"Metrics","autoSpace":true,"margin":40,"features":settings}))?;
        let bytes =
            response["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing exported A."))?;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(id, &mut pen).ok_or_else(|| bad(command, "Missing exported outline."))?;
        let bounds = pen.0.finish().and_then(|path| path.compute_tight_bounds()).ok_or_else(|| bad(command, "Missing exported ink."))?;
        assert!((suggested_left - f64::from(bounds.left())).abs() < 0.1, "suggestions x={suggested_left}, export x={}", bounds.left());
        Ok(())
    }

    #[test]
    fn kerning_measures_unmoved_weight_masters_at_the_coordinate_limit() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let outline = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 C-20,380 -20,20 0,0 Z").map_err(|error| bad(command, error.to_string()))?;
        let doc = metric_artboards([('A', outline.clone()), ('B', outline)])?;
        let features = json!({"weightMasters":"B=A","glyphMetrics":{
            "A":{"advance":600,"leftBearing":-16000},"B":{"advance":600,"leftBearing":0}
        }});
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.exportFont", &json!({"format":"ttf","family":"Master Limits","autoSpace":true,"features":features}))?;
        let result = session.execute(command, &json!({"sample":"AB","autoSpace":true,"features":features}))?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AB -")), "{result}");
        Ok(())
    }

    #[test]
    fn custom_metric_masters_keep_contours_for_suggestions_and_full_export() -> crate::Result<()> {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (i, (name, second)) in [("A", Some(120.)), ("B", Some(230.)), ("V", None)].into_iter().enumerate() {
            let x = 640. * i as f64;
            let mut board = template.clone();
            board.id = (i + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let mut path = shapes::rectangle(Rect::new(x + 30., 150., x + 190., 700.));
            if let Some(second) = second {
                path.subpaths.extend(shapes::rectangle(Rect::new(x + second, 200., x + second + 140., 620.)).subpaths);
            }
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [false, true] {
            let result = session.execute(
                "document.suggestKerning",
                &json!({"sample":"AV", "autoSpace":auto_space, "features":{"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "auto spacing {auto_space}: {result}");
        }
        let command = "document.exportFont";
        for auto_space in [false, true] {
            let result = session.execute(
                command,
                &json!({
                    "format":"ttf", "family":"Master outlines", "autoSpace":auto_space, "margin":100,
                    "features":{"weightMasters":"A=B", "glyphMetrics":{
                        "A":{"advance":600,"leftBearing":30}, "B":{"advance":600,"leftBearing":30}
                    }}
                }),
            )?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            assert!(face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).is_some());
            for ch in ['A', 'B', 'V'] {
                let glyph = face.glyph_index(ch).ok_or_else(|| bad(command, format!("Missing {ch}.")))?;
                let expected = if auto_space && ch == 'V' { 360 } else { 600 };
                assert_eq!(face.glyph_hor_advance(glyph), Some(expected), "auto spacing {auto_space}, {ch}");
            }
        }
        Ok(())
    }

    #[test]
    fn kerning_suggestions_check_weight_master_rules_as_export_does() -> crate::Result<()> {
        let block = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', block.clone()), ('B', block.clone()), ('C', block.clone()), ('V', block)])?, None);
        let metrics = json!({"A":{"advance":600,"leftBearing":30}});
        let saved = json!({"weightMasters":"A=B","intermediateMasters":{"650":"A=C"},"glyphMetrics":metrics});
        session.execute("document.setFontSettings", &json!({"family":"Masters","features":saved}))?;
        let stored = |session: &crate::Session| session.doc().map(|state| (state.revision, state.doc.unknown.get(KEY).cloned()));
        let before = stored(&session)?;
        let command = "document.suggestKerning";
        for features in [saved.clone(), json!({"weightMasters":"A=B","glyphMetrics":metrics})] {
            let result = session.execute(command, &json!({"sample":"AV","features":features}))?;
            assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "{result}");
        }
        for (masters, intermediates) in [
            ("AB=B", json!({})),
            ("A=BC", json!({})),
            ("A=B, A=C", json!({})),
            ("A=A", json!({})),
            ("A=B", json!({"650":"C=B"})),
            ("A=B", json!({"650":"A=C, A=B"})),
            ("A=B", json!({"650":"A=A"})),
            ("A=B", json!({"650":"AC=B"})),
        ] {
            let features = json!({"weightMasters":masters,"intermediateMasters":intermediates,"glyphMetrics":metrics});
            for auto_space in [false, true] {
                let params = json!({"sample":"AV","autoSpace":auto_space,"features":features});
                assert!(session.execute(command, &params).is_err(), "{masters} {intermediates} with auto spacing {auto_space}");
            }
            assert!(session.execute("document.exportFont", &json!({"family":"Masters","format":"ttf","features":features})).is_err());
            assert_eq!(stored(&session)?, before, "{masters} {intermediates} leaves the saved settings");
        }
        Ok(())
    }

    #[test]
    fn metric_defaults_check_only_the_weight_rules_of_their_character() -> Result<(), String> {
        let block = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let doc = metric_artboards([('A', block.clone()), ('B', block.clone()), ('C', block.clone()), ('D', block)]).map_err(|e| e.to_string())?;
        let default_bearing = |masters: &str, intermediates: &str| -> Result<i16, String> {
            let mut features = Features { weight_masters: masters.into(), ..Default::default() };
            if !intermediates.is_empty() {
                features.intermediate_masters.insert(650, intermediates.into());
            }
            let letters = collect_for_metric_defaults(&doc, "", 800, false, 50, &features, 'A')?;
            features.default_bearing(&letters, 'A')
        };
        let expected = default_bearing("", "")?;
        assert_eq!(default_bearing("B=C, B=D, C=C", "D=A")?, expected, "rules for other characters are left to export");
        let composed = Features {
            weight_masters: "B=C, B=D".into(),
            components: "E=C".into(),
            glyph_metrics: BTreeMap::from([('B', GlyphMetrics { advance: 600, left_bearing: 30 })]),
            ..Default::default()
        };
        let letters = collect_for_metric_defaults(&doc, "", 800, false, 50, &composed, 'A')?;
        assert_eq!(composed.default_bearing(&letters, 'A')?, expected, "another glyph's metrics and components leave its rules to export");
        let positions = |count: u16| Features {
            weight_masters: "A=B, D=C".into(),
            intermediate_masters: (0..count).map(|step| (401 + step, "A=C".to_owned())).chain([(890, "D=B".to_owned())]).collect(),
            ..Default::default()
        };
        assert!(collect_for_metric_defaults(&doc, "", 800, false, 50, &positions(8), 'A').is_ok(), "other glyphs' positions are left to export");
        assert!(collect_for_metric_defaults(&doc, "", 800, false, 50, &positions(9), 'A').is_err(), "nine positions for one glyph");
        for (masters, intermediates) in [("A=B, A=C", ""), ("A=A", ""), ("A=BC", ""), ("B=C", "A=D"), ("A=B", "A=C, A=D"), ("A=B", "A=A")] {
            assert!(default_bearing(masters, intermediates).is_err(), "{masters} {intermediates}");
        }
        Ok(())
    }

    #[test]
    fn kern_suggestions_preserve_visible_weight_masters_with_zero_signed_area() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (name, second_x)) in [("A", Some(140.)), ("B", Some(390.)), ("V", None)].into_iter().enumerate() {
            let x = 640. * index as f64;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let mut path = Rect::new(x + 40., 300., x + 340., 400.).to_path(0.1);
            if let Some(second_x) = second_x {
                // Opposite-winding rectangles have equal signed areas. A still has four
                // visible islands where they cross, while B has two disjoint filled rectangles.
                path.extend(Rect::new(x + second_x, 200., x + second_x + 100., 500.).to_path(0.1).reverse_subpaths());
                assert_eq!(path.area(), 0.);
            }
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [true, false] {
            let result = session.execute(
                "document.suggestKerning",
                &json!({"sample":"AV", "autoSpace":auto_space, "features":{"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "auto spacing {auto_space}: {result}");
        }
        Ok(())
    }

    #[test]
    fn kern_suggestions_do_not_fit_the_advance_of_an_unsampled_weight_master() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (name, x, artboard_width, glyph_width)) in
            [("A", 0., 600., 320.), ("B", 640., 16000., 15900.), ("V", 16680., 600., 240.)].into_iter().enumerate()
        {
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + artboard_width, 1000.);
            doc.artboards.push(board);
            let path = shapes::rectangle(Rect::new(x + 20., 150., x + 20. + glyph_width, 700.));
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let heavy = doc.layers[0].children().unwrap()[1].id;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B", "glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let options = json!({"sample":"AV","autoSpace":true,"margin":100,"features":features});
        let result = session.execute("document.suggestKerning", &options)?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "{result}");
        // The same helper now extends past +16,000 in font units, while its center remains on B.
        session.execute("object.move", &json!({"ids":[heavy.0], "dx":160, "dy":0}))?;
        let shifted = session.execute("document.suggestKerning", &options).expect("an unsampled heavy master can be repositioned");
        assert_eq!(shifted, result);

        for (command, params) in [
            ("document.suggestKerning", json!({"sample":"BV","autoSpace":true,"margin":100,"features":features})),
            ("document.exportFont", json!({"format":"ttf","family":"Proof bearings","autoSpace":true,"margin":100,"features":features})),
        ] {
            let error = session.execute(command, &params).expect_err("B needs a fitted advance in this output");
            assert!(error.to_string().contains("margins"), "{command}: {error}");
        }
        Ok(())
    }

    #[test]
    fn variable_heavy_outline_uses_its_requested_left_bearing() -> Result<(), String> {
        use crate::font_opentype::GlyphMetrics;

        let curve = |x, upper, lower| {
            let mut path = BezPath::new();
            path.move_to((0., 0.));
            path.line_to((200., 0.));
            path.line_to((200., 400.));
            path.line_to((0., 400.));
            path.curve_to((x, upper), (x, lower), (0., 0.));
            path.close_path();
            (path, 600)
        };
        let mut letters = Letters::from([('A', curve(-5., 300., 100.)), ('B', curve(-20., 380., 20.))]);
        let features = Features {
            weight_masters: "A=B".into(),
            glyph_metrics: std::collections::BTreeMap::from([('B', GlyphMetrics { advance: 600, left_bearing: 30 })]),
            ..Default::default()
        };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof bearings", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        for (character, weight) in [('B', 400.), ('A', 900.)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or("Missing weight axis")?;
            let glyph = face.glyph_index(character).ok_or("Missing glyph")?;
            let mut pen = Pen(tiny_skia::PathBuilder::new());
            face.outline_glyph(glyph, &mut pen).ok_or("Missing outline")?;
            let left = pen.0.finish().ok_or("Empty outline")?.bounds().left();
            assert_eq!(left, 30., "the outline of {character} at weight {weight}");
        }
        Ok(())
    }

    #[test]
    fn proof_shaping_and_outlines_share_width_and_slant_coordinates() -> Result<(), String> {
        let rect = Rect::new(20., 0., 420., 700.).to_path(0.1);
        let mut letters = Letters::from([('A', (rect, 500))]);
        let mut features = Features { width_axis: true, slant_axis: true, ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof Axes", "", "ttf")?;
        let hb = harfrust::FontRef::from_index(&bytes, 0).map_err(|e| e.to_string())?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;

        for (width, slant) in [(78, -11), (100, 0), (75, -12), (99, -1)] {
            features.preview_width = width;
            features.preview_slant = slant;
            let instance = proof_instance(&mut face, &hb, &letters, &features)?;
            let outlines: Vec<_> = face.variation_coordinates().iter().map(|coord| coord.get()).collect();
            assert_eq!(outlines.len(), 2);
            // HarfRust represents an all-default instance with no coordinate entries.
            let coords = instance.coords();
            let shaping = if coords.is_empty() { vec![0; outlines.len()] } else { coords.iter().map(|coord| coord.to_bits()).collect() };
            assert_eq!(outlines, shaping, "proof width {width}, slant {slant}");
        }
        Ok(())
    }

    #[test]
    fn glyph_artboard_uses_a_gap_narrower_than_regular_spacing() {
        use vectorcraft_doc::Artboard;

        let mut doc = Document::new(275., 275.);
        let template = doc.artboards[0].clone();
        let edges = [
            Rect::new(-MAX_COORD, -MAX_COORD, -144., -144.),
            Rect::new(144., -MAX_COORD, MAX_COORD, -144.),
            Rect::new(-MAX_COORD, 144., -144., MAX_COORD),
            Rect::new(144., 144., MAX_COORD, MAX_COORD),
            Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 275., -MAX_COORD + 275.),
        ];
        doc.artboards = edges.into_iter().enumerate().map(|(index, rect)| Artboard { id: index as u32 + 1, rect, ..template.clone() }).collect();
        let placed = glyph_artboard_room(&doc, doc.artboards[4].rect, &[]).expect("the 288 point strip fits this glyph artboard");
        assert_eq!((placed.width(), placed.height()), (275., 275.));
        assert!([placed.x0, placed.y0, placed.x1, placed.y1].into_iter().all(|edge| edge.abs() <= MAX_COORD));
        assert!(doc.artboards.iter().all(|board| board.rect.intersect(placed).area() <= 0.));
        let too_wide = Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 300., -MAX_COORD + 300.);
        assert!(glyph_artboard_room(&doc, too_wide, &[]).is_err());
        doc.artboards[4].name = "A".into();
        let expected = serde_json::json!({"name": "U+0042", "x": placed.x0, "y": placed.y0, "width": 275., "height": 275.});
        assert_eq!(plan_glyph_artboard(&doc, 'B', false).unwrap(), expected);
        doc.artboards[4].rect = Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 300., -MAX_COORD + 300.);
        assert_eq!(plan_glyph_artboard(&doc, 'B', false).unwrap_err().to_string(), "There is no room on the canvas for the glyph artboard.");
    }

    #[test]
    fn glyph_artboard_neighbors_keep_priority_and_allow_edge_contact() {
        let blocked = Rect::new(20., 10., 30., 20.);
        let first_free = Rect::new(20., 20., 30., 30.);
        let later_free = Rect::new(0., 10., 10., 20.);
        let obstacle = Rect::new(19., 9., 29., 20.);
        let candidates = [blocked, first_free, later_free];
        assert_eq!(first_free_neighbor(&[obstacle], candidates.into_iter(), 10., 10.), Some(first_free));
        assert_eq!(first_free_neighbor(&[obstacle], [blocked].into_iter(), 10., 10.), None);
        assert_eq!(first_free_neighbor(&[obstacle], std::iter::empty(), 10., 10.), None);
    }

    #[test]
    fn glyph_artboard_neighbor_search_handles_a_crowded_sheet() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(20., 20.);
        let source = doc.artboards[0].clone();
        let size = source.rect.width();
        let gap = ARTBOARD_GAP;
        const COUNT: u32 = 50_000;
        for i in 1..COUNT {
            let mut board = source.clone();
            board.id += i;
            let x = f64::from(i) * size;
            board.rect = Rect::new(x, 0., x + size, size);
            doc.artboards.push(board);
        }
        let right = doc.artboards.last().unwrap().rect.x1;
        // Block every standard candidate except the bottom of the last artboard.
        let centers = (0..COUNT)
            .map(|i| Point::new(f64::from(i) * size, -size - gap))
            .chain((0..COUNT - 1).map(|i| Point::new(f64::from(i) * size, size + gap)))
            .chain([Point::new(-size - gap, 0.), Point::new(-gap, 0.), Point::new(right, 0.), Point::new(right + gap, 0.)]);
        let artwork = centers
            .map(|center| {
                let bounds = Rect::from_center_size(center, (2., 2.));
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()))
            })
            .collect();
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = artwork;

        let rect = glyph_artboard_room(&doc, source.rect, &glyph_artwork_bounds(&doc)).unwrap();
        assert_eq!(rect.x1, right);
        assert_eq!(rect.y0, size + gap);
    }

    #[test]
    fn glyph_outlines_are_built_only_for_assigned_artwork() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, NodeKind};

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let glyph = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 30., 30.)), Appearance::default_art());
        doc.insert(Some(layer), 0, glyph).unwrap();

        let member = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(125., 10., 145., 30.)), Appearance::default_art());
        let mut pasteboard = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        pasteboard.appearance = Appearance::default_art().into();
        doc.insert(Some(layer), 1, pasteboard).unwrap();

        OUTLINE_PATH_BUILDS.set(0);
        let board = doc.artboards[0].rect;
        let rect = glyph_artboard_room(&doc, board, &glyph_artwork_bounds(&doc)).unwrap();
        assert!(!rect.contains(Point::new(135., 20.)));
        assert_eq!(OUTLINE_PATH_BUILDS.get(), 0, "placement only needs bounds");
        let letters = collect(&doc, "", 800).unwrap();
        assert!(!letters.glyphs[&'A'].0.is_empty());
        assert_eq!(OUTLINE_PATH_BUILDS.get(), 1, "export only needs the assigned outline");
    }

    #[test]
    fn add_glyph_artboard_preserves_saved_sequence_mapping() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(275., 275.), None);
        session.execute("document.setFontSettings", &json!({"family": "Draft", "sequence": "β"})).unwrap();
        let add = json!({"character": "B"});
        let coverage = json!({"characters": "βB"});
        let before = session.execute("document.fontCoverage", &coverage).unwrap();
        let undo_steps = session.journal.len();

        let error = session.execute("document.addGlyphArtboard", &add).unwrap_err().to_string();
        assert!(error.contains("Rename each glyph artboard"), "{error}");
        assert_eq!(session.journal.len(), undo_steps);
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);

        let by_name = json!({"family": "Draft", "sequence": ""});
        assert!(session.execute("document.setFontSettings", &by_name).is_err());
        session.execute("artboard.rename", &json!({"index": 0, "name": "U+03B2"})).unwrap();
        session.execute("document.setFontSettings", &by_name).unwrap();
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);
        assert!(session.execute("document.addGlyphArtboard", &add).is_ok());
    }

    #[test]
    fn add_glyph_artboards_adds_every_missing_character_in_one_undo_step() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute("document.addGlyphArtboards", &json!({"characters": "AB C\u{7}B "})).unwrap();
        assert_eq!(result, json!({"indices": [1, 2], "unsupported": [" ", "\u{7}"]}));
        let revision = session.doc().unwrap().revision;
        let boards = &session.doc().unwrap().doc.artboards;
        assert_eq!(boards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["A", "U+0042", "U+0043"]);
        for board in &boards[1..] {
            assert_eq!(board.rect.size(), boards[0].rect.size());
        }
        for (index, board) in boards.iter().enumerate() {
            assert!(boards[index + 1..].iter().all(|other| board.rect.intersect(other.rect).size().min_side() <= 0.));
        }
        assert_eq!(boards.iter().map(|board| board.id).collect::<BTreeSet<_>>().len(), 3);
        let coverage = session.execute("document.fontCoverage", &json!({"characters": "ABC"})).unwrap();
        assert_eq!(coverage["missing"], json!([]));

        let journaled = session.journal.len();
        let unchanged = session.execute("document.addGlyphArtboards", &json!({"characters": "CAB"})).unwrap();
        assert_eq!(unchanged["indices"], json!([]));
        assert_eq!(session.doc().unwrap().revision, revision);
        assert_eq!(session.journal.len(), journaled, "a call that adds nothing is not recorded");

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn add_glyph_artboards_places_each_artboard_like_the_single_command() {
        // Each new artboard copies the first mapped character's artboard, which changes as earlier ones arrive.
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "Z".into();
        let blocker =
            Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(310., 0., 900., 500.)), vectorcraft_doc::Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, blocker).unwrap();
        let mut single = crate::Session::new();
        single.add_document(doc.clone(), None);
        for ch in ["D", "C", "B"] {
            single.execute("document.addGlyphArtboard", &json!({"character": ch})).unwrap();
        }
        let mut batch = crate::Session::new();
        batch.add_document(doc, None);
        batch.execute("document.addGlyphArtboards", &json!({"characters": "DCB"})).unwrap();
        let rects = |session: &crate::Session| session.doc().unwrap().doc.artboards.iter().map(|board| board.rect).collect::<Vec<_>>();
        assert_eq!(rects(&batch), rects(&single));
    }

    #[test]
    fn add_glyph_artboards_uses_named_and_saved_character_sets() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "0".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute("document.addGlyphArtboards", &json!({"characterSet": "Digits"})).unwrap();
        assert_eq!(result["indices"].as_array().map(Vec::len), Some(9));
        let saved = json!({"family": "Draft", "characterSets": {"Punctuation": ".,;,"}});
        session.execute("document.setFontSettings", &saved).unwrap();
        let coverage = session.execute("document.fontCoverage", &json!({"characterSet": "Punctuation"})).unwrap();
        assert_eq!(coverage["missing"], json!([".", ",", ";"]));
        let result = session.execute("document.addGlyphArtboards", &json!({"characterSet": "Punctuation"})).unwrap();
        assert_eq!(result["indices"], json!([10, 11, 12]));
        let report = session.execute("document.fontCharacterSetCoverage", &json!({})).unwrap();
        let rows = report["sets"].as_array().unwrap();
        assert_eq!(rows.len(), CHARACTER_SETS.len() + 1);
        assert_eq!(rows[5], json!({"name": "Digits", "custom": false, "total": 10, "mapped": 10, "missing": 0}));
        assert_eq!(rows[6], json!({"name": "Punctuation", "custom": true, "total": 3, "mapped": 3, "missing": 0}));
        assert_eq!(rows[0], json!({"name": "Basic Latin", "custom": false, "total": 52, "mapped": 0, "missing": 52}));
    }

    #[test]
    fn character_set_commands_reject_bad_parameters_without_changes() {
        let mut doc = Document::new(300., 500.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let undo_steps = session.journal.len();
        for (command, params, message) in [
            ("document.addGlyphArtboards", json!({"characterSet": "Klingon"}), "Unknown character set: Klingon"),
            ("document.addGlyphArtboards", json!({"characters": "B", "characterSet": "Digits"}), "not both"),
            ("document.addGlyphArtboards", json!({}), "Enter characters to check."),
            ("document.addGlyphArtboards", json!({"characters": 5}), "Enter characters to check."),
            ("document.addGlyphArtboards", json!({"characters": "B", "autoSpace": "yes"}), "Auto Space must be a boolean."),
            ("document.addGlyphArtboards", json!({"characters": "B", "extra": 1}), "unknown parameter `extra`"),
            ("document.fontCoverage", json!({"characterSet": 3}), "The character set must be a name."),
            ("document.fontCharacterSetCoverage", json!({"characters": "A"}), "unknown parameter `characters`"),
        ] {
            let error = session.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains(message), "{command} {params}: {error}");
        }
        let too_many: String = ('\u{4E00}'..).take(MAX_ADDED_GLYPH_ARTBOARDS + 1).collect();
        let error = session.execute("document.addGlyphArtboards", &json!({"characters": too_many})).unwrap_err().to_string();
        assert!(error.contains("at most 1,000"), "{error}");
        for sets in [
            json!({"Greek": "αβ"}),
            json!({" Mine": "αβ"}),
            json!({"": "αβ"}),
            json!({"Mine": ""}),
            json!({"Mine": "a b"}),
            json!({"Mine": "a\n"}),
            json!({"Mine": "a".repeat(4097)}),
            json!((0..=MAX_CUSTOM_CHARACTER_SETS).map(|n| (format!("Set {n}"), "a".to_owned())).collect::<BTreeMap<_, _>>()),
        ] {
            assert!(session.execute("document.setFontSettings", &json!({"family": "Draft", "characterSets": sets})).is_err(), "{sets}");
        }
        session.execute("document.setFontSettings", &json!({"family": "Draft", "sequence": "A"})).unwrap();
        let saved_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboards", &json!({"characters": "B"})).unwrap_err().to_string();
        assert!(error.contains("Rename each glyph artboard"), "{error}");
        assert_eq!(session.journal.len(), saved_steps);
        assert_eq!(saved_steps, undo_steps + 1);
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    /// Glyph artboards stay clear of the typing in progress, also where its edit is not in the document yet.
    #[test]
    fn glyph_artboards_avoid_typing_in_progress() {
        for (command, applied) in ["document.addGlyphArtboard", "document.addGlyphArtboards"].into_iter().flat_map(|c| [(c, true), (c, false)]) {
            let mut doc = Document::new(100., 100.);
            doc.artboards[0].name = "A".into();
            let mut session = crate::Session::new();
            session.prefs.real_time_drawing = false;
            session.add_document(doc, None);
            let text_x = 100. + ARTBOARD_GAP - 40.;
            let id = session.execute("text.create", &json!({"x": text_x, "y": 50, "text": "I"})).unwrap()["id"].as_u64().unwrap();
            let id = vectorcraft_doc::NodeId(id);
            let view = crate::ViewInfo::default();
            session.select_tool("type", view).unwrap();
            session.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 1, "caret": 1}));
            let artwork = |session: &crate::Session| session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
            let short = artwork(&session);
            session.tool_text(&"W".repeat(48), view).unwrap();
            if !applied {
                crate::tests::unapply_typing(&mut session);
            }
            assert!(crate::cmd::typing_in_progress(&session), "{command}: still typing");
            let params = if command == "document.addGlyphArtboard" { json!({"character": "B"}) } else { json!({"characters": "B"}) };
            session.execute(command, &params).unwrap();
            let grown = artwork(&session);
            assert!(grown.x1 > short.x1 + 100., "{command}: the typing is kept: {short:?} {grown:?}");
            let board = session.doc().unwrap().doc.artboards[1].rect;
            assert!(board.intersect(grown).area() <= 0., "{command}: {board:?} overlaps {grown:?}");
        }
    }

    /// Assigning glyphs checks the typing in progress even where its edit is not in the document yet.
    #[test]
    fn assignment_checks_typing_in_progress() {
        // The typed text's center moves from A alone into the part of A that the spare artboard overlaps.
        let mut doc = Document::new(1000., 100.);
        doc.artboards[0].name = "A".into();
        let mut spare = doc.artboards[0].clone();
        spare.id = 2;
        spare.name = "Spare".into();
        spare.rect = Rect::new(200., 0., 1200., 100.);
        doc.artboards.push(spare);
        let mut session = crate::Session::new();
        session.prefs.real_time_drawing = false;
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family": "Assignment"})).unwrap();
        let id = session.execute("text.create", &json!({"x": 40, "y": 50, "text": "I"})).unwrap()["id"].as_u64().unwrap();
        let view = crate::ViewInfo::default();
        session.select_tool("type", view).unwrap();
        session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        session.tool_text(&"W".repeat(48), view).unwrap();
        crate::tests::unapply_typing(&mut session);
        assert!(crate::cmd::typing_in_progress(&session), "still typing");
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [1], "characters": "S", "autoSpace": true})).unwrap_err().to_string();
        assert!(error.contains("Overlapping artboards make the mapping ambiguous."), "{error}");
        assert_eq!(session.doc().unwrap().doc.artboards[1].name, "Spare");
    }

    #[test]
    fn glyph_artboards_check_the_advance_of_the_stored_rectangle() {
        // Far from the origin, the stored height rounds away from the source's, and with it the advance.
        for command in ["document.addGlyphArtboard", "document.addGlyphArtboards"] {
            let mut doc = Document::new(100., 100.);
            doc.artboards = vec![
                new_glyph_artboard(1, 'R', Rect::new(0., 131_172., 100., 131_173.)),
                new_glyph_artboard(2, 'A', Rect::new(0., 0., 0.000_05, 0.1)),
                new_glyph_artboard(3, 'R', Rect::new(144., 0., 4_000_000., 100.)),
            ];
            doc.artboards[0].name = "Reference".into();
            doc.artboards[2].name = "Blocker".into();
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let params = if command == "document.addGlyphArtboard" {
                json!({"character": "B", "autoSpace": false})
            } else {
                json!({"characters": "B", "autoSpace": false})
            };
            let result = session.execute(command, &params);
            let boards = &session.doc().unwrap().doc.artboards;
            let added: Vec<_> = boards[3..].iter().map(|board| (board.rect, rounded_advance(board.rect.width(), board.rect.height()))).collect();
            let error = result.as_ref().err().map(ToString::to_string).unwrap_or_default();
            assert!(error.contains("Resize the source glyph artboard"), "{command}: {result:?} stored {added:?}");
            assert!(added.is_empty(), "{command}: the rejected command adds nothing: {added:?}");
        }
    }

    #[test]
    fn add_glyph_artboards_with_nothing_missing_ignores_the_glyph_limit() {
        let mut doc = Document::new(300., 500.);
        let rect = doc.artboards[0].rect;
        doc.artboards = ('\u{10000}'..).take(MAX_MAPPED_GLYPHS + 1).zip(1..).map(|(ch, id)| new_glyph_artboard(id, ch, rect)).collect();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let steps = session.journal.len();
        let result = session.execute("document.addGlyphArtboards", &json!({"characters": "\u{10000}"})).unwrap();
        assert_eq!(result, json!({"indices": [], "unsupported": []}));
        assert_eq!(session.journal.len(), steps);
        assert_eq!(session.doc().unwrap().doc.artboards.len(), MAX_MAPPED_GLYPHS + 1);
    }

    #[test]
    fn built_in_character_sets_hold_only_letters_or_digits() {
        for (name, _) in CHARACTER_SETS {
            let characters = builtin_character_set(name).unwrap();
            assert!(characters.chars().all(|ch| ch.is_alphanumeric()), "{name}");
            assert!(characters.chars().is_sorted(), "{name}");
        }
        assert_eq!(builtin_character_set("Greek").unwrap().chars().count(), 69);
        assert_eq!(builtin_character_set("Cyrillic").unwrap().chars().count(), 96);
        assert_eq!(builtin_character_set("Western European").unwrap().chars().count(), 62);
    }

    #[test]
    fn glyph_artboard_skips_slots_that_round_to_zero() {
        let mut doc = Document::new(1e-12, 1e-12);
        doc.artboards[0].name = "A".into();
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = Rect::new(1_000_000., 0., 1_000_100., 100.);
        doc.artboards.push(reference);
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let added = doc.artboards[2].rect;
        assert!(added.width() > 0. && added.height() > 0.);
        assert!(added.intersect(doc.artboards[0].rect).area() <= 0.);
        assert!(added.x0 < doc.artboards[1].rect.x0);

        let width = 1e-12;
        let height = 1e-12;
        let area = Rect::new(-1_000_000., -1_000_000., 100., 100.);
        let obstacle = Rect::new(area.x0, area.y0, 0., 0.);
        let fallback = first_free_artboard_rect(&[obstacle], area, width, height).unwrap();
        assert!(fallback.width() > 0. && fallback.height() > 0.);
        assert!(fallback.intersect(obstacle).area() <= 0.);
        assert!(first_free_artboard_rect(&[], area, width, height).is_some());
        assert!(first_free_artboard_rect(&[], Rect::new(-1_000_000., -1_000_000., -900_000., -900_000.), width, height).is_none());
        assert!(glyph_artboard_room(doc, Rect::new(0., 0., 0., height), &[]).is_err());
    }

    #[test]
    fn glyph_artboard_fallback_finds_tiny_space_beyond_the_origin() {
        for transpose in [false, true] {
            let mut doc = Document::new(1e-12, 1e-12);
            doc.artboards[0].name = "A".into();
            for (start, end) in [(-30., 0.), (0., 1_000_000.)] {
                let mut reference = doc.artboards[0].clone();
                reference.id = doc.next_artboard_id();
                reference.name = "Reference".into();
                reference.rect =
                    if transpose { Rect::new(-1_000_000., start, 1_000_000., end) } else { Rect::new(start, -1_000_000., end, 1_000_000.) };
                doc.artboards.push(reference);
            }
            let mut session = crate::Session::new();
            session.add_document(doc, None);

            session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
            let doc = &session.doc().unwrap().doc;
            let added = doc.artboards.last().unwrap().rect;
            assert!(side_in_range(added.width()) && side_in_range(added.height()));
            assert!(doc.artboards[..3].iter().all(|board| added.intersect(board.rect).area() <= 0.));
            assert!(if transpose { added.y1 <= -30. } else { added.x1 <= -30. });
        }
    }

    #[test]
    fn glyph_artboard_fallback_advances_past_a_rounded_obstacle_edge() {
        let edge = 1024_f64;
        let end = edge.next_up().next_up();
        let width = (edge.next_up() - edge) / 2.;
        let area = Rect::new(edge - 1., 0., end + 1., 1.);
        let obstacles = [Rect::new(area.x0, area.y0, edge, area.y1), Rect::new(end, area.y0, area.x1, area.y1)];
        let added = first_free_artboard_rect(&obstacles, area, width, 1.).unwrap();
        assert!(added.x0 >= edge && added.x1 <= end && added.width() > 0.);
    }

    #[test]
    fn glyph_artboard_limit_counts_only_mapped_characters() {
        let mut doc = Document::new(10., 10.);
        let template = doc.artboards[0].clone();
        let limit = 65_000;
        for (i, ch) in ('A'..).filter(|&ch| supported_glyph(ch)).take(limit - 1).enumerate() {
            let mut board = template.clone();
            board.id = (i + 2) as u32;
            board.name = format!("U+{:04X}", u32::from(ch));
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let add = |ch| json!({"character": ch});
        session.execute("document.addGlyphArtboard", &add('!')).unwrap();
        let undo_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboard", &add('?')).unwrap_err().to_string();
        assert!(error.contains("65,000"), "{error}");
        assert_eq!(session.journal.len(), undo_steps);
        assert_eq!(session.doc().unwrap().doc.artboards.len(), limit + 1);
    }

    #[test]
    fn glyph_artboard_reports_invalid_source_dimensions() {
        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        // There is room under the source, but its width exceeds the artboard creation limit.
        let width = 3_999_900.;
        session.execute("artboard.setProps", &json!({"index": 0, "width": width})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
        let undo_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap_err().to_string();
        assert!(error.contains("width and height must be more than 0 and at most"), "{error}");
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
        assert_eq!(session.journal.len(), undo_steps);
    }

    #[test]
    fn glyph_artboard_fallback_stays_near_the_source() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(275., 275.);
        let source = doc.artboards[0].rect;
        let offset = source.width() + ARTBOARD_GAP + 10.;
        let centers = [Point::new(offset, 10.), Point::new(-offset + 20., 10.), Point::new(10., offset), Point::new(10., -offset + 20.)];
        let layer = doc.layers[0].id;
        for center in centers {
            let bounds = Rect::from_center_size(center, (10., 10.));
            let node = Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art());
            doc.insert(Some(layer), 0, node).unwrap();
        }

        let rect = glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap();
        assert!((rect.center() - source.center()).hypot() < offset * 2., "{rect:?}");
        assert!(rect.intersect(source).area() <= 0.);
        assert!(centers.iter().all(|&center| !rect.contains(center)));
    }

    #[test]
    fn glyph_artboard_preferred_slot_handles_many_pasteboard_outlines() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(20., 20.);
        let source = doc.artboards[0].clone();
        const COUNT: u32 = 50_000;
        for i in 1..COUNT {
            let mut board = source.clone();
            board.id += i;
            let x = f64::from(i) * 40.;
            board.rect = Rect::new(x, 0., x + 20., 20.);
            doc.artboards.push(board);
        }
        let artwork = (0..COUNT)
            .map(|i| {
                let x = f64::from(i) * 40.;
                let bounds = Rect::new(x, 40., x + 10., 50.);
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()))
            })
            .collect();
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = artwork;

        let rect = glyph_artboard_room(&doc, source.rect, &glyph_artwork_bounds(&doc)).unwrap();
        assert_eq!(rect.x0 - doc.artboards.last().unwrap().rect.x1, ARTBOARD_GAP);
        assert_eq!(rect.y0, source.rect.y0);
    }

    #[test]
    fn glyph_artboard_fallback_handles_a_dense_occupied_strip() {
        let mut obstacles = vec![Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, 0.), Rect::new(-MAX_COORD, 1., MAX_COORD, MAX_COORD)];
        for step in 0..125_000 {
            let x = -MAX_COORD + f64::from(step) * 64.;
            obstacles.push(Rect::new(x, 0.5, x.next_up(), 0.5_f64.next_up()));
        }
        let canvas = Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD);
        assert!(first_free_artboard_rect(&obstacles, canvas, 128., 1.).is_none());
    }

    #[test]
    fn font_advance_keeps_the_upper_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 100_000. - ARTBOARD_GAP;
        check_added_glyph_advance(1600.0499999999997, Rect::new(right - 100., 0., right, 100.), Point::new(100_000., 0.), 16_000)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 131_072. - ARTBOARD_GAP;
        check_added_glyph_advance(0.05, Rect::new(right - 100., 0., right, 100.), Point::new(131_072., 0.), 1)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_in_a_neighbor_slot() -> Result<(), String> {
        check_added_glyph_advance(0.05, Rect::new(131_072., 0., MAX_COORD, 100.), Point::new(131_072., -100. - ARTBOARD_GAP), 1)
    }

    #[test]
    fn add_glyph_artboard_uses_nearby_space_on_an_infinite_canvas() {
        let mut doc = Document::new(100., 100.);
        doc.canvas = vectorcraft_doc::CanvasKind::Infinite;
        let source = Rect::new(8_000_000., 0., 8_000_100., 100.);
        doc.artboards[0].rect = source;
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.x0 > source.x1 && placed.x0 < source.x1 + source.width(), "{placed:?} is beside {source:?}");
        assert!(placed.y0 < source.y1 && placed.y1 > source.y0, "{placed:?} shares a row with {source:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_artwork_reaching_into_the_preferred_slot() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
        let artwork = Rect::new(preferred.x1 - 10., 20., preferred.x1 + 30., 80.);
        assert!(preferred.intersect(artwork).area() > 0.);
        assert!(!preferred.contains(artwork.center()));
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_a_shadow_on_a_group() {
        use std::sync::Arc;
        use vectorcraft_doc::Effect;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
        let geometry = Rect::new(preferred.x1 + 10., 20., preferred.x1 + 20., 80.);
        let shadow = geometry + craft_geom::Vec2::new(-30., 0.);
        assert!(preferred.intersect(geometry).area() <= 0.);
        assert!(preferred.intersect(shadow).area() > 0.);

        let path = Node::path(doc.alloc_id(), shapes::rectangle(geometry), Appearance::default_art());
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
        let mut appearance = Appearance::default();
        appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": -30, "y": 0, "blur": 0}), visible: true });
        group.appearance = appearance.into();
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.intersect(shadow).area() <= 0., "{placed:?} overlaps {shadow:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_strokes_on_paths_groups_and_layers() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Appearance;

        for owner in ["path", "group", "layer"] {
            let mut doc = Document::new(100., 100.);
            doc.artboards[0].name = "A".into();
            let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
            let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
            let geometry = Rect::new(preferred.x1 + 1., 20., preferred.x1 + 11., 80.);
            let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.);
            let mut path = Node::path(doc.alloc_id(), shapes::rectangle(geometry), Appearance::default());
            if owner == "path" {
                path.appearance = stroke.clone().into();
            }
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
            if owner == "group" {
                group.appearance = stroke.clone().into();
            }
            if owner == "layer" {
                Arc::make_mut(&mut doc.layers[0]).appearance = stroke.into();
            }
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            OUTLINE_PATH_BUILDS.set(0);
            let placed = glyph_artboard_room(&doc, doc.artboards[0].rect, &glyph_artwork_bounds(&doc)).unwrap();
            assert!(preferred.intersect(geometry).area() <= 0.);
            assert!(placed.intersect(geometry.inflate(5., 5.)).area() <= 0., "{owner} stroke reaches into {placed:?}");
            assert_eq!(OUTLINE_PATH_BUILDS.get(), 0);
        }
    }

    #[test]
    fn add_glyph_artboard_ignores_unpainted_paths_but_keeps_export_errors() {
        use std::sync::Arc;
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let source = doc.artboards[0].rect;
        let preferred_x = source.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + source.width(), source.height());
        let geometry = preferred.inflate(-10., -10.);
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let transparent = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(geometry), transparent);
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        assert_eq!(glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap(), preferred);

        Arc::make_mut(&mut doc.layers[0]).appearance = Appearance::default_art().into();
        let placed = glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap();
        assert!(!placed.contains(geometry.center()));
        let mut board = doc.artboards[0].clone();
        board.rect = preferred;
        board.name = "B".into();
        board.id = doc.next_artboard_id();
        doc.artboards.push(board);
        let Err(error) = collect(&doc, "", 800) else { panic!("The assigned layer appearance should block export") };
        assert!(error.contains("Expand group and layer appearances"), "{error}");
    }

    #[test]
    fn glyph_artboard_copy_does_not_widen_into_artwork() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(1.05, 100.);
        doc.artboards[0].name = "A".into();
        let copy_x = 131_072.;
        let right = copy_x - ARTBOARD_GAP;
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = Rect::new(right - 100., 0., right, 100.);
        doc.artboards.push(reference);

        // At this position the copied width rounds down across an advance boundary.
        let edge = copy_x + doc.artboards[0].rect.width();
        let artwork = Rect::new(edge, 20., edge + 2., 80.);
        // Place the outside edge of the default 1 pt stroke at the copy edge.
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork.inflate(-0.5, -0.5)), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert_eq!(doc.artboards[2].rect.origin(), Point::new(copy_x, 0.));
        assert!(doc.artboards[2].rect.intersect(artwork).area() <= 0., "The copy widened into artwork at its right edge");
        assert!(collect(doc, "", 0).unwrap().glyphs[&'B'].0.is_empty());
    }

    fn check_added_glyph_advance(width: f64, reference_rect: Rect, copy_origin: Point, expected: u16) -> Result<(), String> {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(width, 100.);
        doc.artboards[0].name = "A".into();
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = reference_rect;
        doc.artboards.insert(0, reference);
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let mut settings = json!({"family": "Draft", "autoSpace": false});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).map_err(|e| e.to_string())?;
        let doc = &session.doc().map_err(|e| e.to_string())?.doc;
        assert_eq!(doc.artboards[2].rect.origin(), copy_origin);
        let centers = [doc.artboards[1].rect.center(), doc.artboards[2].rect.center()];

        settings["sample"] = json!("AB");
        let saved = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(saved["changed"], true);
        session
            .edit("Draw glyphs", |doc, _| {
                let layer = doc.layers[0].id;
                for Point { x, y } in centers {
                    // Assign by center so the outline can overhang a one-unit advance.
                    let shape = shapes::rectangle(Rect::new(x - 1., y - 30., x + 1., y + 30.));
                    let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
                    doc.insert(Some(layer), 0, node)?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let exported = session.execute("document.exportFont", &json!({"format": "ttf"})).map_err(|e| e.to_string())?;
        let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().ok_or("Missing font data")?).ok_or("Invalid font data")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        for ch in ['A', 'B'] {
            assert_eq!(face.glyph_index(ch).and_then(|id| face.glyph_hor_advance(id)), Some(expected), "{ch}");
        }
        Ok(())
    }

    #[test]
    fn font_advance_rejects_artboard_widths_beyond_the_limits() {
        for width in [1600.1, 1600.05, 0.049, 0.05_f64.next_down()] {
            let mut doc = Document::new(width, 100.);
            doc.artboards[0].name = "A".into();
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let error = session.execute("document.setFontSettings", &json!({"family": "Draft", "autoSpace": false})).unwrap_err();
            assert!(error.to_string().contains("The glyph artboard has an invalid size.\nA"), "{error}");
        }
    }

    #[test]
    fn add_glyph_artboard_rejects_out_of_range_manual_advance() {
        let mut session = wide_glyph_with_saved_advance(false);
        let before = session.doc().unwrap().doc.artboards.clone();

        let error = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap_err();

        assert_eq!(
            error.to_string(),
            "invalid parameters for `document.addGlyphArtboard`: Resize the source glyph artboard or turn on Fit margins to visible outlines."
        );
        assert_eq!(session.doc().unwrap().doc.artboards, before);
    }

    #[test]
    fn add_glyph_artboard_accepts_out_of_range_advance_with_auto_space() {
        for (saved_auto_space, params) in [(false, json!({"character": "B", "autoSpace": true})), (true, json!({"character": "B"}))] {
            let mut session = wide_glyph_with_saved_advance(saved_auto_space);
            let result = session.execute("document.addGlyphArtboard", &params).unwrap();

            let boards = &session.doc().unwrap().doc.artboards;
            assert_eq!(boards.len(), 2);
            let added = &boards[result["index"].as_u64().unwrap() as usize];
            assert_eq!(added.rect.size(), boards[0].rect.size());
        }
    }

    #[test]
    fn add_glyph_artboard_rejects_non_boolean_auto_space() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(100., 100.), None);

        for auto_space in [json!("true"), Value::Null] {
            let error = session.execute("document.addGlyphArtboard", &json!({"character": "B", "autoSpace": auto_space})).unwrap_err();
            assert_eq!(error.to_string(), "invalid parameters for `document.addGlyphArtboard`: Auto Space must be a boolean.");
        }
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    fn wide_glyph_with_saved_advance(auto_space: bool) -> crate::Session {
        let mut doc = Document::new(1700., 100.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let settings = json!({
            "family": "Draft",
            "autoSpace": auto_space,
            "features": {"glyphMetrics": {"A": {"advance": 600, "leftBearing": 30}}}
        });
        session.execute("document.setFontSettings", &settings).unwrap();
        session
    }

    #[test]
    fn add_glyph_artboard_uses_open_space_through_the_registry() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        let source = doc.artboards[0].rect;
        let artwork = shapes::rectangle(Rect::new(source.x1 + ARTBOARD_GAP, 40., source.x1 + ARTBOARD_GAP + 80., 80.));
        let node = Node::path(doc.alloc_id(), artwork, Appearance::default_art());
        let center = node.geometric_bounds().unwrap().center();
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "β"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let index = result["index"].as_u64().unwrap() as usize;
        assert_eq!(glyph_artboards(doc, "").unwrap(), [('A', 0), ('β', index)]);
        assert_eq!(doc.artboards[index].rect.size(), source.size());
        assert!(!doc.artboards[index].rect.contains(center));
        for character in ["β", " ", "AB"] {
            assert!(session.execute("document.addGlyphArtboard", &json!({"character": character})).is_err());
        }
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 2);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn spacing_proof_matches_the_compiled_kerning() -> Result<(), String> {
        let glyph = craft_geom::Rect::new(30., 0., 380., 600.).to_path(0.1);
        let letters = Letters::from([('A', (glyph, 500))]);
        let bytes = export(&letters, "Proof", "AA -60", "ttf")?;
        let rows = spacing_proof(&bytes, "AA\nA", &letters, &Features::default())?;
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].advance, rows[0].shaped_advance, rows[1].origin), (500, 440, 440));
        assert_eq!((rows[0].left_bearing, rows[0].right_bearing), (30, 120));
        assert_eq!((rows[2].line, rows[2].origin), (2, 0));
        let csv = String::from_utf8(spacing_csv(&rows)).map_err(|e| e.to_string())?;
        assert!(csv.starts_with('\u{feff}'));
        assert!(csv.contains(",0,500,440,0,30,120,U+0041,false\r\n"));
        Ok(())
    }

    #[test]
    fn spacing_proof_uses_variable_weight_bearings() -> Result<(), String> {
        let regular = craft_geom::Rect::new(30., 0., 380., 600.).to_path(0.1);
        let heavy = craft_geom::Rect::new(90., 0., 550., 600.).to_path(0.1);
        let mut letters = Letters::from([('A', (regular, 500)), ('B', (heavy, 650))]);
        let features = Features { weight_masters: "A=B".into(), preview_weight: 900, ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let rows = spacing_proof(&bytes, "A", &letters, &features)?;
        assert_eq!((rows[0].advance, rows[0].left_bearing, rows[0].right_bearing), (650, 90, 100));
        for preview_weight in [401, 501, 751, 899] {
            let rows = spacing_proof(&bytes, "A", &letters, &Features { preview_weight, ..features.clone() })?;
            assert_eq!(i32::from(rows[0].advance), rows[0].shaped_advance);
        }
        Ok(())
    }

    #[test]
    fn spacing_proof_measures_the_visible_color_outline() -> Result<(), String> {
        let base = craft_geom::Rect::new(20., 0., 200., 600.).to_path(0.1);
        let mut color = BezPath::new();
        color.move_to((20., 0.));
        color.quad_to((800., 300.), (20., 600.));
        color.close_path();
        let canceled = craft_geom::Rect::new(600., 50., 720., 200.).to_path(0.1);
        color.extend(canceled.reverse_subpaths());
        color.extend(canceled);
        let mut letters = Letters::from([('A', (base, 500)), ('B', (color, 500))]);
        let features = Features { layers: "A=B#FF0000".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let rows = spacing_proof(&bytes, "A", &letters, &features)?;
        assert_eq!((rows[0].left_bearing, rows[0].right_bearing), (20, 90));
        assert!(!rows[0].estimated_bearings);
        Ok(())
    }

    #[test]
    fn proof_sheet_keeps_each_sample_on_its_own_row() -> Result<(), String> {
        let block = Rect::new(20., 0., 280., 600.).to_path(0.1);
        let letters = Letters::from([('A', (block, 500))]);
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let settings = Features::default();
        let row = proof(&bytes, "A", &letters, &settings)?;
        let sheet = proof_sample(&bytes, "A\nA", &letters, &settings)?;
        assert_eq!((sheet.width(), sheet.height()), (840, 360));
        assert_eq!(&sheet.data()[row.data().len()..], row.data());
        assert!(proof_sample(&bytes, &"A\n".repeat(21), &letters, &settings).is_err());
        Ok(())
    }

    #[test]
    fn coverage_and_group_kerning_use_imported_glyph_mappings() -> crate::Result<()> {
        let block = Rect::new(20., 0., 280., 600.).to_path(0.1);
        let letters = Letters::from([('A', (block.clone(), 520)), ('V', (block, 610))]);
        let bytes = export(&letters, "Imported Proof", "", "ttf").map_err(|error| bad("document.importFontOutlines", error))?;
        let mut session = crate::Session::new();
        let data = vectorcraft_format::base64_encode(&bytes);
        session.execute("document.importFontOutlines", &json!({"name":"proof.ttf","dataBase64":data,"characters":"VA"}))?;
        let settings = session.doc()?.doc.unknown[KEY].clone();
        assert_eq!(settings["features"]["glyphMetrics"]["A"]["advance"], 520);

        let coverage = session.execute("document.fontCoverage", &json!({"characters":"AVZ"}))?;
        assert_eq!(coverage, json!({"glyphs":[{"character":"A","index":1},{"character":"V","index":0}],"missing":["Z"],"unsupported":[]}));
        let pairs = session.execute("document.groupKerning", &json!({"left":"AV","right":"V","adjustment":-30}))?;
        assert_eq!(pairs, json!({"pairs":"AV -30, VV -30"}));
        assert_eq!(session.doc()?.doc.unknown[KEY], settings);
        Ok(())
    }

    #[test]
    fn glyph_coverage_uses_character_mappings_and_preserves_missing_order() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "U+00C1".into();
        let mut board = doc.artboards[0].clone();
        board.name = "A".into();
        doc.artboards.push(board);
        let mapped = glyph_artboards(&doc, "")?;
        assert_eq!(mapped, vec![('A', 1), ('Á', 0)]);
        let coverage = glyph_coverage(&mapped, " AΩÁΩβ\u{2003}");
        assert_eq!(coverage.missing, vec!['Ω', 'β']);
        assert_eq!(coverage.unsupported, vec!['\u{2003}']);
        assert_eq!(group_kerning(&mapped, "AA -12", "AÁ", "Á", -22)?, "AA -12, AÁ -22, ÁÁ -22");
        assert!(group_kerning(&mapped, "", "AA", "Á", -22).is_err());
        assert!(group_kerning(&mapped, "", "A", "Z", -22).is_err());
        assert_eq!(glyph_artboards(&doc, "XY")?, vec![('X', 0), ('Y', 1)]);
        assert!(glyph_artboards(&doc, "XX").is_err());
        Ok(())
    }

    #[test]
    fn spacing_csv_export_uses_the_saved_sample_and_keeps_explicit_blank_samples() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 50., 280., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sample":"A\r\nAA"})).map_err(|e| e.to_string())?;
        let mut export_csv = |sample: Option<&str>| -> Result<String, String> {
            let mut params = json!({"format":"csv"});
            if let Some(sample) = sample {
                params["sample"] = sample.into();
            }
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let csv = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing CSV data")?).ok_or("Invalid CSV data")?;
            String::from_utf8(csv).map_err(|e| e.to_string())
        };
        let saved = export_csv(None)?;
        assert_eq!(saved.lines().filter(|row| row.starts_with("2,A,")).count(), 2);
        assert_eq!(export_csv(Some(""))?.lines().count(), 1);
        assert_eq!(export_csv(Some(&"A".repeat(80)))?.lines().count(), 81);
        assert!(export_csv(Some(&"A".repeat(81))).is_err());
        assert!(export_csv(Some(&"A\n".repeat(20))).is_err());
        assert!(export_csv(Some("B")).is_err());
        Ok(())
    }

    type FontTables = Vec<([u8; 4], Vec<u8>)>;

    /// The tables of a WOFF file, or of a WOFF2 file with untransformed tables, with the `head`
    /// table's checksum adjustment and created and modified times cleared.
    fn tables_without_times(font: &[u8]) -> Result<FontTables, String> {
        let be32 = |at: usize| -> Result<u32, String> {
            font.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "Truncated font".to_owned())
        };
        let count = usize::from(u16::from_be_bytes([font[12], font[13]]));
        let mut tables = Vec::new();
        if font.starts_with(b"wOFF") {
            for row in (0..count).map(|index| 44 + 20 * index) {
                let (offset, length) = (be32(row + 4)? as usize, be32(row + 8)? as usize);
                tables.push((be32(row)?.to_be_bytes(), font[offset..offset + length].to_vec()));
            }
        } else {
            assert_eq!(&font[..4], b"wOF2");
            // The directory gives each table's tag (head is known tag 1) and length, and one
            // Brotli stream holds the tables in order.
            let mut pos = 48;
            let mut rows = Vec::new();
            for _ in 0..count {
                let flags = font[pos];
                pos += 1;
                let tag = match flags & 63 {
                    63 => {
                        pos += 4;
                        be32(pos - 4)?.to_be_bytes()
                    }
                    1 => *b"head",
                    known => [0, 0, 0, known],
                };
                let mut length = 0;
                loop {
                    let byte = font[pos];
                    pos += 1;
                    length = (length << 7) | usize::from(byte & 127);
                    if byte < 128 {
                        break;
                    }
                }
                rows.push((tag, length));
            }
            let mut stream = Vec::new();
            brotli::BrotliDecompress(&mut &font[pos..], &mut stream).map_err(|e| e.to_string())?;
            let mut offset = 0;
            for (tag, length) in rows {
                tables.push((tag, stream[offset..offset + length].to_vec()));
                offset += length;
            }
        }
        for (tag, data) in &mut tables {
            if tag == b"head" {
                data[8..12].fill(0);
                data[20..36].fill(0);
            }
        }
        Ok(tables)
    }

    #[test]
    fn web_font_package_holds_both_fonts_a_matching_rule_and_the_sample_specimen() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 50., 280., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof Sans","sample":"A\r\n<A&>"})).map_err(|e| e.to_string())?;
        let mut run = |params: Value| -> Result<(Value, Vec<u8>), String> {
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing data")?).ok_or("Invalid data")?;
            Ok((data, bytes))
        };
        let (result, zip) = run(json!({"format":"web"}))?;
        let names = ["Proof Sans-Regular.woff2", "Proof Sans-Regular.woff", "Proof Sans-Regular.css", "Proof Sans-Regular.html"];
        assert_eq!(result["files"], json!(names));
        assert_eq!(result["glyphs"], 1);
        let files = fileio::zip::entries(&zip)?;
        assert_eq!(files.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), names);
        // The package's fonts are the files the woff2 and woff formats write, apart from the time of export.
        assert_eq!(tables_without_times(&files[0].1)?, tables_without_times(&run(json!({"format":"woff2"}))?.1)?);
        assert_eq!(tables_without_times(&files[1].1)?, tables_without_times(&run(json!({"format":"woff"}))?.1)?);
        let css = std::str::from_utf8(&files[2].1).map_err(|e| e.to_string())?;
        assert!(css.contains("font-family: \"Proof Sans\";"), "{css}");
        assert!(css.contains(r#"src: url("Proof%20Sans-Regular.woff2") format("woff2"), url("Proof%20Sans-Regular.woff") format("woff");"#), "{css}");
        assert!(css.contains("font-weight: 400;\n  font-style: normal;"), "{css}");
        let html = std::str::from_utf8(&files[3].1).map_err(|e| e.to_string())?;
        // The specimen embeds both fonts in the same order, so it opens from a folder.
        let embedded = css.replace(
            r#"url("Proof%20Sans-Regular.woff2") format("woff2"), url("Proof%20Sans-Regular.woff") format("woff")"#,
            &format!(
                "url(\"data:font/woff2;base64,{}\") format(\"woff2\"), url(\"data:font/woff;base64,{}\") format(\"woff\")",
                vectorcraft_format::base64_encode(&files[0].1),
                vectorcraft_format::base64_encode(&files[1].1)
            ),
        );
        assert!(html.contains(&format!("<style>\n{embedded}.specimen {{")), "{html}");
        assert!(!html.contains("<link"), "{html}");
        assert!(html.contains("<p dir=\"auto\">A</p>\n<p dir=\"auto\">&lt;A&amp;&gt;</p>\n</div>"), "{html}");

        // An explicit sample replaces the saved one, and an empty one sets the mapped characters.
        let (_, zip) = run(json!({"format":"web","sample":""}))?;
        let html = String::from_utf8(fileio::zip::entries(&zip)?.remove(3).1).map_err(|e| e.to_string())?;
        assert!(html.contains("<div class=\"specimen\">\n<p dir=\"auto\">A</p>\n</div>"), "{html}");
        let (_, zip) = run(json!({"format":"web","sample":"A\n\nA\rA"}))?;
        let html = String::from_utf8(fileio::zip::entries(&zip)?.remove(3).1).map_err(|e| e.to_string())?;
        // Each line takes its own direction, as in the PNG proof.
        assert!(html.contains("<p dir=\"auto\">A</p>\n<p dir=\"auto\">&#160;</p>\n<p dir=\"auto\">A</p>\n<p dir=\"auto\">A</p>"), "{html}");
        // The specimen takes the same limits as a proof sheet, a single line included, and a bare
        // carriage return ends a line.
        assert!(validate_web_sample(&format!("{}A", "A\r\n".repeat(19))).is_ok());
        for sample in ["A".repeat(81), "A\n".repeat(20), "A\r".repeat(20)] {
            let error = run(json!({"format":"web","sample":sample})).err().ok_or("A sample past the limits exported")?;
            assert!(error.contains("Use 1 to 20 proof lines of up to 80 characters each."), "{error}");
        }
        let error = run(json!({"format":"ttf","sample":"A"})).err().ok_or("A TTF export accepted a sample")?;
        assert!(error.contains("Only PNG proofs, CSV proofs and web font packages accept sample text."), "{error}");
        Ok(())
    }

    #[test]
    fn web_font_rule_describes_the_style_and_variable_axes() -> Result<(), String> {
        let rect = |w| (Rect::new(20., 0., w, 650.).to_path(0.1), 600);
        let glyphs = || Letters::from([('A', rect(300.)), ('B', rect(500.))]);
        let css = |features: Features| -> Result<String, String> {
            let mut letters = glyphs();
            features.apply(&mut letters)?;
            let files = web_package_files(&letters, "Proof", "", "AB")?;
            let html = String::from_utf8(files[3].1.clone()).map_err(|e| e.to_string())?;
            Ok(format!("{}{html}", String::from_utf8(files[2].1.clone()).map_err(|e| e.to_string())?))
        };
        let bold = css(Features { style: Style::BoldItalic, italic_angle: -12, ..Default::default() })?;
        assert!(bold.contains("url(\"Proof-BoldItalic.woff2\")"), "{bold}");
        assert!(bold.contains("font-weight: 700;\n  font-style: italic;"), "{bold}");
        assert!(bold.contains("font-weight: 700; font-style: italic;"), "{bold}");
        let variable = css(Features { weight_masters: "A=B".into(), width_axis: true, slant_axis: true, ..Default::default() })?;
        assert!(variable.contains("font-weight: 400 900;\n  font-stretch: 75% 100%;\n  font-style: oblique 0deg 12deg;"), "{variable}");
        // The specimen shows the default instance.
        assert!(variable.contains("font-weight: 400; font-style: normal;"), "{variable}");
        Ok(())
    }

    #[test]
    fn web_font_names_are_escaped_for_css_and_urls() {
        assert_eq!(css_string("A \"B\" \\ </style>\n"), "\"A \\\"B\\\" \\\\ \\3c /style\\3e \\a \"");
        assert_eq!(url_path("Proof Sans-Régular_1.~"), "Proof%20Sans-R%C3%A9gular_1.~");
    }

    #[test]
    fn coverage_and_group_kerning_queries_use_the_saved_mapping() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id = doc.next_artboard_id();
        board.name = "B".into();
        doc.artboards.push(board);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sequence":"XY","pairs":"XY -20"})).map_err(|e| e.to_string())?;
        let revision = session.active().ok_or("Missing document")?.revision;
        let result = session.execute("document.fontCoverage", &json!({"characters":"YA"})).map_err(|e| e.to_string())?;
        assert_eq!(result["glyphs"][1], json!({"character":"Y","index":1}));
        assert_eq!(result["missing"], json!(["A"]));
        let result = session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-10})).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "XY -20, YX -10");
        let params = json!({"left":"B","right":"A","adjustment":-10,"sequence":"","pairs":""});
        let result = session.execute("document.groupKerning", &params).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "BA -10");
        assert!(session.execute("document.fontCoverage", &json!({"characters":"A","sequence":false})).is_err());
        assert!(session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-32769})).is_err());
        assert_eq!(session.active().ok_or("Missing document")?.revision, revision);
        Ok(())
    }

    #[test]
    fn group_kerning_preserves_the_pair_list_when_the_adjustments_match() -> Result<(), String> {
        let mapped: Vec<_> = ('A'..='B').enumerate().map(|(index, ch)| (ch, index)).collect();
        let input = "BA -20, AA -10";
        assert_eq!(group_kerning(&mapped, input, "B", "A", -20)?, input);
        assert_eq!(group_kerning(&mapped, input, "B", "A", -19)?, "AA -10, BA -19");
        assert!(group_kerning(&mapped, "BA -20, BA -10", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, "BC -20", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, input, "", "A", -19).is_err());
        Ok(())
    }

    #[test]
    fn proof_selects_the_same_colors_as_the_exported_palette() -> Result<(), String> {
        let rect = Rect::new(20., 0., 420., 700.).to_path(0.1);
        let mut letters = Letters::from([('A', (rect, 500))]);
        let mut features = Features {
            layers: "A=A#FF0000".into(),
            palettes: vec![std::collections::BTreeMap::from([("FF0000".into(), [0, 128, 255])])],
            ..Default::default()
        };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Palette Proof", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        assert_eq!(face.color_palettes().map(std::num::NonZeroU16::get), Some(2));
        let cpal = face.raw_face().table(ttf_parser::Tag::from_bytes(b"CPAL")).ok_or("Missing palette table.")?;
        let offset = u32::from_be_bytes(cpal[8..12].try_into().map_err(|_| "Invalid palette offset.")?) as usize;
        assert_eq!(&cpal[offset..offset + 8], &[0, 0, 255, 255, 255, 128, 0, 255]);
        let original = proof(&bytes, "A", &letters, &features)?;
        assert!(original.data().as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
        features.preview_palette = 1;
        let alternate = proof(&bytes, "A", &letters, &features)?;
        assert!(alternate.data().as_chunks::<4>().0.contains(&[0, 128, 255, 255]));
        Ok(())
    }

    #[test]
    fn authored_small_caps_fractions_and_context_shape_in_the_proof() -> Result<(), String> {
        let mut letters = Letters::from(['a', 'A', 'B', 'C', '1', '/', '2', '3', '½', '⅔', 'Z'].map(|ch| {
            let x = 100. + f64::from(u32::from(ch));
            (ch, (Rect::new(20., 0., x, 600.).to_path(0.1), 500))
        }));
        let mut settings = Features {
            glyph_metrics: std::collections::BTreeMap::from([('A', GlyphMetrics { advance: 510, left_bearing: 30 })]),
            small_caps: "a=A".into(),
            stylistic_sets: std::collections::BTreeMap::from([(1, "B=C,3=C".into())]),
            fractions: "1/2=½,1/22=Z,2/3=⅔".into(),
            contextual: "ABA=C".into(),
            ..Default::default()
        };
        settings.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index('A').ok_or("Missing substituted glyph A.")?;
        assert_eq!((face.glyph_hor_advance(glyph), face.glyph_hor_side_bearing(glyph)), (Some(510), Some(30)));
        settings.preview_features = vec!["smcp".into(), "frac".into(), "ss01".into()];
        let draw = |sample| proof(&bytes, sample, &letters, &settings);
        assert!(draw("a")? == draw("A")?);
        assert!(draw("1/2")? == draw("½")?);
        assert!(draw("11/2")? != draw("1½")?);
        assert!(draw("1/22")? == draw("Z")?);
        assert!(draw("1/222")? != draw("Z2")?);
        let mut only_style = settings.clone();
        only_style.preview_features.retain(|tag| tag != "frac");
        assert!(draw("1/23")? == proof(&bytes, "1/2C", &letters, &only_style)?);
        assert!(draw("11/2/3")? == draw("11/⅔")?);
        assert!(draw("B")? == draw("C")?);
        assert!(draw("ABA")? == draw("ACA")?);
        settings.preview_features.clear();
        assert!(proof(&bytes, "ABA", &letters, &settings)? == proof(&bytes, "ACA", &letters, &settings)?);
        Ok(())
    }

    #[test]
    fn stylistic_alternates_and_fractions_apply_in_the_order_of_the_shaper() -> Result<(), String> {
        let mut letters = Letters::from(['A', '1', '/', '2', '3', '½', 'क'].map(|ch| {
            let x = 100. + f64::from(u32::from(ch) % 1000);
            (ch, (Rect::new(20., 0., x, 600.).to_path(0.1), 500))
        }));
        let settings =
            Features { fractions: "1/2=½".into(), alternates: "3=1,½=A".into(), preview_features: vec!["frac".into()], ..Default::default() };
        settings.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let plain = |sample| proof(&bytes, sample, &letters, &settings);
        let mut alternate = settings.clone();
        alternate.preview_alternate = 1;
        let draw = |sample| proof(&bytes, sample, &letters, &alternate);
        // In a Latin run, salt applies before frac: a typed 3 becomes 1 and forms the fraction, and the fraction stays ½.
        assert!(draw("3/2")? == plain("½")?);
        assert!(draw("1/2")? == plain("½")?);
        assert!(draw("½")? == plain("A")?);
        assert!(plain("½")? != plain("A")?);
        // The Indic shaper applies frac in an earlier stage than salt, so salt replaces the fraction output.
        assert!(draw("क1/2")? == draw("क½")?);
        assert!(draw("क½")? != plain("क½")?);
        assert!(draw("क3/2")? != draw("क½")?);
        Ok(())
    }
    use craft_geom::{Point, Rect, Shape, shapes};
    use vectorcraft_doc::{Appearance, Node};
    #[test]
    fn sample_ignores_unused_advances_and_invisible_gradients() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let invisible = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        for (i, art) in [Appearance::default_art(), invisible].into_iter().enumerate() {
            let x = 20. + i as f64 * 300.;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 100., x + 150., 500.)), art);
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut b = doc.artboards[0].clone();
        b.id += 1;
        b.name = "B".into();
        b.rect = Rect::new(650., 0., 20650., 1000.);
        doc.artboards.push(b);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for fit in [false, true] {
            let params = json!({"sample":"AA","autoSpace":fit,"gap":50});
            let result = session.execute("document.suggestKerning", &params).map_err(|e| e.to_string())?;
            assert_eq!(result["pairs"], if fit { "AA -50" } else { "AA -400" });
        }
        Ok(())
    }

    #[test]
    fn fitted_width_can_replace_an_oversized_advance() -> Result<(), String> {
        let mut doc = Document::new(1000., 50.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(900., 5., 920., 40.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut params = json!({"family":"Proof", "format":"ttf"});
        assert!(session.execute("document.exportFont", &params).is_err());
        params["autoSpace"] = json!(true);
        session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn draft_settings_accept_an_open_path() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut path = BezPath::new();
        path.move_to((10., 10.));
        path.line_to((240., 60.));
        path.line_to((150., 420.));
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let settings = json!({"family":"Draft"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], false);
        assert_eq!(session.journal.len(), before);
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }

    fn ligature_caret_draft() -> crate::Session {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "ﬁ".into();
        for (offset, name) in [(1, "f"), (2, "i")] {
            let mut board = doc.artboards[0].clone();
            board.id += offset;
            board.name = name.into();
            let x = f64::from(offset) * 650.;
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session
    }

    #[test]
    fn draft_ligature_caret_bounds_are_checked_for_fixed_width_settings() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let mut settings = json!({"family":"Draft","autoSpace":false,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=600"}});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret at the fixed advance was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["autoSpace"] = json!(true);
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn assignment_checks_carets_against_fixed_advances_before_saving_fixed_spacing() -> crate::Result<()> {
        let mut session = ligature_caret_draft();
        session.edit("Add spare artboard", |doc, _| {
            let mut spare = doc.artboards[0].clone();
            spare.id = 4;
            spare.name = "Spare".into();
            spare.rect = Rect::new(1950., 0., 2550., 1000.);
            doc.artboards.push(spare);
            Ok(())
        })?;
        let settings = json!({"family":"Draft","autoSpace":true,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=600"}});
        session.execute("document.setFontSettings", &settings)?;
        let command = "document.assignFontGlyphs";
        let error = session.execute(command, &json!({"indices": [3], "characters": "B", "autoSpace": false})).unwrap_err().to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");
        assert_eq!(session.doc()?.doc.unknown[KEY]["autoSpace"], true);
        assert_eq!(session.doc()?.doc.artboards[3].name, "Spare");
        assert_eq!(session.execute(command, &json!({"indices": [3], "characters": "B", "autoSpace": true}))?["changed"], true);
        Ok(())
    }

    #[test]
    fn assignment_caret_check_keeps_width_checks_on_changed_glyphs() -> crate::Result<()> {
        let mut session = ligature_caret_draft();
        session.edit("Add spare artboard", |doc, _| {
            let mut spare = doc.artboards[0].clone();
            spare.id = 4;
            spare.name = "Spare".into();
            spare.rect = Rect::new(1950., 0., 2550., 1000.);
            doc.artboards.push(spare);
            Ok(())
        })?;
        session.execute("document.setFontSettings", &json!({"family":"Draft","features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=300"}}))?;
        session.edit("Widen unrelated glyph artboard", |doc, _| {
            doc.artboards[1].rect.x1 = doc.artboards[1].rect.x0 + 20_000.;
            Ok(())
        })?;
        // The unchanged f artboard is out of range; only the renamed artboard's advance is checked.
        let result = session.execute("document.assignFontGlyphs", &json!({"indices": [3], "characters": "B"}))?;
        assert_eq!(result["renamed"], json!([3]));
        Ok(())
    }

    #[test]
    fn auto_spaced_draft_rejects_carets_at_the_advance_limit() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let mut settings = json!({"family":"Draft","autoSpace":true,"features":{"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=16000"}});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret at the auto-spacing limit was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["features"]["ligatureCarets"] = json!("ﬁ=15999");
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn auto_spaced_draft_checks_carets_against_custom_advances() -> Result<(), String> {
        let mut session = ligature_caret_draft();
        let features = json!({"ligatures":"fi=ﬁ","ligatureCarets":"ﬁ=150","glyphMetrics":{"ﬁ":{"advance":100,"leftBearing":0}}});
        let mut settings = json!({"family":"Draft","autoSpace":true,"features":features});
        let error = session.execute("document.setFontSettings", &settings).err().ok_or("A caret past a custom advance was accepted")?.to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");

        settings["features"]["ligatureCarets"] = json!("ﬁ=99");
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], true);
        Ok(())
    }

    #[test]
    fn draft_checks_composed_ligature_carets_against_the_first_source() -> crate::Result<()> {
        let mut doc =
            component_artboards(&[('f', Some(Rect::new(0., 0., 400., 600.))), ('i', Some(Rect::new(0., 0., 40., 400.))), ('F', None), ('ﬁ', None)])?;
        doc.artboards[3].rect.x1 = doc.artboards[3].rect.x0 + 300.;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut settings = json!({
            "family": "Draft",
            "autoSpace": false,
            "features": {"ligatures": "fi=ﬁ", "ligatureCarets": "ﬁ=450", "components": "ﬁ=F+i@450:0,F=f"}
        });
        let saved = session.execute("document.setFontSettings", &settings).expect("The caret fits the 600-unit source advance");
        assert_eq!(saved["changed"], true);

        settings["autoSpace"] = json!(true);
        assert_eq!(session.execute("document.setFontSettings", &settings)?["changed"], true);
        settings["features"]["glyphMetrics"] = json!({"f": {"advance": 500, "leftBearing": 0}});
        assert_eq!(session.execute("document.setFontSettings", &settings)?["changed"], true);

        settings["features"]["ligatureCarets"] = json!("ﬁ=501");
        let error = session.execute("document.setFontSettings", &settings).expect_err("The caret exceeds the 500-unit custom advance").to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\nﬁ"), "{error}");
        Ok(())
    }

    #[test]
    fn draft_rejects_ligature_carets_when_a_nested_first_component_attaches() -> crate::Result<()> {
        let doc = component_artboards(&[
            ('f', Some(Rect::new(0., 0., 400., 600.))),
            ('i', Some(Rect::new(0., 0., 40., 400.))),
            ('\u{300}', None),
            ('\u{301}', None),
        ])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        // The base anchor on U+0300 keeps it out of the mark class, so the caret check reaches the chain.
        let settings = json!({
            "family": "Draft",
            "features": {
                "ligatures": "fi=\u{300}",
                "ligatureCarets": "\u{300}=150",
                "components": "\u{300}=\u{301},\u{301}=f",
                "baseAnchors": "f=top:220:700,\u{300}=top:30:700",
                "markAnchors": "\u{301}=top:30:0",
            }
        });
        let error = session
            .execute("document.setFontSettings", &settings)
            .expect_err("A positive caret exceeds the zero advance inherited from the attached mark")
            .to_string();
        assert!(error.ends_with("Place each ligature caret inside the glyph advance.\n\u{300}"), "{error}");
        Ok(())
    }

    #[test]
    fn unchanged_settings_recheck_the_current_character_map() {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let settings = json!({"family":"Proof","features":{"alternates":"A=B"}});
        doc.unknown.insert(KEY.into(), settings.clone());
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let before = session.journal.len();
        assert!(session.execute("document.setFontSettings", &settings).is_err());
        assert_eq!(session.journal.len(), before);
    }

    #[test]
    fn proof_rejects_a_missing_axis_in_a_variable_font() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 600.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(300.)), ('B', block(400.))]);
        let mut features = Features { weight_masters: "A=B".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        features.width_axis = true;
        assert!(proof(&bytes, "A", &letters, &features).is_err_and(|e| e == "A variation axis is missing."));
        Ok(())
    }

    #[test]
    fn proof_applies_indic_ligatures_and_isolates_direction_runs() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 600.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(100.)), ('א', block(170.)), ('ב', block(230.)), ('क', block(280.)), ('Z', block(400.))]);
        let features = Features { ligatures: "कक=Z".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let draw = |s: &str, pairs: &str| proof(&export(&letters, "Proof", pairs, "ttf")?, s, &letters, &features);
        assert!(draw("Aאב", "")? == draw("Aאב", "Aב -60")?);
        assert!(draw("कक", "")? == draw("Z", "")?);
        Ok(())
    }

    #[test]
    fn proof_kerns_across_script_boundaries() -> Result<(), String> {
        let block = (Rect::new(20., 0., 320., 600.).to_path(0.1), 500);
        let letters = Letters::from([('A', block.clone()), ('Ω', block)]);
        let draw = |pairs: &str| proof(&export(&letters, "Proof", pairs, "ttf")?, "AΩ", &letters, &Features::default());
        assert!(draw("")? != draw("AΩ -60")?);
        Ok(())
    }

    #[test]
    fn proof_shapes_each_script_and_fits_positioned_marks() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 800.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(120.)), ('가', block(280.)), ('क', block(350.)), ('ि', block(190.)), ('\u{301}', block(95.))]);
        let features = Features { ligatures: "AA=A".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let draw = |text| proof(&bytes, text, &letters, &features);
        assert!(draw("A가")? == draw("A가")?);
        let marked = draw("A\u{301}")?;
        assert_eq!(marked.data().len(), 840 * 180 * 4);
        assert!(marked.data()[..840 * 15 * 4].iter().all(|b| *b == 255));
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let table = face.tables().gsub.ok_or("Missing GSUB")?;
        assert!(table.scripts.find(ttf_parser::Tag::from_bytes(b"dev2")).is_some());
        Ok(())
    }

    #[test]
    fn proof_preserves_latin_order_in_a_right_to_left_sample() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 600.).to_path(0.1), 500);
        let letters = Letters::from([('א', block(270.)), ('A', block(120.)), ('B', block(420.))]);
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let draw = |text| proof(&bytes, text, &letters, &Features::default());
        assert!(draw("אAB")? == draw("ABא")?);
        assert!(draw("A\u{301}").is_err_and(|e| e.contains("A\u{301}")));
        Ok(())
    }

    #[test]
    fn weight_drafts_and_composed_proofs() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        for i in 1..4 {
            let mut b = doc.artboards[0].clone();
            b.id += i;
            let x = f64::from(i) * 650.;
            b.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(b);
        }
        let mut draft = crate::Session::new();
        draft.add_document(doc.clone(), None);
        let settings = json!({"family":"Draft","sequence":"ABCD","features":{"weightMasters":"A=B"}});
        draft.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert!(draft.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        for i in 0..4 {
            let x = i as f64 * 650.;
            let path = shapes::rectangle(Rect::new(x + 20., 100., x + 100. + 80. * i as f64, 600.));
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut request = json!({"format":"png","family":"Demo","sequence":"e\u{301}éZ","features":{"ligatures":"ee=Z"}});
        request["sample"] = json!("e\u{301}");
        let composed = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        request["sample"] = json!("é");
        let expected = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        assert!(composed["dataBase64"] == expected["dataBase64"]);
        Ok(())
    }

    #[test]
    fn draft_spacing_does_not_require_finished_glyphs() -> Result<(), String> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        let draft = json!({"family":"Proof", "sequence":"A", "autoSpace":true});
        session.execute("document.setFontSettings", &draft).map_err(|e| e.to_string())?;
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }
    #[test]
    fn suggestions_report_missing_artwork() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        assert!(session.execute("document.suggestKerning", &json!({"sequence":"A","sample":"AA"})).is_err());
    }
    #[test]
    fn font_command_unites_opposite_windings_and_rejects_clips() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        for (i, x) in [20., 120.].into_iter().enumerate() {
            let mut path = shapes::rectangle(Rect::new(x, 100., x + 200., 400.));
            if i == 1 {
                path = PathData::from_bezpath(&path.to_bezpath().reverse_subpaths());
            }
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        let settings = json!({"family":"Example"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let steps = session.journal.len();
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps);
        assert!(session.execute("document.setFontSettings", &json!({"family":"Example","features":[]})).is_err());
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","features":[]})).is_err());
        let color = json!({"family":"Example","features":{"layers":"A=A#ff0000"}});
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps + 1);
        for (extra, red) in [(json!({}), true), (json!({"features":{}}), false)] {
            let mut request = extra;
            request["format"] = json!("png");
            request["sample"] = json!("A");
            let data = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing proof")?).ok_or("Invalid proof data")?;
            let proof = tiny_skia::Pixmap::decode_png(&bytes).map_err(|e| e.to_string())?;
            assert_eq!(proof.data().as_chunks::<4>().0.contains(&[255, 0, 0, 255]), red);
        }
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example"})).map_err(|e| e.to_string())?;
        assert!(result["dataBase64"].as_str().is_some_and(|s| s.starts_with("T1RU")));
        let opts = json!({"family":"Example","autoSpace":true,"margin":45});
        session.execute("document.setFontSettings", &opts).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let suggested = session.execute("document.suggestKerning", &json!({"sample":"AA","gap":60})).map_err(|e| e.to_string())?;
        assert_eq!(suggested["pairs"], "AA -30");
        assert_eq!(session.journal.len(), before);
        for invalid in [json!({"gap":501}), json!({"gap":null}), json!({"gap":-1}), json!({"path":"file.ttf"})] {
            assert!(session.execute("document.suggestKerning", &invalid).is_err());
        }
        for invalid in [json!({"margin":501}), json!({"margin":-1}), json!({"autoSpace":null}), json!({"autoSpace":"true"})] {
            let mut params = invalid;
            params["format"] = json!("otf");
            assert!(session.execute("document.exportFont", &params).is_err());
        }
        for (params, expected) in [(json!({"format":"otf"}), 390), (json!({"format":"ttf","autoSpace":false}), 600)] {
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing bytes")?).ok_or("Invalid font data")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            assert_eq!(face.glyph_index('A').and_then(|id| face.glyph_hor_advance(id)), Some(expected));
        }
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","family":"Example","baseline":1001})).is_err());
        let letters = collect(&doc, "", 800)?;
        assert!(letters[&'A'].0.contains(craft_geom::Point::new(150., 550.)));
        let mut overlap = doc.clone();
        let mut reference = overlap.artboards[0].clone();
        reference.name = "Reference artwork".into();
        overlap.artboards.push(reference);
        assert!(collect(&overlap, "", 800).is_err());
        let mut painted = doc.clone();
        std::sync::Arc::make_mut(&mut painted.layers[0]).appearance = Appearance::default_art().into();
        assert!(collect(&painted, "", 800).is_err());
        std::sync::Arc::make_mut(&mut doc.layers[0]).set_clips(true);
        assert!(collect(&doc, "", 800).is_err());
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn font_export_preserves_the_open_drawing() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 20., 100., 200.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let path = std::env::temp_dir().join(format!("vc-font-source-{}.vectorcraft", std::process::id()));
        std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, Some(path.to_string_lossy().into_owned()));
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example","path":path,"acknowledgeLoss":true}));
        let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        assert!(result.is_err());
        assert_eq!(size, 0);
        Ok(())
    }
}
