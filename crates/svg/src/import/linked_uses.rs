//! The art `<use>` elements link to in other SVG files (`<use href="icons.svg#leaf"/>`,
//! <https://www.w3.org/TR/SVG2/struct.html#UseElement>). usvg shows nothing for them, so the art is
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
//! other. A `<use>` whose link leads back to art around it isn't followed ([`loops`]). A `<use>` with a link
//! that isn't followed keeps it, and [`circles::outside`](super::circles::outside) counts it as left out.
//! When the SVG with the copies can't be imported, it is imported without any of them.

mod loops;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vectorcraft_doc::CharStyle;

use super::budget::{Cost, is_part, is_svg_name, link_attribute, link_of, svg_name};
use super::circles::outside::is_outside;
use super::colors::Unread;
use super::css::{Styles, XNode, parse_decls};
use super::files::{self, MAX_NESTED_SVG_READS, MAX_NESTED_SVG_TEXT, identity, is_data, percent_decoded, target};
use super::layers::INKSCAPE;
use super::prepass::without_sheets;
use super::{DEFAULT_FONT_SIZE, Edits, MADE_UP_ID, MAX_STYLES, SVG_NS, Source, Texts, foreign_object, roxmltree};
use crate::{ImportOptions, SvgError, fnv1a, xml_escape};
use loops::{Graph, MAX_LINKS, MAX_STEPS, Way};

/// The most files on the shortest way of links from the imported SVG to an element, that element's own
/// included. Every `<use>` of an element shows the same copy, whichever way leads to it.
const MAX_FILE_DEPTH: usize = 4;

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

fn is_inherited(name: &str) -> bool {
    matches!(name, "font-family" | "font-size" | "lang" | "xml:lang" | "xml:space") || INHERITED.iter().any(|(inherited, _)| *inherited == name)
}

/// What reading the SVG and the files its `<use>`s link to found, for the import of the text made of them.
#[derive(Default)]
pub(super) struct Before {
    pub(super) warnings: Vec<String>,
    pub(super) unread: Unread,
    /// The warning about the HTML content of the SVG as it was written.
    pub(super) foreign: Option<String>,
    /// What was read of the files.
    pub(super) read: files::Spent,
}

/// `svg` with the art its `<use>`s link to in other files copied into it; `None` when there is none
/// to copy, or the SVG can't be read.
pub(super) fn joined(svg: &str, opts: &ImportOptions) -> Option<(String, Before)> {
    if opts.read.is_none() || !may_link_out(svg) {
        return None;
    }
    let mut texts = Texts::default();
    let mut art = Art::new(svg, opts);
    let Source { svg, xml, warnings, unread, written, .. } = Source::read(svg, &mut texts).ok()?;
    let foreign = foreign_object::note(written.as_ref().unwrap_or(&xml));
    art.before = Before { warnings, unread, foreign, ..Before::default() };
    let flat = without_rules(svg, &xml, &mut art.room)?;
    let edited = match &flat {
        Cow::Borrowed(_) => None,
        Cow::Owned(text) => Some(super::parse(text).ok()?),
    };
    let xml = edited.as_ref().unwrap_or(&xml);
    let mut ids = HashMap::new();
    for n in xml.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    let mut reached = HashSet::new();
    let mut shown = VecDeque::from(reach_links(xml.root_element(), &ids, &mut reached));
    let mut linked: HashMap<&str, Place> = HashMap::new();
    let mut first = vec![];
    // The links to elements of the SVG's own file, by their `<use>`s.
    let mut own = vec![];
    let mut edits = Edits::default();
    while let Some((n, a)) = shown.pop_front() {
        let link = a.value();
        let place = if let Some(&place) = linked.get(link) {
            place
        } else {
            let Some(place) = art.find(link, opts.folder) else { continue };
            linked.insert(link, place);
            if art.own != Some(place.0) {
                first.push(place);
            }
            place
        };
        if art.own != Some(place.0) {
            edits.set_value(a, &format!("#{}", art.id(place)));
        } else if let Some(id) = art.element(place).and_then(|(_, element)| element.id.as_deref())
            && let Some(&target) = ids.get(id)
        {
            own.push(OwnLink { from: n, link: a, id: id.to_string(), to: target });
            shown.extend(reach_links(target, &ids, &mut reached));
        }
    }
    if linked.is_empty() {
        return None;
    }
    let circular = own_circles(xml, &ids, &own)?;
    // By place in the text, which the `<use>`s that an entity repeats share.
    let kept: HashSet<usize> = own.iter().filter(|o| circular.contains(&o.from.id().get_usize())).map(|o| o.link.range_value().start).collect();
    for OwnLink { link, id, .. } in own {
        if !kept.contains(&link.range_value().start) {
            edits.set_value(link, &format!("#{}", xml_escape(&id)));
        }
    }
    first.sort_unstable();
    let mut last = vec![];
    art.gather(first.clone(), &mut last);
    art.finish_links(last);
    art.circular = art.circles(&first)?;
    let mut images = art.images();
    // One the SVG has too is read as its own.
    for link in xml.descendants().filter(|n| svg_name(*n) == Some("image")).filter_map(link_of) {
        images.remove(link);
    }
    art.before.read.images = images;

    let root = xml.root_element();
    let end = flat.get(..root.range().end)?.rfind("</")?;
    edits.insert(end, art.defs(root));
    Some((edits.apply(&flat).into_owned(), art.before))
}

