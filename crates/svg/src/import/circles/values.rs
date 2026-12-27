//! The long values usvg reads again for each element that takes them.
//!
//! usvg 0.48.1 keeps the values of an SVG as text, and reads the whole text of one each time it needs
//! it. A shape, a `<use>` and each piece of a text look for their paints, markers, opacities and
//! lengths in the elements around them (`parser/style.rs`, `parser/marker.rs`, `parser/text.rs`), so
//! one long value around many shapes is read for all of them. What an element gives itself, such as
//! its `transform`, `clip-path`, `mask` or `filter`, is read each time usvg converts the element. For
//! a length in `em` or `ex` it reads the `font-size` of every element around (`parser/units.rs`).

use std::collections::HashMap;

use usvg::roxmltree;

use super::searches::{Held, LOOKS, READ_BYTES};
use super::{DATA, FUNCTION_BYTES, SHARES, XNode, is_text, read_ns, rule_matches, svg_name};

/// The most bytes of a value that count with the element that takes it: the values of an ordinary
/// drawing are shorter, but for some transforms and long ids.
const SHORT: usize = 64;

/// What a byte read counts as, in [`SHARES`] of an element read.
const BYTE: u64 = SHARES / READ_BYTES;

/// How many lengths of an element may be in `em` or `ex` without going through the elements around it
/// for each counting too, and how many times a shape or a piece of a text counts as reading the
/// `font-size`s around it besides, when they are long.
const LENGTHS: u64 = 16;

/// The properties usvg looks for around an element, but for those [`super::copied_kind`] counts.
const PASSED: [&str; 15] = [
    "fill",
    "stroke",
    "marker-start",
    "marker-mid",
    "marker-end",
    "color",
    "fill-opacity",
    "stroke-opacity",
    "stroke-width",
    "stroke-miterlimit",
    "stroke-dashoffset",
    "paint-order",
    "letter-spacing",
    "word-spacing",
    "kerning",
];

/// The attributes and properties usvg reads of an element itself.
const OWN: [&str; 75] = [
    "transform",
    "gradientTransform",
    "patternTransform",
    "transform-origin",
    "opacity",
    "clip-path",
    "mask",
    "filter",
    "href",
    "x",
    "y",
    "width",
    "height",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "fx",
    "fy",
    "fr",
    "x1",
    "y1",
    "x2",
    "y2",
    "dx",
    "dy",
    "rotate",
    "textLength",
    "startOffset",
    "viewBox",
    "preserveAspectRatio",
    "refX",
    "refY",
    "markerWidth",
    "markerHeight",
    "orient",
    "offset",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "stdDeviation",
    "baseFrequency",
    "numOctaves",
    "order",
    "radius",
    "scale",
    "seed",
    "surfaceScale",
    "diffuseConstant",
    "specularConstant",
    "specularExponent",
    "azimuth",
    "elevation",
    "z",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "limitingConeAngle",
    "slope",
    "intercept",
    "amplitude",
    "exponent",
    "k1",
    "k2",
    "k3",
    "k4",
    "divisor",
    "bias",
    "targetX",
    "targetY",
    "requiredFeatures",
    "systemLanguage",
];

/// Those of [`OWN`] that usvg takes from a style sheet (`is_presentation` in `parser/svgtree/mod.rs`).
const STYLED: [&str; 11] = [
    "transform",
    "transform-origin",
    "opacity",
    "clip-path",
    "mask",
    "filter",
    "stop-color",
    "stop-opacity",
    "flood-color",
    "flood-opacity",
    "lighting-color",
];

/// What reading the long values of an element counts as, in [`SHARES`] of an element read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Reads {
    /// Of those it gives itself, each time usvg converts it.
    pub(super) own: u64,
    /// Of those it takes from around it, for a shape, a `<use>` or a piece of a text.
    pub(super) taken: u64,
    /// Of the functions in its `filter`, which count as made with it instead, but for an element of
    /// the document itself.
    pub(super) functions: u64,
}

impl Reads {
    /// The first two of them.
    pub(super) fn all(self) -> u64 {
        self.own.saturating_add(self.taken)
    }
}

/// The bytes of the long values of [`OWN`] that an element gives itself or takes from its parent.
#[derive(Clone, Copy, Default, PartialEq)]
struct Bytes {
    all: u64,
    /// Of the functions in its `filter`, which aren't in `all`.
    functions: u64,
    /// Of its `textLength`, which usvg reads for each run of text in it.
    length: u64,
}

impl Bytes {
    fn add(self, other: Bytes) -> Bytes {
        Bytes {
            all: self.all.saturating_add(other.all),
            functions: self.functions.saturating_add(other.functions),
            length: self.length.saturating_add(other.length),
        }
    }

    fn max(self, other: Bytes) -> Bytes {
        Bytes { all: self.all.max(other.all), functions: self.functions.max(other.functions), length: self.length.max(other.length) }
    }
}

/// The bytes of the long values of a property that usvg reads of every element around.
#[derive(Clone, Copy, Default, PartialEq)]
struct Chain {
    longest: u64,
    all: u64,
}

