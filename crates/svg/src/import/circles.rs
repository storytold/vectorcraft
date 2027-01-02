//! Circles of patterns, masks, clip paths and filters, and how many times usvg converts each,
//! found in the XML before usvg runs.
//!
//! usvg converts a pattern, mask, clip path or filter where it is used, with all it holds, by
//! recursion. One that holds something using it again, directly or through others, is converted
//! without end and overflows the stack (an abort, not an error). usvg leaves out links of the
//! shortest circles only: a resource that uses itself, and two of one kind that use each other by
//! the same property. An SVG that draws any other circle is refused here.
//!
//! What counts is what usvg 0.48.1 converts (`parser/converter.rs` and the modules it calls):
//! * a drawn element's `clip-path`, `mask` and `filter`, and the `fill`, `stroke` and markers of
//!   the shapes and text, which may come from outside the pattern, mask or image they are in;
//! * the clip path of a clip path and the mask of a mask;
//! * the content a pattern or filter takes from another one it links to by `href`;
//! * the element a `feImage` shows.
//!
//! In a clip path only the `clip-path` of the shapes, text and `<use>`s directly in it counts. A
//! marker is never drawn inside itself, so a circle of markers ends after each was drawn once; one
//! is refused only when they nest too deep together, with the circles they lead to and the parts
//! between. Art beside the element that uses the next one isn't around it. A pattern, mask, clip path or filter in a circle with markers is converted again for
//! each of them, so such a circle is refused. A circle that nothing drawn leads to is never
//! converted, so an SVG with one is read.
//!
//! usvg also goes along the `href`s of a pattern, gradient or filter for what it doesn't give itself.
//! It stops at one that links to itself or back to the first. A circle further along has no end.
//! An SVG that draws a resource leading to one is measured as endless, also when that resource gives all
//! usvg looks for; `links` opens the circle then, and what it leaves is measured again.
//!
//! An id names the last element that has it, except for a `<use>`, which shows the first
//! (`budget`). Values follow usvg's own cascade: presentation attributes, then the style sheets'
//! rules, then the `style` attribute. Where usvg's choice depends on more than is kept here (an
//! invalid shape or transform, a pattern without a size, a `switch`, `systemLanguage` and the other
//! conditions, `inherit`), every possible link counts. So do three rare links usvg leaves out: a
//! `filter` inside the filter it names, one back to a resource from a resource inside another, and
//! the markers of a shape whose `visibility` hides it.
//!
//! Without a circle a resource can still be converted very many times: when each of a chain of
//! masks uses the next one twice, every mask doubles the conversions of those after it. usvg keeps
//! what it converted, for the next use, only for a pattern, and for a mask, clip path or filter
//! whose units are all `userSpaceOnUse`; the others, markers and what a `feImage` shows are
//! converted again at each use. Even what it keeps is read again at each use, by usvg to list the
//! resources of its tree and by the import. One that comes out empty isn't kept itself, but is
//! converted again at each use with the resources in it, which are; so what a kept one uses counts
//! at each of its uses, unless it holds a plain shape and can't come out empty. usvg converts a
//! paint for a `<use>` too, but makes nothing of it: that counts as read. A pattern whose units
//! aren't all `userSpaceOnUse` is copied at each use. What has percentages of the viewport is
//! converted once for each size of viewport it is used in (`viewports`).
//! Both are counted here without converting anything ([`Reuse`]): the elements made
//! converting resources, copies included, and the elements read in them at each use. Each part's
//! uses are added up once, after those of all the parts that lead to it. The import makes a pattern
//! usvg keeps once, so the elements read again in one count for less when they use no resource
//! ([`LISTED_READS`]). An element with a long value counts as one for every [`ELEMENT_BYTES`] the
//! value may take once read. An SVG past the limits of [`Cost`] is refused.
//!
//! What usvg does besides counts in the same two sums, as the elements it could make or read
//! meanwhile:
//! * the curves of arcs with very large radii (`curves`);
//! * the dashes of a shape, copied for each marker drawn on it;
//! * the stops of a gradient, copied for each shape unless its units are `userSpaceOnUse`, and read
//!   again for each shape when usvg makes a plain color of the gradient;
//! * taking stops with one offset out of a gradient, for which usvg moves all those after them;
//! * the patterns and gradients copied for shapes that take them by `context-fill` or
//!   `context-stroke`, and the long dashes copied with them;
//! * the long values of what `<use>`s copy outside every resource, and of paths that text follows;
//! * the long dashes and fonts each shape and text takes from itself, the elements around it or a
//!   style sheet, once more for each piece of a text ([`Reader::pieces`]);
//! * the pieces of a text, where it has more than one, and its paints for each and for each line
//!   under, over or through it;
//! * following the `href`s of a pattern or filter to others, for each use of it;
//! * looking for each resource among those listed before it, and for resources that name one
//!   another, drawn or not, and the `filter` of what each `feImage` shows (`searches`);
//! * looking for the element each `<tref>` names, and going through what each `<use>` shows for other
//!   `<use>`s (`searches`);
//! * reading long values, such as a paint or a marker, again for each element that takes them
//!   (`values`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use usvg::roxmltree;

use super::budget::{Cost, ELEMENT_BYTES, MAX_WALKED, Measure, Shows, XLINK_NS, is_part, link_of, rule_matches, shown_id, svg_name, tref_id};
use super::scan::Names;
use super::{MAX_NODES, SVG_NS, XNode};
use crate::{MAX_ELEMENT_DEPTH, SvgError, chunks};
use curves::Curves;
use searches::Held;
use values::Reads;
use viewports::Viewports;

mod curves;
pub(super) mod outside;
mod searches;
mod values;
pub(super) mod viewports;

/// The properties read of each element, by index.
const PROPS: [&str; 10] = ["fill", "stroke", "marker-start", "marker-mid", "marker-end", "clip-path", "mask", "filter", "display", "text-decoration"];
const STROKE: usize = 1;
const MARKER_MID: usize = 3;
const CLIP: usize = 5;
const MASK: usize = 6;
const FILTER: usize = 7;
const DISPLAY: usize = 8;
const DECORATION: usize = 9;

/// The element each property's `url()` has to name, by the property's index.
const SERVERS: [&str; 8] = ["pattern", "pattern", "marker", "marker", "marker", "clipPath", "mask", "filter"];

/// The properties usvg drops links of that make the shortest circles.
const BREAKABLE: [usize; 4] = [0, STROKE, CLIP, MASK];

/// The properties whose whole value usvg copies: the dashes into each shape and text it converts,
/// the fonts and their variations into each text.
fn copied_kind(property: &str) -> Option<usize> {
    match property {
        "stroke-dasharray" => Some(0),
        "font-family" | "font" => Some(1),
        "font-variation-settings" => Some(2),
        _ => None,
    }
}

/// The bytes of the longest value of each [`copied_kind`], of those that are long ([`is_long`]).
type Longest = [u64; 3];

/// Does a value of `bytes` bytes count for more than one element?
fn is_long(bytes: u64) -> bool {
    bytes.saturating_mul(VALUE_BYTES) > ELEMENT_BYTES
}

/// What `bytes` bytes of values count as, in [`SHARES`] of an element.
fn shares_of(bytes: u64) -> u64 {
    bytes.saturating_mul(VALUE_BYTES * SHARES) / ELEMENT_BYTES
}

/// The attributes whose whole value usvg copies into what it makes of their element.
const DATA: [&str; 9] = ["d", "points", "values", "kernelMatrix", "tableValues", "id", "result", "in", "in2"];

/// The memory a byte of those values may take once read (bytes): a line of two bytes in a path
/// takes nine, and a short arc more than a hundred.
const VALUE_BYTES: u64 = 8;

/// How many elements in a filter count as one element made: each takes about 500 bytes.
const FILTER_ELEMENTS: u64 = ELEMENT_BYTES / 512;

/// The bytes of a value each function in a `filter` counts as: usvg makes a filter of about 500
/// bytes for it.
const FUNCTION_BYTES: usize = 512 / VALUE_BYTES as usize;

/// The parts of an element that what is smaller counts in, added up before it is rounded.
const SHARES: u64 = 512;

/// What a stop of a gradient counts as in [`SHARES`]: usvg copies its 16 bytes.
const STOP: Size = Size { made: SHARES * 16 / ELEMENT_BYTES, read: SHARES / 64 };

/// How many reads of an element in a simple pattern usvg keeps ([`Reader::is_simple`]) count as one,
/// after the first: VectorCraft's own number. usvg goes over the element four times to list
/// resources, and makes nothing of it.
const LISTED_READS: u64 = 4;

/// At most how many attributes usvg looks for along the `href`s of a pattern or filter, about.
const LINKED_ATTRIBUTES: u64 = 8;

/// How many usvg looks for along those of a radial gradient before it finds that its radius isn't more
/// than 0: its units, its radius and the radius it starts at.
const RADIAL_ATTRIBUTES: u64 = 3;

/// At most how many it looks for along those of a gradient it keeps, its stops included.
const GRADIENT_ATTRIBUTES: u64 = 10;

/// How many of [`PROPS`], from the first, pass to the elements inside.
const INHERITED: usize = 5;
/// How many of those are paints.
const PAINTS: usize = 2;

/// The properties an element takes only by `inherit`, and only from the element it is in.
const TAKEN: [usize; 3] = [CLIP, MASK, FILTER];

/// Most times [`Reader::marker_depths`] looks at each link of a circle of markers, on average, while it
/// follows the ways through it, whose number can double with each marker.
const LINK_LOOKS: usize = 256;
/// Most looks in one SVG: each link of one with many links gets fewer, but at least one.
const LOOKS: usize = 200_000;

/// The value an element gives a property itself.
#[derive(Clone, Copy, Default)]
struct Own<'a> {
    /// Its last value other than `inherit`.
    value: Option<&'a str>,
    important: bool,
    /// At least one declaration gives `inherit`.
    inherits: bool,
    /// The winning declaration gives `inherit`.
    takes_inherited: bool,
}

impl<'a> Own<'a> {
    fn give(&mut self, value: &'a str, important: bool) {
        let inherits = value == "inherit";
        self.inherits |= inherits;
        // An `!important` value is replaced by no later one.
        if !self.important {
            (self.value, self.important) = if inherits { (None, false) } else { (Some(value), important) };
            self.takes_inherited = inherits;
        }
    }
}

/// Something usvg converts: a resource, or (`shown`) an element with its own properties, as the
/// document's root and what a `feImage` shows are.
#[derive(Clone, Copy)]
struct Part<'a, 'i> {
    node: XNode<'a, 'i>,
    shown: bool,
}

/// That converting one part converts another (indexes into [`Reader::parts`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Link {
    from: usize,
    to: usize,
    /// The index of the property that makes it, when an element inside `from` (or `from` itself)
    /// gives that property itself. usvg looks for the circles it breaks among these.
    own: Option<usize>,
    kind: Kind,
}

/// How one part uses another.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    /// It takes the content of the other as its own, so usvg converts that content for it also when
    /// it keeps the other.
    Content,
    /// Its shapes or text are painted with the other, a pattern or gradient, by the property at this
    /// index.
    Paint(usize),
    Other,
}

impl Kind {
    /// Of a link by the property at index `prop`.
    fn of(prop: usize) -> Kind {
        if prop < PAINTS { Kind::Paint(prop) } else { Kind::Other }
    }
}

/// How many times a part uses another, and how deep in it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Times {
    /// In what usvg makes of the part.
    used: u64,
    /// By `<use>`s, for which usvg converts a paint but draws nothing with it.
    looked_up: u64,
    /// By a `<use>` or a shape with markers: what they show may take the paint as its own, by
    /// `context-fill` or `context-stroke`.
    lent: bool,
    /// How deep in the part the deepest element is that uses it, from 1 for the part itself.
    level: usize,
}

impl Times {
    /// `n` times, by an element at `level`.
    fn used(n: u64, level: usize) -> Times {
        Times { used: n, level, ..Times::default() }
    }

    fn add(&mut self, other: Times) {
        self.used = self.used.saturating_add(other.used);
        self.looked_up = self.looked_up.saturating_add(other.looked_up);
        self.lent |= other.lent;
        self.level = self.level.max(other.level);
    }

    /// `n` times as many.
    fn by(self, n: u64) -> Times {
        Times { used: self.used.saturating_mul(n), looked_up: self.looked_up.saturating_mul(n), ..self }
    }

    /// `n` parts of `all` of it, rounded up.
    fn share(self, n: u64, all: u64) -> Times {
        let of = |times: u64| u64::try_from((u128::from(times) * u128::from(n)).div_ceil(u128::from(all.max(1)))).unwrap_or(u64::MAX);
        Times { used: of(self.used), looked_up: of(self.looked_up), ..self }
    }
}

/// What usvg does with a part besides making and reading its elements, each time it makes it.
#[derive(Clone, Copy, Debug, Default)]
struct More {
    /// In [`SHARES`] of an element, what the curves of its arcs and its stops count as, and in the
    /// document's root the long values `<use>`s copy and shapes and text take: the root's elements
    /// themselves are counted elsewhere.
    size: Size,
    /// In [`SHARES`] of an element read, what usvg does only when it converts the part, and not when
    /// it takes one it kept: reading the curves of arcs and stops, taking stops out, and copying
    /// dashes for markers and `<use>`s.
    converting: u64,
    /// How many shapes and spans in it take the fill, and the stroke, of the `<use>` or the shape
    /// with markers they are shown for.
    borrowed: [u64; PAINTS],
    /// How many times usvg copies both of those besides: for each `<use>`, nested `<svg>` and shape
    /// with markers in it, and for a clip path or what a `feImage` shows.
    passed: u64,
    /// The clip paths usvg makes of its own, for a nested `<svg>`, a symbol, an image that is cut off
    /// or the markers of a shape, and how often it looks for one.
    clips: Size,
    /// The filters it makes for filter functions.
    filters: u64,
}

/// How often usvg converts the patterns, masks, clip paths, filters and markers of an SVG.
#[derive(Clone, Debug, Default)]
pub(super) struct Reuse {
    /// The elements made converting them again: `budget` counts each once.
    converted: u64,
    /// The elements read in them, at each use.
    walked: u64,
    /// Those of `walked` read again in simple patterns usvg keeps ([`Reader::is_simple`]), which the
    /// import reads once: only usvg goes over them, to list the resources of its tree.
    reread: u64,
    /// The elements read that usvg's searches of the SVG for resources that use themselves count as.
    searched: u64,
    /// The resources in the tree usvg makes.
    listed: Listed,
    /// What usvg does with an image inside them, by its `href`, besides what it does with it each
    /// time it asks for it.
    images: HashMap<String, Usage>,
    /// The `<use>`s it reads that show nothing because they link to art outside the SVG.
    pub(super) outside: usize,
}

impl Reuse {
    /// What an SVG of `elements` elements costs besides those: the document, or an SVG image usvg
    /// uses as `usage` tells.
    pub(super) fn cost(&self, elements: u64, usage: Usage) -> Cost {
        let of = |times: u64, resources: u64| resources.saturating_mul(times).saturating_add(elements.saturating_mul(times.saturating_sub(1)));
        let walked = self.walked.saturating_sub(self.reread).saturating_add(self.reread.div_ceil(LISTED_READS));
        Cost {
            converted: of(usage.copies, self.converted),
            walked: of(usage.reads, walked),
            // usvg searches it once, when it reads it.
            searched: self.searched,
            listed: self.listed.within(usage),
            ..Cost::default()
        }
    }

    /// `spent`, what the elements of the document cost ([`super::budget::check`]), with what usvg makes of its
    /// resources, when all that is within the limits of import.
    pub(super) fn within_limits(&self, spent: Cost) -> Result<Cost, SvgError> {
        spent.add(self.cost(spent.elements, Usage::ONCE)).conversions_within(vectorcraft_render::installed_memory())
    }

    /// What usvg does with the images of the SVG, itself used as `usage` tells.
    pub(super) fn into_images(self, usage: Usage) -> Images {
        Images { by_href: self.images.into_iter().map(|(href, image)| (href, image.within(usage))).collect(), other: usage }
    }
}

/// What usvg does with the images of an SVG.
pub(super) struct Images {
    /// All together with those of an `href`, where that is more than `other` each time it asks.
    by_href: HashMap<String, Usage>,
    /// With an image each time it asks for it.
    other: Usage,
}

impl Images {
    /// What usvg does with the image it asks for by `href`. All that it does with those of the
    /// `href` counts for the first.
    pub(super) fn ask(&mut self, href: &str) -> Usage {
        self.by_href.remove(href).unwrap_or(self.other)
    }
}

impl Default for Images {
    fn default() -> Images {
        Images { by_href: HashMap::new(), other: Usage::ONCE }
    }
}

/// How many times usvg copies and reads what it makes of an image it asks for once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Usage {
    copies: u64,
    reads: u64,
}

impl Usage {
    pub(super) const ONCE: Usage = Usage { copies: 1, reads: 1 };

    fn within(self, outer: Usage) -> Usage {
        Usage { copies: self.copies.saturating_mul(outer.copies), reads: self.reads.saturating_mul(outer.reads) }
    }
}

/// Where an element being read stands.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Child,
    /// What a `<use>` shows.
    Used,
    /// Inside a `<text>`.
    Text,
}

/// An element that gives a value to those in it, and whether it is part of a copy a `<use>` makes.
type Source<'a, 'i> = (XNode<'a, 'i>, bool);

/// The element that gives an inherited property: `None` when nothing inside the part gives it.
type Giver<'a, 'i> = Option<Source<'a, 'i>>;

/// The resources one value names, each with how many times it does.
type Named<'a, 'i> = Rc<[(XNode<'a, 'i>, u64)]>;

/// Where the `href`s of a pattern, gradient or filter lead.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// To one that has no other to link to, or links to itself.
    Ends,
    /// Through others back to it, where usvg stops.
    Back,
    /// Into a circle it isn't in, which usvg follows without end.
    Endless,
}

/// The resources along the `href`s of one, itself included.
#[derive(Clone, Copy, Default)]
struct Along {
    all: u64,
    /// What reading the long values they give counts as, in [`SHARES`] of an element read.
    reads: u64,
}

impl Along {
    /// With one more whose values count as `reads`.
    fn with(self, reads: u64) -> Along {
        Along { all: self.all + 1, reads: self.reads.saturating_add(reads) }
    }
}

/// The stops of a gradient, as usvg reads them.
#[derive(Clone, Copy, Default)]
struct Stops {
    all: u64,
    /// Those usvg takes out, because the stops on both sides of them have the same offset.
    repeated: u64,
    /// Those and the ones it may take out, as the three offsets are close together.
    close: u64,
    /// The other elements in the gradient.
    others: u64,
    /// What reading the long values of all of them counts as, in [`SHARES`] of an element read.
    reads: u64,
}

impl Stops {
    fn of(gradient: XNode) -> Stops {
        // usvg takes numbers as the same that differ by less.
        let near = |a: f32, b: f32| (a - b).abs() <= 4.0 * f32::EPSILON;
        let (mut stops, mut offset, mut before) = (Stops::default(), 0.0, [f32::NAN; 2]);
        for n in gradient.children().filter(is_part) {
            if svg_name(n) != Some("stop") {
                stops.others += 1;
                continue;
            }
            stops.all += 1;
            // A stop without an offset has that of the one before.
            offset = match attribute(n, "offset").map(str::parse) {
                Some(Ok(svgtypes::Length { number, unit: svgtypes::LengthUnit::None })) => number,
                Some(Ok(svgtypes::Length { number, unit: svgtypes::LengthUnit::Percent })) => number / 100.0,
                _ => offset,
            };
            let at = (offset as f32).clamp(0.0, 1.0);
            stops.repeated += u64::from(before == [at; 2]);
            stops.close += u64::from(near(before[0], before[1]) && near(before[1], at));
            before = [before[1], at];
        }
        stops
    }
}

/// An element still to read in a part.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Step<'a, 'i> {
    node: XNode<'a, 'i>,
    place: Place,
    /// What gives each inherited property around it.
    around: [Giver<'a, 'i>; INHERITED],
    /// What gives it each of [`TAKEN`] for `inherit`, where it gives that ([`Reader::givers`]). In a
    /// copy that is the `<use>`, and not what is around the element in the SVG.
    taken: [Option<usize>; TAKEN.len()],
    /// Whether it is part of a copy a `<use>` makes.
    copied: bool,
}

struct Reader<'a, 'i, 'm> {
    measure: &'m Measure<'a, 'i>,
    /// The elements usvg makes something of.
    held: &'m Held<'a, 'i>,
    /// The style sheets' rules that give any of [`PROPS`].
    rules: Vec<&'m simplecss::Rule<'a>>,
    /// The last element usvg makes with each id: a span may be one in the copy of a text.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    /// The ids more than one element has.
    repeated: HashSet<&'a str>,
    own: HashMap<roxmltree::NodeId, [Own<'a>; PROPS.len()]>,
    /// The elements that give a value for `inherit`, each with the next one, by index, when it gives
    /// `inherit` too: then the value may be from either.
    givers: Vec<(Source<'a, 'i>, Option<usize>)>,
    giver_at: HashMap<(Source<'a, 'i>, Option<usize>), usize>,
    /// The elements whose `filter` usvg drops: a `feImage` of that filter shows them.
    unfiltered: HashSet<roxmltree::NodeId>,
    parts: Vec<Part<'a, 'i>>,
    /// How deep the elements in each part read are, and the part itself.
    heights: Vec<usize>,
    /// The size of each part read, without the parts it uses.
    sizes: Vec<Size>,
    /// What else usvg does with each part read.
    more: Vec<More>,
    /// The curves of the shapes looked at, and what their relative lengths are of.
    curves: HashMap<roxmltree::NodeId, Curves>,
    base: curves::Base,
    /// The stops of each gradient looked at.
    stops: HashMap<roxmltree::NodeId, Stops>,
    /// What the value an element gives the property at an index names.
    named: HashMap<(roxmltree::NodeId, usize), Named<'a, 'i>>,
    /// What [`Reader::way`] found for each resource looked at.
    ways: HashMap<roxmltree::NodeId, (Way, Along)>,
    /// What reading the long values of each element counts as, of those with any.
    reads: HashMap<roxmltree::NodeId, Reads>,
    /// The parts whose `href`s usvg would follow without end.
    lost: HashSet<usize>,
    /// Whether each element looked at has a marker by the property at an index, its own or one from
    /// around it.
    marked: HashMap<(roxmltree::NodeId, usize), bool>,
    /// The functions in the `filter` of each element looked at that has one, and those of them that
    /// aren't links.
    functions: HashMap<roxmltree::NodeId, (u64, u64)>,
    /// Whether a `<use>` or a shape with markers may lend the fill lent to it as its stroke, or the
    /// other way around.
    crosses: bool,
    /// The bytes of the longest dashes a `<use>` or a shape with markers may lend with its stroke.
    lent: u64,
    /// The elements looked at along the `href`s of resources, and the resources a value names after
    /// its first.
    looked: Cell<u64>,
    /// The images each part read shows, and how many times.
    images: Vec<HashMap<XNode<'a, 'i>, u64>>,
    /// The longest values elements may take from the style sheets or around a copy.
    longest: Longest,
    /// The longest values each element gives or may take from those around it, when they are long.
    longest_at: HashMap<roxmltree::NodeId, Longest>,
    /// What each method of the name found for the texts and spans looked at.
    pieces: HashMap<roxmltree::NodeId, u64>,
    all_pieces: HashMap<roxmltree::NodeId, u64>,
    /// [`places`] of each of them.
    places: HashMap<roxmltree::NodeId, u64>,
    /// Whether anything in the SVG may ask for a line at a text.
    lined: bool,
    /// The first element of each id, in an SVG with a `<tref>`: it shows the text of one.
    texts: HashMap<&'a str, XNode<'a, 'i>>,
    /// The characters in each of those looked at.
    characters: HashMap<roxmltree::NodeId, u64>,
    /// Whether the sizes of all view boxes are ones usvg can square ([`has_even_boxes`]).
    even_boxes: bool,
    /// Whether each part read is never empty where usvg converts it ([`Reader::is_filled`]).
    filled: Vec<bool>,
    /// The same of the content of each resource looked at for it.
    plain_in: HashMap<roxmltree::NodeId, bool>,
    /// Whether each part read is a pattern whose elements use no resource ([`Reader::is_simple`]).
    simple: Vec<bool>,
    /// The same of the content of each pattern looked at for it.
    simple_in: HashMap<roxmltree::NodeId, bool>,
    viewports: Viewports,
    /// Whether each part read has lengths that may be percentages of the viewport
    /// ([`Reader::reads_viewport`]).
    relative: Vec<bool>,
    /// Whether nothing but an element itself and those around it can drop it from what is drawn.
    plain: bool,
    /// In the part being read, what gives a property around an element, or a copy of it, that gives
    /// it both `inherit` and a value, and how many times: what is inside takes either.
    outer: HashMap<(roxmltree::NodeId, bool, usize), HashMap<Giver<'a, 'i>, u64>>,
    /// Whether the SVG has a marker.
    markers: bool,
    /// How many times a `marker-mid` is drawn on each shape measured.
    vertices: HashMap<roxmltree::NodeId, u64>,
    index: HashMap<(roxmltree::NodeId, bool), usize>,
    /// How many times one conversion of the part a link is from makes each, and how deep in it.
    links: HashMap<Link, Times>,
    /// Each pattern, clip path or mask read, with one of its kind that some element inside it
    /// names, drawn or not, and the index of the property naming it.
    given: HashSet<(roxmltree::NodeId, roxmltree::NodeId, usize)>,
}

