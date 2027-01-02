//! How many sizes of viewport an SVG is drawn in, and what usvg converts again for each of them.
//!
//! The viewport is that of the SVG, of the nested `<svg>` around an element, or of the `<use>` that shows
//! a `<symbol>` around it. When a length in a pattern, gradient, mask, clip path or filter, or in something
//! it uses, is a percentage of the viewport, usvg keeps what it made of it only for the next use in a
//! viewport of the same size.

use std::collections::HashSet;
use std::str::FromStr;

use svgtypes::LengthUnit;
use usvg::roxmltree;

use super::searches::Held;
use super::{Measure, Reader, XNode, attribute, is_shape, is_text, read_ns, rule_matches, svg_name};

/// The lengths an element gives itself that may be percentages of the viewport.
const LENGTHS: [&str; 20] = [
    "x",
    "y",
    "width",
    "height",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x1",
    "y1",
    "x2",
    "y2",
    "dx",
    "dy",
    "textLength",
    "refX",
    "refY",
    "markerWidth",
    "markerHeight",
];

/// The properties with lengths that a shape, a text or a `<use>` may take from what is around it.
const INHERITED: [&str; 6] = ["stroke-width", "stroke-dasharray", "stroke-dashoffset", "letter-spacing", "word-spacing", "kerning"];

/// The lengths of a resource, each with whether it is a percentage when it isn't given.
type Lengths = &'static [(&'static str, bool)];

/// What gives the units of the lengths that a resource named `name` may take from another it links to, and
/// those lengths.
pub(in crate::import) fn lengths(name: &str) -> Option<(&'static str, Lengths)> {
    let found: (&str, Lengths) = match name {
        "linearGradient" => ("gradientUnits", &[("x1", false), ("y1", false), ("x2", true), ("y2", false)]),
        "radialGradient" => ("gradientUnits", &[("cx", true), ("cy", true), ("r", true), ("fx", false), ("fy", false), ("fr", false)]),
        "pattern" => ("patternUnits", &[("x", false), ("y", false), ("width", false), ("height", false)]),
        "mask" => ("maskUnits", &[("x", true), ("y", true), ("width", true), ("height", true)]),
        "filter" => ("filterUnits", &[("x", true), ("y", true), ("width", true), ("height", true)]),
        _ => return None,
    };
    Some(found)
}

/// Does one of the [`lengths`] of resource `n` depend on the size of the viewport? `linked` gives each of
/// its attributes, those it takes from another included. `None` for any other element.
pub(in crate::import) fn is_stretched<'a>(n: XNode, linked: impl Fn(&str) -> Option<&'a str>) -> Option<bool> {
    let (units, lengths) = lengths(svg_name(n)?)?;
    Some(linked(units) == Some("userSpaceOnUse") && lengths.iter().any(|(name, default)| is_percentage(linked(name), *default)))
}

/// The viewports of an SVG.
pub(super) struct Viewports {
    /// At most how many sizes they have.
    sizes: u64,
    /// The elements that usvg reads a percentage of them for in a property: `transform-origin`, or one of
    /// [`INHERITED`], which may come from around them.
    styled: HashSet<roxmltree::NodeId>,
}

impl Viewports {
    /// Those of the SVG that `measure` and `held` describe.
    pub(super) fn new<'a, 'i>(measure: &Measure<'a, 'i>, held: &Held<'a, 'i>) -> Self {
        let sizes = sizes(measure, held);
        Self { sizes, styled: if sizes > 1 { styled(measure, held) } else { HashSet::new() } }
    }
}

