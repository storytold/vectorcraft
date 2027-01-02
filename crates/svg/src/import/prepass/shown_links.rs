//! Marks on the `<a>`s that `<use>`s show. usvg drops the ids of the elements a `<use>` shows, but a group in
//! its tree keeps the ids of its clip path and of its mask. A mark for the URL uses a clip path or a mask
//! when that property is available. Import ignores the marks.

use super::{Edits, Found, HashMap, HashSet, OWN_LOOK, XNode, css, end_of_root, href, id_styles, roxmltree, rules_reach_styles};
use crate::import::{
    budget::svg_name,
    circles::is_span,
    circles::outside::switch_child,
    linked_uses::{is_rejected, url_ids},
};

/// How many more levels the marks can make the SVG nest: a mark, and the shape in it.
pub(super) const DEPTH: usize = 2;

/// The warning about the links of the `<a>`s that can't be marked.
const UNMARKED: &str = "links were left out of art that <use> elements show: their <a> elements have a clip path and a mask, hold a filter, nest too \
     deeply, are in an XML entity, or take styles that can't be kept";

/// The `<a href>`s reached through a `<use>`, with their URLs and whether they are reached from the drawing.
fn shown<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> Vec<(XNode<'a, 'i>, &'a str, bool)> {
    let elements = || xml.descendants().filter(|n| n.is_element());
    let mut ids = HashMap::new();
    let mut maybe = vec![];
    for n in elements() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
        // A mask, pattern or marker may be taken through styles or inheritance.
        if matches!(svg_name(n), Some("mask" | "pattern" | "marker")) {
            maybe.push((n, false));
        }
    }
    let mut todo = vec![(xml.root_element(), false)];
    let mut seen = HashSet::new();
    let mut copied = HashMap::new();
    // Visit the drawing first so a copy reached from both walks can still warrant a warning.
    while let Some(((n, in_copy), certain)) = todo.pop().map(|at| (at, true)).or_else(|| maybe.pop().map(|at| (at, false))) {
        if is_rejected(n) || !seen.insert((n.id(), in_copy)) {
            continue;
        }
        if in_copy {
            copied.insert(n.id(), certain);
        }
        maybe.extend(clip_paths(n, &ids).map(|clip| (clip, false)));
        let walk = if certain { &mut todo } else { &mut maybe };
        if svg_name(n) == Some("use")
            && let Some(target) = href(n).and_then(|url| url.trim().strip_prefix('#')).and_then(|id| ids.get(id))
        {
            walk.push((*target, true));
        }
        if svg_name(n) == Some("switch") {
            walk.extend(switch_child(n).map(|child| (child, in_copy)));
        } else {
            walk.extend(n.children().filter(|&child| is_art(child)).map(|child| (child, in_copy)));
        }
    }
    elements()
        .filter_map(|n| Some((n, *copied.get(&n.id())?)))
        .filter(|&(n, _)| svg_name(n) == Some("a") && !is_span(n))
        .filter_map(|(n, certain)| Some((n, href(n)?, certain)))
        .collect()
}

/// Can this child be reached from its parent without a reference?
fn is_art(n: XNode) -> bool {
    svg_name(n).is_some_and(|name| !matches!(name, "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "filter"))
}

/// Clip paths named on this element. The cascade can choose which of these is used.
fn clip_paths<'a, 'i>(n: XNode<'a, 'i>, ids: &HashMap<&str, XNode<'a, 'i>>) -> impl Iterator<Item = XNode<'a, 'i>> {
    [n.attribute("clip-path"), n.attribute("style")].into_iter().flatten().flat_map(move |value| {
        url_ids(value).filter_map(move |range| value.get(range).and_then(|id| ids.get(id)).copied()).filter(|&cp| svg_name(cp) == Some("clipPath"))
    })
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
        if links.iter().any(|&(_, _, certain)| certain) {
            found.warnings.push(UNMARKED.into());
        }
        return 0;
    };
    let start = xml.root_element().range().start;
    let filters = xml.descendants().filter(|n| n.tag_name().name() == "filter");
    // A `style` around a filter keeps it from becoming an effect.
    let around_filters: HashSet<_> = filters.flat_map(|f| f.ancestors()).map(|n| n.id()).collect();
    let css = css::Styles::new(xml);
    // A selector outside Styles may match any link in usvg.
    let (_, others) = css.of_rules(|block| ["clip-path", "mask"].map(|name| block.iter().any(|(k, v, _)| k == name && v.trim() != "none")));
    let may_clip = others.iter().any(|&[clip, _]| clip);
    let may_mask = others.iter().any(|&[_, mask]| mask);
    // By the URL and whether the mark is a mask.
    let mut marks: HashMap<(&str, bool), String> = HashMap::new();
    let mut defs = String::new();
    let mut unmarked = false;
    for (a, url, certain) in links {
        let has = |name: &str| css.own(a, name).is_some_and(|value| value.trim() != "none");
        let is_mask = may_clip || has("clip-path") || a.has_attribute(crate::export::MIXES);
        if is_mask && (may_mask || has("mask")) || a.range().start < start || around_filters.contains(&a.id()) {
            unmarked |= certain;
            continue;
        }
        let id = marks.entry((url, is_mask)).or_insert_with(|| {
            let id = edits.made_up(xml);
            defs.push_str(&if is_mask {
                // The corner it has without `x` and `y` is a percentage of the viewport.
                format!(
                    "<{q}mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"1\" height=\"1\" style=\"{OWN_LOOK};mask:none\">\
                     <{q}path d=\"M0 0h1v1z\" style=\"{OWN_LOOK};mask:none;filter:none;fill:white;stroke:none\"/></{q}mask>"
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
