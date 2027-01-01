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
//! [`MAX_RULE_TESTS`], and grow with the rules times the elements. A selector whose leftmost part
//! matches nothing goes up all the ancestors of each element its last part matches: each step to a
//! parent or sibling, found or not, and the tests of the elements a selector steps to count toward
//! [`MAX_SELECTOR_TESTS`]. An SVG past either limit is refused, and one whose elements times its
//! rules are already past [`MAX_RULE_TESTS`] is refused without matching. A look at an attribute counts one test for every 16 attributes of the element it scans,
//! and one for every 16 bytes of the value it compares: the first of each where the element's
//! tests count, the others toward [`MAX_SELECTOR_TESTS`]. Matching stops once the tests pass what
//! is left of either limit.
//!
//! The rules of all style sheets are kept in order of specificity. Where a style sheet has a rule
//! that goes before rules of the style sheets above it, those rules are put in order again: each one
//! counts as [`MOVED_RULE_TESTS`] tests toward [`MAX_RULE_TESTS`], counted before the style sheets
//! are read as one ([`rules_moved`]). They stay counted when the import's edits empty the style sheets
//! ([`moves_left_out`]).
//!
//! The import's own style cascade (`css::Styles`) keeps the declarations of the rules that match
//! each element, once per element, and reads selectors usvg drops (`:not()`). What it keeps and the
//! tests it makes count toward the same limits, measured before it runs.
//!
//! An SVG whose style sheets, or one `style` attribute, have more than [`max_style_parts`] parts is
//! refused before any of that: reading a style sheet keeps something for each part. So is one whose
//! style sheets have more declarations than that, each counted for every selector of its rule: usvg
//! gives each selector a copy of them. The style sheets usvg makes keep that many rules and
//! declarations together, each declaration counted the same way: an SVG with more is refused as well.
//! The bytes a rule's declarations copy are added up once, not for each element it matches.
//!
//! An SVG that nests too deep and is past another limit counts as too deep, as far as its elements and
//! what its `<use>`s show tell ([`nests_past`]): an SVG image that is too deep is left out, and one past
//! another limit refuses the SVG that shows it.
//!
//! All these limits hold for each chunk of the imported SVG ([`chunks`]): [`Cost::limits`] and
//! [`max_style_parts`] give those of the whole SVG.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;

use usvg::roxmltree;

use super::circles::Listed;
use super::foreign_object::is_foreign;
use super::{MAX_NODES, SVG_NS, XNode, css};
use crate::{MAX_ELEMENT_DEPTH, SvgError, chunks};

/// Most elements usvg may make of a chunk of an SVG: [`MAX_NODES`], and below the [`USVG_ELEMENTS`]
/// past which usvg stops (its count includes a root of its own).
pub(crate) const MAX_SVG_ELEMENTS: usize = if MAX_NODES < USVG_ELEMENTS { MAX_NODES } else { USVG_ELEMENTS - 1 };

/// The elements of a chunk of an SVG past which usvg stops reading.
const USVG_ELEMENTS: usize = 1_000_000;

/// The elements past which usvg stops reading an SVG in the drawing being imported.
pub(super) fn usvg_elements() -> usize {
    chunks::count(USVG_ELEMENTS)
}

/// Memory an element takes, about, from reading the SVG to drawing what is made of it (bytes): a
/// 400,000-path SVG converted to PNG peaked at about 4.4 KB a path (#10165), with room to spare.
pub(super) const ELEMENT_BYTES: u64 = 8 << 10;

/// Most elements usvg may make of an SVG on this machine: [`MAX_SVG_ELEMENTS`] for each chunk of the
/// drawing being imported, fewer when the installed memory (or the process's cgroup limit) has room for
/// fewer, so a large SVG is refused with an error instead of running out of memory.
pub(crate) fn max_elements() -> u64 {
    elements_for(memory())
}

/// The installed memory in bytes, read once.
fn memory() -> Option<u64> {
    static MEMORY: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *MEMORY.get_or_init(vectorcraft_render::installed_memory)
}

/// [`max_elements`] with `memory` bytes installed (`None` or 0: not known).
fn elements_for(memory: Option<u64>) -> u64 {
    let most = chunks::most(MAX_SVG_ELEMENTS as u64);
    memory.filter(|&m| m > 0).map_or(most, |m| (m / ELEMENT_BYTES).min(most))
}

/// The error for an SVG past [`max_elements`]: naming the memory when that is what limits it.
fn too_many_elements() -> SvgError {
    let (most, of_chunks) = (max_elements(), chunks::count(MAX_SVG_ELEMENTS));
    match memory() {
        Some(memory) if most < of_chunks as u64 => SvgError::TooLargeForMemory(most as usize, memory >> 20),
        _ => SvgError::TooLarge(of_chunks),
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

/// The tests toward [`MAX_RULE_TESTS`] that a rule counts as each time it is put in order again
/// ([`rules_moved`]): VectorCraft's own value, with which 100,000,000 come to the limit.
const MOVED_RULE_TESTS: u64 = 10;

/// What usvg keeps for each value it copies besides its bytes (the count and length of a shared
/// string).
const COPY: u64 = 16;

/// How many times the bytes counted for the copied styles they may take in memory: a short value is in a list of
/// attributes that grows, beside a string of its own.
pub(super) const STYLE_COPIES: u64 = 8;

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
    (n.is_element() && matches!(name.namespace(), None | Some(SVG_NS)) && is_svg_name(name.name())).then(|| name.name())
}

/// Does usvg read elements of SVG's named `name`?
pub(super) fn is_svg_name(name: &str) -> bool {
    ELEMENTS.contains(&name)
}

/// Does usvg take `n` for a part of the element it stands in? It skips the elements it doesn't
/// read with all they hold, and a `<style>` is part of the whole document.
pub(super) fn is_part(n: &XNode) -> bool {
    svg_name(*n).is_some_and(|name| name != "style")
}

/// Does usvg read the attributes in the namespace `ns`: none, SVG, XLink or XML?
pub(super) fn reads_namespace(ns: Option<&str>) -> bool {
    matches!(ns, None | Some(SVG_NS | XLINK_NS | roxmltree::NS_XML_URI))
}

/// The value of attribute `name` of `n`, in a namespace usvg reads attributes of ([`reads_namespace`]):
/// that of the first when there are more.
pub(super) fn value<'a>(n: XNode<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name && reads_namespace(a.namespace())).map(|a| a.value())
}

/// The attribute that holds the link of `n`, as usvg reads it: its `href`, else its `xlink:href`, in
/// either order.
pub(super) fn link<'a, 'i>(n: XNode<'a, 'i>) -> Option<roxmltree::Attribute<'a, 'i>> {
    let given = |ns: Option<&str>| n.attributes().find(|a| a.name() == "href" && a.namespace() == ns);
    given(None).or_else(|| given(Some(XLINK_NS)))
}

/// The link of `n`, as usvg reads it.
pub(super) fn link_of<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    link(n).map(|a| a.value())
}

/// The id the link of `n` refers to, as usvg reads it.
pub(super) fn shown_id<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    Some(svgtypes::IRI::from_str(link_of(n)?).ok()?.0)
}

/// The id of the element whose text `<tref>` `n` shows. usvg reads this link in another way than
/// [`link`]: an `xlink:href` wins, and without one an `href` in any namespace counts.
pub(super) fn tref_id<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    // test-lint: allow foreign-href usvg reads the href of a <tref> in any namespace
    let link = n.attribute((XLINK_NS, "href")).or_else(|| n.attribute("href"))?;
    Some(svgtypes::IRI::from_str(link).ok()?.0)
}

/// The element `<use>` `u` refers to, as usvg resolves it: `ids` holds the first element of each id.
pub(super) fn link_target<'a, 'i>(u: XNode<'a, 'i>, ids: &HashMap<&'a str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    ids.get(shown_id(u)?).copied()
}

/// Each id of `xml` with the first element that has it ([`link_target`]).
pub(super) fn first_ids<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> HashMap<&'a str, XNode<'a, 'i>> {
    let mut ids = HashMap::new();
    for n in xml.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    ids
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

