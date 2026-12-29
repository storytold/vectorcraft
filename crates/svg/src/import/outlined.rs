//! The Inner Glows and Feathers that our export wrote from the outline of their art
//! ([`crate::export::OUTLINED`]), changed back into a filter on the group of the art before usvg reads
//! them. That is how the effect of other art is written, and it comes back live as that does.
//!
//! Groups with changed parts or uneven transforms keep their SVG artwork and filters.

use super::css::{Styles, parse_decls};
use super::fx::even_space;
use super::prepass::Edits;
use super::{BLEND, HashMap, HashSet, XNode, roxmltree};
use crate::export::{FEATHER, GLOW, GLOW_FILL, GLOW_OVER_ART, MASK_FILL, OUTLINED, outlined_as};
use craft_geom::Affine;
use std::cell::OnceCell;
use std::str::FromStr;

/// The filters and masks of a document, by id.
struct Servers<'a, 'i> {
    by_id: HashMap<&'a str, XNode<'a, 'i>>,
    /// How often each id is named in the text after a `#`.
    named: HashMap<&'a str, usize>,
}

impl<'a, 'i> Servers<'a, 'i> {
    fn new(svg: &'a str, xml: &'a roxmltree::Document<'i>) -> Self {
        let servers = xml.descendants().filter(|n| matches!(n.tag_name().name(), "filter" | "mask"));
        let by_id = servers.filter_map(|n| Some((n.attribute("id")?, n))).collect();
        let mut named = HashMap::new();
        for link in svg.split('#').skip(1) {
            let id = link.split(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | '<' | '&' | ';' | '{')).next();
            *named.entry(id.unwrap_or_default()).or_insert(0) += 1;
        }
        Self { by_id, named }
    }

    /// The element `tag` that the attribute of `n` with its name links to.
    fn of(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        let link = svgtypes::FuncIRI::from_str(n.attribute(tag)?).ok()?;
        self.by_id.get(link.0).copied().filter(|s| s.tag_name().name() == tag)
    }

    /// [`Self::of`], when nothing else links to that element: another program can use it again, or copy
    /// the group with its links.
    fn own(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        self.of(n, tag).filter(|s| s.attribute("id").and_then(|id| self.named.get(id)) == Some(&1))
    }
}

/// Changes each outlined effect of `svg`, read as `xml`, into the filter of its group. Returns the ids of
/// the filters of those that stay as they are.
pub(super) fn reopen<'a>(svg: &'a str, xml: &'a roxmltree::Document, edits: &mut Edits) -> HashSet<&'a str> {
    let mut kept = HashSet::new();
    if !svg.contains(OUTLINED) {
        return kept;
    }
    let servers = Servers::new(svg, xml);
    let css_warps = has_css_transform(svg);
    let styles = OnceCell::new();
    for g in xml.descendants().filter(|n| n.tag_name().name() == "g" && n.has_attribute(OUTLINED) && !n.has_attribute("filter")) {
        // A live effect has no blur that differs by direction, and a filter kept on the group would follow
        // the stroked art.
        let made = if css_warps || g.ancestors().any(warps_blur) {
            None
        } else {
            match g.attribute(OUTLINED).and_then(|mark| mark.split(' ').next()) {
                Some(GLOW) => glow(g, &servers, &styles),
                Some(FEATHER) => feather(svg, g, &servers),
                _ => None,
            }
        };
        let Some(Reopened { filter, edits: made }) = made else {
            kept.extend(filters(g, &servers));
            continue;
        };
        edits.set(svg, g, "filter", &format!("url(#{})", crate::xml_escape(filter)));
        for (range, text) in made {
            edits.replace(range, text);
        }
    }
    kept
}

/// Whether the SVG text contains a CSS transform declaration.
fn has_css_transform(svg: &str) -> bool {
    svg.match_indices("transform").any(|(at, word)| {
        let before = svg[..at].chars().next_back();
        !before.is_some_and(|c| c == '-' || c.is_alphabetic()) && svg[at + word.len()..].trim_start().starts_with(':')
    })
}

/// Whether an SVG transform on this element stretches or skews a circular blur.
fn warps_blur(n: XNode) -> bool {
    n.attribute("transform")
        .and_then(|value| svgtypes::Transform::from_str(value).ok())
        .is_some_and(|t| !even_space(Affine::new([t.a, t.b, t.c, t.d, t.e, t.f])))
}

/// What makes the group of an outlined effect one with a filter.
struct Reopened<'a> {
    /// The id of the filter.
    filter: &'a str,
    edits: Vec<(std::ops::Range<usize>, String)>,
}

fn elements<'a, 'i>(n: XNode<'a, 'i>) -> impl DoubleEndedIterator<Item = XNode<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}

