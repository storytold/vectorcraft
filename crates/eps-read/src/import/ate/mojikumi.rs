//! Reads `.mjk` files: Mojikumi sets in the dictionary text that `.ai` text documents also use
//! ([`super::read`]), with names for keys. After the name [`FILE_KEY`] a dictionary holds the class
//! sets, which give ranges of characters a class number, and the table sets, whose tables give pairs
//! of classes a minimum, a desired and a maximum space in ems with a priority.

use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_doc::text::KINSOKU_SETS_MAX;
use vectorcraft_doc::{Mojikumi, MojikumiClass, MojikumiSet, MojikumiSpacing};

use super::{Val, read};

/// The largest `.mjk` file read or written, in bytes.
pub const MAX_FILE_BYTES: usize = 4 << 20;
/// The name an `.mjk` file starts with.
pub const FILE_KEY: &str = "MojiKumiFileV1";
/// The keys of the class sets and of the table sets.
pub const CLASS_SETS: &str = "MojiKumiCodeToClassSet";
pub const TABLE_SETS: &str = "MojiKumiTableSet";
/// The class of a line's edge: its end as the second of a pair, its start as the first.
pub const LINE_EDGE: u8 = 17;
/// The class of a paragraph's start, the first of a pair.
pub const PARAGRAPH_START: u8 = 18;
/// The last class of characters.
pub const LAST_CHARACTERS: u8 = 16;
/// The priority, in VectorCraft's order, of a pair that a file adjusts after priorities 1 to 9: the
/// file leaves its priority out.
pub const LAST_PRIORITY: u8 = 10;

/// The kinds of Japanese text, in whose pairs a file lets a justified line put up to an em
/// ([`spreads`]).
const JAPANESE: [MojikumiClass; 3] = [MojikumiClass::Hiragana, MojikumiClass::Katakana, MojikumiClass::Ideographic];

/// Each class of characters with a character that tells which class of a file it is.
const SAMPLES: [(MojikumiClass, char); 11] = [
    (MojikumiClass::OpeningBracket, '「'),
    (MojikumiClass::ClosingBracket, '」'),
    (MojikumiClass::FullStop, '。'),
    (MojikumiClass::Comma, '、'),
    (MojikumiClass::MiddleDot, '・'),
    (MojikumiClass::Hiragana, 'あ'),
    (MojikumiClass::Katakana, 'ア'),
    (MojikumiClass::Ideographic, '一'),
    (MojikumiClass::WesternLetter, 'A'),
    (MojikumiClass::WesternDigit, '0'),
    (MojikumiClass::WordSpace, '\u{3000}'),
];

/// A character of each kind that a rule of a set does not reach, so its spacing is the one of the set's base: ！ and ？,
/// dashes and leaders, signs before and after a number, and full-width digits.
const SYMBOLS: [char; 4] = ['？', '…', '￥', '％'];
const FULL_WIDTH_DIGIT: char = '０';

/// The small kana, which have the class of the other kana of their script in a set.
const SMALL_HIRAGANA: &str = "ぁぃぅぇぉっゃゅょゎゕゖ";
const SMALL_KATAKANA: &str = "ァィゥェォッャュョヮヵヶ";

/// The presets a set can be based on, in tie-breaking order.
const BASES: [Mojikumi; 9] = [
    Mojikumi::YakumonoHankaku,
    Mojikumi::None,
    Mojikumi::LineEndHalf,
    Mojikumi::GyomatsuYakumonoHankaku,
    Mojikumi::GyomatsuYakumonoZenkaku,
    Mojikumi::YakumonoZenkaku,
    Mojikumi::GyomatsuYakumonoZenkakuOrHankaku,
    Mojikumi::TsumeGumi,
    Mojikumi::BetaGumi,
];

const DAMAGED: &str = "the .mjk file is damaged";

/// The Mojikumi sets of an `.mjk` file, in its order and with its names, and what was left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MojikumiFile {
    pub sets: Vec<MojikumiSet>,
    pub warnings: Vec<String>,
}

/// The space and the priority of a pair, as the file gives them: thousandths of an em, and 0 for the
/// pairs adjusted last.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Gap {
    space: [u16; 3],
    priority: u8,
    /// Whether each side of the pair can be adjusted, with priorities of their own.
    split: bool,
}

/// The class numbers of a class set.
struct Codes {
    /// The number of each class of characters.
    kinds: Vec<(MojikumiClass, u8)>,
    /// Each number of small hiragana that is not the one of other hiragana, with that one.
    small_hiragana: Vec<(u8, u8)>,
    /// Each number of small katakana that is not the one of other katakana, with that one.
    small_katakana: Vec<(u8, u8)>,
    /// The numbers of [`SYMBOLS`] and [`FULL_WIDTH_DIGIT`] that no class has, and whether each is the digit's.
    symbols: Vec<(u8, bool)>,
    /// The same for the ones that share their number with a class. A rule of the class does not reach them.
    shared_symbols: Vec<(u8, bool)>,
}

