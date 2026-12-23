//! The `<symbol>`s nothing in the SVG uses. usvg leaves them out, so they never reach the importer,
//! and an icon sprite made of nothing else would open as an empty document without a word (#14053).

use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::budget::svg_name;
use super::convert::href;
use super::css::XNode;

/// The elements that draw.
const DRAWN: &[&str] = &["path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text", "use"];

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
    // The first element of an id, as usvg resolves references.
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
            todo.extend(href(n).and_then(|h| h.trim().strip_prefix('#')).and_then(|id| ids.get(id)));
        }
        todo.extend(n.children().filter(|c| c.is_element() && !is_symbol(c)));
    }
    match symbols.into_iter().filter(|s| !seen.contains(&s.id()) && has_art(*s)).count() {
        0 => None,
        1 => Some("1 unused symbol was left out".into()),
        n => Some(format!("{n} unused symbols were left out")),
    }
}

/// Does symbol `s` hold anything that draws, its nested symbols aside?
fn has_art(s: XNode) -> bool {
    let mut todo: Vec<XNode> = s.children().collect();
    while let Some(n) = todo.pop() {
        match svg_name(n) {
            Some(name) if DRAWN.contains(&name) => return true,
            Some(name) if ELSEWHERE.contains(&name) => {}
            _ => todo.extend(n.children()),
        }
    }
    false
}
