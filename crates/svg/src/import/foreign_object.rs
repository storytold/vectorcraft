//! The `<foreignObject>`s the text importer should try. usvg doesn't read them, so the HTML in them (the labels
//! of many diagram tools) would be missing without a word (#14054). Only those a browser would show
//! something of count: not one that is hidden or empty, or that stands in a `<switch>` whose other
//! art import draws in its place. Where that is hard to tell, it counts.
//!
//! This reads HTML only as far as telling an empty object from one that shows something. It
//! doesn't lay it out: whether a box with only a background has a height is guessed from the
//! properties that usually give it one.
//!
//! One in the art of a mask, a pattern or a marker isn't looked for.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::SVG_NS;
use super::budget::{Measure, Shows, is_part, svg_name, value};
use super::convert::href;
use super::css::{Styles, XNode, top_level_commas};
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
/// The line styles of a border that shows.
const LINES: [&str; 8] = ["solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset"];

const SIDES: [&str; 5] = ["", "-top", "-right", "-bottom", "-left"];

/// The properties that can give an empty box a height.
const HEIGHTS: &[&str] = &["height", "min-height", "aspect-ratio", "padding", "padding-top", "padding-bottom", "flex"];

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
    warning(shown(xml).into_iter().filter(|v| *v != Placement::Hidden).count())
}

/// A switch may draw its SVG fallback even when a use elsewhere shows the label.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    Hidden,
    Inline,
    Switch(Selection),
}

/// Which objects need text or a warning, in document order. The prepass can change node ids
/// and reveal hidden groups, so decide visibility before it runs.
pub(super) fn shown(xml: &roxmltree::Document) -> Vec<Placement> {
    if !xml.descendants().any(is_foreign) {
        return vec![];
    }
    let shown = Shown { measure: Measure::new(xml), drawn: RefCell::default() };
    let mut selected = HashMap::new();
    let found = shown.foreign_objects(xml.root_element(), &mut selected);
    xml.descendants()
        .filter(|n| is_foreign(*n))
        .map(|n| {
            if !found.contains(&n.id()) {
                Placement::Hidden
            } else if n.parent_element().and_then(svg_name) == Some("switch") {
                Placement::Switch(selected.get(&n.id()).copied().unwrap_or_default())
            } else {
                Placement::Inline
            }
        })
        .collect()
}

pub(super) fn warning(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 object with HTML content (foreignObject) was left out".into()),
        n => Some(format!("{n} objects with HTML content (foreignObject) were left out")),
    }
}

/// Is `n` an SVG `<foreignObject>`?
pub(super) fn is_foreign(n: XNode) -> bool {
    n.is_element() && n.tag_name().name() == "foreignObject" && matches!(n.tag_name().namespace(), None | Some(SVG_NS))
}

/// Is `v` an opacity of nothing?
pub(super) fn is_clear(v: &str) -> bool {
    v.trim().trim_end_matches('%').parse::<f64>().is_ok_and(|o| o <= 0.0)
}

/// What an element inherits from the ones around it, or from the `<use>` that shows it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    hidden: bool,
    /// Whether there is a fill, and a stroke.
    fill: bool,
    stroke: bool,
}

/// One bit for each combination of inherited visibility, fill and stroke in
/// which the switch needs the label. A use can differ from its source.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Selection(u8);

impl Selection {
    pub(super) fn selects(self, prop: impl Fn(&str) -> Option<String>) -> bool {
        self.0 & ROOT.with(prop).bit() != 0
    }
}

impl Place {
    fn bit(self) -> u8 {
        1 << (u8::from(self.hidden) | (u8::from(self.fill) << 1) | (u8::from(self.stroke) << 2))
    }

    fn with(self, own: impl Fn(&str) -> Option<String>) -> Self {
        let paint = |name: &str, around: bool| own(name).map_or(around, |v| !matches!(v.as_str(), "none" | "transparent"));
        Self {
            hidden: own("visibility").map_or(self.hidden, |v| matches!(v.as_str(), "hidden" | "collapse")),
            fill: paint("fill", self.fill),
            stroke: paint("stroke", self.stroke),
        }
    }
}

