//! Top-level layers that paint nothing. usvg leaves out a group whose clip path holds nothing, and one
//! whose filter is measured against a box that nothing in the group gives. Such layers get what keeps
//! them in usvg's tree and shows nothing either. Import makes an empty layer of each.

use super::shown_links::DEPTH;
use super::{
    Edits, Found, HashMap, HashSet, OBJECTS, OWN_LOOK, XNode, css, css_transform, end_of_root, id_styles, is_drawn, is_holder, prefix_of, roxmltree,
    rules_reach_styles,
};
use crate::import::{
    budget::{first_ids, is_part, link_target, svg_name},
    circles::outside::switch_child,
    depth::by_id,
    foreign_object::usvg_reads,
    layers::marked_layer,
    text::uses_of_texts,
};
use craft_svg::tree::usvg;

/// The declarations of a shape that paints nothing.
const UNPAINTED: &str = "fill:none;stroke:none;marker-start:none;marker-mid:none;marker-end:none;filter:none";

/// The clip paths of an SVG that show nothing, by id. Export writes one for a layer whose clipping path
/// has no outline.
#[derive(Default)]
pub(super) struct EmptyClips<'a> {
    /// All of them.
    empty: HashSet<&'a str>,
    /// Those whose art usvg leaves out. Art that another one clips stays in its tree.
    left_out: HashSet<&'a str>,
}

impl EmptyClips<'_> {
    pub(super) fn is_empty(&self) -> bool {
        self.empty.is_empty()
    }
}

/// The clip paths of `xml` that show nothing: they hold no shape, an empty one clips them or each of
/// their shapes, or a transform scales them or each of their shapes to nothing.
pub(super) fn empty_clip_paths<'a>(markers: &str, xml: &'a roxmltree::Document) -> EmptyClips<'a> {
    let mut clips = EmptyClips::default();
    if !markers.contains("clipPath") {
        return clips;
    }
    let named = by_id(xml);
    let reader = ClipReader::new(xml, &named);
    for (id, n) in named.iter().filter(|(_, n)| n.tag_name().name() == "clipPath") {
        let look = reader.look(*n);
        if look < Look::Shows {
            clips.empty.insert(*id);
        }
        if look == Look::LeftOut {
            clips.left_out.insert(*id);
        }
    }
    clips
}

/// What usvg makes of an element in a clip path, or of the clip path.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Look {
    /// It leaves the element out, and what the clip path clips.
    LeftOut,
    /// A group that shows nothing.
    Nothing,
    Shows,
}

/// What an element links to.
struct Links<'a, 'i> {
    /// By its `clip-path`.
    clip: Option<XNode<'a, 'i>>,
    /// The element that a `<use>` shows.
    shown: Option<XNode<'a, 'i>>,
}

/// Reads what the clip paths of an SVG show.
struct ClipReader<'a, 'i> {
    css: css::Styles,
    /// Of each element in a clip path, and of those they lead to.
    links: HashMap<roxmltree::NodeId, Links<'a, 'i>>,
    /// Of each of those that leads into no circle of links. usvg cuts a link of a circle, so what links to
    /// an element without a look takes it as showing something. usvg reads no group in a clip path, so the
    /// links in one make no circle ([`is_read_in_clip`]). A clip path that holds no shape is empty in a
    /// circle too.
    looks: HashMap<roxmltree::NodeId, Look>,
}

impl<'a, 'i> ClipReader<'a, 'i> {
    /// `named` holds the elements that a `clip-path` finds by their ids ([`by_id`]). Each element is
    /// looked at once, after all that it holds and links to.
    fn new(xml: &'a roxmltree::Document<'i>, named: &HashMap<&'a str, XNode<'a, 'i>>) -> Self {
        let mut reader = ClipReader { css: css::Styles::new(xml), links: HashMap::new(), looks: HashMap::new() };
        let ids = first_ids(xml);
        // How many elements each one waits for, and the ones that wait for each.
        let mut waits: HashMap<roxmltree::NodeId, usize> = HashMap::new();
        let mut waiting: HashMap<roxmltree::NodeId, Vec<XNode>> = HashMap::new();
        let mut ready = vec![];
        let mut todo: Vec<XNode> = named.values().copied().filter(|n| n.tag_name().name() == "clipPath").collect();
        while let Some(n) = todo.pop() {
            if reader.links.contains_key(&n.id()) {
                continue;
            }
            let clip = reader.css.own_as(n, "clip-path", |v| named.get(svgtypes::FuncIRI::from_str(v).ok()?.0).copied());
            let is_use = n.tag_name().name() == "use";
            let shown = if is_use { shown_by_use(n, &ids) } else { None };
            let held = n.children().filter(|c| !is_use && is_given(c)).chain(shown).filter(|c| is_read_in_clip(*c));
            let needs: Vec<XNode> = held.chain(clip).collect();
            if needs.is_empty() {
                ready.push(n);
            }
            waits.insert(n.id(), needs.len());
            for needed in &needs {
                waiting.entry(needed.id()).or_default().push(n);
            }
            todo.extend(needs);
            reader.links.insert(n.id(), Links { clip, shown });
        }
        while let Some(n) = ready.pop() {
            let look = reader.look(n);
            reader.looks.insert(n.id(), look);
            for user in waiting.remove(&n.id()).into_iter().flatten() {
                if let Some(left) = waits.get_mut(&user.id()) {
                    *left -= 1;
                    if *left == 0 {
                        ready.push(user);
                    }
                }
            }
        }
        reader
    }

