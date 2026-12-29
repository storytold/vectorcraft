//! Marks on the `<a>`s that `<use>`s show. usvg drops the ids of the elements a `<use>` shows, but a group in
//! its tree keeps the ids of its clip path and of its mask: an `<a>` without a clip path gets one that stands
//! for its URL, else a mask that does. Import applies neither.

use super::{Edits, Found, HashMap, HashSet, OWN_LOOK, XNode, css, end_of_root, href, id_styles, roxmltree, rules_reach_styles};
use crate::import::circles::is_span;

/// How many more levels the marks can make the SVG nest: a mark, and the shape in it.
pub(super) const DEPTH: usize = 2;

/// The warning about the links of the `<a>`s that can't be marked.
const UNMARKED: &str = "links were left out of art that <use> elements show: their <a> elements have a clip path and a mask, hold a filter, nest too \
     deeply, are in an XML entity, or take styles that can't be kept";

/// The `<a href>`s that `<use>`s show, each with its URL. The spans of a text make no group.
fn shown<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> Vec<(XNode<'a, 'i>, &'a str)> {
    let elements = || xml.descendants().filter(|n| n.is_element());
    let targets: HashSet<&str> = elements().filter(|n| n.tag_name().name() == "use").filter_map(|u| href(u)?.trim().strip_prefix('#')).collect();
    let mut inside = HashSet::new();
    let mut links = vec![];
    if targets.is_empty() {
        return links;
    }
    for n in elements() {
        let is_target = n.attribute("id").is_some_and(|id| targets.contains(id));
        if !is_target && n.parent().is_none_or(|p| !inside.contains(&p.id())) {
            continue;
        }
        inside.insert(n.id());
        if n.tag_name().name() == "a"
            && !is_span(n)
            && let Some(url) = href(n)
        {
            links.push((n, url));
        }
    }
    links
}

/// Marks the `<a>`s of `xml` (the text `svg`) that `<use>`s show, within `room` more levels of nesting, and adds
/// the id of each mark to `found.links`. Gives the levels the marks take.
pub(super) fn mark(svg: &str, xml: &roxmltree::Document, edits: &mut Edits, found: &mut Found, room: usize) -> usize {
    let links = if found.links.is_empty() { vec![] } else { shown(xml) };
    if links.is_empty() {
        return 0;
    }
    let moves_rules = rules_reach_styles(xml);
    let can_mark = room >= DEPTH && (!moves_rules || id_styles::can_preserve(svg, xml));
    let Some((end, q)) = end_of_root(svg, xml).filter(|_| can_mark) else {
        found.warnings.push(UNMARKED.into());
        return 0;
    };
    let start = xml.root_element().range().start;
    let filters = xml.descendants().filter(|n| n.tag_name().name() == "filter");
    // A `style` around a filter keeps it from becoming an effect.
    let around_filters: HashSet<_> = filters.flat_map(|f| f.ancestors()).map(|n| n.id()).collect();
    let css = css::Styles::new(xml);
    // By the URL and whether the mark is a mask.
    let mut marks: HashMap<(&str, bool), String> = HashMap::new();
    let mut defs = String::new();
    let mut unmarked = false;
    for (a, url) in links {
        let has = |name: &str| css.own(a, name).is_some_and(|value| value.trim() != "none");
        let is_mask = has("clip-path") || a.has_attribute(crate::export::MIXES);
        if is_mask && has("mask") || a.range().start < start || around_filters.contains(&a.id()) {
            unmarked = true;
            continue;
        }
        let id = marks.entry((url, is_mask)).or_insert_with(|| {
            let id = edits.made_up(xml);
            defs.push_str(&if is_mask {
                format!(
                    "<{q}mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" width=\"1\" height=\"1\" style=\"{OWN_LOOK};mask:none\">\
                     <{q}path d=\"M0 0h1v1z\" style=\"{OWN_LOOK};mask:none;filter:none;fill:white\"/></{q}mask>"
                )
            } else {
                format!("<{q}clipPath id=\"{id}\" style=\"{OWN_LOOK}\"><{q}path d=\"M0 0h1v1z\" style=\"{OWN_LOOK}\"/></{q}clipPath>")
            });
            id
        });
        let property = if is_mask { "mask" } else { "clip-path" };
        edits.replaced.insert((a.id(), property));
        edits.style(svg, a, &format!("{property}:url(#{id})"));
        found.links.insert(id.clone(), url.to_string());
    }
    if unmarked {
        found.warnings.push(UNMARKED.into());
    }
    if defs.is_empty() {
        return 0;
    }
    found.moves_rules |= moves_rules;
    edits.insert(end, defs);
    DEPTH
}
