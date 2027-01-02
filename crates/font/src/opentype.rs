//! The font settings of a drawing, and the OpenType tables they make.

use crate::design::Letters;
use crate::kerning::KerningClasses;
use crate::metadata::FontMetadata;
use crate::vertical::VerticalWriting;
use std::collections::{BTreeMap, BTreeSet};
use unicode_script::{Script as WritingSystem, UnicodeScript};
use write_fonts::{
    FontBuilder,
    tables::{glyf::SimpleGlyph, name::Name},
};

mod cff2;
mod masters;

pub use masters::{DEFAULT_OPTICAL_SIZE, LocationInstance, LocationMaster, OPTICAL_SIZES, OpticalRange};

/// The saved font settings of a design, as Create Font edits them.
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
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub glyph_metric_links: BTreeMap<char, craft_font_metrics::Links>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variation_sequences: Vec<VariationSequence>,
    /// Imported fonts retain their source convention. New metrics use TrueType point bounds by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub true_type_bearings: Option<bool>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub palettes: Vec<BTreeMap<String, [u8; 3]>>,
    #[serde(skip_serializing_if = "is_zero")]
    pub preview_palette: usize,
    /// Whether the font also has its color layers as SVG glyphs, for programs that do not draw COLR.
    #[serde(skip_serializing_if = "is_false")]
    pub svg_glyphs: bool,
    #[serde(skip_serializing_if = "FontMetadata::is_empty", deserialize_with = "FontMetadata::deserialize_object")]
    pub metadata: FontMetadata,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub components: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub base_anchors: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mark_anchors: String,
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
    #[serde(skip_serializing_if = "Style::is_regular")]
    pub style: Style,
    #[serde(skip_serializing_if = "is_default_slant")]
    pub italic_angle: i8,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub weight_instances: BTreeMap<u16, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub intermediate_masters: BTreeMap<u16, String>,
    #[serde(skip_serializing_if = "is_false")]
    pub width_axis: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub slant_axis: bool,
    #[serde(skip_serializing_if = "is_default_width")]
    pub preview_width: u8,
    #[serde(skip_serializing_if = "is_default_slant")]
    pub preview_slant: i8,
    /// The optical size of the regular drawings, in points.
    #[serde(skip_serializing_if = "is_default_optical_size")]
    pub optical_size: u16,
    /// The drawings for a weight and another optical size. They give the font its optical size axis.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub location_masters: Vec<LocationMaster>,
    /// The named instances at another optical size than the one of the regular drawings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub location_instances: Vec<LocationInstance>,
    /// The optical size a preview shows, held to the ends of the axis. `None` shows the size of the regular drawings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_optical_size: Option<u16>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ligature_carets: String,
    #[serde(skip_serializing_if = "FontMetrics::is_default", deserialize_with = "FontMetrics::deserialize_object")]
    pub font_metrics: FontMetrics,
    /// The metrics and the vertical forms for lines that run from top to bottom.
    #[serde(skip_serializing_if = "VerticalWriting::is_default", deserialize_with = "VerticalWriting::deserialize_object")]
    pub vertical_writing: VerticalWriting,
    /// The kerning between classes of glyphs. The individual pairs are apart from the features.
    #[serde(skip_serializing_if = "KerningClasses::is_empty", deserialize_with = "KerningClasses::deserialize_object")]
    pub kerning_classes: KerningClasses,
}

/// The font-wide metrics, in font units. `None` leaves a value to the design.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FontMetrics {
    pub ascent: Option<i16>,
    pub descent: Option<i16>,
    pub line_gap: i16,
    pub cap_height: Option<i16>,
    pub x_height: Option<i16>,
    pub space_advance: u16,
}

impl Default for FontMetrics {
    fn default() -> Self {
        Self { ascent: None, descent: None, line_gap: 0, cap_height: None, x_height: None, space_advance: 300 }
    }
}

impl FontMetrics {
    pub(crate) fn has_typographic_override(self) -> bool {
        self.ascent.is_some() || self.descent.is_some() || self.line_gap != 0
    }

    /// Reads font metrics from an object.
    pub fn deserialize_object<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::{Deserialize as _, de::Error as _};
        let value = serde_json::Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(D::Error::custom("Specify a font metrics object."));
        }
        serde_json::from_value(value).map_err(D::Error::custom)
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The ascent and descent, from `baseline` where they are not set.
    pub fn vertical(self, baseline: i16) -> (i16, i16) {
        (self.ascent.unwrap_or(baseline), self.descent.unwrap_or(baseline.saturating_sub(1000)))
    }

    /// Checks that the metrics are in range for a font with this `baseline`.
    pub fn validate(self, baseline: i16) -> Result<(), String> {
        let (ascent, descent) = self.vertical(baseline);
        if !(0..=16000).contains(&ascent) || !(-16000..=0).contains(&descent) || ascent == descent {
            return Err("Use an ascent from 0 to 16,000 and a descent from -16,000 to 0, with a positive total height.".into());
        }
        if !(0..=16000).contains(&self.line_gap) || self.space_advance > 16000 {
            return Err("Use a line gap and space advance from 0 to 16,000 font units.".into());
        }
        if [self.cap_height, self.x_height].into_iter().flatten().any(|height| !(1..=16000).contains(&height)) {
            return Err("Use a cap height and x-height from 1 to 16,000 font units.".into());
        }
        Ok(())
    }
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_default_width(value: &u8) -> bool {
    *value == 100
}

fn is_default_slant(value: &i8) -> bool {
    *value == 0
}

fn is_default_optical_size(value: &u16) -> bool {
    *value == DEFAULT_OPTICAL_SIZE
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The style of a font in its family.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    #[default]
    Regular,
    Italic,
    Bold,
    BoldItalic,
}

impl Style {
    fn is_regular(&self) -> bool {
        *self == Self::Regular
    }

    /// The name of the style in the font and in dialogs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Italic => "Italic",
            Self::Bold => "Bold",
            Self::BoldItalic => "Bold Italic",
        }
    }

    /// Whether the style is a bold one.
    pub(crate) fn bold(self) -> bool {
        matches!(self, Self::Bold | Self::BoldItalic)
    }

    /// Whether the style is an italic one.
    pub fn italic(self) -> bool {
        matches!(self, Self::Italic | Self::BoldItalic)
    }

    /// The name of a variable font's instance: `label`, with Italic added in an italic style when it is not in the label.
    pub fn instance_name(self, label: &str) -> String {
        if self.italic() && !label.split([' ', '-']).any(|word| word.eq_ignore_ascii_case("Italic")) {
            format!("{label} Italic")
        } else {
            label.to_owned()
        }
    }
}

/// A glyph's own advance and left side bearing, in font units.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GlyphMetrics {
    pub advance: u16,
    pub left_bearing: i16,
}

/// Maps a Unicode variation sequence to the nominal glyph or a named unencoded glyph.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VariationSequence {
    pub base: char,
    pub selector: char,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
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
            glyph_metric_links: BTreeMap::new(),
            variation_sequences: Vec::new(),
            true_type_bearings: None,
            palettes: Vec::new(),
            preview_palette: 0,
            svg_glyphs: false,
            metadata: FontMetadata::default(),
            components: String::new(),
            base_anchors: String::new(),
            mark_anchors: String::new(),
            small_caps: String::new(),
            stylistic_sets: BTreeMap::new(),
            fractions: String::new(),
            contextual: String::new(),
            preview_features: Vec::new(),
            style: Style::Regular,
            italic_angle: 0,
            weight_instances: BTreeMap::new(),
            intermediate_masters: BTreeMap::new(),
            width_axis: false,
            slant_axis: false,
            preview_width: 100,
            preview_slant: 0,
            optical_size: DEFAULT_OPTICAL_SIZE,
            location_masters: Vec::new(),
            location_instances: Vec::new(),
            preview_optical_size: None,
            ligature_carets: String::new(),
            font_metrics: FontMetrics::default(),
            vertical_writing: VerticalWriting::default(),
            kerning_classes: KerningClasses::default(),
        }
    }
}

/// What [`Features::apply`] works out from the settings and the glyphs, for the compiler.
#[derive(Default)]
pub struct Plan {
    /// The mark anchors.
    pub anchors: crate::components::Anchors,
    pub(crate) metadata: FontMetadata,
    pub(crate) ligatures: BTreeMap<Vec<char>, char>,
    pub(crate) alternates: BTreeMap<char, Vec<char>>,
    pub(crate) variation_sequences: Vec<VariationSequence>,
    /// The color layers of each base character, bottom first: a character and its color.
    pub layers: BTreeMap<char, Vec<(char, [u8; 3])>>,
    /// The placed gradient of each character that a color layer uses as its gradient.
    pub gradient_sources: BTreeMap<char, vectorcraft_color::GradientPaint>,
    /// The gradient of a base character's color layer, by the layer's index.
    pub(crate) gradient_layers: BTreeMap<(char, usize), vectorcraft_color::GradientPaint>,
    /// The heavy weight master of each regular character. The intermediate masters are apart.
    pub masters: BTreeMap<char, char>,
    pub(crate) font_metrics: FontMetrics,
    /// The metrics for vertical lines, when the font has them.
    pub(crate) vertical_writing: Option<VerticalWriting>,
    bearing_placements: BTreeMap<char, BearingPlacement>,
    pub(crate) palettes: Vec<BTreeMap<[u8; 3], [u8; 3]>>,
    /// Whether the font also takes its color layers as SVG glyphs.
    pub(crate) svg_glyphs: bool,
    replacements: BTreeMap<Tag, BTreeMap<char, char>>,
    fractions: BTreeMap<Vec<char>, char>,
    contextual: BTreeMap<(char, char, char), char>,
    /// The style of the font in its family.
    pub style: Style,
    pub(crate) italic_angle: i8,
    /// The named weights of a variable font, by their place on the weight axis.
    pub weight_instances: BTreeMap<u16, String>,
    intermediate_masters: BTreeMap<char, BTreeMap<u16, char>>,
    width_axis: bool,
    slant_axis: bool,
    /// The optical size axis, when the font has drawings for other optical sizes.
    pub optical: Option<OpticalRange>,
    /// The drawings of each regular character for other optical sizes, by size and weight.
    optical_masters: masters::OpticalDrawings,
    /// The named instances at other optical sizes.
    pub location_instances: Vec<LocationInstance>,
    ligature_carets: BTreeMap<char, Vec<i16>>,
    /// The kerning between classes of glyphs.
    pub kerning_classes: KerningClasses,
}

struct BearingPlacement {
    offset: i32,
    point_bearing: Option<i16>,
}

use write_fonts::{
    tables::{
        colr::{BaseGlyph, Colr, Layer},
        cpal::{ColorRecord, Cpal},
        fvar::{AxisInstanceArrays, Fvar, InstanceRecord, VariationAxisRecord},
        gdef::{CaretValue, Gdef, LigCaretList, LigGlyph},
        gsub::{
            AlternateSet, AlternateSubstFormat1, Gsub, Ligature, LigatureSet, LigatureSubst, LigatureSubstFormat1, ReverseChainSingleSubstFormat1,
            SingleSubstFormat2, SubstitutionChainContext, SubstitutionLookup,
        },
        gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar, Tent},
        layout::{
            ChainedSequenceContext, ChainedSequenceContextFormat3, CoverageTable, DeviceOrVariationIndex, Feature, FeatureList, FeatureRecord,
            LangSys, Lookup, LookupFlag, LookupList, Script, ScriptList, ScriptRecord, SequenceLookupRecord,
        },
        name::NameRecord,
        stat::{AxisRecord, AxisValue, AxisValueRecord, AxisValueTableFlags, Stat},
        variations::{ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion, VariationRegionList},
    },
    types::{F2Dot14, Fixed, GlyphId, GlyphId16, NameId, Tag},
};

impl Plan {
    /// How far export moves `character` to its bearing.
    pub fn bearing_offset(&self, character: char) -> i32 {
        self.bearing_placements.get(&character).map_or(0, |placement| placement.offset)
    }

    /// The masters of `ch`: the heavy one, the intermediate ones by weight, then those for other optical sizes by size
    /// and weight.
    pub fn weight_sources(&self, ch: char) -> impl Iterator<Item = char> + '_ {
        let intermediate = self.intermediate_masters.get(&ch).into_iter().flat_map(BTreeMap::values);
        let optical = self.optical_masters.get(&ch).into_iter().flat_map(BTreeMap::values);
        self.masters.get(&ch).into_iter().chain(intermediate).chain(optical).copied()
    }

    /// Removes the masters of `ch` that `keep` rejects and returns them. When `keep` rejects
    /// the heavy master, the lightest intermediate master that `keep` accepts takes its place, so the
    /// remaining masters can still be compared with the glyph.
    pub fn drop_weight_sources(&mut self, ch: char, keep: impl Fn(char) -> bool) -> Vec<char> {
        let mut dropped = self.drop_weight_masters(ch, &keep);
        dropped.extend(self.drop_optical_masters(ch, keep));
        dropped
    }

    fn drop_weight_masters(&mut self, ch: char, keep: impl Fn(char) -> bool) -> Vec<char> {
        if let Some(&heavy) = self.masters.get(&ch).filter(|&&heavy| !keep(heavy)) {
            self.masters.remove(&ch);
            let mut dropped = vec![heavy];
            let mut kept = self.intermediate_masters.remove(&ch).unwrap_or_default();
            dropped.extend(kept.values().copied().filter(|&master| !keep(master)));
            kept.retain(|_, master| !dropped.contains(master));
            if let Some((_, master)) = kept.pop_first() {
                self.masters.insert(ch, master);
            }
            if !kept.is_empty() {
                self.intermediate_masters.insert(ch, kept);
            }
            return dropped;
        }
        let Some(intermediate) = self.intermediate_masters.get_mut(&ch) else {
            return Vec::new();
        };
        let dropped: Vec<char> = intermediate.values().copied().filter(|&master| !keep(master)).collect();
        intermediate.retain(|_, master| !dropped.contains(master));
        if intermediate.is_empty() {
            self.intermediate_masters.remove(&ch);
        }
        dropped
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ligatures.is_empty()
            && self.alternates.is_empty()
            && self.variation_sequences.is_empty()
            && self.layers.is_empty()
            && !self.is_variable()
            && self.replacements.is_empty()
            && self.fractions.is_empty()
            && self.contextual.is_empty()
            && self.ligature_carets.is_empty()
    }

    /// Whether the font has a weight, width, slant or optical size axis.
    pub(crate) fn is_variable(&self) -> bool {
        self.has_drawn_masters() || self.width_axis || self.slant_axis
    }

    /// The longest glyph context any substitution or mark rule reads, counting input and lookahead
    /// glyphs but not backtrack: ligature components, a fraction with the digit after it, a
    /// contextual alternate with the glyph after it, or a mark with the base or mark it attaches to.
    pub(crate) fn max_context(&self) -> usize {
        let ligatures = self.ligatures.keys().map(Vec::len);
        let fractions = self.fractions.keys().map(|input| input.len() + 1);
        let contextual = (!self.contextual.is_empty()).then_some(2);
        let marks = self.anchors.positions_marks().then_some(2);
        ligatures.chain(fractions).chain(contextual).chain(marks).max().unwrap_or(1)
    }

    /// `color` as the alternate palette numbered `palette` gives it. Palette 0 is the original one.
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

type LinkedMetric<'a> = (&'a str, craft_font_metrics::Metric);

/// The metrics that `links` work out the metric `metric` of `glyph` from, as [`craft_font_metrics::resolve`] does.
fn metric_sources<'a>(links: &'a BTreeMap<String, craft_font_metrics::Links>, (glyph, metric): LinkedMetric<'a>) -> [Option<LinkedMetric<'a>>; 2] {
    use craft_font_metrics::Metric::{Advance, Left, Right};

    let Some(own) = links.get(glyph) else { return [None, None] };
    let (link, others) = match metric {
        Advance => (&own.advance, (own.left.is_some() || own.right.is_some()).then_some([Left, Right])),
        Left => (&own.left, (own.advance.is_some() && own.right.is_some()).then_some([Advance, Right])),
        Right => (&own.right, own.advance.is_some().then_some([Advance, Left])),
    };
    match (link, others) {
        (Some(link), _) => [Some((link.glyph.as_str(), link.metric)), None],
        (None, Some(others)) => others.map(|other| Some((glyph, other))),
        (None, None) => [None, None],
    }
}

/// Whether working out `metric` with `links` leads back to it.
fn depends_on_itself<'a>(links: &'a BTreeMap<String, craft_font_metrics::Links>, metric: LinkedMetric<'a>) -> bool {
    let mut seen = BTreeSet::new();
    let mut next = vec![metric];
    while let Some(at) = next.pop() {
        for source in metric_sources(links, at).into_iter().flatten() {
            if source == metric {
                return true;
            }
            if seen.insert(source) {
                next.push(source);
            }
        }
    }
    false
}

/// The `input=output` rules of a feature field, which commas separate.
pub fn rules(text: &str) -> Result<Vec<(&str, &str)>, String> {
    parse_rules(text, false)
}

fn parse_rules(text: &str, allow_incomplete: bool) -> Result<Vec<(&str, &str)>, String> {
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
        .filter(|rule| !allow_incomplete || rule.is_ok())
        .collect()
}

/// The way the shaper that runs a script's text normalizes it before substitution.
#[derive(Clone, Copy, PartialEq)]
enum ShaperNormalization {
    /// Keeps mapped characters and composes marks into mapped primary composites.
    Composed,
    /// As `Composed`, with Hebrew mark ordering and optional presentation forms.
    Hebrew,
    /// As `Composed`, with Arabic mark ordering.
    Arabic,
    /// Preprocesses Hangul syllables and tone marks.
    Hangul,
    /// Decomposes every character whose parts are mapped, then composes marks into mapped primary
    /// composites, except onto another mark and with the Indic shaper's own exceptions.
    Indic,
    /// As `Indic`, without the Indic exceptions. The split vowels stay as entered, because the
    /// shaper adds the same U+17C1 to every spelling of them.
    Khmer,
    /// Decomposes every character whose parts are mapped, then composes marks into mapped primary
    /// composites.
    Myanmar,
    /// As `Khmer`, without the split vowels.
    Universal,
}

impl ShaperNormalization {
    /// The normalization for text in the script of its first character that has one. Create Font
    /// writes each script's own OpenType tag, so the shaper for the script runs.
    fn of(text: &str) -> Self {
        let script = text
            .chars()
            .map(|ch| ch.script())
            .find(|script| !matches!(script, WritingSystem::Common | WritingSystem::Inherited | WritingSystem::Unknown));
        match script.map(|script| script.short_name()) {
            Some("Hebr") => Self::Hebrew,
            Some("Arab" | "Syrc") => Self::Arabic,
            Some("Hang") => Self::Hangul,
            Some("Beng" | "Deva" | "Gujr" | "Guru" | "Knda" | "Mlym" | "Orya" | "Taml" | "Telu") => Self::Indic,
            Some("Khmr") => Self::Khmer,
            Some("Mymr") => Self::Myanmar,
            Some(
                "Tibt" | "Mong" | "Sinh" | "Buhd" | "Hano" | "Tglg" | "Tagb" | "Limb" | "Tale" | "Bugi" | "Khar" | "Sylo" | "Tfng" | "Bali" | "Nkoo"
                | "Phag" | "Cham" | "Kali" | "Lepc" | "Rjng" | "Saur" | "Sund" | "Egyp" | "Java" | "Kthi" | "Mtei" | "Lana" | "Tavt" | "Batk"
                | "Brah" | "Mand" | "Cakm" | "Plrd" | "Shrd" | "Takr" | "Dupl" | "Gran" | "Khoj" | "Sind" | "Mahj" | "Mani" | "Modi" | "Hmng"
                | "Phlp" | "Sidd" | "Tirh" | "Ahom" | "Mult" | "Adlm" | "Bhks" | "Marc" | "Newa" | "Gonm" | "Soyo" | "Zanb" | "Dogr" | "Gong"
                | "Rohg" | "Maka" | "Medf" | "Sogo" | "Sogd" | "Elym" | "Nand" | "Hmnp" | "Wcho" | "Chrs" | "Diak" | "Kits" | "Yezi" | "Cpmn"
                | "Ougr" | "Tnsa" | "Toto" | "Vith" | "Kawi" | "Nagm" | "Gara" | "Gukh" | "Krai" | "Onao" | "Sunu" | "Todr" | "Tutg" | "Berf"
                | "Sidt" | "Tayo" | "Tols",
            ) => Self::Universal,
            _ => Self::Composed,
        }
    }

    /// One step of the shaper's decomposition: the first part, which may decompose further, and the
    /// last part, absent for a singleton.
    fn decompose_once(self, ch: char) -> Option<(char, Option<char>)> {
        use unicode_normalization::char::decompose_canonical;
        let pair = |first: u32, last: u32| char::from_u32(first).zip(char::from_u32(last)).map(|(first, last)| (first, Some(last)));
        match (self, u32::from(ch)) {
            (Self::Indic, 0x0931 | 0x09dc | 0x09dd | 0x0b94) => return None,
            // Ignore the inserted U+17C1. Both split pieces are class-zero marks, with
            // no effect on the ordering or composition of surrounding characters.
            (Self::Khmer, 0x17be | 0x17bf | 0x17c0 | 0x17c4 | 0x17c5) => return None,
            // The only decompositions whose first part Unicode does not compose back.
            (_, 0xfb2c) => return pair(0xfb49, 0x05c1),
            (_, 0xfb2d) => return pair(0xfb49, 0x05c2),
            (_, code @ 0x1d160..=0x1d164) => return pair(0x1d15f, code - 0x1d160 + 0x1d16e),
            (_, code @ 0x1d1bd..=0x1d1c0) => return pair(0x1d1bb + (code - 0x1d1bd) % 2, 0x1d16e + (code - 0x1d1bd) / 2),
            _ => {}
        }
        // The full decomposition composes back to `ch` unless `ch` is a singleton such as U+212B.
        let mut parts = Vec::new();
        decompose_canonical(ch, |part| parts.push(part));
        let whole = compose_all(&parts).filter(|&whole| whole != ch);
        match parts.as_slice() {
            [only] => (*only != ch).then_some((*only, None)),
            _ if whole.is_some() => whole.map(|whole| (whole, None)),
            [first @ .., last] => compose_all(first).map(|first| (first, Some(*last))),
            [] => None,
        }
    }

    /// The parts of `ch` when every part the shaper keeps is mapped.
    fn decompose(self, ch: char, mapped: &impl Fn(&char) -> bool) -> Option<Vec<char>> {
        let (first, last) = self.decompose_once(ch)?;
        if last.is_some_and(|last| !mapped(&last)) {
            return None;
        }
        let mut parts = self.decompose(first, mapped).or_else(|| mapped(&first).then(|| vec![first]))?;
        parts.extend(last);
        Some(parts)
    }

    fn compose(self, a: char, b: char, hebrew_mark_positioning: bool) -> Option<char> {
        use unicode_normalization::char::{compose, is_combining_mark};
        match self {
            Self::Indic | Self::Khmer | Self::Universal if is_combining_mark(a) => None,
            Self::Indic if (a, b) == ('\u{9af}', '\u{9bc}') => Some('\u{9df}'),
            Self::Hebrew if !hebrew_mark_positioning => compose(a, b).or_else(|| hebrew_presentation_form(a, b)),
            _ => compose(a, b),
        }
    }
}

/// Composes `parts` from left to right with Unicode primary composition.
fn compose_all(parts: &[char]) -> Option<char> {
    let (&first, rest) = parts.split_first()?;
    rest.iter().try_fold(first, |a, &b| unicode_normalization::char::compose(a, b))
}

/// Hebrew composites outside the Unicode primary composition table.
fn hebrew_presentation_form(a: char, b: char) -> Option<char> {
    let form = match (u32::from(a), u32::from(b)) {
        (0x05d9, 0x05b4) => 0xfb1d,
        (0x05d9, 0x05b7) => 0xfb1f,
        (0x05d0, 0x05b7) => 0xfb2e,
        (0x05d0, 0x05b8) => 0xfb2f,
        (0x05d5, 0x05b9) => 0xfb4b,
        (letter @ 0x05d0..=0x05ea, 0x05bc) => {
            if matches!(letter, 0x05d7 | 0x05dd | 0x05df | 0x05e2 | 0x05e5) {
                return None;
            }
            0xfb30 + (letter - 0x05d0)
        }
        (0xfb2a, 0x05bc) | (0xfb49, 0x05c1) => 0xfb2c,
        (0xfb2b, 0x05bc) | (0xfb49, 0x05c2) => 0xfb2d,
        (0x05d1, 0x05bf) => 0xfb4c,
        (0x05db, 0x05bf) => 0xfb4d,
        (0x05e4, 0x05bf) => 0xfb4e,
        (0x05e9, 0x05c1) => 0xfb2a,
        (0x05e9, 0x05c2) => 0xfb2b,
        _ => return None,
    };
    char::from_u32(form)
}

/// The combining class the shaper sorts marks by: the Unicode class with the Hebrew, Arabic, Telugu,
/// Thai and Tibetan classes reordered, and 0 for a character that is not a mark.
fn shaper_class(ch: char) -> u8 {
    use unicode_normalization::char::{canonical_combining_class, is_combining_mark};
    if !is_combining_mark(ch) {
        return 0;
    }
    match ch {
        '\u{1a60}' | '\u{fc6}' => return 254,
        '\u{f39}' => return 127,
        _ => {}
    }
    match canonical_combining_class(ch) {
        10 => 22,
        11 => 15,
        12 => 16,
        13 => 17,
        14 => 23,
        15 => 18,
        16 => 19,
        17 => 20,
        18 => 21,
        19 => 14,
        20 => 24,
        21 => 12,
        22 => 25,
        23 => 13,
        24 => 10,
        25 => 11,
        27 => 28,
        28 => 29,
        29 => 30,
        30 => 31,
        31 => 32,
        32 => 33,
        33 => 27,
        84 | 91 => 0,
        103 => 3,
        130 => 132,
        132 => 131,
        class => class,
    }
}

/// What the characters of a substitution input stand for.
#[derive(Clone, Copy, PartialEq)]
enum Reading {
    /// Typed text.
    Typed,
    /// Part of the characters that substitution sees, which the shaper may have moved or added. An
    /// input that only misspelled text around it can produce, such as a syllable with two tone marks,
    /// reads as typed text.
    Shaped,
}

