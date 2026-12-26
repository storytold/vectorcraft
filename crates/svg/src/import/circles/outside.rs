//! The `<use>`s that link to art outside the SVG they are in (`<use href="other.svg#id"/>`). usvg shows
//! nothing for them, and doesn't open the other file.
//!
//! Only those usvg comes to while it converts the SVG count, each once: not one in `<defs>` or a
//! `<symbol>` that nothing shows, in a `<switch>` that shows other art, or in a pattern or marker that
//! no shape or text takes. Hidden objects of the imported SVG count: the prepass shows them to usvg,
//! and they come in hidden. The walk does not work out geometry or visibility, so links still count
//! in art under a transform usvg cannot use (`scale(0)`), in a pattern without a size, in the mask
//! of an element whose clip path is empty, and in the markers of a hidden shape.
//! Past [`MAX_REPEAT_WORK`], so do those in every resource an element usvg comes to names,
//! except that in a clip path only clip paths count and text spans take no clip paths, masks, or filters.

use std::collections::HashSet;

use usvg::roxmltree;

use super::super::foreign_object::usvg_reads;
use super::{
    CLIP, DISPLAY, FILTER, INHERITED, MARKER_MID, MASK, PAINTS, Place, Reader, Shows, XNode, is_drawn, is_part, is_shape, link_of, spans, svg_name,
};

/// Limits the sum of children examined and elements added to the worklist by repeat visits.
/// When the limit skips a visit, every resource named by a visited element counts as taken,
/// except that in a clip path only clip paths count and text spans take no clip paths, masks, or filters.
const MAX_REPEAT_WORK: usize = 100_000;

/// An element to look at.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct At<'a, 'i> {
    node: XNode<'a, 'i>,
    place: Place,
    /// Whether it is in a clip path.
    clip: bool,
    /// The giver of each resource property, including a `<use>` when it supplies the copy's value.
    around: [Option<XNode<'a, 'i>>; FILTER + 1],
}

/// What [`count`] has come to.
#[derive(Default)]
struct Walk<'a, 'i> {
    /// The `<use>`s that link to art outside the SVG.
    found: HashSet<roxmltree::NodeId>,
    seen: HashSet<At<'a, 'i>>,
    /// The elements looked at, with flags for being in a clip path and for being a text span.
    visited: HashSet<(XNode<'a, 'i>, bool, bool)>,
    /// The resources taken.
    entered: HashSet<roxmltree::NodeId>,
    /// The resources whose content is in `todo` or was.
    queued_holders: HashSet<roxmltree::NodeId>,
    /// The values whose resources were taken: the element that gives each, and its property.
    followed: HashSet<(roxmltree::NodeId, usize)>,
    /// The elements still to look at.
    todo: Vec<At<'a, 'i>>,
}

/// How many `<use>`s of the SVG with root element `root` link to art outside it.
pub(super) fn count<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, root: XNode<'a, 'i>) -> usize {
    if !root.descendants().any(links_outside) {
        return 0;
    }
    let mut walk = Walk::default();
    let mut repeat_work = 0;
    let (mut skipped_repeat, mut backfilled) = (false, false);
    walk.todo.push(At { node: root, place: Place::Child, clip: false, around: [None; FILTER + 1] });
    loop {
        let Some(mut at) = walk.todo.pop() else {
            if !skipped_repeat || backfilled {
                break;
            }
            backfilled = true;
            let resources =
                walk.visited.iter().flat_map(|&(node, clip, span)| named_by_element(reader, &mut walk.followed, node, clip, span)).collect();
            walk.enter(reader, resources);
            continue;
        };
        #[cfg(test)]
        tests::TAKEN_FROM_WORKLIST.set(tests::TAKEN_FROM_WORKLIST.get() + 1);
        let read = at.place == Place::Text || (at.place == Place::Used && svg_name(at.node) == Some("symbol")) || usvg_reads(at.node);
        if !read || !is_made(reader, at) {
            continue;
        }
        if links_outside(at.node) {
            walk.found.insert(at.node.id());
            continue;
        }
        if shows_nothing(reader, at) {
            continue;
        }
        let span = at.place == Place::Text;
        let first = walk.visited.insert((at.node, at.clip, span));
        if !first && repeat_work >= MAX_REPEAT_WORK {
            skipped_repeat = true;
            continue;
        }
        if !walk.seen.insert(at) {
            continue;
        }
        let pending = walk.todo.len();
        give(reader, at.node, &mut at.around);
        walk.todo.extend(inside(reader, at));
        let mut resources = taken(reader, &mut walk.followed, at);
        if skipped_repeat && first {
            resources.extend(named_by_element(reader, &mut walk.followed, at.node, at.clip, span));
        }
        walk.enter(reader, resources);
        if !first {
            repeat_work += at.node.children().count() + (walk.todo.len() - pending);
        }
    }
    walk.found.len()
}

