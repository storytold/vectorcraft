//! The names files give the spot inks whose own names are too long for them: one unique name for
//! each ink of a document, for every place of the file that names it.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::Document;

/// How long the names of a file's inks can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameLimit {
    /// The most bytes.
    pub bytes: usize,
    /// The most characters of the PostScript string that holds the name, without its parentheses:
    /// an escaped parenthesis or backslash is two, and a byte outside printable ASCII is four.
    pub escaped: usize,
}

impl NameLimit {
    /// A PDF name (PDF Reference, second edition, appendix C).
    pub const PDF: Self = Self { bytes: 127, escaped: usize::MAX };
    /// A PostScript name (PostScript Language Reference, third edition, appendix B, table B.1) that
    /// a `%%CMYKCustomColor` comment holds too: a line of at most 255 characters (Document
    /// Structuring Conventions, version 3.0, section 3), 19 of them the comment's keyword, 28 the
    /// ink's CMYK values and 2 the parentheses.
    pub const POSTSCRIPT: Self = Self { bytes: 127, escaped: 206 };

    /// Whether `name` is within the limit.
    pub fn fits(self, name: &str) -> bool {
        self.cut(name).len() == name.len()
    }

    /// `name` cut to the limit, between two characters.
    pub fn cut(self, name: &str) -> &str {
        let mut escaped = 0usize;
        for (at, c) in name.char_indices() {
            escaped = escaped.saturating_add(match c {
                '(' | ')' | '\\' => 2,
                ' '..='~' => 1,
                _ => 4 * c.len_utf8(),
            });
            if at + c.len_utf8() > self.bytes || escaped > self.escaped {
                return name.get(..at).unwrap_or(name);
            }
        }
        name
    }

    /// The names of `inks` that are past the limit → unique names within it. Such a name is cut, and
    /// numbered when another ink has the cut name; the names within the limit are left to their inks.
    pub fn shortened<'a>(self, inks: impl Iterator<Item = &'a str>) -> HashMap<&'a str, String> {
        let (short, long): (Vec<&str>, Vec<&str>) = inks.partition(|n| self.fits(n));
        let mut taken: HashSet<String> = short.into_iter().map(str::to_string).collect();
        let numbered = Self { bytes: self.bytes.saturating_sub(NUMBER_ROOM), escaped: self.escaped.saturating_sub(NUMBER_ROOM) };
        // The next number to try for each base.
        let mut numbers: HashMap<&str, usize> = HashMap::new();
        let mut names = HashMap::with_capacity(long.len());
        for name in long {
            if names.contains_key(name) {
                continue;
            }
            let mut written = self.cut(name).to_string();
            let base = numbered.cut(name);
            while !taken.insert(written.clone()) {
                let n = numbers.entry(base).or_insert(2);
                written = format!("{base} {n}");
                *n += 1;
            }
            names.insert(name, written);
        }
        names
    }

    /// The warnings of [`ShortenedNames::warnings`] for `inks`, each ink's own name with its shortened one.
    pub fn warnings<'a, S: AsRef<str>>(self, inks: impl Iterator<Item = (&'a str, S)>, format: &str) -> Vec<String> {
        shortened_name_warnings(inks, format, |name| {
            if name.len() > self.bytes { format!("{format}'s {} bytes", self.bytes) } else { format!("a line of {format}'s header comments holds") }
        })
    }

    /// Whether `name` has a length that a name of [`Self::shortened`] can have.
    pub fn may_be_shortened(self, name: &str) -> bool {
        // The shortest numbered name ends before a character of the most length, and adds " 2".
        let below_shortest = |most: usize, character: usize| most.saturating_sub(NUMBER_ROOM + character - 2);
        let cut_by = |limit: Self| !limit.fits(name);
        let bytes = Self { bytes: below_shortest(self.bytes, 4), escaped: usize::MAX };
        let escaped = Self { bytes: usize::MAX, escaped: below_shortest(self.escaped, 16) };
        self.fits(name) && (cut_by(bytes) || cut_by(escaped))
    }
}

