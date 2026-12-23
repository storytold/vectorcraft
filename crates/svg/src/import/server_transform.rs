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

use std::collections::HashMap;
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::Edits;
use super::budget::svg_name;
use super::css::XNode;

/// The transform attribute of paint server `n`; `None` for other elements.
fn attribute(n: XNode) -> Option<&'static str> {
    match svg_name(n)? {
        "linearGradient" | "radialGradient" => Some("gradientTransform"),
        "pattern" => Some("patternTransform"),
        _ => None,
    }
}

/// The transform paint server `n` gives itself in its attribute `name`. One that is empty, `none` or
/// can't be read counts as missing, as in browsers.
fn own(n: XNode, name: &str) -> Option<svgtypes::Transform> {
    let value = n.attribute(name).filter(|v| !v.trim().is_empty())?;
    svgtypes::Transform::from_str(value).ok()
}

/// The element `n` links to inside the file, by its `href`, which wins over `xlink:href`.
fn link<'a, 'i>(n: XNode<'a, 'i>, ids: &HashMap<&str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    let href = |ns: Option<&str>| n.attributes().find(|a| a.name() == "href" && a.namespace() == ns);
    let value = href(None).or_else(|| href(Some("http://www.w3.org/1999/xlink")))?.value();
    ids.get(svgtypes::IRI::from_str(value).ok()?.0).copied()
}

/// Write on each gradient and pattern of `xml` (the text `svg`) the transform it takes over.
pub(super) fn write_inherited(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) {
    let servers = || xml.descendants().filter_map(|n| attribute(n).map(|name| (n, name)));
    if !servers().any(|(n, name)| own(n, name).is_some()) {
        return;
    }
    // Of two elements with one id the last, whose stops and lengths usvg takes over.
    let elements = xml.descendants().filter(|n| svg_name(*n).is_some());
    let ids: HashMap<&str, XNode> = elements.filter_map(|n| Some((n.attribute("id")?, n))).collect();
    // The transform each element has or takes over: no link is followed and no value read twice.
    let mut known: HashMap<roxmltree::NodeId, Option<svgtypes::Transform>> = HashMap::new();
    // An element in an entity stays as it is: quotes written there could end the entity.
    let content = xml.root_element().range().start;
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
            }
        }
    }
}