impl<'a, 'i> Walk<'a, 'i> {
    /// Enters each resource once and adds each holder's content to the worklist once.
    fn enter(&mut self, reader: &mut Reader<'a, 'i, '_>, mut resources: Vec<XNode<'a, 'i>>) {
        while let Some(resource) = resources.pop() {
            if self.entered.insert(resource.id()) {
                resources.extend(named_by_resource(reader, &mut self.followed, resource));
                let holder = match svg_name(resource) {
                    Some("pattern" | "filter") => reader.holder(resource),
                    _ => Some(resource),
                };
                if let Some(holder) = holder
                    && self.queued_holders.insert(holder.id())
                {
                    self.todo.extend(shown_by_holder(reader, holder));
                }
            }
        }
    }
}

/// Is `n` a `<use>` whose link leads out of the SVG it is in?
fn links_outside(n: XNode) -> bool {
    svg_name(n) == Some("use") && link_of(n).is_some_and(is_outside)
}

/// Does `link` lead out of the SVG it is in? One to art in the SVG gives its id (`#id`).
pub(in crate::import) fn is_outside(link: &str) -> bool {
    let link = link.trim_start();
    !link.is_empty() && !link.starts_with('#')
}

/// Whether usvg converts the element with its winning display declaration.
fn is_made<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, at: At<'a, 'i>) -> bool {
    svg_name(at.node).is_some_and(|name| is_drawn(name, at.place, at.clip, reader.own(at.node)[DISPLAY].value == Some("none")))
}

/// Whether usvg skips the element before reading its resources.
fn shows_nothing<'a, 'i>(reader: &Reader<'a, 'i, '_>, at: At<'a, 'i>) -> bool {
    match svg_name(at.node) {
        Some("use") => match reader.measure.shows(at.node) {
            Shows::Nothing => true,
            Shows::All(target) => at.clip && svg_name(target) == Some("symbol"),
            Shows::Bare(_) => false,
        },
        Some("switch") => switch_child(at.node).is_none(),
        _ => false,
    }
}

/// The first child of a `<switch>` that usvg keeps and whose conditions hold.
pub(in crate::import) fn switch_child<'a, 'i>(n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
    n.children().filter(is_part).find(|c| usvg_reads(*c))
}

/// Sets the giver of each property with a value and clears non-inherited properties with no value.
/// Keeps the giver from around the element when the winning declaration is `inherit`.
fn give<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, n: XNode<'a, 'i>, around: &mut [Option<XNode<'a, 'i>>; FILTER + 1]) {
    for (prop, (giver, own)) in around.iter_mut().zip(reader.own(n)).enumerate() {
        if !own.takes_inherited && (own.value.is_some() || prop >= CLIP) {
            *giver = own.value.map(|_| n);
        }
    }
}

