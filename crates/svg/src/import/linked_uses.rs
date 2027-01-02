//! The art `<use>` elements link to in other SVG files (`<use href="icons.svg#leaf"/>`, or without a fragment
//! the whole file, <https://www.w3.org/TR/SVG2/struct.html#UseElement>). usvg shows nothing for them, so the art is
//! copied into the text of the imported SVG before anything else reads it, and the `<use>` then links
//! to the copy. The limits on what an SVG may expand to count each copy a `<use>` shows.
//!
//! A file is read once per folder containing a path to it, by the rules for files `<image>` elements link
//! to ([`files::target`]) and within the same limits. The elements shown are copied, with the paint servers,
//! clip paths, masks, markers, filters and other elements they link to. They go in a `<defs>`, under new ids.
//! The elements copied only for inheritance become `<defs>`s with what they pass on, as a clip
//! path or a pattern inherits from where it stands
//! (<https://www.w3.org/TR/css-masking-1/#ClipPathElement>).
//!
//! What a style sheet sets goes in the `style` attributes of its own file's elements first
//! ([`without_sheets`]), so no style sheet reaches the elements of another file.
//!
//! The copied art's own links to other files are followed until [`MAX_FILE_DEPTH`] files lead to each
//! other. A link to the imported SVG's own file shows its element, not a copy. A `<use>` whose link leads
//! back to art around it isn't followed ([`loops`]). A `<use>` with a link that isn't followed keeps it, and
//! [`circles::outside`](super::circles::outside) counts it as left out.
//! When the SVG with the copies can't be imported, only the elements linked to that fit within the import limits
//! are copied ([`imported`]).

mod loops;

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use vectorcraft_doc::CharStyle;

use super::budget::{self, Cost, is_part, is_svg_name, link_of, svg_name};
use super::circles::is_span;
use super::circles::outside::{is_outside, switch_child};
use super::colors::Unread;
use super::css::{Styles, XNode, parse_decls};
use super::files::{self, MAX_NESTED_SVG_READS, MAX_NESTED_SVG_TEXT, identity, is_data, percent_decoded, target};
use super::layers::INKSCAPE;
use super::prepass::{styles_room_after, without_sheets};
use super::{DEFAULT_FONT_SIZE, Edits, MADE_UP_ID, MAX_ELEMENT_DEPTH, SVG_NS, Source, Texts, circles, depth, foreign_object, links, roxmltree};
use crate::chunks::{FileCredit, FileLength};
use crate::{ImportOptions, SvgError, chunks, fnv1a, xml_escape};
use loops::{Graph, MAX_STEPS, Way, most_links};

/// The most files on the shortest way of links from the imported SVG to an element, that element's own
/// included. Every `<use>` of an element shows the same copy, whichever way leads to it.
const MAX_FILE_DEPTH: usize = 4;

/// The files past the limits by themselves after which no other file is read, for each chunk of the imported SVG:
/// VectorCraft's own limit.
const MAX_TOO_LARGE: usize = 8;

/// The attributes whose value may link to a resource by `url(#id)`.
const PAINTED: [&str; 9] = ["style", "fill", "stroke", "clip-path", "mask", "filter", "marker-start", "marker-mid", "marker-end"];

/// The elements whose `href` links to an element that usvg reads.
const LINKING: [&str; 8] = ["use", "textPath", "tref", "linearGradient", "radialGradient", "pattern", "filter", "feImage"];

/// The elements that aren't copied: their style sheets, scripts and settings are those of the other file.
const NOT_COPIED: [&str; 3] = ["style", "script", "metadata"];

/// Is this child reached by containment?
fn reached_child(name: &str) -> bool {
    !matches!(name, "defs" | "symbol" | "pattern" | "clipPath" | "mask" | "marker" | "filter" | "linearGradient" | "radialGradient")
        && !NOT_COPIED.contains(&name)
}

/// The inherited properties and their defaults for copied resources.
const INHERITED: [(&str, &str); 38] = [
    ("clip-rule", "nonzero"),
    ("color", "black"),
    ("color-interpolation", "sRGB"),
    ("color-interpolation-filters", "linearRGB"),
    ("direction", "ltr"),
    ("dominant-baseline", "auto"),
    ("fill", "black"),
    ("fill-opacity", "1"),
    ("fill-rule", "nonzero"),
    ("font-kerning", "auto"),
    ("font-stretch", "normal"),
    ("font-style", "normal"),
    ("font-variant", "normal"),
    ("font-variation-settings", "normal"),
    ("font-weight", "normal"),
    ("image-rendering", "auto"),
    ("kerning", "auto"),
    ("letter-spacing", "normal"),
    ("marker-end", "none"),
    ("marker-mid", "none"),
    ("marker-start", "none"),
    ("paint-order", "normal"),
    ("shape-rendering", "auto"),
    ("stroke", "none"),
    ("stroke-dasharray", "none"),
    ("stroke-dashoffset", "0"),
    ("stroke-linecap", "butt"),
    ("stroke-linejoin", "miter"),
    ("stroke-miterlimit", "4"),
    ("stroke-opacity", "1"),
    ("stroke-width", "1"),
    ("text-anchor", "start"),
    // The import reads it as one that is inherited.
    ("text-decoration", "none"),
    ("text-rendering", "auto"),
    ("visibility", "visible"),
    ("white-space", "normal"),
    ("word-spacing", "normal"),
    ("writing-mode", "lr-tb"),
];

/// Do the elements in an element inherit the property or attribute `name` from it?
pub(super) fn is_inherited(name: &str) -> bool {
    matches!(name, "font-family" | "font-size" | "lang" | "xml:lang" | "xml:space") || INHERITED.iter().any(|(inherited, _)| *inherited == name)
}

/// What reading the SVG and the files its `<use>`s link to found, for the import of the text made of them.
#[derive(Clone, Default)]
pub(super) struct Before {
    pub(super) warnings: Vec<String>,
    pub(super) unread: Unread,
    /// The warning about the HTML content of the SVG as it was written.
    pub(super) foreign: Option<String>,
    /// What was read of the files.
    pub(super) read: files::Spent,
    /// How many elements of other files the `<use>`s of the SVG show.
    pub(super) shown: usize,
}

impl Before {
    /// What is known before anything is read for `svg`.
    pub(super) fn of(svg: &str, opts: &ImportOptions) -> Self {
        Self { read: files::Spent { own: files::OwnText::of(svg, opts), ..files::Spent::default() }, ..Self::default() }
    }
}

/// What `attempt`, which imports a text, makes of `svg` with the art its `<use>`s link to in other files copied into it. When it makes
/// nothing of all that art, it looks for a subset that imports ([`most_that_fit`]), trying small art first.
/// At the default object limit it first picks a subset by the safety limits alone, then checks candidates
/// by importing them if needed. `max_nodes` is the object limit of one chunk ([`chunks`]). Each subset is read in
/// the chunks of the SVG and of the files it shows something of.
/// `None` when there is no art to copy, none of it fits, or the SVG can't be read.
pub(super) fn imported<T>(svg: &str, opts: &ImportOptions, max_nodes: usize, attempt: impl Fn(Before, &str) -> Option<T>) -> Option<T> {
    if opts.read.is_none() || !may_link_out(svg) {
        return None;
    }
    let mut texts = Texts::default();
    let mut art = Art::new(svg, opts);
    let Source { svg, xml, warnings, unread, written, .. } = Source::read(svg, &mut texts).ok()?;
    let foreign = foreign_object::note(written.as_ref().unwrap_or(&xml));
    art.before = Before { warnings, unread, foreign, ..Before::of(art.text, opts) };
    let flat = art.without_rules(svg, &xml)?;
    let edited = match &flat {
        Cow::Borrowed(_) => None,
        Cow::Owned(text) => Some(super::parse(text).ok()?),
    };
    let xml = edited.as_ref().unwrap_or(&xml);
    let mut own = Own::of(xml);
    art.gather(&mut own);
    let mut seen = HashSet::new();
    let mut linked: Vec<Place> = own.links.iter().map(|link| link.to).filter(|to| seen.insert(*to)).collect();
    if linked.is_empty() {
        return None;
    }
    art.before.shown = linked.len();
    // An import that fails has counted the files of its images too.
    let files = chunks::counted();
    if let Some(imported) = art.joined(&flat, own).and_then(|joined| attempt(art.before.clone(), &joined)) {
        return Some(imported);
    }
    // No subset has more room than all of the art.
    let widest = chunks::counted();
    // With one element linked to, leaving that out leaves none.
    if linked.len() == 1 || !fits(&flat) {
        return None;
    }
    let sizes = art.sizes(&linked);
    linked.sort_by_key(|place| sizes.get(place).copied());
    let mut copied = |kept: &[Place]| {
        files.restore();
        art.keep_only(kept);
        let mut own = Own::of(xml);
        art.gather(&mut own);
        art.count_shown();
        art.joined(&flat, own).map(|joined| (art.before_shown(), joined))
    };
    let is_within = |(_, joined): &(Before, String)| fits(joined);
    let failed = if max_nodes >= super::MAX_NODES {
        let kept = most_that_fit(linked.clone(), chunks::count(MAX_FITTINGS), |kept| copied(kept).filter(is_within).is_some());
        if kept.is_empty() {
            return None;
        }
        if let Some(imported) = copied(&kept).filter(is_within).and_then(|(before, joined)| attempt(before, &joined)) {
            return Some(imported);
        }
        kept
    } else {
        vec![]
    };
    // An SVG that doesn't import without the art, in the room that all of it makes, doesn't import with some of it.
    let (before, bare) = copied(&[])?;
    widest.restore();
    attempt(before, &bare)?;
    let mut fitting = None;
    most_that_fit(linked, chunks::count(MAX_IMPORTS), |kept| {
        if kept != failed.as_slice()
            && let Some(imported) = copied(kept).filter(is_within).and_then(|(before, joined)| attempt(before, &joined))
        {
            fitting = Some((imported, chunks::counted()));
            return true;
        }
        false
    });
    let (imported, its_files) = fitting?;
    // The subsets that failed after it have counted other files.
    its_files.restore();
    Some(imported)
}

/// `svg` with the art its `<use>`s link to in other files copied into it.
#[cfg(test)]
fn joined(svg: &str, opts: &ImportOptions) -> Option<(String, Before)> {
    imported(svg, opts, super::MAX_NODES, |before, joined| Some((joined.to_string(), before)))
}

/// The most times art is measured to find what fits, for each chunk of the imported SVG: VectorCraft's own limit.
const MAX_FITTINGS: usize = 16;

/// The most candidates checked when the search uses full imports, after one of the SVG without the art, for each
/// chunk of the imported SVG. Each import reads the files that the art's images link to again.
const MAX_IMPORTS: usize = 8;

/// Those of `all`, which don't fit together, that pass the given check: halves are added to those kept while they fit,
/// and halved again when they don't. Past `limit` checks the rest is left out.
fn most_that_fit(all: Vec<Place>, limit: usize, mut fits: impl FnMut(&[Place]) -> bool) -> Vec<Place> {
    let mut kept: Vec<Place> = vec![];
    let mut measured = 0;
    // Each with how many are kept when it is known not to fit with them.
    let mut todo = vec![(all, Some(0))];
    while let Some((mut part, too_many_after)) = todo.pop() {
        if too_many_after != Some(kept.len()) {
            if measured == limit {
                break;
            }
            measured += 1;
            let with_part = [kept.as_slice(), part.as_slice()].concat();
            if fits(&with_part) {
                kept = with_part;
                continue;
            }
        }
        if part.len() > 1 {
            let rest = part.split_off(part.len() / 2);
            // When the first half fits, the second one doesn't fit with it.
            todo.push((rest, Some(kept.len() + part.len())));
            todo.push((part, None));
        }
    }
    kept
}

