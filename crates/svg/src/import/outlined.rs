//! The Inner Glows and Feathers that our export wrote from the outline of their art
//! ([`crate::export::OUTLINED`]), changed back into a filter on the group of the art before usvg reads
//! them. That is how the effect of other art is written, and it comes back live as that does.
//!
//! Groups with changed art or parts ([`Looks`]) or uneven transforms keep their silhouettes, masks and filters.

use super::budget::{first_ids, link_target, reads_namespace, svg_name};
use super::css::Styles;
use super::fx::even_space;
use super::linked_uses::{is_inherited, url_ids};
use super::prepass::{Edits, has_attribute_selectors};
use super::{BLEND, HashMap, HashSet, XNode, roxmltree};
use crate::export::{FEATHER, GLOW, GLOW_OVER_ART, OUTLINED};
use crate::{FNV_SEED, fnv1a_from};
use craft_geom::Affine;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::str::FromStr;

/// The CSS property with the blend mode of an Inner Glow.
const BLEND_PROPERTY: &str = "mix-blend-mode";

/// Hashes of what the elements of a document draw, which tell whether another program changed the art or the
/// parts of an outlined effect.
struct Looks<'a, 'i> {
    /// The first element with each id.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    styles: Styles,
    /// The [`Self::hash_of`] of each element hashed so far, `None` while it is being made.
    drawn: RefCell<HashMap<roxmltree::NodeId, Option<u64>>>,
    /// The [`Self::passed_on`] of each element hashed so far.
    passed: RefCell<HashMap<roxmltree::NodeId, u64>>,
}

impl<'a, 'i> Looks<'a, 'i> {
    fn new(xml: &'a roxmltree::Document<'i>) -> Self {
        Self { ids: first_ids(xml), styles: Styles::new(xml), drawn: RefCell::default(), passed: RefCell::default() }
    }

    /// The value of [`OUTLINED`] for group `g` with an effect of `kind`: a hash of the elements in the group and
    /// of its mask, of all they link to, and of the properties they inherit. What else `g` and the elements around
    /// it set applies to the finished effect and does not count.
    fn value(&self, g: XNode<'a, 'i>, kind: &str) -> String {
        let parts = elements(g).chain(self.of(g, "mask"));
        let hash = parts.fold(FNV_SEED, |hash, n| add(hash, &self.hash_of(n).to_le_bytes()));
        format!("{kind} {hash:016x}")
    }

    /// The element `tag` that the attribute of `n` with its name links to.
    fn of(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        let link = svgtypes::FuncIRI::from_str(n.attribute(tag)?).ok()?;
        self.ids.get(link.0).copied().filter(|s| s.tag_name().name() == tag)
    }

    /// The hash of what `root` draws, with the elements in it and those they link to. Each element of the document
    /// is hashed once. A link back to an element around it does not count.
    fn hash_of(&self, root: XNode<'a, 'i>) -> u64 {
        let mut drawn = self.drawn.borrow_mut();
        let mut todo = vec![(root, false)];
        while let Some((n, is_ready)) = todo.pop() {
            if is_ready {
                let parts = self.leads_to(n).into_iter().map(|m| drawn.get(&m.id()).copied().flatten().unwrap_or_default());
                let hash = parts.fold(self.own_hash(n), |hash, part| add(hash, &part.to_le_bytes()));
                drawn.insert(n.id(), Some(hash));
            } else if let Entry::Vacant(new) = drawn.entry(n.id()) {
                new.insert(None);
                todo.push((n, true));
                todo.extend(self.leads_to(n).into_iter().map(|m| (m, false)));
            }
        }
        drawn.get(&root.id()).copied().flatten().unwrap_or_default()
    }

    /// The hash of `n` without the elements in it: its name, its settings, the properties it inherits and its text.
    fn own_hash(&self, n: XNode<'a, 'i>) -> u64 {
        let tag = n.tag_name();
        let mut hash = add(add(self.passed_on(n), tag.namespace().unwrap_or_default().as_bytes()), tag.name().as_bytes());
        self.settings(n, |name, value| {
            hash = add(hash, name.as_bytes());
            let mut from = 0;
            for id in url_ids(value) {
                hash = add(hash, value.get(from..id.start).unwrap_or_default().as_bytes());
                from = id.end;
            }
            hash = add(hash, value.get(from..).unwrap_or_default().as_bytes());
        });
        // An element counts as no text, for the place of the text around it.
        let texts = n.children().filter(|c| c.is_element() || c.is_text()).map(|c| c.text().filter(|_| c.is_text()).unwrap_or_default());
        texts.fold(hash, |hash, text| add(hash, text.as_bytes()))
    }