/// Where the root element stands.
const ROOT: Place = Place { hidden: false, fill: true, stroke: false };

/// What a document shows of its elements.
struct Shown<'a, 'i> {
    /// What each `<use>` shows, as usvg reads it, and the style cascade.
    measure: Measure<'a, 'i>,
    /// What [`Shown::draws`] says of each element asked about, so that each is worked out once.
    drawn: RefCell<HashMap<(roxmltree::NodeId, Place), bool>>,
}

impl<'a, 'i> Shown<'a, 'i> {
    /// The `<foreignObject>`s that import doesn't replace and a browser shows, from `root` down.
    /// Each element is looked at once for each [`Place`] it has, however many `<use>`s show it.
    fn foreign_objects(&self, root: XNode<'a, 'i>, selected: &mut HashMap<roxmltree::NodeId, Selection>) -> HashSet<roxmltree::NodeId> {
        let mut found = HashSet::new();
        let mut seen = HashSet::new();
        let mut todo = vec![(root, ROOT)];
        while let Some((n, place)) = todo.pop() {
            if !seen.insert((n.id(), place)) || self.is_out(n) || !browser_shows(n) {
                continue;
            }
            visit();
            let place = self.inside(n, place);
            if is_foreign(n) {
                if self.has_content(n, place) {
                    found.insert(n.id());
                }
                continue;
            }
            match svg_name(n) {
                Some("switch") => {
                    let browser = readable(n).find(|c| browser_shows(*c));
                    let import = imported_child(n);
                    // Other art that import draws stands in for what the browser shows.
                    if let Some(c) = browser
                        && (browser == import || !import.is_some_and(|i| self.draws(i, place, 0)))
                    {
                        if is_foreign(c) {
                            selected.entry(c.id()).or_default().0 |= place.bit();
                        }
                        todo.push((c, place));
                    }
                }
                Some("use") => todo.extend(self.linked(n).map(|l| (l, place))),
                Some("svg" | "g" | "a" | "symbol") => todo.extend(shown_children(n).map(|c| (c, place))),
                _ => {}
            }
        }
        found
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
    fn draws(&self, n: XNode<'a, 'i>, place: Place, depth: usize) -> bool {
        if depth > MAX_ELEMENT_DEPTH {
            return false;
        }
        let key = (n.id(), place);
        if let Some(&drawn) = self.drawn.borrow().get(&key) {
            return drawn;
        }
        visit();
        let place = self.inside(n, place);
        let drawn = !self.is_out(n)
            && usvg_reads(n)
            && match svg_name(n) {
                Some("svg" | "g" | "a" | "symbol") => shown_children(n).any(|c| self.draws(c, place, depth + 1)),
                Some("switch") => imported_child(n).is_some_and(|c| self.draws(c, place, depth + 1)),
                Some("use") => self.linked(n).is_some_and(|l| self.draws(l, place, depth + 1)),
                Some("text") => self.has_visible_content(n, place),
                Some(name) => !place.hidden && has_shape(n, name, place),
                None => false,
            };
        self.drawn.borrow_mut().insert(key, drawn);
        drawn
    }

    /// Is `n` left out of the picture with all it holds? A `<use>` shows a symbol whatever its
    /// `display`.
    fn is_out(&self, n: XNode) -> bool {
        svg_name(n) != Some("symbol") && self.css().own(n, "display").as_deref() == Some("none")
            || self.css().own(n, "opacity").is_some_and(|o| is_clear(&o))
    }

    /// The place inside element `n`, which stands in `around`.
    fn inside(&self, n: XNode, around: Place) -> Place {
        around.with(|name| self.css().own(n, name).filter(|v| v != "inherit"))
    }

    fn css(&self) -> &Styles {
        &self.measure.cascade
    }

    /// Does `<foreignObject>` `f` have an area (SVG 2: one with no width or height isn't shown) and
    /// anything in it that shows?
    fn has_content(&self, f: XNode, place: Place) -> bool {
        // A length this can't read (`calc()`) counts as one.
        let has = |side: &str| {
            let v = self.css().own(f, side).unwrap_or_default();
            !v.is_empty() && v != "auto" && svgtypes::Length::from_str(&v).map_or(true, |l| l.number > 0.0)
        };
        has("width") && has("height") && self.has_visible_content(f, place)
    }

    /// Does `n`, a `<foreignObject>` or a `<text>`, hold anything that shows: text, a picture or a
    /// control, or a box with paint?
    fn has_visible_content(&self, n: XNode, place: Place) -> bool {
        // Each with whether something around it may give an empty box a height, and whether a
        // background around it shows once something does.
        let html = is_foreign(n);
        let mut todo: Vec<(XNode, Place, bool, bool)> = n.children().map(|c| (c, place, false, false)).collect();
        while let Some((n, place, tall, backed)) = todo.pop() {
            visit();
            if n.is_text() {
                if !place.hidden && (html || place.fill || place.stroke) && n.text().is_some_and(|t| !t.trim().is_empty()) {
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
            let place = self.inside(n, place);
            let declared = self.css().declared(n);
            let tall = tall || has_height(&declared);
            let backed = backed || !place.hidden && has_background(&declared);
            if backed && tall || !place.hidden && (REPLACED.contains(&name) || has_border(&declared) || has_shadow(&declared)) {
                return true;
            }
            todo.extend(n.children().map(|c| (c, place, tall, backed)));
        }
        false
    }
}

/// Does SVG element `n`, named `name` and with the paints of `place`, draw anything?
fn has_shape(n: XNode, name: &str, place: Place) -> bool {
    let length = |a: &str| n.attribute(a).and_then(|v| svgtypes::Length::from_str(v).ok()).map(|l| l.number).filter(|l| !l.is_sign_negative());
    let positive = |l: Option<f64>| l.is_some_and(|l| l > 0.0);
    let painted = place.fill || place.stroke;
    match name {
        "rect" => painted && positive(length("width")) && positive(length("height")),
        "circle" => painted && positive(length("r")),
        // One radius left out is the same as the other.
        "ellipse" => painted && positive(length("rx").or(length("ry"))) && positive(length("ry").or(length("rx"))),
        "path" => {
            let segments = svgtypes::PathParser::from(n.attribute("d").unwrap_or_default()).map_while(Result::ok);
            painted && segments.skip(1).any(|s| !matches!(s, svgtypes::PathSegment::MoveTo { .. } | svgtypes::PathSegment::ClosePath { .. }))
        }
        "polyline" | "polygon" => painted && svgtypes::PointsParser::from(n.attribute("points").unwrap_or_default()).nth(1).is_some(),
        "line" => place.stroke,
        "image" => href(n).is_some(),
        _ => false,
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

fn is_clear_color(v: &str) -> bool {
    v.split_whitespace().any(|w| w == "transparent") || color_in(v).is_some_and(|c| c.alpha == 0)
}

/// Is `v` a length of nothing (`0`, `0px`)?
fn is_zero(v: &str) -> bool {
    v.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').parse::<f64>().is_ok_and(|n| n == 0.0)
}

/// Do the declarations of an HTML element give its box a height?
fn has_height(declared: &HashMap<String, String>) -> bool {
    let set = |p: &str| declared.get(p).is_some_and(|v| v != "auto");
    let positioned = declared.get("position").is_some_and(|v| matches!(v.as_str(), "absolute" | "fixed"));
    positioned && (set("inset") || set("top") && set("bottom")) || HEIGHTS.iter().any(|p| set(p) && !declared.get(*p).is_some_and(|v| is_zero(v)))
}

/// Box layout and decoration that editable area type cannot reproduce.
pub(super) fn simplifies_box(declared: &HashMap<String, String>) -> bool {
    has_background(declared)
        || has_border(declared)
        || has_shadow(declared)
        || declared.iter().any(|(key, value)| match key.as_str() {
            "display" => !matches!(value.as_str(), "block" | "inline" | "none"),
            "opacity" => {
                let (number, full) = value.strip_suffix('%').map_or((value.as_str(), 1.0), |v| (v, 100.0));
                number.parse::<f64>().is_ok_and(|v| v > 0.0 && v < full)
            }
            "transform" => !unset(value) && svgtypes::Transform::from_str(value).ok() != Some(svgtypes::Transform::default()),
            "width" => !matches!(value.as_str(), "auto" | "100%" | "initial" | "unset"),
            "position" => !matches!(value.as_str(), "static" | "initial" | "unset"),
            k if k.starts_with("padding") || k.starts_with("margin") => !unset(value) && !value.split_whitespace().all(is_zero),
            _ => false,
        })
}

/// Do they paint its background?
fn has_background(declared: &HashMap<String, String>) -> bool {
    BACKGROUNDS.iter().filter_map(|p| declared.get(*p)).any(|v| {
        let has_image = v.contains("url(") || v.contains("gradient(");
        !unset(v) && !is_zero(v) && (has_image || !is_clear_color(v))
    })
}

/// Do they paint a border, by the shorthands or the longhands?
fn has_border(declared: &HashMap<String, String>) -> bool {
    declared.keys().any(|k| k.starts_with("border"))
        && SIDES.iter().any(|side| {
            let get = |what: &str| declared.get(&format!("border{side}{what}")).or_else(|| declared.get(&format!("border{what}")));
            let has_line = |v: &String| v.split_whitespace().any(|w| LINES.contains(&w));
            // Not the numbers in `rgb(255 0 0)`.
            let no_width = |v: &String| v.split(['(', ')']).step_by(2).flat_map(str::split_whitespace).any(is_zero);
            let whole = get("").filter(|v| has_line(v) && !no_width(v) && !is_clear_color(v));
            let styled = whole.or_else(|| get("-style").filter(|v| has_line(v)));
            let thin = get("-width").is_some_and(|v| v.split_whitespace().all(is_zero));
            let clear = |v: &String| v.split_whitespace().all(|w| w == "transparent") || svgtypes::Color::from_str(v).is_ok_and(|c| c.alpha == 0);
            styled.is_some() && !thin && !get("-color").is_some_and(clear)
        })
}

/// Do they paint a shadow?
fn has_shadow(declared: &HashMap<String, String>) -> bool {
    declared.get("box-shadow").is_some_and(|v| top_level_commas(v).any(|s| !unset(s.trim()) && !is_clear_color(s)))
}

/// The child elements of `n` that usvg or a browser reads.
fn readable<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    n.children().inspect(|_| visit()).filter(|c| is_part(c) || is_foreign(*c))
}

/// The children of container `n` that show in it: a symbol shows only through a `<use>`.
fn shown_children<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    readable(n).filter(|c| svg_name(*c) != Some("symbol"))
}

/// The child of `<switch>` `s` that import draws: the first one usvg reads.
fn imported_child<'a, 'i>(s: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
    readable(s).find(|c| is_part(c) && usvg_reads(*c))
}

/// Does `systemLanguage` of `n` allow English, the language usvg has and we assume of a browser?
fn is_english(n: XNode) -> bool {
    let english = |l: &str| l.trim() == "en" || l.trim().starts_with("en-");
    value(n, "systemLanguage").is_none_or(|l| l.split(',').any(english))
}

/// Do the conditions on element `n` hold in a browser? SVG 2 has no `requiredFeatures`.
fn browser_shows(n: XNode) -> bool {
    let known = |e: &str| !e.trim().is_empty() && e.split_whitespace().all(|e| EXTENSIONS.contains(&e));
    value(n, "requiredExtensions").is_none_or(known) && is_english(n)
}

/// Do the conditions on element `n` hold in usvg?
pub(super) fn usvg_reads(n: XNode) -> bool {
    let known = |f: &str| f.split(' ').all(|f| f.strip_prefix(FEATURE).is_some_and(|f| FEATURES.contains(&f)));
    value(n, "requiredExtensions").is_none() && value(n, "requiredFeatures").is_none_or(known) && is_english(n)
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