/// Bytes a shortened name leaves for the number that tells it from the others.
const NUMBER_ROOM: usize = 12;
/// The most shortened names listed one by one in a file's warnings.
const MAX_LISTED: usize = 20;
/// The most bytes of the end of an ink's own name in those warnings.
const ENDING: usize = 24;

/// The names of the spot swatches of `doc` with a color, tints of other swatches included. The header
/// of a file's editing data lists the same swatches in the same order, so that a reader works out the
/// same shortened names from it.
pub fn ink_names(doc: &Document) -> impl Iterator<Item = &str> {
    doc.swatches_iter().filter(|s| s.spot && s.paint.color().is_some()).map(|s| s.name.as_str())
}

/// The shortened names of the spot inks of a document in one kind of file.
pub struct ShortenedNames<'a> {
    doc: &'a Document,
    limit: NameLimit,
    /// Made for the first name past the limit that is asked for.
    names: OnceCell<HashMap<&'a str, String>>,
}

impl<'a> ShortenedNames<'a> {
    pub fn new(doc: &'a Document, limit: NameLimit) -> Self {
        Self { doc, limit, names: OnceCell::new() }
    }

    /// The name spot swatch `name` is written under when its own is past the limit; `None` when it is
    /// within it.
    pub fn get(&self, name: &str) -> Option<String> {
        if self.limit.fits(name) {
            return None;
        }
        let names = self.names.get_or_init(|| self.limit.shortened(ink_names(self.doc)));
        Some(names.get(name).cloned().unwrap_or_else(|| self.limit.cut(name).to_string()))
    }

    /// A warning for each of the spot inks `names` that is written under a shortened name in a
    /// `format` file, with the end of its own name, which the shortened one lacks; past
    /// [`MAX_LISTED`] of them, one for the rest.
    pub fn warnings<'n>(&self, names: impl Iterator<Item = &'n str>, format: &str) -> Vec<String> {
        self.limit.warnings(names.filter_map(|n| Some((n, self.get(n)?))), format)
    }
}

