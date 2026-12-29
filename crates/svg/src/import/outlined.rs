//! The Inner Glows and Feathers that our export wrote from the outline of their art
//! ([`crate::export::OUTLINED`]), changed back into a filter on the group of the art before usvg reads
//! them. That is how the effect of other art is written, and it comes back live as that does.
//!
//! Groups with changed parts or uneven transforms keep their silhouettes, masks and filters.

use super::budget::{link_target, svg_name};
use super::css::Styles;
use super::fx::even_space;
use super::prepass::Edits;
use super::{BLEND, HashMap, HashSet, XNode, roxmltree};
use crate::export::{FEATHER, GLOW, GLOW_OVER_ART, OUTLINED, outlined_as};
use craft_geom::Affine;
use std::str::FromStr;

/// The CSS property with the blend mode of an Inner Glow.
const BLEND_PROPERTY: &str = "mix-blend-mode";

/// What the outlined effects of a document are read with.
struct Parts<'a, 'i> {
    svg: &'a str,
    /// The filters and masks, by id.
    by_id: HashMap<&'a str, XNode<'a, 'i>>,
    /// How often each id is named after a `#`, in an attribute or a style sheet.
    named: HashMap<&'a str, usize>,
    /// The elements that [`warped`] finds.
    warped: HashSet<roxmltree::NodeId>,
    styles: Styles,
}

impl<'a, 'i> Parts<'a, 'i> {
    fn new(svg: &'a str, xml: &'a roxmltree::Document<'i>) -> Self {
        let servers = xml.descendants().filter(|n| matches!(n.tag_name().name(), "filter" | "mask"));
        let by_id = servers.filter_map(|n| Some((n.attribute("id")?, n))).collect();
        let mut named = HashMap::new();
        let mut count = |text: &'a str| {
            for link in text.split('#').skip(1) {
                let id = link.split(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ';' | '{')).next();
                *named.entry(id.unwrap_or_default()).or_insert(0) += 1;
            }
        };
        for n in xml.descendants() {
            n.attributes().for_each(|a| count(a.value()));
            if n.is_text() {
                count(n.text().unwrap_or_default());
            }
        }
        let styles = Styles::new(xml);
        Self { svg, by_id, named, warped: warped(xml, &styles), styles }
    }

    /// The element `tag` that the attribute of `n` with its name links to.
    fn of(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        let link = svgtypes::FuncIRI::from_str(n.attribute(tag)?).ok()?;
        self.by_id.get(link.0).copied().filter(|s| s.tag_name().name() == tag)
    }

    /// [`Self::of`], when nothing else links to that element and no CSS replaces the link: another
    /// program can use the element again, or copy the group with its links.
    fn own(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        let alone = |s: &XNode<'a, 'i>| s.attribute("id").and_then(|id| self.named.get(id)) == Some(&1);
        self.of(n, tag).filter(|s| alone(s) && !self.styles.declared(n).contains_key(tag))
    }

    /// The text of `n` past its id, or all of it without one. `None` when the id is not the first
    /// attribute, as in our files: what is before it was changed.
    fn text(&self, n: XNode<'a, 'i>) -> Option<&'a str> {
        let range = n.range();
        let Some(id) = n.attribute_node("id").map(|id| id.range()) else { return self.svg.get(range) };
        let tag = self.svg.get(range.start..id.start)?.strip_prefix('<')?;
        (tag.trim_ascii_end() == n.tag_name().name()).then(|| self.svg.get(id.end..range.end))?
    }

    /// Does the text of `parts` have the mark of `g`, so that no other program changed them?
    fn as_written(&self, g: XNode, kind: &str, parts: &[XNode<'a, 'i>]) -> bool {
        let texts: Option<Vec<&str>> = parts.iter().map(|n| self.text(*n)).collect();
        texts.is_some_and(|texts| g.attribute(OUTLINED) == Some(outlined_as(kind, &texts).as_str()))
    }

    /// The Inner Glow of `g`: its silhouette goes, and its filter puts the glow over the art.
    fn glow(&self, g: XNode<'a, 'i>) -> Option<Reopened<'a>> {
        let shape = elements(g).next_back()?;
        let filter = self.own(shape, "filter")?;
        let look = self.styles.declared(shape);
        // The hash skips the class value. The declarations must still match the recorded blend.
        let blends_as_recorded = look.get(BLEND_PROPERTY).map(String::as_str) == filter.attribute(BLEND);
        if !self.as_written(g, GLOW, &[filter, shape]) || !blends_as_recorded || look.keys().any(|k| k != BLEND_PROPERTY) {
            return None;
        }
        let end = elements(filter).next_back()?.range().end;
        let edits = vec![(shape.range(), String::new()), (end..end, GLOW_OVER_ART.to_string())];
        Some(Reopened { filter: filter.attribute("id")?, edits })
    }

    /// The Feather of `g`: its mask goes, and the filter of the silhouette in the mask fades the art. That
    /// filter also blurs the art as the one of the group in `g` does, which goes.
    fn feather(&self, g: XNode<'a, 'i>) -> Option<Reopened<'a>> {
        let mask = self.own(g, "mask")?;
        let shape = elements(mask).next()?;
        let filter = self.own(shape, "filter")?;
        let mut art = elements(g);
        let (Some(art), None) = (art.next(), art.next()) else { return None };
        let blur = self.own(art, "filter")?;
        let styled = |n: XNode| !self.styles.declared(n).is_empty();
        if !self.as_written(g, FEATHER, &[filter, mask, blur]) || styled(mask) || styled(shape) {
            return None;
        }
        let blurs = self.svg.get(elements(blur).next()?.range())?;
        let edits = vec![
            (g.attribute_node("mask")?.range_value(), "none".to_string()),
            (elements(filter).next_back()?.range(), format!("{blurs}<feComposite in2=\"fade\" operator=\"in\"/>")),
            (art.attribute_node("filter")?.range_value(), "none".to_string()),
        ];
        Some(Reopened { filter: filter.attribute("id")?, edits })
    }

    /// The ids of the filters of the outlined effect of `g`: those on its mask's silhouette and on its
    /// members.
    fn filters(&self, g: XNode<'a, 'i>) -> Vec<&'a str> {
        let shapes = self.of(g, "mask").into_iter().flat_map(elements).chain(elements(g));
        shapes.filter_map(|n| self.of(n, "filter")?.attribute("id")).collect()
    }
}

