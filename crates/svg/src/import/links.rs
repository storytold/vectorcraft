//! Circles of `href` links between gradients, patterns or filters. One of these takes what it lacks
//! (stops, content, attributes) from the one it links to, and so on along the links. usvg follows
//! them until it is back at the element it started from (`HrefIter`,
//! `usvg-0.48.1/src/parser/svgtree/mod.rs:619`), so from an element that links into a circle it is
//! not part of (`a` → `b` → `c` → `b`) it never stops. Before usvg reads an SVG that draws with such
//! an element, one link of the circle is left out: the link of an element with stops or content of its
//! own, or else the one that closes the circle. The attributes that element took through its link are written on it, so every
//! element of the circle is drawn as before. ([`super::server_transform`] has written the transforms.)
//!
//! These are the only links usvg follows from one element to the next this way. It reads `<use>`s (of
//! symbols too) within a depth limit, notes the markers it is inside, and takes one step from a
//! `<textPath>`, `<tref>` or `<feImage>`. `clip-path`, `mask`, `filter` and paints refer by `url()`,
//! not by `href`.

use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::css::XNode;
use super::prepass::tag_name_end;
use super::server_transform::quote;
use super::{Edits, budget};

/// The elements that take what they lack from the one they link to, by kind: usvg stops at a link
/// to another kind.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Gradient,
    Pattern,
    Filter,
}

fn kind(n: XNode) -> Option<Kind> {
    match budget::svg_name(n)? {
        "linearGradient" | "radialGradient" => Some(Kind::Gradient),
        "pattern" => Some(Kind::Pattern),
        "filter" => Some(Kind::Filter),
        _ => None,
    }
}

/// The attributes usvg looks up along the links of a `tag`: those it takes only from a `tag` too, up to
/// the first element that is not one, and those it takes from any element of the kind (`resolve_attr`,
/// `usvg-0.48.1/src/parser/paint_server.rs`).
fn looked_up(tag: &str) -> (&'static [&'static str], &'static [&'static str]) {
    const GRADIENT: &[&str] = &["gradientUnits", "spreadMethod"];
    match tag {
        "linearGradient" => (&["x1", "y1", "x2", "y2"], GRADIENT),
        "radialGradient" => (&["cx", "cy", "r", "fx", "fy", "fr"], GRADIENT),
        "pattern" => (&[], &["x", "y", "width", "height", "viewBox", "preserveAspectRatio", "patternUnits", "patternContentUnits"]),
        "filter" => (&[], &["x", "y", "width", "height", "filterUnits", "primitiveUnits"]),
        _ => (&[], &[]),
    }
}

/// The attributes of element `n` in the namespaces that usvg reads.
fn read_attributes<'a, 'i>(n: XNode<'a, 'i>) -> impl Iterator<Item = roxmltree::Attribute<'a, 'i>> {
    n.attributes().filter(|a| matches!(a.namespace(), None | Some(super::SVG_NS | budget::XLINK_NS | roxmltree::NS_XML_URI)))
}

/// The attributes, with their values, that `n` takes from the elements `along` its links. Each
/// attribute of these is looked at once.
fn taken<'a, 'i: 'a>(n: XNode<'a, 'i>, along: impl Iterator<Item = XNode<'a, 'i>>) -> Vec<(&'static str, &'a str)> {
    let tag = n.tag_name().name();
    let (own_tag, any_tag) = looked_up(tag);
    let mut lacks: Vec<&'static str> = own_tag.iter().chain(any_tag).copied().filter(|name| !read_attributes(n).any(|a| a.name() == *name)).collect();
    let mut taken = vec![];
    for from in along {
        if from.tag_name().name() != tag {
            lacks.retain(|name| !own_tag.contains(name));
        }
        for a in read_attributes(from) {
            if let Some(i) = lacks.iter().position(|name| *name == a.name()) {
                taken.push((lacks.swap_remove(i), a.value()));
            }
        }
    }
    taken
}

/// The link of a gradient, pattern or filter.
struct Link<'a, 'i> {
    /// The element it is on.
    on: XNode<'a, 'i>,
    kind: Kind,
    /// The id it leads to.
    target: &'a str,
    at: roxmltree::Attribute<'a, 'i>,
    /// Does the element it is on have stops or content of its own?
    filled: bool,
}

/// The links of the gradients, patterns and filters of `xml`, by the id of the element they are on,
/// and those ids in document order.
#[derive(Default)]
struct Links<'a, 'i> {
    of: HashMap<&'a str, Link<'a, 'i>>,
    order: Vec<&'a str>,
}

