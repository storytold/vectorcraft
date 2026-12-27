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

use std::collections::{HashMap, HashSet};

use usvg::roxmltree;

use super::super::foreign_object::usvg_reads;
use super::{
    CLIP, DECORATION, DISPLAY, FILTER, INHERITED, MARKER_MID, MASK, PAINTS, Place, Reader, Shows, XNode, is_drawn, is_hidden, is_part, is_shape,
    is_span, lines, link_of, spans, svg_name,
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
    /// Whether the element it is directly in has the display `none`, which `inherit` takes: usvg goes
    /// into a symbol, a resource, and what a filter shows whatever the display around it.
    undisplayed: bool,
    /// Whether it is in a copy a `<use>` makes. Noted only in an SVG with a `filter` usvg drops.
    copied: bool,
}

/// The child each `<switch>` shows, if any.
type Switches<'a, 'i> = HashMap<roxmltree::NodeId, Option<XNode<'a, 'i>>>;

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
    /// Whether the conditions of each element looked at hold.
    conditions: HashMap<roxmltree::NodeId, bool>,
    /// What each `<switch>` looked at shows ([`switch_child`]).
    switches: Switches<'a, 'i>,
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
    walk.todo.push(At { node: root, place: Place::Child, clip: false, around: [None; FILTER + 1], undisplayed: false, copied: false });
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
        let read = at.place == Place::Text
            || (at.place == Place::Used && svg_name(at.node) == Some("symbol"))
            || *walk.conditions.entry(at.node.id()).or_insert_with(|| usvg_reads(at.node));
        if !read || !is_made(reader, at) {
            continue;
        }
        if links_outside(at.node) {
            walk.found.insert(at.node.id());
            continue;
        }
        if shows_nothing(reader, &mut walk.switches, at) {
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
        walk.todo.extend(inside(reader, &mut walk.switches, at));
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

/// Whether usvg converts the element with the display it has.
fn is_made<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, at: At<'a, 'i>) -> bool {
    svg_name(at.node).is_some_and(|name| is_drawn(name, at.place, at.clip, is_undisplayed(reader, at)))
}

/// Whether the display of the element is `none`: its winning declaration, or the display around it
/// when that is `inherit`.
fn is_undisplayed<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, at: At<'a, 'i>) -> bool {
    let own = reader.own(at.node)[DISPLAY];
    if own.takes_inherited { at.undisplayed } else { own.value == Some("none") }
}

/// Whether the element `n` is directly in has the display `none` where `n` stands in the XML tree.
fn is_in_undisplayed<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, n: XNode<'a, 'i>) -> bool {
    let mut next = n.parent_element();
    while let Some(e) = next {
        let own = reader.own(e);
        if !own[DISPLAY].takes_inherited {
            return is_hidden(&own);
        }
        next = e.parent_element();
    }
    false
}

/// Whether usvg skips the element before reading its resources.
fn shows_nothing<'a, 'i>(reader: &Reader<'a, 'i, '_>, switches: &mut Switches<'a, 'i>, at: At<'a, 'i>) -> bool {
    match svg_name(at.node) {
        Some("use") => match reader.measure.shows(at.node) {
            Shows::Nothing => true,
            Shows::All(target) => at.clip && svg_name(target) == Some("symbol"),
            Shows::Bare(_) => false,
        },
        Some("switch") => shown_by_switch(switches, at.node).is_none(),
        _ => false,
    }
}

/// The child `<switch>` `n` shows. Its children are searched once, however many `<use>`s show it.
fn shown_by_switch<'a, 'i>(switches: &mut Switches<'a, 'i>, n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
    *switches.entry(n.id()).or_insert_with(|| switch_child(n))
}