/// The elements of [`Viewports::styled`].
fn styled<'a, 'i>(measure: &Measure<'a, 'i>, held: &Held<'a, 'i>) -> HashSet<roxmltree::NodeId> {
    let is_inherited = |name: &str, value: &str| INHERITED.contains(&name) && value.contains('%');
    let is_moved = |name: &str, value: &str| name == "transform-origin" && moves(value);
    let is_relative = |d: &simplecss::Declaration| is_inherited(d.name, d.value) || is_moved(d.name, d.value);
    let rules: Vec<_> = measure.rules().iter().filter(|rule| rule.declarations.iter().any(is_relative)).collect();
    let mut found = HashSet::new();
    // Whether each has one of `INHERITED` from around it.
    let mut taken = vec![false; held.elements.len()];
    for at in &held.order {
        let (Some(n), Some(mut inherits)) = (held.elements.get(*at), taken.get(*at).copied()) else { continue };
        let mut moved = false;
        let mut give = |name: &str, value: &str| {
            inherits |= is_inherited(name, value);
            moved |= is_moved(name, value);
        };
        n.attributes().filter(|a| read_ns(a.namespace())).for_each(|a| give(a.name(), a.value()));
        // usvg reads the first `style` of any namespace.
        n.attribute("style").into_iter().flat_map(simplecss::DeclarationTokenizer::from).for_each(|d| give(d.name, d.value));
        rules.iter().filter(|rule| rule_matches(rule, *n)).flat_map(|rule| &rule.declarations).for_each(|d| give(d.name, d.value));
        let takes = || svg_name(*n).is_some_and(|name| is_shape(name) || is_text(name) || name == "use");
        if moved || (inherits && takes()) {
            found.insert(n.id());
        }
        for to in held.to.get(*at).into_iter().flatten().filter(|_| inherits) {
            if let Some(taken) = taken.get_mut(*to) {
                *taken = true;
            }
        }
    }
    found
}

/// Is a side of the `transform-origin` `value` a percentage of the viewport, as `center` is? So is the one
/// that a single length leaves out.
pub(in crate::import) fn moves(value: &str) -> bool {
    let origin = svgtypes::TransformOrigin::from_str(value);
    origin.is_ok_and(|o| [o.x_offset, o.y_offset].iter().any(|side| side.unit == LengthUnit::Percent))
}

/// Is the length `value` a percentage? `default` when there is none that usvg can read.
fn is_percentage(value: Option<&str>, default: bool) -> bool {
    value.and_then(|v| svgtypes::Length::from_str(v).ok()).map_or(default, |length| length.unit == LengthUnit::Percent)
}

/// Does `n` give what it shows a viewport of its own? A `<use>` gives its size to the `<svg>` it shows too.
fn gives_viewport<'a, 'i>(n: XNode<'a, 'i>, measure: &Measure<'a, 'i>) -> bool {
    match svg_name(n) {
        Some("svg") => true,
        Some("use") => measure.target(n).is_some_and(|shown| matches!(svg_name(shown), Some("symbol" | "svg"))),
        _ => false,
    }
}

/// The width or the height of a viewport.
#[derive(Clone, Copy)]
enum Side {
    /// That of the viewport around it.
    Around,
    /// A number of pixels.
    Fixed(f64),
    /// Any other length: a part of the viewport around it, one in units of the font size, or one that may
    /// be too small or too large for usvg's numbers.
    Other,
}

impl Side {
    fn of(length: svgtypes::Length) -> Self {
        match length.unit {
            LengthUnit::None | LengthUnit::Px => Side::pixels(length.number),
            LengthUnit::Percent if length.number == 100.0 => Side::Around,
            _ => Side::Other,
        }
    }

    fn pixels(number: f64) -> Self {
        if (1e-20..=1e20).contains(&number) { Side::Fixed(number) } else { Side::Other }
    }

    /// Is it a whole number of pixels, or as large as the one around it ([`is_whole`])?
    fn is_whole(self) -> bool {
        match self {
            Side::Around => true,
            Side::Fixed(number) => is_whole(number),
            Side::Other => false,
        }
    }
}

/// Is `number` a whole one that usvg's numbers hold exactly, also added to another one and a hundred
/// times as large?
fn is_whole(number: f64) -> bool {
    number.fract() == 0.0 && number.abs() <= 1e5
}

/// The viewport that an element gives what it shows.
struct Viewport {
    corner: [f64; 2],
    sides: [Side; 2],
    /// Whether usvg computes a side from the one around it.
    computed: bool,
}

