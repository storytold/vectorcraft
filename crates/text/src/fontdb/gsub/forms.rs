//! OpenType feature substitutions that produce a single glyph from one or more input glyphs.
//! A feature can replace the components of a ligature before another feature joins them.

use std::collections::{BTreeMap, HashSet, VecDeque};

use skrifa::FontRef;
use skrifa::raw::TableProvider;
use skrifa::raw::tables::gsub::{
    AlternateSubstFormat1, LigatureSubstFormat1, MultipleSubstFormat1, SingleSubst, SubstitutionLookup, SubstitutionLookupList, SubstitutionSubtables,
};
use skrifa::raw::types::GlyphId16;

use super::{
    ALWAYS_ON, MAX_CONTEXT_DEPTH, MAX_CONTEXT_READS, MAX_FEATURE_LOOKUPS, MAX_FEATURES, MAX_LOOKUPS, MAX_SET, MAX_SUBTABLE_READS, MAX_SUBTABLES, Tag,
    read_called_lookups,
};
use crate::FontFace;

/// The features the shaper has on for every text or for the script that uses them, besides
/// [`ALWAYS_ON`].
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/featurelist>
const ON_BY_DEFAULT: [&[u8; 4]; 17] = [
    b"calt", b"cfar", b"clig", b"fin2", b"fin3", b"liga", b"ltra", b"ltrm", b"med2", b"rand", b"rkrf", b"rtla", b"rtlm", b"rvrn", b"stch", b"tjmo",
    b"vjmo",
];

/// The maximum number of explicit features in one result. A proportional oldstyle figure uses two.
const MAX_TOGETHER: usize = 2;

/// The maximum number of successive lookups followed. The count includes substitutions of ligature
/// components and of a glyph produced by an earlier lookup.
const MAX_STEPS: usize = 3;

/// The maximum combined number of distinct intermediate rows and single-glyph results.
const MAX_FEATURE_GLYPHS: usize = 1024;

/// Features that are on together, by tag, each with its value.
type Features = Vec<(Tag, u16)>;

/// A glyph that features put in place of others ([`FontFace::feature_glyphs`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FeatureGlyph {
    pub gid: u32,
    /// The features that give it when they are on together, by tag, each with its value (2 for
    /// `salt=2`). None for a glyph that the features on by default give.
    pub features: Vec<([u8; 4], u16)>,
}

/// What [`FontFace::feature_glyphs`] finds.
#[derive(Clone, Debug, Default)]
pub struct FeatureGlyphs {
    pub glyphs: Vec<FeatureGlyph>,
    /// Whether the search came to a limit on what it reads and lists, so that the features may give more glyphs.
    pub cut_short: bool,
}

/// The lookups that [`FontFace::feature_glyphs`] looks in.
#[derive(Debug, Default)]
pub(super) struct FeatureLookups {
    lookups: Vec<FeatureLookup>,
    /// Whether a limit left some of them out, or some of the subtables of one.
    cut_short: bool,
}

/// A lookup that puts glyphs in place of others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeatureLookup {
    index: u16,
    /// The tag of its feature, or `None` when that is on by default.
    tag: Option<Tag>,
    /// Whether it joins a row of glyphs in a ligature. Otherwise it replaces them one by one.
    joins: bool,
}

impl FeatureLookup {
    /// Can it change `row`, glyphs that features `on` gave? Of several glyphs, only one explicit feature replaces
    /// some before they are joined.
    fn applies(self, row: &[u32], on: &[(Tag, u16)]) -> bool {
        if self.joins {
            return row.len() > 1;
        }
        on.is_empty() || row.len() == 1 || matches!(on, [(only, _)] if Some(*only) == self.tag)
    }
}