impl Chain {
    /// With a value of `bytes` bytes inside it, or a copy of the one around when `inherits`.
    fn with(self, bytes: u64, inherits: bool) -> Chain {
        let bytes = if inherits { bytes.max(self.longest) } else { bytes };
        Chain { longest: self.longest.max(bytes), all: self.all.saturating_add(bytes) }
    }

    fn max(self, other: Chain) -> Chain {
        Chain { longest: self.longest.max(other.longest), all: self.all.max(other.all) }
    }
}

/// What an element may take from itself and those around it.
#[derive(Clone, Copy, Default, PartialEq)]
struct Taken {
    /// The bytes of the longest value of each of [`PASSED`], of the long ones.
    passed: [u64; PASSED.len()],
    fonts: Chain,
    /// The lines of a text and how far its pieces are shifted.
    texts: Chain,
    /// The most lengths in `em` or `ex` in the dashes.
    dashes: u64,
    /// How many elements around shift the text.
    shifts: u64,
}

impl Taken {
    /// What is inside an element that takes this from around it and gives `given`.
    fn with(mut self, given: &Given) -> Taken {
        for (all, own) in self.passed.iter_mut().zip(given.passed) {
            *all = (*all).max(own);
        }
        Taken {
            passed: self.passed,
            fonts: self.fonts.with(given.font, given.inherits_font),
            texts: self.texts.with(given.text, given.inherits_text),
            dashes: self.dashes.max(given.dashes),
            shifts: self.shifts.saturating_add(given.shifts),
        }
    }

    /// The most of each, for an element shown in both.
    fn max(mut self, other: &Taken) -> Taken {
        for (all, own) in self.passed.iter_mut().zip(other.passed) {
            *all = (*all).max(own);
        }
        Taken {
            passed: self.passed,
            fonts: self.fonts.max(other.fonts),
            texts: self.texts.max(other.texts),
            dashes: self.dashes.max(other.dashes),
            shifts: self.shifts.max(other.shifts),
        }
    }

    /// What `lengths` lengths count as inside `depth` elements: for each in `em` or `ex` usvg goes
    /// through all those around it and reads their `font-size`.
    fn lengths(&self, lengths: u64, depth: u64) -> u64 {
        let fonts = self.fonts.all.saturating_mul(BYTE).saturating_mul(lengths);
        let walks = if lengths > LENGTHS { lengths.saturating_mul(depth).saturating_mul(SHARES / LOOKS) } else { 0 };
        fonts.saturating_add(walks)
    }
}

/// What an element or a rule gives itself.
#[derive(Clone, Copy, Default, PartialEq)]
struct Given {
    passed: [u64; PASSED.len()],
    font: u64,
    inherits_font: bool,
    text: u64,
    inherits_text: bool,
    dashes: u64,
    shifts: u64,
    bytes: Bytes,
    /// At most how many lengths in `em` or `ex` those have.
    lengths: u64,
    /// `inherit` was given for one of [`OWN`]: usvg copies the value of the parent.
    inherits: bool,
}

impl Given {
    fn add(&mut self, name: &str, value: &str) {
        let bytes = long(value);
        let inherits = value == "inherit";
        if let Some(at) = PASSED.iter().position(|passed| *passed == name) {
            if let Some(most) = self.passed.get_mut(at) {
                *most = (*most).max(bytes);
            }
        } else if OWN.contains(&name) {
            let functions = if name == "filter" && bytes > 0 { value.matches('(').count() * FUNCTION_BYTES } else { 0 };
            let functions = bytes.min(functions as u64);
            let length = if name == "textLength" { bytes } else { 0 };
            self.bytes = self.bytes.add(Bytes { all: bytes - functions, functions, length });
            self.inherits |= inherits;
            if name != "href" {
                self.lengths = self.lengths.saturating_add(relative(value));
            }
        } else {
            match name {
                "marker" => {
                    for (most, _) in self.passed.iter_mut().zip(PASSED).filter(|(_, name)| name.starts_with("marker-")) {
                        *most = (*most).max(bytes);
                    }
                }
                "font-size" => {
                    self.font = self.font.max(bytes);
                    self.inherits_font |= inherits;
                }
                "font" => self.font = self.font.max(svgtypes::FontShorthand::from_str(value).map_or(0, |font| long(font.font_size))),
                "stroke-dasharray" => self.dashes = self.dashes.max(relative(value)),
                "text-decoration" | "baseline-shift" => {
                    self.text = self.text.saturating_add(bytes);
                    self.inherits_text |= inherits;
                    self.shifts = self.shifts.max(u64::from(name == "baseline-shift"));
                }
                _ => {}
            }
        }
    }

    /// Adds what `rule` gives.
    fn add_rule(&mut self, rule: &simplecss::Rule) {
        rule.declarations.iter().for_each(|d| self.add(d.name, d.value));
    }

