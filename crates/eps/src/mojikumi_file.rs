//! Writes `.mjk` files, which carry Mojikumi sets from one document to another. The reader is
//! [`read_file`].
//!
//! A file gives every pair of its 16 classes of characters the space the set does, also the space
//! that the set's base preset gives a pair without a rule. Its classes are not VectorCraft's: a few
//! rules can't be told apart in it, and [`write_file`] reports them.

use std::collections::BTreeSet;
use std::io::Write as _;

use vectorcraft_doc::text::KINSOKU_SETS_MAX;
use vectorcraft_doc::{MojikumiClass, MojikumiSet};
use vectorcraft_eps_read::import::mojikumi_file::{
    CLASS_SETS, FILE_KEY, LAST_CHARACTERS, LAST_PRIORITY, LINE_EDGE, PARAGRAPH_START, TABLE_SETS, spreads, thousandths,
};
pub use vectorcraft_eps_read::import::mojikumi_file::{MAX_FILE_BYTES, MojikumiFile, read_file};

use crate::ps::push_utf16_string;

/// The class whose spacing the characters of each class of a file take, from class 1: opening and
/// closing brackets, characters that may not start a line, ！ and ？, middle dots and colons, full
/// stops, commas, dashes and leaders, signs before and after a number, the ideographic space,
/// hiragana, full-width digits, katakana and ideographs, Latin digits and other Latin characters.
const CLASS_OF: [MojikumiClass; LAST_CHARACTERS as usize] = [
    MojikumiClass::OpeningBracket,
    MojikumiClass::ClosingBracket,
    MojikumiClass::Hiragana,
    MojikumiClass::Ideographic,
    MojikumiClass::MiddleDot,
    MojikumiClass::FullStop,
    MojikumiClass::Comma,
    MojikumiClass::Ideographic,
    MojikumiClass::Ideographic,
    MojikumiClass::Ideographic,
    MojikumiClass::WordSpace,
    MojikumiClass::Hiragana,
    MojikumiClass::Ideographic,
    MojikumiClass::Ideographic,
    MojikumiClass::WesternDigit,
    MojikumiClass::WesternLetter,
];

/// ！ and ？, which end a phrase: a justified line does not open the gaps next to them.
const PHRASE_END: u8 = 4;
/// The classes of symbols, which no set spaces from Latin text.
const SYMBOLS: [u8; 4] = [PHRASE_END, 8, 9, 10];
const FULL_WIDTH_DIGITS: u8 = 13;
/// The classes of marks with the space after them, and of Latin text.
const TRAILING: [u8; 4] = [2, 5, 6, 7];
const LATIN: [u8; 2] = [15, 16];

