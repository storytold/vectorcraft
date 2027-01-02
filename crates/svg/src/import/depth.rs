//! How deep an SVG's elements nest, found in the XML before usvg runs: usvg converts the tree by
//! recursion, a few stack frames an element, so a file nested deeply enough overflows the stack
//! (an abort, not an error). Such a file is refused: its nesting can't be merged before usvg has
//! read it, and usvg is what can't read it.
//!
//! What counts is the tree usvg walks, not the XML alone: a `<use>` holds a copy of what it
//! refers to, and a clip path, mask, pattern, marker or filter is converted where it is used
//! (`clip-path: url(#a)` on an element of a clip path makes a chain as deep as there are clip
//! paths). So each element's depth is the deepest of what it holds and what it refers to
//! ([`nesting`]).
//!
//! An SVG image (`<image>` of SVG data or an SVG file) is read while the SVG showing it is, on
//! the same stack: the depths of the SVGs around it are added to its own, and an image past the
//! cap is left out (`files`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use craft_svg::tree::usvg::roxmltree;

use super::budget::{XLINK_NS, is_part, svg_name};
use super::css::XNode;
use super::{SVG_NS, nesting, scan};

/// The deepest an SVG's elements may nest, references followed. Far beyond what drawing apps
/// write, and deeper than a document's objects may nest ([`vectorcraft_doc::MAX_DEPTH`]: wrappers
/// that hold one object aren't kept, and what is still deeper is merged into the group around
/// it). usvg uses about 15 kB of stack for each level: the importer runs on a thread with 16 MB
/// ([`vectorcraft_text::with_deep_stack`]), except on the web, where there is the one
/// stack: [`WEB_DEPTH`] there.
pub const MAX_ELEMENT_DEPTH: usize = if cfg!(target_arch = "wasm32") { WEB_DEPTH } else { 256 };

/// The stack of the web build: rustc links `wasm32-unknown-unknown` with
/// `-z stack-size=1048576` (`rustc --print link-args` shows it), and the web app gives the linker
/// no arguments of its own (`apps/vectorcraft-web`: `Trunk.toml`, `index.html`, no rustflags).
const WEB_STACK: usize = 1 << 20;

/// The stack usvg uses for each level of elements: about 70 levels overflowed the 1 MB main
/// thread of Windows. Measured natively, never in a browser.
const LEVEL_STACK: usize = 15 << 10;

/// The deepest elements may nest on the web: half its stack at usvg's cost a level, the other
/// half left for what is on the stack when a file is opened and for the cost being a native
/// measure. 1,048,576 / (2 × 15,360) = 34.
const WEB_DEPTH: usize = WEB_STACK / (2 * LEVEL_STACK);

/// The ids of the `url(#id)` references in a property value, as usvg reads them: one in quotes goes
/// up to the closing quote, a `)` in it included, and any other up to a space or `)`. A `filter`
/// may have spaces before its `(`. Only spaces may come before the `)` that closes it: usvg reads
/// nothing from there on otherwise.
pub(super) fn urls(value: &str) -> impl Iterator<Item = &str> {
    let mut left = value;
    std::iter::from_fn(move || {
        loop {
            left = left.split_once("url")?.1.trim_start();
            let Some(inside) = left.strip_prefix('(') else { continue };
            left = inside.trim_start();
            let quote = left.chars().next().filter(|c| matches!(c, '"' | '\''));
            if let Some(quoted) = quote.and_then(|q| left.strip_prefix(q)) {
                left = quoted.trim_start();
            }
            let Some(named) = left.strip_prefix('#') else { continue };
            let (id, rest) = match quote {
                Some(q) => named.split_once(q).map(|(id, rest)| (id.trim_end(), rest)),
                None => named.find([' ', ')']).map(|at| named.split_at(at)),
            }?;
            left = rest.trim_start().strip_prefix(')')?;
            if !id.is_empty() {
                return Some(id);
            }
        }
    })
}

/// The elements the ids of an SVG name in usvg, for every link but that of a `<use>`: it looks them up
/// in the tree it made, where the last element it kept with an id is the one the id names. (A `<use>`
/// shows the first element of the XML with the id: `budget`.)
pub(super) fn by_id<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> HashMap<&'a str, XNode<'a, 'i>> {
    kept(xml).filter_map(|n| Some((kept_id(n)?, n))).collect()
}

/// The elements of `xml` that usvg keeps with their ids, in document order. It skips the elements it
/// doesn't read and a `<style>`, each with all it holds. Of what a `<text>` holds it keeps only the
/// spans, and of a `<use>` only what it shows, without the ids. The spans of a text a `<use>` shows
/// do keep theirs and are left out here: usvg converts nothing for a link to a span, so a file can
/// only come out deeper for it.
fn kept<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    // Each with whether it is in a text.
    let mut todo = vec![(xml.root_element(), false)];
    std::iter::from_fn(move || {
        let (n, in_text) = todo.pop()?;
        let name = svg_name(n);
        let (is_text, is_tref) = (name == Some("text"), name == Some("tref"));
        if in_text || is_text {
            let span = |c: &XNode| match svg_name(*c) {
                Some("a" | "tspan" | "tref") => !is_tref,
                Some("textPath") => is_text,
                _ => false,
            };
            todo.extend(n.children().rev().filter(span).map(|c| (c, true)));
        } else if name != Some("use") {
            todo.extend(n.children().rev().filter(is_part).map(|c| (c, false)));
        }
        Some(n)
    })
}

/// The id usvg keeps for element `n`: the first of an `id` and an `xml:id`, and none in a namespace
/// it doesn't read.
fn kept_id<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    let read = |ns: Option<&str>| matches!(ns, None | Some(SVG_NS | XLINK_NS | roxmltree::NS_XML_URI));
    n.attributes().find(|a| a.name() == "id" && read(a.namespace())).map(|a| a.value())
}

/// What one pass over the XML text `svg` finds before any XML reader: whether its elements nest
/// deeper than [`MAX_ELEMENT_DEPTH`] (roxmltree, ours and usvg's, reads elements by recursion
/// too), and the text the prepass searches for its markers, with the data URLs in its elements'
/// attribute values left out. An embedded picture is one and is most of the text when there is: with
/// a 1 MB picture, each of the prepass's dozen substring searches was a pass over a megabyte, and
/// no tag, attribute name, selector or CSS declaration can be inside a data URL.
pub(crate) struct Prescan<'s> {
    pub too_deep: bool,
    /// `svg` with each data URL in an element's attribute values left out: a `data:` value's
    /// quotes kept, a `url(…)`'s parentheses and quotes. Borrowed when there is none.
    pub markers: Cow<'s, str>,
}

/// [`Prescan::too_deep`] of `svg` alone (a linked file, a filter's definitions).
pub(crate) fn xml_too_deep(svg: &str) -> bool {
    prescan(svg).too_deep
}

/// Whether import refuses `svg`, an exported file, because its elements nest too deep, references
/// followed.
pub(crate) fn refused_as_too_deep(svg: &str) -> bool {
    xml_too_deep(svg) || super::parse(svg).is_ok_and(|xml| height(&xml, MAX_ELEMENT_DEPTH).is_none())
}

