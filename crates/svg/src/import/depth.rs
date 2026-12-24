//! How deep an SVG's elements nest, found in the XML before usvg runs: usvg converts the tree by
//! recursion, a few stack frames an element, so a file nested deeply enough overflows the stack
//! (an abort, not an error). Such a file is refused: its nesting can't be merged before usvg has
//! read it, and usvg is what can't read it.
//!
//! What counts is the tree usvg walks, not the XML alone: a `<use>` holds a copy of what it
//! refers to, and a clip path, mask, pattern, marker or filter is converted where it is used
//! (`clip-path: url(#a)` on an element of a clip path makes a chain as deep as there are clip
//! paths). So each element's depth is the deepest of what it holds and what it refers to.
//!
//! An SVG image (`<image>` of SVG data or an SVG file) is read while the SVG showing it is, on
//! the same stack: the depths of the SVGs around it are added to its own, and an image past the
//! cap is left out (`files`).

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::SVG_NS;
use super::budget::{XLINK_NS, is_part, svg_name};
use super::css::{Styles, XNode, parse_decls};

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

/// Properties whose value an element's descendants use too: the paint server they name is
/// converted at each descendant, under everything between.
const INHERITED: [&str; 6] = ["fill", "stroke", "marker", "marker-start", "marker-mid", "marker-end"];

/// The ids of the `url(#id)` references in a property value, as usvg reads them: one in quotes goes
/// up to the closing quote, a `)` in it included, and any other up to a space or `)`. A `filter`
/// may have spaces before its `(`. Only spaces may come before the `)` that closes it: usvg reads
/// nothing from there on otherwise.
fn urls(value: &str) -> impl Iterator<Item = &str> {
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

/// The elements the ids of an SVG name in usvg, which differ where several have one id.
struct Ids<'a, 'i> {
    /// For `<use>` and `<tref>`, looked up in the XML: the first element with the id.
    first: HashMap<&'a str, XNode<'a, 'i>>,
    /// For every other link, looked up in the tree usvg made: the last element it kept with the id.
    last: HashMap<&'a str, XNode<'a, 'i>>,
}

impl<'a, 'i> Ids<'a, 'i> {
    fn of(xml: &'a roxmltree::Document<'i>) -> Self {
        let (mut first, mut last) = (HashMap::new(), HashMap::new());
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                first.entry(id).or_insert(n);
            }
        }
        for n in kept(xml) {
            if let Some(id) = kept_id(n) {
                last.insert(id, n);
            }
        }
        Ids { first, last }
    }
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

/// Do two elements of `xml` have one id? Then a link can go to another element once the text usvg
/// reads differs from `xml`: the import replaces each `<text>`, and the ids in it are gone.
pub(super) fn repeats_ids(xml: &roxmltree::Document) -> bool {
    let mut seen = HashSet::new();
    xml.descendants().flat_map(|n| n.attributes()).any(|a| a.name() == "id" && !seen.insert(a.value()))
}

/// The elements `n` refers to, each with whether `n`'s descendants use it too.
fn references<'a, 'i>(n: XNode<'a, 'i>, ids: &Ids<'a, 'i>, css: &Styles, out: &mut Vec<(XNode<'a, 'i>, bool)>) {
    let add = |out: &mut Vec<(XNode<'a, 'i>, bool)>, name: &str, value: &str| {
        let inherited = INHERITED.contains(&name);
        out.extend(urls(value).filter_map(|id| ids.last.get(id)).map(|t| (*t, inherited)));
    };
    let linked = if matches!(svg_name(n), Some("use" | "tref")) { &ids.first } else { &ids.last };
    for a in n.attributes() {
        match a.name() {
            "href" => out.extend(svgtypes::IRI::from_str(a.value()).ok().and_then(|iri| linked.get(iri.0)).map(|t| (*t, false))),
            // Read with the style sheets' rules below.
            "style" if css.has_rules() => {}
            "style" => parse_decls(a.value()).iter().for_each(|(k, v, _)| add(out, k, v)),
            name => add(out, name, a.value()),
        }
    }
    if css.has_rules() {
        css.declared(n).iter().for_each(|(k, v)| add(out, k, v));
    }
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

/// Do the elements of the XML text `svg` nest deeper than `most`? See [`prescan_with`].
pub(super) fn xml_deeper_than(svg: &str, most: usize) -> bool {
    prescan_with(svg, most).too_deep
}

/// [`prescan_with`] against [`MAX_ELEMENT_DEPTH`].
pub(crate) fn prescan(svg: &str) -> Prescan<'_> {
    prescan_with(svg, MAX_ELEMENT_DEPTH)
}