impl Viewport {
    /// That of `n`: the SVG, a nested `<svg>`, or a `<use>`. What a `<use>` doesn't give stays as it is
    /// around it.
    fn of(n: XNode) -> Self {
        let is_svg = svg_name(n) == Some("svg");
        let view_box = attribute(n, "viewBox").filter(|_| is_svg).and_then(|v| svgtypes::ViewBox::from_str(v).ok());
        if let Some(b) = view_box {
            return Self { corner: [b.x, b.y], sides: [b.w, b.h].map(Side::pixels), computed: false };
        }
        // usvg takes a side it can't read as 100%.
        let length = |name: &str| attribute(n, name).map(|v| svgtypes::Length::from_str(v).ok());
        let given = ["width", "height"].map(length);
        let sides = given.map(|side| side.flatten().map_or(Side::Around, Side::of));
        let place = |name: &str| match length(name) {
            Some(Some(svgtypes::Length { number, unit: LengthUnit::None | LengthUnit::Px })) => number,
            Some(_) => f64::NAN,
            None => 0.0,
        };
        let computed = given.iter().zip(&sides).any(|(given, side)| matches!(side, Side::Around) && (is_svg || given.is_some()));
        Self { corner: if is_svg { ["x", "y"].map(place) } else { [0.0; 2] }, sides, computed }
    }
}

/// At most how many sizes the viewports in the SVG have. `u64::MAX` when neither their lengths nor the
/// places they are in tell: what depends on the size counts at each use then, as it does in units of the
/// object's box.
fn sizes<'a, 'i>(measure: &Measure<'a, 'i>, held: &Held<'a, 'i>) -> u64 {
    // The SVG, then the elements that give a viewport of their own.
    let giving = held.elements.iter().enumerate().filter(|(at, n)| *at == 0 || gives_viewport(**n, measure));
    let (places, viewports): (Vec<usize>, Vec<Viewport>) = giving.map(|(at, n)| (at, Viewport::of(*n))).unzip();
    if places.len() < 2 {
        return 1;
    }
    [by_lengths(&viewports), by_places(&places, held)].into_iter().flatten().min().unwrap_or(u64::MAX)
}

/// How many sizes the lengths of `viewports`, of which the first is that of the SVG, come to at most.
/// `None` when a size may vary with the place.
fn by_lengths(viewports: &[Viewport]) -> Option<u64> {
    let nested = viewports.get(1..).unwrap_or_default();
    // usvg takes the sides from the corners, so that rounding may change one that doesn't start at 0, or
    // that is computed from another.
    let rounds = viewports.iter().any(|v| v.corner != [0.0; 2]) || nested.iter().any(|v| v.computed);
    if rounds && !viewports.iter().all(|v| v.corner.into_iter().all(is_whole) && v.sides.into_iter().all(Side::is_whole)) {
        return None;
    }
    // The sizes that one element gives, and all widths and heights given.
    let (mut whole, mut widths, mut heights) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut mixed = false;
    for viewport in nested {
        match viewport.sides {
            [Side::Other, _] | [_, Side::Other] => return None,
            [Side::Fixed(width), Side::Fixed(height)] => {
                whole.insert([width, height].map(f64::to_bits));
                widths.insert(width.to_bits());
                heights.insert(height.to_bits());
            }
            [Side::Fixed(width), Side::Around] => {
                mixed = true;
                widths.insert(width.to_bits());
            }
            [Side::Around, Side::Fixed(height)] => {
                mixed = true;
                heights.insert(height.to_bits());
            }
            [Side::Around, Side::Around] => {}
        }
    }
    // With the one of the SVG. Where an element gives one side only, the other may be any of those given.
    let [whole, widths, heights] = [whole.len(), widths.len(), heights.len()].map(|n| n as u64 + 1);
    Some(if mixed { widths.saturating_mul(heights) } else { whole })
}

/// How many times usvg draws in a viewport of one of the elements at `places`. `None` when one is in a
/// resource, or may be in what an `<feImage>` shows: usvg may convert those any number of times.
fn by_places(places: &[usize], held: &Held) -> Option<u64> {
    let is_resource = |n: &XNode| matches!(svg_name(*n), Some("pattern" | "mask" | "clipPath" | "marker" | "filter"));
    if held.elements.iter().any(|n| svg_name(*n) == Some("feImage")) {
        return None;
    }
    let again = held.times_in(&held.elements.iter().map(is_resource).collect::<Vec<bool>>());
    places.iter().try_fold(0u64, |sum, at| {
        let times = held.times.get(*at).filter(|_| again.get(*at) == Some(&0))?;
        Some(sum.saturating_add(*times))
    })
}