/// Does usvg find that `selector` matches `n`? `steps` counts the tests; `None` once it passes `most`.
pub(super) fn selector_matches(selector: &simplecss::Selector, n: XNode, steps: &mut u64, most: u64) -> Option<bool> {
    let left = most.saturating_sub(*steps);
    let tests = Tests { most_rules: left, most_steps: left, ..Tests::default() };
    let found = selector.matches(&Element { node: n, tests: &tests, subject: true });
    *steps = steps.saturating_add(1).saturating_add(tests.rules.get()).saturating_add(tests.steps.get());
    (*steps <= most).then_some(found)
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
    /// The tests of each rule against the element it is tested on, with those counted for the rules
    /// put in order again ([`MOVED_RULE_TESTS`]).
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
    /// The most the drawing being imported and the SVG images it shows may cost together.
    pub(crate) fn limits() -> Cost {
        Cost {
            elements: max_elements(),
            bytes: chunks::most(MAX_COPIED_STYLES),
            tests: chunks::most(MAX_SELECTOR_TESTS),
            rule_tests: chunks::most(MAX_RULE_TESTS),
            converted: chunks::most(MAX_CONVERTED),
            walked: chunks::most(MAX_WALKED),
            searched: chunks::most(MAX_WALKED),
            listed: Listed::MOST,
        }
    }

    /// `self`, when it is within what one chunk may take or there is the memory for its elements, those
    /// that conversions make and its copied styles, without what `before`, a part of `self`, counts.
    fn within_memory(self, before: Cost) -> Result<Cost, SvgError> {
        let past = self.elements > MAX_SVG_ELEMENTS as u64 || self.converted > MAX_CONVERTED || self.bytes > MAX_COPIED_STYLES;
        let new = self.less(before);
        let elements = new.elements.saturating_add(new.converted);
        chunks::need(past, elements.saturating_mul(ELEMENT_BYTES).saturating_add(new.bytes.saturating_mul(STYLE_COPIES)))?;
        Ok(self)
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
        self.conversions_after(Cost::default(), memory)
    }

    /// [`Cost::conversions_within`] when what `before`, a part of `self`, counts is in memory: the free
    /// memory needs room for the rest.
    pub(super) fn conversions_after(self, before: Cost, memory: Option<u64>) -> Result<Cost, SvgError> {
        let most = Cost::limits();
        if self.converted > most.converted {
            return Err(SvgError::TooLarge(most.converted as usize));
        }
        if self.walked.saturating_add(self.searched).saturating_add(self.listed.compared()) > most.walked {
            return Err(SvgError::TooLarge(most.walked as usize));
        }
        match memory.filter(|&m| m > 0) {
            Some(memory) if self.converted > 0 && self.elements.saturating_add(self.converted) > memory / ELEMENT_BYTES => {
                Err(SvgError::TooLargeForMemory((memory / ELEMENT_BYTES) as usize, memory >> 20))
            }
            _ => self.within_memory(before),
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
    /// The bytes usvg copies for the declarations of each rule of `sheet` ([`copied`]).
    rule_bytes: Vec<u64>,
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
        Measure::with_sheets(xml, sheet_texts(xml), css::Styles::new(xml))
    }

    /// [`Measure::new`], with the style sheets `texts` and the import's own `cascade` in place of those
    /// of `xml`.
    fn with_sheets(xml: &'a roxmltree::Document<'i>, texts: impl Iterator<Item = &'a str>, cascade: css::Styles) -> Self {
        #[cfg(test)]
        USVG_TESTS.set((0, 0));
        // Only a `<use>` and a `<tref>` ask for an element by its id.
        let asks = xml.descendants().any(|n| matches!(svg_name(n), Some("use" | "tref")));
        let ids = if asks { first_ids(xml) } else { HashMap::new() };
        let mut sheet = empty_sheet();
        for text in texts {
            sheet.parse_more(text);
        }
        let bytes = |rule: &simplecss::Rule| css::counted(rule.declarations.iter()).map(copied).fold(0, u64::saturating_add);
        let mut m = Measure {
            ids,
            rule_bytes: sheet.rules.iter().map(bytes).collect(),
            sheet,
            tests: Tests { most_rules: chunks::most(MAX_RULE_TESTS), most_steps: chunks::most(MAX_SELECTOR_TESTS), ..Tests::default() },
            cascade_tests: Cell::new(0),
            cascade,
            holds_use_of_itself: HashSet::new(),
            used_by: HashMap::new(),
            tref_text: HashMap::new(),
            matching: true,
        };
        if !asks {
            return m;
        }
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

    /// The elements usvg makes inside element `n` (its children, or what a `<use>` shows; a `<text>` is
    /// measured as one), and the one element a `<use>` shows alone. Native HTML labels
    /// also cost text bytes per copy, even though usvg skips the original element.
    fn parts(&self, n: XNode<'a, 'i>) -> (Vec<XNode<'a, 'i>>, Option<XNode<'a, 'i>>) {
        match svg_name(n) {
            Some("text") => (vec![], None),
            Some("use") => match self.shows(n) {
                Shows::All(link) => (vec![link], None),
                Shows::Bare(link) => (vec![], Some(link)),
                Shows::Nothing => (self.target(n).filter(|t| is_foreign(*t)).into_iter().collect(), None),
            },
            None => (vec![], None),
            _ => (n.children().filter(|t| is_part(t) || is_foreign(*t)).collect(), None),
        }
    }

    /// Element `n` alone, as usvg makes one copy of it: the bytes of style values it copies into
    /// it, and the selector tests usvg makes to find them (each rule tested counts as one rule test
    /// too). Its rules stop once the tests are past what is left of them.
    fn own(&self, n: XNode) -> Cost {
        let (rules, steps) = (self.tests.rules.get(), self.tests.steps.get());
        let mut bytes = 0u64;
        for (rule, rule_bytes) in self.sheet.rules.iter().zip(&self.rule_bytes) {
            if !self.matching || self.tests.past() {
                break;
            }
            self.tests.rules.set(self.tests.rules.get().saturating_add(1));
            #[cfg(test)]
            USVG_TESTS.set((self.tests.rules.get(), self.tests.steps.get()));
            if rule.selector.matches(&Element { node: n, tests: &self.tests, subject: true }) {
                bytes = bytes.saturating_add(*rule_bytes);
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
        let html = is_foreign(t);
        for d in t.descendants().skip(1) {
            if d.is_text() {
                let len = d.text().map_or(0, str::len) as u64;
                cost = cost.add(Cost { elements: 1, bytes: COPY + len, ..Cost::default() });
            } else if html && d.tag_name().namespace() == Some("http://www.w3.org/1999/xhtml") {
                // Before CSS resolution, any supported wrapper can be a block.
                // Bound both boundaries even when adjacent breaks later collapse.
                let bytes = match d.tag_name().name() {
                    "br" => 1,
                    "div" | "p" | "span" => 2,
                    _ => 0,
                };
                cost.bytes = cost.bytes.saturating_add(bytes);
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
        let Some(target) = tref_id(r).and_then(|id| self.ids.get(id).copied()) else { return 0 };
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
        Past::Bytes => SvgError::StylesTooLarge((chunks::most(MAX_COPIED_STYLES) >> 20) as usize),
        Past::Tests => SvgError::StylesTooComplex,
        Past::Depth => SvgError::TooDeep(MAX_ELEMENT_DEPTH),
        Past::Parts => SvgError::TooManyStyles(max_style_parts()),
        Past::Memory => SvgError::NoMemory,
    });
    (result.and_then(|cost| cost.within_memory(Cost::default())), tests)
}

/// The limit [`measure`] stopped at.
#[derive(Debug, PartialEq)]
enum Past {
    Elements,
    Bytes,
    Tests,
    Depth,
    /// [`max_style_parts`].
    Parts,
    /// The free memory, for style sheets past what one chunk may have.
    Memory,
}

/// Most parts ([`sheet_parts`]) the style sheets of an SVG may have in all, most parts
/// ([`attribute_parts`]) a `style` attribute may have, and most declarations the style sheets may have,
/// each counted for every selector of its rule: VectorCraft's own limit, for each chunk of the drawing being
/// imported ([`max_style_parts`]). An SVG image is counted alone: what is kept for the styles of one goes
/// before the next is read.
pub(super) const MAX_STYLE_PARTS: usize = 4_000_000;

/// Memory a part of a style sheet takes, about (bytes): `simplecss` takes about 350 for a selector of one name
/// with its copy of one declaration, from the sizes of its types. The rest is room to spare.
const STYLE_PART_BYTES: u64 = 512;

/// The most style parts ([`MAX_STYLE_PARTS`]) in the drawing being imported.
pub(super) fn max_style_parts() -> usize {
    chunks::count(MAX_STYLE_PARTS)
}

/// A style sheet that keeps as many rules and declarations as the drawing being imported may have.
pub(super) fn empty_sheet<'a>() -> simplecss::StyleSheet<'a> {
    simplecss::StyleSheet::with_limit(max_style_parts())
}

/// The parts of style sheet `css`: a bound on the rules, selectors, pieces of a selector and
/// declarations that reading it can keep, from the characters that start or end one, those in strings and
/// comments too. A run of white space counts as one: it parts the elements a selector names.
fn sheet_parts(css: &str) -> usize {
    let mut after_space = false;
    let starts = |c: &char| {
        let space = c.is_whitespace();
        let first = !std::mem::replace(&mut after_space, space);
        if space { first } else { matches!(*c, ':' | ';' | ',' | '{' | '}' | '.' | '#' | '[' | '>' | '+' | '~') }
    };
    css.chars().filter(starts).count()
}

/// The parts of a `style` attribute: what its `;`s and braces end, empty parts included, and what follows
/// the last of them. Those in a string, a comment or a function end none. The cascade, the search for
/// colors and `simplecss` find the end of some of these in different places (a string with a line break or
/// a `\`, a function in a function): from one of those on, every `;` and brace counts.
pub(super) fn attribute_parts(style: &str) -> usize {
    const ENDS: [char; 3] = [';', '{', '}'];
    // Do all find the end of a function that holds `inside` at the first `)`? It is one string, or has none.
    let plain = |inside: &str| {
        let text = inside.trim();
        let string = ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q).filter(|s| !s.contains([*q, '\n'])));
        !inside.contains(['(', '\\', '{', '}']) && (string.is_some() || !inside.contains(['"', '\'']) && !inside.contains("/*"))
    };
    let mut count = 0usize;
    let (mut rest, mut last) = (style, style);
    while let Some((opener, after)) =
        rest.find([';', '{', '}', '"', '\'', '(', '/', '\\']).and_then(|at| Some((rest.get(at..=at)?, rest.get(at + 1..)?)))
    {
        let past = match opener {
            ";" | "{" | "}" => {
                count += 1;
                last = after;
                Some(after)
            }
            "(" => after.split_once(')').filter(|(inside, _)| plain(inside)).map(|(_, after)| after),
            "/" => match after.strip_prefix('*') {
                Some(comment) => comment.split_once("*/").map(|(_, after)| after),
                None => Some(after),
            },
            "\\" => None,
            quote => after.split_once(quote).filter(|(string, _)| !string.contains(['\\', '\n'])).map(|(_, after)| after),
        };
        let Some(past) = past else { return count + after.matches(ENDS).count() + 1 };
        rest = past;
    }
    count + usize::from(!last.trim().is_empty())
}

/// A brace that usvg's style sheets may read as part of a string, a comment or a function.
struct Hidden;

/// Where the first brace of `css` is, outside strings, comments and functions as `simplecss` reads them.
fn first_brace(css: &str) -> Result<Option<usize>, Hidden> {
    let mut rest = css;
    while let Some((before, opener, after)) =
        rest.find(['{', '}', '"', '\'', '(', '/']).and_then(|at| Some((rest.get(..at)?, rest.get(at..=at)?, rest.get(at + 1..)?)))
    {
        // How much of `after` belongs to what `opener` starts, all of it when nothing ends it.
        let len = match opener {
            "{" | "}" => return Ok(Some(css.len() - rest.len() + before.len())),
            "(" => after.find(')').map(|at| at + 1),
            "/" if after.starts_with('*') => after.get(1..).and_then(|text| text.find("*/")).map(|at| at + 3),
            "/" => Some(0),
            quote => after.match_indices(quote).map(|(at, _)| at).find(|at| !after.get(..*at).is_some_and(|s| s.ends_with('\\'))).map(|at| at + 1),
        };
        let (inside, left) = after.split_at_checked(len.unwrap_or(after.len())).unwrap_or((after, ""));
        if inside.contains(['{', '}']) {
            return Err(Hidden);
        }
        rest = left;
    }
    Ok(None)
}

/// What follows the `}` that closes the block whose content `css` starts in, any braces in it matched.
fn after_block(css: &str) -> &str {
    let mut depth = 0usize;
    let closes = |(_, brace): &(usize, &str)| {
        if *brace == "{" {
            depth += 1;
            return false;
        }
        let closes = depth == 0;
        depth = depth.saturating_sub(1);
        closes
    };
    css.match_indices(['{', '}']).find(closes).and_then(|(at, _)| css.get(at + 1..)).unwrap_or("")
}

/// How many declarations the block whose content `css` starts in has, read as `simplecss` reads them, and
/// what follows the block. For a block with a [`Hidden`] brace, which may hold another where a declaration
/// can't be read.
fn declarations(css: &str) -> Result<(usize, &str), Hidden> {
    fn past_comments(css: &str) -> &str {
        let mut left = css;
        loop {
            left = left.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
            let Some(comment) = left.strip_prefix("/*") else { return left };
            left = comment.split_once("*/").map_or("", |(_, after)| after);
        }
    }
    let (mut count, mut last) = (0usize, None);
    for declaration in simplecss::DeclarationTokenizer::from(css) {
        count += 1;
        last = Some(declaration.value);
    }
    let mut left = past_comments(css);
    if let Some(value) = last {
        // Past the last value, its `!important` and the `;`s after it.
        let end = (value.as_ptr() as usize + value.len()).saturating_sub(css.as_ptr() as usize);
        left = past_comments(css.get(end..).unwrap_or(""));
        if let Some(priority) = left.strip_prefix('!') {
            let priority = past_comments(priority);
            left = past_comments(priority.strip_prefix("important").unwrap_or(priority));
        }
        while let Some(more) = left.strip_prefix(';') {
            left = past_comments(more);
        }
    }
    let end = first_brace(left)?;
    Ok((count, end.and_then(|at| left.get(at..)).map_or("", after_block)))
}

/// Does `css` start with something `simplecss` finds no selector in? It then skips to the next `{`,
/// whatever holds it, and keeps nothing of the rule. What is left of an `@import` it ends at a `;` in its
/// address starts so.
fn starts_no_selector(css: &str) -> bool {
    let named = css.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let rest = if named { css.trim_start_matches(is_name) } else { css };
    rest.starts_with(|c: char| matches!(c, '0'..='9' | '"' | '\'' | '&' | '=' | '%' | '?' | '(' | ')' | ';' | '@' | '!' | '}'))
}

/// At least as many declarations as usvg's style sheets keep of style sheet `css`: those of a rule for
/// each of its selectors, as they give each a copy (`simplecss` 0.2). The commas before a block bound its
/// selectors and the `:`s in it its declarations. The rules are told apart as `simplecss` does; from one it
/// may read otherwise, the rest of the sheet counts as one rule.
fn sheet_copies(css: &str) -> usize {
    let copies = |head: &str, declarations: usize| head.matches(',').count().saturating_add(1).saturating_mul(declarations);
    let mut total = 0usize;
    let mut left = css;
    loop {
        left = left.trim_start_matches([' ', '\t', '\n', '\r', '\x0c']);
        if let Some(comment) = left.strip_prefix("/*") {
            left = comment.split_once("*/").map_or("", |(_, after)| after);
            continue;
        }
        if left.is_empty() {
            return total;
        }
        if let Some(rule) = left.strip_prefix('@') {
            // An at-rule is skipped, up to its `;` or with its block.
            if !rule.strip_prefix('-').unwrap_or(rule).starts_with(|c: char| c.is_ascii_alphabetic()) {
                return total.saturating_add(copies(left, left.matches(':').count()));
            }
            let end = rule.find([';', '{']).and_then(|at| rule.get(at..)).unwrap_or("");
            left = end.strip_prefix('{').map_or_else(|| end.strip_prefix(';').unwrap_or(""), after_block);
            continue;
        }
        let brace = if starts_no_selector(left) { Ok(Some(0)) } else { first_brace(left) };
        let Ok(brace) = brace else { return total.saturating_add(copies(left, left.matches(':').count())) };
        // A `}` before the block ends the selectors, which take the next block all the same.
        let open = brace.and_then(|at| Some(at + left.get(at..)?.find('{')?));
        let Some((head, block)) = open.and_then(|at| Some((left.get(..at)?, left.get(at + 1..)?))) else { return total };
        let (count, after) = match first_brace(block) {
            Ok(end) => {
                let (inside, after) = end.and_then(|at| block.split_at_checked(at)).unwrap_or((block, ""));
                (inside.matches(':').count(), after_block(after))
            }
            Err(Hidden) => match declarations(block) {
                Ok(read) => read,
                Err(Hidden) => return total.saturating_add(copies(left, left.matches(':').count())),
            },
        };
        if !starts_no_selector(head) {
            total = total.saturating_add(copies(head, count));
        }
        left = after;
    }
}

/// Refuses styles that `simplecss` cut short: `sheet` has more rules and declarations, each counted for
/// every selector of its rule, than it keeps, and the rest of them are missing from it.
pub(super) fn check_whole(sheet: &simplecss::StyleSheet) -> Result<(), SvgError> {
    if sheet.truncated() { Err(SvgError::TooManyStyles(max_style_parts())) } else { Ok(()) }
}

/// The `<style>` elements usvg reads: those of no type or of `text/css`.
fn sheets<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    xml.descendants().filter(|n| n.has_tag_name("style") && n.attribute("type").is_none_or(|t| t == "text/css"))
}

/// The style sheets as usvg reads them: the first thing in each `<style>`, when that is a text.
fn sheet_texts<'a>(xml: &'a roxmltree::Document) -> impl Iterator<Item = &'a str> {
    sheets(xml).filter_map(|n| n.text())
}

