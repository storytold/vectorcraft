//! Top-level layers that paint nothing. usvg leaves out a group whose clip path holds nothing, and one
//! whose filter is measured against a box that nothing in the group gives. Such layers get what keeps
//! them in usvg's tree and shows nothing either. Import makes an empty layer of each.

use super::shown_links::DEPTH;
use super::{
    Edits, Found, HashMap, HashSet, OBJECTS, OWN_LOOK, XNode, css, end_of_root, id_styles, is_drawn, is_holder, prefix_of, roxmltree,
    rules_reach_styles,
};
use crate::import::{depth::by_id, layers::marked_layer};

/// The declarations of a shape that paints nothing.
const UNPAINTED: &str = "fill:none;stroke:none;marker-start:none;marker-mid:none;marker-end:none";

/// The clip paths of `xml` that hold no shape, or that one of those clips, by id. Export writes one for
/// a layer whose clipping path has no outline.
pub(super) fn empty_clip_paths<'a>(markers: &str, xml: &'a roxmltree::Document) -> HashSet<&'a str> {
    if !markers.contains("clipPath") {
        return HashSet::new();
    }
    let css = css::Styles::new(xml);
    let mut empty: HashSet<&'a str> = HashSet::new();
    // The empty ones that link to no clip path, and the clip path on each of those with a shape.
    let mut ends: HashSet<&'a str> = HashSet::new();
    let mut clipped: HashMap<&'a str, String> = HashMap::new();
    for (id, n) in by_id(xml).into_iter().filter(|(_, n)| n.tag_name().name() == "clipPath") {
        if n.children().any(|shape| is_clip_shape(shape, &css)) {
            if let Some(clip) = clip_of(n, &css) {
                clipped.insert(id, clip);
            }
        } else {
            empty.insert(id);
            // usvg cuts the links of clip paths that link to each other.
            if n.descendants().all(|inner| clip_of(inner, &css).is_none()) {
                ends.insert(id);
            }
        }
    }
    let mut clips: HashMap<&str, Vec<&'a str>> = HashMap::new();
    for (id, clip) in &clipped {
        clips.entry(clip.as_str()).or_default().push(*id);
    }
    let mut todo: Vec<&str> = ends.into_iter().collect();
    while let Some(clip) = todo.pop() {
        for id in clips.remove(clip).into_iter().flatten() {
            if empty.insert(id) {
                todo.push(id);
            }
        }
    }
    empty
}

/// The id that the `clip-path` of `n` links to.
fn clip_of(n: XNode, css: &css::Styles) -> Option<String> {
    css.own_as(n, "clip-path", |v| svgtypes::FuncIRI::from_str(v).ok().map(|iri| iri.0.to_string()))
}

/// Does `n`, in a clip path, give it a shape? usvg reads no groups there, and no lines or images.
fn is_clip_shape(n: XNode, css: &css::Styles) -> bool {
    is_shape(n) && !matches!(n.tag_name().name(), "g" | "a" | "line" | "image") && css.display_in_usvg(n) != "none"
}

/// Is `n` an object that can have a size? Paths without a segment, polygons and polylines without two
/// points, and rectangles, circles and ellipses without a size above zero have none.
fn is_shape(n: XNode) -> bool {
    let is_line = |segment: svgtypes::PathSegment| !matches!(segment, svgtypes::PathSegment::MoveTo { .. } | svgtypes::PathSegment::ClosePath { .. });
    let draws = |d: &str| svgtypes::PathParser::from(d).map_while(Result::ok).any(is_line);
    let length = |name: &str| n.attribute(name).and_then(|v| v.trim().parse::<svgtypes::Length>().ok()).map(|l| l.number);
    let has_size = |name: &str| length(name).is_some_and(|l| l > 0.0);
    is_drawn(n)
        && match n.tag_name().name() {
            "path" => n.attribute("d").is_some_and(draws),
            "polygon" | "polyline" => n.attribute("points").is_some_and(|points| svgtypes::PointsParser::from(points).nth(1).is_some()),
            "rect" => has_size("width") && has_size("height"),
            "circle" => has_size("r"),
            // A radius that is missing or negative is as long as the other one.
            "ellipse" => match (length("rx").filter(|r| *r >= 0.0), length("ry").filter(|r| *r >= 0.0)) {
                (Some(rx), Some(ry)) => rx > 0.0 && ry > 0.0,
                (one, other) => one.or(other).is_some_and(|r| r > 0.0),
            },
            name => OBJECTS.contains(&name),
        }
}