    /// What usvg makes of `n`, one of the elements in `links`, from what it makes of those `n` leads to.
    fn look(&self, n: XNode) -> Look {
        let links = self.links.get(&n.id());
        let clip = links.and_then(|l| l.clip);
        let own = match n.tag_name().name() {
            _ if is_scaled_away(n, &self.css) => Look::LeftOut,
            "clipPath" => n.children().map(|c| self.look_in_clip(c)).max().unwrap_or(Look::LeftOut),
            _ if self.css.display_in_usvg(n) == "none" || !usvg_reads(n) => Look::LeftOut,
            // A `<use>` is a group, whatever it shows, but for a symbol.
            "use" => match links.and_then(|l| l.shown) {
                Some(shown) if svg_name(shown) != Some("symbol") => self.look_in_clip(shown).max(Look::Nothing),
                _ => Look::LeftOut,
            },
            name if !matches!(name, "line" | "image") && is_shape(n) => Look::Shows,
            // A path that only closes is one without a size.
            "path" if n.attribute("d").is_some_and(|d| d.contains(['z', 'Z'])) => Look::Nothing,
            _ if clip.is_some() || self.has_group_look(n) => Look::Nothing,
            _ => Look::LeftOut,
        };
        let of_clip = match clip {
            Some(clip) if clip.tag_name().name() == "clipPath" => self.looks.get(&clip.id()).copied().unwrap_or(Look::Shows),
            Some(_) => Look::LeftOut,
            None => Look::Shows,
        };
        own.min(of_clip)
    }

    /// What usvg makes of `n` as a child of a clip path, or as what a `<use>` there shows. It reads no
    /// groups there.
    fn look_in_clip(&self, n: XNode) -> Look {
        match n.tag_name().name() {
            _ if !is_drawn(n) => Look::LeftOut,
            "use" => self.looks.get(&n.id()).copied().unwrap_or(Look::Shows),
            _ if is_read_in_clip(n) => self.looks.get(&n.id()).copied().unwrap_or_else(|| self.look(n)),
            _ => Look::LeftOut,
        }
    }

    /// May `n` have a property that usvg makes a group for?
    fn has_group_look(&self, n: XNode) -> bool {
        // A value that svgtypes can't read may be a CSS transform.
        let moves = |v: &str| v.trim() != "none" && v.parse::<svgtypes::Transform>().ok() != Some(svgtypes::Transform::default());
        self.css.own_as(n, "transform", |v| moves(v).then_some(())).is_some()
            || self.css.own_as(n, "mix-blend-mode", |v| (v.trim() != "normal").then_some(())).is_some()
            || self.css.own_as(n, "isolation", |v| (v.trim() != "auto").then_some(())).is_some()
    }
}

/// Does `n` have a transform that usvg leaves it out for, such as `scale(0)`? usvg gets a declaration in
/// CSS syntax, such as `scaleX(0)`, in SVG syntax ([`css_transform::rewrites`]), and an attribute as it is.
fn is_scaled_away(n: XNode, css: &css::Styles) -> bool {
    let read = |v: &str| v.parse::<svgtypes::Transform>().ok();
    let transform = match css.declared(n).get("transform") {
        Some(v) => read(css_transform::to_svg(v).as_deref().unwrap_or(v)),
        None => n.attribute("transform").and_then(read),
    };
    transform.is_some_and(|t| !usvg::Transform::from_row(t.a as f32, t.b as f32, t.c as f32, t.d as f32, t.e as f32, t.f as f32).is_valid())
}