/// The style sheets of `xml` as the import's edits read them, all the texts of each `<style>` as one
/// ([`prepass`](super::prepass)). `None` when none has a text that [`sheet_texts`] leaves out.
fn joined_texts(xml: &roxmltree::Document) -> Option<Vec<String>> {
    if sheets(xml).all(|n| n.children().filter(XNode::is_text).count() == usize::from(n.text().is_some())) {
        return None;
    }
    Some(sheets(xml).map(|n| n.children().filter(XNode::is_text).filter_map(|t| t.text()).collect()).collect())
}

/// Would `simplecss` cut the style sheets `texts` short, read as one?
fn is_cut_short(texts: &[String]) -> bool {
    let mut sheet = empty_sheet();
    for text in texts {
        sheet.parse_more(text);
    }
    sheet.truncated()
}

/// How many times `simplecss` puts a rule of an earlier style sheet in order again when it reads
/// `texts` as one: for each text, the rules before it of a higher specificity than its lowest. Each
/// text is read alone here, which moves none. It stops at the first count past `most`. With it, how
/// many counts of the rules of one specificity it added up.
fn rules_moved<'t>(texts: impl Iterator<Item = &'t str>, most: u64) -> (u64, u64) {
    let mut texts = texts.peekable();
    // How many rules there are so far of each specificity.
    let mut rules = BTreeMap::<[u8; 3], u64>::new();
    let (mut moved, mut added) = (0u64, 0u64);
    while let Some(text) = texts.next() {
        if rules.is_empty() && texts.peek().is_none() {
            break;
        }
        let mut sheet = empty_sheet();
        sheet.parse_more(text);
        if let Some(lowest) = sheet.rules.first().map(|rule| rule.selector.specificity()) {
            for (_, count) in rules.range((Bound::Excluded(lowest), Bound::Unbounded)) {
                moved = moved.saturating_add(*count);
                added += 1;
                if moved > most {
                    return (moved, added);
                }
            }
        }
        for rule in &sheet.rules {
            *rules.entry(rule.selector.specificity()).or_default() += 1;
        }
    }
    (moved, added)
}