/// List up to 20 shortened ink names with the ends of their full names and count any remaining ones.
pub fn shortened_name_warnings<'a, S: AsRef<str>>(
    mut names: impl Iterator<Item = (&'a str, S)>,
    format: &str,
    limit: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut warnings: Vec<String> = names
        .by_ref()
        .take(MAX_LISTED)
        .map(|(name, short)| {
            let end = name.get(name.ceil_char_boundary(name.len().saturating_sub(ENDING))..).unwrap_or(name);
            let (limit, short) = (limit(name), short.as_ref());
            format!("the spot ink name ending in `{end}` is longer than {limit} and is shortened to `{short}`")
        })
        .collect();
    let more = names.count();
    if more > 0 {
        warnings.push(format!("{more} more spot inks have names too long for {format}, which are shortened"));
    }
    warnings
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint, Swatch};

    use super::*;

    /// A document whose swatches are the spot inks `names`.
    fn doc(names: &[String]) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let paint = Paint::solid(Color::cmyk(0.0, 0.2, 0.8, 0.1));
        *d.swatches = names.iter().map(|n| Swatch { name: n.clone(), paint: paint.clone(), global: true, spot: true }).collect();
        d
    }

    /// The names that the inks `names` are written under within `limit`.
    fn written(names: &[String], limit: NameLimit) -> Vec<String> {
        let d = doc(names);
        let shortened = ShortenedNames::new(&d, limit);
        names.iter().map(|n| shortened.get(n).unwrap_or_else(|| n.clone())).collect()
    }

    #[test]
    fn long_names_are_cut_between_characters_and_told_apart() {
        let stem = "v".repeat(127);
        // Two bytes a character: the 127th byte is inside the 64th.
        let names = [format!("{stem}A"), "é".repeat(70), format!("{stem}B"), stem.clone(), format!("{stem}A")];
        let base = "v".repeat(115);
        // The ink named `stem` keeps its name, though it comes after the long ones. In PostScript
        // each byte of an accented letter takes four of the 206 characters.
        for (limit, accents) in [(NameLimit::PDF, 63), (NameLimit::POSTSCRIPT, 25)] {
            let expected = [format!("{base} 2"), "é".repeat(accents), format!("{base} 3"), stem.clone(), format!("{base} 2")];
            assert_eq!(written(&names, limit), expected, "{limit:?}");
        }
    }

    #[test]
    fn numbered_names_pass_the_names_of_other_inks() {
        let stem = "v".repeat(127);
        let base = "v".repeat(115);
        let names = [format!("{stem}A"), format!("{stem}B"), format!("{base} 2")];
        assert_eq!(written(&names, NameLimit::PDF), [stem, format!("{base} 3"), format!("{base} 2")]);
    }

    /// Names that PostScript escapes are shortened though they are within its bytes, and one more
    /// character is past what a line holds.
    #[test]
    fn names_within_the_bytes_are_cut_to_the_characters_of_their_string() {
        let accents = "é".repeat(30);
        let names = [format!("{accents}A"), format!("{accents}B"), "(".repeat(104), "(".repeat(103)];
        assert_eq!(written(&names, NameLimit::PDF), names);
        let numbered = format!("{} 2", "é".repeat(24));
        assert_eq!(written(&names, NameLimit::POSTSCRIPT), ["é".repeat(25), numbered, format!("{} 2", "(".repeat(97)), "(".repeat(103)]);
    }

    #[test]
    fn may_be_shortened_accepts_generated_lengths() {
        for limit in [NameLimit::PDF, NameLimit::POSTSCRIPT] {
            for character in ["v", "(", "é", "界", "😀"] {
                for lead in 0..5 {
                    let stem = format!("{}{}", "v".repeat(lead), character.repeat(127));
                    let names = [format!("{stem}A"), format!("{stem}B")];
                    let shortened = limit.shortened(names.iter().map(String::as_str));
                    assert_eq!(shortened.len(), names.len());
                    for name in shortened.values() {
                        assert!(limit.may_be_shortened(name), "{limit:?}: {name:?}");
                    }
                }
            }
            assert!(!limit.may_be_shortened(&"v".repeat(128)));
            assert!(!limit.may_be_shortened(&"v".repeat(20)));
        }
        let accents = "é".repeat(24);
        assert!(NameLimit::POSTSCRIPT.may_be_shortened(&accents) && !NameLimit::PDF.may_be_shortened(&accents));

        let small = NameLimit { bytes: 2, escaped: 4 };
        assert!(small.may_be_shortened("(("));
        assert!(!small.may_be_shortened(""));
        assert!(!small.may_be_shortened("abc"));
        assert!(!small.may_be_shortened("é"));
    }

    #[test]
    fn warnings_list_the_first_shortened_names_and_count_the_rest() {
        let names: Vec<String> = (0..22).map(|i| format!("{i:02}{}", "v".repeat(126))).collect();
        let d = doc(&names);
        let warnings = ShortenedNames::new(&d, NameLimit::PDF).warnings(names.iter().map(String::as_str), "PDF");
        assert_eq!(warnings.len(), 21, "{warnings:?}");
        assert!(warnings[0].contains(&format!("PDF's 127 bytes and is shortened to `00{}`", "v".repeat(125))), "{}", warnings[0]);
        assert_eq!(warnings[20], "2 more spot inks have names too long for PDF, which are shortened");
    }

    /// Names that start alike are told apart by their ends, which start between two characters.
    #[test]
    fn warnings_give_the_end_of_an_inks_own_name() {
        let stem = "é".repeat(60);
        let names = [format!("{stem}A"), format!("{stem}B"), "Gold".to_string()];
        let d = doc(&names);
        let warnings = ShortenedNames::new(&d, NameLimit::POSTSCRIPT).warnings(names.iter().map(String::as_str), "PostScript");
        let start = |last: &str| format!("the spot ink name ending in `{}{last}` is longer than a line of PostScript's header", "é".repeat(11));
        assert_eq!(warnings.len(), 2, "a name that fits has none: {warnings:?}");
        assert!(warnings[0].starts_with(&start("A")) && warnings[1].starts_with(&start("B")), "{warnings:?}");
    }
}
