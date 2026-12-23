//! The `<foreignObject>`s import leaves out. usvg doesn't read them, so the HTML in them (the labels
//! of many diagram tools) would be missing without a word (#14054). Only those a browser would show
//! something of count: not one that is hidden or empty, or that stands in a `<switch>` whose other
//! art import draws in its place. Where that is hard to tell, it counts.
//!
//! One in the art of a mask, a pattern or a marker isn't looked for.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::SVG_NS;
use super::budget::{Measure, Shows, svg_name};
use super::convert::href;
use super::css::{Styles, XNode};
use super::depth::MAX_ELEMENT_DEPTH;

/// The extensions browsers have.
const EXTENSIONS: [&str; 2] = ["http://www.w3.org/1999/xhtml", "http://www.w3.org/1998/Math/MathML"];

/// What a feature of `requiredFeatures` starts with, and the ones usvg has.
const FEATURE: &str = "http://www.w3.org/TR/SVG11/feature#";
#[rustfmt::skip]
const FEATURES: [&str; 26] = [
    "SVGDOM-static", "SVG-static", "CoreAttribute", "Structure", "BasicStructure", "ContainerAttribute",
    "ConditionalProcessing", "Image", "Style", "Shape", "Text", "BasicText", "PaintAttribute",
    "BasicPaintAttribute", "OpacityAttribute", "GraphicsAttribute", "BasicGraphicsAttribute", "Marker",
    "Gradient", "Pattern", "Clip", "BasicClip", "Mask", "Filter", "BasicFilter", "XlinkAttribute",
];

/// The HTML elements that show something without holding any text.
const REPLACED: &[&str] =
    &["img", "svg", "math", "video", "iframe", "object", "embed", "input", "select", "textarea", "button", "hr", "progress", "meter"];

/// The HTML elements whose content isn't shown.
const UNSEEN: &[&str] = &["head", "style", "script", "template", "title"];

const BACKGROUNDS: &[&str] = &["background", "background-color", "background-image", "backdrop-filter", "-webkit-backdrop-filter"];
const BORDERS: &[&str] = &["border", "border-top", "border-right", "border-bottom", "border-left"];

/// The properties that can give an empty box a height.
const HEIGHTS: &[&str] = &["height", "min-height", "aspect-ratio", "padding", "padding-top", "padding-bottom", "inset", "bottom", "flex"];