/// Keep the top-level layers clipped by one of `clips` ([`empty_clip_paths`]), and the marked ones
/// without art in a filter. They stay left out where style rules would keep these edits from them.
/// `room` is how many more levels the SVG may nest. Returns how many of them the edits can take.
pub(super) fn keep(
    svg: &str,
    markers: &str,
    xml: &roxmltree::Document,
    clips: &HashSet<&str>,
    edits: &mut Edits,
    found: &mut Found,
    room: usize,
) -> usize {
    let filters = markers.contains("filter") && !found.sublayers.is_empty();
    if clips.is_empty() && !filters || room < DEPTH || !has_own_size(xml.root_element()) {
        return 0;
    }
    let css = css::Styles::new(xml);
    let clipped_away =
        |g: XNode| css.own_as(g, "clip-path", |v| svgtypes::FuncIRI::from_str(v).ok().map(|iri| clips.contains(iri.0))).unwrap_or_default();
    let layers = top_layers(xml, &css, edits, found, &clipped_away);
    let clipped: Vec<XNode> = layers.iter().map(|(g, _)| *g).filter(|g| clipped_away(*g)).collect();
    let filtered: Vec<XNode> = layers.iter().filter(|(g, around)| *around == Around::Filter && !has_art(*g)).map(|(g, _)| *g).collect();
    if clipped.is_empty() && filtered.is_empty() {
        return 0;
    }
    let moves_rules = rules_reach_styles(xml);
    let Some((end, q)) = end_of_root(svg, xml).filter(|_| !moves_rules || id_styles::can_preserve(svg, xml)) else { return 0 };
    found.moves_rules |= moves_rules;
    if !clipped.is_empty() {
        let (id, defs) = clip_away(svg, xml, &clipped, &q, edits);
        found.empty_layer_clip = Some(id);
        edits.insert(end, defs);
    }
    for g in filtered {
        let q = prefix_of(svg, g);
        edits.append_in(svg, g, &format!("<{q}path d=\"M0 0h1v1z\" style=\"{OWN_LOOK};{UNPAINTED}\"/>"));
    }
    DEPTH
}

/// Does `g` hold art that can have a size, outside definitions?
fn has_art(g: XNode) -> bool {
    g.children().any(|n| if is_holder(n) { has_art(n) } else { is_shape(n) })
}

/// Give `layers` a clip path whose shape is clipped away. Returns its id and elements with prefix `q`.
fn clip_away(svg: &str, xml: &roxmltree::Document, layers: &[XNode], q: &str, edits: &mut Edits) -> (String, String) {
    let (nothing, away) = (edits.made_up(xml), edits.made_up(xml));
    for g in layers {
        edits.replaced.insert((g.id(), "clip-path"));
        edits.style(svg, *g, &format!("clip-path:url(#{nothing})"));
    }
    let clip = |id: &str, at: &str, look: &str| {
        format!("<{q}clipPath id=\"{id}\" style=\"{OWN_LOOK}\"><{q}path d=\"M{at} {at}h1v1z\" style=\"{OWN_LOOK}{look}\"/></{q}clipPath>")
    };
    let defs = clip(&nothing, "0", &format!(";clip-path:url(#{away})")) + &clip(&away, "8", "");
    (nothing, defs)
}

/// Does root element `root` give its size without the art? usvg measures the art of one that does not.
fn has_own_size(root: XNode) -> bool {
    let is_length = |name: &str| root.attribute(name).is_some_and(|v| !v.trim_end().ends_with('%'));
    root.has_attribute("viewBox") || is_length("width") && is_length("height")
}

/// What the unnamed groups around a layer add to it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Nothing,
    Mask,
    Filter,
}