/// May an `href` in `svg` have a fragment of another file? A quick look at the text, which may say yes
/// when there is none.
fn may_link_out(svg: &str) -> bool {
    (svg.contains("<use") || svg.contains(":use"))
        && svg.match_indices("href").any(|(at, name)| {
            let rest = svg.get(at + name.len()..).unwrap_or_default().trim_start();
            let Some(value) = rest.strip_prefix('=').map(str::trim_start) else { return false };
            let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) else { return true };
            let value = value.get(1..).unwrap_or_default().trim_start();
            if value.starts_with('#') || value.starts_with("data:") {
                return false;
            }
            value.chars().take_while(|c| *c != quote).any(|c| matches!(c, '#' | '&'))
        })
}

/// The link `link` of a `<use>` of the imported SVG, `from`, to the element `to` with `id` in the SVG's own
/// file.
struct OwnLink<'a, 'i> {
    from: XNode<'a, 'i>,
    link: roxmltree::Attribute<'a, 'i>,
    id: String,
    to: XNode<'a, 'i>,
}

/// The numbers of the `<use>`s in `xml` whose links in `own` lead back to art around them. `None` when that
/// takes too long to find.
fn own_circles<'a, 'i: 'a>(xml: &'a roxmltree::Document<'i>, ids: &HashMap<&str, XNode<'a, 'i>>, own: &[OwnLink<'a, 'i>]) -> Option<HashSet<usize>> {
    if own.is_empty() {
        return Some(HashSet::new());
    }
    let mut graph = Graph::new(xml.descendants().count(), MAX_LINKS);
    for n in xml.descendants().filter(is_part) {
        graph.name(n.id().get_usize(), n.tag_name().name());
        for held in n.children().filter(is_part) {
            graph.lead(n.id().get_usize(), held.id().get_usize(), Way::Holds);
        }
        for to in local_links(n, ids) {
            graph.lead(n.id().get_usize(), to.id().get_usize(), Way::to(to.tag_name().name()));
        }
    }
    for OwnLink { from, to, .. } in own {
        graph.lead(from.id().get_usize(), to.id().get_usize(), Way::Shows);
    }
    graph.leading_back(&[xml.root_element().id().get_usize()], MAX_STEPS)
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

