//! A cap on what the entities of an SVG's document type declaration expand to. The XML reader
//! replaces every `&name;` with the entity's text as it reads, with no total limit: a short file
//! that repeats a large entity in an attribute allocates far more than it holds.

use craft_svg::guard::{MAX_ENTITY_EXPANSION, entities_expand_past};

use crate::chunks::{self, Past};

/// What the references to the entities `svg` declares expand to too much for: the limit in bytes for all the
/// chunks of the drawing being imported, or of `svg` outside an import, or the free memory, past the first
/// chunk's limit. `None` when they fit, and for a file that declares none.
pub(crate) fn expansion_past(svg: &str) -> Option<Past> {
    if !entities_expand_past(svg, MAX_ENTITY_EXPANSION) {
        return None;
    }
    let is_past = |most: u64| entities_expand_past(svg, usize::try_from(most).unwrap_or(usize::MAX));
    let (most, writable) = chunks::written_for(svg, MAX_ENTITY_EXPANSION as u64);
    if is_past(most) {
        Some(Past::Limit)
    } else if writable < most && is_past(writable) {
        Some(Past::Memory)
    } else {
        None
    }
}

/// Whether the entities `svg` declares expand to too much ([`expansion_past`]).
pub(crate) fn expansion_too_large(svg: &str) -> bool {
    expansion_past(svg).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_large_entity_is_too_large_and_a_namespace_entity_is_not() {
        let big = "x".repeat(1 << 20);
        let refs = "&a;".repeat(20);
        let bomb = format!("<!DOCTYPE svg [<!ENTITY a \"{big}\">]><svg xmlns=\"http://www.w3.org/2000/svg\" id=\"{refs}\"/>");
        assert!(expansion_too_large(&bomb));
        // 20 MiB fit in two chunks, while the memory for them is free, and not in an SVG image of a drawing of one.
        #[cfg(not(target_family = "wasm"))]
        {
            use vectorcraft_doc::source::with_free;

            let in_two = |svg: &str, free: u64| with_free(Some(free), None, || chunks::with_at_least(2, || expansion_past(svg)));
            assert_eq!((in_two(&bomb, u64::MAX), in_two(&bomb, 0)), (None, Some(Past::Memory)));
            let larger = bomb.replace(&refs, &refs.repeat(2));
            assert_eq!((in_two(&larger, u64::MAX), in_two(&larger, 0)), (Some(Past::Limit), Some(Past::Limit)));
            assert_eq!(chunks::reading("<svg/>", || in_two(&bomb, u64::MAX)), Some(Past::Limit));
        }
        let nested = format!("<!DOCTYPE svg [<!ENTITY a \"{big}\"><!ENTITY b \"{}\">]><svg id=\"{}\"/>", "&a;".repeat(8), "&b;".repeat(8));
        assert!(expansion_too_large(&nested));
        let ns = "<!DOCTYPE svg [<!ENTITY ns_svg \"http://www.w3.org/2000/svg\">]><svg xmlns=\"&ns_svg;\"/>";
        assert!(!expansion_too_large(ns));
        assert!(!expansion_too_large("<svg a=\"&amp;&#10;\"/>"));
        // Many `&`s with no `;` after them expand to nothing. The guard's own tests in craft-libs
        // check that it reads them in linear time.
        let ampersands = format!("<!DOCTYPE svg [<!ENTITY a \"x\">]><svg id=\"{}\"/>", "&".repeat(1 << 20));
        assert!(!expansion_too_large(&ampersands));
    }

    #[test]
    fn declarations_in_comments_and_long_names_cannot_hide_a_large_entity() {
        let big = "x".repeat(1 << 20);
        let refs = "&a;".repeat(20);
        let commented = format!("<!DOCTYPE svg [<!-- <!ENTITY a \"x\"> --><!ENTITY a \"{big}\">]><svg id=\"{refs}\"/>");
        assert!(expansion_too_large(&commented));
        let in_value = format!("<!DOCTYPE svg [<!ENTITY c \"<!ENTITY a 'x'>\"><!ENTITY a \"{big}\">]><svg id=\"{refs}\"/>");
        assert!(expansion_too_large(&in_value));
        let long = "n".repeat(257);
        let long_name = format!("<!DOCTYPE svg [<!ENTITY {long} \"x\">]><svg id=\"&{long};\"/>");
        assert!(expansion_too_large(&long_name));
    }
}
