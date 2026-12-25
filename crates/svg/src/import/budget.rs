//! What usvg makes of an SVG, measured in the XML before usvg runs: how many elements it makes,
//! and how many bytes of style values it copies into them.
//!
//! usvg makes an element of each SVG element, and of each element a `<use>` shows a copy of, by
//! copying what the `<use>` refers to. Each copy gets its own copy of every declaration the style
//! sheets and the `style` attribute give the element, so a long style on an element that `<use>`s
//! copy, again and again in a chain, or that a style sheet rule gives to many elements, takes more
//! memory than the file holds many times over. usvg stops past 1,000,000 elements, but only after
//! it has made them and copied their styles. An SVG past [`max_elements`] elements (fewer than
//! [`MAX_SVG_ELEMENTS`] when the machine's memory has room for fewer) or [`MAX_COPIED_STYLES`]
//! bytes of copied styles is refused here instead.
//!
//! The copies are counted, never made: each element's count is worked out once and added up, so a
//! `<use>` of an element costs one addition, however many elements its copy holds. References
//! follow usvg 0.48.1 (`parser/svgtree/parse.rs`): an id names the first element that has it, an
//! unprefixed `href` wins over `xlink:href`, and a `<use>` of itself, of the `<use>` its own copy
//! starts from, or of an element holding a `<use>` of the element or of the `<use>`, is left out.
//! Any other loop of references makes usvg copy without end, so an SVG with one is refused. usvg
//! looks for those `<use>`s inside an element only in the SVG namespace: in an SVG without one, a
//! `<use>` that leads back to the `<use>` its copy starts from is refused here too, though usvg
//! would leave it out.
//!
//! The style sheets' rules are matched against each element once, as usvg matches them against
//! each copy. The tests usvg makes for each copy are counted in two parts. usvg tests every rule
//! against every element: each rule and the tests of the element itself count toward
//! [`MAX_RULE_TESTS`], and grow with the rules times the elements. usvg tests a selector against an
//! element without keeping what it found, so a selector whose leftmost part matches nothing can
//! test every set of ancestors in turn: each step to a parent or sibling, found or not, and the
//! tests of the elements a selector steps to count toward [`MAX_SELECTOR_TESTS`]. An SVG past
//! either limit is refused, and one whose elements times its rules are already past
//! [`MAX_RULE_TESTS`] is refused without matching. A look at an attribute counts one test for every 16 attributes of the element it scans,
//! and one for every 16 bytes of the value it compares: the first of each where the element's
//! tests count, the others toward [`MAX_SELECTOR_TESTS`]. Matching stops once the tests pass what
//! is left of either limit.
//!
//! The import's own style cascade (`css::Styles`) keeps the declarations of the rules that match
//! each element, once per element, and reads selectors usvg drops (`:not()`). What it keeps and the
//! tests it makes count toward the same limits, measured before it runs.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use usvg::roxmltree;

use super::circles::Listed;
use super::{MAX_NODES, SVG_NS, XNode, css};
use crate::{MAX_ELEMENT_DEPTH, SvgError};

/// Most elements usvg may make of an SVG: [`MAX_NODES`], and below the 1,000,000 elements past
/// which usvg stops (its count includes a root of its own).
pub(crate) const MAX_SVG_ELEMENTS: usize = if MAX_NODES < 999_999 { MAX_NODES } else { 999_999 };

/// Memory an element takes, about, from reading the SVG to drawing what is made of it (bytes): a
/// 400,000-path SVG converted to PNG peaked at about 4.4 KB a path (#10165), with room to spare.
pub(super) const ELEMENT_BYTES: u64 = 8 << 10;

/// Most elements usvg may make of an SVG on this machine: [`MAX_SVG_ELEMENTS`], fewer when the
/// installed memory (or the process's cgroup limit) has room for fewer, so a large SVG is refused
/// with an error instead of running out of memory.
pub(crate) fn max_elements() -> u64 {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| elements_for(vectorcraft_render::installed_memory()))
}

/// [`max_elements`] with `memory` bytes installed (`None` or 0: not known).
fn elements_for(memory: Option<u64>) -> u64 {
    memory.filter(|&m| m > 0).map_or(MAX_SVG_ELEMENTS as u64, |m| (m / ELEMENT_BYTES).min(MAX_SVG_ELEMENTS as u64))
}

/// The error for an SVG past [`max_elements`]: naming the memory when that is what limits it.
fn too_many_elements() -> SvgError {
    let most = max_elements();
    match vectorcraft_render::installed_memory() {
        Some(memory) if most < MAX_SVG_ELEMENTS as u64 => SvgError::TooLargeForMemory(most as usize, memory >> 20),
        _ => SvgError::TooLarge(MAX_SVG_ELEMENTS),
    }
}

/// Most elements usvg may make converting the patterns, masks, clip paths, filters and markers of
/// an SVG and the SVG images it shows, all together, one converted at each use counted each time:
/// [`MAX_NODES`], the most objects the import makes.
const MAX_CONVERTED: u64 = MAX_NODES as u64;

/// Most elements usvg may read in the patterns, masks, clip paths, filters and markers of an SVG
/// and the SVG images it shows, all together, each at every use, with what counts as reading
/// elements (`circles`): VectorCraft's own limit, the same as [`MAX_SELECTOR_TESTS`].
pub(super) const MAX_WALKED: u64 = MAX_SELECTOR_TESTS;

/// Most bytes of style values usvg may copy into the elements of an SVG and the SVG images it
/// shows, all together: VectorCraft's own limit.
pub(crate) const MAX_COPIED_STYLES: u64 = 64 << 20;

/// Most tests in the step part an SVG and the SVG images it shows may take, all together:
/// VectorCraft's own limit. It counts each step to a parent or sibling, found or not (the
/// `:first-child` lookup included), the tests of the elements stepped to, the tests past the first
/// of each scan of attributes or a value on any element, and the import's own cascade's tests.
pub(crate) const MAX_SELECTOR_TESTS: u64 = 50_000_000;

/// Most tests of style sheet rules against the elements they are tested on, each rule against each
/// element and copy as usvg tests them, an SVG and the SVG images it shows may take, all together:
/// VectorCraft's own limit. They grow with the rules times the elements: 100,000 paths tested
/// against 3,000 one-class rules take about 900,000,000.
pub(crate) const MAX_RULE_TESTS: u64 = 1_000_000_000;

/// What usvg keeps for each value it copies besides its bytes (the count and length of a shared
/// string).
const COPY: u64 = 16;

/// The longhands a `font` shorthand resets before setting the ones it gives, and the most bytes of
/// each reset value (`normal`).
const FONT_RESETS: u64 = 12;
const RESET_VALUE: u64 = 6;

/// The longhands a `font` shorthand sets from its own text.
const FONT_PARTS: u64 = 6;