/// The elements usvg goes on to from `at`, which gives what is in it the properties around it.
fn inside<'a, 'i>(reader: &Reader<'a, 'i, '_>, at: At<'a, 'i>) -> Vec<At<'a, 'i>> {
    let n = at.node;
    let children = n.children().filter(is_part);
    let (nodes, place): (Vec<XNode>, _) = match svg_name(n) {
        Some("use") => match reader.measure.shows(n) {
            Shows::All(target) => (vec![target], Place::Used),
            _ => return vec![],
        },
        name if name == Some("text") || at.place == Place::Text => (spans(n).collect(), Place::Text),
        Some("switch") => (switch_child(n).into_iter().collect(), Place::Child),
        Some("a" | "g" | "svg" | "symbol") => (children.collect(), Place::Child),
        _ => return vec![],
    };
    nodes.into_iter().map(|node| At { node, place, ..at }).collect()
}

/// The exclusive end of the clip path, mask, and filter property range for an element.
fn effect_end(clip: bool, span: bool) -> usize {
    if span {
        CLIP
    } else if clip {
        CLIP + 1
    } else {
        FILTER + 1
    }
}

/// The resources usvg converts for this visit to `at`.
fn taken<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, followed: &mut HashSet<(roxmltree::NodeId, usize)>, at: At<'a, 'i>) -> Vec<XNode<'a, 'i>> {
    let span = at.place == Place::Text;
    let inherited = match svg_name(at.node) {
        _ if at.clip => 0,
        Some(name) if is_shape(name) => INHERITED,
        name if matches!(name, Some("text" | "use")) || span => PAINTS,
        _ => 0,
    };
    let mut resources = vec![];
    for prop in (CLIP..effect_end(at.clip, span)).chain(0..inherited) {
        if let Some(giver) = at.around[prop]
            && (prop != MARKER_MID || reader.drawn_mid(at.node) > 0)
        {
            resources.extend(named(reader, followed, giver, prop));
        }
    }
    resources
}

/// The resources that the value `n` itself gives the property at index `prop` names, once per walk.
fn named<'a, 'i>(
    reader: &mut Reader<'a, 'i, '_>,
    followed: &mut HashSet<(roxmltree::NodeId, usize)>,
    n: XNode<'a, 'i>,
    prop: usize,
) -> Vec<XNode<'a, 'i>> {
    if !followed.insert((n.id(), prop)) {
        return vec![];
    }
    reader.named(n, prop).iter().map(|(target, _)| *target).collect()
}

/// The resources that `n` names itself within the limits for its place.
fn named_by_element<'a, 'i>(
    reader: &mut Reader<'a, 'i, '_>,
    followed: &mut HashSet<(roxmltree::NodeId, usize)>,
    n: XNode<'a, 'i>,
    clip: bool,
    span: bool,
) -> Vec<XNode<'a, 'i>> {
    let start = if clip { CLIP } else { 0 };
    (start..effect_end(clip, span)).flat_map(|prop| named(reader, followed, n, prop)).collect()
}

/// The resources that apply to resource `n`: the mask of a mask and the clip path of a clip path.
fn named_by_resource<'a, 'i>(
    reader: &mut Reader<'a, 'i, '_>,
    followed: &mut HashSet<(roxmltree::NodeId, usize)>,
    n: XNode<'a, 'i>,
) -> Vec<XNode<'a, 'i>> {
    let prop = match svg_name(n) {
        Some("mask") => MASK,
        Some("clipPath") => CLIP,
        _ => return vec![],
    };
    around(reader, n)[prop].map_or_else(Vec::new, |giver| named(reader, followed, giver, prop))
}

/// The elements in `holder` that usvg goes on to, or the ones its `<feImage>`s show if it is a filter.
fn shown_by_holder<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, holder: XNode<'a, 'i>) -> Vec<At<'a, 'i>> {
    let name = svg_name(holder);
    let parts = holder.children().filter(is_part);
    let nodes: Vec<XNode> = if name == Some("filter") {
        parts.filter(|c| svg_name(*c) == Some("feImage")).filter_map(|c| reader.shown_by(c)).collect()
    } else {
        parts.collect()
    };
    let clip = name == Some("clipPath");
    let held = if name == Some("filter") { None } else { Some(around(reader, holder)) };
    nodes.into_iter().map(|node| At { node, place: Place::Child, clip, around: held.unwrap_or_else(|| around(reader, node)) }).collect()
}