impl FontFace {
    /// Returns the single glyphs that the face's `GSUB` features substitute for `glyphs`. Single,
    /// alternate, and one-to-one multiple substitutions can replace individual glyphs. Ligature
    /// substitutions must join the entire row. Before a row is joined, its components can be
    /// replaced by a single explicit feature, with default features considered while no explicit
    /// feature is active. Each result lists up to two explicit features, and `aalt` appears alone.
    /// A glyph supplied entirely by default features such as `liga`, `calt`, `ccmp`, or `locl`
    /// has an empty feature list.
    ///
    /// Up to three lookups of those features are followed one after the other. They are read without
    /// checking their order or the context of the rules that call them, so a text may not draw a glyph
    /// listed here: lay it out to tell. `glyphs` themselves, `.notdef` and ids past the face's glyph
    /// count are left out. Empty when the face has no `GSUB` table or the table cannot be read.
    pub fn feature_glyphs(&self, glyphs: &[u32]) -> FeatureGlyphs {
        let mut found = FeatureGlyphs::default();
        let Some(font) = self.skrifa() else { return found };
        let Some(lookups) = font.gsub().ok().and_then(|g| g.lookup_list().ok()) else { return found };
        let roots = self.gsub_index().feature_lookups.get_or_init(|| read_feature_lookups(&font, &lookups));
        found.cut_short = roots.cut_short;
        let count = self.glyph_count();
        let mut reads = MAX_SUBTABLE_READS;
        let mut seen = HashSet::new();
        // What the next lookup takes: glyphs in a row, with the features that gave them.
        let mut rows: Vec<(Vec<u32>, Features)> = vec![(glyphs.to_vec(), vec![])];
        for _ in 0..MAX_STEPS {
            let mut next = vec![];
            for (row, on) in &rows {
                for &FeatureLookup { index, tag, .. } in roots.lookups.iter().filter(|lookup| follows(on, lookup.tag) && lookup.applies(row, on)) {
                    for (row, value) in put_in_place(&lookups, index, row, &mut reads) {
                        // The last alternate of a glyph that is read.
                        found.cut_short |= usize::from(value) == MAX_SET;
                        if row.as_slice() == glyphs || row.iter().any(|&gid| gid == 0 || gid >= count) {
                            continue;
                        }
                        let Some(features) = with_feature(on, tag, value) else { continue };
                        if !seen.insert((row.clone(), features.clone())) {
                            continue;
                        }
                        if let [gid] = row.as_slice() {
                            found.glyphs.push(FeatureGlyph { gid: *gid, features: features.clone() });
                        }
                        if seen.len() == MAX_FEATURE_GLYPHS {
                            found.cut_short = true;
                            return found;
                        }
                        next.push((row, features));
                    }
                    if reads == 0 {
                        found.cut_short = true;
                        return found;
                    }
                }
            }
            rows = next;
        }
        found
    }
}

/// Is a lookup of feature `tag` followed after lookups of features `on`? `None`: of a feature that is
/// on by default. No lookup of a feature follows `aalt`, which gives every alternate at once.
fn follows(on: &[(Tag, u16)], tag: Option<Tag>) -> bool {
    let Some(tag) = tag else { return true };
    let is_on = |tag: &Tag| on.iter().any(|(other, _)| other == tag);
    on.is_empty() || (!is_on(b"aalt") && (is_on(&tag) || (tag != *b"aalt" && on.len() < MAX_TOGETHER)))
}

/// Features `on` with feature `tag` at `value`. `None` when `tag` is on at another value: one that
/// picks an alternate by its number.
fn with_feature(on: &[(Tag, u16)], tag: Option<Tag>, value: u16) -> Option<Features> {
    let mut features = on.to_vec();
    let Some(tag) = tag else { return Some(features) };
    if let Some((_, of)) = features.iter_mut().find(|(other, _)| *other == tag) {
        // A substitution of one glyph for another has value 1, and takes any value of its feature.
        if *of != value && *of != 1 && value != 1 {
            return None;
        }
        *of = value.max(*of);
    } else {
        features.push((tag, value));
        features.sort_unstable();
    }
    Some(features)
}

/// The number of subtables that `subtables` has, and whether they join glyphs in a ligature (`true`) or replace
/// them one by one (`false`). `None`: they do neither, as those that only call other lookups.
fn kind_of(subtables: &SubstitutionSubtables<'_>) -> (usize, Option<bool>) {
    match subtables {
        SubstitutionSubtables::Single(s) => (s.len(), Some(false)),
        SubstitutionSubtables::Multiple(s) => (s.len(), Some(false)),
        SubstitutionSubtables::Alternate(s) => (s.len(), Some(false)),
        SubstitutionSubtables::Ligature(s) => (s.len(), Some(true)),
        SubstitutionSubtables::Contextual(s) => (s.len(), None),
        SubstitutionSubtables::ChainContextual(s) => (s.len(), None),
        _ => (0, None),
    }
}