/// Is `svg` within the safety limits that an import checks before usvg reads it?
fn fits(svg: &str) -> bool {
    let mut texts = Texts::default();
    let Ok(Source { svg, xml, spent, .. }) = Source::read(svg, &mut texts) else { return false };
    if depth::height(&xml, MAX_ELEMENT_DEPTH).is_none() || super::convolve_matrices_ok(&xml).is_err() {
        return false;
    }
    // The import opens some circles of resources.
    let opened = |lost: Vec<roxmltree::NodeId>| {
        let mut edits = Edits::default();
        if !links::open_circles(svg, &xml, &lost, &mut edits) {
            return None;
        }
        circles::measure(&super::parse(&edits.apply(svg)).ok()?).ok()
    };
    let reuse = circles::measure(&xml).map_or_else(opened, Some);
    reuse.is_some_and(|reuse| {
        let all = spent.add(reuse.cost(spent.elements, circles::Usage::ONCE));
        all.conversions_within(vectorcraft_render::installed_memory()).is_ok()
    })
}

/// May a `<use>` in `svg` link to another file? A quick look at the text, which may say yes when none does.
fn may_link_out(svg: &str) -> bool {
    svg.split('<').any(|tag| {
        let name = tag.split(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).next().unwrap_or_default();
        (name == "use" || name.ends_with(":use"))
            && tag.match_indices("href").any(|(at, name)| {
                let rest = tag.get(at + name.len()..).unwrap_or_default().trim_start();
                let Some(value) = rest.strip_prefix('=').map(str::trim_start) else { return false };
                let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) else { return true };
                let value = value.get(1..).unwrap_or_default().trim_start();
                // A line break in this text is a space in the link, so other spellings may be a file's name.
                // test-lint: allow data-link a data URL written another way only takes the longer look
                !(value.starts_with(['#', quote]) || value.starts_with("data:"))
            })
    })
}

/// The elements of the imported SVG.
struct Own<'a, 'i> {
    xml: &'a roxmltree::Document<'i>,
    /// The first element with each id.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    /// The elements shown, and those they need.
    reached: HashSet<roxmltree::NodeId>,
    /// The links of its shown `<use>`s to art that is found.
    links: Vec<OwnLink<'a, 'i>>,
}

/// The link `link` of a `<use>` of the imported SVG, `from`, to the element at `to`.
struct OwnLink<'a, 'i> {
    from: XNode<'a, 'i>,
    link: roxmltree::Attribute<'a, 'i>,
    to: Place,
}

impl<'a, 'i: 'a> Own<'a, 'i> {
    fn of(xml: &'a roxmltree::Document<'i>) -> Self {
        let mut ids = HashMap::new();
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                ids.entry(id).or_insert(n);
            }
        }
        Own { xml, ids, reached: HashSet::new(), links: vec![] }
    }

    /// The external links newly reached from `start`.
    fn reach(&mut self, start: XNode<'a, 'i>) -> Vec<(XNode<'a, 'i>, roxmltree::Attribute<'a, 'i>)> {
        reach_links(start, &self.ids, &mut self.reached)
    }

    /// Add its elements to `graph`, with what they hold and link to by `#id`.
    fn add_to(&self, graph: &mut Graph) {
        for n in self.xml.descendants().filter(is_part) {
            let from = n.id().get_usize();
            graph.name(from, n.tag_name().name());
            for child in shown_children(n) {
                graph.lead(from, child.id().get_usize(), Way::Holds);
            }
            for to in local_links(n, &self.ids) {
                graph.lead(from, to.id().get_usize(), Way::to(to.tag_name().name()));
            }
            let mut shown = shown_children(n).peekable();
            for child in n.children().filter(is_part) {
                if shown.next_if_eq(&child).is_none() {
                    graph.lead(from, child.id().get_usize(), Way::Holds);
                }
            }
        }
    }
}

/// The children an element shows, in document order.
fn shown_children<'a, 'i: 'a>(n: XNode<'a, 'i>) -> impl DoubleEndedIterator<Item = XNode<'a, 'i>> {
    let name = n.tag_name().name();
    let selected = (svg_name(n) == Some("switch")).then(|| switch_child(n)).flatten();
    let container =
        matches!(name, "svg" | "g" | "a" | "symbol" | "pattern" | "clipPath" | "mask" | "marker" | "filter" | "text" | "tspan" | "textPath");
    n.children().filter(move |c| Some(*c) == selected || container && svg_name(*c).is_some_and(reached_child))
}

/// Does usvg leave out element `n`, with all it holds, because its conditions (`requiredExtensions`) don't
/// hold? A symbol, a resource and a span show whatever theirs are, and a `<tref>` may read a `<text>`.
pub(super) fn is_rejected(n: XNode) -> bool {
    let checked = matches!(
        svg_name(n),
        Some("a" | "circle" | "ellipse" | "g" | "image" | "line" | "path" | "polygon" | "polyline" | "rect" | "svg" | "switch" | "use")
    );
    checked && !foreign_object::usvg_reads(n) && !is_span(n)
}

/// Is `n` a `<text>` that usvg doesn't show because its conditions don't hold? A `<tref>` may still read its
/// characters, but nothing draws what it and its spans link to.
fn is_unshown_text(n: XNode) -> bool {
    svg_name(n) == Some("text") && !foreign_object::usvg_reads(n)
}

/// The elements that element `n` links to in its own SVG by `url(#id)`, each once, and the one it links to by
/// `href`.
fn local_links<'a, 'i: 'a>(n: XNode<'a, 'i>, ids: &HashMap<&str, XNode<'a, 'i>>) -> Vec<XNode<'a, 'i>> {
    let mut out = vec![];
    let mut taken = HashSet::new();
    if svg_name(n).is_some_and(|name| LINKING.contains(&name))
        && let Some(id) = link_of(n).and_then(|link| link.trim().strip_prefix('#'))
    {
        out.extend(ids.get(id).copied());
    }
    for a in n.attributes().filter(|a| PAINTED.contains(&a.name())) {
        let resources = url_ids(a.value()).filter_map(|id| ids.get(a.value().get(id)?).copied());
        out.extend(resources.filter(|resource| taken.insert(resource.id())));
    }
    out
}

/// The external links newly reached from `start` in drawing order. Each element comes before its shown
/// children, and those come before the elements it links to in its own file. A definition is walked where it
/// is first used.
fn reach_links<'a, 'i: 'a>(
    start: XNode<'a, 'i>,
    ids: &HashMap<&str, XNode<'a, 'i>>,
    reached: &mut HashSet<roxmltree::NodeId>,
) -> Vec<(XNode<'a, 'i>, roxmltree::Attribute<'a, 'i>)> {
    let mut links = vec![];
    let mut todo = vec![start];
    while let Some(n) = todo.pop() {
        let Some(name) = svg_name(n) else { continue };
        if !reached.insert(n.id()) || is_rejected(n) || is_unshown_text(n) {
            continue;
        }
        if name == "use"
            && let Some(link) = budget::link(n).filter(|a| is_outside(a.value()))
            && !n.ancestors().any(|a| a.tag_name().name() == "metadata")
        {
            links.push((n, link));
        }
        todo.extend(local_links(n, ids).into_iter().rev());
        todo.extend(shown_children(n).rev());
    }
    links
}

/// `svg` (its XML `xml`) with what its style sheets set in `style` attributes. `None` when that takes more
/// than `room`, or the style sheets are too large to match.
fn without_rules<'t>(svg: &'t str, xml: &roxmltree::Document, room: &mut usize) -> Option<Cow<'t, str>> {
    fn is_sheet(n: &XNode) -> bool {
        n.has_tag_name("style") && n.attribute("type").is_none_or(|t| t == "text/css")
    }
    fn has_rules(xml: &roxmltree::Document) -> bool {
        xml.descendants().filter(is_sheet).flat_map(|n| n.children()).any(|c| c.is_text() && c.text().is_some_and(|css| !css.trim().is_empty()))
    }
    if !has_rules(xml) {
        return Some(Cow::Borrowed(svg));
    }
    let (text, _) = without_sheets(svg, xml, &mut vec![], room)?;
    let kept = has_rules(&super::parse(&text).ok()?);
    (!kept).then_some(Cow::Owned(text))
}

/// Where the ids in the `url(#id)`s of `value` are, one after the other. One in quotes goes up to the closing
/// quote, a `)` in it included, as [`super::depth::urls`] reads it.
pub(super) fn url_ids(value: &str) -> impl Iterator<Item = Range<usize>> {
    let mut end = 0;
    value.match_indices('#').filter_map(move |(at, _)| {
        // A `#` in the id before it starts no other.
        if at < end {
            return None;
        }
        let before = value.get(..at)?.trim_end();
        let quote = before.chars().next_back().filter(|c| matches!(c, '"' | '\''));
        let before = before.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
        // A `filter` may have spaces before its `(`.
        let before = before.strip_suffix('(')?.trim_end();
        let word = before.len().checked_sub(3).and_then(|from| before.get(from..))?;
        if !word.eq_ignore_ascii_case("url") {
            return None;
        }
        let rest = value.get(at + 1..)?;
        let length = match quote {
            // With the other quote in it, it is text of a longer string.
            Some(quote) => rest.split_once(quote).filter(|(id, _)| !id.contains(['"', '\'']))?.0.trim_end().len(),
            None => rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')')).unwrap_or(rest.len()),
        };
        end = at + 1 + length;
        Some(at + 1..end)
    })
}

/// An element of a file: the file's number, and the element's in it.
type Place = (usize, usize);

