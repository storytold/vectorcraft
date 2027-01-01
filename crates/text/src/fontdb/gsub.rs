//! What a face's `GSUB` table substitutes for a glyph: the alternates of one glyph (the Glyphs
//! panel's Show › Alternates for Current Selection), the feature that gives a glyph no character
//! maps to (Show › Entire Font) and glyph names. Read once for a face, the first time one is asked
//! for, and kept with it ([`FontFace`]).
//!
//! A feature of alternates (an alternate substitution, lookup type 3; `salt`, `aalt`, `swsh`)
//! takes the alternate its value says: with the feature at value `N`, a glyph in its coverage is
//! replaced by the `N`th glyph of its set (the first at value 1, none at 0 or past the set), which
//! is how the shaper reads it. A feature of single substitutions (type 1; `ss01`, `smcp`) replaces
//! the glyph at any value from 1.
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/gsub#lookuptype-3-alternate-substitution-subtable>
//! <https://learn.microsoft.com/en-us/typography/opentype/spec/features_ae#tag-aalt>

use std::collections::{HashMap, HashSet, VecDeque};

use skrifa::MetadataProvider;
use skrifa::raw::TableProvider;
use skrifa::raw::tables::gsub::{
    AlternateSubstFormat1, Ligature, LigatureSubstFormat1, MultipleSubstFormat1, SingleSubst, SubstitutionLookup, SubstitutionLookupList,
    SubstitutionSubtables,
};
use skrifa::raw::tables::layout::{ChainedSequenceContext, SequenceContext, SequenceLookupRecord};

use super::FontFace;

mod forms;

pub use forms::FeatureGlyph;

/// Caps on what a damaged or very large `GSUB` table can make a face read: feature records,
/// lookups per feature and in all, subtables per lookup and in all, glyphs per alternate set, and
/// glyphs and substitutions listed in all.
pub(super) const MAX_FEATURES: usize = 4096;
const MAX_FEATURE_LOOKUPS: usize = 256;
const MAX_LOOKUPS: usize = 4096;
const MAX_SUBTABLES: usize = 256;
const MAX_SUBTABLE_READS: usize = 16384;
pub(super) const MAX_SET: usize = 512;
const MAX_ENTRIES: usize = 1 << 18;

/// The other discretionary features that substitute one glyph for another (historical forms,
/// justification alternates, alternate annotation forms, ornaments, titling), after `cv99`, in
/// tag order.
const OTHER_FEATURES: [&[u8; 4]; 5] = [b"hist", b"jalt", b"nalt", b"ornm", b"titl"];

/// Where the substitutions of feature `tag` come in a glyph's list: `aalt`, `salt`, `ss01` to
/// `ss20`, `swsh`, `cv01` to `cv99`, then [`OTHER_FEATURES`]. `None` for a feature that is not
/// listed.
fn feature_rank(tag: [u8; 4]) -> Option<(u8, u8)> {
    let number = |t: &[u8]| std::str::from_utf8(t).ok().filter(|s| s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse::<u8>().ok());
    match &tag {
        b"aalt" => Some((0, 0)),
        b"salt" => Some((1, 0)),
        [b's', b's', ..] => number(&tag[2..]).filter(|n| (1..=20).contains(n)).map(|n| (2, n)),
        b"swsh" => Some((3, 0)),
        [b'c', b'v', ..] => number(&tag[2..]).filter(|n| (1..=99).contains(n)).map(|n| (4, n)),
        _ => OTHER_FEATURES.iter().position(|t| **t == tag).map(|i| (5, i as u8)),
    }
}

/// The rank of the features that give no listed alternates but reach glyphs ([`FontFace::feature_reaching`]).
const UNLISTED: (u8, u8) = (9, 0);

/// How a feature gives its glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubstitutionKind {
    /// One glyph, whatever the feature's value is from 1 (a single substitution, type 1).
    Single,
    /// A set of glyphs, the one at the feature's value (an alternate substitution, type 3).
    Alternate,
}

/// What one feature substitutes for a glyph ([`FontFace::substitutions`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Substitution {
    /// The feature's tag (`salt`).
    pub feature: [u8; 4],
    pub kind: SubstitutionKind,
    /// The glyphs, in the font's order: the one glyph of a single substitution, or the alternate
    /// set, with invalid glyph IDs omitted. Use [`Self::value_for`] for the original slot.
    pub glyphs: Vec<u32>,
    /// Original feature values when invalid glyph IDs left gaps in the alternate set.
    pub(crate) values: Vec<u16>,
}

impl Substitution {
    /// The value the feature takes to give `glyph` (`salt=2` for 2), `None` when it never gives it.
    pub fn value_for(&self, glyph: u32) -> Option<u16> {
        match self.kind {
            SubstitutionKind::Single => (self.glyphs.first() == Some(&glyph)).then_some(1),
            SubstitutionKind::Alternate => self.glyphs.iter().position(|g| *g == glyph).and_then(|index| self.value_at(index)),
        }
    }

    /// Returns the original feature value for the glyph at `index` in the filtered list.
    pub(crate) fn value_at(&self, index: usize) -> Option<u16> {
        if index >= self.glyphs.len() {
            return None;
        }
        self.values.get(index).copied().or_else(|| u16::try_from(index + 1).ok())
    }

    /// Records valid output glyphs and keeps their feature values if filtering shifts their slots.
    fn filtered(feature: Tag, kind: SubstitutionKind, out: Vec<u32>, glyph_count: u32) -> Self {
        let mut glyphs = Vec::new();
        let mut values = Vec::new();
        let has_gaps = kind == SubstitutionKind::Alternate && out.iter().any(|&g| g >= glyph_count);
        for (index, glyph) in out.into_iter().enumerate() {
            if glyph < glyph_count {
                glyphs.push(glyph);
                if has_gaps && let Ok(value) = u16::try_from(index + 1) {
                    values.push(value);
                }
            }
        }
        Self { feature, kind, glyphs, values }
    }
}

type Tag = [u8; 4];

/// A face's substitutions, by the glyph they replace and by the glyph they give.
#[derive(Default)]
pub(super) struct GsubIndex {
    /// The listed features' ([`feature_rank`]) substitutions of each glyph, by feature rank and
    /// lookup.
    by_input: HashMap<u32, Vec<Substitution>>,
    /// The first feature, listed ones first, that gives each glyph: by a single, multiple,
    /// alternate or ligature substitution, and the glyph it replaces (not known for a ligature).
    reached: HashMap<u32, (Tag, Option<u32>)>,
    /// The first substitution of a source glyph that the spelling resolver can use for each glyph,
    /// and the value its feature takes to give the glyph.
    spelling_origins: HashMap<u32, (Tag, u32, u16)>,
    /// The ligature substitutions that give each glyph, with directly named lookups first: a
    /// feature that text can have on ([`can_be_on`]) and the glyphs it joins.
    ligatures: HashMap<u32, Vec<(Tag, Vec<u32>)>>,
    /// What [`FontFace::ligature_texts`] gives for each glyph, read the first time it is asked for.
    ligature_texts: std::sync::OnceLock<HashMap<u32, Vec<LigatureText>>>,
    /// The features [`FontFace::text_features`] gives.
    in_text: Vec<Tag>,
    /// The face's glyph categories ([`FontFace::glyph_categories`]), read the first time they are
    /// asked for.
    categories: std::sync::OnceLock<Vec<GlyphCategory>>,
    /// The lookups [`FontFace::feature_glyphs`] looks in, each with the tag of its feature, or `None`
    /// when that is on by default. Read the first time the glyphs are asked for.
    feature_lookups: std::sync::OnceLock<Vec<(u16, Option<Tag>)>>,
}

