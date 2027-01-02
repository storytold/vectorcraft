//! A search of art that shows other art by name, as symbols and patterns do.

use std::collections::HashMap;
use std::hash::Hash;

/// Searches the art that `first` names, and the art it shows at any depth, for an object.
///
/// `kept` gives the answer that is known already for a name. For any other name, `own` searches the
/// art of that name alone: it returns true when the object is there, and otherwise it adds the names
/// of the art that this art shows to its second argument.
///
/// Returns the answer for `first` and for each other name whose answer the search found, for the
/// caller to keep. The art of each name is searched at most once, also when art shows itself, and the
/// search ends at the first art that holds the object.
pub fn search_shown<K: Copy + Eq + Hash>(
    first: K,
    kept: impl Fn(K) -> Option<bool>,
    mut own: impl FnMut(K, &mut Vec<K>) -> bool,
) -> HashMap<K, bool> {
    // The names searched so far, and those whose art shows each name.
    let mut found = HashMap::new();
    let mut shown_in: HashMap<K, Vec<K>> = HashMap::new();
    let mut holding = Vec::new();
    // The names still to search. What some art shows goes on top, also when it is listed below
    // already, so all that it shows is searched before what is listed under it.
    let mut names = vec![first];
    while let Some(outer) = names.pop() {
        if found.contains_key(&outer) {
            continue;
        }
        found.insert(outer, false);
        let mut shows = Vec::new();
        if kept(outer).unwrap_or_else(|| own(outer, &mut shows)) {
            holding.push(outer);
            break;
        }
        for inner in shows {
            shown_in.entry(inner).or_default().push(outer);
            names.push(inner);
        }
    }
    // Art that shows art that holds the object holds it too. That takes in every name with some of
    // what it shows still to search, as it led to the last one searched. The others hold none.
    while let Some(inner) = holding.pop() {
        holding.extend(shown_in.remove(&inner).unwrap_or_default());
        found.insert(inner, true);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names that the art of each name shows. "found" holds the object. "loop" and "other" show
    /// each other.
    fn shown_by(name: &str) -> &'static [&'static str] {
        match name {
            "top" => &["later", "loop", "past"],
            "loop" => &["found", "other"],
            "other" => &["loop"],
            "past" => &["bare"],
            _ => &[],
        }
    }

    #[test]
    fn a_search_answers_for_all_it_went_through_and_ends_at_the_object() {
        let mut searched = Vec::new();
        let found = search_shown(
            "top",
            |_| None,
            |name, shows| {
                searched.push(name);
                shows.extend(shown_by(name));
                name == "found"
            },
        );
        assert_eq!(searched, ["top", "past", "bare", "loop", "other", "found"]);
        let expected = [("top", true), ("past", false), ("bare", false), ("loop", true), ("other", true), ("found", true)];
        assert_eq!(found, HashMap::from(expected), "\"later\" is not searched, so it has no answer");
    }

    #[test]
    fn a_kept_answer_stands_for_the_search_of_that_art() {
        for (kept, held) in [(false, false), (true, true)] {
            let mut searched = Vec::new();
            let found = search_shown(
                "other",
                |name| (name == "loop").then_some(kept),
                |name, shows| {
                    searched.push(name);
                    shows.extend(shown_by(name));
                    false
                },
            );
            assert_eq!(searched, ["other"], "the kept answer is {kept}");
            assert_eq!(found, HashMap::from([("other", held), ("loop", kept)]));
        }
    }
}