    /// The elements in `n`, then those it links to.
    fn leads_to(&self, n: XNode<'a, 'i>) -> Vec<XNode<'a, 'i>> {
        let mut to: Vec<_> = elements(n).chain(link_target(n, &self.ids)).collect();
        self.settings(n, |_, value| to.extend(url_ids(value).filter_map(|id| self.ids.get(value.get(id)?).copied())));
        to
    }

    /// The hash of the properties that the elements in `n` inherit from it and the elements around it. Each element
    /// of the document is read for it once.
    fn passed_on(&self, n: XNode<'a, 'i>) -> u64 {
        let mut passed = self.passed.borrow_mut();
        let (mut hash, mut new) = (FNV_SEED, vec![]);
        for a in n.ancestors().filter(XNode::is_element) {
            if let Some(known) = passed.get(&a.id()) {
                hash = *known;
                break;
            }
            new.push(a);
        }
        for a in new.into_iter().rev() {
            self.settings(a, |name, value| {
                if is_inherited(name) {
                    hash = add(add(hash, name.as_bytes()), value.as_bytes());
                }
            });
            passed.insert(a.id(), hash);
        }
        hash
    }

    /// Gives `each` the name and the value of what sets the look of `n`: its attributes, then what CSS sets by
    /// name. Names of elements and classes, and the id an `href` links to, can change without changing the look.
    fn settings(&self, n: XNode<'a, 'i>, mut each: impl FnMut(&str, &str)) {
        let counts = |name: &str| !matches!(name, "id" | "class" | "style" | "data-name" | OUTLINED);
        for a in n.attributes().filter(|a| reads_namespace(a.namespace()) && counts(a.name())) {
            let links_here = a.name() == "href" && a.value().trim_start().starts_with('#');
            each(a.name(), if links_here { "" } else { a.value() });
        }
        if self.has_css(n) {
            let declared = self.styles.declared(n);
            let mut declared: Vec<_> = declared.iter().collect();
            declared.sort_unstable();
            declared.into_iter().for_each(|(name, value)| each(name, value));
        }
    }

    /// Can CSS set anything on `n`? Most elements have none to look up, which would be kept for each of them.
    fn has_css(&self, n: XNode) -> bool {
        self.styles.has_rules() || n.has_attribute("style")
    }
}

/// `hash` continued with `bytes` and the end of them: a byte that no text has.
fn add(hash: u64, bytes: &[u8]) -> u64 {
    fnv1a_from(fnv1a_from(hash, bytes), &[0xff])
}

/// The groups of `xml` with the mark of an outlined effect, each with its mark.
fn marked<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = (XNode<'a, 'i>, roxmltree::Attribute<'a, 'i>)> {
    xml.descendants().filter(|n| n.tag_name().name() == "g").filter_map(|g| Some((g, g.attribute_node(OUTLINED)?)))
}

/// The text of `xml`, a file our export just wrote, with the hash of its art and parts in the mark of each effect
/// that reopens live, which has only the kind of the effect before. `None` without such an effect.
pub(crate) fn hashed(xml: &roxmltree::Document) -> Option<String> {
    let looks = Looks::new(xml);
    let mut edits = Edits::default();
    for (g, mark) in marked(xml).filter(|(_, mark)| [GLOW, FEATHER].contains(&mark.value())) {
        edits.replace(mark.range_value(), looks.value(g, mark.value()));
    }
    match edits.apply(xml.input_text()) {
        Cow::Owned(svg) => Some(svg),
        Cow::Borrowed(_) => None,
    }
}

/// What the outlined effects of a document are read with.
struct Parts<'a, 'i> {
    svg: &'a str,
    looks: Looks<'a, 'i>,
    /// How often each id is named after a `#`, in an attribute or a style sheet.
    named: HashMap<&'a str, usize>,
    /// The elements that [`warped`] finds.
    warped: HashSet<roxmltree::NodeId>,
}