impl<'a, 'i> Links<'a, 'i> {
    /// `shows` gives the element that a `<use>` shows.
    fn read(xml: &'a roxmltree::Document<'i>, mut shows: impl FnMut(XNode<'a, 'i>) -> Option<XNode<'a, 'i>>) -> Self {
        let elements: Vec<_> = elements(xml.root_element()).collect();
        // An id refers to the last element usvg keeps with it
        // (`usvg-0.48.1/src/parser/svgtree/parse.rs:116`), so the links of the others aren't followed.
        let mut named = HashMap::new();
        let mut seen = HashSet::new();
        for &n in elements.iter().rev() {
            let shown = if budget::svg_name(n) == Some("use") { shown_text_parts(n, &mut seen, &mut shows) } else { vec![] };
            for n in shown.into_iter().chain([n]) {
                if let Some(id) = id(n) {
                    named.entry(id).or_insert(n);
                }
            }
        }
        let mut links = Links::default();
        for n in elements {
            let (Some(kind), Some(id), Some(at), Some(target)) = (kind(n), id(n), budget::link(n), budget::shown_id(n)) else { continue };
            // usvg stops at a link of an element to itself.
            if id == target || named.get(id) != Some(&n) {
                continue;
            }
            let filled = n.children().any(|c| budget::is_part(&c) && (kind != Kind::Gradient || c.tag_name().name() == "stop"));
            links.of.insert(id, Link { on: n, kind, target, at, filled });
            links.order.push(id);
        }
        links
    }

    /// The id the link of `id` leads to, when the element there has a link that usvg follows on.
    fn next(&self, id: &str) -> Option<&'a str> {
        let link = self.of.get(id)?;
        self.of.get(link.target).filter(|to| to.kind == link.kind).map(|_| link.target)
    }

    /// The ids on circles of links. From one of them usvg goes around once.
    fn on_circles(&self) -> HashSet<&'a str> {
        let mut circles = HashSet::new();
        // The ids come to, each with the id the walk that came to it started from.
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for &start in &self.order {
            let mut at = Some(start);
            while let Some(id) = at.filter(|id| !seen.contains_key(id)) {
                seen.insert(id, start);
                at = self.next(id);
            }
            // Back at an id of this walk: once around from it.
            let Some(entry) = at.filter(|id| seen.get(id) == Some(&start)) else { continue };
            let mut on = Some(entry);
            while let Some(id) = on.filter(|id| circles.insert(*id)) {
                on = self.next(id);
            }
        }
        circles
    }

    /// The links to leave out, so that usvg comes to an end from every element that `leads` picks: one of
    /// each circle that one of these leads into, with the attributes its element takes through it. Each
    /// link is followed once.
    fn closing(&self, leads: impl Fn(XNode) -> bool) -> Vec<Closing<'a, 'i>> {
        let circles = self.on_circles();
        let mut closing = vec![];
        let mut seen = HashSet::new();
        // Not from the circles themselves: one that nothing leads into stays, so each element of it
        // still takes what it lacks from the others.
        for &start in self.order.iter().filter(|id| !circles.contains(*id) && self.of.get(*id).is_some_and(|link| leads(link.on))) {
            let mut at = Some(start);
            while let Some(id) = at.filter(|id| !circles.contains(id) && seen.insert(*id)) {
                at = self.next(id);
            }
            // Once around the circle this leads into, unless it is open already.
            let mut circle = vec![];
            while let Some(id) = at.filter(|id| circles.contains(id) && seen.insert(*id)) {
                circle.extend(self.of.get(id));
                at = self.next(id);
            }
            // Each element of the circle still comes to its stops or content when the link that goes is
            // on an element that has them.
            let goes = circle.iter().rposition(|link| link.filled).unwrap_or(circle.len().saturating_sub(1));
            // The elements its link leads along: those after it, then those before it.
            let along = circle.iter().skip(goes + 1).chain(circle.iter().take(goes)).map(|link| link.on);
            closing.extend(circle.get(goes).map(|link| Closing { on: link.on, at: link.at, taken: taken(link.on, along) }));
        }
        closing
    }
}

/// A link to leave out.
struct Closing<'a, 'i> {
    /// The element it is on.
    on: XNode<'a, 'i>,
    at: roxmltree::Attribute<'a, 'i>,
    /// The attributes that element takes through it, with their values.
    taken: Vec<(&'static str, &'a str)>,
}