/// How a preset spaces symbols and full-width digits next to how a file does, from the best.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Fit {
    /// With the same ranges and the same priorities of adjustable gaps.
    Exact,
    /// With the same ranges.
    Ranges,
    /// With other ranges.
    Neither,
}

impl Gap {
    /// The gap between two Japanese characters that only a justified line opens, after every other.
    const SPREAD: Self = Self { space: [0, 0, 1000], priority: 0, split: false };

    fn adjustable(self) -> bool {
        self.space[0] < self.space[2]
    }

    /// Whether the two space a pair differently. The priority of a space that can't be adjusted has no use.
    fn differs(self, other: Self) -> bool {
        self.space != other.space || (self.adjustable() && self.priority != other.priority)
    }

    /// Whether this is a gap of Japanese text without a rule: none, or [`Self::SPREAD`], with its priority if
    /// `compare_priorities`.
    fn loose(self, compare_priorities: bool) -> bool {
        self.space == [0; 3] || (self.space == Self::SPREAD.space && (!compare_priorities || self.priority == Self::SPREAD.priority))
    }
}

type Table = BTreeMap<(u8, u8), Gap>;

/// Whether `before` and `after` are both Japanese text. Such a pair without a rule opens on a
/// justified line as [`Gap::SPREAD`] says.
pub fn spreads(before: MojikumiClass, after: MojikumiClass) -> bool {
    JAPANESE.contains(&before) && JAPANESE.contains(&after)
}

/// Reads the bytes of an `.mjk` file.
pub fn read_file(bytes: &[u8]) -> Result<MojikumiFile, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("the file is larger than 4 MB".into());
    }
    let start = bytes.trim_ascii_start().strip_prefix(b"/").and_then(|name| name.strip_prefix(FILE_KEY.as_bytes()));
    if start.is_none() {
        return Err("not an .mjk file".into());
    }
    let file = read(bytes).ok_or(DAMAGED)?;
    let root = file.get(FILE_KEY).ok_or(DAMAGED)?;
    let classes: Vec<Codes> = resources(root, CLASS_SETS)?.iter().map(class_codes).collect::<Option<_>>().ok_or(DAMAGED)?;
    let tables = resources(root, TABLE_SETS)?;
    if tables.is_empty() {
        return Err("the file holds no Mojikumi sets".into());
    }
    if tables.len() > KINSOKU_SETS_MAX {
        return Err(format!("the file holds more than {KINSOKU_SETS_MAX} Mojikumi sets"));
    }
    let mut out = MojikumiFile::default();
    for resource in tables {
        let resource = resource.get("Resource").ok_or(DAMAGED)?;
        let name = resource.get("Name").and_then(Val::str).unwrap_or_default();
        let members = resource.get("Members").ok_or(DAMAGED)?;
        let codes = members.get("CodeToClass").and_then(|at| whole(at, 0, u16::MAX)).and_then(|at| classes.get(usize::from(at))).ok_or(DAMAGED)?;
        let gaps = members.get("Table").and_then(|table| table.get("DataArray")).and_then(|array| array.get("SparseArray")).ok_or(DAMAGED)?;
        let table = read_table(gaps)?;
        let (set, exact) = closest_set(name, codes, &table)?;
        let small_katakana_differ = small_kana_differ(codes, &table, &codes.small_katakana, &codes.small_hiragana);
        let left_out = [
            (paragraph_start_differs(&table), "the space at the start of a paragraph's first line was left out"),
            (small_kana_differ(codes, &table, &codes.small_hiragana, &[]), "small kana take the spacing of hiragana"),
            (small_katakana_differ, "small katakana take the spacing of katakana"),
            (!exact, "symbols and full-width digits take the spacing of the set's base"),
            (table.values().any(|gap| gap.split), "the space of a pair whose two sides have different priorities takes the first one"),
        ];
        out.warnings.extend(left_out.into_iter().filter(|(found, _)| *found).map(|(_, what)| format!("{name}: {what}")));
        out.sets.push(set);
    }
    Ok(out)
}

/// The set of `table` on the preset that spaces symbols and full-width digits most like it and then needs the fewest
/// rules, and whether the preset spaces all of them as the table does. The ones that share a number with a class only
/// decide between presets that fit the others equally well.
fn closest_set(name: &str, codes: &Codes, table: &Table) -> Result<(MojikumiSet, bool), String> {
    let mut best = None;
    for base in BASES {
        let own = symbol_fit(base, codes, table, &codes.symbols);
        if own == Fit::Neither {
            continue;
        }
        let set = made_set(name, base, &codes.kinds, table)?;
        let rank = (own, symbol_fit(base, codes, table, &codes.shared_symbols), set.pairs().count());
        if best.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
            best = Some((rank, set));
        }
        if rank == (Fit::Exact, Fit::Exact, 0) {
            break;
        }
    }
    Ok(match best {
        Some(((own, shared, _), set)) => (set, own == Fit::Exact && shared == Fit::Exact),
        None => (made_set(name, Mojikumi::YakumonoHankaku, &codes.kinds, table)?, false),
    })
}