impl<'a, 'i> Parts<'a, 'i> {
    fn new(svg: &'a str, xml: &'a roxmltree::Document<'i>) -> Self {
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
        let looks = Looks::new(xml);
        let warped = warped(xml, &looks);
        Self { svg, looks, named, warped }
    }

    /// [`Looks::of`], when nothing else links to that element and no CSS replaces the link: another
    /// program can use the element again, or copy the group with its links.
    fn own(&self, n: XNode<'a, 'i>, tag: &str) -> Option<XNode<'a, 'i>> {
        let alone = |s: &XNode<'a, 'i>| s.attribute("id").and_then(|id| self.named.get(id)) == Some(&1);
        self.looks.of(n, tag).filter(|s| alone(s) && !self.looks.styles.declared(n).contains_key(tag))
    }

    /// Does the mark of `g` have the hash of its art and its parts, so that no other program changed them?
    fn as_written(&self, g: XNode<'a, 'i>, kind: &str) -> bool {
        g.attribute(OUTLINED) == Some(self.looks.value(g, kind).as_str())
    }

    /// The Inner Glow of `g`: its silhouette goes, and its filter puts the glow over the art.
    fn glow(&self, g: XNode<'a, 'i>) -> Option<Reopened<'a>> {
        let shape = elements(g).next_back()?;
        let filter = self.own(shape, "filter")?;
        let look = self.looks.styles.declared(shape);
        // The filter takes the blend mode over from the silhouette.
        let blends_as_recorded = look.get(BLEND_PROPERTY).map(String::as_str) == filter.attribute(BLEND);
        if !self.as_written(g, GLOW) || !blends_as_recorded || look.keys().any(|k| k != BLEND_PROPERTY) {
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
        let styled = |n: XNode| !self.looks.styles.declared(n).is_empty();
        if !self.as_written(g, FEATHER) || styled(mask) || styled(shape) {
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
        let shapes = self.looks.of(g, "mask").into_iter().flat_map(elements).chain(elements(g));
        shapes.filter_map(|n| self.looks.of(n, "filter")?.attribute("id")).collect()
    }
}

/// What makes the group of an outlined effect one with a filter.
struct Reopened<'a> {
    /// The id of the filter.
    filter: &'a str,
    edits: Vec<(std::ops::Range<usize>, String)>,
}

/// Changes each outlined effect of `svg`, read as `xml`, into the filter of its group, or none of them
/// when `stretched`, as what shows the SVG can scale it unevenly, or when a style rule could match the attribute
/// written for the filter. Returns the ids of the filters of those that stay as they are.
pub(super) fn reopen<'a>(svg: &'a str, xml: &'a roxmltree::Document, edits: &mut Edits, stretched: bool) -> HashSet<&'a str> {
    let mut kept = HashSet::new();
    if !svg.contains(OUTLINED) {
        return kept;
    }
    let stays = stretched || has_attribute_selectors(xml);
    let parts = Parts::new(svg, xml);
    for (g, mark) in marked(xml) {
        // A live effect has no blur that differs by direction, and a filter kept on the group would follow
        // the stroked art.
        let filtered = g.has_attribute("filter") || parts.looks.styles.declared(g).contains_key("filter");
        let made = match mark.value().split(' ').next() {
            _ if stays || filtered || parts.warped.contains(&g.id()) => None,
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
fn warped<'a, 'i>(xml: &'a roxmltree::Document<'i>, looks: &Looks<'a, 'i>) -> HashSet<roxmltree::NodeId> {
    let warps = |n: &XNode| n.is_element() && (warps_blur(*n) || looks.has_css(*n) && looks.styles.declared(*n).contains_key("transform"));
    let mut todo: Vec<XNode> = xml.descendants().filter(warps).collect();
    let mut found = HashSet::new();
    while let Some(n) = todo.pop() {
        if !found.insert(n.id()) {
            continue;
        }
        todo.extend(elements(n));
        if svg_name(n) == Some("use") {
            todo.extend(link_target(n, &looks.ids));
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