/// A kind of glyph that the Glyphs panel's Show menu lists by OpenType feature
/// ([`FontFace::glyph_categories`]). The kinds, the features in each and their order are
/// VectorCraft's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphCategoryKind {
    /// `liga`, `dlig` and `hlig`.
    Ligatures,
    /// `swsh` and `cswh`.
    Swashes,
    /// `salt`.
    StylisticAlternates,
    /// One of `ss01` to `ss20`, by its number.
    StylisticSet(u8),
    /// `smcp` and `c2sc`.
    SmallCaps,
    /// `ornm`.
    Ornaments,
    /// `frac`, `afrc`, `numr` and `dnom`.
    Fractions,
    /// `lnum`, `onum`, `pnum` and `tnum`.
    Figures,
}

impl GlyphCategoryKind {
    /// Every kind in the order the Show menu lists them, the stylistic sets by number.
    pub fn all() -> Vec<Self> {
        let sets = (1..=20).map(Self::StylisticSet);
        [Self::Ligatures, Self::Swashes, Self::StylisticAlternates]
            .into_iter()
            .chain(sets)
            .chain([Self::SmallCaps, Self::Ornaments, Self::Fractions, Self::Figures])
            .collect()
    }

    /// The `GSUB` features whose substitutions give the kind's glyphs.
    pub fn features(self) -> Vec<[u8; 4]> {
        match self {
            Self::Ligatures => vec![*b"liga", *b"dlig", *b"hlig"],
            Self::Swashes => vec![*b"swsh", *b"cswh"],
            Self::StylisticAlternates => vec![*b"salt"],
            Self::StylisticSet(n) => {
                let [a, b] = [b'0' + n / 10 % 10, b'0' + n % 10];
                vec![[b's', b's', a, b]]
            }
            Self::SmallCaps => vec![*b"smcp", *b"c2sc"],
            Self::Ornaments => vec![*b"ornm"],
            Self::Fractions => vec![*b"frac", *b"afrc", *b"numr", *b"dnom"],
            Self::Figures => vec![*b"lnum", *b"onum", *b"pnum", *b"tnum"],
        }
    }

    /// The kind's id: `ligatures`, `swashes`, `stylisticAlternates`, `ss01` to `ss20`, `smallCaps`,
    /// `ornaments`, `fractions` or `figures`.
    pub fn id(self) -> String {
        match self {
            Self::Ligatures => "ligatures".into(),
            Self::Swashes => "swashes".into(),
            Self::StylisticAlternates => "stylisticAlternates".into(),
            Self::StylisticSet(n) => format!("ss{n:02}"),
            Self::SmallCaps => "smallCaps".into(),
            Self::Ornaments => "ornaments".into(),
            Self::Fractions => "fractions".into(),
            Self::Figures => "figures".into(),
        }
    }

    /// The kind whose [`Self::id`] is `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().into_iter().find(|k| k.id() == id)
    }
}

/// The glyphs of one [`GlyphCategoryKind`] that a face has ([`FontFace::glyph_categories`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphCategory {
    pub kind: GlyphCategoryKind,
    /// A stylistic set's name from the font's `name` table, when the font gives one.
    pub name: Option<String>,
    /// The glyphs the kind's features give, each once, by glyph id.
    pub glyphs: Vec<u32>,
}

