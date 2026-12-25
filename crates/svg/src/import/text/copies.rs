//! What `<use>` elements outside clip paths show of the texts.
//!
//! An element a `<use>` shows inherits from the `<use>`, with all it holds (SVG 2 §5.6,
//! https://www.w3.org/TR/SVG2/struct.html#UseElement). usvg does that for everything but the texts,
//! whose placeholders stand for text already read. So a `<use>` that passes other properties on to
//! a text gives way to a group with the placeholder of the text as it shows it, and one that does so
//! to a text in what it shows (a `<g>`, a `<symbol>`, another `<use>`) links to a copy of that
//! element, in a `<defs>` at the end of the SVG, which holds the placeholders of the texts there.
//! The rest of the copy is as the element is written, with no ids. A copy stands in another place,
//! where rules match differently, so the prepass writes what the style sheets set in `style`
//! attributes first ([`needs_inline_styles`]).

use std::collections::HashSet;

use super::super::budget::{is_part, link_target, svg_name};
use super::super::foreign_object::usvg_reads;
use super::super::prepass::tag_name_end;
use super::super::unused_symbols::{ELSEWHERE, SHAPES, holding};
use super::super::variables::content;
use super::*;

/// Most bytes of the elements copied for all `<use>` elements together (the file is untrusted). An
/// element that would take the copies past it is shown as it is.
const MAX_COPIED: usize = 1 << 20;

/// Most elements read to find whether a text in what a `<use>` shows differs there, for all `<use>`
/// elements together.
const MAX_READ: usize = 1 << 20;

/// The warning about the elements no copy is made of because of a limit.
pub(super) const LIMIT: &str =
    "too many or too large groups with text shown through <use> elements: the rest show their text without the properties the <use> passes on";

/// Does `xml` have style sheets, and a `<use>` of an element that holds a text, which [`text_uses`]
/// may copy? Not where an entity holds elements: it can repeat them, and each takes other styles.
pub(in crate::import) fn needs_inline_styles(xml: &roxmltree::Document) -> bool {
    if !has_sheets(xml) || !xml.descendants().any(|n| is_use(&n)) {
        return false;
    }
    let start = xml.root_element().range().start;
    if xml.descendants().any(|n| n.is_element() && n.range().start < start) {
        return false;
    }
    let ids = first_ids(xml);
    let holders = holding(xml, &ids, |n| is_text(&n));
    xml.descendants().filter(is_use).filter_map(|u| link_target(u, &ids)).any(|t| !is_text(&t) && holders.contains(&t.id()))
}

/// Does `xml` have a style sheet usvg reads with anything in it?
fn has_sheets(xml: &roxmltree::Document) -> bool {
    let is_sheet = |n: &XNode| n.has_tag_name("style") && n.attribute("type").is_none_or(|t| t == "text/css");
    xml.descendants().filter(is_sheet).any(|n| n.children().any(|c| c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty())))
}