impl<'a, 'i> Reader<'a, 'i, '_> {
    /// May usvg read the size of the viewport for element `n` itself, in the part at index `at`? What the
    /// drawing itself (the first part) reads makes no difference, nor does any of it in a single viewport.
    pub(super) fn reads_viewport(&self, at: usize, n: XNode<'a, 'i>) -> bool {
        at != 0 && self.viewports.sizes > 1 && (self.viewports.styled.contains(&n.id()) || self.has_percentage(n))
    }

    /// Does `n` have a length that is a percentage of the viewport, given or not?
    fn has_percentage(&self, n: XNode<'a, 'i>) -> bool {
        is_stretched(n, |name| self.linked_attribute(n, name)).unwrap_or_else(|| {
            let given = n.attributes().any(|a| read_ns(a.namespace()) && LENGTHS.contains(&a.name()) && a.value().contains('%'));
            given || (gives_viewport(n, self.measure) && ["width", "height"].iter().any(|side| is_percentage(attribute(n, side), true)))
        })
    }

    /// At most how many times usvg converts each part that it keeps: once for each size of viewport when
    /// the part, or one it leads to, reads the viewport. `back` holds the parts that lead to each.
    pub(super) fn most_kept(&self, back: &[Vec<usize>]) -> Vec<u64> {
        let mut most = vec![1; self.parts.len()];
        let mut stack: Vec<usize> = self.relative.iter().enumerate().filter(|(_, reads)| **reads).map(|(at, _)| at).collect();
        let mut seen = HashSet::new();
        while let Some(at) = stack.pop() {
            if let Some(n) = most.get_mut(at).filter(|_| seen.insert(at)) {
                *n = self.viewports.sizes;
                stack.extend(back.get(at).into_iter().flatten());
            }
        }
        most
    }
}

#[cfg(test)]
mod tests {
    use usvg::roxmltree::Document;

    use super::super::{Listed, Reuse, measure};

    /// `art` in viewport number `i`.
    type Holder = fn(usize, &str) -> String;

    const RECT: &str = "<rect width='2' height='2'/>";
    const STOPS: &str = "<stop/><stop offset='1' stop-color='red'/>";
    const PATTERN: &str = "patternUnits='userSpaceOnUse' height='4'";
    /// A viewport of another width each.
    const WIDTHS: Holder = |i, art| format!("<svg width='{i}' height='2'>{art}</svg>");

    fn svg(body: &str) -> String {
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>{body}</svg>")
    }

    fn measured(body: &str) -> Reuse {
        measure(&Document::parse(&svg(body)).unwrap()).unwrap()
    }

    /// `art` in each of the viewports 1 to `n`.
    fn shown(n: usize, holder: Holder, art: &str) -> String {
        (1..=n).map(|i| holder(i, art)).collect()
    }

    /// A rectangle that takes the resource `r` by the property `prop`.
    fn user(prop: &str) -> String {
        format!("<rect width='1' height='1' {prop}='url(#r)'/>")
    }