/// The external links newly reached from `start` through containment and local references, in document order.
fn reach_links<'a, 'i: 'a>(
    start: XNode<'a, 'i>,
    ids: &HashMap<&str, XNode<'a, 'i>>,
    reached: &mut HashSet<roxmltree::NodeId>,
) -> Vec<(XNode<'a, 'i>, roxmltree::Attribute<'a, 'i>)> {
    let mut links = vec![];
    let mut todo = vec![start];
    while let Some(n) = todo.pop() {
        let Some(name) = svg_name(n) else { continue };
        if !reached.insert(n.id()) {
            continue;
        }
        if name == "use"
            && let Some(link) = link_attribute(n).filter(|a| is_outside(a.value()))
            && !n.ancestors().any(|a| a.tag_name().name() == "metadata")
        {
            links.push((n, link));
        }
        if name == "switch" {
            todo.extend(n.children().filter(is_part).find(|c| foreign_object::usvg_reads(*c)));
        } else if matches!(
            name,
            "svg" | "g" | "a" | "symbol" | "pattern" | "clipPath" | "mask" | "marker" | "filter" | "text" | "tspan" | "textPath"
        ) {
            todo.extend(n.children().filter(|c| svg_name(*c).is_some_and(reached_child)));
        }
        todo.extend(local_links(n, ids));
    }
    links.sort_unstable_by_key(|(n, _)| n.range().start);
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

/// Where the ids in the `url(#id)`s of `value` are, one after the other.
fn url_ids(value: &str) -> impl Iterator<Item = Range<usize>> {
    let mut end = 0;
    value.match_indices('#').filter_map(move |(at, _)| {
        // A `#` in the id before it starts no other.
        if at < end {
            return None;
        }
        let before = value.get(..at)?.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
        let word = before.len().checked_sub(4).and_then(|from| before.get(from..))?;
        if !word.eq_ignore_ascii_case("url(") {
            return None;
        }
        let rest = value.get(at + 1..)?;
        end = at + 1 + rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')')).unwrap_or(rest.len());
        Some(at + 1..end)
    })
}

/// An element of a file: the file's number, and the element's in it.
type Place = (usize, usize);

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
}

impl Element {
    /// Element `n` with its attributes, without what it holds. Event attributes and those of other
    /// applications are left out.
    fn of(n: XNode, parent: Option<usize>) -> Self {
        const SERIF: &str = "http://www.serif.com/";
        let id = n.attribute("id").filter(|id| !id.is_empty());
        let label = n.attribute("data-name").or_else(|| n.attribute((INKSCAPE, "label"))).or_else(|| n.attribute((SERIF, "id")));
        let label = label.or_else(|| n.attribute("aria-label")).or(id);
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
        attributes.extend(link_attribute(n).map(|a| ("href".to_string(), a.value().trim().to_string())));
        Element {
            name: n.tag_name().name().to_string(),
            namespace: n.tag_name().namespace().filter(|ns| *ns != SVG_NS).map(str::to_string),
            id: id.map(str::to_string),
            label: label.map(str::to_string),
            attributes,
            parts: vec![],
            parent,
        }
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
                "a" | "circle" | "ellipse" | "g" | "image" | "line" | "path" | "polygon" | "polyline" | "rect" | "svg" | "switch" | "symbol"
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
    /// Its elements, each after the one it is in: the root is the first.
    elements: Vec<Element>,
    /// The first element with each id.
    ids: HashMap<String, usize>,
    /// The elements copied.
    taken: HashSet<usize>,
    /// The elements around those, copied for what they pass on.
    around: HashSet<usize>,
}

impl File {
    /// The file at `path` with XML `xml`, and about how many bytes this takes.
    fn of(path: &str, xml: &roxmltree::Document) -> (Self, usize) {
        let path = Path::new(path);
        let mut file = File {
            folder: path.parent().map(|p| p.to_string_lossy().into_owned()),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            elements: vec![],
            ids: HashMap::new(),
            taken: HashSet::new(),
            around: HashSet::new(),
        };
        let mut bytes = 0;
        let mut places: HashMap<roxmltree::NodeId, usize> = HashMap::new();
        for n in xml.descendants() {
            let at = n.parent().and_then(|p| places.get(&p.id())).copied();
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
            let element = Element::of(n, at);
            bytes += element.bytes();
            if let Some(id) = &element.id {
                file.ids.entry(id.clone()).or_insert(next);
            }
            file.elements.push(element);
        }
        (file, bytes)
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

/// The art of other files that is copied.
struct Art<'o> {
    opts: &'o ImportOptions<'o>,
    /// The imported SVG, and the number of the file with the same text in its folder: a link to that file
    /// is one to the imported SVG itself.
    text: &'o str,
    own: Option<usize>,
    /// What each id written starts with.
    prefix: String,
    files: Vec<File>,
    /// The number of each file asked for, by path and by [`identity`], both scoped to its link folder.
    known: HashMap<(Arc<str>, Option<PathBuf>), Option<usize>>,
    /// What each copied `<use>` that links to another file shows.
    uses: HashMap<Place, Place>,
    /// The copied `<use>`s that link back to art around them.
    circular: HashSet<Place>,
    /// What the files make, each on its own, and the bytes left to write what their style sheets set in.
    spent: Cost,
    room: usize,
    /// A file was past the limits: no other is read.
    stopped: bool,
    before: Before,
}

impl<'o> Art<'o> {
    /// None yet, for the SVG with text `text`.
    fn new(text: &'o str, opts: &'o ImportOptions<'o>) -> Self {
        Art {
            opts,
            text,
            own: None,
            prefix: format!("{MADE_UP_ID}file-{:x}-", fnv1a(text.as_bytes())),
            files: vec![],
            known: HashMap::new(),
            uses: HashMap::new(),
            circular: HashSet::new(),
            spent: Cost::default(),
            room: MAX_STYLES,
            stopped: false,
            before: Before::default(),
        }
    }

