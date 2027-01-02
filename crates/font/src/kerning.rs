//! Kerning between classes of glyphs. A font stores the adjustment of two classes once for all their pairs.
//!
//! The individual pairs of a font are its kerning text ([`parse_pairs`](crate::design::parse_pairs)). A pair in that
//! text takes the place of the class adjustment for its two glyphs, also when it is zero.

use crate::design::Letters;
use craft_font_metrics::kerning::{ClassKerning, Error, ResolvedKerning, Side};
pub use craft_font_metrics::kerning::{KerningClass, PairAdjustment};
use std::collections::{BTreeMap, BTreeSet};
use write_fonts::{
    tables::gpos::{Class1Record, Class2Record, PairPosFormat2, ValueRecord},
    types::GlyphId16,
};

/// The most classes on each side of a pair.
pub const MAX_CLASSES: usize = 128;
/// The most glyphs in all classes of one side together.
pub const MAX_CLASS_GLYPHS: usize = 2048;
/// The most characters in the name of a class.
pub const MAX_CLASS_NAME: usize = 64;

/// The kerning classes of a font, and the adjustments between them.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct KerningClasses {
    /// The classes of the first glyph of a pair. Each glyph is one character.
    pub left: Vec<KerningClass>,
    /// The classes of the second glyph of a pair.
    pub right: Vec<KerningClass>,
    /// The adjustments, each between a left and a right class by name.
    pub pairs: Vec<PairAdjustment>,
}

/// The character that a member of a class names.
fn member(glyph: &str) -> Result<char, String> {
    let mut chars = glyph.chars();
    chars.next().filter(|_| chars.next().is_none()).ok_or_else(|| format!("Use one character for each glyph of a kerning class.\n{glyph}"))
}

fn class_glyphs(characters: &str) -> Vec<String> {
    characters.chars().filter(|ch| !ch.is_whitespace()).map(String::from).collect()
}

fn message(error: &Error) -> String {
    match error {
        Error::EmptyClassName(_) => "Enter a name for each kerning class.".into(),
        Error::EmptyClass(_, name) => format!("Enter characters in each kerning class.\n{name}"),
        Error::DuplicateClass(_, name) => format!("Use a different name for each kerning class on a side.\n{name}"),
        Error::UnknownGlyph(glyph) => KerningClasses::unmapped_character_message(glyph),
        Error::DuplicateMember(_, glyph) => format!("Put each character in one kerning class on a side.\n{glyph}"),
        Error::UnknownClass(_, name) => format!("Kern classes that the font has.\n{name}"),
        Error::DuplicatePair(_, left, right) => format!("Enter one adjustment for each two kerning classes.\n{left}, {right}"),
    }
}

/// Left characters, right characters, and the adjustment of every pair of them.
pub(crate) type PairList = (Vec<char>, Vec<char>, i16);

/// The direction of the text that a character stands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Direction {
    LeftToRight,
    RightToLeft,
}

/// The direction of the text that `ch` stands in, or `None` for punctuation and symbols, which take that of the text
/// around them. Digits run from left to right in every script, unless the script has its own that do not.
pub(crate) fn direction(ch: char) -> Option<Direction> {
    use unicode_bidi::BidiClass::{AL, AN, EN, L, R};
    match unicode_bidi::bidi_class(ch) {
        R | AL => Some(Direction::RightToLeft),
        L | EN | AN => Some(Direction::LeftToRight),
        _ => None,
    }
}

/// Whether the second glyph of a pair stands to the left of the first one, from the directions of the two. A pair without
/// a direction takes the one of the text, which `rtl_text` gives. No line of text has a pair with both directions side by
/// side.
pub(crate) fn runs_right_to_left(first: Option<Direction>, second: Option<Direction>, rtl_text: bool) -> bool {
    match (first, second) {
        (None, None) => rtl_text,
        (Some(Direction::LeftToRight), _) | (_, Some(Direction::LeftToRight)) => false,
        _ => true,
    }
}

/// The glyph for `ch` in text that runs from right to left. Text layout takes the mirror image of a bracket there, before
/// it kerns, when the font has a character for it.
pub(crate) fn mirrored_glyph(ids: &BTreeMap<char, u16>, ch: char) -> Option<u16> {
    vectorcraft_text::mirrored_char(ch).and_then(|mirror| ids.get(&mirror)).or_else(|| ids.get(&ch)).copied()
}

