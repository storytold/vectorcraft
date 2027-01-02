//! Maps editable font-project layout rules to the shared OpenType feature-file codec.
//!
//! A file replaces only the feature blocks it names. Other font settings stay intact.
//! Glyph names must identify mapped project glyphs. Production names match the names
//! in the exported font; a single ASCII letter may also identify that character.

use crate::opentype::{Features, rules, script_tag};
use craft_font_features::{Feature, Location, Name, Rule, Statement, Tag};
use std::collections::{BTreeMap, BTreeSet};
use write_fonts::types::Tag as FontTag;

/// The settings of a font after a feature file was read into them.
pub struct LayoutFields {
    /// The settings before, with the feature blocks that the file has replaced. A kerning block clears the kerning classes.
    pub features: Features,
    /// The kerning pairs: those of the file, or the ones before when it has no kerning block.
    pub pairs: String,
}

fn production_name(ch: char) -> String {
    if ch as u32 <= 0xffff { format!("uni{:04X}", ch as u32) } else { format!("u{:X}", ch as u32) }
}

fn glyph_names(mapped: &BTreeSet<char>) -> BTreeMap<String, char> {
    let mut names = BTreeMap::new();
    for &ch in mapped {
        names.insert(production_name(ch), ch);
        if ch.is_ascii_alphabetic() {
            names.insert(ch.to_string(), ch);
        }
    }
    names
}

fn mapped_char(names: &BTreeMap<String, char>, name: &Name) -> Result<char, String> {
    names.get(name.as_str()).copied().ok_or_else(|| format!("Glyph {} is not mapped in this font project.", name.as_str()))
}

fn mapped_name(mapped: &BTreeSet<char>, ch: char) -> Result<Name, String> {
    if !mapped.contains(&ch) {
        return Err(format!("Glyph U+{:04X} is not mapped in this font project.", ch as u32));
    }
    Name::new(&production_name(ch)).ok_or_else(|| "Invalid production glyph name.".into())
}

fn field_char(ch: char) -> Result<char, String> {
    if matches!(ch, ',' | '=') || ch.is_whitespace() || ch.is_control() {
        return Err(format!("U+{:04X} cannot be represented in an editable feature rule.", ch as u32));
    }
    Ok(ch)
}

fn check_ligature(input: &[char]) -> Result<(), String> {
    if !(2..=32).contains(&input.len()) {
        return Err("Use 2 to 32 characters per ligature.".into());
    }
    let required = [b"bng2", b"dev2", b"gjr2", b"gur2", b"knd2", b"mlm2", b"ory2", b"tml2", b"tel2", b"khmr"].map(FontTag::new);
    if input.iter().any(|&ch| required.contains(&script_tag(ch))) {
        return Err("Required-script ligatures need script-specific feature syntax, which this feature-file exchange does not support.".into());
    }
    Ok(())
}

fn stylistic_set(tag: &str) -> Option<u8> {
    let suffix = tag.strip_prefix("ss")?;
    let number = suffix.parse().ok()?;
    (suffix.len() == 2 && (1..=20).contains(&number)).then_some(number)
}

fn rule_error(tag: &str) -> String {
    format!("The {tag} rule cannot be represented by the font project's editable layout rules.")
}