    /// Are the limits on the files reached?
    fn is_full(&self) -> bool {
        let left = Cost::limits().less(self.spent);
        let read = &self.before.read;
        self.stopped
            || read.files >= MAX_NESTED_SVG_READS
            || read.text > MAX_NESTED_SVG_TEXT
            || [left.elements, left.bytes, left.tests, left.rule_tests].contains(&0)
    }

    /// The element that `link`, in an SVG in `folder`, leads to in another file.
    fn find(&mut self, link: &str, folder: Option<&str>) -> Option<Place> {
        let (path, id) = link.trim().split_once('#')?;
        if id.is_empty() || is_data(link) {
            return None;
        }
        let at = self.file(&target(path, folder).1?)?;
        let file = self.files.get(at)?;
        let element = *file.ids.get(id).or_else(|| file.ids.get(percent_decoded(id).as_str()))?;
        file.elements.get(element)?.can_be_used().then_some((at, element))
    }

    /// The number of the file at `path`, read the first time.
    fn file(&mut self, path: &str) -> Option<usize> {
        let folder = Path::new(path).parent().map(Path::to_path_buf);
        let key = (Arc::<str>::from(path), folder.clone());
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let id = (identity(path), folder);
        let known = self.known.get(&id).copied();
        let at = match known {
            Some(known) => known,
            None if self.is_full() => return None,
            None => self.read(path).map(|file| {
                self.files.push(file);
                self.files.len() - 1
            }),
        };
        self.known.insert(id, at);
        self.known.insert(key, at);
        at
    }

    fn read(&mut self, path: &str) -> Option<File> {
        let read = self.opts.read?;
        self.before.read.files += 1;
        let (bytes, _) = read(path)?;
        self.before.read.text = self.before.read.text.saturating_add(bytes.len() as u64);
        if self.before.read.text > MAX_NESTED_SVG_TEXT || image::guess_format(&bytes).is_ok() {
            return None;
        }
        let text = crate::text_within(&bytes, &self.before.read.unpacked).ok()?;
        let mut texts = Texts::default();
        // A file that can't be read costs the selector tests made for it.
        let Source { svg, xml, spent, warnings, unread, .. } = match Source::read_spending(&text, &mut texts, &mut self.spent) {
            Ok(source) => source,
            Err(e) => {
                self.stopped |= !matches!(e, SvgError::Parse(_) | SvgError::TooDeep(_));
                return None;
            }
        };
        self.spent = self.spent.add(spent);
        let root = xml.root_element().tag_name();
        if root.name() != "svg" || !matches!(root.namespace(), None | Some(SVG_NS)) {
            return None;
        }
        let flat = without_rules(svg, &xml, &mut self.room)?;
        let edited = match &flat {
            Cow::Borrowed(_) => None,
            Cow::Owned(text) => Some(super::parse(text).ok()?),
        };
        let (file, made) = File::of(path, edited.as_ref().unwrap_or(&xml));
        let more = made.saturating_sub(bytes.len()) as u64;
        self.before.read.text = self.before.read.text.saturating_add(more);
        if self.before.read.text > MAX_NESTED_SVG_TEXT {
            return None;
        }
        let new: Vec<String> = warnings.into_iter().filter(|w| !self.before.warnings.contains(w)).collect();
        self.before.warnings.extend(new);
        self.before.unread.extend(&unread);
        // The path of the imported SVG isn't known, only its folder and text.
        let beside = target("-", self.opts.folder).1;
        if self.own.is_none() && *text == *self.text && beside.is_some_and(|beside| Path::new(&beside).parent() == Path::new(path).parent()) {
            self.own = Some(self.files.len());
        }
        Some(file)
    }