/// The class of each range of characters. No two ranges overlap.
const RANGES: &[(char, char, u8)] = &[
    ('\u{21}', '\u{2F}', 16),
    ('0', '9', 15),
    ('\u{3A}', '\u{7E}', 16),
    ('\u{A1}', '\u{A1}', 16),
    ('¢', '¢', 10),
    ('£', '£', 9),
    ('\u{A4}', '\u{AF}', 16),
    ('°', '°', 10),
    ('\u{B1}', '\u{FF}', 16),
    ('‐', '‐', 5),
    ('—', '―', 8),
    ('‘', '‘', 1),
    ('’', '’', 2),
    ('“', '“', 1),
    ('”', '”', 2),
    ('‥', '…', 8),
    ('‰', '‰', 10),
    ('′', '″', 10),
    ('\u{3000}', '\u{3000}', 11),
    ('、', '、', 7),
    ('。', '。', 6),
    ('々', '々', 3),
    ('〆', '〇', 14),
    ('〈', '〈', 1),
    ('〉', '〉', 2),
    ('《', '《', 1),
    ('》', '》', 2),
    ('「', '「', 1),
    ('」', '」', 2),
    ('『', '『', 1),
    ('』', '』', 2),
    ('【', '【', 1),
    ('】', '】', 2),
    ('〔', '〔', 1),
    ('〕', '〕', 2),
    ('〖', '〖', 1),
    ('〗', '〗', 2),
    ('〘', '〘', 1),
    ('〙', '〙', 2),
    ('〝', '〝', 1),
    ('〟', '〟', 2),
    ('ぁ', 'ぁ', 3),
    ('あ', 'あ', 12),
    ('ぃ', 'ぃ', 3),
    ('い', 'い', 12),
    ('ぅ', 'ぅ', 3),
    ('う', 'う', 12),
    ('ぇ', 'ぇ', 3),
    ('え', 'え', 12),
    ('ぉ', 'ぉ', 3),
    ('お', 'ぢ', 12),
    ('っ', 'っ', 3),
    ('つ', 'も', 12),
    ('ゃ', 'ゃ', 3),
    ('や', 'や', 12),
    ('ゅ', 'ゅ', 3),
    ('ゆ', 'ゆ', 12),
    ('ょ', 'ょ', 3),
    ('よ', 'ろ', 12),
    ('ゎ', 'ゎ', 3),
    ('わ', 'ゔ', 12),
    ('ゕ', 'ゖ', 3),
    ('ゝ', 'ゞ', 3),
    ('ァ', 'ァ', 3),
    ('ア', 'ア', 14),
    ('ィ', 'ィ', 3),
    ('イ', 'イ', 14),
    ('ゥ', 'ゥ', 3),
    ('ウ', 'ウ', 14),
    ('ェ', 'ェ', 3),
    ('エ', 'エ', 14),
    ('ォ', 'ォ', 3),
    ('オ', 'ヂ', 14),
    ('ッ', 'ッ', 3),
    ('ツ', 'モ', 14),
    ('ャ', 'ャ', 3),
    ('ヤ', 'ヤ', 14),
    ('ュ', 'ュ', 3),
    ('ユ', 'ユ', 14),
    ('ョ', 'ョ', 3),
    ('ヨ', 'ロ', 14),
    ('ヮ', 'ヮ', 3),
    ('ワ', 'ヴ', 14),
    ('ヵ', 'ヶ', 3),
    ('ヷ', 'ヺ', 14),
    ('・', '・', 5),
    ('ー', 'ヾ', 3),
    ('㈠', '㉃', 14),
    ('㊀', '㊰', 14),
    ('㋐', '㋾', 14),
    ('㌀', '㏿', 14),
    ('\u{3400}', '\u{4DBF}', 14),
    ('\u{4E00}', '\u{9FFF}', 14),
    ('\u{F900}', '\u{FAFF}', 14),
    ('！', '！', 4),
    ('＄', '＄', 9),
    ('％', '％', 10),
    ('（', '（', 1),
    ('）', '）', 2),
    ('，', '，', 7),
    ('．', '．', 6),
    ('／', '／', 3),
    ('０', '９', 13),
    ('：', '；', 5),
    ('？', '？', 4),
    ('［', '［', 1),
    ('］', '］', 2),
    ('｛', '｛', 1),
    ('｝', '｝', 2),
    ('～', '～', 3),
    ('｟', '｟', 1),
    ('｠', '｠', 2),
    ('￠', '￠', 10),
    ('￡', '￡', 9),
    ('￥', '￥', 9),
];

/// A pair of class numbers with its space in thousandths of an em, and its priority in VectorCraft's
/// order: `None` where the priority does nothing, and [`LAST_PRIORITY`] or more for the last ones.
struct Element {
    before: u8,
    after: u8,
    space: [u16; 3],
    priority: Option<u8>,
    /// Whether both classes are Japanese text ([`spreads`]).
    japanese: bool,
    /// Whether the pair can have a rule and takes its spacing from the base.
    inherits_base: bool,
}