/// The ids of the filters of the outlined effect of `g`: those on its mask's silhouette and on its members.
fn filters<'a, 'i>(g: XNode<'a, 'i>, servers: &Servers<'a, 'i>) -> Vec<&'a str> {
    let shapes = servers.of(g, "mask").into_iter().flat_map(elements).chain(elements(g));
    shapes.filter_map(|n| servers.of(n, "filter")?.attribute("id")).collect()
}

/// Is `n` the silhouette that export wrote for the effect `kind` of `g`, without another outline, a
/// transform or a look that another program gave it?
fn is_silhouette(n: XNode, g: XNode, kind: &str) -> bool {
    let known = |a: roxmltree::Attribute| match a.name() {
        "d" | "fill-rule" | "filter" | "class" => true,
        "fill" => a.value() == if kind == GLOW { GLOW_FILL } else { MASK_FILL },
        "pointer-events" => a.value() == "none",
        "style" => a.value().split(';').all(|p| p.trim().is_empty() || p.trim_start().starts_with("mix-blend-mode")),
        _ => false,
    };
    let mark = outlined_as(kind, n.attribute("d").unwrap_or_default(), n.attribute("fill-rule") == Some("evenodd"));
    n.tag_name().name() == "path" && n.attributes().all(known) && g.attribute(OUTLINED) == Some(mark.as_str())
}

/// The Inner Glow of `g`: its silhouette goes, and its filter puts the glow over the art.
fn glow<'a, 'i>(g: XNode<'a, 'i>, servers: &Servers<'a, 'i>, styles: &OnceCell<Styles>) -> Option<Reopened<'a>> {
    let shape = elements(g).next_back().filter(|n| is_silhouette(*n, g, GLOW))?;
    let filter = servers.own(shape, "filter")?;
    if !same_glow_blend(shape, filter, styles) {
        return None;
    }
    let end = elements(filter).next_back().filter(|n| n.attribute("result") == Some("paint"))?.range().end;
    let edits = vec![(shape.range(), String::new()), (end..end, GLOW_OVER_ART.to_string())];
    Some(Reopened { filter: filter.attribute("id")?, edits })
}

/// Whether the glow's blend mode agrees with the filter metadata.
fn same_glow_blend(shape: XNode, filter: XNode, styles: &OnceCell<Styles>) -> bool {
    /// The CSS property that sets the silhouette's blend mode.
    const PROPERTY: &str = "mix-blend-mode";
    let recorded = filter.attribute(BLEND);
    if let Some(style) = shape.attribute("style") {
        let mode = parse_decls(style).into_iter().filter(|(key, _, _)| key == PROPERTY).max_by_key(|(_, _, important)| *important);
        return mode.as_ref().map(|(_, value, _)| value.as_str()) == recorded;
    }
    if shape.has_attribute("class") {
        // Keep accepting class rules the cascade cannot resolve.
        return styles.get_or_init(|| Styles::new(shape.document())).own(shape, PROPERTY).is_none_or(|mode| Some(mode.as_str()) == recorded);
    }
    recorded.is_none()
}

/// Whether the mask uses the same explicit region as its silhouette's filter.
fn same_mask_region(mask: XNode, filter: XNode) -> bool {
    mask.attribute("maskUnits") == Some("userSpaceOnUse")
        && ["x", "y", "width", "height"].into_iter().all(|key| mask.attribute(key).is_some_and(|value| filter.attribute(key) == Some(value)))
}

/// The Feather of `g`: its mask goes, and the filter of the silhouette in the mask fades the art. That
/// filter also blurs the art as the one of the group in `g` does, which goes.
fn feather<'a, 'i>(svg: &str, g: XNode<'a, 'i>, servers: &Servers<'a, 'i>) -> Option<Reopened<'a>> {
    let mask = servers.own(g, "mask")?;
    let mut shapes = elements(mask);
    let (Some(shape), None) = (shapes.next(), shapes.next()) else { return None };
    if !is_silhouette(shape, g, FEATHER) {
        return None;
    }
    let filter = servers.own(shape, "filter")?;
    if !same_mask_region(mask, filter) {
        return None;
    }
    let mut art = elements(g);
    let (Some(art), None) = (art.next(), art.next()) else { return None };
    let mut steps = elements(servers.of(art, "filter")?);
    let (Some(step), None) = (steps.next(), steps.next()) else { return None };
    if step.tag_name().name() != "feGaussianBlur" || step.attribute("in") != Some("SourceGraphic") {
        return None;
    }
    let last = elements(filter).next_back().filter(|n| n.attribute("in2") == Some("fade"))?;
    let edits = vec![
        (g.attribute_node("mask")?.range_value(), "none".to_string()),
        (last.range(), format!("{}<feComposite in2=\"fade\" operator=\"in\"/>", svg.get(step.range())?)),
        (art.attribute_node("filter")?.range_value(), "none".to_string()),
    ];
    Some(Reopened { filter: filter.attribute("id")?, edits })
}