/// The change of the first glyph of a pair that moves the two `amount` units apart. The space after a glyph is on its
/// right, so in a pair that runs from right to left the glyph moves by the amount too. `can_move` gives the record room
/// for that, which all records of a subtable need when one has it.
pub(crate) fn pair_value(amount: i16, right_to_left: bool, can_move: bool) -> ValueRecord {
    let value = ValueRecord::default().with_x_advance(amount);
    if can_move { value.with_x_placement(if right_to_left { amount } else { 0 }) } else { value }
}

/// The glyphs of one direction that are in the same class, by its name. Glyphs without a class have an empty name.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct DirectedClass<'a> {
    direction: Option<Direction>,
    /// The class of the glyphs in a pair that runs from left to right.
    unmirrored: &'a str,
    /// The class of the glyphs in a pair that runs from right to left, where each bracket stands for its mirror image.
    mirrored: &'a str,
}

/// The class adjustments of a font, ready for lookups.
pub struct ClassAmounts<'a>(ResolvedKerning<'a>);

impl ClassAmounts<'_> {
    /// The adjustment between the classes of `left` and `right`; `None` when no class pair has the two characters.
    pub fn get(&self, left: char, right: char) -> Option<i16> {
        self.0.adjustment(left.encode_utf8(&mut [0; 4]), right.encode_utf8(&mut [0; 4]))
    }
}

/// The number of the class of each glyph in `classes`, and the classes by number. `split` divides a class by the direction
/// of its glyphs. Class 0 holds the glyphs without a class, so the others start at 1.
fn directed_classes<'a>(
    classes: &'a [KerningClass],
    ids: &BTreeMap<char, u16>,
    split: bool,
) -> Result<(BTreeMap<GlyphId16, u16>, Vec<DirectedClass<'a>>), String> {
    let mut members = BTreeMap::<u16, DirectedClass<'a>>::new();
    for class in classes {
        for glyph in &class.glyphs {
            let ch = member(glyph)?;
            let unmapped = || message(&Error::UnknownGlyph(glyph.clone()));
            let id = *ids.get(&ch).ok_or_else(unmapped)?;
            let direction = if split { direction(ch) } else { None };
            let own = members.entry(id).or_default();
            (own.direction, own.unmirrored) = (direction, &class.name);
            // A bracket and its mirror image both take the direction of the text, so the one glyph has one direction.
            let mirrored = members.entry(mirrored_glyph(ids, ch).ok_or_else(unmapped)?).or_default();
            (mirrored.direction, mirrored.mirrored) = (direction, &class.name);
        }
    }
    let mut numbers = BTreeMap::from([(DirectedClass::default(), 0)]);
    let mut directed = vec![DirectedClass::default()];
    let mut glyphs = BTreeMap::new();
    for (id, class) in members {
        let number = *numbers.entry(class).or_insert_with(|| {
            directed.push(class);
            directed.len() as u16 - 1
        });
        glyphs.insert(GlyphId16::new(id), number);
    }
    Ok((glyphs, directed))
}