/// [`rules_moved`] for the style sheets of `xml`: the most of what usvg moves and what the import's edits
/// move of `joined` ([`joined_texts`]), and the counts added up for both.
fn moved_in(xml: &roxmltree::Document, joined: Option<&[String]>, most: u64) -> (u64, u64) {
    let (of_joined, added_joined) = joined.map_or((0, 0), |texts| rules_moved(texts.iter().map(String::as_str), most));
    let (moved, added) = rules_moved(sheet_texts(xml), most);
    (moved.max(of_joined), added.saturating_add(added_joined))
}

/// What `moved` rules put in order again count as.
fn moves_cost(moved: u64) -> Cost {
    Cost { rule_tests: moved.saturating_mul(MOVED_RULE_TESTS), ..Cost::default() }
}

/// What the rules that the style sheets of `xml` put in order again count as, for an SVG that passed
/// [`check`], whose cost holds it.
pub(super) fn moves(xml: &roxmltree::Document) -> Cost {
    moves_cost(moved_in(xml, joined_texts(xml).as_deref(), chunks::most(MAX_RULE_TESTS) / MOVED_RULE_TESTS).0)
}

/// The part of `moves`, those of an SVG as it was written, that the cost of `read`, its text after the
/// import's edits, does not hold: the edits can write what the style sheets set in `style` attributes and
/// empty them, once they have read them as one.
pub(super) fn moves_left_out(moves: Cost, read: &roxmltree::Document) -> Cost {
    moves.less(self::moves(read))
}

/// A rule whose declarations, each counted for every selector, are one fewer than [`MAX_STYLE_PARTS`],
/// and with the rules of its selectors more than the style sheet of one chunk keeps.
#[cfg(test)]
pub(super) fn rule_cut_short() -> String {
    let (selectors, declarations) = (2001, 1999);
    assert_eq!(selectors * declarations, MAX_STYLE_PARTS - 1);
    format!("{}{{{}}}", vec!["a"; selectors].join(","), "b:c;".repeat(declarations))
}

/// The largest of the [`sheet_parts`] and the [`sheet_copies`] of the style sheets of `xml` in all, and the
/// [`attribute_parts`] of one of its `style` attributes longer than `few` bytes, as a shorter one has no more
/// parts than that. With it, a bound on what is kept of them at a time: the rules and the declarations of
/// the style sheets together, or the parts of the attribute. It stops at the first count past `most`. It
/// counts and keeps nothing for what it counts, so that it can run before anything reads the styles. The
/// parts of the XML comments in a `<style>` count too: the colors are looked for in them
/// ([`colors`](super::colors)).
fn style_parts(xml: &roxmltree::Document, few: usize, most: usize) -> (usize, usize) {
    let (mut parts, mut copies, mut attribute) = (0usize, 0usize, 0usize);
    for n in xml.descendants().filter(XNode::is_element) {
        if n.tag_name().name() == "style" {
            parts = n.children().filter_map(|c| c.text()).map(sheet_parts).fold(parts, usize::saturating_add);
            // usvg reads the first text alone, and the import's edits all of them as one
            // ([`prepass`](super::prepass)).
            let mut texts = n.children().filter(XNode::is_text).filter_map(|c| c.text());
            let (first, second) = (texts.next().unwrap_or(""), texts.next());
            let of_all = second.map_or(0, |second| sheet_copies(&[first, second].into_iter().chain(texts).collect::<String>()));
            copies = copies.saturating_add(sheet_copies(first).max(of_all));
        }
        let long = n.attributes().filter(|a| a.name() == "style" && a.value().len() > few);
        attribute = long.map(|a| attribute_parts(a.value())).fold(attribute, usize::max);
        if parts.max(copies).max(attribute) > most {
            break;
        }
    }
    // Each rule has a part of its own.
    (parts.max(copies).max(attribute), parts.saturating_add(copies).max(attribute))
}

/// Why the styles of `xml` can't be read: they have more parts than the drawing being imported may have, or
/// more than one chunk may have without the memory for them.
fn styles_past(xml: &roxmltree::Document) -> Option<Past> {
    let most = max_style_parts();
    let (parts, kept) = style_parts(xml, MAX_STYLE_PARTS, most);
    if parts > most {
        return Some(Past::Parts);
    }
    let bytes = (kept as u64).saturating_mul(STYLE_PART_BYTES);
    chunks::need(kept > MAX_STYLE_PARTS, bytes).is_err().then_some(Past::Memory)
}

/// What usvg makes of `xml` with what the import's own style cascade keeps of it and its tests,
/// up to `left`, its elements and the copies `<use>`s show nested up to `depth` deep. Without
/// recursion; each element is measured once.
#[cfg(test)]
fn measure(xml: &roxmltree::Document, left: Cost, depth: usize) -> Result<Cost, Past> {
    measure_spending(xml, left, depth).0
}

