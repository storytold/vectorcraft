//! The `<foreignObject>`s import leaves out. usvg doesn't read them, so the HTML in them (the labels
//! of many diagram tools) would be missing without a word (#14054). Only those a browser would show
//! something of count: not one that is hidden or empty, or that stands in a `<switch>` whose other
//! art import draws in its place.
//!
//! One in the art of a mask, a pattern or a marker isn't looked for.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::SVG_NS;
use super::budget::svg_name;
use super::convert::href;
use super::css::{Styles, XNode};

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// The SVG elements that draw.
const SHAPES: &[&str] = &["path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "image", "text"];

/// The HTML elements that show something without holding any text.
const REPLACED: &[&str] = &["img", "svg", "math", "video", "iframe", "object", "embed", "input", "select", "textarea", "button", "hr"];

/// The HTML elements whose text isn't shown.
const UNSEEN: &[&str] = &["head", "style", "script", "template", "title"];

/// The properties that paint an element with nothing in it.
const PAINTS: &[&str] = &[
    "background",
    "background-color",
    "background-image",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "box-shadow",
    "backdrop-filter",
    "-webkit-backdrop-filter",
];

/// The warning about the `<foreignObject>`s of `xml` that a browser shows and import leaves out;
/// `None` when there are none.
pub(super) fn note(xml: &roxmltree::Document) -> Option<String> {
    if !xml.descendants().any(is_foreign) {
        return None;
    }
    let shown = Shown::new(xml);
    let mut count = 0;
    shown.walk(xml.root_element(), false, |n| {
        count += usize::from(is_foreign(n) && shown.has_content(n));
        false
    });
    match count {
        0 => None,
        1 => Some("1 object with HTML content (foreignObject) was left out".into()),
        n => Some(format!("{n} objects with HTML content (foreignObject) were left out")),
    }
}

fn is_foreign(n: XNode) -> bool {
    n.is_element() && n.tag_name().name() == "foreignObject" && matches!(n.tag_name().namespace(), None | Some(SVG_NS))
}

/// Is `v` an opacity of nothing?
fn is_clear(v: &str) -> bool {
    v.trim().trim_end_matches('%').parse::<f64>().is_ok_and(|o| o <= 0.0)
}

/// What a document shows of its elements.
struct Shown<'a, 'i> {
    css: Styles,
    /// The first element of each id, as usvg resolves references.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
}

impl<'a, 'i> Shown<'a, 'i> {
    fn new(xml: &'a roxmltree::Document<'i>) -> Self {
        let mut ids = HashMap::new();
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                ids.entry(id).or_insert(n);
            }
        }
        Self { css: Styles::new(xml), ids }
    }

    /// Give `see` each SVG element shown from `start` down, `<use>`s followed, once, until it says
    /// true. Says whether it did. `imported`: of a `<switch>`, only the child import draws, so that
    /// [`Shown::chosen`] isn't asked while it is answering (a `<use>` can lead back to its switch).
    fn walk(&self, start: XNode<'a, 'i>, imported: bool, mut see: impl FnMut(XNode<'a, 'i>) -> bool) -> bool {
        let mut seen = HashSet::new();
        let mut todo = vec![start];
        while let Some(n) = todo.pop() {
            if self.is_out(n) || !passes(n) || !seen.insert(n.id()) {
                continue;
            }
            if see(n) {
                return true;
            }
            match svg_name(n) {
                Some("svg" | "g" | "a") => todo.extend(n.children().filter(XNode::is_element)),
                Some("switch") if imported => todo.extend(alternatives(n).find(|c| !is_foreign(*c))),
                Some("switch") => todo.extend(self.chosen(n)),
                Some("use") => match href(n).and_then(|h| h.trim().strip_prefix('#')).and_then(|id| self.ids.get(id)) {
                    Some(s) if svg_name(*s) == Some("symbol") => todo.extend(s.children().filter(XNode::is_element)),
                    linked => todo.extend(linked),
                },
                _ => {}
            }
        }
        false
    }

    /// The child of `<switch>` `s` to look at: the one import draws, or a `<foreignObject>` a browser
    /// shows instead when the one import draws, if any, shows nothing.
    fn chosen(&self, s: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        let mut children = alternatives(s);
        let first = children.next()?;
        if !is_foreign(first) {
            return Some(first);
        }
        let drawn = children.find(|c| !is_foreign(*c));
        drawn.is_none_or(|d| !self.walk(d, true, |n| self.draws(n))).then_some(first)
    }

    /// Is SVG element `n` one that draws?
    fn draws(&self, n: XNode) -> bool {
        svg_name(n).is_some_and(|name| SHAPES.contains(&name) && (name != "text" || has_text(n))) && self.is_visible(n)
    }

    /// Is `n` left out of the picture with all it holds?
    fn is_out(&self, n: XNode) -> bool {
        self.css.own(n, "display").as_deref() == Some("none") || self.css.own(n, "opacity").is_some_and(|o| is_clear(&o))
    }

    fn is_visible(&self, n: XNode) -> bool {
        !matches!(self.css.prop(n, "visibility").as_deref(), Some("hidden" | "collapse"))
    }

    /// Does `<foreignObject>` `f` have an area (SVG 2: one with no width or height isn't shown) and
    /// anything in it that shows?
    fn has_content(&self, f: XNode) -> bool {
        // A length this can't read (`calc()`) counts as one.
        let has = |side: &str| {
            let v = self.css.own(f, side).unwrap_or_default();
            !v.is_empty() && v != "auto" && svgtypes::Length::from_str(&v).map_or(true, |l| l.number > 0.0)
        };
        if !has("width") || !has("height") {
            return false;
        }
        let mut todo: Vec<XNode> = f.children().collect();
        while let Some(n) = todo.pop() {
            if n.is_text() {
                if n.text().is_some_and(|t| !t.trim().is_empty()) && n.parent_element().is_some_and(|p| self.is_visible(p)) {
                    return true;
                }
                continue;
            }
            let name = n.tag_name().name();
            if !n.is_element() || UNSEEN.contains(&name) || n.has_attribute("hidden") || self.is_out(n) {
                continue;
            }
            if (REPLACED.contains(&name) || self.is_painted(n)) && self.is_visible(n) {
                return true;
            }
            todo.extend(n.children());
        }
        false
    }

    /// Does the style of HTML element `n` paint its box?
    fn is_painted(&self, n: XNode) -> bool {
        let declared = self.css.declared(n);
        PAINTS.iter().filter_map(|p| declared.get(*p)).any(|v| {
            let first = v.split_whitespace().next().unwrap_or("none");
            let nothing = matches!(first, "none" | "initial" | "unset" | "0" | "0px");
            !nothing && !svgtypes::Color::from_str(v).is_ok_and(|c| c.alpha == 0)
        })
    }
}

/// The children of `<switch>` `s` that a browser or import may show, in order.
fn alternatives<'a, 'i>(s: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    s.children().filter(|c| (svg_name(*c).is_some() || is_foreign(*c)) && passes(*c))
}

/// Does `n` hold any text?
fn has_text(n: XNode) -> bool {
    n.descendants().any(|t| t.is_text() && t.text().is_some_and(|t| !t.trim().is_empty()))
}

/// Do the conditions on element `n` hold: for a `<foreignObject>` in a browser, for any other
/// element in usvg, which draws it? The one feature usvg lacks that files ask for is
/// `Extensibility`, what `<foreignObject>` is for.
fn passes(n: XNode) -> bool {
    let foreign = is_foreign(n);
    let extensions = n.attribute("requiredExtensions").is_none_or(|e| foreign && e.split_whitespace().all(|e| e == XHTML_NS) && !e.trim().is_empty());
    let features = foreign || n.attribute("requiredFeatures").is_none_or(|f| !f.contains("#Extensibility"));
    let english = |l: &str| l.trim() == "en" || l.trim().starts_with("en-");
    extensions && features && n.attribute("systemLanguage").is_none_or(|l| l.split(',').any(english))
}