pub(super) const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// The elements usvg reads (`EId` in usvg's `parser/svgtree/names.rs`); it skips the others with
/// everything inside them.
const ELEMENTS: [&str; 53] = [
    "a",
    "circle",
    "clipPath",
    "defs",
    "ellipse",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "filter",
    "g",
    "image",
    "line",
    "linearGradient",
    "marker",
    "mask",
    "path",
    "pattern",
    "polygon",
    "polyline",
    "radialGradient",
    "rect",
    "stop",
    "style",
    "svg",
    "switch",
    "symbol",
    "text",
    "textPath",
    "tref",
    "tspan",
    "use",
];

/// The name of element `n` when usvg reads it: in the SVG namespace or none, and one of
/// [`ELEMENTS`].
pub(super) fn svg_name<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    let name = n.tag_name();
    (n.is_element() && matches!(name.namespace(), None | Some(SVG_NS)) && ELEMENTS.contains(&name.name())).then(|| name.name())
}

/// Does usvg take `n` for a part of the element it stands in? It skips the elements it doesn't
/// read with all they hold, and a `<style>` is part of the whole document.
pub(super) fn is_part(n: &XNode) -> bool {
    svg_name(*n).is_some_and(|name| name != "style")
}

/// The link of `n`, as usvg reads it: its `href`, else its `xlink:href`, whichever comes first.
pub(super) fn link_of<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    let given = |ns: Option<&str>| n.attributes().find(|a| a.name() == "href" && a.namespace() == ns);
    given(None).or_else(|| given(Some(XLINK_NS))).map(|a| a.value())
}

/// The id `<use>` `u` refers to, as usvg reads it.
pub(super) fn shown_id<'a>(u: XNode<'a, '_>) -> Option<&'a str> {
    Some(svgtypes::IRI::from_str(link_of(u)?).ok()?.0)
}

/// The element `<use>` `u` refers to, as usvg resolves it: `ids` holds the first element of each id.
pub(super) fn link_target<'a, 'i>(u: XNode<'a, 'i>, ids: &HashMap<&'a str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    ids.get(shown_id(u)?).copied()
}

#[cfg(test)]
thread_local! {
    /// The selector tests the last measurement on this thread made as usvg matches the style
    /// sheets, as far as it got: (rule tests, step tests).
    static USVG_TESTS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// The selector tests made as usvg matches the style sheets, in the two parts the module docs
/// describe, each with the most that is left of it.
#[derive(Default)]
struct Tests {
    /// Each rule, and the tests of the element it is tested on.
    rules: Cell<u64>,
    most_rules: u64,
    /// Each step to a parent or sibling, found or not, the tests of the elements stepped to, and
    /// the tests past the first of each scan on any element.
    steps: Cell<u64>,
    most_steps: u64,
}

impl Tests {
    /// Have the tests made so far passed what is left of either part?
    fn past(&self) -> bool {
        self.rules.get() > self.most_rules || self.steps.get() > self.most_steps
    }
}

/// An element as the style sheets' selectors see it, as usvg matches them. Each look at it counts
/// as tests in `tests`: in its rule part when it is the element the rule is tested on (`subject`),
/// else in its step part, and each step from it to its parent or sibling in its step part. Once
/// either part is past what is left of it, it has no parent or
/// sibling and matches nothing, so the matching ends.
struct Element<'a, 'i, 't> {
    node: XNode<'a, 'i>,
    tests: &'t Tests,
    subject: bool,
}

impl<'a, 'i, 't> Element<'a, 'i, 't> {
    /// Counts `n` tests in their part: false once either part is past what is left of it.
    fn test(&self, n: u64) -> bool {
        self.test_scan(n, 0)
    }

    /// Counts `n` tests in their part and `longer` more in the step part, which a scan of many
    /// attributes or a long value makes past its first test, so long class lists stay under
    /// [`MAX_SELECTOR_TESTS`]: false once either part is past what is left of it.
    fn test_scan(&self, n: u64, longer: u64) -> bool {
        let count = if self.subject { &self.tests.rules } else { &self.tests.steps };
        count.set(count.get().saturating_add(n));
        self.tests.steps.set(self.tests.steps.get().saturating_add(longer));
        #[cfg(test)]
        USVG_TESTS.set((self.tests.rules.get(), self.tests.steps.get()));
        !self.tests.past()
    }

    /// The parent or sibling `node` a selector steps to: the step counts one test in the step
    /// part, found or not, whichever element it starts from.
    fn of(&self, node: Option<XNode<'a, 'i>>) -> Option<Self> {
        let within = self.test_scan(0, 1);
        node.filter(|_| within).map(|node| Element { node, tests: self.tests, subject: false })
    }
}

impl simplecss::Element for Element<'_, '_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.of(self.node.parent_element())
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.of(self.node.prev_sibling_element())
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.test(1) && self.node.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        // The lookup scans the element's attributes, and the match the value: one test each, and
        // the tests past the first of each scan.
        let value = self.node.attribute(name);
        let scans = [Some(self.node.attributes().len()), value.map(str::len)];
        let (first, longer) = scans
            .into_iter()
            .flatten()
            .fold((0u64, 0u64), |(first, longer), len| (first.saturating_add(1), longer.saturating_add(css::scan_tests(len) - 1)));
        self.test_scan(first, longer) && value.is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        self.test(1) && matches!(class, simplecss::PseudoClass::FirstChild) && self.test_scan(0, 1) && self.node.prev_sibling_element().is_none()
    }
}

/// Does usvg apply `rule` to `n`? For an SVG [`check`] passed, which bounds the tests this makes.
pub(super) fn rule_matches(rule: &simplecss::Rule, n: XNode) -> bool {
    let tests = Tests { most_rules: u64::MAX, most_steps: u64::MAX, ..Tests::default() };
    rule.selector.matches(&Element { node: n, tests: &tests, subject: true })
}

/// The bytes usvg copies for one declaration: three markers for `marker`, the resets and longhands
/// for `font`, its value for any other. Counted for every declaration, the ones usvg then drops (a
/// property it doesn't read, a value an earlier one overrides) too.
fn copied(declaration: &simplecss::Declaration) -> u64 {
    let len = declaration.value.len() as u64;
    match declaration.name {
        "marker" => 3 * (COPY + len),
        "font" => (FONT_RESETS + FONT_PARTS) * COPY + FONT_RESETS * RESET_VALUE + len,
        _ => COPY + len,
    }
}

/// What usvg makes of an element or an SVG: elements (text nodes included), bytes of copied
/// styles and selector tests, in the two parts the module docs describe.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cost {
    pub(crate) elements: u64,
    pub(crate) bytes: u64,
    /// The tests in the step part ([`MAX_SELECTOR_TESTS`]), the import's own cascade's included.
    pub(crate) tests: u64,
    /// The tests of each rule against the element it is tested on.
    pub(crate) rule_tests: u64,
    /// The elements made converting patterns, masks, clip paths, filters and markers
    /// ([`circles`](super::circles)).
    pub(crate) converted: u64,
    /// The elements read in them, at each use.
    pub(crate) walked: u64,
    /// The elements read searching the SVG for resources that use themselves, before anything is
    /// converted.
    pub(crate) searched: u64,
    /// The patterns, gradients, clip paths, masks and filters usvg lists, which count as elements
    /// read once all are known.
    pub(crate) listed: Listed,
}