/// The list of resources that the entry `key` of the file holds.
fn resources<'a>(root: &'a Val, key: &str) -> Result<&'a [Val], String> {
    match root.get(key).and_then(|set| set.get("Resources")) {
        Some(Val::List(list)) => Ok(list),
        _ => Err(DAMAGED.into()),
    }
}

/// `value` as a whole number from `least` to `most`.
fn whole(value: &Val, least: u16, most: u16) -> Option<u16> {
    value.num().filter(|n| n.fract() == 0.0 && (f64::from(least)..=f64::from(most)).contains(n)).map(|n| n as u16)
}

/// The classes of a class set. Of the ranges that hold a character the narrowest counts. A kind whose
/// sample is in no range is left out.
fn class_codes(resource: &Val) -> Option<Codes> {
    let Some(Val::List(mappings)) = resource.get("Resource")?.get("Members")?.get("ClassMappings") else { return None };
    let mut ranges = Vec::with_capacity(mappings.len());
    for mapping in mappings {
        let mut ends = mapping.get("R")?.str()?.chars();
        let (first, last) = (ends.next()?, ends.next()?);
        let code = whole(mapping.get("C")?, 1, u16::from(LAST_CHARACTERS))? as u8;
        ranges.push((first, last, code));
    }
    let code = |sample: char| {
        let holding = ranges.iter().filter(|(first, last, _)| (*first..=*last).contains(&sample));
        holding.min_by_key(|(first, last, _)| u32::from(*last) - u32::from(*first)).map(|range| range.2)
    };
    let kinds: Vec<(MojikumiClass, u8)> = SAMPLES.iter().filter_map(|(class, sample)| Some((*class, code(*sample)?))).collect();
    let small_kana = |small: &str, large: char| -> Vec<(u8, u8)> {
        let Some(large) = code(large) else { return Vec::new() };
        let numbers: BTreeSet<u8> = small.chars().filter_map(code).filter(|small| *small != large).collect();
        numbers.into_iter().map(|small| (small, large)).collect()
    };
    let (small_hiragana, small_katakana) = (small_kana(SMALL_HIRAGANA, 'あ'), small_kana(SMALL_KATAKANA, 'ア'));
    let samples = SYMBOLS.into_iter().map(|symbol| (symbol, false)).chain([(FULL_WIDTH_DIGIT, true)]);
    let (shared_symbols, symbols) =
        samples.filter_map(|(symbol, digit)| Some((code(symbol)?, digit))).partition(|(symbol, _)| kinds.iter().any(|(_, kind)| kind == symbol));
    Some(Codes { kinds, small_hiragana, small_katakana, symbols, shared_symbols })
}

/// The gaps of a table by their pairs of class numbers.
fn read_table(rows: &Val) -> Result<Table, String> {
    let Val::List(rows) = rows else { return Err(DAMAGED.into()) };
    let mut table = Table::new();
    for row in rows {
        let Some(Val::List(elements)) = row.get("Elements") else { return Err(DAMAGED.into()) };
        for element in elements {
            let pair = element.get("P").map(Val::list).unwrap_or_default();
            let class = |value: &Val| whole(value, 1, u16::from(PARAGRAPH_START)).map(|class| class as u8);
            let [before, after] = pair else { return Err(DAMAGED.into()) };
            let (before, after) = class(before).zip(class(after)).ok_or(DAMAGED)?;
            table.insert((before, after), read_gap(element.get("Data").ok_or(DAMAGED)?)?);
        }
    }
    Ok(table)
}

/// The gap of a pair. Its space can be on the side of either character, or of both.
fn read_gap(data: &Val) -> Result<Gap, String> {
    let sides: Vec<&Val> = ["A", "B"].into_iter().filter_map(|side| data.get(side)).collect();
    let mut total = [0.0; 3];
    let mut priorities = Vec::with_capacity(2);
    for side in &sides {
        let range = side.get("R").and_then(Val::nums_exact::<3>).ok_or(DAMAGED)?;
        for (sum, value) in total.iter_mut().zip(range) {
            *sum += value * 1000.0;
        }
        let priority = side.get("P").map_or(Some(0), |value| whole(value, 0, u16::from(u8::MAX))).ok_or(DAMAGED)? as u8;
        // A space that can't be adjusted has no use for its priority.
        if range[0] < range[2] || sides.len() == 1 {
            priorities.push(priority);
        }
    }
    if sides.is_empty() {
        return Err(DAMAGED.into());
    }
    let space = total.map(f64::round);
    if space.iter().any(|value| !(0.0..=f64::from(u16::MAX)).contains(value)) {
        return Err("the file has a space below 0 or above 65.535 em, which a Mojikumi set can't have".into());
    }
    if !space.is_sorted() {
        return Err("the file has a desired space outside its minimum and maximum".into());
    }
    let priority = priorities.first().copied().unwrap_or_default();
    Ok(Gap { space: space.map(|value| value as u16), priority, split: priorities.iter().any(|other| *other != priority) })
}

/// The gap of a pair, none where the table leaves the pair out.
fn gap(table: &Table, before: u8, after: u8) -> Gap {
    table.get(&(before, after)).copied().unwrap_or_default()
}