/// Resolve `link` against the written file link, keeping its spelling and percent escapes.
fn resolve_link<'a>(file: &str, link: &'a str) -> Cow<'a, str> {
    let link = link.trim();
    let has_scheme = link.split_once(':').is_some_and(|(scheme, _)| {
        let mut bytes = scheme.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    if file.is_empty() || link.is_empty() || link.starts_with(['/', '\\']) || has_scheme {
        return link.into();
    }
    if link.starts_with(['#', '?']) {
        return format!("{file}{link}").into();
    }
    let folder = file.rfind(['/', '\\']).and_then(|end| file.get(..=end)).unwrap_or_default();
    if folder.is_empty() { link.into() } else { format!("{folder}{link}").into() }
}

/// What an element holds.
enum Part {
    Element(usize),
    Text(String),
}

/// An element of another file.
struct Element {
    name: String,
    /// Its namespace when it isn't SVG's.
    namespace: Option<String>,
    id: Option<String>,
    /// The name an application keeps for it, else its id.
    label: Option<String>,
    /// The other attributes, a link as `href`.
    attributes: Vec<(String, String)>,
    parts: Vec<Part>,
    parent: Option<usize>,
    /// Is this an unchosen branch of a `<switch>` with no `<foreignObject>` descendants?
    unshown_branch: bool,
    /// Does usvg leave it out ([`is_rejected`])? It is copied without what it holds and links to.
    rejected: bool,
    /// Is it a `<text>` usvg doesn't show ([`is_unshown_text`]), or a span of one? It is copied without what it links to.
    unshown_text: bool,
    /// Is it copied with what it holds, though usvg doesn't show it there, for the warning about HTML content? It
    /// is an unchosen branch of a `<switch>` with that content, or it has some and is `rejected`.
    for_html: bool,
    /// Does usvg draw nothing for it, as a child or shown by a `<use>`, because its own `display` is `none`?
    undisplayed: bool,
}

/// Is `n` an element that usvg leaves out because its own `display` is `none`? A symbol, a resource and a span
/// show whatever theirs are.
fn is_undisplayed(n: XNode) -> bool {
    let drawn = matches!(
        svg_name(n),
        Some("a" | "circle" | "ellipse" | "g" | "image" | "line" | "path" | "polygon" | "polyline" | "rect" | "svg" | "switch" | "text" | "use")
    );
    if !drawn || is_span(n) {
        return false;
    }
    // Read as in the walk of [`super::circles`], which reads the declarations as usvg does.
    let (mut hidden, mut fixed) = (n.attribute("display") == Some("none"), false);
    for d in simplecss::DeclarationTokenizer::from(n.attribute("style").unwrap_or_default()) {
        // usvg replaces an `!important` value by no later one.
        if d.name == "display" && !fixed {
            (hidden, fixed) = (d.value == "none", d.important);
        }
    }
    hidden
}

impl Element {
    /// Element `n` with its attributes, without what it holds. Event attributes and those of other
    /// applications are left out.
    fn of(n: XNode, parent: Option<usize>) -> Self {
        const SERIF: &str = "http://www.serif.com/";
        let id = n.attribute("id").filter(|id| !id.is_empty());
        let label = n.attribute("data-name").or_else(|| n.attribute((INKSCAPE, "label"))).or_else(|| n.attribute((SERIF, "id")));
        // The name of a filter's effect is its id, as for a filter of the imported SVG.
        let label = label.or_else(|| n.attribute("aria-label")).filter(|_| svg_name(n) != Some("filter")).or(id);
        let mut attributes: Vec<(String, String)> = n
            .attributes()
            .filter_map(|a| {
                let name = match a.namespace() {
                    None if a.name().starts_with("on") || ["id", "href", "data-name", crate::EXPLICIT_ID].contains(&a.name()) => return None,
                    None => a.name().to_string(),
                    Some(roxmltree::NS_XML_URI) if matches!(a.name(), "space" | "lang") => format!("xml:{}", a.name()),
                    Some(_) => return None,
                };
                Some((name, a.value().to_string()))
            })
            .collect();
        attributes.extend(budget::link(n).map(|a| ("href".to_string(), a.value().trim().to_string())));
        Element {
            name: n.tag_name().name().to_string(),
            namespace: n.tag_name().namespace().filter(|ns| *ns != SVG_NS).map(str::to_string),
            id: id.map(str::to_string),
            label: label.map(str::to_string),
            attributes,
            parts: vec![],
            parent,
            unshown_branch: false,
            rejected: false,
            unshown_text: false,
            for_html: false,
            undisplayed: is_undisplayed(n),
        }
    }

    /// Is it reached as a child of the element it is in?
    fn is_reached_child(&self) -> bool {
        self.namespace.is_some() || reached_child(&self.name)
    }

    /// Is `n`, a child of this element, copied with it? Of the elements that aren't SVG, only those in a
    /// `<foreignObject>` are, for the warning about them.
    fn keeps(&self, n: XNode) -> bool {
        let is_svg = matches!(n.tag_name().namespace(), None | Some(SVG_NS));
        !NOT_COPIED.contains(&n.tag_name().name()) && (is_svg || self.namespace.is_some() || self.name == "foreignObject")
    }

    /// About how many bytes it takes, without what it holds.
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.attributes.iter().map(|(name, value)| name.len() + value.len()).sum::<usize>()
    }

    fn link(&self) -> Option<&str> {
        let links = self.namespace.is_none() && LINKING.contains(&self.name.as_str());
        self.attributes.iter().find(|(name, _)| links && name == "href").map(|(_, value)| value.as_str())
    }

    /// The id its link has in its own file.
    fn local_link(&self) -> Option<&str> {
        self.link()?.strip_prefix('#')
    }

    fn is_use(&self) -> bool {
        self.namespace.is_none() && self.name == "use"
    }

    /// Does usvg support this element type as a `<use>` target, as in `circles::is_drawn` for `Place::Used`?
    fn can_be_used(&self) -> bool {
        self.namespace.is_none()
            && matches!(
                self.name.as_str(),
                "a" | "circle"
                    | "ellipse"
                    | "g"
                    | "image"
                    | "line"
                    | "path"
                    | "polygon"
                    | "polyline"
                    | "rect"
                    | "svg"
                    | "switch"
                    | "symbol"
                    | "text"
                    | "use"
            )
    }

    /// The attributes it passes on to what it holds.
    fn passed_on(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        for (name, value) in &self.attributes {
            if name == "style" {
                let declarations = parse_decls(value).into_iter().filter(|(name, ..)| is_inherited(name));
                let kept: Vec<String> =
                    declarations.map(|(name, value, important)| format!("{name}:{value}{}", if important { "!important" } else { "" })).collect();
                if !kept.is_empty() {
                    out.push((name.clone(), kept.join(";")));
                }
            } else if is_inherited(name) {
                out.push((name.clone(), value.clone()));
            }
        }
        out
    }
}

/// Another SVG file.
struct File {
    /// The folder its relative links are found in, and its own name.
    folder: Option<String>,
    name: String,
    /// The first link to this file, relative to the imported SVG if written as a relative path.
    link: String,
    /// Its elements, each after the one it is in: the root is the first.
    elements: Vec<Element>,
    /// The first element with each id.
    ids: HashMap<String, usize>,
    /// The elements copied.
    taken: HashSet<usize>,
    /// Those of them that nothing draws, copied for the warning about HTML content: a link to an image file is
    /// written as [`files::NO_IMAGE`], so that the file isn't read.
    without_image: HashSet<usize>,
    /// The elements around those, copied for what they pass on.
    around: HashSet<usize>,
    /// What the file adds to the limits when a `<use>` shows something of it, and whether one does. One that finds
    /// nothing in it before that takes the length back.
    length: Option<FileLength>,
    is_shown: bool,
    /// The bytes read of it and of what was made of it, and those it unpacked to, of [`files::Spent`].
    text: u64,
    unpacked: u64,
}

impl File {
    /// The file at `path` with XML `xml`, and about how many bytes this takes.
    fn of(path: &str, link: String, xml: &roxmltree::Document) -> (Self, usize) {
        let path = Path::new(path);
        let mut bytes = link.len();
        let mut file = File {
            folder: path.parent().map(|p| p.to_string_lossy().into_owned()),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            link,
            elements: vec![],
            ids: HashMap::new(),
            taken: HashSet::new(),
            without_image: HashSet::new(),
            around: HashSet::new(),
            length: None,
            is_shown: false,
            text: 0,
            unpacked: 0,
        };
        let mut places: HashMap<roxmltree::NodeId, usize> = HashMap::new();
        let mut switches = HashMap::new();
        let mut with_html = HashSet::new();
        // Not by `svg_name`, which gives only the elements usvg reads.
        for n in xml.descendants().filter(|n| foreign_object::is_foreign(*n)) {
            for ancestor in n.ancestors() {
                if !with_html.insert(ancestor.id()) {
                    break;
                }
            }
        }
        // Image paths write each `%` as `%25` before XML escaping.
        let folder_bytes = file.folder.as_deref().map_or(0, |folder| xml_escape(folder).len() + 2 * folder.matches('%').count());
        let prefix_bytes = xml_escape(&file.link).len().max(folder_bytes);
        let mut prefixed_elements = 0;
        for n in xml.descendants() {
            let parent_id = n.parent().map(|p| p.id());
            let at = parent_id.and_then(|id| places.get(&id)).copied();
            let parent = at.and_then(|at| file.elements.get_mut(at));
            if n.is_text() {
                if let (Some(parent), Some(text)) = (parent, n.text()) {
                    bytes += text.len();
                    parent.parts.push(Part::Text(text.to_string()));
                }
                continue;
            }
            let is_kept = parent.as_ref().map_or(n == xml.root_element(), |p| n.is_element() && p.keeps(n));
            if !is_kept {
                continue;
            }
            let next = file.elements.len();
            if let Some(parent) = file.elements.get_mut(at.unwrap_or(next)) {
                parent.parts.push(Part::Element(next));
            }
            places.insert(n.id(), next);
            let has_html = with_html.contains(&n.id());
            if svg_name(n) == Some("switch") {
                switches.insert(n.id(), (switch_child(n), has_html));
            }
            // Whether the `<switch>` that doesn't choose it has HTML content.
            let unchosen = parent_id.and_then(|id| switches.get(&id)).filter(|(selected, _)| *selected != Some(n)).map(|(_, html)| *html);
            let mut element = Element::of(n, at);
            element.unshown_branch = unchosen == Some(false);
            element.rejected = is_rejected(n);
            let in_unshown_text = at.and_then(|at| file.elements.get(at)).is_some_and(|parent| parent.unshown_text);
            element.unshown_text = is_unshown_text(n) || in_unshown_text && is_span(n);
            // The HTML content warning compares the browser and import choices using all branches.
            element.for_html = if element.rejected { has_html } else { unchosen == Some(true) };
            bytes += element.bytes();
            prefixed_elements += usize::from(matches!(element.name.as_str(), "a" | "image" | "feImage"));
            if let Some(id) = &element.id {
                file.ids.entry(id.clone()).or_insert(next);
            }
            file.elements.push(element);
        }
        // Each of these elements can write the file link or folder as part of its href.
        (file, bytes.saturating_add(prefix_bytes.saturating_mul(prefixed_elements)))
    }

    /// The absolute path of the file that image `element` of this file links to by `link`, written as a
    /// link.
    fn image(&self, element: &Element, link: &str) -> Option<String> {
        let is_image = element.namespace.is_none() && matches!(element.name.as_str(), "image" | "feImage");
        if !is_image || !is_outside(link) || is_data(link) {
            return None;
        }
        Some(target(link, self.folder.as_deref()).1?.replace('%', "%25"))
    }

    /// The elements the `url(#id)`s of `attributes` link to.
    fn resources(&self, attributes: &[(String, String)]) -> BTreeSet<usize> {
        let values = attributes.iter().filter(|(name, _)| PAINTED.contains(&name.as_str())).map(|(_, value)| value);
        values.flat_map(|value| url_ids(value).filter_map(move |id| self.ids.get(value.get(id)?).copied())).collect()
    }

    /// The element that a `<use>` shows by the fragment `id`: without one, the root element.
    fn usable(&self, id: Option<&str>) -> Option<usize> {
        let element = match id {
            Some(id) => *self.ids.get(id).or_else(|| self.ids.get(percent_decoded(id).as_str()))?,
            None => 0,
        };
        self.elements.get(element)?.can_be_used().then_some(element)
    }

    /// The elements `element` links to in this file, each with whether that is a `<use>` showing it.
    fn linked(&self, element: &Element) -> Vec<(usize, bool)> {
        let resources = self.resources(&element.attributes).into_iter().map(|n| (n, false));
        resources.chain(element.local_link().and_then(|id| self.ids.get(id)).map(|n| (*n, element.is_use()))).collect()
    }

    /// Is element `n` written with the art copied?
    fn is_written(&self, n: usize) -> bool {
        self.taken.contains(&n) || self.around.contains(&n)
    }
}

/// The [`identity`] of the file at `path`, made absolute against the working directory, and of the folder it is in.
fn own_path(path: &str) -> Option<(Arc<str>, Arc<str>)> {
    let path = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let folder = path.parent()?;
    Some((identity(&path.to_string_lossy()), identity(&folder.to_string_lossy())))
}

/// Do the paths `a` and `b`, each an [`identity`], name one file? On Unix two hard links to a file do.
fn is_one_file(a: &str, b: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    Path::new(a) == Path::new(b)
}