/// Is `n` of a kind that usvg reads as a child of a clip path or as what a `<use>` there shows? Groups are
/// not. Import gives it a `<flowRoot>` as a text.
fn is_read_in_clip(n: XNode) -> bool {
    let shapes = ["path", "rect", "circle", "ellipse", "polygon", "polyline", "line", "image", "text", "flowRoot"];
    n.tag_name().name() == "use" || shapes.contains(&n.tag_name().name())
}

/// Does usvg read `n`? Import gives it a `<flowRoot>` as a text.
fn is_given(n: &XNode) -> bool {
    is_part(n) || is_drawn(*n) && n.tag_name().name() == "flowRoot"
}

/// The element that `<use>` `u` shows. `ids` are the [`first_ids`].
fn shown_by_use<'a, 'i>(u: XNode<'a, 'i>, ids: &HashMap<&'a str, XNode<'a, 'i>>) -> Option<XNode<'a, 'i>> {
    link_target(u, ids).filter(|shown| *shown != u && is_given(shown))
}

/// What usvg leaves out of its tree, with all it holds.
struct LeftOut<'a> {
    /// The clip paths whose art it leaves out ([`EmptyClips::left_out`]).
    clips: &'a HashSet<&'a str>,
    /// The elements it leaves out whatever clips them ([`unread`]).
    unread: HashSet<roxmltree::NodeId>,
}

impl LeftOut<'_> {
    /// An undisplayed `<svg>` or `<switch>` clipped or scaled to nothing is not in it: the `<g>` around it
    /// that keeps it hidden ([`hidden_objects`](super::hidden_objects)) has no clip path or transform.
    fn holds(&self, n: XNode, css: &css::Styles) -> bool {
        let is_wrapped = || matches!(n.tag_name().name(), "svg" | "switch") && css.display_in_usvg(n) == "none";
        self.unread.contains(&n.id()) || (is_clipped_by(n, self.clips, css) || is_scaled_away(n, css)) && !is_wrapped()
    }
}

/// Does the `clip-path` of `n` link to one of `clips`?
fn is_clipped_by(n: XNode, clips: &HashSet<&str>, css: &css::Styles) -> bool {
    css.own_as(n, "clip-path", |v| svgtypes::FuncIRI::from_str(v).ok().map(|iri| clips.contains(iri.0))).unwrap_or_default()
}

