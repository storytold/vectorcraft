//! `<use>`s of a `<symbol>` or an `<svg>`, and nested `<svg>`s, with a width or a height of zero or an
//! empty `viewBox`: they draw nothing (<https://www.w3.org/TR/SVG11/struct.html#SVGElementWidthAttribute>,
//! <https://www.w3.org/TR/SVG11/coords.html#ViewBoxAttribute>), and usvg shows their art unclipped at its
//! own size (`get_clip_rect` and `viewbox_transform`, `usvg-0.48.1/src/parser/use_node.rs`). Before usvg
//! reads the SVG, the links of such `<use>`s are emptied and such `<svg>`s are undisplayed, so what is
//! defined in them stays usable. An `<svg>` that a `<use>` shows at another size goes in an undisplayed
//! `<g>` instead.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use super::super::budget::{XLINK_NS, link_target, svg_name, value};
use super::{Edits, Wrap, XNode, css, has_attribute_selectors, id_styles, is_holder, roxmltree, rules_reach_styles, sets_display_important};

/// The elements of an SVG that draw nothing for their size ([`ZeroSize::find`]).
pub(super) struct ZeroSize<'a, 'i> {
    uses: Vec<XNode<'a, 'i>>,
    svgs: Vec<XNode<'a, 'i>>,
    /// The `<svg>`s to leave out where they stand only: a `<use>` shows them at another size, or their own
    /// `style` can win over what is added to it.
    shown: Vec<XNode<'a, 'i>>,
    in_entity: bool,
}

impl<'a, 'i> ZeroSize<'a, 'i> {
    /// Those of `xml`.
    pub(super) fn find(xml: &'a roxmltree::Document<'i>) -> Self {
        let mut ids: HashMap<&str, XNode> = HashMap::new();
        let (mut uses, mut svgs) = (vec![], vec![]);
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                ids.entry(id).or_insert(n);
            }
            match svg_name(n) {
                Some("use") => uses.push(n),
                Some("svg") if n != xml.root_element() && is_empty(n, None) => svgs.push(n),
                _ => {}
            }
        }
        let mut resized = HashSet::new();
        uses.retain(|u| {
            let Some(target) = link_target(*u, &ids) else { return false };
            let empty = match svg_name(target) {
                Some("symbol") => is_zero(*u, "width") || is_zero(*u, "height") || has_empty_view_box(target),
                Some("svg") => is_empty(target, Some(*u)),
                _ => return false,
            };
            if !empty {
                resized.insert(target.id());
            }
            empty
        });
        let mut in_entity = false;
        svgs.retain(|&n| {
            if is_nested(n) {
                return true;
            }
            // A resized use of a definition already shows it at a nonzero size.
            in_entity |= !resized.contains(&n.id()) || n.ancestors().skip(1).filter(XNode::is_element).all(is_holder);
            false
        });
        // Of two important declarations of an element, usvg takes the first.
        let is_important = |n: &XNode| n.attribute("style").is_some_and(|style| style.contains("important"));
        let (shown, svgs) = svgs.into_iter().partition(|n| resized.contains(&n.id()) || is_important(n));
        Self { uses, svgs, shown, in_entity }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.uses.is_empty() && self.svgs.is_empty() && self.shown.is_empty() && !self.in_entity
    }

    /// Has usvg draw nothing for them, in the text `svg` of `xml`. There is room for `depth` more elements
    /// around those that nest the deepest, up to `limit` elements. Gives whether style rules have to go
    /// in the elements' `style` attributes, as they could match differently, and can.
    pub(super) fn leave_out(
        &self,
        svg: &str,
        xml: &roxmltree::Document,
        depth: usize,
        limit: usize,
        edits: &mut Edits,
        warnings: &mut Vec<String>,
    ) -> bool {
        if self.is_empty() {
            return false;
        }
        if self.in_entity {
            warnings.push("an SVG of zero size is shown: it is in an XML entity".into());
        }
        for link in self.uses.iter().flat_map(|u| u.attributes()) {
            if link.name() == "href" && matches!(link.namespace(), None | Some(XLINK_NS)) {
                edits.set_value(link, "");
            }
        }
        for n in &self.svgs {
            edits.replaced.insert((n.id(), "display"));
            edits.style(svg, *n, "display:none!important");
        }
        let mut wrapped = HashSet::new();
        let mut references = None;
        let mut wraps = Vec::new();
        let mut left_out = false;
        for &n in &self.shown {
            let fits = n.ancestors().filter(|a| wrapped.contains(&a.id())).count() < depth
                || references.get_or_insert_with(|| direct_references(xml)).as_ref().is_some_and(|ids| branch_fits(n, ids, &wrapped, limit));
            if fits && let Some(wrap) = Wrap::of(svg, n, edits) {
                wrapped.insert(n.id());
                wraps.push(wrap);
                continue;
            }
            left_out = true;
            edits.replaced.insert((n.id(), "display"));
            if let Some(style) = n.attributes().find(|a| a.name() == "style" && a.namespace().is_none()) {
                // The first important display declaration wins.
                edits.insert(style.range_value().start, "display:none!important;".into());
            } else {
                edits.style(svg, n, "display:none!important");
            }
        }
        if left_out {
            warnings.push("copies of an SVG of zero size were left out: its elements nest too deeply".into());
        }
        let wraps_with_sheet = !wraps.is_empty() && xml.descendants().any(|n| n.tag_name().name() == "style");
        let reaches = wraps_with_sheet || (!self.svgs.is_empty() || left_out || !self.uses.is_empty()) && rules_reach_styles(xml);
        let preserves = reaches && id_styles::can_preserve(svg, xml);
        if reaches && !preserves && (wraps_with_sheet || has_attribute_selectors(xml)) {
            warnings.push("style rules may not apply beside art of zero size: the style sheet can't be moved into the elements".into());
        }
        if reaches && !preserves && (!self.svgs.is_empty() || left_out) {
            let css = css::Styles::new(xml);
            let (important, unread) = css.of_rules(sets_display_important);
            let unwrapped = self.shown.iter().filter(|n| !wrapped.contains(&n.id()));
            if unread.contains(&true) || self.svgs.iter().chain(unwrapped).any(|&n| css.matches_any(n, |rule| important.get(rule) == Some(&true))) {
                warnings.push("an SVG of zero size may be shown: the style sheet can't be moved into the elements".into());
            }
        }
        // An element can start where another one ends: the ends go before what other groups put there, and
        // the starts after it.
        edits.id_edits.splice(0..0, wraps.iter().map(|w| (w.range.end..w.range.end, w.close.clone())));
        edits.id_edits.extend(wraps.into_iter().map(|w| {
            let tag = w.open.strip_suffix('>').unwrap_or(&w.open);
            (w.range.start..w.range.start, format!("{tag} style=\"display:none!important\">"))
        }));
        preserves
    }
}