fn read_rule(tag: &str, rule: &Rule, names: &BTreeMap<String, char>) -> Result<(String, String), String> {
    let ch = |name: &Name| mapped_char(names, name).and_then(field_char);
    match (tag, rule) {
        ("liga", Rule::Substitute { input, output }) => {
            let input = input.iter().map(ch).collect::<Result<Vec<_>, _>>()?;
            check_ligature(&input)?;
            Ok((input.into_iter().collect(), ch(output)?.to_string()))
        }
        ("salt", Rule::Alternates { input, outputs }) => {
            let base = ch(input)?;
            let outputs = outputs.iter().map(ch).collect::<Result<Vec<_>, _>>()?;
            let unique: BTreeSet<_> = outputs.iter().copied().collect();
            if !(1..=32).contains(&outputs.len()) || unique.len() != outputs.len() || unique.contains(&base) {
                return Err("Use up to 32 distinct mapped alternatives per character.".into());
            }
            Ok((base.to_string(), outputs.into_iter().collect()))
        }
        ("calt", Rule::Reverse { before, input, after, output }) => {
            let (before, input, after, output) = (ch(before)?, ch(input)?, ch(after)?, ch(output)?);
            if input == output {
                return Err(rule_error(tag));
            }
            Ok(([before, input, after].into_iter().collect(), output.to_string()))
        }
        (tag, Rule::Substitute { input, output }) if matches!(tag, "smcp" | "vert") || stylistic_set(tag).is_some() => {
            let [input] = input.as_slice() else { return Err(rule_error(tag)) };
            let (input, output) = (ch(input)?, ch(output)?);
            if input == output {
                return Err(rule_error(tag));
            }
            Ok((input.to_string(), output.to_string()))
        }
        ("kern", Rule::Pair { left, right, adjustment }) => {
            let (left, right) = (mapped_char(names, left)?, mapped_char(names, right)?);
            if left.is_whitespace() || right.is_whitespace() {
                return Err(rule_error(tag));
            }
            Ok(([left, right].into_iter().collect(), adjustment.to_string()))
        }
        _ => Err(rule_error(tag)),
    }
}

/// Imports supported feature blocks into a copy of the current settings. The caller
/// validates the returned draft against the actual outlines before committing it.
/// Importing `vert` rules turns on vertical writing.
pub fn import(source: &str, current: &Features, pairs: &str, mapped: &BTreeSet<char>) -> Result<LayoutFields, String> {
    let blocks = craft_font_features::read(source).map_err(|error| error_at(error.message, error.location))?;
    apply_blocks(&blocks, current, pairs, mapped)
}

/// `error` with its place in the feature file on the second line, as `line:column`.
fn error_at(error: &str, place: Option<Location>) -> String {
    place.map_or_else(|| error.to_owned(), |at| format!("{error}\n{}:{}", at.line, at.column))
}

fn apply_blocks(blocks: &[Feature], current: &Features, pairs: &str, mapped: &BTreeSet<char>) -> Result<LayoutFields, String> {
    let names = glyph_names(mapped);
    let mut result = LayoutFields { features: current.clone(), pairs: pairs.to_owned() };
    let mut tags = BTreeSet::new();
    for feature in blocks {
        let tag = feature.tag.to_string();
        if !matches!(tag.as_str(), "liga" | "salt" | "smcp" | "calt" | "kern" | "vert") && stylistic_set(&tag).is_none() {
            return Err(format!("Feature {tag} is not supported by the editable feature-file exchange."));
        }
        if !tags.insert(tag.clone()) {
            return Err(format!("Use one {tag} feature block. Separate blocks cannot be retained in the font project's settings."));
        }
        let mut inputs = BTreeSet::new();
        let mut rows = Vec::new();
        for statement in &feature.statements {
            let (input, output) = read_rule(&tag, &statement.rule, &names).map_err(|error| error_at(&error, statement.location))?;
            if !inputs.insert(input.clone()) {
                return Err(format!("Duplicate {tag} rule for {input}."));
            }
            rows.push(if tag == "kern" { format!("{input} {output}") } else { format!("{input}={output}") });
        }
        let text = rows.join(if tag == "kern" { ", " } else { "," });
        if tag == "kern" {
            crate::design::parse_pairs(&text)?;
            result.pairs = text;
            // The block is all the kerning of the file, so class adjustments do not add to it.
            result.features.kerning_classes = Default::default();
            continue;
        }
        rules(&text)?;
        match tag.as_str() {
            "liga" => result.features.ligatures = text,
            "salt" => result.features.alternates = text,
            "smcp" => result.features.small_caps = text,
            "calt" => result.features.contextual = text,
            "vert" => {
                result.features.vertical_writing.enabled |= !text.is_empty();
                result.features.vertical_writing.substitutes = text;
            }
            _ => {
                let number = stylistic_set(&tag).ok_or_else(|| rule_error(&tag))?;
                if text.is_empty() {
                    result.features.stylistic_sets.remove(&number);
                } else {
                    result.features.stylistic_sets.insert(number, text);
                }
            }
        }
    }
    Ok(result)
}