/// The lookups of the features that put glyphs in place of others: those the feature records name, and
/// those that their contextual rules call. Each comes once with the same feature, and the caps of the
/// parent module bound what a damaged table makes it read.
fn read_feature_lookups(font: &FontRef<'_>, lookups: &SubstitutionLookupList<'_>) -> FeatureLookups {
    let mut found = FeatureLookups::default();
    let Some(features) = font.gsub().ok().and_then(|g| g.feature_list().ok()) else { return found };
    let mut seen: HashSet<(u16, Option<Tag>)> = HashSet::new();
    let mut pending = VecDeque::new();
    let records = features.feature_records();
    found.cut_short = records.len() > MAX_FEATURES;
    for record in records.iter().take(MAX_FEATURES) {
        let tag = record.feature_tag().to_be_bytes();
        let tag = (!ALWAYS_ON.contains(&&tag) && !ON_BY_DEFAULT.contains(&&tag)).then_some(tag);
        let Ok(feature) = record.feature(features.offset_data()) else { continue };
        let named = feature.lookup_list_indices();
        found.cut_short |= named.len() > MAX_FEATURE_LOOKUPS;
        for lookup in named.iter().take(MAX_FEATURE_LOOKUPS) {
            if seen.len() < MAX_LOOKUPS && seen.insert((lookup.get(), tag)) {
                pending.push_back((lookup.get(), tag, 0));
            }
        }
    }
    let all = lookups.lookups();
    let mut reads = MAX_SUBTABLE_READS;
    let mut rule_reads = MAX_CONTEXT_READS;
    while let Some((index, tag, depth)) = pending.pop_front() {
        let Ok(lookup) = all.get(usize::from(index)) else { continue };
        // The headers of an extension lookup are read each time the lookup is.
        if let SubstitutionLookup::Extension(ext) = &lookup
            && ext.subtable_offsets().len() > MAX_SUBTABLES
        {
            found.cut_short = true;
            continue;
        }
        let Ok(subtables) = lookup.subtables() else { continue };
        let (count, joins) = kind_of(&subtables);
        found.cut_short |= count > MAX_SUBTABLES;
        if let Some(joins) = joins {
            if count > 0 {
                found.lookups.push(FeatureLookup { index, tag, joins });
            }
            continue;
        }
        let mut calls = vec![];
        reads -= read_called_lookups(&subtables, MAX_SUBTABLES.min(reads), &mut rule_reads, &mut calls);
        for called in calls {
            if usize::from(called) >= all.len() || seen.contains(&(called, tag)) {
                continue;
            }
            if depth == MAX_CONTEXT_DEPTH {
                found.cut_short = true;
            } else if seen.len() < MAX_LOOKUPS {
                seen.insert((called, tag));
                pending.push_back((called, tag, depth + 1));
            }
        }
    }
    found.cut_short |= seen.len() == MAX_LOOKUPS || reads == 0 || rule_reads == 0;
    found
}

/// Returns the rows a lookup substitutes, each with its feature value. A ligature replaces the
/// entire row. In another lookup each value replaces the glyphs that have a substitution at that
/// value in their first applicable subtable.
/// `reads` bounds the number of subtables and ligature rules examined.
fn put_in_place(lookups: &SubstitutionLookupList<'_>, lookup: u16, row: &[u32], reads: &mut usize) -> Vec<(Vec<u32>, u16)> {
    let Some((first, rest)) = row.split_first() else { return vec![] };
    let Ok(first) = u16::try_from(*first).map(GlyphId16::new) else { return vec![] };
    let all = lookups.lookups();
    let Ok(subtables) = all.get(usize::from(lookup)).and_then(|l| l.subtables()) else { return vec![] };
    if let SubstitutionSubtables::Ligature(s) = &subtables {
        let given = s.iter().take(MAX_SUBTABLES.min(*reads)).flatten().find_map(|t| {
            *reads = reads.saturating_sub(1);
            ligature(&t, first, rest, reads)
        });
        return given.into_iter().collect();
    }
    let mut given = BTreeMap::new();
    for (i, &gid) in row.iter().enumerate() {
        let Ok(glyph) = u16::try_from(gid).map(GlyphId16::new) else { return vec![] };
        for (to, value) in replacements(&subtables, glyph, reads) {
            let glyphs = given.entry(value).or_insert_with(|| row.to_vec());
            glyphs[i] = to;
        }
        if *reads == 0 && i + 1 < row.len() {
            return vec![];
        }
    }
    given.into_iter().map(|(value, glyphs)| (glyphs, value)).collect()
}

