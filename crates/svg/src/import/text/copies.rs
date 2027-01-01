//! What `<use>` elements outside clip paths show of the texts.
//!
//! An element a `<use>` shows inherits from the `<use>`, with all it holds (SVG 2 §5.6,
//! https://www.w3.org/TR/SVG2/struct.html#UseElement). usvg does that for everything but the texts,
//! whose placeholders stand for text already read. So a `<use>` that passes other properties on to
//! a text gives way to a group with the placeholder of the text as it shows it, and one that does so
//! to a text in what it shows (a `<g>`, a `<symbol>`, another `<use>`) links to a copy of that
//! element, in a `<defs>` at the end of the SVG, which holds the placeholders of the texts there.
//! A `<use>` in another viewport, or one that gives what it shows another size, does the same for a
//! text with lengths in percent. The rest of the copy is as the element is written, with no ids. A copy
//! stands in another place, where rules match differently, so the prepass writes what the style sheets
//! set in `style` attributes first ([`needs_inline_styles`]).

use super::super::budget::{is_part, link_target, svg_name};
use super::super::prepass::tag_name_end;
use super::super::unused_symbols::{ELSEWHERE, SHAPES, holding};
use super::super::variables::content;
use super::*;

/// Most bytes of the elements copied for all `<use>` elements together, for each chunk of the drawing being
/// imported (the file is untrusted). An element that would take the copies past it is shown as it is.
const MAX_COPIED: usize = 1 << 20;

/// Most elements read to find whether a text in what a `<use>` shows differs there, for all `<use>`
/// elements together, for each chunk of the drawing being imported.
const MAX_READ: usize = 1 << 20;

/// The warning about the elements no copy is made of because of a limit.
pub(super) const LIMIT: &str =
    "too many or too large groups with text shown through <use> elements: the rest show their text without the properties the <use> passes on";

/// The warning about the elements no copy is made of because rules may not match it as they match them.
const SHEETS: &str =
    "the style sheets could not be written in the elements: text in a group a <use> shows doesn't take the properties the <use> passes on";

/// The warning about the elements no copy is made of because of the namespaces around them ([`rebinds`]).
const REBOUND: &str =
    "a namespace prefix means something else around a group with text: text a <use> shows there doesn't take the properties the <use> passes on";

/// The warning about the elements no copy is made of because an entity holds part of them or the `<use>`.
const ENTITY: &str =
    "an XML entity holds a <use> of a group with text, or part of the group: its text doesn't take the properties the <use> passes on";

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

/// The `<use>` elements of `xml` outside clip paths that show a text: those that link to one, and those
/// that link to one of these.
pub(in crate::import) fn uses_of_texts(xml: &roxmltree::Document) -> HashSet<roxmltree::NodeId> {
    let mut found = HashSet::new();
    if !xml.descendants().any(|n| is_use(&n)) {
        return found;
    }
    let ids = first_ids(xml);
    let mut shown_by: HashMap<roxmltree::NodeId, Vec<XNode>> = HashMap::new();
    let mut todo = vec![];
    for u in xml.descendants().filter(is_use) {
        match link_target(u, &ids) {
            Some(target) if is_text(&target) => todo.push(u),
            Some(target) => shown_by.entry(target.id()).or_default().push(u),
            None => {}
        }
    }
    while let Some(u) = todo.pop() {
        if found.insert(u.id()) {
            todo.extend(shown_by.remove(&u.id()).into_iter().flatten());
        }
    }
    found
}

/// Does `xml` have a style sheet usvg reads with anything in it?
fn has_sheets(xml: &roxmltree::Document) -> bool {
    let is_sheet = |n: &XNode| n.has_tag_name("style") && n.attribute("type").is_none_or(|t| t == "text/css");
    xml.descendants().filter(is_sheet).any(|n| n.children().any(|c| c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty())))
}