/// Do the elements of the XML text `svg` nest deeper than `most`? See [`prescan_with`].
pub(super) fn xml_deeper_than(svg: &str, most: usize) -> bool {
    prescan_with(svg, most).too_deep
}

/// [`prescan_with`] against [`MAX_ELEMENT_DEPTH`].
pub(crate) fn prescan(svg: &str) -> Prescan<'_> {
    prescan_with(svg, MAX_ELEMENT_DEPTH)
}

/// How deep the elements read so far nest.
#[derive(Default)]
struct Nested {
    /// The elements open now.
    now: usize,
    deepest: usize,
}

impl Nested {
    /// A start tag, of an element that ends with it when `empty`.
    fn open(&mut self, empty: bool) {
        self.deepest = self.deepest.max(self.now + 1);
        self.now += usize::from(!empty);
    }

    /// An end tag.
    fn close(&mut self) {
        self.now = self.now.saturating_sub(1);
    }
}

/// Past the first `what` in `b` at or after `from`; the end of `b` when there is none.
fn past(b: &[u8], from: usize, what: &[u8]) -> usize {
    let found = b.get(from..).and_then(|rest| match what {
        // The closing quote of an attribute value: most are a few bytes away.
        [one] => memchr::memchr(*one, rest),
        _ => memchr::memmem::find(rest, what),
    });
    let end = found.map_or(b.len(), |at| from + at + what.len());
    scan::count(end.saturating_sub(from));
    end
}

/// The text of `b` from `from` up to the next `<`, and where that is; all that is left of `b` when
/// there is none.
fn up_to_tag(b: &[u8], from: usize) -> (&[u8], Option<usize>) {
    let left = b.get(from..).unwrap_or_default();
    let tag = memchr::memchr(b'<', left);
    (left.get(..tag.unwrap_or(left.len())).unwrap_or_default(), tag.map(|at| from + at))
}

/// Past the comment, character data or instruction that starts at `at`, whose text holds no markup;
/// `None` when none does.
fn past_unread(b: &[u8], at: usize) -> Option<usize> {
    const UNREAD: [(&[u8], &[u8]); 3] = [(b"<!--", b"-->"), (b"<![CDATA[", b"]]>"), (b"<?", b"?>")];
    let rest = b.get(at..)?;
    let (open, close) = UNREAD.iter().find(|(open, _)| rest.starts_with(open))?;
    Some(past(b, at + open.len(), close))
}

/// Past the `>` of the tag that starts at `at`, and whether the tag closes itself. A `>` in a quoted
/// value ends nothing.
fn past_tag(b: &[u8], at: usize) -> (usize, bool) {
    let mut i = at;
    while let Some(&c) = b.get(i) {
        i = match c {
            b'"' | b'\'' => past(b, i + 1, &[c]),
            b'>' => return (i + 1, b.get(i.wrapping_sub(1)) == Some(&b'/')),
            _ => i + 1,
        };
    }
    (b.len(), false)
}

/// What the entities of a document type hold.
#[derive(Default)]
struct Entities<'s> {
    /// The names declared or referred to.
    names: scan::Names<'s>,
    /// The entity of each name, by the name's number.
    named: HashMap<usize, Entity>,
}

/// An entity of a document type, by its name.
#[derive(Default)]
struct Entity {
    declared: bool,
    /// How deep the elements of its value nest, and once [`Entities::follow_references`] has run the
    /// deepest of the values it leads to. [`Entity::OPEN`] when one of them leaves an element open.
    deepest: usize,
    /// The entities whose values refer to it, each once.
    referrers: Vec<usize>,
}

impl Entity {
    /// Past any depth: the XML reader nests what follows a reference to an entity that leaves an
    /// element open in that element, so each reference nests the rest one deeper.
    const OPEN: usize = usize::MAX;
}

impl<'s> Entities<'s> {
    /// Adds a quoted value of the document type. `before` is the text before its opening quote, back
    /// to the start of its declaration or the quoted value before it.
    fn add(&mut self, before: &'s [u8], value: &'s [u8]) {
        let mut refers_to = vec![];
        let nested = measure_entity(value, |text| refers_to.extend(references(text)));
        // XML reads the first of the declarations of a name.
        let Some(name) = entity_name(before) else { return };
        let number = self.names.number(name);
        let entity = self.entity(number);
        if std::mem::replace(&mut entity.declared, true) {
            return;
        }
        entity.deepest = if nested.now > 0 { Entity::OPEN } else { nested.deepest };
        for to in refers_to {
            let to = self.names.number(to);
            let referrers = &mut self.entity(to).referrers;
            // A value's references are added together, so an entity added before is the last.
            if referrers.last() != Some(&number) {
                referrers.push(number);
            }
        }
    }

    /// The entity whose name has number `number`.
    fn entity(&mut self, number: usize) -> &mut Entity {
        self.named.entry(number).or_default()
    }

    /// Gives each entity the depth of the deepest value it leads to, by way of others too. For when
    /// every value is added.
    fn follow_references(&mut self) {
        let mut holding: Vec<(usize, usize)> =
            self.named.iter().filter(|(_, entity)| entity.deepest > 0).map(|(number, entity)| (entity.deepest, *number)).collect();
        // The deepest first: what leads to one has its depth then, and is not gone through again.
        holding.sort_unstable();
        while let Some((deepest, number)) = holding.pop() {
            let mut todo = vec![number];
            while let Some(number) = todo.pop() {
                for by in std::mem::take(&mut self.entity(number).referrers) {
                    let entity = self.entity(by);
                    entity.deepest = entity.deepest.max(deepest);
                    todo.push(by);
                }
            }
        }
    }

    /// The deepest value that `text`, between two tags, leads to.
    fn deepest_in(&self, text: &[u8]) -> usize {
        if self.named.is_empty() {
            return 0;
        }
        let named = |name| self.names.known(name).and_then(|number| self.named.get(&number));
        references(text).filter_map(named).map(|entity| entity.deepest).max().unwrap_or(0)
    }
}