    /// What `n` gives itself, and what those of `rules` that match it give.
    fn of(n: XNode, rules: &[&simplecss::Rule]) -> Given {
        let mut given = Given::default();
        let is_image = matches!(svg_name(n), Some("image" | "feImage"));
        // usvg reads the first `style` of any namespace.
        if let Some(style) = n.attribute("style") {
            simplecss::DeclarationTokenizer::from(style).for_each(|d| given.add(d.name, d.value));
        }
        for a in n.attributes().filter(|a| read_ns(a.namespace()) && a.name() != "style") {
            match a.name() {
                // The links of images are counted with the images, but not those to elements.
                "href" if is_image && !a.value().starts_with('#') => {}
                name if DATA.contains(&name) => {}
                name => given.add(name, a.value()),
            }
        }
        rules.iter().filter(|rule| rule_matches(rule, n)).for_each(|rule| given.add_rule(rule));
        given
    }

    /// Does it give what many elements inside may read again, or lengths that take long to read, or
    /// take a value of its parent, which may be long?
    fn is_long(&self) -> bool {
        let passes = self.passed != [0; PASSED.len()] || self.font > 0 || self.text > 0;
        passes || self.inherits || self.dashes > LENGTHS || self.lengths > LENGTHS
    }
}

/// The bytes of `value` when it is long, and otherwise 0.
pub(super) fn long(value: &str) -> u64 {
    if value.len() > SHORT { value.len() as u64 } else { 0 }
}

/// At most how many lengths of the list `value` are of a font size.
fn relative(value: &str) -> u64 {
    value.as_bytes().windows(2).filter(|unit| matches!(**unit, [b'e', b'm' | b'x'])).count() as u64
}

/// May the values `n` gives count for more than the element, in an SVG without a resource or a copy?
pub(super) fn is_long(n: XNode) -> bool {
    n.attributes().any(|a| a.value().len() > SHORT / 2 || a.value().contains("inherit")) && Given::of(n, &[]).is_long()
}

/// May those of `rule`? It can give one value to many elements, each of which usvg reads it for.
pub(super) fn is_long_rule(rule: &simplecss::Rule) -> bool {
    let mut given = Given::default();
    given.add_rule(rule);
    given.is_long() || rule.declarations.iter().any(|d| STYLED.contains(&d.name) && long(d.value) > 0)
}

/// What is around an element.
#[derive(Clone, Copy, Default)]
struct Around {
    /// The [`Taken`] by index.
    taken: usize,
    /// Those of its parent.
    bytes: Bytes,
    /// How many elements are around it.
    depth: u64,
}

/// What reading the long values of each of the elements `held` counts as, of those with any. An
/// element that `<use>`s show counts as it does where the most is around it. Each is read once.
pub(super) fn reads(held: &Held, rules: &[simplecss::Rule]) -> HashMap<roxmltree::NodeId, Reads> {
    let gives = |rule: &&simplecss::Rule| {
        let mut given = Given::default();
        given.add_rule(rule);
        given != Given::default()
    };
    let rules: Vec<&simplecss::Rule> = rules.iter().filter(gives).collect();
    // Most elements take the same as the one around them.
    let mut all = vec![Taken::default()];
    let mut around = vec![Around::default(); held.elements.len()];
    let mut found: HashMap<roxmltree::NodeId, Reads> = HashMap::new();
    for at in &held.order {
        let (Some(n), Some(outer)) = (held.elements.get(*at), around.get(*at).copied()) else { continue };
        let given = Given::of(*n, &rules);
        let Some(before) = all.get(outer.taken).copied() else { continue };
        let taken = before.with(&given);
        let bytes = given.bytes.add(if given.inherits { outer.bytes } else { Bytes::default() });
        let mut inside = Around { taken: outer.taken, bytes, depth: outer.depth + 1 };
        if taken != before {
            inside.taken = all.len();
            all.push(taken);
        }
        let passed = taken.passed.into_iter().fold(0, u64::saturating_add);
        let in_text = svg_name(*n).is_some_and(is_text);
        let (texts, shifts) = if in_text { (taken.texts.all.saturating_add(bytes.length), taken.shifts) } else { (0, 0) };
        let fonts = taken.fonts.all.saturating_mul(LENGTHS);
        let lengths = taken.lengths(taken.dashes.saturating_add(shifts), inside.depth);
        let read = Reads {
            own: bytes.all.saturating_mul(BYTE).saturating_add(taken.lengths(given.lengths, inside.depth)),
            taken: passed.saturating_add(texts).saturating_add(fonts).saturating_mul(BYTE).saturating_add(lengths),
            functions: bytes.functions.saturating_mul(BYTE),
        };
        if read != Reads::default() {
            let most = found.entry(n.id()).or_default();
            *most = Reads { own: most.own.max(read.own), taken: most.taken.max(read.taken), functions: most.functions.max(read.functions) };
        }
        for to in held.to.get(*at).into_iter().flatten() {
            let Some(other) = around.get_mut(*to) else { continue };
            if other.taken != inside.taken
                && let (Some(a), Some(b)) = (all.get(other.taken).copied(), all.get(inside.taken))
            {
                let most = a.max(b);
                if most == *b {
                    other.taken = inside.taken;
                } else if most != a {
                    other.taken = all.len();
                    all.push(most);
                }
            }
            other.bytes = other.bytes.max(inside.bytes);
            other.depth = other.depth.max(inside.depth);
        }
    }
    found
}