/// Whether the table spaces small kana differently from the other kana, whose class they have in a set. `kana` holds
/// the numbers of both, and `beside` those of the other script's, to compare pairs of small kana of the two scripts.
/// Next to a symbol, kana in a set have the gap of Japanese text without a rule.
fn small_kana_differ(codes: &Codes, table: &Table, kana: &[(u8, u8)], beside: &[(u8, u8)]) -> bool {
    kana.iter().any(|&(small, large)| {
        let kinds = codes.kinds.iter().map(|(_, code)| (*code, *code));
        // Each neighbor's number in the file, and the number whose spacing it has in the set.
        let mut others = kinds.chain([(LINE_EDGE, LINE_EDGE)]).chain(kana.iter().chain(beside).copied());
        others.any(|(other, kept)| {
            gap(table, small, other).differs(gap(table, large, kept)) || gap(table, other, small).differs(gap(table, kept, large))
        }) || codes.symbols.iter().any(|(symbol, _)| !gap(table, small, *symbol).loose(true) || !gap(table, *symbol, small).loose(true))
    })
}

/// How `base` spaces `symbols` next to how the table does.
fn symbol_fit(base: Mojikumi, codes: &Codes, table: &Table, symbols: &[(u8, bool)]) -> Fit {
    if spaces_symbols(base, codes, table, symbols, true) {
        Fit::Exact
    } else if spaces_symbols(base, codes, table, symbols, false) {
        Fit::Ranges
    } else {
        Fit::Neither
    }
}

/// Whether `base` matches the ranges and, when requested, the adjustable priorities for `symbols`, which are symbols
/// and full-width digits of the file.
fn spaces_symbols(base: Mojikumi, codes: &Codes, table: &Table, symbols: &[(u8, bool)], compare_priorities: bool) -> bool {
    use MojikumiClass::{Ideographic, LineEnd, LineStart, WesternDigit, WesternLetter};
    let at = |before, after| gap(table, before, after);
    let loose = |gap: Gap| gap.loose(compare_priorities);
    symbols.iter().all(|(symbol, digit)| {
        let fits = |before, after, gap: Gap| {
            let latin = |class| matches!(class, WesternLetter | WesternDigit);
            if spreads(before, after) {
                loose(gap)
            } else if !digit && (latin(before) || latin(after)) {
                gap.space == [0; 3]
            } else {
                let spacing = base.full_spacing(before, after);
                thousandths(spacing) == gap.space
                    && (!compare_priorities || !gap.adjustable() || (gap.priority != 0 && gap.priority == spacing.priority()))
            }
        };
        // Symbols with the number of a class are among `kinds`. No preset spaces small kana apart from other kana, so
        // they don't decide here: [`small_kana_differ`] reports them.
        let mut text = codes.symbols.iter().map(|(other, _)| *other);
        fits(LineStart, Ideographic, at(LINE_EDGE, *symbol))
            && fits(Ideographic, LineEnd, at(*symbol, LINE_EDGE))
            && codes.kinds.iter().all(|(class, code)| fits(*class, Ideographic, at(*code, *symbol)) && fits(Ideographic, *class, at(*symbol, *code)))
            && text.all(|other| loose(at(*symbol, other)) && loose(at(other, *symbol)))
    })
}

/// The minimum, the desired and the maximum of `spacing` in thousandths of an em.
pub fn thousandths(spacing: MojikumiSpacing) -> [u16; 3] {
    spacing.ems().map(|ems| (ems * 1000.0).round() as u16)
}

/// Whether the table spaces the start of a paragraph differently from the start of its other lines.
fn paragraph_start_differs(table: &Table) -> bool {
    (1..=LAST_CHARACTERS).any(|after| gap(table, PARAGRAPH_START, after).differs(gap(table, LINE_EDGE, after)))
}

