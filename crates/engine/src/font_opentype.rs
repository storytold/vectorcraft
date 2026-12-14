use crate::font_design::Letters;
use std::collections::BTreeMap;
use unicode_script::{Script as WritingSystem, UnicodeScript};
use write_fonts::{
    FontBuilder,
    tables::{glyf::SimpleGlyph, name::Name},
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Features {
    pub ligatures: String,
    pub alternates: String,
    pub layers: String,
    pub weight_masters: String,
    pub preview_weight: u16,
    pub preview_alternate: u8,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub glyph_metrics: BTreeMap<char, GlyphMetrics>,
    /// Imported fonts retain their source convention. New metrics use TrueType point bounds by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub true_type_bearings: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palettes: Vec<BTreeMap<String, [u8; 3]>>,
    #[serde(skip_serializing_if = "is_zero")]
    pub preview_palette: usize,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub small_caps: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub stylistic_sets: BTreeMap<u8, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fractions: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub contextual: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub preview_features: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GlyphMetrics {
    pub advance: u16,
    pub left_bearing: i16,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl Default for Features {
    fn default() -> Self {
        Self {
            ligatures: String::new(),
            alternates: String::new(),
            layers: String::new(),
            weight_masters: String::new(),
            preview_weight: 400,
            preview_alternate: 0,
            glyph_metrics: BTreeMap::new(),
            true_type_bearings: None,
            palettes: Vec::new(),
            preview_palette: 0,
            small_caps: String::new(),
            stylistic_sets: BTreeMap::new(),
            fractions: String::new(),
            contextual: String::new(),
            preview_features: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Plan {
    pub ligatures: BTreeMap<Vec<char>, char>,
    pub alternates: BTreeMap<char, Vec<char>>,
    pub layers: BTreeMap<char, Vec<(char, [u8; 3])>>,
    pub masters: BTreeMap<char, char>,
    bearing_placements: BTreeMap<char, BearingPlacement>,
    pub palettes: Vec<BTreeMap<[u8; 3], [u8; 3]>>,
    replacements: BTreeMap<Tag, BTreeMap<char, char>>,
    fractions: BTreeMap<Vec<char>, char>,
    contextual: BTreeMap<(char, char, char), char>,
}

struct BearingPlacement {
    offset: i32,
    point_bearing: Option<i16>,
}

use write_fonts::{
    tables::{
        colr::{BaseGlyph, Colr, Layer},
        cpal::{ColorRecord, Cpal},
        fvar::{AxisInstanceArrays, Fvar, VariationAxisRecord},
        gsub::{
            AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubstFormat1, ReverseChainSingleSubstFormat1,
            SingleSubstFormat2, SubstitutionChainContext, SubstitutionLookup,
        },
        gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent},
        layout::{
            ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageTable, Feature, FeatureList, FeatureRecord, LangSys, Lookup, LookupFlag,
            LookupList, Script, ScriptList, ScriptRecord, SequenceLookupRecord,
        },
        name::NameRecord,
        stat::{AxisRecord, Stat},
    },
    types::{F2Dot14, Fixed, GlyphId, GlyphId16, NameId, Tag},
};

impl Plan {
    pub(crate) fn bearing_offset(&self, character: char) -> i32 {
        self.bearing_placements.get(&character).map_or(0, |placement| placement.offset)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ligatures.is_empty()
            && self.alternates.is_empty()
            && self.layers.is_empty()
            && self.masters.is_empty()
            && self.replacements.is_empty()
            && self.fractions.is_empty()
            && self.contextual.is_empty()
    }

    pub(crate) fn palette_color(&self, palette: usize, color: [u8; 3]) -> [u8; 3] {
        palette.checked_sub(1).and_then(|i| self.palettes.get(i)).and_then(|colors| colors.get(&color)).copied().unwrap_or(color)
    }
}

fn parse_color(code: &str) -> Option<[u8; 3]> {
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(code, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn rules(text: &str) -> Result<Vec<(&str, &str)>, String> {
    if text.len() > 4096 {
        return Err("Use at most 4,096 bytes per feature field.".into());
    }
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|s| {
            s.trim()
                .split_once('=')
                .filter(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('='))
                .ok_or_else(|| "Enter each rule as input=output and separate rules with commas.".into())
        })
        .collect()
}

fn check_normalization(letters: &Letters, sequence: &str) -> Result<(), String> {
    use unicode_normalization::UnicodeNormalization;
    for (start, _) in sequence.char_indices() {
        let tail = &sequence[start..];
        for end in tail.char_indices().skip(2).map(|(i, _)| i).chain([tail.len()]) {
            let part = &tail[..end];
            let composed: String = part.nfc().collect();
            if composed != part && composed.chars().all(|ch| letters.contains_key(&ch)) {
                return Err(format!("Use the normalized characters in the substitution or change the mapped glyphs.\n{composed}"));
            }
        }
    }
    Ok(())
}

impl Features {
    pub fn move_color_layer(&mut self, character: char, from: usize, to: usize) -> Result<bool, String> {
        let mut rows: Vec<_> = rules(&self.layers)?.into_iter().map(|(base, layers)| (base, layers.split('+').collect::<Vec<_>>())).collect();
        let key = character.to_string();
        if rows.iter().filter(|(base, _)| *base == key).take(2).count() > 1 {
            return Err("Remove duplicate color layer rules before reordering.".into());
        }
        let layers = rows.iter_mut().find(|(base, _)| *base == key).ok_or("Choose a glyph with color layers.")?;
        if from >= layers.1.len() || to >= layers.1.len() {
            return Err("Choose a valid layer position.".into());
        }
        if layers.1[from.min(to)..=from.max(to)].iter().all(|layer| layer.trim() == layers.1[from].trim()) {
            return Ok(false);
        }
        let layer = layers.1.remove(from);
        layers.1.insert(to, layer);
        self.layers = rows.into_iter().map(|(base, layers)| format!("{base}={}", layers.join("+"))).collect::<Vec<_>>().join(",");
        Ok(true)
    }

    pub fn color_layer_rows(&self) -> impl Iterator<Item = (char, Vec<&str>)> {
        rules(&self.layers).unwrap_or_default().into_iter().filter_map(|(base, layers)| {
            let mut chars = base.chars();
            let ch = chars.next()?;
            chars.next().is_none().then(|| (ch, layers.split('+').collect()))
        })
    }

    pub fn layer_colors(&self) -> Vec<(String, [u8; 3])> {
        let colors: std::collections::BTreeSet<_> = rules(&self.layers)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(_, layers)| layers.split('+'))
            .filter_map(|layer| parse_color(layer.split_once('#')?.1))
            .collect();
        colors.into_iter().map(|[r, g, b]| (format!("{r:02X}{g:02X}{b:02X}"), [r, g, b])).collect()
    }

    pub fn preview_tags() -> impl Iterator<Item = String> {
        ["smcp", "frac", "calt"].into_iter().map(str::to_string).chain((1..=20).map(|i| format!("ss{i:02}")))
    }

    pub fn apply(&self, letters: &mut Letters) -> Result<(), String> {
        if !(400..=900).contains(&self.preview_weight) || self.preview_alternate > 32 {
            return Err("Use a preview weight from 400 to 900 and an alternate index from 0 to 32.".into());
        }
        let glyph = |s: &str| -> Result<char, String> {
            one_char(s).filter(|c| letters.contains_key(c)).ok_or_else(|| format!("Use one mapped character.\n{s}"))
        };
        let mut plan = Plan::default();
        for (seq, dst) in rules(&self.ligatures)? {
            let chars: Vec<_> = seq.chars().collect();
            if !(2..=32).contains(&chars.len()) {
                return Err("Use 2 to 32 characters per ligature.".into());
            }
            check_normalization(letters, seq)?;
            let bidi = unicode_bidi::BidiInfo::new(seq, None);
            if script_runs(seq, 0..seq.len(), false).len() > 1 || bidi.levels.windows(2).any(|p| p[0] != p[1]) {
                return Err(format!("Keep each ligature in one script and text direction.\n{seq}"));
            }
            if chars.iter().any(|ch| !letters.contains_key(ch)) || plan.ligatures.insert(chars, glyph(dst)?).is_some() {
                return Err(format!("Use a unique sequence of 2 to 32 mapped characters for each ligature.\n{seq}"));
            }
        }
        for (src, values) in rules(&self.alternates)? {
            let base = glyph(src)?;
            let mut set = Vec::new();
            for alt in values.chars() {
                if !letters.contains_key(&alt) || alt == base || set.contains(&alt) || set.len() >= 32 {
                    return Err("Use up to 32 distinct mapped alternatives per character.".into());
                }
                set.push(alt);
            }
            if plan.alternates.insert(base, set).is_some() {
                return Err("Enter one alternate list per character.".into());
            }
        }
        for (src, values) in rules(&self.layers)? {
            let base = glyph(src)?;
            let mut layers = Vec::new();
            for part in values.split('+') {
                let invalid = "Enter color layers as A=B#FF0000+C#0044FF.";
                let (layer, hex) = part.split_once('#').ok_or(invalid)?;
                layers.push((glyph(layer)?, parse_color(hex).ok_or(invalid)?));
            }
            if plan.layers.insert(base, layers).is_some() {
                return Err("Enter one color layer list per character.".into());
            }
        }
        for (src, dst) in rules(&self.weight_masters)? {
            let (base, master) = (glyph(src)?, glyph(dst)?);
            if base == master || plan.masters.insert(base, master).is_some() {
                return Err("Map each regular glyph to one different heavy glyph.".into());
            }
        }
        if self.palettes.len() > 15 || self.preview_palette > self.palettes.len() || (!self.palettes.is_empty() && plan.layers.is_empty()) {
            return Err("Use at most 15 extra palettes with color layers and select an existing palette.".into());
        }
        let colors: std::collections::BTreeSet<_> = plan.layers.values().flatten().map(|(_, rgb)| *rgb).collect();
        for palette in &self.palettes {
            let mut replacements = BTreeMap::new();
            for (key, &rgb) in palette {
                let source = parse_color(key).filter(|c| colors.contains(c)).ok_or("Use a color from the glyph layers in the palette.")?;
                if replacements.insert(source, rgb).is_some() {
                    return Err("Enter each source color once per palette.".into());
                }
            }
            plan.palettes.push(replacements);
        }
        let tags: std::collections::BTreeSet<_> = Self::preview_tags().collect();
        let previews: std::collections::BTreeSet<_> = self.preview_features.iter().collect();
        if previews.len() != self.preview_features.len() || previews.into_iter().any(|tag| !tags.contains(tag)) {
            return Err("Choose distinct OpenType preview tags.".into());
        }
        let mut add_replacements = |tag, text: &str| -> Result<(), String> {
            let mut substitutions = BTreeMap::new();
            for (input, output) in rules(text)? {
                let (a, b) = (glyph(input)?, glyph(output)?);
                if a == b || substitutions.insert(a, b).is_some() {
                    return Err("Map each source to one different replacement glyph.".into());
                }
            }
            if !substitutions.is_empty() {
                plan.replacements.insert(tag, substitutions);
            }
            Ok(())
        };
        add_replacements(Tag::new(b"smcp"), &self.small_caps)?;
        for (&number, rules) in &self.stylistic_sets {
            if !(1..=20).contains(&number) {
                return Err("Use stylistic set numbers from 1 to 20.".into());
            }
            let tag = Tag::new(&[b's', b's', b'0' + number / 10, b'0' + number % 10]);
            add_replacements(tag, rules)?;
        }
        for (input, output) in rules(&self.fractions)? {
            let fraction =
                input.split_once('/').filter(|(a, b)| !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|n| n.is_ascii_digit()));
            let chars: Vec<_> = input.chars().collect();
            if fraction.is_none() || chars.len() > 32 || chars.iter().any(|c| !letters.contains_key(c)) {
                return Err("Use mapped digits and a slash for fractions, as in 1/2=½.".into());
            }
            if plan.fractions.insert(chars, glyph(output)?).is_some() {
                return Err("Enter each fraction once.".into());
            }
        }
        for (input, output) in rules(&self.contextual)? {
            let mut chars = input.chars();
            let (Some(before), Some(base), Some(after), None) = (chars.next(), chars.next(), chars.next(), chars.next()) else {
                return Err("Enter three characters for each contextual alternate, as in ABA=C.".into());
            };
            let replacement = glyph(output)?;
            check_normalization(letters, input)?;
            if input.chars().any(|ch| {
                !matches!(
                    ch.script(),
                    WritingSystem::Latin | WritingSystem::Greek | WritingSystem::Cyrillic | WritingSystem::Hangul | WritingSystem::Common
                ) || matches!(u32::from(ch), 0x1100..=0x11ff | 0xa960..=0xa97f | 0xd7b0..=0xd7ff)
            }) {
                return Err("Use unmixed Latin, Greek, Cyrillic or composed Hangul characters in contextual rules.".into());
            }
            let bidi = unicode_bidi::BidiInfo::new(input, None);
            if [before, base, after].iter().any(|c| !letters.contains_key(c))
                || replacement == base
                || script_runs(input, 0..input.len(), false).len() > 1
                || bidi.levels.windows(2).any(|levels| levels[0] != levels[1])
                || plan.contextual.insert((before, base, after), replacement).is_some()
            {
                return Err("Use distinct contextual rules and mapped glyphs in one script.".into());
            }
        }
        self.validate_metrics(letters, None)?;
        for (&ch, metric) in &self.glyph_metrics {
            // Saving settings checks the artboard mapping before any outlines are collected.
            if letters[&ch].0.is_empty() {
                continue;
            }
            let reference = self.bearing_reference(letters, ch, &plan.masters)?;
            plan.bearing_placements.insert(
                ch,
                BearingPlacement {
                    offset: i32::from(metric.left_bearing) - i32::from(reference),
                    point_bearing: (self.true_type_bearings != Some(false)).then_some(metric.left_bearing),
                },
            );
        }
        self.apply_advances(letters);
        letters.plan = plan;
        Ok(())
    }

    fn validate_metrics(&self, letters: &Letters, inherited_sample: Option<&str>) -> Result<(), String> {
        for (&character, metric) in &self.glyph_metrics {
            if !letters.contains_key(&character) && inherited_sample.is_some_and(|sample| !sample.contains(character)) {
                continue;
            }
            if !letters.contains_key(&character) || metric.advance > 16000 || !(-16000..=16000).contains(&metric.left_bearing) {
                return Err(format!("Use a mapped glyph and metrics within 16,000 font units.\n{character}"));
            }
        }
        Ok(())
    }

    fn apply_advances(&self, letters: &mut Letters) {
        for (&character, metric) in &self.glyph_metrics {
            if let Some((_, advance)) = letters.glyphs.get_mut(&character) {
                *advance = metric.advance;
            }
        }
    }

    pub(crate) fn metric_masters(&self) -> Result<BTreeMap<char, char>, String> {
        let mut masters = BTreeMap::new();
        for (base, heavy) in rules(&self.weight_masters)? {
            if let (Some(base), Some(heavy)) = (one_char(base), one_char(heavy)) {
                masters.insert(base, heavy);
            }
        }
        Ok(masters)
    }

    pub fn default_bearing(&self, letters: &Letters, ch: char) -> Result<i16, String> {
        self.bearing_reference(letters, ch, &self.metric_masters()?)
    }

    fn bearing_reference(&self, letters: &Letters, ch: char, masters: &BTreeMap<char, char>) -> Result<i16, String> {
        if self.true_type_bearings == Some(false) {
            let (path, _) = letters.get(&ch).ok_or("Enter one mapped character.")?;
            return Ok(crate::font_formats::cubic_bounds(path)?.x_min);
        }
        Ok(Self::true_type_metric_outline(letters, ch, masters)?.bbox.x_min)
    }

    fn true_type_metric_outline(letters: &Letters, ch: char, masters: &BTreeMap<char, char>) -> Result<SimpleGlyph, String> {
        let (path, _) = letters.get(&ch).ok_or("Enter one mapped character.")?;
        if let Some((heavy, _)) = masters.get(&ch).and_then(|master| letters.get(master)) {
            return Ok(crate::font_design::masters(path, heavy)?.0);
        }
        crate::font_design::outline(path)
    }

    pub(crate) fn metric_contour_glyphs(&self) -> Result<std::collections::BTreeSet<char>, String> {
        let mut preserved: std::collections::BTreeSet<_> = self.glyph_metrics.keys().copied().collect();
        for (base, master) in self.metric_masters()? {
            if self.glyph_metrics.contains_key(&base) || self.glyph_metrics.contains_key(&master) {
                preserved.extend([base, master]);
            }
        }
        Ok(preserved)
    }

    pub(crate) fn apply_kerning_metrics(&self, letters: &mut Letters, sample: &str, inherit_metrics: bool) -> Result<(), String> {
        self.validate_metrics(letters, inherit_metrics.then_some(sample))?;
        self.apply_advances(letters);
        if self.glyph_metrics.is_empty() {
            return Ok(());
        }
        let masters = self.metric_masters()?;
        let sampled: std::collections::BTreeSet<_> = sample.chars().collect();
        let mut positioned = Vec::new();
        for &ch in &sampled {
            let Some(metric) = self.glyph_metrics.get(&ch) else { continue };
            let path = if self.true_type_bearings == Some(false) {
                let (source, _) = letters.get(&ch).ok_or("Enter one mapped character.")?;
                let bearing = crate::font_formats::cubic_bounds(source)?.x_min;
                let offset = f64::from(metric.left_bearing) - f64::from(bearing);
                craft_geom::Affine::translate((offset, 0.)) * source
            } else {
                let glyph = Self::true_type_metric_outline(letters, ch, &masters)?;
                let offset = crate::font_design::bearing_translation(&glyph, metric.left_bearing);
                let glyph = crate::font_design::translate_glyph(glyph, offset)?;
                crate::font_design::glyph_path(&glyph).ok_or("Remove stray points and collapsed contours.")?
            };
            positioned.push((ch, path));
        }
        // Every placement measures the original paths, including any sampled master.
        for (ch, path) in positioned {
            letters.glyphs.get_mut(&ch).ok_or("Enter one mapped character.")?.0 = path;
        }
        // The bearing comparison needs compatible masters. Resolve their fills only after positioning them.
        for ch in self.metric_contour_glyphs()?.intersection(&sampled) {
            let Some((path, _)) = letters.glyphs.get_mut(ch) else { continue };
            let outline = craft_geom::PathData::from_bezpath(path);
            *path = craft_pathops::try_boolean_n(&[(&outline, craft_geom::FillRule::NonZero)], |inside| !inside.is_empty())
                .map_err(|error| format!("The glyph paths could not be combined.\n{ch} {error:?}"))?
                .to_bezpath();
        }
        Ok(())
    }
}

fn one_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}

fn weight_deltas(letters: &Letters, base: char, master: char) -> Result<Vec<GlyphDelta>, String> {
    use craft_geom::Shape;
    let invalid = || format!("Use matching contour counts, point order and curve types for weight masters.\n{base}={master}");
    let (a, aw) = letters.get(&base).ok_or_else(invalid)?;
    let (b, bw) = letters.get(&master).ok_or_else(invalid)?;
    if a.subpaths().zip(b.subpaths()).any(|(p, q)| p.area() * q.area() <= 0.) {
        return Err(format!("Match the winding of corresponding weight contours.\n{base}={master}"));
    }
    let (a, b) = crate::font_design::masters(a, b)?;
    let a = crate::font_design::translate_glyph(a, letters.plan.bearing_offset(base))?;
    // Pairing can change the quadratic approximation and thus the heavy outline's point bounds.
    let heavy_offset = letters.plan.bearing_placements.get(&master).map_or(0, |placement| match placement.point_bearing {
        Some(bearing) => crate::font_design::bearing_translation(&b, bearing),
        None => placement.offset,
    });
    let b = crate::font_design::translate_glyph(b, heavy_offset)?;
    if a.contours.len() != b.contours.len() {
        return Err(invalid());
    }
    let mut deltas = Vec::new();
    for (first, second) in a.contours.iter().zip(&b.contours) {
        if first.len() != second.len() {
            return Err(invalid());
        }
        for (p, q) in first.iter().zip(second.iter()) {
            if p.on_curve != q.on_curve {
                return Err(invalid());
            }
            deltas.push(GlyphDelta::required(q.x - p.x, q.y - p.y));
        }
    }
    if deltas.len() > 12000 {
        return Err("Simplify the variable glyph to at most 12,000 points.".into());
    }
    deltas.extend([
        GlyphDelta::required(0, 0),
        GlyphDelta::required(*bw as i16 - *aw as i16, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(0, 0),
    ]);
    Ok(deltas)
}

pub(crate) fn script_runs(text: &str, range: std::ops::Range<usize>, rtl: bool) -> Vec<std::ops::Range<usize>> {
    let mut start = range.start;
    let mut current = None;
    let mut runs = Vec::new();
    for (offset, ch) in text[range.clone()].char_indices() {
        let script = ch.script();
        if matches!(script, WritingSystem::Common | WritingSystem::Inherited | WritingSystem::Unknown) {
            continue;
        }
        if current.is_some_and(|s| s != script) {
            let end = range.start + offset;
            runs.push(start..end);
            start = end;
        }
        current = Some(script);
    }
    runs.push(start..range.end);
    if rtl {
        runs.reverse();
    }
    runs
}

fn script_tag(ch: char) -> Tag {
    let script = ch.script();
    let bytes = match script.short_name() {
        "Beng" => *b"bng2",
        "Deva" => *b"dev2",
        "Gujr" => *b"gjr2",
        "Guru" => *b"gur2",
        "Knda" => *b"knd2",
        "Mlym" => *b"mlm2",
        "Mymr" => *b"mym2",
        "Orya" => *b"ory2",
        "Taml" => *b"tml2",
        "Telu" => *b"tel2",
        "Hira" | "Hrkt" => *b"kana",
        "Laoo" => *b"lao ",
        "Nkoo" => *b"nko ",
        "Vaii" => *b"vai ",
        "Yiii" => *b"yi  ",
        "Zyyy" | "Zinh" | "Zzzz" => *b"DFLT",
        iso => iso.to_ascii_lowercase().as_bytes().try_into().unwrap_or(*b"DFLT"),
    };
    Tag::new(&bytes)
}

pub(crate) fn add_tables(font: &mut FontBuilder<'_>, name: &mut Name, letters: &Letters, ids: &BTreeMap<char, u16>, cff: bool) -> Result<(), String> {
    let plan = &letters.plan;
    if plan.is_empty() {
        return Ok(());
    }
    let id = |ch: &char| GlyphId16::new(ids[ch]);
    let mut features = Vec::new();
    let mut lookups = Vec::new();
    let required = [b"bng2", b"dev2", b"gjr2", b"gur2", b"knd2", b"mlm2", b"ory2", b"tml2", b"tel2", b"khmr"].map(Tag::new);
    let has_required = plan.ligatures.keys().flatten().any(|&ch| required.contains(&script_tag(ch)));
    let ligature_table = |rules: &BTreeMap<Vec<char>, char>| {
        let mut sets = BTreeMap::<GlyphId16, Vec<Ligature>>::new();
        for (input, output) in rules {
            let Some((first, rest)) = input.split_first() else { continue };
            sets.entry(id(first)).or_default().push(Ligature::new(id(output), rest.iter().map(id).collect()));
        }
        let coverage = sets.keys().copied().collect();
        let sets = sets
            .into_values()
            .map(|mut v| {
                v.sort_by_key(|lig| std::cmp::Reverse(lig.component_glyph_ids.len()));
                LigatureSet::new(v)
            })
            .collect();
        LigatureSubstFormat1::new(coverage, sets)
    };
    if !plan.ligatures.is_empty() {
        let sub = ligature_table(&plan.ligatures);
        let index = lookups.len() as u16;
        features.push(FeatureRecord::new(Tag::new(b"liga"), Feature::new(None, vec![index])));
        if has_required {
            features.push(FeatureRecord::new(Tag::new(b"rlig"), Feature::new(None, vec![index])));
        }
        lookups.push(SubstitutionLookup::Ligature(Lookup::new(LookupFlag::empty(), vec![sub])));
    }
    if !plan.alternates.is_empty() {
        let coverage = plan.alternates.keys().map(id).collect();
        let sets = plan.alternates.values().map(|v| AlternateSet::new(v.iter().map(id).collect())).collect();
        let sub = AlternateSubstFormat1::new(coverage, sets);
        features.push(FeatureRecord::new(Tag::new(b"salt"), Feature::new(None, vec![lookups.len() as u16])));
        lookups.push(SubstitutionLookup::Alternate(Lookup::new(LookupFlag::empty(), vec![sub])));
    }
    if !plan.fractions.is_empty() {
        let ligature_lookup = lookups.len() as u16;
        let digits: CoverageTable = ids.keys().filter(|ch| ch.is_ascii_digit()).map(id).collect();
        let mut rules = Vec::new();
        let mut inputs: Vec<_> = plan.fractions.keys().collect();
        inputs.sort_by_key(|input| std::cmp::Reverse(input.len()));
        for input in inputs {
            let coverages: Vec<_> = input.iter().map(|ch| CoverageTable::format_1(vec![id(ch)])).collect();
            let first = vec![coverages[0].clone()];
            let rest = coverages[1..].to_vec();
            rules.push(ChainedSequenceContextFormat3::new(vec![digits.clone()], first.clone(), rest.clone(), Vec::new()));
            let mut followed_by_digit = rest;
            followed_by_digit.push(digits.clone());
            rules.push(ChainedSequenceContextFormat3::new(Vec::new(), first, followed_by_digit, Vec::new()));
            rules.push(ChainedSequenceContextFormat3::new(Vec::new(), coverages, Vec::new(), vec![SequenceLookupRecord::new(0, ligature_lookup)]));
        }
        lookups.push(SubstitutionLookup::Ligature(Lookup::new(LookupFlag::empty(), vec![ligature_table(&plan.fractions)])));
        features.push(FeatureRecord::new(Tag::new(b"frac"), Feature::new(None, vec![lookups.len() as u16])));
        let subtables = rules.into_iter().map(|rule| SubstitutionChainContext::from(ChainedSequenceContext::from(rule))).collect();
        lookups.push(SubstitutionLookup::ChainContextual(Lookup::new(LookupFlag::empty(), subtables)));
    }
    if !plan.contextual.is_empty() {
        let cover = |ch: &char| CoverageTable::format_1(vec![id(ch)]);
        let rules = plan
            .contextual
            .iter()
            .map(|((before, source, after), target)| {
                ReverseChainSingleSubstFormat1::new(cover(source), vec![cover(before)], vec![cover(after)], vec![id(target)])
            })
            .collect();
        features.push(FeatureRecord::new(Tag::new(b"calt"), Feature::new(None, vec![lookups.len() as u16])));
        lookups.push(SubstitutionLookup::Reverse(Lookup::new(LookupFlag::empty(), rules)));
    }
    for (&tag, rules) in &plan.replacements {
        let sub = SingleSubstFormat2::new(rules.keys().map(id).collect(), rules.values().map(id).collect());
        features.push(FeatureRecord::new(tag, Feature::new(None, vec![lookups.len() as u16])));
        lookups.push(SubstitutionLookup::Single(Lookup::new(LookupFlag::empty(), vec![sub.into()])));
    }
    if !features.is_empty() {
        features.sort_unstable_by_key(|feature| feature.feature_tag);
        let mut tags: std::collections::BTreeSet<_> = letters.keys().copied().map(script_tag).collect();
        tags.insert(Tag::new(b"DFLT"));
        let records = tags.into_iter().map(|tag| {
            let skip = if required.contains(&tag) { Tag::new(b"liga") } else { Tag::new(b"rlig") };
            let indices =
                features.iter().enumerate().filter(|(_, feature)| !has_required || feature.feature_tag != skip).map(|(i, _)| i as u16).collect();
            ScriptRecord::new(tag, Script::new(Some(LangSys::new(indices)), vec![]))
        });
        let scripts = ScriptList::new(records.collect());
        font.add_table(&Gsub::new(scripts, FeatureList::new(features), LookupList::new(lookups))).map_err(|e| e.to_string())?;
    }
    if !plan.layers.is_empty() {
        let mut bases = Vec::new();
        let mut colors = Vec::new();
        let mut records = Vec::new();
        for (base, layers) in &plan.layers {
            bases.push(BaseGlyph::new(id(base), records.len() as u16, layers.len() as u16));
            for (ch, rgb) in layers {
                records.push(Layer::new(id(ch), colors.len() as u16));
                colors.push(*rgb);
            }
        }
        let entries = colors.len() as u16;
        let count = plan.palettes.len() as u16 + 1;
        let mut color_records = Vec::new();
        for index in 0..count {
            for &rgb in &colors {
                let [r, g, b] = plan.palette_color(usize::from(index), rgb);
                color_records.push(ColorRecord::new(b, g, r, 255));
            }
        }
        let total = u16::try_from(color_records.len()).map_err(|_| "Use fewer colors or palettes.")?;
        let starts = (0..count).map(|index| index * entries).collect();
        font.add_table(&Cpal::new(entries, count, total, Some(color_records), starts)).map_err(|e| e.to_string())?;
        let layers = records.len() as u16;
        font.add_table(&Colr::new(bases.len() as u16, Some(bases), Some(records), layers)).map_err(|e| e.to_string())?;
    }
    if !plan.masters.is_empty() {
        if cff {
            return Err("Choose TTF, WOFF or WOFF2 for variable weights.".into());
        }
        let tag = Tag::new(b"wght");
        let weight = NameId::new(256);
        name.name_record.push(NameRecord::new(3, 1, 0x409, weight, "Weight".to_string().into()));
        let axis = VariationAxisRecord::new(tag, Fixed::from_f64(400.), Fixed::from_f64(400.), Fixed::from_f64(900.), 0, weight);
        font.add_table(&Fvar::new(AxisInstanceArrays::new(vec![axis], vec![]))).map_err(|e| e.to_string())?;
        font.add_table(&Stat::new(vec![AxisRecord::new(tag, weight, 0)], vec![], NameId::new(2))).map_err(|e| e.to_string())?;
        let mut vars: Vec<_> = (0..2).map(|n| GlyphVariations::new(GlyphId::new(n), vec![])).collect();
        for ch in letters.keys() {
            let mut tuples = Vec::new();
            if let Some(master) = plan.masters.get(ch) {
                let delta = weight_deltas(letters, *ch, *master)?;
                tuples.push(GlyphDeltas::new(vec![Tent::new(F2Dot14::from_f32(1.), None)], delta));
            }
            vars.push(GlyphVariations::new(u32::from(ids[ch]).into(), tuples));
        }
        let gvar = Gvar::new(vars, 1).map_err(|e| format!("Invalid weight variations.\n{e:?}"))?;
        font.add_table(&gvar).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_formats::export;
    use craft_geom::{Rect, Shape};
    fn sample() -> Letters {
        let rect = |w| (Rect::new(20., 0., w, 650.).to_path(0.1), 600);
        Letters::from([('f', rect(180.)), ('i', rect(90.)), ('ﬁ', rect(340.)), ('A', rect(300.)), ('B', rect(500.)), ('C', rect(450.))])
    }
    #[test]
    fn advanced_tables_preserve_shapes_and_weight_endpoints() -> Result<(), String> {
        let mut glyphs = sample();
        let mut features =
            Features { ligatures: "fi=ﬁ".into(), alternates: "A=BC".into(), layers: "A=B#ff0000+C#0066ff".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        for kind in ["ttf", "otf"] {
            let bytes = export(&glyphs, "Sample", "", kind)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            assert!(face.tables().gsub.is_some());
            assert!(face.is_color_glyph(face.glyph_index('A').ok_or("Missing A")?));
        }
        features.weight_masters = "A=B".into();
        features.apply(&mut glyphs)?;
        assert!(export(&glyphs, "Sample", "", "otf").is_err());
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let head = face.raw_face().table(ttf_parser::Tag::from_bytes(b"head")).ok_or("Missing head")?;
        assert_ne!(head[17] & 2, 0);
        for (w, x) in [(400., 300), (650., 400), (900., 500)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), w).ok_or("Missing weight axis")?;
            assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(x));
        }
        Ok(())
    }

    #[test]
    fn variable_cubics_share_subdivisions() -> Result<(), String> {
        let curve = |h| {
            let mut path = craft_geom::BezPath::new();
            path.move_to((0., 0.));
            path.curve_to((100., h), (200., 100.), (300., 0.));
            path.close_path();
            (path, 400)
        };
        let mut glyphs = Letters::from([('A', curve(100.)), ('B', curve(480.))]);
        Features { weight_masters: "A=B".into(), ..Default::default() }.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let regular = face.glyph_bounding_box(id).ok_or("Missing regular outline")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).ok_or("Missing weight axis")?;
        let heavy = face.glyph_bounding_box(id).ok_or("Missing heavy outline")?;
        assert!(heavy.y_max > regular.y_max);
        Ok(())
    }

    #[test]
    fn variable_outlines_share_implied_points() -> Result<(), String> {
        let curve = |height| {
            let mut path = craft_geom::BezPath::new();
            path.move_to((0., 0.));
            path.quad_to((50., 200.), (100., height));
            path.quad_to((150., 200.), (200., 0.));
            path.close_path();
            (path, 300)
        };
        let mut glyphs = Letters::from([('A', curve(200.)), ('Ω', curve(250.))]);
        Features { weight_masters: "A=Ω".into(), ..Default::default() }.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).ok_or("Missing weight axis")?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        assert_eq!(face.glyph_bounding_box(id).map(|b| b.y_max), Some(250));
        Ok(())
    }

    #[test]
    fn weight_masters_need_consistent_winding() -> Result<(), String> {
        let mut glyphs = sample();
        let heavy = glyphs.glyphs.get_mut(&'B').ok_or("Missing B")?;
        heavy.0 = heavy.0.reverse_subpaths();
        Features { weight_masters: "A=B".into(), ..Default::default() }.apply(&mut glyphs)?;
        assert!(export(&glyphs, "Sample", "", "ttf").is_err());
        Ok(())
    }

    #[test]
    fn invalid_feature_records_are_rejected() {
        assert!(Features { layers: " ".repeat(4097), ..Default::default() }.apply(&mut sample()).is_err());
        let mut glyphs = sample();
        glyphs.glyphs.insert('Ω', glyphs[&'B'].clone());
        for c in ['e', 'o', '\u{301}', 'é'] {
            glyphs.glyphs.insert(c, glyphs[&'B'].clone());
        }
        assert!(Features { ligatures: "e\u{301}=C".into(), ..Default::default() }.apply(&mut glyphs).is_err());
        assert!(Features { ligatures: "e\u{301}o\u{301}=C".into(), ..Default::default() }.apply(&mut glyphs).is_err());
        assert!(Features { ligatures: "AΩ=C".into(), ..Default::default() }.apply(&mut glyphs).is_err());
        for invalid in [r#"{"previewWeight":null}"#, r#"{"unknown":true}"#] {
            assert!(serde_json::from_str::<Features>(invalid).is_err());
        }
        for features in [
            Features { alternates: "A=".into(), ..Default::default() },
            Features { ligatures: "fi=ﬁ,fi=A".into(), ..Default::default() },
            Features { ligatures: "fi=Z".into(), ..Default::default() },
            Features { alternates: "A=BB".into(), ..Default::default() },
            Features { layers: "A=B#red".into(), ..Default::default() },
            Features { weight_masters: "A=A".into(), ..Default::default() },
        ] {
            assert!(features.apply(&mut sample()).is_err());
        }
    }
}
