//! A cap on what the entities of an SVG's document type declaration expand to. The XML reader
//! replaces every `&name;` with the entity's text as it reads, with no total limit: a short file
//! that repeats a large entity in an attribute allocates far more than it holds.

use std::collections::HashMap;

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
    let (most, available) = chunks::available_for(svg, MAX_ENTITY_EXPANSION as u64);
    if is_past(most) {
        Some(Past::Limit)
    } else if available < most && is_past(available) {
        Some(Past::Memory)
    } else {
        None
    }
}

/// Whether the entities `svg` declares expand to too much ([`expansion_past`]).
pub(crate) fn expansion_too_large(svg: &str) -> bool {
    expansion_past(svg).is_some()
}

/// The longest entity name that is looked for: [`entities_expand_past`] takes an SVG with a longer one as past
/// any limit.
const MAX_NAME: usize = 256;

/// How deep entities that refer to entities are followed, as in [`entities_expand_past`].
const MAX_NESTING: u32 = 16;

/// What the references to an SVG's entities put in its XML tree, or more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Added {
    /// The tags in what they expand to.
    pub(crate) tags: u64,
    /// The attributes there.
    pub(crate) attributes: u64,
    /// The references, those in the entities included.
    pub(crate) references: u64,
    /// The bytes they expand to.
    pub(crate) bytes: u64,
}

impl Added {
    const UNLIMITED: Added = Added { tags: u64::MAX, attributes: u64::MAX, references: u64::MAX, bytes: u64::MAX };

    /// What one reference to an entity with `value` adds, without the references in it.
    fn of(value: &str) -> Self {
        let count = |of: u8| value.bytes().filter(|b| *b == of).count() as u64;
        Added { tags: count(b'<'), attributes: count(b'='), references: 1, bytes: value.len() as u64 }
    }

    fn with(self, other: Added, combine: fn(u64, u64) -> u64) -> Self {
        Added {
            tags: combine(self.tags, other.tags),
            attributes: combine(self.attributes, other.attributes),
            references: combine(self.references, other.references),
            bytes: combine(self.bytes, other.bytes),
        }
    }
}

/// What the references to the entities of `svg` add to its XML tree. A name declared more than once counts with the
/// largest of its values.
pub(crate) fn added(svg: &str) -> Added {
    let declared = declared(svg);
    if declared.is_empty() {
        return Added::default();
    }
    let mut known = HashMap::new();
    references(svg).map(|name| added_by(name, &declared, &mut known, 0)).fold(Added::default(), |all, one| all.with(one, u64::saturating_add))
}

/// What one reference to entity `name` adds, `depth` entities deep. `known` holds what is worked out so far.
fn added_by<'a>(name: &'a str, declared: &HashMap<&'a str, Vec<&'a str>>, known: &mut HashMap<&'a str, Added>, depth: u32) -> Added {
    if let Some(added) = known.get(name) {
        return *added;
    }
    let Some(values) = declared.get(name) else { return Added::default() };
    // What one that leads back to itself finds.
    known.insert(name, Added::UNLIMITED);
    if depth >= MAX_NESTING {
        return Added::UNLIMITED;
    }
    let mut most = Added::default();
    for value in values {
        let mut all = Added::of(value);
        for inner in references(value) {
            all = all.with(added_by(inner, declared, known, depth + 1), u64::saturating_add);
        }
        most = most.with(all, u64::max);
    }
    known.insert(name, most);
    most
}

/// Whether `b` is XML's white space.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// `text` without the white space it starts with.
fn trimmed(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
}

/// The values declared for each entity of `svg`, but for the characters XML itself names, which the reader doesn't
/// look up. As in [`entities_expand_past`], a comment and a CDATA section declare nothing, and neither starts in a
/// declaration or a processing instruction.
fn declared(svg: &str) -> HashMap<&str, Vec<&str>> {
    let mut found: HashMap<&str, Vec<&str>> = HashMap::new();
    // Where the scan is, and the end of the declaration or processing instruction it is in.
    let (mut at, mut end) = (0, 0);
    while let Some(start) = svg.get(at..).and_then(|rest| rest.find('<')).map(|n| at + n) {
        let rest = svg.get(start..).unwrap_or_default();
        at = start + 1;
        if start >= end {
            if let Some(len) = undeclaring(rest) {
                at = start + len;
                continue;
            }
            if rest.starts_with("<?") {
                end = start + past(rest, "?>");
            } else if rest.starts_with("<!") {
                end = start + declaration_len(rest);
            }
        }
        if let Some((name, value)) = rest.strip_prefix("<!ENTITY").and_then(entity)
            && !matches!(name, "amp" | "lt" | "gt" | "quot" | "apos")
        {
            found.entry(name).or_default().push(value);
        }
    }
    found
}