/// Replace what each `<use>` outside clip paths shows of the texts, where it passes other
/// properties on to them (see the module docs).
#[allow(clippy::too_many_arguments)]
pub(super) fn text_uses(
    svg: &str,
    xml: &roxmltree::Document,
    style_xml: &roxmltree::Document,
    cx: &Ctx,
    copying: bool,
    slot_of: &HashMap<roxmltree::NodeId, usize>,
    slots: &mut TextSlots,
    inst: &mut Instances,
    edits: &mut Vec<(Range<usize>, String)>,
    warnings: &mut Vec<String>,
) {
    if !xml.descendants().any(|n| is_use(&n)) {
        return;
    }
    let ids = first_ids(xml);
    let mut styled: HashMap<_, _> = xml.descendants().filter(is_text).map(|n| n.id()).zip(style_xml.descendants().filter(is_text)).collect();
    styled.extend(xml.descendants().filter(is_use).map(|n| n.id()).zip(style_xml.descendants().filter(is_use)));
    let mut uses = Uses {
        svg,
        style_xml,
        cx,
        copying,
        has_sheets: has_sheets(xml),
        holders: holding(xml, &ids, |n| slot_of.contains_key(&n.id())),
        left_out: LeftOut::of(xml, &ids),
        ids,
        style_ids: first_ids(style_xml),
        styled,
        slot_of,
        slots,
        inst,
        edits,
        warnings,
        copies: HashMap::new(),
        rebound: HashSet::new(),
        copied: 0,
        read: 0,
        made: 0,
    };
    // One that nothing shows takes nothing from the limits, and those in definitions come last.
    let displayed = displayed(xml, &uses.ids, slot_of);
    let defined = |n: &XNode| n.ancestors().any(|a| a.is_element() && is_definition(a.tag_name().name()));
    let (last, first): (Vec<_>, Vec<_>) = xml.descendants().filter(is_use).filter(|n| displayed.contains(&n.id())).partition(defined);
    for u in first.into_iter().chain(last) {
        let Some(q) = qualifier(svg, u) else { continue };
        match uses.shown(cx, u) {
            Some(Shown::Text(i)) => {
                if let Some(out) = uses.text_group(q, cx, u, i, u.attribute("id")) {
                    uses.edits.push((u.range(), out));
                }
            }
            Some(Shown::Copy(k)) => {
                let link = uses.link(u, k);
                uses.edits.extend(link);
            }
            None => {}
        }
    }
}

/// Is `n` a `<use>` outside clip paths?
fn is_use(n: &XNode) -> bool {
    n.is_element()
        && n.tag_name().name() == "use"
        && n.tag_name().namespace() == Some(SVG_NS)
        && !n.ancestors().any(|a| a.is_element() && a.tag_name().name() == "clipPath")
}

/// The declarations of the namespaces element `n` has in scope and `root` lacks. `None` when a prefix
/// means something else in `n`: declaring it could change what the element declaring it is.
fn declarations(n: XNode, root: XNode) -> Option<String> {
    let known: HashMap<_, _> = root.namespaces().map(|n| (n.name(), n.uri())).collect();
    // Before anything is written: a URI can be as long as the file.
    if n.namespaces().any(|n| known.get(&n.name()).is_some_and(|uri| *uri != n.uri())) {
        return None;
    }
    let mut out = String::new();
    for namespace in n.namespaces().filter(|n| !known.contains_key(&n.name())) {
        let name = namespace.name().map_or_else(String::new, |name| format!(":{name}"));
        let _ = write!(out, " xmlns{name}=\"{}\"", xml_escape(namespace.uri()));
    }
    Some(out)
}

/// Is the element `name` one that draws nothing where it stands?
fn is_definition(name: &str) -> bool {
    ELSEWHERE.contains(&name) || matches!(name, "style" | "linearGradient" | "radialGradient")
}