    /// One resource of each of [`Listed::KINDS`] with the length `w`, and the property that takes it.
    fn resources(w: &str) -> [(&'static str, String); 6] {
        [
            ("fill", format!("<pattern id='r' width='4' {PATTERN}><rect width='{w}' height='2'/></pattern>")),
            ("fill", format!("<linearGradient id='r' x2='{w}' gradientUnits='userSpaceOnUse'>{STOPS}</linearGradient>")),
            ("stroke", format!("<radialGradient id='r' cx='1' cy='1' r='{w}' gradientUnits='userSpaceOnUse'>{STOPS}</radialGradient>")),
            ("clip-path", format!("<clipPath id='r'><rect width='{w}' height='2'/></clipPath>")),
            ("mask", format!("<mask id='r' x='0' y='0' width='{w}' height='2' maskUnits='userSpaceOnUse'>{RECT}</mask>")),
            (
                "filter",
                format!("<filter id='r' x='0' y='0' width='4' height='4' filterUnits='userSpaceOnUse'><feFlood width='{w}' height='2'/></filter>"),
            ),
        ]
    }

    /// How many resources of the kind at index `kind` of [`Listed::KINDS`] are counted in `body`, and how
    /// many usvg makes.
    fn made(kind: usize, body: &str) -> (u64, u64) {
        let tree = usvg::Tree::from_str(&svg(body), &usvg::Options::default()).unwrap();
        let all = [
            tree.patterns().len(),
            tree.linear_gradients().len(),
            tree.radial_gradients().len(),
            tree.clip_paths().len(),
            tree.masks().len(),
            tree.filters().len(),
        ];
        (measured(body).listed.0[kind].1, all[kind] as u64)
    }

    /// How many more are counted, and made, when a length of the resource is a percentage. `art` shows the
    /// [`user`] it gets.
    fn more(kind: usize, art: impl Fn(&str) -> String) -> (u64, u64) {
        let [percent, plain] = ["50%", "2"].map(|w| {
            let (prop, resource) = &resources(w)[kind];
            made(kind, &format!("{resource}{}", art(&user(prop))))
        });
        (percent.0 - plain.0, percent.1 - plain.1)
    }

    #[test]
    fn a_resource_with_a_percentage_counts_for_each_size_of_viewport() {
        let sizes: [Holder; _] = [
            WIDTHS,
            |i, art| format!("<svg width='2' height='2' viewBox='0 0 2 {i}.5'>{art}</svg>"),
            |i, art| format!("<svg height='{i}'>{art}</svg>"),
            |i, art| format!("<symbol id='s{i}'>{art}</symbol><use href='#s{i}' width='{i}.5' height='2'/>"),
            |i, art| format!("<metadata><svg id='s{i}'>{art}</svg></metadata><use href='#s{i}' width='{i}'/>"),
            |i, art| format!("<svg width='{i}0%' height='2'>{art}</svg>"),
            |i, art| format!("<svg width='{i}em' height='2'>{art}</svg>"),
        ];
        for (kind, name) in Listed::KINDS.iter().enumerate() {
            for (way, holder) in sizes.into_iter().enumerate() {
                assert_eq!(more(kind, |art| shown(9, holder, art)), (8, 8), "{name}, {way}");
            }
            // All of one size: that of the SVG counts too.
            assert_eq!(more(kind, |art| shown(9, |_, art| format!("<svg width='2' height='2'>{art}</svg>"), art)), (1, 0), "{name}");
            // Rounding in usvg gives this one size more than one value.
            let (counted, rounded) = more(kind, |art| shown(9, |i, art| format!("<svg x='0.{i}' width='2' height='2'>{art}</svg>"), art));
            assert!(counted == 8 && rounded > 0, "{name}: {counted}, {rounded}");
            // One viewport has one size, whatever its lengths are, unless it is in a resource.
            let one = |art: &str| format!("<svg x='0.1' width='2.5em' height='2'>{}</svg>", art.repeat(9));
            assert_eq!(more(kind, one), (1, 0), "{name}");
            let inside = |art: &str| format!("<pattern id='p' width='4' {PATTERN}>{}</pattern><rect width='1' height='1' fill='url(#p)'/>", one(art));
            assert_eq!(more(kind, inside), (8, 0), "{name}");
            let with_image = |art: &str| format!("<filter id='f'><feImage href='#x'/></filter>{}", one(art));
            assert_eq!(more(kind, with_image), (8, 0), "{name}");
        }
        // The pattern and its rectangle, for all but the first of the viewports.
        let [percent, plain] = ["50%", "2"].map(|w| measured(&(resources(w)[0].1.clone() + &shown(100, WIDTHS, &user("fill")))).converted);
        assert_eq!((percent, plain), (99 * 2, 0));
    }

    /// The percentage may be in what a resource uses or takes from another, come from around it or from a
    /// style, or stand for a length that isn't given or can't be read.
    #[test]
    fn percentages_count_wherever_they_are() {
        let pattern = |rect: &str| format!("<pattern id='r' width='4' {PATTERN}>{rect}</pattern>");
        for (kind, prop, resource) in [
            (0, "fill", format!("<pattern id='r' width='50%' {PATTERN}>{RECT}</pattern>")),
            (0, "fill", format!("<pattern id='r' href='#o'/><pattern id='o' width='50%' {PATTERN}>{RECT}</pattern>")),
            (0, "fill", format!("<pattern id='r' href='#o' width='4' {PATTERN}/><pattern id='o'><rect width='50%' height='2'/></pattern>")),
            (0, "fill", format!("<clipPath id='c'><circle r='50%'/></clipPath>{}", pattern(&format!("<g clip-path='url(#c)'>{RECT}</g>")))),
            (0, "fill", format!("<g stroke='red' stroke-width='5%'>{}</g>", pattern(RECT))),
            (0, "fill", pattern("<rect width='2' height='2' style='stroke:red;stroke-width:5%'/>")),
            (0, "fill", pattern("<rect width='2' height='2' style='transform-origin:center'/>")),
            // The side it leaves out is at the center.
            (0, "fill", pattern("<rect width='2' height='2' transform-origin='1'/>")),
            (0, "fill", format!("<style>rect{{transform-origin:50% 0}}</style>{}", pattern(RECT))),
            (0, "fill", pattern(&format!("<svg viewBox='0 0 4 4'>{RECT}</svg>"))),
            (1, "fill", format!("<linearGradient id='r' gradientUnits='userSpaceOnUse'>{STOPS}</linearGradient>")),
            (1, "fill", format!("<linearGradient id='r' gradientUnits='userSpaceOnUse' x2='wide'>{STOPS}</linearGradient>")),
            (
                1,
                "fill",
                format!(
                    "<linearGradient id='r' href='#o' gradientUnits='userSpaceOnUse' x2='2'/><linearGradient id='o' y1='50%'>{STOPS}</linearGradient>"
                ),
            ),
            (2, "fill", format!("<radialGradient id='r' gradientUnits='userSpaceOnUse'>{STOPS}</radialGradient>")),
            (4, "mask", format!("<mask id='r' maskUnits='userSpaceOnUse'>{RECT}</mask>")),
            (5, "filter", "<filter id='r' filterUnits='userSpaceOnUse'><feFlood/></filter>".to_string()),
        ] {
            let (counted, made) = made(kind, &(resource.clone() + &shown(9, WIDTHS, &user(prop))));
            assert!(counted >= 9 && made == 9, "{resource}: {counted}, {made}");
        }
        let linear = format!(
            "<linearGradient id='r' href='#m' gradientUnits='userSpaceOnUse'/><radialGradient id='m' href='#o'/><linearGradient id='o' x2='2'>{STOPS}</linearGradient>"
        );
        let radial = format!(
            "<radialGradient id='r' href='#m'/><linearGradient id='m' href='#o' gradientUnits='userSpaceOnUse'/><radialGradient id='o' cx='1' cy='1' r='2'>{STOPS}</radialGradient>"
        );
        for (kind, gradient) in [(1, linear), (2, radial)] {
            assert_eq!(made(kind, &(gradient + &shown(9, WIDTHS, &user("fill")))), (9, 9));
        }
    }

    /// One that usvg doesn't read for a resource leaves the count as it is.
    #[test]
    fn percentages_elsewhere_do_not_count() {
        let count = |before: &str| {
            let pattern = format!("<pattern id='r' width='4' {PATTERN}>{RECT}</pattern>");
            made(0, &format!("{before}{pattern}{}", shown(9, WIDTHS, &user("fill"))))
        };
        let alone = count("");
        assert_eq!(alone.1, 1);
        for before in [
            "<style>circle,.none{stroke-width:5%;transform-origin:center}</style><circle r='1'/>",
            "<g style='stroke-width:5%;transform-origin:center'><circle r='50%'/></g>",
            "<pattern id='o' width='50%' height='4'><circle r='50%'/></pattern>",
        ] {
            assert_eq!(count(before), alone, "{before}");
        }
        // These hold nothing that takes the stroke width from around them.
        for kind in [1, 2, 5] {
            let (prop, resource) = &resources("2")[kind];
            let body = format!("<g stroke-width='5%'>{resource}</g>{}", shown(9, WIDTHS, &user(prop)));
            assert_eq!(made(kind, &body), (1, 1), "{}", Listed::KINDS[kind]);
        }
    }
}