/// [`measure`], with the selector tests it made and those the rules put in order again count as, as
/// far as it got ([`check_spending`]).
fn measure_spending(xml: &roxmltree::Document, left: Cost, depth: usize) -> (Result<Cost, Past>, Cost) {
    // The styles are past the limit whether or not the SVG nests too deep, but then it is left out where it is
    // a nested SVG image, not refused. No style is read to find that.
    let unread = |past: Past| depth_or(past, &Measure::with_sheets(xml, std::iter::empty(), css::Styles::default()), xml, depth);
    if let Some(past) = styles_past(xml) {
        return (Err(unread(past)), Cost::default());
    }
    // Before the style sheets are read as one, here or anywhere else.
    let joined = joined_texts(xml);
    let most = left.rule_tests / MOVED_RULE_TESTS;
    let (moved, added) = moved_in(xml, joined.as_deref(), most);
    let moves = moves_cost(moved);
    let left = left.less(moves);
    if moved > most {
        // Refused without its style sheets, once the walk has found none of the other limits passed (a
        // nested SVG image too deep is left out, not refused).
        let mut m = Measure::with_sheets(xml, std::iter::empty(), css::Styles::new(xml));
        let past = walk(&mut m, xml, left, depth).err().unwrap_or_else(|| depth_or(Past::Tests, &m, xml, depth));
        // The style sheets of an SVG image that is left out are never read as one: no rule is moved, and
        // only the counting done here is spent.
        let counting = Cost { rule_tests: added, ..Cost::default() };
        let moves = if past == Past::Depth { counting } else { moves };
        return (Err(past), Cost { tests: m.cascade_tests.get(), ..moves });
    }
    if joined.is_some_and(|texts| is_cut_short(&texts)) {
        return (Err(unread(Past::Parts)), moves);
    }
    let mut m = Measure::new(xml);
    // Its rules count as well as its declarations, so a sheet within the limit above can be cut short.
    if m.sheet.truncated() {
        return (Err(depth_or(Past::Parts, &m, xml, depth)), moves);
    }
    let result = walk(&mut m, xml, left, depth).map(|cost| cost.add(moves));
    let tests = m.cascade_tests.get().saturating_add(m.tests.steps.get());
    (result, Cost { tests, rule_tests: m.tests.rules.get(), ..Cost::default() }.add(moves))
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

/// [`measure`] with `m`, made of `xml`. An SVG whose elements and copies also nest too deep is refused
/// as that, whichever limit it passes first: a nested SVG image too deep is left out, not refused.
fn walk<'a, 'i>(m: &mut Measure<'a, 'i>, xml: &'a roxmltree::Document<'i>, left: Cost, depth: usize) -> Result<Cost, Past> {
    walk_costs(m, xml, left, depth).map_err(|past| depth_or(past, m, xml, depth))
}

/// [`Past::Depth`] when the elements of `xml` and the copies `<use>`s show nest past `depth`, else `past`.
fn depth_or<'a, 'i>(past: Past, m: &Measure<'a, 'i>, xml: &'a roxmltree::Document<'i>, depth: usize) -> Past {
    if past == Past::Depth || nests_past(m, xml, depth) { Past::Depth } else { past }
}

/// Do the elements of `xml` and the copies `<use>`s show nest past `depth`, or without end? What a
/// `<text>` holds counts, where usvg reads no `<use>`, and so does the one element a `<use>` shows alone,
/// as [`nesting`](super::nesting) counts them. It enters each element once in texts and once outside
/// them, and matches no rule.
fn nests_past<'a, 'i>(m: &Measure<'a, 'i>, xml: &'a roxmltree::Document<'i>, depth: usize) -> bool {
    // How many elements deep each element left is, itself included. Each with whether it is in a text.
    let mut heights: HashMap<(roxmltree::NodeId, bool), usize> = HashMap::new();
    // The elements entered and not yet left, and how deep what each holds is, as far as it is known.
    let mut open: HashSet<(roxmltree::NodeId, bool)> = HashSet::new();
    let mut inside: Vec<usize> = vec![];
    // Each element with whether it is in a text, and whether it is left, else entered.
    let mut stack = vec![(xml.root_element(), false, false)];
    while let Some((n, in_text, leaves)) = stack.pop() {
        let place = (n.id(), in_text);
        let height = if leaves {
            open.remove(&place);
            let height = inside.pop().unwrap_or(0) + 1;
            heights.insert(place, height);
            height
        } else if let Some(height) = heights.get(&place) {
            // Shown again, in the elements open here.
            if open.len() + *height > depth {
                return true;
            }
            *height
        } else {
            let Some(name) = svg_name(n).filter(|name| *name != "style") else { continue };
            let holds_text = in_text || name == "text";
            let (parts, shown_alone) = match name {
                "use" if in_text => (vec![], None),
                _ if holds_text => (n.children().filter(is_part).collect(), None),
                _ => m.parts(n),
            };
            // One level more for the element shown alone, whose own `<use>` isn't followed.
            let alone = usize::from(shown_alone.is_some());
            if !open.insert(place) || open.len() + alone > depth {
                return true;
            }
            inside.push(alone);
            stack.push((n, in_text, true));
            stack.extend(parts.into_iter().map(|part| (part, holds_text, false)));
            continue;
        };
        if let Some(most) = inside.last_mut() {
            *most = height.max(*most);
        }
    }
    false
}

/// The part of a [`Cost`] that [`walk_costs`] keeps for each element: the rest of it is 0 there.
#[derive(Clone, Copy, Default)]
struct Made {
    elements: u64,
    bytes: u64,
    tests: u64,
    rule_tests: u64,
}

impl Made {
    fn of(Cost { elements, bytes, tests, rule_tests, .. }: Cost) -> Self {
        Made { elements, bytes, tests, rule_tests }
    }

    fn cost(self) -> Cost {
        let Made { elements, bytes, tests, rule_tests } = self;
        Cost { elements, bytes, tests, rule_tests, ..Cost::default() }
    }

    fn add(self, other: Made) -> Self {
        Made {
            elements: self.elements.saturating_add(other.elements),
            bytes: self.bytes.saturating_add(other.bytes),
            tests: self.tests.saturating_add(other.tests),
            rule_tests: self.rule_tests.saturating_add(other.rule_tests),
        }
    }
}

/// [`walk`], up to the first limit passed.
fn walk_costs<'a, 'i>(m: &mut Measure<'a, 'i>, xml: &'a roxmltree::Document<'i>, left: Cost, depth: usize) -> Result<Cost, Past> {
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
    // Without an id that a `<use>` could show, each element is entered once: nothing is kept for another time.
    let shows = !m.ids.is_empty();
    let mut costs: HashMap<roxmltree::NodeId, Made> = HashMap::new();
    // The elements entered and not yet left: one entered again is a loop.
    let mut open: HashSet<roxmltree::NodeId> = HashSet::new();
    // What the parts of each of them (its children, or what a `<use>` shows) left so far add up to.
    let mut inside: Vec<Made> = vec![];
    let mut whole = Made::default();
    enum Step<'a, 'i> {
        Enter(XNode<'a, 'i>),
        /// An element, and the one element a `<use>` shows alone.
        Leave(XNode<'a, 'i>, Option<XNode<'a, 'i>>),
    }
    let mut stack = vec![Step::Enter(xml.root_element())];
    while let Some(step) = stack.pop() {
        match step {
            Step::Enter(n) => {
                if let Some(cost) = costs.get(&n.id()) {
                    let around = inside.last_mut().unwrap_or(&mut whole);
                    *around = around.add(*cost);
                    continue;
                }
                if !(is_part(&n) || is_foreign(n)) {
                    continue;
                }
                if shows && !open.insert(n.id()) {
                    // usvg copies a loop until it nests past what it reads.
                    return Err(Past::Depth);
                }
                inside.push(Made::default());
                // The elements entered and not yet left are the ones it is nested in.
                if inside.len() > depth {
                    return Err(Past::Depth);
                }
                let (parts, bare) = m.parts(n);
                stack.push(Step::Leave(n, bare));
                stack.extend(parts.into_iter().map(Step::Enter));
            }
            Step::Leave(n, bare) => {
                let mut cost = Made::of(match svg_name(n) {
                    Some("text") => m.text(n),
                    None if is_foreign(n) => m.text(n),
                    _ => m.own(n),
                });
                if let Some(link) = bare {
                    cost = cost.add(Made::of(m.own(link)));
                }
                cost = cost.add(inside.pop().unwrap_or_default());
                if cost.elements > elements {
                    return Err(Past::Elements);
                }
                if cost.bytes > bytes {
                    return Err(Past::Bytes);
                }
                if m.tests.past() || cost.cost().tests_past(left) {
                    return Err(Past::Tests);
                }
                if shows {
                    open.remove(&n.id());
                    costs.insert(n.id(), cost);
                }
                let around = inside.last_mut().unwrap_or(&mut whole);
                *around = around.add(cost);
            }
        }
    }
    if past_rules {
        return Err(Past::Tests);
    }
    Ok(whole.cost().add(cascade))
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

    /// The parts of all style sheets count together, those in XML comments too, and the declarations of
    /// each `style` attribute alone, whether or not a `;` ends the last. A `;` in a value ends none.
    #[test]
    fn style_parts_count_up_to_the_limit() {
        assert_eq!(sheet_parts("a,b{fill:red;stroke:blue}"), 6);
        assert_eq!(sheet_parts("a b.c#d[e]  >\n f+g~h{}"), 11);
        let fits = |body: &str, most: usize| {
            let text = svg(body);
            style_parts(&roxmltree::Document::parse(&text).unwrap(), most, most).0 <= most
        };
        let sheets = "<style>a{b:c}</style><style>d{e:f}<!--g{h:i}--></style>";
        assert!(fits(sheets, 9) && !fits(sheets, 8));
        for (attributes, parts) in [
            ("<rect style='a:b;c:d; '/><rect style='e:f;g:h'/>", 2),
            ("<rect style='a:b;c:d;'/><rect style='e:f;g:h;i:j'/>", 3),
            ("<rect style='a:b;;;c:d;'/>", 4),
            (r#"<rect style='font-family:"a;b;c;d";fill:url(e;f;g)/*;;;*/'/>"#, 2),
        ] {
            assert!(fits(attributes, parts) && !fits(attributes, parts - 1), "{attributes}");
        }
        // Where one reader of a `style` finds an end and another doesn't, all count.
        for (style, parts) in [
            ("", 0),
            ("a:b{c:d}", 2),
            ("{{{{", 4),
            ("a:'b;c'/d;e:f", 2),
            ("a:url(\"b;c'd\");e:url( 'f;g' )", 2),
            ("a:'\n;;;;", 5),
            ("a:b(();c:d;e:f", 3),
            ("a:b(');c:d;e:f", 3),
            ("a:url('b;)c');d:e", 3),
            ("a:'b\\';c:d;'", 3),
            ("a:b\\';c:d;e:f", 3),
            ("a:b(/*);c:d;e:f", 3),
            ("a:/*;b", 2),
        ] {
            assert_eq!(attribute_parts(style), parts, "{style}");
            assert!(css::parse_decls(style).len().max(simplecss::DeclarationTokenizer::from(style).count()) <= parts, "{style}");
        }
        // 16 parts, and 1 + 4 × 4 copies in what the import's edits read as one sheet.
        let split = "<style>a{b:c}<!-- -->d,e,f,g{h:i;h:i;h:i;h:i}</style>";
        assert!(fits(split, 17) && !fits(split, 16));
    }

    /// Styles with too many parts are refused with an error that says so, in an SVG and in an SVG image
    /// it shows.
    #[test]
    fn styles_of_too_many_parts_are_refused() {
        let many = |part: &str| part.repeat(MAX_STYLE_PARTS + 1);
        let sheet = svg(&format!("<style>{}b{{fill:red}}</style><rect/>", many("a,")));
        let style = svg(&format!("<rect style='{}'/>", many(";")));
        let image = svg(&format!(r#"<image href="data:image/svg+xml;base64,{}" width="10" height="10"/>"#, crate::base64_encode(sheet.as_bytes())));
        for text in [sheet, style, image] {
            let err = super::super::import(&text, &crate::ImportOptions::default(), MAX_NODES).err();
            assert!(matches!(err, Some(SvgError::TooManyStyles(MAX_STYLE_PARTS))), "{err:?}");
        }
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn style_parts_past_one_chunk_need_memory() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        // The rules and declarations of the second are past one chunk's limit together only.
        let attribute = svg(&format!("<rect style='{}'/>", ";".repeat(MAX_STYLE_PARTS + 1)));
        let sheet = svg(&format!("<style>{}</style>", rule_cut_short()));
        let needed = SPARE_MEMORY + 2 * MAX_STYLE_PARTS as u64 * STYLE_PART_BYTES;
        for (text, in_one_chunk) in [(&sheet, None), (&attribute, Some(Past::Parts))] {
            let xml = roxmltree::Document::parse(text).unwrap();
            let past = |free: u64| chunks::with_at_least(2, || chunks::reading("<svg/>", || with_free(Some(free), None, || styles_past(&xml))));
            assert_eq!([past(0), past(SPARE_MEMORY), past(needed)], [Some(Past::Memory), Some(Past::Memory), None]);
            assert_eq!(styles_past(&xml), in_one_chunk);
        }
        let xml = roxmltree::Document::parse(&attribute).unwrap();
        let refused = chunks::with_at_least(2, || chunks::reading("<svg/>", || with_free(Some(0), None, || check(&xml, NO_LIMITS, usize::MAX))));
        assert!(matches!(refused, Err(SvgError::NoMemory)), "{refused:?}");
    }

    /// Styles within the limit on declarations but with more rules and declarations than usvg's style
    /// sheets keep are refused with the same error, in an SVG and in an SVG image it shows, whether usvg
    /// or the import's edits would read them cut short.
    #[test]
    fn styles_that_would_be_cut_short_are_refused() {
        let rule = rule_cut_short();
        let sheet = svg(&format!("<style>{rule}</style><rect width='1' height='1'/>"));
        assert_eq!(styles_past(&roxmltree::Document::parse(&sheet).unwrap()), None);
        let image = svg(&format!(r#"<image href="data:image/svg+xml;base64,{}" width="10" height="10"/>"#, crate::base64_encode(sheet.as_bytes())));
        // The edits read all the texts of the `<style>`, usvg one that comes first in it: for a group marked by
        // export, and for an attribute selector with a custom property.
        let mixes = crate::export::MIXES;
        let marked = svg(&format!("<style>a{{b:c!important}}<!-- -->{rule}</style><g {mixes}='true'><rect width='1' height='1'/></g>"));
        let selected = svg(&format!("<style>a[style]{{b:c}}<!-- -->{rule}</style><rect width='1' height='1' style='--c:red' fill='var(--c)'/>"));
        let after_a_comment = svg(&format!("<style><!-- -->{rule}</style><rect width='1' height='1'/>"));
        for text in [sheet, image, marked, selected, after_a_comment] {
            let err = super::super::import(&text, &crate::ImportOptions::default(), MAX_NODES).err();
            assert!(matches!(err, Some(SvgError::TooManyStyles(MAX_STYLE_PARTS))), "{err:?}");
        }
    }

    /// A rule counts as put in order again for each later style sheet with a rule of a lower
    /// specificity, and not for rules of its own sheet or of the same or a higher specificity.
    #[test]
    fn rules_of_earlier_sheets_put_in_order_again_are_counted() {
        for (texts, moved) in [
            (&["#a{b:c}#b{b:c}.c{b:c}", "a{b:c}", ".d{b:c}", "#e{b:c}"][..], 3 + 2),
            (&["#a{b:c}a{b:c}"], 0),
            (&["a{b:c}", ".a{b:c}", ".b{b:c}", "#a{b:c}"], 0),
            // The lowest rule counts, wherever it is in its sheet, and a list has a rule for each selector.
            (&["#a,#b{b:c}", "#c{b:c}a{b:c}"], 2),
            // A sheet that keeps no rule moves none.
            (&["#a{b:c}", "", "a{}", "@import url(a);"], 0),
            (&["", "#a{b:c}", "a{b:c}"], 1),
        ] {
            assert_eq!(rules_moved(texts.iter().copied(), u64::MAX).0, moved, "{texts:?}");
        }
        // Each later sheet goes before the same three rules, and the count stops once it is past the most.
        let texts = ["#a{b:c}#b{b:c}#c{b:c}", "a{b:c}", "a{b:c}", "a{b:c}"];
        // The three have one specificity, so each sheet adds one count.
        assert_eq!([2, 3, 6, 9].map(|most| rules_moved(texts.into_iter(), most)), [(3, 1), (6, 2), (9, 3), (9, 3)]);
    }

    /// The rules put in order again count toward the limit on rule tests, in what usvg reads and in
    /// what the import's edits read of the style sheets, and past what is left of it the style sheets
    /// aren't read as one.
    #[test]
    fn rules_put_in_order_again_count_toward_the_rule_limit() {
        for (apart, as_one, moved) in [
            ("<style>#a{b:c}.b{b:c}</style><style>a{b:c}</style><rect/>", "<style>#a{b:c}.b{b:c}a{b:c}</style><rect/>", 2),
            // usvg reads the first sheet's first text alone, the edits all the texts.
            ("<style>#a{b:c}<!-- -->#b{b:c}</style><style><!-- -->a{b:c}</style><rect/>", "<style>#a{b:c}</style><rect/>", 2),
        ] {
            let (apart, as_one) = (svg(apart), svg(as_one));
            let xml = roxmltree::Document::parse(&apart).unwrap();
            let in_order = measure(&roxmltree::Document::parse(&as_one).unwrap(), NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
            let c = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
            assert_eq!(c.rule_tests, in_order.rule_tests + moved * MOVED_RULE_TESTS, "{apart}");
            let within = |rule_tests: u64| measure_spending(&xml, Cost { rule_tests, ..NO_LIMITS }, usize::MAX);
            let (result, spent) = within(c.rule_tests);
            assert_eq!((result, spent.rule_tests), (Ok(c), c.rule_tests), "{apart}");
            assert_eq!(within(c.rule_tests - 1).0, Err(Past::Tests), "{apart}");
            // The rules counted before it is refused are spent all the same, and none is tested.
            let (result, spent) = within(moved * MOVED_RULE_TESTS - 1);
            assert_eq!((result, spent.rule_tests), (Err(Past::Tests), moved * MOVED_RULE_TESTS), "{apart}");
        }
    }

    /// An SVG whose many style sheets put rules in order again past the limit is refused, and so is
    /// one that shows it as an image.
    #[test]
    fn many_sheets_that_go_before_many_rules_are_refused() {
        let rules = 20_000;
        let sheets = usize::try_from(MAX_RULE_TESTS / MOVED_RULE_TESTS).unwrap() / rules + 1;
        let sheet = svg(&format!("<style>{}</style>{}<rect width='1' height='1'/>", "#a{b:c}".repeat(rules), "<style>a{b:c}</style>".repeat(sheets)));
        let image = svg(&format!(r#"<image href="data:image/svg+xml;base64,{}" width="10" height="10"/>"#, crate::base64_encode(sheet.as_bytes())));
        for text in [sheet, image] {
            let err = super::super::import(&text, &crate::ImportOptions::default(), MAX_NODES).err();
            assert!(matches!(err, Some(SvgError::StylesTooComplex)), "{err:?}");
        }
    }

    /// Declarations count for each selector of their rule, whether or not the import's own cascade reads
    /// them: a short list of selectors on a short block can come to more than usvg's style sheets may
    /// keep.
    #[test]
    fn declarations_count_for_each_selector_of_their_rule() {
        let text = |selectors: usize, declaration: &str| {
            let (list, block) = (vec!["a"; selectors].join(","), declaration.repeat(2000));
            svg(&format!("<style>{list}{{{block}}}</style><rect/>"))
        };
        for declaration in ["c:d;", "c:var(x);", "font:x;"] {
            assert_eq!(past(&text(3, declaration), u64::MAX, u64::MAX), None);
            assert_eq!(past(&text(MAX_STYLE_PARTS / 2000 + 1, declaration), u64::MAX, u64::MAX), Some(Past::Parts));
        }
    }

    /// The copies counted are those usvg's style sheets keep in an ordinary sheet, at-rules, comments,
    /// strings and nested blocks included.
    #[test]
    fn the_copies_of_an_ordinary_sheet_are_counted_one_by_one() {
        for (css, copies) in [
            ("a,b{c:d;e:f}g{h:i}", 5),
            ("/* a,b{c:d} it's */ a,b{c:d}", 2),
            ("@import url(x,y); @media print{a,b{c:d}} a,b{c:d}", 2),
            ("@-x-y z{a{b:c}}a,b{c:d}", 2),
            ("a[b='c,d']{e:'f;g'}", 2),
            ("a,b{c:url(x);d:'it\\'s'}e{f:g}", 5),
            ("a,b{c:d; e{f:g} h:i} j{k:l}", 3),
            ("a,b{/* c{d:e} */f:g}h{i:rgb(1,2,3)}", 3),
            ("a,b{c:'}' /*{*/ ! important ;/*}*/; d:e/*}*/}h,i{j:k}", 6),
            (r#"@import url("https://a.test/css2?family=B:wght@400;700&display=swap"); a,b{c:d} e,f{g:h}"#, 2),
            (r#"@import url("https://a.test/css2?a;family=B:c"); a,b{c:d} e,f{g:h}"#, 2),
            ("a,b{c:d", 2),
            ("a,b", 0),
            ("", 0),
        ] {
            assert_eq!(sheet_copies(css), copies, "{css}");
        }
    }

    /// A sheet that reads otherwise than it looks counts no fewer copies than usvg's style sheets keep.
    #[test]
    fn the_copies_of_an_odd_sheet_are_not_undercounted() {
        for css in [
            "@,a,a,a{b:c;d:e}",
            "a,a,a[b='}'],a{c:d;e:f}",
            "a{!'}a,a,a,a[b='}']{c:d;e:f}",
            "a{!/*}a,a,a,a[b='*/}']{c:d;e:f}",
            "a{! {} @x '}a,a,a;{c:d;e:f}",
            "a,a,a}{b:c;d:e}",
            "a,a,a/*{*/,a{b:c;d:e}",
            "a,a,a{b:'}';c:url(});d:e}",
            "a,a,a{b:c!d:e!f:g}",
            "a,a,a{*b:c*d:e}",
            "a,a,a{b:c/**/;;d:e",
            "a{b:'}';!'}a,a,a,a[b='}']{c:d;e:f}",
            "a{b:'}';c /*}*/ x}a,a,a{c:d;e:f}",
        ] {
            let kept: usize = simplecss::StyleSheet::parse(css).rules.iter().map(|rule| rule.declarations.len()).sum();
            assert!(kept > 0 && sheet_copies(css) >= kept, "{css}: {} of {kept}", sheet_copies(css));
        }
    }

    /// The declarations of a rule that only usvg's style sheets match are read as often for twice the
    /// elements, and what each element copies of them still counts.
    #[test]
    fn a_rule_is_read_once_for_all_the_elements_it_matches() {
        let measured = |elements: usize| {
            let text = svg(&format!("<style>rect + rect{{{}}}</style>{}", "fill:red;".repeat(100), "<rect/>".repeat(elements)));
            let xml = roxmltree::Document::parse(&text).unwrap();
            let before = css::declarations_read();
            let bytes = measure(&xml, NO_LIMITS, usize::MAX).unwrap_or_else(|p| panic!("{p:?}")).bytes;
            (bytes, css::declarations_read() - before)
        };
        let ((once, read), (twice, read_twice)) = (measured(50), measured(100));
        // Every rectangle but the first copies `red` 100 times.
        assert_eq!((once, twice), (49 * 100 * (COPY + 3), 99 * 100 * (COPY + 3)));
        assert_eq!(read, read_twice);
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
    fn html_label_copies_include_generated_breaks() {
        let repeated = |body: &str| {
            svg(&format!(
                "<foreignObject id='a'><div xmlns='http://www.w3.org/1999/xhtml'>{body}</div></foreignObject>{}",
                "<use href='#a'/>".repeat(10)
            ))
        };
        let (_, base) = cost(&repeated("A<!---->B"));
        for (split, breaks) in [("A<br/><br/>B", 2), ("<div>A</div><div>B</div>", 1)] {
            assert!(cost(&repeated(split)).1 >= base + 11 * breaks, "{split}");
        }
    }

    #[test]
    fn html_label_copies_count_toward_the_import_byte_limit() {
        let label = format!(
            r#"<foreignObject id="label" width="100" height="40"><div xmlns="http://www.w3.org/1999/xhtml">{}</div></foreignObject>"#,
            "a".repeat(32768)
        );
        for id in ["group", "label"] {
            let uses = format!("<use href='#{id}'/>").repeat(2048);
            let input = svg(&format!("<defs><g id='group'>{label}</g></defs>{uses}"));
            let xml = roxmltree::Document::parse(&input).unwrap();
            let result = check(&xml, Cost { bytes: MAX_COPIED_STYLES, ..NO_LIMITS }, MAX_ELEMENT_DEPTH);
            assert!(matches!(result, Err(SvgError::StylesTooLarge(_))), "{id}");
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
        let opts = crate::ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
        let before = super::super::css::selector_tests();
        let err = super::super::import(&svg("<image href='a.svg' width='10' height='10'/>"), &opts, MAX_NODES).err();
        assert!(matches!(err, Some(SvgError::StylesTooLarge(64))), "{err:?}");
        assert_eq!(super::super::css::selector_tests(), before);
    }

    /// `depth` groups in one another, each of class `a`, around a rectangle, with `sheet`.
    fn nested(depth: usize, sheet: &str) -> String {
        svg(&format!("<style>{sheet}</style>{}<rect width='1' height='1'/>{}", "<g class='a'>".repeat(depth), "</g>".repeat(depth)))
    }

    /// A selector of many parts whose leftmost matches nothing goes up the ancestors of each element
    /// once, not once for every set of them its other parts match.
    #[test]
    fn a_selector_that_never_matches_goes_up_the_ancestors_once() {
        let never = nested(60, &format!(".missing{} {{fill:red}}", " g".repeat(20)));
        let xml = roxmltree::Document::parse(&never).unwrap();
        measure(&xml, Cost::limits(), usize::MAX).unwrap_or_else(|p| panic!("{p:?}"));
        // Three steps at most for each of the up to 60 ancestors of 60 groups.
        let (_, steps) = USVG_TESTS.get();
        assert!(steps <= 3 * 60 * 60, "{steps}");
        assert!(super::super::import(&never, &crate::ImportOptions::default(), MAX_NODES).is_ok());
    }

    /// Many rules that each go up all the ancestors of deep elements pass the limit on steps: the
    /// tests stop there and the SVG is refused, before usvg or the cascade runs.
    #[test]
    fn many_rules_on_deep_elements_stop_at_the_test_limit() {
        // About 5,500 steps a rule.
        let never = nested(60, &".missing g{fill:red}".repeat(12_000));
        let xml = roxmltree::Document::parse(&never).unwrap();
        assert_eq!(measure(&xml, Cost::limits(), usize::MAX).err(), Some(Past::Tests));
        let before = super::super::css::selector_tests();
        let err = super::super::import(&never, &crate::ImportOptions::default(), MAX_NODES).err();
        assert!(matches!(err, Some(SvgError::StylesTooComplex)), "{err:?}");
        assert_eq!(super::super::css::selector_tests(), before);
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
        // The second style sheet puts the first one's ten rules in order again, past the limit by itself.
        for sheet in ["", "<style>a{b:c}</style>"] {
            let text =
                class_rules(10, 100).replace("</svg>", &format!("{sheet}<use id='u' href='#p'/><use href='#u'/><path id='p' d='M0 0h1'/></svg>"));
            let xml = roxmltree::Document::parse(&text).unwrap();
            let few = Cost { rule_tests: 50, ..NO_LIMITS };
            assert_eq!(measure(&xml, few, 2).err(), Some(Past::Depth), "{sheet}");
            assert_eq!(measure(&xml, few, usize::MAX).err(), Some(Past::Tests), "{sheet}");
            assert_eq!(measure(&xml, NO_LIMITS, 2).err(), Some(Past::Depth), "{sheet}");
        }
    }

    /// An SVG nested too deep is too deep whichever other limit it passes first, in the import's own
    /// cascade or in the walk.
    #[test]
    fn copies_too_deep_are_found_before_any_limit_refuses() {
        // The walk enters the last element first: the paths come before the `<use>`s nested too deep.
        let deep = "<use id='u' href='#p'/><use href='#u'/><path id='p' d='M0 0h1'/>";
        let paths = "<path class='a' d='M0 0h1'/>".repeat(100);
        let text = svg(&format!("<style>.a{{fill:red}}</style>{deep}{paths}"));
        let xml = roxmltree::Document::parse(&text).unwrap();
        let cascade = Measure::new(&xml).cascade(&xml, NO_LIMITS).unwrap_or_else(|p| panic!("{p:?}"));
        assert!(cascade.tests > 0 && cascade.bytes > 0, "{cascade:?}");
        for (left, past) in [
            (Cost { tests: cascade.tests - 1, ..NO_LIMITS }, Past::Tests),
            (Cost { bytes: cascade.bytes - 1, ..NO_LIMITS }, Past::Bytes),
            (Cost { bytes: cascade.bytes, ..NO_LIMITS }, Past::Bytes),
            (Cost { elements: 0, ..NO_LIMITS }, Past::Elements),
            (Cost { rule_tests: 0, ..NO_LIMITS }, Past::Tests),
        ] {
            assert_eq!(measure(&xml, left, 2).err(), Some(Past::Depth), "{left:?}");
            assert_eq!(measure(&xml, left, usize::MAX).err(), Some(past), "{left:?}");
        }
    }

    /// An element is as deep where a `<use>` shows it again as where it stands, whichever comes first.
    #[test]
    fn a_deep_element_shown_again_deeper_nests_past_the_depth() {
        let open_at = |levels: usize| "<g>".repeat(levels);
        let close = |levels: usize| "</g>".repeat(levels);
        let deep = format!("<g id='deep'>{}{}</g>", open_at(3), close(3));
        let shown = format!("{}<use href='#deep'/>{}", open_at(4), close(4));
        for body in [format!("{deep}{shown}"), format!("{shown}{deep}")] {
            let text = svg(&body);
            let xml = roxmltree::Document::parse(&text).unwrap();
            // The svg, four groups, the `<use>` and the four groups it shows.
            let nests = |depth: usize| nests_past(&Measure::new(&xml), &xml, depth);
            assert!(nests(9) && !nests(10), "{body}");
            let few = Cost { elements: 0, ..NO_LIMITS };
            assert_eq!([9, 10].map(|depth| measure(&xml, few, depth).err()), [Some(Past::Depth), Some(Past::Elements)], "{body}");
        }
    }

    /// What a text holds and the one element a `<use>` shows alone nest too, and an SVG past the rule
    /// limit through its moves alone is found as deep as `depth::height` finds it. A `<use>` in a text
    /// shows nothing.
    #[test]
    fn texts_and_elements_shown_alone_nest_as_deep_as_the_height_counts() {
        let sheets = format!("<style>{}</style><style>a{{b:c}}</style>", ".a{b:c}".repeat(10));
        for (body, height) in [
            ("<use href='#t'/><text id='t'><tspan><tspan>x</tspan></tspan></text>", 5),
            ("<use id='a' href='#b'/><use id='b' href='#a'/>", 3),
            ("<text><use href='#g'/></text><g id='g'><g/></g>", 3),
        ] {
            let text = svg(&format!("{sheets}{body}"));
            let xml = roxmltree::Document::parse(&text).unwrap();
            assert_eq!([height - 1, height].map(|most| super::super::depth::height(&xml, most)), [None, Some(height)], "{body}");
            let few = Cost { rule_tests: 50, ..NO_LIMITS };
            let found = [height - 1, height].map(|depth| measure(&xml, few, depth).err());
            assert_eq!(found, [Some(Past::Depth), Some(Past::Tests)], "{body}");
        }
    }

    /// An SVG nested too deep is too deep also when its styles have too many parts, or more than a style
    /// sheet keeps, in what usvg reads or in what the import's edits read.
    #[test]
    fn copies_too_deep_are_found_before_too_many_style_parts_refuse() {
        let deep = "<use id='u' href='#p'/><use href='#u'/><path id='p' d='M0 0h1'/>";
        let many = format!("{}{{{}}}", vec!["a"; 2001].join(","), "b:c;".repeat(2000));
        for (sheet, cut_short) in [(many, false), (rule_cut_short(), true), (format!("<!-- -->{}", rule_cut_short()), true)] {
            let text = svg(&format!("<style>{sheet}</style>{deep}"));
            let xml = roxmltree::Document::parse(&text).unwrap();
            assert_eq!(styles_past(&xml).is_some(), !cut_short);
            assert_eq!(measure(&xml, NO_LIMITS, 2).err(), Some(Past::Depth));
            assert_eq!(measure(&xml, NO_LIMITS, usize::MAX).err(), Some(Past::Parts));
        }
    }

    /// The moves of an SVG as it was written that its text after the edits does not count are left over:
    /// all of them without its style sheets, and none with them.
    #[test]
    fn moves_of_emptied_style_sheets_are_left_over() {
        let written = svg("<style>#a{b:c}#b{b:c}</style><style>a{b:c}</style><rect/>");
        let left_over = |read: &str| {
            let (written, read) = (roxmltree::Document::parse(&written).unwrap(), roxmltree::Document::parse(read).unwrap());
            moves_left_out(moves(&written), &read)
        };
        assert_eq!(left_over(&svg("<style/><style/><rect/>")), Cost { rule_tests: 2 * MOVED_RULE_TESTS, ..Cost::default() });
        assert_eq!(left_over(&written), Cost::default());
    }

    /// An SVG image nested too deep is left out without its style sheets read as one, so the rules they
    /// would put in order again leave the next image its rule tests. Counting them is still spent.
    #[test]
    fn rules_of_an_image_left_out_as_too_deep_are_not_counted_as_moved() {
        let deep = "<use id='u' href='#p'/><use href='#u'/><path id='p' d='M0 0h1'/>";
        let text = svg(&format!("<style>{}</style><style>a{{b:c}}</style>{deep}", ".a{b:c}".repeat(10)));
        let xml = roxmltree::Document::parse(&text).unwrap();
        let few = Cost { rule_tests: 50, ..NO_LIMITS };
        let (result, spent) = measure_spending(&xml, few, 2);
        // The ten rules have one specificity: one count is added up.
        assert_eq!((result, spent.rule_tests), (Err(Past::Depth), 1));
        // One that refuses the SVG keeps them, and so does one within the limit, whose rules are moved.
        let (result, spent) = measure_spending(&xml, few, usize::MAX);
        assert_eq!((result, spent.rule_tests), (Err(Past::Tests), 10 * MOVED_RULE_TESTS));
        let (result, spent) = measure_spending(&xml, NO_LIMITS, 2);
        assert_eq!(result, Err(Past::Depth));
        assert!(spent.rule_tests >= 10 * MOVED_RULE_TESTS, "{spent:?}");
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