/// The elements of `xml` that can show: those outside definitions, what they link to or name in a
/// `url(#…)`, and what those hold and name in turn. What a style sheet names counts as shown.
/// `shown` holds the elements a `<use>` finds by their ids; the other links find theirs in
/// [`depth::by_id`]. An element usvg doesn't read shows nothing, with all it holds, but for a text
/// with a slot (`slot_of`), as a placeholder stands for it.
fn displayed<'a, 'i>(
    xml: &'a roxmltree::Document<'i>,
    shown: &HashMap<&'a str, XNode<'a, 'i>>,
    slot_of: &HashMap<roxmltree::NodeId, usize>,
) -> HashSet<roxmltree::NodeId> {
    let named = depth::by_id(xml);
    let mut todo = vec![xml.root_element()];
    for sheet in xml.descendants().filter(|n| n.has_tag_name("style")) {
        todo.extend(sheet.children().filter_map(|c| c.text()).flat_map(urls).filter_map(|id| named.get(id).copied()));
    }
    let (mut found, mut read) = (HashSet::new(), HashSet::new());
    while let Some(n) = todo.pop() {
        if !is_read(&n, slot_of) || !found.insert(n.id()) {
            continue;
        }
        todo.extend(link_target(n, if n.tag_name().name() == "use" { shown } else { &named }));
        let flowed = is_text(&n) && n.tag_name().name() == "flowRoot";
        // Flowed text takes its style from its first paragraph.
        let paragraph = if flowed { n.descendants().find(|c| c.is_element() && c.tag_name().name() == "flowPara") } else { None };
        // What the elements around it name can be inherited. Those around one already read are read too.
        for a in paragraph.unwrap_or(n).ancestors().take_while(|a| read.insert(a.id())) {
            todo.extend(a.attributes().flat_map(|a| urls(a.value())).filter_map(|id| named.get(id).copied()));
        }
        // The spans of a text name paints of their own.
        let mut inside = if is_text(&n) && !flowed { vec![n] } else { vec![] };
        while let Some(span) = inside.pop() {
            todo.extend(span.attributes().flat_map(|a| urls(a.value())).filter_map(|id| named.get(id).copied()));
            inside.extend(span.children().filter(|c| matches!(svg_name(*c), Some("tspan" | "textPath" | "a"))));
        }
        todo.extend(shown_children(n, slot_of));
    }
    found
}

/// Is element `n` read: by usvg, or as a text with a slot (`slot_of`)?
fn is_read(n: &XNode, slot_of: &HashMap<roxmltree::NodeId, usize>) -> bool {
    is_part(n) || slot_of.contains_key(&n.id())
}

/// The children of `n` that show in it, of those that are read ([`is_read`]): none in a shape, a text
/// or a `<use>`, and in a `<switch>` only the first whose conditions hold.
fn shown_children<'a, 'i>(n: XNode<'a, 'i>, slot_of: &HashMap<roxmltree::NodeId, usize>) -> impl Iterator<Item = XNode<'a, 'i>> {
    let name = svg_name(n);
    let holds = name.is_some_and(|name| name != "use" && !SHAPES.contains(&name));
    let is_switch = name == Some("switch");
    n.children()
        .filter(move |c| holds && is_read(c, slot_of) && (!is_switch || usvg_reads(*c)))
        .take(if is_switch { 1 } else { usize::MAX })
        .filter(|c| !is_definition(c.tag_name().name()))
}

/// The ids of the `url(#…)`s in `value` ([`depth::urls`]), and in each declaration and comment of it
/// by itself: one that can't be read ends only its own.
fn urls(value: &str) -> impl Iterator<Item = &str> {
    depth::urls(value).chain(value.split([';', '{', '}', '*']).flat_map(depth::urls))
}

/// The `<use>` elements usvg leaves out because they lead back to themselves (`budget`).
#[derive(Default)]
struct LeftOut {
    /// The elements that hold a `<use>` of themselves: every `<use>` of one is left out.
    looped: HashSet<roxmltree::NodeId>,
    /// The `<use>` elements that show an element holding a `<use>` of them.
    uses: HashSet<roxmltree::NodeId>,
}

impl LeftOut {
    fn of<'a, 'i>(xml: &'a roxmltree::Document<'i>, ids: &HashMap<&'a str, XNode<'a, 'i>>) -> Self {
        let mut found = Self::default();
        let is_use = |n: &XNode| n.has_tag_name((SVG_NS, "use"));
        for n in xml.descendants().filter(is_use) {
            let Some(target) = link_target(n, ids) else { continue };
            if n.ancestors().any(|a| a == target) {
                found.looped.insert(target.id());
            }
            if is_use(&target) && link_target(target, ids).is_some_and(|shown| n.ancestors().skip(1).any(|a| a == shown)) {
                found.uses.insert(target.id());
            }
        }
        found
    }

    /// Is `<use>` `u` of element `target` left out?
    fn has(&self, u: XNode, target: XNode) -> bool {
        self.uses.contains(&u.id()) || self.looped.contains(&target.id())
    }
}

