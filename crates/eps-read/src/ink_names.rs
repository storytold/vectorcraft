//! The names that PostScript pages give spot inks with long names: the writers in `vectorcraft-eps` name
//! the inks by them, and the reader finds the full names again.

use std::collections::{HashMap, HashSet};

/// The most bytes in a PostScript name (PostScript Language Reference, third edition, appendix B,
/// table B.1).
pub const MAX_NAME: usize = 127;
/// Bytes a shortened name leaves for the number that tells it from the others.
const NUMBER_ROOM: usize = 12;

/// Map long spot ink names to unique PostScript names, reserving names that already fit.
pub fn shortened_names<'a>(inks: impl Iterator<Item = &'a str>) -> HashMap<&'a str, String> {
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
pub fn cut(name: &str, max: usize) -> &str {
    name.get(..name.floor_char_boundary(max)).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
