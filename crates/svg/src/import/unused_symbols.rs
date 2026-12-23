//! The `<symbol>`s nothing in the SVG uses. usvg leaves them out, so they never reach the importer,
//! and an icon sprite made of nothing else would open as an empty document without a word (#14053).

use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::budget::{is_part, link_target, svg_name};
use super::css::XNode;

/// The elements that draw.
const SHAPES: &[&str] = &["path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text"];

/// The elements whose content isn't drawn where it stands.
const ELSEWHERE: &[&str] = &["defs", "symbol", "clipPath", "mask", "pattern", "marker", "filter"];

fn is_symbol(n: &XNode) -> bool {
    svg_name(*n) == Some("symbol")
}

/// The warning about the symbols of `xml` with art that no `<use>` shows; `None` when there are
/// none. A `<use>` in a symbol counts only when that symbol is used.
pub(super) fn note(xml: &roxmltree::Document) -> Option<String> {
    let symbols: Vec<XNode> = xml.descendants().filter(is_symbol).collect();
    if symbols.is_empty() {
        return None;
    }
    let mut ids: HashMap<&str, XNode> = HashMap::new();
    for n in xml.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    let mut seen = HashSet::new();
    let mut todo = vec![xml.root_element()];
    while let Some(n) = todo.pop() {
        if !seen.insert(n.id()) {
            continue;
        }
        if svg_name(n) == Some("use") {
            todo.extend(link_target(n, &ids));
        }
        todo.extend(n.children().filter(|c| is_part(c) && !is_symbol(c)));
    }
    let drawn = with_art(xml, &ids);
    match symbols.into_iter().filter(|s| !seen.contains(&s.id()) && drawn.contains(&s.id())).count() {
        0 => None,
        1 => Some("1 unused symbol was left out".into()),
        n => Some(format!("{n} unused symbols were left out")),
    }
}

/// The elements of `xml` that hold anything that draws. Found from the shapes up, through the
/// elements around each and the `<use>`s that show it, so each is looked at once and loops end.
fn with_art<'a, 'i>(xml: &'a roxmltree::Document<'i>, ids: &HashMap<&'a str, XNode<'a, 'i>>) -> HashSet<roxmltree::NodeId> {
    let mut shown_by: HashMap<roxmltree::NodeId, Vec<XNode>> = HashMap::new();
    let mut todo = vec![];
    for n in xml.descendants() {
        match svg_name(n) {
            Some("use") => {
                if let Some(target) = link_target(n, ids) {
                    shown_by.entry(target.id()).or_default().push(n);
                }
            }
            Some(name) if SHAPES.contains(&name) => todo.push(n),
            _ => {}
        }
    }
    let mut found = HashSet::new();
    while let Some(n) = todo.pop() {
        if !found.insert(n.id()) {
            continue;
        }
        todo.extend(shown_by.remove(&n.id()).unwrap_or_default());
        if svg_name(n).is_some_and(|name| !ELSEWHERE.contains(&name)) {
            todo.extend(n.parent_element().filter(is_part));
        }
    }
    found
}