/// How often usvg converts the resources of `xml`. An error when it would convert them without end: the
/// patterns, gradients and filters among them whose `href`s lead into a circle they aren't in, if any.
/// Without recursion; each element is read once for each part that holds it, and a few times more
/// when the properties given around it differ. `xml` has passed `budget::check`, which bounds the
/// copies `<use>`s make.
pub(super) fn measure(xml: &roxmltree::Document) -> Result<Reuse, Vec<roxmltree::NodeId>> {
    let elements = elements(xml.root_element());
    let measure = Measure::new(xml);
    // Without a resource, usvg makes each element once, but may copy its long values, make many
    // curves or pieces of it, or make a clip path or filter for it.
    let has_filter = |n: XNode| attribute(n, "filter").is_some() || n.attribute("style").is_some_and(|style| style.contains("filter"));
    // Dashes or fonts that count for more than one element, in what gives them to those inside too.
    let has_long = |n: XNode| {
        n.attributes().any(|a| (a.name() == "style" || copied_kind(a.name()).is_some()) && is_long(a.value().len() as u64)) || values::is_long(n)
    };
    let counts = |n: &XNode| match svg_name(*n) {
        Some("pattern" | "mask" | "clipPath" | "filter" | "marker" | "linearGradient" | "radialGradient") => true,
        Some("use" | "svg" | "textPath" | "tref") => true,
        Some(name) if is_text(name) && is_in_text(*n) && (runs(*n).nth(1).is_some() || places(*n) > 1) => true,
        Some(name) => {
            // With any relative radius as large as it can be.
            has_filter(*n) || (name == "image" && is_cut_off(*n)) || (is_shape(name) && Curves::of(*n, curves::Base::MOST) != Curves::default())
        }
        None => false,
    };
    let declared = |d: &simplecss::Declaration| d.name == "filter" || (copied_kind(d.name).is_some() && is_long(d.value.len() as u64));
    let given = measure.rules().iter().any(|rule| rule.declarations.iter().any(declared) || values::is_long_rule(rule));
    // The `<svg>` itself only counts for its filter and its long values.
    if !given && !has_filter(xml.root_element()) && !elements.iter().any(|n| has_long(*n)) && !elements.iter().skip(1).any(counts) {
        return Ok(Reuse::default());
    }
    let held = Held::new(&measure, xml.root_element());
    let base = curves::base(&measure, &held);
    let (mut ids, mut repeated) = (HashSet::new(), HashSet::new());
    for n in &elements {
        if let Some(id) = id_of(*n)
            && !ids.insert(id)
        {
            repeated.insert(id);
        }
    }
    let asks = |a: roxmltree::Attribute| a.name() == "text-decoration" || (a.name() == "style" && a.value().contains("text-decoration"));
    let lined = xml.root_element().descendants().any(|n| n.attributes().any(asks))
        || measure.rules().iter().flat_map(|rule| &rule.declarations).any(|d| d.name == "text-decoration");
    let mut texts = HashMap::new();
    if held.elements.iter().any(|n| svg_name(*n) == Some("tref")) {
        for n in xml.descendants() {
            if let Some(id) = n.attribute("id") {
                texts.entry(id).or_insert(n);
            }
        }
    }
    let gives = |rule: &&simplecss::Rule| rule.declarations.iter().any(|d| d.name == "marker" || PROPS.contains(&d.name));
    // Each after those around it.
    let mut in_order = held.elements.clone();
    in_order.sort_unstable_by_key(|n| n.id().get());
    let (longest, longest_at) = longest(&in_order, measure.rules());
    let markers = elements.iter().any(|n| svg_name(*n) == Some("marker"));
    let moves = measure.rules().iter().flat_map(|rule| &rule.declarations).any(|d| d.name.starts_with("transform"));
    let mut reader = Reader {
        rules: measure.rules().iter().filter(gives).collect(),
        measure: &measure,
        held: &held,
        ids: held.named(),
        repeated,
        own: HashMap::new(),
        givers: vec![],
        giver_at: HashMap::new(),
        unfiltered: HashSet::new(),
        parts: vec![],
        heights: vec![],
        sizes: vec![],
        more: vec![],
        curves: HashMap::new(),
        base,
        stops: HashMap::new(),
        named: HashMap::new(),
        ways: HashMap::new(),
        reads: values::reads(&held, measure.rules()),
        lost: HashSet::new(),
        marked: HashMap::new(),
        functions: HashMap::new(),
        crosses: false,
        lent: 0,
        looked: Cell::new(0),
        images: vec![],
        longest,
        longest_at,
        pieces: HashMap::new(),
        all_pieces: HashMap::new(),
        places: HashMap::new(),
        lined,
        texts,
        characters: HashMap::new(),
        even_boxes: has_even_boxes(&held.elements),
        filled: vec![],
        plain_in: HashMap::new(),
        simple: vec![],
        simple_in: HashMap::new(),
        viewports: Viewports::new(&measure, &held),
        relative: vec![],
        // Markers may be painted in place of a shape without paints.
        plain: !markers && !moves,
        outer: HashMap::new(),
        markers,
        vertices: HashMap::new(),
        index: HashMap::new(),
        links: HashMap::new(),
        given: HashSet::new(),
    };
    reader.drop_filters(&elements);
    reader.part(xml.root_element(), true);
    let mut at = 0;
    while let Some(part) = reader.parts.get(at).copied() {
        reader.read(at, part);
        at += 1;
        if !reader.may_look() {
            break;
        }
    }
    let mut reuse = if reader.may_look() { reader.reuse()? } else { Reuse::default() };
    // Past the limit the SVG wasn't all read, so this alone has to refuse it.
    let looked = if reader.may_look() { reader.looked.get() / searches::LOOKS } else { u64::MAX };
    reuse.searched = reuse.searched.saturating_add(looked).saturating_add(searches::count(&mut reader, &held));
    if reader.may_look() {
        reuse.outside = outside::count(&mut reader, xml.root_element());
    }
    Ok(reuse)
}

/// The longest of `a` and `b` of each kind.
fn longer(a: Longest, b: Longest) -> Longest {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
}

/// The longest values of `elements` that count for more than one element: those a copy may take, from
/// the style sheets' `rules` or around a `<use>`, and those each may take from itself, the rules for
/// it or the elements around it. Each of `elements` comes after its parent, and is read once.
fn longest(elements: &[XNode], rules: &[simplecss::Rule]) -> (Longest, HashMap<roxmltree::NodeId, Longest>) {
    let add = |all: &mut Longest, property: &str, value: &str| {
        let bytes = value.len() as u64;
        if let Some(most) = copied_kind(property).filter(|_| is_long(bytes)).and_then(|kind| all.get_mut(kind)) {
            *most = (*most).max(bytes);
        }
    };
    let of_rule = |rule: &simplecss::Rule| {
        let mut most = Longest::default();
        rule.declarations.iter().for_each(|d| add(&mut most, d.name, d.value));
        most
    };
    let given = rules.iter().map(|rule| (rule, of_rule(rule)));
    let long_rules: Vec<_> = given.filter(|(_, most)| *most != Longest::default()).collect();
    let mut any = long_rules.iter().fold(Longest::default(), |any, (_, most)| longer(any, *most));
    let mut at = HashMap::new();
    // The `<use>`s, and the elements around them.
    let mut around_use = HashSet::new();
    for n in elements.iter().filter(|n| svg_name(**n) == Some("use")) {
        let _ = n.ancestors().find(|a| !around_use.insert(a.id()));
    }
    // A `font` may hold it as the name of the fonts.
    let inherits = |property: &str, value: &str| value.trim() == "inherit" || (property == "font" && value.contains("inherit"));
    // The kinds an element may take from around it, whatever it gives itself: a rule gives `inherit`.
    let mut inherited = [false; 3];
    for d in rules.iter().flat_map(|rule| &rule.declarations).filter(|d| inherits(d.name, d.value)) {
        if let Some(kind) = copied_kind(d.name).and_then(|kind| inherited.get_mut(kind)) {
            *kind = true;
        }
    }
    for n in elements {
        let (mut own, mut gives, mut takes) = (Longest::default(), [false; 3], inherited);
        let mut give = |property: &str, value: &str| {
            add(&mut own, property, value);
            let kind = copied_kind(property);
            if inherits(property, value) {
                kind.and_then(|kind| takes.get_mut(kind)).into_iter().for_each(|takes| *takes = true);
            } else if property != "font" {
                // usvg leaves out a `font` it can't read.
                kind.and_then(|kind| gives.get_mut(kind)).into_iter().for_each(|gives| *gives = true);
            }
        };
        n.attributes().filter(|a| read_ns(a.namespace()) && a.name() != "style").for_each(|a| give(a.name(), a.value()));
        // usvg reads the first `style` of any namespace.
        if let Some(style) = n.attribute("style") {
            simplecss::DeclarationTokenizer::from(style).for_each(|d| give(d.name, d.value));
        }
        for (_, most) in long_rules.iter().filter(|(rule, _)| rule_matches(rule, *n)) {
            own = longer(own, *most);
        }
        if around_use.contains(&n.id()) {
            any = longer(any, own);
        }
        let mut around: Longest = n.parent().and_then(|p| at.get(&p.id())).copied().unwrap_or_default();
        // Its own value, or that of a rule for it, is used instead of the one around it.
        for ((most, gives), takes) in around.iter_mut().zip(gives).zip(takes) {
            if gives && !takes {
                *most = 0;
            }
        }
        let most = longer(around, own);
        if most != Longest::default() {
            at.insert(n.id(), most);
        }
    }
    (any, at)
}

/// `root` and the elements usvg reads inside it, in document order.
fn elements<'a, 'i>(root: XNode<'a, 'i>) -> Vec<XNode<'a, 'i>> {
    let mut found = vec![];
    // With whether each is inside a text.
    let mut stack = vec![(root, false)];
    while let Some((n, in_text)) = stack.pop() {
        found.push(n);
        // usvg reads only spans inside a text, and nothing inside a `<use>`.
        match svg_name(n) {
            Some("use") => {}
            Some("text") => stack.extend(spans(n).rev().map(|c| (c, true))),
            _ if in_text => stack.extend(spans(n).rev().map(|c| (c, true))),
            _ => stack.extend(n.children().rev().filter(is_part).map(|c| (c, false))),
        }
    }
    found
}

/// Does usvg read an attribute in namespace `ns`?
fn read_ns(ns: Option<&str>) -> bool {
    matches!(ns, None | Some(SVG_NS | XLINK_NS | roxmltree::NS_XML_URI))
}

/// The value of attribute `name` of `n`, as usvg reads it.
fn attribute<'a>(n: XNode<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name && read_ns(a.namespace())).map(|a| a.value())
}

fn id_of<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    attribute(n, "id").filter(|id| !id.is_empty())
}

/// At most how many times a `marker-mid` is drawn on shape `n`: at each vertex but the ends.
fn vertices(n: XNode) -> u64 {
    // Four sides, and corners or an ellipse of four arcs, each up to four curves.
    const ROUND: usize = 1 + 4 + 4 * 4 + 1;
    let count = match svg_name(n) {
        Some("path") => attribute(n, "d").map_or(0, |d| svgtypes::SimplifyingPathParser::from(d).take_while(Result::is_ok).count()),
        // A polygon is closed.
        Some("polygon" | "polyline") => attribute(n, "points").map_or(0, |p| svgtypes::PointsParser::from(p).count() + 1),
        Some("line") => 2,
        Some("rect") if attribute(n, "rx").or(attribute(n, "ry")).is_none() => 5,
        _ => ROUND,
    };
    count.saturating_sub(2) as u64
}

/// How many elements a value of `bytes` bytes, or an element with it, counts as.
fn elements_of(bytes: u64) -> u64 {
    bytes.saturating_mul(VALUE_BYTES).div_ceil(ELEMENT_BYTES).max(1)
}

/// Is `n` a text or a span in one? An `<a>` elsewhere is a group.
fn is_in_text(n: XNode) -> bool {
    n.ancestors().map_while(svg_name).take_while(|name| is_text(name)).any(|name| name == "text")
}

/// Is `n` a span in a text?
pub(super) fn is_span(n: XNode) -> bool {
    svg_name(n) != Some("text") && is_in_text(n)
}

/// The runs of text directly in `n`: a comment or an element ends one.
fn runs<'a>(n: XNode<'a, '_>) -> impl Iterator<Item = &'a str> {
    n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).filter(|text| !text.is_empty())
}

/// How many characters the `x` or `y` of text or span `n` gives a place, from its first one.
fn places(n: XNode) -> u64 {
    let count = |v: &str| svgtypes::LengthListParser::from(v).take_while(Result::is_ok).count();
    ["x", "y"].into_iter().filter_map(|name| attribute(n, name)).map(count).max().unwrap_or(0) as u64
}

/// How many kinds of line `value` of `text-decoration` asks for.
fn lines(value: &str) -> u64 {
    ["underline", "overline", "line-through"].into_iter().filter(|line| value.split(' ').any(|v| v == *line)).count() as u64
}

/// The characters of all the text inside `n`.
fn characters(n: XNode) -> u64 {
    n.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).map(|text| text.chars().count() as u64).sum()
}

/// Is every size `elements` give a view box one whose square usvg's numbers can hold? It takes the
/// lengths of a gradient given in percent from the view box around the shape.
fn has_even_boxes(elements: &[XNode]) -> bool {
    use svgtypes::LengthUnit::{Em, Ex, Percent};
    const SIDES: std::ops::RangeInclusive<f64> = 1e-6..=1e9;
    let side = |v: &str| match v.parse::<svgtypes::Length>() {
        Ok(v) if v.unit == Percent => v.number == 100.0,
        Ok(v) => !matches!(v.unit, Em | Ex) && SIDES.contains(&v.number),
        Err(_) => false,
    };
    let view_box = |v: &str| v.parse::<svgtypes::ViewBox>().is_ok_and(|v| SIDES.contains(&v.w) && SIDES.contains(&v.h));
    let gives = |n: &&XNode| matches!(svg_name(**n), Some("svg" | "symbol" | "use"));
    let even = |n: &XNode| {
        let sides = ["width", "height"].into_iter().filter_map(|name| attribute(*n, name)).all(side);
        sides && attribute(*n, "viewBox").is_none_or(view_box)
    };
    elements.iter().filter(gives).all(even)
}

/// Is an element named `name` a text, or a span in one?
fn is_text(name: &str) -> bool {
    matches!(name, "a" | "text" | "tspan" | "tref" | "textPath")
}

fn is_shape(name: &str) -> bool {
    matches!(name, "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect")
}

/// Does image `n` fill its box, what is past it cut off by a clip path?
fn is_cut_off(n: XNode) -> bool {
    attribute(n, "preserveAspectRatio").is_some_and(|v| v.contains("slice"))
}

fn is_gradient(n: XNode) -> bool {
    matches!(svg_name(n), Some("linearGradient" | "radialGradient"))
}

/// May resource `n` take what it doesn't give itself from `other` by its `href`?
fn is_kin(n: XNode, other: XNode) -> bool {
    svg_name(n) == svg_name(other) || (is_gradient(n) && is_gradient(other))
}

/// Is `n` a rectangle, circle or path that usvg makes a path of whatever is around it: is its size
/// given by plain numbers, none so large or small that the path could be dropped?
fn is_plain_shape(n: XNode) -> bool {
    const SIZES: std::ops::RangeInclusive<f64> = 1e-3..=1e6;
    let within = |v: f64| v.abs() <= *SIZES.end();
    // What usvg can't read, such as a space at the end, leaves the shape without a size.
    let number = |name: &str| {
        attribute(n, name).map(|v| match v.parse::<svgtypes::Length>() {
            Ok(svgtypes::Length { number, unit: svgtypes::LengthUnit::None }) => number,
            _ => f64::NAN,
        })
    };
    let place = |names: [&str; 2]| names.into_iter().all(|name| number(name).is_none_or(within));
    let size = |name: &str| number(name).is_some_and(|v| SIZES.contains(&v));
    match svg_name(n) {
        Some("rect") => size("width") && size("height") && place(["x", "y"]) && place(["rx", "ry"]),
        Some("circle") => size("r") && place(["cx", "cy"]),
        // A line or curve, and nothing far away. usvg reads the path up to its first fault.
        Some("path") => {
            use svgtypes::PathSegment::*;
            let mut drawn = 0;
            for segment in attribute(n, "d").into_iter().flat_map(svgtypes::PathParser::from).map_while(Result::ok) {
                let near = match segment {
                    MoveTo { x, y, .. } => within(x) && within(y),
                    ClosePath { .. } => true,
                    LineTo { x, y, .. } | SmoothQuadratic { x, y, .. } => within(x) && within(y),
                    HorizontalLineTo { x, .. } => within(x),
                    VerticalLineTo { y, .. } => within(y),
                    CurveTo { x1, y1, x2, y2, x, y, .. } => [x1, y1, x2, y2, x, y].into_iter().all(within),
                    SmoothCurveTo { x2, y2, x, y, .. } => [x2, y2, x, y].into_iter().all(within),
                    Quadratic { x1, y1, x, y, .. } => [x1, y1, x, y].into_iter().all(within),
                    EllipticalArc { .. } => false,
                };
                if !near {
                    return false;
                }
                drawn += usize::from(!matches!(segment, MoveTo { .. } | ClosePath { .. }));
            }
            drawn > 0
        }
        _ => false,
    }
}

/// The spans usvg reads directly inside `n`, a text or a span.
fn spans<'a, 'i>(n: XNode<'a, 'i>) -> impl DoubleEndedIterator<Item = XNode<'a, 'i>> {
    let (text, tref) = (svg_name(n) == Some("text"), svg_name(n) == Some("tref"));
    n.children().filter(move |c| match svg_name(*c) {
        Some("a" | "tspan" | "tref") => !tref,
        Some("textPath") => text,
        _ => false,
    })
}

/// Does usvg read what is in an element named `name` standing at `place`, in a clip path when
/// `clip`? `hidden`: its own `display` is `none`.
fn is_drawn(name: &str, place: Place, clip: bool, hidden: bool) -> bool {
    // usvg doesn't look at the `display` of a symbol, and shows the spans inside a hidden one.
    match place {
        Place::Text => matches!(name, "a" | "tspan" | "tref" | "textPath"),
        Place::Used if name == "symbol" => true,
        _ if hidden => false,
        _ if is_shape(name) => true,
        _ => matches!(name, "image" | "text" | "use") || (!clip && matches!(name, "a" | "g" | "svg" | "switch")),
    }
}

/// Is the `display` an element gives itself `none`?
fn is_hidden(own: &[Own; PROPS.len()]) -> bool {
    own[DISPLAY].value == Some("none") && !own[DISPLAY].inherits
}

/// The ids `value` of the property at index `prop` refers to, as usvg parses it.
fn urls(prop: usize, value: &str) -> Vec<&str> {
    match prop {
        0..=STROKE => match svgtypes::Paint::from_str(value) {
            Ok(svgtypes::Paint::FuncIRI(id, _)) => vec![id],
            _ => vec![],
        },
        FILTER => svgtypes::FilterValueListParser::from(value)
            .map_while(Result::ok)
            .filter_map(|v| match v {
                svgtypes::FilterValue::Url(id) => Some(id),
                _ => None,
            })
            .collect(),
        _ => svgtypes::FuncIRI::from_str(value).map(|iri| iri.0).into_iter().collect(),
    }
}

