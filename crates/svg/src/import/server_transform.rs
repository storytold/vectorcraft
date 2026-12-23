//! `gradientTransform` and `patternTransform` taken over through links, for usvg.
//!
//! A gradient without a `gradientTransform` has that of the gradient its `href` links to, which can
//! have it from the next one, and so do patterns with `patternTransform` (SVG 1.1 §13.2.2 and §13.3,
//! https://www.w3.org/TR/SVG11/pservers.html). usvg looks up their other attributes along the links,
//! but reads the transform of the element itself only (#14046). Before it runs, the transform is
//! written on each element that takes it over.
//!
//! usvg 0.51.0 makes this unnecessary: 0.49.0 takes the transform over, and 0.51.0 also when the
//! element's own is empty or can't be read. Remove this module with that update.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::budget::{XLINK_NS, svg_name};
use super::css::XNode;
use super::{Edits, SVG_NS};

/// The transform attribute of paint server `n`; `None` for other elements.
fn attribute(n: XNode) -> Option<&'static str> {
    match svg_name(n)? {
        "linearGradient" | "radialGradient" => Some("gradientTransform"),
        "pattern" => Some("patternTransform"),
        _ => None,
    }
}

/// The value of attribute `name` of `n`, in a namespace usvg reads attributes of: none, SVG, XLink or
/// XML.
fn value<'a>(n: XNode<'a, '_>, name: &str) -> Option<&'a str> {
    let read = |ns: Option<&str>| matches!(ns, None | Some(SVG_NS | XLINK_NS | roxmltree::NS_XML_URI));
    n.attributes().find(|a| a.name() == name && read(a.namespace())).map(|a| a.value())
}

/// The elements of `xml` usvg reads, in document order: it skips the others with everything inside
/// them, and reads no paint server in a `<style>`, `<text>` or `<use>`.
fn elements<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> Vec<XNode<'a, 'i>> {
    let (mut out, mut todo) = (vec![], vec![xml.root_element()]);
    while let Some(n) = todo.pop() {
        let Some(name) = svg_name(n) else { continue };
        out.push(n);
        if !matches!(name, "style" | "text" | "use") {
            todo.extend(n.children().rev());
        }
    }
    out
}

/// The transform paint server `n` gives itself in its attribute `name`. One that is empty, `none` or
/// can't be read counts as missing, as in browsers.
fn own(n: XNode, name: &str) -> Option<svgtypes::Transform> {
    svgtypes::Transform::from_str(value(n, name).filter(|v| !v.trim().is_empty())?).ok()
}

/// The element `n` links to inside the file, by its `href`, which wins over `xlink:href`.
fn link<'a, 'i>(n: XNode<'a, 'i>, ids: &HashMap<&str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    let href = |ns: Option<&str>| n.attributes().find(|a| a.name() == "href" && a.namespace() == ns);
    let value = href(None).or_else(|| href(Some(XLINK_NS)))?.value();
    ids.get(svgtypes::IRI::from_str(value).ok()?.0).copied()
}

/// Write on each gradient and pattern of `xml` (the text `svg`) the transform it takes over. Whether
/// a style sheet names an attribute written, so that its rules could match other elements than in
/// the file ([`preserve_matches`](super::prepass::preserve_matches) keeps them to those).
pub(super) fn write_inherited(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) -> bool {
    let elements = elements(xml);
    let servers = || elements.iter().filter_map(|&n| attribute(n).map(|name| (n, name)));
    if !servers().any(|(n, name)| own(n, name).is_some()) {
        return false;
    }
    // Of two elements with one id the last, whose stops and lengths usvg takes over.
    let ids: HashMap<&str, XNode> = elements.iter().filter_map(|&n| Some((value(n, "id")?, n))).collect();
    // The transform each element has or takes over: no link is followed and no value read twice.
    let mut known: HashMap<roxmltree::NodeId, Option<svgtypes::Transform>> = HashMap::new();
    // An element in an entity stays as it is: quotes written there could end the entity.
    let content = xml.root_element().range().start;
    let mut written = HashSet::new();
    for (n, name) in servers() {
        let (mut chain, mut at) = (vec![], n);
        let found = loop {
            if let Some(&t) = known.get(&at.id()) {
                break t;
            }
            // Nothing until something is found: links in a circle end here.
            let t = own(at, name);
            known.insert(at.id(), t);
            if t.is_some() {
                break t;
            }
            chain.push(at);
            // A gradient takes nothing over from a pattern, nor a pattern from a gradient.
            match link(at, &ids).filter(|to| attribute(*to) == Some(name)) {
                Some(to) => at = to,
                None => break None,
            }
        };
        let Some(t) = found else { continue };
        // Six numbers with exponents, however long the value read or its numbers are: every element
        // that links to it gets a copy.
        let value = format!("matrix({:e} {:e} {:e} {:e} {:e} {:e})", t.a, t.b, t.c, t.d, t.e, t.f);
        for n in chain {
            known.insert(n.id(), found);
            if n.range().start >= content {
                edits.set(svg, n, name, &value);
                written.insert(name);
            }
        }
    }
    let mut sheets = xml.descendants().filter(|n| n.has_tag_name("style")).flat_map(|n| n.children()).filter_map(|n| n.text());
    // The styles would go on every element, and one in an entity can't take any either.
    let in_entity = xml.descendants().any(|n| n.is_element() && n.range().start < content);
    !written.is_empty() && !in_entity && sheets.any(|css| written.iter().any(|name| css.contains(name)))
}