/// Which contexts select each switch label, and whether it is selected in the source.
type Switches = HashMap<roxmltree::NodeId, (foreign_object::Selection, bool)>;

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
    switches: Switches,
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
        checked: HashSet::new(),
        left_out: LeftOut::of(xml, &ids),
        ids,
        style_ids: first_ids(style_xml),
        styled,
        slot_of,
        reader: Reader {
            switches,
            slot_of,
            css: if std::ptr::addr_eq(xml, style_xml) { cx.css.clone() } else { Rc::new(Styles::new(xml)) },
            displayed: RefCell::default(),
        },
        slots,
        inst,
        edits,
        warnings,
        copies: HashMap::new(),
        divided: HashSet::new(),
        root_names: xml.root_element().namespaces().map(|n| (n.name(), n.uri())).collect(),
        names: HashMap::new(),
        copied: 0,
        read: 0,
        refused_work: 0,
        refused_read: 0,
        made: 0,
    };
    // One that nothing shows takes nothing from the limits. Those that link to a text come before those
    // that need a copy, and of each those in definitions come last.
    let displayed = displayed(xml, &uses.ids, &uses.reader, &uses.styled, &cx.css);
    let defined = |n: &XNode| n.ancestors().any(|a| a.is_element() && is_definition(a.tag_name().name()));
    let links_to_text = |n: &XNode| link_target(*n, &uses.ids).is_some_and(|t| slot_of.contains_key(&t.id()));
    let mut shown: Vec<_> = xml.descendants().filter(is_use).filter(|n| displayed.contains(&n.id())).collect();
    shown.sort_by_cached_key(|n| (!links_to_text(n), defined(n)));
    for u in shown {
        let Some(q) = qualifier(svg, u) else { continue };
        match uses.shown(cx, u) {
            Some(Shown::Omitted) => uses.edits.push((u.range(), String::new())),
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

/// Does a prefix of the root element, whose namespaces are `known`, mean something else in `n`?
/// Declaring it could then change what the element declaring it is.
fn rebinds(n: XNode, known: &HashMap<Option<&str>, &str>) -> bool {
    n.namespaces().any(|n| known.get(&n.name()).is_some_and(|uri| *uri != n.uri()))
}

/// The declarations of the namespaces element `n` has in scope and the root element, whose namespaces
/// are `known`, lacks.
fn declarations(n: XNode, known: &HashMap<Option<&str>, &str>) -> String {
    let mut out = String::new();
    for namespace in n.namespaces().filter(|n| !known.contains_key(&n.name())) {
        let name = namespace.name().map_or_else(String::new, |name| format!(":{name}"));
        let _ = write!(out, " xmlns{name}=\"{}\"", xml_escape(namespace.uri()));
    }
    out
}

/// Is the element `name` one that draws nothing where it stands?
fn is_definition(name: &str) -> bool {
    ELSEWHERE.contains(&name) || matches!(name, "style" | "linearGradient" | "radialGradient")
}

/// The children of a text or of a span of one that are spans, displayed or not.
fn spans<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    n.children().filter(|c| matches!(svg_name(*c), Some("tspan" | "textPath" | "a")))
}

/// The elements of `xml` that can show: those outside definitions, what they link to or name in a
/// `url(#…)`, and what those hold and name in turn. What a style sheet names counts as shown.
/// `shown` holds the elements a `<use>` finds by their ids; the other links find theirs in
/// [`depth::by_id`]. An element usvg leaves out ([`Reader::shows`]) shows nothing, with all it holds.
/// `styled` holds the element each text takes its styles from, in the document of `css`.
fn displayed<'a, 'i>(
    xml: &'a roxmltree::Document<'i>,
    shown: &HashMap<&'a str, XNode<'a, 'i>>,
    reader: &Reader,
    styled: &HashMap<roxmltree::NodeId, XNode>,
    css: &Styles,
) -> HashSet<roxmltree::NodeId> {
    let named = depth::by_id(xml);
    let mut todo = vec![xml.root_element()];
    for sheet in xml.descendants().filter(|n| n.has_tag_name("style")) {
        todo.extend(sheet.children().filter_map(|c| c.text()).flat_map(urls).filter_map(|id| named.get(id).copied()));
    }
    let (mut found, mut read) = (HashSet::new(), HashSet::new());
    while let Some(n) = todo.pop() {
        if !reader.shows(&n) || !found.insert(n.id()) {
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
        // The spans of a text name paints of their own. One that isn't displayed where the text takes its
        // styles from is no part of the text, with all it holds.
        let mut inside: Vec<_> = styled.get(&n.id()).filter(|_| is_text(&n) && !flowed).map(|t| (n, *t)).into_iter().collect();
        while let Some((span, style_span)) = inside.pop() {
            todo.extend(span.attributes().flat_map(|a| urls(a.value())).filter_map(|id| named.get(id).copied()));
            inside.extend(spans(span).zip(spans(style_span)).filter(|(_, style_c)| is_inline(css, *style_c)));
        }
        todo.extend(reader.children(n));
    }
    found
}

/// What of the XML usvg's text comes from is read and shows.
struct Reader<'r> {
    switches: Switches,
    slot_of: &'r HashMap<roxmltree::NodeId, usize>,
    /// The styles of the XML as usvg reads it.
    css: Rc<Styles>,
    /// What [`Self::displays`] says of each element asked about.
    displayed: RefCell<HashMap<roxmltree::NodeId, bool>>,
}

impl Reader<'_> {
    fn reference_only(&self, n: XNode) -> bool {
        self.switches.get(&n.id()).is_some_and(|&(_, inline)| !inline)
    }

    /// Is element `n` read: by usvg, or as a text with a slot (`slot_of`)?
    fn reads(&self, n: &XNode) -> bool {
        is_part(n) || self.slot_of.contains_key(&n.id())
    }

    /// Is element `n` displayed, by its own `display` alone? usvg doesn't look at that of a definition.
    fn displays(&self, n: &XNode) -> bool {
        *self.displayed.borrow_mut().entry(n.id()).or_insert_with(|| is_definition(n.tag_name().name()) || self.css.display_in_usvg(*n) != "none")
    }

    // A converted label no longer requires the XHTML extension, just like its placeholder.
    fn accepts(&self, n: XNode) -> bool {
        usvg_reads(n) || is_foreign(n) && self.slot_of.contains_key(&n.id())
    }

    /// Does element `n` show where something shows what it stands in, or links to it? Not one that isn't
    /// displayed or whose conditions don't hold, which usvg doesn't look at in a definition either.
    fn shows(&self, n: &XNode) -> bool {
        self.reads(n) && (is_definition(n.tag_name().name()) || self.accepts(*n)) && self.displays(n)
    }

    /// The children of `n` that stand in it, displayed or not: none in a shape, a text or a `<use>`, and
    /// in a `<switch>` only the first whose conditions hold.
    fn standing<'a, 'i>(&self, n: XNode<'a, 'i>, selects: impl Fn(XNode<'a, 'i>) -> bool) -> impl Iterator<Item = XNode<'a, 'i>> {
        let name = svg_name(n);
        let holds = name.is_some_and(|name| name != "use" && !SHAPES.contains(&name));
        let is_switch = name == Some("switch");
        n.children()
            .filter(move |c| holds && self.reads(c) && (!is_switch || selects(*c) && self.accepts(*c)))
            .take(if is_switch { 1 } else { usize::MAX })
            .filter(|c| !is_definition(c.tag_name().name()) && self.accepts(*c))
    }

    /// The children of `n` that show in it ([`Self::standing`]).
    fn children<'a, 'i>(&self, n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
        self.standing(n, |c| !self.reference_only(c)).filter(move |c| self.displays(c))
    }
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
    /// Reusing the source would expose text hidden in this instance.
    Omitted,
    /// The text it links to, as the text of this slot.
    Text(usize),
    /// The copy with this number of the element it links to ([`Uses::copy_id`]).
    Copy(usize),
}