/// Returns the single-glyph replacements from the first subtable that applies to `glyph`.
fn replacements(subtables: &SubstitutionSubtables<'_>, glyph: GlyphId16, reads: &mut usize) -> Vec<(u32, u16)> {
    let n = MAX_SUBTABLES.min(*reads);
    let given = match subtables {
        SubstitutionSubtables::Single(s) => s.iter().take(n).inspect(|_| *reads -= 1).flatten().find_map(|t| single(&t, glyph)),
        SubstitutionSubtables::Multiple(s) => s.iter().take(n).inspect(|_| *reads -= 1).flatten().find_map(|t| multiple(&t, glyph)),
        SubstitutionSubtables::Alternate(s) => s.iter().take(n).inspect(|_| *reads -= 1).flatten().find_map(|t| alternates(&t, glyph)),
        _ => None,
    };
    given.unwrap_or_default()
}

/// The glyph `t` puts in place of `glyph`.
fn single(t: &SingleSubst<'_>, glyph: GlyphId16) -> Option<Vec<(u32, u16)>> {
    let to = match t {
        SingleSubst::Format1(t) => {
            t.coverage().ok()?.get(glyph)?;
            // The delta is added modulo 65536.
            glyph.to_u16().wrapping_add_signed(t.delta_glyph_id())
        }
        SingleSubst::Format2(t) => {
            let index = t.coverage().ok()?.get(glyph)?;
            t.substitute_glyph_ids().get(usize::from(index))?.get().to_u16()
        }
    };
    Some(vec![(u32::from(to), 1)])
}

/// The one glyph `t` puts in place of `glyph`; empty when it puts several there, or none.
fn multiple(t: &MultipleSubstFormat1<'_>, glyph: GlyphId16) -> Option<Vec<(u32, u16)>> {
    let index = t.coverage().ok()?.get(glyph)?;
    let sequence = t.sequences().get(usize::from(index)).ok()?;
    let to = sequence.substitute_glyph_ids();
    Some(if let [one] = to { vec![(u32::from(one.get().to_u16()), 1)] } else { vec![] })
}

/// The alternates `t` has for `glyph`, each with the feature value that takes it.
fn alternates(t: &AlternateSubstFormat1<'_>, glyph: GlyphId16) -> Option<Vec<(u32, u16)>> {
    let index = t.coverage().ok()?.get(glyph)?;
    let set = t.alternate_sets().get(usize::from(index)).ok()?;
    Some(set.alternate_glyph_ids().iter().take(MAX_SET).zip(1..).map(|(to, value)| (u32::from(to.get().to_u16()), value)).collect())
}