/// The elements of `xml` whose conditions (`requiredExtensions`) don't hold, the children of each
/// `<switch>` but the one it shows, and the `<use>`s that link to nothing.
fn unread(xml: &roxmltree::Document) -> HashSet<roxmltree::NodeId> {
    let ids = first_ids(xml);
    let mut unread = HashSet::new();
    for n in xml.descendants().filter(XNode::is_element) {
        let name = svg_name(n);
        if !usvg_reads(n) || name == Some("use") && shown_by_use(n, &ids).is_none() {
            unread.insert(n.id());
        }
        // A `<flowRoot>` becomes an element that usvg reads.
        if name == Some("switch") && !n.children().any(|c| c.tag_name().name() == "flowRoot") {
            let shown = switch_child(n);
            unread.extend(n.children().filter(|c| Some(*c) != shown).map(|c| c.id()));
        }
    }
    unread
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
    clips: &EmptyClips,
    edits: &mut Edits,
    found: &mut Found,
    room: usize,
) -> usize {
    let filters = markers.contains("filter") && !found.sublayers.is_empty();
    if clips.is_empty() && !filters || room < DEPTH || !has_own_size(xml.root_element()) {
        return 0;
    }
    let css = css::Styles::new(xml);
    let left_out = LeftOut { clips: &clips.left_out, unread: unread(xml) };
    let layers = top_layers(xml, &css, edits, found, &left_out);
    let clipped: Vec<XNode> = layers.iter().map(|(g, _)| *g).filter(|g| is_clipped_by(*g, &clips.empty, &css)).collect();
    let is_bare = |g: XNode, around: Around| around == Around::Filter && !has_art(g, &css, &left_out);
    let filtered: Vec<XNode> = layers.iter().filter(|(g, around)| is_bare(*g, *around)).map(|(g, _)| *g).collect();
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

/// Does `g` hold art that can have a size, outside definitions and what is `left_out`?
fn has_art(g: XNode, css: &css::Styles, left_out: &LeftOut) -> bool {
    let shows = |n: XNode| if is_holder(n) { has_art(n, css, left_out) } else { is_shape(n) };
    g.children().any(|n| shows(n) && !left_out.holds(n, css))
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

/// What the unnamed groups and the `<a>` around a layer add to it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Nothing,
    /// Only the link of an `<a>`.
    Link,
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
/// makes import read no layers there ([`layer_places`]), and those usvg doesn't read.
fn top_layers<'a, 'input>(
    xml: &'a roxmltree::Document<'input>,
    css: &css::Styles,
    edits: &Edits,
    found: &Found,
    left_out: &LeftOut,
) -> Vec<(XNode<'a, 'input>, Around)> {
    let has = |n: XNode, name: &str, plain: &str| css.own_as(n, name, |v| (v.trim() != plain).then_some(())).is_some();
    let root = xml.root_element();
    let mut open: Opened = HashMap::from([(root.id(), Open { around: Around::Nothing, holds_one: false })]);
    let mut layers = vec![];
    // The layers with a look that loose art must stay out of.
    let mut composited = HashSet::new();
    let is_read = |n: &XNode| is_drawn(*n) && !left_out.unread.contains(&n.id());
    for g in xml.descendants().filter(|n| is_read(n) && matches!(n.tag_name().name(), "a" | "g" | "switch")) {
        let Some(around) = g.parent_element().and_then(|p| open.get(&p.id())).map(|p| p.around) else { continue };
        let (masked, filtered) = (has(g, "mask", "none"), has(g, "filter", "none"));
        let (fades, blends) = (has(g, "opacity", "1"), has(g, "mix-blend-mode", "normal"));
        // Is there no look around it?
        let no_look = matches!(around, Around::Nothing | Around::Link);
        // A look that import can't put together with that of the groups around it.
        if blends && !no_look || fades && around == Around::Filter {
            continue;
        }
        let is_marked = marked_layer(g);
        if is_marked || g.attribute("id").is_some_and(|id| !id.is_empty()) {
            let plain = !masked && !fades && !blends;
            let reads = if is_marked { !masked || no_look } else { plain && around == Around::Nothing };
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
            is_read(n)
                && (OBJECTS.contains(&name) || matches!(name, "svg" | "switch"))
                && (is_holder(*n) || n.attribute("visibility") != Some("hidden"))
        });
        let holds_one = members.nth(1).is_none();
        let has_look = masked || filtered || fades || blends;
        let inside = match (masked, filtered) {
            _ if has(g, "clip-path", "none") => None,
            _ if g.tag_name().name() == "a" => (holds_one && !has_look && around == Around::Nothing).then_some(Around::Link),
            (false, false) => (!has_look && (holds_one || around == Around::Nothing)).then_some(around),
            (true, false) => (holds_one && !fades && no_look).then_some(Around::Mask),
            (false, true) => holds_one.then_some(Around::Filter),
            (true, true) => None,
        };
        open.extend(inside.map(|around| (g.id(), Open { around, holds_one })));
    }
    let tops = layers.iter().flat_map(|(g, around)| read_from(*g, *around, &open)).map(|n| n.id()).collect();
    let text_uses = uses_of_texts(xml);
    let places = layer_places(xml, css, &open, &tops, &text_uses, left_out);
    let has_loose = xml.descendants().any(|n| is_loose(n, &open, &text_uses) && !left_out.holds(n, css));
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
    css.display_in_usvg(g) == "none" || g.has_attribute(crate::export::KNOCKOUT) || edits.ids.get(&g.range().start).is_some_and(has_notes)
}

/// Layer `g`, then the groups in `open` around it that import reads it from: those that hold nothing
/// else, when they add a link, a mask or a filter to it.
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
/// joins one, with nothing beside the groups around them. The `<use>`s of `text_uses` join one as texts do.
/// usvg puts what a plain `<switch>` holds in the place of the `<switch>`, and leaves out what is `left_out`.
fn layer_places(
    xml: &roxmltree::Document,
    css: &css::Styles,
    open: &Opened,
    tops: &HashSet<roxmltree::NodeId>,
    text_uses: &HashSet<roxmltree::NodeId>,
    left_out: &LeftOut,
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
        if !is_wrapper && !is_shape(n) || !is_top && left_out.holds(n, css) {
            continue;
        }
        let is_text = matches!(name, "text" | "flowRoot") || text_uses.contains(&n.id());
        let joins = is_text || is_wrapper && css.display_in_usvg(n) == "none";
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

/// Is `n` art beside the layers in the elements `open` that import adds to one of them, such as a `<use>` of
/// `text_uses`? With such art beside a layer with opacity, a blend mode, a mask or a filter, import makes one
/// layer of all art.
fn is_loose(n: XNode, open: &Opened, text_uses: &HashSet<roxmltree::NodeId>) -> bool {
    is_drawn(n)
        && (matches!(n.tag_name().name(), "text" | "flowRoot" | "svg" | "switch") || text_uses.contains(&n.id()))
        && !open.contains_key(&n.id())
        && n.parent_element().is_some_and(|p| open.contains_key(&p.id()))
}