/// What stands for a part of an element in a copy of it.
#[derive(PartialEq)]
enum Part {
    /// The element with its own start tag, but for its id.
    Element,
    /// Nothing: it draws nothing there.
    Nothing,
    /// The placeholder of this slot, for a text.
    Text(usize),
    /// The placeholder of this slot, for a text in an element that isn't displayed.
    Undisplayed(usize),
    /// What a `<use>` shows there ([`Uses::shown`]).
    Use,
}

/// How an element stands in one that is copied.
#[derive(Clone, Copy)]
enum Held {
    /// It shows.
    Shown,
    /// It isn't displayed, or is in one that isn't: the copy keeps it as it is.
    Undisplayed,
    /// It draws nothing there, whatever its styles are: the copy leaves it out.
    LeftOut,
}

/// Elements in document order, each with its namespace prefix and what stands for it.
type Parts<'r, 'a, 'i> = Vec<(XNode<'a, 'i>, &'r str, Part)>;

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
    /// Nodes already checked for missing labels in unchanged references.
    checked: HashSet<roxmltree::NodeId>,
    left_out: LeftOut,
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    style_ids: HashMap<&'b str, XNode<'b, 'j>>,
    /// The element of `style_xml` for each text and each `<use>`.
    styled: HashMap<roxmltree::NodeId, XNode<'b, 'j>>,
    slot_of: &'r HashMap<roxmltree::NodeId, usize>,
    reader: Reader<'r>,
    slots: &'r mut TextSlots,
    inst: &'r mut Instances,
    edits: &'r mut Vec<(Range<usize>, String)>,
    warnings: &'r mut Vec<String>,
    /// The copy made of each element for what it passes on to its texts ([`Ctx::environment`]); `None`
    /// where the element itself serves.
    copies: HashMap<(roxmltree::NodeId, usize), Option<usize>>,
    /// The elements an entity holds part of, which can't be copied.
    divided: HashSet<roxmltree::NodeId>,
    /// The namespaces the root element has in scope, by prefix.
    root_names: HashMap<Option<&'a str>, &'a str>,
    /// What [`Self::names`] says of each element asked about.
    names: HashMap<roxmltree::NodeId, Option<usize>>,
    /// The bytes of the elements copied so far, up to [`MAX_COPIED`].
    copied: usize,
    /// The elements read for copies so far, and the namespaces around them, up to [`MAX_READ`].
    read: usize,
    /// The [`Instances::work`] and the elements read so far for the warnings about elements that get
    /// no copy ([`Self::refuse`]), each up to a limit of its own as high as that for the copies.
    refused_work: usize,
    refused_read: usize,
    /// How many copies have been written.
    made: usize,
}

