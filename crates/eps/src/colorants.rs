//! The names PostScript pages give spot inks: every place a file names an ink (its color spaces, a
//! page device request, a halftone dictionary, the header comments) takes the name from here.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use vectorcraft_doc::Document;

use crate::print::HALFTONE_KEYS;

/// The most bytes in a PostScript name (PostScript Language Reference, third edition, appendix B,
/// table B.1).
pub(crate) const MAX_NAME: usize = 127;
/// Bytes a shortened name leaves for the number that tells it from the others.
const NUMBER_ROOM: usize = 12;
/// The most shortened names listed one by one in a page's warnings.
const MAX_LISTED: usize = 20;
/// The most bytes of the end of an ink's own name in those warnings.
const ENDING: usize = 24;

/// The colorant names of the spot swatches of a document.
pub(crate) struct Colorants<'a> {
    doc: &'a Document,
    /// The spot swatches' names longer than [`MAX_NAME`] → the names they are written under, made
    /// for the first one asked for.
    shortened: OnceCell<HashMap<&'a str, String>>,
}

impl<'a> Colorants<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Self { doc, shortened: OnceCell::new() }
    }

    /// The colorant name spot swatch `name` is written under: its own name, except that `All`
    /// (every plate in PostScript) and `None` (no plate) become `All Spot` and `None Spot`,
    /// numbered `All Spot 2`, `All Spot 3`, … past the names of the document's spot swatches. On a
    /// page that the output device separates (`in_rip`) the names in [`HALFTONE_KEYS`] change the
    /// same way. A name longer than [`MAX_NAME`] is cut to it, and numbered when another ink has
    /// the cut name: the name is the same on every page of the document.
    pub fn name(&self, name: &str, in_rip: bool) -> String {
        if name.len() > MAX_NAME {
            return self.shortened().get(name).cloned().unwrap_or_else(|| cut(name, MAX_NAME).to_string());
        }
        if name != "All" && name != "None" && !(in_rip && HALFTONE_KEYS.contains(&name)) {
            return name.to_string();
        }
        let taken = |c: &str| self.doc.swatches_iter().any(|s| s.spot && s.name == c);
        let mut colorant = format!("{name} Spot");
        let mut n = 2;
        while taken(&colorant) {
            colorant = format!("{name} Spot {n}");
            n += 1;
        }
        colorant
    }

    fn shortened(&self) -> &HashMap<&'a str, String> {
        self.shortened.get_or_init(|| shortened_names(ink_names(self.doc)))
    }

    /// A warning for each of the spot inks `names` that is written under a shortened name, with the
    /// end of its own name, which the shortened one lacks; past [`MAX_LISTED`] of them, one for the
    /// rest.
    pub fn shortened_warnings<'n>(&self, names: impl Iterator<Item = &'n str>) -> Vec<String> {
        let long: Vec<&str> = names.filter(|n| n.len() > MAX_NAME).collect();
        let mut warnings: Vec<String> = long
            .iter()
            .take(MAX_LISTED)
            .map(|&n| {
                let end = n.get(n.ceil_char_boundary(n.len().saturating_sub(ENDING))..).unwrap_or(n);
                let short = self.name(n, false);
                format!("the spot ink name ending in `{end}` is longer than PostScript's {MAX_NAME} bytes and is shortened to `{short}`")
            })
            .collect();
        let more = long.len().saturating_sub(MAX_LISTED);
        if more > 0 {
            warnings.push(format!("{more} more spot inks have names longer than PostScript's {MAX_NAME} bytes, which are shortened"));
        }
        warnings
    }
}

/// The names of the spot swatches of `doc` with a color, tints of other swatches included. The header
/// of the editing data lists the same swatches in the same order, so that a reader works out the
/// same shortened names from it.
pub(crate) fn ink_names(doc: &Document) -> impl Iterator<Item = &str> {
    doc.swatches_iter().filter(|s| s.spot && s.paint.color().is_some()).map(|s| s.name.as_str())
}