/// `root` and the elements in it that usvg keeps with their ids, in document order. It skips an element
/// it doesn't read, and a `<style>`, with all they hold. Of what a `<text>` holds it keeps only text
/// elements ([`is_text_part`]), and of a `<use>` only what it shows ([`shown_text_parts`]).
fn elements<'a, 'i>(root: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    // Each with whether it is a `<text>` or inside one.
    let mut todo: Vec<_> = Some(root).filter(budget::is_part).map(|n| (n, is_text(n))).into_iter().collect();
    std::iter::from_fn(move || {
        let (n, in_text) = todo.pop()?;
        let holds_none = if in_text { "tref" } else { "use" };
        if budget::svg_name(n) != Some(holds_none) {
            let kept = n.children().rev().filter(|c| budget::is_part(c) && (!in_text || is_text_part(*c)));
            todo.extend(kept.map(|c| (c, in_text || is_text(c))));
        }
        Some(n)
    })
}

fn is_text(n: XNode) -> bool {
    budget::svg_name(n) == Some("text")
}

/// Does usvg keep element `n`, which is inside a `<text>`? It reads a `<textPath>` only right in the
/// `<text>`, and nothing that a `<tref>` holds
/// (`parse_svg_text_element_impl`, `usvg-0.48.1/src/parser/svgtree/text.rs`).
fn is_text_part(n: XNode) -> bool {
    match n.tag_name().name() {
        "a" | "tspan" | "tref" => true,
        "textPath" => n.parent().is_some_and(is_text),
        _ => false,
    }
}

/// The elements usvg keeps with their ids of what `<use>` `u` shows, through other `<use>`s too: those
/// inside a `<text>`, the last first. The others are copied without (`ignore_ids` in
/// `usvg-0.48.1/src/parser/svgtree/parse.rs`). `shows` gives the element that a `<use>` shows. The
/// elements in `seen` are skipped and those looked at are added: when the last `<use>` is asked for
/// first, a copy further on has their ids already.
fn shown_text_parts<'a, 'i>(
    u: XNode<'a, 'i>,
    seen: &mut HashSet<roxmltree::NodeId>,
    shows: &mut impl FnMut(XNode<'a, 'i>) -> Option<XNode<'a, 'i>>,
) -> Vec<XNode<'a, 'i>> {
    let mut parts = vec![];
    let mut todo = vec![u];
    while let Some(n) = todo.pop() {
        if !seen.insert(n.id()) {
            continue;
        }
        match budget::svg_name(n) {
            Some("text") => {
                let inside: Vec<_> = elements(n).skip(1).collect();
                parts.extend(inside.into_iter().rev());
            }
            Some("use") => todo.extend(shows(n)),
            _ => todo.extend(n.children().filter(budget::is_part)),
        }
    }
    parts
}

/// The id of element `n`: usvg takes an `xml:id` for one too, and the first of several.
fn id<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    read_attributes(n).find(|a| a.name() == "id").map(|a| a.value()).filter(|id| !id.is_empty())
}

/// Leaves out a link of each circle in `xml` (the text `svg`) that one of the elements `lost` leads
/// into: those drawn whose links usvg would follow without end ([`super::circles::measure`]). The other
/// links stay, as a style sheet can select by them. `xml` has the ids that usvg reads: of an element
/// that gets another id later, the one it has now would count. True when links are left out, which
/// [`OPENED`] tells.
pub(super) fn open_circles(svg: &str, xml: &roxmltree::Document, lost: &[roxmltree::NodeId], edits: &mut Edits) -> bool {
    if lost.is_empty() {
        return false;
    }
    let lost: HashSet<_> = lost.iter().collect();
    let closing = closing(xml, |n| lost.contains(&n.id()));
    let opens = !closing.is_empty();
    leave_out(svg, closing, edits);
    opens
}

/// The warning for links left out: rules that select by them, or by the attributes written in their
/// place, can match other elements.
pub(super) const OPENED: &str = "links of gradients, patterns or filters that lead into a circle were left out: style rules can apply differently";

/// The links to leave out of `xml`, for the elements that `leads` picks.
fn closing<'a, 'i>(xml: &'a roxmltree::Document<'i>, leads: impl Fn(XNode) -> bool) -> Vec<Closing<'a, 'i>> {
    let closing = Links::read(xml, |_| None).closing(&leads);
    // The ids in what `<use>`s show can only end links, so they are looked up when there is a circle.
    if closing.is_empty() {
        return closing;
    }
    let uses = budget::Measure::new(xml);
    let shows = |u| match uses.shows(u) {
        budget::Shows::All(n) => Some(n).filter(budget::is_part),
        _ => None,
    };
    Links::read(xml, shows).closing(&leads)
}