impl<'a, 'i> Reader<'a, 'i, '_> {
    /// The values `n` gives [`PROPS`] itself. An element usvg makes nothing of, as those in
    /// `<metadata>` around one that a `<use>` shows, gives none: usvg never takes a value from it, and
    /// `budget` counted no tests of the style sheets' rules against it, so none are made here.
    fn own(&mut self, n: XNode<'a, 'i>) -> [Own<'a>; PROPS.len()] {
        if let Some(own) = self.own.get(&n.id()) {
            return *own;
        }
        let mut own = [Own::default(); PROPS.len()];
        if !self.held.holds(n) {
            return own;
        }
        for a in n.attributes().filter(|a| read_ns(a.namespace())) {
            // The first of two of one name counts.
            for (o, _) in own.iter_mut().zip(PROPS).filter(|(o, name)| *name == a.name() && o.value.is_none() && !o.inherits) {
                o.give(a.value(), false);
            }
        }
        let mut declare = |d: &simplecss::Declaration<'a>| {
            for (o, name) in own.iter_mut().zip(PROPS) {
                if name == d.name || (d.name == "marker" && name.starts_with("marker-")) {
                    o.give(d.value, d.important);
                }
            }
        };
        for rule in &self.rules {
            if rule_matches(rule, n) {
                rule.declarations.iter().for_each(&mut declare);
            }
        }
        if let Some(style) = n.attribute("style") {
            simplecss::DeclarationTokenizer::from(style).for_each(|d| declare(&d));
        }
        self.own.insert(n.id(), own);
        own
    }

    /// Notes the elements the `feImage`s of `elements` show whose `filter` names the filter the
    /// `feImage` is in: usvg drops that `filter`. Each `filter`, and the id of each filter, is read once.
    fn drop_filters(&mut self, elements: &[XNode<'a, 'i>]) {
        let mut names = Names::default();
        // The id of each element that holds a `feImage`, and the ids in the `filter` of each one shown.
        let mut holders: HashMap<roxmltree::NodeId, Option<usize>> = HashMap::new();
        let mut named: HashMap<roxmltree::NodeId, HashSet<usize>> = HashMap::new();
        for image in elements.iter().filter(|n| svg_name(**n) == Some("feImage")) {
            let Some(holder) = image.parent_element() else { continue };
            let id = || id_of(holder).map(|id| names.number(id.as_bytes()));
            let Some(filter) = *holders.entry(holder.id()).or_insert_with(id) else { continue };
            let Some(shown) = self.shown_by(*image) else { continue };
            let own = self.own(shown)[FILTER];
            let ids = || own.value.filter(|_| !own.inherits).map(|v| urls(FILTER, v)).into_iter().flatten();
            let read = || ids().map(|id| names.number(id.as_bytes())).collect();
            if named.entry(shown.id()).or_insert_with(read).contains(&filter) {
                self.unfiltered.insert(shown.id());
            }
        }
    }

    /// The element `n` links to by its `href`.
    fn shown_by(&self, n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        shown_id(n).and_then(|id| self.ids.get(id)).copied()
    }

    /// The index of a part, added to those still to read when it is new.
    fn part(&mut self, node: XNode<'a, 'i>, shown: bool) -> usize {
        let new = self.parts.len();
        let at = *self.index.entry((node.id(), shown)).or_insert(new);
        if at == new {
            self.parts.push(Part { node, shown });
            let links = matches!(svg_name(node), Some("pattern" | "filter")) || is_gradient(node);
            if !shown && links && self.way(node).0 == Way::Endless {
                self.lost.insert(at);
            }
        }
        at
    }

    /// Where the `href`s of `n`, a pattern, gradient or filter, lead, and the resources along them, `n`
    /// included. Each resource is looked at once.
    fn way(&mut self, n: XNode<'a, 'i>) -> (Way, Along) {
        // The resources on the way, and the place of each.
        let (mut path, mut places) = (vec![], HashMap::new());
        // Where those lead, and what comes after them.
        let (mut next, mut rest, mut after) = (Some(n), Way::Ends, Along::default());
        while let Some(e) = next.filter(|e| is_kin(*e, n)) {
            if let Some((known, along)) = self.ways.get(&e.id()) {
                rest = if *known == Way::Ends { Way::Ends } else { Way::Endless };
                after = *along;
                break;
            }
            if let Some(first) = places.get(&e.id()).copied() {
                let circle = path.split_off(first);
                after = circle.iter().fold(Along::default(), |along, at| along.with(self.reads_of(*at).own));
                // A resource that links to itself ends the way.
                if after.all > 1 {
                    rest = Way::Endless;
                }
                let back = if after.all > 1 { Way::Back } else { Way::Ends };
                self.ways.extend(circle.into_iter().map(|at| (at, (back, after))));
                break;
            }
            places.insert(e.id(), path.len());
            path.push(e.id());
            next = self.shown_by(e);
        }
        for at in path.into_iter().rev() {
            after = after.with(self.reads_of(at).own);
            self.ways.insert(at, (rest, after));
        }
        self.ways.get(&n.id()).copied().unwrap_or((rest, after))
    }

    /// What reading the long values of the element at `id` counts as.
    fn reads_of(&self, id: roxmltree::NodeId) -> Reads {
        self.reads.get(&id).copied().unwrap_or_default()
    }

    /// Does usvg read what is in `n`, standing at `place`, in a clip path when `clip` ([`is_drawn`])?
    fn is_made(&mut self, n: XNode<'a, 'i>, place: Place, clip: bool) -> bool {
        // The name before the values, which are found by matching the style sheets' rules.
        svg_name(n).is_some_and(|name| is_drawn(name, place, clip, is_hidden(&self.own(n))))
    }

    /// What reading the long values of `n` counts as each time usvg converts it, in [`SHARES`] of an
    /// element read: those it takes from around it once for a shape or a `<use>`, and for each piece
    /// and line of a text.
    fn read_values(&mut self, n: XNode<'a, 'i>) -> u64 {
        let reads = self.reads_of(n.id());
        let takers = match svg_name(n) {
            Some(name) if reads.taken > 0 && is_text(name) => self.painted(n),
            Some("use") if matches!(self.measure.shows(n), Shows::Nothing) => 0,
            Some(name) if name == "use" || is_shape(name) => 1,
            _ => 0,
        };
        reads.own.saturating_add(reads.taken.saturating_mul(takers))
    }

    /// What gives the elements in `source` the property at index `prop` for `inherit`, by index into
    /// [`Reader::givers`]: `source`, and `taken`, what gives it to that, when it gives `inherit`.
    fn given_by(&mut self, source: Source<'a, 'i>, prop: usize, taken: Option<usize>) -> Option<usize> {
        let own = self.own(source.0)[prop];
        let taken = taken.filter(|_| own.inherits);
        if own.value.is_none() {
            return taken;
        }
        let new = self.givers.len();
        let at = *self.giver_at.entry((source, taken)).or_insert(new);
        if at == new {
            self.givers.push((source, taken));
        }
        Some(at)
    }

    /// What gives `n`, where it stands in the SVG, the property at index `prop` for `inherit`: `None`
    /// when it doesn't give that.
    fn taken_there(&mut self, n: XNode<'a, 'i>, prop: usize) -> Option<usize> {
        let (mut way, mut next) = (vec![], Some(n));
        while let Some(e) = next {
            next = if self.own(e)[prop].inherits { e.parent_element() } else { None };
            way.extend(next);
        }
        way.into_iter().rev().fold(None, |taken, e| self.given_by((e, false), prop, taken))
    }

    /// The elements that give a value for `inherit`, the first of them `taken`. After the first, each
    /// counts as an element read: an element may be read once for each way to it when there are more.
    fn sources(&self, taken: Option<usize>) -> Vec<Source<'a, 'i>> {
        let (mut all, mut next) = (vec![], taken);
        while let Some((source, after)) = next.and_then(|at| self.givers.get(at)).copied() {
            all.push(source);
            next = after;
        }
        let more = all.len().saturating_sub(1) as u64;
        self.looked.set(self.looked.get().saturating_add(more.saturating_mul(searches::LOOKS)));
        all
    }

    /// How many functions the values of `filter` have that `n` may have as its own, and how many of
    /// them aren't links: with `inherit`, usvg copies the value of what is around it, which `taken`
    /// gives. Each value is read once.
    fn functions(&mut self, n: XNode<'a, 'i>, taken: Option<usize>) -> (u64, u64) {
        let mut all = (0u64, 0u64);
        for (e, _) in [(n, false)].into_iter().chain(self.sources(taken)) {
            if let Some(value) = self.own(e)[FILTER].value {
                let (functions, unlinked) = *self.functions.entry(e.id()).or_insert_with(|| {
                    let functions = value.matches('(').count() as u64;
                    (functions, functions - value.matches("url(").count() as u64)
                });
                all = (all.0.saturating_add(functions), all.1.saturating_add(unlinked));
            }
        }
        all
    }

    /// Has the way along the `href`s so far few enough elements to go on?
    fn may_look(&self) -> bool {
        self.looked.get() <= chunks::most(MAX_WALKED)
    }

    /// Notes one more element looked at along an `href`.
    fn look(&self) -> bool {
        self.looked.set(self.looked.get().saturating_add(1));
        self.may_look()
    }

    /// The [`Curves`] of shape `n`, found once.
    fn curves(&mut self, n: XNode) -> Curves {
        *self.curves.entry(n.id()).or_insert_with(|| Curves::of(n, self.base))
    }

    /// The resources that the value `n` itself gives the property at index `prop` names, in the order
    /// it names them. The value is read once, however many elements take it.
    fn named(&mut self, n: XNode<'a, 'i>, prop: usize) -> Named<'a, 'i> {
        if let Some(found) = self.named.get(&(n.id(), prop)) {
            return found.clone();
        }
        let serves = |n: &XNode| svg_name(*n) == SERVERS.get(prop).copied() || (prop < PAINTS && is_gradient(*n));
        let value = self.own(n)[prop].value;
        let targets = value.map(|value| urls(prop, value)).into_iter().flatten().filter_map(|id| self.ids.get(id).copied()).filter(serves);
        let (mut found, mut places): (Vec<(XNode, u64)>, HashMap<XNode, usize>) = (vec![], HashMap::new());
        for target in targets {
            let place = *places.entry(target).or_insert(found.len());
            match found.get_mut(place) {
                Some((_, times)) => *times += 1,
                None => found.push((target, 1)),
            }
        }
        let found: Named = found.into();
        self.named.insert((n.id(), prop), found.clone());
        found
    }

    /// Counts link `link` `times` more times.
    fn add_link(&mut self, link: Link, times: Times) {
        self.links.entry(link).or_default().add(times);
    }

    /// Links part `from`, `times` times, to what the value `giver` gives the property at index `prop`
    /// names: `own` as in [`Link::own`]. `certain`: the value is the one that is used, and `giver` isn't
    /// a copy. usvg drops such a value when it names a resource `giver` is in.
    fn link(&mut self, from: usize, prop: usize, giver: XNode<'a, 'i>, own: bool, certain: bool, times: Times) {
        let Some(value) = self.own(giver)[prop].value else { return };
        let context = ["context-fill", "context-stroke"].iter().position(|name| prop < PAINTS && value.trim_start().starts_with(name));
        if let Some(n) = context.and_then(|paint| self.more.get_mut(from)?.borrowed.get_mut(paint)) {
            *n = n.saturating_add(times.used);
        }
        self.crosses |= times.lent && context.is_some_and(|paint| paint != prop);
        let named = self.named(giver, prop);
        self.looked.set(self.looked.get().saturating_add(named.len().saturating_sub(1) as u64));
        for (target, n) in named.iter().copied() {
            if BREAKABLE.contains(&prop) && certain && giver.ancestors().any(|a| a == target) {
                continue;
            }
            let to = self.part(target, false);
            self.add_link(Link { from, to, own: own.then_some(prop), kind: Kind::of(prop) }, times.by(n));
        }
    }

    /// Links part `from`, `times` times, to what the own `clip-path`, `mask` or `filter` of `n`, or
    /// of a copy of it when `copied`, names. `inherit` takes what `taken` gives.
    fn link_own(&mut self, from: usize, n: XNode<'a, 'i>, prop: usize, taken: Option<usize>, copied: bool, times: Times) {
        let own = self.own(n)[prop];
        self.link(from, prop, n, !own.inherits, !own.inherits && !copied, times);
        for (e, copied) in self.sources(taken) {
            // The only value there is: usvg drops it here too when it names a resource both are in.
            let certain = own.value.is_none() && !self.own(e)[prop].inherits && !copied;
            self.link(from, prop, e, false, certain, times);
        }
    }

    /// The pattern, filter or gradient whose content `n` has: itself or, when it is empty, the first
    /// one with any along its `href`s.
    fn holder(&self, n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        let mut seen = HashSet::new();
        let mut next = Some(n);
        while let Some(e) = next.filter(|e| is_kin(*e, n) && self.look() && seen.insert(e.id())) {
            if e.children().any(|c| if is_gradient(e) { svg_name(c) == Some("stop") } else { is_part(&c) }) {
                return Some(e);
            }
            // What an empty gradient holds is gone past too.
            self.looked.set(self.looked.get().saturating_add(e.children().filter(is_part).count() as u64));
            next = self.shown_by(e);
        }
        None
    }

    /// What usvg reads of resource `n` itself, a clip path when `clip`, and along its `href`s.
    fn read_own(&mut self, n: XNode<'a, 'i>, clip: bool) -> More {
        let mut more = More::default();
        if matches!(svg_name(n), Some("pattern" | "filter")) {
            // usvg looks along the `href`s for each attribute that isn't given: of a filter each time, and
            // of a pattern when it comes out empty.
            let along = self.way(n).1;
            let others = along.all.saturating_sub(1);
            more.size.read = others.saturating_mul(LINKED_ATTRIBUTES) / searches::LOOKS * SHARES;
            if others > 0 {
                more.size.read = more.size.read.saturating_add(along.reads.saturating_mul(LINKED_ATTRIBUTES));
            }
        }
        let own = self.reads_of(n.id()).own;
        if clip {
            // usvg reads the transform of a clip path before it looks for the one it kept.
            more.size.read = own;
        } else {
            more.converting = own;
        }
        more
    }

    /// Links the part at index `at` to the parts usvg converts while it converts this one.
    fn read(&mut self, at: usize, part: Part<'a, 'i>) {
        let mut relative = self.reads_viewport(at, part.node);
        if !part.shown && is_gradient(part.node) {
            self.relative.push(relative);
            self.read_gradient(part.node);
            return;
        }
        let clip = !part.shown && svg_name(part.node) == Some("clipPath");
        let mut height = 1;
        // A shown element is read below.
        let mut size = if part.shown { Size::default() } else { self.size_there(part.node) };
        let mut more = if part.shown { More::default() } else { self.read_own(part.node, clip) };
        let mut images = HashMap::new();
        if !part.shown && svg_name(part.node) == Some("filter") {
            // What usvg makes of an element in a filter is small, but for its long values.
            let inside = part.node.descendants().skip(1).filter(is_part);
            let all = inside.fold(Size::default(), |sum, n| {
                more.converting = more.converting.saturating_add(self.reads_of(n.id()).all());
                sum.add(self.size_there(n), 1)
            });
            size.made = size.made.saturating_add(all.made - all.read + all.read / FILTER_ELEMENTS);
            size.read = size.read.saturating_add(all.read);
            images.extend(part.node.children().filter(|n| svg_name(*n) == Some("feImage")).map(|n| (n, 1)));
            relative |= part.node.descendants().any(|n| self.reads_viewport(at, n));
        }
        // The elements at one depth, each with how many times the part shows it there, then those
        // inside them: each is read once, after all that lead to it.
        let mut level: HashMap<Step, u64> = HashMap::new();
        for node in self.contents(at, part) {
            let taken = TAKEN.map(|prop| self.taken_there(node, prop));
            level.insert(Step { node, place: Place::Child, around: [None; INHERITED], taken, copied: false }, 1);
        }
        // The inherited properties some shape, text or `<use>` takes, by index, with what gives each,
        // how many times, and the level of the deepest one that takes it.
        let mut taken: HashMap<(usize, Giver), Times> = HashMap::new();
        self.outer.clear();
        while !level.is_empty() {
            height += 1;
            let mut inside: HashMap<Step, u64> = HashMap::new();
            for (step, times) in level {
                // Each element may name very many resources: past the limit the SVG is refused.
                if !self.may_look() {
                    return;
                }
                // May what is around a `<use>` reach the element, and does it stand in what a `<use>` or
                // a shape with markers shows?
                let shown = at != 0 || step.copied;
                let [.., filter] = step.taken;
                let own = self.size(step.node, filter);
                relative |= self.reads_viewport(at, step.node);
                size = size.add(own, times);
                self.add_more(&mut more, step.node, filter, times);
                // usvg passes over the others by their names, such as a resource among what is drawn. A
                // `<switch>` reads the conditions of each element in it before that.
                let tested = step.place == Place::Child && step.node.parent_element().is_some_and(|p| svg_name(p) == Some("switch"));
                if tested || self.is_made(step.node, step.place, clip) {
                    more.converting = more.converting.saturating_add(self.read_values(step.node).saturating_mul(times));
                }
                if at == 0 {
                    let made = if step.copied { (own.made - 1).saturating_mul(SHARES) } else { shares_of(self.shared(step.node, false)) };
                    more.size = more.size.add(Size { made, read: 0 }, times);
                    if !step.copied {
                        more.converting = more.converting.saturating_add(self.reads_of(step.node.id()).functions.saturating_mul(times));
                    }
                }
                if svg_name(step.node) == Some("image") {
                    let n: &mut u64 = images.entry(step.node).or_default();
                    *n = n.saturating_add(times);
                }
                let mut next = vec![];
                let takes = self.element(at, step, clip, Times::used(times, height), &mut next);
                let shows = svg_name(step.node) == Some("use");
                let marked = takes.iter().any(|(prop, giver)| *prop >= PAINTS && self.may_mark(at, *prop, *giver));
                let dashes = self.longest_of(step.node, shown)[0];
                if shows && !matches!(self.measure.shows(step.node), Shows::Nothing) {
                    // usvg makes the stroke of the `<use>`, which nothing may take.
                    more.converting = more.converting.saturating_add(shares_of(dashes).saturating_mul(times));
                }
                if shows || marked {
                    self.lent = self.lent.max(dashes);
                }
                if shown && (shows || marked || svg_name(step.node) == Some("svg")) {
                    more.passed = more.passed.saturating_add(times);
                }
                for (prop, giver) in takes {
                    let mut taking = if shows { Times { looked_up: times, level: height, ..Times::default() } } else { Times::used(times, height) };
                    taking.lent = shows || marked;
                    if prop == MARKER_MID {
                        taking.used = times.saturating_mul(self.drawn_mid(step.node));
                    }
                    if prop < PAINTS && svg_name(step.node).is_some_and(is_text) {
                        // Copying a paint counts as looking for it again.
                        taking = taking.by(self.painted(step.node));
                    }
                    if prop >= PAINTS && self.may_mark(at, prop, giver) {
                        // usvg copies the dashes of the shape for each marker it draws, and makes a
                        // clip path for all of one property.
                        more.converting = more.converting.saturating_add(shares_of(dashes).saturating_mul(taking.used));
                        more.clips = more.clips.add(Size { made: times, read: taking.used }, 1);
                    }
                    taken.entry((prop, giver)).or_default().add(taking);
                }
                for step in next {
                    let n = inside.entry(step).or_default();
                    *n = n.saturating_add(times);
                }
            }
            level = inside;
        }
        if at != 0 && (part.shown || clip) {
            more.passed = more.passed.saturating_add(1);
        }
        self.heights.push(height);
        let filled = self.is_filled(part);
        self.filled.push(filled);
        let simple = filled && self.is_simple(part);
        self.simple.push(simple);
        // Values are read again by the import, which keeps patterns, and by usvg converting a pattern
        // that comes out empty.
        if part.shown || svg_name(part.node) != Some("pattern") || !filled {
            size.read = size.read.max(size.made);
        }
        self.sizes.push(size);
        self.more.push(more);
        self.images.push(images);
        self.relative.push(relative);
        // From what gives each value outward, past those that also give `inherit`: at most one at
        // each depth, and what is around the part.
        for _ in 0..height {
            let mut around: HashMap<(usize, Giver), Times> = HashMap::new();
            for ((prop, giver), times) in taken {
                let Some((n, copied)) = giver else {
                    self.link_around(at, part, prop, times);
                    continue;
                };
                let certain = !self.own(n)[prop].inherits;
                self.link(at, prop, n, certain, certain && !copied, times);
                if let Some(outer) = self.outer.get(&(n.id(), copied, prop)) {
                    let all = outer.values().fold(0, |sum: u64, n| sum.saturating_add(*n));
                    for (giver, n) in outer {
                        around.entry((prop, *giver)).or_default().add(times.share(*n, all));
                    }
                }
            }
            taken = around;
        }
    }

    /// May a shape in the part at index `at` have a marker by the property at index `prop`, which
    /// `giver`, or what is around the part, gives it?
    fn may_mark(&mut self, at: usize, prop: usize, giver: Giver<'a, 'i>) -> bool {
        if !self.markers {
            return false;
        }
        let Some((n, _)) = giver else {
            let Some(Part { node, shown }) = self.parts.get(at).copied() else { return false };
            let around = if shown { node.parent_element() } else { Some(node) };
            return around.is_some_and(|n| self.is_marked(n, prop));
        };
        self.is_marked(n, prop)
    }

    /// Does `n`, or what is around it when it takes the value from there, name a marker by the
    /// property at index `prop`?
    fn is_marked(&mut self, n: XNode<'a, 'i>, prop: usize) -> bool {
        let (mut way, mut next, mut marked) = (vec![], Some(n), false);
        while let Some(e) = next {
            if let Some(found) = self.marked.get(&(e.id(), prop)) {
                marked = *found;
                break;
            }
            way.push(e.id());
            let own = self.own(e)[prop];
            // What it takes for `inherit` in a copy isn't around it here, so it may be a marker.
            if (own.value.is_some() && own.inherits) || !self.named(e, prop).is_empty() {
                marked = true;
                break;
            }
            next = e.parent_element().filter(|_| own.value.is_none());
        }
        self.marked.extend(way.into_iter().map(|e| ((e, prop), marked)));
        marked
    }

    /// Reads gradient `node`: usvg keeps what it converted, and copies its stops for each shape when
    /// its units aren't `userSpaceOnUse`. When a gradient comes to a plain color, usvg doesn't keep it,
    /// and reads its stops again for each shape.
    fn read_gradient(&mut self, node: XNode<'a, 'i>) {
        let before = self.looked.get();
        let holder = self.holder(node).unwrap_or(node);
        let all_reads = |n: XNode| self.reads.get(&n.id()).map_or(0, |reads| reads.all());
        let reads = || holder.children().filter(is_part).map(all_reads).fold(0, u64::saturating_add);
        let stops = *self.stops.entry(holder.id()).or_insert_with(|| Stops { reads: reads(), ..Stops::of(holder) });
        // It goes along the `href`s again too, for the stops and then for the attributes of a radial one.
        let looks = self.looked.get().saturating_sub(before).saturating_add(stops.others);
        let is_color = stops.all < 2 || self.is_flat(node);
        let along = self.way(node).1;
        let read = if is_color {
            let ways = if stops.all < 2 { 0 } else { RADIAL_ATTRIBUTES };
            let looks = looks.saturating_add(along.all.saturating_mul(ways));
            let values = along.reads.saturating_mul(1 + ways).saturating_add(stops.reads);
            (stops.all + looks / searches::LOOKS).saturating_mul(SHARES).saturating_add(values)
        } else {
            // Once for a gradient it keeps, for each attribute that isn't given.
            let looks = stops.others.saturating_add(along.all.saturating_sub(1).saturating_mul(GRADIENT_ATTRIBUTES));
            let values = along.reads.saturating_mul(GRADIENT_ATTRIBUTES).saturating_add(stops.reads);
            (looks / searches::LOOKS).saturating_mul(SHARES).saturating_add(values)
        };
        // Each stop taken out moves those after it.
        let moved = stops.close.saturating_mul(stops.all).saturating_mul(STOP.read);
        let copied = if is_color { 0 } else { stops.all - stops.repeated };
        self.heights.push(0);
        self.sizes.push(Size { made: 0, read: 1 });
        self.more.push(More { size: Size::default().add(STOP, copied), converting: read.saturating_add(moved), ..More::default() });
        self.images.push(HashMap::new());
        self.filled.push(!is_color);
        self.simple.push(false);
    }

    /// May gradient `node` be a radial one whose radius isn't more than 0 as usvg reads it? usvg paints
    /// with the color of the last stop then. A radius of a font size may come to 0 with it.
    fn is_flat(&self, node: XNode<'a, 'i>) -> bool {
        use svgtypes::LengthUnit::{Em, Ex, Percent};
        // Radii of any of these sizes stay above 0 in usvg's numbers.
        const SIZES: std::ops::RangeInclusive<f64> = 1e-20..=1e20;
        if svg_name(node) != Some("radialGradient") {
            return false;
        }
        // One usvg can't read is as large as when none is given: half of the view box, or of the shape.
        let radius = self.linked_attribute(node, "r").and_then(|r| r.parse::<svgtypes::Length>().ok());
        let of_box = radius.is_none_or(|r| r.unit == Percent);
        radius.is_some_and(|r| matches!(r.unit, Em | Ex) || !SIZES.contains(&r.number))
            || (of_box && !self.even_boxes && self.linked_attribute(node, "gradientUnits") == Some("userSpaceOnUse"))
    }

    /// Adds to `more` what usvg does with element `n`, shown `times` times, besides making it; `taken`
    /// as in [`Reader::functions`].
    fn add_more(&mut self, more: &mut More, n: XNode<'a, 'i>, taken: Option<usize>, times: u64) {
        let mut size = Size::default();
        match svg_name(n) {
            // One clips what it holds, and so does the symbol a `<use>` shows.
            // The one that is the document doesn't.
            Some("svg" | "symbol") if n.parent_element().is_some() => more.clips = more.clips.add(Size { made: 1, read: 1 }, times),
            Some("image") if is_cut_off(n) => more.clips = more.clips.add(Size { made: 1, read: 1 }, times),
            // It makes the path of the shape it follows once more.
            Some("textPath") => {
                if let Some(shape) = self.shown_by(n).filter(|n| svg_name(*n).is_some_and(is_shape)) {
                    let taken = self.taken_there(shape, FILTER);
                    let data = Size { made: elements_of(self.data(shape, taken)) - 1, read: 0 };
                    size = self.curves(shape).size.add(data, SHARES);
                }
            }
            Some(name) if is_shape(name) => size = self.curves(n).size,
            _ => {}
        }
        more.size.made = more.size.made.saturating_add(size.made.saturating_mul(times));
        more.converting = more.converting.saturating_add(size.read.saturating_mul(times));
        more.filters = more.filters.saturating_add(times.saturating_mul(self.functions(n, taken).1));
    }

    /// The longest values `n` may take, also those that may reach it in a copy when it is `shown` by one
    /// or by a resource.
    fn longest_of(&self, n: XNode, shown: bool) -> Longest {
        let at = self.longest_at.get(&n.id()).copied().unwrap_or_default();
        if shown { longer(self.longest, at) } else { at }
    }

    /// [`Reader::size`] of `n` where it stands in the SVG.
    fn size_there(&mut self, n: XNode<'a, 'i>) -> Size {
        let taken = self.taken_there(n, FILTER);
        self.size(n, taken)
    }

    /// The size of `n` alone: it counts as more than one element made when the values copied into it
    /// take more than [`ELEMENT_BYTES`]. `taken` as in [`Reader::functions`].
    fn size(&mut self, n: XNode<'a, 'i>, taken: Option<usize>) -> Size {
        Size { made: elements_of(self.data(n, taken).saturating_add(self.shared(n, true))), read: 1 }
    }

    /// The bytes of its own values and text usvg copies into `n`; `taken` as in [`Reader::functions`].
    fn data(&mut self, n: XNode<'a, 'i>, taken: Option<usize>) -> u64 {
        let Some(name) = svg_name(n) else { return 0 };
        let mut bytes: usize = n.attributes().filter(|a| DATA.contains(&a.name())).map(|a| a.value().len()).sum();
        if is_text(name) {
            bytes += n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).map(str::len).sum::<usize>();
        }
        // The functions in its `filter`, which `inherit` takes from its parent.
        (bytes + self.functions(n, taken).0 as usize * FUNCTION_BYTES) as u64
    }

    /// The bytes of the long dashes and fonts usvg copies into `n`, `shown` as in
    /// [`Reader::longest_of`]: the dashes into a shape, and both into each piece of a text. Short ones
    /// are part of the text, but where it has more pieces than one, each counts as an element. The
    /// lines of a text have the dashes of the element that gives them.
    fn shared(&mut self, n: XNode<'a, 'i>, shown: bool) -> u64 {
        let Some(name) = svg_name(n) else { return 0 };
        let longest = self.longest_of(n, shown);
        if is_shape(name) {
            return longest[0];
        }
        if !is_text(name) {
            return 0;
        }
        let all = longest.into_iter().fold(0, u64::saturating_add);
        let own = match self.pieces(n) {
            pieces @ (0 | 1) => all.saturating_mul(pieces),
            pieces => all.max(ELEMENT_BYTES / VALUE_BYTES).saturating_mul(pieces),
        };
        let lines = if longest[0] > 0 { longest[0].saturating_mul(self.drawn_lines(n)) } else { 0 };
        own.saturating_add(lines)
    }

    /// At most how many pieces usvg makes of the text directly in `n`, a text or a span: one of each run
    /// of it, and one of each character that an `x` or `y` around it gives a place. 1 when it has none, and
    /// 0 for an `<a>` outside a text. Found once.
    fn pieces(&mut self, n: XNode<'a, 'i>) -> u64 {
        if let Some(found) = self.pieces.get(&n.id()) {
            return *found;
        }
        let found = if is_in_text(n) {
            let shown = (svg_name(n) == Some("tref")).then(|| tref_id(n)).flatten().and_then(|id| self.texts.get(id).copied());
            let (count, chars) = match shown {
                Some(shown) => (1, *self.characters.entry(shown.id()).or_insert_with(|| characters(shown))),
                None => (runs(n).count() as u64, runs(n).map(|text| text.chars().count() as u64).sum()),
            };
            // Each list starts at the first character of its element, so the longest reaches furthest in `n`.
            let texts = n.ancestors().take_while(|n| svg_name(*n).is_some_and(is_text));
            let around = texts.map(|n| *self.places.entry(n.id()).or_insert_with(|| places(n))).max().unwrap_or(0);
            chars.min(around).max(1) + count.saturating_sub(1)
        } else {
            0
        };
        self.pieces.insert(n.id(), found);
        found
    }

    /// The pieces of all the text in `n`, a text or a span, found once.
    fn all_pieces(&mut self, n: XNode<'a, 'i>) -> u64 {
        if let Some(found) = self.all_pieces.get(&n.id()) {
            return *found;
        }
        let (mut found, mut stack) = (0u64, vec![n]);
        while let Some(n) = stack.pop() {
            found = found.saturating_add(self.pieces(n));
            stack.extend(spans(n));
        }
        self.all_pieces.insert(n.id(), found);
        found
    }

    /// How many times usvg looks for each paint of text or span `n`, or copies it: for each of its pieces,
    /// and for each line of [`Reader::drawn_lines`].
    fn painted(&mut self, n: XNode<'a, 'i>) -> u64 {
        self.pieces(n).saturating_add(self.drawn_lines(n))
    }

    /// How many lines text or span `n` gives the pieces inside it: one of each kind for each. A text
    /// gives the lines asked for around it or in a copy too, which aren't followed: any in the SVG
    /// count.
    fn drawn_lines(&mut self, n: XNode<'a, 'i>) -> u64 {
        let own = self.own(n)[DECORATION];
        let kinds = if self.lined && (own.inherits || svg_name(n) == Some("text")) { 3 } else { own.value.map_or(0, lines) };
        if kinds > 0 { self.all_pieces(n).saturating_mul(kinds) } else { 0 }
    }

    /// [`vertices`] of shape `n`, found once; 0 in an SVG without markers.
    fn drawn_mid(&mut self, n: XNode) -> u64 {
        if !self.markers {
            return 0;
        }
        // Reading the curves of a large arc one by one could take as long here as in usvg.
        let large = self.curves(n).vertices;
        *self.vertices.entry(n.id()).or_insert_with(|| large.unwrap_or_else(|| vertices(n)))
    }

    /// The elements to read in a part. A filter and a pattern without content of its own have none:
    /// they are linked here, as are the clip path of a clip path and the mask of a mask.
    fn contents(&mut self, at: usize, part: Part<'a, 'i>) -> Vec<XNode<'a, 'i>> {
        let node = part.node;
        if part.shown {
            return vec![node];
        }
        self.note_given(node);
        match svg_name(node) {
            Some(name @ ("clipPath" | "mask")) => {
                let prop = if name == "mask" { MASK } else { CLIP };
                let taken = self.taken_there(node, prop);
                self.link_own(at, node, prop, taken, false, Times::used(1, 1));
            }
            Some(name @ ("pattern" | "filter")) => {
                let Some(holder) = self.holder(node) else { return vec![] };
                if holder != node {
                    let to = self.part(holder, false);
                    self.add_link(Link { from: at, to, own: None, kind: Kind::Content }, Times::used(1, 1));
                    return vec![];
                }
                if name == "filter" {
                    self.link_images(at, node);
                    return vec![];
                }
            }
            _ => {}
        }
        node.children().filter(is_part).collect()
    }

    /// Notes in [`Reader::given`] what the elements inside resource `node` name of its own kind.
    fn note_given(&mut self, node: XNode<'a, 'i>) {
        let props: Vec<usize> = BREAKABLE.into_iter().filter(|p| svg_name(node) == SERVERS.get(*p).copied()).collect();
        if props.is_empty() {
            return;
        }
        for n in elements(node) {
            let own = self.own(n);
            for prop in &props {
                if own[*prop].inherits {
                    continue;
                }
                for (target, _) in self.named(n, *prop).iter() {
                    self.given.insert((node.id(), target.id(), *prop));
                }
            }
        }
    }

    /// Links filter `node` to the elements its `feImage`s show. usvg makes nothing of a span one names.
    fn link_images(&mut self, at: usize, node: XNode<'a, 'i>) {
        for image in node.children().filter(|c| svg_name(*c) == Some("feImage")) {
            if let Some(target) = self.shown_by(image).filter(|n| !is_span(*n)) {
                let to = self.part(target, true);
                self.add_link(Link { from: at, to, own: None, kind: Kind::Other }, Times::used(1, 1));
            }
        }
    }

    /// Links part `at`, a clip path when `clip`, which shows the element of `step` `times` times at
    /// their level, to what that element uses, and adds the elements inside it to `next`. Gives the
    /// inherited properties it takes, by index, with what gives each.
    fn element(&mut self, at: usize, step: Step<'a, 'i>, clip: bool, times: Times, next: &mut Vec<Step<'a, 'i>>) -> Vec<(usize, Giver<'a, 'i>)> {
        let Step { node: n, place, mut around, taken, copied } = step;
        let Some(name) = svg_name(n).filter(|_| self.is_made(n, place, clip)) else { return vec![] };
        let own = self.own(n);
        let hidden = is_hidden(&own);
        let (inside, copy): (Vec<_>, _) = match name {
            "use" => match self.measure.shows(n) {
                Shows::All(target) if !(clip && svg_name(target) == Some("symbol")) => (vec![(target, Place::Used)], true),
                // The other `<use>` shows nothing; this one is still an element with a child.
                Shows::Bare(_) => (vec![], true),
                _ => return vec![],
            },
            _ if name == "text" || place == Place::Text => (spans(n).map(|c| (c, Place::Text)).collect(), copied),
            "a" | "g" | "svg" | "switch" | "symbol" => (n.children().filter(is_part).map(|c| (c, Place::Child)).collect(), copied),
            _ => (vec![], copied),
        };
        let [clip_path, mask, filter] = taken;
        if place != Place::Text {
            self.link_own(at, n, CLIP, clip_path, copied, times);
        }
        if place != Place::Text && !clip {
            self.link_own(at, n, MASK, mask, copied, times);
            // What inherits a `filter` usvg drops keeps it.
            let kept = |r: &mut Self| inside.iter().any(|(c, _)| svg_name(*c).is_some() && r.own(*c)[FILTER].inherits);
            if copied || !self.unfiltered.contains(&n.id()) || (name == "use" && inside.is_empty()) || kept(self) {
                self.link_own(at, n, FILTER, filter, copied, times);
            }
        }
        for (prop, (own, giver)) in own.iter().zip(&mut around).enumerate().filter(|(_, (own, _))| !clip && own.value.is_some()) {
            if own.inherits {
                let n = self.outer.entry((n.id(), copied, prop)).or_default().entry(*giver).or_default();
                *n = n.saturating_add(times.used);
            }
            *giver = Some((n, copied));
        }
        // The line under, over or through a span has the paints of the element that asks for it, which
        // may be a hidden span around it. Whether a span inside is drawn without that line isn't read.
        let lined = !inside.is_empty() && (own[DECORATION].inherits || own[DECORATION].value.is_some_and(|v| lines(v) > 0));
        for (node, place) in inside {
            let own = self.own(node);
            let mut inside = taken;
            for (taken, prop) in inside.iter_mut().zip(TAKEN) {
                *taken = if own[prop].inherits { self.given_by((n, copied), prop, *taken) } else { None };
            }
            next.push(Step { node, place, around, taken: inside, copied: copy });
        }
        let uses = if clip {
            0
        } else if is_shape(name) {
            INHERITED
        } else if (place == Place::Text && (!hidden || lined)) || matches!(name, "text" | "use") {
            PAINTS
        } else {
            0
        };
        around.into_iter().enumerate().take(uses).collect()
    }

    /// Links part `at`, `times` times, to what the inherited property at index `prop` names around
    /// its contents: in the resource itself, or the nearest element around it that gives the
    /// property.
    fn link_around(&mut self, at: usize, part: Part<'a, 'i>, prop: usize, times: Times) {
        let Part { node, shown } = part;
        let mut next = if shown { node.parent_element() } else { Some(node) };
        // An `inherit` holds a value of its own that usvg doesn't drop with the one it was taken from.
        let mut certain = true;
        while let Some(e) = next {
            let own = self.own(e)[prop];
            certain &= !own.inherits;
            self.link(at, prop, e, certain && e == node, certain, times);
            next = e.parent_element().filter(|_| own.value.is_none() || own.inherits);
        }
    }

    /// Does usvg drop link `l` (`fix_recursive_patterns` and `fix_recursive_links`): one of a
    /// resource to itself, or back to a resource earlier in the document that names it by the same
    /// property?
    fn dropped(&self, l: &Link) -> bool {
        let Some(prop) = l.own.filter(|p| BREAKABLE.contains(p)) else { return false };
        let (Some(from), Some(to)) = (self.parts.get(l.from), self.parts.get(l.to)) else { return false };
        if from.shown || svg_name(from.node) != svg_name(to.node) {
            return false;
        }
        if l.from == l.to {
            return true;
        }
        // usvg finds patterns by id, so another with the id of either may make it drop the link
        // the other way instead.
        let twice = |p: &Part| id_of(p.node).is_some_and(|id| self.repeated.contains(id));
        let link_back = Link { from: l.to, to: l.from, own: Some(prop), kind: Kind::of(prop) };
        let back = self.given.contains(&(to.node.id(), from.node.id(), prop)) || self.links.contains_key(&link_back);
        to.node.id().get() < from.node.id().get() && back && !(prop <= STROKE && (twice(from) || twice(to)))
    }

    /// How often usvg converts the parts the root leads to. An error when a circle among them, or along
    /// the `href`s of one, doesn't end, or nests too deep before it does: the elements of the parts with
    /// such `href`s, if any.
    fn reuse(&self) -> Result<Reuse, Vec<roxmltree::NodeId>> {
        // The parts each part leads to, and those leading to it.
        let (mut to, mut back) = (vec![vec![]; self.parts.len()], vec![vec![]; self.parts.len()]);
        // What each part leads to by each link, and how many times.
        let mut uses = vec![vec![]; self.parts.len()];
        // The level of the deepest element in the first part that leads to the second.
        let mut levels = Levels::new();
        for (l, times) in self.links.iter().filter(|(l, _)| !self.dropped(l)) {
            if let (Some(to), Some(back), Some(uses)) = (to.get_mut(l.from), back.get_mut(l.to), uses.get_mut(l.from)) {
                let deepest = levels.entry((l.from, l.to)).or_insert_with(|| {
                    to.push(l.to);
                    back.push(l.from);
                    0
                });
                *deepest = times.level.max(*deepest);
                uses.push((*l, *times));
            }
        }
        let is_marker = |at: usize| self.parts.get(at).is_some_and(|p| svg_name(p.node) == Some("marker"));
        // How deep the circles of markers, and the parts behind them, nest on the deepest way to each
        // part from the groups before it: `None` for a part none of them leads to. Circles that don't
        // lead to each other don't nest in each other, nor does the art beside the element that leads
        // to a part. What is around the first circle is left to `depth`.
        let mut around: Vec<Option<usize>> = vec![None; self.parts.len()];
        let groups = circles(&to, &back);
        let lost = groups.iter().flatten().filter(|at| self.lost.contains(*at));
        let lost: Vec<_> = lost.filter_map(|at| self.parts.get(*at)).map(|part| part.node.id()).collect();
        if !lost.is_empty() {
            return Err(lost);
        }
        for circle in &groups {
            // How deep what is around each part nests: `None` before the first circle.
            let nested = if let [only] = circle[..] {
                // A marker isn't drawn in itself.
                if !is_marker(only) && to.get(only).is_some_and(|to| to.contains(&only)) {
                    return Err(vec![]);
                }
                vec![(only, around.get(only).copied().flatten().filter(|before| *before > 0))]
            } else if circle.iter().all(|at| is_marker(*at)) {
                self.marker_depths(circle, &to, &levels, &around).into_iter().map(|(at, before)| (at, Some(before))).collect()
            } else {
                return Err(vec![]);
            };
            for (at, before) in nested {
                if before.is_some_and(|before| before + self.height(at) > MAX_ELEMENT_DEPTH) {
                    return Err(vec![]);
                }
                for next in to.get(at).into_iter().flatten() {
                    let nested = before.map_or(0, |before| before + level(&levels, at, *next));
                    if let Some(around) = around.get_mut(*next) {
                        *around = (*around).max(Some(nested));
                    }
                }
            }
        }
        Ok(self.count(&groups, &uses, &self.most_kept(&back)))
    }

    /// How deep the elements in the part at index `at` are, with the part itself.
    fn height(&self, at: usize) -> usize {
        self.heights.get(at).copied().unwrap_or(0)
    }

    /// How deep what is around each marker of `circle` nests on the deepest way to it, with what is
    /// `around` the one the way starts at. In each marker on the way, only what is around the element that
    /// leads to the next counts (`levels`). usvg draws no marker inside itself, so a way has each marker
    /// once. Stops at the first way that is too deep. Once the looks at its links are used up
    /// ([`LINK_LOOKS`]), each marker counts as nested in all the others. Each circle has looks of its own,
    /// because the order the circles are read in isn't fixed.
    fn marker_depths(&self, circle: &[usize], to: &[Vec<usize>], levels: &Levels, around: &[Option<usize>]) -> Vec<(usize, usize)> {
        let members: HashSet<usize> = circle.iter().copied().collect();
        let inside = |at: &usize| {
            let next: HashSet<usize> = to.get(*at).into_iter().flatten().copied().filter(|next| next != at && members.contains(next)).collect();
            (*at, next)
        };
        let links: HashMap<usize, HashSet<usize>> = circle.iter().map(inside).collect();
        let looks = (LOOKS / self.links.len().max(1)).clamp(1, LINK_LOOKS);
        let mut left = links.values().map(HashSet::len).sum::<usize>().saturating_mul(looks);
        let mut depths: HashMap<usize, usize> = HashMap::new();
        // Markers to follow, each with how deep what is around it nests, and how many markers of the
        // way are around it.
        let entered = |at: &usize| around.get(*at).copied().flatten().map(|before| (*at, before, 0));
        let mut stack: Vec<(usize, usize, usize)> = circle.iter().filter_map(entered).collect();
        // The markers around the one being followed, and the same ones to look one up.
        let (mut way, mut drawn) = (vec![], HashSet::new());
        while let Some((at, before, markers)) = stack.pop() {
            for left_behind in way.drain(markers..) {
                drawn.remove(&left_behind);
            }
            let deepest = depths.entry(at).or_default();
            *deepest = before.max(*deepest);
            if before + self.height(at) > MAX_ELEMENT_DEPTH {
                break;
            }
            way.push(at);
            drawn.insert(at);
            let Some(next) = links.get(&at) else { continue };
            let Some(fewer) = left.checked_sub(next.len()) else {
                let before = circle.iter().filter_map(|at| around.get(*at).copied().flatten()).max().unwrap_or(0);
                let leading = |at: &usize| links.get(at).into_iter().flatten().map(|next| level(levels, *at, *next)).max().unwrap_or(0);
                let all = before + circle.iter().map(leading).sum::<usize>();
                return circle.iter().map(|at| (*at, all - leading(at))).collect();
            };
            left = fewer;
            stack.extend(next.iter().filter(|at| !drawn.contains(*at)).map(|next| (*next, before + level(levels, at, *next), way.len())));
        }
        depths.into_iter().collect()
    }

    /// The conversions of the parts in `groups`, each group after all that lead to it. `uses` holds
    /// what each part leads to, and how many times; `most` is that of [`Reader::most_kept`].
    fn count(&self, groups: &[Vec<usize>], uses: &[Vec<(Link, Times)>], most: &[u64]) -> Reuse {
        let mut reuse = Reuse::default();
        let mut images: HashMap<XNode, Usage> = HashMap::new();
        // The uses of each part by name, and those of its content ([`Kind::Content`]).
        let mut found = vec![(Uses::default(), Uses::default()); self.parts.len()];
        if let Some((named, _)) = found.first_mut() {
            *named = Uses::ONCE;
        }
        // The links followed in the circles of markers: usvg converts a marker for about each of them,
        // so an SVG with more is past the limit on conversions.
        let mut left = chunks::count(MAX_NODES);
        // How many shapes take the fill, and the stroke, of what they are shown for.
        let mut borrowed = [0u64; PAINTS];
        // How many times usvg copies both of those besides.
        let mut passed = 0u64;
        // What counts in [`SHARES`] of an element.
        let mut shares = Size::default();
        for group in groups {
            let times = |at: &usize| {
                let most = most.get(*at).copied().unwrap_or(1);
                (*at, found.get(*at).map_or(Uses::default(), |(named, content)| self.kept(*at, *named, most).add(*content)))
            };
            let mut all: HashMap<usize, Uses> = group.iter().map(times).collect();
            if all.len() > 1 {
                all = nested_uses(&all, uses, &mut left);
            }
            for (at, part) in &all {
                for (link, n) in uses.get(*at).into_iter().flatten().filter(|(l, _)| !all.contains_key(&l.to)) {
                    if let Some((named, content)) = found.get_mut(link.to) {
                        let sum = if link.kind == Kind::Content { content } else { named };
                        *sum = sum.add(part.through(link, *n));
                    }
                }
            }
            for (at, part) in all {
                let more = self.more.get(at).copied().unwrap_or_default();
                self.list(&mut reuse.listed, at, part, &more);
                for (all, n) in borrowed.iter_mut().zip(more.borrowed) {
                    *all = all.saturating_add(part.made.saturating_mul(n));
                }
                passed = passed.saturating_add(part.inside.saturating_mul(more.passed));
                shares.made = shares.made.saturating_add(part.made.saturating_mul(more.size.made));
                shares.read = shares.read.saturating_add(part.read.max(part.inside).saturating_mul(more.size.read));
                shares.read = shares.read.saturating_add(part.inside.saturating_mul(more.converting));
                // The root's own elements are counted as elements.
                if at == 0 {
                    continue;
                }
                let size = self.sizes.get(at).copied().unwrap_or_default();
                reuse.converted = reuse.converted.saturating_add(part.made.saturating_sub(1).saturating_mul(size.made));
                reuse.walked = reuse.walked.saturating_add(part.read.max(part.inside).saturating_mul(size.read));
                reuse.reread = reuse.reread.saturating_add(part.reread.saturating_mul(size.read));
                for (image, times) in self.images.get(at).into_iter().flatten() {
                    let usage = images.entry(*image).or_insert(Usage::ONCE);
                    usage.copies = usage.copies.saturating_add(part.made.saturating_sub(part.asked).saturating_mul(*times));
                    usage.reads = usage.reads.saturating_add(part.read.saturating_sub(part.asked).saturating_mul(*times));
                }
            }
        }
        // Each shape that takes a paint by `context-fill` or `context-stroke` gets a copy of it, also
        // of one usvg keeps. Which paint it takes isn't followed: the largest one lent counts.
        let copies = if borrowed == [0; PAINTS] { vec![] } else { self.paint_copies(groups, uses) };
        for (paint, borrowed) in borrowed.into_iter().enumerate() {
            let Some(largest) = self.largest_lent(paint, uses, &copies) else { continue };
            shares = shares.add(largest, borrowed);
            // Which kind it is isn't followed either.
            for kind in ["pattern", "linearGradient", "radialGradient"] {
                reuse.listed.add(kind, borrowed, borrowed);
            }
        }
        // Each copy of the two has the dashes of the stroke, and a shape keeps those of a stroke it takes.
        // Whose dashes they are isn't followed either.
        let [fills, strokes] = borrowed;
        let dashes = shares_of(self.lent);
        shares = shares.add(Size { made: dashes, read: 0 }, strokes);
        shares = shares.add(Size { made: 0, read: dashes }, passed.saturating_add(fills).saturating_add(strokes));
        reuse.converted = reuse.converted.saturating_add(shares.made / SHARES);
        reuse.walked = reuse.walked.saturating_add(shares.read / SHARES);
        for (image, more) in images.into_iter().filter(|(_, usage)| *usage != Usage::ONCE) {
            // usvg asks for an image by its `href`, or by its `xlink:href` when it has no other.
            if let Some(href) = link_of(image) {
                let usage = reuse.images.entry(href.to_owned()).or_insert(Usage::ONCE);
                usage.copies = usage.copies.saturating_add(more.copies - 1);
                usage.reads = usage.reads.saturating_add(more.reads - 1);
            }
        }
        reuse
    }

    /// Adds to `listed` the resources the part at index `at` puts in the tree, used as `part` tells.
    fn list(&self, listed: &mut Listed, at: usize, part: Uses, more: &More) {
        if let Some(name) = self.parts.get(at).filter(|p| !p.shown).and_then(|p| svg_name(p.node)) {
            listed.add(name, part.read, part.made);
        }
        for (kind, n) in [("clipPath", more.clips), ("filter", Size { made: more.filters, read: more.filters })] {
            listed.add(kind, part.read.saturating_mul(n.read), part.made.saturating_mul(n.made));
        }
    }

    /// What a copy of each part comes to, in [`SHARES`] of an element, for a shape that takes it by
    /// `context-fill` or `context-stroke`, with the content the part takes from another; `groups` and
    /// `uses` as in [`Reader::count`].
    fn paint_copies(&self, groups: &[Vec<usize>], uses: &[Vec<(Link, Times)>]) -> Vec<Size> {
        // Copied to the bounds of the shape, a part has its own paints of that kind copied too.
        let mut fitted = vec![Size::default(); self.parts.len()];
        let mut copies = fitted.clone();
        for at in groups.iter().rev().flatten().copied() {
            let size = |at: usize| {
                let more = self.more.get(at).map_or(Size::default(), |more| more.size);
                more.add(self.sizes.get(at).copied().unwrap_or_default(), SHARES)
            };
            let (mut plain, mut whole) = (size(at), size(at));
            for (link, times) in uses.get(at).into_iter().flatten() {
                let inside = fitted.get(link.to).copied().unwrap_or_default();
                match link.kind {
                    Kind::Content => {
                        plain = plain.add(size(link.to), 1);
                        whole = whole.add(inside, 1);
                    }
                    Kind::Paint(_) if !self.keeps(link.to) => whole = whole.add(inside, times.used),
                    _ => {}
                }
            }
            // One of the bounds of the shape is copied to them first, then once more.
            let copy = if self.keeps(at) { plain } else { whole.add(whole, 1) };
            if let (Some(a), Some(b)) = (fitted.get_mut(at), copies.get_mut(at)) {
                (*a, *b) = (whole, copy);
            }
        }
        copies
    }

    /// The largest of `copies` ([`Reader::paint_copies`]) among the patterns and gradients a `<use>`
    /// or a shape with markers takes by the property at index `paint`; `uses` as in
    /// [`Reader::count`].
    fn largest_lent(&self, paint: usize, uses: &[Vec<(Link, Times)>], copies: &[Size]) -> Option<Size> {
        let as_paint = |kind: Kind| kind == Kind::Paint(paint) || (self.crosses && matches!(kind, Kind::Paint(_)));
        let lent = uses.iter().flatten().filter(|(l, times)| as_paint(l.kind) && times.lent);
        let lent = lent.filter_map(|(l, _)| copies.get(l.to)).copied();
        lent.reduce(|a, b| Size { made: a.made.max(b.made), read: a.read.max(b.read) })
    }

    /// What `uses` of the part at index `at` by name come to, when usvg keeps what it made of it, after
    /// converting it at most `most` times. It keeps any pattern or gradient, and copies it at each use
    /// when [`Reader::keeps`] doesn't hold.
    fn kept(&self, at: usize, uses: Uses, most: u64) -> Uses {
        let pattern = self.parts.get(at).is_some_and(|p| !p.shown && (svg_name(p.node) == Some("pattern") || is_gradient(p.node)));
        let kept = |keeps: bool, n: u64| if keeps { n.min(most) } else { n };
        let keeps = self.keeps(at);
        let filled = self.filled.get(at).copied().unwrap_or(false);
        let simple = self.simple.get(at).copied().unwrap_or(false);
        Uses {
            made: kept(keeps, uses.made),
            asked: kept(keeps || pattern, uses.asked),
            inside: kept(filled && (keeps || pattern), uses.inside),
            reread: if simple && keeps { uses.read.saturating_sub(most) } else { 0 },
            ..uses
        }
    }

    /// Is `part` a pattern whose elements have no paint server, clip path (as a nested `<svg>` has),
    /// mask, filter or image, nor show others? usvg looks each of those up among all it found so far,
    /// so reading them again takes longer than reading a shape.
    fn is_simple(&mut self, part: Part<'a, 'i>) -> bool {
        if part.shown || svg_name(part.node) != Some("pattern") {
            return false;
        }
        let Some(holder) = self.holder(part.node) else { return false };
        if let Some(found) = self.simple_in.get(&holder.id()) {
            return *found;
        }
        let painted = |own: &[Own]| {
            own.iter().take(PAINTS).filter_map(|o| o.value).any(|v| {
                matches!(
                    svgtypes::Paint::from_str(v),
                    Ok(svgtypes::Paint::FuncIRI(..) | svgtypes::Paint::ContextFill | svgtypes::Paint::ContextStroke)
                )
            })
        };
        let given = |o: &Own| o.inherits || o.value.is_some_and(|v| v != "none");
        let found = !holder.ancestors().filter(|n| n.is_element()).any(|n| painted(&self.own(n)))
            && !elements(holder).into_iter().skip(1).any(|n| {
                let own = self.own(n);
                matches!(svg_name(n), Some("use" | "image" | "svg")) || painted(&own) || own[CLIP..=FILTER].iter().any(given)
            });
        self.simple_in.insert(holder.id(), found);
        found
    }

    /// Is `part` a pattern, mask or clip path that never comes out empty where usvg converts its
    /// content: does it hold a plain shape, alone or in plain groups? A property that may drop the
    /// shape, or one of the groups, makes it not plain, whatever its value.
    fn is_filled(&mut self, part: Part<'a, 'i>) -> bool {
        // The view box of a pattern may scale its content past any number.
        let (holder, link) = match svg_name(part.node).filter(|_| self.plain && !part.shown) {
            Some("pattern") if self.linked_attribute(part.node, "viewBox").is_none() => (self.holder(part.node), None),
            Some("mask") => (Some(part.node), Some(MASK)),
            Some("clipPath") => (Some(part.node), Some(CLIP)),
            _ => return false,
        };
        // An empty mask of a mask drops it, as does the clip path of a clip path.
        if link.map(|prop| self.own(part.node)[prop]).is_some_and(|o| o.value.is_some() || o.inherits) {
            return false;
        }
        holder.is_some_and(|n| self.holds_plain_shape(n, link == Some(CLIP)))
    }

    /// Does resource `holder`, a clip path when `clip`, hold a plain shape ([`Reader::is_filled`])?
    /// Reads the content that many patterns take from one once.
    fn holds_plain_shape(&mut self, holder: XNode<'a, 'i>, clip: bool) -> bool {
        if let Some(found) = self.plain_in.get(&holder.id()) {
            return *found;
        }
        let mut found = false;
        let mut stack: Vec<_> = holder.children().collect();
        while let Some(n) = stack.pop() {
            let group = svg_name(n) == Some("g") && !clip;
            // The style sheets' rules are matched only for what may be plain.
            if !(group || is_plain_shape(n)) || self.own(n)[CLIP..=DISPLAY].iter().any(|o| o.value.is_some() || o.inherits) {
                continue;
            }
            let dropped = |a: roxmltree::Attribute| match a.name() {
                "transform" | "requiredFeatures" | "requiredExtensions" | "systemLanguage" => true,
                "style" => a.value().contains("transform"),
                _ => false,
            };
            if n.attributes().any(dropped) {
                continue;
            }
            if !group {
                found = true;
                break;
            }
            stack.extend(n.children());
        }
        self.plain_in.insert(holder.id(), found);
        found
    }

    /// Does usvg keep what it made of the part at index `at`, and use it again without a copy: a
    /// pattern, mask, clip path or filter whose units are all `userSpaceOnUse`?
    fn keeps(&self, at: usize) -> bool {
        let Some(Part { node, shown: false }) = self.parts.get(at).copied() else { return false };
        // Each attribute, and whether it stands for `userSpaceOnUse` when it isn't given.
        let units: &[(&str, bool)] = match svg_name(node) {
            Some("clipPath") => &[("clipPathUnits", true)],
            Some("mask") => &[("maskUnits", false), ("maskContentUnits", true)],
            Some("pattern") => &[("patternUnits", false), ("patternContentUnits", true)],
            Some("filter") => &[("filterUnits", false), ("primitiveUnits", true)],
            Some("linearGradient" | "radialGradient") => &[("gradientUnits", false)],
            _ => return false,
        };
        units.iter().all(|(name, default)| match self.linked_attribute(node, name) {
            Some("userSpaceOnUse") => true,
            Some("objectBoundingBox") => false,
            _ => *default,
        })
    }

    /// Attribute `name` of resource `n`, or for a pattern, filter or gradient without it, of the
    /// first one that has it along its `href`s. A gradient takes its lengths only from gradients of its
    /// own kind.
    fn linked_attribute(&self, n: XNode<'a, 'i>, name: &str) -> Option<&'a str> {
        let kind = svg_name(n);
        let linked = matches!(kind, Some("pattern" | "filter")) || is_gradient(n);
        let is_length = kind.and_then(viewports::lengths).is_some_and(|(_, lengths)| lengths.iter().any(|(length, _)| *length == name));
        let may_give = |e: XNode| if is_length { svg_name(e) == kind } else { is_kin(e, n) };
        let mut seen = HashSet::new();
        let mut next = Some(n);
        while let Some(e) = next.filter(|e| may_give(*e) && self.look() && seen.insert(e.id())) {
            if let Some(value) = attribute(e, name) {
                return Some(value);
            }
            next = self.shown_by(e).filter(|_| linked);
        }
        None
    }
}