#[cfg(test)]
thread_local! {
    /// The elements looked at so far on this thread, each time counted: the work of [`note`].
    static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one element looked at in [`VISITS`]; nothing outside tests.
fn visit() {
    #[cfg(test)]
    VISITS.set(VISITS.get() + 1);
}

/// The warning about the `<foreignObject>`s of `xml` that a browser shows and import leaves out;
/// `None` when there are none.
pub(super) fn note(xml: &roxmltree::Document) -> Option<String> {
    if !xml.descendants().any(is_foreign) {
        return None;
    }
    let shown = Shown { measure: Measure::new(xml), drawn: RefCell::default() };
    match shown.foreign_objects(xml.root_element()) {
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

/// What a document shows of its elements. Elements are asked about with whether the ones around
/// them, or the `<use>` that shows them, set `visibility: hidden` for them.
struct Shown<'a, 'i> {
    /// What each `<use>` shows, as usvg reads it, and the style cascade.
    measure: Measure<'a, 'i>,
    /// What [`Shown::draws`] says of each element asked about, so that each is worked out once.
    drawn: RefCell<HashMap<(roxmltree::NodeId, bool), bool>>,
}

impl<'a, 'i> Shown<'a, 'i> {
    /// How many `<foreignObject>`s that import doesn't replace a browser shows, from `root` down.
    /// Each element is looked at once, and once more when it is hidden in one place only, however
    /// many `<use>`s show it.
    fn foreign_objects(&self, root: XNode<'a, 'i>) -> usize {
        let mut found = HashSet::new();
        let mut seen = HashSet::new();
        let mut todo = vec![(root, false)];
        while let Some((n, hidden)) = todo.pop() {
            if !seen.insert((n.id(), hidden)) || self.is_out(n) || !browser_shows(n) {
                continue;
            }
            visit();
            let hidden = self.is_hidden(n, hidden);
            if is_foreign(n) {
                if self.has_content(n, hidden) {
                    found.insert(n.id());
                }
                continue;
            }
            match svg_name(n) {
                Some("switch") => {
                    let browser = readable(n).find(|c| browser_shows(*c));
                    let import = imported_child(n);
                    // Other art that import draws stands in for what the browser shows.
                    if browser == import || !import.is_some_and(|c| self.draws(c, hidden, 0)) {
                        todo.extend(browser.map(|c| (c, hidden)));
                    }
                }
                Some("use") => todo.extend(self.linked(n).map(|l| (l, hidden))),
                Some("svg" | "g" | "a" | "symbol") => todo.extend(shown_children(n).map(|c| (c, hidden))),
                _ => {}
            }
        }
        found.len()
    }

    /// The element `<use>` `u` shows: the one usvg copies, or a `<foreignObject>`.
    fn linked(&self, u: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        match self.measure.shows(u) {
            Shows::All(linked) => Some(linked),
            _ => self.measure.target(u).filter(|l| is_foreign(*l)),
        }
    }

    /// Does import draw anything of SVG element `n`, `depth` elements and references down from the
    /// first one asked about? Not past [`MAX_ELEMENT_DEPTH`]: the checks before import measure each
    /// element once, so chains of `<use>`s can be longer than what they find.
    fn draws(&self, n: XNode<'a, 'i>, hidden: bool, depth: usize) -> bool {
        if depth > MAX_ELEMENT_DEPTH {
            return false;
        }
        let key = (n.id(), hidden);
        if let Some(&drawn) = self.drawn.borrow().get(&key) {
            return drawn;
        }
        visit();
        let hidden = self.is_hidden(n, hidden);
        let drawn = !self.is_out(n)
            && usvg_reads(n)
            && match svg_name(n) {
                Some("svg" | "g" | "a" | "symbol") => shown_children(n).any(|c| self.draws(c, hidden, depth + 1)),
                Some("switch") => imported_child(n).is_some_and(|c| self.draws(c, hidden, depth + 1)),
                Some("use") => self.linked(n).is_some_and(|l| self.draws(l, hidden, depth + 1)),
                Some("text") => self.is_painted(n) && self.has_visible_content(n, hidden),
                Some(name) => !hidden && self.has_shape(n, name) && (name == "image" || self.is_painted(n)),
                None => false,
            };
        self.drawn.borrow_mut().insert(key, drawn);
        drawn
    }

    /// Is SVG element `n`, named `name`, one that draws, and of any size?
    fn has_shape(&self, n: XNode, name: &str) -> bool {
        let positive = |a: &str| n.attribute(a).is_some_and(|v| svgtypes::Length::from_str(v).is_ok_and(|l| l.number > 0.0));
        let some = |a: &str| n.attribute(a).is_some_and(|v| !v.trim().is_empty());
        match name {
            "rect" => positive("width") && positive("height"),
            "circle" => positive("r"),
            "ellipse" => positive("rx") || positive("ry"),
            "path" => some("d"),
            "polyline" | "polygon" => some("points"),
            "line" => self.css().prop(n, "stroke").is_some_and(|v| v != "none"),
            "image" => href(n).is_some(),
            _ => false,
        }
    }

    /// Has shape or type `n` a fill or a stroke?
    fn is_painted(&self, n: XNode) -> bool {
        let is_none = |v: &str| matches!(v, "none" | "transparent");
        self.css().prop(n, "fill").is_none_or(|v| !is_none(&v)) || self.css().prop(n, "stroke").is_some_and(|v| !is_none(&v))
    }

    /// Is `n` left out of the picture with all it holds? A `<use>` shows a symbol whatever its
    /// `display`.
    fn is_out(&self, n: XNode) -> bool {
        svg_name(n) != Some("symbol") && self.css().own(n, "display").as_deref() == Some("none")
            || self.css().own(n, "opacity").is_some_and(|o| is_clear(&o))
    }

    /// Does `n` hide what it draws, in a place that does or doesn't (`around`)?
    fn is_hidden(&self, n: XNode, around: bool) -> bool {
        match self.css().own(n, "visibility").as_deref() {
            None | Some("inherit") => around,
            v => matches!(v, Some("hidden" | "collapse")),
        }
    }

    fn css(&self) -> &Styles {
        &self.measure.cascade
    }

    /// Does `<foreignObject>` `f` have an area (SVG 2: one with no width or height isn't shown) and
    /// anything in it that shows?
    fn has_content(&self, f: XNode, hidden: bool) -> bool {
        // A length this can't read (`calc()`) counts as one.
        let has = |side: &str| {
            let v = self.css().own(f, side).unwrap_or_default();
            !v.is_empty() && v != "auto" && svgtypes::Length::from_str(&v).map_or(true, |l| l.number > 0.0)
        };
        has("width") && has("height") && self.has_visible_content(f, hidden)
    }

    /// Does `n`, a `<foreignObject>` or a `<text>`, hold anything that shows: text, a picture or a
    /// control, or a box with paint?
    fn has_visible_content(&self, n: XNode, hidden: bool) -> bool {
        // Each with whether something around it may give an empty box a height, or hides it.
        let mut todo: Vec<(XNode, bool, bool)> = n.children().map(|c| (c, false, hidden)).collect();
        while let Some((n, tall, hidden)) = todo.pop() {
            visit();
            if n.is_text() {
                if !hidden && n.text().is_some_and(|t| !t.trim().is_empty()) {
                    return true;
                }
                continue;
            }
            let name = n.tag_name().name();
            // An HTML element without the XHTML namespace is an unknown SVG element, never shown.
            let unknown = n.tag_name().namespace() == Some(SVG_NS) && !matches!(name, "svg" | "tspan" | "textPath" | "a" | "tref");
            let closed = name == "dialog" && !n.has_attribute("open")
                || name == "input" && n.attribute("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden"));
            if !n.is_element() || unknown || closed || UNSEEN.contains(&name) || n.has_attribute("hidden") || self.is_out(n) {
                continue;
            }
            let hidden = self.is_hidden(n, hidden);
            let declared = self.css().declared(n);
            let tall = tall || HEIGHTS.iter().filter_map(|p| declared.get(*p)).any(|v| !matches!(v.as_str(), "0" | "0px" | "auto"));
            if (REPLACED.contains(&name) || has_paint(&declared, tall)) && !hidden {
                return true;
            }
            todo.extend(n.children().map(|c| (c, tall, hidden)));
        }
        false
    }
}

fn unset(v: &str) -> bool {
    matches!(v, "none" | "initial" | "unset" | "transparent")
}

/// The first color written as `#rgb`, `rgb()` or `hsl()` in `v`.
fn color_in(v: &str) -> Option<svgtypes::Color> {
    let c = v.get(["#", "rgb", "hsl"].iter().filter_map(|c| v.find(c)).min()?..)?;
    let end = if c.starts_with('#') { c.find(char::is_whitespace) } else { c.find(')').map(|i| i + 1) };
    svgtypes::Color::from_str(c.get(..end.unwrap_or(c.len()))?).ok()
}

/// Do the declarations of an HTML element paint its box when it holds nothing: a border, a shadow,
/// or, when it is `tall`, a background?
fn has_paint(declared: &HashMap<String, String>, tall: bool) -> bool {
    let of = |props: &[&str], paints: &dyn Fn(&str) -> bool| props.iter().filter_map(|p| declared.get(*p)).any(|v| paints(v));
    let clear = |v: &str| color_in(v).is_some_and(|c| c.alpha == 0);
    let has_image = |v: &str| v.contains("url(") || v.contains("gradient(");
    tall && of(BACKGROUNDS, &|v| !unset(v) && !matches!(v, "0" | "0px") && (has_image(v) || !clear(v)))
        || of(BORDERS, &|v| {
            !v.split(['(', ')']).step_by(2).flat_map(str::split_whitespace).any(|w| unset(w) || matches!(w, "0" | "0px" | "hidden")) && !clear(v)
        })
        || of(&["box-shadow"], &|v| !unset(v))
}

/// The child elements of `n` that usvg or a browser reads.
fn readable<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    n.children().inspect(|_| visit()).filter(|c| svg_name(*c).is_some() || is_foreign(*c))
}

/// The children of container `n` that show in it: a symbol shows only through a `<use>`.
fn shown_children<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    readable(n).filter(|c| svg_name(*c) != Some("symbol"))
}