/// The art of other files that is copied.
struct Art<'o> {
    opts: &'o ImportOptions<'o>,
    /// The imported SVG, and the [`identity`] of its file and of the folder that is in, when the path is known.
    text: &'o str,
    own_path: Option<(Arc<str>, Arc<str>)>,
    /// The number of the imported SVG's own file, or without `own_path` that of the first file with its text
    /// in its folder: a link to that file is one to the imported SVG itself.
    own: Option<usize>,
    /// What each id written starts with.
    prefix: String,
    files: Vec<File>,
    /// The number of each file asked for, by path and by [`identity`], both scoped to its link folder.
    known: HashMap<(Arc<str>, Option<PathBuf>), Option<usize>>,
    /// The [`identity`] of each file that something is shown of, whatever the path to it.
    shown: HashSet<Arc<str>>,
    /// What each copied `<use>` that links to another file or the imported SVG shows.
    uses: HashMap<Place, Place>,
    /// The copied `<use>`s that link back to art around them.
    circular: HashSet<Place>,
    /// What the files make, each on its own, and the bytes written of what their style sheets set.
    spent: Cost,
    styles: usize,
    /// How many files were past the limits by themselves.
    too_large: usize,
    /// No other file is read.
    stopped: bool,
    /// The elements that the `<use>`s of the imported SVG may show, when not all.
    kept: Option<HashSet<Place>>,
    before: Before,
}

impl<'o> Art<'o> {
    /// None yet, for the SVG with text `text`.
    fn new(text: &'o str, opts: &'o ImportOptions<'o>) -> Self {
        Art {
            opts,
            text,
            own_path: opts.file.and_then(own_path),
            own: None,
            prefix: format!("{MADE_UP_ID}file-{:x}-", fnv1a(text.as_bytes())),
            files: vec![],
            known: HashMap::new(),
            shown: HashSet::new(),
            uses: HashMap::new(),
            circular: HashSet::new(),
            spent: Cost::default(),
            styles: 0,
            too_large: 0,
            stopped: false,
            kept: None,
            before: Before::default(),
        }
    }