/// Builds a set from `table`. A pair takes its base spacing if the range matches and the gap is fixed or the
/// priority also matches. A pair of Japanese characters takes its default spacing if the gap is `Gap::SPREAD`.
fn made_set(name: &str, base: Mojikumi, codes: &[(MojikumiClass, u8)], table: &Table) -> Result<MojikumiSet, String> {
    let mut set = MojikumiSet::new(name.to_owned(), base);
    let most = table.values().map(|gap| gap.priority).max().unwrap_or_default();
    let last = LAST_PRIORITY.max(most.saturating_add(1));
    let befores = [(MojikumiClass::LineStart, LINE_EDGE)].into_iter().chain(codes.iter().copied());
    for (before, before_code) in befores {
        for (after, after_code) in codes.iter().copied().chain([(MojikumiClass::LineEnd, LINE_EDGE)]) {
            let gap = gap(table, before_code, after_code);
            let usual = if spreads(before, after) {
                gap == Gap::SPREAD
            } else {
                let spacing = base.full_spacing(before, after);
                thousandths(spacing) == gap.space && (!gap.adjustable() || gap.priority == spacing.priority())
            };
            if usual || (before == MojikumiClass::LineStart && after == MojikumiClass::LineEnd) {
                continue;
            }
            let [minimum, desired, maximum] = gap.space;
            let priority = if gap.priority == 0 { last } else { gap.priority };
            set.set_spacing(before, after, MojikumiSpacing::new(minimum, desired, maximum, priority).ok_or(DAMAGED)?);
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use MojikumiClass::*;

    use super::*;

    /// A class set with one range for each sample and a wider Latin range around the digits.
    const CLASSES: &str = "<< /Resource << /UUID (c) /Name () /Members << /ClassMappings [ \
        << /R (!~) /C 16 >> << /R (09) /C 15 >> << /R (\u{fe}\u{ff}\u{30}\u{0c}\u{30}\u{0c}) /C 1 >> \
        << /R (\u{fe}\u{ff}\u{30}\u{0d}\u{30}\u{0d}) /C 2 >> << /R (\u{fe}\u{ff}\u{30}\u{01}\u{30}\u{01}) /C 7 >> \
        << /R (\u{fe}\u{ff}\u{30}\u{42}\u{30}\u{42}) /C 12 >> << /R (\u{fe}\u{ff}\u{4e}\u{00}\u{4e}\u{ff}) /C 14 >> ] >> >> >>";

    /// The bytes of a file with a table set for each of `tables`. Each character of the text is one byte.
    fn file(tables: &[&str]) -> Vec<u8> {
        let sets: String = tables
            .iter()
            .enumerate()
            .map(|(i, table)| {
                format!("<< /Resource << /Name (Set {i}) /Members << /CodeToClass 0 /Table << /DataArray << /SparseArray [ {table} ] >> >> >> >> >> ")
            })
            .collect();
        let text = format!("\n/MojiKumiFileV1\n<< /{CLASS_SETS} << /Resources [ {CLASSES} ] >> /{TABLE_SETS} << /Resources [ {sets} ] >> >>\n");
        text.chars().map(|c| u8::try_from(u32::from(c)).unwrap()).collect()
    }

    fn row(before: u8, after: u8, data: &str) -> String {
        format!("<< /Index {before} /Elements [ << /P [ {before} {after} ] /Data << {data} >> >> ] >> ")
    }

    fn one(table: &str) -> MojikumiSet {
        let read = read_file(&file(&[table])).unwrap();
        assert_eq!(read.sets.len(), 1);
        read.sets.into_iter().next().unwrap()
    }

    /// Spaces are read in ems, a pair without a priority is adjusted after the ones that have one, a
    /// digit is in the narrower of its two ranges, and a line's edge is class 17 on either side.
    #[test]
    fn an_mjk_table_gives_the_pairs_of_a_set_their_spacing() {
        let table = [
            row(7, 14, "/B << /R [ .125 .25 0.5 ] /P 2 >>"),
            row(2, 1, "/B << /R [ 0.0 0.1 0.5 ] >>"),
            row(14, 15, "/B << /R [ .2 .2 .2 ] /P 4 >>"),
            row(2, 17, "/B << /R [ 0 .3 .4 ] /P 1 >>"),
            row(17, 1, "/A << /R [ .05 .05 .05 ] /P 1 >>"),
            row(18, 1, "/A << /R [ .05 .05 .05 ] /P 1 >>"),
        ];
        let read = read_file(&file(&[&table.concat()])).unwrap();
        assert_eq!(read.warnings, [] as [&str; 0]);
        let set = &read.sets[0];
        assert_eq!((set.name.as_str(), set.base), ("Set 0", Mojikumi::YakumonoHankaku));
        assert_eq!(set.spacing(Comma, Ideographic), MojikumiSpacing::new(125, 250, 500, 2));
        assert_eq!(set.spacing(ClosingBracket, OpeningBracket), MojikumiSpacing::new(0, 100, 500, LAST_PRIORITY));
        assert_eq!(set.spacing(Ideographic, WesternDigit), MojikumiSpacing::new(200, 200, 200, 4));
        assert_eq!(set.spacing(ClosingBracket, LineEnd), MojikumiSpacing::new(0, 300, 400, 1));
        assert_eq!(set.spacing(LineStart, OpeningBracket).unwrap().ems(), [0.05; 3]);
        assert!(!set.has_misplaced_line_edge());
    }

    /// A pair the table leaves out has no space: the base already gives marks none, and a rule takes
    /// the base's quarter em next to Latin text away. A class the file has no character for gets no rule.
    #[test]
    fn a_pair_an_mjk_table_leaves_out_has_no_space() {
        let set = one("");
        assert_eq!(set.spacing(Comma, OpeningBracket), None);
        assert_eq!(set.full_spacing(Comma, OpeningBracket).ems(), [0.0; 3]);
        assert_eq!(set.spacing(Ideographic, WesternLetter).unwrap().ems(), [0.0; 3]);
        assert_eq!(set.spacing(MiddleDot, Ideographic), None, "no range holds a middle dot");
    }

    /// Japanese text that a justified line opens by up to an em last is what a set without a rule does.
    #[test]
    fn mjk_spreading_of_japanese_text_needs_no_rule() {
        assert_eq!(one(&row(14, 14, "/A << /R [ 0 0 1 ] >>")).spacing(Ideographic, Ideographic), None);
        assert!(one(&row(14, 14, "/A << /R [ 0 0 1 ] /P 1 >>")).spacing(Ideographic, Ideographic).is_some());
        assert_eq!(one("").spacing(Ideographic, Ideographic).unwrap().ems(), [0.0; 3]);
    }

    /// The space of both sides counts, and a paragraph's start with a space of its own is reported.
    #[test]
    fn mjk_sides_add_up_and_a_paragraph_start_of_its_own_is_reported() {
        let both = row(7, 1, "/A << /R [ .1 .2 .3 ] /P 3 >> /B << /R [ .1 .1 .1 ] /P 3 >>");
        assert_eq!(one(&both).spacing(Comma, OpeningBracket), MojikumiSpacing::new(200, 300, 400, 3));
        let read = read_file(&file(&[&row(18, 14, "/A << /R [ 1 1 1 ] >>"), ""])).unwrap();
        assert_eq!(read.sets.len(), 2);
        assert_eq!(read.warnings, ["Set 0: the space at the start of a paragraph's first line was left out"]);
        assert_eq!(read.sets[0].spacing(LineStart, Ideographic), None);
    }

    #[test]
    fn a_paragraph_start_with_its_own_adjustable_priority_is_reported() {
        let starts = |range: &str, first_priority: u8| {
            [
                row(LINE_EDGE, 1, &format!("/A << /R [ {range} ] /P 2 >>")),
                row(PARAGRAPH_START, 1, &format!("/A << /R [ {range} ] /P {first_priority} >>")),
            ]
            .concat()
        };
        let read = read_file(&file(&[&starts("0 .3 .4", 1), &starts("0 .3 .4", 2), &starts(".3 .3 .3", 1)])).unwrap();
        assert_eq!(read.warnings, ["Set 0: the space at the start of a paragraph's first line was left out"]);
        assert_eq!(read.sets[0].spacing(LineStart, OpeningBracket), MojikumiSpacing::new(0, 300, 400, 2));
    }

    /// `file(tables)` with one more range of characters in its class set.
    fn file_with(range: &str, tables: &[&str]) -> Vec<u8> {
        let mut bytes = file(tables);
        let at = bytes.windows(10).position(|window| window == b"<< /R (09)").unwrap();
        bytes.splice(at..at, range.chars().map(|c| u8::try_from(u32::from(c)).unwrap()));
        bytes
    }

    /// Symbols have no class in a set, so the set gets the base that spaces them as the file does. A space that no
    /// preset gives them is reported.
    #[test]
    fn an_mjk_set_is_based_on_the_preset_that_spaces_its_symbols() {
        let leaders = "<< /R (\u{fe}\u{ff}\u{20}\u{26}\u{20}\u{26}) /C 8 >> ";
        let after_comma = |space: &str| row(7, 8, &format!("/B << /R [ {space} ] >>"));
        let half = [after_comma(".5 .5 .5"), row(2, 8, "/B << /R [ .5 .5 .5 ] >>"), row(8, 1, "/A << /R [ .5 .5 .5 ] >>")].concat();
        let read = read_file(&file_with(leaders, &["", &half, &after_comma(".3 .3 .3")])).unwrap();
        assert_eq!(read.warnings, ["Set 2: symbols and full-width digits take the spacing of the set's base"]);
        assert_eq!([0, 2].map(|at| read.sets[at].base), [Mojikumi::YakumonoHankaku; 2]);
        assert_eq!(read.sets[1].base.full_spacing(Comma, Ideographic).ems(), [0.5; 3], "the space of a leader after a comma");
        assert_eq!(read.sets[1].full_spacing(Comma, Ideographic).ems(), [0.0; 3], "the table leaves the pair out");
    }

    #[test]
    fn an_mjk_set_prefers_matching_symbol_priorities_over_a_range_only_match() {
        let leaders = "<< /R (\u{fe}\u{ff}\u{20}\u{26}\u{20}\u{26}) /C 8 >> ";
        let symbols = |comma_priority: &str| {
            [
                row(7, 8, &format!("/B << /R [ 0 .5 .5 ] {comma_priority} >>")),
                row(2, 8, "/B << /R [ 0 .5 .5 ] /P 2 >>"),
                row(8, 1, "/A << /R [ 0 .5 .5 ] /P 2 >>"),
            ]
            .concat()
        };
        let read = read_file(&file_with(leaders, &[&symbols("/P 3"), &symbols("/P 9"), &symbols("")])).unwrap();
        assert_eq!(
            read.warnings,
            [
                "Set 1: symbols and full-width digits take the spacing of the set's base",
                "Set 2: symbols and full-width digits take the spacing of the set's base",
            ]
        );
        let range_match = Mojikumi::GyomatsuYakumonoZenkakuOrHankaku;
        assert_eq!([0, 1, 2].map(|at| read.sets[at].base), [Mojikumi::BetaGumi, range_match, range_match]);
    }

    /// Small kana with a space of their own, or without the one of hiragana, take the one of hiragana, and a pair whose
    /// sides are adjusted at different times takes the first priority. Both are reported.
    #[test]
    fn mjk_spacing_a_set_cannot_hold_is_reported() {
        let small = "<< /R (\u{fe}\u{ff}\u{30}\u{41}\u{30}\u{41}) /C 3 >> ";
        let (large_row, small_row) = (row(12, 1, "/A << /R [ .5 .5 .5 ] >>"), row(3, 1, "/A << /R [ .5 .5 .5 ] >>"));
        let read = read_file(&file_with(small, &["", &[&*large_row, &small_row].concat(), &small_row, &large_row])).unwrap();
        assert_eq!(read.warnings, ["Set 2: small kana take the spacing of hiragana", "Set 3: small kana take the spacing of hiragana"]);
        assert_eq!(read.sets[2].spacing(Hiragana, OpeningBracket), None);

        let split = row(7, 1, "/A << /R [ .1 .2 .3 ] /P 3 >> /B << /R [ 0 .1 .1 ] /P 4 >>");
        let fixed = row(7, 1, "/A << /R [ .2 .2 .2 ] /P 3 >> /B << /R [ 0 .1 .1 ] /P 4 >>");
        let read = read_file(&file(&[&split, &fixed])).unwrap();
        assert_eq!(read.warnings, ["Set 0: the space of a pair whose two sides have different priorities takes the first one"]);
        assert_eq!(read.sets[0].spacing(Comma, OpeningBracket), MojikumiSpacing::new(100, 300, 400, 3));
        assert_eq!(read.sets[1].spacing(Comma, OpeningBracket), MojikumiSpacing::new(200, 300, 300, 4));
    }

    /// Small katakana take the spacing of the other katakana, not of hiragana, also next to small hiragana.
    #[test]
    fn mjk_spacing_of_small_katakana_is_reported() {
        let katakana = "<< /R (\u{fe}\u{ff}\u{30}\u{a2}\u{30}\u{a2}) /C 14 >> << /R (\u{fe}\u{ff}\u{30}\u{a1}\u{30}\u{a1}) /C 3 >> ";
        let before_comma = |code: u8| row(code, 7, "/A << /R [ .25 .25 .25 ] >>");
        let both = [before_comma(3), before_comma(14)].concat();
        let same_as_hiragana = "<< /R (\u{fe}\u{ff}\u{30}\u{41}\u{30}\u{41}) /C 12 >> ";
        let read = read_file(&file_with(&[katakana, same_as_hiragana].concat(), &[&before_comma(3), &both])).unwrap();
        assert_eq!(read.warnings, ["Set 0: small katakana take the spacing of katakana"]);
        assert_eq!(read.sets[0].spacing(Katakana, Comma), None);
        assert_eq!(read.sets[1].spacing(Katakana, Comma).unwrap().ems(), [0.25; 3]);

        let own_class = "<< /R (\u{fe}\u{ff}\u{30}\u{41}\u{30}\u{41}) /C 4 >> ";
        let beside = row(4, 3, "/A << /R [ .25 .25 .25 ] >>");
        let read = read_file(&file_with(&[katakana, own_class].concat(), &["", &beside])).unwrap();
        assert_eq!(read.warnings, ["Set 1: small katakana take the spacing of katakana"]);
    }

    /// Every small kana counts, not only the first ones, and the priority of a fixed gap does not.
    #[test]
    fn mjk_small_kana_are_compared_by_each_class_and_by_the_gaps_that_are_used() {
        let ranges = "<< /R (\u{fe}\u{ff}\u{30}\u{a1}\u{30}\u{a2}) /C 14 >> << /R (\u{fe}\u{ff}\u{30}\u{c3}\u{30}\u{c3}) /C 3 >> \
            << /R (\u{fe}\u{ff}\u{30}\u{41}\u{30}\u{41}) /C 12 >> << /R (\u{fe}\u{ff}\u{30}\u{63}\u{30}\u{63}) /C 4 >> ";
        let fixed = |code: u8, priority: u8| row(code, 7, &format!("/A << /R [ .25 .25 .25 ] /P {priority} >>"));
        let same = [fixed(3, 1), fixed(4, 2), fixed(12, 3), fixed(14, 4)].concat();
        let read = read_file(&file_with(ranges, &[&fixed(3, 1), &fixed(4, 1), &same])).unwrap();
        assert_eq!(read.warnings, ["Set 0: small katakana take the spacing of katakana", "Set 1: small kana take the spacing of hiragana"]);
    }

    /// A gap between small kana and a symbol is reported, and the preset that spaces the symbol as the file does stays.
    #[test]
    fn an_mjk_gap_between_small_kana_and_a_symbol_does_not_change_the_base() {
        let ranges = "<< /R (\u{fe}\u{ff}\u{20}\u{26}\u{20}\u{26}) /C 8 >> << /R (\u{fe}\u{ff}\u{30}\u{a2}\u{30}\u{a2}) /C 14 >> \
            << /R (\u{fe}\u{ff}\u{30}\u{a1}\u{30}\u{a1}) /C 3 >> << /R (\u{fe}\u{ff}\u{30}\u{41}\u{30}\u{41}) /C 4 >> ";
        let half = [row(7, 8, "/B << /R [ .5 .5 .5 ] >>"), row(2, 8, "/B << /R [ .5 .5 .5 ] >>"), row(8, 1, "/A << /R [ .5 .5 .5 ] >>")].concat();
        let with = |before: u8, after: u8| [&*half, &row(before, after, "/A << /R [ .25 .25 .25 ] >>")].concat();
        let read = read_file(&file_with(ranges, &[&with(3, 8), &with(8, 4)])).unwrap();
        assert_eq!(read.warnings, ["Set 0: small katakana take the spacing of katakana", "Set 1: small kana take the spacing of hiragana"]);
        for at in [0, 1] {
            assert_eq!(read.sets[at].base.full_spacing(Comma, Ideographic).ems(), [0.5; 3], "set {at}: the space of a leader after a comma");
        }
    }

    /// A rule of Latin letters does not reach a symbol that a file gives their class. The set gets the base that spaces
    /// the symbol as the file does, and a space that no preset gives it is reported.
    #[test]
    fn a_symbol_with_the_class_of_letters_in_an_mjk_file_is_checked_too() {
        let question_mark = "<< /R (\u{fe}\u{ff}\u{ff}\u{1f}\u{ff}\u{1f}) /C 16 >> ";
        let before_comma = row(16, 7, "/A << /R [ .25 .25 .25 ] >>");
        let half = [row(7, 16, "/B << /R [ .5 .5 .5 ] >>"), row(2, 16, "/B << /R [ .5 .5 .5 ] >>"), row(16, 1, "/A << /R [ .5 .5 .5 ] >>")].concat();
        let read = read_file(&file_with(question_mark, &["", &before_comma, &half])).unwrap();
        assert_eq!(read.warnings, ["Set 1: symbols and full-width digits take the spacing of the set's base"]);
        assert_eq!(read.sets[1].spacing(WesternLetter, Comma).unwrap().ems(), [0.25; 3]);
        assert_eq!(read.sets[2].base.full_spacing(Comma, Ideographic).ems(), [0.5; 3], "the space of the mark after a comma");
    }

    /// A symbol with the class of letters does not take the preset that fits a symbol with a class of its own.
    #[test]
    fn mjk_symbols_with_a_class_of_their_own_pick_the_base_first() {
        let ranges = "<< /R (\u{fe}\u{ff}\u{20}\u{26}\u{20}\u{26}) /C 8 >> << /R (\u{fe}\u{ff}\u{ff}\u{1f}\u{ff}\u{1f}) /C 16 >> ";
        let half = [row(7, 8, "/B << /R [ .5 .5 .5 ] >>"), row(2, 8, "/B << /R [ .5 .5 .5 ] >>"), row(8, 1, "/A << /R [ .5 .5 .5 ] >>")].concat();
        let read = read_file(&file_with(ranges, &[&half])).unwrap();
        assert_eq!(read.warnings, ["Set 0: symbols and full-width digits take the spacing of the set's base"]);
        assert_eq!(read.sets[0].base.full_spacing(Comma, Ideographic).ems(), [0.5; 3], "the space of a leader after a comma");
    }

    /// Nothing is read of a file that is cut short, has a value a set can't hold, or is another file.
    #[test]
    fn a_malformed_mjk_file_is_refused() {
        let whole_file = file(&[&row(7, 1, "/A << /R [ .1 .2 .3 ] >>")]);
        assert!(read_file(&whole_file).is_ok());
        assert_eq!(read_file(&whole_file[..whole_file.len() - 20]), Err(DAMAGED.into()));
        for data in [
            "/A << /R [ .3 .2 .4 ] >>",
            "/A << /R [ -.1 0 0 ] >>",
            "/A << /R [ 0 0 66 ] >>",
            "/A << /R [ 0 0 ] >>",
            "/A << /R [ 0 0 0 ] /P -1 >>",
            "",
        ] {
            assert!(read_file(&file(&[&row(7, 1, data)])).is_err(), "{data}");
        }
        assert!(read_file(&file(&[&row(7, 19, "/A << /R [ 0 0 0 ] >>")])).is_err(), "no class 19");
        assert!(read_file(&file(&[])).is_err(), "no sets");
        assert!(read_file(&file(&[""; KINSOKU_SETS_MAX + 1])).is_err(), "too many sets");
        for other in [b"".as_slice(), b"{\"sets\": []}", b"/Other << >>", b"/MojiKumiFileV1", b"/MojiKumiFileV1 << >>"] {
            assert!(read_file(other).is_err(), "{}", String::from_utf8_lossy(other));
        }
        let mut large = whole_file;
        large.resize(MAX_FILE_BYTES + 1, b' ');
        assert_eq!(read_file(&large), Err("the file is larger than 4 MB".into()));
    }
}