/// The child of `<switch>` `s` that import draws: the first one usvg reads.
fn imported_child<'a, 'i>(s: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
    readable(s).find(|c| svg_name(*c).is_some() && usvg_reads(*c))
}

/// Does `systemLanguage` of `n` allow English, the language usvg has and we assume of a browser?
fn is_english(n: XNode) -> bool {
    let english = |l: &str| l.trim() == "en" || l.trim().starts_with("en-");
    n.attribute("systemLanguage").is_none_or(|l| l.split(',').any(english))
}

/// Do the conditions on element `n` hold in a browser? SVG 2 has no `requiredFeatures`.
fn browser_shows(n: XNode) -> bool {
    let known = |e: &str| !e.trim().is_empty() && e.split_whitespace().all(|e| EXTENSIONS.contains(&e));
    n.attribute("requiredExtensions").is_none_or(known) && is_english(n)
}

/// Do the conditions on element `n` hold in usvg?
fn usvg_reads(n: XNode) -> bool {
    let known = |f: &str| f.split(' ').all(|f| f.strip_prefix(FEATURE).is_some_and(|f| FEATURES.contains(&f)));
    !n.has_attribute("requiredExtensions") && n.attribute("requiredFeatures").is_none_or(known) && is_english(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Switches whose other art leads back to the group they are in, or to one large group, are
    /// each worked out once, and so are the elements usvg doesn't read: the work grows with the
    /// file, not with its square.
    #[test]
    fn each_element_is_looked_at_a_few_times_at_most() {
        let switches =
            |n: usize, id: &str| format!(r##"<switch><foreignObject width="9" height="9">x</foreignObject><use href="#{id}"/></switch>"##).repeat(n);
        let unknown = "<x/>".repeat(100_000);
        for body in [
            format!(r#"<g id="b">{unknown}</g>{}"#, switches(20_000, "b")),
            format!(r#"<symbol id="b">{unknown}</symbol>{}"#, switches(20_000, "b")),
            format!(r#"<g id="g">{unknown}{}</g>"#, switches(20_000, "g")),
        ] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            let xml = roxmltree::Document::parse(&svg).unwrap();
            VISITS.set(0);
            assert!(note(&xml).is_some_and(|w| w.starts_with("20000 ")));
            let nodes = xml.descendants().count();
            assert!(VISITS.get() <= 4 * nodes, "{} visits of {nodes} nodes", VISITS.get());
        }
    }

    /// Chains of `<use>`s that the checks before import find short, as usvg leaves some of them out,
    /// are not followed to their end.
    #[test]
    fn a_long_chain_of_uses_does_not_overflow_the_stack() {
        let n = 50_000;
        let b: String = (0..n).map(|i| format!(r##"<g id="b{i}"><use href="#a{i}"/><use href="#x{i}"/></g>"##)).collect();
        let a: String = (0..n).map(|i| format!(r##"<g id="a{i}"><use id="x{i}" href="#b{i}"/><use href="#b{}"/></g>"##, i + 1)).collect();
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><switch><foreignObject width="1" height="1">x</foreignObject><use href="#b0"/></switch><defs>{b}{a}</defs></svg>"##
        );
        let xml = roxmltree::Document::parse(&svg).unwrap();
        assert!(note(&xml).is_some_and(|w| w.starts_with("1 ")));
    }
}