/// What makes the group of an outlined effect one with a filter.
struct Reopened<'a> {
    /// The id of the filter.
    filter: &'a str,
    edits: Vec<(std::ops::Range<usize>, String)>,
}

/// Changes each outlined effect of `svg`, read as `xml`, into the filter of its group, or none of them
/// when `stretched`, as what shows the SVG can scale it unevenly. Returns the ids of the filters of those
/// that stay as they are.
pub(super) fn reopen<'a>(svg: &'a str, xml: &'a roxmltree::Document, edits: &mut Edits, stretched: bool) -> HashSet<&'a str> {
    let mut kept = HashSet::new();
    if !svg.contains(OUTLINED) {
        return kept;
    }
    let parts = Parts::new(svg, xml);
    for g in xml.descendants().filter(|n| n.tag_name().name() == "g") {
        let Some(mark) = g.attribute(OUTLINED) else { continue };
        // A live effect has no blur that differs by direction, and a filter kept on the group would follow
        // the stroked art.
        let filtered = g.has_attribute("filter") || parts.styles.declared(g).contains_key("filter");
        let made = match mark.split(' ').next() {
            _ if stretched || filtered || parts.warped.contains(&g.id()) => None,
            Some(GLOW) => parts.glow(g),
            Some(FEATHER) => parts.feather(g),
            _ => None,
        };
        let Some(Reopened { filter, edits: made }) = made else {
            kept.extend(parts.filters(g));
            continue;
        };
        edits.set(svg, g, "filter", &format!("url(#{})", crate::xml_escape(filter)));
        for (range, text) in made {
            edits.replace(range, text);
        }
    }
    kept
}

/// The elements of `xml` that are turned, skewed or scaled by CSS, or by an attribute in a way that a live
/// effect does not follow, with all that is in them and all that a `<use>` among them shows.
fn warped(xml: &roxmltree::Document, styles: &Styles) -> HashSet<roxmltree::NodeId> {
    let mut ids = HashMap::new();
    for n in xml.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    // Most elements have no CSS to look up, which would be kept for each of them.
    let has_css = |n: &XNode| styles.has_rules() || n.has_attribute("style");
    let warps = |n: &XNode| n.is_element() && (warps_blur(*n) || has_css(n) && styles.declared(*n).contains_key("transform"));
    let mut todo: Vec<XNode> = xml.descendants().filter(warps).collect();
    let mut found = HashSet::new();
    while let Some(n) = todo.pop() {
        if !found.insert(n.id()) {
            continue;
        }
        todo.extend(elements(n));
        if svg_name(n) == Some("use") {
            todo.extend(link_target(n, &ids));
        }
    }
    found
}

/// Can `xml` scale an image in it unevenly or skew it? CSS transforms count wherever they are.
pub(super) fn stretches_images(xml: &roxmltree::Document) -> bool {
    has_css_transform(xml.input_text()) || xml.descendants().any(warps_blur)
}

/// Whether the SVG text contains a CSS transform declaration.
fn has_css_transform(svg: &str) -> bool {
    let mut before = None;
    svg.split("transform").any(|part| {
        let own_name = before.is_some_and(|c: Option<char>| !c.is_some_and(|c| c == '-' || c.is_alphabetic()));
        before = Some(part.chars().next_back());
        own_name && part.trim_start().starts_with(':')
    })
}

/// Whether an attribute of this element stretches or skews a circular blur in it.
fn warps_blur(n: XNode) -> bool {
    let skewed = |value| svgtypes::Transform::from_str(value).is_ok_and(|t| !even_space(Affine::new([t.a, t.b, t.c, t.d, t.e, t.f])));
    n.attribute("transform").is_some_and(skewed) || n.attribute("preserveAspectRatio").is_some_and(|v| v.trim_start().starts_with("none"))
}

/// The child elements of `n`.
fn elements<'a, 'i>(n: XNode<'a, 'i>) -> impl DoubleEndedIterator<Item = XNode<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}