/// The fragment links of a document whose style sheets and properties cannot link to other elements.
fn direct_references<'a>(xml: &'a roxmltree::Document<'_>) -> Option<HashSet<&'a str>> {
    let mut ids = HashSet::new();
    for n in xml.descendants() {
        if n.tag_name().name() == "style" {
            return None;
        }
        for a in n.attributes() {
            if a.name() == "href" {
                ids.extend(svgtypes::IRI::from_str(a.value()).ok().map(|iri| iri.0));
            } else if a.value().contains("url") {
                return None;
            }
        }
    }
    Some(ids)
}

/// A link directly to this SVG or its contents skips its wrapper. Links into its ancestors or out of
/// its subtree can make a deeper path through the wrapper than this branch alone accounts for.
fn branch_fits(n: XNode, ids: &HashSet<&str>, wrapped: &HashSet<roxmltree::NodeId>, limit: usize) -> bool {
    !n.ancestors().skip(1).any(|a| a.attributes().any(|attr| attr.name() == "id" && ids.contains(attr.value())))
        && n.descendants().filter(XNode::is_element).all(|d| {
            !d.attributes().any(|a| a.name() == "href")
                && d.ancestors().filter(XNode::is_element).map(|a| 1 + usize::from(wrapped.contains(&a.id()))).sum::<usize>() < limit
        })
}

/// Is `n` inside the root element, and not in the value of an entity? A place in one stands for every
/// element that the entity makes.
fn is_nested(n: XNode) -> bool {
    n.range().start > n.document().root_element().range().start
}

/// Does `<svg>` `n` draw nothing when `shown_by` shows it, whose width and height take the place of its
/// own, or where it stands?
fn is_empty<'a, 'i>(n: XNode<'a, 'i>, shown_by: Option<XNode<'a, 'i>>) -> bool {
    let side = |name: &str| is_zero(shown_by.filter(|u| value(*u, name).is_some()).unwrap_or(n), name);
    side("width") || side("height") || has_empty_view_box(n)
}

/// Is the length in attribute `name` of `n` zero, in any unit?
fn is_zero(n: XNode, name: &str) -> bool {
    value(n, name).and_then(|v| svgtypes::Length::from_str(v.trim()).ok()).is_some_and(|length| length.number == 0.0)
}

/// Has `n` a `viewBox` whose width or height is zero?
fn has_empty_view_box(n: XNode) -> bool {
    let numbers: Option<Vec<f64>> = value(n, "viewBox").and_then(|v| svgtypes::NumberListParser::from(v).collect::<Result<_, _>>().ok());
    matches!(numbers.as_deref(), Some([_, _, w, h]) if *w == 0.0 || *h == 0.0)
}