/// What a `<use>` shows in place of what it links to.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    /// The text it links to, as the text of this slot.
    Text(usize),
    /// The copy with this number of the element it links to ([`Uses::copy_id`]).
    Copy(usize),
}

/// What stands for a part of an element in a copy of it.
enum Part {
    /// The element with its own start tag, but for its id.
    Element,
    /// Nothing: it draws nothing there.
    Nothing,
    /// The placeholder of this slot, for a text.
    Text(usize),
    /// What a `<use>` shows there ([`Uses::shown`]).
    Use,
}

/// What [`text_uses`] reads and makes. `'a` is the XML usvg's text comes from, `'b` the one the
/// styles of the texts are read from.
struct Uses<'r, 'a, 'i, 'b, 'j> {
    svg: &'r str,
    style_xml: &'b roxmltree::Document<'j>,
    /// The styles of the document's elements where they stand.
    cx: &'r Ctx,
    /// Are copies made at all?
    copying: bool,
    /// Are there style sheets left, which may not match a copy as they match the element?
    has_sheets: bool,
    /// The elements that hold or show a text that has a slot.
    holders: HashSet<roxmltree::NodeId>,
    left_out: LeftOut,
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    style_ids: HashMap<&'b str, XNode<'b, 'j>>,
    /// The element of `style_xml` for each text and each `<use>`.
    styled: HashMap<roxmltree::NodeId, XNode<'b, 'j>>,
    slot_of: &'r HashMap<roxmltree::NodeId, usize>,
    slots: &'r mut TextSlots,
    inst: &'r mut Instances,
    edits: &'r mut Vec<(Range<usize>, String)>,
    warnings: &'r mut Vec<String>,
    /// The copy made of each element for what it inherits ([`Ctx::environment`]); `None` where the
    /// element itself serves.
    copies: HashMap<(roxmltree::NodeId, usize), Option<usize>>,
    /// The elements whose children can't be copied, for the namespaces in scope ([`declarations`]).
    rebound: HashSet<roxmltree::NodeId>,
    /// The bytes of the elements copied so far, up to [`MAX_COPIED`].
    copied: usize,
    /// The elements read for copies so far, up to [`MAX_READ`].
    read: usize,
    /// How many copies have been written.
    made: usize,
}