impl KerningClasses {
    pub(crate) fn deserialize_object<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::{Deserialize as _, de::Error as _};
        let value = serde_json::Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(D::Error::custom("Specify a kerning classes object."));
        }
        serde_json::from_value(value).map_err(D::Error::custom)
    }

    /// Whether the font has no class and no class pair.
    pub fn is_empty(&self) -> bool {
        self.left.is_empty() && self.right.is_empty() && self.pairs.is_empty()
    }

    /// Returns the error message for an unmapped class member.
    pub fn unmapped_character_message(character: impl std::fmt::Display) -> String {
        format!("Use mapped characters in kerning classes.\n{character}")
    }

    /// Looks up the adjustment for two characters in valid kerning classes.
    pub fn adjustment(&self, left: char, right: char) -> Option<i16> {
        fn class_name(classes: &[KerningClass], character: char) -> Option<&str> {
            let mut buffer = [0; 4];
            let character: &str = character.encode_utf8(&mut buffer);
            classes.iter().find(|class| class.glyphs.iter().any(|glyph| glyph.as_str() == character)).map(|class| class.name.as_str())
        }

        let left = class_name(&self.left, left)?;
        let right = class_name(&self.right, right)?;
        self.pairs.iter().find(|pair| pair.left == left && pair.right == right).map(|pair| pair.amount)
    }

    /// Runs `read` with the class adjustments, or returns what is wrong with the classes.
    pub fn with_amounts<R>(&self, read: impl FnOnce(&ClassAmounts<'_>) -> R) -> Result<R, String> {
        let glyphs = self.left.iter().chain(&self.right).flat_map(|class| class.glyphs.iter().cloned()).collect();
        let rules = ClassKerning {
            left_classes: self.left.clone(),
            right_classes: self.right.clone(),
            class_pairs: self.pairs.clone(),
            glyph_pairs: Vec::new(),
        };
        let resolved = craft_font_metrics::kerning::resolve(&glyphs, &rules).map_err(|error| message(&error))?;
        Ok(read(&ClassAmounts(resolved)))
    }

    /// Checks the names, the members and the pairs without the glyphs of a font.
    pub fn check(&self) -> Result<(), String> {
        for classes in [&self.left, &self.right] {
            if classes.len() > MAX_CLASSES {
                return Err("Use at most 128 kerning classes on each side.".into());
            }
            if classes.iter().map(|class| class.glyphs.len()).sum::<usize>() > MAX_CLASS_GLYPHS {
                return Err("Use at most 2,048 characters in the kerning classes of each side.".into());
            }
            for class in classes {
                let name = class.name.as_str();
                let written = |ch: char| !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}');
                if name.trim() != name || name.chars().count() > MAX_CLASS_NAME || !name.chars().all(written) {
                    return Err("Use up to 64 characters for the name of a kerning class, without a space at either end.".into());
                }
                for glyph in &class.glyphs {
                    member(glyph)?;
                }
            }
        }
        self.with_amounts(|_| ())
    }

    /// Checks the classes against the glyphs of a font and its mark anchors.
    pub(crate) fn check_glyphs(&self, letters: &Letters) -> Result<(), String> {
        self.check()?;
        let anchors = &letters.plan.anchors;
        let positions_marks = anchors.positions_marks();
        for glyph in self.left.iter().chain(&self.right).flat_map(|class| &class.glyphs) {
            let ch = member(glyph)?;
            if !letters.contains_key(&ch) {
                return Err(message(&Error::UnknownGlyph(glyph.clone())));
            }
            if positions_marks && anchors.is_mark(ch) {
                return Err("Use spacing glyphs in kerning pairs when mark positioning is enabled.".into());
            }
        }
        Ok(())
    }

    /// Adds a class with a unique name on its side. Trims the name and skips whitespace between members.
    /// An error leaves the classes unchanged.
    pub fn add_class(&mut self, left: bool, name: &str, characters: &str) -> Result<(), String> {
        let mut changed = self.clone();
        let name = name.trim();
        let (side, classes) = if left { (Side::Left, &mut changed.left) } else { (Side::Right, &mut changed.right) };
        if classes.iter().any(|class| class.name == name) {
            return Err(message(&Error::DuplicateClass(side, name.to_owned())));
        }
        classes.push(KerningClass { name: name.to_owned(), glyphs: class_glyphs(characters) });
        changed.check()?;
        *self = changed;
        Ok(())
    }

    /// Updates an existing class and renames its references in pairs. An error leaves the classes unchanged.
    pub fn edit_class(&mut self, left: bool, old: &str, name: &str, characters: &str) -> Result<(), String> {
        let mut changed = self.clone();
        let name = name.trim();
        let (side, classes) = if left { (Side::Left, &mut changed.left) } else { (Side::Right, &mut changed.right) };
        let index = classes.iter().position(|class| class.name == old).ok_or_else(|| message(&Error::UnknownClass(side, old.to_owned())))?;
        if old != name {
            if classes.iter().any(|class| class.name == name) {
                return Err(message(&Error::DuplicateClass(side, name.to_owned())));
            }
            for pair in &mut changed.pairs {
                let used = if left { &mut pair.left } else { &mut pair.right };
                if used == old {
                    *used = name.to_owned();
                }
            }
        }
        classes[index] = KerningClass { name: name.to_owned(), glyphs: class_glyphs(characters) };
        changed.check()?;
        *self = changed;
        Ok(())
    }

    /// Takes the characters that `is_mapped` does not have out of the classes, and the classes this leaves empty with
    /// their pairs.
    pub fn retain_mapped(&mut self, is_mapped: impl Fn(char) -> bool) {
        for left in [true, false] {
            let classes = if left { &mut self.left } else { &mut self.right };
            let mut emptied = Vec::new();
            for class in classes {
                let count = class.glyphs.len();
                class.glyphs.retain(|glyph| glyph.chars().all(&is_mapped));
                if class.glyphs.is_empty() && count > 0 {
                    emptied.push(class.name.clone());
                }
            }
            emptied.iter().for_each(|name| self.remove_class(left, name));
        }
    }

    /// Removes the class `name` and the pairs that use it.
    pub fn remove_class(&mut self, left: bool, name: &str) {
        let classes = if left { &mut self.left } else { &mut self.right };
        classes.retain(|class| class.name != name);
        self.pairs.retain(|pair| if left { pair.left != name } else { pair.right != name });
    }

    /// The members of the class `name` on one side.
    fn members(classes: &[KerningClass], name: &str) -> Result<Vec<char>, String> {
        classes.iter().find(|class| class.name == name).into_iter().flat_map(|class| &class.glyphs).map(|glyph| member(glyph)).collect()
    }

    /// The pairs as lists of left and right characters with their adjustment, without the pairs that `individual` has.
    /// Each glyph pair appears in at most one list.
    pub(crate) fn pairs_without(&self, individual: &BTreeSet<(char, char)>) -> Result<Vec<PairList>, String> {
        let mut lists = Vec::new();
        for pair in &self.pairs {
            let (left, right) = (Self::members(&self.left, &pair.left)?, Self::members(&self.right, &pair.right)?);
            if left.is_empty() || right.is_empty() {
                continue;
            }
            if individual.is_empty() {
                lists.push((left, right, pair.amount));
                continue;
            }
            let right_members: BTreeSet<_> = right.iter().copied().collect();
            let mut groups = BTreeMap::new();
            for a in left {
                let excluded: Vec<char> =
                    individual.range((a, '\0')..=(a, char::MAX)).map(|&(_, b)| b).filter(|b| right_members.contains(b)).collect();
                if excluded.len() == right_members.len() {
                    continue;
                }
                // Equal exclusions share one list, created at the first left character that uses it.
                let index = *groups.entry(excluded).or_insert_with_key(|excluded| {
                    let rest = right.iter().copied().filter(|b| excluded.binary_search(b).is_err()).collect();
                    let index = lists.len();
                    lists.push((Vec::new(), rest, pair.amount));
                    index
                });
                lists[index].0.push(a);
            }
        }
        Ok(lists)
    }

    /// Whether a class pair has two characters that take the direction of the text around them.
    pub(crate) fn has_undirected_pairs(&self) -> bool {
        let undirected = |classes: &[KerningClass], name: &str| {
            let members = classes.iter().filter(|class| class.name == name).flat_map(|class| &class.glyphs);
            members.flat_map(|glyph| glyph.chars()).any(|ch| direction(ch).is_none())
        };
        self.pairs.iter().any(|pair| undirected(&self.left, &pair.left) && undirected(&self.right, &pair.right))
    }

    /// The class pairs as the font positions them, for the glyphs `ids`; `None` when no two classes have an adjustment.
    /// Classes without a pair are left out. A class with glyphs of several directions becomes one class for each.
    /// `rtl_text` is whether the pairs are for text that runs from right to left.
    pub(crate) fn positioning(&self, ids: &BTreeMap<char, u16>, rtl_text: bool) -> Result<Option<PairPosFormat2>, String> {
        let used = |classes: &[KerningClass], names: BTreeSet<&str>| -> Vec<KerningClass> {
            classes.iter().filter(|class| names.contains(class.name.as_str())).cloned().collect()
        };
        let left = used(&self.left, self.pairs.iter().map(|pair| pair.left.as_str()).collect());
        let right = used(&self.right, self.pairs.iter().map(|pair| pair.right.as_str()).collect());
        if left.is_empty() || right.is_empty() {
            return Ok(None);
        }
        let members = || left.iter().chain(&right).flat_map(|class| &class.glyphs).flat_map(|glyph| glyph.chars());
        let can_move = rtl_text || members().any(|ch| direction(ch) == Some(Direction::RightToLeft));
        let (left_glyphs, rows) = directed_classes(&left, ids, can_move)?;
        let (right_glyphs, columns) = directed_classes(&right, ids, can_move)?;
        let amounts: BTreeMap<(&str, &str), i16> = self.pairs.iter().map(|pair| ((pair.left.as_str(), pair.right.as_str()), pair.amount)).collect();
        // The row and the column of class 0 adjust nothing. No class has an empty name.
        let row = |first: &DirectedClass<'_>| {
            let record = |second: &DirectedClass<'_>| {
                let leftward = runs_right_to_left(first.direction, second.direction, rtl_text);
                let names = if leftward { (first.mirrored, second.mirrored) } else { (first.unmirrored, second.unmirrored) };
                let amount = amounts.get(&names).copied().unwrap_or(0);
                Class2Record::new(pair_value(amount, leftward, can_move), ValueRecord::default())
            };
            Class1Record::new(columns.iter().map(record).collect())
        };
        let rows = rows.iter().map(row).collect();
        let coverage = left_glyphs.keys().copied().collect();
        Ok(Some(PairPosFormat2::new(coverage, left_glyphs.into_iter().collect(), right_glyphs.into_iter().collect(), rows)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(name: &str, glyphs: &str) -> KerningClass {
        KerningClass { name: name.into(), glyphs: glyphs.chars().map(String::from).collect() }
    }

    fn pair(left: &str, right: &str, amount: i16) -> PairAdjustment {
        PairAdjustment { left: left.into(), right: right.into(), amount }
    }

    fn classes() -> KerningClasses {
        KerningClasses { left: vec![class("A", "AÁ")], right: vec![class("V", "VW")], pairs: vec![pair("A", "V", -80)] }
    }

    #[test]
    fn adjustment_agrees_with_resolved_class_amounts() -> Result<(), String> {
        let mut kerning = classes();
        kerning.left.push(class("L", "L"));
        kerning.right.push(class("O", "O"));
        kerning.with_amounts(|amounts| {
            for (left, right) in [('A', 'V'), ('Á', 'W'), ('X', 'V'), ('A', 'X'), ('L', 'V'), ('A', 'O')] {
                assert_eq!(kerning.adjustment(left, right), amounts.get(left, right), "{left}{right}");
            }
        })
    }

    /// The glyph is the one that text layout draws from right to left, for either sign of a pair.
    #[test]
    fn a_sign_takes_the_glyph_of_its_mirror_image() {
        let ids = BTreeMap::from([('≤', 1), ('≥', 2), ('(', 3), ('A', 4)]);
        assert_eq!(['≤', '≥', ')', '(', 'A', ']'].map(|ch| mirrored_glyph(&ids, ch)), [Some(2), Some(1), Some(3), Some(3), Some(4), None]);
    }

    #[test]
    fn an_individual_pair_leaves_the_lists_of_its_classes() -> Result<(), String> {
        assert_eq!(classes().pairs_without(&BTreeSet::new())?, [(vec!['A', 'Á'], vec!['V', 'W'], -80)]);
        let individual = BTreeSet::from([('A', 'V')]);
        assert_eq!(classes().pairs_without(&individual)?, [(vec!['A'], vec!['W'], -80), (vec!['Á'], vec!['V', 'W'], -80)]);
        let every_right = BTreeSet::from([('A', 'V'), ('A', 'W')]);
        assert_eq!(classes().pairs_without(&every_right)?, [(vec!['Á'], vec!['V', 'W'], -80)]);
        let same_right_for_all = BTreeSet::from([('A', 'V'), ('Á', 'V')]);
        assert_eq!(classes().pairs_without(&same_right_for_all)?, [(vec!['A', 'Á'], vec!['W'], -80)]);

        let mut kerning = classes();
        kerning.left = vec![class("A", "ÁBÇA")];
        kerning.right = vec![class("V", "WV")];
        let individual = BTreeSet::from([('A', 'V'), ('B', 'V'), ('Á', 'X')]);
        assert_eq!(kerning.pairs_without(&individual)?, [(vec!['Á', 'Ç'], vec!['W', 'V'], -80), (vec!['B', 'A'], vec!['W'], -80)]);
        Ok(())
    }

    #[test]
    fn adding_a_class_refuses_an_existing_name_on_its_side() -> Result<(), String> {
        let mut edited = classes();
        assert_eq!(edited.add_class(true, " A ", "À"), Err(message(&Error::DuplicateClass(Side::Left, "A".into()))));
        assert_eq!(edited, classes());
        edited.add_class(false, " A ", " A À ")?;
        assert_eq!(edited.right, [class("V", "VW"), class("A", "AÀ")]);
        edited.add_class(true, "L", "L")?;
        edited.pairs.push(pair("L", "V", -40));
        let before = edited.clone();
        assert!(edited.add_class(true, "Other", "LA").is_err(), "L is in a left class already");
        assert_eq!(edited, before, "a refused class changes nothing");
        edited.remove_class(true, "A");
        assert_eq!((edited.left, edited.pairs), (vec![class("L", "L")], vec![pair("L", "V", -40)]));
        Ok(())
    }

    #[test]
    fn editing_a_class_updates_members_and_keeps_its_pairs() -> Result<(), String> {
        let mut edited = classes();
        edited.edit_class(false, "V", " V ", "V W Y")?;
        assert_eq!(edited.right, [class("V", "VWY")]);
        assert_eq!(edited.pairs, classes().pairs);
        edited.edit_class(false, "V", "Diagonal", "VWY")?;
        assert_eq!(
            (edited.right.as_slice(), edited.pairs.as_slice()),
            ([class("Diagonal", "VWY")].as_slice(), [pair("A", "Diagonal", -80)].as_slice())
        );
        edited.add_class(false, "Round", "O")?;
        let before = edited.clone();
        assert_eq!(edited.edit_class(false, "Round", "Diagonal", "O"), Err(message(&Error::DuplicateClass(Side::Right, "Diagonal".into()))));
        assert_eq!(edited, before);
        assert_eq!(edited.edit_class(false, "A", "New", "A"), Err(message(&Error::UnknownClass(Side::Right, "A".into()))));
        assert_eq!(edited, before);
        Ok(())
    }

    #[test]
    fn unmapped_characters_leave_their_classes_and_empty_classes_leave_the_pairs() {
        let mut edited = classes();
        edited.retain_mapped(|ch| ch != 'W');
        assert_eq!(edited, KerningClasses { right: vec![class("V", "V")], ..classes() });
        edited.retain_mapped(|ch| ch != 'V');
        assert_eq!(edited, KerningClasses { right: Vec::new(), pairs: Vec::new(), ..classes() });
    }

    #[test]
    fn unusable_classes_are_errors() {
        let refused = |edit: fn(&mut KerningClasses)| {
            let mut classes = classes();
            edit(&mut classes);
            classes.check().unwrap_err()
        };
        assert!(refused(|c| c.left[0].glyphs.push("fi".into())).ends_with("\nfi"));
        assert!(refused(|c| c.left[0].glyphs.clear()).ends_with("\nA"));
        assert!(refused(|c| c.right.push(class("Other", "W"))).ends_with("\nW"));
        assert!(refused(|c| c.pairs.push(pair("A", "Missing", -10))).ends_with("\nMissing"));
        assert!(refused(|c| c.pairs.push(pair("A", "V", 0))).ends_with("\nA, V"));
        assert!(refused(|c| c.right[0].name = "V\n".into()).contains("name"));
        assert!(refused(|c| c.right[0].name.clear()).contains("name"));
        let many = |count: u32| (0..count).filter_map(|i| char::from_u32(0x4e00 + i)).collect::<String>();
        let mut full = classes();
        full.left = vec![class("A", &many(2048))];
        assert_eq!(full.check(), Ok(()));
        full.left = vec![class("A", &many(2049))];
        assert!(full.check().unwrap_err().contains("2,048"));
        let mut full = classes();
        full.right.extend(many(127).chars().map(|ch| class(&ch.to_string(), &ch.to_string())));
        assert_eq!(full.check(), Ok(()));
        full.right.push(class("One more", "X"));
        assert!(full.check().unwrap_err().contains("128"));
    }
}