/// An element whose groups can be layers.
#[derive(Clone, Copy)]
struct Open {
    /// What is around those groups.
    around: Around,
    /// Does it hold a single object?
    holds_one: bool,
}

/// By element.
type Opened = HashMap<roxmltree::NodeId, Open>;

/// The `<g>` elements that import can read as top-level layers
/// ([`reads_as_layer`](crate::import::Importer::reads_as_layer)) if they are there, each with what is around
/// it: marked ones, and ones with an id that only hold or clip their art. Those written in an XML entity
/// are not among them, as edits there could end the entity's quoted value. Nor are those beside art that
/// makes import read no layers there ([`layer_places`]).
fn top_layers<'a, 'input>(
    xml: &'a roxmltree::Document<'input>,
    css: &css::Styles,
    edits: &Edits,
    found: &Found,
    clipped_away: &dyn Fn(XNode) -> bool,
) -> Vec<(XNode<'a, 'input>, Around)> {
    let has = |n: XNode, name: &str, plain: &str| css.own_as(n, name, |v| (v.trim() != plain).then_some(())).is_some();
    let root = xml.root_element();
    let mut open: Opened = HashMap::from([(root.id(), Open { around: Around::Nothing, holds_one: false })]);
    let mut layers = vec![];
    // The layers with a look that loose art must stay out of.
    let mut composited = HashSet::new();
    for g in xml.descendants().filter(|n| is_drawn(*n) && matches!(n.tag_name().name(), "g" | "switch")) {
        let Some(around) = g.parent_element().and_then(|p| open.get(&p.id())).map(|p| p.around) else { continue };
        let (masked, filtered) = (has(g, "mask", "none"), has(g, "filter", "none"));
        let (fades, blends) = (has(g, "opacity", "1"), has(g, "mix-blend-mode", "normal"));
        // A look that import can't put together with that of the groups around it.
        if blends && around != Around::Nothing || fades && around == Around::Filter {
            continue;
        }
        let is_marked = marked_layer(g);
        if is_marked || g.attribute("id").is_some_and(|id| !id.is_empty()) {
            let plain = !masked && !fades && !blends;
            let reads = if is_marked { !masked || around == Around::Nothing } else { plain && around == Around::Nothing };
            if reads && !filtered && g.tag_name().name() == "g" && g.range().start > root.range().start {
                layers.push((g, around));
                if !plain || around != Around::Nothing {
                    composited.insert(g.id());
                }
            }
            continue;
        }
        if stays(g, css, edits, found) {
            continue;
        }
        // Export writes a hidden shape beside a masked object that holds a shadow.
        let mut members = g.children().filter(|n| {
            let name = n.tag_name().name();
            is_drawn(*n)
                && (OBJECTS.contains(&name) || matches!(name, "svg" | "switch"))
                && (is_holder(*n) || n.attribute("visibility") != Some("hidden"))
        });
        let holds_one = members.nth(1).is_none();
        let inside = match (masked, filtered) {
            _ if has(g, "clip-path", "none") => None,
            (false, false) => (!fades && !blends && (holds_one || around == Around::Nothing)).then_some(around),
            (true, false) => (holds_one && !fades && around == Around::Nothing).then_some(Around::Mask),
            (false, true) => holds_one.then_some(Around::Filter),
            (true, true) => None,
        };
        open.extend(inside.map(|around| (g.id(), Open { around, holds_one })));
    }
    let tops = layers.iter().flat_map(|(g, around)| read_from(*g, *around, &open)).map(|n| n.id()).collect();
    let places = layer_places(xml, css, &open, &tops, clipped_away);
    let has_loose = xml.descendants().any(|n| is_loose(n, &open));
    layers.retain(|(g, around)| {
        let place = read_from(*g, *around, &open).last().and_then(|n| n.parent_element());
        place.is_some_and(|p| places.contains(&p.id())) && !(has_loose && composited.contains(&g.id()))
    });
    layers
}

/// Does unnamed group `g` stay a group in import, whatever it holds, for being hidden or for what else
/// the file says about it?
fn stays(g: XNode, css: &css::Styles, edits: &Edits, found: &Found) -> bool {
    let has_notes = |id: &String| found.data.contains_key(id) || found.events.contains_key(id) || found.foreign.contains_key(id);
    css.display_in_usvg(g) == "none" || g.has_attribute(crate::export::KNOCKOUT) || edits.ids.get(&g.id()).is_some_and(has_notes)
}