/// The bytes of an `.mjk` file with `sets` and any warnings. Enforces the same byte and set limits as [`read_file`].
pub fn write_file(sets: &[MojikumiSet]) -> Result<(Vec<u8>, Vec<String>), String> {
    if sets.len() > KINSOKU_SETS_MAX {
        return Err(format!("an .mjk file can hold up to {KINSOKU_SETS_MAX} Mojikumi sets; export fewer of them"));
    }
    let mut warnings = Vec::new();
    let mut out = format!("\n/{FILE_KEY}\n<<\n/{CLASS_SETS} <<\n/Resources [\n").into_bytes();
    let mut ranges = b"/ClassMappings [\n".to_vec();
    for (first, last, class) in RANGES {
        ranges.extend_from_slice(b"<< /R ");
        push_utf16_string(&mut ranges, &format!("{first}{last}"));
        ranges.extend_from_slice(format!(" /C {class} >>\n").as_bytes());
    }
    ranges.extend_from_slice(b"]\n");
    push_resource(&mut out, "", &ranges);
    push_list_end(&mut out, 1);
    out.extend_from_slice(format!("/{TABLE_SETS} <<\n/Resources [\n").as_bytes());
    for set in sets {
        let elements = elements(set);
        let (priorities, distinct) = file_priorities(&elements);
        if !distinct {
            warnings.push(format!("{}: the priorities after the ninth are written as one", set.name));
        }
        if set.pairs().any(|(before, after)| {
            let base = set.base.full_spacing(before, after);
            let range = base.ems();
            !spreads(before, after)
                && set.spacing(before, after).is_some_and(|rule| rule.ems() == range && (range[0] == range[2] || rule.priority() == base.priority()))
        }) {
            warnings.push(format!("{}: a rule that repeats the spacing of the set's base is written as the base's", set.name));
        }
        if priorities.iter().any(|&(own, number)| {
            let read_priority = if number == 0 { LAST_PRIORITY } else { number };
            own != read_priority && elements.iter().any(|element| element.inherits_base && element.priority == Some(own))
        }) {
            warnings.push(format!("{}: the priorities are renumbered, so the spacing of the set's base is written as rules", set.name));
        }
        let last = |priority| priorities.iter().any(|(own, number)| *own == priority && *number == 0);
        if elements.iter().any(|element| element.japanese && element.space == [0, 0, 1000] && element.priority.is_some_and(last)) {
            warnings.push(format!("{}: Japanese text that opens by up to an em last is written as text without a rule", set.name));
        }
        warnings.extend(merged_classes(set).into_iter().map(|merged| format!("{}: {merged}", set.name)));
        push_resource(&mut out, &set.name, &table(&elements, &priorities));
    }
    push_list_end(&mut out, sets.len());
    out.extend_from_slice(b">>\n");
    if out.len() > MAX_FILE_BYTES {
        return Err("the Mojikumi sets make a file larger than 4 MB, which Import can't read; export fewer of them".into());
    }
    Ok((out, warnings))
}

/// Appends a resource with its name and `members`, and an identifier made from both.
fn push_resource(out: &mut Vec<u8>, name: &str, members: &[u8]) {
    out.extend_from_slice(format!("<< /Resource <<\n/UUID ({})\n/Name ", identifier(name, members)).as_bytes());
    push_utf16_string(out, name);
    out.extend_from_slice(b"\n/Members <<\n");
    out.extend_from_slice(members);
    out.extend_from_slice(b">> >> >>\n");
}

/// Closes a list of `count` resources and lists them in the same order.
fn push_list_end(out: &mut Vec<u8>, count: usize) {
    out.extend_from_slice(b"]\n/DisplayList [\n");
    for at in 0..count {
        out.extend_from_slice(format!("<< /Resource {at} >>\n").as_bytes());
    }
    out.extend_from_slice(b"]\n>>\n");
}

