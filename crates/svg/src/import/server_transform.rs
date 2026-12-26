//! `gradientTransform` and `patternTransform` taken over through links, for usvg.
//!
//! A gradient without a `gradientTransform` has that of the gradient its `href` links to, which can
//! have it from the next one, and so do patterns with `patternTransform` (SVG 1.1 §13.2.2 and §13.3,
//! https://www.w3.org/TR/SVG11/pservers.html). usvg looks up their other attributes along the links,
//! but reads the transform of the element itself only (#14046). Before it runs, the transform is
//! written on each element that takes it over.
//!
//! A style sheet can select elements by that attribute (`linearGradient[gradientTransform]`), and
//! its rules must match what they match in the file. Where one names it, the sheet gets another name
//! for it ([`MARK`]), and each element that has the attribute in the file gets a copy under that name.
//!
//! usvg 0.51.0 makes this unnecessary: 0.49.0 takes the transform over, and 0.51.0 also when the
//! element's own is empty or can't be read. Remove this module with that update.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::budget::{XLINK_NS, svg_name};
use super::css::XNode;
use super::prepass::tag_name_end;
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

/// The link of element `n`: its `href`, which wins over `xlink:href`.
fn href<'a, 'i>(n: XNode<'a, 'i>) -> Option<roxmltree::Attribute<'a, 'i>> {
    let href = |ns: Option<&str>| n.attributes().find(|a| a.name() == "href" && a.namespace() == ns);
    href(None).or_else(|| href(Some(XLINK_NS)))
}

/// The element `n` links to inside the file.
fn link<'a, 'i>(n: XNode<'a, 'i>, ids: &HashMap<&str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    ids.get(svgtypes::IRI::from_str(href(n)?.value()).ok()?.0).copied()
}

/// What goes before an attribute's name for the name style sheets select it by.
const MARK: &str = "vectorcraft-";

/// The quote around the value of attribute `a` in `svg`: one that can be written in the same tag, also
/// where an entity holds the element and the other quote would end the entity. `None` when the value
/// isn't found in the text.
pub(super) fn quote<'s>(svg: &'s str, a: roxmltree::Attribute) -> Option<&'s str> {
    let start = a.range_value().start;
    svg.get(start.checked_sub(1)?..start).filter(|q| matches!(*q, "'" | "\""))
}

/// Where the selectors of style sheet `css` name attribute `name` (`[name]`, `[ name="x"]`).
fn selected(css: &str, name: &str) -> Vec<usize> {
    let named = |at: &usize| {
        let before = css.get(..*at).unwrap_or_default().trim_end().ends_with('[');
        let after = css.get(at + name.len()..).and_then(|s| s.chars().next());
        before && !after.is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    };
    css.match_indices(name).map(|(at, _)| at).filter(named).collect()
}

/// The style sheets of `xml`.
fn sheets<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    xml.descendants().filter(|n| n.has_tag_name("style"))
}

/// Write on each gradient and pattern of `xml` (the text `svg`) the transform it takes over.
pub(super) fn write_inherited(svg: &str, xml: &roxmltree::Document, edits: &mut Edits) {
    let elements = elements(xml);
    let servers = || elements.iter().filter_map(|&n| attribute(n).map(|name| (n, name)));
    if !servers().any(|(n, name)| own(n, name).is_some()) {
        return;
    }
    // Of two elements with one id the last, whose stops and lengths usvg takes over.
    let ids: HashMap<&str, XNode> = elements.iter().filter_map(|&n| Some((value(n, "id")?, n))).collect();
    // The transform each element has or takes over: no link is followed and no value read twice.
    let mut known: HashMap<roxmltree::NodeId, Option<svgtypes::Transform>> = HashMap::new();
    // A sheet that an entity or character references spell can't be made to name another attribute:
    // no transform is written that its rules would see.
    let spelled = |name: &str| {
        let written = |n: XNode| svg.get(n.range()).map_or(0, |s| selected(s, name).len());
        sheets(xml).any(|n| n.children().filter_map(|t| t.text()).map(|t| selected(t, name).len()).sum::<usize>() > written(n))
    };
    let spelled = [spelled("gradientTransform"), spelled("patternTransform")];
    // The names written.
    let mut names = HashSet::new();
    for (n, name) in servers() {
        if spelled[usize::from(name == "patternTransform")] {
            continue;
        }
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
            let Some(q) = href(n).and_then(|a| quote(svg, a)) else { continue };
            names.insert(name);
            // Once: an entity used twice gives two elements in one place.
            let start = n.range().start;
            match n.attributes().find(|a| a.name() == name && a.namespace().is_none()) {
                Some(a) if quote(svg, a).is_none() => {}
                Some(a) => edits.once(start, name, a.range_value(), value.clone()),
                None => {
                    let at = tag_name_end(svg, n);
                    edits.once(start, name, at..at, format!(" {name}={q}{value}{q}"));
                }
            }
        }
    }
    for name in names {
        rename_in_sheets(svg, xml, name, edits);
    }
}

/// Where a style sheet of `xml` (the text `svg`) names attribute `name`, make it name [`MARK`] and
/// `name`, and give each element that has the attribute in the file a copy of it under that name.
fn rename_in_sheets(svg: &str, xml: &roxmltree::Document, name: &str, edits: &mut Edits) {
    let marked = format!("{MARK}{name}");
    // Each place once: an entity used twice gives two elements in one place.
    let mut is_selected = false;
    for sheet in sheets(xml) {
        for at in selected(svg.get(sheet.range()).unwrap_or_default(), name) {
            let at = sheet.range().start + at;
            edits.once(at, &marked, at..at, MARK.to_string());
            is_selected = true;
        }
    }
    if !is_selected {
        return;
    }
    for n in xml.descendants() {
        // By the local name, as selectors are matched. A second attribute of one name ends the XML.
        let Some(a) = n.attribute_node(name).filter(|_| !n.has_attribute(marked.as_str())) else { continue };
        if let (Some(value), Some(q)) = (svg.get(a.range_value()), quote(svg, a)) {
            let at = tag_name_end(svg, n);
            edits.once(n.range().start, &marked, at..at, format!(" {marked}={q}{value}{q}"));
        }
    }
}