impl<'r, 'a, 'i, 'b, 'j> Uses<'r, 'a, 'i, 'b, 'j> {
    /// What `<use>` `u` in the styles `cx` shows in place of what it links to; `None` where that
    /// serves as it is.
    fn shown(&mut self, cx: &Ctx, u: XNode<'a, 'i>) -> Option<Shown> {
        let target = link_target(u, &self.ids).filter(|t| self.reader.shows(t))?;
        let Some(&shared) = self.slot_of.get(&target.id()) else { return self.copy(cx, u, target).map(Shown::Copy) };
        let (style_u, style_t) = (*self.styled.get(&u.id())?, *self.styled.get(&target.id())?);
        let Some(i) = use_slot(cx, self.style_xml, self.slots, self.inst, shared, style_t, style_u, self.warnings) else {
            return Some(Shown::Omitted);
        };
        (i != shared || self.reader.reference_only(target)).then_some(Shown::Text(i))
    }

    /// Can `<use>` `u` show its text otherwise in the styles `cx` than where it stands, or place it
    /// otherwise? Where a length in percent places one, a text has slots of its own in each viewport
    /// ([`Ctx::environment`]), so those tell both. For a `<use>` that shows a container, what that passes
    /// on to its texts tells: comparing copies would write one for each place.
    fn differs(&mut self, cx: &Ctx, u: XNode<'a, 'i>) -> bool {
        let Some(target) = link_target(u, &self.ids).filter(|t| self.reader.shows(t)) else { return false };
        if self.slot_of.contains_key(&target.id()) {
            return self.shown(cx, u) != self.shown(self.cx, u);
        }
        if !self.holders.contains(&target.id()) {
            return false;
        }
        let passed_on = |cx: &Ctx| self.as_shown(cx, u, target).map(|(shown, style_t)| shown.environment(style_t));
        matches!((passed_on(cx), passed_on(self.cx)), (Some(there), Some(here)) if there != here)
    }