/// The one pass, with elements allowed to nest `most` deep: tags are counted as the text has
/// them; markup in the values of a document type's entities counts ten times (how deep entities
/// may refer to one another), on top of the deepest element. Past the cap the pass stops, and
/// the markers are the whole text.
fn prescan_with(svg: &str, most: usize) -> Prescan<'_> {
    let b = svg.as_bytes();
    let find =
        |from: usize, what: &[u8]| b.get(from..).and_then(|rest| rest.windows(what.len()).position(|w| w == what)).map(|at| from + at + what.len());
    // The `data:` attribute values seen: each from past its opening quote to its closing quote.
    let mut data_values: Vec<(usize, usize)> = vec![];
    let is = |at: usize, what: &[u8]| b.get(at..at + what.len()).is_some_and(|v| v.eq_ignore_ascii_case(what));
    // The end of the tag starting at `from` (past its `>`), and whether it closes itself. An
    // element's `data:` values are noted, and in its other values (a `style`, a `fill`) the data
    // URL of each `url(…)`, up to its closing quote or `)`: what follows it, `display:none` say,
    // stays. The document type's quoted values are entities, whose markup becomes elements, so
    // none of them is. Where a URL's end is unclear, less is left out, never more.
    // The first `what` or `quote` at or after `at`: a data URL's end, or its value's.
    let next = |at: usize, what: u8, quote: u8| b.get(at..).and_then(|rest| rest.iter().position(|c| *c == what || *c == quote)).map(|n| at + n);
    let mut tag_end = |from: usize, element: bool| {
        let mut quote = None;
        let mut i = from;
        while let Some(&c) = b.get(i) {
            match quote {
                None if c == b'"' || c == b'\'' => {
                    quote = Some(c);
                    // A `data:` value: one search for its closing quote, not a step a byte.
                    if element && is(i + 1, b"data:") {
                        let Some(end) = next(i + 1, c, c) else { return (b.len(), false) };
                        data_values.push((i + 1, end));
                        i = end;
                        continue;
                    }
                }
                None if c == b'>' => return (i + 1, b.get(i.wrapping_sub(1)) == Some(&b'/')),
                Some(q) if c == q => quote = None,
                Some(q) if element && is(i, b"url(") => {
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
    // (now, deepest) of the elements, and of the markup inside the document type.
    let (mut elements, mut entities) = ((0usize, 0usize), (0usize, 0usize));
    let mut doctype_end = 0;
    let mut i = 0;
    while let Some(at) = b.get(i..).and_then(|rest| rest.iter().position(|c| *c == b'<')).map(|at| i + at) {
        let rest = b.get(at..).unwrap_or_default();
        let depth = if at < doctype_end { &mut entities } else { &mut elements };
        i = if rest.starts_with(b"<!--") {
            find(at, b"-->").unwrap_or(b.len())
        } else if rest.starts_with(b"<![CDATA[") {
            find(at, b"]]>").unwrap_or(b.len())
        } else if rest.starts_with(b"<?") {
            find(at, b"?>").unwrap_or(b.len())
        } else if rest.starts_with(b"<!DOCTYPE") {
            // Up to the `>` that ends it: after its internal subset (`[` … `]`) when it has one.
            let plain = tag_end(at, false).0;
            let subset = b.get(at..plain).is_some_and(|head| head.contains(&b'['));
            doctype_end = if subset { find(at, b"]>").unwrap_or(b.len()) } else { plain };
            at + 2
        } else if rest.starts_with(b"<!") {
            // A declaration of the document type: the markup in its value is counted as it comes.
            at + 2
        } else if rest.starts_with(b"</") {
            depth.0 = depth.0.saturating_sub(1);
            tag_end(at, false).0
        } else if at < doctype_end {
            // In an entity's value, itself in quotes: up to the tag's `>`.
            let end = find(at, b">").unwrap_or(b.len());
            depth.1 = depth.1.max(depth.0 + 1);
            depth.0 += usize::from(b.get(end.wrapping_sub(2)) != Some(&b'/'));
            end
        } else {
            let (end, empty) = tag_end(at, true);
            depth.1 = depth.1.max(depth.0 + 1);
            depth.0 += usize::from(!empty);
            end
        };
        if elements.1 + 10 * entities.1 > most {
            return Prescan { too_deep: true, markers: Cow::Borrowed(svg) };
        }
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
/// `most`. Without recursion.
pub(super) fn height(xml: &roxmltree::Document, most: usize) -> Option<usize> {
    // As usvg resolves references: another element of the same id would hide a deep target behind a
    // shallow one.
    let ids = Ids::of(xml);
    let css = Styles::new(xml);
    // How deep each element's own tree goes, itself included; 0 while it is being worked out: a
    // reference back to it then is a loop, which usvg leaves out.
    let mut heights: HashMap<roxmltree::NodeId, usize> = HashMap::new();
    enum Step<'a, 'i> {
        Enter(XNode<'a, 'i>),
        Leave(XNode<'a, 'i>, Vec<(XNode<'a, 'i>, bool)>),
    }
    let mut stack = vec![Step::Enter(xml.root_element())];
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(n) => {
                match heights.entry(n.id()) {
                    Entry::Occupied(_) => continue,
                    Entry::Vacant(v) => v.insert(0),
                };
                let mut refs = vec![];
                references(n, &ids, &css, &mut refs);
                let targets: Vec<XNode> = refs.iter().map(|(t, _)| *t).collect();
                stack.push(Step::Leave(n, refs));
                stack.extend(n.children().filter(|c| c.is_element()).chain(targets).map(Step::Enter));
            }
            Step::Leave(n, refs) => {
                let of = |n: XNode| heights.get(&n.id()).copied().unwrap_or(0);
                let held = n.children().filter(|c| c.is_element()).map(of).max().unwrap_or(0);
                let used = |inherited: bool| refs.iter().filter(|(_, i)| *i == inherited).map(|(t, _)| of(*t)).max().unwrap_or(0);
                let height = 1 + held.max(used(false)) + used(true);
                if height > most {
                    return None;
                }
                heights.insert(n.id(), height);
            }
        }
    }
    heights.get(&xml.root_element().id()).copied()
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
    fn repeated_ids_are_found_wherever_they_are() {
        assert!(!repeats_ids(&roxmltree::Document::parse(&svg("<g id='a'/><g id='b'/><g/><g/>")).unwrap()));
        for body in ["<g id='a'/><g><g id='a'/></g>", "<g id='a'/><g xml:id='a'/>", "<g id='a'/><text><tspan id='a'/></text>"] {
            assert!(repeats_ids(&roxmltree::Document::parse(&svg(body)).unwrap()), "{body}");
        }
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