fn block(tag: &str, statements: Vec<Statement>) -> Result<Feature, String> {
    Ok(Feature { tag: Tag::new(tag).ok_or_else(|| rule_error(tag))?, statements })
}

fn export_field(tag: &str, text: &str, mapped: &BTreeSet<char>) -> Result<Option<Feature>, String> {
    let names = |s: &str| s.chars().map(|ch| mapped_name(mapped, ch)).collect::<Result<Vec<_>, _>>();
    let mut statements = Vec::new();
    for (input, output) in rules(text)? {
        let input_names = names(input)?;
        let output_names = names(output)?;
        let rule = match (tag, input_names.as_slice(), output_names.as_slice()) {
            ("liga", _, [output]) => {
                check_ligature(&input.chars().collect::<Vec<_>>())?;
                Rule::Substitute { input: input_names, output: output.clone() }
            }
            ("salt", [input], _) => Rule::Alternates { input: input.clone(), outputs: output_names },
            ("calt", [before, input, after], [output]) => {
                Rule::Reverse { before: before.clone(), input: input.clone(), after: after.clone(), output: output.clone() }
            }
            (tag, [_], [output]) if matches!(tag, "smcp" | "vert") || stylistic_set(tag).is_some() => {
                Rule::Substitute { input: input_names, output: output.clone() }
            }
            _ => return Err(rule_error(tag)),
        };
        statements.push(Statement { rule, location: None });
    }
    if statements.is_empty() { Ok(None) } else { block(tag, statements).map(Some) }
}

/// Exports the supported authored layout rules, rejecting settings the codec cannot
/// express so a successful export never silently drops a layout rule.
/// Export writes `vert` rules only while vertical writing is on.
pub fn export(features: &Features, pairs: &str, mapped: &BTreeSet<char>) -> Result<String, String> {
    use crate::kerning::{Direction, direction, runs_right_to_left};

    if !features.fractions.trim().is_empty()
        || !features.base_anchors.trim().is_empty()
        || !features.mark_anchors.trim().is_empty()
        || !features.ligature_carets.trim().is_empty()
    {
        return Err("Feature-file export does not yet support fraction contexts, mark anchors or ligature carets.".into());
    }
    if !features.kerning_classes.is_empty() {
        return Err("Feature-file export does not yet support kerning classes.".into());
    }
    let mut blocks = Vec::new();
    for (tag, text) in [("liga", &features.ligatures), ("salt", &features.alternates), ("smcp", &features.small_caps), ("calt", &features.contextual)]
    {
        blocks.extend(export_field(tag, text, mapped)?);
    }
    for (&number, text) in &features.stylistic_sets {
        let tag = format!("ss{number:02}");
        if stylistic_set(&tag).is_none() {
            return Err(rule_error(&tag));
        }
        blocks.extend(export_field(&tag, text, mapped)?);
    }
    if features.vertical_writing.enabled {
        blocks.extend(export_field("vert", &features.vertical_writing.substitutes, mapped)?);
    }
    let pairs = crate::design::parse_pairs(pairs)?;
    if !pairs.is_empty() {
        let rtl_text = mapped.iter().any(|&ch| direction(ch) == Some(Direction::RightToLeft));
        let mut statements = Vec::new();
        for (left, right, adjustment) in pairs {
            if runs_right_to_left(direction(left), direction(right), rtl_text) {
                return Err("Feature-file export does not yet support kerning pairs in text from right to left.".into());
            }
            let rule = Rule::Pair { left: mapped_name(mapped, left)?, right: mapped_name(mapped, right)?, adjustment };
            statements.push(Statement { rule, location: None });
        }
        blocks.push(block("kern", statements)?);
    }
    apply_blocks(&blocks, &Features::default(), "", mapped)?;
    craft_font_features::write(&blocks).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