    /// The styles of element `c` and what it holds as `<use>` `u` in the styles `cx` shows it, and the
    /// element of `style_xml` for `c`. `None` without one, and when the `<use>` is in or shown by `c`:
    /// nothing can inherit from itself.
    fn as_shown(&self, cx: &Ctx, u: XNode<'a, 'i>, c: XNode<'a, 'i>) -> Option<(Ctx, XNode<'b, 'j>)> {
        let style_u = *self.styled.get(&u.id())?;
        let style_c = match self.styled.get(&c.id()) {
            Some(n) => *n,
            None => self.style_ids.get(c.attribute("id")?).copied().filter(|n| n.tag_name() == c.tag_name())?,
        };
        let leads_back = cx.lineage(style_u).any(|a| a == style_c);
        (!leads_back).then(|| (cx.instance(style_c, style_u), style_c))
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
        placeholder(&mut out, q, &self.cx.css, t, *self.styled.get(&t.id())?, &self.slots.prefix, i, text, paints, false);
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
        let (shown, style_c) = self.as_shown(cx, u, c)?;
        let key = (c.id(), shown.environment(style_c));
        if self.cx.environment(style_c) == key.1 {
            // No instance will be built to report an overflowing label. Walk only
            // displayed children, including the selected branch of each switch.
            if !self.inst.templates.is_empty() {
                let mut todo = vec![c];
                while let Some(n) = todo.pop() {
                    if !self.checked.insert(n.id()) {
                        continue;
                    }
                    if let Some(&slot) = self.slot_of.get(&n.id()) {
                        if self.inst.templates.get(&slot) == Some(&true) {
                            self.inst.omitted.insert(slot);
                        }
                    } else {
                        todo.extend(self.reader.children(n));
                    }
                }
            }
            return None;
        }
        // An entity holds it: each place that repeats it would show the same copy.
        if u.range().start < u.document().root_element().range().start {
            self.refuse(&shown, c, ENTITY);
            return None;
        }
        if let Some(copy) = self.copies.get(&key) {
            return *copy;
        }
        // `<use>` elements that lead back to this one find the element itself.
        self.copies.insert(key, None);
        let copy = self.make_copy(&shown, c);
        self.copies.insert(key, copy);
        copy
    }

    /// Add `warning` if a text in element `c`, which gets no copy, differs in the styles `cx`. Finding
    /// out takes nothing from what is left for the copies, and is not done again once it is added.
    fn refuse(&mut self, cx: &Ctx, c: XNode<'a, 'i>, warning: &str) {
        if self.warnings.iter().any(|w| w == warning) {
            return;
        }
        std::mem::swap(&mut self.inst.work, &mut self.refused_work);
        std::mem::swap(&mut self.read, &mut self.refused_read);
        let differs = self.parts(cx, c, true).is_some();
        std::mem::swap(&mut self.inst.work, &mut self.refused_work);
        std::mem::swap(&mut self.read, &mut self.refused_read);
        if differs {
            self.warn(warning.into());
        }
    }

    /// The bytes of the namespaces that what is in element `around` has in scope; `None` when it can't
    /// be copied for them ([`rebinds`]).
    fn names(&mut self, around: XNode<'a, 'i>) -> Option<usize> {
        if let Some(bytes) = self.names.get(&around.id()) {
            return *bytes;
        }
        self.read = self.read.saturating_add(around.namespaces().count());
        let bytes: Option<usize> = if rebinds(around, &self.root_names) {
            None
        } else {
            Some(around.namespaces().map(|n| n.name().map_or(0, str::len) + n.uri().len()).sum())
        };
        self.names.insert(around.id(), bytes);
        bytes
    }