/// Returns the characters the shaper turns `text` into before substitution, when they differ from
/// `text`. With `Reading::Shaped`, dotted circles, tone marks and vowel signs also stay where the
/// shaper puts them for other text. The Hangul shaper runs `preprocess_hangul`, the Thai and Lao
/// shaper runs `split_sara_am` first, and the Indic and Universal shapers run `insert_dotted_circles`
/// first. Other shapers decompose a base and the marks after it into mapped parts, and the Indic,
/// Khmer, Myanmar and Universal shapers decompose every character that way. A cluster with a
/// variation selector is not decomposed. When a mark follows the first character, each run of marks
/// is sorted by `shaper_class` and by the Hebrew or Arabic shaper's own reordering, and a mark that is
/// not blocked joins the preceding starter when the shaper composes the pair into a mapped character.
fn mapped_composition(
    letters: &Letters,
    text: &str,
    hebrew_mark_positioning: bool,
    tone_has_advance: Option<&dyn Fn(char) -> bool>,
    reading: Reading,
) -> Option<String> {
    use unicode_normalization::char::is_combining_mark;
    let mapped = |ch: &char| letters.contains_key(ch);
    let shaper = ShaperNormalization::of(text);
    let original: Vec<char> = text.chars().collect();
    if shaper == ShaperNormalization::Hangul {
        let mut chars = preprocess_hangul(&original, mapped, tone_has_advance, reading);
        sort_marks(&mut chars, shaper);
        return chars.iter().map(|&(ch, _)| ch).ne(original).then(|| chars.into_iter().map(|(ch, _)| ch).collect());
    }
    let decomposes_all =
        matches!(shaper, ShaperNormalization::Indic | ShaperNormalization::Khmer | ShaperNormalization::Myanmar | ShaperNormalization::Universal);
    let entered = match shaper {
        ShaperNormalization::Indic | ShaperNormalization::Universal => insert_dotted_circles(shaper, &original, &mapped, reading),
        _ => split_sara_am(&original),
    };
    let mut chars = Vec::with_capacity(entered.len());
    let mut all_simple = true;
    let mut rest = entered.as_slice();
    while let Some((&first, tail)) = rest.split_first() {
        let end = 1 + tail.iter().take_while(|&&ch| is_combining_mark(ch)).count();
        let (cluster, remaining) = rest.split_at(end);
        rest = remaining;
        let multi = end > 1;
        all_simple &= !multi;
        let has_selector = multi && cluster.iter().any(|&ch| matches!(ch, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'));
        if has_selector {
            chars.extend_from_slice(cluster);
        } else if multi || decomposes_all {
            for &ch in cluster {
                match shaper.decompose(ch, &mapped) {
                    Some(parts) => chars.extend(parts),
                    None => chars.push(ch),
                }
            }
        } else {
            chars.push(first);
        }
    }
    if !all_simple {
        let mut classified: Vec<_> = chars.into_iter().map(|ch| (ch, shaper_class(ch))).collect();
        sort_marks(&mut classified, shaper);
        chars = compose_marks(classified, |a, b| shaper.compose(a, b, hebrew_mark_positioning).filter(mapped));
    }
    if shaper == ShaperNormalization::Khmer {
        reorder_khmer_prebase(&mut chars, reading);
    }
    (chars != original).then(|| chars.into_iter().collect())
}

/// Reorder the pre-base vowel sign and the coeng-ro subscript of a Khmer syllable.
/// A shaped input can start before a syllable or include the pre-base vowel of the
/// syllable after it, so preserve those existing prefix forms.
fn reorder_khmer_prebase(chars: &mut [char], reading: Reading) {
    const PREBASE: char = '\u{17c1}';
    const COENG: char = '\u{17d2}';
    const RO: char = '\u{179a}';
    let base = |ch| matches!(ch, '\u{1780}'..='\u{17a2}' | '\u{17a5}'..='\u{17b3}' | DOTTED_CIRCLE);
    let mut start = 0;
    while start < chars.len() {
        if !base(chars[start]) || start > 0 && chars[start - 1] == COENG {
            start += 1;
            continue;
        }
        let after_robatic = |i: usize| {
            let joiner = matches!(chars.get(i), Some('\u{200c}' | '\u{200d}'));
            let sign = i + usize::from(joiner);
            if matches!(chars.get(sign), Some('\u{17c9}' | '\u{17ca}')) { sign + 1 } else { i }
        };
        let mut end = after_robatic(start + 1);
        let mut coeng_ro = None;
        for _ in 0..2 {
            if chars.get(end) != Some(&COENG) || !chars.get(end + 1).is_some_and(|&ch| base(ch)) {
                break;
            }
            if reading == Reading::Shaped && chars[end + 1] == RO && chars.get(end + 2).is_some_and(|&ch| base(ch)) {
                break;
            }
            if chars[end + 1] == RO && coeng_ro.is_none() {
                coeng_ro = Some(end);
            }
            end = after_robatic(end + 2);
        }
        let next_base = chars.get(end + 1).is_some_and(|&ch| base(ch))
            || chars.get(end + 1..end + 3).is_some_and(|prefix| prefix == [COENG, RO]) && chars.get(end + 3).is_some_and(|&ch| base(ch));
        let prebase = chars.get(end) == Some(&PREBASE) && !(reading == Reading::Shaped && next_base);
        if let Some(ro) = coeng_ro {
            chars[start..ro + 2].rotate_right(2);
        }
        if prebase {
            chars[start..=end].rotate_right(1);
        }
        start = end + usize::from(prebase);
    }
}

/// The Thai and Lao shaper's preprocessing: each sara am becomes nikhahit and sara aa, mapped or not,
/// and the nikhahit moves before the above-base marks in front of it.
fn split_sara_am(chars: &[char]) -> Vec<char> {
    let above_base = |ch: &char| {
        matches!(
            ch,
            '\u{e31}' | '\u{e34}'..='\u{e37}' | '\u{e3b}' | '\u{e47}'..='\u{e4e}' | '\u{eb1}' | '\u{eb4}'..='\u{eb7}' | '\u{ebb}' | '\u{ec7}'..='\u{ece}'
        )
    };
    let mut out = Vec::with_capacity(chars.len());
    for &ch in chars {
        let (nikhahit, sara_aa) = match ch {
            '\u{e33}' => ('\u{e4d}', '\u{e32}'),
            '\u{eb3}' => ('\u{ecd}', '\u{eb2}'),
            _ => {
                out.push(ch);
                continue;
            }
        };
        let marks = out.iter().rev().take_while(|ch| above_base(ch)).count();
        out.insert(out.len() - marks, nikhahit);
        out.push(sara_aa);
    }
    out
}

const DOTTED_CIRCLE: char = '\u{25cc}';

/// Whether the Indic and Universal shapers insert a dotted circle between `first` and `second`, a
/// spelling that looks like another vowel.
fn splits_vowel_pair(first: char, second: char) -> bool {
    matches!(
        (u32::from(first), u32::from(second)),
        // Devanagari
        (0x0905, 0x093a | 0x093b | 0x093e | 0x0945 | 0x0946 | 0x0949..=0x094c | 0x094f | 0x0956 | 0x0957)
            | (0x0906, 0x093a | 0x0945..=0x0948)
            | (0x0909, 0x0941)
            | (0x090f, 0x0945..=0x0947)
            // Bengali
            | (0x0985, 0x09be)
            | (0x098b, 0x09c3)
            | (0x098c, 0x09e2)
            // Gurmukhi
            | (0x0a05, 0x0a3e | 0x0a48 | 0x0a4c)
            | (0x0a72, 0x0a3f | 0x0a40 | 0x0a47)
            | (0x0a73, 0x0a41 | 0x0a42 | 0x0a4b)
            // Gujarati
            | (0x0a85, 0x0abe | 0x0ac5 | 0x0ac7..=0x0ac9 | 0x0acb | 0x0acc)
            | (0x0ac5, 0x0abe)
            // Oriya
            | (0x0b05, 0x0b3e)
            | (0x0b0f | 0x0b13, 0x0b57)
            // Tamil
            | (0x0b85, 0x0bc2)
            // Telugu
            | (0x0c12, 0x0c4c | 0x0c55)
            | (0x0c3f | 0x0c46 | 0x0c4a, 0x0c55)
            // Kannada
            | (0x0c89 | 0x0c8b, 0x0cbe)
            | (0x0c92, 0x0ccc)
            // Malayalam
            | (0x0d07 | 0x0d09, 0x0d57)
            | (0x0d0e, 0x0d46)
            | (0x0d12, 0x0d3e | 0x0d57)
            // Sinhala
            | (0x0d85, 0x0dcf..=0x0dd1)
            | (0x0d8b | 0x0d8f | 0x0d94, 0x0ddf)
            | (0x0d8d, 0x0dd8)
            | (0x0d91, 0x0dca | 0x0dd9 | 0x0dda | 0x0ddc..=0x0dde)
            // Brahmi
            | (0x11005, 0x11038)
            | (0x1100b, 0x1103e)
            | (0x1100f, 0x11042)
            // Khojki
            | (0x11200, 0x1122c | 0x11231 | 0x11233)
            | (0x11206, 0x1122c)
            | (0x1122c, 0x11230 | 0x11231)
            | (0x11240, 0x1122e)
            // Khudawadi
            | (0x112b0, 0x112e0 | 0x112e5..=0x112e8)
            // Tirhuta
            | (0x11481, 0x114b0)
            | (0x1148b | 0x1148d, 0x114ba)
            | (0x114aa, 0x114b5 | 0x114b6)
            // Modi
            | (0x11600 | 0x11601, 0x11639 | 0x1163a)
            // Takri
            | (0x11680, 0x116ad | 0x116b4 | 0x116b5)
            | (0x11686, 0x116b2)
    )
}

/// Whether a Gurmukhi, Malayalam or Sinhala vowel sign drawn before its base moves in front of `base`:
/// a letter or digit of its script, or a character the shaper takes for a letter.
fn moves_before(sign: char, base: char) -> bool {
    let in_block = u32::from(sign) & !0x7f == u32::from(base) & !0x7f;
    match base {
        '0'..='9' | '-' | '×' | '\u{2010}'..='\u{2014}' | DOTTED_CIRCLE => true,
        // The Universal shaper, which sets Sinhala, does not take these for letters.
        '\u{2015}' | '\u{2022}' | '\u{25fb}'..='\u{25fe}' => u32::from(sign) < 0xd80,
        // Ek onkar, the Malayalam avagraha and the dot reph do not take a vowel sign.
        '\u{a74}' | '\u{d3d}' | '\u{d4e}' => false,
        '\u{a66}'..='\u{a6f}' | '\u{d66}'..='\u{d6f}' | '\u{de6}'..='\u{def}' => in_block,
        _ => in_block && base.is_alphabetic() && !unicode_normalization::char::is_combining_mark(base) && !splits_vowel_pair(base, sign),
    }
}

/// The Indic and Universal shapers' preprocessing: a dotted circle, mapped or not, separates the pairs
/// of `splits_vowel_pair`, and ra and virama from the letter I. A vowel sign drawn before its base then
/// moves in front of the circle.
fn insert_dotted_circles(shaper: ShaperNormalization, chars: &[char], mapped: &impl Fn(&char) -> bool, reading: Reading) -> Vec<char> {
    let drawn_before_base = |ch: char| matches!(ch, '\u{a3f}' | '\u{d46}' | '\u{dd9}' | '\u{dda}' | '\u{ddc}'..='\u{dde}');
    let mut out = Vec::with_capacity(chars.len() + 1);
    let mut rest = chars;
    while let Some((&first, tail)) = rest.split_first() {
        // The second character of one split pair does not start another, so after a circle it can stand
        // next to a sign it splits from elsewhere. An input that starts with it reads as typed after a
        // consonant, where the shaper does insert the circle.
        let split_off = reading == Reading::Shaped && matches!(first, '\u{ac5}' | '\u{1122c}') && out.last() == Some(&DOTTED_CIRCLE);
        out.push(first);
        rest = tail;
        if let ('\u{930}', ['\u{94d}', '\u{907}', after @ ..]) = (first, tail) {
            out.extend(['\u{94d}', DOTTED_CIRCLE, '\u{907}']);
            rest = after;
            continue;
        }
        let Some((&second, after)) = tail.split_first().filter(|&(&second, _)| !split_off && splits_vowel_pair(first, second)) else { continue };
        let parts = shaper.decompose(second, mapped).unwrap_or_else(|| vec![second]);
        let moved = usize::from(drawn_before_base(parts[0]));
        let moved_before_base = after.first().is_some_and(|&ch| moves_before(second, ch));
        // The circle follows a vowel sign that moved, so a ligature can end before it. In shaped
        // characters the sign can also belong to the base after it.
        if moved == parts.len() && (after.is_empty() || reading == Reading::Shaped && moved_before_base) {
            continue;
        }
        out.extend_from_slice(&parts[..moved]);
        out.push(DOTTED_CIRCLE);
        out.extend_from_slice(&parts[moved..]);
        rest = after;
    }
    out
}

fn is_leading_jamo(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{115f}' | '\u{a960}'..='\u{a97c}')
}

fn is_vowel_jamo(ch: char) -> bool {
    matches!(ch, '\u{1160}'..='\u{11a7}' | '\u{d7b0}'..='\u{d7c6}')
}

fn is_trailing_jamo(ch: char) -> bool {
    matches!(ch, '\u{11a8}'..='\u{11ff}' | '\u{d7cb}'..='\u{d7fb}')
}

/// Whether `chars` starts with a Hangul syllable or, at the end of an input, the start of one.
fn starts_hangul_syllable(chars: &[char]) -> bool {
    match chars {
        ['\u{ac00}'..='\u{d7a3}', ..] => true,
        [first, rest @ ..] => is_leading_jamo(*first) && rest.first().is_none_or(|&ch| is_vowel_jamo(ch)),
        [] => false,
    }
}

/// The text before a tone mark in a ligature input, as the Hangul shaper sees it.
#[derive(Clone, Copy)]
enum BeforeTone {
    /// The start of the input.
    Start,
    /// Jamo of a syllable that starts before the input.
    PartialSyllable,
    /// A syllable without a tone mark, which starts at this index of the shaped characters.
    Syllable(usize),
    /// Anything a tone mark does not attach to, a syllable with a tone mark included.
    Other,
}

/// The Hangul shaper's preprocessing, with each character's class for the mark sort that follows.
/// Jamo join into a mapped syllable. A syllable without a glyph, or one before a trailing jamo it
/// does not join, splits into mapped jamo.
///
/// `tone_has_advance` tells whether a tone mark has an advance in the font. One that does moves in
/// front of its syllable, and one without stays after it. A mapped dotted circle stands in for a missing
/// syllable. With `None`, tone marks stay where they are entered.
fn preprocess_hangul(
    chars: &[char],
    mapped: impl Fn(&char) -> bool,
    tone_has_advance: Option<&dyn Fn(char) -> bool>,
    reading: Reading,
) -> Vec<(char, u8)> {
    let shaped = reading == Reading::Shaped;
    let mut out = Vec::with_capacity(chars.len());
    let mut before = BeforeTone::Start;
    let mut next_has_tone = false;
    let mut rest = chars;
    while let Some((&ch, tail)) = rest.split_first() {
        let start = out.len();
        let used = push_hangul_syllable(rest, &mapped, &mut out);
        if used > 0 {
            rest = &rest[used..];
            before = if next_has_tone { BeforeTone::Other } else { BeforeTone::Syllable(start) };
            next_has_tone = false;
            continue;
        }
        rest = tail;
        let class = shaper_class(ch);
        let Some(has_advance) = tone_has_advance.filter(|_| matches!(ch, '\u{302e}' | '\u{302f}')) else {
            out.push((ch, class));
            let continues_syllable = is_vowel_jamo(ch) || is_trailing_jamo(ch);
            before = match before {
                BeforeTone::Start | BeforeTone::PartialSyllable if continues_syllable => BeforeTone::PartialSyllable,
                _ => BeforeTone::Other,
            };
            continue;
        };
        let circle = mapped(&DOTTED_CIRCLE).then_some((DOTTED_CIRCLE, 0));
        match before {
            // The tone mark of the syllable after it.
            _ if shaped && has_advance(ch) && starts_hangul_syllable(rest) => {
                out.push((ch, class));
                next_has_tone = true;
            }
            BeforeTone::Syllable(start) => out.insert(if has_advance(ch) { start } else { out.len() }, (ch, class)),
            _ if has_advance(ch) => {
                let complete = matches!(before, BeforeTone::PartialSyllable) || rest.first() == Some(&DOTTED_CIRCLE);
                out.push((ch, class));
                out.extend(circle.filter(|_| !(rest.is_empty() || shaped && complete)));
            }
            _ => {
                let complete = !matches!(before, BeforeTone::Other) || out.last().is_some_and(|&(ch, _)| ch == DOTTED_CIRCLE);
                out.extend(circle.filter(|_| !(shaped && complete)));
                out.push((ch, class));
            }
        }
        before = BeforeTone::Other;
    }
    out
}

/// Appends the shaped form of the Hangul syllable that `chars` starts with to `out`. Returns the
/// number of characters it takes, 0 when there is no syllable.
fn push_hangul_syllable(chars: &[char], mapped: &impl Fn(&char) -> bool, out: &mut Vec<(char, u8)>) -> usize {
    use unicode_normalization::char::{compose, decompose_canonical};
    match *chars {
        [l, v, ref after @ ..] if is_leading_jamo(l) && is_vowel_jamo(v) => {
            let t = after.first().copied().filter(|&ch| is_trailing_jamo(ch));
            let used = 2 + usize::from(t.is_some());
            let composed = compose(l, v).and_then(|lv| match t {
                Some(t) => compose(lv, t),
                None => Some(lv),
            });
            match composed.filter(mapped) {
                Some(s) => out.push((s, 0)),
                None => out.extend(chars[..used].iter().map(|&jamo| (jamo, 0))),
            }
            used
        }
        [s @ '\u{ac00}'..='\u{d7a3}', ref after @ ..] => {
            let has_glyph = mapped(&s);
            let lv = (u32::from(s) - 0xac00) % 28 == 0;
            let t = after.first().copied().filter(|&ch| lv && is_trailing_jamo(ch));
            if let Some(joined) = t.and_then(|t| compose(s, t)).filter(mapped) {
                out.push((joined, 0));
                return 2;
            }
            if !has_glyph || t.is_some() {
                let mut parts = Vec::new();
                decompose_canonical(s, |part| parts.push(part));
                if parts.iter().all(mapped) {
                    out.extend(parts.into_iter().chain(t.filter(|_| has_glyph)).map(|part| (part, 0)));
                    return 1 + usize::from(has_glyph);
                }
            }
            out.push((s, 0));
            1
        }
        _ => 0,
    }
}

/// Sorts runs of up to 32 marks by modified class, preserving the order of equal classes before
/// applying the Hebrew or Arabic shaper's reordering.
fn sort_marks(chars: &mut [(char, u8)], shaper: ShaperNormalization) {
    for run in chars.chunk_by_mut(|a, b| (a.1 == 0) == (b.1 == 0)) {
        if run.len() > 32 || run[0].1 == 0 {
            continue;
        }
        run.sort_by_key(|&(_, class)| class);
        match shaper {
            ShaperNormalization::Hebrew => {
                // Move meteg or a below mark before sheva or hiriq after patah or qamats.
                if let Some(i) = run.windows(3).position(|w| matches!((w[0].1, w[1].1, w[2].1), (20 | 21, 22 | 23, 25 | 220))) {
                    run.swap(i + 1, i + 2);
                }
            }
            ShaperNormalization::Arabic => reorder_arabic_marks(run),
            _ => {}
        }
    }
}

/// Moves leading modifier marks of each class to the front and assigns the classes used during
/// recomposition.
fn reorder_arabic_marks(run: &mut [(char, u8)]) {
    let mut start = 0;
    let mut i = 0;
    for (class, moved_class) in [(220, 25), (230, 26)] {
        i += run[i..].iter().take_while(|&&(_, current)| current < class).count();
        let count = run[i..]
            .iter()
            .take_while(|&&(ch, current)| {
                current == class
                    && matches!(
                        u32::from(ch),
                        0x0654 | 0x0655 | 0x0658 | 0x06dc | 0x06e3 | 0x06e7 | 0x06e8 | 0x08ca | 0x08cb | 0x08cd | 0x08ce | 0x08cf | 0x08d3 | 0x08f3
                    )
            })
            .count();
        if count == 0 {
            continue;
        }
        run[start..i + count].rotate_right(count);
        for (_, class) in &mut run[start..start + count] {
            *class = moved_class;
        }
        start += count;
        i += count;
    }
}

/// Joins each unblocked mark to the preceding starter when `compose` gives a composite for
/// the pair.
fn compose_marks(chars: Vec<(char, u8)>, compose: impl Fn(char, char) -> Option<char>) -> Vec<char> {
    use unicode_normalization::char::is_combining_mark;
    let mut out = Vec::<(char, u8)>::with_capacity(chars.len());
    let mut starter = 0;
    for (ch, class) in chars {
        let unblocked = out.last().is_some_and(|last| out.len() - 1 == starter || last.1 < class);
        if is_combining_mark(ch)
            && unblocked
            && let Some(composite) = compose(out[starter].0, ch)
        {
            out[starter] = (composite, shaper_class(composite));
            continue;
        }
        out.push((ch, class));
        if class == 0 {
            starter = out.len() - 1;
        }
    }
    out.into_iter().map(|(ch, _)| ch).collect()
}

/// Rejects a substitution input that the shaper changes before substitution. The error suggests the
/// changed characters when `fits` accepts them as an input of the same kind of rule and the shaper
/// keeps them, and otherwise asks for other mapped glyphs.
fn check_normalization(
    letters: &Letters,
    sequence: &str,
    hebrew_mark_positioning: bool,
    tone_has_advance: Option<&dyn Fn(char) -> bool>,
    fits: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let composition = |text: &str, reading| mapped_composition(letters, text, hebrew_mark_positioning, tone_has_advance, reading);
    let kept = |text: &str| composition(text, Reading::Shaped).is_none();
    if kept(sequence) {
        return Ok(());
    }
    match composition(sequence, Reading::Typed).filter(|typed| fits(typed) && kept(typed)) {
        Some(typed) => Err(format!("Use the normalized characters in the substitution or change the mapped glyphs.\n{typed}")),
        None => Err(format!("Change the mapped glyphs so the shaper keeps the characters of the substitution.\n{sequence}")),
    }
}

/// The number of characters a ligature of `input` stands for in text: its grapheme clusters, the
/// units the caret moves between.
fn components(input: &str) -> usize {
    let mut count = 0;
    let mut at = 0;
    while at < input.len() {
        let next = vectorcraft_text::edit::next_cluster(input, at);
        at = if next > at { next } else { input.len() };
        count += 1;
    }
    count
}

/// Ligature rules grouped by their first character, each group in the order the font tries them.
type LigaturesByFirst<'a> = BTreeMap<char, Vec<(&'a [char], char)>>;

/// Groups `rules` by first character, longer inputs first within a group.
fn ligatures_by_first(rules: &BTreeMap<Vec<char>, char>) -> LigaturesByFirst<'_> {
    let mut sets = LigaturesByFirst::new();
    for (input, &output) in rules {
        if let Some(&first) = input.first() {
            sets.entry(first).or_default().push((input, output));
        }
    }
    for set in sets.values_mut() {
        set.sort_by_key(|(input, _)| std::cmp::Reverse(input.len()));
    }
    sets
}

/// Whether the text belongs to a single script run.
fn fits_script_run(text: &str) -> bool {
    script_runs(text, 0..text.len(), false).len() == 1
}

/// Whether the text belongs to a single script run and text direction.
fn fits_script_and_direction(text: &str) -> bool {
    fits_script_run(text) && unicode_bidi::BidiInfo::new(text, None).levels.windows(2).all(|levels| levels[0] == levels[1])
}

/// Whether contextual rules support the script of every character in `input`.
fn fits_contextual_scripts(input: &str) -> bool {
    input.chars().all(|ch| {
        matches!(ch.script(), WritingSystem::Latin | WritingSystem::Greek | WritingSystem::Cyrillic | WritingSystem::Hangul | WritingSystem::Common)
            && !matches!(u32::from(ch), 0x1100..=0x11ff | 0xa960..=0xa97f | 0xd7b0..=0xd7ff)
    })
}

fn record_caret_source(sources: &mut BTreeMap<usize, String>, count: usize, source: &str) {
    if sources.get(&count).is_none_or(|current| source.chars().count() < current.chars().count()) {
        sources.insert(count, source.into());
    }
}

fn caret_count_conflict(sources: BTreeMap<usize, String>) -> String {
    format!(
        "Substitute ligatures with different numbers of characters to separate glyphs before setting carets.\n{}",
        sources.into_values().collect::<Vec<_>>().join(", ")
    )
}

/// Records the shortest source in one script run for each character count of a fraction. Each input
/// glyph can come from a typed character or a ligature. Also counts alternates of either when
/// `allow_input_alternates` is true, because `salt` can apply before the fraction.
/// Stops at the first conflicting count. All fractions and caret entries in one `Features::apply`
/// call share a budget of 4,096 candidate sources. Cached results for the same input and alternate
/// mode use no budget.
fn fraction_caret_counts(
    input: &[char],
    plan: &Plan,
    allow_input_alternates: bool,
    known_sources: &BTreeMap<usize, String>,
    candidates_left: &mut usize,
) -> Result<BTreeMap<usize, String>, String> {
    let choices: Vec<Vec<_>> = input
        .iter()
        .map(|glyph| {
            let alternate_sources = plan
                .alternates
                .iter()
                .filter(|(_, alternates)| allow_input_alternates && alternates.contains(glyph))
                .map(|(base, _)| std::slice::from_ref(base));
            std::iter::once(std::slice::from_ref(glyph))
                .chain(alternate_sources)
                .chain(plan.ligatures.iter().filter_map(|(source, target)| {
                    (*target == *glyph || (allow_input_alternates && plan.alternates.get(target).is_some_and(|alts| alts.contains(glyph))))
                        .then_some(source.as_slice())
                }))
                .collect()
        })
        .collect();
    let expansion_count = choices.iter().fold(1_usize, |total, options| total.saturating_mul(options.len()));

    let known_count = known_sources.keys().next().copied();
    let mut counts = BTreeMap::new();
    let mut source = Vec::new();
    for mut expansion in 0..expansion_count {
        *candidates_left =
            candidates_left.checked_sub(1).ok_or("Use fewer overlapping ligatures or alternates when setting carets for fractions.")?;
        source.clear();
        for options in &choices {
            let characters = options[expansion % options.len()];
            expansion /= options.len();
            source.extend_from_slice(characters);
        }
        let text: String = source.iter().collect();
        if !fits_script_run(&text) {
            continue;
        }
        let count = components(&text);
        record_caret_source(&mut counts, count, &text);
        if counts.len() > 1 || known_count.is_some_and(|known| known != count) {
            let mut sources = known_sources.clone();
            for (count, source) in counts {
                record_caret_source(&mut sources, count, &source);
            }
            return Err(caret_count_conflict(sources));
        }
    }
    Ok(counts)
}

impl Features {
    /// Moves a color layer of `character`. False when the order stays the same.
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

    /// Each character with color layers, and its layers in the order of the rule.
    pub fn color_layer_rows(&self) -> impl Iterator<Item = (char, Vec<&str>)> {
        rules(&self.layers).unwrap_or_default().into_iter().filter_map(|(base, layers)| {
            let mut chars = base.chars();
            let ch = chars.next()?;
            chars.next().is_none().then(|| (ch, layers.split('+').collect()))
        })
    }