/// The name of the entity declared with a value whose opening quote comes right after `before`;
/// `None` when the value is no entity's text but where to find it (`SYSTEM`, `PUBLIC`), which the
/// XML reader doesn't follow.
fn entity_name(before: &[u8]) -> Option<&[u8]> {
    scan::count(before.len());
    let mut words = before.rsplit(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
    let name = words.next()?;
    let start = words.next().filter(|word| *word != b"%").or_else(|| words.next())?;
    start.ends_with(b"<!ENTITY").then_some(name)
}

/// The names of the entities `text` refers to, without the five XML has itself: the XML reader
/// reads those as characters, whatever a file declares.
fn references(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    // Each part after a `&`: a name, a `;` and what follows.
    let names = text.split(|c| *c == b'&').skip(1).filter_map(|part| part.get(..part.iter().position(|c| *c == b';')?));
    names.filter(|name| ![b"amp".as_slice(), b"lt", b"gt", b"quot", b"apos"].contains(name))
}

/// Past the document type that starts at `at`, read as roxmltree reads it. Each quoted value its
/// internal subset (`[` … `]`) declares is given to `declared`: where the text before its opening quote
/// is, from the start of its declaration or the end of the value before it, so that no text is given
/// twice, then where the value and its closing quote are. What a quoted value, a comment or an
/// instruction holds ends nothing, and an element, attribute list or notation declaration ends at its
/// first `>`, one in quotes included.
fn past_doctype(b: &[u8], at: usize, mut declared: impl FnMut(Range<usize>, Range<usize>)) -> usize {
    let skipped = |rest: &[u8]| [b"<!ELEMENT".as_slice(), b"<!ATTLIST", b"<!NOTATION"].iter().any(|kind| rest.starts_with(kind));
    let mut subset = false;
    let mut declaration = at;
    let mut i = at;
    while let Some(&c) = b.get(i) {
        i = match c {
            b'"' | b'\'' => {
                let end = past(b, i + 1, &[c]);
                if subset {
                    declared(declaration..i, i + 1..end);
                }
                declaration = end;
                end
            }
            b'<' if subset => match past_unread(b, i) {
                Some(end) => end,
                None if b.get(i..).is_some_and(skipped) => past(b, i, b">"),
                None => {
                    declaration = i;
                    i + 1
                }
            },
            b'[' => {
                subset = true;
                i + 1
            }
            b']' => {
                subset = false;
                i + 1
            }
            b'>' if !subset => {
                i += 1;
                break;
            }
            _ => i + 1,
        };
    }
    scan::count(i.saturating_sub(at));
    i
}

/// A document type declaration, as [`document_type`] reads it.
#[derive(Debug, PartialEq)]
pub struct DocumentType<'s> {
    /// How many bytes it takes: all of the text when nothing ends it.
    pub len: usize,
    /// The name and the value, as written, of each general entity it declares with a quoted value.
    pub entities: Vec<(&'s str, &'s str)>,
}

/// The document type declaration `text` starts with, `None` when it starts with none. Brackets,
/// `>` and declarations in quoted values, comments and instructions are text.
pub fn document_type(text: &str) -> Option<DocumentType<'_>> {
    if !text.starts_with("<!DOCTYPE") {
        return None;
    }
    let mut entities = vec![];
    let len = past_doctype(text.as_bytes(), 0, |declaration, value| {
        // Before the value is the name alone: a parameter entity has a `%` there, an external one a keyword.
        let name = text.get(declaration).and_then(|d| d.strip_prefix("<!ENTITY")).map(|d| d.trim_matches(|c: char| c.is_ascii_whitespace()));
        let name = name.filter(|name| !name.is_empty() && !name.contains(|c: char| c.is_ascii_whitespace() || c == '%'));
        entities.extend(name.zip(text.get(value).and_then(|v| v.strip_suffix(['"', '\'']))));
    });
    Some(DocumentType { len, entities })
}

/// Where `svg` has the quoted values of its document type that stand in double quotes, in order, each
/// with its closing quote. Markup written there can't use that quote.
pub(super) fn in_double_quotes(svg: &str) -> Vec<Range<usize>> {
    let b = svg.as_bytes();
    let mut found = vec![];
    let mut from = 0;
    while let Some(at) = up_to_tag(b, from).1 {
        if let Some(end) = past_unread(b, at) {
            from = end;
            continue;
        }
        if b.get(at..).is_some_and(|rest| rest.starts_with(b"<!DOCTYPE")) {
            past_doctype(b, at, |_, value| {
                if value.start.checked_sub(1).and_then(|quote| b.get(quote)) == Some(&b'"') {
                    found.push(value);
                }
            });
        }
        break;
    }
    found
}

/// How many bytes the tag `text` starts with takes, all of it when nothing ends the tag, and
/// whether the tag closes itself. A `>` in a quoted value ends nothing.
pub fn tag_len(text: &str) -> (usize, bool) {
    past_tag(text.as_bytes(), 0)
}

/// How deep the markup in the entity value `value` nests, and the elements it leaves open. `text` is
/// given each text outside the markup.
fn measure_entity<'s>(value: &'s [u8], mut text: impl FnMut(&'s [u8])) -> Nested {
    let mut nested = Nested::default();
    let mut i = 0;
    loop {
        let (before, tag) = up_to_tag(value, i);
        text(before);
        let Some(at) = tag else { break };
        let rest = value.get(at..).unwrap_or_default();
        i = if let Some(end) = past_unread(value, at) {
            end
        } else if rest.starts_with(b"<!") {
            // Nothing XML has here.
            at + 2
        } else if rest.starts_with(b"</") {
            nested.close();
            past_tag(value, at).0
        } else {
            let (end, empty) = past_tag(value, at);
            nested.open(empty);
            end
        };
    }
    nested
}

