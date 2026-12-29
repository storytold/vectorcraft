//! Top-level layers that paint nothing. usvg leaves out a group whose clip path holds nothing, and one
//! whose filter is measured against a box that nothing in the group gives. Such layers get what keeps
//! them in usvg's tree and shows nothing either. Import makes an empty layer of each.

use super::shown_links::DEPTH;
use super::{
    Edits, Found, HashMap, HashSet, OBJECTS, OWN_LOOK, XNode, css, end_of_root, id_styles, is_drawn, is_holder, prefix_of, roxmltree,
    rules_reach_styles,
};
use crate::import::layers::marked_layer;

/// The declarations of a shape that paints nothing.
const UNPAINTED: &str = "fill:none;stroke:none;marker-start:none;marker-mid:none;marker-end:none";

/// The clip paths of `xml` that hold no shape, by id. Export writes one for a layer whose clipping path
/// has no outline.
pub(super) fn empty_clip_paths<'a>(markers: &str, xml: &'a roxmltree::Document) -> HashSet<&'a str> {
    if !markers.contains("clipPath") {
        return HashSet::new();
    }
    let clips = xml.descendants().filter(|n| is_drawn(*n) && n.tag_name().name() == "clipPath");
    clips.filter(|clip| !clip.children().any(is_shape)).filter_map(|clip| clip.attribute("id")).collect()
}

/// Is `n` an object that can have a size? Paths without a segment, and rectangles and circles with a
/// size of zero or less, have none.
fn is_shape(n: XNode) -> bool {
    let is_line = |segment: svgtypes::PathSegment| !matches!(segment, svgtypes::PathSegment::MoveTo { .. } | svgtypes::PathSegment::ClosePath { .. });
    let draws = |d: &str| svgtypes::PathParser::from(d).map_while(Result::ok).any(is_line);
    let has_size = |name: &str| n.attribute(name).and_then(|v| v.trim().parse::<svgtypes::Length>().ok()).is_none_or(|l| l.number > 0.0);
    is_drawn(n)
        && match n.tag_name().name() {
            "path" => n.attribute("d").is_some_and(draws),
            "rect" => has_size("width") && has_size("height"),
            "circle" => has_size("r"),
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
    let layers = top_layers(xml, &css);
    let clipped_away =
        |g: XNode| css.own_as(g, "clip-path", |v| svgtypes::FuncIRI::from_str(v).ok().map(|iri| clips.contains(iri.0))).unwrap_or_default();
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

/// The `<g>` elements that import can read as top-level layers
/// ([`reads_as_layer`](crate::import::Importer::reads_as_layer)) if they are there, each with what is around
/// it: marked ones, and ones with an id that only hold or clip their art. Those written in an XML entity
/// are not among them, as edits there could end the entity's quoted value.
fn top_layers<'a, 'input>(xml: &'a roxmltree::Document<'input>, css: &css::Styles) -> Vec<(XNode<'a, 'input>, Around)> {
    let has = |n: XNode, name: &str, plain: &str| css.own_as(n, name, |v| (v.trim() != plain).then_some(())).is_some();
    // The elements whose groups can be layers, with what is around those.
    let root = xml.root_element();
    let mut open = HashMap::from([(root.id(), Around::Nothing)]);
    let mut layers = vec![];
    // The layers with a look that loose art must stay out of.
    let mut composited = HashSet::new();
    for g in xml.descendants().filter(|n| is_drawn(*n) && matches!(n.tag_name().name(), "g" | "switch")) {
        let Some(around) = g.parent_element().and_then(|p| open.get(&p.id()).copied()) else { continue };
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
        // Export writes a hidden shape beside a masked object that holds a shadow.
        let mut members = g.children().filter(|n| {
            let name = n.tag_name().name();
            is_drawn(*n) && (OBJECTS.contains(&name) || matches!(name, "svg" | "switch")) && n.attribute("visibility") != Some("hidden")
        });
        let holds_one = members.nth(1).is_none();
        let inside = match (masked, filtered) {
            _ if has(g, "clip-path", "none") => None,
            (false, false) => (!fades && !blends && (holds_one || around == Around::Nothing)).then_some(around),
            (true, false) => (holds_one && !fades && around == Around::Nothing).then_some(Around::Mask),
            (false, true) => holds_one.then_some(Around::Filter),
            (true, true) => None,
        };
        open.extend(inside.map(|inside| (g.id(), inside)));
    }
    if xml.descendants().any(|n| is_loose(n, &open)) {
        layers.retain(|(g, _)| !composited.contains(&g.id()));
    }
    layers
}

/// Is `n` art beside the layers in the elements `open` that import adds to one of them? With such art
/// beside a layer with opacity, a blend mode, a mask or a filter, import makes one layer of all art.
fn is_loose(n: XNode, open: &HashMap<roxmltree::NodeId, Around>) -> bool {
    is_drawn(n)
        && matches!(n.tag_name().name(), "text" | "flowRoot" | "svg" | "switch")
        && !open.contains_key(&n.id())
        && n.parent_element().is_some_and(|p| open.contains_key(&p.id()))
}