/// Leaves out the links `closing` of `svg` and writes the attributes taken through them.
fn leave_out(svg: &str, closing: Vec<Closing>, edits: &mut Edits) {
    for Closing { on, at, taken } in closing {
        let quote = quote(svg, at).unwrap_or("\"");
        for (name, value) in taken {
            edits.insert(tag_name_end(svg, on), format!(" {name}={quote}{}{quote}", crate::xml_escape(value)));
        }
        // An empty `href` still wins over an `xlink:href` beside it, which usvg doesn't read then.
        edits.set_value(at, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#)
    }

    /// `body` with a link of each circle that something leads into left out.
    fn opened(body: &str) -> String {
        let svg = svg(body);
        let mut edits = Edits::default();
        leave_out(&svg, closing(&roxmltree::Document::parse(&svg).unwrap(), |_| true), &mut edits);
        edits.apply(&svg).into_owned()
    }

    #[test]
    fn a_circle_of_links_that_something_links_into_is_opened() {
        for tag in ["linearGradient", "radialGradient", "pattern", "filter"] {
            // Whichever of them is written first, the link back to where the circle is entered goes.
            let parts = |back: &str| {
                [format!("<{tag} id='a' href='#b'/>"), format!("<{tag} id='b' xlink:href=' #c '/>"), format!("<{tag} id='c' href='{back}'/>")]
            };
            let (before, after) = (parts("#b"), parts(""));
            for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
                let body = |parts: &[String; 3]| order.map(|i| parts[i].as_str()).concat();
                assert_eq!(opened(&body(&before)), svg(&body(&after)), "{tag} {order:?}");
            }
        }
        // The two kinds of gradient link to each other.
        let mixed = "<linearGradient id='a' href='#b'/><radialGradient id='b' href='#c'/><linearGradient id='c' href='#b'/>";
        assert_eq!(opened(mixed), svg(&mixed.replace("id='c' href='#b'", "id='c' href=''")));
        // The plain `href` is the one followed.
        let both = "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><pattern id='c' xlink:href='#d' href='#b'/><pattern id='d'/>";
        assert_eq!(opened(both), svg(&both.replace("xlink:href='#d' href='#b'", "xlink:href='#d' href=''")));
        // An `xml:id` is an id.
        let xml_id = "<filter id='a' href='#b'/><filter xml:id='b' href='#c'/><filter id='c' href='#b'/>";
        assert_eq!(opened(xml_id), svg(&xml_id.replace("id='c' href='#b'", "id='c' href=''")));
    }

    /// The link left out is one of an element with stops or content: the others still come to them.
    #[test]
    fn a_circle_opens_after_its_stops_or_content() {
        for (tag, content) in [("linearGradient", "<stop/>"), ("pattern", "<rect/>"), ("filter", "<feBlend/>")] {
            // `d` leads into the circle too, and comes to `b` through `c`.
            let body = |b: &str| {
                format!("<{tag} id='a' href='#b'/><{tag} id='b' href='{b}'>{content}</{tag}><{tag} id='c' href='#b'/><{tag} id='d' href='#c'/>")
            };
            assert_eq!(opened(&body("#c")), svg(&body("")));
        }
        // usvg makes no stops or content of a `<title>` or a `<style>`.
        for tag in ["linearGradient", "pattern"] {
            let body = |c: &str| format!("<{tag} id='a' href='#b'/><{tag} id='b' href='#c'><title/><style/></{tag}><{tag} id='c' href='{c}'/>");
            assert_eq!(opened(&body("#b")), svg(&body("")));
        }
    }

    /// The element whose link goes gets what it took through that link: of each attribute it lacks, the
    /// first one along the links.
    #[test]
    fn an_opened_circle_keeps_the_attributes_taken_through_it() {
        let body = |taken: &str, b: &str| {
            format!(
                "<pattern id='a' href='#b'/><pattern{taken} id='b' href='{b}' width='1'><rect/></pattern>\
                 <pattern id='c' href='#d' xlink:height='2' width='9' patternTransform='scale(2)'/><pattern id='d' href='#b' height='9' x='3'/>"
            )
        };
        assert_eq!(opened(&body("", "#c")), svg(&body(" height='2' x='3'", "")));
        // Lengths come from the same kind of gradient only, up to one of the other kind.
        let body = |taken: &str, b: &str| {
            format!(
                "<linearGradient id='a' href='#b'/><linearGradient{taken} id='b' href='{b}'><stop/></linearGradient><linearGradient id='c' href='#d' x1='1'/>\
                 <radialGradient id='d' href='#e' r='5' spreadMethod='reflect'/><linearGradient id='e' href='#b' x2='7' gradientUnits='userSpaceOnUse'/>"
            )
        };
        assert_eq!(opened(&body("", "#c")), svg(&body(" x1='1' spreadMethod='reflect' gradientUnits='userSpaceOnUse'", "")));
        // The value can't end the attribute, whichever quotes the tag is written with.
        let quoted = r##"<filter id="a" href="#b"/><filter id="b" href="#c"><feBlend/></filter><filter id="c" href="#b" x='"'/>"##;
        assert_eq!(opened(quoted), svg(&quoted.replace(r##"id="b" href="#c""##, r#"x="&quot;" id="b" href="""#)));
    }

    /// What several `<use>`s show is looked through once, from the last `<use>` on.
    #[test]
    fn what_many_uses_show_is_looked_through_once() {
        let svg = svg("<g id='g'><text><tspan id='x'/><tspan id='y'/></text><text><tspan id='z'/></text></g><use href='#g'/><use href='#g'/>");
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let group = xml.descendants().find(|n| n.attribute("id") == Some("g"));
        let (mut seen, mut asked) = (HashSet::new(), 0);
        let uses = xml.descendants().filter(|n| n.has_tag_name("use"));
        let shown: Vec<Vec<_>> = uses
            .map(|u| {
                let parts = shown_text_parts(u, &mut seen, &mut |_| {
                    asked += 1;
                    group
                });
                parts.into_iter().filter_map(id).collect()
            })
            .collect();
        assert_eq!((shown, asked), (vec![vec!["z", "y", "x"], vec![]], 2));
    }

    #[test]
    fn links_usvg_leaves_stay() {
        for body in [
            // A circle nothing links into, and an element that links to itself, linked to as well.
            "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><pattern id='c' href='#a'/>",
            "<filter id='a' href='#b'/><filter id='b' href='#b'/>",
            // An id given twice, beside a circle nothing links into.
            "<pattern id='d' href='#t'/><pattern id='d' href='#t'/><filter id='b' href='#c'/><filter id='c' href='#b'/>",
            // Chains, two of them meeting, and a link to nothing.
            "<linearGradient id='a' href='#c'/><linearGradient id='b' href='#c'/><linearGradient id='c' href='#d'/><linearGradient id='d'/>",
            "<filter id='a' href='#b'/><filter id='b' href='#none'/>",
            // Through another kind, where usvg stops, and elements whose links aren't followed on.
            "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><linearGradient id='c' href='#b'/>",
            "<use id='a' href='#b'/><use id='b' href='#c'/><use id='c' href='#b'/>",
        ] {
            assert_eq!(opened(body), svg(body));
        }
    }

    /// A link into a circle counts only when usvg keeps the element it is on.
    #[test]
    fn links_of_elements_usvg_skips_open_no_circle() {
        let held = |holder: &str, c: &str| {
            let tag = holder.split(' ').next().unwrap();
            format!("<{holder}><g><filter id='a' href='#b'/></g></{tag}><filter id='b' href='#c'/><filter id='c' href='{c}'/>")
        };
        for holder in ["q:ignored xmlns:q='urn:test'", "foreignObject", "metadata", "style", "text", "use"] {
            let body = held(holder, "#b");
            assert_eq!(opened(&body), svg(&body), "{holder}");
        }
        for holder in ["g", "defs", "a", "symbol", "svg", "tspan"] {
            assert_eq!(opened(&held(holder, "#b")), svg(&held(holder, "")), "{holder}");
        }
    }

    /// usvg takes the first id of an element, so an `xml:id` after an `id` gives it no second link.
    #[test]
    fn an_element_has_one_id() {
        for body in [
            // The same id written twice on an element of a circle nothing links into.
            "<pattern id='b' xml:id='b' href='#c'/><pattern id='c' href='#b'/>",
            // `a` links to an id nothing has.
            "<pattern id='a' href='#x'/><pattern id='b' xml:id='x' href='#c'/><pattern id='c' href='#b'/>",
            "<pattern id='a' href='#x'/><pattern xml:id='b' id='x' href='#c'/><pattern id='c' href='#b'/>",
        ] {
            assert_eq!(opened(body), svg(body));
        }
    }

    /// An id refers to the last element that has it: only that one's link counts.
    #[test]
    fn an_id_given_twice_has_the_last_link() {
        let body = "<pattern id='a' href='#b'/><pattern id='b' href='#a'/><pattern id='b' href='#c'/><pattern id='c' href='#b'/>";
        assert_eq!(opened(body), svg(&body.replace("id='c' href='#b'", "id='c' href=''")));
        for last in [
            "<filter id='x' href='#q'/><filter id='q'/>",
            "<filter id='x'/>",
            // An element of another kind, where usvg stops.
            "<pattern id='x' href='#y'/>",
            "<rect id='x'/>",
            "<rect q:id='' xml:id='x' xmlns:q='urn:test'/>",
            "<text id='x'/>",
            "<use id='x'/>",
            // What usvg keeps of a `<text>`, with the ids.
            "<text><tspan id='x'/></text>",
            "<text><tref xml:id='x'/></text>",
            "<text><textPath id='x'/></text>",
            "<text><a><tspan><tspan id='x'/></tspan></a></text>",
        ] {
            let body = format!("<filter id='a' href='#y'/><filter id='x' href='#y'/><filter id='y' href='#x'/>{last}");
            assert_eq!(opened(&body), svg(&body), "{last}");
        }
        let body = |x: &str, last: &str| format!("<filter id='a' href='#y'/><filter id='x' href='{x}'/><filter id='y' href='#x'/>{last}");
        // An element that usvg skips doesn't have the id at all.
        for skipped in [
            "<foreignObject id='x'/>",
            "<use><rect id='x'/></use>",
            "<text><rect id='x'/></text>",
            "<text><g><tspan id='x'/></g></text>",
            "<text><tspan><textPath id='x'/></tspan></text>",
            "<text><tref><tspan id='x'/></tref></text>",
            // An id that another one before it takes the place of, as one that import makes up does.
            "<rect id='made-up' xml:id='x'/>",
        ] {
            assert_eq!(opened(&body("#y", skipped)), svg(&body("", skipped)), "{skipped}");
        }
    }

    /// The copy a `<use>` makes comes after the filters, so an id it keeps ends the links to it. usvg
    /// keeps those inside a `<text>`.
    #[test]
    fn an_id_in_a_text_that_a_use_shows_ends_the_links() {
        let body = |shown: &str, x: &str, id: &str| {
            format!("<defs>{shown}</defs><filter id='a' href='#y'/><filter id='x' href='{x}'/><filter id='y' href='#x'/><use href='#{id}'/>")
        };
        let text = "<text id='t'><tspan id='x'/></text>";
        for (shown, id) in [
            (text.to_string(), "t"),
            (format!("<g id='g'><g>{text}</g></g>"), "g"),
            // Through another `<use>`.
            (format!("<symbol id='s'><use href='#t'/></symbol>{text}"), "s"),
        ] {
            assert_eq!(opened(&body(&shown, "#y", id)), svg(&body(&shown, "#y", id)), "{shown}");
        }
        for (shown, id) in [
            ("<g id='t'><rect id='x'/></g>", "t"),
            ("<g id='t'><text id='x'/></g>", "t"),
            ("<text id='t'><rect id='x'/></text>", "t"),
            // usvg shows nothing with a `<use>` of an element that holds one of itself.
            ("<g id='t'><text><tspan id='x'/></text><use href='#t'/></g>", "t"),
            (text, "none"),
        ] {
            assert_eq!(opened(&body(shown, "#y", id)), svg(&body(shown, "", id)), "{shown}");
        }
    }

    #[test]
    fn many_links_into_one_long_circle_open_it_once() {
        let n = 20_000;
        let circle: String = (0..n).map(|i| format!("<filter id='c{i}' href='#c{}'/>", (i + 1) % n)).collect();
        let into: String = (0..n).map(|i| format!("<filter id='i{i}' href='#c{i}'/>")).collect();
        assert_eq!(opened(&(circle + &into)).matches("href=''").count(), 1);
        // Beside as many `<use>`s of one `<use>`, whose text has no id of the circle.
        let uses = "<use href='#u'/>".repeat(n);
        let body = |c: &str| {
            let circle = format!("<filter id='a' href='#b'/><filter id='b' href='#c'/><filter id='c' href='{c}'/>");
            format!("{circle}<text id='t'><tspan id='s'/></text><use id='u' href='#t'/>{uses}")
        };
        assert_eq!(opened(&body("#b")), svg(&body("")));
    }
}