/// A UUID (version 8) that is the same for the same name and members: two FNV-1a hashes of them.
fn identifier(name: &str, members: &[u8]) -> String {
    let hash = |seed: u64| {
        let bytes = name.bytes().chain([0]).chain(members.iter().copied());
        bytes.fold(seed, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
    };
    let (high, low) = (hash(0xcbf2_9ce4_8422_2325), hash(0x9e37_79b9_7f4a_7c15));
    let (a, b, c) = (high >> 32, (high >> 16) & 0xffff, high & 0x0fff);
    let (d, e) = (0x8000 | ((low >> 48) & 0x3fff), low & 0xffff_ffff_ffff);
    format!("{a:08x}-{b:04x}-8{c:03x}-{d:04x}-{e:012x}")
}

/// The pairs of the file's classes that have a space, in the order of their class numbers.
fn elements(set: &MojikumiSet) -> Vec<Element> {
    let class = |code: u8, edge| CLASS_OF.get(usize::from(code).wrapping_sub(1)).copied().unwrap_or(edge);
    let mut out = Vec::new();
    for before in 1..=PARAGRAPH_START {
        for after in 1..=LINE_EDGE {
            if before >= LINE_EDGE && after == LINE_EDGE {
                continue;
            }
            // VectorCraft's rule for a line's start is also the one for a paragraph's.
            let (first, second) = (class(before, MojikumiClass::LineStart), class(after, MojikumiClass::LineEnd));
            let symbol = |a, b| SYMBOLS.contains(&a) && LATIN.contains(&b);
            if symbol(before, after) || symbol(after, before) {
                continue;
            }
            // A set's rules do not reach symbols and full-width digits: they have the spacing of its base.
            let unruled = |code| SYMBOLS.contains(&code) || code == FULL_WIDTH_DIGITS;
            let unruled = unruled(before) || unruled(after);
            let rule = if unruled { None } else { set.spacing(first, second) };
            let japanese = spreads(first, second);
            if rule.is_none() && japanese {
                if before != PHRASE_END && after != PHRASE_END {
                    out.push(Element { before, after, space: [0, 0, 1000], priority: None, japanese, inherits_base: false });
                }
                continue;
            }
            let spacing = rule.unwrap_or_else(|| set.base.full_spacing(first, second));
            let space = thousandths(spacing);
            if space != [0; 3] {
                let priority = (space[0] < space[2]).then_some(spacing.priority());
                let inherits_base = rule.is_none() && !unruled;
                out.push(Element { before, after, space, priority, japanese, inherits_base });
            }
        }
    }
    out
}

/// The priorities that `elements` have, in order, and the file's number for each: 1 to 9, then 0 for
/// the ones adjusted last. Priorities 1 to [`LAST_PRIORITY`] keep their numbers, others are numbered
/// in their order. Also whether each has a number of its own.
fn file_priorities(elements: &[Element]) -> (Vec<(u8, u8)>, bool) {
    let used: BTreeSet<u8> = elements.iter().filter_map(|element| element.priority).collect();
    let numbered = used.iter().all(|priority| (1..=LAST_PRIORITY).contains(priority));
    let number = |(at, priority): (usize, &u8)| {
        let place = if numbered { usize::from(*priority) } else { at + 1 };
        (*priority, if place >= usize::from(LAST_PRIORITY) { 0 } else { place as u8 })
    };
    (used.iter().enumerate().map(number).collect(), numbered || used.len() <= usize::from(LAST_PRIORITY))
}

/// The members of a table set: its table, a row for each first class.
fn table(elements: &[Element], priorities: &[(u8, u8)]) -> Vec<u8> {
    let mut out = b"/CodeToClass 0\n/Table << /DataArray << /SparseArray [\n".to_vec();
    for row in elements.chunk_by(|a, b| a.before == b.before) {
        let Some(first) = row.first() else { continue };
        // Writing to a vector can't fail.
        let _ = writeln!(out, "<< /Index {} /Elements [", first.before);
        for Element { before, after, space, priority, .. } in row {
            let [minimum, desired, maximum] = space.map(|value| format!("{}.{:03}", value / 1000, value % 1000));
            let _ = write!(out, "<< /P [ {before} {after} ] /Data << /{} << /R [ {minimum} {desired} {maximum} ]", side(*before, *after));
            let number = priorities.iter().find(|(own, _)| Some(*own) == *priority).map_or(0, |(_, number)| *number);
            if number > 0 {
                let _ = write!(out, " /P {number}");
            }
            out.extend_from_slice(b" >> >> >>\n");
        }
        out.extend_from_slice(b"] >>\n");
    }
    out.extend_from_slice(b"] >> >>\n");
    out
}

/// The character of a pair whose side has the space: `B` for the first, whose own width a mark's
/// space after it is part of, and `A` for the second.
fn side(before: u8, after: u8) -> char {
    let latin_after_japanese = [3, 12, 13, 14].contains(&before) && LATIN.contains(&after);
    if TRAILING.contains(&before) || after == LINE_EDGE || latin_after_japanese { 'B' } else { 'A' }
}

/// The rules of `set` that the classes of a file can't tell apart.
fn merged_classes(set: &MojikumiSet) -> Vec<&'static str> {
    use MojikumiClass::{Hiragana, Ideographic, Katakana, LineEnd, LineStart, WordSpace};
    // Japanese text without a rule opens on a justified line, and with a rule only as far as it says.
    let space = |before, after| (set.full_spacing(before, after), spreads(before, after) && set.spacing(before, after).is_none());
    let same = |a, b| {
        let mut others = CLASS_OF.iter().copied().chain([Katakana]);
        space(LineStart, a) == space(LineStart, b)
            && space(a, LineEnd) == space(b, LineEnd)
            && others.all(|other| space(a, other) == space(b, other) && space(other, a) == space(other, b))
    };
    let mut out = Vec::new();
    if !same(Katakana, Ideographic) {
        out.push("katakana takes the spacing of ideographs, and small katakana that of hiragana");
    } else if !same(Katakana, Hiragana) {
        out.push("small katakana takes the spacing of hiragana");
    }
    if set.pairs().any(|(before, after)| before == WordSpace || after == WordSpace) {
        out.push("the spacing next to a word space is written for the ideographic space only");
    }
    out
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::MojikumiClass::*;
    use vectorcraft_doc::{Mojikumi, MojikumiSpacing};

    use super::*;

    fn rule(minimum: u16, desired: u16, maximum: u16, priority: u8) -> MojikumiSpacing {
        MojikumiSpacing::new(minimum, desired, maximum, priority).unwrap()
    }

    fn back(set: &MojikumiSet) -> MojikumiSet {
        back_with(set, &[])
    }

    /// `set` read back from its file, with the warnings of the reader.
    fn back_with(set: &MojikumiSet, warnings: &[&str]) -> MojikumiSet {
        let (bytes, _) = write_file(std::slice::from_ref(set)).unwrap();
        let mut read = read_file(&bytes).unwrap();
        assert_eq!(read.warnings, warnings);
        read.sets.pop().unwrap()
    }

    /// The set read back spaces every pair as the one written, whether by a rule or by its preset, and
    /// a second trip changes nothing.
    #[test]
    fn a_mojikumi_set_keeps_its_spacing_through_an_mjk_file() {
        let mut set = MojikumiSet::new("組版 (1) \\".into(), Mojikumi::BetaGumi);
        set.set_spacing(ClosingBracket, LineEnd, rule(0, 500, 500, 1));
        set.set_spacing(LineStart, OpeningBracket, rule(50, 50, 50, 2));
        set.set_spacing(Hiragana, WesternDigit, rule(1, 2, 1003, 9));
        // The file gives small katakana the rule of hiragana before a digit, and the set read back the one of katakana.
        let small_katakana = ["組版 (1) \\: small katakana take the spacing of katakana"];
        let read = back_with(&set, &small_katakana);
        assert_eq!(read.name, set.name);
        for (before, after) in [
            (ClosingBracket, LineEnd),
            (LineStart, OpeningBracket),
            (Hiragana, WesternDigit),
            (Comma, Ideographic),
            (FullStop, MiddleDot),
            (Comma, LineEnd),
            (ClosingBracket, ClosingBracket),
            (WesternLetter, Katakana),
            (Hiragana, Ideographic),
        ] {
            let (own, read) = (set.full_spacing(before, after), read.full_spacing(before, after));
            assert_eq!(own.ems(), read.ems(), "{before:?} {after:?}");
            if own.ems()[0] < own.ems()[2] {
                assert_eq!(own.priority(), read.priority(), "{before:?} {after:?}");
            }
        }
        assert_eq!(read.spacing(Comma, LineEnd), None);
        assert_eq!(read.spacing(Hiragana, Ideographic), None, "the lines still open Japanese text on their own");
        assert_eq!(read.base, Mojikumi::BetaGumi, "symbols keep the spacing of the base");
        assert_eq!(back_with(&read, &small_katakana), read);
    }

    #[test]
    fn adjustable_presets_round_trip_without_adding_mojikumi_rules() {
        for base in [Mojikumi::BetaGumi, Mojikumi::GyomatsuYakumonoZenkakuOrHankaku] {
            let set = MojikumiSet::new("Editorial".into(), base);
            let read = back(&set);
            assert_eq!(read.pairs().next(), None, "{base:?}");
            assert_eq!(read, set);
        }
    }

    #[test]
    fn every_mjk_preset_round_trips_with_the_same_base_spacing() {
        let classes = [
            LineStart,
            OpeningBracket,
            ClosingBracket,
            FullStop,
            Comma,
            MiddleDot,
            Hiragana,
            Katakana,
            Ideographic,
            WesternLetter,
            WesternDigit,
            WordSpace,
            LineEnd,
        ];
        for base in [
            Mojikumi::YakumonoHankaku,
            Mojikumi::None,
            Mojikumi::LineEndHalf,
            Mojikumi::GyomatsuYakumonoHankaku,
            Mojikumi::GyomatsuYakumonoZenkaku,
            Mojikumi::YakumonoZenkaku,
            Mojikumi::GyomatsuYakumonoZenkakuOrHankaku,
            Mojikumi::TsumeGumi,
            Mojikumi::BetaGumi,
        ] {
            let set = MojikumiSet::new("Editorial".into(), base);
            let read = back(&set);
            for before in classes {
                for after in classes {
                    assert_eq!(read.base.full_spacing(before, after).ems(), base.full_spacing(before, after).ems(), "{base:?} {before:?} {after:?}");
                }
            }
            if matches!(base, Mojikumi::LineEndHalf | Mojikumi::GyomatsuYakumonoHankaku) {
                assert_eq!(read, set);
            }
        }
    }

    /// The marks of a preset that spaces by their own width are written with that width.
    #[test]
    fn a_preset_without_ranges_is_written_with_the_width_of_its_marks() {
        let read = back(&MojikumiSet::new("Half".into(), Mojikumi::LineEndHalf));
        assert_eq!(read.full_spacing(Comma, Ideographic).ems(), [0.5; 3]);
        assert_eq!(read.full_spacing(Comma, LineEnd).ems(), [0.0; 3]);
        assert_eq!(read.full_spacing(ClosingBracket, OpeningBracket).ems(), [0.5; 3]);
        assert_eq!(read.full_spacing(Ideographic, WesternLetter).ems(), [0.25; 3]);
    }

    /// A file numbers priorities 1 to 9 and then 0. Others keep their order, and more than ten of them
    /// share the last number, which is reported.
    #[test]
    fn mjk_priorities_keep_their_order() {
        let mut set = MojikumiSet::new("Order".into(), Mojikumi::None);
        for (before, priority) in [(ClosingBracket, 0), (Comma, 20), (FullStop, 255)] {
            set.set_spacing(before, LineEnd, rule(0, 0, 100, priority));
        }
        let read = back(&set);
        let order = [ClosingBracket, Comma, FullStop].map(|before| read.spacing(before, LineEnd).unwrap().priority());
        assert_eq!(order, [1, 2, 3]);

        assert_eq!(write_file(std::slice::from_ref(&set)).unwrap().1, [] as [&str; 0]);
        let marks = [ClosingBracket, Comma, FullStop, MiddleDot];
        for (at, (before, after)) in marks.map(|after| (Comma, after)).into_iter().chain(marks.map(|after| (FullStop, after))).enumerate() {
            set.set_spacing(before, after, rule(0, 0, 100, 30 + at as u8));
        }
        let (bytes, warnings) = write_file(std::slice::from_ref(&set)).unwrap();
        assert_eq!(warnings, ["Order: the priorities after the ninth are written as one"]);
        assert_eq!(read_file(&bytes).unwrap().sets[0].spacing(FullStop, LineEnd).unwrap().priority(), 10);
    }

    #[test]
    fn rules_that_repeat_the_base_are_reported_once() {
        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::BetaGumi);
        let different_priority = rule(0, 500, 500, 2);
        set.set_spacing(Comma, LineEnd, different_priority);
        let (bytes, warnings) = write_file(std::slice::from_ref(&set)).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(read_file(&bytes).unwrap().sets[0].spacing(Comma, LineEnd), Some(different_priority));

        for priority in [0, 99] {
            set.set_spacing(LineStart, OpeningBracket, rule(0, 0, 0, priority));
            let (bytes, warnings) = write_file(std::slice::from_ref(&set)).unwrap();
            assert_eq!(warnings, ["Editorial: a rule that repeats the spacing of the set's base is written as the base's"]);
            assert_eq!(read_file(&bytes).unwrap().sets[0].spacing(LineStart, OpeningBracket), None);
        }
        set.remove_spacing(LineStart, OpeningBracket);
        for before in [Comma, ClosingBracket] {
            set.set_spacing(before, LineEnd, set.base.full_spacing(before, LineEnd));
        }
        let (bytes, warnings) = write_file(&[set]).unwrap();
        assert_eq!(warnings, ["Editorial: a rule that repeats the spacing of the set's base is written as the base's"]);
        let read = read_file(&bytes).unwrap();
        for before in [Comma, ClosingBracket] {
            assert_eq!(read.sets[0].spacing(before, LineEnd), None);
        }
    }

    #[test]
    fn renumbered_base_gaps_become_rules_and_are_reported_once() {
        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::BetaGumi);
        set.set_spacing(LineStart, OpeningBracket, rule(0, 0, 100, 255));
        let (bytes, warnings) = write_file(std::slice::from_ref(&set)).unwrap();
        assert!(warnings.is_empty());
        let read = read_file(&bytes).unwrap();
        assert_eq!(read.sets[0].spacing(Comma, LineEnd), None);
        assert!(read.sets[0].spacing(LineStart, OpeningBracket).unwrap().priority() < 255);

        set.set_spacing(LineStart, OpeningBracket, rule(0, 0, 100, 0));
        let (bytes, warnings) = write_file(std::slice::from_ref(&set)).unwrap();
        assert_eq!(warnings, ["Editorial: the priorities are renumbered, so the spacing of the set's base is written as rules"]);
        let read = read_file(&bytes).unwrap();
        for before in [Comma, ClosingBracket] {
            let base = set.base.full_spacing(before, LineEnd);
            let spacing = read.sets[0].spacing(before, LineEnd).unwrap();
            assert_eq!(spacing.ems(), base.ems());
            assert!(spacing.priority() > base.priority());
        }
    }

    /// Rules the classes of a file merge are reported by name, and no other set is.
    #[test]
    fn rules_an_mjk_file_merges_are_reported() {
        let warnings = |set: &MojikumiSet| write_file(std::slice::from_ref(set)).unwrap().1;
        let mut set = MojikumiSet::new("Kana".into(), Mojikumi::TsumeGumi);
        assert!(warnings(&set).is_empty());
        set.set_spacing(Katakana, Comma, rule(100, 100, 100, 1));
        assert_eq!(warnings(&set), ["Kana: katakana takes the spacing of ideographs, and small katakana that of hiragana"]);
        set.set_spacing(Ideographic, Comma, rule(100, 100, 100, 1));
        assert_eq!(warnings(&set), ["Kana: small katakana takes the spacing of hiragana"]);
        set.set_spacing(WordSpace, OpeningBracket, rule(100, 100, 100, 1));
        assert_eq!(warnings(&set).len(), 2);
        let mut fixed = MojikumiSet::new("Fixed".into(), Mojikumi::None);
        fixed.set_spacing(Katakana, Katakana, rule(0, 0, 0, 0));
        assert_eq!(warnings(&fixed).len(), 1, "katakana that a justified line leaves alone");

        let open = |priority: u8| {
            let mut set = MojikumiSet::new("Open".into(), Mojikumi::None);
            for before in [Hiragana, Katakana, Ideographic] {
                for after in [Hiragana, Katakana, Ideographic] {
                    set.set_spacing(before, after, rule(0, 0, 1000, priority));
                }
            }
            set
        };
        assert!(warnings(&open(9)).is_empty(), "the ninth priority has a number of its own");
        assert_eq!(warnings(&open(10)), ["Open: Japanese text that opens by up to an em last is written as text without a rule"]);
    }

    /// A character is in one range at most, so its class does not depend on the order of the ranges.
    #[test]
    fn mjk_character_ranges_do_not_overlap() {
        assert!(RANGES.iter().all(|(first, last, class)| first <= last && (1..=LAST_CHARACTERS).contains(class)));
        assert!(RANGES.is_sorted_by(|a, b| a.1 < b.0));
    }

    /// Sets for more than the reader's 4 MB are refused.
    #[test]
    fn an_mjk_file_too_large_to_read_is_not_written() {
        let set = MojikumiSet::new("x".repeat(MAX_FILE_BYTES), Mojikumi::None);
        assert!(write_file(&[set]).is_err());
    }

    #[test]
    fn an_mjk_file_with_too_many_sets_is_not_written() {
        let sets: Vec<_> = (0..=KINSOKU_SETS_MAX).map(|i| MojikumiSet::new(format!("Set {i}"), Mojikumi::YakumonoHankaku)).collect();
        let (bytes, _) = write_file(&sets[..KINSOKU_SETS_MAX]).unwrap();
        assert_eq!(read_file(&bytes).unwrap().sets.len(), KINSOKU_SETS_MAX);
        let error = write_file(&sets).unwrap_err();
        assert!(error.contains(&format!("up to {KINSOKU_SETS_MAX} Mojikumi sets")), "{error}");
    }
}