/// Read `face`'s glyph categories ([`FontFace::glyph_categories`]). The caps of [`GsubIndex::read`]
/// bound what a damaged table makes it read, and all the lookups together give at most
/// `MAX_ENTRIES` glyphs.
fn read_categories(face: &FontFace) -> Vec<GlyphCategory> {
    let Some(font) = face.skrifa() else { return vec![] };
    let Ok(gsub) = font.gsub() else { return vec![] };
    let (Ok(features), Ok(lookups)) = (gsub.feature_list(), gsub.lookup_list()) else { return vec![] };
    let glyphs = font.maxp().map_or(0, |m| u32::from(m.num_glyphs()));
    let kinds = GlyphCategoryKind::all();
    // The lookups of each kind's features, in every script's feature records.
    let mut wanted: Vec<Vec<u16>> = vec![vec![]; kinds.len()];
    let mut total = 0_usize;
    for record in features.feature_records().iter().take(MAX_FEATURES) {
        let tag = record.feature_tag().to_be_bytes();
        let Some(k) = kinds.iter().position(|kind| kind.features().contains(&tag)) else { continue };
        let Ok(feature) = record.feature(features.offset_data()) else { continue };
        for i in feature.lookup_list_indices().iter().take(MAX_FEATURE_LOOKUPS) {
            if total >= MAX_LOOKUPS {
                break;
            }
            if !wanted[k].contains(&i.get()) {
                wanted[k].push(i.get());
                total += 1;
            }
        }
    }
    let all = lookups.lookups();
    let mut reads = MAX_SUBTABLE_READS;
    let mut contextual_fractions = std::collections::BTreeSet::new();
    let mut context_reads = 3072;
    let mut ligature_reads = 4096;
    if let Some(index) = kinds.iter().position(|kind| *kind == GlyphCategoryKind::Fractions) {
        for &lookup in &wanted[index] {
            let Ok(SubstitutionSubtables::ChainContextual(subtables)) = all.get(usize::from(lookup)).and_then(|value| value.subtables()) else {
                continue;
            };
            for subtable in subtables.iter().take(context_reads).inspect(|_| context_reads -= 1).flatten() {
                let skrifa::raw::tables::layout::ChainedSequenceContext::Format3(context) = subtable else { continue };
                let input = context.input_coverages();
                if !(2..=32).contains(&input.len()) {
                    continue;
                }
                let Some(sequence) = input
                    .iter()
                    .map(|coverage| {
                        let coverage = coverage.ok()?;
                        let mut glyphs = coverage.iter();
                        let glyph = glyphs.next()?;
                        glyphs.next().is_none().then_some(glyph)
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                for record in context.seq_lookup_records().iter().take(1).filter(|record| record.sequence_index() == 0) {
                    let Ok(SubstitutionSubtables::Ligature(tables)) =
                        all.get(usize::from(record.lookup_list_index())).and_then(|value| value.subtables())
                    else {
                        continue;
                    };
                    let count = MAX_SUBTABLES.min(ligature_reads);
                    'tables: for table in tables.iter().take(count).inspect(|_| ligature_reads -= 1).flatten() {
                        let Ok(coverage) = table.coverage() else { continue };
                        let Some(index) = coverage.get(sequence[0]) else { continue };
                        let Ok(set) = table.ligature_sets().get(usize::from(index)) else { continue };
                        for glyph in set.ligatures().iter().take(1024).flatten() {
                            let components = glyph.component_glyph_ids();
                            if !components.is_empty()
                                && let Some(prefix) = sequence.get(1..=components.len())
                                && components.iter().map(|id| id.get()).eq(prefix.iter().copied())
                            {
                                let id = u32::from(glyph.ligature_glyph().to_u16());
                                if id != 0 && id < glyphs && contextual_fractions.len() < MAX_ENTRIES {
                                    contextual_fractions.insert(id);
                                }
                                break 'tables;
                            }
                        }
                    }
                }
            }
        }
    }
    // What each lookup gives, read once when several kinds share it.
    let mut read: HashMap<u16, Vec<u32>> = HashMap::new();
    // The glyphs all the lookups read together may give: at most `MAX_ENTRIES`.
    let mut left = MAX_ENTRIES - contextual_fractions.len();
    let mut outputs = |lookup: u16, reads: &mut usize| -> Vec<u32> {
        if let Some(out) = read.get(&lookup) {
            return out.clone();
        }
        // A lookup not read yet once the read budget is spent gives nothing, and is not cached.
        if *reads == 0 || left == 0 {
            return vec![];
        }
        // Each subtable adds only what still fits in what is left of the glyph budget.
        let cap = left;
        let mut out: Vec<u32> = vec![];
        // The glyphs an earlier subtable of the lookup covers: OpenType applies the first subtable
        // that covers a glyph, so a later one's substitution of it is never made.
        let mut covered: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut first = |from: u32| covered.insert(from);
        if let Ok(subtables) = all.get(usize::from(lookup)).and_then(|l| l.subtables()) {
            let n = MAX_SUBTABLES.min(*reads);
            let room = |out: &Vec<u32>| cap.saturating_sub(out.len());
            match subtables {
                SubstitutionSubtables::Single(s) => {
                    for t in s.iter().take(n).inspect(|_| *reads -= 1).flatten() {
                        let r = room(&out);
                        out.extend(single_pairs(&t, r).into_iter().filter(|(from, _)| first(*from)).map(|(_, to)| to).take(r));
                        if room(&out) == 0 {
                            break;
                        }
                    }
                }
                SubstitutionSubtables::Alternate(s) => {
                    for t in s.iter().take(n).inspect(|_| *reads -= 1).flatten() {
                        let r = room(&out);
                        out.extend(alternate_sets(&t, r).into_iter().filter(|(from, _)| first(*from)).flat_map(|(_, set)| set).take(r));
                        if room(&out) == 0 {
                            break;
                        }
                    }
                }
                SubstitutionSubtables::Multiple(s) => {
                    for t in s.iter().take(n).inspect(|_| *reads -= 1).flatten() {
                        let r = room(&out);
                        out.extend(multiple_pairs(&t, r).into_iter().filter(|(from, _)| first(*from)).flat_map(|(_, to)| to).take(r));
                        if room(&out) == 0 {
                            break;
                        }
                    }
                }
                SubstitutionSubtables::Ligature(s) => {
                    for t in s.iter().take(n).inspect(|_| *reads -= 1).flatten() {
                        let r = room(&out);
                        out.extend(ligature_glyphs(&t, r).into_iter().take(r));
                        if room(&out) == 0 {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        left = left.saturating_sub(out.len());
        read.insert(lookup, out.clone());
        out
    };
    let names = face.stylistic_sets();
    let mut categories = vec![];
    for (kind, lookups) in kinds.into_iter().zip(wanted) {
        let mut found: Vec<u32> = vec![];
        if kind == GlyphCategoryKind::Fractions {
            found.extend(contextual_fractions.iter().copied());
        }
        for lookup in lookups {
            let room = MAX_ENTRIES.saturating_sub(found.len());
            found.extend(outputs(lookup, &mut reads).into_iter().filter(|g| *g != 0 && *g < glyphs).take(room));
            if found.len() >= MAX_ENTRIES {
                break;
            }
        }
        found.sort_unstable();
        found.dedup();
        found.truncate(MAX_ENTRIES);
        if found.is_empty() {
            continue;
        }
        let name = match kind {
            GlyphCategoryKind::StylisticSet(n) => names.iter().find(|s| s.number == n).and_then(|s| s.name.clone()),
            _ => None,
        };
        categories.push(GlyphCategory { kind, name, glyphs: found });
    }
    categories
}

/// The glyph single substitution `t` puts in place of each glyph its coverage holds.
fn single_pairs(t: &SingleSubst<'_>, room: usize) -> Vec<(u32, u32)> {
    match t {
        SingleSubst::Format1(t) => {
            let Ok(coverage) = t.coverage() else { return vec![] };
            // The delta is added modulo 65536.
            let delta = i32::from(t.delta_glyph_id());
            coverage.iter().take(room).map(|g| (g.to_u32(), (g.to_u32() as i32 + delta).rem_euclid(0x1_0000) as u32)).collect()
        }
        SingleSubst::Format2(t) => {
            let Ok(coverage) = t.coverage() else { return vec![] };
            let out = t.substitute_glyph_ids();
            coverage.iter().zip(out).take(room).map(|(g, to)| (g.to_u32(), u32::from(to.get().to_u16()))).collect()
        }
    }
}

/// The alternate set of each glyph alternate substitution `t`'s coverage holds.
fn alternate_sets(t: &AlternateSubstFormat1<'_>, room: usize) -> Vec<(u32, Vec<u32>)> {
    let Ok(coverage) = t.coverage() else { return vec![] };
    let sets = t.alternate_sets();
    coverage
        .iter()
        .enumerate()
        .take(room)
        .filter_map(|(i, g)| {
            let set = sets.get(i).ok()?;
            Some((g.to_u32(), set.alternate_glyph_ids().iter().take(MAX_SET).map(|g| u32::from(g.get().to_u16())).collect()))
        })
        .collect()
}

/// The glyphs multiple substitution `t` puts in place of its covered glyphs, and the ligature
/// glyphs of ligature substitution `l`, as (glyph, glyphs it becomes).
fn multiple_pairs(t: &MultipleSubstFormat1<'_>, room: usize) -> Vec<(u32, Vec<u32>)> {
    let Ok(coverage) = t.coverage() else { return vec![] };
    let sequences = t.sequences();
    coverage
        .iter()
        .enumerate()
        .take(room)
        .filter_map(|(i, g)| {
            let sequence = sequences.get(i).ok()?;
            Some((g.to_u32(), sequence.substitute_glyph_ids().iter().map(|g| u32::from(g.get().to_u16())).collect()))
        })
        .collect()
}

fn ligature_glyphs(t: &LigatureSubstFormat1<'_>, room: usize) -> Vec<u32> {
    ligatures_of(t, room, |_, l| u32::from(l.ligature_glyph().to_u16()))
}

/// What `read` gives for each ligature of ligature substitution `t`, with the glyph that starts it.
fn ligatures_of<T>(t: &LigatureSubstFormat1<'_>, room: usize, read: impl Fn(u32, Ligature<'_>) -> T) -> Vec<T> {
    let Ok(coverage) = t.coverage() else { return vec![] };
    let sets = t.ligature_sets();
    let mut out = vec![];
    for (i, first) in coverage.iter().enumerate().take(room) {
        let Ok(set) = sets.get(i) else { continue };
        out.extend(set.ligatures().iter().flatten().take(room).map(|l| read(first.to_u32(), l)));
        if out.len() >= room {
            break;
        }
    }
    out
}

/// The most characters of a [`LigatureText`], and the most glyphs one ligature joins to be read.
const MAX_LIGATURE_TEXT: usize = 64;

/// The most ligatures read for one glyph.
const MAX_LIGATURES_PER_GLYPH: usize = 16;

/// The most ligatures inside one another that [`FontFace::ligature_texts`] follows (`f_f_i` from
/// `f_f` and `i`).
const MAX_NESTED_LIGATURES: usize = 4;

/// The features the shaper has on for every text or for the script that uses them, without a tag
/// that a style can hold.
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/featurelist>
const ALWAYS_ON: [&[u8; 4]; 24] = [
    b"abvf", b"abvs", b"akhn", b"blwf", b"blws", b"ccmp", b"cjct", b"fina", b"half", b"haln", b"init", b"isol", b"ljmo", b"locl", b"medi", b"nukt",
    b"pref", b"pres", b"pstf", b"psts", b"rclt", b"rlig", b"rphf", b"vatu",
];

/// Characters that a font's ligature substitutions join into one glyph
/// ([`FontFace::ligature_texts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LigatureText {
    /// A candidate Unicode spelling whose glyph depends on the surrounding text and style.
    pub text: String,
    /// The features that join them, each once: features the shaper has on for every text, and
    /// features a character style can turn on (`calt`, `dlig`, `clig` with `liga`), with the value
    /// that gives the glyph (`salt=2`).
    pub features: Vec<String>,
}

/// Can text have feature `tag` on: is it on for every text, or has it a tag that a style can hold?
fn can_be_on(tag: Tag) -> bool {
    ALWAYS_ON.contains(&&tag) || tag == *b"clig" || std::str::from_utf8(&tag).is_ok_and(crate::OtFeatures::known_tag)
}

/// The most ways to type one glyph of a ligature, and one ligature, that are followed.
const MAX_SPELLINGS: usize = 4;

impl LigatureText {
    /// Counts compatibility ligature characters in this spelling.
    fn compatibility_chars(&self) -> usize {
        self.text.chars().filter(|&c| is_compatibility_ligature(c)).count()
    }

    /// These characters with those of `next` after them.
    fn then(&self, next: &Self) -> Self {
        Self { text: format!("{}{}", self.text, next.text), features: self.features.clone() }.with(&next.features)
    }

    /// These characters with `features` too.
    fn with(mut self, features: &[String]) -> Self {
        for f in features {
            if !self.features.contains(f) {
                self.features.push(f.clone());
            }
        }
        self
    }
}

/// How the glyphs of a face are typed.
struct Spellings<'a> {
    index: &'a GsubIndex,
    /// The lowest character of each glyph outside the Arabic presentation forms, and in them.
    typed: HashMap<u32, char>,
    forms: HashMap<u32, char>,
    /// The characters of the ligatures found so far.
    found: HashMap<u32, Vec<LigatureText>>,
}

impl Spellings<'_> {
    /// Returns the characters that draw glyph `gid`: its own character, any ligature spellings,
    /// or the spellings of the glyph it replaces. An ordinary character comes before expansions,
    /// and a compatibility ligature character comes after them.
    fn of(&self, gid: u32) -> Vec<LigatureText> {
        let one = |c: &char| LigatureText { text: c.to_string(), features: vec![] };
        let mut features: Vec<String> = vec![];
        let mut at = gid;
        for _ in 0..MAX_ORIGIN_STEPS {
            let typed = self.typed.get(&at);
            let found = self.found.get(&at).map_or(&[][..], Vec::as_slice);
            if typed.is_some() || !found.is_empty() {
                let room = MAX_SPELLINGS - usize::from(typed.is_some());
                let mut texts: Vec<_> = found.iter().take(room).map(|t| t.clone().with(&features)).collect();
                if let Some(c) = typed {
                    let first = if is_compatibility_ligature(*c) { texts.len() } else { 0 };
                    texts.insert(first, one(c).with(&features));
                }
                return texts;
            }
            let Some(&(tag, from, value)) = self.index.spelling_origins.get(&at) else { break };
            features.push(self.index.feature_giving((tag, value), from, at));
            at = from;
        }
        self.forms.get(&gid).map(one).into_iter().collect()
    }

    /// The characters of the ligature of glyphs `glyphs` by feature `tag`.
    fn joined(&self, tag: Tag, glyphs: &[u32]) -> Vec<LigatureText> {
        let mut out = vec![LigatureText { text: String::new(), features: vec![String::from_utf8_lossy(&tag).into_owned()] }];
        for g in glyphs {
            let parts = self.of(*g);
            let all = out.iter().flat_map(|start| parts.iter().map(move |part| start.then(part)));
            out = all.filter(|t| t.text.chars().count() <= MAX_LIGATURE_TEXT).take(MAX_SPELLINGS).collect();
        }
        out
    }
}

/// [`FontFace::ligature_texts`] of every glyph of `face`: first the ligatures of characters, then
/// those that join ligatures already found (a glyph can have both), then the glyphs that a feature
/// puts in place of a ligature.
fn read_ligature_texts(face: &FontFace) -> HashMap<u32, Vec<LigatureText>> {
    let index = face.gsub_index();
    if index.ligatures.is_empty() {
        return HashMap::new();
    }
    let mut spellings = Spellings { index, typed: HashMap::new(), forms: HashMap::new(), found: HashMap::new() };
    for &(c, g) in face.mapped_chars().iter().filter(|(c, _)| !c.is_control()) {
        let chars = if is_presentation_form(u32::from(c)) { &mut spellings.forms } else { &mut spellings.typed };
        chars.entry(g).or_insert(c);
    }
    for _ in 0..MAX_NESTED_LIGATURES {
        let mut next = Vec::new();
        for (g, all) in &index.ligatures {
            let previous = spellings.found.get(g).map_or(&[][..], Vec::as_slice);
            let mut known = previous.to_vec();
            for text in all.iter().flat_map(|(tag, glyphs)| spellings.joined(*tag, glyphs)) {
                if !known.contains(&text) {
                    // Expansions may be found a round after the compatibility characters they replace.
                    let count = text.compatibility_chars();
                    let place = known.partition_point(|t| t.compatibility_chars() <= count);
                    if place < MAX_LIGATURES_PER_GLYPH {
                        known.insert(place, text);
                        known.truncate(MAX_LIGATURES_PER_GLYPH);
                    }
                }
            }
            if known.as_slice() != previous {
                next.push((*g, known));
            }
        }
        if next.is_empty() {
            break;
        }
        spellings.found.extend(next);
    }
    let mut alternates: Vec<(u32, Vec<LigatureText>)> = vec![];
    for g in index.spelling_origins.keys() {
        if spellings.found.contains_key(g) || spellings.typed.contains_key(g) {
            continue;
        }
        let texts = spellings.of(*g);
        // One character alone is a letter's form and not a ligature's.
        if texts.iter().any(|t| t.text.chars().nth(1).is_some()) {
            alternates.push((*g, texts));
        }
    }
    spellings.found.extend(alternates);
    spellings.found
}

/// Is `c` in one of the Arabic Presentation Forms blocks?
fn is_presentation_form(c: u32) -> bool {
    (0xFB50..=0xFDFF).contains(&c) || (0xFE70..=0xFEFF).contains(&c)
}

/// Identifies the Latin and Armenian compatibility ligature characters.
fn is_compatibility_ligature(c: char) -> bool {
    matches!(c, '\u{FB00}'..='\u{FB06}' | '\u{FB13}'..='\u{FB17}')
}

/// Does the `GSUB` table of `font` list any of `tags` in its script list? At most [`MAX_FEATURES`]
/// script records are read; false when the font has no `GSUB` table or it cannot be read.
pub(super) fn lists_gsub_script(font: &skrifa::FontRef<'_>, tags: &[&[u8; 4]]) -> bool {
    font.gsub()
        .ok()
        .and_then(|g| g.script_list().ok())
        .is_some_and(|list| list.script_records().iter().take(MAX_FEATURES).any(|r| tags.contains(&&r.script_tag().to_be_bytes())))
}

/// Does `features` (a `GSUB` or `GPOS` feature list) have feature `tag` with at least one lookup?
/// At most [`MAX_FEATURES`] feature records are read.
fn has_feature(features: &skrifa::raw::tables::layout::FeatureList<'_>, tag: [u8; 4]) -> bool {
    features
        .feature_records()
        .iter()
        .take(MAX_FEATURES)
        .filter(|r| r.feature_tag().to_be_bytes() == tag)
        .any(|r| r.feature(features.offset_data()).is_ok_and(|f| !f.lookup_list_indices().is_empty()))
}

/// The features of [`FontFace::text_features`], from the feature list `features` and the lookups
/// `all` of a `GSUB` table. Only the kind of each lookup is read, of at most [`MAX_FEATURES`]
/// feature records, [`MAX_FEATURE_LOOKUPS`] lookups in each and [`MAX_LOOKUPS`] lookups in all; a
/// feature found once is not looked at again.
fn read_text_features<'a>(
    features: &skrifa::raw::tables::layout::FeatureList<'_>,
    all: &skrifa::raw::ArrayOfOffsets<'a, skrifa::raw::tables::gsub::SubstitutionLookup<'a>>,
) -> Vec<Tag> {
    let mut found: Vec<(u8, u8, Tag)> = vec![];
    let mut left = MAX_LOOKUPS;
    for record in features.feature_records().iter().take(MAX_FEATURES) {
        let tag = record.feature_tag().to_be_bytes();
        // Where the feature comes in the list, and whether one of its lookups of any kind counts.
        let (rank, any) = match &tag {
            b"liga" | b"clig" => ((0, 0, *b"liga"), true),
            b"dlig" => ((0, 1, tag), true),
            b"calt" => ((0, 2, tag), true),
            b"aalt" | b"salt" | b"swsh" | [b's', b's', ..] => match feature_rank(tag) {
                Some((a, b)) => ((a + 1, b, tag), false),
                None => continue,
            },
            _ => continue,
        };
        if found.contains(&rank) {
            continue;
        }
        let Ok(feature) = record.feature(features.offset_data()) else { continue };
        for i in feature.lookup_list_indices().iter().take(MAX_FEATURE_LOOKUPS) {
            if left == 0 {
                break;
            }
            left -= 1;
            let Ok(subtables) = all.get(usize::from(i.get())).and_then(|l| l.subtables()) else { continue };
            let text_only = matches!(
                subtables,
                SubstitutionSubtables::Ligature(_)
                    | SubstitutionSubtables::Contextual(_)
                    | SubstitutionSubtables::ChainContextual(_)
                    | SubstitutionSubtables::Reverse(_)
            );
            if any || text_only {
                found.push(rank);
                break;
            }
        }
    }
    found.sort_unstable();
    found.into_iter().map(|f| f.2).collect()
}

/// The total number of ligature sets, rules, and component glyphs read for spellings.
const MAX_LIGATURE_READS: usize = 1 << 16;

/// The maximum number of contextual calls followed from a feature's lookup.
const MAX_CONTEXT_DEPTH: usize = 4;

/// The total number of contextual rule sets, rules, and lookup records read for ligature spellings.
const MAX_CONTEXT_READS: usize = 1 << 16;

/// Adds the lookup indices that these contextual records call, within the remaining read budget.
fn read_calls(records: &[SequenceLookupRecord], reads: &mut usize, calls: &mut Vec<u16>) {
    let count = records.len().min(*reads);
    *reads -= count;
    calls.extend(records.iter().take(count).map(SequenceLookupRecord::lookup_list_index));
}

/// Reads the lookup records of contextual formats that store rules in sets.
fn read_rule_sets<'a, S, R>(mut sets: impl Iterator<Item = Option<S>>, rules: impl Fn(S) -> R, reads: &mut usize, calls: &mut Vec<u16>)
where
    R: Iterator<Item = Option<&'a [SequenceLookupRecord]>>,
{
    while *reads > 0 {
        let Some(set) = sets.next() else { break };
        *reads -= 1;
        let Some(set) = set else { continue };
        let mut rules = rules(set);
        while *reads > 0 {
            let Some(rule) = rules.next() else { break };
            *reads -= 1;
            if let Some(records) = rule {
                read_calls(records, reads, calls);
            }
        }
    }
}

/// Adds the lookup indices that the rules of the first `n` of `subtables` call, within the remaining
/// read budget, and returns how many subtables it read: none when they are not contextual.
fn read_called_lookups(subtables: &SubstitutionSubtables<'_>, n: usize, reads: &mut usize, calls: &mut Vec<u16>) -> usize {
    let mut read = 0;
    match subtables {
        SubstitutionSubtables::Contextual(subtables) => {
            for t in subtables.iter().take(n).inspect(|_| read += 1).flatten() {
                match t {
                    SequenceContext::Format1(t) => read_rule_sets(
                        t.seq_rule_sets().iter().map(|s| s.and_then(Result::ok)),
                        |s| s.seq_rules().iter().map(|r| r.ok().map(|r| r.seq_lookup_records())),
                        reads,
                        calls,
                    ),
                    SequenceContext::Format2(t) => read_rule_sets(
                        t.class_seq_rule_sets().iter().map(|s| s.and_then(Result::ok)),
                        |s| s.class_seq_rules().iter().map(|r| r.ok().map(|r| r.seq_lookup_records())),
                        reads,
                        calls,
                    ),
                    SequenceContext::Format3(t) => read_calls(t.seq_lookup_records(), reads, calls),
                }
            }
        }
        SubstitutionSubtables::ChainContextual(subtables) => {
            for t in subtables.iter().take(n).inspect(|_| read += 1).flatten() {
                match t {
                    ChainedSequenceContext::Format1(t) => read_rule_sets(
                        t.chained_seq_rule_sets().iter().map(|s| s.and_then(Result::ok)),
                        |s| s.chained_seq_rules().iter().map(|r| r.ok().map(|r| r.seq_lookup_records())),
                        reads,
                        calls,
                    ),
                    ChainedSequenceContext::Format2(t) => read_rule_sets(
                        t.chained_class_seq_rule_sets().iter().map(|s| s.and_then(Result::ok)),
                        |s| s.chained_class_seq_rules().iter().map(|r| r.ok().map(|r| r.seq_lookup_records())),
                        reads,
                        calls,
                    ),
                    ChainedSequenceContext::Format3(t) => read_calls(t.seq_lookup_records(), reads, calls),
                }
            }
        }
        _ => {}
    }
    read
}

impl GsubIndex {
    /// Records a substitution's first origin for glyph discovery and its first usable origin, with the
    /// value `spelling` gives its feature, for spelling.
    fn note_origin(&mut self, tag: Tag, spelling: Option<(Tag, u16)>, input: u32, glyph: u32) {
        if self.reached.len() < MAX_ENTRIES {
            self.reached.entry(glyph).or_insert((tag, Some(input)));
        }
        if let Some((tag, value)) = spelling
            && self.spelling_origins.len() < MAX_ENTRIES
        {
            self.spelling_origins.entry(glyph).or_insert((tag, input, value));
        }
    }

    /// Returns the feature and value that put glyph `to` in place of `from` (`salt=2`).
    /// Prefers a listed feature other than `aalt` when available and falls back to the usable
    /// `origin`, a feature and its value, when none is listed (`sups=2`).
    fn feature_giving(&self, origin: (Tag, u16), from: u32, to: u32) -> String {
        let subs = self.by_input.get(&from).map_or(&[][..], Vec::as_slice);
        let listed = subs.iter().filter(|s| can_be_on(s.feature)).filter_map(|s| Some((s.feature, s.value_for(to)?)));
        let (feature, value) = listed.min_by_key(|(feature, _)| feature == b"aalt").unwrap_or(origin);
        let name = String::from_utf8_lossy(&feature);
        if value == 1 { name.into_owned() } else { format!("{name}={value}") }
    }

    /// Reads ligature rules within the remaining budget and stores the bounded rules usable for
    /// spelling.
    fn read_ligature_subtable(&mut self, t: &LigatureSubstFormat1<'_>, tag: Tag, glyphs: u32, room: &mut usize) {
        let Ok(coverage) = t.coverage() else { return };
        let sets = t.ligature_sets();
        let mut covered = coverage.iter().enumerate();
        while *room > 0 {
            let Some((i, first)) = covered.next() else { break };
            *room -= 1;
            let Ok(set) = sets.get(i) else { continue };
            let mut rules = set.ligatures().iter();
            while *room > 0 {
                let Some(rule) = rules.next() else { break };
                *room -= 1;
                let Ok(rule) = rule else { continue };
                let rest = rule.component_glyph_ids();
                let Some(left) = room.checked_sub(rest.len() + 1) else {
                    *room = 0;
                    return;
                };
                *room = left;
                let glyph = u32::from(rule.ligature_glyph().to_u16());
                if glyph >= glyphs || rest.len() >= MAX_LIGATURE_TEXT {
                    continue;
                }
                let kept = self.ligatures.entry(glyph).or_default();
                if kept.len() < MAX_LIGATURES_PER_GLYPH {
                    let joins = std::iter::once(first.to_u32()).chain(rest.iter().map(|g| u32::from(g.get().to_u16()))).collect();
                    kept.push((tag, joins));
                }
            }
        }
    }

    /// Indexes spellings from directly named ligature lookups and from bounded contextual calls.
    fn read_ligatures(&mut self, lookups: &SubstitutionLookupList<'_>, roots: impl Iterator<Item = (u16, Tag)>, glyphs: u32) {
        let all = lookups.lookups();
        let mut seen = HashSet::new();
        let mut pending: VecDeque<_> = roots.filter(|pair| seen.insert(*pair)).map(|(lookup, tag)| (lookup, tag, 0)).collect();
        let mut reads = MAX_SUBTABLE_READS;
        let mut rule_reads = MAX_CONTEXT_READS;
        let mut room = MAX_LIGATURE_READS;
        while let Some((lookup, tag, depth)) = pending.pop_front() {
            if reads == 0 || room == 0 {
                break;
            }
            let Ok(lookup) = all.get(usize::from(lookup)) else { continue };
            if let SubstitutionLookup::Extension(ext) = &lookup {
                // The reader scans extension headers to identify the subtable type.
                let headers = ext.subtable_offsets().len();
                if headers >= reads {
                    continue;
                }
                reads -= headers;
            }
            let Ok(subtables) = lookup.subtables() else { continue };
            let n = MAX_SUBTABLES.min(reads);
            let mut calls = Vec::new();
            match &subtables {
                SubstitutionSubtables::Ligature(subtables) => {
                    for t in subtables.iter().take(n).inspect(|_| reads -= 1).flatten() {
                        self.read_ligature_subtable(&t, tag, glyphs, &mut room);
                        if room == 0 {
                            break;
                        }
                    }
                }
                _ if depth < MAX_CONTEXT_DEPTH && rule_reads > 0 => reads -= read_called_lookups(&subtables, n, &mut rule_reads, &mut calls),
                _ => {}
            }
            for called in calls {
                if seen.len() == MAX_LOOKUPS {
                    break;
                }
                if usize::from(called) < all.len() && seen.insert((called, tag)) {
                    pending.push_back((called, tag, depth + 1));
                }
            }
        }
    }

    /// Read `face`'s `GSUB` table. Empty when the face has none or it cannot be read; glyph ids past
    /// the face's glyph count are left out; the caps above bound what a damaged table makes it read.
    fn read(face: &FontFace) -> Self {
        let mut index = Self::default();
        let Some(font) = face.skrifa() else { return index };
        let Ok(gsub) = font.gsub() else { return index };
        let (Ok(features), Ok(lookups)) = (gsub.feature_list(), gsub.lookup_list()) else { return index };
        let glyphs = font.maxp().map_or(0, |m| u32::from(m.num_glyphs()));
        // The lookups of the features, by rank and lookup index. The feature records are read in
        // rank order, so the cap on lookups in all leaves out the lowest ranked ones.
        let records = features.feature_records();
        let mut ranked: Vec<((u8, u8), usize, [u8; 4])> = records
            .iter()
            .take(MAX_FEATURES)
            .enumerate()
            .map(|(i, r)| {
                let tag = r.feature_tag().to_be_bytes();
                (feature_rank(tag).unwrap_or(UNLISTED), i, tag)
            })
            .collect();
        ranked.sort_unstable_by_key(|r| (r.0, r.1));
        let mut wanted: Vec<((u8, u8), u16, [u8; 4])> = vec![];
        for (rank, i, tag) in ranked {
            let room = MAX_LOOKUPS.saturating_sub(wanted.len());
            if room == 0 {
                break;
            }
            let Some(record) = records.get(i) else { continue };
            let Ok(feature) = record.feature(features.offset_data()) else { continue };
            wanted.extend(feature.lookup_list_indices().iter().take(MAX_FEATURE_LOOKUPS.min(room)).map(|i| (rank, i.get(), tag)));
        }
        wanted.sort_by_key(|w| (w.0, w.1));
        let usable = wanted.iter().filter(|w| can_be_on(w.2)).map(|&(_, lookup, tag)| (lookup, tag));
        index.read_ligatures(&lookups, usable, glyphs);
        // Keep the first usable tag even when a higher priority tag shares the same lookup.
        let mut spelling_tags = HashMap::new();
        for &(rank, lookup, tag) in &wanted {
            if tag != *b"ccmp" && can_be_on(tag) {
                spelling_tags.entry((rank, lookup)).or_insert(tag);
            }
        }
        wanted.dedup_by_key(|w| (w.0, w.1));
        let all = lookups.lookups();
        index.in_text = read_text_features(&features, &all);
        let mut reads = MAX_SUBTABLE_READS;
        let mut entries = 0_usize;
        for (rank, lookup, tag) in wanted {
            if reads == 0 || entries >= MAX_ENTRIES {
                break;
            }
            let Ok(subtables) = all.get(usize::from(lookup)).and_then(|l| l.subtables()) else { continue };
            let n = MAX_SUBTABLES.min(reads);
            let listed = rank != UNLISTED;
            let spelling_tag = spelling_tags.get(&(rank, lookup)).copied();
            // A glyph takes the first subtable of a lookup whose coverage holds it.
            let mut seen: HashSet<u32> = HashSet::new();
            let mut note = |index: &mut Self, input: u32, kind: SubstitutionKind, out: Vec<u32>| {
                if !seen.insert(input) {
                    return;
                }
                let sub = Substitution::filtered(tag, kind, out, glyphs);
                for (i, &g) in sub.glyphs.iter().enumerate().filter(|&(_, &g)| g != input) {
                    index.note_origin(tag, spelling_tag.zip(sub.value_at(i)), input, g);
                }
                if listed && !sub.glyphs.is_empty() && entries < MAX_ENTRIES {
                    entries += 1;
                    index.by_input.entry(input).or_default().push(sub);
                }
            };
            match subtables {
                SubstitutionSubtables::Single(s) => {
                    for t in s.iter().take(n).inspect(|_| reads -= 1).flatten() {
                        for (input, to) in single_pairs(&t, MAX_ENTRIES) {
                            note(&mut index, input, SubstitutionKind::Single, vec![to]);
                        }
                    }
                }
                SubstitutionSubtables::Alternate(s) => {
                    for t in s.iter().take(n).inspect(|_| reads -= 1).flatten() {
                        for (input, set) in alternate_sets(&t, MAX_ENTRIES) {
                            note(&mut index, input, SubstitutionKind::Alternate, set);
                        }
                    }
                }
                SubstitutionSubtables::Multiple(s) => {
                    let mut covered: HashSet<u32> = HashSet::new();
                    for t in s.iter().take(n).inspect(|_| reads -= 1).flatten() {
                        for (input, to) in multiple_pairs(&t, MAX_ENTRIES) {
                            // Not listed as alternates, only reached.
                            if covered.insert(input) {
                                let spelling = spelling_tag.filter(|_| to.len() == 1).map(|tag| (tag, 1));
                                for g in to.into_iter().filter(|g| *g < glyphs && *g != input) {
                                    index.note_origin(tag, spelling, input, g);
                                }
                            }
                        }
                    }
                }
                SubstitutionSubtables::Ligature(s) => {
                    for t in s.iter().take(n).inspect(|_| reads -= 1).flatten() {
                        for g in ligature_glyphs(&t, MAX_ENTRIES).into_iter().filter(|g| *g < glyphs) {
                            if index.reached.len() < MAX_ENTRIES {
                                index.reached.entry(g).or_insert((tag, None));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        index
    }
}

/// The most substitutions [`FontFace::glyph_origin`] follows back.
const MAX_ORIGIN_STEPS: usize = 8;

/// The character a glyph comes from ([`FontFace::glyph_origin`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphOrigin {
    pub ch: char,
    /// The features from the glyph back to the character's glyph, the glyph's own first.
    pub features: Vec<[u8; 4]>,
}

impl GlyphOrigin {
    /// The place in a word that the glyph's features give it: the first of `init`, `medi`, `fina`
    /// and `isol` among them, `None` when none is (a letter that does not join).
    pub fn position(&self) -> Option<crate::JoiningPosition> {
        self.features.iter().find_map(|f| match f {
            b"init" => Some(crate::JoiningPosition::Initial),
            b"medi" => Some(crate::JoiningPosition::Medial),
            b"fina" => Some(crate::JoiningPosition::Final),
            b"isol" => Some(crate::JoiningPosition::Isolated),
            _ => None,
        })
    }
}

/// Where a letter stands in a word, as the `init`, `medi`, `fina` and `isol` features say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoiningPosition {
    Initial,
    Medial,
    Final,
    Isolated,
}

impl FontFace {
    fn gsub_index(&self) -> &GsubIndex {
        self.gsub.get_or_init(|| GsubIndex::read(self))
    }

    /// Does the face's `GSUB` table have feature `tag` with at least one lookup? At most
    /// [`MAX_FEATURES`] feature records are read; false when the face has no `GSUB` table or it
    /// cannot be read.
    pub fn has_substitution_feature(&self, tag: [u8; 4]) -> bool {
        let Some(font) = self.skrifa() else { return false };
        font.gsub().ok().and_then(|g| g.feature_list().ok()).is_some_and(|features| has_feature(&features, tag))
    }

    /// Does the face's `GSUB` table list any of `tags` in its script list ([`lists_gsub_script`])?
    pub(super) fn has_gsub_script(&self, tags: &[&[u8; 4]]) -> bool {
        !tags.is_empty() && self.skrifa().is_some_and(|font| lists_gsub_script(&font, tags))
    }

    /// Does the face's `GPOS` table have feature `tag` with at least one lookup? At most
    /// [`MAX_FEATURES`] feature records are read; false when the face has no `GPOS` table or it
    /// cannot be read.
    pub fn has_positioning_feature(&self, tag: [u8; 4]) -> bool {
        let Some(font) = self.skrifa() else { return false };
        font.gpos().ok().and_then(|g| g.feature_list().ok()).is_some_and(|features| has_feature(&features, tag))
    }

    /// What the features `aalt`, `salt`, `ss01` to `ss20`, `swsh`, `cv01` to `cv99`, `hist`,
    /// `jalt`, `nalt`, `ornm` and `titl` of the face's `GSUB` table substitute for glyph `gid`, in
    /// that order of features and within a feature in lookup order: the glyph of each single
    /// substitution (lookup type 1) and the whole set of each alternate substitution (type 3), in
    /// extension lookups (type 7) too, as the shaper reads them. A feature gives the glyph its
    /// first substitution (the first subtable of the lookup whose coverage holds it). Ligatures and
    /// contextual substitutions depend on the glyphs around `gid` and are not read
    /// ([`crate::alternates_in_context`] finds them in a text), nor is the choice of a variable
    /// font's instance of `FeatureVariations`. Empty when the face has no `GSUB` table or it cannot
    /// be read; glyph ids past the face's glyph count are left out.
    pub fn substitutions(&self, gid: u32) -> Vec<Substitution> {
        self.gsub_index().by_input.get(&gid).cloned().unwrap_or_default()
    }

    /// The features a character style can turn on or off whose glyphs can depend on the characters
    /// around a glyph, so that [`Self::substitutions`] does not give them: `liga` (also for a face
    /// that has only `clig`, which the style's `liga` turns on too), `dlig` and `calt` when they
    /// have a lookup of any type, then those of `aalt`, `salt`, `ss01` to `ss20` and `swsh` with a
    /// ligature or contextual lookup (types 4, 5, 6 and 8). Empty when the face has no `GSUB` table
    /// or it cannot be read.
    pub fn text_features(&self) -> &[[u8; 4]] {
        &self.gsub_index().in_text
    }

    /// Do [`Self::substitutions`] of glyph `gid` give a glyph other than `gid` itself? It reads the
    /// face's index without copying the substitutions, so the Glyphs panel asks it for each cell it
    /// draws.
    pub fn has_alternates(&self, gid: u32) -> bool {
        self.gsub_index().by_input.get(&gid).is_some_and(|subs| subs.iter().any(|s| s.glyphs.iter().any(|&g| g != gid)))
    }

    /// The feature of the `GSUB` table that gives glyph `gid` as a substitute (by a single,
    /// multiple, alternate or ligature substitution), a listed feature ([`Self::substitutions`])
    /// before another (`init`, `liga`), if any does. Not read through a contextual lookup.
    pub fn feature_reaching(&self, gid: u32) -> Option<[u8; 4]> {
        self.gsub_index().reached.get(&gid).map(|r| r.0)
    }

    /// The characters that ligature substitutions of the `GSUB` table join into glyph `gid`, in
    /// lookup order: `/m5` for a glyph that `calt` gives for a slash, an m and a 5. A ligature that
    /// joins another ligature can use its expanded spelling. Ordinary characters are tried before
    /// expansions, and spellings with fewer compatibility ligature characters come first.
    /// A glyph that a feature puts in place of a character's has that character (lam for its
    /// initial form), and one put in place of a ligature has the ligature's characters. A ligature
    /// is left out when one of its glyphs has no character, or when a character style has no tag
    /// for its feature and the shaper does not have the feature on for every text. The text around the characters and their style
    /// can keep the ligature from being drawn ([`crate::glyph_drawn_at`] gives the glyph drawn).
    /// Includes lookups called by contextual and chained contextual rules under the calling
    /// feature's tag. The spelling contains only the characters joined by the ligature. Read once
    /// for the face.
    pub fn ligature_texts(&self, gid: u32) -> &[LigatureText] {
        self.gsub_index().ligature_texts.get_or_init(|| read_ligature_texts(self)).get(&gid).map_or(&[], Vec::as_slice)
    }

    /// Where glyph `gid` comes from: the character whose glyph the `GSUB` table's substitutions
    /// lead to it from, and the features on the way, `gid`'s own first (`aalt`, then `fina` for
    /// `yehfarsi.fina.alt2`, whose character is U+06CC). The chain follows the first substitution
    /// that gives each glyph back to a glyph none gives, as far as [`MAX_ORIGIN_STEPS`] steps; a
    /// presentation-form character that maps a glyph in the chain does not stop it, and the
    /// character is the lowest one outside the Arabic presentation forms that maps the glyph it
    /// ends on (the lowest of all when only presentation forms do). `None` when no character maps
    /// that glyph (a glyph no feature reaches, a ligature).
    pub fn glyph_origin(&self, gid: u32) -> Option<GlyphOrigin> {
        self.origin_from(gid, |at| self.gsub_index().reached.get(&at).copied())
    }

    /// Returns the source character and feature chain usable for spelling this glyph.
    pub fn usable_glyph_origin(&self, gid: u32) -> Option<GlyphOrigin> {
        self.origin_from(gid, |at| self.gsub_index().spelling_origins.get(&at).map(|&(tag, from, _)| (tag, Some(from))))
            .filter(|origin| !origin.features.is_empty())
    }

    /// Follows substitution origins back to a mapped character.
    fn origin_from(&self, gid: u32, substitution: impl Fn(u32) -> Option<(Tag, Option<u32>)>) -> Option<GlyphOrigin> {
        let mut features = vec![];
        let mut at = gid;
        for _ in 0..MAX_ORIGIN_STEPS {
            let Some((tag, from)) = substitution(at) else { break };
            features.push(tag);
            at = from?;
        }
        let map = self.character_map()?;
        let mut chars: Vec<u32> = map.mappings().filter(|(_, g)| g.to_u32() == at).map(|(c, _)| c).collect();
        chars.sort_by_key(|c| (is_presentation_form(*c), *c));
        let ch = chars.first().copied().and_then(char::from_u32)?;
        Some(GlyphOrigin { ch, features })
    }

    /// The name of glyph `gid` from the font's `post` or `CFF` table: `None` for a glyph past the
    /// face's glyphs, or when the font has no names (the ids are then `gid12`). The names are read
    /// once for the face, in one pass over the table.
    pub fn glyph_name(&self, gid: u32) -> Option<String> {
        let names = self.glyph_names.get_or_init(|| {
            let Some(font) = self.skrifa() else { return Vec::new() };
            let names = font.glyph_names();
            let mut out = vec![None; names.num_glyphs() as usize];
            for (id, name) in names.iter() {
                if let Some(slot) = out.get_mut(id.to_u32() as usize)
                    && !name.is_synthesized()
                {
                    *slot = Some(Box::from(name.as_str()));
                }
            }
            out
        });
        names.get(usize::try_from(gid).ok()?)?.as_deref().map(str::to_string)
    }

    /// The kinds of glyph the face's `GSUB` table gives ([`GlyphCategoryKind`]), in the order of
    /// [`GlyphCategoryKind::all`], each with the glyphs that the single, alternate, multiple and
    /// ligature substitutions of its features put in place of others (in extension lookups too),
    /// each glyph once by id, `.notdef` and ids past the face's glyph count left out. A single,
    /// alternate or multiple substitution of a glyph an earlier subtable of its lookup covers is
    /// left out, since that substitution is never made. A kind
    /// without glyphs is left out. A stylistic set takes its name from the font's `name` table,
    /// when the font gives one. Contextual lookups are not followed, nor is the choice of a
    /// variable font's instance of `FeatureVariations`. Read once for the face; empty when it has
    /// no `GSUB` table or the table cannot be read.
    pub fn glyph_categories(&self) -> &[GlyphCategory] {
        self.gsub_index().categories.get_or_init(|| read_categories(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test font lists ligatures, stylistic set 2 with its name, small caps and figures, by
    /// glyph id; its `cswh` feature has no lookups, so it lists no swashes, and small caps leave out
    /// the C of a substitution an earlier subtable shadows.
    #[test]
    fn categories_list_the_glyphs_each_kind_of_feature_gives() {
        use crate::test_fonts::{CATEGORIES_FAMILY, categories_font, source_sans_gid};
        let db = super::super::FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(categories_font().expect("the test font builds")), 1);
        let face = db.face(CATEGORIES_FAMILY, "Regular").expect("the test face");
        let g = |c| u32::from(source_sans_gid(c).expect("a glyph"));
        let mut figures = vec![g('7'), g('8')];
        figures.sort_unstable();
        let found: Vec<(String, Option<String>, Vec<u32>)> =
            face.glyph_categories().iter().map(|c| (c.kind.id(), c.name.clone(), c.glyphs.clone())).collect();
        assert_eq!(
            found,
            [
                ("ligatures".to_string(), None, vec![g('L')]),
                ("ss02".to_string(), Some("Round Dots".to_string()), vec![g('G')]),
                ("smallCaps".to_string(), None, vec![g('B')]),
                ("figures".to_string(), None, figures),
            ]
        );
        assert!(std::ptr::eq(face.glyph_categories(), face.glyph_categories()), "read once");
    }

    /// A face whose `GSUB` table has no features has no categories.
    #[test]
    fn a_face_without_features_has_no_categories() {
        use crate::test_fonts::{HALF_FORM_FAMILY, half_form_font};
        let db = super::super::FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(half_form_font(false).expect("the test font builds")), 1);
        let face = db.face(HALF_FORM_FAMILY, "Regular").expect("the test face");
        assert!(face.glyph_categories().is_empty());
    }

    /// The names read in one pass are the names the font gives each glyph id, for every bundled
    /// face, and a glyph past the face's glyphs has none.
    #[test]
    fn glyph_names_read_once_match_each_glyphs_own_name() {
        let db = super::super::FontDb::with_font_dirs(vec![]);
        let mut checked = 0;
        for family in db.families() {
            for style in db.styles(&family) {
                let Some(face) = db.face(&family, &style) else { continue };
                let Some(font) = face.skrifa() else { continue };
                let names = font.glyph_names();
                for gid in 0..face.glyph_count() {
                    let own = names.get(skrifa::GlyphId::new(gid)).filter(|n| !n.is_synthesized()).map(|n| n.as_str().to_string());
                    assert_eq!(face.glyph_name(gid), own, "{family} {style}: glyph {gid}");
                    checked += 1;
                }
                assert_eq!(face.glyph_name(face.glyph_count()), None, "{family} {style}");
            }
        }
        assert!(checked > 0, "the bundled faces have glyphs");
    }

    #[test]
    fn kinds_round_trip_through_their_ids() {
        assert_eq!(GlyphCategoryKind::StylisticSet(3).id(), "ss03");
        assert_eq!(GlyphCategoryKind::from_id("ss03"), Some(GlyphCategoryKind::StylisticSet(3)));
        assert_eq!(GlyphCategoryKind::from_id("ss3"), None);
        assert_eq!(GlyphCategoryKind::from_id("stylisticAlternates"), Some(GlyphCategoryKind::StylisticAlternates));
        assert_eq!(GlyphCategoryKind::from_id("figures"), Some(GlyphCategoryKind::Figures));
        assert_eq!(GlyphCategoryKind::StylisticSet(7).features(), [*b"ss07"]);
        assert_eq!(GlyphCategoryKind::StylisticSet(20).features(), [*b"ss20"]);
        assert_eq!(GlyphCategoryKind::from_id("ss21"), None);
        assert_eq!(GlyphCategoryKind::from_id("Ligatures"), None);
    }
}