/// The ligature `t` has for `first` with just the glyphs `rest` after it.
fn ligature(t: &LigatureSubstFormat1<'_>, first: GlyphId16, rest: &[u32], reads: &mut usize) -> Option<(Vec<u32>, u16)> {
    let index = t.coverage().ok()?.get(first)?;
    let set = t.ligature_sets().get(usize::from(index)).ok()?;
    let mut rules = set.ligatures().iter().take(*reads).inspect(|_| *reads -= 1).flatten();
    let rule = rules.find(|l| l.component_glyph_ids().iter().map(|g| u32::from(g.get().to_u16())).eq(rest.iter().copied()))?;
    Some((vec![u32::from(rule.ligature_glyph().to_u16())], 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FontDb;
    use crate::test_fonts::{SOURCE_SANS, Substitution, with_features};

    /// The names of the glyphs the features of `family` put in place of those of `text`, each with
    /// its features.
    fn given(db: &FontDb, family: &str, text: &str) -> HashSet<(String, String)> {
        let face = db.face(family, "Regular").expect("the face");
        let glyphs: Vec<u32> = text.chars().map(|c| face.glyph_for(c)).collect();
        let named = |g: FeatureGlyph| {
            let on: Vec<String> = g.features.iter().map(|(tag, value)| format!("{}={value}", String::from_utf8_lossy(tag))).collect();
            (face.glyph_name(g.gid).expect("a glyph name"), on.join(" "))
        };
        let found = face.feature_glyphs(&glyphs);
        assert!(!found.cut_short, "{family}, {text:?}");
        found.glyphs.into_iter().map(named).collect()
    }

    fn pairs(listed: &[(&str, &str)]) -> HashSet<(String, String)> {
        listed.iter().map(|(glyph, features)| (glyph.to_string(), features.to_string())).collect()
    }

    /// Each feature gives its own glyph for a figure, and two that are on together give the glyph the
    /// second has for that of the first. A fraction's denominator takes the place of the numerator that
    /// `frac` gives, by a lookup that only a contextual rule of `frac` calls.
    #[test]
    fn a_figure_has_a_glyph_of_each_feature() {
        let one = given(&FontDb::with_font_dirs(vec![]), "Source Sans 3", "1");
        let wanted = pairs(&[
            ("one.t", "onum=1"),
            ("one.p", "pnum=1"),
            ("one.o", "onum=1 pnum=1"),
            ("one.n", "frac=1"),
            ("one.d", "frac=1"),
            ("one.d", "dnom=1"),
            ("one.u", "sups=1"),
            ("one.s", "smcp=1"),
            ("one.c", "aalt=1"),
            ("one.s", "aalt=4"),
        ]);
        let missing: Vec<_> = wanted.difference(&one).collect();
        assert!(missing.is_empty(), "missing {missing:?} in {one:?}");
        let own = one.iter().filter(|(glyph, _)| glyph == "one").count();
        assert_eq!(own, 0, "the figure's own glyph is not listed: {one:?}");
        let joined = one.iter().filter(|(_, features)| features.contains("aalt") && features.contains(' ')).count();
        assert_eq!(joined, 0, "`aalt` joins no other feature: {one:?}");
    }

    /// Glyphs in a row have the ligature that joins all of them, and a glyph has the alternates that
    /// only a contextual rule's lookup gives, each with its value. What the features on by default give
    /// (`liga`, `calt`) comes with no feature, and another feature can take it in turn.
    #[test]
    fn ligatures_and_alternates_in_context_are_listed() {
        use crate::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(substitutions_in_text_font().expect("the test font builds")), 1);
        let listed = |text: &str| given(&db, SUBSTITUTIONS_IN_TEXT_FAMILY, text);
        assert_eq!(listed("fi"), pairs(&[("W", "dlig=1")]));
        assert_eq!(listed("cb"), pairs(&[("V", "")]), "`liga` joins these");
        assert_eq!(listed("q\u{301}"), pairs(&[("Q", ""), ("Y", "cv01=1")]), "`cv01` takes what `liga` gives");
        assert_eq!(listed("fib"), pairs(&[]), "the ligature joins two of the three");
        let a = [("C", ""), ("D", "ss03=2"), ("E", "ss03=3"), ("D", "ss05=1"), ("E", "ss05=2"), ("D", "ss05=3"), ("F", "ss05=4")];
        assert_eq!(listed("a"), pairs(&a));
        assert_eq!(listed(""), pairs(&[]));
    }

    /// A feature can replace the components of a ligature, including with numbered alternates.
    #[test]
    fn ligatures_of_substituted_components_are_listed() {
        use crate::test_fonts::{TYPED_LIGATURES_FAMILY, typed_ligatures_font};
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(typed_ligatures_font(TYPED_LIGATURES_FAMILY).expect("the test font builds")), 1);
        assert_eq!(given(&db, TYPED_LIGATURES_FAMILY, "bb"), pairs(&[("C", "dlig=1 smcp=1")]));
        assert_eq!(given(&db, TYPED_LIGATURES_FAMILY, "gg"), pairs(&[("three", "dlig=1 sups=2")]));
    }

    /// What features `features` over `lookups` put in place of an `a`, as glyph ids, and whether the search for it
    /// was cut short, with the lookups that it looked in.
    fn searched(features: &[(&[u8; 4], &[u16])], lookups: &[Substitution<'_>]) -> (HashSet<u32>, bool, Vec<FeatureLookup>) {
        const FAMILY: &str = "Lookup Limittest Sans";
        let names = (FAMILY, "Regular", "Version 1.000", "LookupLimittestSans-Regular");
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(with_features(SOURCE_SANS, names, features, lookups).expect("the test font builds")), 1);
        let face = db.face(FAMILY, "Regular").expect("the face");
        let found = face.feature_glyphs(&[face.glyph_for('a')]);
        let roots = face.gsub_index().feature_lookups.get().expect("the lookups are read");
        (found.glyphs.into_iter().map(|g| g.gid).collect(), found.cut_short, roots.lookups.clone())
    }

    /// The id that `b`'s glyph has in the fonts of [`searched`].
    fn b() -> u32 {
        FontDb::with_font_dirs(vec![]).face("Source Sans 3", "Regular").expect("a bundled face").glyph_for('b')
    }

    /// Glyphs are looked for in the lookups that replace some. A contextual rule only adds the ones it calls.
    #[test]
    fn a_contextual_lookup_is_not_looked_in() {
        let lookups = [Substitution::After('x', "a", 1), Substitution::Single(&[('a', 'b')]), Substitution::Ligature("ab", 'K')];
        let (glyphs, cut_short, looked_in) = searched(&[(b"dlig", &[2]), (b"ss01", &[0])], &lookups);
        assert_eq!((glyphs, cut_short), (HashSet::from([b()]), false));
        let wanted = [FeatureLookup { index: 2, tag: Some(*b"dlig"), joins: true }, FeatureLookup { index: 1, tag: Some(*b"ss01"), joins: false }];
        assert_eq!(looked_in, wanted);
    }

    /// A ligature is made of several glyphs. Of those, another feature than the one that gave them replaces none.
    #[test]
    fn a_lookup_applies_to_the_rows_that_it_can_change() {
        let (ss01, ss02) = (*b"ss01", *b"ss02");
        let lookup = |joins| FeatureLookup { index: 0, tag: Some(ss01), joins };
        for (row, on, joined, replaced) in [
            ([1].as_slice(), [].as_slice(), false, true),
            (&[1], &[(ss02, 1)], false, true),
            (&[1, 2], &[], true, true),
            (&[1, 2], &[(ss01, 1)], true, true),
            (&[1, 2], &[(ss02, 1)], true, false),
        ] {
            assert_eq!([true, false].map(|joins| lookup(joins).applies(row, on)), [joined, replaced], "{row:?} with {on:?}");
        }
    }

    /// Contextual rules are followed four calls deep. The search is cut short when a fifth call is of a lookup that
    /// it has not come to in another way.
    #[test]
    fn a_search_says_that_it_left_out_deeper_calls() {
        let replaces = Substitution::Single(&[('a', 'b')]);
        // The lookup that each contextual lookup calls, and those the feature names.
        for (calls, named, found, cut_short) in [
            ([1, 2, 3, 4].as_slice(), [0].as_slice(), true, false),
            (&[1, 2, 3, 4, 5], &[0], false, true),
            (&[1, 2, 3, 4, 5], &[0, 5], true, false),
            (&[1, 2, 3, 4, 99], &[0], false, false),
        ] {
            let lookups: Vec<_> = calls.iter().map(|&called| Substitution::After('x', "a", called)).chain([replaces]).collect();
            let (glyphs, short, _) = searched(&[(b"ss01", named)], &lookups);
            let wanted: HashSet<u32> = found.then(b).into_iter().collect();
            assert_eq!((glyphs, short), (wanted, cut_short), "calls of {calls:?}, {named:?} in the feature");
        }
    }

    /// The search is cut short when a lookup has more subtables than are read, one that replaces glyphs and one that
    /// calls another lookup alike.
    #[test]
    fn a_search_says_that_it_left_out_subtables() {
        let (replaces, calls) = (Substitution::Single(&[('a', 'b')]), Substitution::After('x', "a", 1));
        for (copies, cut_short) in [(MAX_SUBTABLES, false), (MAX_SUBTABLES + 1, true)] {
            for lookups in [vec![Substitution::Copies(copies, &replaces)], vec![Substitution::Copies(copies, &calls), replaces]] {
                let (glyphs, short, _) = searched(&[(b"ss01", &[0])], &lookups);
                assert_eq!((glyphs, short), (HashSet::from([b()]), cut_short), "{lookups:?}");
            }
        }
    }

    /// Two features are on together at most, each at one value, and none with `aalt`.
    #[test]
    fn features_follow_one_another_while_they_can_be_on_together() {
        let (salt, onum, pnum) = (*b"salt", *b"onum", *b"pnum");
        let alternate = [(salt, 2)];
        assert!(follows(&alternate, Some(salt)) && follows(&alternate, Some(onum)) && follows(&alternate, None));
        assert!(!follows(&alternate, Some(*b"aalt")) && !follows(&[(*b"aalt", 1)], Some(*b"aalt")));
        assert!(!follows(&[(onum, 1), (salt, 2)], Some(pnum)) && follows(&[(onum, 1), (salt, 2)], Some(onum)));
        assert_eq!(with_feature(&alternate, Some(onum), 1), Some(vec![(onum, 1), (salt, 2)]));
        assert_eq!([1, 2, 3].map(|value| with_feature(&alternate, Some(salt), value)), [Some(vec![(salt, 2)]), Some(vec![(salt, 2)]), None]);
        assert_eq!([with_feature(&[(salt, 1)], Some(salt), 3), with_feature(&alternate, None, 3)], [Some(vec![(salt, 3)]), Some(vec![(salt, 2)])]);
    }
}