/// The one pass, with elements allowed to nest `most` deep: tags are counted as the text has
/// them; markup in the values of the entities the text leads to counts ten times (how deep entities
/// may refer to one another), on top of the deepest element. That holds while each value ends the
/// elements it starts, as XML asks of it (<https://www.w3.org/TR/xml/#wf-entities>), so a file that
/// uses an entity that doesn't is too deep at any depth. Past the cap the pass stops, and the
/// markers are the whole text.
fn prescan_with(svg: &str, most: usize) -> Prescan<'_> {
    let b = svg.as_bytes();
    // The `data:` attribute values seen: each from past its opening quote to its closing quote.
    let mut data_values: Vec<(usize, usize)> = vec![];
    let is = |at: usize, what: &[u8]| b.get(at..at + what.len()).is_some_and(|v| v.eq_ignore_ascii_case(what));
    // The first `what` or `quote` at or after `at`: a data URL's end, or its value's.
    let next = |at: usize, what: u8, quote: u8| b.get(at..).and_then(|rest| rest.iter().position(|c| *c == what || *c == quote)).map(|n| at + n);
    // [`past_tag`] for an element's start tag. Its `data:` values are noted, and in its other values
    // (a `style`, a `fill`) the data URL of each `url(…)`, up to its closing quote or `)`: what
    // follows it, `display:none` say, stays. Where a URL's end is unclear, less is left out, never
    // more. The document type's quoted values are entities, whose markup becomes elements, so none
    // of them is noted.
    let mut tag_end = |from: usize| {
        let mut quote = None;
        let mut i = from;
        while let Some(&c) = b.get(i) {
            match quote {
                None if c == b'"' || c == b'\'' => {
                    quote = Some(c);
                    // A `data:` value: one search for its closing quote, not a step a byte.
                    if is(i + 1, b"data:") {
                        let Some(end) = next(i + 1, c, c) else { return (b.len(), false) };
                        data_values.push((i + 1, end));
                        i = end;
                        continue;
                    }
                }
                None if c == b'>' => return (i + 1, b.get(i.wrapping_sub(1)) == Some(&b'/')),
                Some(q) if c == q => quote = None,
                Some(q) if is(i, b"url(") => {
                    let at = b.get(i + 4..).and_then(|rest| rest.iter().position(|c| !c.is_ascii_whitespace())).map_or(b.len(), |n| i + 4 + n);
                    let (at, close) = match b.get(at) {
                        Some(&inner @ (b'"' | b'\'')) if inner != q => (at + 1, inner),
                        _ => (at, b')'),
                    };
                    // Its data URL, up to the byte that closes it; a value that ends first keeps it.
                    if is(at, b"data:") {
                        let Some(end) = next(at, close, q) else { return (b.len(), false) };
                        if b.get(end) == Some(&close) {
                            data_values.push((at, end));
                        }
                        i = end;
                        continue;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        (b.len(), false)
    };
    let (mut elements, mut entities) = (Nested::default(), Entities::default());
    let mut doctype_read = false;
    // The deepest value of the entities the text so far leads to.
    let mut in_entities = 0;
    let mut i = 0;
    loop {
        // The text after the last tag counts too: the root's end tag may be in an entity.
        let (text, tag) = up_to_tag(b, i);
        in_entities = in_entities.max(entities.deepest_in(text));
        if elements.deepest.saturating_add(in_entities.saturating_mul(10)) > most {
            return Prescan { too_deep: true, markers: Cow::Borrowed(svg) };
        }
        let Some(at) = tag else { break };
        let rest = b.get(at..).unwrap_or_default();
        i = if let Some(end) = past_unread(b, at) {
            end
        } else if !doctype_read && rest.starts_with(b"<!DOCTYPE") {
            // XML has one document type at most, so another is not measured: the XML reader refuses
            // the file.
            doctype_read = true;
            let end = past_doctype(b, at, |before, value| {
                entities.add(b.get(before).unwrap_or_default(), b.get(value).unwrap_or_default());
            });
            entities.follow_references();
            end
        } else if rest.starts_with(b"<!") {
            // Nothing XML has here.
            at + 2
        } else if rest.starts_with(b"</") {
            elements.close();
            past_tag(b, at).0
        } else {
            let (end, empty) = tag_end(at);
            elements.open(empty);
            end
        };
    }
    let markers = if data_values.is_empty() {
        Cow::Borrowed(svg)
    } else {
        let mut text = String::with_capacity(svg.len().saturating_sub(data_values.iter().map(|(start, end)| end.saturating_sub(*start)).sum()));
        let mut from = 0;
        for &(start, end) in &data_values {
            // Each end is at a quote or a `)`, so both are character boundaries.
            text.push_str(svg.get(from..start).unwrap_or_default());
            from = end;
        }
        text.push_str(svg.get(from..).unwrap_or_default());
        Cow::Owned(text)
    };
    Prescan { too_deep: false, markers }
}

/// How deep the elements of `xml` nest, references followed (the root alone is 1); `None` past
/// `most`. At least as deep as usvg goes, whichever values its cascade picks ([`nesting`]); for an SVG
/// `budget` passed, which bounds the rules matched here. Without recursion.
pub(super) fn height(xml: &roxmltree::Document, most: usize) -> Option<usize> {
    height_wrapped(xml, &HashSet::new(), most)
}

/// [`height`] of `xml` with each element of `wrapped` in one more element. A link to such an element counts
/// that one too.
pub(super) fn height_wrapped(xml: &roxmltree::Document, wrapped: &HashSet<roxmltree::NodeId>, most: usize) -> Option<usize> {
    Some(nesting::deepest(xml, wrapped)).filter(|height| *height <= most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deep(svg: &str) -> bool {
        height(&roxmltree::Document::parse(svg).unwrap(), MAX_ELEMENT_DEPTH).is_none()
    }

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">{body}</svg>"#)
    }

    /// `n` groups in one another around a rectangle.
    fn groups(n: usize) -> String {
        format!("{}<rect width='1' height='1'/>{}", "<g>".repeat(n), "</g>".repeat(n))
    }

    #[test]
    fn elements_nest_up_to_the_cap() {
        // The root, the groups and the rectangle.
        let (at, past) = (svg(&groups(MAX_ELEMENT_DEPTH - 2)), svg(&groups(MAX_ELEMENT_DEPTH - 1)));
        assert!(!deep(&at) && !xml_too_deep(&at));
        assert!(deep(&past) && xml_too_deep(&past));
        assert!(xml_too_deep(&svg(&groups(200_000))), "any depth is measured");
    }

    #[test]
    fn what_is_left_of_the_cap_is_measured_too() {
        let ten = svg(&groups(8));
        assert!(!xml_deeper_than(&ten, 10) && xml_deeper_than(&ten, 9));
        let xml = roxmltree::Document::parse(&ten).unwrap();
        assert_eq!((height(&xml, 10), height(&xml, 9)), (Some(10), None));
        assert_eq!(height(&roxmltree::Document::parse("<svg/>").unwrap(), 1), Some(1));
    }

    #[test]
    fn the_text_is_measured_as_xml_reads_it() {
        let many = r#"<g a='>' b="<g>"><rect/></g>"#.repeat(500);
        assert!(!xml_too_deep(&svg(&many)), "side by side, with `>` and tags in attribute values");
        let hidden = format!("<!-- {0} --><![CDATA[{0}]]><?pi {0}?>", "<g>".repeat(500));
        assert!(!xml_too_deep(&svg(&hidden)), "comments, character data and instructions hold no elements");
        assert!(xml_too_deep(&format!("<svg>{}", "<g>".repeat(MAX_ELEMENT_DEPTH))), "never closed");
        assert!(!xml_too_deep(&format!("{}<svg/>", "</g>".repeat(2 * MAX_ELEMENT_DEPTH))), "ends without beginnings");
        // Entities: namespaces as drawing apps declare them, and markup that would be read ten deep.
        let names = r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [ <!ENTITY ns_svg "http://www.w3.org/2000/svg"> ]>"#;
        assert!(!xml_too_deep(&format!("{names}{}", svg(&groups(30)))));
        let tenth = MAX_ELEMENT_DEPTH / 10 + 1;
        let bomb = format!("<!DOCTYPE svg [ <!ENTITY a \"{}&a;{}\"> ]>", "<g>".repeat(tenth), "</g>".repeat(tenth));
        assert!(xml_too_deep(&format!("{bomb}<svg>&a;</svg>")));
        assert!(!xml_too_deep(""));
    }

    /// A `<!DOCTYPE` in an entity's value doesn't end the document type it is in: the markup of the
    /// entities after it still counts ten times.
    #[test]
    fn a_document_type_in_an_entity_starts_no_other() {
        let tenth = MAX_ELEMENT_DEPTH / 10 + 1;
        let nested = format!("{}{}", "<g>".repeat(tenth), "</g>".repeat(tenth));
        let file = |markup: &str| format!("<!DOCTYPE svg [ <!ENTITY a \"<!DOCTYPE x>\"> <!ENTITY b \"{markup}\"> ]><svg>&b;</svg>");
        assert!(xml_too_deep(&file(&nested)));
        assert!(!xml_too_deep(&file("<g></g>")));
    }

    /// `svg` as the XML reader reads it, its entities put in.
    fn read(svg: &str) -> roxmltree::Document<'_> {
        let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
        roxmltree::Document::parse_with_options(svg, options).unwrap()
    }

    /// How many `<g>` the XML reader finds in `svg`.
    fn groups_read(svg: &str) -> usize {
        read(svg).descendants().filter(|n| n.has_tag_name("g")).count()
    }

    /// How deep the elements the XML reader finds in `svg` nest.
    fn depth_read(svg: &str) -> usize {
        read(svg).descendants().map(|n| n.ancestors().filter(roxmltree::Node::is_element).count()).max().unwrap()
    }

    /// `start` starts a group and leaves it open, and `end` ends one. Each reference to `start`
    /// nests what follows one deeper, however little the entity holds.
    #[test]
    fn a_reference_that_leaves_an_element_open_is_too_deep() {
        let n = MAX_ELEMENT_DEPTH;
        let (starts, ends) = ("&start;".repeat(n), "&end;".repeat(n));
        let in_root = format!("{starts}{ends}</svg>");
        for (declared, body) in [
            ("<!ENTITY start '<g>'>", in_root.clone()),
            // After another element, and with the name on a line of its own.
            ("<!ENTITY\nstart\n\"<g></g><g>\" >", in_root.clone()),
            ("<!ENTITY start '<g>'>", format!("<a>{starts}{ends}</a></svg>")),
            // The root's end tag is in an entity too, so no tag comes after the references.
            ("<!ENTITY start '<g>'><!ENTITY root '<rect/></svg>'>", format!("{starts}{ends}&root;")),
            // By way of another entity, declared before the one it refers to.
            ("<!ENTITY other '&start;'><!ENTITY start '<g>'>", format!("{}{ends}</svg>", "&other;".repeat(n))),
            // The first declaration of a name is the one that counts, and one that only says where
            // to find an entity declares no value.
            ("<!ENTITY start '<g>'><!ENTITY start ''>", in_root.clone()),
            ("<!ENTITY start SYSTEM 'a.xml'><!ENTITY % start '<g>'>", in_root),
        ] {
            let file = format!("<!DOCTYPE svg [ {declared}<!ENTITY end '<rect/></g>'> ]><svg>{body}");
            assert!(depth_read(&file) > MAX_ELEMENT_DEPTH, "{declared}");
            assert!(xml_too_deep(&file), "{declared}");
        }
        // One reference is refused too: the references aren't counted, and XML has no such entity.
        let once = "<!DOCTYPE svg [ <!ENTITY start '<g>'><!ENTITY end '<rect/></g>'> ]><svg>&start;&end;</svg>";
        assert_eq!(depth_read(once), 3);
        assert!(xml_too_deep(once));
    }

    /// Entities that leave an element open count for nothing where no text refers to them: neither
    /// their number, nor a mention in a comment or character data, nor a name that starts alike.
    #[test]
    fn an_unused_entity_that_leaves_an_element_open_is_not_deep() {
        let unused: String = (0..MAX_ELEMENT_DEPTH).map(|i| format!("<!ENTITY e{i} '<g>'>")).collect();
        let file = format!("<!DOCTYPE svg [ {unused}<!ENTITY e '<g></g>'> ]><svg><!-- &e0; --><![CDATA[&e0;]]>&e;&amp;e0;</svg>");
        assert_eq!((groups_read(&file), depth_read(&file)), (1, 2));
        assert!(!xml_too_deep(&file));
        for declared in [
            // Only an unused entity refers to the open one.
            "<!ENTITY start '<g>'><!ENTITY other '&start;'><!ENTITY used '<g></g>'>",
            // The mention is in a comment.
            "<!ENTITY start '<g>'><!ENTITY used '<g><!-- &start; --></g>'>",
            // The later declaration of a name counts for nothing.
            "<!ENTITY used '<g></g>'><!ENTITY used '<g>'>",
            // XML has its own `lt`, whatever a file declares.
            "<!ENTITY lt '<'><!ENTITY used '<g></g>'>",
        ] {
            let file = format!("<!DOCTYPE svg [ {declared} ]><svg>&lt;&used;</svg>");
            assert_eq!((groups_read(&file), depth_read(&file)), (1, 2), "{declared}");
            assert!(!xml_too_deep(&file), "{declared}");
        }
    }

    /// An entity's markup counts where the text leads to it, by way of other entities too, and not
    /// where nothing uses it.
    #[test]
    fn an_entity_is_as_deep_as_what_it_leads_to_once_it_is_used() {
        let tenth = MAX_ELEMENT_DEPTH / 10 + 1;
        for start in ["<g>", "<g a='/>'>"] {
            let deep = format!("{}{}", start.repeat(tenth), "</g>".repeat(tenth));
            let declared =
                format!("<!ENTITY far \"<g></g>&near;\"><!ENTITY near \"<g><g></g></g>&deep;\"><!ENTITY deep \"{deep}\"><!ENTITY flat \"<g></g>\">");
            let file = |used: &str| format!("<!DOCTYPE svg [ {declared} ]><svg>{used}</svg>");
            for (used, groups) in [("&flat;", 1), ("<rect/>", 0), ("<!-- &deep; -->", 0)] {
                assert_eq!(groups_read(&file(used)), groups, "{used}");
                assert!(!xml_too_deep(&file(used)), "{start} {used}");
            }
            for (used, groups) in [("&deep;", tenth), ("&near;", tenth + 2), ("&flat;<rect/>&far;", tenth + 4)] {
                assert_eq!(groups_read(&file(used)), groups, "{used}");
                assert!(xml_too_deep(&file(used)), "{start} {used}");
            }
        }
    }

    /// The name of an entity is looked for back to the value before it, not to the start of the
    /// document type.
    #[test]
    fn the_names_of_a_damaged_document_type_are_read_once() {
        let text = format!("<!DOCTYPE svg [{}", "'<g>'".repeat(1000));
        let read = scan::bytes_read(|| assert!(!xml_too_deep(&text)));
        assert!(read >= text.len(), "the document type is counted: {read}");
        assert!(read <= 3 * text.len(), "{read} bytes read of {}", text.len());
    }

    /// The name of an entity is read for its declaration and for each reference to it, not again for
    /// each reference its own value holds: to one entity many times, or to many.
    #[test]
    fn an_entity_that_refers_to_others_many_times_is_named_once() {
        let name = "n".repeat(1000);
        let (one, each): (String, String) = ("&a;".repeat(200), (0..200).map(|i| format!("&e{i};")).collect());
        let open: String = (0..200).map(|i| format!("<!ENTITY e{i} '<g>'>")).collect();
        for value in [one, each] {
            let text = format!("<!DOCTYPE svg [ <!ENTITY a '<g>'>{open}<!ENTITY {name} '{value}'> ]><svg>&{name};</svg>");
            let read = scan::bytes_read(|| assert!(xml_too_deep(&text)));
            assert!(read >= text.len(), "the names are counted: {read}");
            assert!(read <= 4 * text.len(), "{read} bytes read of {}", text.len());
        }
    }

    /// An entity that refers to another more than once is among those that lead to it once.
    #[test]
    fn a_referrer_is_kept_once() {
        let mut entities = Entities::default();
        entities.add(b"<!ENTITY a ", b"<g>'");
        entities.add(b"<!ENTITY b ", b"&a;&c;&a;<g/>&a;'");
        entities.add(b"<!ENTITY c ", b"&a;'");
        let mut referrers = |name: &'static [u8]| {
            let number = entities.names.number(name);
            entities.entity(number).referrers.len()
        };
        assert_eq!((referrers(b"a"), referrers(b"b"), referrers(b"c")), (2, 0, 1));
    }

    /// What looks like a mark in a quoted value, a declaration or a comment of the document type
    /// neither ends it nor hides the entity after it.
    #[test]
    fn an_entity_is_measured_whatever_is_declared_before_it() {
        let tenth = MAX_ELEMENT_DEPTH / 10 + 1;
        let nested = format!("{}{}", "<g>".repeat(tenth), "</g>".repeat(tenth));
        let befores = [
            "[ <!ENTITY a \"]>\">",
            "[ <!ENTITY a '<!--'>",
            "[ <!ENTITY a '<![CDATA['>",
            "[ <!ENTITY a '<?'>",
            "SYSTEM ']>' [",
            "SYSTEM '<!--' [",
            "[ <!ELEMENT svg ]>",
            "[ <!-- it's ]> -->",
            "[ <?pi it's ]> ?>",
        ];
        for before in befores {
            let file = |markup: &str| format!("<!DOCTYPE svg {before} <!ENTITY b \"{markup}\"> ]  ><svg>&b;</svg>");
            let (past, within) = (file(&nested), file("<g></g>"));
            assert_eq!((groups_read(&past), groups_read(&within)), (tenth, 1), "{before}");
            assert!(xml_too_deep(&past), "{before}");
            assert!(!xml_too_deep(&within), "{before}");
        }
    }

    /// What looks like a mark or a declaration in a quoted value, a comment or an instruction is
    /// neither, and only general entities with a quoted value are listed.
    #[test]
    fn a_document_type_is_read_to_its_end_with_the_entities_it_declares() {
        let cases: [(&str, &[(&str, &str)]); 9] = [
            ("<!DOCTYPE svg>", &[]),
            ("<!DOCTYPE svg SYSTEM \"a[b\">", &[]),
            ("<!DOCTYPE svg PUBLIC 'a]' \"b>[\" [ <!ENTITY a 'x'> ] >", &[("a", "x")]),
            ("<!DOCTYPE svg [<!ENTITY a \"]>\"><!ENTITY\n b\t'<!ENTITY c \"y\">'>]>", &[("a", "]>"), ("b", "<!ENTITY c \"y\">")]),
            ("<!DOCTYPE svg [<!-- ]> <!ENTITY a \"x\"> it's --><!ENTITY a \"y\">]>", &[("a", "y")]),
            ("<!DOCTYPE svg [<?pi ]> <!ENTITY a \"x\"> it's ?><!ENTITY a \"y\">]>", &[("a", "y")]),
            ("<!DOCTYPE svg [<!ENTITY % a \"x\"><!ENTITY b SYSTEM \"y\"><!ENTITY c PUBLIC \"y\" \"z\">]>", &[]),
            ("<!DOCTYPE svg [<!ATTLIST svg a CDATA \"x\"><!ENTITY a \"\">]>", &[("a", "")]),
            ("<!DOCTYPE svg [<!ELEMENT svg ANY><!NOTATION n SYSTEM \"x\">]>", &[]),
        ];
        for (doctype, entities) in cases {
            let read = document_type(doctype).unwrap();
            assert_eq!((read.len, read.entities.as_slice()), (doctype.len(), entities), "{doctype}");
            // What comes after it is not part of it.
            assert_eq!(document_type(&format!("{doctype}<svg a=\"[]\"/>")).unwrap().len, doctype.len(), "{doctype}");
        }
        for unclosed in ["<!DOCTYPE svg [ <!ENTITY a \"x\"> ", "<!DOCTYPE svg \"> ", "<!DOCTYPE svg [ <!-- ]>"] {
            assert_eq!(document_type(unclosed).unwrap().len, unclosed.len(), "{unclosed}");
        }
        assert_eq!(document_type(" <!DOCTYPE svg>"), None);
    }

    /// The values in double quotes are found past what comes before the document type, and none after it.
    #[test]
    fn the_values_in_double_quotes_are_found() {
        let values = |svg: &str| in_double_quotes(svg).into_iter().filter_map(|r| svg.get(r).map(str::to_string)).collect::<Vec<_>>();
        let doctype = r#"<!DOCTYPE svg [<!ENTITY a "<g/>"><!ENTITY b '<g id="b"/>'><!ENTITY c "<g id='c'/>">]>"#;
        for before in ["", "<?xml version=\"1.0\"?>\n", "<!-- <!DOCTYPE x [<!ENTITY y \"z\">]> -->"] {
            assert_eq!(values(&format!("{before}{doctype}<svg id=\"r\">&a;</svg>")), [r#"<g/>""#, r#"<g id='c'/>""#], "{before}");
        }
        assert!(values(r#"<svg id="r"><![CDATA[<!DOCTYPE svg [<!ENTITY a "b">]>]]></svg>"#).is_empty());
    }

    #[test]
    fn the_markup_of_an_entity_is_measured_as_xml_reads_it() {
        let tenth = MAX_ELEMENT_DEPTH / 10 + 1;
        let file = |markup: &str| format!("<!DOCTYPE svg [ <!ENTITY a \"{markup}\"> ]><svg>&a;</svg>");
        // A `/>` in an attribute's value ends no tag.
        let slashed = file(&format!("{}{}", "<g a='/>'>".repeat(tenth), "</g>".repeat(tenth)));
        assert_eq!(groups_read(&slashed), tenth);
        assert!(xml_too_deep(&slashed));
        // An end tag in a comment, character data or an instruction ends no element.
        let ends = file(&format!("{}{}", "<g><!--</g>--><![CDATA[</g>]]><?pi </g>?>".repeat(tenth), "</g>".repeat(tenth)));
        assert_eq!(groups_read(&ends), tenth);
        assert!(xml_too_deep(&ends));
        // Nor does a start tag there begin one, and elements side by side don't nest.
        let flat = file(&"<!--<g>--><![CDATA[<g>]]><?pi <g>?><g a='>'/><g></g>".repeat(tenth));
        assert_eq!(groups_read(&flat), 2 * tenth);
        assert!(!xml_too_deep(&flat));
    }

    /// The `>` right after a `<!--` is part of the comment.
    #[test]
    fn a_comment_ends_after_its_start() {
        let file = |body: &str| format!("<svg><!--><![CDATA[-->{body}</svg>");
        let (past, within) = (file(&groups(MAX_ELEMENT_DEPTH)), file(&groups(8)));
        assert_eq!((groups_read(&past), groups_read(&within)), (MAX_ELEMENT_DEPTH, 8));
        assert!(xml_too_deep(&past));
        assert!(!xml_too_deep(&within));
    }

    #[test]
    fn a_search_ends_past_what_it_finds_or_at_the_end_of_the_text() {
        let long = format!("{}-->''", "-".repeat(100));
        for (text, from, what, end) in [
            ("<!---->", 4, "-->", 7),
            ("<!--->", 4, "-->", 6),
            ("<!-- --->", 4, "-->", 9),
            (long.as_str(), 0, "-->", 103),
            (long.as_str(), 1, "'", 104),
            ("'a' b", 1, "'", 3),
            ("'a", 1, "'", 2),
            ("'", 1, "'", 1),
        ] {
            assert_eq!(past(text.as_bytes(), from, what.as_bytes()), end, "{what} from {from} in {text}");
        }
    }

    #[test]
    fn a_damaged_document_type_is_searched_for_its_end_once() {
        // Without the `]>` that ends the first, and without any `>`.
        for start in ["<!DOCTYPE svg [>", "<!DOCTYPE svg "] {
            let text = start.repeat(500);
            let read = scan::bytes_read(|| assert!(!xml_too_deep(&text)));
            assert!(read >= text.len(), "the search for the end is counted: {read}");
            assert!(read <= 2 * text.len(), "{read} bytes read of {}", text.len());
        }
    }

    /// The text before each value goes to its reader once, however many values a declaration has.
    #[test]
    fn a_declaration_of_many_values_is_read_once() {
        let text = format!("<!DOCTYPE svg [<!ENTITY a {}>]>", "\"b\"".repeat(500));
        let (mut values, mut given) = (0, 0);
        let end = past_doctype(text.as_bytes(), 0, |before, value| {
            values += 1;
            given += before.len() + value.len();
        });
        assert_eq!((end, values), (text.len(), 500));
        assert!(given <= text.len(), "{given} bytes given of {}", text.len());
        assert_eq!(document_type(&text).unwrap().entities, [("a", "b")]);
    }

    /// The prepass searches the markers, not the text: an embedded picture is left out of them,
    /// and everything a search may need to find stays, a short `style` value included.
    #[test]
    fn the_markers_leave_out_every_data_url_and_keep_the_rest() {
        let picture = format!("data:image/png;base64,{}", "<use>display<script>".repeat(1000));
        let text = svg(&format!(
            r#"<image href="{picture}"/><image xlink:href='{picture}'/><rect style="display:none" data-x='1' d="M0 0h1"/><a HREF="DATA:text/plain,<g>"><g/></a>"#
        ));
        let scan = prescan(&text);
        assert!(!scan.too_deep);
        let markers = scan.markers.as_ref();
        assert!(!markers.contains("<use") && !markers.contains("script") && !markers.contains("base64"), "{markers}");
        assert!(markers.contains(r#"href=""/>"#) && markers.contains("xlink:href=''/>") && markers.contains(r#"HREF="""#), "{markers}");
        assert!(markers.contains(r#"style="display:none" data-x='1' d="M0 0h1""#) && markers.contains("<g/></a>"), "{markers}");
        assert!(markers.len() < text.len() / 10);
        // Without one, the text itself is the markers, unchanged.
        let plain = svg("<rect width='1' height='1' style='fill:url(#p)'/>");
        assert!(matches!(prescan(&plain).markers, Cow::Borrowed(m) if m == plain));
        // A quote inside a comment or character data starts no value.
        let odd = svg(r#"<!-- "data:x --><![CDATA["data:y]]><rect/>"#);
        assert!(matches!(prescan(&odd).markers, Cow::Borrowed(_)));
        // Nor does one in the document type: an entity's value is markup the tree will hold.
        let entity = format!(r#"<!DOCTYPE svg [<!ENTITY e "data:<script href='a.js'/>">]>{}"#, svg("<g>&e;</g>"));
        assert!(matches!(prescan(&entity).markers, Cow::Borrowed(_)));
        // In a style or a paint, the data URL of a `url(…)` alone, up to its quote or `)`; what
        // follows it stays.
        let styled = svg(&format!(
            r#"<rect style="fill:url(data:image/png;base64,{0});display:none"/><rect fill='url( "{1}" )' stroke="URL(DATA:x)"/>"#,
            "script".repeat(500),
            picture
        ));
        let markers = prescan(&styled).markers.into_owned();
        assert!(!markers.contains("script") && !markers.contains("base64") && !markers.contains("DATA:"), "{markers}");
        assert!(markers.contains(r#"style="fill:url();display:none""#) && markers.contains(r#"fill='url( "" )' stroke="URL()""#), "{markers}");
        // A `url(…)` that does not hold a data URL, or never closes inside its value, is kept.
        let kept = svg(r#"<rect style="fill:url(#p);stroke:url( data:x" fill="url('data:y)"/><rect fill="url("data:z)"/>"#);
        assert!(matches!(prescan(&kept).markers, Cow::Borrowed(_)));
        // Past the cap, nothing more is read.
        assert!(prescan(&svg(&groups(MAX_ELEMENT_DEPTH))).too_deep);
    }

    #[test]
    fn a_chain_of_uses_is_as_deep_as_what_it_copies() {
        let chain = |n: usize| {
            let defs: String = (0..n).map(|i| format!("<g id='g{i}'><use xlink:href='#g{}'/></g>", i + 1)).collect();
            svg(&format!("<defs>{defs}<rect id='g{n}' width='1' height='1'/></defs><use href='#g0'/>"))
        };
        assert!(!deep(&chain(10)));
        assert!(deep(&chain(MAX_ELEMENT_DEPTH / 2)), "two elements a link");
        assert!(deep(&chain(5000)));
    }

    #[test]
    fn chains_of_clips_masks_and_patterns_count_by_attribute_style_and_style_sheet() {
        let by_attribute = |n: usize| -> String {
            (0..n).map(|i| format!("<clipPath id='c{i}' clip-path='url(#c{})'><rect width='1' height='1'/></clipPath>", i + 1)).collect()
        };
        let by_style = |n: usize| -> String {
            (0..n).map(|i| format!("<mask id='c{i}' style='mask: url( \"#c{}\" )'><rect width='1' height='1'/></mask>", i + 1)).collect()
        };
        let by_sheet = |n: usize| -> String {
            let rules: String = (0..n).map(|i| format!(".p{i} {{ fill: url(#c{}) }}", i + 1)).collect();
            let patterns: String = (0..n)
                .map(|i| format!("<pattern id='c{i}' width='1' height='1'><g class='p{i}'><rect width='1' height='1'/></g></pattern>"))
                .collect();
            format!("<style>{rules}</style>{patterns}")
        };
        for chain in [&by_attribute as &dyn Fn(usize) -> String, &by_style, &by_sheet] {
            let file =
                |n| svg(&format!("<defs>{}</defs><rect width='5' height='5' fill='url(#c0)' clip-path='url(#c0)' mask='url(#c0)'/>", chain(n)));
            assert!(!deep(&file(5)));
            assert!(deep(&file(MAX_ELEMENT_DEPTH)));
        }
    }

    #[test]
    fn many_paint_servers_used_side_by_side_are_not_a_chain() {
        // As drawing apps write gradients: a class each, used by objects that aren't inside one another.
        let rules: String = (0..300).map(|i| format!(".c{i}{{fill:url(#g{i})}}")).collect();
        let defs: String = (0..300).map(|i| format!("<linearGradient id='g{i}'><stop class='c{i}' offset='0'/></linearGradient>")).collect();
        let art: String = (0..300).map(|i| format!("<g class='c{i}'><rect class='c{i}' width='1' height='1'/></g>")).collect();
        assert!(!deep(&svg(&format!("<style>{rules}</style><defs>{defs}</defs>{art}"))));
    }

    #[test]
    fn a_use_follows_the_first_element_of_its_id() {
        // A chain of `<use>`s as deep as the cap, each link's id given again later to an empty group:
        // usvg follows the first, so the chain is deep.
        let chain: String = (1..MAX_ELEMENT_DEPTH).map(|i| format!("<g id='a{i}'><use href='#a{}'/></g>", i - 1)).collect();
        let shallow: String = (1..MAX_ELEMENT_DEPTH).map(|i| format!("<g id='a{i}'/>")).collect();
        let top = format!("<use href='#a{}'/>", MAX_ELEMENT_DEPTH - 1);
        assert!(deep(&svg(&format!("<defs><g id='a0'><rect width='1' height='1'/></g>{chain}{shallow}</defs>{top}"))));
    }

    /// `n` clip paths, each clipped by the next, and a rectangle clipped by the first.
    fn clips(n: usize) -> String {
        let chain: String = (0..n).map(|i| format!("<clipPath id='c{i}' clip-path='url(#c{})'/>", i + 1)).collect();
        format!("{chain}<rect width='1' height='1' clip-path='url(#c0)'/>")
    }

    /// An empty clip path for each id of [`clips`].
    fn empty_clips(n: usize) -> String {
        (0..n).map(|i| format!("<clipPath id='c{i}'/>")).collect()
    }

    #[test]
    fn a_link_by_url_or_href_follows_the_last_element_of_its_id() {
        let n = MAX_ELEMENT_DEPTH;
        let (chain, empty) = (clips(n), empty_clips(n));
        assert!(deep(&svg(&format!("{empty}{chain}"))), "the empty ones come first");
        assert!(!deep(&svg(&format!("{chain}{empty}"))), "the empty ones come last");
        let patterns: String = (0..n).map(|i| format!("<pattern id='p{i}' href='#p{}'/>", i + 1)).collect();
        let bare: String = (0..n).map(|i| format!("<pattern id='p{i}'/>")).collect();
        let filled = "<rect width='1' height='1' fill='url(#p0)'/>";
        assert!(deep(&svg(&format!("{bare}{patterns}{filled}"))));
        assert!(!deep(&svg(&format!("{patterns}{bare}{filled}"))));
    }

    #[test]
    fn an_id_usvg_does_not_keep_hides_no_deep_target() {
        let n = MAX_ELEMENT_DEPTH;
        let (chain, empty) = (clips(n), empty_clips(n));
        for (open, close) in [
            ("<foreignObject>", "</foreignObject>"),
            ("<metadata>", "</metadata>"),
            ("<q:part xmlns:q='urn:test'>", "</q:part>"),
            ("<style>", "</style>"),
            ("<use>", "</use>"),
            ("<text>", "</text>"),
        ] {
            assert!(deep(&svg(&format!("{chain}{open}{empty}{close}"))), "{open}");
        }
        for (open, close) in [("<g>", "</g>"), ("<defs>", "</defs>"), ("<a>", "</a>"), ("<symbol>", "</symbol>")] {
            assert!(!deep(&svg(&format!("{chain}{open}{empty}{close}"))), "{open}");
        }
        let spans = |tag: &str| -> String { (0..n).map(|i| format!("<{tag} id='c{i}'/>")).collect() };
        assert!(!deep(&svg(&format!("{chain}<text>{}</text>", spans("tspan")))));
        assert!(!deep(&svg(&format!("{chain}<text>{}</text>", spans("textPath")))));
        assert!(deep(&svg(&format!("{chain}<text><tspan>{}</tspan></text>", spans("textPath")))), "only directly in a text");
        assert!(deep(&svg(&format!("{chain}<text><tref>{}</tref></text>", spans("tspan")))), "a `<tref>` shows other text");
    }

    #[test]
    fn an_element_goes_by_the_first_id_usvg_reads() {
        let n = MAX_ELEMENT_DEPTH;
        let with = |attributes: &dyn Fn(usize) -> String| {
            let later: String = (0..n).map(|i| format!("<clipPath {}/>", attributes(i))).collect();
            svg(&format!("{}{later}", clips(n)))
        };
        assert!(!deep(&with(&|i| format!("xml:id='c{i}'"))));
        assert!(!deep(&with(&|i| format!("id='c{i}' xml:id='x{i}'"))));
        assert!(deep(&with(&|i| format!("id='x{i}' xml:id='c{i}'"))));
        assert!(deep(&with(&|i| format!("xmlns:q='urn:test' q:id='c{i}'"))));
    }

    #[test]
    fn the_ids_of_urls_are_read_as_usvg_reads_them() {
        let ids = |value| urls(value).collect::<Vec<_>>();
        assert_eq!(ids("url(#a) red"), ["a"]);
        assert_eq!(ids("url( #a )"), ["a"]);
        assert_eq!(ids("url( ' #a ' )"), ["a"]);
        assert_eq!(ids(r##"url("#a)b")"##), ["a)b"]);
        assert_eq!(ids(r##"url("#a url(#b")"##), ["a url(#b"]);
        assert_eq!(ids("blur(2) url(#a) url('#b')"), ["a", "b"]);
        assert_eq!(ids("blur(2) url (#a) url\n( '#b')"), ["a", "b"]);
        assert_eq!(ids("url(a.svg#a) url(#) url() url #a"), [""; 0]);
        for unclosed in ["url(#a", "url(#a junk)", "url('#a)", "url('#a' junk)", "url('#a'", "url(#a url(#b)"] {
            assert_eq!(ids(unclosed), [""; 0], "{unclosed}");
        }
        // A chain whose links hold a `)`.
        let chain = |n: usize| -> String {
            let clips: String = (0..n).map(|i| format!("<clipPath id='c){i}' clip-path='url(\"#c){}\")'/>", i + 1)).collect();
            svg(&format!("{clips}<rect width='1' height='1' clip-path='url(\"#c)0\")'/>"))
        };
        assert!(!deep(&chain(MAX_ELEMENT_DEPTH - 2)));
        assert!(deep(&chain(MAX_ELEMENT_DEPTH)));
    }

    #[test]
    fn a_loop_of_references_is_not_deep() {
        assert!(!deep(&svg("<g id='a'><use href='#b'/></g><g id='b'><use href='#a'/></g><clipPath id='c' clip-path='url(#c)'/>")));
    }

    #[test]
    fn an_inherited_paint_is_converted_under_everything_between() {
        // Neither the pattern nor the art is too deep; the pattern under the art's last object is.
        let half = MAX_ELEMENT_DEPTH / 2;
        let pattern = format!("<pattern id='p' width='1' height='1'>{}</pattern>", groups(half));
        assert!(!deep(&svg(&format!("<defs>{pattern}</defs><g fill='url(#p)'>{}</g>", groups(half / 2)))));
        assert!(deep(&svg(&format!("<defs>{pattern}</defs><g fill='url(#p)'>{}</g>", groups(half)))));
    }
}