impl<'a, 'i> Uses<'_, 'a, 'i, '_, '_> {
    /// What `<use>` `u` in the styles `cx` shows in place of what it links to; `None` where that
    /// serves as it is.
    fn shown(&mut self, cx: &Ctx, u: XNode<'a, 'i>) -> Option<Shown> {
        let target = link_target(u, &self.ids)?;
        let Some(&shared) = self.slot_of.get(&target.id()) else { return self.copy(cx, u, target).map(Shown::Copy) };
        let (style_u, style_t) = (*self.styled.get(&u.id())?, *self.styled.get(&target.id())?);
        let i = use_slot(cx, self.style_xml, self.slots, self.inst, shared, style_t, style_u, self.warnings);
        (i != shared).then_some(Shown::Text(i))
    }

    /// Can `<use>` `u` show its text otherwise in the styles `cx` than where it stands? For one that
    /// shows a container, what it passes on tells: comparing copies would write one for each place.
    fn differs(&mut self, cx: &Ctx, u: XNode<'a, 'i>) -> bool {
        let Some(target) = link_target(u, &self.ids) else { return false };
        if self.slot_of.contains_key(&target.id()) {
            return self.shown(cx, u) != self.shown(self.cx, u);
        }
        self.holders.contains(&target.id())
            && self.styled.get(&u.id()).is_some_and(|style_u| cx.environment(*style_u) != self.cx.environment(*style_u))
    }

    /// The group that takes the place of `<use>` `u`, written with namespace prefix `q`, with the
    /// text it links to as that of slot `i`. The group's id is `id`.
    fn text_group(&self, q: &str, cx: &Ctx, u: XNode<'a, 'i>, i: usize, id: Option<&str>) -> Option<String> {
        let t = link_target(u, &self.ids)?;
        let mut out = String::new();
        use_group(&mut out, q, cx, u, *self.styled.get(&u.id())?, id);
        out.push_str(&self.text(q, t, i)?);
        let _ = write!(out, "</{q}g>");
        Some(out)
    }

    /// The placeholder for text `t` as that of slot `i`.
    fn text(&self, q: &str, t: XNode<'a, 'i>, i: usize) -> Option<String> {
        let mut out = String::new();
        let (text, paints) = (self.slots.texts.get(i)?, self.inst.paints.get(i)?);
        placeholder(&mut out, q, &self.cx.css, t, *self.styled.get(&t.id())?, &self.slots.prefix, i, text.marker, paints, false);
        Some(out)
    }

    fn copy_id(&self, k: usize) -> String {
        format!("{}copy-{k}", self.slots.prefix)
    }

    /// The edits that link `<use>` `u` to copy `k`.
    fn link(&self, u: XNode, k: usize) -> Vec<(Range<usize>, String)> {
        u.attributes().filter(|a| a.name() == "href").map(|a| (a.range_value(), format!("#{}", self.copy_id(k)))).collect()
    }

    /// Add `warning`, once.
    fn warn(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    /// Add the warning that [`MAX_COPIED`] or [`MAX_READ`] is reached.
    fn warn_of_limit(&mut self) {
        self.warn(LIMIT.into());
    }

    /// The copy of element `c` that `<use>` `u` in the styles `cx` shows; `None` where the element
    /// itself serves, or usvg leaves the `<use>` out.
    fn copy(&mut self, cx: &Ctx, u: XNode<'a, 'i>, c: XNode<'a, 'i>) -> Option<usize> {
        if !self.copying || !self.holders.contains(&c.id()) || self.left_out.has(u, c) {
            return None;
        }
        // An entity holds it: each place that repeats it would show the same copy.
        if u.range().start < u.document().root_element().range().start {
            return None;
        }
        let style_u = *self.styled.get(&u.id())?;
        let style_c = match self.styled.get(&c.id()) {
            Some(n) => *n,
            None => self.style_ids.get(c.attribute("id")?).copied().filter(|n| n.tag_name() == c.tag_name())?,
        };
        // A longer way back to an element being shown: nothing can inherit from itself.
        if cx.lineage(style_u).any(|a| a == style_c) {
            return None;
        }
        let key = (c.id(), cx.environment(style_u));
        if style_c.parent_element().is_some_and(|p| self.cx.environment(p) == key.1) {
            return None;
        }
        if let Some(copy) = self.copies.get(&key) {
            return *copy;
        }
        // `<use>` elements that lead back to this one find the element itself.
        self.copies.insert(key, None);
        let copy = self.make_copy(&cx.instance(style_c, style_u), c);
        self.copies.insert(key, copy);
        copy
    }

    /// Write a copy of element `c`, in the styles `cx`, if a text in it differs there. `None` when
    /// none does, when its source can't be copied (an entity holds part of it), past
    /// [`MAX_COPIED`] or [`MAX_READ`], or with style sheets left.
    fn make_copy(&mut self, cx: &Ctx, c: XNode<'a, 'i>) -> Option<usize> {
        let holds = |outer: &Range<usize>, inner: &Range<usize>| outer.start <= inner.start && inner.end <= outer.end;
        // No `<use>` shows what is at the end of the SVG, so the copies there are only read once.
        let root = c.document().root_element();
        let q = qualifier(self.svg, root)?;
        let range = c.range();
        let around = c.parent_element()?;
        if c == root || !holds(&root.range(), &range) || self.rebound.contains(&around.id()) {
            return None;
        }
        let at = content(self.svg, root)?.end;

        let mut parts = vec![];
        let mut differs = false;
        let mut past = range.start;
        // The one child, if any, that each shape and each `<switch>` shows ([`shown_children`]).
        let mut only = HashMap::new();
        for n in c.descendants().filter(XNode::is_element) {
            let r = n.range();
            if !holds(&range, &r) {
                return None;
            }
            self.read += 1;
            if self.read > MAX_READ {
                self.warn_of_limit();
                return None;
            }
            if r.start < past {
                continue;
            }
            let q = qualifier(self.svg, n)?;
            let hidden = n.parent().and_then(|p| only.get(&p.id())).is_some_and(|shown| *shown != Some(n.id()));
            let part = if hidden {
                Part::Nothing
            } else if let Some(&shared) = self.slot_of.get(&n.id()) {
                let style_t = *self.styled.get(&n.id())?;
                let i = instance_slot(cx, self.style_xml, self.slots, self.inst, shared, style_t, self.warnings);
                differs |= i != shared;
                Part::Text(i)
            } else if !is_part(&n) || is_definition(n.tag_name().name()) && n != c {
                Part::Nothing
            } else if is_use(&n) {
                // In the copy, one usvg leaves out would no longer lead back to itself.
                if link_target(n, &self.ids).is_some_and(|target| self.left_out.has(n, target)) {
                    Part::Nothing
                } else {
                    differs |= self.differs(cx, n);
                    Part::Use
                }
            } else {
                if svg_name(n).is_some_and(|name| name == "switch" || SHAPES.contains(&name)) {
                    only.insert(n.id(), shown_children(n, self.slot_of).next().map(|c| c.id()));
                }
                Part::Element
            };
            // What is in the others is replaced with them, or usvg doesn't read it.
            if !matches!(part, Part::Element) {
                past = r.end;
            }
            parts.push((n, q, part));
        }
        if !differs {
            return None;
        }
        if self.has_sheets {
            self.warn(
                "the style sheets could not be written in the elements: text in a group a <use> shows doesn't take the properties the <use> passes on"
                    .into(),
            );
            return None;
        }
        let names: usize = around.namespaces().map(|n| n.name().map_or(0, str::len) + n.uri().len()).sum();
        let copied = self.copied.saturating_add(range.len()).saturating_add(names);
        if copied > MAX_COPIED {
            self.warn_of_limit();
            return None;
        }

        let Some(declared) = declarations(around, root) else {
            self.rebound.insert(around.id());
            return None;
        };
        // Only what is written counts towards the limit, and what this links to is copied only now: an
        // element that is not copied leaves no copies of that behind.
        self.copied = copied;
        let k = self.made;
        self.made += 1;
        let id = self.copy_id(k);
        let mut edits = vec![];
        for (n, q, part) in parts {
            let id = (n == c).then_some(id.as_str());
            match part {
                Part::Element => self.start_tag(n, id, &mut edits),
                Part::Use => match self.shown(cx, n) {
                    None => self.start_tag(n, id, &mut edits),
                    Some(Shown::Copy(shown)) => {
                        self.start_tag(n, id, &mut edits);
                        edits.extend(self.link(n, shown));
                    }
                    Some(Shown::Text(i)) => edits.push((n.range(), self.text_group(q, cx, n, i, id)?)),
                },
                Part::Text(i) => edits.push((n.range(), self.text(q, n, i)?)),
                Part::Nothing => edits.push((n.range(), String::new())),
            }
        }
        self.edits.push((at..at, format!("<{q}defs{declared}>{}</{q}defs>", edited(self.svg, range, edits))));
        self.slots.has_copies = true;
        Some(k)
    }

    /// The edits that make the start tag of element `n` that of its copy: with the id `id` or none.
    fn start_tag(&self, n: XNode, id: Option<&str>, edits: &mut Vec<(Range<usize>, String)>) {
        edits.extend(n.attributes().filter(|a| a.name() == "id").map(|a| (a.range(), String::new())));
        if let Some(id) = id {
            let at = tag_name_end(self.svg, n);
            edits.push((at..at, format!(" id=\"{}\"", xml_escape(id))));
        }
    }
}