    /// The solid colors of the color layers, each with its hexadecimal code.
    pub fn layer_colors(&self) -> Vec<(String, [u8; 3])> {
        let colors: std::collections::BTreeSet<_> = rules(&self.layers)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|(_, layers)| layers.split('+'))
            .filter_map(|layer| parse_color(layer.split_once('#')?.1))
            .collect();
        colors.into_iter().map(|[r, g, b]| (format!("{r:02X}{g:02X}{b:02X}"), [r, g, b])).collect()
    }

    /// The OpenType features that a preview can turn on.
    pub fn preview_tags() -> impl Iterator<Item = String> {
        ["smcp", "frac", "calt"].into_iter().map(str::to_string).chain((1..=20).map(|i| format!("ss{i:02}")))
    }

    /// Checks the settings against `letters` and fills in its plan and composed glyphs.
    pub fn apply(&self, letters: &mut Letters) -> Result<(), String> {
        self.apply_features(letters, true, true)
    }

    /// Checks saved settings before the artwork is collected, so outlines may still be empty.
    pub fn validate_draft(&self, letters: &mut Letters, auto_space: bool) -> Result<(), String> {
        self.apply_features(letters, false, !auto_space)
    }

    /// `only` limits the weight master checks to the rules of that character.
    pub fn check_composed_metrics(&self, only: Option<char>) -> Result<(), String> {
        let composed = crate::components::targets(&self.components)?;
        if let Some(ch) = self.glyph_metrics.keys().find(|ch| composed.contains(ch)) {
            return Err(format!("Set glyph metrics on the first component instead of the composed glyph.\n{ch}"));
        }
        if composed.is_empty() || self.glyph_metrics.is_empty() || self.true_type_bearings == Some(false) {
            return Ok(());
        }
        let families = match only {
            Some(ch) => self.character_masters(ch)?.map(|masters| (ch, masters)).into_iter().collect(),
            None => self.metric_masters()?,
        };
        let families = families.into_iter().map(|(base, masters)| std::iter::once(base).chain(masters).collect()).collect();
        match self.composed_metric_masters(&composed, families).first() {
            Some(ch) => Err(format!("Draw the weight masters of a glyph with custom metrics instead of composing them.\n{ch}")),
            None => Ok(()),
        }
    }

    /// The first composed glyph of each weight family whose drawn glyphs have custom metrics. Custom bearings measure
    /// the drawn weight masters together before components are joined. Metrics on a composed glyph are an error of their own.
    pub fn composed_metric_masters(&self, composed: &BTreeSet<char>, families: Vec<Vec<char>>) -> Vec<char> {
        if self.true_type_bearings == Some(false) {
            return Vec::new();
        }
        families
            .into_iter()
            .filter(|family| family.iter().any(|ch| self.glyph_metrics.contains_key(ch) && !composed.contains(ch)))
            .filter_map(|family| family.into_iter().find(|ch| composed.contains(ch)))
            .collect()
    }

    fn component_plan(
        &self,
        letters: &mut Letters,
        sample: Option<&str>,
        build: bool,
        placement: &dyn Fn(char) -> i32,
    ) -> Result<crate::components::Anchors, String> {
        let anchors = crate::components::apply(letters, &self.components, &self.base_anchors, &self.mark_anchors, sample, build, placement)?;
        anchors.validate_export()?;
        if let Some((ch, _)) = self.glyph_metrics.iter().find(|(ch, metric)| anchors.attaches(**ch) && metric.advance != 0) {
            return Err(format!("Use an advance of 0 for a positioned combining mark.\n{ch}"));
        }
        if let Some((ch, _)) = self.glyph_metrics.iter().find(|(ch, metric)| metric.advance != 0 && anchors.needs_zero_advance(**ch)) {
            return Err(format!("Use an advance of 0 for a combining mark in a font that positions marks.\n{ch}"));
        }
        Ok(anchors)
    }

    /// Check the preview settings, the italic angle and the metadata, which need no glyph mapping.
    fn validate_variation_values(&self) -> Result<(), String> {
        let mut variation_pairs = BTreeSet::new();
        for sequence in &self.variation_sequences {
            if !craft_font_cmap::is_variation_selector(sequence.selector) || craft_font_cmap::is_variation_selector(sequence.base) {
                return Err(format!(
                    "Use a base character and a Unicode variation selector.\n{} U+{:04X}",
                    sequence.base,
                    u32::from(sequence.selector)
                ));
            }
            if !variation_pairs.insert((sequence.base, sequence.selector)) {
                return Err(format!("Duplicate Unicode variation sequence.\n{} U+{:04X}", sequence.base, u32::from(sequence.selector)));
            }
        }
        Ok(())
    }

    /// Checks the settings that need no glyphs.
    pub fn validate_values(&self) -> Result<(), String> {
        self.validate_variation_values()?;
        if !(400..=900).contains(&self.preview_weight) || self.preview_alternate > 32 {
            return Err("Use a preview weight from 400 to 900 and an alternate index from 0 to 32.".into());
        }
        if !(75..=100).contains(&self.preview_width) || !(-12..=0).contains(&self.preview_slant) || (self.slant_axis && self.style.italic()) {
            return Err("Use a preview width from 75 to 100 and a slant from -12 to 0. Start a slant axis with upright outlines.".into());
        }
        let tags: std::collections::BTreeSet<_> = Self::preview_tags().collect();
        let previews: std::collections::BTreeSet<_> = self.preview_features.iter().collect();
        if previews.len() != self.preview_features.len() || previews.into_iter().any(|tag| !tags.contains(tag)) {
            return Err("Choose distinct OpenType preview tags.".into());
        }
        if !(-45..=45).contains(&self.italic_angle) || (!self.style.italic() && self.italic_angle != 0) {
            return Err("Use an angle from -45 to 45 degrees for italic styles.".into());
        }
        self.check_optical_values()?;
        self.vertical_writing.validate()?;
        self.kerning_classes.check()?;
        self.metadata.validate()
    }

    /// Checks that the variation sequences use mapped characters (`nominal`) and named glyphs (`named`).
    pub fn check_variation_mappings(&self, nominal: impl Fn(char) -> bool, named: impl Fn(&str) -> bool) -> Result<(), String> {
        self.validate_variation_values()?;
        for sequence in &self.variation_sequences {
            match &sequence.glyph {
                Some(name) if !named(name) => {
                    return Err(format!("Map the variation sequence to an existing named glyph.\n{name}"));
                }
                None if !nominal(sequence.base) && !matches!(sequence.base, ' ' | '\u{a0}') => {
                    return Err(format!("Map a nominal glyph before declaring a default variation sequence.\n{}", sequence.base));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The vertical writing settings when they are on and every character with vertical metrics has a glyph.
    fn planned_vertical_writing(&self, letters: &Letters) -> Result<Option<VerticalWriting>, String> {
        if !self.vertical_writing.enabled {
            return Ok(None);
        }
        if let Some(ch) = self.vertical_writing.glyph_metrics.keys().find(|ch| !letters.contains_key(ch)) {
            return Err(format!("Map each character with vertical metrics to a glyph.\n{ch}"));
        }
        Ok(Some(self.vertical_writing.clone()))
    }

    fn apply_features(&self, letters: &mut Letters, build: bool, check_horizontal: bool) -> Result<(), String> {
        self.validate_values()?;
        let glyph = |s: &str| -> Result<char, String> {
            one_char(s).filter(|c| letters.contains_key(c)).ok_or_else(|| format!("Use one mapped character.\n{s}"))
        };
        self.font_metrics.validate(letters.baseline)?;
        let mut plan = Plan { font_metrics: self.font_metrics, gradient_sources: letters.plan.gradient_sources.clone(), ..Default::default() };
        plan.metadata.clone_from(&self.metadata);
        plan.kerning_classes.clone_from(&self.kerning_classes);
        plan.vertical_writing = self.planned_vertical_writing(letters)?;
        self.check_variation_mappings(|ch| letters.contains_key(&ch), |name| letters.named_glyphs.contains_key(name))?;
        plan.variation_sequences.clone_from(&self.variation_sequences);
        // The exported GPOS lists its `mark` feature under DFLT and every positioned script, so the
        // shaper finds it for Hebrew text whenever the font positions marks.
        let marks_positioned = crate::components::anchors_position_marks(letters, &self.base_anchors, &self.mark_anchors);
        let all_mapped = |input: &str| input.chars().all(|ch| letters.contains_key(&ch));
        let has_advance = |ch: char| match self.glyph_metrics.get(&ch) {
            Some(metric) => metric.advance > 0,
            None => letters.get(&ch).is_some_and(|(_, advance)| *advance > 0),
        };
        for (seq, dst) in rules(&self.ligatures)? {
            let chars: Vec<_> = seq.chars().collect();
            if !(2..=32).contains(&chars.len()) {
                return Err("Use 2 to 32 characters per ligature.".into());
            }
            check_normalization(letters, seq, marks_positioned, Some(&has_advance), |input| {
                (2..=32).contains(&input.chars().count()) && all_mapped(input) && fits_script_and_direction(input)
            })?;
            if !fits_script_and_direction(seq) {
                return Err(format!("Keep each ligature in one script and text direction.\n{seq}"));
            }
            if !all_mapped(seq) || plan.ligatures.insert(chars, glyph(dst)?).is_some() {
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
                let invalid = "Enter color layers as A=B#FF0000+C@gradient.";
                if let Some(source) = part.strip_suffix("@gradient") {
                    let source = glyph(source)?;
                    if let Some(paint) = plan.gradient_sources.get(&source) {
                        let color = crate::gradients::colors(paint).next().ok_or("A gradient layer needs color stops.")?;
                        plan.gradient_layers.insert((base, layers.len()), paint.clone());
                        layers.push((source, color));
                    } else if build {
                        return Err(format!("Draw a gradient on the layer artboard.\n{source}"));
                    } else {
                        layers.push((source, [0, 0, 0]));
                    }
                } else {
                    let (layer, hex) = part.split_once('#').ok_or(invalid)?;
                    layers.push((glyph(layer)?, parse_color(hex).ok_or(invalid)?));
                }
            }
            if plan.layers.insert(base, layers).is_some() {
                return Err("Enter one color layer list per character.".into());
            }
        }
        plan.masters = self.heavy_masters(&glyph, None)?;
        if self.palettes.len() > 15 || self.preview_palette > self.palettes.len() || (!self.palettes.is_empty() && plan.layers.is_empty()) {
            return Err("Use at most 15 extra palettes with color layers and select an existing palette.".into());
        }
        let colors: std::collections::BTreeSet<_> =
            plan.layers.values().flatten().map(|(_, rgb)| *rgb).chain(plan.gradient_layers.values().flat_map(crate::gradients::colors)).collect();
        // The colors of a gradient that a preview fills in are not known yet.
        let any_color = if build {
            crate::gradients::sources(&self.layers)?.into_iter().any(|source| letters.stands_in(source))
        } else {
            self.layers.contains("@gradient")
        };
        for palette in &self.palettes {
            let mut replacements = BTreeMap::new();
            for (key, &rgb) in palette {
                let source =
                    parse_color(key).filter(|c| any_color || colors.contains(c)).ok_or("Use a color from the glyph layers in the palette.")?;
                if replacements.insert(source, rgb).is_some() {
                    return Err("Enter each source color once per palette.".into());
                }
            }
            plan.palettes.push(replacements);
        }
        if self.style.bold() && !plan.masters.is_empty() {
            return Err("Use a regular or italic base for variable weights.".into());
        }
        if self.weight_instances.len() > masters::MAX_INSTANCES || (!self.weight_instances.is_empty() && plan.masters.is_empty()) {
            return Err("Use up to 20 named instances with variable weight masters.".into());
        }
        let mut labels = BTreeSet::new();
        for (&weight, label) in &self.weight_instances {
            if masters::misnames_upright(self.style, label) {
                return Err("Use upright names for upright weight instances.".into());
            }
            if !(401..=900).contains(&weight) || !masters::takes_instance_name(self.style, label, &mut labels) {
                return Err("Give each weight from 401 to 900 a distinct style name using letters, numbers, spaces or hyphens.".into());
            }
        }
        self.check_location_instances(!plan.masters.is_empty(), &mut labels)?;
        plan.style = self.style;
        plan.italic_angle = self.italic_angle;
        plan.weight_instances.clone_from(&self.weight_instances);
        plan.location_instances.clone_from(&self.location_instances);
        plan.intermediate_masters = self.intermediate_master_rules(&plan.masters, &glyph, None)?;
        plan.optical_masters = self.optical_master_rules(&plan.masters, &glyph, None)?;
        plan.optical = self.optical_range();
        // A stand-in matches the contours and anchors of no other glyph, so a preview leaves out the masters of its family.
        let incomplete = |plan: &Plan, ch: char| std::iter::once(ch).chain(plan.weight_sources(ch)).any(|ch| letters.stands_in(ch));
        for ch in plan.family_bases() {
            if incomplete(&plan, ch) {
                plan.drop_weight_sources(ch, |_| false);
            }
        }
        plan.drop_unused_axes();
        plan.width_axis = self.width_axis;
        plan.slant_axis = self.slant_axis;
        plan.svg_glyphs = self.svg_glyphs;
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
        if self.vertical_writing.enabled {
            add_replacements(Tag::new(b"vert"), &self.vertical_writing.substitutes)?;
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
            // A tone mark after the last syllable can belong to the next syllable of the text, so the
            // rule still applies and keeps the tone mark where it is entered.
            check_normalization(letters, input, marks_positioned, None, |normalized| {
                normalized.chars().count() == 3
                    && normalized.chars().nth(1) == Some(base)
                    && fits_contextual_scripts(normalized)
                    && all_mapped(normalized)
                    && fits_script_and_direction(normalized)
            })?;
            if !fits_contextual_scripts(input) {
                return Err("Use unmixed Latin, Greek, Cyrillic or composed Hangul characters in contextual rules.".into());
            }
            if !all_mapped(input)
                || replacement == base
                || !fits_script_and_direction(input)
                || plan.contextual.insert((before, base, after), replacement).is_some()
            {
                return Err("Use distinct contextual rules and mapped glyphs in one script.".into());
            }
        }
        let caret_rules = rules(&self.ligature_carets)?;
        let mut fraction_counts = BTreeMap::new();
        let mut fraction_candidates_left = 4096;
        for (output, positions) in caret_rules {
            let ligature = glyph(output)?;
            // Walk the single-glyph lookups in reverse GSUB order. Each lookup can be skipped
            // or replace a glyph once, so collect its inputs before adding them to the set.
            let mut outputs = BTreeSet::from([ligature]);
            for substitutions in plan.replacements.values().rev() {
                let inputs: Vec<_> = substitutions.iter().filter_map(|(&input, target)| outputs.contains(target).then_some(input)).collect();
                outputs.extend(inputs);
            }
            // A contextual rule counts whether or not its neighbors can occur around the glyph, so a
            // rule whose context never forms can still make the counts conflict.
            let inputs: Vec<_> = plan.contextual.iter().filter_map(|(&(_, input, _), target)| outputs.contains(target).then_some(input)).collect();
            outputs.extend(inputs);
            let matches_output = |target: &char| outputs.contains(target);
            let matches_alternate_output = |target: &char| plan.alternates.get(target).is_some_and(|alts| alts.iter().any(matches_output));
            let mut sources = BTreeMap::new();
            for (input, _) in plan.ligatures.iter().filter(|&(_, target)| matches_output(target) || matches_alternate_output(target)) {
                let source: String = input.iter().collect();
                record_caret_source(&mut sources, components(&source), &source);
            }
            for (input, target) in &plan.fractions {
                if sources.len() > 1 {
                    break;
                }
                // In most runs salt applies before frac in lookup order. Shapers that split GSUB into
                // stages, such as the Arabic and Indic shapers, apply frac in an earlier stage than
                // salt, so salt can then replace the fraction output. Both orders count here.
                // An output path through salt leaves no alternate step for the inputs. When the
                // output also reaches the caret glyph without salt, the expanded inputs cover both paths.
                let allow_input_alternates = matches_output(target);
                if !allow_input_alternates && !matches_alternate_output(target) {
                    continue;
                }
                let totals: &BTreeMap<_, _> = match fraction_counts.entry((input, allow_input_alternates)) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(fraction_caret_counts(input, &plan, allow_input_alternates, &sources, &mut fraction_candidates_left)?)
                    }
                };
                for (&count, source) in totals {
                    record_caret_source(&mut sources, count, source);
                }
            }
            let Some(&count) = sources.keys().next() else {
                return Err(format!("Set carets on the output glyph of a ligature.\n{output}"));
            };
            if sources.len() > 1 {
                return Err(caret_count_conflict(sources));
            }
            if count < 2 {
                return Err(format!("Set carets only on ligatures of two or more characters.\n{output}"));
            }
            let mut carets = Vec::new();
            for position in positions.split('+') {
                let value = position.trim().parse::<i16>().ok().filter(|&x| x > 0);
                let Some(value) = value.filter(|&x| carets.last().is_none_or(|&last| x > last)) else {
                    return Err(format!("Enter increasing whole numbers of font units between 0 and the glyph advance.\n{output}={positions}"));
                };
                carets.push(value);
            }
            if carets.len() != count - 1 {
                return Err(format!("Enter one caret position fewer than the characters the ligature stands for.\n{output}={positions}"));
            }
            if plan.ligature_carets.insert(ligature, carets).is_some() {
                return Err(format!("Enter one caret list per ligature glyph.\n{output}"));
            }
        }
        // A stand-in can be narrower than the ligature the carets are for.
        plan.ligature_carets.retain(|&ch, _| !letters.stands_in(ch));
        self.validate_metrics(letters)?;
        self.check_composed_metrics(None)?;
        for (&ch, metric) in &self.glyph_metrics {
            // Saving settings checks the artboard mapping before any outlines are collected.
            if letters[&ch].0.is_empty() {
                continue;
            }
            // A stand-in can be wider than the drawing the bearing is for. One that does not fit there keeps its place.
            if letters.stands_in(ch) && self.check_bearing(letters, ch).is_err() {
                continue;
            }
            let placement = self.bearing_placement(letters, ch, metric, plan.weight_sources(ch))?;
            plan.bearing_placements.insert(ch, placement);
        }
        self.apply_advances(letters);
        // Components use their sources as placed in the font, after custom metrics.
        plan.anchors = self.component_plan(letters, None, build, &|ch| plan.bearing_offset(ch))?;
        if plan.anchors.positions_marks() && (plan.width_axis || plan.slant_axis) {
            return Err("Turn off the width and slant axes to position combining marks.".into());
        }
        // A custom bearing moves the outline and its anchors by an offset known only once the outline is drawn.
        // A composed glyph moves with its first component.
        let first_source = crate::components::first_sources(&self.components)?;
        let placed = |ch: char| {
            let source = first_source(ch);
            !self.glyph_metrics.contains_key(&source) || plan.bearing_placements.contains_key(&source)
        };
        for base in plan.family_bases() {
            for master in plan.weight_sources(base) {
                if build && letters[&base].1 > 0 && letters[&master].1 == 0 {
                    return Err(format!("Use a weight master with an advance for a spacing glyph.\n{base}={master}"));
                }
                // The shaper puts a tone mark with an advance in front of its syllable or dotted circle
                // and one without after it, so a mark that gains an advance can change place at that weight.
                let shaped_with = |input: &[char], advance: bool| {
                    let tone_has_advance = |ch: char| if ch == base { advance } else { letters[&ch].1 > 0 };
                    mapped_composition(letters, &String::from_iter(input), marks_positioned, Some(&tone_has_advance), Reading::Typed)
                };
                if build
                    && matches!(base, '\u{302e}' | '\u{302f}')
                    && letters[&base].1 == 0
                    && letters[&master].1 > 0
                    && plan.ligatures.keys().any(|input| input.contains(&base) && shaped_with(input, false) != shaped_with(input, true))
                {
                    return Err(format!(
                        "Give the weight masters of a tone mark in a ligature an advance of 0, as the tone mark has.\n{base}={master}"
                    ));
                }
                plan.anchors.check_weight_anchors(base, master, check_horizontal && placed(base) && placed(master))?;
            }
        }
        letters.plan = plan;
        Ok(())
    }

    fn bearing_placement(
        &self,
        letters: &Letters,
        ch: char,
        metric: &GlyphMetrics,
        masters: impl Iterator<Item = char>,
    ) -> Result<BearingPlacement, String> {
        let reference = self.bearing_reference(letters, ch, masters)?;
        Ok(BearingPlacement {
            offset: i32::from(metric.left_bearing) - i32::from(reference),
            point_bearing: (self.true_type_bearings != Some(false)).then_some(metric.left_bearing),
        })
    }

    /// How far export moves `ch` to its custom bearing, measured with the weight masters in `letters`' plan that
    /// `usable` accepts. `None` when the glyph has no custom metrics or does not convert.
    pub fn custom_offset(&self, letters: &Letters, ch: char, usable: impl Fn(char) -> bool) -> Option<i32> {
        let metric = self.glyph_metrics.get(&ch)?;
        let masters = letters.plan.weight_sources(ch).filter(|&master| usable(master));
        self.bearing_placement(letters, ch, metric, masters).ok().map(|placement| placement.offset)
    }

    /// Converts `ch` at its custom bearing as TrueType export does, together with the weight masters in `letters`'
    /// plan. Masters that do not convert with the glyph are left to the master comparison.
    pub fn check_bearing(&self, letters: &mut Letters, ch: char) -> Result<(), String> {
        let Some(metric) = self.glyph_metrics.get(&ch) else { return Ok(()) };
        if base_outline(letters, ch).is_err() {
            letters.plan.drop_weight_sources(ch, |_| false);
        }
        let placement = self.bearing_placement(letters, ch, metric, letters.plan.weight_sources(ch))?;
        letters.plan.bearing_placements.insert(ch, placement);
        let placed = base_outline(letters, ch).map(drop);
        letters.plan.bearing_placements.remove(&ch);
        placed
    }

    fn validate_metrics(&self, letters: &Letters) -> Result<(), String> {
        for (&character, metric) in &self.glyph_metrics {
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

    /// The weight masters of each regular glyph: the heavy one, then the intermediate ones by weight.
    pub fn metric_masters(&self) -> Result<BTreeMap<char, Vec<char>>, String> {
        self.parse_metric_masters(false)
    }

    /// The weight masters of `ch` alone, checked as [`Self::metric_masters`] checks every rule:
    /// rules for other characters are not checked beyond their input=output form.
    pub fn character_masters(&self, ch: char) -> Result<Option<Vec<char>>, String> {
        Ok(self.checked_metric_masters(Some(ch))?.remove(&ch))
    }

    /// The heavy master of each regular glyph: one character at each end of a rule, a master
    /// different from its base, and one rule per base. `only` limits the checks to rules whose
    /// input is that character.
    fn heavy_masters(&self, glyph: &impl Fn(&str) -> Result<char, String>, only: Option<char>) -> Result<BTreeMap<char, char>, String> {
        let mut masters = BTreeMap::new();
        for (src, dst) in rules(&self.weight_masters)? {
            if only.is_some_and(|ch| one_char(src) != Some(ch)) {
                continue;
            }
            let (base, master) = (glyph(src)?, glyph(dst)?);
            if base == master || masters.insert(base, master).is_some() {
                return Err("Map each regular glyph to one different heavy glyph.".into());
            }
        }
        Ok(masters)
    }

    /// The drawings at each intermediate weight, each for a base that has a heavy master in
    /// `masters`, different from that base, and one per base and weight. `only` limits the
    /// checks to rules whose input is that character and to the weights that have one.
    fn intermediate_master_rules(
        &self,
        masters: &BTreeMap<char, char>,
        glyph: &impl Fn(&str) -> Result<char, String>,
        only: Option<char>,
    ) -> Result<BTreeMap<char, BTreeMap<u16, char>>, String> {
        let mut positions = 0;
        let mut intermediates: BTreeMap<char, BTreeMap<u16, char>> = BTreeMap::new();
        for (&weight, text) in &self.intermediate_masters {
            let checked: Vec<_> = rules(text)?.into_iter().filter(|(src, _)| only.is_none_or(|ch| one_char(src) == Some(ch))).collect();
            if only.is_some() && checked.is_empty() {
                continue;
            }
            positions += 1;
            if positions > 8 {
                return Err("Use at most eight intermediate weight positions.".into());
            }
            if !(401..900).contains(&weight) || text.trim().is_empty() {
                return Err("Enter master rules at intermediate weights from 401 to 899.".into());
            }
            for (src, dst) in checked {
                let (base, master) = (glyph(src)?, glyph(dst)?);
                if base == master || !masters.contains_key(&base) || intermediates.entry(base).or_default().insert(weight, master).is_some() {
                    return Err("Map a glyph with a heavy master to one different drawing at each intermediate weight.".into());
                }
            }
        }
        Ok(intermediates)
    }

    /// Every rule gets the checks export makes on the rules themselves; export checks the
    /// glyph mapping in `apply`.
    fn checked_metric_masters(&self, only: Option<char>) -> Result<BTreeMap<char, Vec<char>>, String> {
        let glyph = |s: &str| one_char(s).ok_or_else(|| format!("Use one mapped character.\n{s}"));
        let heavy = self.heavy_masters(&glyph, only)?;
        let intermediates = self.intermediate_master_rules(&heavy, &glyph, only)?;
        let optical = self.optical_master_rules(&heavy, &glyph, only)?;
        let mut families: BTreeMap<char, Vec<char>> = heavy
            .into_iter()
            .map(|(base, master)| {
                let middle = intermediates.get(&base).into_iter().flat_map(BTreeMap::values).copied();
                (base, std::iter::once(master).chain(middle).collect())
            })
            .collect();
        for (base, drawings) in optical {
            families.entry(base).or_default().extend(drawings.into_values());
        }
        Ok(families)
    }

    fn parse_metric_masters(&self, allow_incomplete: bool) -> Result<BTreeMap<char, Vec<char>>, String> {
        if !allow_incomplete {
            return self.checked_metric_masters(None);
        }
        let mut masters = BTreeMap::new();
        for (base, heavy) in parse_rules(&self.weight_masters, allow_incomplete)? {
            if let (Some(base), Some(heavy)) = (one_char(base), one_char(heavy)) {
                masters.insert(base, vec![heavy]);
            }
        }
        for text in self.intermediate_masters.values() {
            for (base, intermediate) in parse_rules(text, allow_incomplete)? {
                if let (Some(base), Some(intermediate)) = (one_char(base), one_char(intermediate))
                    && let Some(sources) = masters.get_mut(&base)
                {
                    sources.push(intermediate);
                }
            }
        }
        self.add_optical_families(&mut masters, allow_incomplete)?;
        Ok(masters)
    }

    /// Resolve the saved links against the current drawing and numeric metrics. Keep the previous
    /// values on any error, including a missing source, cycle or an out-of-range result.
    pub fn updated_linked_metrics(&self, letters: &Letters) -> Result<BTreeMap<char, GlyphMetrics>, String> {
        use craft_font_metrics::{Error, Link, Links, Metric, Spacing, resolve};
        let anchors = crate::components::entered_anchors(&self.base_anchors, &self.mark_anchors);
        let links: BTreeMap<String, Links> = self.glyph_metric_links.iter().map(|(ch, links)| (ch.to_string(), links.clone())).collect();
        let mut needed: BTreeSet<String> = links.keys().cloned().collect();
        for link in links.values().flat_map(|links| [&links.advance, &links.left, &links.right]).flatten() {
            needed.insert(link.glyph.clone());
        }
        let composed = crate::components::targets(&self.components)?;
        let mut measured = BTreeMap::new();
        for glyph in needed {
            let ch = one_char(&glyph).ok_or_else(|| format!("Use one mapped character for a metric link.\n{glyph}"))?;
            if composed.contains(&ch) {
                return Err(format!("Link the metrics of drawn glyphs or the first component instead.\n{ch}"));
            }
            let (path, advance) = letters.get(&ch).ok_or_else(|| format!("Link a mapped glyph.\n{ch}"))?;
            if path.is_empty() {
                return Err(format!("Draw the glyph before linking its metrics.\n{ch}"));
            }
            let (min, max) = if self.true_type_bearings == Some(false) {
                let bounds = crate::formats::cubic_bounds(path)?;
                (bounds.x_min, bounds.x_max)
            } else {
                let masters = self.character_masters(ch)?;
                let outline = Self::true_type_metric_outline(letters, ch, masters.into_iter().flatten())?;
                (outline.bbox.x_min, outline.bbox.x_max)
            };
            // An attached mark without custom metrics exports with an advance of zero.
            let default_advance = if anchors.attaches(ch) { 0 } else { *advance };
            let (advance, left) = self.glyph_metrics.get(&ch).map_or((default_advance, min), |metric| (metric.advance, metric.left_bearing));
            let advance = i32::from(advance);
            let left = i32::from(left);
            let width = i32::from(max) - i32::from(min);
            measured.insert(glyph, Spacing { advance, left, right: advance - left - width });
        }
        // A link of one bearing keeps the other bearing and changes the advance. The advance of a positioned mark has to
        // stay 0, so it is linked to a spacing of zeros, whose name is no character, and the other bearing changes.
        const ZERO: &str = "zero advance";
        let mut fixed = links.clone();
        for (name, own) in &mut fixed {
            let one_side = own.advance.is_none() && own.left.is_some() != own.right.is_some();
            if one_side && one_char(name).is_some_and(|ch| anchors.needs_zero_advance(ch)) {
                own.advance = Some(Link::new(ZERO, Metric::Advance));
                measured.insert(ZERO.to_owned(), Spacing { advance: 0, left: 0, right: 0 });
            }
        }
        let resolved = loop {
            let resolved = resolve(&measured, &fixed);
            if !matches!(resolved, Err(Error::Cycle(..))) {
                break resolved;
            }
            // The linked bearing of a mark can follow its other bearing. The saved links of that mark read the other one as
            // measured, and export then refuses an advance that does not come out as 0. Every other mark keeps its advance.
            let follows_itself = |(name, own): &(&String, &Links)| {
                let kept = if own.left.is_some() { Metric::Right } else { Metric::Left };
                own.advance.as_ref().is_some_and(|link| link.glyph == ZERO) && depends_on_itself(&fixed, (name.as_str(), kept))
            };
            let cyclic: Vec<String> = fixed.iter().filter(follows_itself).map(|(name, _)| name.clone()).collect();
            if cyclic.is_empty() {
                break resolved;
            }
            for name in cyclic {
                if let Some(own) = fixed.get_mut(&name) {
                    own.advance = None;
                }
            }
        };
        let resolved = resolved.map_err(|error| error.to_string())?;
        let mut metrics = self.glyph_metrics.clone();
        for &ch in self.glyph_metric_links.keys() {
            let spacing = resolved.get(&ch.to_string()).ok_or_else(|| format!("Missing linked metrics.\n{ch}"))?;
            let advance = u16::try_from(spacing.advance).ok().filter(|value| *value <= 16000);
            let left_bearing = i16::try_from(spacing.left).ok().filter(|value| (-16000..=16000).contains(value));
            match (advance, left_bearing) {
                (Some(advance), Some(left_bearing)) => {
                    metrics.insert(ch, GlyphMetrics { advance, left_bearing });
                }
                _ => return Err(format!("Keep linked metrics within 16,000 font units.\n{ch}")),
            }
        }
        Ok(metrics)
    }

    /// The metrics `ch` starts with when it first gets metrics of its own: its default left bearing, and its advance in
    /// `letters`, or 0 when it is a combining mark that export accepts only with an advance of 0.
    pub fn default_metrics(&self, letters: &Letters, ch: char) -> Result<GlyphMetrics, String> {
        let &(_, drawn) = letters.get(&ch).ok_or("Enter one mapped character.")?;
        let anchors = crate::components::entered_anchors(&self.base_anchors, &self.mark_anchors);
        let advance = if anchors.needs_zero_advance(ch) { 0 } else { drawn };
        Ok(GlyphMetrics { advance, left_bearing: self.default_bearing(letters, ch)? })
    }

    /// The left side bearing `ch` has without metrics of its own.
    pub fn default_bearing(&self, letters: &Letters, ch: char) -> Result<i16, String> {
        let masters = if self.true_type_bearings == Some(false) { None } else { self.character_masters(ch)? };
        self.bearing_reference(letters, ch, masters.into_iter().flatten())
    }

    fn bearing_reference(&self, letters: &Letters, ch: char, masters: impl Iterator<Item = char>) -> Result<i16, String> {
        if self.true_type_bearings == Some(false) {
            let (path, _) = letters.get(&ch).ok_or("Enter one mapped character.")?;
            return Ok(crate::formats::cubic_bounds(path)?.x_min);
        }
        Ok(Self::true_type_metric_outline(letters, ch, masters)?.bbox.x_min)
    }

    fn true_type_metric_outline(letters: &Letters, ch: char, masters: impl Iterator<Item = char>) -> Result<SimpleGlyph, String> {
        let (path, _) = letters.get(&ch).ok_or("Enter one mapped character.")?;
        let sources: Vec<_> = std::iter::once(path).chain(masters.filter_map(|master| letters.get(&master).map(|(path, _)| path))).collect();
        if sources.len() > 1 {
            return crate::design::master_outline(&sources, 0);
        }
        crate::design::outline(path)
    }

    /// Each base glyph followed by its weight masters. Incomplete rules are skipped here; export validates them.
    pub fn weight_master_families(&self) -> Vec<Vec<char>> {
        self.parse_metric_masters(true)
            .map(|masters| masters.into_iter().map(|(base, sources)| std::iter::once(base).chain(sources).collect()).collect())
            .unwrap_or_default()
    }

    /// These features without the weight families that have a master outside `drawn`. Such a base glyph is measured alone.
    pub fn without_undrawn_masters(&self, drawn: &str) -> Result<Self, String> {
        let mut features = self.clone();
        let families = self.parse_metric_masters(true)?;
        let undrawn: BTreeSet<char> =
            families.into_iter().filter(|(_, masters)| masters.iter().any(|ch| !drawn.contains(*ch))).map(|(base, _)| base).collect();
        if undrawn.is_empty() {
            return Ok(features);
        }
        let kept = |text: &str| -> Result<String, String> {
            let rules = parse_rules(text, true)?.into_iter().filter(|(base, _)| one_char(base).is_none_or(|ch| !undrawn.contains(&ch)));
            Ok(rules.map(|(base, master)| format!("{base}={master}")).collect::<Vec<_>>().join(", "))
        };
        features.weight_masters = kept(&self.weight_masters)?;
        features.intermediate_masters.clear();
        for (&weight, text) in &self.intermediate_masters {
            let text = kept(text)?;
            if !text.is_empty() {
                features.intermediate_masters.insert(weight, text);
            }
        }
        for master in &mut features.location_masters {
            master.rules = kept(&master.rules)?;
        }
        features.location_masters.retain(|master| !master.rules.is_empty());
        Ok(features)
    }

    /// The glyphs whose own contours decide their bearing: those with custom metrics, and every glyph of a weight family
    /// with one. `allow_incomplete` skips rules that are not finished.
    pub fn metric_contour_glyphs(&self, allow_incomplete: bool) -> Result<std::collections::BTreeSet<char>, String> {
        let mut preserved: std::collections::BTreeSet<_> = self.glyph_metrics.keys().copied().collect();
        for (base, masters) in self.parse_metric_masters(allow_incomplete)? {
            if self.glyph_metrics.contains_key(&base) || masters.iter().any(|master| self.glyph_metrics.contains_key(master)) {
                preserved.insert(base);
                preserved.extend(masters);
            }
        }
        Ok(preserved)
    }

    fn cff_kerning_outline(source: &craft_geom::BezPath, metric: Option<&GlyphMetrics>) -> Result<(craft_geom::BezPath, i32), String> {
        let (outline, bounds) = crate::formats::cubic_outline_and_bounds(source)?;
        let offset = metric.map_or(0, |metric| i32::from(metric.left_bearing) - i32::from(bounds.x_min));
        match crate::formats::position_outline(&outline, offset)? {
            std::borrow::Cow::Borrowed(_) => Ok((outline, offset)),
            std::borrow::Cow::Owned(path) => Ok((path, offset)),
        }
    }

    /// Whether kerning is measured on the TrueType outlines, as custom metrics need.
    pub fn kerning_uses_true_type_outlines(&self, letters: &Letters) -> bool {
        // Use the mapped font settings so changing the sample cannot change the measurement basis.
        self.true_type_bearings != Some(false) && self.glyph_metrics.keys().any(|ch| letters.contains_key(ch))
    }

    /// The characters `sample` needs with their component sources, and those with the composed weight masters in `masters` too.
    pub fn kerning_outline_sources(&self, sample: &str, masters: &BTreeMap<char, Vec<char>>) -> Result<(BTreeSet<char>, BTreeSet<char>), String> {
        let mut sampled: BTreeSet<_> = sample.chars().collect();
        crate::components::include_sources(&mut sampled, &self.components)?;
        let mut required = sampled.clone();
        if !masters.is_empty() {
            let composed = crate::components::targets(&self.components)?;
            required.extend(sampled.iter().filter_map(|ch| masters.get(ch)).flatten().copied().filter(|ch| composed.contains(ch)));
            if required.len() != sampled.len() {
                crate::components::include_sources(&mut required, &self.components)?;
            }
        }
        Ok((sampled, required))
    }

    /// Moves the glyphs that `sample` needs to the bearings and advances export gives them, and gives `letters` the
    /// kerning classes.
    pub fn apply_kerning_metrics(&self, letters: &mut Letters, sample: &str) -> Result<(), String> {
        self.kerning_classes.check()?;
        letters.plan.kerning_classes.clone_from(&self.kerning_classes);
        self.validate_metrics(letters)?;
        self.check_composed_metrics(None)?;
        self.apply_advances(letters);
        let cff = self.true_type_bearings == Some(false);
        if !cff && !self.kerning_uses_true_type_outlines(letters) {
            letters.plan.anchors = self.component_plan(letters, Some(sample), true, &|_| 0)?;
            return Ok(());
        }
        let masters = if cff { BTreeMap::new() } else { self.metric_masters()? };
        // A family with a character that has no artboard takes no part.
        let drawn = |family: &(&char, &Vec<char>)| letters.contains_key(family.0) && family.1.iter().all(|ch| letters.contains_key(ch));
        let weight_sources: BTreeSet<_> = masters.iter().filter(drawn).flat_map(|(_, sources)| sources).copied().collect();
        // Component sources are measured too. Composed glyphs are joined first and converted afterward, as export does.
        let (sampled, required) = self.kerning_outline_sources(sample, &masters)?;
        let position = |letters: &Letters, ch: char| -> Result<Option<(craft_geom::BezPath, i32)>, String> {
            let Some((source, _)) = letters.get(&ch) else { return Ok(None) };
            let metric = self.glyph_metrics.get(&ch);
            if cff {
                return Self::cff_kerning_outline(source, metric).map(Some).map_err(|error| format!("{error}\n{ch}"));
            }
            let sources = masters.get(&ch).into_iter().flatten().copied();
            let glyph = match Self::true_type_metric_outline(letters, ch, sources) {
                // A master with no custom bearing can still be measured from its source path.
                Err(error) if error == crate::design::COLLAPSED && metric.is_none() && !masters.contains_key(&ch) && weight_sources.contains(&ch) => {
                    return Ok(None);
                }
                result => result?,
            };
            let offset = metric.map_or(0, |metric| crate::design::bearing_translation(&glyph, metric.left_bearing));
            let glyph = crate::design::translate_glyph(glyph, offset)?;
            Ok(Some((crate::design::glyph_path(&glyph).ok_or(crate::design::COLLAPSED)?, offset)))
        };
        // Glyphs with custom metrics are placed first. Their weight families contain no composed glyphs.
        let mut positioned = Vec::new();
        for &ch in required.iter().filter(|ch| self.glyph_metrics.contains_key(ch)) {
            if let Some((path, offset)) = position(letters, ch)? {
                positioned.push((ch, path, offset));
            }
        }
        // Components join the unconverted sources at their placements, as export does, and anchors
        // follow the same offsets. Composed weight masters of sampled glyphs are joined as well.
        let offsets: BTreeMap<_, _> = positioned.iter().map(|(ch, _, offset)| (*ch, *offset)).collect();
        let joined: String = required.into_iter().collect();
        letters.plan.anchors = self.component_plan(letters, Some(&joined), true, &|ch| offsets.get(&ch).copied().unwrap_or(0))?;
        for &ch in sampled.iter().filter(|ch| !self.glyph_metrics.contains_key(ch)) {
            if let Some((path, offset)) = position(letters, ch)? {
                positioned.push((ch, path, offset));
            }
        }
        // Every placement measures the original paths, including any sampled master.
        for (ch, path, _) in positioned {
            letters.glyphs.get_mut(&ch).ok_or("Enter one mapped character.")?.0 = path;
        }
        // Use the visible fill of the positioned outlines. For CFF, resolving before
        // rounding could snap intersections that the exported outline leaves fractional.
        for ch in sampled {
            let Some((path, _)) = letters.glyphs.get_mut(&ch) else { continue };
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

fn converted_masters(letters: &Letters, ch: char) -> Result<(SimpleGlyph, Vec<SimpleGlyph>), String> {
    let position = |character, glyph: SimpleGlyph| {
        let offset = letters.plan.bearing_placements.get(&character).map_or(0, |placement| match placement.point_bearing {
            Some(bearing) => crate::design::bearing_translation(&glyph, bearing),
            None => placement.offset,
        });
        crate::design::translate_glyph(glyph, offset)
    };
    let (base, _) = &letters[&ch];
    if letters.plan.weight_sources(ch).next().is_none() {
        return Ok((position(ch, crate::design::outline(base)?)?, Vec::new()));
    }
    let mut sources = vec![base];
    for master in letters.plan.weight_sources(ch) {
        let path = &letters[&master].0;
        if !crate::design::matching_master_winding(base, path) {
            return Err(format!("Match the winding of corresponding weight contours.\n{ch}={master}"));
        }
        sources.push(path);
    }
    // Conversion together can change each master's quadratic approximation and point bounds.
    let mut compiled =
        std::iter::once(ch).chain(letters.plan.weight_sources(ch)).zip(crate::design::masters(&sources)?).map(|(ch, glyph)| position(ch, glyph));
    let regular = compiled.next().ok_or("Missing regular outline.")??;
    let compiled: Vec<_> = compiled.collect::<Result<_, _>>()?;
    // Rounding to the font grid can reverse a thin contour that matched when it was drawn.
    let rounded = |glyph: &SimpleGlyph| crate::design::glyph_path(glyph).ok_or(crate::design::COLLAPSED);
    let regular_path = rounded(&regular)?;
    for (master, glyph) in letters.plan.weight_sources(ch).zip(&compiled) {
        if crate::design::contours_reverse(&regular_path, &rounded(glyph)?)? {
            return Err(format!("Match the winding of corresponding weight contours.\n{ch}={master}"));
        }
    }
    Ok((regular, compiled))
}

/// Converts a glyph with its weight masters and compares their points as variable export does.
pub fn check_weight_masters(letters: &Letters, ch: char) -> Result<(), String> {
    let rules = || letters.plan.weight_sources(ch).map(|master| format!("{ch}={master}")).collect::<Vec<_>>().join(" ");
    let (regular, compiled) =
        converted_masters(letters, ch).map_err(|error| if error.contains('\n') { error } else { format!("{error}\n{}", rules()) })?;
    let advance = letters[&ch].1;
    for (master, outline) in letters.plan.weight_sources(ch).zip(&compiled) {
        weight_deltas(&regular, outline, advance, letters[&master].1).map_err(|error| format!("{error}\n{ch}={master}"))?;
    }
    Ok(())
}

pub(crate) fn base_outline(letters: &Letters, ch: char) -> Result<SimpleGlyph, String> {
    converted_masters(letters, ch).map(|(base, _)| base)
}

fn weight_deltas(a: &SimpleGlyph, b: &SimpleGlyph, aw: u16, bw: u16) -> Result<Vec<GlyphDelta>, String> {
    let invalid = || "Use matching contour counts, point order and curve types for weight masters.".to_owned();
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
        GlyphDelta::required(bw as i16 - aw as i16, 0),
        GlyphDelta::required(0, 0),
        GlyphDelta::required(0, 0),
    ]);
    Ok(deltas)
}

fn specific_script(ch: char) -> Option<WritingSystem> {
    let script = ch.script();
    (!matches!(script, WritingSystem::Common | WritingSystem::Inherited | WritingSystem::Unknown)).then_some(script)
}

/// `range` of `text` split where the script changes, in display order.
pub fn script_runs(text: &str, range: std::ops::Range<usize>, rtl: bool) -> Vec<std::ops::Range<usize>> {
    let mut start = range.start;
    let mut current = None;
    let mut runs = Vec::new();
    for (offset, ch) in text[range.clone()].char_indices() {
        let Some(script) = specific_script(ch).filter(|_| !vectorcraft_text::retype::is_nonspacing_mark(ch)) else {
            continue;
        };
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

pub(crate) fn script_tag(ch: char) -> Tag {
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

fn add_gsub(font: &mut FontBuilder<'_>, letters: &Letters, ids: &BTreeMap<char, u16>) -> Result<(), String> {
    let plan = &letters.plan;
    let id = |ch: &char| GlyphId16::new(ids[ch]);
    let mut features = Vec::new();
    let mut lookups = Vec::new();
    let required = [b"bng2", b"dev2", b"gjr2", b"gur2", b"knd2", b"mlm2", b"ory2", b"tml2", b"tel2", b"khmr"].map(Tag::new);
    let has_required = plan.ligatures.keys().flatten().any(|&ch| required.contains(&script_tag(ch)));
    let ligature_table = |rules: &BTreeMap<Vec<char>, char>| {
        let sets: BTreeMap<_, _> = ligatures_by_first(rules)
            .into_iter()
            .map(|(first, rules)| {
                let ligatures = rules.into_iter().map(|(input, output)| Ligature::new(id(&output), input[1..].iter().map(id).collect())).collect();
                (id(&first), LigatureSet::new(ligatures))
            })
            .collect();
        let coverage = sets.keys().copied().collect();
        LigatureSubst::from(LigatureSubstFormat1::new(coverage, sets.into_values().collect()))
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
        lookups.push(SubstitutionLookup::Alternate(Lookup::new(LookupFlag::empty(), vec![sub.into()])));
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
                ReverseChainSingleSubstFormat1::new(cover(source), vec![cover(before)], vec![cover(after)], vec![id(target)]).into()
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
    Ok(())
}

/// Adds substitution, color, and variation tables and returns the caret data for `GDEF`.
pub(crate) fn add_tables(
    font: &mut FontBuilder<'_>,
    name: &mut Name,
    letters: &Letters,
    ids: &BTreeMap<char, u16>,
    named_ids: &BTreeMap<String, u16>,
    cff: bool,
) -> Result<Option<Gdef>, String> {
    let plan = &letters.plan;
    if plan.is_empty() {
        return Ok(None);
    }
    let id = |ch: &char| GlyphId16::new(ids[ch]);
    add_gsub(font, letters, ids)?;
    if !plan.gradient_layers.is_empty() {
        crate::gradients::add_tables(font, letters, ids)?;
    } else if !plan.layers.is_empty() {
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
    if plan.is_variable() {
        let (axis_count, caret_variations) = add_variations(font, name, letters, ids, named_ids, cff)?;
        return caret_gdef(letters, ids, axis_count, &caret_variations);
    }
    caret_gdef(letters, ids, 0, &BTreeMap::new())
}

/// Checks that caret glyphs are spacing glyphs and their last caret lies inside the glyph advance.
pub fn validate_ligature_caret_bounds(letters: &Letters, advance: impl Fn(char) -> u16) -> Result<(), String> {
    let anchors = &letters.plan.anchors;
    let positions_marks = anchors.positions_marks();
    for (&ch, carets) in &letters.plan.ligature_carets {
        if positions_marks && anchors.is_mark(ch) {
            return Err(format!("Set carets only on ligature glyphs that are not combining marks.\n{ch}"));
        }
        let advance = advance(ch);
        if carets.last().is_some_and(|&last| i32::from(last) >= i32::from(advance)) {
            return Err(format!("Place each ligature caret inside the glyph advance.\n{ch}"));
        }
    }
    Ok(())
}

/// The regions where a glyph's outline varies, each with the change of its advance there.
type AdvanceVariations = Vec<(Vec<RegionAxisCoordinates>, i16)>;

/// Builds the `GDEF` ligature caret list and fits variable carets to the glyph's proportional
/// advance at each variation peak.
fn caret_gdef(
    letters: &Letters,
    ids: &BTreeMap<char, u16>,
    axis_count: u16,
    variations: &BTreeMap<char, AdvanceVariations>,
) -> Result<Option<Gdef>, String> {
    let plan = &letters.plan;
    if plan.ligature_carets.is_empty() {
        return Ok(None);
    }
    validate_ligature_caret_bounds(letters, |ch| letters[&ch].1)?;
    let mut regions: Vec<Vec<RegionAxisCoordinates>> = Vec::new();
    let mut rows: Vec<Vec<(usize, i16)>> = Vec::new();
    let mut glyphs = BTreeMap::new();
    for (ch, carets) in &plan.ligature_carets {
        let advance = f64::from(letters[ch].1);
        let tuples = variations.get(ch).map(Vec::as_slice).unwrap_or_default();
        let deltas = caret_variation_deltas(carets, tuples, advance)
            .ok_or_else(|| format!("Space the ligature carets further apart so they stay in order inside the narrowest variable glyph.\n{ch}"))?;
        let mut values = Vec::new();
        for (&caret, caret_deltas) in carets.iter().zip(&deltas) {
            if tuples.is_empty() {
                values.push(CaretValue::format_1(caret));
                continue;
            }
            let mut row = Vec::new();
            for ((region, _), &delta) in tuples.iter().zip(caret_deltas) {
                let index = regions.iter().position(|known| known == region).unwrap_or_else(|| {
                    regions.push(region.clone());
                    regions.len() - 1
                });
                row.push((index, delta));
            }
            let inner = u16::try_from(rows.len()).map_err(|_| "Use fewer ligature carets in a variable font.")?;
            rows.push(row);
            values.push(CaretValue::format_3(caret, DeviceOrVariationIndex::variation_index(0, inner)));
        }
        glyphs.insert(GlyphId16::new(ids[ch]), LigGlyph::new(values));
    }
    let coverage: CoverageTable = glyphs.keys().copied().collect();
    let mut gdef = Gdef::new(None, None, Some(LigCaretList::new(coverage, glyphs.into_values().collect())), None);
    if !rows.is_empty() {
        let count = u16::try_from(regions.len()).ok().filter(|&n| n < 0x8000).ok_or("Use fewer variation regions for ligature carets.")?;
        let mut bytes = Vec::new();
        for row in &rows {
            let mut line = vec![0_i16; regions.len()];
            for &(index, delta) in row {
                line[index] = delta;
            }
            bytes.extend(line.into_iter().flat_map(i16::to_be_bytes));
        }
        let items = u16::try_from(rows.len()).map_err(|_| "Use fewer ligature carets in a variable font.")?;
        let data = ItemVariationData::new(items, count, (0..count).collect(), bytes);
        let list = VariationRegionList::new(axis_count, regions.into_iter().map(VariationRegion::new).collect());
        gdef.item_var_store = Some(ItemVariationStore::new(list, vec![Some(data)])).into();
    }
    Ok(Some(gdef))
}

/// Fits assignments to each tuple's peak after accounting for earlier tuples and prefers the
/// nearest integer residual for the proportional offset. It considers up to three integers whose
/// interpolated and whole-unit positions stay within one unit of the proportional position.
/// The fit leaves at least one unit between carets and at both glyph edges.
/// For tuples with zero advance delta, tries an eligible all-zero assignment first without charging a visit.
/// Searches depth-first, revisiting earlier rounding choices until an assignment fits at every
/// axis breakpoint. Visits at most 4,096 candidate tuple assignments per glyph and returns
/// `None` if no assignment fits within that limit.
fn caret_variation_deltas(carets: &[i16], tuples: &[(Vec<RegionAxisCoordinates>, i16)], advance: f64) -> Option<Vec<Vec<i16>>> {
    let mut deltas: Vec<Vec<i16>> = carets.iter().map(|_| Vec::with_capacity(tuples.len())).collect();
    let mut visits_left = 4096;
    fit_caret_tuples(carets, tuples, advance, 0, &mut deltas, &mut visits_left)?;
    Some(deltas)
}

fn fit_caret_tuples(
    carets: &[i16],
    tuples: &[(Vec<RegionAxisCoordinates>, i16)],
    advance: f64,
    index: usize,
    deltas: &mut [Vec<i16>],
    visits_left: &mut usize,
) -> Option<()> {
    if index == tuples.len() {
        return carets_stay_ordered(carets, deltas, tuples, advance).then_some(());
    }
    let (region, advance_delta) = &tuples[index];
    let unchanged_advance = *advance_delta == 0;
    let choices = caret_tuple_choices(carets, tuples, advance, index, deltas)?;
    if unchanged_advance {
        // A correction with zero influence at the next peak cannot make an ineligible next tuple fit.
        if let Some((next_region, next_advance_delta)) = tuples.get(index + 1)
            && *next_advance_delta != 0
        {
            let next_peak: Vec<_> = next_region.iter().map(|axis| axis.peak_coord.to_f32()).collect();
            if region_scalar(region, &next_peak) == 0.
                && caret_tuple_choices(carets, tuples, advance, index + 1, deltas)
                    .is_none_or(|choices| caret_tuple_roundings(&choices).next().is_none())
            {
                return None;
            }
        }

        let left_positions = std::iter::once(0.).chain(choices.iter().map(|&(base, _)| base));
        if choices.iter().zip(left_positions).all(|(&(base, candidates), left)| candidates.contains(&Some(0)) && base >= left + 1.) {
            for row in deltas.iter_mut() {
                row.push(0);
            }
            if fit_caret_tuples(carets, tuples, advance, index + 1, deltas, visits_left).is_some() {
                return Some(());
            }
            for row in deltas.iter_mut() {
                row.pop();
            }
        }
    }
    for rounding in caret_tuple_roundings(&choices) {
        if unchanged_advance && rounding.iter().all(|&delta| delta == 0) {
            continue;
        }
        *visits_left = visits_left.checked_sub(1)?;
        for (row, delta) in deltas.iter_mut().zip(rounding) {
            row.push(delta);
        }
        if fit_caret_tuples(carets, tuples, advance, index + 1, deltas, visits_left).is_some() {
            return Some(());
        }
        for row in deltas.iter_mut() {
            row.pop();
        }
    }
    None
}

/// Finds each caret's position and eligible deltas at the tuple's peak, leaving room for the carets to its right.
fn caret_tuple_choices(
    carets: &[i16],
    tuples: &[(Vec<RegionAxisCoordinates>, i16)],
    advance: f64,
    index: usize,
    deltas: &[Vec<i16>],
) -> Option<Vec<(f64, [Option<i16>; 3])>> {
    let (region, _) = &tuples[index];
    let peak: Vec<_> = region.iter().map(|axis| axis.peak_coord.to_f32()).collect();
    let scalars: Vec<_> = tuples.iter().map(|(region, _)| f64::from(region_scalar(region, &peak))).collect();
    let advance_change = tuples.iter().zip(&scalars).map(|((_, delta), scalar)| f64::from(*delta) * scalar).sum::<f64>();
    let width = advance + advance_change;
    let at = |changes: &[i16]| changes.iter().zip(&scalars).map(|(&d, s)| f64::from(d) * s).sum::<f64>();
    let mut choices = Vec::with_capacity(carets.len());
    let mut right = width;
    for (&caret, caret_deltas) in carets.iter().zip(deltas).rev() {
        let caret = f64::from(caret);
        let offset = caret * advance_change / advance;
        let base = caret + at(caret_deltas);
        let target = caret + offset;
        let residual = target - base;
        let nearest = residual.round();
        let step = if residual < nearest { -1. } else { 1. };
        let candidates = [nearest, nearest + step, nearest - step].map(|delta| {
            let position = base + delta;
            ((f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&delta)
                && (position - target).abs() <= 1.
                && (position.round() - target).abs() <= 1.
                && position <= right - 1.)
                .then_some(delta as i16)
        });
        // The rightmost feasible position leaves the most room for the remaining carets.
        right = base + f64::from(candidates.into_iter().flatten().max()?);
        choices.push((base, candidates));
    }
    choices.reverse();
    Some(choices)
}

/// Yields feasible delta vectors, choosing carets from left to right and trying each nearest delta first.
fn caret_tuple_roundings(choices: &[(f64, [Option<i16>; 3])]) -> impl Iterator<Item = Vec<i16>> + '_ {
    let mut remaining: Vec<_> = choices.iter().map(|&(_, candidates)| candidates).collect();
    let mut deltas = Vec::with_capacity(choices.len());
    let mut exhausted = false;
    std::iter::from_fn(move || {
        while !exhausted {
            let index = deltas.len();
            let Some(&(base, candidates)) = choices.get(index) else {
                let rounding = deltas.clone();
                exhausted = deltas.pop().is_none();
                return Some(rounding);
            };
            let left = deltas.last().map_or(0., |&delta| choices[index - 1].0 + f64::from(delta));
            if let Some(delta) = remaining[index].iter_mut().filter_map(Option::take).find(|&delta| base + f64::from(delta) >= left + 1.) {
                deltas.push(delta);
            } else {
                remaining[index] = candidates;
                exhausted = deltas.pop().is_none();
            }
        }
        None
    })
}

/// How much a region's deltas count at `location`, one normalized coordinate per axis.
fn region_scalar(region: &[RegionAxisCoordinates], location: &[f32]) -> f32 {
    let mut scalar = 1.;
    for (axis, &at) in region.iter().zip(location) {
        let (start, peak, end) = (axis.start_coord.to_f32(), axis.peak_coord.to_f32(), axis.end_coord.to_f32());
        if peak == 0. || at == peak {
            continue;
        }
        if at <= start || at >= end {
            return 0.;
        }
        scalar *= if at < peak { (at - start) / (peak - start) } else { (end - at) / (end - peak) };
    }
    scalar
}

/// Whether the caret positions leave one font unit between carets and at both glyph edges.
fn caret_positions_fit(positions: impl Iterator<Item = f64>, width: f64) -> bool {
    let mut previous = 0.;
    for x in positions {
        if x < previous + 1. {
            return false;
        }
        previous = x;
    }
    previous <= width - 1.
}

/// Checks that the first caret is at least one font unit above zero, each successive caret is
/// at least one unit after the previous caret, and the last caret is at least one unit below the
/// interpolated advance at every combination of axis breakpoints. Caret positions and advance
/// are multilinear between breakpoints. Rejects grids over 4,096 locations.
fn carets_stay_ordered(carets: &[i16], deltas: &[Vec<i16>], tuples: &[(Vec<RegionAxisCoordinates>, i16)], advance: f64) -> bool {
    let axis_count = tuples.iter().map(|(region, _)| region.len()).max().unwrap_or_default();
    let mut breakpoints = vec![vec![0.]; axis_count];
    for (region, _) in tuples {
        for (points, axis) in breakpoints.iter_mut().zip(region) {
            points.extend([axis.start_coord.to_f32(), axis.peak_coord.to_f32(), axis.end_coord.to_f32()]);
        }
    }
    let mut location_count = 1_usize;
    for points in &mut breakpoints {
        points.sort_unstable_by(f32::total_cmp);
        points.dedup();
        if points.len() > 4096 / location_count {
            return false;
        }
        location_count *= points.len();
    }

    let advance_deltas: Vec<i16> = tuples.iter().map(|(_, delta)| *delta).collect();
    let mut location = vec![0.; axis_count];
    (0..location_count).all(|mut index| {
        for (at, points) in location.iter_mut().zip(&breakpoints) {
            *at = points[index % points.len()];
            index /= points.len();
        }
        let scalars: Vec<f64> = tuples.iter().map(|(region, _)| f64::from(region_scalar(region, &location))).collect();
        let at = |base: f64, changes: &[i16]| base + changes.iter().zip(&scalars).map(|(&d, s)| f64::from(d) * s).sum::<f64>();
        let width = at(advance, &advance_deltas);
        caret_positions_fit(carets.iter().zip(deltas).map(|(&caret, row)| at(f64::from(caret), row)), width)
    })
}

/// `weight`, 400 to 900, on the normalized weight axis.
pub fn normalized_weight(weight: u16) -> F2Dot14 {
    masters::normalized(i32::from(weight) - 400, 500)
}

/// The places of a font's axes in its axis list.
struct Axes {
    weight: Option<usize>,
    width: Option<usize>,
    slant: Option<usize>,
    optical: Option<usize>,
    count: usize,
}

impl Axes {
    fn of(plan: &Plan) -> Self {
        let mut count = 0;
        let mut place = |enabled: bool| {
            enabled.then(|| {
                count += 1;
                count - 1
            })
        };
        let weight = place(!plan.masters.is_empty());
        let (width, slant, optical) = (place(plan.width_axis), place(plan.slant_axis), place(plan.optical.is_some()));
        Self { weight, width, slant, optical, count }
    }

    /// The region of a drawing at `region` on the weight and optical size axes, and at the end of the axis `end` too.
    fn support(&self, region: &[craft_font_cff2::AxisRegion; 2], end: Option<usize>) -> Vec<Tent> {
        let mut tents = vec![Tent::new(F2Dot14::ZERO, None); self.count];
        for (axis, region) in [self.weight, self.optical].into_iter().zip(region) {
            if let Some(tent) = axis.and_then(|axis| tents.get_mut(axis)) {
                *tent = Tent::new(F2Dot14::from_bits(region.peak), Some((F2Dot14::from_bits(region.start), F2Dot14::from_bits(region.end))));
            }
        }
        if let Some(tent) = end.and_then(|axis| tents.get_mut(axis)) {
            *tent = Tent::new(F2Dot14::from_f32(-1.), None);
        }
        tents
    }
}

/// Adds the axes and the named instances of a font, with their names.
fn add_axes(font: &mut FontBuilder<'_>, name: &mut Name, plan: &Plan) -> Result<(), String> {
    // The name IDs of the first three axes follow their order. The ones after the instance names are fixed.
    const FIRST_INSTANCE: u16 = 259;
    let optical = plan.optical.map(|range| (i32::from(range.min), i32::from(range.default), i32::from(range.max)));
    let axes = Axes::of(plan);
    let definitions = [
        (axes.weight, b"wght", "Weight", Some((400, 400, 900))),
        (axes.width, b"wdth", "Width", Some((75, 100, 100))),
        (axes.slant, b"slnt", "Slant", Some((-12, 0, 0))),
        (axes.optical, b"opsz", "Optical Size", optical),
    ];
    let mut add_name = |id: u16, text: String| {
        let id = NameId::new(id);
        name.name_record.push(NameRecord::new(3, 1, 0x409, id, text.into()));
        id
    };
    let mut records = Vec::new();
    let mut stat = Vec::new();
    let mut defaults = Vec::new();
    for (place, tag, label, range) in definitions {
        let (Some(place), Some((min, default, max))) = (place, range) else { continue };
        let ordering = place as u16;
        let axis_name = add_name(if axes.optical == Some(place) { 281 } else { 256 + ordering }, label.to_owned());
        let tag = Tag::new(tag);
        records.push(VariationAxisRecord::new(tag, Fixed::from_i32(min), Fixed::from_i32(default), Fixed::from_i32(max), 0, axis_name));
        stat.push(AxisRecord::new(tag, axis_name, ordering));
        defaults.push(Fixed::from_i32(default));
    }
    let mut instances = vec![InstanceRecord { subfamily_name_id: NameId::new(2), coordinates: defaults.clone(), ..Default::default() }];
    let mut values = Vec::new();
    if let Some(axis) = axes.weight {
        values.push(AxisValue::format_1(axis as u16, AxisValueTableFlags::empty(), NameId::new(2), Fixed::from_i32(400)));
    }
    let weights = plan.weight_instances.iter().map(|(&weight, label)| (weight, None, label));
    let located = plan.location_instances.iter().map(|instance| (instance.weight, Some(instance.optical_size), &instance.name));
    for (id, (weight, size, label)) in (FIRST_INSTANCE..).zip(weights.chain(located)) {
        let label_id = add_name(id, plan.style.instance_name(label));
        let mut coordinates = defaults.clone();
        let mut places = Vec::new();
        for (axis, value) in [(axes.weight, Some(weight)), (axes.optical, size)] {
            let (Some(axis), Some(value)) = (axis, value) else { continue };
            let value = Fixed::from_i32(i32::from(value));
            coordinates[axis] = value;
            places.push(AxisValueRecord::new(axis as u16, value));
        }
        instances.push(InstanceRecord { subfamily_name_id: label_id, coordinates, ..Default::default() });
        values.push(match places.as_slice() {
            [place] => AxisValue::format_1(place.axis_index, AxisValueTableFlags::empty(), label_id, place.value),
            _ => AxisValue::format_4(AxisValueTableFlags::empty(), label_id, places),
        });
    }
    let regular_size = plan.optical.map_or(0, |range| range.default);
    for (axis, id, label, value) in [
        (axes.width, 279, "Normal".to_owned(), 100),
        (axes.slant, 280, "Upright".to_owned(), 0),
        (axes.optical, 282, format!("{regular_size}pt"), i32::from(regular_size)),
    ] {
        if let Some(axis) = axis {
            let id = add_name(id, label);
            values.push(AxisValue::format_1(axis as u16, AxisValueTableFlags::ELIDABLE_AXIS_VALUE_NAME, id, Fixed::from_i32(value)));
        }
    }
    font.add_table(&Fvar::new(AxisInstanceArrays::new(records, instances))).map_err(|e| e.to_string())?;
    font.add_table(&Stat::new(stat, values, NameId::new(2))).map_err(|e| e.to_string())?;
    Ok(())
}

/// Writes the variation tables and returns the axis count with each caret glyph's advance variations.
fn add_variations(
    font: &mut FontBuilder<'_>,
    name: &mut Name,
    letters: &Letters,
    ids: &BTreeMap<char, u16>,
    named_ids: &BTreeMap<String, u16>,
    cff: bool,
) -> Result<(u16, BTreeMap<char, AdvanceVariations>), String> {
    let plan = &letters.plan;
    add_axes(font, name, plan)?;
    let axes = Axes::of(plan);
    if cff {
        return cff2::add(font, letters, axes.count as u16);
    }
    let space_change = width_advance_delta(plan.font_metrics.space_advance);
    let space = axes
        .width
        .filter(|_| plan.optical.is_none() || space_change != 0)
        .map(|axis| GlyphDeltas::new(axes.support(&masters::REGULAR_REGION, Some(axis)), axis_deltas(std::iter::empty(), space_change)))
        .into_iter()
        .collect();
    let mut vars = vec![GlyphVariations::new(GlyphId::new(0), vec![]), GlyphVariations::new(GlyphId::new(1), space)];
    let mut caret_variations = BTreeMap::new();
    for ch in letters.keys() {
        let id = u32::from(ids[ch]).into();
        let mut tuples = glyph_tuples(letters, &axes, *ch)?;
        if plan.ligature_carets.contains_key(ch) && !tuples.is_empty() {
            // Slant leaves advances unchanged, and regions with a zero slant peak apply at every slant.
            // In reverse order each tuple comes before the ones that correct it.
            let upright = tuples.iter().rev().filter(|tuple| axes.slant.is_none_or(|axis| tuple.peak_tuple.values[axis] == F2Dot14::ZERO));
            let advance_deltas = upright.map(|tuple| {
                let peak = &tuple.peak_tuple.values;
                let bounds = tuple.intermediate_region.as_ref().map(|(start, end)| (&start.values, &end.values));
                let region = peak
                    .iter()
                    .enumerate()
                    .map(|(axis, &peak)| {
                        let (start, end) = bounds
                            .and_then(|(start, end)| Some((*start.get(axis)?, *end.get(axis)?)))
                            .unwrap_or((peak.min(F2Dot14::ZERO), peak.max(F2Dot14::ZERO)));
                        RegionAxisCoordinates::new(start, peak, end)
                    })
                    .collect();
                (region, advance_delta(&tuple.deltas))
            });
            caret_variations.insert(*ch, advance_deltas.collect());
        }
        // The caret fit can use regions that do not change the glyph.
        check_glyph_tuples(plan, *ch, &mut tuples)?;
        vars.push(GlyphVariations::new(id, tuples));
    }
    for (name, (path, advance)) in &letters.named_glyphs {
        let mut tuples = Vec::new();
        if plan.width_axis || plan.slant_axis {
            let glyph = crate::design::outline(path).map_err(|error| format!("{error}\n{name}"))?;
            add_width_slant_deltas(&mut tuples, &glyph, *advance, &axes)?;
        }
        omit_zero_tuples(plan, &mut tuples);
        vars.push(GlyphVariations::new(GlyphId::new(u32::from(named_ids[name])), tuples));
    }
    let gvar = Gvar::new(vars, axes.count as u16).map_err(|e| format!("Invalid font variations.\n{e:?}"))?;
    font.add_table(&gvar).map_err(|e| e.to_string())?;
    Ok((axes.count as u16, caret_variations))
}

/// Returns the first TrueType variation error for each complete family with optical size drawings.
/// The letters already have their export plan, including component outlines and bearing placements.
pub fn optical_variation_errors(letters: &Letters) -> Vec<(char, String)> {
    let axes = Axes::of(&letters.plan);
    letters
        .plan
        .optical_masters
        .keys()
        .copied()
        .filter(|&ch| std::iter::once(ch).chain(letters.plan.weight_sources(ch)).all(|source| !letters[&source].0.is_empty()))
        .filter_map(|ch| {
            glyph_tuples(letters, &axes, ch).and_then(|mut tuples| check_glyph_tuples(&letters.plan, ch, &mut tuples)).err().map(|error| (ch, error))
        })
        .collect()
}

/// What a drawing changes at the end of the width or slant axis with that place, or without the two axes.
type AxisPart = (Option<usize>, Vec<GlyphDelta>);

/// The variations of `ch` in a TrueType font: those of its drawings, each with the parts that the width and slant axes
/// add, then those of the two axes alone. In reverse order, each variation comes before the ones that correct it.
fn glyph_tuples(letters: &Letters, axes: &Axes, ch: char) -> Result<Vec<GlyphDeltas>, String> {
    let mut drawn = letters.plan.drawn_masters(ch);
    if axes.width.is_none() && axes.slant.is_none() && drawn.is_empty() {
        return Ok(Vec::new());
    }
    let (regular, compiled) = converted_masters(letters, ch)?;
    let mut fitted = fit_master_parts(letters, axes, ch, &drawn, &regular, &compiled)?;
    check_fitted_masters(letters, ch, axes, &drawn, &regular, &fitted)?;
    let first_optical = drawn.iter().position(masters::DrawnMaster::is_optical).unwrap_or(drawn.len());
    let optical = drawn.split_off(first_optical).into_iter().zip(fitted.split_off(first_optical)).rev();
    let mut tuples = Vec::new();
    for (master, parts) in optical.chain(drawn.into_iter().zip(fitted)) {
        tuples.extend(parts.into_iter().map(|(end, deltas)| GlyphDeltas::new(axes.support(&master.region, end), deltas)));
    }
    add_width_slant_deltas(&mut tuples, &regular, letters[&ch].1, axes)?;
    Ok(tuples)
}

fn fit_master_parts(
    letters: &Letters,
    axes: &Axes,
    ch: char,
    drawn: &[masters::DrawnMaster],
    regular: &SimpleGlyph,
    compiled: &[SimpleGlyph],
) -> Result<Vec<Vec<AxisPart>>, String> {
    let advance = letters[&ch].1;
    let base = if axes.width.is_some() || axes.slant.is_some() {
        let points = regular.contours.iter().flat_map(|c| c.iter()).map(|p| GlyphDelta::required(p.x, p.y));
        axis_deltas(points, advance as i16)
    } else {
        Vec::new()
    };
    let mut fitted: Vec<Vec<AxisPart>> = Vec::with_capacity(drawn.len());
    for (index, master) in drawn.iter().enumerate() {
        let outline = compiled.get(master.source).ok_or("Missing master outline.")?;
        // A positioned combining mark keeps a zero advance at every weight.
        let master_advance = if letters.plan.anchors.attaches(ch) { advance } else { letters[&master.character].1 };
        let delta = weight_deltas(regular, outline, advance, master_advance)?;
        let earlier = masters::influences(drawn, index);
        let known = &fitted;
        let before = |part: Option<usize>| {
            earlier.iter().filter_map(move |&(other, share)| {
                let parts = known.get(other)?;
                Some((part.map_or_else(|| parts.last(), |part| parts.get(part))?.1.as_slice(), share))
            })
        };
        let default = remaining(&delta, &before(None).collect::<Vec<_>>(), None)?;
        let mut parts = Vec::new();
        for (part, (end, total)) in combined_axes(axes, &base, &delta).into_iter().enumerate() {
            let left = if end == axes.width {
                let earlier: Vec<_> = before(None).chain(before(Some(part))).collect();
                remaining(&total, &earlier, Some((&delta, &default)))?
            } else {
                // The slant is fitted alone, so it adds no second correction where the width axis is narrow too.
                remaining(&total, &before(Some(part)).collect::<Vec<_>>(), None)?
            };
            parts.push((end, left));
        }
        parts.push((None, default));
        fitted.push(parts);
    }
    Ok(fitted)
}

fn check_fitted_masters(
    letters: &Letters,
    ch: char,
    axes: &Axes,
    drawn: &[masters::DrawnMaster],
    regular: &SimpleGlyph,
    fitted: &[Vec<AxisPart>],
) -> Result<(), String> {
    if !drawn.iter().any(masters::DrawnMaster::is_optical) {
        return Ok(());
    }
    let advance = letters[&ch].1;
    let width = axes.width.map_or(0, |_| width_advance_delta(advance));
    let advance_changes = |parts: &Vec<AxisPart>| {
        let default = parts.last().map_or(0, |(_, deltas)| i32::from(advance_delta(deltas)));
        let width = parts.iter().find(|(axis, _)| axis.is_some() && *axis == axes.width).map_or(0, |(_, deltas)| i32::from(advance_delta(deltas)));
        [default, default + width]
    };
    let advances = masters::AdvanceChanges {
        regular: [i32::from(advance), i32::from(advance) + i32::from(width)],
        changes: fitted.iter().map(advance_changes).collect(),
    };
    let points: Vec<_> = regular.contours.iter().flat_map(|contour| contour.iter()).map(|p| [p.x, p.y].map(f64::from)).collect();
    let changed = |parts: &Vec<AxisPart>| parts.last().into_iter().flat_map(|(_, deltas)| deltas).map(|d| [d.x, d.y].map(f64::from)).collect();
    masters::check_between(letters, ch, drawn, &points, &fitted.iter().map(changed).collect::<Vec<_>>(), &advances)
}

fn check_glyph_tuples(plan: &Plan, ch: char, tuples: &mut Vec<GlyphDeltas>) -> Result<(), String> {
    omit_zero_tuples(plan, tuples);
    if tuples.len() > MAX_GLYPH_TUPLES {
        return Err(too_many_masters(ch));
    }
    Ok(())
}

fn omit_zero_tuples(plan: &Plan, tuples: &mut Vec<GlyphDeltas>) {
    if plan.optical.is_some() {
        tuples.retain(|tuple| tuple.deltas.iter().any(|delta| delta.x != 0 || delta.y != 0));
    }
}

/// The most variations of one TrueType glyph that every reader of the font takes. Some leave out a glyph that has more.
const MAX_GLYPH_TUPLES: usize = 32;

/// The error for a glyph whose masters give it more variations than a font reader takes.
fn too_many_masters(ch: char) -> String {
    format!("Use fewer masters for this glyph, or turn off the width or slant axis.\n{ch}")
}

/// What the `earlier` variations, each with its share at the place of a drawing, leave of the `total` change there.
/// `default` holds the change without the width and slant axes and the variation for it. A font reader adds that
/// variation to the one of the width axis and rounds their sum once, so the two are fitted together.
fn remaining(
    total: &[GlyphDelta],
    earlier: &[(&[GlyphDelta], f64)],
    default: Option<(&[GlyphDelta], &[GlyphDelta])>,
) -> Result<Vec<GlyphDelta>, String> {
    if earlier.is_empty() {
        return Ok(total.to_vec());
    }
    let left = |index: usize, delta: &GlyphDelta, coordinate: fn(&GlyphDelta) -> i16| {
        let at = |deltas: &[GlyphDelta]| deltas.get(index).map_or(0., |delta| f64::from(coordinate(delta)));
        let before: f64 = earlier.iter().map(|(deltas, share)| at(deltas) * share).sum();
        let default = default.map_or(0., |(change, fitted)| at(change) - at(fitted));
        // Font readers round half a unit up.
        let left = f64::from(coordinate(delta)) + default - (before + 0.5).floor();
        let fits = (f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&left);
        fits.then_some(left as i16).ok_or("Draw the masters of a glyph closer together in size.")
    };
    total
        .iter()
        .enumerate()
        .map(|(index, delta)| Ok(GlyphDelta::required(left(index, delta, |point| point.x)?, left(index, delta, |point| point.y)?)))
        .collect()
}

fn add_width_slant_deltas(tuples: &mut Vec<GlyphDeltas>, outline: &SimpleGlyph, advance: u16, axes: &Axes) -> Result<(), String> {
    let (width_axis, slant_axis) = (axes.width, axes.slant);
    if width_axis.is_none() && slant_axis.is_none() {
        return Ok(());
    }
    let support = |axis| axes.support(&masters::REGULAR_REGION, Some(axis));
    let points: Vec<_> = outline.contours.iter().flat_map(|contour| contour.iter()).collect();
    if points.len() > 12000 {
        return Err("Simplify the variable glyph to at most 12,000 points.".into());
    }
    if let Some(axis) = width_axis {
        let deltas = points.iter().map(|point| GlyphDelta::required((f64::from(point.x) * -0.25).round() as i16, 0));
        tuples.push(GlyphDeltas::new(support(axis), axis_deltas(deltas, width_advance_delta(advance))));
    }
    if let Some(axis) = slant_axis {
        let shear = 12_f64.to_radians().tan();
        let deltas = points.iter().map(|point| GlyphDelta::required((f64::from(point.y) * shear).round() as i16, 0));
        tuples.push(GlyphDeltas::new(support(axis), axis_deltas(deltas, 0)));
    }
    Ok(())
}
fn axis_deltas(deltas: impl Iterator<Item = GlyphDelta>, advance: i16) -> Vec<GlyphDelta> {
    deltas.chain([GlyphDelta::required(0, 0), GlyphDelta::required(advance, 0), GlyphDelta::required(0, 0), GlyphDelta::required(0, 0)]).collect()
}

fn advance_delta(deltas: &[GlyphDelta]) -> i16 {
    deltas.iter().rev().nth(2).map_or(0, |delta| delta.x)
}

fn width_advance_delta(advance: u16) -> i16 {
    (f64::from(advance) * WIDTH).round() as i16
}

const WIDTH: f64 = -0.25;

fn shear() -> f64 {
    12_f64.to_radians().tan()
}

fn cross(coordinate: fn(&GlyphDelta) -> i16, factor: f64, point: &GlyphDelta, delta: &GlyphDelta) -> f64 {
    let base = f64::from(coordinate(point));
    ((base + f64::from(coordinate(delta))) * factor).round() - (base * factor).round()
}

/// What a drawing adds at the end of the width axis and at the end of the slant axis, each with the place of the axis.
fn combined_axes(axes: &Axes, base: &[GlyphDelta], master: &[GlyphDelta]) -> Vec<AxisPart> {
    let cross_deltas = |coordinate: fn(&GlyphDelta) -> i16, factor: f64| {
        base.iter().zip(master).map(|(point, delta)| GlyphDelta::required(cross(coordinate, factor, point, delta) as i16, 0)).collect()
    };
    let mut result = Vec::new();
    if axes.width.is_some() {
        result.push((axes.width, cross_deltas(|point| point.x, WIDTH)));
    }
    if axes.slant.is_some() {
        result.push((axes.slant, cross_deltas(|point| point.y, shear())));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_styles_and_additional_axes_reach_the_exported_font() -> Result<(), String> {
        let mut glyphs = sample();
        Features { style: Style::BoldItalic, italic_angle: -12, ..Default::default() }.apply(&mut glyphs)?;
        let font = export(&glyphs, "Family Proof", "", "otf")?;
        let face = ttf_parser::Face::parse(&font, 0).map_err(|e| e.to_string())?;
        assert!(face.is_bold() && face.is_italic());
        assert_eq!(face.weight().to_number(), 700);
        assert_eq!(face.italic_angle(), -12.);
        let cff = face.raw_face().table(ttf_parser::Tag::from_bytes(b"CFF ")).ok_or("Missing CFF table")?;
        assert!(cff.windows(3).any(|bytes| bytes == [127, 12, 2]));
        let svg = export(&glyphs, "Family Proof", "", "svg")?;
        assert!(std::str::from_utf8(&svg).map_err(|e| e.to_string())?.contains(r#"slope="-12""#));
        assert!(
            Features { weight_masters: "A=B".into(), weight_instances: BTreeMap::from([(650, "Medium Italic".into())]), ..Default::default() }
                .apply(&mut glyphs)
                .is_err()
        );
        Features {
            width_axis: true,
            slant_axis: true,
            weight_masters: "A=B".into(),
            intermediate_masters: BTreeMap::from([(650, "A=C".into())]),
            weight_instances: BTreeMap::from([(650, "Medium".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let font = export(&glyphs, "Family Proof", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&font, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        assert_eq!(face.variation_axes().len(), 3);
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 650.).ok_or("Missing weight axis")?;
        assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(450));
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        assert!(face.glyph_bounding_box(id).is_some_and(|r| (337..=339).contains(&r.x_max)));
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
        assert!(face.glyph_bounding_box(id).is_some_and(|r| r.x_max > 339));
        Ok(())
    }
    use crate::formats::export;
    use craft_geom::{Rect, Shape};
    fn sample() -> Letters {
        let rect = |w| (Rect::new(20., 0., w, 650.).to_path(0.1), 600);
        Letters::from([('f', rect(180.)), ('i', rect(90.)), ('ﬁ', rect(340.)), ('A', rect(300.)), ('B', rect(500.)), ('C', rect(450.))])
    }

    #[test]
    fn variable_otf_preserves_cubic_weight_masters_and_combined_axes() -> Result<(), String> {
        let mut glyphs = sample();
        glyphs.glyphs.get_mut(&'B').unwrap().1 = 800;
        glyphs.glyphs.get_mut(&'C').unwrap().1 = 700;
        Features {
            width_axis: true,
            slant_axis: true,
            weight_masters: "A=B".into(),
            intermediate_masters: BTreeMap::from([(650, "A=C".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Cubic Proof", "", "otf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        assert!(face.tables().cff2.is_some());
        assert!(face.tables().hvar.is_some());
        assert!(face.tables().gvar.is_none(), "CFF2 uses CharString variation data");
        let id = face.glyph_index('A').ok_or("Missing A")?;
        assert_eq!(face.variation_axes().len(), 3);
        for (weight, right, advance) in [(400., 300, 600), (650., 450, 700), (900., 500, 800)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or("Missing weight axis")?;
            assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(right));
            assert_eq!(face.glyph_hor_advance(id), Some(advance));
        }
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(375));
        assert_eq!(face.glyph_hor_advance(id), Some(600));
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
        assert!(face.glyph_bounding_box(id).is_some_and(|r| r.x_max > 500));
        assert_eq!(face.glyph_hor_advance(id), Some(600));
        Ok(())
    }

    #[test]
    fn variable_otf_obtains_switching_side_bearings_from_the_cubic_outline() -> Result<(), String> {
        let mut triangle = craft_geom::BezPath::new();
        triangle.move_to((0., 0.));
        triangle.line_to((-100., 1000.));
        triangle.line_to((200., 0.));
        triangle.close_path();
        let mut glyphs = Letters::from([('A', (triangle.clone(), 600))]);
        Features { slant_axis: true, ..Default::default() }.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Slant Proof", "", "otf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let hvar = face.raw_face().table(ttf_parser::Tag::from_bytes(b"HVAR")).ok_or("Missing HVAR")?;
        assert_eq!(&hvar[12..20], &[0; 8], "Cubic outline bounds supply side bearings when extrema can switch");
        for (slant, left) in [(0., -100), (-6., 0), (-12., 0)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), slant).ok_or("Missing slant axis")?;
            assert_eq!(face.glyph_bounding_box(id).map(|bounds| bounds.x_min), Some(left));
            assert_eq!(face.glyph_hor_advance(id), Some(600));
        }
        let mut glyphs = Letters::from([('A', (triangle, 600))]);
        Features { width_axis: true, ..Default::default() }.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Width Proof", "", "otf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let hvar = face.raw_face().table(ttf_parser::Tag::from_bytes(b"HVAR")).ok_or("Missing HVAR")?;
        assert_ne!(&hvar[12..16], &[0; 4], "Positive width scaling retains linear side-bearing maps");
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        // Verify the stored metric and HVAR delta directly; ttf-parser's negative
        // side-bearing convenience accessor adds 0.5 before truncation toward zero.
        assert_eq!(face.tables().hmtx.and_then(|hmtx| hmtx.side_bearing(id)), Some(-100));
        assert_eq!(face.tables().hvar.and_then(|hvar| hvar.left_side_bearing_offset(id, face.variation_coordinates())), Some(25.0));
        assert_eq!(face.glyph_bounding_box(id).map(|bounds| bounds.x_min), Some(-75));
        assert_eq!(face.glyph_hor_advance(id), Some(450));
        Ok(())
    }

    #[test]
    fn linked_metrics_measure_the_exported_advance_of_positioned_marks() -> Result<(), String> {
        use craft_font_metrics::{Link, Links, Metric};

        let mark = '\u{300}';
        let rect = |width, advance| (Rect::new(20., 0., width, 650.).to_path(0.1), advance);
        let drawing = || Letters::from([('A', rect(300., 600)), ('B', rect(500., 600)), (mark, rect(70., 100))]);
        let mut glyphs = drawing();
        let mut features = Features {
            glyph_metric_links: BTreeMap::from([('B', Links { advance: Some(Link::new(mark.to_string(), Metric::Advance)), ..Default::default() })]),
            ..Default::default()
        };
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&'B'].advance, 100, "an unpositioned mark retains its measured advance");
        features.base_anchors = "A=top:100:650".into();
        features.mark_anchors = format!("{mark}=top:30:0");
        features.glyph_metrics = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(features.glyph_metrics[&'B'].advance, 0, "the link measures the mark as exported");
        assert!(!features.glyph_metrics.contains_key(&mark), "the source has no custom metrics");
        let mut positioned = drawing();
        features.apply(&mut positioned)?;
        assert_eq!(positioned[&mark].1, 0, "positioning supplies the default zero advance");
        assert_eq!(positioned[&'B'].1, positioned[&mark].1, "the linked glyph follows the exported source");
        features.glyph_metrics.insert(mark, GlyphMetrics { advance: 0, left_bearing: 20 });
        features.glyph_metrics = features.updated_linked_metrics(&glyphs)?;
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs[&'B'].1, glyphs[&mark].1);
        assert_eq!(glyphs[&mark].1, 0);
        features.glyph_metrics.get_mut(&mark).ok_or("Missing custom mark metrics")?.advance = 100;
        assert!(features.apply(&mut glyphs).is_err(), "invalid explicit metrics still fail export validation");
        Ok(())
    }

    #[test]
    fn metrics_of_a_positioned_mark_start_with_no_advance_and_keep_none_when_one_side_is_linked() -> Result<(), String> {
        use craft_font_metrics::{Link, Links, Metric};

        let mark = '\u{300}';
        let rect = |width, advance| (Rect::new(20., 0., 20. + width, 650.).to_path(0.1), advance);
        let drawing = || Letters::from([('A', rect(300., 600)), ('B', rect(500., 600)), (mark, rect(70., 100)), ('\u{301}', rect(70., 100))]);
        let glyphs = drawing();
        let mut features = Features::default();
        assert_eq!(features.default_metrics(&glyphs, mark)?, GlyphMetrics { advance: 100, left_bearing: 20 });
        features.base_anchors = "A=top:100:650".into();
        assert_eq!(features.default_metrics(&glyphs, mark)?.advance, 100, "no mark attaches to the base anchor");
        features.mark_anchors = format!("{mark}=top:30:0");
        assert_eq!(features.default_metrics(&glyphs, mark)?, GlyphMetrics { advance: 0, left_bearing: 20 });
        assert_eq!(features.default_metrics(&glyphs, '\u{301}')?.advance, 0, "a mark without an anchor is still a mark");
        assert_eq!(features.default_metrics(&glyphs, 'A')?.advance, 600);
        assert!(features.default_metrics(&glyphs, 'Z').is_err());

        let link = |glyph: char, metric, scale, offset| Some(Link { glyph: glyph.to_string(), metric, scale, offset });
        features.glyph_metric_links = BTreeMap::from([
            (mark, Links { left: link('A', Metric::Left, 1., 10.), ..Default::default() }),
            ('B', Links { left: link(mark, Metric::Right, -1., 0.), ..Default::default() }),
        ]);
        let updated = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(updated[&mark], GlyphMetrics { advance: 0, left_bearing: 30 });
        assert_eq!(updated[&'B'], GlyphMetrics { advance: 680, left_bearing: 100 }, "the right bearing of the mark follows its left one");
        // An advance that was set before the anchors were entered goes to 0 with the update.
        features.glyph_metrics.insert(mark, GlyphMetrics { advance: 100, left_bearing: 20 });
        assert_eq!(features.updated_linked_metrics(&glyphs)?, updated);
        features.glyph_metrics = updated;
        features.apply(&mut drawing())?;

        // The advance is fixed, so a bearing can follow it.
        features.glyph_metric_links = [(mark, Links { left: link(mark, Metric::Advance, 1., 40.), ..Default::default() })].into();
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&mark], GlyphMetrics { advance: 0, left_bearing: 40 });
        // A mark that is centered on its origin stays so when one bearing follows the other.
        let centered = GlyphMetrics { advance: 0, left_bearing: -35 };
        features.glyph_metrics.insert(mark, centered);
        features.glyph_metric_links = [(mark, Links { left: link(mark, Metric::Right, 1., 0.), ..Default::default() })].into();
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&mark], centered);
        // The bearing can also follow the other one through B.
        features.glyph_metric_links = BTreeMap::from([
            (mark, Links { left: link('B', Metric::Left, 1., 0.), ..Default::default() }),
            ('B', Links { left: link(mark, Metric::Right, 1., 0.), ..Default::default() }),
        ]);
        let updated = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(updated[&mark], centered);
        assert_eq!(updated[&'B'], GlyphMetrics { advance: 545, left_bearing: -35 });
        // Another mark keeps its advance of 0 while the first one is centered.
        let second = '\u{301}';
        features.glyph_metric_links = BTreeMap::from([
            (mark, Links { left: link(mark, Metric::Right, 1., 0.), ..Default::default() }),
            (second, Links { left: link('A', Metric::Left, 1., 10.), ..Default::default() }),
        ]);
        features.glyph_metrics = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(features.glyph_metrics[&mark], centered);
        assert_eq!(features.glyph_metrics[&second], GlyphMetrics { advance: 0, left_bearing: 30 });
        features.apply(&mut drawing())?;
        // The advance that the first mark gets can lead back to the second one, which then reads its bearing as measured too.
        features.glyph_metrics = BTreeMap::from([(mark, centered), (second, GlyphMetrics { advance: 0, left_bearing: 20 })]);
        features.glyph_metric_links = BTreeMap::from([
            (mark, Links { left: link('B', Metric::Advance, 1., 0.), ..Default::default() }),
            ('B', Links { left: link(mark, Metric::Right, 1., 0.), right: link(second, Metric::Right, 1., 0.), ..Default::default() }),
            (second, Links { left: link(mark, Metric::Advance, 1., 0.), ..Default::default() }),
        ]);
        let updated = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(updated[&'B'], GlyphMetrics { advance: 375, left_bearing: -35 });
        assert_eq!(updated[&mark], GlyphMetrics { advance: 410, left_bearing: 375 });
        assert_eq!(updated[&second], GlyphMetrics { advance: 390, left_bearing: 410 });
        features.glyph_metrics = BTreeMap::from([(mark, centered)]);
        features.glyph_metric_links = BTreeMap::from([(mark, Links { left: link('B', Metric::Left, 1., 0.), ..Default::default() })]);

        features.glyph_metric_links.insert('B', Links { left: link(mark, Metric::Left, 1., 0.), ..Default::default() });
        assert_eq!(features.updated_linked_metrics(&glyphs), Err(craft_font_metrics::Error::Cycle("B".into(), Metric::Left).to_string()));

        features.glyph_metric_links = [(mark, Links { right: link('A', Metric::Right, 1., 0.), ..Default::default() })].into();
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&mark], GlyphMetrics { advance: 0, left_bearing: -350 });
        // A link of the advance itself stays as entered, and export says what is wrong with it.
        features.glyph_metric_links = [(mark, Links { advance: link('A', Metric::Advance, 1., 0.), ..Default::default() })].into();
        features.glyph_metrics = features.updated_linked_metrics(&glyphs)?;
        assert_eq!(features.glyph_metrics[&mark].advance, 600);
        assert!(features.apply(&mut drawing()).is_err_and(|error| error.starts_with("Use an advance of 0")));

        // A mark without an anchor has no advance either, and a combining character with only a base anchor keeps its own.
        let other = '\u{301}';
        features.glyph_metrics.clear();
        features.glyph_metric_links = [(other, Links { left: link('A', Metric::Left, 1., 10.), ..Default::default() })].into();
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&other], GlyphMetrics { advance: 0, left_bearing: 30 });
        features.base_anchors = format!("A=top:100:650,{other}=top:30:650");
        assert_eq!(features.default_metrics(&glyphs, other)?.advance, 100);
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&other], GlyphMetrics { advance: 110, left_bearing: 30 });

        // Without positioned marks, a link of one side changes the advance.
        features.mark_anchors.clear();
        features.glyph_metrics.clear();
        features.glyph_metric_links = [(mark, Links { left: link('A', Metric::Left, 1., 10.), ..Default::default() })].into();
        assert_eq!(features.updated_linked_metrics(&glyphs)?[&mark], GlyphMetrics { advance: 110, left_bearing: 30 });
        Ok(())
    }

    #[derive(Default)]
    struct OutlinePoints(Vec<(f32, f32)>);

    impl ttf_parser::OutlineBuilder for OutlinePoints {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push((x, y));
        }

        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push((x, y));
        }

        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.0.extend([(x1, y1), (x, y)]);
        }

        fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
            self.0.extend([(x1, y1), (x2, y2), (x, y)]);
        }

        fn close(&mut self) {}
    }

    fn outline_points(face: &ttf_parser::Face<'_>, id: ttf_parser::GlyphId) -> Result<Vec<(f32, f32)>, String> {
        let mut points = OutlinePoints::default();
        face.outline_glyph(id, &mut points).ok_or("Missing glyph outline")?;
        Ok(points.0)
    }

    #[test]
    fn variable_otf_keeps_a_thin_contour_alongside_wider_art() -> Result<(), String> {
        let mut glyphs = sample();
        let mut alternate = craft_geom::Rect::new(100., 0., 200., 200.).to_path(0.1);
        alternate.extend(craft_geom::Rect::new(2., 400., 3., 700.).to_path(0.1));
        glyphs.named_glyphs.insert("A.alt".into(), (alternate, 700));
        Features {
            width_axis: true,
            variation_sequences: vec![VariationSequence { base: 'A', selector: '\u{FE01}', glyph: Some("A.alt".into()) }],
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Narrow Alternate", "", "otf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let alternate = face.glyph_variation_index('A', '\u{FE01}').ok_or("Missing named alternate")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        let points = outline_points(&face, alternate)?;
        let upper: Vec<_> = points.iter().filter(|(_, y)| *y > 300.).map(|(x, _)| *x).collect();
        let left = upper.iter().copied().reduce(f32::min).ok_or("Missing upper contour")?;
        let right = upper.iter().copied().reduce(f32::max).ok_or("Missing upper contour")?;
        assert!(right > left, "the upper contour retains positive width");
        assert!(points.iter().any(|(x, y)| *x > 50. && *y < 250.), "the wider lower contour stays in place");
        Ok(())
    }

    #[test]
    fn variable_otf_refuses_a_contour_that_reverses_on_the_grid() -> Result<(), String> {
        let thin = craft_geom::BezPath::from_svg("M0,0 L1.49,2 L1.51,3 Z").map_err(|error| error.to_string())?;
        let mut glyphs = Letters::from([('A', (thin, 600))]);
        Features { width_axis: true, ..Default::default() }.apply(&mut glyphs)?;
        let error = export(&glyphs, "Thin Contour", "", "otf").expect_err("rounding reverses the contour");
        assert!(error.contains("winding") && error.ends_with("\nA"), "{error}");
        Ok(())
    }

    #[test]
    fn variable_fonts_reject_weight_master_winding_that_changes_on_the_grid() -> Result<(), String> {
        let outer = "M-20,-20 L-20,20 L20,20 L20,-20 Z";
        let base = craft_geom::BezPath::from_svg(&format!("{outer} M0,0 L1,2 L1,3 Z")).map_err(|error| error.to_string())?;
        let heavy = craft_geom::BezPath::from_svg(&format!("{outer} M0,0 L1.49,2 L1.51,3 Z")).map_err(|error| error.to_string())?;
        let mut glyphs = Letters::from([('A', (base, 600)), ('B', (heavy, 600))]);
        Features { weight_masters: "A=B".into(), ..Default::default() }.apply(&mut glyphs)?;
        for format in ["otf", "ttf", "woff", "woff2"] {
            let error = export(&glyphs, "Weight Counter", "", format).expect_err("rounding reverses the heavy counter");
            assert!(error.contains("winding") && error.contains("\nA=B"), "{format}: {error}");
        }
        Ok(())
    }

    #[test]
    fn variable_ttf_keeps_crossing_weight_masters_whose_rounded_lobes_balance() -> Result<(), String> {
        let bow = |svg| craft_geom::BezPath::from_svg(svg).map_err(|error| error.to_string());
        let (base, heavy) = (bow("M0,0 L10.2,0 L0,20 L10,20 Z")?, bow("M0,0 L12.2,0 L0,20 L12,20 Z")?);
        let mut glyphs = Letters::from([('A', (base, 600)), ('B', (heavy, 600))]);
        Features { weight_masters: "A=B".into(), ..Default::default() }.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Crossing", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).ok_or("Missing weight axis")?;
        assert_eq!(face.glyph_bounding_box(id).map(|bounds| bounds.x_max), Some(12));
        Ok(())
    }

    #[test]
    fn intermediate_master_reaches_its_fixed_point_weight_peak() -> Result<(), String> {
        let mut glyphs = sample();
        Features { weight_masters: "A=B".into(), intermediate_masters: BTreeMap::from([(407, "A=C".into())]), ..Default::default() }
            .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let master = face.glyph_index('C').ok_or("Missing C")?;
        // Weight 407 rounds to 918 in 16.16 and converts to 230 in 2.14.
        let coordinate = 230_i16;
        let weight = 400. + (f32::from(coordinate) + 0.25) * 500. / 16384.;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or("Missing weight axis")?;
        assert_eq!(face.variation_coordinates(), &[ttf_parser::NormalizedCoordinate::from(coordinate)]);
        assert_eq!(outline_points(&face, id)?, outline_points(&face, master)?);
        Ok(())
    }

    #[test]
    fn combined_axes_preserve_rounded_weight_master_values() -> Result<(), String> {
        let rect = |w, h, advance| (Rect::new(20., 0., w, h).to_path(0.1), advance);
        let mut glyphs = Letters::from([('A', rect(302., 650., 602)), ('B', rect(304., 652., 604)), ('C', rect(305., 653., 605))]);
        Features {
            width_axis: true,
            slant_axis: true,
            weight_masters: "A=B".into(),
            intermediate_masters: BTreeMap::from([(650, "A=C".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        for (weight, advance, right) in [(650., 454, 229), (900., 453, 228)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or("Missing weight axis")?;
            assert_eq!(face.glyph_hor_advance(id), Some(advance));
            assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(right));
        }
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 100.).ok_or("Missing width axis")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
        assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(443));
        Ok(())
    }

    #[test]
    fn width_and_slant_together_reach_the_intermediate_weight_master() -> Result<(), String> {
        let rect = |w, h, advance| (Rect::new(20., 0., w, h).to_path(0.1), advance);
        for heavy_right in [304., 303.] {
            let mut glyphs = Letters::from([('A', rect(300., 650., 600)), ('B', rect(heavy_right, 654., 604)), ('C', rect(302., 652., 602))]);
            Features {
                width_axis: true,
                slant_axis: true,
                weight_masters: "A=B".into(),
                intermediate_masters: BTreeMap::from([(650, "A=C".into())]),
                ..Default::default()
            }
            .apply(&mut glyphs)?;
            let bytes = export(&glyphs, "Sample", "", "ttf")?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let id = face.glyph_index('A').ok_or("Missing A")?;
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 650.).ok_or("Missing weight axis")?;
            face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
            face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
            // Width and slant move C's top-right corner at (302, 652) to 302 - 76 + 139.
            assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(365), "B right edge {heavy_right}");
        }
        Ok(())
    }

    #[test]
    fn eight_intermediate_masters_with_width_and_slant_keep_their_outlines() -> Result<(), String> {
        // A glyph with eight intermediate weights and both axes stays readable, and its masters keep exact bounds.
        let boxes = |w, h, w2, h2| {
            let mut path = Rect::new(20., 0., w, h).to_path(0.1);
            path.extend(Rect::new(400., 0., w2, h2).path_elements(0.1));
            (path, 700)
        };
        let mut glyphs =
            Letters::from([('A', boxes(300., 650., 600., 640.)), ('B', boxes(304., 654., 603., 652.)), ('C', boxes(302., 652., 601., 646.))]);
        Features {
            width_axis: true,
            slant_axis: true,
            weight_masters: "A=B".into(),
            intermediate_masters: (1..=8).map(|step| (400 + step * 50, "A=C".into())).collect(),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        let rightmost_x = |face: &ttf_parser::Face<'_>| outline_points(face, id).map(|points| points.into_iter().map(|(x, _)| x).reduce(f32::max));
        assert_eq!(rightmost_x(&face)?, Some(600.0));
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 650.).ok_or("Missing weight axis")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
        // Width and slant move the second box's top-right corner at (601, 646) to 601 - 150 + 137.
        assert_eq!(rightmost_x(&face)?, Some(588.0));
        Ok(())
    }

    #[test]
    fn the_width_axis_narrows_a_space_of_any_advance() -> Result<(), String> {
        let mut glyphs = sample();
        let font_metrics = FontMetrics { space_advance: 420, ..Default::default() };
        Features { width_axis: true, font_metrics, ..Default::default() }.apply(&mut glyphs)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&glyphs, "Space Proof", "", format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let space = face.glyph_index(' ').ok_or("Missing space")?;
            assert_eq!(face.glyph_hor_advance(space), Some(420), "{format}");
            face.set_variation(ttf_parser::Tag::from_bytes(b"wdth"), 75.).ok_or("Missing width axis")?;
            assert_eq!(face.glyph_hor_advance(space), Some(315), "{format}: the space keeps three quarters of its advance");
        }
        Ok(())
    }

    #[test]
    fn slant_preserves_intermediate_weight_master_advance() -> Result<(), String> {
        let rect = |advance| (Rect::new(20., 0., 302., 650.).to_path(0.1), advance);
        let middle_advance = 605;
        let mut glyphs = Letters::from([('A', rect(602)), ('B', rect(601)), ('C', rect(middle_advance))]);
        Features {
            slant_axis: true,
            weight_masters: "A=B".into(),
            intermediate_masters: BTreeMap::from([(650, "A=C".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Sample", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 650.).ok_or("Missing weight axis")?;
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), 0.).ok_or("Missing slant axis")?;
        let upright_advance = face.glyph_hor_advance(id);
        face.set_variation(ttf_parser::Tag::from_bytes(b"slnt"), -12.).ok_or("Missing slant axis")?;
        assert_eq!(face.glyph_hor_advance(id), upright_advance);
        assert_eq!(upright_advance, Some(middle_advance));
        Ok(())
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
        for kind in ["ttf", "otf"] {
            let bytes = export(&glyphs, "Sample", "", kind)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let id = face.glyph_index('A').ok_or("Missing A")?;
            assert!(face.tables().gsub.is_some());
            assert!(face.is_color_glyph(id));
            if kind == "otf" {
                assert!(face.tables().cff2.is_some());
                assert!(face.tables().hvar.is_some());
            }
            let head = face.raw_face().table(ttf_parser::Tag::from_bytes(b"head")).ok_or("Missing head")?;
            assert_ne!(head[17] & 2, 0);
            for (w, x) in [(400., 300), (650., 400), (900., 500)] {
                face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), w).ok_or("Missing weight axis")?;
                assert_eq!(face.glyph_bounding_box(id).map(|r| r.x_max), Some(x));
            }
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

    /// A text layout in exported font `bytes` of family `family`, with the database that holds it.
    fn caret_layout(bytes: Vec<u8>, family: &str, text: &str) -> (vectorcraft_text::FontDb, vectorcraft_text::TextLayout) {
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let style = vectorcraft_doc::CharStyle { font_family: family.into(), size: 100.0, ..Default::default() };
        let layout = vectorcraft_text::layout(&db, &vectorcraft_text::TextObject::point(kurbo::Point::ZERO, text, style));
        (db, layout)
    }

    #[test]
    fn ligature_carets_place_the_caret_and_selection_in_text() -> Result<(), String> {
        let mut glyphs = sample();
        Features { ligatures: "fi=ﬁ".into(), ligature_carets: "ﬁ=150".into(), ..Default::default() }.apply(&mut glyphs)?;
        for kind in ["ttf", "otf"] {
            let (_, layout) = caret_layout(export(&glyphs, "Caret Proof", "", kind)?, "Caret Proof", "fi");
            assert_eq!(layout.glyphs.len(), 1, "{kind}: f and i form one glyph");
            let glyph = &layout.glyphs[0];
            assert_eq!(glyph.carets.len(), 1, "{kind}");
            assert!((glyph.carets[0].1 - 0.25).abs() < 1e-9, "{kind}: the caret stands at 150 of 600 units: {:?}", glyph.carets);
            let caret = vectorcraft_text::caret_position(&layout, 1).0.x;
            assert!((caret - glyph.advance * 0.25).abs() < 1e-6, "{kind}: caret at {caret}");
            let quads = vectorcraft_text::selection_quads(&layout, 0, 1);
            assert_eq!(quads.len(), 1, "{kind}");
            assert!((quads[0][1].x - quads[0][0].x - glyph.advance * 0.25).abs() < 1e-6, "{kind}: selecting f ends at the caret: {quads:?}");
        }
        Ok(())
    }

    #[test]
    fn mark_positioning_preserves_variable_ligature_carets() -> Result<(), String> {
        use skrifa::{MetadataProvider, raw::TableProvider};

        let rect = |width, advance| (Rect::new(20., 0., width, 650.).to_path(0.1), advance);
        let mark = '\u{300}';
        let entries = [('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(640., 900)), (mark, rect(70., 100))];
        let mut glyphs = Letters::from(entries);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=150".into(),
            weight_masters: "ﬁ=W".into(),
            base_anchors: "f=top:100:650".into(),
            mark_anchors: format!("{mark}=top:30:0"),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Mark Proof", "", "ttf")?;
        let font = skrifa::FontRef::new(&bytes).map_err(|e| e.to_string())?;
        let gdef = font.gdef().map_err(|e| e.to_string())?;
        let ligature = font.charmap().map('ﬁ').ok_or("Missing ligature glyph")?;
        let caret_index = gdef.lig_caret_list().and_then(Result::ok).and_then(|list| list.coverage().ok()?.get(ligature));
        assert!(caret_index.is_some(), "GDEF contains the ligature's caret list entry");
        let mark = font.charmap().map(mark).ok_or("Missing combining mark glyph")?;
        let mark_class = gdef.glyph_class_def().and_then(Result::ok).map(|classes| classes.get(mark));
        assert_eq!(mark_class, Some(3), "GDEF classifies the combining glyph as a mark");
        assert!(matches!(gdef.item_var_store(), Some(Ok(_))), "GDEF contains the caret variation store");
        Ok(())
    }

    #[test]
    fn variable_ligature_carets_follow_the_advance() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs = Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(640., 900))]);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=150".into(),
            weight_masters: "ﬁ=W".into(),
            weight_instances: BTreeMap::from([(900, "Black".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Weight", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let carets = |style| db.face("Caret Weight", style).and_then(|face| face.ligature_carets(gid, 1));
        assert_eq!(carets("Regular"), Some(vec![150.]));
        assert_eq!(carets("Black"), Some(vec![225.]), "the caret keeps its share of the heavier glyph's 900-unit advance");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_are_validated() -> Result<(), String> {
        let mut glyphs = sample();
        let apply = |ligatures: &str, carets: &str, glyphs: &mut Letters| {
            Features { ligatures: ligatures.into(), ligature_carets: carets.into(), ..Default::default() }.apply(glyphs)
        };
        apply("fi=ﬁ,ffi=A", "ﬁ=100,A=100+200", &mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('ﬁ', vec![100]), ('A', vec![100, 200])]));
        for (ligatures, carets) in [
            ("fi=ﬁ", "A=100"),
            ("fi=ﬁ", "ﬁ=100+200"),
            ("ffi=ﬁ", "ﬁ=100"),
            ("fi=ﬁ", "ﬁ=0"),
            ("fi=ﬁ", "ﬁ=-5"),
            ("fi=ﬁ", "ﬁ=1.5"),
            ("ffi=ﬁ", "ﬁ=300+200"),
            ("ffi=ﬁ", "ﬁ=200+200"),
            ("fi=ﬁ", "ﬁ=100,ﬁ=200"),
            ("fi=ﬁ", "ﬁ"),
        ] {
            assert!(apply(ligatures, carets, &mut sample()).is_err(), "{ligatures} with {carets}");
        }
        apply("fi=ﬁ,ffi=ﬁ", "", &mut glyphs)?;
        let conflict = apply("fi=ﬁ,ffi=ﬁ", "ﬁ=100", &mut glyphs).err().ok_or("Conflicting ligatures were accepted")?;
        assert!(conflict.ends_with("\nfi, ffi"), "the message names both substitutions: {conflict}");
        let count = apply("ffi=ﬁ", "ﬁ=100", &mut glyphs).err().ok_or("A short caret list was accepted")?;
        assert!(count.ends_with("\nﬁ=100") && !count.lines().next().is_some_and(|key| key.contains(char::is_numeric)), "{count}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_reject_unanchored_marks_when_positioning_marks() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{300}', '\u{301}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features {
            ligatures: "fi=\u{301}".into(),
            ligature_carets: "\u{301}=100".into(),
            base_anchors: "A=top:300:650".into(),
            mark_anchors: "\u{300}=top:30:0".into(),
            ..Default::default()
        };
        features.validate_draft(&mut glyphs, false)?;
        let expected = "Set carets only on ligature glyphs that are not combining marks.\n\u{301}";
        let error = validate_ligature_caret_bounds(&glyphs, |ch| glyphs[&ch].1).err().ok_or("Settings accepted carets on an unanchored mark")?;
        assert_eq!(error, expected);

        features.apply(&mut glyphs)?;
        let error = export(&glyphs, "Caret Proof", "", "ttf").err().ok_or("Export accepted carets on an unanchored mark")?;
        assert_eq!(error, expected);

        features.mark_anchors.clear();
        features.validate_draft(&mut glyphs, false)?;
        validate_ligature_caret_bounds(&glyphs, |ch| glyphs[&ch].1)?;
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_out_of_order_marks_and_carets_count_reordered_ones() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['a', '\u{315}', '\u{340}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The shaper sorts U+0340 (class 230) before U+0315 (class 232) and keeps the mapped U+0340.
        let mut features = Features { ligatures: "a\u{315}\u{340}=A,fi=A".into(), ligature_carets: "A=100".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with out-of-order marks was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\na\u{340}\u{315}");
        features.ligatures = "a\u{340}\u{315}=A,fi=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a ligature with conflicting counts")?;
        assert_eq!(error, "Substitute ligatures with different numbers of characters to separate glyphs before setting carets.\na\u{340}\u{315}, fi");
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_variation_selector_clusters() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['Å', '\u{30a}', '\u{323}', 'Ạ', '\u{fe00}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // Without the selector, the dot below can sort ahead of the ring in decomposed Å.
        let features = Features { ligatures: "Å\u{323}\u{fe00}=A".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['Å', '\u{323}', '\u{fe00}'].as_slice()), Some(&'A'));
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_hebrew_marks_the_shaper_reorders() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{5d1}', '\u{5b7}', '\u{5b0}', '\u{5bd}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features = Features { ligatures: "\u{5d1}\u{5b7}\u{5b0}\u{5bd}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with out-of-order Hebrew marks was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{5d1}\u{5b7}\u{5bd}\u{5b0}");
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_arabic_marks_the_shaper_reorders() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{628}', '\u{651}', '\u{654}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The modifier hamza above moves before shadda.
        let features = Features { ligatures: "\u{628}\u{651}\u{654}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with out-of-order Arabic marks was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{628}\u{654}\u{651}");
        Ok(())
    }

    #[test]
    fn ligature_rules_compose_hebrew_presentation_forms_without_mark_positioning() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{5d9}', '\u{5b4}', '\u{fb1d}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { ligatures: "\u{5d9}\u{5b4}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a composable Hebrew mark was accepted")?;
        // A one-character ligature input is not allowed, so the error asks for other mapped glyphs.
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\n\u{5d9}\u{5b4}");

        features.base_anchors = "\u{5d9}=top:100:650".into();
        features.mark_anchors = "\u{5b4}=top:30:0".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['\u{5d9}', '\u{5b4}'].as_slice()), Some(&'A'));
        Ok(())
    }

    #[test]
    fn ligature_rules_decompose_through_excluded_composites() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{fb2c}', '\u{5e9}', '\u{5bc}', '\u{5c1}', '\u{5b8}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // U+FB2C decomposes to U+FB49 and shin dot, and U+FB49 to shin and dagesh.
        let features = Features { ligatures: "\u{fb2c}\u{5b8}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a decomposing presentation form was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{5e9}\u{5c1}\u{5bc}\u{5b8}");
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_mapped_composition_exclusions() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{5d9}', '\u{5b4}', '\u{fb1d}', '\u{5d4}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The shaper keeps the mapped U+FB1D, although NFC turns it into U+05D9 U+05B4.
        let features = Features { ligatures: "\u{fb1d}\u{5d4}=A".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['\u{fb1d}', '\u{5d4}'].as_slice()), Some(&'A'));
        Ok(())
    }

    #[test]
    fn contextual_rules_keep_mapped_singletons() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{212b}', 'Å', 'e', '\u{301}', 'é'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The shaper keeps the mapped U+212B, although NFC turns it into U+00C5.
        let mut features = Features { contextual: "A\u{212b}B=C".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        features.contextual = "Ae\u{301}=C".into();
        let error = features.apply(&mut glyphs).err().ok_or("A contextual rule with a composable mark was accepted")?;
        // A contextual rule needs three characters, so `Aé` is not suggested.
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\nAe\u{301}");
        Ok(())
    }

    #[test]
    fn contextual_rules_reject_normalization_that_changes_the_target() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['a', '\u{300}', '\u{315}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features = Features { contextual: "a\u{315}\u{300}=B".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A contextual rule with out-of-order marks was accepted")?;
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\na\u{315}\u{300}");
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_marks_the_shaper_composes() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['e', '\u{301}', '\u{327}', 'é'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { ligatures: "fe\u{301}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a composable mark was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\nfé");
        // U+0327 (class 202) sorts first and its composite with e is not mapped. U+0301 still reaches e.
        features.ligatures = "e\u{301}\u{327}=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a reordered composable mark was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\né\u{327}");
        glyphs.glyphs.remove(&'é');
        features.ligatures = "fe\u{301}=A".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['f', 'e', '\u{301}'].as_slice()), Some(&'A'));
        // A mapped singleton next to its base decomposes, and its part composes with the base.
        for ch in ['\u{340}', '\u{300}', 'À'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        features.ligatures = "A\u{340}=B".into();
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a decomposing mark was accepted")?;
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\nA\u{340}");
        features.ligatures = "fA\u{340}=B".into();
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a decomposing mark was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\nfÀ");
        Ok(())
    }

    #[test]
    fn normalization_errors_suggest_only_inputs_the_rule_accepts() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['a', 'e', '\u{300}', '\u{301}', '\u{340}', 'é'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // `Xé` is no ligature input while X is not mapped.
        let mut features = Features { ligatures: "Xe\u{301}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with an unmapped character was accepted")?;
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\nXe\u{301}");
        glyphs.glyphs.insert('X', drawing);
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a composable mark was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\nXé");
        // Contextual rules take no combining marks, so `aA` with U+0300 is not suggested.
        features = Features { contextual: "aA\u{340}=C".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A contextual rule with a decomposing mark was accepted")?;
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\naA\u{340}");
        Ok(())
    }

    #[test]
    fn ligature_rules_split_sara_am_as_the_shaper_does() -> Result<(), String> {
        for [consonant, tone, nikhahit, sara_aa, sara_am] in
            [['\u{e01}', '\u{e48}', '\u{e4d}', '\u{e32}', '\u{e33}'], ['\u{e81}', '\u{ec8}', '\u{ecd}', '\u{eb2}', '\u{eb3}']]
        {
            let mut glyphs = sample();
            let drawing = glyphs[&'A'].clone();
            for ch in [consonant, tone, nikhahit, sara_am] {
                glyphs.glyphs.insert(ch, drawing.clone());
            }
            let entered = format!("{consonant}{tone}{sara_am}");
            let mut features = Features { ligatures: format!("{entered}=A"), ..Default::default() };
            let error = features.apply(&mut glyphs).err().ok_or("Sara am was accepted without its parts")?;
            assert_eq!(error, format!("Change the mapped glyphs so the shaper keeps the characters of the substitution.\n{entered}"));
            glyphs.glyphs.insert(sara_aa, drawing);
            // The nikhahit moves in front of the tone mark.
            let shaped = format!("{consonant}{nikhahit}{tone}{sara_aa}");
            let error = features.apply(&mut glyphs).err().ok_or("Sara am was accepted in a ligature")?;
            assert_eq!(error, format!("Use the normalized characters in the substitution or change the mapped glyphs.\n{shaped}"));
            features.ligatures = format!("{shaped}=A");
            features.apply(&mut glyphs)?;
            let (_, layout) = caret_layout(export(&glyphs, "Sara Am Proof", "", "ttf")?, "Sara Am Proof", &entered);
            assert_eq!(layout.glyphs.len(), 1, "typed sara am forms the ligature: {entered}");
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_sort_marks_by_the_shaper_classes() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{f40}', '\u{340}', '\u{fc6}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The shaper sorts U+0FC6 after every other mark, although its Unicode class is 220.
        let mut features = Features { ligatures: "\u{f40}\u{340}\u{fc6}=A".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        features.ligatures = "\u{f40}\u{fc6}\u{340}=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with out-of-order marks was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{f40}\u{340}\u{fc6}");
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_vowels_the_khmer_shaper_splits_again() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{1780}', '\u{17be}', '\u{17c1}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // Every spelling with U+17BE gains another U+17C1, so no input text keeps the split form and
        // both spellings stay as entered.
        let mut features = Features { ligatures: "\u{1780}\u{17be}=A".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        features.ligatures = "\u{17c1}\u{1780}\u{17be}=A".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['\u{17c1}', '\u{1780}', '\u{17be}'].as_slice()), Some(&'A'));
        Ok(())
    }

    #[test]
    fn ligature_rules_follow_khmer_prebase_reordering() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['\u{1780}', '\u{1781}', '\u{179a}', '\u{17d2}', '\u{17c1}'].map(|ch| (ch, drawing.clone())));
        let mut features = Features::default();
        for (typed, shaped) in [
            ("\u{1780}\u{17c1}", "\u{17c1}\u{1780}"),
            ("\u{1780}\u{17d2}\u{1781}\u{17c1}", "\u{17c1}\u{1780}\u{17d2}\u{1781}"),
            ("\u{1780}\u{17d2}\u{179a}", "\u{17d2}\u{179a}\u{1780}"),
            ("\u{1780}\u{17d2}\u{179a}\u{17c1}", "\u{17c1}\u{17d2}\u{179a}\u{1780}"),
        ] {
            assert_eq!(suggested_input(&mut glyphs, &mut features, typed)?.as_deref(), Some(shaped));
            assert_eq!(suggested_input(&mut glyphs, &mut features, shaped)?, None);
            assert!(forms_ligature(&glyphs, typed, 'A')?, "{typed}");
        }
        // A pre-base vowel between two bases can belong to the latter syllable.
        assert_eq!(suggested_input(&mut glyphs, &mut features, "\u{1780}\u{17c1}\u{1781}")?, None);
        assert!(forms_ligature(&glyphs, "\u{1780}\u{1781}\u{17c1}", 'A')?);
        for (typed, shaped) in [
            ("\u{1780}\u{1781}\u{17d2}\u{179a}", "\u{1780}\u{17d2}\u{179a}\u{1781}"),
            ("\u{1780}\u{1781}\u{17d2}\u{179a}\u{17c1}", "\u{1780}\u{17c1}\u{17d2}\u{179a}\u{1781}"),
        ] {
            assert_eq!(suggested_input(&mut glyphs, &mut features, typed)?.as_deref(), Some(shaped));
            assert_eq!(suggested_input(&mut glyphs, &mut features, shaped)?, None);
            assert!(forms_ligature(&glyphs, typed, 'A')?, "{typed}");
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_out_of_order_marks_even_with_a_khmer_split_vowel() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{1780}', '\u{315}', '\u{300}', '\u{17be}', '\u{17c1}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { ligatures: "\u{1780}\u{315}\u{300}\u{1780}\u{17be}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Out-of-order marks were accepted with a Khmer split vowel")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{1780}\u{300}\u{315}\u{1780}\u{17be}");
        features.ligatures = "\u{1780}\u{300}\u{315}\u{1780}\u{17be}=A".into();
        features.apply(&mut glyphs)?;
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_jamo_the_shaper_joins() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{1100}', '\u{1161}', '\u{11a8}', '가', '각'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { ligatures: "\u{1100}\u{1161}가=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Jamo that join into a mapped syllable were accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n가가");
        features.ligatures = "가\u{11a8}가=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("A syllable and trailing jamo that join were accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n각가");
        // A single syllable is no ligature input, so the error asks for other mapped glyphs.
        features.ligatures = "\u{1100}\u{1161}=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("Jamo that join into one mapped syllable were accepted")?;
        assert_eq!(error, "Change the mapped glyphs so the shaper keeps the characters of the substitution.\n\u{1100}\u{1161}");
        // With only the two-jamo syllable mapped, the shaper leaves <L,V,T> as jamo.
        glyphs.glyphs.remove(&'각');
        features.ligatures = "\u{1100}\u{1161}\u{11a8}=A".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.len(), 1);
        features.ligatures = "가\u{11a8}=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("A partially composed Hangul syllable was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{1100}\u{1161}\u{11a8}");
        // Hangul text keeps U+0300 apart from its syllable, but the marks are still sorted.
        for ch in ['\u{300}', '\u{315}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        features.ligatures = "가\u{315}\u{300}=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("A Hangul ligature with out-of-order marks was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n가\u{300}\u{315}");
        features.ligatures = "가\u{300}\u{315}=A".into();
        features.apply(&mut glyphs)?;
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_old_hangul_jamo_and_reject_partially_composed_syllables() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{1100}', '\u{1161}', '\u{11c3}', '\u{d7cb}', '가'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        for trailing in ['\u{11c3}', '\u{d7cb}'] {
            let jamo = format!("\u{1100}\u{1161}{trailing}");
            let mut features = Features { ligatures: format!("{jamo}=A"), ..Default::default() };
            features.apply(&mut glyphs)?;
            let input: Vec<_> = jamo.chars().collect();
            assert_eq!(glyphs.plan.ligatures.get(&input), Some(&'A'));
            features.ligatures = format!("가{trailing}=A");
            let error = features.apply(&mut glyphs).err().ok_or("A partially composed Old Hangul syllable was accepted")?;
            assert_eq!(error, format!("Use the normalized characters in the substitution or change the mapped glyphs.\n{jamo}"));
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_reject_characters_the_indic_shaper_decomposes() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['\u{958}', '\u{915}', '\u{93c}', '\u{917}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { ligatures: "\u{958}\u{917}=A".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("A ligature with a decomposed consonant was accepted")?;
        assert_eq!(error, "Use the normalized characters in the substitution or change the mapped glyphs.\n\u{915}\u{93c}\u{917}");
        // The shaper keeps U+0958 when its nukta is not mapped.
        glyphs.glyphs.remove(&'\u{93c}');
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['\u{958}', '\u{917}'].as_slice()), Some(&'A'));
        // U+0931 is one of the Indic shaper's exceptions and stays composed.
        glyphs.glyphs.extend([('\u{93c}', drawing.clone()), ('\u{931}', drawing.clone()), ('\u{930}', drawing.clone())]);
        features.ligatures = "\u{931}\u{917}=A".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligatures.get(['\u{931}', '\u{917}'].as_slice()), Some(&'A'));
        Ok(())
    }

    /// Exports `glyphs` and returns whether a layout of `text` draws the glyph of `target`.
    fn forms_ligature(glyphs: &Letters, text: &str, target: char) -> Result<bool, String> {
        let bytes = export(glyphs, "Shaping Proof", "", "ttf")?;
        let gid = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index(target).ok_or("Missing ligature glyph")?;
        let (_, layout) = caret_layout(bytes, "Shaping Proof", text);
        Ok(layout.glyphs.iter().any(|glyph| glyph.gid == u32::from(gid.0)))
    }

    /// The input that the error for ligature `input` suggests, `None` when the input is accepted.
    fn suggested_input(glyphs: &mut Letters, features: &mut Features, input: &str) -> Result<Option<String>, String> {
        features.ligatures = format!("{input}=A");
        match features.apply(glyphs) {
            Ok(()) => Ok(None),
            Err(error) => {
                let prefix = "Use the normalized characters in the substitution or change the mapped glyphs.\n";
                error.strip_prefix(prefix).map(|suggestion| Some(suggestion.into())).ok_or(error)
            }
        }
    }

    #[test]
    fn ligature_rules_follow_the_dotted_circles_the_shaper_inserts() -> Result<(), String> {
        let blocks = (0x900..0xe00).chain(0x11000..0x11700).step_by(0x80);
        let pairs = blocks.flat_map(|block| {
            let letters = move || (block..block + 0x80).filter_map(char::from_u32);
            letters().flat_map(move |first| letters().filter(move |&second| splits_vowel_pair(first, second)).map(move |second| (first, second)))
        });
        let mut checked = 0;
        for (first, second) in pairs {
            let typed = format!("{first}{second}");
            for maps_parts in [false, true] {
                let mut glyphs = sample();
                let drawing = glyphs[&'A'].clone();
                glyphs.glyphs.extend([first, second, DOTTED_CIRCLE].map(|ch| (ch, drawing.clone())));
                if maps_parts {
                    unicode_normalization::char::decompose_canonical(second, |part| {
                        glyphs.glyphs.insert(part, drawing.clone());
                    });
                }
                let mut features = Features::default();
                if let Some(suggestion) = suggested_input(&mut glyphs, &mut features, &typed)? {
                    assert!(suggestion.contains(DOTTED_CIRCLE), "{typed}: {suggestion}");
                    assert_eq!(suggested_input(&mut glyphs, &mut features, &suggestion)?, None, "{typed}");
                }
                assert!(forms_ligature(&glyphs, &typed, 'A')?, "{typed} ({maps_parts}) as {}", features.ligatures);
            }
            checked += 1;
        }
        assert_eq!(checked, 99);
        Ok(())
    }

    #[test]
    fn ligature_rules_place_dotted_circles_within_longer_inputs() -> Result<(), String> {
        for (typed, shaped) in [
            ("\u{905}\u{93e}\u{915}", "\u{905}◌\u{93e}\u{915}"),
            ("\u{930}\u{94d}\u{907}", "\u{930}\u{94d}◌\u{907}"),
            // The candra E that a circle separates from its letter does not start another pair.
            ("\u{a85}\u{ac5}\u{abe}", "\u{a85}◌\u{ac5}\u{abe}"),
            // The vowel sign moves in front of the circle, and the sign after it does not.
            ("\u{a72}\u{a3f}\u{a02}", "\u{a72}\u{a3f}◌\u{a02}"),
        ] {
            let mut glyphs = sample();
            let drawing = glyphs[&'A'].clone();
            glyphs.glyphs.extend(typed.chars().map(|ch| (ch, drawing.clone())));
            let mut features = Features { ligatures: format!("{typed}=A"), ..Default::default() };
            // The shaper inserts the circle even when the font has no glyph for it.
            let error = features.apply(&mut glyphs).err().ok_or("A split vowel pair was accepted without a dotted circle")?;
            assert_eq!(error, format!("Change the mapped glyphs so the shaper keeps the characters of the substitution.\n{typed}"));
            glyphs.glyphs.insert(DOTTED_CIRCLE, drawing);
            assert_eq!(suggested_input(&mut glyphs, &mut features, typed)?.as_deref(), Some(shaped));
            assert_eq!(suggested_input(&mut glyphs, &mut features, shaped)?, None);
            assert!(forms_ligature(&glyphs, typed, 'A')?, "{typed}");
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_vowel_signs_only_before_characters_they_move_in_front_of() -> Result<(), String> {
        for (block, vowel, sign) in [(0xa00, '\u{a72}', '\u{a3f}'), (0xd00, '\u{d0e}', '\u{d46}'), (0xd80, '\u{d91}', '\u{dd9}')] {
            let in_script = (block..block + 0x80)
                .filter_map(char::from_u32)
                // The Malayalam dot reph moves within its syllable on its own.
                .filter(|&ch| ch.is_alphanumeric() && !unicode_normalization::char::is_combining_mark(ch) && ch != '\u{d4e}');
            let (mut kept, mut changed) = (0, 0);
            for after in in_script.chain("09-!?/(×‐—―•◻◼◽◾◌।".chars()) {
                let mut glyphs = sample();
                let drawing = glyphs[&'A'].clone();
                glyphs.glyphs.extend([vowel, sign, after, DOTTED_CIRCLE].map(|ch| (ch, drawing.clone())));
                let mut features = Features::default();
                let typed = match suggested_input(&mut glyphs, &mut features, &format!("{vowel}{sign}{after}"))? {
                    None => {
                        kept += 1;
                        format!("{vowel}{after}{sign}")
                    }
                    Some(shaped) => {
                        changed += 1;
                        assert_eq!(shaped, format!("{vowel}{sign}◌{after}"));
                        assert_eq!(suggested_input(&mut glyphs, &mut features, &shaped)?, None, "{shaped}");
                        format!("{vowel}{sign}{after}")
                    }
                };
                assert!(forms_ligature(&glyphs, &typed, 'A')?, "{typed} as {}", features.ligatures);
            }
            assert!(kept > 40 && changed > 4, "{kept} {changed}");
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_vowel_signs_that_move_before_the_dotted_circle() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['\u{a72}', '\u{a3f}', '\u{a15}', DOTTED_CIRCLE].map(|ch| (ch, drawing.clone())));
        let mut features = Features::default();
        for (input, typed) in [("\u{a72}\u{a3f}◌", "\u{a72}\u{a3f}"), ("\u{a72}\u{a3f}\u{a15}", "\u{a72}\u{a15}\u{a3f}")] {
            assert_eq!(suggested_input(&mut glyphs, &mut features, input)?, None);
            assert!(forms_ligature(&glyphs, typed, 'A')?, "{typed}");
        }
        Ok(())
    }

    #[test]
    fn ligature_rules_follow_hangul_tone_marks() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['가', '나', '\u{1100}', '\u{1161}', '\u{302e}', '\u{302f}', '、'].map(|ch| (ch, drawing.clone())));
        let mut features = Features::default();
        // Each tone mark has an advance, so it moves in front of its syllable.
        for (typed, shaped) in [
            ("가\u{302e}", "\u{302e}가"),
            ("나가\u{302f}", "나\u{302f}가"),
            ("가\u{302e}、", "\u{302e}가、"),
            ("\u{1100}\u{1161}\u{302e}", "\u{302e}가"),
            ("가\u{302e}\u{302f}", "\u{302e}가\u{302f}"),
            // The jamo join, so the suggestion is what the typed text becomes.
            ("\u{1100}\u{1161}\u{302e}나", "\u{302e}가나"),
        ] {
            assert_eq!(suggested_input(&mut glyphs, &mut features, typed)?.as_deref(), Some(shaped));
            assert_eq!(suggested_input(&mut glyphs, &mut features, shaped)?, None);
            assert!(forms_ligature(&glyphs, typed, 'A')?, "{typed}");
        }
        // A tone mark between syllables belongs to the second one.
        assert_eq!(suggested_input(&mut glyphs, &mut features, "가\u{302e}나")?, None);
        assert!(forms_ligature(&glyphs, "가나\u{302e}", 'A')?);
        // Contextual rules see the tone mark of the syllable after them.
        features = Features { contextual: "나가\u{302e}=A".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        assert!(forms_ligature(&glyphs, "나가나\u{302e}", 'A')?);
        Ok(())
    }

    #[test]
    fn ligature_rules_keep_hangul_tone_marks_without_an_advance() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['가', '\u{302e}', '、'].map(|ch| (ch, drawing.clone())));
        let metric = GlyphMetrics { advance: 0, left_bearing: 0 };
        let mut features = Features { glyph_metrics: BTreeMap::from([('\u{302e}', metric)]), ..Default::default() };
        for input in ["가\u{302e}", "、\u{302e}"] {
            assert_eq!(suggested_input(&mut glyphs, &mut features, input)?, None);
            assert!(forms_ligature(&glyphs, input, 'A')?, "{input}");
        }
        // With a dotted circle in the font, a tone mark without a syllable takes one.
        glyphs.glyphs.insert(DOTTED_CIRCLE, drawing);
        assert_eq!(suggested_input(&mut glyphs, &mut features, "、\u{302e}")?.as_deref(), Some("、◌\u{302e}"));
        assert_eq!(suggested_input(&mut glyphs, &mut features, "、◌\u{302e}")?, None);
        assert!(forms_ligature(&glyphs, "、\u{302e}", 'A')?);
        Ok(())
    }

    #[test]
    fn ligature_rules_need_hangul_tone_marks_without_an_advance_at_every_weight() -> Result<(), String> {
        let metric = GlyphMetrics { advance: 0, left_bearing: 0 };
        let features = Features {
            glyph_metrics: BTreeMap::from([('\u{302e}', metric)]),
            weight_masters: "\u{302e}=B".into(),
            weight_instances: BTreeMap::from([(900, "Heavy".into())]),
            ..Default::default()
        };
        let forms_at_both_weights = |glyphs: &Letters, text: &str| -> Result<[bool; 2], String> {
            let bytes = export(glyphs, "Shaping Proof", "", "ttf")?;
            let gid = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('A').ok_or("Missing ligature glyph")?;
            let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
            db.add_font(bytes);
            Ok(["Regular", "Heavy"].map(|font_style| {
                let style = vectorcraft_doc::CharStyle {
                    font_family: "Shaping Proof".into(),
                    font_style: font_style.into(),
                    size: 100.0,
                    ..Default::default()
                };
                let layout = vectorcraft_text::layout(&db, &vectorcraft_text::TextObject::point(kurbo::Point::ZERO, text, style));
                layout.glyphs.iter().any(|glyph| glyph.gid == u32::from(gid.0))
            }))
        };
        for input in ["가\u{302e}", "가\u{302e}가"] {
            let mut glyphs = sample();
            let drawing = glyphs[&'A'].clone();
            glyphs.glyphs.extend(['가', '\u{302e}'].map(|ch| (ch, drawing.clone())));
            let mut features = features.clone();
            features.apply(&mut glyphs)?;
            // The heavy tone mark has an advance, so it moves in front of its syllable there.
            glyphs.plan.ligatures = BTreeMap::from([(input.chars().collect(), 'A')]);
            assert_eq!(forms_at_both_weights(&glyphs, input)?, [true, false], "{input}");
            let error = suggested_input(&mut glyphs, &mut features, input).err().ok_or("The ligature was accepted")?;
            assert!(error.starts_with("Give the weight masters of a tone mark"), "{error}");
            features.glyph_metrics.insert('B', metric);
            assert_eq!(suggested_input(&mut glyphs, &mut features, input)?, None);
            assert_eq!(forms_at_both_weights(&glyphs, input)?, [true, true], "{input}");
        }

        // A mark without a syllable stays in place at every weight when no dotted circle is mapped.
        let typed = "、\u{302e}";
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['、', '\u{302e}'].map(|ch| (ch, drawing.clone())));
        let mut features = features;
        assert_eq!(suggested_input(&mut glyphs, &mut features, typed)?, None);
        assert_eq!(forms_at_both_weights(&glyphs, typed)?, [true, true]);
        // The shaper puts a mapped circle in front of the mark at one weight and after it at the other.
        glyphs.glyphs.insert(DOTTED_CIRCLE, drawing);
        glyphs.plan.ligatures = BTreeMap::from([("、\u{25cc}\u{302e}".chars().collect(), 'A')]);
        assert_eq!(forms_at_both_weights(&glyphs, typed)?, [true, false]);
        let error = suggested_input(&mut glyphs, &mut features, "、\u{25cc}\u{302e}").err().ok_or("The ligature was accepted")?;
        assert!(error.starts_with("Give the weight masters of a tone mark"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_rules_add_the_dotted_circle_after_a_spacing_tone_mark() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        glyphs.glyphs.extend(['\u{302e}', '、', DOTTED_CIRCLE].map(|ch| (ch, drawing.clone())));
        let mut features = Features::default();
        assert_eq!(suggested_input(&mut glyphs, &mut features, "、\u{302e}")?, None);
        assert!(forms_ligature(&glyphs, "、\u{302e}", 'A')?);
        assert_eq!(suggested_input(&mut glyphs, &mut features, "、\u{302e}、")?.as_deref(), Some("、\u{302e}◌、"));
        assert_eq!(suggested_input(&mut glyphs, &mut features, "、\u{302e}◌、")?, None);
        assert!(forms_ligature(&glyphs, "、\u{302e}、", 'A')?);
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_accept_stylistic_replacements() -> Result<(), String> {
        let mut glyphs = sample();
        let mut features = Features {
            ligatures: "fi=ﬁ".into(),
            stylistic_sets: BTreeMap::from([(1, "ﬁ=C".into())]),
            ligature_carets: "C=150".into(),
            ..Default::default()
        };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('C', vec![150])]));
        features.ligature_carets = "C=150+200".into();
        let error = features.apply(&mut glyphs).err().ok_or("Too many carets were accepted for the replacement glyph")?;
        assert!(error.starts_with("Enter one caret position fewer"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_reject_conflicting_counts_after_contextual_substitution() -> Result<(), String> {
        let mut glyphs = sample();
        let mut features =
            Features { ligatures: "fi=C,ffi=A".into(), contextual: "BAC=C".into(), ligature_carets: "C=150".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Conflicting counts after contextual substitution were accepted")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");

        features.small_caps = "C=B".into();
        features.stylistic_sets = BTreeMap::from([(1, "B=ﬁ".into())]);
        features.ligature_carets = "ﬁ=150".into();
        let error = features.apply(&mut glyphs).err().ok_or("Conflicting counts after chained substitutions were accepted")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_alternates_of_ligature_outputs() -> Result<(), String> {
        let mut glyphs = sample();
        let features = Features { ligatures: "fi=ﬁ".into(), alternates: "ﬁ=A".into(), ligature_carets: "A=100".into(), ..Default::default() };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('A', vec![100])]));
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_alternates_as_fraction_sources() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features { fractions: "1/2=½".into(), alternates: "½=A".into(), ligature_carets: "A=100".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Too few carets were accepted for a fraction alternate")?;
        assert!(error.starts_with("Enter one caret position fewer"), "{error}");

        features.ligature_carets = "A=100+200".into();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('A', vec![100, 200])]));

        features.ligatures = "fi=A".into();
        features.ligature_carets = "A=100".into();
        let error = features.apply(&mut glyphs).err().ok_or("Conflicting counts from a ligature and a fraction alternate were accepted")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_exclude_fraction_sources_that_need_alternates_twice() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features {
            ligatures: "ff=A".into(),
            alternates: "A=1,½=B".into(),
            fractions: "1/2=½".into(),
            ligature_carets: "B=100+200".into(),
            ..Default::default()
        };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('B', vec![100, 200])]));

        features.ligature_carets = "B=100+200,½=100+200".into();
        let error = features.apply(&mut glyphs).err().ok_or("The fraction output reused the alternate output's input counts")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\n1/2, ff/2"), "{error}");

        features.ligature_carets = "B=100+200".into();
        features.small_caps = "½=B".into();
        let error = features.apply(&mut glyphs).err().ok_or("The fraction output's path through small caps was omitted")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\n1/2, ff/2"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_reject_conflicting_counts_from_fraction_inputs() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features =
            Features { ligatures: "11=1".into(), fractions: "1/2=½".into(), ligature_carets: "½=100+200".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\n1/2, 11/2"), "{error}");

        // Enabling liga on just the first two characters lets 11/2 supply the same fraction as 1/2.
        features.ligatures = "11=1,11/2=A".into();
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with an overlapping ligature source")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\n1/2, 11/2"), "{error}");

        features.ligatures = "11=A".into();
        features.alternates = "A=1".into();
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts through an alternate")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\n1/2, 11/2"), "{error}");

        features.ligatures.clear();
        features.alternates.clear();
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('½', vec![100, 200])]));
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_share_the_fraction_candidate_budget() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ('0'..='9').chain(['/', '½']) {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // Nine positions per fraction each have two possible sources with the same count.
        let fractions = |digits: &str| digits.chars().map(|digit| format!("1111/11111{digit}=½")).collect::<Vec<_>>().join(",");
        let positions = "100+200+300+400+500+600+700+800+900+1000";
        let mut features = Features {
            fractions: fractions("02345678"),
            alternates: "2=1".into(),
            small_caps: "½=A".into(),
            ligature_carets: format!("½={positions},A={positions}"),
            ..Default::default()
        };
        features.apply(&mut glyphs)?;

        features.fractions = fractions("023456789");
        let error = features.apply(&mut glyphs).err().ok_or("Carets exceeded the shared fraction candidate budget")?;
        assert_eq!(error, "Use fewer overlapping ligatures or alternates when setting carets for fractions.");

        features.small_caps.clear();
        features.fractions = format!("{},1111/111119=A", fractions("02345678"));
        let error = features.apply(&mut glyphs).err().ok_or("A second caret entry exceeded the shared fraction candidate budget")?;
        assert_eq!(error, "Use fewer overlapping ligatures or alternates when setting carets for fractions.");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_report_a_fraction_conflict_before_exhausting_the_budget() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '2', '/', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features = Features {
            ligatures: "fi=½".into(),
            fractions: "111111/1111111=½".into(),
            alternates: "2=1".into(),
            ligature_carets: "½=100".into(),
            ..Default::default()
        };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters") && error.ends_with("\nfi, 111111/1111111"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_inputs_with_ligatures_disabled() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features =
            Features { ligatures: "1/2=A,11=1".into(), fractions: "1/2=½".into(), ligature_carets: "½=100+200+300".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts when ligatures are off")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_inputs_with_range_specific_ligatures() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '3', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // Liga can substitute 11 while leaving 23 unchanged, so both 11/23 and 1/23 supply the fraction.
        let features =
            Features { ligatures: "11=1,23=A".into(), fractions: "1/23=½".into(), ligature_carets: "½=100+200".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts from ranged ligatures")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_inputs_with_mixed_bidi_levels() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['א', 'ב', '1', '/', '2', '½'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // אב has level 1 throughout. In either expanded source, the digit has level 2 and the other characters have level 1.
        for (ligatures, alternates, sources) in [("אב=1", "", "1/2, אב/2"), ("אב=A", "A=2", "1/2, 1/אב")] {
            let features = Features {
                ligatures: ligatures.into(),
                alternates: alternates.into(),
                fractions: "1/2=½".into(),
                ligature_carets: "½=100+200".into(),
                ..Default::default()
            };
            let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts")?;
            assert_eq!(
                error,
                format!("Substitute ligatures with different numbers of characters to separate glyphs before setting carets.\n{sources}")
            );
        }
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_exclude_fraction_inputs_across_scripts() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½', 'क', '्', 'ক'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        // The virama joins the consonants into one grapheme, but the consonants belong to different scripts.
        assert!(components("1क्ক") < components("1/2"));
        Features {
            ligatures: "क्=/".into(),
            alternates: "ক=2".into(),
            fractions: "1/2=½".into(),
            ligature_carets: "½=100+200".into(),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('½', vec![100, 200])]));
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_inputs_with_arabic_paragraph_context() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '½', '\u{0605}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features =
            Features { alternates: "\u{0605}=/".into(), fractions: "1/2=½".into(), ligature_carets: "½=100+200".into(), ..Default::default() };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts in Arabic context")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_count_fraction_inputs_that_compose() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '3', '4', '½', 'ᄀ', 'ᅡ', '가'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let features = Features {
            fractions: "1/234=½".into(),
            alternates: "ᄀ=2,ᅡ=3,가=4".into(),
            ligature_carets: "½=100+200+300+400".into(),
            ..Default::default()
        };
        let error = features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts")?;
        assert_eq!(error, "Substitute ligatures with different numbers of characters to separate glyphs before setting carets.\n1/가4, 1/234");
        Ok(())
    }

    #[test]
    fn ligature_caret_lists_accept_direct_alternates_in_fraction_inputs() -> Result<(), String> {
        let mut glyphs = sample();
        let drawing = glyphs[&'A'].clone();
        for ch in ['1', '/', '2', '3', '½', '\u{301}'] {
            glyphs.glyphs.insert(ch, drawing.clone());
        }
        let mut features = Features {
            ligatures: "1/2=A".into(),
            alternates: "3=1".into(),
            fractions: "1/2=½".into(),
            ligature_carets: "½=100+200".into(),
            ..Default::default()
        };
        features.apply(&mut glyphs)?;
        assert_eq!(glyphs.plan.ligature_carets, BTreeMap::from([('½', vec![100, 200])]));

        // A combining mark can supply the slash while still belonging to the preceding character.
        features.alternates = "3=1,\u{301}=/".into();
        let error =
            features.apply(&mut glyphs).err().ok_or("Carets were accepted for a fraction with conflicting counts through a typed alternate")?;
        assert!(error.starts_with("Substitute ligatures with different numbers of characters"), "{error}");
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_stay_inside_the_glyph() -> Result<(), String> {
        let mut glyphs = sample();
        Features { ligatures: "fi=ﬁ".into(), ligature_carets: "ﬁ=600".into(), ..Default::default() }.apply(&mut glyphs)?;
        let past = export(&glyphs, "Caret Proof", "", "ttf").err().ok_or("A caret at the advance was exported")?;
        assert!(past.starts_with("Place each ligature caret inside the glyph advance."), "{past}");
        let mut glyphs = sample();
        let mut features =
            Features { ligatures: "fffffi=ﬁ".into(), ligature_carets: "ﬁ=1+2+3+4+5".into(), width_axis: true, ..Default::default() };
        features.apply(&mut glyphs)?;
        // At 75% width, five carets have only four eligible positions inside the glyph (1 through 4).
        let narrow = export(&glyphs, "Caret Proof", "", "ttf").err().ok_or("Carets that meet at 75% width were exported")?;
        assert!(narrow.starts_with("Space the ligature carets further apart"), "{narrow}");

        features.ligature_carets = "ﬁ=100+101+102+103+104".into();
        features.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        let face = db.instance(&regular, &BTreeMap::from([("wdth".into(), 75.)]));
        let advance = face.advance(gid);
        assert!(advance < regular.advance(gid));
        let carets = face.ligature_carets(gid, 5).ok_or("Missing carets at 75% width")?;
        assert!(caret_positions_fit(carets.iter().copied(), advance));
        let scale = advance / regular.advance(gid);
        assert_eq!(carets.len(), 5);
        assert!(carets.iter().zip(100..=104).all(|(&caret, original)| (caret - f64::from(original) * scale).abs() <= 1.));

        features.ligatures = "ffi=ﬁ".into();
        features.ligature_carets = "ﬁ=100+300".into();
        features.apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let face = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        assert_eq!(face.ligature_carets(gid, 2), Some(vec![100., 300.]));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_keep_their_spacing_at_an_intermediate_weight_master() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(640., 1000)), ('M', rect(490., 600))]);
        Features {
            ligatures: "ffi=ﬁ".into(),
            ligature_carets: "ﬁ=100+101".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(650, "ﬁ=M".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        assert_eq!(regular.ligature_carets(gid, 2), Some(vec![100., 101.]));
        let face = db.instance(&regular, &BTreeMap::from([("wght".into(), 650.)]));
        let advance = face.advance(gid);
        let regular_advance = regular.advance(gid);
        assert_eq!(advance, regular_advance, "the intermediate master keeps the 600-unit advance");
        let carets = face.ligature_carets(gid, 2).ok_or("Missing carets at weight 650")?;
        assert!(caret_positions_fit(carets.iter().copied(), advance));
        let scale = advance / regular_advance;
        assert_eq!(carets.len(), 2);
        assert!(carets.iter().zip([100., 101.]).all(|(&caret, original)| (caret - original * scale).abs() <= 1.));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_round_apart_at_an_intermediate_weight_master() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(640., 1000)), ('M', rect(490., 600))]);
        Features {
            ligatures: "ffi=ﬁ".into(),
            ligature_carets: "ﬁ=102+103".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(650, "ﬁ=M".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        assert_eq!(regular.ligature_carets(gid, 2), Some(vec![102., 103.]));
        let face = db.instance(&regular, &BTreeMap::from([("wght".into(), 650.)]));
        let advance = face.advance(gid);
        let regular_advance = regular.advance(gid);
        assert_eq!(advance, regular_advance, "the intermediate master keeps the 600-unit advance");
        let carets = face.ligature_carets(gid, 2).ok_or("Missing carets at weight 650")?;
        assert!(caret_positions_fit(carets.iter().copied(), advance));
        let scale = advance / regular_advance;
        assert_eq!(carets.len(), 2);
        assert!(carets.iter().zip([102., 103.]).all(|(&caret, original)| (caret - original * scale).abs() <= 1.));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_round_away_from_zero_at_a_narrow_weight_master() -> Result<(), String> {
        let mut glyphs = sample();
        glyphs.glyphs.insert('W', (Rect::new(20., 0., 140., 650.).to_path(0.1), 200));
        Features { ligatures: "fi=ﬁ".into(), ligature_carets: "ﬁ=1".into(), weight_masters: "ﬁ=W".into(), ..Default::default() }
            .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        assert_eq!(regular.ligature_carets(gid, 1), Some(vec![1.]));
        let face = db.instance(&regular, &BTreeMap::from([("wght".into(), 900.)]));
        let advance = face.advance(gid);
        assert_eq!(advance, 200.);
        let carets = face.ligature_carets(gid, 1).ok_or("Missing carets at weight 900")?;
        assert_eq!(carets.len(), 1);
        assert!(caret_positions_fit(carets.iter().copied(), advance));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_stay_inside_the_glyph_between_weight_masters() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(341., 601)), ('M', rect(170., 300))]);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=599".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(650, "ﬁ=M".into())]),
            weight_instances: BTreeMap::from([(650, "Medium".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let carets = |style| db.face("Caret Proof", style).and_then(|face| face.ligature_carets(gid, 1));
        assert_eq!(carets("Regular"), Some(vec![599.]));
        let medium = db.face("Caret Proof", "Medium").map(|face| face.advance(gid)).ok_or("Missing Medium")?;
        let caret = carets("Medium").and_then(|carets| carets.first().copied()).ok_or("Missing Medium caret")?;
        assert!(caret > 290. && caret <= medium - 1., "the caret at {caret} stays at least one unit inside the {medium}-unit advance at weight 650");
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_correct_rounding_in_a_zero_advance_region() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(5., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(20., 30)), ('i', rect(10., 20)), ('ﬁ', rect(90., 100)), ('W', rect(85., 99)), ('M', rect(45., 55))]);
        Features {
            ligatures: "fffi=ﬁ".into(),
            ligature_carets: "ﬁ=95+96+97".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(650, "ﬁ=M".into())]),
            width_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        let face = db.instance(&regular, &BTreeMap::from([("wdth".into(), 75.), ("wght".into(), 650.)]));
        let carets = face.ligature_carets(gid, 3).ok_or("Missing carets at 75% width and weight 650")?;
        assert!(caret_positions_fit(carets.iter().copied(), face.advance(gid)));
        Ok(())
    }

    #[test]
    fn variable_otf_carets_correct_proportions_in_a_zero_advance_region() -> Result<(), String> {
        let rect = |advance| (Rect::new(0., 0., 4., 650.).to_path(0.1), advance);
        let mut glyphs = Letters::from([('f', rect(9)), ('i', rect(9)), ('ﬁ', rect(9)), ('W', rect(7))]);
        Features {
            ligatures: "fffi=ﬁ".into(),
            ligature_carets: "ﬁ=2+3+4".into(),
            weight_masters: "ﬁ=W".into(),
            width_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "otf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ligature")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        let face = db.instance(&regular, &BTreeMap::from([("wdth".into(), 75.), ("wght".into(), 900.)]));
        let carets = face.ligature_carets(gid, 3).ok_or("Missing carets at 75% width and weight 900")?;
        assert_eq!(face.advance(gid), 5.);
        assert!(caret_positions_fit(carets.iter().copied(), 5.));
        for (caret, base) in carets.into_iter().zip([2., 3., 4.]) {
            let target = base * 5. / 9.;
            assert!((caret - target).abs() <= 1., "caret {caret}, target {target}");
        }
        Ok(())
    }

    #[test]
    fn caret_variation_deltas_correct_proportional_error_in_a_zero_advance_region() {
        let axis = |peak| RegionAxisCoordinates::new(F2Dot14::ZERO, F2Dot14::from_f32(peak), F2Dot14::from_f32(peak));
        let tuples = [
            (vec![axis(1.), axis(0.), axis(0.)], 1),
            (vec![axis(0.), axis(1.), axis(0.)], 1),
            (vec![axis(0.), axis(0.), axis(1.)], 1),
            (vec![axis(1.), axis(1.), axis(1.)], 0),
        ];
        let caret = 50;
        let advance = 100.;
        let Some(deltas) = caret_variation_deltas(&[caret], &tuples, advance) else {
            panic!("Expected a proportional caret fit");
        };
        assert_eq!(deltas, vec![vec![1, 1, 1, -2]]);

        let combined_peak = [1., 1., 1.];
        let scalars = tuples.each_ref().map(|(region, _)| f64::from(region_scalar(region, &combined_peak)));
        let width = advance + tuples.iter().zip(scalars).map(|((_, delta), scalar)| f64::from(*delta) * scalar).sum::<f64>();
        let position = f64::from(caret) + deltas[0].iter().zip(scalars).map(|(&delta, scalar)| f64::from(delta) * scalar).sum::<f64>();
        let target = f64::from(caret) * width / advance;
        assert!((position - target).abs() <= 1., "caret {position}, target {target}");
    }

    #[test]
    fn exported_ligature_carets_fit_a_narrow_intermediate_weight_with_slant() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(5., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(20., 30)), ('i', rect(10., 20)), ('ﬁ', rect(65., 80)), ('W', rect(190., 220)), ('M', rect(45., 60))]);
        Features {
            ligatures: "ffffi=ﬁ".into(),
            ligature_carets: "ﬁ=40+41+42+43".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(775, "ﬁ=M".into())]),
            width_axis: true,
            slant_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        let face = db.instance(&regular, &BTreeMap::from([("wdth".into(), 75.), ("wght".into(), 775.), ("slnt".into(), -12.)]));
        let carets = face.ligature_carets(gid, 4).ok_or("Missing carets at 75% width, weight 775, and slant −12")?;
        assert!(caret_positions_fit(carets.iter().copied(), face.advance(gid)));
        Ok(())
    }

    #[test]
    fn exported_ligature_caret_variations_leave_out_slant_regions() -> Result<(), String> {
        use skrifa::raw::TableProvider;

        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(341., 1000)), ('M', rect(170., 500))]);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=150".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(775, "ﬁ=M".into())]),
            slant_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let font = skrifa::FontRef::new(&bytes).map_err(|e| e.to_string())?;
        let gdef = font.gdef().map_err(|e| e.to_string())?;
        let store = gdef.item_var_store().ok_or("Missing caret variation store")?.map_err(|e| e.to_string())?;
        let regions = store.variation_region_list().map_err(|e| e.to_string())?;
        let mut count = 0;
        for region in regions.variation_regions().iter() {
            let region = region.map_err(|e| e.to_string())?;
            let slant = region.region_axes().get(1).ok_or("Missing slant axis in a caret region")?;
            assert_eq!(slant.peak_coord().to_f32(), 0., "slant leaves the advance unchanged, so no caret region peaks on it");
            count += 1;
        }
        assert!(count > 0, "the caret variation store contains at least one region");

        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        let caret_at = |weight, slant| {
            let face = db.instance(&regular, &BTreeMap::from([("wght".into(), weight), ("slnt".into(), slant)]));
            assert_eq!(face.axis_value(*b"slnt"), Some(slant as f32), "the instance applies the requested slant");
            assert_eq!(face.axis_value(*b"wght"), Some(weight as f32), "the instance applies the requested weight");
            let caret = face
                .ligature_carets(gid, 1)
                .and_then(|carets| carets.first().copied())
                .ok_or_else(|| format!("Missing caret at weight {weight} and slant {slant}"))?;
            let target = 150. * face.advance(gid) / 600.;
            assert!((caret - target).abs() <= 1., "caret {caret}, target {target} at weight {weight} and slant {slant}");
            Ok::<_, String>(caret)
        };
        let check_slant = |weight| {
            let upright = caret_at(weight, 0.)?;
            let slanted = caret_at(weight, -12.)?;
            assert_eq!(upright, slanted, "slant leaves the caret unchanged at weight {weight}");
            Ok::<_, String>(upright)
        };
        let regular_caret = check_slant(400.)?;
        check_slant(775.)?;
        let heavy_caret = check_slant(900.)?;
        assert!(heavy_caret > regular_caret, "the caret moves with the wider advance at weight 900");
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_stay_inside_the_glyph_with_slant() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(341., 601)), ('M', rect(170., 300))]);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=599".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(650, "ﬁ=M".into())]),
            slant_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let face = db.face("Caret Proof", "Regular").ok_or("Missing face")?;
        assert_eq!(face.ligature_carets(gid, 1), Some(vec![599.]));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_keep_their_regular_positions_with_slant() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(341., 1000)), ('M', rect(170., 500))]);
        Features {
            ligatures: "fffffffi=ﬁ".into(),
            ligature_carets: "ﬁ=150+151+152+153+154+155+599".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(775, "ﬁ=M".into())]),
            slant_axis: true,
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing Regular")?;
        assert_eq!(regular.ligature_carets(gid, 7), Some(vec![150., 151., 152., 153., 154., 155., 599.]));
        Ok(())
    }

    #[test]
    fn exported_ligature_carets_retry_rounding_to_stay_inside_the_advance_between_weight_masters() -> Result<(), String> {
        let rect = |w, advance| (Rect::new(20., 0., w, 650.).to_path(0.1), advance);
        let mut glyphs =
            Letters::from([('f', rect(180., 600)), ('i', rect(90., 600)), ('ﬁ', rect(340., 600)), ('W', rect(341., 1000)), ('M', rect(170., 500))]);
        Features {
            ligatures: "fi=ﬁ".into(),
            ligature_carets: "ﬁ=599".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(775, "ﬁ=M".into())]),
            weight_instances: BTreeMap::from([(775, "Medium".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        let bytes = export(&glyphs, "Caret Proof", "", "ttf")?;
        let gid = u32::from(ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?.glyph_index('ﬁ').ok_or("Missing ﬁ")?.0);
        let db = vectorcraft_text::FontDb::with_font_dirs(vec![]);
        db.add_font(bytes);
        let regular = db.face("Caret Proof", "Regular").ok_or("Missing Regular")?;
        assert_eq!(regular.ligature_carets(gid, 1), Some(vec![599.]));
        let medium = db.face("Caret Proof", "Medium").ok_or("Missing Medium")?;
        let advance = medium.advance(gid);
        let caret = medium.ligature_carets(gid, 1).and_then(|carets| carets.first().copied()).ok_or("Missing Medium caret")?;
        assert!(caret <= advance - 1., "the caret at {caret} stays at least one unit inside the {advance}-unit advance at weight 775");
        Ok(())
    }

    #[test]
    fn ligature_caret_export_fails_when_no_rounding_fits_an_intermediate_weight_master() -> Result<(), String> {
        let mut glyphs = sample();
        glyphs.glyphs.insert('W', (Rect::new(20., 0., 640., 650.).to_path(0.1), 1000));
        glyphs.glyphs.insert('M', (Rect::new(20., 0., 140., 650.).to_path(0.1), 200));
        Features {
            ligatures: "ffffi=ﬁ".into(),
            ligature_carets: "ﬁ=100+101+102+103".into(),
            weight_masters: "ﬁ=W".into(),
            intermediate_masters: BTreeMap::from([(775, "ﬁ=M".into())]),
            ..Default::default()
        }
        .apply(&mut glyphs)?;
        // At weight 775, four carets share the three whole-unit positions (33, 34, 35) within one unit of their targets.
        let error = export(&glyphs, "Caret Proof", "", "ttf").err().ok_or("Carets that cannot round apart were exported")?;
        assert!(error.starts_with("Space the ligature carets further apart"), "{error}");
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

    #[test]
    fn composed_metric_checks_for_one_glyph_skip_the_weight_rules_of_others() {
        let features = |masters: &str| Features {
            components: "D=C".into(),
            glyph_metrics: BTreeMap::from([('A', GlyphMetrics { advance: 600, left_bearing: 30 })]),
            weight_masters: masters.into(),
            ..Default::default()
        };
        let unrelated = features("B=C, B=D");
        assert!(unrelated.check_composed_metrics(Some('A')).is_ok());
        assert!(unrelated.check_composed_metrics(Some('B')).is_err());
        assert!(unrelated.check_composed_metrics(None).is_err());
        assert!(features("A=D").check_composed_metrics(Some('A')).is_err(), "a composed master of the glyph is still rejected");
    }
}