    fn element(&self, (file, element): Place) -> Option<(&File, &Element)> {
        let file = self.files.get(file)?;
        Some((file, file.elements.get(element)?))
    }

    /// What the element at `place` shows of what it holds, and what it links to in its own file.
    fn near(&self, place: Place) -> Vec<Place> {
        let Some((file, element)) = self.element(place) else { return vec![] };
        let held = element.parts.iter().filter_map(|part| {
            let Part::Element(n) = part else { return None };
            let child = file.elements.get(*n)?;
            (child.namespace.is_some() || reached_child(&child.name)).then_some(*n)
        });
        held.chain(file.linked(element).into_iter().map(|(n, _)| n)).map(|n| (place.0, n)).collect()
    }

    /// The name the element at `place` is written with.
    fn written_name(&self, place: Place) -> &str {
        match self.element(place) {
            Some((file, element)) if file.taken.contains(&place.1) => &element.name,
            _ => "defs",
        }
    }

    /// The elements that the one at `place` holds, when usvg reads them, and links to in the text written.
    fn leads_to(&self, place: Place) -> Vec<(Place, Way)> {
        let Some((file, element)) = self.element(place) else { return vec![] };
        let held = element.parts.iter().filter_map(|part| {
            let Part::Element(n) = part else { return None };
            let child = file.elements.get(*n)?;
            // One that isn't taken is written as a `<defs>`.
            (!file.taken.contains(n) || child.namespace.is_none() && is_svg_name(&child.name)).then_some((*n, Way::Holds))
        });
        let linked: Vec<(usize, bool)> = if file.taken.contains(&place.1) {
            file.linked(element)
        } else {
            file.resources(&element.passed_on()).into_iter().map(|n| (n, false)).collect()
        };
        let linked = linked.into_iter().filter_map(|(n, shown)| {
            let way = if shown { Way::Shows } else { Way::to(&file.elements.get(n)?.name) };
            Some((n, way))
        });
        let other = self.uses.get(&place).map(|to| (*to, Way::Shows));
        held.chain(linked).map(|(n, way)| ((place.0, n), way)).chain(other).collect()
    }

    /// Take the elements `first` and all they need, reading the files that leads to. The files of one
    /// depth come before those of the next, so each element is reached by its shortest way.
    fn gather(&mut self, first: Vec<Place>, last: &mut Vec<(Place, String, Option<String>)>) {
        let mut todo = first;
        let mut seen = HashSet::new();
        let mut around = HashSet::new();
        for depth in 1..=MAX_FILE_DEPTH {
            let mut next = vec![];
            while let Some(place) = todo.pop() {
                if !seen.insert(place) {
                    continue;
                }
                let Some(file) = self.files.get_mut(place.0) else { continue };
                file.taken.insert(place.1);
                todo.extend(self.near(place).into_iter().filter(|to| !seen.contains(to)));
                self.take_around(place, &mut around, &mut todo);
                let Some((file, element)) = self.element(place) else { continue };
                let Some(link) = element.link().filter(|link| element.is_use() && is_outside(link)) else { continue };
                let (link, folder) = (link.to_string(), file.folder.clone());
                if depth == MAX_FILE_DEPTH {
                    last.push((place, link, folder));
                    continue;
                }
                if let Some(to) = self.find(&link, folder.as_deref()) {
                    self.uses.insert(place, to);
                    next.push(to);
                }
            }
            todo = next;
        }
    }

    /// Past the last depth, keep links to elements that are already copied.
    fn finish_links(&mut self, last: Vec<(Place, String, Option<String>)>) {
        self.stopped = true;
        for (place, link, folder) in last {
            if !self.uses.contains_key(&place)
                && let Some(to) = self.find(&link, folder.as_deref())
                && self.files.get(to.0).is_some_and(|file| file.taken.contains(&to.1))
            {
                self.uses.insert(place, to);
            }
        }
    }