/// The bytes of `text` up to the end of the first `close`, or all of them without one.
fn past(text: &str, close: &str) -> usize {
    text.find(close).map_or(text.len(), |at| at + close.len())
}

/// The length of the comment or CDATA section that `text` starts with.
fn undeclaring(text: &str) -> Option<usize> {
    [("<!--", "-->"), ("<![CDATA[", "]]>")].into_iter().find_map(|(open, close)| text.strip_prefix(open).map(|body| open.len() + past(body, close)))
}

/// The length of the declaration that `text` starts with, up to its `>` or the `[` of a document type. The reader
/// skips some declarations to their first `>`, one in quotes included.
fn declaration_len(text: &str) -> usize {
    if ["<!ELEMENT", "<!ATTLIST", "<!NOTATION"].iter().any(|kind| text.starts_with(kind)) {
        return past(text, ">");
    }
    let mut quote = None;
    for (at, b) in text.bytes().enumerate() {
        match (quote, b) {
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'>' | b'[') => return at + 1,
            (Some(open), _) if open == b => quote = None,
            _ => {}
        }
    }
    text.len()
}

/// The length of the comment, processing instruction or declaration that `text` starts with.
pub(crate) fn markup_len(text: &str) -> Option<usize> {
    if text.starts_with("<!--") {
        undeclaring(text)
    } else if text.starts_with("<?") {
        Some(past(text, "?>"))
    } else {
        text.starts_with("<!").then(|| declaration_len(text))
    }
}

/// The name and the value in `declaration`, what follows `<!ENTITY`. `None` for an external entity.
fn entity(declaration: &str) -> Option<(&str, &str)> {
    let rest = trimmed(declaration);
    // The reader also finds a parameter entity by its name.
    let rest = rest.strip_prefix('%').map_or(rest, trimmed);
    let end = rest.bytes().take(MAX_NAME + 1).position(is_space)?;
    let (name, rest) = rest.split_at_checked(end)?;
    Some((name, quoted(trimmed(rest))?))
}

/// The text in the quotes that `text` starts with.
fn quoted(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    text.get(1..)?.split_once(quote).map(|(value, _)| value)
}

/// The names of the `&name;` references in `text`.
fn references(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('&').filter_map(|(at, _)| {
        let rest = text.get(at + 1..)?;
        let end = rest.bytes().take(MAX_NAME + 1).position(|b| matches!(b, b';' | b'&' | b'<') || is_space(b))?;
        let (name, after) = rest.split_at_checked(end)?;
        (after.starts_with(';') && !name.is_empty() && !name.starts_with('#')).then_some(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_references_add_counts_the_tags_and_attributes_of_each_entity() {
        let adds = |declarations: &str, body: &str| added(&format!("<!DOCTYPE svg [{declarations}]><svg>{body}</svg>"));
        assert_eq!(adds("", "&a;"), Added::default());
        let a = r#"<!ENTITY a "<g b='1'/>x">"#;
        let one = Added { tags: 1, attributes: 1, references: 1, bytes: 11 };
        assert_eq!([adds(a, ""), adds(a, "&a;"), adds(a, "&amp;&#38;&none;& a;")], [Added::default(), one, Added::default()]);
        // Twice in `b`, whose declaration counts as well.
        let nested = format!("{a}<!ENTITY % b '&a;&a;'>");
        assert_eq!(adds(&nested, "&b;"), Added { tags: 4, attributes: 4, references: 5, bytes: 4 * 11 + 6 });
        // The largest value counts, and one that leads back to itself has no end.
        assert_eq!(adds(&format!("<!ENTITY a \"\">{a}"), "&a;"), one);
        assert_eq!(adds(r#"<!ENTITY a "&b;"><!ENTITY b "&a;">"#, "").tags, u64::MAX);
        // Examples in a comment and a CDATA section declare nothing: only their references count.
        let example = r#"<!ENTITY a "&a;">"#;
        let three = Added { tags: 3, attributes: 3, references: 3, bytes: 33 };
        assert_eq!(adds(&format!("<!-- {example} -->{a}"), &format!("<![CDATA[{example}]]>&a;")), three);
        // A comment that starts in a value, a processing instruction or a declaration hides none after it.
        for before in [r#"<!ENTITY c "<!--">"#, "<?c <!-- ?>", "<!ATTLIST c d CDATA '<!--'>"] {
            assert_eq!(adds(&format!("{before}{a}"), "&a;"), one, "{before}");
        }
        // An external entity and one of XML's own.
        assert_eq!(adds(r#"<!ENTITY a SYSTEM "a.svg"><!ENTITY lt "&#38;#60;">"#, "&a;&lt;"), Added::default());
    }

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