impl Cost {
    /// The most an SVG and the SVG images it shows may cost together.
    pub(crate) fn limits() -> Cost {
        Cost {
            elements: max_elements(),
            bytes: MAX_COPIED_STYLES,
            tests: MAX_SELECTOR_TESTS,
            rule_tests: MAX_RULE_TESTS,
            converted: MAX_CONVERTED,
            walked: MAX_WALKED,
            searched: MAX_WALKED,
            listed: Listed::MOST,
        }
    }

    pub(crate) fn add(self, other: Cost) -> Cost {
        Cost {
            elements: self.elements.saturating_add(other.elements),
            bytes: self.bytes.saturating_add(other.bytes),
            tests: self.tests.saturating_add(other.tests),
            rule_tests: self.rule_tests.saturating_add(other.rule_tests),
            converted: self.converted.saturating_add(other.converted),
            walked: self.walked.saturating_add(other.walked),
            searched: self.searched.saturating_add(other.searched),
            listed: self.listed.with(other.listed),
        }
    }

    /// What is left of `self` after `spent`: `listed`, which has no limit of its own, stays.
    pub(crate) fn less(self, spent: Cost) -> Cost {
        Cost {
            elements: self.elements.saturating_sub(spent.elements),
            bytes: self.bytes.saturating_sub(spent.bytes),
            tests: self.tests.saturating_sub(spent.tests),
            rule_tests: self.rule_tests.saturating_sub(spent.rule_tests),
            converted: self.converted.saturating_sub(spent.converted),
            walked: self.walked.saturating_sub(spent.walked),
            searched: self.searched.saturating_sub(spent.searched),
            listed: self.listed,
        }
    }

    /// `self`, of an SVG image in `svgs` SVGs, one inside the other: usvg goes over the resources in
    /// the tree of each of them too, to list them.
    pub(super) fn inside(self, svgs: u64) -> Cost {
        Cost { walked: self.walked.saturating_mul(svgs), listed: self.listed.inside(svgs), ..self }
    }

    /// `self`, all that was spent, when what usvg makes of patterns, masks, clip paths, filters and
    /// markers is within the limits, and `memory` bytes (`None` or 0: not known) have room for that
    /// with the elements.
    pub(super) fn conversions_within(self, memory: Option<u64>) -> Result<Cost, SvgError> {
        if self.converted > MAX_CONVERTED {
            return Err(SvgError::TooLarge(MAX_CONVERTED as usize));
        }
        if self.walked.saturating_add(self.searched).saturating_add(self.listed.compared()) > MAX_WALKED {
            return Err(SvgError::TooLarge(MAX_WALKED as usize));
        }
        match memory.filter(|&m| m > 0) {
            Some(memory) if self.converted > 0 && self.elements.saturating_add(self.converted) > memory / ELEMENT_BYTES => {
                Err(SvgError::TooLargeForMemory((memory / ELEMENT_BYTES) as usize, memory >> 20))
            }
            _ => Ok(self),
        }
    }

    /// Are the tests of `self` past those of `left`, in either part?
    fn tests_past(self, left: Cost) -> bool {
        self.tests > left.tests || self.rule_tests > left.rule_tests
    }
}

/// What a `<use>` shows: nothing, the element it refers to with all it holds, or only that
/// element (a `<use>` whose own reference leads back to the `<use>` showing it).
pub(super) enum Shows<'a, 'i> {
    Nothing,
    All(XNode<'a, 'i>),
    Bare(XNode<'a, 'i>),
}

pub(super) struct Measure<'a, 'i> {
    /// The first element of each id.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    sheet: simplecss::StyleSheet<'a>,
    /// The selector tests made of `sheet` so far, each element once, and the most of them that are
    /// left: matching stops past them.
    tests: Tests,
    /// The selector tests the import's own cascade made ([`Measure::cascade`]).
    cascade_tests: Cell<u64>,
    /// The import's own style cascade of the same style sheets.
    pub(super) cascade: css::Styles,
    /// The elements that hold a `<use>` of themselves.
    holds_use_of_itself: HashSet<roxmltree::NodeId>,
    /// The `<use>`s of each element, by the element.
    used_by: HashMap<roxmltree::NodeId, Vec<XNode<'a, 'i>>>,
    /// The bytes of text in each element a `<tref>` shows.
    tref_text: HashMap<roxmltree::NodeId, u64>,
    /// Whether the style sheets' rules are matched: not once the SVG is known to be past the rule
    /// limit, while the walk still looks for the other limits.
    matching: bool,
}