    /// Note the elements around `place` and the resources they pass on this round.
    fn take_around(&mut self, (at, start): Place, around: &mut HashSet<Place>, todo: &mut Vec<Place>) {
        let Some(file) = self.files.get_mut(at) else { return };
        let mut up = file.elements.get(start).and_then(|element| element.parent);
        while let Some(n) = up.filter(|n| around.insert((at, *n))) {
            let Some(element) = file.elements.get(n) else { break };
            file.around.insert(n);
            todo.extend(file.resources(&element.passed_on()).into_iter().map(|to| (at, to)));
            up = element.parent;
        }
    }

    /// The copied `<use>`s that lead back to art around them, searching from the elements `first`. `None` when
    /// that takes too long to find.
    fn circles(&self, first: &[Place]) -> Option<HashSet<Place>> {
        let mut written: Vec<Place> = vec![];
        for (at, file) in self.files.iter().enumerate() {
            written.extend((0..file.elements.len()).filter(|n| file.is_written(*n)).map(|n| (at, n)));
        }
        let numbers: HashMap<Place, usize> = written.iter().enumerate().map(|(n, place)| (*place, n)).collect();
        let mut graph = Graph::new(written.len(), MAX_LINKS);
        for (from, place) in written.iter().enumerate() {
            graph.name(from, self.written_name(*place));
            for (to, way) in self.leads_to(*place) {
                if let Some(to) = numbers.get(&to) {
                    graph.lead(from, *to, way);
                }
            }
        }
        let starts: Vec<usize> = first.iter().filter_map(|place| numbers.get(place).copied()).collect();
        let circular = graph.leading_back(&starts, MAX_STEPS)?;
        Some(circular.into_iter().filter_map(|n| written.get(n).copied()).collect())
    }

    /// The id the element at `place` is copied under.
    fn id(&self, (file, element): Place) -> String {
        format!("{}{file}-{element}", self.prefix)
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
        let mut out = format!("<defs xmlns=\"{SVG_NS}\" xml:space=\"default\" xml:lang=\"\" style=\"{}\">", xml_escape(&resets.join(";")));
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
        if taken && element.id.as_ref().is_some_and(|id| file.ids.get(id) == Some(&place.1)) {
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
        if element.is_use() && self.circular.contains(&place) {
            // As a link to another file, which `circles::outside` counts.
            let file = file.filter(|_| !is_outside(link)).map_or("", |f| f.name.as_str());
            return format!("{file}{link}").into();
        }
        if let Some(to) = self.uses.get(&place) {
            return format!("#{}", self.id(*to)).into();
        }
        if let Some(id) = link.strip_prefix('#') {
            // An `<a>` links to a place in its own file.
            return match element.name.as_str() {
                "a" => format!("{}{link}", file.map_or("", |f| f.name.as_str())).into(),
                _ => format!("#{}", self.id_in(place.0, id)).into(),
            };
        }
        file.and_then(|file| file.image(element, link)).map_or(link.into(), Cow::Owned)
    }

    /// The links the images copied are written with.
    fn images(&self) -> HashSet<String> {
        let image = |file: &File, n: &usize| {
            let element = file.elements.get(*n)?;
            let (_, link) = element.attributes.iter().find(|(name, _)| name == "href")?;
            file.image(element, link)
        };
        self.files.iter().flat_map(|file| file.taken.iter().filter_map(move |n| image(file, n))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::LinkInfo;

    /// An id ends at a space, a quote or a `)`, and a `url(#` in it starts no other id: the ids of any value
    /// are no longer than the value together.
    #[test]
    fn ids_in_a_value_do_not_overlap() {
        let ids = |value: &str| url_ids(value).map(|id| value[id].to_string()).collect::<Vec<_>>();
        assert_eq!(ids("fill:url(#a);stroke:URL( '#b' ) #c"), ["a", "b"]);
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
        let opts = ImportOptions { folder: Some("/art"), read: Some(&read) };
        let mut art = Art::new("", &opts);
        assert!(art.read("/art/deep.svg").is_none());
        assert!(!art.stopped);
        let Cost { tests, rule_tests, .. } = art.spent;
        assert!(tests + rule_tests > 0);
    }
}