/// The resources of each kind in the tree usvg makes of an SVG, those of the SVG images it shows
/// included. usvg lists each once, and looks for each it comes to among all those listed before.
/// By the index of their kind in [`Listed::KINDS`], how often it comes to one, and at most how many
/// different ones it finds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Listed([(u64, u64); Listed::KINDS.len()]);

impl Listed {
    /// The resources usvg keeps a list of each: a marker leaves none in the tree.
    const KINDS: [&str; 6] = ["pattern", "linearGradient", "radialGradient", "clipPath", "mask", "filter"];

    /// How many resources times how many different ones count as one element read: usvg compares two
    /// pointers half as many times.
    const COMPARED: u128 = 4096;

    /// An unlimited count. Comparisons count toward the drawing's traversal limit.
    pub(super) const MOST: Listed = Listed([(u64::MAX, u64::MAX); Listed::KINDS.len()]);

    fn add(&mut self, kind: &str, read: u64, made: u64) {
        if let Some((_, of)) = Listed::KINDS.iter().zip(&mut self.0).find(|(name, _)| **name == kind) {
            *of = (of.0.saturating_add(read), of.1.saturating_add(made));
        }
    }

    /// Those of an SVG image that usvg uses as `usage` tells.
    fn within(self, usage: Usage) -> Listed {
        Listed(self.0.map(|(read, made)| (read.saturating_mul(usage.reads), made.saturating_mul(usage.copies))))
    }

    /// Those of an SVG image in `svgs` SVGs, one inside the other: usvg looks for each again in the
    /// tree of each of them.
    pub(super) fn inside(self, svgs: u64) -> Listed {
        Listed(self.0.map(|(read, made)| (read.saturating_mul(svgs), made)))
    }

    /// These and `other`, in one tree.
    pub(super) fn with(mut self, other: Listed) -> Listed {
        for (kind, (read, made)) in Listed::KINDS.iter().zip(other.0) {
            self.add(kind, read, made);
        }
        self
    }

    /// The elements read that looking for each among the others counts as.
    pub(super) fn compared(self) -> u64 {
        self.0.into_iter().fold(0, |sum: u64, (read, made)| {
            let compared = u128::from(read) * u128::from(made) / Listed::COMPARED;
            sum.saturating_add(u64::try_from(compared).unwrap_or(u64::MAX))
        })
    }
}

/// How many elements a part holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Size {
    /// As usvg makes them: an element with long values counts as more.
    made: u64,
    /// As it reads them.
    read: u64,
}

impl Size {
    /// With `n` times `other`.
    fn add(self, other: Size, n: u64) -> Size {
        Size { made: self.made.saturating_add(other.made.saturating_mul(n)), read: self.read.saturating_add(other.read.saturating_mul(n)) }
    }
}

/// How many times usvg uses a part.
#[derive(Clone, Copy, Default)]
struct Uses {
    /// How many times it makes what it makes of the part, copies among them.
    made: u64,
    /// How many of those at least it converts, asking for the images in the part.
    asked: u64,
    /// How many times it reads it.
    read: u64,
    /// How many times it may convert the part, with what the part uses: at each use, also when it
    /// keeps the part, as it doesn't keep one that comes out empty.
    inside: u64,
    /// How many of `read` only go over a simple pattern usvg keeps again ([`Reuse::reread`]).
    reread: u64,
}

impl Uses {
    /// Those of the document's root.
    const ONCE: Uses = Uses { made: 1, asked: 1, read: 1, inside: 1, reread: 0 };
    const ENDLESS: Uses = Uses { made: u64::MAX, asked: u64::MAX, read: u64::MAX, inside: u64::MAX, reread: 0 };

    fn add(self, other: Uses) -> Uses {
        Uses {
            made: self.made.saturating_add(other.made),
            asked: self.asked.saturating_add(other.asked),
            read: self.read.saturating_add(other.read),
            inside: self.inside.saturating_add(other.inside),
            reread: self.reread.saturating_add(other.reread),
        }
    }

    /// What `times` of `link` from the part come to for the part it leads to. Content is made with the
    /// part that takes it, and a paint is copied with a pattern that is.
    fn through(self, link: &Link, times: Times) -> Uses {
        let made = match link.kind {
            Kind::Content => self.made,
            Kind::Paint(_) => self.made.max(self.inside),
            Kind::Other => self.inside,
        };
        Uses {
            made: made.saturating_mul(times.used),
            asked: self.asked.saturating_mul(times.used),
            read: self.read.saturating_mul(times.used),
            inside: self.inside.saturating_mul(times.used.saturating_add(times.looked_up)),
            // A pattern reads the content it takes from another as often as itself.
            reread: if link.kind == Kind::Content { self.reread.saturating_mul(times.used) } else { 0 },
        }
    }
}

/// The uses of each marker of a circle, `from` holding those from outside it and `uses` what each part
/// leads to: usvg follows every way through the circle, and draws no marker inside itself. Takes the
/// links it follows from `left`; when there are no more, each marker counts as used without end.
fn nested_uses(from: &HashMap<usize, Uses>, uses: &[Vec<(Link, Times)>], left: &mut usize) -> HashMap<usize, Uses> {
    let within = |at: &usize| {
        let links = uses.get(*at).into_iter().flatten().filter(|(l, _)| l.to != *at && from.contains_key(&l.to));
        (*at, links.copied().collect::<Vec<_>>())
    };
    let links: HashMap<usize, Vec<(Link, Times)>> = from.keys().map(within).collect();
    let mut all: HashMap<usize, Uses> = from.keys().map(|at| (*at, Uses::default())).collect();
    // Markers to follow, each with its uses there and how many are around it.
    let mut stack: Vec<(usize, Uses, usize)> = from.iter().map(|(at, part)| (*at, *part, 0)).collect();
    // The markers around the one being followed, and the same ones to look one up.
    let (mut way, mut drawn) = (vec![], HashSet::new());
    while let Some((at, part, around)) = stack.pop() {
        for left_behind in way.drain(around..) {
            drawn.remove(&left_behind);
        }
        if part.inside == 0 {
            continue;
        }
        if let Some(sum) = all.get_mut(&at) {
            *sum = sum.add(part);
        }
        way.push(at);
        drawn.insert(at);
        let next = links.get(&at).map_or(&[][..], Vec::as_slice);
        let Some(fewer) = left.checked_sub(next.len()) else {
            *left = 0;
            return from.keys().map(|at| (*at, Uses::ENDLESS)).collect();
        };
        *left = fewer;
        stack.extend(next.iter().filter(|(l, _)| !drawn.contains(&l.to)).map(|(l, n)| (l.to, part.through(l, *n), way.len())));
    }
    all
}