/// The first child of a `<switch>` that usvg keeps and whose conditions hold.
pub(in crate::import) fn switch_child<'a, 'i>(n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
    #[cfg(test)]
    tests::SWITCHES_SEARCHED.set(tests::SWITCHES_SEARCHED.get() + 1);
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
fn inside<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, switches: &mut Switches<'a, 'i>, at: At<'a, 'i>) -> Vec<At<'a, 'i>> {
    let n = at.node;
    let children = n.children().filter(is_part);
    let (nodes, place): (Vec<XNode>, _) = match svg_name(n) {
        Some("use") => match reader.measure.shows(n) {
            Shows::All(target) => (vec![target], Place::Used),
            _ => return vec![],
        },
        name if name == Some("text") || at.place == Place::Text => (spans(n).collect(), Place::Text),
        Some("switch") => (shown_by_switch(switches, n).into_iter().collect(), Place::Child),
        Some("a" | "g" | "svg" | "symbol") => (children.collect(), Place::Child),
        _ => return vec![],
    };
    // Only a symbol gets here without a display. Spans don't take it. One that gives `inherit` too may have
    // that of the `<use>`, which has one: an `!important` value stays that where it is inherited.
    let undisplayed = place != Place::Text && is_hidden(&reader.own(n));
    let copied = at.copied || (place == Place::Used && !reader.unfiltered.is_empty());
    nodes.into_iter().map(|node| At { node, place, undisplayed, copied, ..at }).collect()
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

/// Whether usvg reads the paints of span `n`: its text is displayed, or it may give the spans in it a line.
fn is_painted_span<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, n: XNode<'a, 'i>) -> bool {
    let own = reader.own(n);
    let line = own[DECORATION];
    !is_hidden(&own) || spans(n).next().is_some() && (line.inherits || line.value.is_some_and(|v| lines(v) > 0))
}

