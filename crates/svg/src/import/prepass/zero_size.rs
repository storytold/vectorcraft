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
use super::super::depth;
use super::{Edits, Wrap, XNode, css, has_attribute_selectors, id_styles, is_holder, roxmltree, rules_reach_styles, sets_display_important};

/// The room for what [`ZeroSize::leave_out`] writes.
#[derive(Clone, Copy)]
pub(super) struct Room {
    /// How many more elements fit around those that nest the deepest.
    pub(super) depth: usize,
    /// The most elements that nest in one another.
    pub(super) limit: usize,
    /// The most bytes of style rules written in `style` attributes.
    pub(super) styles: usize,
}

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

    /// The `<svg>`s that show nothing where they stand.
    pub(super) fn svg_ids(&self) -> HashSet<roxmltree::NodeId> {
        self.svgs.iter().chain(&self.shown).map(|n| n.id()).collect()
    }

    /// Those of [`ZeroSize::shown`] that can go in a `<g>` each, together within `room`, with the elements `hidden`
    /// in one each too.
    fn fitting(&self, xml: &roxmltree::Document, hidden: &HashSet<roxmltree::NodeId>, room: Room) -> HashSet<roxmltree::NodeId> {
        let mut branches = None;
        let mut within = |levels: usize| {
            let mut wrapped: HashSet<roxmltree::NodeId> = HashSet::new();
            // In document order: none of those in `n` is wrapped yet.
            for &n in &self.shown {
                let around = n.ancestors().filter(|a| wrapped.contains(&a.id())).count();
                let fits = around < levels
                    || branches
                        .get_or_insert_with(|| Branches::of(xml, hidden))
                        .as_ref()
                        .is_some_and(|branches| branches.fits(n, around, room.limit));
                if fits {
                    wrapped.insert(n.id());
                }
            }
            wrapped
        };
        let wrapped = within(room.depth);
        // A way that follows links can pass more of the `<g>`s than there are around any one element.
        let all = wrapped.union(hidden).copied().collect();
        if wrapped.is_empty() || depth::height_wrapped(xml, &all, room.limit).is_some() { wrapped } else { within(0) }
    }

    /// Has usvg draw nothing for them, in the text `svg` of `xml`, within `room`, whose depth is what the `<g>`s
    /// around the elements `hidden` leave. Gives whether style rules have to go in the elements' `style` attributes, as
    /// they could match differently, and can.
    pub(super) fn leave_out(
        &self,
        svg: &str,
        xml: &roxmltree::Document,
        hidden: &HashSet<roxmltree::NodeId>,
        room: Room,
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
        let fitting = self.fitting(xml, hidden, room);
        let mut wrapped = HashSet::new();
        let mut wraps = Vec::new();
        let mut left_out = false;
        for &n in &self.shown {
            if fitting.contains(&n.id())
                && let Some(wrap) = Wrap::of(svg, n, edits)
            {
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
        let preserves = reaches && id_styles::can_preserve_within(svg, xml, room.styles);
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

/// What the room on each branch of a document is measured with, for each node by the number of its
/// [`roxmltree::NodeId`].
struct Branches {
    /// How many elements nest from the root down to the deepest one in it, with the `<g>`s around the hidden ones:
    /// `usize::MAX` with a link in it.
    deepest: Vec<usize>,
    /// Does a link lead to an element around it?
    in_linked: Vec<bool>,
}

impl Branches {
    /// Those of `xml`, with each of the elements `hidden` in a `<g>`. `None` when its style sheets or properties can
    /// link to other elements.
    fn of(xml: &roxmltree::Document, hidden: &HashSet<roxmltree::NodeId>) -> Option<Self> {
        let mut linked = HashSet::new();
        // Each node comes after its parent, and its number is its place in this order.
        let mut deepest: Vec<usize> = vec![];
        for n in xml.descendants() {
            if n.tag_name().name() == "style" {
                return None;
            }
            for a in n.attributes() {
                if a.name() == "href" {
                    linked.extend(svgtypes::IRI::from_str(a.value()).ok().map(|iri| iri.0));
                } else if a.value().contains("url") {
                    return None;
                }
            }
            let around = n.parent().map_or(0, |p| deepest[p.id().get_usize()]);
            deepest.push(around + usize::from(n.is_element()) + usize::from(hidden.contains(&n.id())));
        }
        for n in xml.descendants().rev() {
            let own = if n.attributes().any(|a| a.name() == "href") { usize::MAX } else { deepest[n.id().get_usize()] };
            deepest[n.id().get_usize()] = own;
            if let Some(p) = n.parent() {
                let around = &mut deepest[p.id().get_usize()];
                *around = own.max(*around);
            }
        }
        // For each node first whether a link leads to it or to an element around it.
        let mut in_linked: Vec<bool> = vec![];
        for n in xml.descendants() {
            let around = n.parent().is_some_and(|p| in_linked[p.id().get_usize()]);
            in_linked.push(around || n.attributes().any(|a| a.name() == "id" && linked.contains(a.value())));
        }
        for n in xml.descendants().rev() {
            in_linked[n.id().get_usize()] = n.parent().is_some_and(|p| in_linked[p.id().get_usize()]);
        }
        Some(Self { deepest, in_linked })
    }

    /// Is there room for a `<g>` around `n`, with `wraps` more around its ancestors, within `limit` elements? A
    /// link directly to `n` or its contents skips the `<g>`. Links into its ancestors or out of its subtree
    /// can make a deeper path through the `<g>` than this branch alone accounts for.
    fn fits(&self, n: XNode, wraps: usize, limit: usize) -> bool {
        let n = n.id().get_usize();
        !self.in_linked[n] && self.deepest[n].saturating_add(wraps) < limit
    }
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