    /// Write a copy of element `c`, in the styles `cx`, if a text in it differs there. `None` when
    /// none does, when its source can't be copied (an entity holds part of it, or a prefix means
    /// something else around it), past [`MAX_COPIED`] or [`MAX_READ`], or with style sheets left.
    fn make_copy(&mut self, cx: &Ctx, c: XNode<'a, 'i>) -> Option<usize> {
        // No `<use>` shows what is at the end of the SVG, so the copies there are only read once.
        let root = c.document().root_element();
        let q = qualifier(self.svg, root)?;
        let range = c.range();
        let around = c.parent_element()?;
        if self.read > chunks::count(MAX_READ) {
            self.warn_of_limit();
            return None;
        }
        // Before its texts are built: one that can't be copied leaves the work to the others.
        let names = self.names(around);
        let bytes = range.len().saturating_add(names.unwrap_or(0));
        let copied = self.copied.saturating_add(bytes);
        let refused = if !holds(&root.range(), &range) || self.divided.contains(&c.id()) {
            Some(ENTITY)
        } else if self.has_sheets {
            Some(SHEETS)
        } else if names.is_none() {
            Some(REBOUND)
        } else {
            let more = (bytes as u64).saturating_mul(chunks::WRITTEN_COPIES);
            chunks::fits(copied as u64, MAX_COPIED as u64, more).err().map(|past| match past {
                Past::Limit => LIMIT,
                Past::Memory => NO_ROOM_FOR_INSTANCES,
            })
        };
        if let Some(warning) = refused {
            self.refuse(cx, c, warning);
            return None;
        }
        let parts = self.parts(cx, c, false)?;
        let at = content(self.svg, root)?.end;
        let declared = declarations(around, &self.root_names);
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
                    Some(Shown::Omitted) => edits.push((n.range(), String::new())),
                    None => self.start_tag(n, id, &mut edits),
                    Some(Shown::Copy(shown)) => {
                        self.start_tag(n, id, &mut edits);
                        edits.extend(self.link(n, shown));
                    }
                    Some(Shown::Text(i)) => edits.push((n.range(), self.text_group(q, cx, n, i, id)?)),
                },
                Part::Text(i) | Part::Undisplayed(i) => edits.push((n.range(), self.text(q, n, i)?)),
                Part::Nothing => edits.push((n.range(), String::new())),
            }
        }
        self.edits.push((at..at, format!("<{q}defs{declared}>{}</{q}defs>", edited(self.svg, range, edits))));
        self.slots.has_copies = true;
        Some(k)
    }

    /// The elements in `n`, which itself stands as `held` says, each with how it does.
    fn held(&self, cx: &Ctx, n: XNode<'a, 'i>, held: Held) -> Vec<(XNode<'a, 'i>, Held)> {
        let mut standing = self
            .reader
            .standing(n, |c| {
                self.reader
                    .switches
                    .get(&c.id())
                    .is_none_or(|&(selection, _)| self.styled.get(&c.id()).is_some_and(|t| cx.selects_label(*t, selection)))
            })
            .peekable();
        let mut held_there = |c: &XNode| {
            if standing.next_if(|s| s.id() == c.id()).is_none() {
                Held::LeftOut
            } else if matches!(held, Held::Shown) && !self.reader.displays(c) {
                Held::Undisplayed
            } else {
                held
            }
        };
        n.children().filter(XNode::is_element).map(|c| (c, held_there(&c))).collect()
    }

    /// What stands for each part of element `c` in a copy of it in the styles `cx`. `None` when no text
    /// in it differs there, past [`MAX_READ`], and when an entity holds part of it. With `asking`,
    /// only whether a text differs counts: an entity can hold it, and the first that does ends it.
    fn parts(&mut self, cx: &Ctx, c: XNode<'a, 'i>, asking: bool) -> Option<Parts<'r, 'a, 'i>> {
        let range = c.range();
        let mut parts = vec![];
        let mut differs = false;
        let mut todo = vec![(c, Held::Shown)];
        while let Some((n, held)) = todo.pop() {
            self.read = self.read.saturating_add(1);
            if self.read > chunks::count(MAX_READ) {
                self.warn_of_limit();
                return None;
            }
            let q = qualifier(self.svg, n).filter(|_| holds(&range, &n.range()));
            if q.is_none() && !asking {
                self.divided.insert(c.id());
                self.refuse(cx, c, ENTITY);
                return None;
            }
            // In the copy, a `<use>` usvg leaves out would no longer lead back to itself.
            let left_out = || is_use(&n) && link_target(n, &self.ids).is_some_and(|target| self.left_out.has(n, target));
            let part = match (held, self.slot_of.get(&n.id())) {
                (Held::LeftOut, _) => Part::Nothing,
                (Held::Shown, Some(&shared)) => Part::Text(shared),
                (Held::Undisplayed, Some(&shared)) => Part::Undisplayed(shared),
                _ if left_out() => Part::Nothing,
                (Held::Shown, None) if is_use(&n) => Part::Use,
                _ => Part::Element,
            };
            // A switch can change branches without any change to the label's text.
            if let Some(&(_, inline)) = self.reader.switches.get(&n.id()) {
                differs |= inline == matches!(held, Held::LeftOut);
            }
            if asking {
                differs |= match part {
                    Part::Text(shared) => self.instance(cx, n, shared)? != Part::Text(shared),
                    Part::Use => self.differs(cx, n),
                    Part::Element | Part::Nothing | Part::Undisplayed(_) => false,
                };
                if differs {
                    return Some(parts);
                }
            }
            // What is in the others is replaced with them, or usvg doesn't read it.
            if matches!(part, Part::Element) && !is_use(&n) {
                todo.extend(self.held(cx, n, held).into_iter().rev());
            }
            parts.push((n, q.unwrap_or_default(), part));
        }
        if asking {
            return None;
        }
        // Only now that all of it can be copied: building the texts takes from the work left for them.
        for (n, _, part) in &mut parts {
            match part {
                Part::Text(i) => {
                    let shared = *i;
                    *part = self.instance(cx, *n, shared)?;
                    differs |= *part != Part::Text(shared);
                }
                Part::Use => differs |= self.differs(cx, *n),
                Part::Element | Part::Nothing | Part::Undisplayed(_) => {}
            }
        }
        differs.then_some(parts)
    }

    /// The slot of text `t`, whose own is `shared`, in the styles `cx` ([`instance_slot`]).
    fn instance(&mut self, cx: &Ctx, t: XNode<'a, 'i>, shared: usize) -> Option<Part> {
        let style_t = *self.styled.get(&t.id())?;
        Some(instance_slot(cx, self.style_xml, self.slots, self.inst, shared, style_t, self.warnings).map_or(Part::Nothing, Part::Text))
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

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests {
    use vectorcraft_doc::source::with_free;

    use super::*;

    /// Whether a group is copied once `copied` bytes and `read` elements are spent, and the warning when it isn't.
    fn copy_with_spent(chunks: usize, copied: usize, read: usize) -> (bool, Option<&'static str>) {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="g"><text y="9">x</text></g></defs><use href="#g" font-size="30"/></svg>"##;
        let xml = roxmltree::Document::parse(svg).unwrap();
        let group = xml.descendants().find(|n| n.has_tag_name("g")).unwrap();
        let text = group.first_element_child().unwrap();
        let use_node = xml.descendants().find(is_use).unwrap();
        let cx = Ctx::new(&xml, 96.0);
        let mut warnings = vec![];
        let (pending, paints) = cx.build(&xml, text, "text", &mut warnings).unwrap();
        let mut slots = TextSlots { prefix: "test-".into(), texts: vec![pending], ..TextSlots::default() };
        let mut inst = Instances { paints: vec![paints], ..Instances::default() };
        let mut edits = vec![];
        let ids = first_ids(&xml);
        let slot_of = HashMap::from([(text.id(), 0)]);
        let mut uses = Uses {
            svg,
            style_xml: &xml,
            cx: &cx,
            copying: true,
            has_sheets: false,
            holders: HashSet::from([group.id()]),
            checked: HashSet::new(),
            left_out: LeftOut::of(&xml, &ids),
            ids,
            style_ids: first_ids(&xml),
            styled: HashMap::from([(text.id(), text), (use_node.id(), use_node)]),
            slot_of: &slot_of,
            reader: Reader { switches: HashMap::new(), slot_of: &slot_of, css: cx.css.clone(), displayed: RefCell::default() },
            slots: &mut slots,
            inst: &mut inst,
            edits: &mut edits,
            warnings: &mut warnings,
            copies: HashMap::new(),
            divided: HashSet::new(),
            root_names: xml.root_element().namespaces().map(|n| (n.name(), n.uri())).collect(),
            names: HashMap::new(),
            copied,
            read,
            refused_work: 0,
            refused_read: 0,
            made: 0,
        };
        let copy = chunks::with_at_least(chunks as u64, || chunks::reading(svg, || uses.copy(&cx, use_node, group)));
        assert_eq!(copy.is_some(), slots.has_copies);
        (slots.has_copies, [LIMIT, NO_ROOM_FOR_INSTANCES].into_iter().find(|why| warnings.iter().any(|w| w == why)))
    }

    #[test]
    fn copies_fit_within_the_byte_limit_for_each_chunk() {
        with_free(Some(u64::MAX), None, || {
            for chunks in [1, 2] {
                let limit = chunks * MAX_COPIED;
                assert_eq!(copy_with_spent(chunks, limit - 128, 0), (true, None));
                assert_eq!(copy_with_spent(chunks, limit, 0), (false, Some(LIMIT)));
            }
        });
        with_free(Some(0), None, || {
            assert_eq!(copy_with_spent(2, MAX_COPIED - 128, 0), (true, None));
            assert_eq!(copy_with_spent(2, MAX_COPIED, 0), (false, Some(NO_ROOM_FOR_INSTANCES)));
        });
    }

    #[test]
    fn copies_fit_within_the_traversal_limit_for_each_chunk() {
        with_free(Some(u64::MAX), None, || {
            for chunks in [1, 2] {
                let limit = chunks * MAX_READ;
                assert_eq!(copy_with_spent(chunks, 0, limit - 16), (true, None));
                assert_eq!(copy_with_spent(chunks, 0, limit - 1), (false, Some(LIMIT)));
            }
        });
    }
}