/// The resources usvg converts for this visit to `at`.
fn taken<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, followed: &mut HashSet<(roxmltree::NodeId, usize)>, at: At<'a, 'i>) -> Vec<XNode<'a, 'i>> {
    let span = at.place == Place::Text;
    let inherited = match svg_name(at.node) {
        _ if at.clip => 0,
        Some(name) if is_shape(name) => INHERITED,
        _ if span => {
            if is_painted_span(reader, at.node) {
                PAINTS
            } else {
                0
            }
        }
        Some("text" | "use") => PAINTS,
        _ => 0,
    };
    // usvg drops the `filter` of this element, but not that of a copy or of what inherits it.
    let filtered = at.copied || !reader.unfiltered.contains(&at.node.id());
    let mut resources = vec![];
    for prop in (CLIP..effect_end(at.clip, span)).chain(0..inherited) {
        if let Some(giver) = at.around[prop]
            && (prop != MARKER_MID || reader.drawn_mid(at.node) > 0)
            && (prop != FILTER || filtered)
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
/// usvg makes nothing of a span one names.
fn shown_by_holder<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, holder: XNode<'a, 'i>) -> Vec<At<'a, 'i>> {
    let name = svg_name(holder);
    let parts = holder.children().filter(is_part);
    let nodes: Vec<XNode> = if name == Some("filter") {
        parts.filter(|c| svg_name(*c) == Some("feImage")).filter_map(|c| reader.shown_by(c)).filter(|n| !is_span(*n)).collect()
    } else {
        parts.collect()
    };
    let clip = name == Some("clipPath");
    // The children of a resource stand in the same place. What a filter's images show doesn't.
    let held = match nodes.first() {
        Some(child) if name != Some("filter") => Some((around(reader, holder), is_in_undisplayed(reader, *child))),
        _ => None,
    };
    let mut shown = vec![];
    for node in nodes {
        let (around, undisplayed) = held.unwrap_or_else(|| (around(reader, node), is_in_undisplayed(reader, node)));
        shown.push(At { node, place: Place::Child, clip, around, undisplayed, copied: false });
    }
    shown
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
        /// How many times this thread searched a `<switch>` for the child it shows.
        pub(super) static SWITCHES_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Without the note of what it shows, a `<switch>` is searched for each of the 50 `<use>`s.
    #[test]
    fn a_switch_that_many_uses_show_is_searched_once() {
        for (inside, count) in [("<x/>", 1), (r#"<use href="other.svg#b"/>"#, 2)] {
            let uses = r##"<use href="#s"/>"##.repeat(50);
            SWITCHES_SEARCHED.set(0);
            assert_eq!(counted(&format!(r#"<defs><switch id="s">{inside}</switch></defs>{uses}<use href="other.svg#a"/>"#)), count, "{inside}");
            assert_eq!(SWITCHES_SEARCHED.get(), 1, "{inside}");
        }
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

    /// usvg shows a symbol, a resource and what a filter image names whatever their display, but what is in
    /// them may inherit it. The counts of 0 are 1 when `inherit` counts as displayed.
    #[test]
    fn an_inherited_display_is_the_one_around_the_element() {
        let art = r#"<use display="inherit" href="other.svg#a"/>"#;
        for (display, count) in [("none", 0), ("inline", 1)] {
            for body in [
                format!(r##"<defs><symbol id="s" display="{display}">{art}</symbol></defs><use href="#s"/>"##),
                format!(r##"<defs><symbol id="s" display="{display}"><g display="inherit">{art}</g></symbol></defs><use href="#s"/>"##),
                format!(r#"<mask id="m" display="{display}">{art}</mask><rect width="9" height="9" mask="url(#m)"/>"#),
                format!(
                    r##"<defs display="{display}"><g id="g" display="inherit">{art}</g><filter id="f"><feImage href="#g"/></filter></defs>
                        <rect width="9" height="9" filter="url(#f)"/>"##
                ),
            ] {
                assert_eq!(counted(&body), count, "{body}");
            }
        }
        // An `!important` display of the `<use>` stays that in the symbol that inherits it.
        let symbol = format!(r#"<defs><symbol id="s" style="display:inherit;display:none">{art}</symbol></defs>"#);
        assert_eq!(counted(&format!(r##"{symbol}<use href="#s" style="display:inline!important"/>"##)), 1);
        // A copy inherits from its `<use>`, not from what is around the original.
        assert_eq!(counted(&format!(r##"<defs display="none"><g id="g" display="inherit">{art}</g></defs><use href="#g"/>"##)), 1);
    }

    /// `x` has no filter, as a `feImage` of the filter shows `x`. The first count is 1 when it has.
    #[test]
    fn a_filter_usvg_drops_shows_nothing() {
        let defs = r##"<defs>
                <filter id="f"><feImage href="#x"/><feImage href="#h"/></filter>
                <g id="h"><use href="other.svg#a"/></g>
            </defs>"##;
        let x = r#"<g id="x" filter="url(#f)"><rect width="5" height="5"/></g>"#;
        assert_eq!(counted(&format!("{defs}{x}")), 0);
        // A copy of `x` keeps it.
        assert_eq!(counted(&format!(r##"{defs}{x}<use href="#x"/>"##)), 1);
    }

    /// The count for the text is 1 when its `<a>` counts as the group it is outside a text.
    #[test]
    fn a_filter_image_of_a_span_shows_nothing() {
        let defs = r##"<defs><mask id="m"><use href="other.svg#a"/></mask><filter id="f"><feImage href="#s"/></filter></defs>
            <rect width="5" height="5" filter="url(#f)"/>"##;
        for (around, count) in [("text", 0), ("g", 1)] {
            let named = format!(r#"<defs><{around}><a id="s" mask="url(#m)">Text</a></{around}></defs>"#);
            assert_eq!(counted(&format!("{defs}{named}")), count, "{around}");
        }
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

    /// The first and third counts are 1 when a hidden span takes its paint for the text in it.
    #[test]
    fn an_undisplayed_span_takes_a_paint_only_for_what_is_shown_in_it() {
        let defs = r#"<defs><pattern id="p" width="1" height="1"><use href="other.svg#a"/></pattern></defs>"#;
        let red = r#"<tspan fill="red">y</tspan>"#;
        for (line, inside, count) in [("", "y", 0), ("", "<tspan>y</tspan>", 1), ("", red, 0), (r#"text-decoration="underline""#, red, 1)] {
            let body = format!(r#"{defs}<text>x<tspan display="none" fill="url(#p)" {line}>{inside}</tspan></text>"#);
            assert_eq!(counted(&body), count, "{body}");
        }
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