/// The givers of the resource properties at `n` in the XML tree.
fn around<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, n: XNode<'a, 'i>) -> [Option<XNode<'a, 'i>>; FILTER + 1] {
    let mut around = [None; FILTER + 1];
    let ancestors: Vec<XNode> = n.ancestors().collect();
    for a in ancestors.into_iter().rev() {
        give(reader, a, &mut around);
    }
    around
}

#[cfg(test)]
mod tests {
    use super::roxmltree;

    thread_local! {
        /// How many elements the walks on this thread took from their worklists.
        pub(super) static TAKEN_FROM_WORKLIST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Patterns and filters that take their content from one holder by `href` put it on the worklist
    /// once, not once for each of them.
    #[test]
    fn content_shared_by_many_resources_is_looked_at_once() {
        for (name, prop, content) in [("pattern", "fill", "<g/>"), ("filter", "filter", r##"<feImage href="#shown"/>"##)] {
            let content = content.repeat(200);
            let sharing: String = (0..200).map(|i| format!(r##"<{name} id="r{i}" href="#shared"/>"##)).collect();
            let shapes: String = (0..200).map(|i| format!(r##"<rect width="9" height="9" {prop}="url(#r{i})"/>"##)).collect();
            let outside = r#"<use id="shown" href="other.svg#a"/>"#;
            let holder = if name == "filter" { content } else { format!("{content}{outside}") };
            let defs = format!(r#"<defs>{outside}<{name} id="shared">{holder}</{name}>{sharing}</defs>"#);
            TAKEN_FROM_WORKLIST.set(0);
            assert_eq!(counted(&format!("{defs}{shapes}")), 1, "{name}");
            // The root, `<defs>`, the 200 shapes and what the one holder shows, not 200 times 200.
            let taken = TAKEN_FROM_WORKLIST.get();
            assert!((400..=404).contains(&taken), "{name}: {taken}");
        }
    }

    #[test]
    fn counts_an_external_use_in_shared_pattern_content_once() {
        // Two patterns take their content from the same holder.
        let body = r##"<defs>
                <pattern id="shared" width="1" height="1"><use href="other.svg#a"/></pattern>
                <pattern id="p" href="#shared"/>
                <pattern id="q" href="#shared"/>
            </defs>
            <rect width="10" height="10" fill="url(#p)"/>
            <rect width="10" height="10" fill="url(#q)"/>"##;
        assert_eq!(counted(body), 1);
    }

    #[test]
    fn follows_the_winning_fill_declaration() {
        let defs = r#"<defs><pattern id="p" width="1" height="1"><use href="other.svg#a"/></pattern></defs>"#;
        assert_eq!(counted(&format!(r#"{defs}<rect width="10" height="10" fill="inherit" style="fill:url(#p)"/>"#)), 1);
        assert_eq!(counted(&format!(r#"{defs}<g fill="url(#p)"><rect width="10" height="10" fill="inherit" style="fill:red"/></g>"#)), 0);
        assert_eq!(counted(&format!(r#"{defs}<rect width="10" height="10" style="fill:url(#p) !important;fill:inherit"/>"#)), 1);
    }

    #[test]
    fn follows_the_winning_display_declaration() {
        assert_eq!(counted(r#"<g style="display:inherit;display:none"><use href="other.svg#a"/></g>"#), 0);
        assert_eq!(counted(r#"<g style="display:none;display:inherit"><use href="other.svg#a"/></g>"#), 1);
    }

    #[test]
    fn counts_an_external_use_in_an_inherited_clip_path() {
        let body = r##"<defs>
                <clipPath id="c"><use href="other.svg#a"/></clipPath>
                <pattern id="p" width="1" height="1" clip-path="url(#c)">
                    <rect width="1" height="1" clip-path="inherit"/>
                </pattern>
            </defs>
            <rect width="10" height="10" fill="url(#p)"/>"##;
        assert_eq!(counted(body), 1);
    }

    #[test]
    fn counts_an_external_use_in_a_mask_on_text_only() {
        let defs = r#"<defs><mask id="m"><use href="other.svg#a"/></mask></defs>"#;
        assert_eq!(counted(&format!(r#"{defs}<text><tspan mask="url(#m)">Text</tspan></text>"#)), 0);
        assert_eq!(counted(&format!(r#"{defs}<text mask="url(#m)"><tspan>Text</tspan></text>"#)), 1);
    }

    #[test]
    fn a_copied_rect_inherits_its_mask_from_the_use() {
        let defs = r##"<defs>
                <mask id="m"><use href="other.svg#a"/></mask>
                <g mask="url(#m)"><rect id="r" width="10" height="10" mask="inherit"/></g>
            </defs>"##;
        assert_eq!(counted(&format!(r##"{defs}<use href="#r"/>"##)), 0);
        assert_eq!(counted(&format!(r##"{defs}<use href="#r" mask="url(#m)"/>"##)), 1);
    }

    #[test]
    fn elements_that_show_nothing_take_no_resources() {
        let body = r##"<defs><pattern id="p" width="1" height="1"><use href="other.svg#a"/></pattern></defs>
            <use href="#missing" fill="url(#p)"/>"##;
        assert_eq!(counted(body), 0);

        let body = r##"<defs>
                <symbol id="s"><rect width="10" height="10"/></symbol>
                <clipPath id="nested"><use href="other.svg#a"/></clipPath>
                <clipPath id="outer"><use href="#s" clip-path="url(#nested)"/></clipPath>
            </defs>
            <rect width="10" height="10" clip-path="url(#outer)"/>"##;
        assert_eq!(counted(body), 0);

        let body = r#"<defs><mask id="m"><use href="other.svg#a"/></mask></defs>
            <switch mask="url(#m)"><rect width="10" height="10" requiredExtensions="unsupported"/></switch>"#;
        assert_eq!(counted(body), 0);
    }

    #[test]
    fn counts_an_external_use_below_many_paint_combinations() {
        let groups = paint_chain();
        let body = format!(r##"<defs>{groups}<g id="g3"><use href="other.svg#a"/></g></defs><use href="#g0"/>"##);
        assert_eq!(counted(&body), 1);
    }

    #[test]
    fn counts_a_marker_when_the_repeat_limit_skips_its_path() {
        let groups = paint_chain();
        // The worklist visits g0 first. Without the limit, repeats of g2 alone examine and queue
        // (48 × 48 - 1) × 48 = 110,544 children before the group with the marker, costing 221,088.
        let body = format!(
            r##"<defs>{groups}<path id="g3" d="M0 0L9 9"/><marker id="m"><use href="other.svg#a"/></marker></defs>
                <g marker-start="url(#m)"><use href="#g3"/></g><use href="#g0"/>"##
        );
        assert_eq!(counted(&body), 1);
    }

    /// Three groups that make 48 paint choices at each level of a chain ending at `g3`.
    fn paint_chain() -> String {
        ["fill", "stroke", "fill"]
            .into_iter()
            .enumerate()
            .map(|(level, paint)| {
                let next = level + 1;
                let uses: String = (0..48).map(|color| format!(r##"<use href="#g{next}" {paint}="#{color:06x}"/>"##)).collect();
                format!(r#"<g id="g{level}">{uses}</g>"#)
            })
            .collect()
    }

    #[test]
    fn counts_a_middle_marker_only_where_a_shape_has_one() {
        let marker = r#"<marker id="m"><use href="other.svg#a"/></marker>"#;
        for (points, count) in [("M0 0L9 9", 0), ("M0 0L9 9L9 0", 1)] {
            assert_eq!(counted(&format!(r#"{marker}<path d="{points}" marker-mid="url(#m)"/>"#)), count, "{points}");
        }
    }

    /// The `<use>`s that link to art outside an SVG holding `body`.
    fn counted(body: &str) -> usize {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
        super::super::measure(&roxmltree::Document::parse(&svg).unwrap()).unwrap().outside
    }
}