/// Map long spot ink names to unique PostScript names, reserving names that already fit.
pub(crate) fn shortened_names<'a>(inks: impl Iterator<Item = &'a str>) -> HashMap<&'a str, String> {
    let (long, short): (Vec<&str>, Vec<&str>) = inks.partition(|n| n.len() > MAX_NAME);
    let mut taken: HashSet<String> = short.into_iter().map(str::to_string).collect();
    // The next number to try for each base.
    let mut numbers: HashMap<&str, usize> = HashMap::new();
    let mut names = HashMap::with_capacity(long.len());
    for name in long {
        if names.contains_key(name) {
            continue;
        }
        let mut colorant = cut(name, MAX_NAME).to_string();
        let base = cut(name, MAX_NAME - NUMBER_ROOM);
        while !taken.insert(colorant.clone()) {
            let n = numbers.entry(base).or_insert(2);
            colorant = format!("{base} {n}");
            *n += 1;
        }
        names.insert(name, colorant);
    }
    names
}

/// Returns whether `name` has a byte length that [`shortened_names`] can produce.
pub(crate) fn may_be_shortened(name: &str) -> bool {
    // The shortest numbered name loses three bytes at the character boundary and adds " 2".
    (MAX_NAME - NUMBER_ROOM - 1..=MAX_NAME).contains(&name.len())
}

/// `name` cut to at most `max` bytes, between two characters.
fn cut(name: &str, max: usize) -> &str {
    name.get(..name.floor_char_boundary(max)).unwrap_or(name)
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

    #[test]
    fn long_names_are_cut_between_characters_and_told_apart() {
        let stem = "v".repeat(127);
        // Two bytes a character: the 127th byte is inside the 64th.
        let names = [format!("{stem}A"), "é".repeat(70), format!("{stem}B"), stem.clone(), format!("{stem}A")];
        let d = doc(&names);
        let colorants = Colorants::new(&d);
        let base = "v".repeat(115);
        // The ink named `stem` keeps its name, though it comes after the long ones.
        for in_rip in [false, true] {
            let written = names.each_ref().map(|n| colorants.name(n, in_rip));
            assert_eq!(written, [format!("{base} 2"), "é".repeat(63), format!("{base} 3"), stem.clone(), format!("{base} 2")], "{in_rip}");
        }
        assert!(colorants.shortened_warnings(std::iter::once(stem.as_str())).is_empty(), "a name of 127 bytes fits");
    }

    #[test]
    fn numbered_names_pass_the_names_of_other_inks() {
        let stem = "v".repeat(127);
        let base = "v".repeat(115);
        let names = [format!("{stem}A"), format!("{stem}B"), format!("{base} 2")];
        let d = doc(&names);
        let written = names.each_ref().map(|n| Colorants::new(&d).name(n, false));
        assert_eq!(written, [stem, format!("{base} 3"), format!("{base} 2")]);
    }

    #[test]
    fn may_be_shortened_accepts_generated_lengths() {
        for character in ["v", "é", "界", "😀"] {
            let stem = character.repeat(127);
            let names = [format!("{stem}A"), format!("{stem}B")];
            let shortened = shortened_names(names.iter().map(String::as_str));
            assert_eq!(shortened.len(), names.len());
            for name in shortened.values() {
                assert!(may_be_shortened(name), "{name:?}");
            }
        }
        assert!(!may_be_shortened(&"v".repeat(128)));
        assert!(!may_be_shortened(&"v".repeat(20)));
    }

    #[test]
    fn warnings_list_the_first_shortened_names_and_count_the_rest() {
        let names: Vec<String> = (0..22).map(|i| format!("{i:02}{}", "v".repeat(126))).collect();
        let d = doc(&names);
        let warnings = Colorants::new(&d).shortened_warnings(names.iter().map(String::as_str));
        assert_eq!(warnings.len(), 21, "{warnings:?}");
        assert!(warnings[0].contains(&format!("`00{}`", "v".repeat(125))), "{}", warnings[0]);
        assert!(warnings[20].starts_with("2 more spot inks "), "{}", warnings[20]);
    }

    /// Names that start alike are told apart by their ends, which start between two characters.
    #[test]
    fn warnings_give_the_end_of_an_inks_own_name() {
        let stem = "é".repeat(70);
        let names = [format!("{stem}A"), format!("{stem}B")];
        let d = doc(&names);
        let warnings = Colorants::new(&d).shortened_warnings(names.iter().map(String::as_str));
        let end = "é".repeat(11);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains(&format!("ending in `{end}A`")) && warnings[1].contains(&format!("ending in `{end}B`")), "{warnings:?}");
    }
}