/// Layer `g`, then the groups in `open` around it that import reads it from: those that hold nothing
/// else, when they add a mask or a filter to it.
fn read_from<'a, 'input>(g: XNode<'a, 'input>, around: Around, open: &Opened) -> impl Iterator<Item = XNode<'a, 'input>> {
    let holds_one = |n: &XNode| open.get(&n.id()).is_some_and(|o| o.holds_one);
    std::iter::successors(Some(g), move |n| n.parent_element().filter(|p| around != Around::Nothing && holds_one(p)))
}

/// A place in usvg's tree where import looks for layers.
struct Place {
    /// The index of the place around it.
    outer: Option<usize>,
    /// How many objects it has.
    objects: usize,
    /// Is one of them neither a layer nor something that joins one? Import then reads no layers there.
    is_mixed: bool,
}

/// The elements in `open` in which import reads layers: those that hold only layers (`tops`) and what
/// joins one, with nothing beside the groups around them. usvg puts what a plain `<switch>` holds in the
/// place of the `<switch>`, and leaves out what is `clipped_away`.
fn layer_places(
    xml: &roxmltree::Document,
    css: &css::Styles,
    open: &Opened,
    tops: &HashSet<roxmltree::NodeId>,
    clipped_away: &dyn Fn(XNode) -> bool,
) -> HashSet<roxmltree::NodeId> {
    let is_plain = |n: XNode, name: &str, plain: &str| css.own_as(n, name, |v| (v.trim() != plain).then_some(())).is_none();
    let mut places = vec![Place { outer: None, objects: 0, is_mixed: false }];
    let mut place_of = HashMap::from([(xml.root_element().id(), 0)]);
    for n in xml.descendants().filter(|n| is_drawn(*n)) {
        let Some(outer) = n.parent_element().and_then(|p| place_of.get(&p.id()).copied()) else { continue };
        let name = n.tag_name().name();
        let holds_layers = open.get(&n.id()).is_some_and(|o| o.around == Around::Nothing);
        if holds_layers && name == "switch" && is_plain(n, "transform", "none") && is_plain(n, "isolation", "auto") {
            place_of.insert(n.id(), outer);
            continue;
        }
        let is_wrapper = matches!(name, "svg" | "switch");
        let is_top = tops.contains(&n.id());
        if !is_wrapper && !is_shape(n) || !is_top && clipped_away(n) {
            continue;
        }
        let joins = matches!(name, "text" | "flowRoot") || is_wrapper && css.display_in_usvg(n) == "none";
        if let Some(place) = places.get_mut(outer) {
            place.objects += 1;
            place.is_mixed |= !is_top && !joins;
        }
        if holds_layers {
            place_of.insert(n.id(), places.len());
            places.push(Place { outer: Some(outer), objects: 0, is_mixed: false });
        }
    }
    // Import goes on into a group only where it is alone. A place comes after the one around it.
    let mut reached: Vec<bool> = Vec::with_capacity(places.len());
    for place in &places {
        let is_reached = place.outer.is_none_or(|outer| reached.get(outer) == Some(&true) && places.get(outer).is_some_and(|p| p.objects == 1));
        reached.push(is_reached);
    }
    let reads = |place: usize| reached.get(place) == Some(&true) && places.get(place).is_some_and(|p| !p.is_mixed);
    place_of.into_iter().filter(|(_, place)| reads(*place)).map(|(id, _)| id).collect()
}

/// Is `n` art beside the layers in the elements `open` that import adds to one of them? With such art
/// beside a layer with opacity, a blend mode, a mask or a filter, import makes one layer of all art.
fn is_loose(n: XNode, open: &Opened) -> bool {
    is_drawn(n)
        && matches!(n.tag_name().name(), "text" | "flowRoot" | "svg" | "switch")
        && !open.contains_key(&n.id())
        && n.parent_element().is_some_and(|p| open.contains_key(&p.id()))
}