impl<'a, 'i> Measure<'a, 'i> {
    pub(super) fn new(xml: &'a roxmltree::Document<'i>) -> Self {
        #[cfg(test)]
        USVG_TESTS.set((0, 0));
        let mut ids = HashMap::new();
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                ids.entry(id).or_insert(n);
            }
        }
        // The style sheets usvg reads: `<style>` elements of no type or of `text/css`, the first
        // text of each.
        let mut sheet = simplecss::StyleSheet::new();
        for n in xml.descendants().filter(|n| n.has_tag_name("style")) {
            if n.attribute("type").is_none_or(|t| t == "text/css")
                && let Some(text) = n.text()
            {
                sheet.parse_more(text);
            }
        }
        let mut m = Measure {
            ids,
            sheet,
            tests: Tests { most_rules: MAX_RULE_TESTS, most_steps: MAX_SELECTOR_TESTS, ..Tests::default() },
            cascade_tests: Cell::new(0),
            cascade: css::Styles::new(xml),
            holds_use_of_itself: HashSet::new(),
            used_by: HashMap::new(),
            tref_text: HashMap::new(),
            matching: true,
        };
        for u in xml.descendants().filter(|n| n.has_tag_name((SVG_NS, "use"))) {
            let Some(target) = m.target(u) else { continue };
            if u.ancestors().skip(1).any(|a| a == target) {
                m.holds_use_of_itself.insert(target.id());
            }
            m.used_by.entry(target.id()).or_default().push(u);
        }
        m
    }

    /// The style sheets' rules, in the order usvg applies them.
    pub(super) fn rules(&self) -> &[simplecss::Rule<'a>] {
        &self.sheet.rules
    }

    /// The element `<use>` `u` refers to, as usvg resolves it.
    pub(super) fn target(&self, u: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        link_target(u, &self.ids)
    }

    /// What `<use>` `u` shows: see the module docs.
    pub(super) fn shows(&self, u: XNode<'a, 'i>) -> Shows<'a, 'i> {
        let Some(link) = self.target(u) else { return Shows::Nothing };
        // usvg skips a `<style>` it links to, with all it holds.
        if link == u || !is_part(&link) {
            return Shows::Nothing;
        }
        let inside = |v: &XNode| v.ancestors().skip(1).any(|a| a == link);
        if self.holds_use_of_itself.contains(&link.id()) || self.used_by.get(&u.id()).is_some_and(|uses| uses.iter().any(inside)) {
            return Shows::Nothing;
        }
        if svg_name(link) == Some("use") && self.target(link) == Some(u) {
            return Shows::Bare(link);
        }
        Shows::All(link)
    }

    /// Element `n` alone, as usvg makes one copy of it: the bytes of style values it copies into
    /// it, and the selector tests usvg makes to find them (each rule tested counts as one rule test
    /// too). Its rules stop once the tests are past what is left of them.
    fn own(&self, n: XNode) -> Cost {
        let (rules, steps) = (self.tests.rules.get(), self.tests.steps.get());
        let mut bytes = 0u64;
        for rule in &self.sheet.rules {
            if !self.matching || self.tests.past() {
                break;
            }
            self.tests.rules.set(self.tests.rules.get().saturating_add(1));
            #[cfg(test)]
            USVG_TESTS.set((self.tests.rules.get(), self.tests.steps.get()));
            if rule.selector.matches(&Element { node: n, tests: &self.tests, subject: true }) {
                bytes = rule.declarations.iter().map(copied).fold(bytes, u64::saturating_add);
            }
        }
        if let Some(style) = n.attribute("style") {
            bytes = simplecss::DeclarationTokenizer::from(style).map(|d| copied(&d)).fold(bytes, u64::saturating_add);
        }
        let (tests, rule_tests) = (self.tests.steps.get().saturating_sub(steps), self.tests.rules.get().saturating_sub(rules));
        Cost { elements: 1, bytes, tests, rule_tests, ..Cost::default() }
    }

    /// What the import's own style cascade keeps for the elements of `xml`, each once, up to
    /// `left`: the bytes of the declarations of the rules that match it, and the tests it makes to
    /// find them.
    /// The tests it makes are kept in `cascade_tests`, as far as it gets.
    fn cascade(&self, xml: &roxmltree::Document, left: Cost) -> Result<Cost, Past> {
        let mut cost = Cost::default();
        if !self.cascade.has_rules() {
            return Ok(cost);
        }
        let mut result = Ok(());
        for n in xml.descendants().filter(XNode::is_element) {
            let Some(bytes) = self.cascade.matched_bytes(n, COPY, &mut cost.tests, left.tests) else {
                result = Err(Past::Tests);
                break;
            };
            cost.bytes = cost.bytes.saturating_add(bytes);
            if cost.bytes > left.bytes {
                result = Err(Past::Bytes);
                break;
            }
        }
        self.cascade_tests.set(cost.tests);
        result.map(|()| cost)
    }

    /// `<text>` `t` and what usvg makes of what it holds: at most an element of each element, and
    /// a copy of each run of text and of the text each `<tref>` shows.
    fn text(&mut self, t: XNode<'a, 'i>) -> Cost {
        let mut cost = self.own(t);
        for d in t.descendants().skip(1) {
            if d.is_text() {
                let len = d.text().map_or(0, str::len) as u64;
                cost = cost.add(Cost { elements: 1, bytes: COPY + len, ..Cost::default() });
            } else if svg_name(d).is_some() {
                cost = cost.add(self.own(d));
                if svg_name(d) == Some("tref") {
                    cost = cost.add(Cost { elements: 1, bytes: COPY + self.tref(d), ..Cost::default() });
                }
            }
        }
        cost
    }

    /// The bytes of text `<tref>` `r` shows.
    fn tref(&mut self, r: XNode<'a, 'i>) -> u64 {
        let link = r.attribute((XLINK_NS, "href")).or_else(|| r.attribute("href"));
        let Some(target) = link.and_then(|l| svgtypes::IRI::from_str(l).ok()).and_then(|iri| self.ids.get(iri.0).copied()) else { return 0 };
        *self.tref_text.entry(target.id()).or_insert_with(|| {
            target.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).map(|t| t.len() as u64).fold(0, u64::saturating_add)
        })
    }

    /// The rules usvg reads with a declaration `picked` picks.
    pub(super) fn rules_setting(&self, picked: impl Fn(&simplecss::Declaration) -> bool) -> Vec<&simplecss::Rule<'a>> {
        self.sheet.rules.iter().filter(|rule| rule.declarations.iter().any(&picked)).collect()
    }

    /// Have the tests [`Measure::applies`] made passed a limit? No rule applied from there on.
    pub(super) fn tests_past(&self) -> bool {
        self.tests.past()
    }

    /// Does usvg use `rule` for element `n`? [`Measure::tests_past`] says whether to rely on it.
    pub(super) fn applies(&self, rule: &simplecss::Rule, n: XNode) -> bool {
        rule.selector.matches(&Element { node: n, tests: &self.tests, subject: true })
    }
}

/// What usvg would make of `xml`, with what the import's own style cascade keeps of it and the
/// selector tests it makes, when that is no more than `left` and nested no deeper than `depth`
/// (counted as `depth::height` counts, which finds at least as much).
pub(super) fn check(xml: &roxmltree::Document, left: Cost, depth: usize) -> Result<Cost, SvgError> {
    check_spending(xml, left, depth).0
}

/// [`check`], with the selector tests it made, as far as it got: in `tests` and `rule_tests` of
/// the second [`Cost`], its elements and bytes 0.
pub(super) fn check_spending(xml: &roxmltree::Document, left: Cost, depth: usize) -> (Result<Cost, SvgError>, Cost) {
    let (result, tests) = measure_spending(xml, left, depth);
    let result = result.map_err(|past| match past {
        Past::Elements => too_many_elements(),
        Past::Bytes => SvgError::StylesTooLarge((MAX_COPIED_STYLES >> 20) as usize),
        Past::Tests => SvgError::StylesTooComplex,
        Past::Depth => SvgError::TooDeep(MAX_ELEMENT_DEPTH),
    });
    (result, tests)
}

/// The limit [`measure`] stopped at.
#[derive(Debug, PartialEq)]
enum Past {
    Elements,
    Bytes,
    Tests,
    Depth,
}

/// What usvg makes of `xml` with what the import's own style cascade keeps of it and its tests,
/// up to `left`, its elements and the copies `<use>`s show nested up to `depth` deep. Without
/// recursion; each element is measured once.
#[cfg(test)]
fn measure(xml: &roxmltree::Document, left: Cost, depth: usize) -> Result<Cost, Past> {
    measure_spending(xml, left, depth).0
}

/// [`measure`], with the selector tests it made, as far as it got ([`check_spending`]).
fn measure_spending(xml: &roxmltree::Document, left: Cost, depth: usize) -> (Result<Cost, Past>, Cost) {
    let mut m = Measure::new(xml);
    let result = walk(&mut m, xml, left, depth);
    let tests = m.cascade_tests.get().saturating_add(m.tests.steps.get());
    (result, Cost { tests, rule_tests: m.tests.rules.get(), ..Cost::default() })
}