    /// [`without_rules`], within the bytes left to write what the style sheets of the files set. Each file read
    /// can make more room ([`chunks`]).
    fn without_rules<'t>(&mut self, svg: &'t str, xml: &roxmltree::Document) -> Option<Cow<'t, str>> {
        let room = styles_room_after(self.styles);
        let mut left = room;
        let flat = without_rules(svg, xml, &mut left);
        self.styles = self.styles.saturating_add(room.saturating_sub(left));
        flat
    }

    /// About how many elements each of `places` and what it leads to show. What several `<use>`s show counts for
    /// each of them, and a link that leads back to art around it counts nothing more.
    fn sizes(&self, places: &[Place]) -> HashMap<Place, usize> {
        let shown = |place: Place| self.near(place).0.into_iter().chain(self.uses.get(&place).copied());
        let mut sizes: HashMap<Place, usize> = HashMap::new();
        // Each with whether what it shows is counted.
        let mut todo: Vec<(Place, bool)> = places.iter().map(|place| (*place, false)).collect();
        while let Some((place, counted)) = todo.pop() {
            if counted {
                let size = shown(place).filter_map(|to| sizes.get(&to)).fold(1_usize, |sum, size| sum.saturating_add(*size));
                sizes.insert(place, size);
            } else if let Entry::Vacant(size) = sizes.entry(place) {
                size.insert(0);
                todo.push((place, true));
                todo.extend(shown(place).filter(|to| !sizes.contains_key(to)).map(|to| (to, false)));
            }
        }
        sizes
    }

    /// Take none of the art yet, and then only what the elements `kept` need.
    fn keep_only(&mut self, kept: &[Place]) {
        for file in &mut self.files {
            file.taken.clear();
            file.around.clear();
        }
        self.uses.clear();
        self.circular.clear();
        self.before.shown = kept.len();
        self.kept = Some(kept.iter().copied().collect());
    }

    /// Count the files of which something is taken in the drawing's chunks, and take back the length of the others.
    fn count_shown(&self) {
        let lengths = |shown: bool| self.files.iter().filter(move |file| file.taken.is_empty() != shown).filter_map(|file| file.length.as_ref());
        // Two paths to one file share its length: the one that shows something of it has the last word.
        lengths(false).for_each(FileLength::take_back);
        lengths(true).for_each(FileLength::count);
    }

    /// What was read, without the files of which nothing is taken: those add no room to read more in.
    fn before_shown(&self) -> Before {
        let mut before = self.before.clone();
        let read = &mut before.read;
        for file in self.files.iter().filter(|file| file.length.is_some() && file.taken.is_empty()) {
            read.files = read.files.saturating_sub(1);
            read.text = read.text.saturating_sub(file.text);
            let unpacked = read.unpacked.get_mut();
            *unpacked = unpacked.saturating_sub(file.unpacked);
        }
        before
    }

    /// `flat`, the imported SVG whose elements are `own`, with the art taken copied into it. `None` when the
    /// search for the `<use>`s that lead back to art around them takes too long.
    fn joined(&mut self, flat: &str, own: Own) -> Option<String> {
        let (circular, copied) = self.circles(&own)?;
        self.circular = copied;
        // By place in the text, which the `<use>`s that an entity repeats share.
        let is_cut = |o: &&OwnLink| circular.contains(&o.from.id().get_usize());
        let cut: HashSet<usize> = own.links.iter().filter(is_cut).map(|o| o.link.range_value().start).collect();
        let mut edits = Edits::default();
        for OwnLink { link, to, .. } in own.links {
            if !cut.contains(&link.range_value().start) {
                edits.set_value(link, &xml_escape(&self.link_to(to)));
            }
        }
        let mut images = self.images();
        // One the SVG has too is read as its own.
        for link in own.xml.descendants().filter(|n| svg_name(*n) == Some("image")).filter_map(link_of) {
            images.remove(link);
        }
        self.before.read.images = images;

        let root = own.xml.root_element();
        let end = flat.get(..root.range().end)?.rfind("</")?;
        edits.insert(end, self.defs(root));
        Some(edits.apply(flat).into_owned())
    }

    /// Are the limits on the files reached?
    fn is_full(&self) -> bool {
        let left = Cost::limits().less(self.spent);
        let read = &self.before.read;
        self.stopped
            || read.files >= chunks::count(MAX_NESTED_SVG_READS)
            || read.text > chunks::most(MAX_NESTED_SVG_TEXT)
            || [left.elements, left.bytes, left.tests, left.rule_tests].contains(&0)
    }

    /// The element that `link`, in the imported SVG or the file at `from`, leads to in another file: a link
    /// without a fragment leads to the file's root element.
    fn find(&mut self, link: &str, from: Option<usize>) -> Option<Place> {
        let (path, id) = link.trim().split_once('#').map_or((link.trim(), None), |(path, id)| (path, Some(id)));
        if id == Some("") || is_data(link) {
            return None;
        }
        let (folder, base) = match from {
            Some(from) => {
                let file = self.files.get(from)?;
                (file.folder.as_deref(), file.link.as_str())
            }
            None => (self.opts.folder, ""),
        };
        let path_on_disk = target(path, folder).1?;
        let link = resolve_link(base, path);
        let at = self.file(&path_on_disk, link)?;
        let file = self.files.get_mut(at)?;
        let element = file.usable(id);
        if let Some(length) = file.length.as_ref().filter(|_| !file.is_shown) {
            // A file that nothing is shown of, by any path to it, adds nothing to the limits.
            if element.is_some() {
                self.shown.insert(length.id().clone());
                length.count();
            } else if !self.shown.contains(length.id()) {
                length.take_back();
            }
        }
        file.is_shown |= element.is_some();
        element.map(|element| (at, element))
    }

    /// Is the file at `path`, with [`identity`] `id`, the imported SVG's own? Another path to it in another
    /// folder, whose relative links lead elsewhere, is not.
    fn is_own(&self, path: &str, id: &str) -> bool {
        self.own_path.as_ref().is_some_and(|(own, folder)| {
            let is_in = |parent: &Path| Path::new(&*identity(&parent.to_string_lossy())) == Path::new(&**folder);
            is_one_file(own, id) && Path::new(path).parent().is_some_and(is_in)
        })
    }

    /// The number of the file at `path`, read the first time.
    fn file(&mut self, path: &str, link: Cow<'_, str>) -> Option<usize> {
        let folder = Path::new(path).parent().map(Path::to_path_buf);
        let key = (Arc::<str>::from(path), folder.clone());
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let id = (identity(path), folder);
        let known = self.known.get(&id).copied();
        let is_own = known.is_none() && self.is_own(path, &id.0);
        let at = match known {
            Some(known) => known,
            None if is_own && self.own.is_some() => self.own,
            None if self.is_full() => return None,
            None => self.read(path, link.into_owned(), is_own).map(|file| {
                self.files.push(file);
                self.files.len() - 1
            }),
        };
        self.known.insert(id, at);
        self.known.insert(key, at);
        at
    }

    /// Read the file at `path`. The text of the imported SVG's own file (`is_own`) is the one being imported.
    fn read(&mut self, path: &str, link: String, is_own: bool) -> Option<File> {
        let read = self.opts.read?;
        self.before.read.files += 1;
        let (bytes, _) = read(path)?;
        let size = if is_own { bytes.len().max(self.text.len()) } else { bytes.len() };
        let is_raster = !is_own && vectorcraft_doc::cmyk::image_format(&bytes).is_some();
        // The file adds its own chunks to the limits it is read within.
        let id = identity(path);
        let credit = (!is_own && !is_raster).then(|| chunks::add_file(id.clone(), &bytes)).flatten();
        let is_unpacked_first = credit.as_ref().is_some_and(|credit| credit.is_packed);
        self.before.read.text = self.before.read.text.saturating_add(size as u64);
        // The file is in memory, and its text and elements are kept beside it.
        let read_so_far = self.before.read.text;
        let fits = || chunks::fits(read_so_far, MAX_NESTED_SVG_TEXT, 2 * size as u64).is_ok();
        if is_raster || (!is_unpacked_first && !fits()) {
            return None;
        }
        let unpacked = self.before.read.unpacked.load(Ordering::Relaxed);
        let text = if is_own { Cow::Borrowed(self.text) } else { crate::text_within(&bytes, &self.before.read.unpacked).ok()? };
        let unpacked = self.before.read.unpacked.load(Ordering::Relaxed).saturating_sub(unpacked);
        if is_unpacked_first {
            chunks::add_unpacked(&text);
            if !fits() {
                return None;
            }
        }
        let mut texts = Texts::default();
        // A file that can't be read costs the selector tests made for it.
        let Source { svg, xml, spent, warnings, unread, .. } = match Source::read_spending(&text, &mut texts, &mut self.spent) {
            Ok(source) => source,
            Err(e) => {
                // One there isn't the memory for leaves the limits to the smaller ones after it.
                self.too_large += usize::from(!matches!(e, SvgError::Parse(_) | SvgError::TooDeep(_) | SvgError::NoMemory));
                // It adds no chunks.
                drop(credit);
                self.stopped |= self.too_large >= chunks::count(MAX_TOO_LARGE);
                return None;
            }
        };
        self.spent = self.spent.add(spent);
        if !files::is_svg(&xml) {
            return None;
        }
        let flat = self.without_rules(svg, &xml)?;
        let edited = match &flat {
            Cow::Borrowed(_) => None,
            Cow::Owned(text) => Some(super::parse(text).ok()?),
        };
        let (mut file, made) = File::of(path, link, edited.as_ref().unwrap_or(&xml));
        let more = made.saturating_sub(size) as u64;
        let growth = made.max(text.len()).max(svg.len()).max(flat.len()).saturating_sub(size) as u64;
        let peak = self.before.read.text.saturating_add(growth);
        self.before.read.text = self.before.read.text.saturating_add(more);
        let checked = self.before.read.text.max(peak.min(chunks::most(MAX_NESTED_SVG_TEXT)));
        chunks::fits(checked, MAX_NESTED_SVG_TEXT, growth).ok()?;
        let new: Vec<String> = warnings.into_iter().filter(|w| !self.before.warnings.contains(w)).collect();
        self.before.warnings.extend(new);
        self.before.unread.extend(&unread);
        // When the path of the imported SVG isn't known, only its folder and text are.
        let is_alike = || *text == *self.text && files::is_beside(path, self.opts.folder);
        if is_own || (self.own_path.is_none() && self.own.is_none() && is_alike()) {
            self.own = Some(self.files.len());
            // The links of images need not look for it.
            self.before.read.own = None;
            if let Some(credit) = credit {
                credit.mark_counted();
            }
        } else {
            // One that is counted already is shown: by another path to it, or in the first run of two.
            file.is_shown = credit.is_none();
            file.length = credit.map(FileCredit::keep_for_now).or_else(|| chunks::length_of(&id));
            file.text = (size as u64).saturating_add(more);
            file.unpacked = unpacked;
        }
        Some(file)
    }

    fn element(&self, (file, element): Place) -> Option<(&File, &Element)> {
        let file = self.files.get(file)?;
        Some((file, file.elements.get(element)?))
    }

    /// What the element at `place` shows of what it holds, and what it links to in its own file. Then those of
    /// them that aren't displayed there.
    fn near(&self, place: Place) -> (Vec<Place>, Vec<Place>) {
        let Some((file, element)) = self.element(place).filter(|(_, element)| !element.rejected) else { return (vec![], vec![]) };
        let held = element.parts.iter().filter_map(|part| {
            let Part::Element(n) = part else { return None };
            let child = file.elements.get(*n)?;
            (!child.unshown_branch && !child.for_html && child.is_reached_child()).then_some((*n, true))
        });
        let linked = if element.unshown_text { vec![] } else { file.linked(element) };
        // A resource, and what the image of a filter names, show whatever their `display` is.
        let (undisplayed, shown): (Vec<_>, Vec<_>) =
            held.chain(linked).partition(|(n, by_display)| *by_display && file.elements.get(*n).is_some_and(|e| e.undisplayed));
        let places = |of: Vec<(usize, bool)>| of.into_iter().map(|(n, _)| (place.0, n)).collect();
        (places(shown), places(undisplayed))
    }

    /// Take the elements of `linked`, which `<use>`s show, that aren't displayed and move them to `unfollowed`.
    /// Gives the others.
    fn without_undisplayed(&mut self, linked: Vec<Place>, unfollowed: &mut Vec<Place>) -> Vec<Place> {
        let (undisplayed, shown): (Vec<_>, Vec<_>) =
            linked.into_iter().partition(|place| self.own != Some(place.0) && self.element(*place).is_some_and(|(_, e)| e.undisplayed));
        for place in &undisplayed {
            if let Some(file) = self.files.get_mut(place.0) {
                file.taken.insert(place.1);
            }
        }
        unfollowed.extend(undisplayed);
        shown
    }

    /// The element at `place`, or what it holds, that is copied only for the warning about HTML content.
    fn for_html(&self, place: Place) -> Vec<Place> {
        let Some((file, element)) = self.element(place) else { return vec![] };
        if element.rejected {
            return if element.for_html { vec![place] } else { vec![] };
        }
        let held = element.parts.iter().filter_map(|part| {
            let Part::Element(n) = part else { return None };
            let child = file.elements.get(*n)?;
            (child.for_html && child.is_reached_child()).then_some((place.0, *n))
        });
        held.collect()
    }

    /// Take the elements `todo` with what they hold and link to in their own files. Their links to other files
    /// aren't followed, as nothing shows them. Those copied only `for_html` don't link to their images either.
    fn take_unfollowed(&mut self, mut todo: Vec<Place>, for_html: bool, around: &mut HashSet<Place>) {
        let mut seen = HashSet::new();
        while let Some(place) = todo.pop() {
            if !seen.insert(place) {
                continue;
            }
            let Some(file) = self.files.get_mut(place.0) else { continue };
            if file.taken.insert(place.1) && for_html {
                file.without_image.insert(place.1);
            }
            self.take_around(place, around, &mut todo);
            let Some((file, element)) = self.element(place).filter(|(_, element)| !element.rejected || element.for_html) else { continue };
            for part in &element.parts {
                if let Part::Element(n) = part
                    && file.elements.get(*n).is_some_and(Element::is_reached_child)
                {
                    todo.push((place.0, *n));
                }
            }
            todo.extend(file.linked(element).into_iter().map(|(n, _)| (place.0, n)));
        }
    }

    /// Write the image links of the elements `todo`, which `<use>`s show, and of what those show, also when
    /// they were copied for the warning about HTML content.
    fn keep_images(&mut self, mut todo: Vec<Place>) {
        let mut around = HashSet::new();
        while let Some(place) = todo.pop() {
            if !self.files.get_mut(place.0).is_some_and(|file| file.without_image.remove(&place.1)) {
                continue;
            }
            self.take_around(place, &mut around, &mut todo);
            let (shown, undisplayed) = self.near(place);
            todo.extend(shown);
            todo.extend(undisplayed);
        }
    }

    /// The name the element at `place` is written with.
    fn written_name(&self, place: Place) -> &str {
        match self.element(place) {
            Some((file, element)) if file.taken.contains(&place.1) => &element.name,
            _ => "defs",
        }
    }

    /// The edges from `place` in the written SVG: shown children, links, then other held children.
    fn leads_to(&self, place: Place) -> Vec<(Place, Way)> {
        let Some((file, element)) = self.element(place) else { return vec![] };
        let held = |shown| {
            element.parts.iter().filter_map(move |part| {
                let Part::Element(n) = part else { return None };
                let child = file.elements.get(*n)?;
                let taken = file.taken.contains(n);
                // A child that isn't taken is written as a `<defs>`.
                let is_held = !taken || child.namespace.is_none() && is_svg_name(&child.name);
                (is_held && shown == (taken && reached_child(&child.name))).then_some(((place.0, *n), Way::Holds))
            })
        };
        let linked: Vec<(usize, bool)> = if file.taken.contains(&place.1) {
            file.linked(element)
        } else {
            file.resources(&element.passed_on()).into_iter().map(|n| (n, false)).collect()
        };
        let linked = linked.into_iter().filter_map(|(n, shown)| {
            let way = if shown { Way::Shows } else { Way::to(&file.elements.get(n)?.name) };
            Some(((place.0, n), way))
        });
        let other = self.uses.get(&place).map(|to| (*to, Way::Shows));
        held(true).chain(linked).chain(other).chain(held(false)).collect()
    }

    /// Take the art that the shown `<use>`s of `own` link to and all it needs, reading the files that leads to.
    /// The files of one depth come before those of the next, so each element is reached by its shortest way.
    fn gather<'a, 'i: 'a>(&mut self, own: &mut Own<'a, 'i>) {
        let mut next = self.take_own(own.xml.root_element(), own);
        let mut seen = HashSet::new();
        let mut around = HashSet::new();
        // Copied without following their links to other files: art that isn't displayed, and art that is only
        // for the warning about HTML content.
        let mut unfollowed = vec![];
        let mut for_html = vec![];
        for depth in 1..=MAX_FILE_DEPTH {
            // The last depth reads no more files. Its links to elements taken anyway are followed.
            self.stopped |= depth == MAX_FILE_DEPTH;
            let mut todo = self.without_undisplayed(next, &mut unfollowed);
            next = vec![];
            while let Some(place) = todo.pop() {
                if !seen.insert(place) {
                    continue;
                }
                if self.own == Some(place.0) {
                    if let Some(start) = self.original(place, own) {
                        next.extend(self.take_own(start, own));
                    }
                    continue;
                }
                let Some(file) = self.files.get_mut(place.0) else { continue };
                file.taken.insert(place.1);
                let (shown, undisplayed) = self.near(place);
                todo.extend(shown.into_iter().filter(|to| !seen.contains(to)));
                unfollowed.extend(undisplayed);
                for_html.extend(self.for_html(place));
                self.take_around(place, &mut around, &mut todo);
                if let Some(to) = self.follow(place) {
                    self.uses.insert(place, to);
                    next.push(to);
                }
            }
        }
        // First, as a link at the last depth may lead to art copied here.
        self.take_unfollowed(unfollowed, false, &mut around);
        // Last, as the images of what is copied anyway are kept.
        self.take_unfollowed(for_html, true, &mut around);
        let mut uses = std::mem::take(&mut self.uses);
        uses.retain(|_, to| self.is_taken(*to, own));
        self.uses = uses;
        let mut links = std::mem::take(&mut own.links);
        links.retain(|link| self.is_taken(link.to, own));
        own.links = links;
        self.keep_images(self.uses.values().copied().chain(own.links.iter().map(|link| link.to)).collect());
    }

    /// Follow the external links shown by `start`, returning the elements to visit in other files.
    /// A link to the imported SVG's own art is followed at the place of the link.
    fn take_own<'a, 'i: 'a>(&mut self, start: XNode<'a, 'i>, own: &mut Own<'a, 'i>) -> Vec<Place> {
        let mut next = vec![];
        let mut linked: HashMap<&str, Place> = HashMap::new();
        let mut shown = VecDeque::from(own.reach(start));
        while let Some((from, link)) = shown.pop_front() {
            let known = linked.get(link.value()).copied();
            let Some(to) = known.or_else(|| self.find(link.value(), None)) else { continue };
            if self.kept.as_ref().is_some_and(|kept| !kept.contains(&to)) {
                continue;
            }
            own.links.push(OwnLink { from, link, to });
            if known.is_some() {
                continue;
            }
            linked.insert(link.value(), to);
            if self.own != Some(to.0) {
                next.push(to);
            } else if let Some(target) = self.original(to, own) {
                for link in own.reach(target).into_iter().rev() {
                    shown.push_front(link);
                }
            }
        }
        next
    }

    /// The element of the imported SVG that the one at `place`, in its own file, was read from.
    fn original<'a, 'i>(&self, place: Place, own: &Own<'a, 'i>) -> Option<XNode<'a, 'i>> {
        let (_, element) = self.element(place)?;
        own.ids.get(element.id.as_deref()?).copied()
    }

    /// The element in a file that the copied `<use>` at `place` links to by the file's name.
    fn follow(&mut self, place: Place) -> Option<Place> {
        let (_, element) = self.element(place)?;
        let link = element.link().filter(|link| element.is_use() && !element.rejected && is_outside(link))?.to_string();
        self.find(&link, Some(place.0))
    }

    /// Is the element at `place` copied, or one of the imported SVG that is shown?
    fn is_taken(&self, place: Place, own: &Own) -> bool {
        if self.own == Some(place.0) {
            return self.original(place, own).is_some_and(|n| own.reached.contains(&n.id()));
        }
        self.files.get(place.0).is_some_and(|file| file.taken.contains(&place.1))
    }

    /// Note the elements around `place` and the resources they pass on this round.
    fn take_around(&mut self, (at, start): Place, around: &mut HashSet<Place>, todo: &mut Vec<Place>) {
        let Some(file) = self.files.get_mut(at) else { return };
        let Some(element) = file.elements.get(start) else { return };
        let mut up = element.parent;
        if element.rejected || element.unshown_text {
            // Nothing draws with the paint this would take. The elements around it are only written, and
            // aren't noted in `around`, so that shown art in them still takes what they pass on.
            while let Some(n) = up.filter(|n| file.around.insert(*n)) {
                up = file.elements.get(n).and_then(|element| element.parent);
            }
            return;
        }
        while let Some(n) = up.filter(|n| around.insert((at, *n))) {
            let Some(element) = file.elements.get(n) else { break };
            file.around.insert(n);
            todo.extend(file.resources(&element.passed_on()).into_iter().map(|to| (at, to)));
            up = element.parent;
        }
    }

    /// The `<use>`s that lead back to art around them: the numbers of those of the imported SVG, and the copied
    /// ones. The graph includes the imported SVG only when a link leads to it. `None` when the search takes
    /// too long.
    fn circles(&self, own: &Own) -> Option<(HashSet<usize>, HashSet<Place>)> {
        let mut written: Vec<Place> = vec![];
        for (at, file) in self.files.iter().enumerate() {
            written.extend((0..file.elements.len()).filter(|n| file.is_written(*n)).map(|n| (at, n)));
        }
        let includes_own = own.links.iter().map(|link| &link.to).chain(self.uses.values()).any(|to| self.own == Some(to.0));
        let count = if includes_own { own.xml.descendants().count() } else { 0 };
        let numbers: HashMap<Place, usize> = written.iter().enumerate().map(|(n, place)| (*place, count + n)).collect();
        let number = |place: Place| match self.own {
            Some(file) if file == place.0 => self.original(place, own).map(|n| n.id().get_usize()),
            _ => numbers.get(&place).copied(),
        };
        let mut graph = Graph::new(count + written.len(), most_links());
        let starts: Vec<usize> = if includes_own {
            own.add_to(&mut graph);
            for OwnLink { from, to, .. } in &own.links {
                if let Some(to) = number(*to) {
                    graph.lead(from.id().get_usize(), to, Way::Shows);
                }
            }
            own.links.iter().map(|link| link.from.id().get_usize()).collect()
        } else {
            own.links.iter().filter_map(|link| number(link.to)).collect()
        };
        let root = includes_own.then(|| own.xml.root_element().id().get_usize());
        for (n, place) in written.iter().enumerate() {
            let from = count + n;
            graph.name(from, self.written_name(*place));
            // The copies are written in the root element.
            if place.1 == 0
                && let Some(root) = root
            {
                graph.lead(root, from, Way::Holds);
            }
            for (to, way) in self.leads_to(*place) {
                if let Some(to) = number(to) {
                    graph.lead(from, to, way);
                }
            }
        }
        let circular = graph.leading_back(&starts, chunks::count(MAX_STEPS))?;
        let (own_uses, copied): (HashSet<usize>, HashSet<usize>) = circular.into_iter().partition(|n| *n < count);
        Some((own_uses, copied.into_iter().filter_map(|n| written.get(n - count).copied()).collect()))
    }

    /// The id the element at `place` is copied under.
    fn id(&self, (file, element): Place) -> String {
        format!("{}{file}-{element}", self.prefix)
    }

    /// The link to the element at `to`, a copy or one of the imported SVG.
    fn link_to(&self, to: Place) -> String {
        let own = self.element(to).filter(|_| self.own == Some(to.0)).and_then(|(_, element)| element.id.as_deref());
        own.map_or_else(|| format!("#{}", self.id(to)), |id| format!("#{id}"))
    }

    /// The id for the element with `id` in file `file`. For a link to none, one that no element has.
    fn id_in(&self, file: usize, id: &str) -> String {
        match self.files.get(file).and_then(|f| f.ids.get(id)) {
            Some(element) => self.id((file, *element)),
            None => format!("{}{file}-none", self.prefix),
        }
    }

    /// The `<defs>` with the art, for an SVG with root element `root`. It takes back what the root would
    /// pass on to resources of the other files.
    fn defs(&self, root: XNode) -> String {
        let css = Styles::default();
        let mut resets: Vec<String> =
            INHERITED.into_iter().filter(|(name, _)| css.own(root, name).is_some()).map(|(name, value)| format!("{name}:{value}")).collect();
        if css.own(root, "font-family").is_some() {
            resets.push(format!("font-family:{}", CharStyle::default().font_family));
        }
        if css.own(root, "font-size").is_some() {
            // An absolute size ends the chain of relative sizes.
            resets.push(format!("font-size:{DEFAULT_FONT_SIZE}px"));
        }
        // A `style` around a filter keeps the filter from becoming an effect, so none is written without need
        // ([`vectorcraft_effects::svg_filter::depends_on_styles`]).
        let style = if resets.is_empty() { String::new() } else { format!(" style=\"{}\"", xml_escape(&resets.join(";"))) };
        let mut out = format!("<defs xmlns=\"{SVG_NS}\" xml:space=\"default\" xml:lang=\"\"{style}>");
        for file in 0..self.files.len() {
            self.write((file, 0), None, &mut out);
        }
        out.push_str("</defs>");
        out
    }

    /// Write the element at `place`, in one of namespace `around`, when it is copied.
    fn write(&self, place: Place, around: Option<&str>, out: &mut String) {
        let Some((file, element)) = self.element(place) else { return };
        let taken = file.taken.contains(&place.1);
        if !file.is_written(place.1) {
            return;
        }
        let passed_on;
        let (name, namespace, attributes) = if taken {
            (element.name.as_str(), element.namespace.as_deref(), &element.attributes)
        } else {
            passed_on = element.passed_on();
            ("defs", None, &passed_on)
        };
        let mut written: Vec<(&str, Cow<str>)> = vec![];
        if namespace != around {
            written.push(("xmlns", namespace.unwrap_or(SVG_NS).into()));
        }
        if !taken && element.unshown_branch {
            // The `<switch>` skips this `<defs>` when choosing a child to draw.
            written.push(("requiredExtensions", "none".into()));
        }
        // A link without a fragment leads to a root element, whether or not it has an id.
        if taken && (place.1 == 0 || element.id.as_ref().is_some_and(|id| file.ids.get(id) == Some(&place.1))) {
            written.push(("id", self.id(place).into()));
            written.extend(element.label.as_deref().map(|label| ("data-name", label.into())));
        }
        written.extend(attributes.iter().map(|(name, value)| (name.as_str(), self.value(place, element, name, value))));
        out.push('<');
        out.push_str(name);
        for (name, value) in written {
            for part in [" ", name, "=\"", &xml_escape(&value), "\""] {
                out.push_str(part);
            }
        }
        out.push('>');
        for part in &element.parts {
            match part {
                Part::Element(n) => self.write((place.0, *n), namespace, out),
                Part::Text(text) if taken => out.push_str(&xml_escape(text)),
                Part::Text(_) => {}
            }
        }
        out.push_str("</");
        out.push_str(name);
        out.push('>');
    }

    /// The value attribute `name` of `element`, at `place`, is written with: links to the copies, and
    /// absolute paths to images.
    fn value<'v>(&self, place: Place, element: &Element, name: &str, value: &'v str) -> Cow<'v, str> {
        if name == "href" {
            return self.href(place, element, value);
        }
        if !PAINTED.contains(&name) {
            return value.into();
        }
        let mut out = String::new();
        let mut from = 0;
        for id in url_ids(value) {
            out.push_str(value.get(from..id.start).unwrap_or_default());
            out.push_str(&self.id_in(place.0, value.get(id.clone()).unwrap_or_default()));
            from = id.end;
        }
        if from == 0 {
            return value.into();
        }
        out.push_str(value.get(from..).unwrap_or_default());
        out.into()
    }

    fn href<'v>(&self, place: Place, element: &Element, link: &'v str) -> Cow<'v, str> {
        let file = self.files.get(place.0);
        if element.name == "a" {
            return resolve_link(file.map_or("", |f| f.link.as_str()), link);
        }
        if element.is_use() && self.circular.contains(&place) {
            // As a link to another file, which `circles::outside` counts.
            let file = file.filter(|_| !is_outside(link)).map_or("", |f| f.name.as_str());
            return format!("{file}{link}").into();
        }
        if let Some(to) = self.uses.get(&place) {
            return self.link_to(*to).into();
        }
        if let Some(id) = link.strip_prefix('#') {
            return format!("#{}", self.id_in(place.0, id)).into();
        }
        match file.and_then(|file| Some((file, file.image(element, link)?))) {
            Some((file, _)) if file.without_image.contains(&place.1) => files::NO_IMAGE.into(),
            Some((_, image)) => image.into(),
            None => link.into(),
        }
    }

    /// The links the images copied are written with.
    fn images(&self) -> HashSet<String> {
        let image = |file: &File, n: &usize| {
            let element = file.elements.get(*n)?;
            let (_, link) = element.attributes.iter().find(|(name, _)| name == "href")?;
            file.image(element, link)
        };
        self.files.iter().flat_map(|file| file.taken.difference(&file.without_image).filter_map(move |n| image(file, n))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::LinkInfo;

    /// All but the elements that don't fit are kept, in their order, and the search for them ends when too many
    /// don't.
    #[test]
    fn the_elements_that_fit_are_found_in_few_steps() {
        let all: Vec<Place> = (0..64).map(|file| (file, 0)).collect();
        let kept_without = |too_large: &[usize], limit| {
            let mut measured = 0;
            let kept = most_that_fit(all.clone(), limit, |kept| {
                measured += 1;
                !kept.iter().any(|(file, _)| too_large.contains(file))
            });
            (kept.into_iter().map(|(file, _)| file).collect::<Vec<_>>(), measured)
        };
        for file in [0, 20, 63] {
            let (kept, measured) = kept_without(&[file], MAX_FITTINGS);
            assert_eq!(kept, (0..64).filter(|n| *n != file).collect::<Vec<_>>());
            assert!(measured < MAX_FITTINGS, "{measured}");
        }
        assert_eq!(kept_without(&(0..64).collect::<Vec<_>>(), MAX_IMPORTS), (vec![], MAX_IMPORTS));
    }

    #[test]
    fn a_linked_subset_that_fits_but_fails_to_import_is_searched_again() {
        let main = format!(r##"<svg xmlns="{SVG_NS}"><use href="sheet.svg#bad"/><use href="sheet.svg#icon"/></svg>"##);
        let sheet = format!(r#"<svg xmlns="{SVG_NS}"><rect id="bad" width="9" height="9"/><circle id="icon" r="3"/></svg>"#);
        let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let tried_bad_alone = std::cell::Cell::new(false);
        let recovered = imported(&main, &opts, super::super::MAX_NODES, |_, svg| {
            if svg.contains("<rect") {
                if !svg.contains("<circle") {
                    assert!(fits(svg));
                    tried_bad_alone.set(true);
                }
                return None;
            }
            Some(svg.to_string())
        })
        .unwrap();
        assert!(tried_bad_alone.get());
        assert!(recovered.contains("<circle"));
        assert!(!recovered.contains("<rect"));
    }

    /// When the SVG's own art doesn't import, no more subsets of the linked art are tried.
    #[test]
    fn the_search_ends_when_the_svg_does_not_import_without_linked_art() {
        let uses: String = (0..4).map(|n| format!(r##"<use href="sheet.svg#icon{n}"/>"##)).collect();
        let icons: String = (0..4).map(|n| format!(r#"<circle id="icon{n}" r="3"/>"#)).collect();
        let sheet = format!(r#"<svg xmlns="{SVG_NS}">{icons}</svg>"#);
        let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let tried = std::cell::RefCell::new(vec![]);
        let imported = imported(&format!(r#"<svg xmlns="{SVG_NS}">{uses}</svg>"#), &opts, super::super::MAX_NODES, |_, svg| {
            tried.borrow_mut().push(svg.matches("<circle").count());
            None::<()>
        });
        assert_eq!(imported, None);
        // All of it, the largest set that seems to fit, and none.
        assert_eq!(tried.into_inner(), [4, 3, 0]);
    }

    /// A file whose art the search leaves out gives its chunks and what was read of it back, and so do the files
    /// that an import which failed read. The SVG without the art is tried in the room that all of the art makes.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_file_that_the_search_leaves_out_gives_its_room_back() {
        use vectorcraft_doc::source::with_free;

        let icon = format!(r#"<svg xmlns="{SVG_NS}"><circle id="a" r="3"/></svg>"#);
        let large = format!(r#"<svg xmlns="{SVG_NS}"><g id="a">{}</g></svg>"#, "<rect/>".repeat(200));
        let main = |uses: &str| format!(r#"<svg xmlns="{SVG_NS}">{uses}</svg>"#);
        let both = main(r##"<use href="large.svg#a"/><use href="icon.svg#a"/>"##);
        let image = vec![b' '; 5000];
        for packed in [large.clone().into_bytes(), crate::compress(&large)] {
            let read = |path: &str| {
                let bytes = if path.ends_with("icon.svg") { icon.clone().into_bytes() } else { packed.clone() };
                Some((bytes, LinkInfo::new(path)))
            };
            let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
            // Of each import tried: whether it has the large art, the chunks it starts in, and the files and bytes
            // read for it.
            let tried = |svg: &str, icon_alone_works: bool| {
                let tried = std::cell::RefCell::new(vec![]);
                let attempt = |before: Before, joined: &str| {
                    let has = ["<rect", "<circle"].map(|name| joined.contains(name));
                    let Before { read, shown, .. } = before;
                    tried.borrow_mut().push((has, shown, chunks::most(1), read.files, read.text, read.unpacked.into_inner()));
                    // The import reads an image. The last one starts with it counted.
                    if let Some(credit) = chunks::add_file("image.png".into(), &image) {
                        credit.keep();
                    }
                    (icon_alone_works && has == [false, true]).then_some(())
                };
                let search = || chunks::reading(svg, || imported(svg, &opts, super::super::MAX_NODES, attempt));
                let found = with_free(Some(u64::MAX), None, || chunks::with_chunks_of(100, u64::MAX, search));
                assert_eq!(found, icon_alone_works.then_some(()));
                tried.into_inner()
            };
            let chunks_of = |bytes: &[usize]| bytes.iter().sum::<usize>().div_ceil(100) as u64;
            let alone = tried(&main(r##"<use href="icon.svg#a"/>"##), true);
            let &[(_, 1, _, 1, icon_text, 0)] = alone.as_slice() else { panic!("{alone:?}") };
            let all = tried(&both, false);
            let shown: Vec<_> = all.iter().map(|&(has, shown, chunks, files, ..)| (has, shown, chunks, files)).collect();
            let of_all = [both.len(), icon.len(), large.len()];
            let widest = [of_all.as_slice(), &[image.len()]].concat();
            assert_eq!(
                shown,
                [
                    ([true, true], 2, chunks_of(&of_all), 2),
                    ([false, true], 1, chunks_of(&[both.len(), icon.len()]), 1),
                    ([false, false], 0, chunks_of(&widest), 0),
                ]
            );
            let read: Vec<_> = all.iter().skip(1).map(|&(.., text, unpacked)| (text, unpacked)).collect();
            assert_eq!(read, [(icon_text, 0), (0, 0)]);
            let found = tried(&both, true);
            assert_eq!(found, all.into_iter().take(2).collect::<Vec<_>>());
        }
    }

    /// Art is as large as what its `<use>`s show, from its own file or another.
    #[test]
    fn linked_art_is_tried_by_the_size_of_what_it_shows() {
        let main = format!(r##"<svg xmlns="{SVG_NS}"><use href="sheet.svg#large"/><use href="sheet.svg#icon"/></svg>"##);
        for link in ["#art", "more.svg#art"] {
            let sheet = format!(
                r##"<svg xmlns="{SVG_NS}"><g id="large"><use href="{link}"/></g><g id="icon"><circle r="3"/><circle r="4"/></g>
                <defs><g id="art">{}</g></defs></svg>"##,
                r#"<rect width="9" height="9"/>"#.repeat(5)
            );
            let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
            let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
            let tried = std::cell::RefCell::new(vec![]);
            let recovered = imported(&main, &opts, super::super::MAX_NODES, |_, svg| {
                let shown = ["<rect", "<circle"].map(|name| svg.matches(name).count());
                tried.borrow_mut().push(shown);
                (shown == [0, 2]).then_some(())
            });
            assert_eq!(recovered, Some(()), "{link}");
            assert_eq!(tried.into_inner(), [[5, 2], [0, 2]], "{link}");
        }
    }

    /// Only the link of a `<use>` can lead to art in another file.
    #[test]
    fn only_uses_may_link_out() {
        for text in [
            r#"<use href="a.svg"/>"#,
            r#"<use href="a.svg#b"/>"#,
            r#"<s:use x="1" xlink:href = 'a.svg'/>"#,
            r#"<use href="&link;"/>"#,
            "<use\nhref=\"a.svg\"/>",
        ] {
            assert!(may_link_out(text), "{text}");
        }
        for text in [
            r##"<use href="#b"/><image href="a.svg"/>"##,
            r#"<use href=""/>"#,
            r#"<use href="data:image/svg+xml,a"/>"#,
            r#"<user href="a.svg"/>"#,
            r#"<a href="a.svg">use href="b.svg"</a>"#,
        ] {
            assert!(!may_link_out(text), "{text}");
        }
    }

    #[test]
    fn linked_switch_html_warning_depends_on_the_branch_a_browser_shows() {
        let main = format!(r##"<svg xmlns="{SVG_NS}"><use href="sheet.svg#art"/></svg>"##);
        let html = r#"<foreignObject width="9" height="9">text</foreignObject>"#;
        for (branches, warning) in [
            (format!(r#"<g requiredFeatures="unsupported">{html}</g><g/>"#), Some("1 object with HTML content (foreignObject) was left out")),
            (format!(r#"<g requiredFeatures="unsupported"/>{html}<g/>"#), None),
        ] {
            let sheet = format!(r#"<svg xmlns="{SVG_NS}"><switch id="art">{branches}</switch></svg>"#);
            let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
            let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
            let (copied, _) = joined(&main, &opts).unwrap();
            let xml = super::super::parse(&copied).unwrap();
            assert_eq!(foreign_object::note(&xml).as_deref(), warning);
        }
    }

    /// The `<a>`s copied from a file lead from the imported SVG to where they led from that file.
    #[test]
    fn web_links_are_copied_as_links_from_the_imported_svg() {
        let link = |url: &str| format!(r#"<a href="{url}"><rect/></a>"#);
        let links = ["#details", "help.html", "https://example.com/x", "/top.html"].map(link).concat();
        let sheet = format!(r#"<svg xmlns="{SVG_NS}"><g id="art">{links}</g></svg>"#);
        let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let text = format!(r##"<svg xmlns="{SVG_NS}"><use href="icons/sheet.svg#art"/></svg>"##);
        let (copied, _) = joined(&text, &opts).unwrap();
        let xml = super::super::parse(&copied).unwrap();
        let found: Vec<&str> = xml.descendants().filter(|n| n.has_tag_name("a")).filter_map(link_of).collect();
        assert_eq!(found, ["icons/sheet.svg#details", "icons/help.html", "https://example.com/x", "/top.html"]);
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_link_to_the_imported_svg_without_a_known_path_counts_it_once() {
        let svg = format!(r##"<svg xmlns="{SVG_NS}"><defs><rect id="art" width="1" height="1"/></defs><use href="own.svg#art"/></svg>"##);
        let folder = std::env::temp_dir();
        let own = std::sync::Mutex::new(String::new());
        let read = |path: &str| {
            *own.lock().unwrap() = path.to_string();
            Some((svg.as_bytes().to_vec(), LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: folder.to_str(), file: None, read: Some(&read) };
        chunks::with_chunks_of(svg.len() as u64, u64::MAX, || {
            chunks::reading(&svg, || {
                let (joined, _) = joined(&svg, &opts).unwrap();
                assert!(joined.contains(r##"href="#art""##));
                assert_eq!(chunks::most(1), 1);
                let own = identity(&own.lock().unwrap());
                assert!(chunks::add_file(own, svg.as_bytes()).is_none(), "an image link to it adds nothing either");
            });
        });
    }

    /// A file adds chunks once a `<use>` shows something of it. A link to nothing in it adds none.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_file_adds_no_chunks_until_something_of_it_is_shown() {
        use vectorcraft_doc::source::with_free;

        let svg = format!(r#"<svg xmlns="{SVG_NS}"><rect id="art" width="1" height="1"/></svg>"#);
        for bytes in [svg.clone().into_bytes(), crate::compress(&svg)] {
            let read = |path: &str| Some((bytes.clone(), LinkInfo::new(path)));
            let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
            let find = || {
                let mut art = Art::new("", &opts);
                ["a.svg#gone", "a.svg#gone", "a.svg#art", "a.svg#gone"].map(|link| (art.find(link, None).is_some(), chunks::most(1)))
            };
            let found = with_free(Some(u64::MAX), None, || chunks::with_chunks_of(svg.len() as u64, u64::MAX, || chunks::reading("<svg/>", find)));
            assert_eq!(found, [(false, 1), (false, 1), (true, 2), (false, 2)]);
        }
    }

    /// A link to nothing in a file leaves the chunks of it that art shown by another path to it adds.
    #[test]
    #[cfg(unix)]
    fn a_file_shown_by_one_path_keeps_its_chunks_after_a_link_to_nothing_by_another() {
        use vectorcraft_doc::source::with_free;

        let dir = vectorcraft_testkit::TempDir::new("svg-two-paths-to-a-file");
        let svg = format!(r#"<svg xmlns="{SVG_NS}"><rect id="art" width="1" height="1"/></svg>"#);
        std::fs::write(dir.join("a.svg"), &svg).unwrap();
        std::fs::create_dir(dir.join("other")).unwrap();
        // In another folder, so that it is a file of its own, whose relative links start there.
        std::os::unix::fs::symlink(dir.join("a.svg"), dir.join("other/b.svg")).unwrap();
        let read = |path: &str| Some((svg.clone().into_bytes(), LinkInfo::new(path)));
        let opts = ImportOptions { folder: dir.to_str(), file: None, read: Some(&read) };
        let find = || {
            let mut art = Art::new("", &opts);
            let links = ["a.svg#gone", "other/b.svg#art", "a.svg#gone", "other/b.svg#gone"];
            let found = links.map(|link| (art.find(link, None).is_some(), chunks::most(1)));
            assert_eq!(art.files.len(), 2);
            found
        };
        let found = with_free(Some(u64::MAX), None, || chunks::with_chunks_of(svg.len() as u64, u64::MAX, || chunks::reading("<svg/>", find)));
        assert_eq!(found, [(false, 1), (true, 2), (false, 2), (false, 2)]);
    }

    /// The files counted after a search are those of the art it found, and not those of what it tried last.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_search_leaves_the_chunks_of_the_art_it_found() {
        use vectorcraft_doc::source::with_free;

        let icon = format!(r#"<svg xmlns="{SVG_NS}"><circle id="a" r="3"/></svg>"#);
        let large = format!(r#"<svg xmlns="{SVG_NS}"><g id="a">{}</g></svg>"#, "<rect/>".repeat(200));
        let read = |path: &str| {
            let text = if path.ends_with("icon.svg") { &icon } else { &large };
            Some((text.clone().into_bytes(), LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let uses = ["icon", "one", "two"].map(|name| format!(r##"<use href="{name}.svg#a"/>"##)).concat();
        let main = format!(r#"<svg xmlns="{SVG_NS}">{uses}</svg>"#);
        let tried = std::cell::RefCell::new(vec![]);
        let attempt = |_: Before, joined: &str| {
            let has = ["<rect", "<circle"].map(|name| joined.contains(name));
            tried.borrow_mut().push(has);
            (!has[0]).then_some(has)
        };
        // Below the object limit of an import, each subset is imported to check it.
        let search = || chunks::reading(&main, || (imported(&main, &opts, 5, attempt), chunks::most(1)));
        let (found, most) = with_free(Some(u64::MAX), None, || chunks::with_chunks_of(100, u64::MAX, search));
        assert_eq!(found, Some([false, true]));
        assert_eq!(tried.into_inner().last(), Some(&[true, true]), "the last subset tried does not import");
        assert_eq!(most, (main.len() + icon.len()).div_ceil(100) as u64);
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svgz_rejected_for_memory_adds_its_text_when_retried() {
        use vectorcraft_doc::source::with_free;

        let rects = "<rect/>".repeat(64);
        let svg = format!(r#"<svg xmlns="{SVG_NS}"><style>rect{{fill:red}}</style>{rects}</svg>"#);
        let packed = crate::compress(&svg);
        let read = |path: &str| Some((packed.clone(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
        chunks::with_chunks_of(svg.len() as u64, u64::MAX, || {
            chunks::reading("<svg/>", || {
                let mut art = Art::new("", &opts);
                art.before.read.text = MAX_NESTED_SVG_TEXT - packed.len() as u64 + 1;
                let fits =
                    |art: &mut Art<'_>, free| with_free(Some(free), None, || art.read("/art/sheet.svgz", "sheet.svgz".to_string(), false).is_some());
                assert!(!fits(&mut art, 0));
                assert_eq!(art.spent, Cost::default());
                assert_eq!((chunks::most(1), chunks::most_unpacked()), (1, crate::MAX_SVGZ));
                assert!(fits(&mut art, u64::MAX));
                assert_eq!(chunks::most(1), 2);
            });
        });
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svgz_can_unpack_in_the_room_its_packed_bytes_add() {
        use vectorcraft_doc::source::with_free;

        let svg = format!(r#"<svg xmlns="{SVG_NS}"><rect width="1" height="1"/></svg>"#);
        let packed = crate::compress(&svg);
        let read = |path: &str| Some((packed.clone(), LinkInfo::new(path)));
        let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
        let fits = |packed_chunk| {
            chunks::with_chunks_of(u64::MAX, packed_chunk, || {
                chunks::reading("<svg/>", || {
                    let mut art = Art::new("", &opts);
                    art.before.read.unpacked.store(crate::MAX_SVGZ - svg.len() as u64 + 1, Ordering::Relaxed);
                    with_free(Some(u64::MAX), None, || art.read("/art/sheet.svgz", "sheet.svgz".into(), false).is_some())
                })
            })
        };
        assert!(fits(packed.len() as u64 - 1));
        assert!(!fits(u64::MAX));
    }

    /// A file whose art a `<use>` shows adds chunks to a short drawing, by its text when it is an SVGZ file, for
    /// the text read and for the styles written.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_long_linked_file_raises_the_limits_of_a_short_drawing() {
        use vectorcraft_doc::source::with_free;

        let rects = "<rect/>".repeat(64);
        let svg = format!(r#"<svg xmlns="{SVG_NS}"><style>rect{{fill:red}}</style>{rects}</svg>"#);
        for bytes in [svg.clone().into_bytes(), crate::compress(&svg)] {
            let read = |path: &str| Some((bytes.clone(), LinkInfo::new(path.to_string())));
            let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
            let fits = |chunk: usize, text: u64, styles: usize| {
                with_free(Some(u64::MAX), None, || {
                    chunks::with_chunks_of(chunk as u64, u64::MAX, || {
                        chunks::reading("<svg/>", || {
                            let mut art = Art::new("", &opts);
                            art.before.read.text = text;
                            art.styles = styles;
                            art.read("/art/sheet.svg", "sheet.svg".to_string(), false).is_some()
                        })
                    })
                })
            };
            for (text, styles) in [(MAX_NESTED_SVG_TEXT, 0), (0, styles_room_after(0))] {
                assert_eq!([fits(svg.len() / 2, text, styles), fits(usize::MAX, text, styles)], [true, false], "{text} {styles}");
            }
        }
    }

    /// A linked file whose entities there isn't the memory for is left out, and the files after it are read.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svg_without_the_memory_for_it_leaves_the_others_to_be_read() {
        use vectorcraft_doc::source::with_free;

        let (big, refs) = ("x".repeat(1 << 20), "&a;".repeat(20));
        let large = format!(r#"<!DOCTYPE svg [<!ENTITY a "{big}">]><svg xmlns="{SVG_NS}" id="{refs}"/>"#);
        let small = format!(r#"<svg xmlns="{SVG_NS}"><rect/></svg>"#);
        let read = |path: &str| Some((if path.contains("large") { &large } else { &small }.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
        let mut art = Art::new("", &opts);
        let mut reads = |name: &str| art.read(&format!("/art/{name}"), name.to_string(), false).is_some();
        let both = || [reads("large.svg"), reads("small.svg")];
        assert_eq!(with_free(Some(0), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", both))), [false, true]);
        assert_eq!((art.too_large, art.stopped), (0, false));
    }

    /// A larger drawing may link to more files that are past the limits by themselves.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn files_past_the_limits_stop_the_reading_later_in_more_chunks() {
        use vectorcraft_doc::source::with_free;

        // Each group shows the one before it ten times: ten million rectangles.
        let uses = |n: usize| format!(r##"<use href="#g{}"/>"##, n - 1).repeat(10);
        let groups: String = (1..=7).map(|n| format!(r##"<g id="g{n}">{}</g>"##, uses(n))).collect();
        let bomb = format!(r#"<svg xmlns="{SVG_NS}"><rect id="g0" width="9" height="9"/>{groups}</svg>"#);
        let read = |path: &str| Some((bomb.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
        let after = |count: u64, files: usize| {
            let mut art = Art::new("", &opts);
            let mut all = || (0..files).filter(|n| art.read(&format!("/art/{n}.svg"), format!("{n}.svg"), false).is_some()).count();
            assert_eq!(with_free(Some(u64::MAX), None, || chunks::with_at_least(count, || chunks::reading("<svg/>", &mut all))), 0);
            (art.too_large, art.stopped)
        };
        assert_eq!([after(1, MAX_TOO_LARGE - 1), after(1, MAX_TOO_LARGE)], [(MAX_TOO_LARGE - 1, false), (MAX_TOO_LARGE, true)]);
        assert_eq!([after(2, MAX_TOO_LARGE), after(2, 2 * MAX_TOO_LARGE)], [(MAX_TOO_LARGE, false), (2 * MAX_TOO_LARGE, true)]);
    }

    #[test]
    fn repeated_link_prefixes_count_toward_the_text_limit() {
        let links = r##"<a href="#details"><rect/></a>"##.repeat(100);
        let sheet = format!(r#"<svg xmlns="{SVG_NS}">{links}</svg>"#);
        let read = |path: &str| Some((sheet.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let copy = |link: &str| {
            let mut art = Art::new("", &opts);
            let mut file = art.read("/art/sheet.svg", link.into(), false).unwrap();
            file.taken.extend(0..file.elements.len());
            art.files.push(file);
            let mut written = String::new();
            art.write((0, 0), None, &mut written);
            (art.before.read.text, written.len())
        };
        let short = "sheet.svg";
        let long = "illustrations/icons/sheet.svg";
        let (short_charge, short_written) = copy(short);
        let (long_charge, long_written) = copy(long);
        assert!(long_written > short_written);
        assert_eq!(long_charge - short_charge, (long_written - short_written + long.len() - short.len()) as u64);
    }

    #[test]
    fn links_resolve_against_the_written_file_link() {
        for (file, link, expected) in [
            ("", " a/one.svg ", "a/one.svg"),
            ("a/one.svg", "../b/two.svg", "a/../b/two.svg"),
            ("a/../b/two.svg", "#details", "a/../b/two.svg#details"),
            ("a/one.svg", "?view=detail", "a/one.svg?view=detail"),
            ("a/one.svg", "help%20page.html", "a/help%20page.html"),
            ("a/one.svg", "https://example.com/x", "https://example.com/x"),
            ("a/one.svg", "mailto:help@example.com", "mailto:help@example.com"),
            ("a/one.svg", "/top.html", "/top.html"),
            ("a/one.svg", r"\top.html", r"\top.html"),
            (r"a\one.svg", "help.html", r"a\help.html"),
            ("a/one.svg", "./part:detail.html", "a/./part:detail.html"),
            ("one.svg", "help.html", "help.html"),
        ] {
            assert_eq!(resolve_link(file, link), expected, "{file:?}, {link:?}");
        }
    }

    /// An id ends at a space, a quote or a `)`, or only at the closing quote when it is in quotes. A `url(#` in it
    /// starts no other id: the ids of any value are no longer than the value together.
    #[test]
    fn ids_in_a_value_do_not_overlap() {
        let ids = |value: &str| url_ids(value).map(|id| value[id].to_string()).collect::<Vec<_>>();
        assert_eq!(ids("fill:url(#a);stroke:URL( '#b' ) #c"), ["a", "b"]);
        assert_eq!(ids(r##"fill:url('#a)b');stroke:url( "#c d " )"##), ["a)b", "c d"]);
        assert_eq!(ids("filter:url (#a) url  ( '#b' )"), ["a", "b"]);
        assert!(ids("(#a) ur (#b)").is_empty(), "no url");
        assert!(ids("url('#a)").is_empty(), "no closing quote");
        assert_eq!(ids(r##"font-family:"url('#x";fill:url(#a);font-family:'serif'"##), ["a"]);
        assert_eq!(ids("url(#url(#a) url(#b)"), ["url(#a", "b"]);
        let nested = "url(#".repeat(1_000);
        assert_eq!(ids(&nested), [&nested[5..]]);
    }

    /// A file whose `<use>`s nest too deep isn't read, and the selector tests made to find that count toward the
    /// limits on the files.
    #[test]
    fn a_file_nested_too_deep_counts_toward_the_limits() {
        // Each group shows the one before it: the last one, which nests the deepest, is measured first.
        let chain: String = (1..=super::super::MAX_ELEMENT_DEPTH).map(|n| format!(r##"<g id="a{n}"><use href="#a{}"/></g>"##, n - 1)).collect();
        let rects = "<rect/>".repeat(9);
        let deep = format!(r#"<svg xmlns="{SVG_NS}"><style>g rect{{fill:red}}</style>{rects}{chain}{rects}</svg>"#);
        let read = |path: &str| Some((deep.clone().into_bytes(), LinkInfo::new(path.to_string())));
        let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
        let mut art = Art::new("", &opts);
        assert!(art.read("/art/deep.svg", "deep.svg".into(), false).is_none());
        assert!(!art.stopped);
        let Cost { tests, rule_tests, .. } = art.spent;
        assert!(tests + rule_tests > 0);
    }
}