/// The level of the deepest element in the first part that leads to the second, from 1 for the part
/// itself.
type Levels = HashMap<(usize, usize), usize>;

fn level(levels: &Levels, from: usize, to: usize) -> usize {
    levels.get(&(from, to)).copied().unwrap_or(0)
}

/// The groups of parts that lead to each other, among those the first part leads to; a part in no
/// circle is a group of its own. Each group comes before those it leads to. `to` and `back` hold the
/// parts each part leads to and is led to by.
fn circles(to: &[Vec<usize>], back: &[Vec<usize>]) -> Vec<Vec<usize>> {
    // Each part after those it leads to, as far as circles allow.
    let (mut reached, mut order) = (HashSet::new(), vec![]);
    let mut stack = vec![(0, false)];
    while let Some((at, done)) = stack.pop() {
        if done {
            order.push(at);
        } else if reached.insert(at) {
            stack.push((at, true));
            stack.extend(to.get(at).into_iter().flatten().map(|to| (*to, false)));
        }
    }
    // From the last one, the parts that lead to it and aren't in a group yet are its group.
    let mut groups = vec![];
    for at in order.into_iter().rev() {
        let (mut group, mut stack) = (vec![], vec![at]);
        while let Some(at) = stack.pop() {
            if reached.remove(&at) {
                group.push(at);
                stack.extend(back.get(at).into_iter().flatten());
            }
        }
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">{body}</svg>"#)
    }

    fn is_endless(body: &str) -> bool {
        measured(body).is_none()
    }

    /// What [`measure`] counts in `body`.
    fn measured(body: &str) -> Option<Reuse> {
        measure(&roxmltree::Document::parse(&svg(body)).unwrap()).ok()
    }

    /// `body` isn't endless, and usvg reads it to the end.
    fn assert_read(body: &str) {
        assert!(!is_endless(body), "{body}");
        let tree = usvg::Tree::from_str(&svg(body), &usvg::Options::default()).unwrap();
        assert_eq!(tree.size().width(), 10.0, "{body}");
    }

    /// Pattern `id` whose rectangle has the attributes `rect`.
    fn pattern(id: &str, rect: &str) -> String {
        format!("<pattern id='{id}' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='2' height='2' {rect}/></pattern>")
    }

    const FILLED: &str = "<rect width='9' height='9' fill='url(#a)'/>";

    #[test]
    fn three_patterns_in_a_circle_are_endless() {
        let ring = |links: [&str; 3]| {
            let [a, b, c] = links;
            format!("{}{}{}{FILLED}", pattern("a", a), pattern("b", b), pattern("c", c))
        };
        assert!(is_endless(&ring(["fill='url(#b)'", "fill='url(#c)'", "fill='url(#a)'"])));
        assert!(is_endless(&ring(["stroke='url(#b)'", "style='fill:url(#c)'", "fill='url(#a) red'"])));
        let sheet = "<style>rect:first-child{fill:url(#b)}rect.c:first-child{fill:url(#c)}</style>";
        assert!(is_endless(&format!("{sheet}{}", ring(["", "class='c' style='stroke:none'", "style='fill:url(#a)'"]))));
        // The last value counts: the circle is open.
        assert_read(&format!("{sheet}{}", ring(["style='fill:red'", "class='c'", "style='fill:url(#a)'"])));
        assert_read(&ring(["fill='url(#b)'", "fill='url(#c)'", "fill='red'"]));
    }

    #[test]
    fn a_circle_by_fill_and_stroke_is_endless() {
        assert!(is_endless(&format!("{}{}{FILLED}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"))));
        // usvg breaks these.
        assert_read(&format!("{}{}{FILLED}", pattern("a", "fill='url(#b)'"), pattern("b", "fill='url(#a)'")));
        assert_read(&format!("{}{FILLED}", pattern("a", "fill='url(#a)' stroke='url(#a)'")));
    }

    #[test]
    fn a_paint_from_around_a_pattern_counts() {
        let around = |rect: &str| format!("<g fill='url(#a)'><defs>{}</defs><rect width='9' height='9'/></g>", pattern("a", rect));
        assert!(is_endless(&around("")));
        assert_read(&around("fill='red'"));
        // usvg drops a pattern's own link to itself.
        let own = pattern("a", "").replacen("<pattern", "<pattern fill='url(#a)'", 1);
        assert_read(&format!("{own}{FILLED}"));
    }

    #[test]
    fn a_pattern_with_the_content_of_another_counts() {
        let linked = format!("<pattern id='a' href='#b' width='4' height='4'/>{}{FILLED}", pattern("b", "fill='url(#a)'"));
        assert!(is_endless(&linked));
        // Links that only end in themselves hold no content.
        let empty = format!("<pattern id='a' href='#b'/><pattern id='b' href='#a'/>{FILLED}");
        assert!(!is_endless(&empty));
    }

    /// usvg goes along the `href`s of a resource until one links to itself or back to the first. The
    /// first assertion in each loop fails when a circle further along isn't found.
    #[test]
    fn links_into_a_circle_of_others_are_endless() {
        for (names, prop) in [
            (["pattern"; 3], "fill"),
            (["linearGradient"; 3], "stroke"),
            (["linearGradient", "radialGradient", "linearGradient"], "fill"),
            (["filter"; 3], "filter"),
        ] {
            let [a, b, c] = names;
            // The resources a, b and c, each linking to the one given, and a shape that uses the first.
            let linked = |[to_a, to_b, to_c]: [&str; 3]| {
                let shape = format!("<rect width='2' height='2' {prop}='url(#a)'/>");
                format!("<{a} id='a' href='#{to_a}'/><{b} id='b' href='#{to_b}'/><{c} id='c' href='#{to_c}'/>{shape}")
            };
            assert!(is_endless(&linked(["b", "c", "b"])), "{names:?}");
            // Back to the first, and one that links to itself.
            for ending in [["b", "c", "a"], ["b", "b", "c"], ["b", "c", "c"], ["a", "c", "b"]] {
                assert_read(&linked(ending));
            }
            // Nothing drawn leads to it.
            assert_read(&linked(["b", "c", "b"]).replace("url(#a)", "none"));
        }
        // Many that lead to one circle, and a gradient that links to a circle of patterns.
        let into = |i: usize| format!("<pattern id='p{i}' href='#p{}'/>", i + 1);
        let long = format!("{}<pattern id='p50' href='#p49'/>", (0..50).map(into).collect::<String>());
        assert!(is_endless(&format!("{long}<rect width='2' height='2' fill='url(#p7)'/>")));
        assert!(!is_endless(&format!("{long}<rect width='2' height='2' fill='url(#p50)'/>")));
        let other =
            "<linearGradient id='g' href='#a'/><pattern id='a' href='#b'/><pattern id='b' href='#a'/><rect width='2' height='2' fill='url(#g)'/>";
        assert!(!is_endless(other));
    }

    #[test]
    fn circles_of_clip_paths_and_masks_are_endless() {
        let shape = "<rect width='5' height='5' fill='white'/>";
        for (element, property) in [("clipPath", "clip-path"), ("mask", "mask")] {
            let ring = |ids: &[&str]| -> String {
                let next = ids.iter().cycle().skip(1);
                let resources: String =
                    ids.iter().zip(next).map(|(id, next)| format!("<{element} id='{id}' {property}='url(#{next})'>{shape}</{element}>")).collect();
                format!("{resources}<rect width='9' height='9' {property}='url(#a)'/>{shape}")
            };
            assert!(is_endless(&ring(&["a", "b", "c"])), "{element}");
            assert_read(&ring(&["a", "b"]));
            assert_read(&ring(&["a"]));
        }
        // By what they hold.
        let held = "<clipPath id='a'><use href='#u' clip-path='url(#b)'/></clipPath><clipPath id='b'><rect width='5' height='5' clip-path='url(#c)'/></clipPath>\
                    <clipPath id='c'><rect width='5' height='5' clip-path='url(#a)'/></clipPath><rect id='u' width='9' height='9' clip-path='url(#a)'/>";
        assert!(is_endless(held));
        // Paints and masks inside a clip path are not used.
        let unused = format!(
            "{}<clipPath id='c'><rect width='5' height='5' fill='url(#a)' mask='url(#a)'/></clipPath>{FILLED}",
            pattern("a", "clip-path='url(#c)'")
        );
        assert_read(&unused);
    }

    #[test]
    fn a_circle_of_a_pattern_and_a_mask_is_endless() {
        let mask = "<mask id='m'><rect width='9' height='9' fill='url(#a)'/></mask>";
        assert!(is_endless(&format!("{}{mask}{FILLED}", pattern("a", "mask='url(#m)'"))));
        assert_read(&format!("{}{mask}{FILLED}", pattern("a", "fill='red'")));
    }

    #[test]
    fn a_filter_shown_through_an_image_of_itself_is_endless() {
        let filter = |inner: &str, outer: &str| {
            format!("<filter id='f'><feImage href='#x'/></filter><g id='x' {outer}><rect width='5' height='5' {inner}/></g>")
        };
        assert!(is_endless(&filter("filter='url(#f)'", "")));
        // usvg drops the `filter` of the element a `feImage` shows.
        assert_read(&filter("", "filter='url(#f)'"));
        assert_read(&format!("{}<rect width='5' height='5' filter='url(#f)'/>", filter("", "")));
        // What inherits that `filter` keeps it, also in the copy a `<use>` makes.
        assert!(is_endless(&filter("filter='inherit'", "filter='url(#f)'")));
        let copy = "<filter id='f'><feImage href='#x'/></filter><use id='x' href='#y' filter='url(#f)'/>";
        assert!(is_endless(&format!("{copy}<defs><rect id='y' width='5' height='5' filter='inherit'/></defs>")));
        assert_read(&format!("{copy}<defs><rect id='y' width='5' height='5'/></defs>"));
    }

    /// The id of a filter is looked up once, however many images are in it, and so are the ids in the
    /// `filter` of what they show.
    #[test]
    fn a_filter_id_is_looked_up_once_for_all_its_images() {
        let id = "f".repeat(1000);
        let images = "<feImage href='#x'/>".repeat(100);
        let shown = "<g id='x' filter='url(#g)'><rect width='5' height='5'/></g>";
        let read = crate::import::scan::bytes_read(|| assert_read(&format!("<filter id='{id}'>{images}</filter>{shown}<filter id='g'/>")));
        assert!(read >= id.len(), "the lookup of the id is counted: {read}");
        assert!(read <= 2 * id.len(), "{read} bytes of names read, for an id of {}", id.len());
    }

    #[test]
    fn circles_of_markers_end() {
        let marker = |id: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'><path d='M0 0h1v1'/></marker>");
        let sheet = "<style>path{marker-start:url(#a);marker-end:url(#b)}</style>";
        assert_read(&format!("{sheet}{}{}<path d='M0 0h9v9'/>", marker("a"), marker("b")));
        // Two markers in a circle nest in each other, `levels` groups deep each.
        let deep = |levels: usize| {
            let marker = |id: &str, next: &str| {
                let (open, close) = ("<g>".repeat(levels), "</g>".repeat(levels));
                format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{open}<path d='M0 0h1' marker-start='url(#{next})'/>{close}</marker>")
            };
            format!("{}{}<path d='M0 0h9' marker-start='url(#a)'/>", marker("a", "b"), marker("b", "a"))
        };
        assert_read(&deep(20));
        assert!(is_endless(&deep(MAX_ELEMENT_DEPTH / 2)));
        // A pattern is converted again for each marker it is in a circle with.
        let painted = "<marker id='m' markerWidth='3' markerHeight='3'><rect width='1' height='1' fill='url(#a)'/></marker>";
        let pattern_of = "<pattern id='a' width='4' height='4'><path d='M0 0h1' marker-start='url(#m)'/></pattern>";
        assert!(is_endless(&format!("{painted}{pattern_of}{FILLED}")));
        // A marker leads to the circle behind it.
        let behind = "<marker id='m' markerWidth='3' markerHeight='3'><rect width='1' height='1' fill='url(#a)'/></marker><path d='M0 0h9' marker='none' style='marker:url(#m)'/>";
        let patterns = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&format!("{patterns}{behind}")));
        // Also behind two markers that use each other: usvg drops neither link.
        let two = "<marker id='m' markerWidth='3' markerHeight='3'><path d='M0 0h1' marker-start='url(#n)'/><rect width='1' height='1' fill='url(#a)'/></marker>\
                   <marker id='n' markerWidth='3' markerHeight='3'><path d='M0 0h1' marker-start='url(#m)'/></marker><path d='M0 0h9' marker-start='url(#n)'/>";
        assert!(is_endless(&format!("{patterns}{two}")));
    }

    /// Only circles of markers that lead to each other add up. Each pair here nests four deep: two
    /// markers with a path each.
    #[test]
    fn circles_of_markers_nest_only_along_a_way() {
        let marker = |id: &str, links: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'><path d='M0 0h1' {links}/></marker>");
        let pairs = MAX_ELEMENT_DEPTH / 4 + 1;
        // Pairs next to each other, each drawn by a path of its own.
        let apart: String = (0..pairs)
            .map(|i| {
                let (a, b) = (format!("a{i}"), format!("b{i}"));
                let pair = [marker(&a, &format!("marker-start='url(#{b})'")), marker(&b, &format!("marker-start='url(#{a})'"))].concat();
                format!("{pair}<path d='M0 0h9' marker-start='url(#{a})'/>")
            })
            .collect();
        assert_read(&apart);
        // Each pair leads to the next through a marker in no circle, with its path `levels` groups deep.
        let chain = |pairs: usize, levels: usize| {
            let (open, close) = ("<g>".repeat(levels), "</g>".repeat(levels));
            let markers: String = (0..pairs)
                .map(|i| {
                    let (a, b, c) = (format!("a{i}"), format!("b{i}"), format!("c{i}"));
                    let second = format!("marker-start='url(#{a})' marker-end='url(#{c})'");
                    let between = marker(&c, &format!("marker-start='url(#a{})'", i + 1));
                    let between = between.replace("<path", &format!("{open}<path")).replace("</marker>", &format!("{close}</marker>"));
                    [marker(&a, &format!("marker-start='url(#{b})'")), marker(&b, &second), between].concat()
                })
                .collect();
            format!("{markers}<path d='M0 0h9' marker-start='url(#a0)'/>")
        };
        // Six levels a pair with the marker behind it.
        assert!(!is_endless(&chain(MAX_ELEMENT_DEPTH / 6, 0)));
        assert!(is_endless(&chain(MAX_ELEMENT_DEPTH / 6 + 1, 0)));
        // The groups between the circles count too.
        assert!(!is_endless(&chain(4, MAX_ELEMENT_DEPTH / 4 - 6)));
        assert!(is_endless(&chain(4, MAX_ELEMENT_DEPTH / 4)));
    }

    /// A marker nests in what is around the element that uses it, not in the art beside that one: here
    /// in circles, in the marker between two of them, and in one whose ways aren't all followed.
    #[test]
    fn art_beside_the_use_of_a_marker_does_not_nest() {
        let (open, close) = ("<g>".repeat(MAX_ELEMENT_DEPTH / 2), "</g>".repeat(MAX_ELEMENT_DEPTH / 2));
        let deep = |inside: &str| format!("{open}{inside}{close}");
        let art = deep("<rect width='1' height='1'/>");
        let using = |next: &str| format!("<path d='M0 0h1' marker-start='url(#{next})'/>");
        let marker = |id: &str, inside: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{art}{inside}</marker>");
        let drawn = |markers: &[String]| format!("{}<path d='M0 0h9' marker-start='url(#a)'/>", markers.concat());
        let pairs = |b: &str, between: &str| {
            let first = [marker("a", &using("b")), marker("b", b), marker("c", between)];
            drawn(&[first.concat(), marker("d", &using("e")), marker("e", &using("d"))])
        };
        let (back, on) = (format!("{}{}", using("a"), using("c")), using("d"));
        assert!(!is_endless(&pairs(&back, &on)));
        // Around the element that uses the next marker, the same groups count.
        assert!(is_endless(&pairs(&format!("{}{}", using("a"), deep(&using("c"))), &on)));
        assert!(is_endless(&pairs(&back, &deep(&on))));
        // So they do when the paint comes from a group around the elements that take it.
        let given = |inside: &str| format!("<g marker-start='url(#d)'>{inside}</g>");
        assert!(!is_endless(&pairs(&back, &given("<path d='M0 0h1'/>"))));
        assert!(is_endless(&pairs(&back, &given(&deep("<path d='M0 0h1'/>")))));
        // Ten that all use each other, whose ways aren't all followed.
        let ids: Vec<String> = ["a".to_string()].into_iter().chain((1..10).map(|i| format!("c{i}"))).collect();
        let others = |id: &String| ids.iter().filter(|other| *other != id).map(|other| using(other)).collect::<String>();
        assert!(!is_endless(&drawn(&ids.iter().map(|id| marker(id, &others(id))).collect::<Vec<_>>())));
    }

    /// Markers that use each other nest only along a way through them: one that uses many others, which
    /// use only it, nests two markers deep however many there are.
    #[test]
    fn markers_next_to_each_other_in_a_circle_do_not_nest() {
        let marker = |id: &str, next: &[String]| {
            let paths: String = next.iter().map(|next| format!("<path d='M0 0h1' marker-start='url(#{next})'/>")).collect();
            format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{paths}</marker>")
        };
        let drawn = "<path d='M0 0h9' marker-start='url(#m)'/>";
        // Two levels a marker, so these come to more than the limit when they are added up.
        let many = MAX_ELEMENT_DEPTH / 2;
        let ids: Vec<String> = (0..many).map(|i| format!("s{i}")).collect();
        let around: String = ids.iter().map(|id| marker(id, &["m".into()])).collect();
        let star = format!("{}{around}{drawn}", marker("m", &ids));
        assert_read(&star);
        // As many, each leading to the next, do nest.
        let ring: String =
            ids.iter().zip(ids.iter().skip(1).chain([&"m".to_string()])).map(|(id, next)| marker(id, std::slice::from_ref(next))).collect();
        assert!(is_endless(&format!("{}{ring}{drawn}", marker("m", &ids[..1]))));
        // Ten that all use each other have nearly a million ways through them, which aren't all
        // followed. They count as nested in one another, which is still within the limit.
        let all: Vec<String> = (0..10).map(|i| format!("c{i}")).collect();
        let others = |id: &String| all.iter().filter(|other| *other != id).cloned().collect::<Vec<_>>();
        let every: String = all.iter().map(|id| marker(id, &others(id))).collect();
        let every_drawn = format!("{every}<path d='M0 0h9' marker-start='url(#c0)'/>");
        assert!(!is_endless(&every_drawn));
        // Nor do they change how another circle counts.
        assert!(!is_endless(&format!("{star}{every_drawn}")));
        // Together with the many above, which count as nested too then, they are past it.
        let every = every.replacen("</marker>", "<path d='M0 0h1' marker-start='url(#m)'/></marker>", 1);
        let both = marker("m", &[ids, vec!["c0".into()]].concat());
        assert!(is_endless(&format!("{both}{around}{every}{drawn}")));
    }

    /// What each of these masks holds is a hundredth of the size of what the one before holds, so every
    /// lap through them is smaller, and usvg would go on until a size is too small for a number. They
    /// are refused for the links between them, whatever their size. The first assertion fails when the
    /// check doesn't follow the `mask` of a shape inside a mask.
    #[test]
    fn a_ring_of_masks_that_shrink_on_each_lap_is_endless() {
        let mask = |id: &str, next: &str| {
            let shape = format!("<rect width='50%' height='50%' fill='white' {next}/>");
            format!("<mask id='{id}'><svg width='1%' height='1%'>{shape}</svg></mask>")
        };
        let ring = |last: &str| {
            let masks = [mask("a", "mask='url(#b)'"), mask("b", "mask='url(#c)'"), mask("c", last)].concat();
            format!("{masks}<rect width='9' height='9' mask='url(#a)'/><rect width='9' height='9'/>")
        };
        assert!(is_endless(&ring("mask='url(#a)'")));
        // The same masks in a row end after the third.
        assert_read(&ring(""));
    }

    #[test]
    fn a_circle_that_uses_show_is_endless() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        // A symbol copied with the group around it isn't drawn, and is when a `<use>` shows it.
        let symbol = format!("<defs><g id='g'><symbol id='s'>{FILLED}</symbol></g></defs>");
        assert!(is_endless(&format!("{circle}{symbol}<use href='#s'/><use href='#g'/>")));
        assert_read(&format!("{circle}{symbol}<use href='#g'/>"));
        // Of two `<use>`s of each other, the one drawn first keeps its own paints.
        let uses = "<use id='u' href='#v' stroke='url(#b)'/><use id='v' href='#u'/>";
        let held = format!("<pattern id='a' width='4' height='4'>{uses}</pattern>{}{FILLED}", pattern("b", "fill='url(#a)'"));
        assert!(is_endless(&held));
    }

    /// usvg drops the links that make a circle also from elements it doesn't draw, and by all the
    /// resources an element is in.
    #[test]
    fn links_dropped_for_undrawn_elements_make_no_circle() {
        let holding = |inside: &str| format!("<pattern id='a' width='4' height='4'><rect width='2' height='2' stroke='url(#b)'/>{inside}</pattern>");
        let b = pattern("b", "fill='url(#a)'");
        assert!(is_endless(&format!("{}{b}{FILLED}", holding(""))));
        assert_read(&format!("{}{FILLED}", holding(&b)));
        assert_read(&format!("{}{b}{FILLED}", holding("<g display='none'><rect width='2' height='2' fill='url(#b)'/></g>")));
    }

    #[test]
    fn a_circle_nothing_draws_is_read() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert_read(&format!("{circle}<rect width='9' height='9'/>"));
        assert_read(&format!("{circle}<g display='none'>{FILLED}</g><rect width='9' height='9'/>"));
        assert!(is_endless(&format!("{circle}<symbol id='s'>{FILLED}</symbol><use href='#s'/>")));
    }

    /// A `url()` names the last element with its id, a `<use>` shows the first.
    #[test]
    fn an_id_given_twice_names_the_last() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&format!("{}{circle}{FILLED}", pattern("a", "fill='red'"))));
        assert_read(&format!("{circle}{}{FILLED}", pattern("a", "fill='red'")));
        assert_read(&format!("<defs><rect id='u' width='1' height='1'/><g id='u'>{FILLED}</g></defs>{circle}<use href='#u'/>"));
        // An unused pattern with a repeated id changes which link usvg drops: here the one from `a`
        // to `b`, which leaves the circle through `c`.
        let a = pattern("a", "fill='url(#b)'").replace("</pattern>", "<rect width='2' height='2' fill='url(#c)'/></pattern>");
        let around = format!("{a}{}{}{FILLED}", pattern("b", "fill='url(#a)'"), pattern("c", "fill='url(#b)'"));
        assert!(is_endless(&format!("{}{around}", pattern("b", "fill='url(#a)'"))));
    }

    #[test]
    fn text_takes_paints_from_its_spans() {
        let circle = |text: &str| format!("<pattern id='a' width='4' height='4'>{text}</pattern>{}{FILLED}", pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&circle("<text>x<tspan fill='url(#b)'>y</tspan></text>")));
        // A shape inside a text is not read.
        assert!(!is_endless(&circle("<text>x<rect width='1' height='1' fill='url(#b)'/></text>")));
        // Nor are a hidden span's paints, but for a span inside it without its own.
        assert!(!is_endless(&circle("<text>x<tspan display='none' fill='url(#b)'>y</tspan></text>")));
        assert!(is_endless(&circle("<text>x<tspan display='none' fill='url(#b)'><tspan>y</tspan></tspan></text>")));
        // The line a hidden span asks for has its paints, also under a span with its own.
        let lined = |line: &str| circle(&format!("<text>x<tspan display='none' {line} fill='url(#b)'><tspan fill='red'>y</tspan></tspan></text>"));
        assert!(is_endless(&lined("text-decoration='underline'")));
        assert!(is_endless(&lined("style='text-decoration:overline line-through'")));
        assert!(!is_endless(&lined("text-decoration='none'")));
        assert!(!is_endless(&lined("")));
        // A span takes an id from a pattern before it.
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert_read(&format!("{circle}<text><tspan id='a'>x</tspan></text>{FILLED}"));
        assert!(is_endless(&format!("<text><tspan id='a'>x</tspan></text>{circle}{FILLED}")));
    }

    #[test]
    fn a_paint_nothing_takes_makes_no_circle() {
        let circle = |inside: &str| {
            let group = format!("<pattern id='a' width='4' height='4'><g fill='url(#b)'>{inside}</g></pattern>");
            format!("{group}{}{FILLED}", pattern("b", "stroke='url(#a)'"))
        };
        assert_read(&circle("<rect width='2' height='2' fill='red'/>"));
        assert!(is_endless(&circle("<rect width='2' height='2' fill='red'/><rect width='2' height='2'/>")));
    }

    /// The elements counted as made again and as read in the resources of `body`.
    fn counted(body: &str) -> (u64, u64) {
        measured(body).map(|r| (r.converted, r.walked)).unwrap()
    }

    /// `n` resources `name` with the attributes `units`, each with two rectangles that use the next
    /// one by `prop`, and a rectangle that uses the first. The last one's rectangles use none.
    fn layers(n: usize, name: &str, units: &str, prop: &str) -> String {
        let rect = |next: usize| if next < n { format!("<rect width='2' height='2' {prop}='url(#r{next})'/>") } else { "<rect/>".into() };
        let resources: String =
            (0..n).map(|i| format!("<{name} id='r{i}' width='4' height='4' {units}>{}</{name}>", rect(i + 1).repeat(2))).collect();
        format!("{resources}{}", rect(0))
    }

    #[test]
    fn a_resource_usvg_does_not_keep_counts_at_each_use() {
        // Each layer has twice the uses of the one before, of a resource and its two rectangles.
        let all = |n: u32| 3 * ((1 << n) - 1);
        let own = "objectBoundingBox";
        for (name, units, prop) in [
            ("mask", String::new(), "mask"),
            ("mask", format!("maskUnits='userSpaceOnUse' maskContentUnits='{own}'"), "mask"),
            ("clipPath", format!("clipPathUnits='{own}'"), "clip-path"),
            ("pattern", String::new(), "fill"),
            ("pattern", format!("patternUnits='userSpaceOnUse' patternContentUnits='{own}'"), "stroke"),
            ("marker", String::new(), "marker-start"),
        ] {
            // All but the first conversion of each layer.
            assert_eq!(counted(&layers(6, name, &units, prop)), (all(6) - 6 * 3, all(6)), "{name} {units}");
        }
    }

    #[test]
    fn a_resource_usvg_keeps_is_made_once_and_read_at_each_use() {
        for (name, units, prop) in [
            ("mask", "maskUnits='userSpaceOnUse'", "mask"),
            ("clipPath", "", "clip-path"),
            ("clipPath", "clipPathUnits='none'", "clip-path"),
            ("pattern", "patternUnits='userSpaceOnUse'", "fill"),
        ] {
            assert_eq!(counted(&layers(6, name, units, prop)), (0, 3 * 63), "{name} {units}");
        }
        // Many uses of one resource add up; they don't multiply.
        let masked = "<rect width='2' height='2' mask='url(#r0)'/>".repeat(999);
        assert_eq!(counted(&format!("{}{masked}", layers(1, "mask", "", "mask"))), (3 * 999, 3000));
        assert_eq!(counted(&format!("{}{masked}", layers(1, "mask", "maskUnits='userSpaceOnUse'", "mask"))), (0, 3000));
    }

    /// The import reads a pattern usvg keeps once, so its other reads count for less, up to a limit.
    #[test]
    fn more_shapes_may_share_a_kept_pattern_than_other_resources() {
        let cost = |body: &str| measured(body).unwrap().cost(0, Usage::ONCE);
        let own = "patternUnits='userSpaceOnUse' maskUnits='userSpaceOnUse'";
        let shared = |name: &str, units: &str, prop: &str, inside: &str, shapes: &str| {
            format!("<{name} id='r' width='4' height='4' {units}>{inside}</{name}><defs><rect id='u' {prop}='url(#r)'/></defs>{shapes}")
        };
        let dot = "<circle r='1'/>";
        // The pattern and its dot are read once, and sixteen more times as four.
        let (nine, seventeen) = ("<use href='#u'/>".repeat(9), "<use href='#u'/>".repeat(17));
        assert_eq!(cost(&shared("pattern", own, "fill", dot, &seventeen)).walked, 2 + 16 * 2 / LISTED_READS);
        assert_eq!(cost(&shared("mask", own, "mask", dot, &nine)).walked, 9 * 2);
        // The import reads each copy of a pattern usvg copies, and usvg converts one that comes out
        // empty again.
        assert_eq!(cost(&shared("pattern", "", "fill", dot, &nine)).walked, 9 * 2);
        assert_eq!(cost(&shared("pattern", own, "fill", "<circle/>", &nine)).walked, 9 * 2);
        // So do those with a resource, which usvg looks up again at each read.
        for painted in ["fill='url(#g)'", "style='stroke:url(#g)'", "clip-path='url(#g)'", "filter='blur(1)'"] {
            let inside = format!("{dot}<circle r='1' {painted}/>");
            assert_eq!(cost(&shared("pattern", own, "fill", &inside, &nine)).walked, 9 * 3, "{painted}");
        }
        let nested = format!("{dot}<svg width='1' height='1'/>");
        assert_eq!(cost(&shared("pattern", own, "fill", &nested, &nine)).walked, 9 * 3);
        assert_eq!(cost(&format!("<g stroke='url(#g)'>{}</g>", shared("pattern", own, "fill", dot, &nine))).walked, 9 * 2);
        // The units of the pattern that takes the content of another tell whether usvg keeps it.
        let linked = |units: &str, content: &str, shapes: &str| {
            cost(&format!("<pattern id='b' {content}>{dot}</pattern>{}", shared("pattern", &format!("{units} href='#b'"), "fill", "", shapes))).walked
        };
        assert_eq!(linked(own, "", &seventeen), 3 + 16 * 3 / LISTED_READS);
        assert_eq!(linked("patternUnits='objectBoundingBox'", own, &nine), 9 * 3);

        // 524,288 shapes.
        let double = |i: usize| format!("<g id='u{}'><use href='#u{i}'/><use href='#u{i}'/></g>", i + 1);
        let shapes = format!("<defs><g id='u0'><use href='#u'/></g>{}</defs><use href='#u19'/>", (0..19).map(double).collect::<String>());
        let opens = |name: &str, prop: &str, dots: usize| cost(&shared(name, own, prop, &dot.repeat(dots), &shapes)).conversions_within(None).is_ok();
        assert!(opens("pattern", "fill", 100));
        assert!(!opens("pattern", "fill", 400));
        assert!(!opens("mask", "mask", 100));
    }

    /// usvg doesn't keep a mask that comes out empty, but keeps the masks it converted in it, again
    /// at each use.
    #[test]
    fn what_a_kept_resource_uses_counts_at_each_use() {
        let masks = "<mask id='n'><rect width='2' height='2'/></mask>\
                     <mask id='m' maskUnits='userSpaceOnUse'><rect width='2' height='2' mask='url(#n)'/></mask>";
        let masked = "<rect width='2' height='2' mask='url(#m)'/>".repeat(3);
        assert_eq!(counted(&format!("{masks}{masked}")), (2 * 2, 3 * 2 + 3 * 2));
        // Unless a plain shape keeps it from coming out empty: its other shape's mask is made once.
        let own = "patternUnits='userSpaceOnUse' maskUnits='userSpaceOnUse'";
        let held = |resource: &str, prop: &str, beside: &str| {
            let inside = format!("{beside}<rect width='2' height='2' mask='url(#n)'/>");
            let users = format!("<rect width='2' height='2' {prop}='url(#m)'/>").repeat(3);
            let resource = format!("<{resource} id='m' width='4' height='4' {own}>{inside}</{resource}>");
            counted(&format!("<mask id='n'><rect width='2' height='2'/></mask>{resource}{users}")).0
        };
        for (resource, prop) in [("mask", "mask"), ("pattern", "fill")] {
            for plain in ["<rect width='2' height='2'/>", "<g><circle r='2'/></g>", "<path d='M0 0h1'/>"] {
                assert_eq!(held(resource, prop, plain), 0, "{resource} {plain}");
            }
            // Each of these may be dropped.
            for dropped in [
                "",
                "<rect width='2'/>",
                "<rect width='2' height='0'/>",
                "<rect width='2 ' height='2'/>",
                "<rect width='2' height='2' rx='0em' font-size='1e39'/>",
                "<rect width='2' height='2' display='none'/>",
                "<rect width='2' height='2' style='transform:scale(0)'/>",
                "<g transform='scale(0)'><rect width='2' height='2'/></g>",
                "<g systemLanguage='xx'><rect width='2' height='2'/></g>",
                "<path d='M0 0'/>",
                "<style>rect{transform:scale(0)}</style><rect width='2' height='2'/>",
            ] {
                assert_eq!(held(resource, prop, dropped), 2 * 2, "{resource} {dropped}");
            }
        }
    }

    /// Each shape that takes a paint copies it, also from an element that gives `inherit` as well,
    /// and a `<use>` around it doesn't.
    #[test]
    fn a_paint_counts_for_each_shape_that_takes_it() {
        let tile = |id: &str| format!("<pattern id='{id}' width='4' height='4'><rect width='2' height='2'/></pattern>");
        let rects = "<rect width='2' height='2'/>".repeat(3);
        let taken = |group: &str| counted(&format!("{}{}<g fill='url(#q)'><g {group}>{rects}</g></g>", tile("p"), tile("q")));
        assert_eq!(taken("fill='url(#p)'"), (2 * 2, 3 * 2));
        // Either value may be the one.
        assert_eq!(taken("fill='inherit' style='fill:url(#p)'"), (2 * 2 * 2, 2 * 3 * 2));
        let marked = "<marker id='m'><rect width='2' height='2'/></marker>\
                      <path marker-mid='inherit' style='marker-mid:url(#m)' d='M0 0L1 0L1 1L2 1L2 2'/>";
        assert_eq!(counted(marked), (2 * 2, 3 * 2));

        let shown = "<use href='#r'/>".repeat(3);
        let used = |shape: &str| counted(&format!("<defs>{shape}</defs>{}<g fill='url(#p)'>{shown}</g>", tile("p")));
        assert_eq!(used("<rect id='r' width='2' height='2'/>"), (2 * 2, 3 * 2));
        // One conversion is all a paint no shape takes needs.
        assert_eq!(used("<rect id='r' width='2' height='2' fill='red'/>"), (0, 2));
        // One that comes out empty is converted for each `<use>`.
        let empty = "<pattern id='e' width='4' height='4'><rect/></pattern><defs><rect id='r' fill='red'/></defs>";
        assert_eq!(counted(&format!("{empty}<g fill='url(#e)'>{shown}</g>")), (0, 3 * 2));

        // A shape shown by many uses takes the paint around each once, not that of all the others.
        let around = "<g fill='url(#q)'><use href='#s'/></g>".repeat(3);
        let either = format!("<defs><rect id='s' width='2' height='2' fill='inherit' style='fill:red'/></defs>{}{around}", tile("q"));
        assert_eq!(counted(&either), (2 * 2, 3 * 2));
    }

    /// The counts grow with the layers without reading a layer more than once.
    #[test]
    fn counts_past_any_number_stop_at_the_largest() {
        assert_eq!(counted(&layers(80, "mask", "", "mask")), (u64::MAX, u64::MAX));
        assert_eq!(counted(&layers(80, "clipPath", "", "clip-path")), (0, u64::MAX));
    }

    #[test]
    fn what_a_filter_image_shows_counts_at_each_use() {
        // Two filters: each has two images of a rectangle, those of the first with the second filter.
        let filters = |units: &str| {
            format!(
                "<defs><rect id='a' width='2' height='2' filter='url(#g)'/><rect id='b' width='2' height='2'/></defs>\
                 <filter id='f' {units}><feImage href='#a'/><feImage href='#a'/></filter>\
                 <filter id='g' {units}><feImage href='#b'/><feImage href='#b'/></filter>\
                 <rect width='2' height='2' filter='url(#f)'/>"
            )
        };
        // Made: f once, a twice, g twice as one element, b four times. Read: f and g with their images.
        assert_eq!(counted(&filters("")), (1 + 1 + 3, 3 + 2 + 2 * 3 + 4));
        // g is made once, and what it shows may be made at each of its uses.
        assert_eq!(counted(&filters("filterUnits='userSpaceOnUse'")), (1 + 3, 15));
        // Sixteen elements in a filter count as one more made, and long values as more.
        let filtered = |inside: &str| counted(&format!("<filter id='f'>{inside}</filter>{}", "<rect filter='url(#f)'/>".repeat(2)));
        assert_eq!(filtered(&"<feFlood/>".repeat(15)), (1, 2 * 16));
        assert_eq!(filtered(&"<feFlood/>".repeat(16)), (2, 2 * 17));
        assert_eq!(filtered(&format!("<feColorMatrix values='{}'/>", "1 ".repeat(1536))), (1 + 2, 2 * 3));
    }

    #[test]
    fn content_taken_by_a_link_counts_for_each_resource_that_takes_it() {
        // a and b (1 each) each make the content of c (2); c is read again for its own use.
        let body = "<pattern id='a' href='#c'/><pattern id='b' href='#c'/>\
                    <pattern id='c' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='2' height='2'/></pattern>\
                    <rect width='2' height='2' fill='url(#a)' stroke='url(#b)'/><rect width='2' height='2' fill='url(#c)' stroke='url(#c)'/>";
        assert_eq!(counted(body), (2 * 2, 1 + 1 + 4 * 2));
        // The linked pattern's units hold for one that gives none.
        let body = "<pattern id='a' href='#c'/><pattern id='c' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='2' height='2'/></pattern>\
                    <rect width='2' height='2' fill='url(#a)' stroke='url(#a)'/>";
        assert_eq!(counted(body), (0, 2 + 2 * 2));
    }

    #[test]
    fn a_marker_counts_at_each_place_it_is_drawn() {
        let marked = |by: &str, shape: &str| format!("<marker id='m'><rect width='2' height='2'/></marker><{shape} style='{by}:url(#m)'/>");
        let path = "path d='M0 0L1 0L1 1L2 1L2 2'";
        assert_eq!(counted(&marked("marker-start", path)), (0, 2));
        assert_eq!(counted(&marked("marker-mid", path)), (2 * 2, 3 * 2));
        assert_eq!(counted(&marked("marker", path)), (4 * 2, 5 * 2));
        // The last vertex of a polyline counts too: that of a polygon has a marker.
        assert_eq!(counted(&marked("marker-mid", "polygon points='0,0 1,0 1,1 2,1'")), (2 * 2, 3 * 2));
        assert_eq!(counted(&marked("marker-mid", "path d=''")), (0, 0));
        assert_eq!(counted(&marked("marker-mid", "line x2='1'")), (0, 0));
        assert_eq!(counted(&marked("marker-mid", "rect width='1' height='1'")), (2 * 2, 3 * 2));
    }

    /// Markers of a circle nest in one another, each once.
    #[test]
    fn markers_in_a_circle_count_each_nesting() {
        let marker = |id: &str, next: &str| format!("<marker id='{id}'><path d='M0 0L1 0' style='marker-start:url(#{next})'/></marker>");
        assert_eq!(counted(&format!("{}{}<path d='M0 0L1 0' style='marker-start:url(#a)'/>", marker("a", "b"), marker("b", "a"))), (0, 4));
        // A marker with sixteen paths, each with a marker of its own that has the first again: each is
        // drawn once, as none is drawn inside itself.
        let path = |next: usize| format!("<path d='M0 0L1 0' style='marker-start:url(#m{next})'/>");
        let hub: String = (1..=16).map(path).collect();
        let leaves: String = (1..=16).map(|i| format!("<marker id='m{i}'>{}</marker>", path(0))).collect();
        assert_eq!(counted(&format!("<marker id='m0'>{hub}</marker>{leaves}{}", path(0))), (0, 17 + 16 * 2));
        // Twelve markers with each other: more ways than are followed.
        let all: String = (0..12).map(|i| format!("<marker id='m{i}'>{}</marker>", (0..12).map(path).collect::<String>())).collect();
        assert_eq!(counted(&format!("{all}{}", path(0))), (u64::MAX, u64::MAX));
    }

    #[test]
    fn copies_and_long_values_count() {
        // Made twice: (made again, read).
        let twice = |elements: u64| (elements, 2 * elements);
        let masks = |inside: &str| format!("<mask id='m'>{inside}</mask>{}", "<rect width='2' height='2' mask='url(#m)'/>".repeat(2));
        // The mask, and two `<use>`s of the group with its two rectangles.
        let copies = masks("<use href='#g'/><use href='#g'/>");
        assert_eq!(counted(&format!("<defs><g id='g'><rect/><rect/></g></defs>{copies}")), twice(1 + 2 * 4));
        // A `d` whose 3,072 bytes may take 24 KiB counts for three elements.
        let long = format!("<path d='M0 0  {}'/>", "h1 ".repeat(1022));
        assert_eq!(counted(&masks(&long)), twice(1 + 3));
        // So does an id of 3,072 bytes, and 48 functions in a filter.
        assert_eq!(counted(&masks(&format!("<rect id='{}'/>", "a".repeat(3072)))), twice(1 + 3));
        let functions = "blur(1) ".repeat(48);
        assert_eq!(counted(&masks(&format!("<rect filter='{functions}'/>"))), twice(1 + 3));
        assert_eq!(counted(&masks(&format!("<g filter='{functions}'><rect filter='inherit'/></g>"))), twice(1 + 3 + 3));
        // Reading a pattern again reads no values.
        let tiles = |units: &str| {
            let filled = "<rect width='2' height='2' fill='url(#p)'/>".repeat(2);
            counted(&format!("<pattern id='p' width='4' height='4' {units}>{long}</pattern>{filled}"))
        };
        assert_eq!((tiles(""), tiles("patternUnits='userSpaceOnUse'")), ((1 + 3, 2 * 2), (0, 2 * 2)));
        // But converting one again that comes out empty does.
        let moves = format!("<path d='{}'/>", "M0 0".repeat(768));
        let empty = format!("<pattern id='p' width='4' height='4' patternUnits='userSpaceOnUse'>{moves}</pattern>");
        assert_eq!(counted(&format!("{empty}{}", "<rect width='2' height='2' fill='url(#p)'/>".repeat(2))), (0, 2 * (1 + 3)));
        // Dashes count for each shape inside what gives them, for the shapes they may reach by a
        // `<use>` or a style sheet, and for no other. The two shapes with the mask take them too.
        let (rect, dashes) = (masks("<rect/>"), "1 ".repeat(1024));
        let given = |around: &str, beside: &str| counted(&format!("<g stroke-dasharray='{dashes}'>{around}</g>{beside}"));
        let with_shapes = |elements: u64, each: u64| (elements + 2 * each, 2 * elements);
        assert_eq!(given(&rect, ""), with_shapes(1 + 2, 2));
        assert_eq!(given("", &rect), twice(1 + 1));
        assert_eq!(given("<use href='#g'/>", &rect), twice(1 + 2));
        // Of those around a shape the nearest counts, also when it isn't the longest.
        let longer = |inside: &str| format!("<g stroke-dasharray='{}'>{inside}</g>", "1 ".repeat(1536));
        assert_eq!(given(&longer(&rect), ""), with_shapes(1 + 3, 3));
        assert_eq!(counted(&longer(&format!("<g stroke-dasharray='{dashes}'>{rect}</g>"))), with_shapes(1 + 2, 2));
        // The shapes with the mask aren't what the rule is for.
        assert_eq!(counted(&format!("<style>.a{{stroke-dasharray:{dashes}1}}</style>{rect}")), twice(1 + 3));
        // Fonts count for text, and a value usvg copies into nothing doesn't.
        let long = "a".repeat(ELEMENT_BYTES as usize);
        assert_eq!(counted(&format!("<g style='font-family:{long};background:{long}'>{rect}</g>")), twice(1 + 1));
    }

    /// The dashes and fonts here count as two elements each. The first assertion fails when what the
    /// shapes of the drawing take from around them doesn't count, or an SVG with nothing else in it
    /// isn't looked at; the others name theirs.
    #[test]
    fn long_dashes_and_fonts_count_for_each_shape_and_text_that_takes_them() {
        let (dashes, fonts) = ("1 ".repeat(1024), "a".repeat(2048));
        let rects = "<rect/>".repeat(5);
        assert_eq!(counted(&format!("<g stroke-dasharray='{dashes}'>{rects}</g>{rects}")), (5 * 2, 0));
        let sheet = format!("<style>.a{{stroke-dasharray:{dashes}1}}</style><g class='a'>{rects}</g>{rects}");
        assert_eq!(counted(&sheet), (5 * 2, 0), "from a style sheet");
        let root = format!("<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2' style='stroke-dasharray:{dashes}1'>{rects}</svg>");
        let of_root = measure(&roxmltree::Document::parse(&root).unwrap()).unwrap();
        assert_eq!((of_root.converted, of_root.walked), (5 * 2, 0), "from the root");
        // Dashes of 1,024 bytes are part of the element.
        assert_eq!(counted(&format!("<g stroke-dasharray='{}'>{rects}</g>", "1 ".repeat(512))), (0, 0));

        let texts = |text: &str| counted(&format!("<g font-family='{fonts}'>{}{rects}</g>", text.repeat(3)));
        assert_eq!(texts("<text>ab</text>"), (3 * 2, 0), "fonts");
        assert_eq!(texts("<text x='5'>ab</text>"), (3 * 2, 0), "one place");
        // Each character with a place is a text of its own, and so is one in a span.
        assert_eq!(texts("<text x='1 2 3 4'>abcd</text>"), (3 * 4 * 2, 0), "places");
        assert_eq!(texts("<text y='1 2 3 4'><tspan>abcd</tspan></text>"), (3 * (4 + 1) * 2, 0), "places around a span");
        assert_eq!(texts("<text x='1 2 3 4'>ab</text>"), (3 * 2 * 2, 0), "more places than characters");
        // A comment ends a run of text.
        assert_eq!(texts("<text>a<!---->b<!---->c</text>"), (3 * 3 * 2, 0), "runs");
        // A `<tref>` shows the text of another element.
        let title = "<title id='t'>a<a>bcd</a></title>";
        assert_eq!(counted(&format!("{title}<g font-family='{fonts}'><text x='1 2 3 4'><tref href='#t'/></text></g>")), ((1 + 4) * 2, 0), "a tref");

        // So it does where only a `<use>` shows the text: four pieces, and not one.
        let copied = format!("{title}<metadata><text id='s' x='1 2 3 4'><tref href='#t'/></text></metadata><use href='#s' font-family='{fonts}'/>");
        assert_eq!(counted(&copied).0 - counted(&copied.replace("'#t'", "'#none'")).0, (4 - 1) * 2, "a copied tref");
        let variations = format!("<g font-variation-settings='{}'><text>a</text></g>", "\"wght\" 1,".repeat(256));
        assert_eq!(counted(&variations), (2, 0), "variations");

        // usvg makes the stroke of a `<use>` that shows nothing with it.
        let shown = format!("<defs><g id='e'/></defs>{}", format!("<use href='#e' stroke-dasharray='{dashes}'/>").repeat(5));
        assert_eq!(counted(&shown), (0, 5 * 2), "a use");
        // Text along a path copies the path, and not its dashes.
        let along = format!("<defs><path id='p' d='M0 0h1' stroke-dasharray='{dashes}'/></defs><text><textPath href='#p'>a</textPath></text>");
        assert_eq!(counted(&along), (0, 0), "text along a path");
    }

    /// A shape or text with dashes or fonts of its own takes none from around it, unless a rule or its
    /// own value is `inherit`.
    #[test]
    fn a_short_value_of_its_own_replaces_the_long_one_around_an_element() {
        let long = "1 ".repeat(1024);
        let rects = |sheet: &str, given: &str| {
            let rects = format!("<rect {given}/>").repeat(5);
            counted(&format!("<style>.a{{stroke-dasharray:{long}1}}{sheet}</style><g stroke-dasharray='{long}'>{rects}</g>"))
        };
        assert_eq!(rects("", "stroke-dasharray='1'"), (0, 0), "an attribute");
        assert_eq!(rects("", "style='stroke-dasharray:none'"), (0, 0), "a style");
        assert_eq!(rects("", "stroke-dasharray='inherit'"), (5 * 2, 0), "inherit");
        assert_eq!(rects("", "stroke-dasharray='1' style='stroke-dasharray:inherit'"), (5 * 2, 0), "inherit in a style");
        assert_eq!(rects("rect{stroke-dasharray:inherit}", "stroke-dasharray='1'"), (5 * 2, 0), "inherit in a rule");
        assert_eq!(rects("", "stroke-dasharray='1' class='a'"), (5 * 2, 0), "a long rule");
        let texts = |given: &str| counted(&format!("<g font-family='{}'><text {given}>ab</text></g>", "a".repeat(2048)));
        assert_eq!(texts("font-family='b'"), (0, 0));
        assert_eq!(texts("style='font:none'"), (2, 0), "a font usvg can't read");
        assert_eq!(texts("font-family='b' style='font:12px inherit'"), (2, 0), "inherit in a font");
        // usvg reads the first `style`, of whatever namespace.
        let foreign = |given: &str| rects("", &format!("xmlns:x='urn:x' {given}"));
        assert_eq!(foreign("x:style='' style='stroke-dasharray:1'"), (5 * 2, 0), "a second style");
        assert_eq!(foreign("x:style='stroke-dasharray:1'"), (0, 0), "a style of another namespace");
        assert_eq!(foreign("x:stroke-dasharray='1'"), (5 * 2, 0), "dashes of another namespace");
    }

    /// The lines of a text have the dashes of the element that gives them, whatever the spans inside it
    /// give themselves. The first assertion gives (2, 0) when the lines don't count.
    #[test]
    fn long_dashes_count_for_the_lines_of_a_text() {
        let long = "1 ".repeat(1024);
        let spans = "<tspan stroke-dasharray='1'>a</tspan>".repeat(5);
        let line = |dashes: &str| format!("<tspan text-decoration='underline' stroke-dasharray='{dashes}'>{spans}</tspan>");
        // A text or span without text of its own counts as a piece too. The span around the five gives
        // the one kind of line it asks for, and the text all three.
        assert_eq!(counted(&format!("<text>{}</text>", line(&long))), ((1 + (5 + 1)) * 2, 0), "a span");
        assert_eq!(counted(&format!("<text stroke-dasharray='{long}'>{}</text>", line("1"))), ((1 + 3 * (5 + 2)) * 2, 0), "a text");
        assert_eq!(counted(&format!("<text stroke-dasharray='{long}'>{spans}</text>")), (2, 0), "no lines");
    }

    /// The first assertion fails when the pieces of a text with short values don't count, the last two
    /// when its paints count once for all of them.
    #[test]
    fn the_pieces_of_a_text_and_their_paints_count() {
        assert_eq!(counted("<text x='1 2 3 4'>abcd</text>"), (4, 0));
        assert_eq!(counted("<text>a<!---->b</text>"), (2, 0));
        assert_eq!(counted("<text x='1'>abcd</text><rect width='2' height='2'/>"), (0, 0));
        // A gradient without stops is read for each piece, and one of a plain color with its stops.
        assert_eq!(counted("<radialGradient id='g'/><text fill='url(#g)' x='1 2 3 4'>abcd</text>"), (4, 4));
        let stops: String = (0..10).map(|i| format!("<stop offset='0.{i}'/>")).collect();
        let flat = format!("<radialGradient id='g' r='0'>{stops}</radialGradient>");
        assert_eq!(counted(&format!("{flat}<text fill='url(#g)'>a<!---->b<!---->c</text>")), (3, 3 * (1 + 10)));
        // The line under each span has the paint of the text around it: 6 pieces, for each kind of line.
        let spans = "<tspan fill='red'>a</tspan>".repeat(5);
        let lined = format!("{flat}<text fill='url(#g)' text-decoration='underline'>{spans}</text>");
        assert_eq!(counted(&lined), (0, (1 + 3 * 6) * (1 + 10)));
        // A label with one place, and links around shapes, have no more pieces than one.
        let label = "<text x='123.4567' y='234.5678'><tspan x='123.4567' y='234.5678'>Main Street</tspan></text>";
        let links = "<a href='x'>\n<rect width='2' height='2'/>\n<rect width='2' height='2'/>\n</a>";
        assert_eq!(counted(&format!("{flat}{label}{links}")), (0, 0));
    }

    /// usvg goes along the `href`s of a pattern that comes out empty, and of any filter, again for each
    /// use: here to 159 others for eight attributes, 16 looks counting as a read.
    #[test]
    fn long_ways_along_hrefs_count_at_each_use() {
        for (name, inside, prop) in [("pattern", "", "fill"), ("filter", "<feFlood/>", "filter")] {
            let into = |i: usize| format!("<{name} id='r{i}' href='#r{}'>{inside}</{name}>", i + 1);
            let long: String = (0..160).map(into).collect();
            let used = format!("<rect width='2' height='2' {prop}='url(#r0)'/>").repeat(5);
            let (short, long) = (counted(&format!("{}{used}", into(0))), counted(&format!("{long}{used}")));
            assert_eq!(long, (short.0, short.1 + 5 * (159 * 8 / 16)), "{name}");
        }
    }

    /// A value of 3,200 bytes, which counts as 100 elements read.
    fn long_value() -> String {
        format!("url(#{})", "a".repeat(3194))
    }

    /// The first assertion fails when what the shapes of the drawing take from around them doesn't
    /// count, or an SVG with nothing else in it isn't looked at; the others name theirs.
    #[test]
    fn long_values_count_for_each_element_that_takes_them() {
        let (long, rects) = (long_value(), "<rect/>".repeat(5));
        for prop in ["fill", "stroke", "marker-start", "marker-end", "color", "fill-opacity", "stroke-width", "stroke-dashoffset", "paint-order"] {
            assert_eq!(counted(&format!("<g {prop}='{long}'>{rects}</g>{rects}")), (0, 5 * 100), "{prop}");
        }
        let sheet = format!("<style>.a{{marker:{long}}}</style><g class='a'>{rects}</g>{rects}");
        assert_eq!(counted(&sheet), (0, 5 * 3 * 100), "each marker, from a style sheet");
        assert_eq!(counted(&format!("<g style='stroke:{long}'><g fill='{long}'>{rects}</g></g>")), (0, 5 * 2 * 100), "two of them");
        // Each piece of a text reads them.
        assert_eq!(counted(&format!("<g fill='{long}'><text x='1 2 3 4'>abcd</text></g>")), (4, 4 * 100), "a text");
        assert_eq!(counted(&format!("<text letter-spacing='{long}'>a<!---->b</text>")), (2, 2 * 100), "a spacing");
        // A `<use>` reads its paints, whatever it shows.
        let shown = format!("<defs><g id='e'/></defs>{}", format!("<use href='#e' fill='{long}'/>").repeat(5));
        assert_eq!(counted(&shown), (0, 5 * 100), "a use");
        // What it shows takes them from around it.
        let copied = format!("<defs><g id='r'>{rects}</g></defs><use href='#r' fill='{long}'/>");
        assert_eq!(counted(&copied).1, (1 + 5) * 100, "a copy");
        // Every `font-size` around is read, up to 16 times.
        assert_eq!(counted(&format!("<g font-size='{long}'>{rects}</g>")), (0, 5 * 16 * 100), "a font size");
        assert_eq!(counted(&format!("<g font-size='{long}'><g font-size='inherit'>{rects}</g></g>")), (0, 5 * 2 * 16 * 100), "two of them");
        // Values of 64 bytes are part of the element.
        let short = format!("url(#{})", "a".repeat(58));
        assert_eq!(counted(&format!("<g fill='{short}' stroke='{short}' font-size='12px'>{rects}</g>")), (0, 0));
    }

    /// The first assertion of the loop gives 0 when what an element gives itself doesn't count.
    #[test]
    fn long_values_of_an_element_count_each_time_it_is_converted() {
        let masks = |inside: &str| {
            let shapes = "<rect width='2' height='2' mask='url(#m)'/>".repeat(5);
            counted(&format!("<mask id='m'>{inside}</mask>{shapes}")).1
        };
        let long = long_value();
        for name in ["clip-path", "mask", "transform", "opacity"] {
            assert_eq!(masks(&format!("<g {name}='{long}'/>")) - masks("<g/>"), 5 * 100, "{name}");
        }
        // usvg copies what `inherit` stands for.
        let inherited = format!("<g clip-path='{long}'><g clip-path='inherit'/></g>");
        assert_eq!(masks(&inherited) - masks("<g><g/></g>"), 5 * 2 * 100);
        // 64 bytes of a filter count with its function.
        let filter = format!("<g filter='{long}{}'/>", " ".repeat(64));
        assert_eq!(masks(&filter) - masks("<g/>"), 5 * 100, "filter");
        // The stops of a gradient that comes to a plain color, and what a filter holds.
        let radial = |color: &str| {
            let filled = "<rect width='2' height='2' fill='url(#g)'/>".repeat(5);
            counted(&format!("<radialGradient id='g' r='0'><stop stop-color='{color}'/><stop offset='1'/></radialGradient>{filled}")).1
        };
        assert_eq!(radial(&long) - radial("red"), 5 * 100, "a stop");
        let flood = |color: &str| {
            let shapes = "<rect filter='url(#f)'/>".repeat(5);
            counted(&format!("<filter id='f'><feFlood flood-color='{color}'/></filter>{shapes}")).1
        };
        assert_eq!(flood(&long) - flood("red"), 5 * 100, "a filter");
        let sum = |factor: &str| {
            let shapes = "<rect filter='url(#f)'/>".repeat(5);
            counted(&format!("<filter id='f'><feComposite operator='arithmetic' k1='{factor}'/></filter>{shapes}")).1
        };
        assert_eq!(sum(&long) - sum("1"), 5 * 100, "a number of a filter");
        // The link of a `feImage` to a picture is counted with the pictures.
        let shown = |link: &str| {
            let shapes = "<rect filter='url(#f)'/>".repeat(5);
            counted(&format!("<filter id='f'><feImage href='{link}'/></filter>{shapes}")).1
        };
        assert_eq!(shown(&format!("#{}", &long[1..])) - shown("#a"), 5 * 100, "a link to an element");
        assert_eq!(shown(&long), shown("a"), "a picture");
        // The `href`s of a filter are followed for each attribute.
        let linked = |id: &str| {
            let shapes = "<rect filter='url(#f)'/>".repeat(5);
            counted(&format!("<filter id='{id}'><feFlood/></filter><filter id='f' href='#{id}'/>{shapes}")).1
        };
        assert!(linked(&"a".repeat(3199)) - linked("a") >= 5 * (1 + 8) * 100, "an href");
    }

    /// Without a resource only `inherit` and a style sheet tell that one value may be read for many
    /// elements, and the links of a filter outside every resource count as nothing made. The assertions
    /// for these give 0 without each, and the last gives 100 when only the element counts, not its runs
    /// of text.
    #[test]
    fn long_values_of_the_drawing_itself_count() {
        let long = long_value();
        for name in ["transform", "opacity", "clip-path", "mask"] {
            let sheet = format!("<style>.a{{{name}:{long}}}</style>{}<rect/>", "<rect class='a'/>".repeat(5));
            assert_eq!(counted(&sheet), (0, 5 * 100), "{name} from a style sheet");
            // What one element gives itself is read once, with the element.
            assert_eq!(counted(&format!("<rect {name}='{long}'/>")), (0, 0), "{name} of one element");
        }
        // usvg doesn't take a size from a style sheet.
        assert_eq!(counted(&format!("<style>rect{{width:{long}}}</style><rect/><rect/>")), (0, 0), "a size from a style sheet");
        let inherited = "<g opacity='inherit'/>".repeat(5);
        assert_eq!(counted(&format!("<g opacity='{long}'>{inherited}</g>")), (0, (1 + 5) * 100), "a parent");
        assert_eq!(counted(&format!("<g filter='{}'/>", "url(#x) ".repeat(400))), (0, 100), "a filter");
        // Once for the element, and once for each of its two runs.
        assert_eq!(counted(&format!("<text textLength='{long}'>a<!---->b</text>")), (2, (1 + 2) * 100), "a text");
    }

    /// usvg reads the transform of a clip path before it looks for the one it kept, at each use, and
    /// the values of a gradient once when it keeps that. The assertions give 100 for the first, and 0
    /// for the others, when these don't count.
    #[test]
    fn long_values_of_what_usvg_keeps_count() {
        let long = long_value();
        let clipped = |transform: &str| {
            let shapes = "<rect width='2' height='2' clip-path='url(#c)'/>".repeat(5);
            counted(&format!("<clipPath id='c' transform='{transform}'><rect width='2' height='2'/></clipPath>{shapes}")).1
        };
        assert_eq!(clipped(&long) - clipped("scale(2)"), 5 * 100, "a clip path");
        let filled = |id: &str| format!("<rect width='2' height='2' fill='url(#{id})'/>").repeat(5);
        let painted = |color: &str| {
            let gradient = format!("<linearGradient id='g'><stop stop-color='{color}'/><stop offset='1'/></linearGradient>");
            counted(&format!("{gradient}{}", filled("g"))).1
        };
        assert_eq!(painted(&long) - painted("red"), 100, "a stop");
        // 160 more gradients on the way, for ten attributes.
        let into = |i: usize| format!("<linearGradient id='g{i}' href='#g{}'/>", i + 1);
        let chain = format!("{}<linearGradient id='g160'><stop/><stop offset='1'/></linearGradient>", (0..160).map(into).collect::<String>());
        let along = |id: &str| counted(&format!("{chain}{}", filled(id))).1;
        assert_eq!(along("g0") - along("g160"), 160 * 10 / 16, "hrefs");
    }

    /// The conditions of an element in a `<switch>` are read each time the `<switch>` is made, also of
    /// one that is never drawn. Outside a `<switch>`, usvg doesn't read those of such an element.
    #[test]
    fn long_conditions_of_what_a_switch_holds_count() {
        let long = long_value();
        let shown = |held: &str, name: &str| {
            let uses = "<use href='#s'/>".repeat(5);
            counted(&format!("<defs><{name} id='s'>{held}<rect width='2' height='2'/></{name}></defs>{uses}")).1
        };
        for undrawn in ["defs", "clipPath", "rect display='none'"] {
            let held = |languages: &str| format!("<{undrawn} systemLanguage='{languages}'/>");
            assert_eq!(shown(&held(&long), "switch") - shown(&held("xx"), "switch"), 5 * 100, "{undrawn}");
            assert_eq!(shown(&held(&long), "g") - shown(&held("xx"), "g"), 0, "{undrawn}");
        }
    }

    /// For each length of a font size usvg goes through all the elements around it, 16 looks counting
    /// as a read.
    #[test]
    fn long_lists_of_relative_lengths_count() {
        let list = "1em ".repeat(40);
        // Two elements for each, the text and the `<svg>`, and the 160 bytes of the list.
        assert_eq!(counted(&format!("<text x='{list}'>a</text>")), (0, 40 * 2 / 16 + 160 / 32));
        assert_eq!(counted(&format!("<g stroke-dasharray='{list}'>{}</g>", "<rect/>".repeat(6))), (0, 6 * 40 * 3 / 16));
        assert_eq!(counted(&format!("<text x='{}'>a</text>", "1em ".repeat(16))), (0, 0));
        // Each reads a long `font-size` once, and the text 16 times besides.
        let long = long_value();
        assert_eq!(counted(&format!("<text font-size='{long}' dx='1em 1em'>a</text>")), (0, (2 + 16) * 100));
    }

    /// Files as they are saved: many shapes with one paint of a long name, and long transforms.
    #[test]
    fn many_shapes_may_share_a_paint_with_a_long_name() {
        let id = "a".repeat(100);
        let turned = "transform='matrix(0.70710678118655 0.70710678118655 -0.70710678118655 0.70710678118655 123.456789 123.456789)'";
        let shapes = format!("<rect width='2' height='2' {turned} style='fill:url(#{id});stroke:url(#{id})'/>").repeat(20_000);
        let body = format!("<linearGradient id='{id}' gradientUnits='userSpaceOnUse'><stop/><stop offset='1'/></linearGradient>{shapes}");
        let cost = measured(&body).unwrap().cost(0, Usage::ONCE);
        assert!(cost.walked > 20_000 * 2 * 106 / 32 && cost.conversions_within(None).is_ok(), "{cost:?}");
    }

    /// Files as they are saved: many shapes that take one short dash list, font list and gradient.
    #[test]
    fn many_shapes_may_share_dashes_fonts_and_a_gradient() {
        let stops: String = (0..20).map(|i| format!("<stop offset='{}%'/>", i * 5)).collect();
        let shapes = "<rect width='2' height='2' fill='url(#g)'/><circle r='2' fill='url(#g)'/><text x='1 2 3'>abc</text>".repeat(10_000);
        for name in ["linearGradient", "radialGradient"] {
            let given = "stroke-dasharray='4 2 1 2' font-family='Source Sans 3, Helvetica, Arial, sans-serif'";
            let body = format!("<{name} id='g'>{stops}</{name}><g stroke='red' {given}>{shapes}</g>");
            let cost = measured(&body).unwrap().cost(0, Usage::ONCE);
            // The 20,000 copies of the gradient, of 20 stops each.
            // The three characters of each text have a place each.
            assert_eq!((cost.converted, cost.walked), (10_000 * 3 + 20_000 * 20 / 512, 20_000 + 20_000 * 20 / 64), "{name}");
            assert!(cost.conversions_within(None).is_ok(), "{name}");
        }
    }

    /// What the searches of usvg in `body` count as.
    fn searched(body: &str) -> u64 {
        measured(body).unwrap().searched
    }

    #[test]
    fn resources_that_name_others_count_before_anything_is_drawn() {
        let rects = |n: usize, fill: &str| format!("<rect width='2' height='2' {fill}/>").repeat(n);
        let patterns = |a: String, b: String| format!("<pattern id='a'>{a}</pattern><pattern id='b'>{b}</pattern>");
        // Each pattern is gone through for `fill` and for `stroke`, and b again for each rectangle in
        // a that names it. All 2,003 elements are gone through for the patterns.
        let named = patterns(rects(1000, "fill='url(#b)'"), rects(1000, ""));
        assert_eq!(searched(&named), (2 * (2 * 1001 + 2003) + 1000 * 1001) / 16);
        assert_eq!(searched(&patterns(rects(1000, ""), rects(1000, ""))), 2 * (2 * 1001 + 2003) / 16);
        // The copies a `<use>` shows are gone through too, also of what usvg reads nowhere else.
        for (around, all) in [("defs", 3007), ("metadata", 2005)] {
            let shown = format!("<{around}><g id='g'>{}</g></{around}>", rects(1000, "fill='url(#b)'"));
            let copied = format!("{shown}{}", patterns("<use href='#g'/>".into(), rects(1000, "")));
            assert_eq!(searched(&copied), (2 * (1003 + 1001 + all) + 1000 * 1001) / 16, "{around}");
        }
        // A link in a text holds only spans there, and shapes too where a `<use>` shows it.
        let link = format!("<text><a id='g'>{}</a></text>", rects(1000, "fill='url(#b)'"));
        let copied = format!("{}{link}", patterns("<use href='#g'/>".into(), rects(1000, "")));
        assert_eq!(searched(&copied), (2 * (1003 + 1001 + 2007) + 1000 * 1001) / 16);
        // A link that leads back is dropped, and the search for `fill` starts again: at most once for
        // each of the 101 links between the two.
        let back = patterns(rects(100, "fill='url(#b)'"), format!("{}{}", rects(1, "fill='url(#a)'"), rects(99, "")));
        assert_eq!(searched(&back), ((2 * 101 + 100 * 101 + 101 + 203) * 102 + 2 * 101 + 203) / 16);
        // A value that `inherit` may stand for counts once, however many are around it.
        let around = "<g fill='inherit' style='fill:url(#b)'>".repeat(50);
        let inherited = patterns(format!("{around}{}{}", rects(1000, "fill='inherit' style='fill:url(#b)'"), "</g>".repeat(50)), rects(1000, ""));
        assert_eq!(searched(&inherited), (2 * (1051 + 1001 + 2053) + 1050 * 1001) / 16);
        // Clip paths, masks and filters are searched the same way, once each.
        for (name, prop) in [("clipPath", "clip-path"), ("mask", "mask"), ("filter", "filter")] {
            let link = format!("{prop}='url(#b)'");
            let body = format!("<{name} id='a'>{}</{name}><{name} id='b'>{}</{name}>", rects(1000, &link), rects(1000, ""));
            assert_eq!(searched(&body), (2 * 1001 + 2003 + 1000 * 1001) / 16, "{name}");
        }
    }

    /// usvg looks for the element a `<tref>` names from the start of the SVG, for each `<tref>` it makes,
    /// and goes through it for its text. Each assertion gives 0 without that.
    #[test]
    fn looking_for_what_each_tref_names_counts() {
        let texts = |id: &str| format!("<text><tref href='#{id}'/></text>").repeat(160);
        let title = "<title id='t'>a</title>";
        // The document, its `<svg>` and the title, then the title and its text.
        assert_eq!(searched(&format!("{title}{}", texts("t"))), 160 * (3 + 2) / 16);
        // Behind the 320 elements of the texts.
        assert_eq!(searched(&format!("{}{title}", texts("t"))), 160 * (320 + 3 + 2) / 16, "a title at the end");
        // The first element with the id is the one.
        assert_eq!(searched(&format!("{title}{}{title}", texts("t"))), 160 * (3 + 2) / 16, "two titles");
        assert_eq!(searched(&format!("{title}{}", texts("none"))), 160 * (2 + 2 + 320) / 16, "none");
        // Each copy looks for its own.
        let copies = format!("{title}<metadata><text id='s'><tref href='#t'/></text></metadata>{}", "<use href='#s'/>".repeat(160));
        assert_eq!(searched(&copies), 160 * (3 + 2) / 16, "copies");
        // As many as an ordinary text has come to nothing.
        assert_eq!(searched(&format!("{title}<text><tref href='#t'/></text>")), 0);
    }

    /// usvg goes through all that is in what a `<use>` shows, comments too, for `<use>`s that lead back.
    #[test]
    fn what_usvg_makes_nothing_of_counts_for_each_use() {
        let shown = |inside: &str, uses: &str| searched(&format!("<g id='g'>{}{inside}</g>{uses}", "<!---->".repeat(100)));
        assert_eq!(shown("<rect/>", &"<use href='#g'/>".repeat(16)), 100);
        // A `<use>` that leads back shows nothing, but is looked through for that.
        assert_eq!(shown(&"<use href='#g'/>".repeat(100), ""), 100 * 201 / 16);
        // The links of those inside are read for each: 3,200 bytes, 5 times.
        let linked = |id: &str| searched(&format!("<g id='g'><use href='#{id}'/></g>{}", "<use href='#g'/>".repeat(5)));
        assert_eq!(linked(&"a".repeat(3199)) - linked("a"), 5 * 100);
    }

    /// usvg reads the `filter` of the element a `feImage` shows for each `feImage`, drawn or not.
    #[test]
    fn the_filter_of_what_filter_images_show_counts_for_each_of_them() {
        let images = "<feImage href='#x'/>".repeat(100);
        let long = "url(#g) ".repeat(400);
        let shown = |filter: &str| searched(&format!("<filter id='f'>{images}</filter><g filter='{long}'><rect id='x' {filter}/></g>"));
        // 3,200 bytes for each of the 100.
        assert_eq!(shown(&format!("filter='{long}'")) - shown(""), 100 * 3200 / 32);
        assert_eq!(shown("filter='inherit'") - shown(""), 100 * 3200 / 32);
    }

    /// The filters one value names count for each element that takes the value, and the value is read
    /// once.
    #[test]
    fn filters_taken_from_around_an_element_count_for_each_element() {
        let filters: String = (0..17).map(|i| format!("<filter id='f{i}'><feFlood/></filter>")).collect();
        let names: String = (0..17).map(|i| format!("url(#f{i}) ")).collect();
        let taken = |n: usize| searched(&format!("{filters}<g filter='{names}'>{}</g>", "<rect filter='inherit'/>".repeat(n)));
        // Each of 160 more elements is searched for filters, and has 16 filters after the first.
        assert_eq!(taken(320) - taken(160), 160 / 16 + 160 * 16 / 16);
        // A filter named twice in one value is made twice.
        let twice = format!("<filter id='f'>{}</filter><rect filter='url(#f) url(#f)'/>", "<feFlood/>".repeat(15));
        assert_eq!(counted(&twice), (1, 2 * 16));
    }

    #[test]
    fn different_resources_count_for_looking_for_each_among_the_others() {
        let mask = |i: usize| format!("<mask id='m{i}' maskUnits='userSpaceOnUse'><rect width='2' height='2'/></mask>");
        let masked = |i: usize| format!("<rect width='2' height='2' mask='url(#m{i})'/>");
        let all = |f: &dyn Fn(usize) -> String| (0..4000).map(f).collect::<String>();
        let compared = |body: String| measured(&body).unwrap().listed.compared();
        assert_eq!(compared(format!("{}{}", all(&mask), all(&masked))), 4000 * 4000 / 4096);
        assert_eq!(compared(format!("{}{}", mask(0), masked(0).repeat(4000))), 0);
        // Each nested `<svg>` and each image cut off at its box has a clip path of its own, and each
        // function in a filter a filter.
        let image = "<image preserveAspectRatio='xMidYMid slice' width='2' height='2' href='a.png'/>";
        for body in ["<svg width='2' height='2'><rect/></svg>", "<g filter='blur(1)'><rect/></g>", image] {
            assert_eq!(compared(body.repeat(4000)), 4000 * 4000 / 4096, "{body}");
        }
        // Each shape with a marker has a clip path for it, and one without has none, in a pattern too.
        let marker = "<marker id='k'><rect width='2' height='2'/></marker>";
        let line = |style: &str| format!("<path d='M0 0L1 0' style='{style}'/>").repeat(4000);
        assert_eq!(compared(format!("{marker}{}", line("marker-start:url(#k)"))), 4000 * 4000 / 4096);
        assert_eq!(compared(format!("{marker}<pattern id='a'>{}</pattern>{FILLED}", line(""))), 0);
        // The markers of a shape share theirs, which usvg looks for at each of the 6,000.
        let path = format!("<path d='M0 0{}' style='marker-mid:url(#k)'/>", "L1 0".repeat(6001));
        let nested = "<svg width='2' height='2'><rect/></svg>".repeat(2000);
        assert_eq!(compared(format!("{marker}{path}{nested}")), 8000 * 2001 / 4096);
    }

    /// The filters of the `<svg>` itself count, also when nothing in it has any.
    #[test]
    fn the_filters_of_the_svg_itself_count() {
        let functions = "blur(1) ".repeat(4000);
        let compared = |given: &str| {
            let text = format!("<svg xmlns='http://www.w3.org/2000/svg' width='2' height='2' {given}><rect/></svg>");
            measure(&roxmltree::Document::parse(&text).unwrap()).unwrap().listed.compared()
        };
        assert_eq!(compared(""), 0);
        for given in [format!("filter='{functions}'"), format!("style='filter:{functions}'")] {
            assert_eq!(compared(&given), 4000 * 4000 / 4096);
        }
    }

    /// usvg reads a `style` of any namespace. The last assertion gives 0 when only one of the SVG's own
    /// counts.
    #[test]
    fn filters_in_a_style_of_another_namespace_count() {
        let compared = |name: &str| {
            let rects = format!("<rect width='2' height='2' xmlns:x='urn:x' {name}='filter:blur(1)'/>").repeat(200);
            measured(&rects).unwrap().listed.compared()
        };
        assert_ne!(compared("style"), 0);
        assert_eq!(compared("x:style"), compared("style"));
    }

    /// `inherit` on what a `<use>` shows takes the value of the `<use>`, and nothing from the elements
    /// around it in the SVG, read or not.
    #[test]
    fn what_a_use_shows_takes_values_from_the_use() {
        let compared = |around: &str, holder: &str, shows: &str| {
            let sheet = format!("<style>.f{{filter:{}}}</style>", "blur(1) ".repeat(4000));
            let shown = "<rect id='r' width='2' height='2' filter='inherit'/>";
            let holder = format!("<g class='{holder}'><g filter='inherit'>{shown}</g></g>");
            measured(&format!("{sheet}<{around}>{holder}</{around}><use href='#r' class='{shows}'/>")).unwrap().listed.compared()
        };
        for around in ["defs", "metadata"] {
            assert_eq!(compared(around, "f", ""), 0, "{around}");
            // The filters of the `<use>`, and those of the rectangle.
            assert_eq!(compared(around, "", "f"), 8000 * 8000 / 4096, "{around}");
        }
        // Masks, each with a group and a rectangle in it that both use the next one.
        for (name, prop) in [("mask", "mask"), ("filter", "filter")] {
            let chain = |inner: &dyn Fn(&str) -> String| {
                let of = |i: usize| inner(&if i < 5 { format!("{prop}='url(#r{})'", i + 1) } else { String::new() });
                let resource = |i: usize| match name {
                    "mask" => format!("<mask id='r{i}'>{}</mask>", of(i)),
                    _ => format!("<filter id='r{i}'><feImage href='#x{i}'/></filter><g id='x{i}'>{}</g>", of(i)),
                };
                let resources: String = (1..=5).map(resource).collect();
                let shown = format!(
                    "<defs><g id='s'><rect width='2' height='2' {prop}='inherit'/></g><rect id='q' width='2' height='2' {prop}='inherit'/></defs>"
                );
                counted(&format!("{shown}<defs>{resources}</defs><rect width='2' height='2' {prop}='url(#r1)'/>"))
            };
            let written = chain(&|link| format!("<g {link}><rect width='2' height='2' {link}/></g>"));
            assert_eq!(chain(&|link| format!("<use href='#q' {link}/>")), written, "{name}");
            // The group a `<use>` shows doesn't take the value, so what is in it gets none.
            assert!(chain(&|link| format!("<use href='#s' {link}/>")).0 < written.0, "{name}");
        }
    }

    /// The searches for resources that use themselves find what a `<use>` gives for `inherit` too.
    #[test]
    fn searches_follow_values_taken_from_a_use() {
        let rects = |n: usize| "<rect width='2' height='2'/>".repeat(n);
        for (name, prop) in [("pattern", "fill"), ("clipPath", "clip-path"), ("mask", "mask"), ("filter", "filter")] {
            let given = |shown: &str| {
                let resources = format!("<{name} id='a'><use href='#r' {prop}='url(#b)'/></{name}><{name} id='b'>{}</{name}>", rects(1600));
                searched(&format!("<defs><rect id='r' width='2' height='2' {shown}/></defs>{resources}"))
            };
            // The 1,601 elements of b, once more for the rectangle.
            assert_eq!(given(&format!("{prop}='inherit'")) - given(""), 1601 / 16, "{name}");
        }
    }

    /// usvg drops a value a `<use>` gives for `inherit` when it names the resource the `<use>` is in.
    #[test]
    fn a_resource_given_to_what_it_shows_itself_is_read() {
        for (name, prop) in [("clipPath", "clip-path"), ("mask", "mask")] {
            let body = |link: &str| {
                let shown = format!("<defs><rect id='r' width='2' height='2' {prop}='inherit'/></defs>");
                format!("{shown}<{name} id='m'><use href='#r' {link}/></{name}><rect width='5' height='5' {prop}='url(#m)'/>")
            };
            assert_read(&body(&format!("{prop}='url(#m)'")));
            assert_eq!(counted(&body(&format!("{prop}='url(#m)'"))), counted(&body("")), "{name}");
        }
    }

    /// Copies outside every resource aren't searched for links that lead back.
    #[test]
    fn copies_that_are_only_drawn_lead_nowhere_back() {
        let symbol = "<symbol id='s'><rect id='r' width='2' height='2' fill='inherit'/></symbol>";
        let pattern = "<pattern id='b' width='9' height='9'><use href='#s' fill='red'/></pattern>";
        let drawn = "<use href='#s' fill='url(#b)'/>".repeat(4000);
        // About 12,000 elements, gone through twice for the fill and once for the stroke.
        assert!(searched(&format!("{symbol}{pattern}{drawn}")) < 4 * 12_000 / 16);
    }

    /// The copies of one element in patterns take no value from the copies drawn, so no link leads
    /// back. The assertion fails when all copies count as taking the values of all `<use>`s: then the
    /// search starts again for each pattern.
    #[test]
    fn copies_in_patterns_take_no_value_from_those_drawn() {
        let symbol = "<symbol id='s'><rect width='2' height='2' fill='inherit'/></symbol>";
        let both = |i: usize| {
            let pattern = format!("<pattern id='b{i}' width='9' height='9'><use href='#s' fill='red'/></pattern>");
            format!("{pattern}<use href='#s' fill='url(#b{i})'/>")
        };
        let all: String = (0..1000).map(both).collect();
        // About 7,000 elements: gone through a few times, not a thousand.
        assert!(searched(&format!("{symbol}{all}")) < 10 * 7_000 / 16);
    }

    /// A link leads back too when what it names holds a resource that is itself inside the element
    /// with the value. Each circle here makes usvg go through the 1,600 rectangles again. The first
    /// two fail when only the element that gives the value counts, the last when only the resources
    /// inside it do.
    #[test]
    fn values_from_around_a_resource_lead_back_to_it() {
        let rects = "<rect width='2' height='2'/>".repeat(1600);
        let pattern = |id: &str, inside: &str| format!("<pattern id='{id}' width='4' height='4'>{inside}</pattern>");
        let inherits = "<rect width='2' height='2' fill='inherit'/>";
        let more = |circle: &str, other: &str| searched(&format!("{rects}{circle}")) - searched(&format!("{rects}{other}"));
        let around = |id: &str| format!("<g fill='url(#a)'>{}</g>", pattern(id, inherits));
        assert!(more(&around("a"), &around("b")) >= 1600 / 16, "in the pattern itself");
        let through = |link: &str| format!("{}{}", around("b"), pattern("a", &format!("<rect width='2' height='2' fill='{link}'/>")));
        assert!(more(&through("url(#b)"), &through("red")) >= 2 * 1600 / 16, "through another pattern");
        let given = |link: &str| pattern("a", &format!("<g fill='{link}'>{inherits}</g>"));
        assert!(more(&given("url(#a)"), &given("red")) >= 2 * 1600 / 16, "from inside the pattern");
        // A link in another pattern beside it leads nowhere back.
        let many = |link: &str| inherits.replace("inherit", link).repeat(100);
        let beside = |link: &str| format!("<g fill='url(#a)'>{}{}</g>", pattern("a", inherits), pattern("c", &many(link)));
        assert!(more(&beside("inherit"), &beside("red")) < 1600 / 16, "beside the pattern");
    }

    /// A link names an element where it stands, here a span in a text, and not the copy a `<use>` shows.
    /// The assertion fails when it leads to the copy, which has no value around it.
    #[test]
    fn a_link_to_a_span_a_use_shows_leads_to_the_text() {
        let rects = "<rect width='2' height='2'/>".repeat(1600);
        let pattern = "<pattern id='p' width='4' height='4'><rect width='2' height='2' fill='url(#t)'/></pattern>";
        let text = |fill: &str| {
            let spans = "<tspan fill='inherit'>a</tspan>".repeat(10);
            searched(&format!("{rects}{pattern}<g fill='{fill}'><text><a id='t'>{spans}</a></text></g><use href='#t'/>"))
        };
        assert!(text("url(#p)") - text("red") >= 10 * 1600 / 16);
    }

    /// usvg finds a paint that leads back to a pattern by the id of the pattern, also when another
    /// element is the last with that id. Without that the first assertion gives (407 + 207) / 16: no
    /// link leads back, and the search never starts again.
    #[test]
    fn a_paint_leads_back_to_each_pattern_with_the_id_it_names() {
        let pattern = |id: &str, inside: &str| format!("<pattern id='{id}' width='4' height='4'>{inside}</pattern>");
        let rects = |n: usize, id: &str| format!("<rect width='2' height='2' fill='url(#{id})'/>").repeat(n);
        let last = pattern("a", "<rect/>");
        // All 104 elements, the 101 of the first pattern, the last one's 2 for each of its 100 links, and
        // the 2 of the last one, again for each link. The search for `stroke` has no links.
        let twice = format!("{}{last}", pattern("a", &rects(100, "a")));
        assert_eq!(searched(&twice), ((104 + 101 + 200 + 2) * 101 + 104 + 101 + 2) / 16);
        // The last one needn't be a pattern.
        let group = format!("{}<g id='a'><rect/></g>", pattern("a", &rects(100, "a")));
        assert_eq!(searched(&group), ((104 + 101 + 200) * 101 + 104 + 101) / 16);
        // Through another pattern: the 100 links in it, and the one to it.
        let through = format!("{}{}{last}", pattern("a", &rects(1, "b")), pattern("b", &rects(100, "a")));
        assert_eq!(searched(&through), ((106 + 2 + 101 + 101 + 200 + 2) * 102 + 106 + 2 + 101 + 2) / 16);
        // With an id of its own, nothing leads back to the first.
        let other = format!("{}{last}", pattern("b", &rects(100, "a")));
        assert_eq!(searched(&other), (2 * (104 + 101 + 2) + 200) / 16);
    }

    /// The spans of a text a `<use>` shows keep their ids in the copy, so a link names the one in the last
    /// copy, unless another element with the id comes after it. Without the ids of the copy, the first
    /// assertion lacks the 100 * 1001, and the second has 100 * 1 instead.
    #[test]
    fn a_link_names_the_span_in_the_last_copy_of_a_text() {
        let text = format!("<text id='t'><tspan id='x'>{}</tspan></text>", "<tspan/>".repeat(1000));
        let pattern = format!("<pattern id='p' width='4' height='4'>{}</pattern>", "<rect width='2' height='2' fill='url(#x)'/>".repeat(100));
        let (group, copy) = ("<g id='x'/>", "<use href='#t'/>");
        // The text is read nowhere but in the copy: 1,105 elements, of which 101 in the pattern.
        let only = format!("<metadata>{text}</metadata>{pattern}{copy}");
        assert_eq!(searched(&only), (2 * (1105 + 101) + 100 * 1001) / 16);
        // With the text where it stands, and a group with the id of the span.
        let before = format!("<defs>{text}</defs>{group}{pattern}{copy}");
        assert_eq!(searched(&before), (2 * (2109 + 101) + 100 * 1001) / 16);
        let after = format!("<defs>{text}</defs>{pattern}{copy}{group}");
        assert_eq!(searched(&after), (2 * (2109 + 101) + 100) / 16);
    }

    /// A `feImage` shows the span in the last copy of a text too, with the `filter` that copy takes from the
    /// `<use>`. The first assertion fails when the filter is looked for where the text stands. The second
    /// one fails when the rectangle counts as the one shown: usvg drops the filter of that one only.
    #[test]
    fn a_filter_image_shows_the_span_in_the_last_copy_of_a_text() {
        let long = "url(#g) ".repeat(400);
        let bytes = |given: &str| {
            let images = "<feImage href='#x'/>".repeat(100);
            let text = "<defs><text id='t' filter='inherit'><tspan id='x' filter='inherit'/></text></defs>";
            searched(&format!("<filter id='f'>{images}</filter>{text}<use href='#t' {given}/>"))
        };
        // 3,200 bytes for each of the 100.
        assert_eq!(bytes(&format!("filter='{long}'")) - bytes(""), 100 * 3200 / 32);
        let read = |id: &str| {
            let text = format!("<defs><text id='t'><tspan id='{id}'>a</tspan></text></defs>");
            let rect = "<rect id='x' width='2' height='2' filter='url(#f)'/>";
            counted(&format!("{text}<filter id='f'><feImage href='#x'/></filter>{rect}<use href='#t'/>")).1
        };
        assert!(read("x") > read("y"));
    }

    /// usvg makes nothing of a span a `feImage` names, so an `<a>` in a text leads into no circle, where it
    /// stands or in a copy. It fails when the `<a>` counts as the group it is outside a text.
    #[test]
    fn a_link_in_a_text_a_filter_image_names_makes_no_circle() {
        let resources = "<mask id='m'><rect width='2' height='2' filter='url(#f)'/></mask><filter id='f'><feImage href='#x'/></filter>";
        let rect = "<rect width='2' height='2' filter='url(#f)'/>";
        for (around, copy) in [("defs", ""), ("metadata", "<use href='#t'/>")] {
            let text = "<text id='t'><a id='x' mask='url(#m)'>a</a></text>";
            assert_read(&format!("<{around}>{text}</{around}>{resources}{copy}{rect}"));
        }
        // Outside a text it is a group.
        assert!(is_endless(&format!("<defs><a id='x' mask='url(#m)'><rect width='2' height='2'/></a></defs>{resources}{rect}")));
    }

    /// A `<use>` that shows a `<use>` of itself shows it with nothing in it, and usvg goes through what that
    /// one names too. Each assertion lacks 100 * 1001 when it doesn't count.
    #[test]
    fn a_use_shown_alone_is_searched_for_what_it_names() {
        for (name, prop, times) in [("pattern", "fill", 2), ("clipPath", "clip-path", 1), ("mask", "mask", 1), ("filter", "filter", 1)] {
            let uses = |id: &str, to: &str, given: &str| (0..100).map(|i| format!("<use id='{id}{i}' href='#{to}{i}' {given}/>")).collect::<String>();
            let body = |inside: &str, shown: &str| {
                let last = format!("<{name} id='b'>{}</{name}>", "<rect width='2' height='2'/>".repeat(1000));
                format!("<{name} id='a'>{}</{name}><defs>{}</defs>{last}", uses("u", "v", inside), uses("v", "u", shown))
            };
            // All 1,404 elements, and those in the two resources, once for each property that names them.
            let all = times * (1404 + 201 + 1001);
            let link = format!("{prop}='url(#b)'");
            assert_eq!(searched(&body("", &link)), (all + 100 * 1001) / 16, "{name}");
            // It takes a value from the `<use>` that shows it too.
            assert_eq!(searched(&body(&link, &format!("{prop}='inherit'"))), (all + 200 * 1001) / 16, "{name}");
        }
    }

    /// Two copies in each of 18 levels, each with a value of its own besides `inherit`, give the
    /// innermost element 262,144 different ways to one: past the limit they aren't followed.
    #[test]
    fn many_ways_to_a_value_taken_from_uses_are_refused() {
        let both = "filter='inherit' style='filter:none'";
        let level = |i: usize| format!("<g id='g{i}' {both}>{}</g>", format!("<use href='#g{}' {both}/>", i + 1).repeat(2));
        let levels: String = (0..18).map(level).collect();
        assert_eq!(searched(&format!("<defs>{levels}<g id='g18' {both}/></defs><use href='#g0'/>")), u64::MAX);
    }

    /// usvg skips a `<style>` a `<use>` links to, with all it holds: it only goes through that once,
    /// for `<use>`s that lead back, and not again for the resources.
    #[test]
    fn a_style_a_use_links_to_shows_nothing() {
        let body = |inside: &str| format!("<style id='s'>{inside}</style><mask id='m'/><use href='#s'/>");
        assert_eq!(searched(&body("")), 0);
        assert_eq!(searched(&body(&"<g/>".repeat(1600))), 1600 / 16);
    }

    #[test]
    fn the_dashes_of_a_shape_count_for_each_marker() {
        let marked = |dashes: usize| {
            let dashes = "1 ".repeat(dashes);
            format!(
                "<marker id='k'><rect width='2' height='2'/></marker>\
                 <polyline points='0,0 1,0 1,1 2,1' stroke-dasharray='{dashes}' style='marker:url(#k)'/>"
            )
        };
        // Five markers of two elements each.
        assert_eq!(counted(&marked(8)), (4 * 2, 5 * 2));
        // The dashes may take 80 KiB for each, and for the shape.
        assert_eq!(counted(&marked(5120)), (4 * 2 + 10, 5 * 2 + 5 * 10));
    }

    /// The dashes here count as two elements.
    #[test]
    fn long_dashes_count_with_the_paints_they_are_lent_with() {
        let lent = |inside: &str| {
            let shapes = format!("<defs><g id='g'>{}</g></defs>", inside.repeat(5));
            counted(&format!("{shapes}<use href='#g' stroke='red' stroke-dasharray='{}'/>", "1 ".repeat(1024)))
        };
        let (converted, walked) = lent("<rect fill='red'/>");
        // A shape that takes the stroke keeps its dashes; both are copied for either paint.
        assert_eq!(lent("<rect stroke='context-stroke'/>"), (converted + 5 * 2, walked + 5 * 2));
        assert_eq!(lent("<rect fill='context-fill'/>"), (converted, walked + 5 * 2));
        // They are for a nested `<svg>` too, whatever is in it, and for a clip path, which is itself
        // read for each of the five.
        let (converted, walked) = lent("<g/>");
        assert_eq!(lent("<svg width='2' height='2'/>"), (converted, walked + 5 * 2));
        let clipped = lent("<clipPath id='c'/><g clip-path='url(#c)'/>");
        assert_eq!(clipped, (converted, walked + 5 + 5 * 2));
    }

    /// usvg takes a stop between two of its offset out of a gradient, and moves all those after it.
    #[test]
    fn stops_of_one_offset_count_for_the_stops_moved() {
        let filled = "<rect width='2' height='2' fill='url(#g)'/>".repeat(5);
        let gradient = |stops: &str| counted(&format!("<linearGradient id='g'>{stops}</linearGradient>{filled}"));
        // Of 640 stops 638 are taken out, once, and 64 moves count as a read.
        for stop in ["<stop/>", "<stop offset='0.5'/>", "<stop offset='50%'/>", "<stop offset='7'/>"] {
            assert_eq!(gradient(&stop.repeat(640)), (0, 5 + (638 * 640 + 5 * 2) / 64), "{stop}");
        }
        // Two of one offset, as at a sharp edge, stay.
        let edges: String = (0..320).map(|i| format!("<stop offset='{0}'/><stop offset='{0}'/>", f64::from(i) / 320.0)).collect();
        assert_eq!(gradient(&edges), (5 * 640 / 512, 5 + 5 * 640 / 64));
        // Those that are only close together may stay, and count as copied and as moved.
        let close: String = (0..640).map(|i| format!("<stop offset='{i}e-12'/>")).collect();
        assert_eq!(gradient(&close), (5 * 640 / 512, 5 + (638 * 640 + 5 * 640) / 64));
    }

    /// usvg makes a plain color of a radial gradient without a radius, or of one stop, and doesn't keep
    /// it: the stops are read for each shape.
    #[test]
    fn the_stops_of_a_gradient_usvg_does_not_keep_count_at_each_use() {
        let stops: String = (0..640).map(|i| format!("<stop offset='{}'/>", f64::from(i) / 640.0)).collect();
        let filled = "<rect width='2' height='2' fill='url(#g)'/>".repeat(5);
        let radial = |given: &str| counted(&format!("<radialGradient id='g' {given}>{stops}</radialGradient>{filled}"));
        for flat in ["r='0'", "r='-1'", "r='0%'", "r='1e-50'", "r='0em'"] {
            assert_eq!(radial(flat), (0, 5 + 5 * 640), "{flat}");
        }
        // One with a radius is kept, as is one that gives none usvg can read.
        for round in ["", "r='50%'", "r='0.1'", "r='a'"] {
            assert_eq!(radial(round), (5 * 640 / 512, 5 + 5 * 640 / 64), "{round}");
        }
        // The radius may be that of a gradient it links to.
        let linked = format!("<radialGradient id='g' href='#h'/><radialGradient id='h' r='0'>{stops}</radialGradient>{filled}");
        assert_eq!(counted(&linked), (0, 5 + 5 * 640));
        // One of half the view box, which is too large to square in the first SVG.
        for (side, cost) in [("2e19", (0, 5 + 5 * 640)), ("20", (640 / 512, 5 + 5 * 640 / 64))] {
            let gradient = format!("<radialGradient id='g' gradientUnits='userSpaceOnUse'>{stops}</radialGradient>");
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {side} {side}'>{gradient}{filled}</svg>");
            let reuse = measure(&roxmltree::Document::parse(&svg).unwrap()).unwrap();
            assert_eq!((reuse.converted, reuse.walked), cost, "{side}");
        }
        // Also when only a `<use>` shows what has that view box.
        let gradient = format!("<radialGradient id='g' gradientUnits='userSpaceOnUse'>{stops}</radialGradient>");
        let kept = |side: &str| {
            let shown = format!("<metadata><svg id='s' viewBox='0 0 {side} {side}'>{filled}</svg></metadata><use href='#s'/>");
            counted(&format!("{gradient}{shown}")).1
        };
        assert_eq!(kept("2e19") - kept("20"), 5 * 640 - 5 * 640 / 64);
        // The way along the `href`s to one without stops is gone again for each: 160 elements here.
        let into = |i: usize| format!("<linearGradient id='g{i}' href='#g{}'/>", i + 1);
        let long = format!("{}<linearGradient id='g160'/>", (1..160).map(into).collect::<String>());
        assert_eq!(counted(&format!("{long}{}", filled.replace("#g", "#g1"))), (0, 5 + 5 * 10));
        // So is the way of a radial one with a radius of 0: for its stops, its units and both its radii.
        let into = |i: usize| format!("<radialGradient id='g{i}' href='#g{}'/>", i + 1);
        let stops = "<stop/><stop offset='1'/>";
        let long = format!("{}<radialGradient id='g160' r='0'>{stops}</radialGradient>", (1..160).map(into).collect::<String>());
        assert_eq!(counted(&format!("{long}{}", filled.replace("#g", "#g1"))), (0, 5 + 5 * (2 + 4 * 10)));
        // Beside one stop, what else the gradient holds is gone past.
        let one = format!("<linearGradient id='g'><stop/>{}</linearGradient>{filled}", "<rect/>".repeat(160));
        assert_eq!(counted(&one), (0, 5 + 5 * (1 + 10)));
    }

    #[test]
    fn the_stops_of_a_gradient_count_for_each_shape_it_is_copied_for() {
        let stops: String = (0..640).map(|i| format!("<stop offset='{}'/>", f64::from(i) / 640.0)).collect();
        let filled = "<rect width='2' height='2' fill='url(#g)'/>".repeat(5);
        // The stops take 10 KiB, and count as ten more elements read.
        let copied = format!("<linearGradient id='g'>{stops}</linearGradient>{filled}");
        assert_eq!(counted(&copied), (5 * 640 / 512, 5 * 11));
        let kept = format!("<linearGradient id='g' gradientUnits='userSpaceOnUse'>{stops}</linearGradient>{filled}");
        assert_eq!(counted(&kept), (640 / 512, 5 * 11));
        // A gradient without stops takes those of one of either kind, whatever else it holds.
        for other in ["", "<rect/>"] {
            let linked = format!("<radialGradient id='g' href='#h'>{other}</radialGradient><linearGradient id='h'>{stops}</linearGradient>{filled}");
            assert_eq!(counted(&linked), (5 * 640 / 512, 5 * 11), "{other}");
        }
        // Two stops count as nothing made for a few shapes, and add up for many.
        let two = "<linearGradient id='g'><stop/><stop/></linearGradient>";
        assert_eq!(counted(&format!("{two}{filled}")), (0, 5));
        assert_eq!(counted(&format!("{two}{}", filled.repeat(200))), (1000 * 2 / 512, 1000 + 1000 * 2 / 64));
    }

    /// usvg copies a paint for each shape that takes it by `context-fill` or `context-stroke`, also a
    /// pattern it keeps.
    #[test]
    fn a_paint_taken_from_a_use_or_a_marked_shape_counts_at_each_copy() {
        let tile = "<rect width='2' height='2'/>".repeat(100);
        let pattern = format!("<pattern id='a' width='4' height='4' patternUnits='userSpaceOnUse'>{tile}</pattern>");
        for (prop, other) in [("fill", "stroke"), ("stroke", "fill")] {
            let shown = |paint: &str| {
                let shapes = format!("<rect width='2' height='2' fill='{paint}'/>").repeat(5);
                counted(&format!("{pattern}<defs><g id='g'>{shapes}</g></defs><use href='#g' {prop}='url(#a)'/>"))
            };
            let (converted, walked) = shown("red");
            assert_eq!(shown(&format!("context-{prop}")), (converted + 5 * 101, walked + 5 * 101), "{prop}");
            assert_eq!(shown(&format!("context-{other}")), (converted, walked), "{prop}");

            let marked = |paint: &str| {
                let marker = format!("<marker id='k'><rect width='2' height='2' fill='{paint}'/></marker>");
                counted(&format!("{pattern}{marker}<path d='M0 0L1 0L1 1L2 1' {prop}='url(#a)' style='marker-mid:url(#k)'/>"))
            };
            let (converted, walked) = marked("red");
            assert_eq!(marked(&format!("context-{prop}")), (converted + 2 * 101, walked + 2 * 101), "{prop}");

            // One `<use>` may lend the fill lent to it as its stroke.
            let passed = |paint: &str| {
                let shapes = format!("<rect width='2' height='2' fill='context-{other}'/>").repeat(5);
                let inner = format!("<defs><g id='g'>{shapes}</g><use id='x' href='#g' {other}='{paint}'/></defs>");
                counted(&format!("{pattern}{inner}<use href='#x' {prop}='url(#a)'/>"))
            };
            let (converted, walked) = passed("red");
            // Each shape takes the pattern as its fill. The one lent as the fill also comes back as the
            // stroke, which the shapes take from the `<use>` around them.
            let copies = if prop == "fill" { 2 * 5 } else { 5 };
            assert_eq!(passed(&format!("context-{prop}")), (converted + copies * 101, walked + copies * 101), "{prop}");
        }
        // One of the bounds of the shape is copied twice, each time with the patterns of that kind in
        // it: 5 elements, and 4 times 11.
        let tiles = |n: usize, fill: &str| format!("<rect width='2' height='2' fill='{fill}'/>").repeat(n);
        let nested = |paint: &str| {
            let patterns = format!("<pattern id='a'>{}</pattern><pattern id='b'>{}</pattern>", tiles(4, "url(#b)"), tiles(10, "red"));
            counted(&format!("{patterns}<defs><g id='g'>{}</g></defs><use href='#g' fill='url(#a)'/>", tiles(5, paint)))
        };
        let (converted, walked) = nested("red");
        assert_eq!(nested("context-fill"), (converted + 5 * 2 * 49, walked + 5 * 2 * 49));
    }

    #[test]
    fn long_values_copied_outside_every_resource_count() {
        // The path data counts as 100 elements: the first is counted with the elements.
        let path = format!("<defs><path id='p' d='M0 0  {}'/></defs>", "h1 ".repeat(34_000));
        assert_eq!(counted(&format!("{path}{}", "<use href='#p'/>".repeat(5))), (5 * 99, 0));
        // Text along the path has it once more.
        assert_eq!(counted(&format!("{path}<text><textPath href='#p'>a</textPath></text>")), (99, 0));
        assert_eq!(counted(&path), (0, 0));
        assert_eq!(counted("<defs><path id='p' d='M0 0h1'/></defs><use href='#p'/><use href='#p'/>"), (0, 0));
    }

    #[test]
    fn the_curves_of_very_large_arcs_count() {
        // The more, the larger the radius: usvg makes about 150,000 for one of 1e30.
        let made = |body: &str| counted(body).0;
        for arc in ["A1e30 1e30 0 0 0 2e30 0", "a1e30 1 0 0 0 2e30 0", "A1 1 0 0 0 1e30 0", "h1e30 a1 1 0 0 0 -1e30 0"] {
            let (made, read) = counted(&format!("<path d='M0 0{arc}'/>"));
            assert!((500..600).contains(&made) && read > 100_000_000, "{arc}: {made}, {read}");
        }
        // It makes as many as the part of the ellipse between the ends takes.
        assert_eq!(counted("<path d='M0 0A1e12 1e12 0 0 0 100 0'/>"), (0, 0));
        assert!((900..1000).contains(&made("<path d='M0 0A1e30 1e30 0 1 0 1e30 0'/>")));
        // Also between ends that nearly meet for the radii, by the shorter way and by the longer one.
        for sweep in [0, 1] {
            assert_eq!(counted(&format!("<path d='M0 0A1e30 1e30 0 0 {sweep} 100 0'/>")), (0, 0), "{sweep}");
            assert!(made(&format!("<path d='M0 0A1e30 1e30 0 1 {sweep} 100 0'/>")) > 1000, "{sweep}");
        }
        // The whole turns of a very large rotation are taken off as kurbo does.
        assert!(made("<path d='M0 0A1e4 1e42 3128693878300103104 0 1 2e4 0'/>") > 1000);
        // The curves of a large arc stop near its end, so one back to that end may go all around.
        assert!(made("<path d='M0 0A1e22 1e22 0 0 0 1e22 0A1e30 1e30 0 1 0 1e22 0'/>") > 1000);
        assert_eq!(counted("<path d='M0 0A1e6 1e6 0 0 0 1e6 0 M9 9a5 5 0 1 0 -5 5 a0 1e30 0 0 0 1 1'/>"), (0, 0));
        for shape in ["circle r='1e30'", "ellipse rx='1' ry='1e30'", "rect width='1e38' height='1e38' rx='1e30'"] {
            assert!((1000..1200).contains(&made(&format!("<{shape}/>"))), "{shape}");
        }
        // A radius may be of a font size or a view box, in a chain of relative ones.
        let chain_of = |size: &str, n: usize, r: &str| {
            let around = format!("<g font-size='{size}'>").repeat(n);
            format!("{around}<circle r='{r}'/>{}", "</g>".repeat(n))
        };
        let chain = |n: usize, r: &str| chain_of("10em", n, r);
        assert!(made(&chain(30, "1em")) > 1000);
        assert!(made(&chain_of("xx-large", 100, "1e6em")) > 1000);
        assert!(made("<svg viewBox='0 0 1e30 1e30' width='2' height='2'><circle r='50%'/></svg>") > 900);
        assert_eq!(counted(&chain(2, "1em")), (0, 0));
        // Those beside one another don't add up.
        assert_eq!(counted(&format!("{}<circle r='50%'/>", "<text font-size='10em'/>".repeat(300))), (0, 0));
        // Neither does a rule for other elements, and a part of a view box is of no font size.
        assert_eq!(counted(&format!("<style>.t{{font-size:10em}}</style>{}", chain_of("1em", 30, "1em"))), (0, 0));
        assert_eq!(counted(&chain(30, "50%")), (0, 0));
        // usvg reads the path of a clip path it keeps once.
        let half = "<path d='M0 0A1e30 1e30 0 0 0 2e30 0'/>";
        let clipped = |n: usize| {
            let shapes = "<rect width='2' height='2' clip-path='url(#c)'/>".repeat(n);
            counted(&format!("<clipPath id='c'><rect width='2' height='2'/>{half}</clipPath>{shapes}")).1
        };
        assert!(clipped(3) - clipped(1) < 10);
        // Each copy has the curves again, and so has a marker at each vertex between them.
        let copies = "<defs><circle id='c' r='1e30'/></defs><use href='#c'/><use href='#c'/>";
        assert_eq!(made(copies) / 2, made("<circle r='1e30'/>"));
        // Also what usvg reads nowhere else, of a size it is of around the copy.
        assert!(made("<metadata><circle id='c' r='1e30em'/></metadata><use href='#c'/>") > 1000);
        let marked = counted("<marker id='k'><rect/></marker><path d='M0 0A1e12 1e12 0 0 0 2e12 0' marker-mid='url(#k)'/>");
        assert!(marked.0 >= 74, "{marked:?}");
    }

    #[test]
    fn following_a_chain_of_links_counts() {
        // The stops of each of 1,000 gradients are looked for along all those after it.
        let chain: String = (0..1000).map(|i| format!("<linearGradient id='g{i}' href='#g{}'/>", i + 1)).collect();
        let filled: String = (0..1000).map(|i| format!("<rect width='2' height='2' fill='url(#g{i})'/>")).collect();
        let searched = searched(&format!("{chain}{filled}"));
        assert!(searched >= 1000 * 1001 / 2 / 16, "{searched}");
    }

    /// usvg asks for an image once when it keeps what it made of the resource holding it, and
    /// copies it with a pattern it copies.
    #[test]
    fn images_are_read_and_copied_with_what_holds_them() {
        let used = |name: &str, units: &str, prop: &str| {
            let image = "<image href='a.svg' width='2' height='2'/>";
            let resource = format!("<{name} id='r' width='4' height='4' {units}>{image}</{name}>");
            let uses = format!("<rect width='2' height='2' {prop}='url(#r)'/>").repeat(5);
            let mut images = measured(&format!("{resource}{uses}{image}{image}")).unwrap().into_images(Usage::ONCE);
            // The first time usvg asks for it stands for all it does with it in the resource.
            let first = images.ask("a.svg");
            assert_eq!((images.ask("a.svg"), images.ask("b.svg")), (Usage::ONCE, Usage::ONCE), "{name} {units}");
            first
        };
        assert_eq!(used("mask", "maskUnits='userSpaceOnUse'", "mask"), Usage { copies: 1, reads: 5 });
        assert_eq!(used("mask", "", "mask"), Usage::ONCE);
        assert_eq!(used("pattern", "patternUnits='userSpaceOnUse'", "fill"), Usage { copies: 1, reads: 5 });
        assert_eq!(used("pattern", "", "fill"), Usage { copies: 5, reads: 5 });

        // An image with both links is one image, which usvg asks for by its `href`.
        let both = "<mask id='r' maskUnits='userSpaceOnUse'><image xlink:href='b.svg' href='a.svg' width='2' height='2'/></mask>";
        let uses = "<rect width='2' height='2' mask='url(#r)'/>".repeat(5);
        let mut images = measured(&format!("{both}{uses}")).unwrap().into_images(Usage::ONCE);
        assert_eq!((images.ask("a.svg"), images.ask("b.svg")), (Usage { copies: 1, reads: 5 }, Usage::ONCE));

        // What an SVG image costs when it is itself copied and read again.
        let mut listed = Listed::default();
        listed.add("mask", 60_000, 50_000);
        let images = [("a.svg".into(), Usage { copies: 2, reads: 3 })].into();
        let reuse = Reuse { converted: 10, walked: 15, reread: 0, searched: 5, listed, images, outside: 0 };
        let shown = Usage { copies: 4, reads: 5 };
        let cost = reuse.cost(100, shown);
        assert_eq!((cost.elements, cost.converted, cost.walked, cost.searched), (0, 4 * 10 + 3 * 100, 5 * 15 + 4 * 100, 5));
        // Its masks are looked for among those of every other image: 300,000 of 200,000 are within
        // the limit, and twice as many aren't.
        assert_eq!(cost.listed.compared(), 300_000 * 200_000 / 4096);
        assert!(cost.conversions_within(None).is_ok());
        assert!(cost.add(cost).conversions_within(None).is_err());
        let mut images = reuse.into_images(shown);
        assert_eq!((images.ask("a.svg"), images.ask("b.svg")), (Usage { copies: 8, reads: 15 }, shown));
    }
}