/// A lower bound on the elements [`walk`] measures from `root`. Counts the elements usvg reads,
/// skips `<style>` and unread elements with their contents, and counts `<text>` and `<use>` alone.
fn reached(root: XNode) -> usize {
    let Some(name) = svg_name(root).filter(|name| *name != "style") else { return 0 };
    if matches!(name, "text" | "use") {
        return 1;
    }
    let mut count = 1;
    let mut stack = vec![root.children()];
    while let Some(children) = stack.last_mut() {
        let Some(n) = children.next() else {
            stack.pop();
            continue;
        };
        let Some(name) = svg_name(n).filter(|name| *name != "style") else { continue };
        count += 1;
        if !matches!(name, "text" | "use") {
            stack.push(n.children());
        }
    }
    count
}

/// [`measure`] with `m`, made of `xml`.
fn walk<'a, 'i>(m: &mut Measure<'a, 'i>, xml: &'a roxmltree::Document<'i>, left: Cost, depth: usize) -> Result<Cost, Past> {
    // First: its tests are bounded by what it finds, usvg's are not.
    let cascade = m.cascade(xml, left)?;
    let left = left.less(cascade);
    (m.tests.most_steps, m.tests.most_rules) = (left.tests, left.rule_tests);
    // Each element measured below is tested against every rule at least once: past the limit
    // before matching any of them, the SVG is refused without matching, once the walk has found
    // none of the other limits passed (a nested SVG image too deep is left out, not refused).
    let past_rules = !m.sheet.rules.is_empty() && (reached(xml.root_element()) as u64).saturating_mul(m.sheet.rules.len() as u64) > left.rule_tests;
    m.matching = !past_rules;
    let (elements, bytes) = (left.elements, left.bytes);
    let mut costs: HashMap<roxmltree::NodeId, Cost> = HashMap::new();
    // The elements entered and not yet left: one entered again is a loop.
    let mut open: HashSet<roxmltree::NodeId> = HashSet::new();
    enum Step<'a, 'i> {
        Enter(XNode<'a, 'i>),
        /// An element, what its cost adds up (its children, or what a `<use>` shows), and the one
        /// element a `<use>` shows alone.
        Leave(XNode<'a, 'i>, Vec<XNode<'a, 'i>>, Option<XNode<'a, 'i>>),
    }
    let root = xml.root_element();
    let mut stack = vec![Step::Enter(root)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(n) => {
                if costs.contains_key(&n.id()) || svg_name(n).is_none_or(|name| name == "style") {
                    continue;
                }
                if !open.insert(n.id()) {
                    // usvg copies a loop until it nests past what it reads.
                    return Err(Past::Depth);
                }
                // The elements entered and not yet left are the ones it is nested in.
                if open.len() > depth {
                    return Err(Past::Depth);
                }
                let (parts, bare) = match svg_name(n) {
                    Some("text") => (vec![], None),
                    Some("use") => match m.shows(n) {
                        Shows::All(link) => (vec![link], None),
                        Shows::Bare(link) => (vec![], Some(link)),
                        Shows::Nothing => (vec![], None),
                    },
                    _ => (n.children().filter(is_part).collect(), None),
                };
                stack.push(Step::Leave(n, parts.clone(), bare));
                stack.extend(parts.into_iter().map(Step::Enter));
            }
            Step::Leave(n, parts, bare) => {
                open.remove(&n.id());
                let mut cost = match svg_name(n) {
                    Some("text") => m.text(n),
                    _ => m.own(n),
                };
                if let Some(link) = bare {
                    cost = cost.add(m.own(link));
                }
                for part in parts {
                    cost = cost.add(costs.get(&part.id()).copied().unwrap_or_default());
                }
                if cost.elements > elements {
                    return Err(Past::Elements);
                }
                if cost.bytes > bytes {
                    return Err(Past::Bytes);
                }
                if m.tests.past() || cost.tests_past(left) {
                    return Err(Past::Tests);
                }
                costs.insert(n.id(), cost);
            }
        }
    }
    if past_rules {
        return Err(Past::Tests);
    }
    let usvg = costs.get(&root.id()).copied().unwrap_or_default();
    Ok(usvg.add(cascade))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">{body}</svg>"#)
    }

    const NO_LIMITS: Cost = Cost {
        elements: u64::MAX,
        bytes: u64::MAX,
        tests: u64::MAX,
        rule_tests: u64::MAX,
        converted: u64::MAX,
        walked: u64::MAX,
        searched: u64::MAX,
        listed: Listed::MOST,
    };

    /// What [`measure`] makes of `text` with no limits, as (elements, bytes).
    fn cost(text: &str) -> (u64, u64) {
        let xml = roxmltree::Document::parse(text).unwrap();
        let c = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
        (c.elements, c.bytes)
    }

    fn past(text: &str, elements: u64, bytes: u64) -> Option<Past> {
        measure(&roxmltree::Document::parse(text).unwrap(), Cost { elements, bytes, ..NO_LIMITS }, usize::MAX).err()
    }

    /// Groups `g0` to `g{levels}`: `g0` a rectangle styled `style`, each other two `<use>`s of the
    /// one before; one `<use>` of the last shown.
    fn chain(levels: usize, style: &str) -> String {
        let links: String = (1..=levels).map(|i| format!("<g id='g{i}'><use href='#g{0}'/><use xlink:href='#g{0}'/></g>", i - 1)).collect();
        svg(&format!("<defs><g id='g0'><rect width='1' height='1' style='{style}'/></g>{links}</defs><use href='#g{levels}'/>"))
    }

    #[test]
    fn copies_are_counted_with_their_styles_up_to_each_limit() {
        // svg, defs, g0 and its rect (2), g1 with two uses of g0 (1 + 2 × 3), the shown use (1 + 7).
        // Five rects, each copying `red` (3 bytes and a copy's 16).
        let one = chain(1, "fill:red");
        assert_eq!(cost(&one), (19, 5 * 19));
        assert_eq!(past(&one, 19, 95), None);
        assert_eq!(past(&one, 18, 95), Some(Past::Elements));
        assert_eq!(past(&one, 19, 94), Some(Past::Bytes));
        // Each level doubles what the shown use holds, without making any of it.
        let (elements, _) = cost(&chain(60, ""));
        assert!(elements > 1 << 60, "{elements}");
        assert_eq!(past(&chain(60, ""), MAX_SVG_ELEMENTS as u64, u64::MAX), Some(Past::Elements));
        assert_eq!(past(&chain(40, "font-family:a"), u64::MAX, MAX_COPIED_STYLES), Some(Past::Bytes));
    }

    #[test]
    fn the_element_limit_stays_below_where_usvg_stops() {
        assert_eq!(MAX_SVG_ELEMENTS, if cfg!(target_arch = "wasm32") { 500_000 } else { 999_999 });
    }

    #[test]
    fn less_memory_reads_fewer_elements_up_to_the_element_limit() {
        let most = MAX_SVG_ELEMENTS as u64;
        assert_eq!(elements_for(None), most, "unknown memory");
        assert_eq!(elements_for(Some(0)), most, "unknown memory");
        assert_eq!(elements_for(Some(1 << 40)), most, "plenty of memory");
        // A 1 GiB container can't hold the 400,000 paths that took 1.77 GB (#10165).
        let small = elements_for(Some(1 << 30));
        assert!(small < 400_000, "{small}");
        assert!(elements_for(Some(512 << 20)) < small);
        assert!(max_elements() <= most);
    }

    #[test]
    fn what_conversions_make_shares_the_memory_with_the_elements() {
        let spent = |converted: u64, walked: u64| Cost { elements: 1000, converted, walked, ..Cost::default() };
        let room = |elements: u64| Some(elements * ELEMENT_BYTES);
        assert!(spent(MAX_CONVERTED, MAX_WALKED).conversions_within(None).is_ok());
        assert!(matches!(spent(MAX_CONVERTED + 1, 0).conversions_within(None), Err(SvgError::TooLarge(n)) if n == MAX_NODES));
        assert!(matches!(spent(0, MAX_WALKED + 1).conversions_within(None), Err(SvgError::TooLarge(50_000_000))));
        assert!(spent(500, 500).conversions_within(room(1500)).is_ok());
        assert!(matches!(spent(501, 501).conversions_within(room(1500)), Err(SvgError::TooLargeForMemory(1500, _))));
        // The elements alone have their own limit.
        assert!(spent(0, 500).conversions_within(room(10)).is_ok());
    }

    #[test]
    fn style_sheet_rules_count_where_they_match() {
        let groups = "<g class='a'/>".repeat(4);
        // `g` matches the four groups (16 + 3 each), `.b` none, `svg` the root (16 + 4); the
        // import's own cascade keeps the same, names included (16 + 4 + 3 and 16 + 4 + 4).
        let (_, bytes) = cost(&svg(&format!("<style>g{{fill:red}} .b{{fill:blue}} svg{{fill:none}}</style>{groups}")));
        assert_eq!(bytes, 4 * 19 + 20 + 4 * 23 + 24);
        // usvg drops a `:not()` rule; the cascade keeps it for each group it matches.
        assert_eq!(cost(&svg(&format!("<style>g:not(.x){{fill:red}}</style>{groups}"))).1, 4 * 23);
        // A style sheet of another type is not read; the style element itself makes nothing.
        assert_eq!(cost(&svg(&format!("<style type='text/x'>g{{fill:red}}</style>{groups}"))), (5, 0));
        // `marker` sets three properties; `font` resets twelve and sets six from its text.
        let (_, marker) = cost(&svg("<path style='marker:url(#m)'/>"));
        let (_, font) = cost(&svg("<path style='font:12px a'/>"));
        assert_eq!((marker, font), (3 * (16 + 7), 18 * 16 + 12 * 6 + 6));
    }

    #[test]
    fn references_usvg_leaves_out_copy_nothing() {
        // A use of itself, of a group holding it, of what isn't there or isn't SVG.
        let (n, _) = cost(&svg("<use id='u' href='#u'/><g id='a'><g><use href='#a'/></g></g><use href='#none'/><x id='x'/><use href='#x'/>"));
        assert_eq!(n, 1 + 1 + 3 + 1 + 1);
        // Two uses of each other: each shows the other alone.
        assert_eq!(cost(&svg("<use id='u1' href='#u2'/><use id='u2' href='#u1'/>")).0, 1 + 2 + 2);
        // A group holding a use of the use that shows it: that use shows nothing, and the one the
        // group holds shows it alone.
        let back = svg("<g id='g'><use id='inner' href='#outer'/></g><use id='outer' href='#g'/>");
        assert_eq!(cost(&back).0, 1 + 3 + 1);
        // The unprefixed href wins, and an id names its first element.
        let first = svg("<g id='a'><rect/><rect/></g><g id='a'/><rect id='b'/><use xlink:href='#a' href='#b'/><use href='#a'/>");
        assert_eq!(cost(&first).0, 1 + 3 + 1 + 1 + 2 + 4);
    }

    #[test]
    fn a_loop_usvg_copies_without_end_is_refused_as_usvg_refuses_it() {
        let looped = svg("<g id='a'><use href='#b'/></g><g id='b'><use href='#a'/></g>");
        assert_eq!(past(&looped, u64::MAX, u64::MAX), Some(Past::Depth));
        assert!(usvg::Tree::from_str(&looped, &usvg::Options::default()).is_err());
        // Without the loop, usvg reads it.
        let open = svg("<g id='a'><use href='#b'/></g><g id='b'><rect width='1' height='1'/></g>");
        assert!(past(&open, u64::MAX, u64::MAX).is_none() && usvg::Tree::from_str(&open, &usvg::Options::default()).is_ok());
    }

    /// A chain of `<use>`s nested past the depth is too deep, as `depth::height` finds it, before
    /// what the chain makes is added up; one within the depth `depth::height` gives is not.
    #[test]
    fn copies_nested_past_the_depth_are_too_deep() {
        let links: String = (0..3000).map(|i| format!("<g id='u{i}'><use href='#u{}'/></g>", i + 1)).collect();
        let deep = svg(&format!("<defs>{links}<rect id='u3000' width='1' height='1'/></defs><use href='#u0'/>"));
        let xml = roxmltree::Document::parse(&deep).unwrap();
        assert_eq!(measure(&xml, NO_LIMITS, MAX_ELEMENT_DEPTH).err(), Some(Past::Depth));
        assert!(super::super::depth::height(&xml, MAX_ELEMENT_DEPTH).is_none());
        assert!(matches!(check(&xml, Cost::limits(), MAX_ELEMENT_DEPTH), Err(SvgError::TooDeep(_))));
        for text in [chain(5, ""), svg("<g><g><use href='#r'/></g></g><rect id='r'/>")] {
            let xml = roxmltree::Document::parse(&text).unwrap();
            let height = super::super::depth::height(&xml, usize::MAX).unwrap_or(0);
            assert!(measure(&xml, NO_LIMITS, height).is_ok(), "{height} {text}");
        }
    }

    #[test]
    fn text_counts_its_runs_and_what_trefs_show() {
        let (n, bytes) = cost(&svg("<g id='t'>abcd</g><text>xy<tspan>z</tspan><tref href='#t'/></text>"));
        // svg, g (its text is not counted outside a text), text, its runs "xy" and "z", tspan, tref and its text.
        assert_eq!(n, 1 + 1 + 1 + 2 + 1 + 1 + 1);
        assert_eq!(bytes, (16 + 2) + (16 + 1) + (16 + 4));
    }

    /// A long style sheet rule that matches many elements is refused before the import's own style
    /// cascade (which keeps the declarations of each element) reads them, in an SVG and in an SVG
    /// image it shows.
    #[test]
    fn a_long_rule_on_many_elements_is_refused_before_the_cascade_reads_it() {
        let groups = svg(&format!("<style>g{{font-family:{}}}</style>{}", "a".repeat(100_000), "<g/>".repeat(1000)));
        let image = svg(&format!(r#"<image href="data:image/svg+xml;base64,{}" width="10" height="10"/>"#, crate::base64_encode(groups.as_bytes())));
        // usvg drops a `:not()` rule, which the import's own cascade reads.
        let not = svg(&format!("<style>g:not(.x){{font-family:{}}}</style>{}", "a".repeat(100_000), "<g/>".repeat(1000)));
        for text in [groups, image, not] {
            let before = super::super::css::selector_tests();
            let err = super::super::import(&text, &crate::ImportOptions::default(), MAX_NODES).err();
            assert!(matches!(err, Some(SvgError::StylesTooLarge(64))), "{err:?}");
            assert_eq!(super::super::css::selector_tests(), before);
        }
    }

    /// A linked SVG file with such a rule, and an `<image>` of its own whose link the import reads,
    /// is refused before the cascade reads it too.
    #[test]
    fn a_linked_svg_with_a_long_rule_is_refused_before_the_cascade_reads_it() {
        let linked =
            svg(&format!("<style>g{{font-family:{}}}</style>{}<image href='b.png' width='1' height='1'/>", "a".repeat(100_000), "<g/>".repeat(1000)));
        let read = |path: &str| path.ends_with("a.svg").then(|| (linked.clone().into_bytes(), vectorcraft_doc::LinkInfo::new(path)));
        let folder = std::env::temp_dir().join("vectorcraft-svg-budget");
        let folder = folder.to_string_lossy();
        let opts = crate::ImportOptions { folder: Some(&folder), read: Some(&read) };
        let before = super::super::css::selector_tests();
        let err = super::super::import(&svg("<image href='a.svg' width='10' height='10'/>"), &opts, MAX_NODES).err();
        assert!(matches!(err, Some(SvgError::StylesTooLarge(64))), "{err:?}");
        assert_eq!(super::super::css::selector_tests(), before);
    }

    /// `depth` groups in one another, each of class `a`, around a rectangle, with `sheet`.
    fn nested(depth: usize, sheet: &str) -> String {
        svg(&format!("<style>{sheet}</style>{}<rect width='1' height='1'/>{}", "<g class='a'>".repeat(depth), "</g>".repeat(depth)))
    }

    /// A selector whose leftmost part matches nothing makes usvg test every set of ancestors in
    /// turn: the tests stop at the limit and the SVG is refused, before usvg or the cascade runs.
    #[test]
    fn a_selector_that_never_matches_stops_at_the_test_limit() {
        let never = nested(60, &format!(".missing{} {{fill:red}}", " g".repeat(20)));
        let xml = roxmltree::Document::parse(&never).unwrap();
        assert_eq!(measure(&xml, Cost::limits(), usize::MAX).err(), Some(Past::Tests));
        let before = super::super::css::selector_tests();
        let err = super::super::import(&never, &crate::ImportOptions::default(), MAX_NODES).err();
        assert!(matches!(err, Some(SvgError::StylesTooComplex)), "{err:?}");
        assert_eq!(super::super::css::selector_tests(), before);
        // The same selector without its leftmost part matches at once, and imports.
        let matching = nested(60, &format!("g{} {{fill:red}}", " g".repeat(19)));
        assert!(super::super::import(&matching, &crate::ImportOptions::default(), MAX_NODES).is_ok());
    }

    /// usvg tests the rules against each copy a `<use>` shows: the tests add up as the copies do,
    /// and the cascade's tests count once for each element.
    #[test]
    fn selector_tests_count_for_each_copy() {
        let tests = |levels: usize| {
            let text = chain(levels, "").replacen("<defs>", "<style>.b rect{fill:red}</style><defs>", 1);
            let xml = roxmltree::Document::parse(&text).unwrap();
            measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}")).tests
        };
        let (ten, eleven) = (tests(10), tests(11));
        assert!(eleven > 2 * ten - 100, "{ten} {eleven}");
        let text = chain(11, "").replacen("<defs>", "<style>.b rect{fill:red}</style><defs>", 1);
        let xml = roxmltree::Document::parse(&text).unwrap();
        assert_eq!(measure(&xml, Cost { tests: eleven - 1, ..NO_LIMITS }, usize::MAX).err(), Some(Past::Tests));
        assert!(measure(&xml, Cost { tests: eleven, ..NO_LIMITS }, usize::MAX).is_ok());
    }

    /// Each alternative of a `:not()` counts as a test of the cascade, for each element.
    #[test]
    fn not_alternatives_count_as_tests() {
        let alternatives: Vec<String> = (0..1000).map(|i| format!(".m{i}")).collect();
        let text = svg(&format!("<style>g:not({}){{fill:red}}</style>{}", alternatives.join(","), "<g/>".repeat(1000)));
        let xml = roxmltree::Document::parse(&text).unwrap();
        let tests = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}")).tests;
        assert!(tests > 1000 * 1000, "{tests}");
        assert_eq!(measure(&xml, Cost { tests: 1000 * 1000, ..NO_LIMITS }, usize::MAX).err(), Some(Past::Tests));
    }

    /// Matching as usvg matches stops once its tests pass what the limits have left, as when an
    /// SVG image gets what the SVG showing it left.
    #[test]
    fn usvg_matching_stops_at_what_is_left() {
        let never = nested(60, &format!(".missing{} {{fill:red}}", " g".repeat(20)));
        let xml = roxmltree::Document::parse(&never).unwrap();
        let cascade = Measure::new(&xml).cascade(&xml, NO_LIMITS).unwrap_or_else(|p| panic!("{p:?}")).tests;
        assert_eq!(measure(&xml, Cost { tests: cascade + 1000, ..NO_LIMITS }, usize::MAX).err(), Some(Past::Tests));
        let (_, steps) = USVG_TESTS.get();
        assert!((1000..1100).contains(&steps), "{steps}");
        // The rule tests stop at what is left of theirs as well, inside a text too, which is
        // measured as one element.
        let spans = "<tspan class='cls-1'>a</tspan>".repeat(1000);
        for text in [class_rules(10, 100), class_rules(10, 0).replace("</svg>", &format!("<text>{spans}</text></svg>"))] {
            let xml = roxmltree::Document::parse(&text).unwrap();
            let most = reached(xml.root_element()) as u64 * 10 + 50;
            assert_eq!(measure(&xml, Cost { rule_tests: most, ..NO_LIMITS }, usize::MAX).err(), Some(Past::Tests));
            let (rules, _) = USVG_TESTS.get();
            assert!((most..most + 20).contains(&rules), "{rules} {most}");
        }
    }

    /// `rules` one-class rules, as an SVG export with internal CSS writes them, and `paths` paths
    /// of those classes in turn.
    fn class_rules(rules: usize, paths: usize) -> String {
        let sheet: String = (1..=rules).map(|i| format!(".cls-{i}{{fill:#{:06x};stroke:none}}", i * 997)).collect();
        let shapes: String = (0..paths).map(|i| format!("<path class='cls-{}' d='M{i} 0h1v1z'/>", i % rules + 1)).collect();
        svg(&format!("<defs><style>{sheet}</style></defs>{shapes}"))
    }

    /// The rule tests count for each copy a `<use>` shows: an SVG whose elements, each matched
    /// once, fit what is left of the rule limit is refused when its copies do not.
    #[test]
    fn rule_tests_count_for_each_copy() {
        let rules = 5;
        let uses = "<use href='#shapes'/>".repeat(100);
        let text = class_rules(rules, 3).replace("</defs>", "</defs><g id='shapes'>").replace("</svg>", &format!("</g>{uses}</svg>"));
        let xml = roxmltree::Document::parse(&text).unwrap();
        let total = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}")).rule_tests;
        let (direct, _) = USVG_TESTS.get();
        let least = reached(xml.root_element()) as u64 * rules as u64;
        assert!(least < direct && direct < total, "{least} {direct} {total}");

        let left = Cost { rule_tests: direct, ..NO_LIMITS };
        assert_eq!(measure(&xml, left, usize::MAX).err(), Some(Past::Tests));
        let (matched, _) = USVG_TESTS.get();
        assert!(matched > 0 && matched <= direct, "{matched} {direct}");
    }

    /// usvg tests every rule against every element: those tests count toward the rule limit, and
    /// one-class rules step to no other element, so many of them on many paths stay within the
    /// limit on steps (#12071). 60,000 paths and 300 rules, thirty times these, fit both limits.
    #[test]
    fn rules_tested_on_every_element_count_toward_the_rule_limit() {
        let (rules, paths) = (300, 2000);
        let text = class_rules(rules, paths);
        let xml = roxmltree::Document::parse(&text).unwrap();
        let c = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
        assert!(c.rule_tests >= (rules * paths) as u64, "{c:?}");
        // The import's own cascade tests only the rule filed under each path's class.
        assert!(c.tests < 10 * paths as u64, "{c:?}");
        assert!(30 * c.rule_tests <= MAX_RULE_TESTS && 30 * c.tests <= MAX_SELECTOR_TESTS, "{c:?}");
        assert_eq!(measure(&xml, Cost { rule_tests: c.rule_tests - 1, ..NO_LIMITS }, usize::MAX).err(), Some(Past::Tests));
        assert_eq!(measure(&xml, Cost { tests: c.tests, rule_tests: c.rule_tests, ..NO_LIMITS }, usize::MAX), Ok(c));
        // Every element is tested against every rule at least once: an SVG whose elements times
        // its rules pass the limit is refused before any matching.
        let least = reached(xml.root_element()) as u64 * rules as u64;
        assert!(least >= (rules * paths) as u64 && least <= c.rule_tests, "{least} {c:?}");
        let (result, spent) = measure_spending(&xml, Cost { rule_tests: least - 1, ..NO_LIMITS }, usize::MAX);
        assert_eq!((result.err(), spent.rule_tests), (Some(Past::Tests), 0));
    }

    /// An SVG of 60,000 paths styled by 300 one-class rules fits the reader's own limits (#12071).
    #[test]
    fn many_paths_with_many_class_rules_fit_the_limits() {
        let text = class_rules(300, 60_000);
        let xml = roxmltree::Document::parse(&text).unwrap();
        // Any number of elements, as on a machine with room for them.
        let c = check(&xml, Cost { elements: u64::MAX, ..Cost::limits() }, usize::MAX).unwrap_or_else(|e| panic!("{e}"));
        assert!(c.rule_tests >= 300 * 60_000, "{c:?}");
    }

    /// Each step a selector takes to a sibling counts toward the limit on steps, also from the
    /// element the rule is tested on and when there is no sibling to step to.
    #[test]
    fn steps_to_siblings_count_toward_the_step_limit() {
        let paths = 50;
        let text = svg(&format!("{}<defs><style>* + path{{fill:red}}</style></defs>", "<path d='M0 0h1'/>".repeat(paths)));
        let xml = roxmltree::Document::parse(&text).unwrap();
        measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
        let (_, steps) = USVG_TESTS.get();
        assert!(steps >= paths as u64, "{steps}");
    }

    /// Each `:first-child` sibling lookup counts toward the step limit, even on the first child.
    #[test]
    fn first_child_lookups_count_toward_the_step_limit() {
        let paths = 50;
        let text = svg(&format!("{}<defs><style>path:first-child{{fill:red}}</style></defs>", "<path d='M0 0h1'/>".repeat(paths)));
        let xml = roxmltree::Document::parse(&text).unwrap();
        measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
        let (_, steps) = USVG_TESTS.get();
        assert!(steps >= paths as u64, "{steps}");
    }

    /// An SVG past the rule limit before any matching is still too deep when its copies nest past
    /// the depth, as an SVG image it is then left out instead of refusing the SVG showing it.
    #[test]
    fn copies_too_deep_are_found_before_the_rule_limit_refuses() {
        let text = class_rules(10, 100).replace("</svg>", "<use id='u' href='#p'/><use href='#u'/><path id='p' d='M0 0h1'/></svg>");
        let xml = roxmltree::Document::parse(&text).unwrap();
        let few = Cost { rule_tests: 50, ..NO_LIMITS };
        assert_eq!(measure(&xml, few, 2).err(), Some(Past::Depth));
        assert_eq!(measure(&xml, few, usize::MAX).err(), Some(Past::Tests));
        assert_eq!(measure(&xml, NO_LIMITS, 2).err(), Some(Past::Depth));
    }

    /// Each class of a compound is looked for in the element's class list, so the tests grow with
    /// the list's length: in the import's own cascade (a `:not()` rule, which usvg drops) and as
    /// usvg matches.
    #[test]
    fn class_tests_grow_with_the_class_list() {
        let list = (0..1000).map(|i| format!("c{i}")).collect::<Vec<_>>().join(" ");
        let classes: String = (0..100).map(|i| format!(".c{i}")).collect();
        let scans = 100 * css::scan_tests(list.len());
        let tests = |rule: &str| {
            let text = svg(&format!("<style>{rule}{{fill:red}}</style><g class='{list}'/>"));
            let xml = roxmltree::Document::parse(&text).unwrap();
            measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}")).tests
        };
        let cascade = tests(&format!("g:not(.x{classes})"));
        assert!(cascade >= scans, "{cascade} {scans}");
        tests(&format!("g{classes}"));
        let (rules, steps) = USVG_TESTS.get();
        assert!(rules + steps >= scans, "{rules} {steps} {scans}");
        // Past the first test of each scan, the list's length counts toward the tighter limit.
        assert!(steps >= scans - 100, "{steps} {scans}");
    }
}
