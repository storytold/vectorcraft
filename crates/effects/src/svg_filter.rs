//! Effect › SVG Filters (`svg.filter`): an SVG `<filter>` element applied as a live raster effect.
//! The filter runs on the object's pixels as SVG 1.1 describes it
//! (<https://www.w3.org/TR/SVG11/filters.html>), drawn by resvg. Its lengths are in points times
//! the effect's `scale`, its user space starts at the effect's `origin`, its axes point as the effect's `axes` say (a turned or
//! skewed user space), its object bounding box is the box of the drawn pixels, and it runs at the
//! Document Raster Effects resolution when the view shows the object at a finer one.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use craft_geom::{Affine, Point, Rect, Vec2};
use craft_svg::tree::draw::{resvg, tiny_skia};
use craft_svg::tree::usvg;
use serde_json::Value;
use usvg::roxmltree;
use vectorcraft_doc::SvgFilter;

use crate::dataurl::{is_raster_data_url, without_breaks};
use crate::pixel::PixelSpace;
use crate::util::{num, text};

pub mod defaults;
pub mod pictures;
#[cfg(test)]
mod tests;

/// Effect › SVG Filters' effect id.
pub const SVG_FILTER: &str = "svg.filter";

/// Most primitives a filter holds.
pub const MAX_PRIMITIVES: usize = 64;

/// Most octaves an `feTurbulence` adds up.
pub const MAX_OCTAVES: f64 = 10.0;

/// The largest `feConvolveMatrix` kernel, in cells along a side.
pub const MAX_KERNEL: f64 = 9.0;

/// Longest filter name, in characters.
pub const MAX_NAME: usize = 255;

/// The largest `feMorphology` radius, in user units.
pub const MAX_RADIUS: f64 = 100.0;

/// The largest `stdDeviation` of a blur or a drop shadow, in user units.
pub const MAX_STD_DEVIATION: f64 = 500.0;

/// The largest `kernelUnitLength` of a convolution or a lighting primitive, in user units.
pub const MAX_KERNEL_UNIT: f64 = 100.0;

/// The most pixels of the raster a filter runs on that an `feMorphology` radius or a
/// `kernelUnitLength` may span, and that a `stdDeviation` may span: past them the filter runs on
/// coarser pixels, whatever the effect's `scale`.
const MAX_WINDOW_PX: f64 = 32.0;
const MAX_BLUR_PX: f64 = 512.0;

/// `v` as an SVG number list, `None` when it isn't one.
fn numbers(v: &str) -> Option<Vec<f64>> {
    svgtypes::NumberListParser::from(v).collect::<Result<Vec<f64>, _>>().ok()
}

/// Filter `xml` as it is drawn and written ([`rebuilt`]) when it passes [`check`], `None` when it
/// doesn't. Remembered for the filters seen last, so drawing does not check a filter again each time.
fn checked(xml: &str) -> Option<Arc<str>> {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<Seen>> = std::sync::OnceLock::new();
    remembered(&SEEN, xml, |xml| checked_form(xml).ok().map(|(_, form)| Arc::from(form)))
}

/// The results [`remembered`] keeps: the hash's seed, the results by key, and their size in bytes.
type Seen = (std::collections::hash_map::RandomState, std::collections::HashMap<(u64, usize), Option<Arc<str>>>, usize);

/// `make(xml)`, remembered in `seen` for the filters seen last.
fn remembered(
    seen: &'static std::sync::OnceLock<std::sync::Mutex<Seen>>,
    xml: &str,
    make: impl FnOnce(&str) -> Option<Arc<str>>,
) -> Option<Arc<str>> {
    use std::hash::BuildHasher;
    let seen = seen.get_or_init(Default::default);
    // Keyed by a hash that a file can't aim at (randomly seeded) and the length.
    let key = seen.lock().ok().map(|s| (s.0.hash_one(xml), xml.len()));
    if let Some(hit) = key.and_then(|k| seen.lock().ok().and_then(|s| s.1.get(&k).cloned())) {
        return hit;
    }
    let form = make(xml);
    if let (Some(k), Ok(mut s)) = (key, seen.lock())
        && !s.1.contains_key(&k)
    {
        let size = |f: &Option<Arc<str>>| f.as_ref().map_or(0, |f| f.len()) + 64;
        // One result makes room for another, so a document with many filters keeps most of them.
        while s.1.len() >= MAX_CHECKED || s.2 + size(&form) > MAX_CHECKED_BYTES {
            let Some(old) = s.1.keys().next().copied() else { break };
            let freed = s.1.remove(&old).map_or(0, |f| size(&f));
            s.2 = s.2.saturating_sub(freed);
        }
        s.2 += size(&form);
        s.1.insert(k, form.clone());
    }
    form
}

/// The most results [`remembered`] keeps in one place, and the most bytes of filters it keeps there.
const MAX_CHECKED: usize = 65_536;
const MAX_CHECKED_BYTES: usize = 32 << 20;

/// The most pixels an image of a filter (`feImage`) may have, by its header, and the most all the
/// images of one filter may have together.
pub const MAX_IMAGE_PIXELS: u64 = 4096 * 4096;

/// The most `<filter>` elements of one SVG file that Import SVG Filter reads ([`filters_of`]);
/// the others are left out.
pub const MAX_FILTERS_READ: usize = 256;

/// The attributes a filter keeps when it is drawn and written ([`rebuilt`]): the filter's region
/// and units, and its primitives' own attributes.
const FILTER_ATTRIBUTES: &[&str] = &[
    "id",
    "x",
    "y",
    "width",
    "height",
    "filterUnits",
    "primitiveUnits",
    "color-interpolation-filters",
    "in",
    "in2",
    "result",
    "mode",
    "type",
    "values",
    "operator",
    "k1",
    "k2",
    "k3",
    "k4",
    "order",
    "kernelMatrix",
    "divisor",
    "bias",
    "targetX",
    "targetY",
    "edgeMode",
    "kernelUnitLength",
    "preserveAlpha",
    "surfaceScale",
    "diffuseConstant",
    "specularConstant",
    "specularExponent",
    "lighting-color",
    "scale",
    "xChannelSelector",
    "yChannelSelector",
    "dx",
    "dy",
    "stdDeviation",
    "flood-color",
    "flood-opacity",
    "preserveAspectRatio",
    "radius",
    "baseFrequency",
    "numOctaves",
    "seed",
    "stitchTiles",
    "tableValues",
    "slope",
    "intercept",
    "amplitude",
    "exponent",
    "offset",
    "azimuth",
    "elevation",
    "z",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "limitingConeAngle",
    "href",
    "color",
];

/// The style properties a filter keeps from a `style` attribute, written as attributes.
const STYLE_PROPERTIES: [&str; 5] = ["color", "color-interpolation-filters", "flood-color", "flood-opacity", "lighting-color"];

/// The `image-rendering` values a filter keeps.
const IMAGE_RENDERING: [&str; 7] = ["auto", "optimizeQuality", "optimizeSpeed", "smooth", "high-quality", "crisp-edges", "pixelated"];

/// The value of attribute `a` as a rebuilt filter holds it: a link without tabs and line breaks.
fn rebuilt_value(a: roxmltree::Attribute) -> String {
    if a.name() == "href" { without_breaks(a.value()) } else { a.value().to_string() }
}

/// `v` written as an XML attribute value.
fn escaped(v: &str) -> String {
    v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Filter element `f` (checked) rebuilt from what it holds that a filter draws with: its filter
/// elements other than `desc` and `title`, without text, comments or processing instructions, and
/// on each of them only the attributes in [`FILTER_ATTRIBUTES`] (with no prefix, from no namespace
/// or the SVG namespace, and `href` from XLink too) and the [`STYLE_PROPERTIES`] of its `style`.
fn rebuilt(f: roxmltree::Node) -> String {
    let mut out = String::new();
    write_rebuilt(f, &mut out);
    out
}

fn write_rebuilt(n: roxmltree::Node, out: &mut String) {
    let name = n.tag_name().name();
    let mut attrs: Vec<(&str, String)> = vec![];
    let mut taken = HashSet::new();
    // An attribute without a prefix comes first, as usvg takes it.
    for ns in [None, Some(SVG_NS), Some(XLINK_NS)] {
        for a in n.attributes().filter(|a| a.namespace() == ns && (ns != Some(XLINK_NS) || a.name() == "href")) {
            if FILTER_ATTRIBUTES.contains(&a.name()) && taken.insert(a.name()) {
                attrs.push((a.name(), rebuilt_value(a)));
            }
        }
    }
    // Style declarations win over attributes.
    let style = n.attributes().find(|a| a.name() == "style" && matches!(a.namespace(), None | Some(SVG_NS))).map(|a| a.value()).unwrap_or_default();
    for (k, v) in style.split(';').filter_map(|d| d.split_once(':')) {
        let v = v.trim().trim_end_matches("!important").trim();
        if let Some(&k) = STYLE_PROPERTIES.iter().find(|p| p.eq_ignore_ascii_case(k.trim()))
            && !v.to_ascii_lowercase().contains("url(")
        {
            attrs.retain(|(name, _)| *name != k);
            attrs.push((k, v.to_string()));
        }
    }
    // `image-rendering`, from its attribute or its style declaration, as a style declaration (usvg
    // reads `pixelated` and `crisp-edges` only there), and only as one of its keywords.
    let rendering = style
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("image-rendering"))
        .map(|(_, v)| v.trim().trim_end_matches("!important").trim())
        .next_back()
        .or_else(|| n.attributes().find(|a| a.name() == "image-rendering" && matches!(a.namespace(), None | Some(SVG_NS))).map(|a| a.value().trim()))
        .and_then(|v| IMAGE_RENDERING.iter().find(|k| k.eq_ignore_ascii_case(v)));
    out.push('<');
    out.push_str(name);
    for (k, v) in &attrs {
        out.push_str(&format!(" {k}=\"{}\"", escaped(v)));
    }
    if let Some(v) = rendering {
        out.push_str(&format!(" style=\"image-rendering:{v}\""));
    }
    let children: Vec<roxmltree::Node> = n
        .children()
        .filter(|c| c.is_element() && c.tag_name().namespace() == Some(SVG_NS) && !matches!(c.tag_name().name(), "desc" | "title"))
        .filter(|c| FILTER_ELEMENTS.contains(&c.tag_name().name()))
        .collect();
    if children.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for c in children {
        write_rebuilt(c, out);
    }
    out.push_str(&format!("</{name}>"));
}

/// The elements that usvg reads as the primitives of a filter. It skips any other child of a `<filter>`.
pub const PRIMITIVES: [&str; 17] = [
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDropShadow",
    "feFlood",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMorphology",
    "feOffset",
    "feSpecularLighting",
    "feTile",
    "feTurbulence",
];

/// The `feBlend` modes of SVG 1.1, and the ones resvg also draws that SVG 1.1 lacks.
const SVG11_BLEND_MODES: [&str; 5] = ["normal", "multiply", "screen", "darken", "lighten"];
const LATER_BLEND_MODES: [&str; 11] =
    ["overlay", "color-dodge", "color-burn", "hard-light", "soft-light", "difference", "exclusion", "hue", "saturation", "color", "luminosity"];

/// The `feComposite` operators of SVG 1.1.
const SVG11_OPERATORS: [&str; 6] = ["over", "in", "out", "atop", "xor", "arithmetic"];

/// The longest id SVG output gives a filter it writes: a unique-id prefix of up to 13 characters,
/// `filter-` and a counter of up to 20 digits, with room to spare.
const WRITTEN_ID_ROOM: usize = 64;

/// The longest text `{}` writes for a finite `f64`: a sign, `0.`, 307 zeros and 17 digits, as for
/// `-f64::MIN_POSITIVE`.
const MAX_NUMBER_TEXT: usize = 327;

/// The most the four region attributes written into a filter ([`SvgFilterFx::written_xml`]) add to
/// it: each of `x`, `y`, `width` and `height` as ` height="…"` with the longest number.
const REGION_ROOM: usize = 4 * (" height=\"\"".len() + MAX_NUMBER_TEXT);

/// The longest form SVG output writes ([`svg11`]), without its pictures: room is left within
/// [`SvgFilter::MAX_XML`], the longest filter SVG import reads, for the id written into it. Measured with
/// [`written_len`].
const MAX_WRITTEN_XML: usize = SvgFilter::MAX_XML - WRITTEN_ID_ROOM;

/// Can SVG output write `xml` with `room` more bytes in a form that import reads back
/// ([`MAX_WRITTEN_XML`], [`SvgFilter::MAX_PICTURES`])?
fn is_short_enough_written(xml: &str, room: usize) -> bool {
    let pictures = SvgFilter::pictures(xml);
    written_len(xml).saturating_sub(pictures) + room <= MAX_WRITTEN_XML && pictures <= SvgFilter::MAX_PICTURES
}

/// How long `s` is as SVG output can write it and import reads it back: SVG output with the Latin-1
/// encoding writes each character past U+00FF as `&#x…;`, which import keeps as text, so the
/// longer of the two lengths is counted for each such character.
fn written_len(s: &str) -> usize {
    // `&#x`, one hex digit per four significant bits, and `;`.
    let reference = |c: u32| 4 + ((u32::BITS - c.leading_zeros()) as usize).div_ceil(4);
    s.chars().map(|c| if u32::from(c) < 0x100 { c.len_utf8() } else { reference(u32::from(c)) }).sum()
}

/// Filter `xml` (a rebuilt one, [`rebuilt`]) as SVG 1.1 output writes it, in the form an SVG 1.1
/// viewer draws as resvg draws `xml`:
/// - `feImage`'s `href` as `xlink:href`;
/// - each `feDropShadow` (from Filter Effects Module Level 1,
///   <https://www.w3.org/TR/filter-effects-1/#feDropShadowElement>) as the SVG 1.1 primitives that
///   page gives as its equivalent: its input blurred by its `stdDeviation`, offset by its `dx` and
///   `dy` (2, 2 and 2 when absent), a flood of its `flood-color` and `flood-opacity` composited
///   `in` that, and a merge of the result over the input. The merge keeps its `result` and its
///   subregion, and the results it adds take names no other primitive of the filter uses;
/// - an `feComposite` operator SVG 1.1 lacks (`lighter`) and an `feBlend` mode resvg doesn't read
///   left out, so the default that resvg draws (`over`, `normal`) applies;
/// - colors in forms SVG 1.1 lacks (`rgba()`, `hsl()`, `transparent`, `#rgba` and the like) as
///   `#rrggbb`, with a flood color's alpha multiplied into `flood-opacity` and a lighting color's
///   alpha dropped, as resvg draws them, and `flood-opacity` as a number;
/// - `image-rendering` as `optimizeSpeed` for `pixelated` and `crisp-edges`, and as
///   `optimizeQuality` for `auto`, `smooth` and `high-quality`;
/// - `edgeMode` only on `feConvolveMatrix`, the one SVG 1.1 primitive that has it;
/// - each `in` and `in2` (also of `feMergeNode`) naming the primitive usvg reads: a result name
///   only usvg gives (`result<n>` for a primitive without a `result`) as that primitive's written
///   result, a name no earlier primitive has as the previous primitive's result (`SourceGraphic`
///   for the first), and `BackgroundImage`, `BackgroundAlpha`, `FillPaint` and `StrokePaint`,
///   which usvg draws as `SourceGraphic`, as `SourceGraphic`.
///
/// `None` when SVG 1.1 can't hold the filter: an `feBlend` mode SVG 1.1 lacks (`overlay` and the
/// others in [`LATER_BLEND_MODES`]); an `feDropShadow` whose `flood-color` isn't a color, such as
/// `currentColor` (resvg draws it black), or that reads a result whose subregion may not be the
/// filter's region ([`uncut_results`]: the primitives written for it would not all be cut there);
/// more than [`MAX_PRIMITIVES`] primitives once the shadows are expanded; or a form too long for
/// import ([`is_short_enough_written`]). SVG output then leaves the filter out like other pixel
/// effects, and exports that turn such effects into images draw the object as an image.
fn svg11(xml: &str) -> Option<String> {
    use std::collections::HashSet;
    let (wrapped, _) = wrap(xml);
    let doc = roxmltree::Document::parse(&wrapped).ok()?;
    let f = filter_element(&doc).ok()?;
    let primitives = primitives_of(f);
    let is_shadow = |n: &roxmltree::Node| n.tag_name().name() == "feDropShadow";
    let shadows = primitives.iter().filter(|n| is_shadow(n)).count();
    if primitives.len() + 4 * shadows > MAX_PRIMITIVES
        || primitives.iter().any(|n| is_shadow(n) && n.attribute("flood-color").is_some_and(|c| color(c).is_none()))
    {
        return None;
    }
    // Every name an input or a result uses, so the added results take others.
    let taken: HashSet<String> =
        f.descendants().flat_map(|n| ["result", "in", "in2"].into_iter().filter_map(move |a| n.attribute(a))).map(str::to_string).collect();
    let named = |n: &roxmltree::Node| n.attribute("result").filter(|r| !r.trim().is_empty()).map(str::to_string);
    let mut names = Names { taken, written: primitives.iter().map(named).collect() };
    let drawn = results_of(&primitives);
    let uncut = uncut_results(&primitives, &drawn);
    let reads_cut =
        |(i, n): (usize, &roxmltree::Node)| is_shadow(n) && read_by(&drawn, i, n.attribute("in")).is_some_and(|j| uncut.get(j) != Some(&true));
    if primitives.iter().enumerate().any(reads_cut) {
        return None;
    }
    // Each input written as the primitive it reads when drawn: a result only usvg names (or one
    // with no name) as that primitive's written result, an unknown result as the previous
    // primitive's (`SourceGraphic` for the first), and an input usvg draws as `SourceGraphic` as
    // that. A shadow names its input twice (the blur and the merge), so an implicit one is named.
    let mut inputs = Inputs::new();
    let mut shadow_inputs: Vec<Option<String>> = vec![None; primitives.len()];
    for (i, p) in primitives.iter().enumerate() {
        let previous = |names: &mut Names| i.checked_sub(1).map_or_else(|| "SourceGraphic".to_string(), |j| names.of(j));
        let resolve = |v: &str, names: &mut Names| match v {
            "SourceGraphic" | "SourceAlpha" => v.to_string(),
            "BackgroundImage" | "BackgroundAlpha" | "FillPaint" | "StrokePaint" => "SourceGraphic".to_string(),
            _ => match (0..i).rev().find(|&j| drawn.get(j).is_some_and(|d| d == v)) {
                Some(j) if !v.trim().is_empty() && primitives.get(j).and_then(|q| q.attribute("result")) == Some(v) => v.to_string(),
                Some(j) => names.of(j),
                None => previous(names),
            },
        };
        let mut elements = vec![*p];
        if p.tag_name().name() == "feMerge" {
            elements.extend(p.children().filter(|c| c.is_element() && c.tag_name().name() == "feMergeNode"));
        }
        for e in elements {
            for a in ["in", "in2"] {
                if let Some(v) = e.attribute(a) {
                    let r = resolve(v, &mut names);
                    inputs.insert((e.id(), a), r);
                }
            }
        }
        if is_shadow(p) {
            shadow_inputs[i] = Some(match p.attribute("in") {
                Some(v) => resolve(v, &mut names),
                None => previous(&mut names),
            });
        }
    }
    let mut out = format!("<filter{}", svg11_attributes(f, None, &inputs)?);
    let children: Vec<roxmltree::Node> = f.children().filter(roxmltree::Node::is_element).collect();
    if children.is_empty() {
        out.push_str("/>");
    } else {
        out.push('>');
        let mut i = 0;
        for c in children {
            if !PRIMITIVES.contains(&c.tag_name().name()) {
                write_svg11(c, None, &inputs, &mut out)?;
                continue;
            }
            let result = names.written.get(i).cloned().flatten();
            match shadow_inputs.get(i).cloned().flatten() {
                Some(input) => {
                    let added = (names.fresh(), names.fresh());
                    write_drop_shadow(c, &input, result.as_deref(), added, &mut out);
                }
                // A result that differs from the element's own is one added for a later reference.
                None => write_svg11(c, result.as_deref().filter(|r| Some(*r) != c.attribute("result")), &inputs, &mut out)?,
            }
            i += 1;
        }
        out.push_str("</filter>");
    }
    is_short_enough_written(&out, 0).then_some(out)
}

/// The primitives of filter `f`, in order. usvg skips any other element in it.
fn primitives_of<'a, 'i>(f: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
    f.children().filter(|c| c.is_element() && PRIMITIVES.contains(&c.tag_name().name())).collect()
}

/// Does the `width` or `height` of primitive `n` give it a subregion without a size? Its result is
/// then clear, and the primitives after it still run. `false` when that takes more than the
/// attributes to tell, such as the size of the filter's region.
fn without_size(n: roxmltree::Node) -> bool {
    let length = |k: &str| n.attribute(k).filter(|v| !v.contains(char::is_whitespace)).map(|v| region_length(Some(v), 1.0, true));
    let none = |(from, size)| match (length(from), length(size)) {
        (Some(Length::User(from)), Some(Length::User(size))) => !spans(from, size),
        // A percentage and a number can't be compared here.
        (_, Some(Length::User(size) | Length::Box(size))) => !spans(0.0, size),
        (_, None) => false,
    };
    [("x", "width"), ("y", "height")].into_iter().any(none)
}

/// The result names usvg gives `primitives`: their own, or `result<n>` generated in order.
fn results_of(primitives: &[roxmltree::Node]) -> Vec<String> {
    let mut drawn: Vec<String> = Vec::with_capacity(primitives.len());
    let (mut own, mut next) = (std::collections::HashSet::new(), 1usize);
    for p in primitives {
        match p.attribute("result") {
            Some(r) => {
                own.insert(r.to_string());
                next += 1;
                drawn.push(r.to_string());
            }
            None => loop {
                let name = format!("result{next}");
                next += 1;
                if !own.contains(&name) {
                    drawn.push(name);
                    break;
                }
            },
        }
    }
    drawn
}

/// Whether every primitive preserves transparency, as one without a size ([`without_size`]) does.
/// Inputs read the source or earlier results, with unknown names reading the previous result or the
/// source on the first primitive.
fn needs_input(f: roxmltree::Node) -> bool {
    let keeps = |p: &roxmltree::Node| without_size(*p) || vectorcraft_doc::appearance::INPUT_PRIMITIVES.contains(&p.tag_name().name());
    primitives_of(f).iter().all(keeps)
}

/// Which of `primitives`, whose results are named `results` ([`results_of`]), have no `x`, `y`,
/// `width` or `height` and take the filter's region for their subregion: those that read the source
/// or nothing, an `feTile`, and those that read the result of such a one.
fn uncut_results(primitives: &[roxmltree::Node], results: &[String]) -> Vec<bool> {
    let mut uncut: Vec<bool> = Vec::with_capacity(primitives.len());
    for (i, n) in primitives.iter().enumerate() {
        let own = ["x", "y", "width", "height"].iter().any(|a| n.has_attribute(*a));
        let inputs = inputs_of(*n);
        let whole = |input: &Option<&str>| read_by(results, i, *input).is_none_or(|j| uncut.get(j) == Some(&true));
        let uncut_one = !own && (inputs.is_empty() || n.tag_name().name() == "feTile" || inputs.iter().any(whole));
        uncut.push(uncut_one);
    }
    uncut
}

/// What primitive `n` reads: its `in`, its `in` and `in2`, or the `in` of each `feMergeNode`, `None`
/// for one without a name; empty for a primitive that reads nothing.
fn inputs_of<'a>(n: roxmltree::Node<'a, '_>) -> Vec<Option<&'a str>> {
    match n.tag_name().name() {
        "feFlood" | "feImage" | "feTurbulence" => vec![],
        "feMerge" => n.children().filter(|c| c.tag_name().name() == "feMergeNode").map(|c| c.attribute("in")).collect(),
        "feBlend" | "feComposite" | "feDisplacementMap" => vec![n.attribute("in"), n.attribute("in2")],
        _ => vec![n.attribute("in")],
    }
}

/// The primitive whose result primitive `i` reads as `input` (its `in`, for one), by index among the
/// `results` of all ([`results_of`]): the one before it without a name or with an unknown one, and
/// `None` for the source.
fn read_by(results: &[String], i: usize, input: Option<&str>) -> Option<usize> {
    match input {
        Some("SourceGraphic" | "SourceAlpha" | "BackgroundImage" | "BackgroundAlpha" | "FillPaint" | "StrokePaint") => None,
        v => v.and_then(|v| results.get(..i)?.iter().rposition(|r| r == v)).or(i.checked_sub(1)),
    }
}

/// The `stdDeviation` of blur or shadow `n` along x and y, as usvg reads it. Without one it is 2 for
/// a shadow and 0 for a blur. One number is for both axes, a negative one is zero, and so are both
/// for a list of more than two. `None` for other primitives.
fn deviations(n: roxmltree::Node) -> Option<(f64, f64)> {
    let default = match n.tag_name().name() {
        "feDropShadow" => 2.0,
        "feGaussianBlur" => 0.0,
        _ => return None,
    };
    let Some(value) = n.attribute("stdDeviation") else { return Some((default, default)) };
    let (x, y) = match numbers(value)?[..] {
        [both] => (both, both),
        [x, y] => (x, y),
        _ => (0.0, 0.0),
    };
    Some((x.max(0.0), y.max(0.0)))
}

/// Is primitive `n` an `feGaussianBlur` or `feDropShadow` with a `stdDeviation` other than zero?
fn blurs(n: roxmltree::Node) -> bool {
    deviations(n).is_some_and(|(x, y)| x > 0.0 || y > 0.0)
}

/// Does a blur reach the result of filter `f`: is a primitive that blurs ([`blurs`]) its last one, or one
/// that the last reads, also through others? The result of a primitive without a size ([`without_size`])
/// is clear and holds no blur.
fn blurs_result(f: roxmltree::Node) -> bool {
    let primitives = primitives_of(f);
    let results = results_of(&primitives);
    let mut reached = vec![false; primitives.len()];
    if let Some(last) = reached.last_mut() {
        *last = true;
    }
    for (i, p) in primitives.iter().enumerate().rev() {
        if reached.get(i) != Some(&true) || without_size(*p) {
            continue;
        }
        if blurs(*p) {
            return true;
        }
        for from in inputs_of(*p).into_iter().filter_map(|input| read_by(&results, i, input)) {
            if let Some(r) = reached.get_mut(from) {
                *r = true;
            }
        }
    }
    false
}

/// Does filter `f` draw the same whichever way the pixels it runs on are turned against its user
/// space? It does when no primitive has a subregion of its own and each one works pixel by pixel, or
/// moves the object itself or blurs it evenly. resvg cuts the results to the upright box around a
/// turned region, so a result that is moved or blurred again, such as the blurred object that an
/// `feDropShadow` moves, could bring in what the region cuts off.
fn runs_any_way(f: roxmltree::Node) -> bool {
    let primitives = primitives_of(f);
    let results = results_of(&primitives);
    primitives.iter().enumerate().all(|(i, n)| {
        let own = ["x", "y", "width", "height"].iter().any(|a| n.has_attribute(*a));
        let reads_object = || inputs_of(*n).into_iter().all(|input| read_by(&results, i, input).is_none());
        let even = || deviations(*n).is_some_and(|(x, y)| x == y);
        // Without a `dx` or a `dy` a shadow moves by 2.
        let stays = || ["dx", "dy"].iter().all(|k| n.attribute(*k).and_then(numbers).is_some_and(|v| matches!(v[..], [d] if d == 0.0)));
        let turns = match n.tag_name().name() {
            "feBlend" | "feColorMatrix" | "feComponentTransfer" | "feComposite" | "feFlood" | "feMerge" => true,
            "feOffset" => reads_object(),
            "feGaussianBlur" => reads_object() && even(),
            "feDropShadow" => reads_object() && even() && (stays() || !blurs(*n)),
            _ => false,
        };
        turns && !own
    })
}

/// Which of `primitives` has the subregion that an `feTile` repeats: the one its `in` names, or
/// the one before it. An `feOffset` of another result has that result's subregion in resvg, so the
/// one it moves counts too.
fn tiled(primitives: &[roxmltree::Node]) -> Vec<bool> {
    let results = results_of(primitives);
    let input = |i: usize| read_by(&results, i, primitives.get(i)?.attribute("in"));
    let named = |i: usize, name: &str| primitives.get(i).is_some_and(|n| n.tag_name().name() == name);
    let mut tiled = vec![false; primitives.len()];
    for i in (0..primitives.len()).filter(|&i| named(i, "feTile")) {
        let mut from = input(i);
        while let Some(j) = from {
            if let Some(t) = tiled.get_mut(j) {
                *t = true;
            }
            from = if named(j, "feOffset") { input(j) } else { None };
        }
    }
    tiled
}

/// Where the subregion of each of `primitives` starts and ends along an axis, by its attributes
/// `from` and `size`, in user units. One that sets neither has the union of the subregions of the
/// results it reads. `None` for the filter's region, which one that reads the source or nothing and
/// an `feTile` take, and for sides that can't be read here ([`sides_of`]).
fn subregions(primitives: &[roxmltree::Node], from: &str, size: &str) -> Vec<Option<(f64, f64)>> {
    let results = results_of(primitives);
    let mut found: Vec<Option<(f64, f64)>> = Vec::with_capacity(primitives.len());
    for (i, n) in primitives.iter().enumerate() {
        let sides = if n.has_attribute(from) || n.has_attribute(size) {
            sides_of(*n, from, size)
        } else if n.tag_name().name() == "feTile" {
            None
        } else {
            let read: Option<Vec<(f64, f64)>> =
                inputs_of(*n).into_iter().map(|input| read_by(&results, i, input).and_then(|j| *found.get(j)?)).collect();
            read.and_then(|read| read.into_iter().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))))
        };
        found.push(sides);
    }
    found
}

/// The result names of a filter's SVG 1.1 form ([`svg11`]): the names its elements use, and the
/// result each primitive is written with.
struct Names {
    taken: std::collections::HashSet<String>,
    written: Vec<Option<String>>,
}

impl Names {
    /// A result name no element of the filter uses.
    fn fresh(&mut self) -> String {
        let name = (0..).map(|k| format!("vcShadow{k}")).find(|n| !self.taken.contains(n)).unwrap_or_default();
        self.taken.insert(name.clone());
        name
    }

    /// The result primitive `j` is written with, given a new name when it has none.
    fn of(&mut self, j: usize) -> String {
        if let Some(Some(r)) = self.written.get(j) {
            return r.clone();
        }
        let r = self.fresh();
        if let Some(w) = self.written.get_mut(j) {
            *w = Some(r.clone());
        }
        r
    }
}

/// `v` as a color, as usvg reads it: `None` for anything else, `currentColor` included.
fn color(v: &str) -> Option<svgtypes::Color> {
    <svgtypes::Color as std::str::FromStr>::from_str(v).ok()
}

/// `v` as an opacity, as usvg reads it: a number or a percentage, clamped to 0 to 1.
fn opacity(v: &str) -> Option<f64> {
    let l = <svgtypes::Length as std::str::FromStr>::from_str(v).ok()?;
    let o = match l.unit {
        svgtypes::LengthUnit::None => l.number,
        svgtypes::LengthUnit::Percent => l.number / 100.0,
        _ => return None,
    };
    o.is_finite().then(|| o.clamp(0.0, 1.0))
}

/// Number `v` written with at most six decimals.
fn decimal(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Color `c` as `#rrggbb`, without its alpha.
fn hex(c: svgtypes::Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue)
}

/// The `flood-color` and `flood-opacity` of element `n` as SVG 1.1 writes them ([`svg11`]): a color
/// as `#rrggbb` with its alpha multiplied into the opacity, and the opacity as a number. A
/// `flood-color` that isn't a color is written as it is. As usvg reads it, `inherit` is the value of the
/// element around `n`, and the default where that has none.
fn flood_attributes(n: roxmltree::Node) -> String {
    let mut out = String::new();
    let value = |name: &str| n.attribute(name).and_then(|v| if v == "inherit" { n.parent_element()?.attribute(name) } else { Some(v) });
    let flood = value("flood-color");
    let parsed = flood.and_then(color);
    match (flood, parsed) {
        (_, Some(c)) => out.push_str(&format!(" flood-color=\"{}\"", hex(c))),
        (Some(v), None) => out.push_str(&format!(" flood-color=\"{}\"", escaped(v))),
        (None, None) => {}
    }
    let alpha = parsed.map_or(1.0, |c| f64::from(c.alpha) / 255.0);
    let given = value("flood-opacity");
    if given.is_some() || alpha < 1.0 {
        let o = given.and_then(opacity).unwrap_or(1.0);
        out.push_str(&format!(" flood-opacity=\"{}\"", decimal(alpha * o)));
    }
    out
}

/// Inputs written in place of an element's own `in` and `in2` ([`svg11`]).
type Inputs<'a> = std::collections::HashMap<(roxmltree::NodeId, &'a str), String>;

/// The attributes of element `n` of a rebuilt filter as SVG 1.1 writes them ([`svg11`]), with
/// `result` in place of its own when given and its inputs as `inputs` gives them. `None` for an
/// `feBlend` mode SVG 1.1 lacks.
fn svg11_attributes(n: roxmltree::Node, result: Option<&str>, inputs: &Inputs) -> Option<String> {
    let name = n.tag_name().name();
    let mut out = String::new();
    let mut push = |k: &str, v: &str| out.push_str(&format!(" {k}=\"{}\"", escaped(v)));
    for a in n.attributes() {
        let v = a.value();
        match a.name() {
            "href" => push("xlink:href", v),
            k @ ("in" | "in2") => push(k, inputs.get(&(n.id(), k)).map_or(v, String::as_str)),
            "result" if result.is_some() => {}
            "flood-color" | "flood-opacity" => {}
            "edgeMode" if name != "feConvolveMatrix" => {}
            "mode" if name == "feBlend" => {
                if LATER_BLEND_MODES.contains(&v) {
                    return None;
                }
                if SVG11_BLEND_MODES.contains(&v) {
                    push("mode", v);
                }
            }
            "operator" if name == "feComposite" => {
                if SVG11_OPERATORS.contains(&v) {
                    push("operator", v);
                }
            }
            k @ ("lighting-color" | "color") => match color(v) {
                Some(c) => push(k, &hex(c)),
                None => push(k, v),
            },
            "style" => {
                let speed = v.ends_with(":pixelated") || v.ends_with(":crisp-edges") || v.ends_with(":optimizeSpeed");
                push("style", if speed { "image-rendering:optimizeSpeed" } else { "image-rendering:optimizeQuality" });
            }
            k => push(k, v),
        }
    }
    out.push_str(&flood_attributes(n));
    if let Some(r) = result {
        out.push_str(&format!(" result=\"{}\"", escaped(r)));
    }
    Some(out)
}

/// Element `n` of a rebuilt filter, and what it holds, as SVG 1.1 writes them ([`svg11`]), with
/// `result` in place of its own when given and inputs as `inputs` gives them.
fn write_svg11(n: roxmltree::Node, result: Option<&str>, inputs: &Inputs, out: &mut String) -> Option<()> {
    let name = n.tag_name().name();
    out.push_str(&format!("<{name}{}", svg11_attributes(n, result, inputs)?));
    let children: Vec<roxmltree::Node> = n.children().filter(roxmltree::Node::is_element).collect();
    if children.is_empty() {
        out.push_str("/>");
        return Some(());
    }
    out.push('>');
    for c in children {
        write_svg11(c, None, inputs, out)?;
    }
    out.push_str(&format!("</{name}>"));
    Some(())
}

/// The `color-interpolation-filters` of primitive `n` as it is written on those that take its place,
/// empty when it has none.
fn space_attribute(n: roxmltree::Node) -> String {
    n.attribute("color-interpolation-filters").map(|v| format!(" color-interpolation-filters=\"{}\"", escaped(v))).unwrap_or_default()
}

/// What `feDropShadow` `n` draws under its input `input`, as the SVG 1.1 primitives Filter Effects gives
/// ([`svg11`]): the blur, its offset with the result `offset`, and the flood composited into that with
/// the result `shadow`.
fn write_shadow(n: roxmltree::Node, input: &str, (offset, shadow): (&str, &str), out: &mut String) {
    // An offset that isn't a number is the shadow's default 2, as usvg reads it (an `feOffset`'s is 0).
    let offset_by = |k: &str| {
        let v = n.attribute(k).filter(|v| <svgtypes::Number as std::str::FromStr>::from_str(v).is_ok()).unwrap_or("2");
        escaped(v)
    };
    let (input, offset, shadow, space) = (escaped(input), escaped(offset), escaped(shadow), space_attribute(n));
    out.push_str(&format!(
        "<feGaussianBlur in=\"{input}\" stdDeviation=\"{}\"{space}/><feOffset dx=\"{}\" dy=\"{}\" result=\"{offset}\"{space}/><feFlood{}{space}/><feComposite in2=\"{offset}\" operator=\"in\" result=\"{shadow}\"{space}/>",
        escaped(n.attribute("stdDeviation").unwrap_or("2")),
        offset_by("dx"),
        offset_by("dy"),
        flood_attributes(n),
    ));
}

/// `feDropShadow` `n` as its SVG 1.1 equivalent ([`svg11`]) on `input`, giving `result` when set,
/// with `names` (unused elsewhere in the filter) for the offset shadow and the colored one.
fn write_drop_shadow(n: roxmltree::Node, input: &str, result: Option<&str>, names: (String, String), out: &mut String) {
    write_shadow(n, input, (&names.0, &names.1), out);
    let mut region = String::new();
    for k in ["x", "y", "width", "height"] {
        if let Some(v) = n.attribute(k) {
            region.push_str(&format!(" {k}=\"{}\"", escaped(v)));
        }
    }
    let result = result.map(|r| format!(" result=\"{}\"", escaped(r))).unwrap_or_default();
    out.push_str(&format!(
        "<feMerge{region}{result}{}><feMergeNode in=\"{}\"/><feMergeNode in=\"{}\"/></feMerge>",
        space_attribute(n),
        escaped(&names.1),
        escaped(input),
    ));
}

/// `data` as an image a filter draws, with its pixel count: a PNG, JPEG, GIF or WebP, told by its
/// first bytes whatever its `data:` URL says, of at most [`MAX_IMAGE_PIXELS`] pixels by its header.
/// `None` for anything else, SVG and compressed SVG included.
fn raster_image_sized(data: Arc<Vec<u8>>) -> Option<(usvg::ImageKind, u64)> {
    let format = craft_image_codecs::detect(&data)?;
    let (w, h) = match format {
        craft_image_codecs::Format::Png => {
            if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
                return None;
            }
            (u32::from_be_bytes(data[16..20].try_into().ok()?), u32::from_be_bytes(data[20..24].try_into().ok()?))
        }
        craft_image_codecs::Format::Jpeg => craft_image_codecs::jpeg_info(&data).map(|j| (j.width, j.height))?,
        craft_image_codecs::Format::Gif | craft_image_codecs::Format::WebP => craft_image_codecs::probe_size(&data).ok()?,
        _ => return None,
    };
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0 || pixels > MAX_IMAGE_PIXELS {
        return None;
    }
    let kind = match format {
        craft_image_codecs::Format::Png => usvg::ImageKind::PNG(data),
        craft_image_codecs::Format::Jpeg => usvg::ImageKind::JPEG(data),
        craft_image_codecs::Format::Gif => usvg::ImageKind::GIF(data),
        craft_image_codecs::Format::WebP => usvg::ImageKind::WEBP(data),
        _ => return None,
    };
    Some((kind, pixels))
}

/// The elements a filter may hold: its primitives, what they hold (transfer functions, merge
/// nodes, light sources), and descriptions.
const FILTER_ELEMENTS: [&str; 27] = [
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDropShadow",
    "feFlood",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMorphology",
    "feOffset",
    "feSpecularLighting",
    "feTile",
    "feTurbulence",
    "feFuncR",
    "feFuncG",
    "feFuncB",
    "feFuncA",
    "feMergeNode",
    "feDistantLight",
    "fePointLight",
    "feSpotLight",
    "desc",
    "title",
];

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// The id the filter takes while it is drawn.
const DRAWN_ID: &str = "vcSvgFilter";

/// `xml` inside an `<svg>` element that declares the SVG and XLink namespaces, and the length of
/// what comes before it.
fn wrap(xml: &str) -> (String, usize) {
    let head = format!("<svg xmlns=\"{SVG_NS}\" xmlns:xlink=\"{XLINK_NS}\">");
    (format!("{head}{xml}</svg>"), head.len())
}

/// The `<filter>` element of a wrapped filter ([`wrap`]): its only element, with no text beside it.
fn filter_element<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Result<roxmltree::Node<'a, 'i>, String> {
    let root = doc.root_element();
    let stray = root.children().any(|n| n.is_text() && n.text().is_some_and(|t| !t.trim().is_empty()));
    let mut elements = root.children().filter(roxmltree::Node::is_element);
    match (elements.next(), elements.next()) {
        (Some(f), None) if !stray && f.tag_name().name() == "filter" && f.tag_name().namespace() == Some(SVG_NS) => Ok(f),
        _ => Err("give one <filter> element".into()),
    }
}

/// Check filter `xml` and return its name (its `id`): one `<filter>` element with an `id`, up to
/// [`SvgFilter::MAX_XML`] bytes beside its pictures and [`SvgFilter::MAX_PICTURES`] of them, 1 to
/// [`MAX_PRIMITIVES`] primitives, `feTurbulence` octaves up to [`MAX_OCTAVES`], `feConvolveMatrix`
/// kernels up to [`MAX_KERNEL`] cells a side, morphology radii, standard deviations and kernel units up
/// to [`MAX_RADIUS`], [`MAX_STD_DEVIATION`] and [`MAX_KERNEL_UNIT`], images only as PNG, JPEG, GIF or
/// WebP `data:` URLs, that resvg can draw.
pub fn check(xml: &str) -> Result<String, String> {
    checked_form(xml).map(|(name, _)| name)
}

/// [`check`]: the filter's name and its form as it is drawn and written ([`rebuilt`]). The caps
/// apply to that form, whose attributes are the ones usvg reads.
fn checked_form(xml: &str) -> Result<(String, String), String> {
    within_size(xml)?;
    let (wrapped, _) = wrap(xml);
    let doc = read(xml, &wrapped)?;
    let f = filter_element(&doc)?;
    let name = f.attribute("id").map(str::trim).filter(|n| !n.is_empty()).ok_or("the <filter> element needs an id, the filter's name")?;
    if name.chars().count() > MAX_NAME {
        return Err(format!("an SVG filter's id is at most {MAX_NAME} characters"));
    }
    for n in f.descendants().filter(roxmltree::Node::is_element) {
        // Filter elements only, without scripts, event attributes or links out of the filter.
        if n != f && !(n.tag_name().namespace() == Some(SVG_NS) && FILTER_ELEMENTS.contains(&n.tag_name().name())) {
            return Err(format!("<{}> isn't an element of an SVG filter", n.tag_name().name()));
        }
        if let Some(a) = n.attributes().find(|a| a.name().get(..2).is_some_and(|on| on.eq_ignore_ascii_case("on"))) {
            return Err(format!("an SVG filter has no event attributes such as {}", a.name()));
        }
        if n.attributes().any(|a| a.name() == "href" && !is_raster_data_url(a.value())) {
            return Err("an SVG filter's images are PNG, JPEG, GIF or WebP data: URLs".into());
        }
    }
    let form = rebuilt(f);
    let (wrapped, _) = wrap(&form);
    let doc = roxmltree::Document::parse(&wrapped).map_err(|e| format!("the SVG filter isn't valid XML: {e}"))?;
    let f = filter_element(&doc)?;
    for n in f.descendants().filter(roxmltree::Node::is_element) {
        if n.attribute("numOctaves").and_then(|v| v.trim().parse::<f64>().ok()).is_some_and(|v| v > MAX_OCTAVES) {
            return Err(format!("feTurbulence's numOctaves is at most {MAX_OCTAVES}"));
        }
        // Read as usvg reads them: SVG number lists.
        for (attr, max, what) in [
            ("order", MAX_KERNEL, "feConvolveMatrix's order"),
            ("radius", MAX_RADIUS, "feMorphology's radius"),
            ("stdDeviation", MAX_STD_DEVIATION, "a blur's stdDeviation"),
            ("kernelUnitLength", MAX_KERNEL_UNIT, "kernelUnitLength"),
        ] {
            if let Some(v) = n.attribute(attr)
                && !numbers(v).is_some_and(|s| s.iter().all(|v| v.is_finite() && v.abs() <= max))
            {
                return Err(format!("{what} is at most {max}"));
            }
        }
    }
    // (Not its `desc` and `title`.)
    let primitives = f.children().filter(|n| n.is_element() && n.tag_name().name().starts_with("fe")).count();
    if primitives == 0 {
        return Err("the SVG filter has no primitives".into());
    }
    if primitives > MAX_PRIMITIVES {
        return Err(format!("an SVG filter has at most {MAX_PRIMITIVES} primitives"));
    }
    let drawn = with_id(&form, DRAWN_ID).ok_or("the SVG filter is too large once its attributes are written out")?;
    let svg = format!(
        "<svg xmlns=\"{SVG_NS}\" xmlns:xlink=\"{XLINK_NS}\" width=\"10\" height=\"10\"><defs>{drawn}</defs><rect width=\"10\" height=\"10\" filter=\"url(#{DRAWN_ID})\"/></svg>"
    );
    let over = Arc::new(AtomicBool::new(false));
    let drawn = usvg::Tree::from_str(&svg, &options_with(None, Some(Arc::clone(&over))));
    if over.load(Ordering::Relaxed) {
        return Err(format!("an SVG filter's images have at most {MAX_IMAGE_PIXELS} pixels in all"));
    }
    match drawn {
        Ok(tree) if has_filter(tree.root()) => Ok((name.to_string(), form)),
        _ => Err("the SVG filter can't be drawn: check its primitives and their inputs".into()),
    }
}

/// Can SVG output keep the SVG filter of `effects` (an object's own) as a filter: is it the last
/// visible effect? When other effects follow it, SVG output draws it as an image.
pub fn writes_live(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().rfind(|e| e.visible).is_some_and(|e| e.id == SVG_FILTER)
}

/// How deep a filter's elements may nest. A filter needs three levels: the filter, a primitive, and
/// a primitive's transfer functions, merge nodes or lights.
const MAX_DEPTH: usize = 16;

/// How long the form of a filter that is drawn may be: a checked filter (at most
/// [`SvgFilter::MAX_WITH_PICTURES`] bytes) with the region attributes and id that drawing writes into it.
const MAX_DRAWN_XML: usize = SvgFilter::MAX_XML + SvgFilter::MAX_WITH_PICTURES;

/// Filter `xml`, `wrapped` by [`wrap`], read as XML: refused past the limits of [`SvgFilter::fits`] and,
/// before the parser (which recurses) sees it, when its elements nest deeper than [`MAX_DEPTH`].
fn read<'a>(xml: &str, wrapped: &'a str) -> Result<roxmltree::Document<'a>, String> {
    within_size(xml)?;
    read_unsized(xml, wrapped)
}

/// [`read`] without the size check, for a drawn form or a caller that checks its input separately.
fn read_unsized<'a>(xml: &str, wrapped: &'a str) -> Result<roxmltree::Document<'a>, String> {
    if nests_too_deep(xml) {
        return Err(format!("an SVG filter's elements nest at most {MAX_DEPTH} deep"));
    }
    roxmltree::Document::parse(wrapped).map_err(|e| format!("the SVG filter isn't valid XML: {e}"))
}

/// Do the elements of `xml` nest deeper than [`MAX_DEPTH`]? Read from the text as the parser reads
/// it: comments, CDATA sections, processing instructions and declarations are skipped, each to the
/// first end mark of its own kind after its start mark, and a `>` inside a quoted attribute value
/// doesn't end a tag. Text that ends inside markup is left to the parser.
fn nests_too_deep(xml: &str) -> bool {
    const UNREAD: [(&str, &str); 4] = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>"), ("<!", ">")];
    let (mut i, mut depth) = (0usize, 0usize);
    while let Some(rest) = xml.get(i..).and_then(|r| r.find('<').and_then(|at| r.get(at..))) {
        let start = xml.len() - rest.len();
        let past = |open: &str, end: &str| rest.get(open.len()..)?.find(end).map(|e| open.len() + e + end.len());
        let step = if let Some((open, end)) = UNREAD.iter().find(|(open, _)| rest.starts_with(open)) {
            past(open, end)
        } else if rest.starts_with("</") {
            depth = depth.saturating_sub(1);
            past("</", ">")
        } else {
            let mut quote = None;
            let end = rest.char_indices().skip(1).find_map(|(k, c)| match (quote, c) {
                (Some(q), c) if c == q => {
                    quote = None;
                    None
                }
                (None, '"' | '\'') => {
                    quote = Some(c);
                    None
                }
                (None, '>') => Some(k),
                _ => None,
            });
            let Some(end) = end else { return false };
            if !rest.get(..end).is_some_and(|tag| tag.ends_with('/')) {
                depth += 1;
                if depth > MAX_DEPTH {
                    return true;
                }
            }
            Some(end + 1)
        };
        let Some(step) = step else { return false };
        i = start + step;
    }
    false
}

/// What a document's style sheets can reach, read once for the whole document
/// ([`depends_on_styles`]): whether a type selector names a `filter` or `fe…` element or they use
/// `*`, or they set `color-interpolation-filters` (which a filter inherits), and the ids (`#id`)
/// and attribute names (`[name]`) their selectors name. Other declarations (`filter: url(#a)` on a
/// shape) don't count.
#[derive(Clone, Debug, Default)]
pub struct Styles {
    reach_filters: bool,
    ids: std::collections::HashSet<String>,
    /// The attribute names their attribute selectors name (`[data-x]`, `[svg|x="1"]`), without a
    /// namespace prefix: an element of a filter with one of them can be styled.
    attrs: std::collections::HashSet<String>,
}

impl Styles {
    /// The style sheets (`<style>` elements) of `doc`.
    pub fn of(doc: &roxmltree::Document) -> Self {
        // Each sheet is read on its own: a comment, string or block it leaves open ends with it.
        let sheets: Vec<String> = doc
            .descendants()
            .filter(|e| e.is_element() && e.tag_name().name() == "style")
            .map(|e| e.descendants().filter(|t| t.is_text()).filter_map(|t| t.text()).collect())
            .collect();
        let selectors: Vec<String> = sheets.iter().map(|sheet| selectors_of(sheet)).collect();
        let ids = selectors
            .iter()
            .flat_map(|sheet| sheet.split('#').skip(1))
            .filter_map(|t| t.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_'))).next())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        // A filter inherits `color-interpolation-filters` from whatever a sheet sets it on.
        let inherited = sheets.iter().any(|sheet| sheet.contains("color-interpolation-filters"));
        let attrs = selectors
            .iter()
            .flat_map(|sheet| sheet.split('[').skip(1))
            .filter_map(|t| t.split(|c: char| matches!(c, ']' | '=' | '~' | '^' | '$' | '*') || c.is_whitespace()).next())
            .map(|name| name.rsplit('|').next().unwrap_or(name).trim())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        Self { reach_filters: inherited || selectors.iter().any(|sheet| selects_filter_elements(sheet)), ids, attrs }
    }
}

/// Can CSS `selectors` select a `filter` element or one of its elements ([`FILTER_ELEMENTS`]):
/// a type selector naming one, in any case and with or without a namespace prefix, or the
/// universal selector `*`. Class, id, attribute and pseudo-class names don't count; type
/// selectors inside pseudo-class arguments (`:is(feFlood)`) do.
fn selects_filter_elements(selectors: &str) -> bool {
    let mut chars = selectors.char_indices().peekable();
    let (mut prev, mut in_attr) = (' ', false);
    while let Some((i, c)) = chars.next() {
        if in_attr {
            in_attr = c != ']';
        } else if c == '[' {
            in_attr = true;
        } else if c == '*' {
            return true;
        } else if c.is_alphabetic() || c == '_' {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if !(d.is_alphanumeric() || matches!(d, '-' | '_')) {
                    break;
                }
                end = j + d.len_utf8();
                chars.next();
            }
            let word = selectors.get(i..end).unwrap_or_default();
            let names_filter = word.eq_ignore_ascii_case("filter") || FILTER_ELEMENTS.iter().any(|n| n.eq_ignore_ascii_case(word));
            if names_filter && !matches!(prev, '.' | '#' | ':' | '-') {
                return true;
            }
            prev = word.chars().last().unwrap_or(c);
            continue;
        }
        prev = c;
    }
    false
}

/// The selectors of CSS `sheet`, outside comments: at any nesting depth, the text that opens a
/// block (`… {`), at-rules' preludes (`@scope (#a) {`) included. Declarations, the text a `;` or
/// `}` ends, aren't selectors.
fn selectors_of(sheet: &str) -> String {
    let (mut out, mut prelude, mut rest) = (String::new(), String::new(), sheet);
    while let Some(c) = rest.chars().next() {
        // A comment ends at the first `*/` after its `/*`.
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
            continue;
        }
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
        // A quoted string (backslash escapes included) as a whole: its braces and `/*` are text.
        if c == '"' || c == '\'' {
            let mut end = rest.len();
            let mut escaped = false;
            for (k, q) in rest.char_indices() {
                match (escaped, q) {
                    (true, _) => escaped = false,
                    (false, '\\') => escaped = true,
                    (false, q) if q == c => {
                        end = k + q.len_utf8();
                        break;
                    }
                    _ => {}
                }
            }
            prelude.push(c);
            prelude.push_str(rest.get(..end).unwrap_or_default());
            rest = rest.get(end..).unwrap_or_default();
            continue;
        }
        match c {
            // An escaped character (`\;`) is text.
            '\\' => {
                prelude.push(c);
                if let Some(next) = rest.chars().next() {
                    prelude.push(next);
                    rest = rest.get(next.len_utf8()..).unwrap_or_default();
                }
            }
            '{' => {
                out.push_str(&prelude);
                out.push(',');
                prelude.clear();
            }
            ';' | '}' => prelude.clear(),
            _ => prelude.push(c),
        }
    }
    out
}

/// The attributes of a filter's elements that can take `currentColor`.
const COLOR_ATTRS: [&str; 7] = ["flood-color", "lighting-color", "fill", "stroke", "stop-color", "color", "style"];

/// Does attribute `a` take its color from `currentColor`, in any case? Only attributes that carry
/// a color are looked at (an `id` named "currentColor" doesn't), searched in place without a copy
/// of the value.
fn names_current_color(a: &roxmltree::Attribute) -> bool {
    COLOR_ATTRS.contains(&a.name()) && a.value().as_bytes().windows(b"currentcolor".len()).any(|w| w.eq_ignore_ascii_case(b"currentcolor"))
}

/// Does filter element `n` look different outside its document: does an element of the filter
/// have a `class` or use `currentColor`, can the document's style sheets (`styles`, [`Styles::of`]
/// its document) reach it, or does an ancestor set `color-interpolation-filters` or a `style` other than
/// `display`?
pub fn depends_on_styles(n: roxmltree::Node, styles: &Styles) -> bool {
    styles.reach_filters
        || n.descendants().filter_map(|e| e.attribute("id")).any(|id| styles.ids.contains(id))
        || n.descendants().any(|e| e.attributes().any(|a| styles.attrs.contains(a.name())))
        || n.descendants().any(|e| e.attribute("class").is_some() || e.attributes().any(|a| names_current_color(&a)))
        || n.ancestors()
            .skip(1)
            .any(|a| a.attribute("color-interpolation-filters").is_some() || a.attribute("style").is_some_and(|style| !sets_only_display(style)))
}

/// Does `style`, the value of a `style` attribute, set nothing but `display`? A filter in an undisplayed
/// element works as it does in another (<https://www.w3.org/TR/SVG11/filters.html#FilterElement>).
fn sets_only_display(style: &str) -> bool {
    let sets_display = |declaration: &str| declaration.split_once(':').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("display"));
    style.split(';').all(|declaration| declaration.trim().is_empty() || sets_display(declaration))
}

/// The SVG filters of SVG document `doc` (read from `text`) that [`check`] takes, as (name, the
/// `<filter>` element's XML from [`element_xml`]), in document order, up to `room` of them, and how
/// many `<filter>` elements it didn't take. A filter named as `taken` says (a name the caller has),
/// one past `room` or past the first [`MAX_FILTERS_READ`] filters, and one whose look depends on
/// the document's styles ([`depends_on_styles`]) are not checked. The caller reads the document
/// with its own limits on depth and entities.
pub fn filters_of(doc: &roxmltree::Document, text: &str, room: usize, taken: impl Fn(&str) -> bool) -> (Vec<(String, String)>, usize) {
    let (mut found, mut skipped): (Vec<(String, String)>, usize) = (vec![], 0);
    let styles = Styles::of(doc);
    let filters = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "filter" && n.tag_name().namespace() == Some(SVG_NS));
    for (k, n) in filters.enumerate() {
        let id = n.attribute("id").map(str::trim).unwrap_or_default();
        if k >= MAX_FILTERS_READ || found.len() >= room || taken(id) || found.iter().any(|(name, _)| name == id) || depends_on_styles(n, &styles) {
            skipped += 1;
            continue;
        }
        match element_xml(n, text).map(|xml| check(&xml).map(|name| (name, xml))) {
            Some(Ok(f)) => found.push(f),
            _ => skipped += 1,
        }
    }
    (found, skipped)
}

/// The XML of element `n` of document `text`, as it is written there, with the namespace prefixes
/// it uses that an ancestor declares (other than `xlink`, which [`check`] declares) declared on it.
pub fn element_xml(n: roxmltree::Node, text: &str) -> Option<String> {
    let xml = text.get(n.range())?;
    let name_end = name_end(xml)?;
    let own = attribute_names(xml.get(name_end..)?);
    let mut declared = String::new();
    for ns in n.namespaces() {
        let Some(prefix) = ns.name() else { continue };
        let attr = format!("xmlns:{prefix}");
        if prefix == "xml" || (prefix == "xlink" && ns.uri() == XLINK_NS) || !xml.contains(&format!("{prefix}:")) || own.contains(&attr.as_str()) {
            continue;
        }
        let uri = ns.uri().replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
        declared.push_str(&format!(" {attr}=\"{uri}\""));
    }
    Some(format!("{}{declared}{}", xml.get(..name_end)?, xml.get(name_end..)?))
}

/// Where the element name of `xml`, the text of an element, ends: after its namespace prefix, if any, and
/// its local name.
fn name_end(xml: &str) -> Option<usize> {
    Some(1 + xml.get(1..)?.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?)
}

/// The attribute names of a start tag, `rest` the text after its element name: names, then `=`
/// and a quoted value, with white space allowed around the `=`.
fn attribute_names(rest: &str) -> Vec<&str> {
    let mut names = vec![];
    let mut s = rest;
    loop {
        s = s.trim_start();
        if s.is_empty() || s.starts_with('>') || s.starts_with('/') {
            return names;
        }
        let end = s.find(|c: char| c.is_whitespace() || c == '=' || c == '>' || c == '/').unwrap_or(s.len());
        let (name, after) = s.split_at(end);
        let Some(after) = after.trim_start().strip_prefix('=') else { return names };
        let after = after.trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { return names };
        let Some(close) = after.get(1..).and_then(|v| v.find(quote)) else { return names };
        names.push(name);
        s = after.get(close + 2..).unwrap_or_default();
    }
}

/// The side of the square object that [`filter_form`] reads a filter on, in user units.
const FORM_SIDE: f32 = 10.0;

/// How far rounding moves a length that is made from the object's box, as a share of the length.
const LENGTH_ROUNDING: f32 = 1e-5;

/// What a length of a primitive is a fraction of in units of the object's box.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Along {
    /// The box's width.
    X,
    /// The box's height.
    Y,
    /// The mean of both.
    Both,
}

impl Along {
    /// The length of the whole, for a box of this width and height.
    fn of(self, (w, h): (f32, f32)) -> f32 {
        match self {
            Along::X => w,
            Along::Y => h,
            Along::Both => (w + h) / 2.0,
        }
    }
}

/// A primitive as usvg reads it on an object.
#[derive(Clone, Debug, PartialEq)]
pub struct PrimitiveForm {
    /// Its `Debug` form, without the lengths that units of the object's box scale. It starts with the
    /// name of its kind.
    pub look: String,
    lengths: Vec<(f32, Along)>,
}

impl PrimitiveForm {
    fn of(kind: &usvg::filter::Kind) -> Self {
        use usvg::filter::Kind;
        let (look, lengths) = match kind {
            Kind::GaussianBlur(b) => {
                (format!("GaussianBlur({:?})", b.input()), vec![(b.std_dev_x().get(), Along::X), (b.std_dev_y().get(), Along::Y)])
            }
            Kind::Offset(o) => (format!("Offset({:?})", o.input()), vec![(o.dx(), Along::X), (o.dy(), Along::Y)]),
            Kind::DropShadow(s) => (
                format!("DropShadow({:?}, {:?}, {:?})", s.input(), s.color(), s.opacity()),
                vec![(s.dx(), Along::X), (s.dy(), Along::Y), (s.std_dev_x().get(), Along::X), (s.std_dev_y().get(), Along::Y)],
            ),
            Kind::Morphology(m) => {
                (format!("Morphology({:?}, {:?})", m.input(), m.operator()), vec![(m.radius_x().get(), Along::X), (m.radius_y().get(), Along::Y)])
            }
            Kind::DisplacementMap(d) => (
                format!("DisplacementMap({:?}, {:?}, {:?}, {:?})", d.input1(), d.input2(), d.x_channel_selector(), d.y_channel_selector()),
                vec![(d.scale(), Along::Both)],
            ),
            other => (format!("{other:?}"), vec![]),
        };
        Self { look, lengths }
    }

    /// Is this what the primitive that [`filter_form`] read as `written` becomes on the object it was
    /// read on? `box_size` is the width and height of that object's box when the filter's primitives are
    /// in units of it.
    fn reads_as(&self, written: &Self, box_size: Option<(f32, f32)>) -> bool {
        let same = |((drawn, _), (written, along)): (&(f32, Along), &(f32, Along))| {
            let Some(size) = box_size else { return drawn == written };
            let expected = written / FORM_SIDE * along.of(size);
            (expected - drawn).abs() <= LENGTH_ROUNDING * expected.abs().max(drawn.abs())
        };
        self.look == written.look && self.lengths.len() == written.lengths.len() && self.lengths.iter().zip(&written.lengths).all(same)
    }
}

/// Which numbers of a filter a [`FilterForm::sum`] adds up, and what the `<filter>` element gives them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Units {
    /// Whether the lengths of the primitives are in units of the object's box (`primitiveUnits`). `None` leaves them
    /// out.
    pub box_lengths: Option<bool>,
    /// Whether the region is in units of the object's box (`filterUnits`). `None` leaves the region out.
    pub box_region: Option<bool>,
    /// Whether the subregions of the primitives are added too, in the units of the region.
    pub subregions: bool,
}

/// A filter as usvg reads it on an object, to tell filters with the same primitives apart.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterForm {
    pub primitives: Vec<PrimitiveForm>,
    /// Which of the primitives are floods that paint nothing. usvg also reads one without an area as such a flood.
    pub clear: Vec<bool>,
    /// The name of each primitive's result, which the inputs of the later ones refer to.
    results: Vec<String>,
    /// Which of the primitives work in linear light.
    linear: Vec<bool>,
    region: Rect,
    /// The subregion of each primitive.
    subregions: Vec<Rect>,
}

impl FilterForm {
    pub fn of(filter: &usvg::filter::Filter) -> Self {
        let rect = |r: usvg::NonZeroRect| Rect::new(r.left().into(), r.top().into(), r.right().into(), r.bottom().into());
        Self {
            primitives: filter.primitives().iter().map(|p| PrimitiveForm::of(p.kind())).collect(),
            clear: filter.primitives().iter().map(|p| is_clear(p.kind())).collect(),
            results: filter.primitives().iter().map(|p| p.result().to_string()).collect(),
            linear: filter.primitives().iter().map(|p| p.color_interpolation() == usvg::filter::ColorInterpolation::LinearRGB).collect(),
            region: rect(filter.rect()),
            subregions: filter.primitives().iter().map(|p| rect(p.rect())).collect(),
        }
    }

    /// Are the primitives those that the filter [`filter_form`] read as `written` has on this one's object?
    /// `box_size` is the width and height of the object's box when that filter's primitives are in units
    /// of it.
    pub fn has_primitives_of(&self, written: &Self, box_size: Option<(f32, f32)>) -> bool {
        self.results == written.results
            && self.primitives.len() == written.primitives.len()
            && self.primitives.iter().zip(&written.primitives).all(|(drawn, written)| drawn.reads_as(written, box_size))
    }

    /// Do its primitives work in the color spaces of those of `written`?
    pub fn has_color_spaces_of(&self, written: &Self) -> bool {
        self.linear == written.linear
    }

    /// Is the region the one that the filter [`filter_form`] read as `written` has on this one's object?
    /// `object` is the object's box when that filter's region is in units of it.
    pub fn has_region_of(&self, written: &Self, object: Option<Rect>) -> bool {
        is_rect_of(self.region, written.region, object)
    }

    /// Are the subregions of the primitives those that the filter [`filter_form`] read as `written` has on
    /// this one's object? `object` is the object's box when that filter's region and primitives are both in
    /// units of it, and `None` when both are in user units. With one of each, the sides that a primitive
    /// leaves out are in other units than the ones it sets.
    pub fn has_subregions_of(&self, written: &Self, object: Option<Rect>) -> bool {
        self.subregions.len() == written.subregions.len()
            && self.subregions.iter().zip(&written.subregions).all(|(drawn, written)| is_rect_of(*drawn, *written, object))
    }

    /// Is the subregion of each primitive the filter's region, as it is when no primitive sets a side?
    pub fn fills_region(&self) -> bool {
        self.subregions.iter().all(|r| is_rect_of(*r, self.region, None))
    }

    /// Does a primitive have a result of this name?
    pub fn has_result(&self, name: &str) -> bool {
        self.results.iter().any(|r| r == name)
    }

    /// The looks of the primitives and the names of their results. They are the same in all forms whose primitives
    /// differ only in their lengths.
    pub fn kind(&self) -> Vec<String> {
        self.primitives.iter().map(|p| &p.look).chain(&self.results).cloned().collect()
    }

    /// The sum of the numbers that `units` names in this form, which [`filter_form`] read. It sorts filters of one
    /// [`kind`](Self::kind). It is infinite when infinite numbers of both signs have no sum.
    pub fn sum(&self, units: Units) -> f64 {
        let side = f64::from(FORM_SIDE);
        let (sum, _) = self.sum_on(units, Rect::new(0.0, 0.0, side, side));
        if sum.is_nan() { f64::INFINITY } else { sum }
    }

    /// The range that holds the [`sum`](Self::sum) of each filter that this one can be on an object with the box
    /// `object`, when `units` are those of that filter. It holds every sum when one of the numbers is infinite, and
    /// when one is a fraction of a width or a height that is zero.
    pub fn sums_of(&self, units: Units, object: Rect) -> std::ops::RangeInclusive<f64> {
        let (sum, off) = self.sum_on(units, object);
        if off.is_finite() { sum - off..=sum + off } else { f64::NEG_INFINITY..=f64::INFINITY }
    }

    /// The sum of the numbers that `units` names, and the most that rounding moves it. A number in units of the
    /// box counts as a fraction of `object`. Each one is multiplied by the square root of its place, so filters
    /// with the same numbers in another order have different sums.
    fn sum_on(&self, units: Units, object: Rect) -> (f64, f64) {
        // Each number, and how far rounding moves it.
        let mut numbers: Vec<(f64, f64)> = vec![];
        if let Some(in_box) = units.box_region {
            let subregions = self.subregions.iter().filter(|_| units.subregions);
            for r in std::iter::once(&self.region).chain(subregions) {
                for (sides, b) in [([r.x0, r.x1], [object.x0, object.x1]), ([r.y0, r.y1], [object.y0, object.y1])] {
                    let (from, whole) = if in_box { (b[0], b[1] - b[0]) } else { (0.0, 1.0) };
                    let off = rect_rounding(sides, in_box.then_some(b)) / whole;
                    numbers.extend(sides.map(|v| ((v - from) / whole, off)));
                }
            }
        }
        if let Some(in_box) = units.box_lengths {
            let size = (object.width() as f32, object.height() as f32);
            numbers.extend(self.primitives.iter().flat_map(|p| &p.lengths).map(|&(length, along)| {
                let length = f64::from(length);
                if !in_box {
                    return (length, 0.0);
                }
                let whole = f64::from(along.of(size));
                let share = length / whole;
                // Single precision rounds a subnormal number by a fixed step. This allows for that step in the fraction
                // and in the length.
                let absolute = f64::from(f32::MIN_POSITIVE) * (1.0 + 1.0 / whole);
                (share, f64::from(LENGTH_ROUNDING) * share.abs() + absolute)
            }));
        }
        // The doubled distance and the small share of each number cover the rounding of the sum itself.
        let add = |(sum, most): (f64, f64), ((number, off), place): ((f64, f64), u32)| {
            let times = f64::from(place).sqrt();
            (sum + times * number, most + times * (2.0 * off + 1e-10 * number.abs()))
        };
        numbers.into_iter().zip(1..).fold((0.0, 0.0), add)
    }
}

/// Is `r`, up to the rounding of single precision, the rectangle `w` that [`filter_form`] read? `object` is the
/// box of the object of `r` when `w` is in units of it.
fn is_rect_of(r: Rect, w: Rect, object: Option<Rect>) -> bool {
    let along = |r: [f64; 2], w: [f64; 2], b: Option<[f64; 2]>| {
        let expected = b.map_or(w, |[from, to]| w.map(|v| from + v / f64::from(FORM_SIDE) * (to - from)));
        let most = rect_rounding(r, b);
        r.iter().zip(expected).all(|(a, e)| (a - e).abs() <= most)
    };
    along([r.x0, r.x1], [w.x0, w.x1], object.map(|b| [b.x0, b.x1])) && along([r.y0, r.y1], [w.y0, w.y1], object.map(|b| [b.y0, b.y1]))
}

/// How far rounding moves the sides `r` of a rectangle along one axis: by one or two steps of single precision, and
/// by a few more when they are made from the sides `b` of the object's box.
fn rect_rounding(r: [f64; 2], b: Option<[f64; 2]>) -> f64 {
    let far = r.into_iter().chain(b.unwrap_or_default()).map(f64::abs).fold(0.0, f64::max);
    far * if b.is_some() { 8e-7 } else { 2.4e-7 }
}

/// Filter `xml` as usvg reads it on a square object of [`FORM_SIDE`] at the origin.
pub fn filter_form(xml: &str) -> Option<FilterForm> {
    read_on_form(xml).map(|f| FilterForm::of(&f))
}

/// When usvg reads a primitive as a clear flood.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ClearWhen {
    /// Only when its subregion has no area.
    WithoutArea,
    /// Also with an area, such as a flood without opacity or lighting without a light source.
    Always,
    /// An `feTile`: also when the subregion of the primitive with this index, which it repeats, has no area in
    /// the filter's region.
    Tiling(usize),
}

/// When each primitive of a filter reads as a clear flood. usvg gives one whose subregion has no area a clear
/// flood and the filter's region, which another primitive can have too. The sides that a primitive sets tell
/// most of these apart.
#[derive(Clone, Debug, PartialEq)]
pub struct ClearPrimitives(Vec<(ClearWhen, WrittenSides)>);

impl ClearPrimitives {
    /// Those of filter `xml`, whose primitives are in user units. It reads the filter with a subregion that
    /// has an area on every primitive.
    pub fn of(xml: &str) -> Option<Self> {
        let (wrapped, head) = wrap(xml);
        let doc = roxmltree::Document::parse(&wrapped).ok()?;
        let f = filter_element(&doc).ok()?;
        let primitives = primitives_of(f);
        let mut edits = vec![];
        set_attributes(f, head, region_attributes(Rect::new(0.0, 0.0, 1.0, 1.0))?, &mut edits)?;
        for n in &primitives {
            let sides = SIDES.into_iter().zip(["0", "0", "1", "1"]).map(|(k, v)| (k, v.to_string())).collect();
            set_attributes(*n, head, sides, &mut edits)?;
        }
        let read = read_on_form(&edited(xml, edits)?)?;
        if read.primitives().len() != primitives.len() {
            return None;
        }
        let results = results_of(&primitives);
        let when = |(i, (n, p)): (usize, (&roxmltree::Node, &usvg::filter::Primitive))| {
            let when = if is_clear(p.kind()) {
                ClearWhen::Always
            } else if n.tag_name().name() == "feTile" {
                read_by(&results, i, n.attribute("in")).map_or(ClearWhen::WithoutArea, ClearWhen::Tiling)
            } else {
                ClearWhen::WithoutArea
            };
            (when, written_sides(*n))
        };
        Some(Self(primitives.iter().zip(read.primitives()).enumerate().map(when).collect()))
    }

    /// The subregion of each primitive of `filter`, which is this filter on an object: `None` for one without
    /// an area. `None` when `filter` has another number of primitives.
    pub fn subregions(&self, filter: &usvg::filter::Filter) -> Option<Vec<Option<usvg::NonZeroRect>>> {
        if filter.primitives().len() != self.0.len() {
            return None;
        }
        let region = filter.rect();
        let mut found: Vec<Option<usvg::NonZeroRect>> = Vec::with_capacity(self.0.len());
        for (p, (when, sides)) in filter.primitives().iter().zip(&self.0) {
            let only_without_area = match when {
                ClearWhen::WithoutArea => true,
                ClearWhen::Always => false,
                ClearWhen::Tiling(j) => found.get(*j).copied().flatten().is_some_and(|tile| overlap(tile, region)),
            };
            let without_area = is_clear(p.kind()) && p.rect() == region && (only_without_area || !can_be(sides, region));
            found.push((!without_area).then(|| p.rect()));
        }
        Some(found)
    }
}

/// Is `kind` a flood that paints nothing?
fn is_clear(kind: &usvg::filter::Kind) -> bool {
    matches!(kind, usvg::filter::Kind::Flood(flood) if flood.opacity().get() <= 0.0)
}

/// The sides of a subregion in the order of [`SIDES`], a percentage as [`Length::Box`]. `None` for a side that
/// is left out or relative to the font.
type WrittenSides = [Option<Length>; 4];

/// The sides that primitive `n` sets, in user units or as shares of the viewport.
fn written_sides(n: roxmltree::Node) -> WrittenSides {
    let read = |v: &str| Some(region_length(Some(v), f64::NAN, true)).filter(|l| !matches!(l, Length::Box(share) if share.is_nan()));
    SIDES.map(|k| n.attribute(k).and_then(read))
}

/// Can a subregion with `sides` be `r` in some viewport? Not when its width or height is zero or less, when a
/// side in user units is another one, or when a position and a size in percentages have another ratio.
fn can_be(sides: &WrittenSides, r: usvg::NonZeroRect) -> bool {
    let along = |from: Option<Length>, size: Option<Length>, start: f32, end: f32| {
        let (start, end) = (f64::from(start), f64::from(end));
        let slack = 1e-5 * start.abs().max(end.abs());
        let near = |a: f64, b: f64| (a - b).abs() <= slack;
        let sized = match size {
            Some(Length::User(v)) => v > 0.0 && near(v, end - start),
            Some(Length::Box(share)) => share > 0.0,
            None => true,
        };
        let placed = match (from, size) {
            (Some(Length::User(v)), _) => near(v, start),
            (Some(Length::Box(at)), Some(Length::Box(share))) => near(at / share * (end - start), start),
            _ => true,
        };
        sized && placed
    };
    let [x, y, width, height] = *sides;
    along(x, width, r.left(), r.right()) && along(y, height, r.top(), r.bottom())
}

/// Do `a` and `b` share an area?
fn overlap(a: usvg::NonZeroRect, b: usvg::NonZeroRect) -> bool {
    a.left().max(b.left()) < a.right().min(b.right()) && a.top().max(b.top()) < a.bottom().min(b.bottom())
}

/// [`filter_form`], as usvg's filter.
fn read_on_form(xml: &str) -> Option<Arc<usvg::filter::Filter>> {
    let drawn = with_id(xml, DRAWN_ID)?;
    let svg = format!(
        "<svg xmlns=\"{SVG_NS}\" xmlns:xlink=\"{XLINK_NS}\" width=\"{FORM_SIDE}\" height=\"{FORM_SIDE}\"><defs>{drawn}</defs><rect width=\"{FORM_SIDE}\" height=\"{FORM_SIDE}\" filter=\"url(#{DRAWN_ID})\"/></svg>"
    );
    let tree = usvg::Tree::from_str(&svg, &options()).ok()?;
    first_filter(tree.root())
}

/// Is filter `xml` within the limits of [`SvgFilter::fits`]? Checked before the text is copied.
fn within_size(xml: &str) -> Result<(), String> {
    if !SvgFilter::is_short_enough(xml) {
        let (code, pictures) = (SvgFilter::MAX_XML / 1024, SvgFilter::MAX_PICTURES / 1024);
        return Err(format!("an SVG filter is at most {code} KB without its images, and their data URLs take at most {pictures} KB in all"));
    }
    Ok(())
}

/// Filter `xml` with its `id` changed to `id` (written escaped), up to [`MAX_DRAWN_XML`] bytes.
/// Callers check user input with [`check`] before using the result as a filter.
pub fn with_id(xml: &str, id: &str) -> Option<String> {
    let (before, after) = around_id(xml)?;
    // The value may sit in single quotes: those are escaped too. A tab, line feed or carriage
    // return is written as a character reference, which attribute-value normalization keeps.
    let id = escaped(id).replace('\'', "&apos;").replace('\t', "&#9;").replace('\n', "&#10;").replace('\r', "&#13;");
    Some(format!("{before}{id}{after}"))
}

/// The text of filter `xml`, of up to [`MAX_DRAWN_XML`] bytes, before and after the value of its `id`.
pub fn around_id(xml: &str) -> Option<(&str, &str)> {
    if xml.len() > MAX_DRAWN_XML {
        return None;
    }
    let (wrapped, head) = wrap(xml);
    let doc = read_unsized(xml, &wrapped).ok()?;
    let f = filter_element(&doc).ok()?;
    let at = f.attributes().find(|a| a.name() == "id" && a.namespace().is_none())?.range_value();
    let (start, end) = (at.start.checked_sub(head)?, at.end.checked_sub(head)?);
    Some((xml.get(..start)?, xml.get(end..)?))
}

/// usvg's options for drawing a filter: images only from `data:` URLs, and only the ones
/// [`raster_image_sized`] takes.
fn options() -> usvg::Options<'static> {
    options_with(None, None)
}

/// Take `pixels` from the count `left`: false, leaving it as it is, when fewer are left.
fn take(left: &AtomicU64, pixels: u64) -> bool {
    let mut now = left.load(Ordering::Relaxed);
    loop {
        let Some(rest) = now.checked_sub(pixels) else { return false };
        match left.compare_exchange_weak(now, rest, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return true,
            Err(seen) => now = seen,
        }
    }
}

/// [`options`], also taking the PNG `source` (the object's pixels that [`SvgFilterFx::apply`]
/// gives the filter) whatever its size. The filter's own images share [`MAX_IMAGE_PIXELS`]. An
/// image that exceeds the remaining budget is left out and `over` is set.
fn options_with(source: Option<Arc<Vec<u8>>>, over: Option<Arc<AtomicBool>>) -> usvg::Options<'static> {
    let left = AtomicU64::new(MAX_IMAGE_PIXELS);
    usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |_, data, _| match &source {
                Some(s) if **s == *data => Some(usvg::ImageKind::PNG(data)),
                _ => {
                    let (kind, pixels) = raster_image_sized(data)?;
                    if !take(&left, pixels) {
                        if let Some(o) = &over {
                            o.store(true, Ordering::Relaxed);
                        }
                        return None;
                    }
                    Some(kind)
                }
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    }
}

/// Attributes to set on an element: their names and values.
type Attributes = Vec<(&'static str, String)>;

/// Changes to a filter's XML: the bytes each one replaces, and their new text.
type Edits = Vec<(usize, usize, String)>;

/// Add the changes that set attributes `set` on element `n` of a wrapped filter ([`wrap`], `head`
/// the length of what comes before the filter) to `edits`.
fn set_attributes(n: roxmltree::Node, head: usize, set: Attributes, edits: &mut Edits) -> Option<()> {
    let written = n.document().input_text().get(n.range())?;
    let name_end = n.range().start.checked_sub(head)? + name_end(written)?;
    for (k, v) in set {
        match n.attributes().find(|a| a.name() == k && a.namespace().is_none()) {
            Some(a) => {
                let r = a.range_value();
                edits.push((r.start.checked_sub(head)?, r.end.checked_sub(head)?, v));
            }
            None => edits.push((name_end, name_end, format!(" {k}=\"{v}\""))),
        }
    }
    Some(())
}

/// `xml` with `edits`, which don't overlap, made.
fn edited(xml: &str, mut edits: Edits) -> Option<String> {
    // Of attributes added to one element, the last comes first.
    edits.reverse();
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(xml.len() + edits.iter().map(|e| e.2.len()).sum::<usize>());
    let mut done = 0;
    for (start, end, text) in edits {
        out.push_str(xml.get(done..start)?);
        out.push_str(&text);
        done = end;
    }
    out.push_str(xml.get(done..)?);
    Some(out)
}

/// The attributes that make `region`, in user units, a filter's region; `None` when it isn't finite.
fn region_attributes(region: Rect) -> Option<Attributes> {
    let sides = [("x", region.x0), ("y", region.y0), ("width", region.width()), ("height", region.height())];
    if !sides.iter().all(|(_, v)| v.is_finite()) {
        return None;
    }
    let units = ("filterUnits", "userSpaceOnUse".to_string());
    Some(std::iter::once(units).chain(sides.map(|(k, v)| (k, v.to_string()))).collect())
}

/// Filter `xml` with `region` as its region, and each side of its primitives' subregions that has a unit
/// ([`measured_sides`]) as a number, both in user units. `subregions` holds the subregion of each primitive,
/// `None` for one without an area, or nothing to leave them all as written. A primitive without an area gets a
/// width of zero when a side of it has a unit. Returns `None` when `region` isn't finite, `xml` isn't one filter
/// element, or `subregions` are not as many as its primitives. It doesn't check that the filter can be drawn
/// ([`check`]).
pub fn with_user_regions(xml: &str, region: Option<Rect>, subregions: &[Option<usvg::NonZeroRect>]) -> Option<String> {
    let (wrapped, head) = wrap(xml);
    let doc = roxmltree::Document::parse(&wrapped).ok()?;
    let f = filter_element(&doc).ok()?;
    let mut edits = vec![];
    if let Some(region) = region {
        set_attributes(f, head, region_attributes(region)?, &mut edits)?;
    }
    if !subregions.is_empty() {
        let primitives = primitives_of(f);
        if primitives.len() != subregions.len() {
            return None;
        }
        for (n, r) in primitives.into_iter().zip(subregions) {
            let Some(r) = r else {
                if measured_sides(n).next().is_some() {
                    set_attributes(n, head, vec![("width", "0".to_string())], &mut edits)?;
                }
                continue;
            };
            let sides = [r.x(), r.y(), r.width(), r.height()];
            let set = SIDES.into_iter().zip(sides).filter(|(k, _)| measured_sides(n).any(|m| m == *k)).map(|(k, v)| (k, v.to_string())).collect();
            set_attributes(n, head, set, &mut edits)?;
        }
    }
    edited(xml, edits)
}

/// The attributes of a region or a subregion.
const SIDES: [&str; 4] = ["x", "y", "width", "height"];

/// The sides of the subregion of primitive `n` whose length has a unit, such as a percentage of the viewport,
/// and that usvg reads. A width or height of zero or less is not among them: it disables the primitive in any
/// unit.
pub fn measured_sides(n: roxmltree::Node) -> impl Iterator<Item = &'static str> {
    let measured = move |k: &&'static str| {
        let length = n.attribute(*k).and_then(|v| <svgtypes::Length as std::str::FromStr>::from_str(v).ok());
        length.is_some_and(|l| l.unit != svgtypes::LengthUnit::None && (l.number > 0.0 || matches!(*k, "x" | "y")))
    };
    SIDES.into_iter().filter(measured)
}

/// Filter `xml` (a rebuilt one, [`rebuilt`]) whose primitives are in units of the object's box, with `region`
/// and the lengths that usvg measures against that box written in user units for an object whose box is `b`.
/// `None` when `b` has no size, or when a side of the region or of a subregion is not finite.
fn in_user_units(xml: &str, region: Rect, b: Rect) -> Option<String> {
    if !(b.width() > 0.0 && b.height() > 0.0) {
        return None;
    }
    let (wrapped, head) = wrap(xml);
    let doc = roxmltree::Document::parse(&wrapped).ok()?;
    let f = filter_element(&doc).ok()?;
    let mut set = region_attributes(region)?;
    set.push(("primitiveUnits", "userSpaceOnUse".to_string()));
    let mut edits = vec![];
    set_attributes(f, head, set, &mut edits)?;
    for n in primitives_of(f) {
        set_attributes(n, head, user_lengths(n, b)?, &mut edits)?;
    }
    edited(xml, edits)
}

/// Filter `xml` (a rebuilt one, [`rebuilt`]) whose primitives are in units of the object's box, with each side
/// that an `feFlood` or `feImage` leaves out set to that of `region`, the filter's region in those units. That is
/// the default in Filter Effects (<https://www.w3.org/TR/filter-effects-1/#FilterPrimitiveSubRegion>), but some
/// SVG viewers take the object's box for these two. `None` when a side of `region` isn't finite.
fn with_region_sides(xml: &str, region: [f64; 4]) -> Option<String> {
    if !region.iter().all(|v| v.is_finite()) {
        return None;
    }
    let (wrapped, head) = wrap(xml);
    let doc = roxmltree::Document::parse(&wrapped).ok()?;
    let f = filter_element(&doc).ok()?;
    let mut edits = vec![];
    for n in primitives_of(f).into_iter().filter(|n| matches!(n.tag_name().name(), "feFlood" | "feImage")) {
        let left_out = |k: &str| n.attribute(k).and_then(boxes_of).is_none();
        let set = SIDES.into_iter().zip(region).filter(|(k, _)| left_out(k)).map(|(k, v)| (k, v.to_string())).collect();
        set_attributes(n, head, set, &mut edits)?;
    }
    edited(xml, edits)
}

/// How many boxes `v`, a side of a region or a subregion in units of the object's box, is as usvg reads it: a
/// percentage as that share of the box, and a length with another unit as its number of user units. `None` when
/// `v` isn't a length: usvg then ignores the side.
fn boxes_of(v: &str) -> Option<f64> {
    use svgtypes::LengthUnit as Unit;
    let l = <svgtypes::Length as std::str::FromStr>::from_str(v).ok()?;
    // A filter holds no font size, so usvg measures em and ex against that of its options.
    let em = || f64::from(options().font_size);
    let per_unit = match l.unit {
        Unit::None | Unit::Px => 1.0,
        Unit::Percent => return Some(l.number / 100.0),
        Unit::Em => em(),
        Unit::Ex => em() / 2.0,
        Unit::In => 96.0,
        Unit::Cm => 96.0 / 2.54,
        Unit::Mm => 96.0 / 25.4,
        Unit::Pt => 96.0 / 72.0,
        Unit::Pc => 16.0,
    };
    Some(l.number * per_unit)
}

/// The lengths of primitive `n` in units of the box `b` as attributes in user units ([`in_user_units`]).
/// `None` when a side of its subregion is not finite there.
fn user_lengths(n: roxmltree::Node, b: Rect) -> Option<Attributes> {
    let (w, h) = (b.width(), b.height());
    let mut set: Attributes = vec![];
    for (k, from, size) in [("x", b.x0, w), ("y", b.y0, h), ("width", 0.0, w), ("height", 0.0, h)] {
        if let Some(boxes) = n.attribute(k).and_then(boxes_of) {
            let v = from + boxes * size;
            if !v.is_finite() {
                return None;
            }
            set.push((k, v.to_string()));
        }
    }
    let pair = |k: &str| match numbers(n.attribute(k)?)?.as_slice() {
        [v] => Some((*v, *v)),
        [x, y] => Some((*x, *y)),
        _ => None,
    };
    for k in ["stdDeviation", "kernelUnitLength"] {
        if let Some((x, y)) = pair(k) {
            set.push((k, format!("{} {}", x * w, y * h)));
        }
    }
    if n.tag_name().name() == "feMorphology" {
        // usvg reads a radius of zero, a negative one and none at all as 1.
        let (x, y) = pair("radius").filter(|(x, y)| *x >= 0.0 && *y >= 0.0).unwrap_or((1.0, 1.0));
        let radius = |v: f64| if v == 0.0 { 1.0 } else { v };
        set.push(("radius", format!("{} {}", radius(x) * w, radius(y) * h)));
    }
    for (k, size) in [("dx", w), ("dy", h), ("scale", (w + h) / 2.0)] {
        if let Some(v) = n.attribute(k).and_then(|v| <svgtypes::Number as std::str::FromStr>::from_str(v).ok()) {
            set.push((k, (v.0 * size).to_string()));
        }
    }
    Some(set)
}

/// The canvas a filter runs on, for writing its lengths so that resvg, which draws in whole
/// pixels, rounds them to the nearest ones.
struct Canvas {
    /// Filter user space → the canvas.
    outer: Affine,
    /// The filter's region in user space.
    region: Rect,
    /// The part of `region` that the result is cut to afterwards ([`SvgFilterFx::cut_in`]).
    cut: Rect,
    /// Is it cut to the last primitive's subregion along x, and along y ([`cut_of`])?
    cut_by_last: [bool; 2],
    /// The size of what a primitive's `dx` and `dy` are fractions of: the object's box, or one unit.
    unit: (f64, f64),
    /// Are the region and the primitives' subregions put on the canvas's whole pixels too?
    placed: bool,
}

impl Canvas {
    /// Filter `xml` (a rebuilt one, [`rebuilt`]) with its offsets, and its region and subregions
    /// when `placed`, written for the canvas.
    fn written(&self, xml: &str) -> Option<String> {
        let (wrapped, head) = wrap(xml);
        let doc = roxmltree::Document::parse(&wrapped).ok()?;
        let f = filter_element(&doc).ok()?;
        let mut edits = vec![];
        if self.placed {
            set_attributes(f, head, region_attributes(covering(self.region, self.outer))?, &mut edits)?;
        }
        let primitives = primitives_of(f);
        let last = primitives.last();
        let along = subregions(&primitives, "x", "width").into_iter().zip(subregions(&primitives, "y", "height"));
        for ((n, tiled), (x, y)) in primitives.iter().zip(tiled(&primitives)).zip(along) {
            set_attributes(*n, head, self.offsets(*n), &mut edits)?;
            if self.placed {
                let others = if tiled { Lines::Size } else { Lines::Nearest };
                let lines = self.cut_by_last.map(|cut| if cut && Some(n) == last { Lines::Around } else { others });
                // A tile whose size comes from the results it is made of gets that size as its own:
                // on the pixels nearest to each of them, their union can have another.
                let sides = if tiled && n.tag_name().name() != "feOffset" { [x, y] } else { own_sides(*n) };
                set_attributes(*n, head, self.subregion(sides, lines), &mut edits)?;
            }
        }
        edited(xml, edits)
    }

    /// Filter `xml` (a rebuilt one, [`rebuilt`]) with a subregion around `region`, the filter's, on
    /// its last primitive, which had none and read the source: without it, one that only reads
    /// results is cut to theirs. The primitive's lengths are measured from `origin`.
    fn uncut(&self, xml: &str, region: Rect, origin: Point) -> Option<String> {
        let (wrapped, head) = wrap(xml);
        let doc = roxmltree::Document::parse(&wrapped).ok()?;
        let last = *primitives_of(filter_element(&doc).ok()?).last()?;
        let room = edge_room(self.outer);
        let around = region.inflate(region.width() + room, region.height() + room);
        let sides = [
            ("x", (around.x0 - origin.x) / self.unit.0),
            ("y", (around.y0 - origin.y) / self.unit.1),
            ("width", around.width() / self.unit.0),
            ("height", around.height() / self.unit.1),
        ];
        if !sides.iter().all(|(_, v)| v.is_finite()) {
            return None;
        }
        let mut edits = vec![];
        set_attributes(last, head, sides.map(|(k, v)| (k, v.to_string())).into(), &mut edits)?;
        edited(xml, edits)
    }

    /// The `dx` and `dy` that move the input of primitive `n`, an `feOffset` or `feDropShadow`, by
    /// the nearest whole pixels along the canvas's rows and columns: resvg drops what is left of a
    /// pixel, and moves it along them also when the user space is turned on the canvas.
    fn offsets(&self, n: roxmltree::Node) -> Attributes {
        let default = match n.tag_name().name() {
            "feOffset" => 0.0,
            "feDropShadow" => 2.0,
            _ => return vec![],
        };
        let number = |v| <svgtypes::Number as std::str::FromStr>::from_str(v).ok();
        let [dx, dy] = ["dx", "dy"].map(|k| n.attribute(k).and_then(number).map_or(default, |v| v.0));
        let [a, b, c, d, _, _] = self.outer.as_coeffs();
        let (ux, uy) = self.unit;
        let moved = [dx * (a * ux) + dy * (c * uy), dx * (b * ux) + dy * (d * uy)];
        // The pixels a unit is, along the rows and the columns, as resvg measures them.
        [("dx", moved[0], a.hypot(c) * ux), ("dy", moved[1], b.hypot(d) * uy)]
            .into_iter()
            .filter_map(|(k, moved, pixels)| {
                let whole = moved.round();
                // A quarter of a pixel more keeps it from rounding to the pixel before.
                let v = if whole == 0.0 { 0.0 } else { (whole + 0.25 * whole.signum()) / pixels };
                v.is_finite().then(|| (k, v.to_string()))
            })
            .collect()
    }

    /// A primitive's subregion on whole pixels of the canvas, its sides along x and along y at
    /// `lines` ([`on_lines`]). Sides that the canvas's lines don't run along stay as they are.
    fn subregion(&self, [x, y]: [Option<(f64, f64)>; 2], lines: [Lines; 2]) -> Attributes {
        let mut set = vec![];
        let [within_x, within_y] = lines.map(|l| if l == Lines::Size { self.region } else { self.cut });
        for (sides, from, size, within, lines, map) in [
            (x, "x", "width", (within_x.x0, within_x.x1), lines[0], along_axis(self.outer, 0)),
            (y, "y", "height", (within_y.y0, within_y.y1), lines[1], along_axis(self.outer, 1)),
        ] {
            let (Some(sides), Some(map)) = (sides, map) else { continue };
            let (lo, hi) = on_lines(sides, within, lines, map);
            if spans(lo, hi - lo) {
                set.extend([(from, lo.to_string()), (size, (hi - lo).to_string())]);
            }
        }
        set
    }
}

/// Which lines between the canvas's pixels a primitive's subregion goes to, at least a pixel apart.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lines {
    /// Those around every pixel it touches: the result is cut to it afterwards.
    Around,
    /// The nearest one to each side, but around the pixel that a side on the edge of the result's
    /// cut, or past it, lies in.
    Nearest,
    /// As far apart as its size to the nearest pixel, since an `feTile` repeats its input at that
    /// size; `Around` for one as large as the filter's region.
    Size,
}

/// How near to a line between the canvas's pixels a side lies on it, in pixels.
const ON_LINE: f64 = 1e-6;

/// The last line between the canvas's pixels at or before `v`.
fn line_before(v: f64) -> f64 {
    (v + ON_LINE).floor()
}

/// The first line between the canvas's pixels at or after `v`.
fn line_after(v: f64) -> f64 {
    (v - ON_LINE).ceil()
}

/// `sides` of a primitive's subregion along an axis of filter user space, which `(k, t)` maps to
/// `k * v + t` on the canvas, moved to `lines` between its pixels; `within` holds the sides along
/// that axis of what the result is cut to or, for [`Lines::Size`], of the filter's region. Each is
/// written a quarter of a pixel inside its line, as [`region_over`] does.
fn on_lines(sides: (f64, f64), within: (f64, f64), lines: Lines, (k, t): (f64, f64)) -> (f64, f64) {
    let ordered = |a: f64, b: f64| (a.min(b), a.max(b));
    let on_canvas = |(a, b): (f64, f64)| ordered(k * a + t, k * b + t);
    let ((from, to), (first, end)) = (on_canvas(sides), on_canvas(within));
    let (starts, ends) = (from <= first + ON_LINE, to >= end - ON_LINE);
    let around = (line_before(from), line_after(to));
    let (mut lo, mut hi) = match lines {
        Lines::Size if !(starts && ends) => {
            let size = (to - from).round().max(1.0);
            let cells = (line_before(first), line_after(end));
            // resvg can't tile an input that reaches past the pixels it runs on: one that lies
            // on them stays there.
            let fits = around.0 >= cells.0 && around.1 <= cells.1;
            let lo = if fits { from.round().min(cells.1 - size) } else { from.round() };
            (lo, lo + size)
        }
        Lines::Nearest => (if starts { line_before(from) } else { from.round() }, if ends { line_after(to) } else { to.round() }),
        Lines::Around | Lines::Size => around,
    };
    if hi <= lo {
        lo = (0.5 * (from + to)).floor();
        hi = lo + 1.0;
    }
    ordered((lo + 0.25 - t) / k, (hi - 0.25 - t) / k)
}

/// Does a length `size` from `from` have a size as usvg measures it?
fn spans(from: f64, size: f64) -> bool {
    let (from, size) = (from as f32, size as f32);
    from.is_finite() && size > 0.0 && (from + size).is_finite() && from + size > from
}

/// Where primitive `n` starts and ends along an axis, by its attributes `from` and `size`, in user
/// units. `None` when it has only one of them, and when one isn't a length in user units that usvg
/// reads as [`region_length`] does.
fn sides_of(n: roxmltree::Node, from: &str, size: &str) -> Option<(f64, f64)> {
    let length = |k: &str| {
        let v = n.attribute(k).filter(|v| !v.contains(char::is_whitespace))?;
        match region_length(Some(v), 0.0, true) {
            Length::User(v) => Some(v),
            Length::Box(_) => None,
        }
    };
    let (from, size) = (length(from)?, length(size)?);
    spans(from, size).then_some((from, from + size))
}

/// The sides, along x and along y, of the subregion that resvg cuts the result of primitive `n` to,
/// in user units; `None` along an axis where `n` doesn't set both: it then takes them from the results
/// it reads or the filter's region. resvg doesn't cut an `feOffset`, and fits an `feImage` to its
/// subregion.
fn own_sides(n: roxmltree::Node) -> [Option<(f64, f64)>; 2] {
    if matches!(n.tag_name().name(), "feOffset" | "feImage") {
        return [None; 2];
    }
    [sides_of(n, "x", "width"), sides_of(n, "y", "height")]
}

/// The sides that the last primitive of filter `f` cuts the result to ([`own_sides`]). None when that
/// primitive sets an `x`, `y`, `width` or `height` that can't be read here.
fn cut_of(f: roxmltree::Node) -> [Option<(f64, f64)>; 2] {
    let read = |n: &roxmltree::Node| {
        [("x", "width"), ("y", "height")].into_iter().all(|(from, size)| {
            let whole = !n.has_attribute(from) && !n.has_attribute(size);
            whole || sides_of(*n, from, size).is_some()
        })
    };
    primitives_of(f).last().filter(|n| read(n)).map_or([None; 2], |n| own_sides(*n))
}

/// Do the axes of the user space that `outer` maps to a canvas run along the canvas's rows and
/// columns? Not in a turned view.
fn lines_up(outer: Affine) -> bool {
    let [a, b, c, d, _, _] = outer.as_coeffs().map(f64::abs);
    (b + c).min(a + d) <= 1e-9 * (a + b + c + d)
}

/// The map `(k, t)` from `v` along `axis` (0 for x, 1 for y) of filter user space to `k * v + t`
/// along the canvas's rows or columns, whichever that axis runs along; `None` when it runs along
/// neither ([`lines_up`]).
fn along_axis(outer: Affine, axis: usize) -> Option<(f64, f64)> {
    let [a, b, c, d, e, f] = outer.as_coeffs();
    let (across, down) = if axis == 0 { (a, b) } else { (c, d) };
    lines_up(outer).then_some(if across.abs() > down.abs() { (across, e) } else { (down, f) })
}

/// How far a region that runs along neither the rows nor the columns of the canvas is grown on each
/// side, in user units: resvg takes the upright box around it from the whole pixel it starts in,
/// with its size rounded up, so the box can end up to a pixel short. A pixel and a half covers that
/// and the half pixel past its edge that its enlarged result is drawn from.
fn edge_room(outer: Affine) -> f64 {
    let [a, b, c, d, _, _] = outer.as_coeffs();
    1.5 / a.hypot(c).min(b.hypot(d))
}

/// The region written into a filter so that resvg runs it on every canvas pixel that `region`
/// (filter user space) touches; `region` itself when it has no size.
fn covering(region: Rect, outer: Affine) -> Rect {
    if let Some(cells) = whole_pixels(region, outer) {
        return region_over(cells, outer);
    }
    if lines_up(outer) || region.width() <= 0.0 || region.height() <= 0.0 {
        return region;
    }
    let room = edge_room(outer);
    region.inflate(room, room)
}

/// The whole pixels that `region` (filter user space) touches on the canvas that `outer` maps it to.
/// `None` for a region without a size, and when its sides don't run along the canvas's rows and
/// columns ([`lines_up`]).
fn whole_pixels(region: Rect, outer: Affine) -> Option<Rect> {
    let r = outer.transform_rect_bbox(region);
    let (x0, y0) = (line_before(r.x0), line_before(r.y0));
    let cells = || Rect::new(x0, y0, line_after(r.x1).max(x0 + 1.0), line_after(r.y1).max(y0 + 1.0));
    (lines_up(outer) && region.width() > 0.0 && region.height() > 0.0).then(cells)
}

/// The region, in filter user space, for which resvg runs a filter on exactly the canvas pixels
/// `cells` ([`whole_pixels`]). It rounds a region's corner down and its size up, which cuts one
/// that starts inside a pixel short on its right and bottom; a quarter of a pixel off each side
/// keeps both from rounding past `cells`.
fn region_over(cells: Rect, outer: Affine) -> Rect {
    outer.inverse().transform_rect_bbox(cells.inset(-0.25))
}

/// Repeat the outermost pixels of `cells`, the pixels of `canvas` that a filter ran on, once around
/// them: enlarged, its result then keeps its strength up to the region's edges, which cut it.
fn repeat_edges(canvas: &mut tiny_skia::Pixmap, cells: Rect) {
    let (w, h) = (canvas.width() as usize, canvas.height() as usize);
    let (x0, y0) = (cells.x0.max(0.0) as usize, cells.y0.max(0.0) as usize);
    let (x1, y1) = ((cells.x1.max(0.0) as usize).min(w), (cells.y1.max(0.0) as usize).min(h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let data = canvas.data_mut();
    let mut copy = |from: usize, to: usize, count: usize| data.copy_within(from * 4..(from + count) * 4, to * 4);
    for row in (y0..y1).map(|y| y * w) {
        if x0 > 0 {
            copy(row + x0, row + x0 - 1, 1);
        }
        if x1 < w {
            copy(row + x1 - 1, row + x1, 1);
        }
    }
    let (left, right) = (x0.saturating_sub(1), (x1 + 1).min(w));
    if y0 > 0 {
        copy(y0 * w + left, (y0 - 1) * w + left, right - left);
    }
    if y1 < h {
        copy((y1 - 1) * w + left, y1 * w + left, right - left);
    }
}

/// Does resvg need the object's box and the region of filter `f` as they are, not on the pixels of
/// a coarser canvas? `true` when a primitive takes a size from the box
/// (`primitiveUnits="objectBoundingBox"`) or from the region (an `feImage`, an `feTurbulence` that
/// stitches its tiles, and one with only one of `x` and `width` or of `y` and `height`, whose other
/// side comes from the results it reads or the region), and when a side of the region is a length with a
/// unit in the object's box or has a space in it.
fn fitted(f: roxmltree::Node, user: bool) -> bool {
    let sized_by_region = |n: roxmltree::Node| {
        let one_of = |at: &str, size: &str| n.has_attribute(at) != n.has_attribute(size);
        n.tag_name().name() == "feImage" || n.attribute("stitchTiles") == Some("stitch") || one_of("x", "width") || one_of("y", "height")
    };
    let read_apart = |v: &str| v.contains(char::is_whitespace) || (!user && v.ends_with(|c: char| c.is_ascii_alphabetic()));
    f.attribute("primitiveUnits").is_some_and(|u| u.trim() == "objectBoundingBox")
        || f.children().any(sized_by_region)
        || f.attribute("filterUnits").is_some_and(|u| u != u.trim())
        || ["x", "y", "width", "height"].iter().any(|k| f.attribute(*k).is_some_and(read_apart))
}

/// Does `g` or a group in it carry a filter?
fn has_filter(g: &usvg::Group) -> bool {
    !g.filters().is_empty() || g.children().iter().any(|n| matches!(n, usvg::Node::Group(g) if has_filter(g)))
}

/// A length of a filter region.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Length {
    /// In user units.
    User(f64),
    /// A fraction of the object's box.
    Box(f64),
}

/// A length of a filter region, whose default is the fraction `default`: in the object's bounding
/// box (`user` false), as many boxes as usvg reads ([`boxes_of`]), and the default for anything else; in user
/// space, a number or an absolute length (px, pt, pc, in, cm, mm) in user units. In user
/// space a percentage, a length in em or ex, and a missing or unreadable length are measured
/// against the object's box as well (the effect has no viewport or font of its own): a
/// percentage as that share of the box, the others as the default.
fn region_length(v: Option<&str>, default: f64, user: bool) -> Length {
    let Some(v) = v.map(str::trim) else { return Length::Box(default) };
    if !user {
        return Length::Box(boxes_of(v).filter(|n| n.is_finite()).unwrap_or(default));
    }
    // Relative to the font (before the number is read: `e` also starts an exponent).
    if v.ends_with("em") || v.ends_with("ex") {
        return Length::Box(default);
    }
    let split = v.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))).unwrap_or(v.len());
    let (number, unit) = v.split_at(split);
    let Some(number) = number.parse::<f64>().ok().filter(|n| n.is_finite()) else { return Length::Box(default) };
    let per_unit = match unit.trim() {
        "%" => return Length::Box(number * 0.01),
        "" | "px" => 1.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        _ => return Length::Box(default),
    };
    Length::User(number * per_unit)
}

/// An SVG filter effect: the filter's XML, how many points one of its units is, where its user
/// space's origin lies in the document, which way its axes point, and its region.
#[derive(Clone, Debug, PartialEq)]
pub struct SvgFilterFx {
    /// The filter as it is drawn and written ([`rebuilt`]).
    xml: Arc<str>,
    scale: f64,
    origin: Vec2,
    /// The directions of the user space's axes in the document, before `scale` ([`axes_param`]):
    /// the identity unless the user space is turned, skewed or scaled unevenly.
    axes: Affine,
    /// Its region (filter effects region): x, y, width, height.
    region: [Length; 4],
    /// Is the region in user space with a length measured against the object's box? It is then
    /// written into the filter before it is drawn or written ([`Self::with_region`]).
    measured: bool,
    /// The largest `feMorphology` radius or `kernelUnitLength`, and the largest `stdDeviation`, in
    /// user units.
    window: f64,
    blur: f64,
    /// `primitiveUnits="objectBoundingBox"`: those lengths are fractions of the object's box.
    box_units: bool,
    /// Does it have an `feDropShadow` in those units? SVG output writes such a filter in user units: a
    /// viewer's box leaves out the strokes, and has no size for a level line.
    boxed_shadow: bool,
    /// Does resvg need the object's box and the region as they are ([`fitted`])?
    fitted: bool,
    needs_input: bool,
    /// Does a blur reach its result ([`blurs_result`])?
    blurs: bool,
    /// Does it draw the same whichever way the pixels it runs on are turned ([`runs_any_way`])?
    any_way: bool,
    /// The edit that leaves out the object when it is drawn unchanged over the rest of the result
    /// ([`under_source`]): on coarser pixels, or ones turned against the raster's, the filter runs
    /// without that layer, and the object is drawn over its result at the raster's own pixels.
    under: Option<Box<Under>>,
    /// The sides, in user units, that the last primitive cuts the result to ([`cut_of`]).
    cut: [Option<(f64, f64)>; 2],
}

/// The edit that removes a filter's top layer ([`under_source`]).
#[derive(Clone, Debug, PartialEq)]
struct Under {
    /// The bytes to replace in the filter's XML.
    cut: std::ops::Range<usize>,
    put: String,
    /// Does the last primitive composite in linear RGB (`color-interpolation-filters`)?
    linear: bool,
    /// How many primitives the filter has after the edit.
    primitives: usize,
}

/// The edit that removes the top layer from filter `f` of a wrapped filter ([`wrap`], `head` the
/// length of what comes before `f`) when its result is `SourceGraphic` drawn over the rest: the
/// last `feMergeNode` of a last `feMerge` that keeps another node, a last `feComposite` (`over`) or
/// `feBlend` (`normal`) whose `in` is `SourceGraphic`, replaced by its `in2`, or a last
/// `feDropShadow` of `SourceGraphic`, replaced by its shadow ([`write_shadow`]). Attribute values are
/// matched as written, as usvg reads them. `None` for any other filter, when that last primitive has
/// a subregion of its own (`x`, `y`, `width` or `height`), when its `color-interpolation-filters` is
/// neither `sRGB` nor `linearRGB` (the default), and for a shadow in units of the object's box
/// (`box_units`), to which usvg would cut the shadow's flood.
fn under_source(f: roxmltree::Node, head: usize, box_units: bool) -> Option<Under> {
    let last = f.children().rfind(roxmltree::Node::is_element)?;
    if ["x", "y", "width", "height"].iter().any(|a| last.has_attribute(*a)) {
        return None;
    }
    let linear = match [last, f].into_iter().find_map(|n| n.attribute("color-interpolation-filters").filter(|v| *v != "inherit")) {
        None | Some("linearRGB") => true,
        Some("sRGB") => false,
        Some(_) => return None,
    };
    let before = f.children().filter(roxmltree::Node::is_element).skip(1).count();
    let source = |n: roxmltree::Node| n.attribute("in") == Some("SourceGraphic");
    let normal = |a: Option<&str>, default: &str, wanted: &str| a.unwrap_or(default) == wanted;
    // What to put in place of what, and how many primitives there are then in place of the last one.
    let (cut, put, instead) = match last.tag_name().name() {
        "feMerge" => {
            let nodes: Vec<_> = last.children().filter(roxmltree::Node::is_element).collect();
            let top = nodes.last().copied().filter(|n| source(*n))?;
            (nodes.len() >= 2).then_some((top.range(), String::new(), 1))?
        }
        "feComposite" if source(last) && normal(last.attribute("operator"), "over", "over") => (last.range(), kept_input(last), 1),
        "feBlend" if source(last) && normal(last.attribute("mode"), "normal", "normal") => (last.range(), kept_input(last), 1),
        // The first primitive reads the source without an `in` too.
        "feDropShadow" if !box_units && (source(last) || (before == 0 && !last.has_attribute("in"))) => {
            let mut shadow = String::new();
            write_shadow(last, "SourceGraphic", ("vcOffset", "vcShadow"), &mut shadow);
            (last.range(), shadow, 4)
        }
        _ => return None,
    };
    let cut = cut.start.checked_sub(head)?..cut.end.checked_sub(head)?;
    Some(Under { cut, put, linear, primitives: before + instead })
}

/// The `in2` of a last `feComposite` or `feBlend`, as the one node of an `feMerge` that passes it
/// on unchanged (no `in2`: the previous result, as for the node), in the primitive's own
/// `color-interpolation-filters` when it has one.
fn kept_input(n: roxmltree::Node) -> String {
    let space = space_attribute(n);
    match n.attribute("in2") {
        Some(i) => format!("<feMerge{space}><feMergeNode in=\"{}\"/></feMerge>", escaped(i)),
        None => format!("<feMerge{space}><feMergeNode/></feMerge>"),
    }
}

/// The `scale` of an SVG filter effect's parameters `p`, kept within 0.001..1000: 1 when absent.
fn scale_param(p: &Value) -> f64 {
    num(p, "scale", 1.0).clamp(1e-3, 1e3)
}

/// The `origin` of an SVG filter effect's parameters `p`: `[x, y]` in points, `[0, 0]` when absent.
fn origin_param(p: &Value) -> Vec2 {
    let at = |i: usize| p.get("origin").and_then(|o| o.get(i)).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0);
    Vec2::new(at(0), at(1))
}

/// The largest magnitude of an entry of an SVG filter effect's `axes`.
pub const MAX_AXIS: f64 = 1000.0;

/// The smallest magnitude of the determinant of an SVG filter effect's `axes`.
pub const MIN_AXES_DET: f64 = 0.001;

/// The `axes` of an SVG filter effect's parameters `p`: `[a, b, c, d]`, the document directions
/// of one unit along the filter's x axis (`[a, b]`) and its y axis (`[c, d]`), before `scale`.
/// The identity when absent; `None` when it isn't four numbers from -[`MAX_AXIS`] to [`MAX_AXIS`]
/// whose determinant is at least [`MIN_AXES_DET`] across ([`valid_axes`]).
fn axes_param(p: &Value) -> Option<Affine> {
    match p.get("axes") {
        None | Some(Value::Null) => Some(Affine::IDENTITY),
        Some(v) => valid_axes(v),
    }
}

/// `v` as the linear map of an SVG filter effect's `axes` ([`axes_param`]), when it is one.
pub fn valid_axes(v: &Value) -> Option<Affine> {
    let n: Vec<f64> = v.as_array()?.iter().map(Value::as_f64).collect::<Option<_>>()?;
    axes_of(<[f64; 4]>::try_from(n).ok()?)
}

/// `[a, b, c, d]` as the linear map of an SVG filter effect's `axes`, when the effect takes it ([`valid_axes`]).
fn axes_of([a, b, c, d]: [f64; 4]) -> Option<Affine> {
    let det = a * d - b * c;
    ([a, b, c, d].iter().all(|v| v.is_finite() && v.abs() <= MAX_AXIS) && det.abs() >= MIN_AXES_DET).then(|| Affine::new([a, b, c, d, 0.0, 0.0]))
}

/// A filter's user space as the SVG filter effect stores it ([`user_space`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserSpace {
    /// The effect's `scale`.
    pub scale: f64,
    /// The effect's `origin`.
    pub origin: [f64; 2],
    /// The effect's `axes`; `None` when the axes are the document's.
    pub axes: Option<[f64; 4]>,
}

/// `ts`, a user space mapped to the document, as the SVG filter effect's `scale` (the square root
/// of its area scale), `origin` and, when it turns, skews or scales unevenly, `axes`. `None` when
/// it can't be stored: not finite, `scale` outside 0.001..1000, or `axes` the effect refuses
/// ([`valid_axes`]).
pub fn user_space(ts: Affine) -> Option<UserSpace> {
    let [a, _, _, _, e, f] = ts.as_coeffs();
    if !ts.is_finite() {
        return None;
    }
    let scale = ts.determinant().abs().sqrt();
    if !(0.001..=1000.0).contains(&scale) {
        return None;
    }
    let axes = stored_axes(ts, scale)?;
    Some(UserSpace { scale: if axes.is_some() { scale } else { a }, origin: [e, f], axes })
}

/// The `axes` of user space `ts` (its linear part divided by its `scale`): `Some(None)` when they
/// are the document's, `None` when the effect refuses them ([`axes_of`]). Turns that add up to a
/// whole one leave rounding errors in the axes, which still count as the document's.
fn stored_axes(ts: Affine, scale: f64) -> Option<Option<[f64; 4]>> {
    let [a, b, c, d, _, _] = ts.as_coeffs();
    let upright = b.abs().max(c.abs()) <= 1e-12 * scale && a > 0.0 && (a - d).abs() <= 1e-9 * a.max(1.0);
    // Upright axes that hold a size of their own are kept.
    if upright && (a - scale).abs() <= 1e-6 * scale {
        return Some(None);
    }
    let axes = [a, b, c, d].map(|v| v / scale);
    axes_of(axes).map(|_| Some(axes))
}

/// Has an SVG filter effect with parameters `p` a filter to draw ([`SvgFilterFx::parse`])? Not when
/// its `xml` is empty, as after its filter was deleted from the document.
pub(crate) fn draws(p: &Value) -> bool {
    axes_param(p).is_some() && checked(text(p, "xml", "")).is_some()
}

/// Map the user space of `e`, an SVG filter effect, by `a`: the filter then paints what it painted
/// before, moved, turned, reflected and scaled by `a`. A move changes `origin` alone. The size of the
/// space, the square root of its area scale, stops at 0.001 and 1000 (at 0.001 when `a` flattens the
/// space), or at the size it had when `scale` and `axes` together held one past that limit: `scale`
/// then holds as much of it as it can, and `axes` the rest. When the effect would refuse the new
/// `axes` ([`valid_axes`]), they hold the size they had; when it refuses those too, `scale` is the
/// least one that brings every number of the `axes` within [`MAX_AXIS`], also for a size below 0.001,
/// which then stays as `a` makes it; and when it refuses even those, they keep their values and `a`
/// scales `scale` alone. An `a` that takes the space to one that isn't finite, or an `e` with `axes`
/// the effect refuses, leaves `e` as it is.
pub(crate) fn map_user_space(e: &mut vectorcraft_doc::Effect, a: Affine) {
    let Some(axes) = axes_param(&e.params) else { return };
    let own = scale_param(&e.params);
    let mapped = a * Affine::translate(origin_param(&e.params)) * Affine::scale(own) * axes;
    let size = mapped.determinant().abs().sqrt();
    let Some(p) = e.params.as_object_mut().filter(|_| mapped.is_finite() && size.is_finite()) else { return };
    let origin = mapped.translation();
    p.insert("origin".into(), serde_json::json!([origin.x, origin.y]));
    if a.with_translation(Vec2::ZERO) == Affine::IDENTITY {
        return;
    }
    let had = own * axes.determinant().abs().sqrt();
    let kept = size.clamp(had.min(1e-3), had.max(1e3));
    let space = mapped * Affine::scale(kept / size);
    let whole = kept.clamp(1e-3, 1e3);
    let alone = (own * a.determinant().abs().sqrt()).clamp(1e-3, 1e3);
    // A space squeezed below the least size is stored as it is here: brought up to that size, its
    // long side would be longer than `a` makes it.
    let exact = if size < kept { mapped } else { space };
    let [x0, x1, y0, y1, _, _] = exact.as_coeffs();
    let widest = [x0, x1, y0, y1].iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    // A hair more than the quotient, so that rounding leaves no number past the limit.
    let fitting = (widest / MAX_AXIS * (1.0 + 1e-12)).clamp(whole, 1e3);
    let stored = [(space, whole), (space, alone), (exact, fitting)].into_iter().find_map(|(space, scale)| Some((scale, stored_axes(space, scale)?)));
    p.insert("scale".into(), serde_json::json!(stored.map_or(alone, |(scale, _)| scale)));
    match stored {
        Some((_, Some(axes))) => _ = p.insert("axes".into(), serde_json::json!(axes)),
        Some((_, None)) => _ = p.remove("axes"),
        None => {}
    }
}

/// The longest a unit vector becomes under the linear part of `a` (its largest singular value).
fn stretch(a: Affine) -> f64 {
    let [a, b, c, d, _, _] = a.as_coeffs();
    let sum = a * a + b * b + c * c + d * d;
    let det = a * d - b * c;
    (0.5 * (sum + (sum * sum - 4.0 * det * det).max(0.0).sqrt())).sqrt()
}

/// The share of a raster pixel, `space.px` points wide, that a pixel of the Document Raster Effects
/// resolution is (at most 1).
fn raster_resolution(space: &PixelSpace) -> f64 {
    if space.line.is_finite() && space.line > 0.0 && space.px.is_finite() && space.px > 0.0 { (space.px / space.line).min(1.0) } else { 1.0 }
}

/// How many times the raster's pixels a turned filter's canvas may hold ([`SvgFilterFx::turned_canvas`]).
const TURNED_ROOM: f64 = 4.0;

impl SvgFilterFx {
    /// The effect's parameters `p` (defaults merged in): `xml`, the `<filter>` element, `scale`,
    /// `origin` and `axes`. `None` when `xml` isn't a filter [`check`] takes, or `axes` isn't
    /// valid ([`axes_param`]), however the effect came to hold it (an opened file, a script): the
    /// object is then drawn, printed and exported without it.
    pub(crate) fn parse(p: &Value) -> Option<Self> {
        let axes = axes_param(p)?;
        let xml = checked(text(p, "xml", ""))?;
        let (wrapped, head) = wrap(&xml);
        let doc = roxmltree::Document::parse(&wrapped).ok()?;
        let f = filter_element(&doc).ok()?;
        let user = f.attribute("filterUnits").is_some_and(|u| u.trim() == "userSpaceOnUse");
        let region = [("x", -0.1), ("y", -0.1), ("width", 1.2), ("height", 1.2)].map(|(k, d)| region_length(f.attribute(k), d, user));
        let measured = user && region.iter().any(|l| matches!(l, Length::Box(_)));
        let largest = |attrs: &[&str]| {
            f.descendants()
                .flat_map(|n| attrs.iter().filter_map(move |a| n.attribute(*a)))
                .filter_map(numbers)
                .flatten()
                .map(f64::abs)
                .fold(0.0, f64::max)
        };
        let window = largest(&["radius", "kernelUnitLength"]);
        let blur = f.children().filter_map(deviations).map(|(x, y)| x.max(y)).fold(0.0, f64::max);
        let box_units = f.attribute("primitiveUnits").is_some_and(|u| u.trim() == "objectBoundingBox");
        let boxed_shadow = box_units && f.children().any(|n| n.tag_name().name() == "feDropShadow");
        let fitted = fitted(f, user);
        let scale = scale_param(p);
        let under = under_source(f, head, box_units).map(Box::new);
        let cut = cut_of(f);
        let needs_input = needs_input(f);
        let (blurs, any_way) = (blurs_result(f), runs_any_way(f));
        Some(Self {
            xml,
            scale,
            origin: origin_param(p),
            axes,
            region,
            measured,
            window,
            blur,
            box_units,
            boxed_shadow,
            fitted,
            needs_input,
            blurs,
            any_way,
            under,
            cut,
        })
    }

    /// The filter's user space → the document: moved to `origin`, scaled by `scale`, along `axes`.
    pub fn to_doc(&self) -> Affine {
        Affine::translate(self.origin) * Affine::scale(self.scale) * self.axes
    }

    /// The box of `bounds` (document units) in the filter's user space.
    fn user_box(&self, bounds: Rect) -> Rect {
        self.to_doc().inverse().transform_rect_bbox(bounds)
    }

    /// The filter's region in its user space for an object whose box there is `b`: lengths in user
    /// units as they are, the others as fractions of the box (x and y from its corner).
    fn region_in(&self, b: Rect) -> Rect {
        let [x, y, w, h] = self.region;
        let at = |l: Length, from: f64, size: f64| match l {
            Length::User(v) => v,
            Length::Box(k) => from + k * size,
        };
        let len = |l: Length, size: f64| match l {
            Length::User(v) => v,
            Length::Box(k) => k * size,
        };
        let (x0, y0) = (at(x, b.x0, b.width()), at(y, b.y0, b.height()));
        Rect::new(x0, y0, x0 + len(w, b.width()), y0 + len(h, b.height()))
    }

    /// [`Self::region_in`] in units of the box `b`, as `x`, `y`, `width` and `height`.
    fn region_in_boxes(&self, b: Rect) -> [f64; 4] {
        let [x, y, w, h] = self.region;
        [(x, b.x0, b.width()), (y, b.y0, b.height()), (w, 0.0, b.width()), (h, 0.0, b.height())].map(|(l, from, size)| match l {
            Length::User(v) => (v - from) / size,
            Length::Box(k) => k,
        })
    }

    /// The part of `region` (the filter's, in its user space) that its last primitive's subregion
    /// keeps, without a size when the two don't meet.
    fn cut_in(&self, region: Rect) -> Rect {
        let [x, y] = self.cut;
        let ((x0, x1), (y0, y1)) = (x.unwrap_or((region.x0, region.x1)), y.unwrap_or((region.y0, region.y1)));
        region.intersect(Rect::new(x0, y0, x1, y1))
    }

    /// Filter `xml` (this one's, in a form) with a region measured against the box `b` written
    /// into it in user units.
    fn with_region(&self, xml: &str, b: Rect) -> Option<String> {
        if !self.measured {
            return Some(xml.to_string());
        }
        with_user_regions(xml, Some(self.region_in(b)), &[])
    }

    /// The filter as SVG output writes it, in its user space ([`Self::to_doc`]), for an object
    /// whose box in that user space is `user_box`: in its SVG 1.1 form ([`svg11`]), `None` when SVG
    /// 1.1 can't hold it ([`Self::writes_as_svg11`]). The lengths of a filter with a shadow in units of
    /// that box are written in user units ([`in_user_units`]) when SVG import reads the result.
    pub fn written_xml(&self, user_box: Rect) -> Option<String> {
        self.written_xml_on(user_box, Some(user_box))
    }

    /// [`Self::written_xml`] for an object whose box without its strokes, which an SVG viewer measures, is
    /// `viewer_box`. When that is not `user_box`, the lengths of a shadow are in user units also when they are
    /// past what SVG import reads, and `None` when they can't be written so. Lengths of a shadow that stay in
    /// units of the box come with floods and images that fill the region ([`with_region_sides`]), if those fit
    /// in the length limit.
    pub fn written_xml_on(&self, user_box: Rect, viewer_box: Option<Rect>) -> Option<String> {
        let form = self.svg11_form()?;
        let (w, h) = (1e-6 * user_box.width(), 1e-6 * user_box.height());
        let near = |v: Rect| {
            [(v.x0 - user_box.x0, w), (v.x1 - user_box.x1, w), (v.y0 - user_box.y0, h), (v.y1 - user_box.y1, h)]
                .iter()
                .all(|(d, most)| d.abs() <= *most)
        };
        let same_box = viewer_box.is_some_and(near);
        let has_size = user_box.width() > 0.0 && user_box.height() > 0.0;
        if self.boxed_shadow && has_size {
            let out = in_user_units(&form, self.region_in(user_box), user_box).filter(|out| is_short_enough_written(out, 0));
            // In units of the box, a viewer that measures another box would draw another shadow.
            if !same_box || out.as_ref().is_some_and(|out| check(out).is_ok()) {
                return out;
            }
        }
        let out = self.with_region(&form, user_box)?;
        let short = |out: &String| is_short_enough_written(out, 0);
        let sized = if self.boxed_shadow && has_size { with_region_sides(&out, self.region_in_boxes(user_box)) } else { None };
        sized.filter(short).or_else(|| Some(out).filter(short))
    }

    /// Can SVG 1.1 output write the filter as a `<filter>` element ([`svg11`]) that SVG import
    /// reads back? When it can't, SVG output treats it as it treats the other pixel effects.
    pub fn writes_as_svg11(&self) -> bool {
        self.svg11_form().is_some()
    }

    /// The filter's SVG 1.1 form ([`svg11`]) when, with any region and id that SVG output writes
    /// into it, it is a filter SVG import reads ([`check`]): within the limits of [`SvgFilter::fits`],
    /// [`MAX_PRIMITIVES`] primitives and [`MAX_DEPTH`] levels deep, and drawn. Remembered for the
    /// filters seen last, so export does not check a filter again for each object.
    fn svg11_form(&self) -> Option<Arc<str>> {
        static FORMS: std::sync::OnceLock<std::sync::Mutex<Seen>> = std::sync::OnceLock::new();
        // `measured` follows from the XML, so the XML is the whole key.
        let region = if self.measured { REGION_ROOM } else { 0 };
        remembered(&FORMS, &self.xml, |xml| {
            let form = svg11(xml)?;
            (is_short_enough_written(&form, region) && check(&form).is_ok()).then(|| Arc::from(form))
        })
    }

    /// How finely the filter runs on a raster whose pixels are `space.px` points wide, for an
    /// object whose box is `box_px` raster pixels at its widest: the share of a raster pixel one of
    /// its pixels is (at most 1). It is no finer than the Document Raster Effects resolution, and
    /// coarse enough that a morphology radius or kernel unit spans at most 32 of its pixels and a
    /// blur's standard deviation at most 512.
    pub fn resolution(&self, space: &PixelSpace, box_px: f64) -> f64 {
        if !(space.px.is_finite() && space.px > 0.0) {
            return 1.0;
        }
        let mut s = raster_resolution(space);
        // A length spans at most length × scale × the axes' stretch / px raster pixels, or a fraction of the box.
        let reach = self.scale * stretch(self.axes);
        for (length, most) in [(self.window, MAX_WINDOW_PX), (self.blur, MAX_BLUR_PX)] {
            let px = if self.box_units { length * box_px.max(0.0) } else { length * reach / space.px };
            if px * s > most {
                s = most / px;
            }
        }
        // (However small: a coarser raster keeps the caps.)
        if s.is_finite() { s.clamp(f64::MIN_POSITIVE, 1.0) } else { 1.0 }
    }

    /// Where the filter's user space has its origin in the document, in points.
    pub fn origin(&self) -> Vec2 {
        self.origin
    }

    /// The `<filter>` element's XML as it is drawn and written: rebuilt from its filter elements and
    /// their filter attributes alone.
    pub fn xml(&self) -> &str {
        &self.xml
    }

    /// Does its result hold something blurred ([`blurs_result`])?
    pub fn blurs(&self) -> bool {
        self.blurs
    }

    /// Does SVG output measure it against the object's box: is its region in user space such a one
    /// ([`region_length`]), or does it have a shadow in units of that box? SVG output keeps such a filter
    /// as a filter only when no other raster effect comes before it.
    pub fn measured(&self) -> bool {
        self.measured || self.boxed_shadow
    }

    /// Is the filter's user space the document's, only moved: one unit a point, its axes the
    /// document's (`scale` 1, no `axes`)?
    pub fn moves_only(&self) -> bool {
        self.scale == 1.0 && self.axes == Affine::IDENTITY
    }

    pub(crate) fn needs_input(&self) -> bool {
        self.needs_input
    }

    /// Can SVG import store the filter's user space ([`Self::to_doc`]) again ([`user_space`])? Its
    /// `scale` and `axes` together can scale it past what one of them holds alone.
    pub fn opens_again(&self) -> bool {
        user_space(self.to_doc()).is_some()
    }

    /// How far beyond `bounds` (document units) the filter can draw: its region's reach past them.
    pub fn outset(&self, bounds: Rect) -> f64 {
        let region = self.to_doc().transform_rect_bbox(self.region_in(self.user_box(bounds)));
        let reach = [bounds.x0 - region.x0, bounds.y0 - region.y0, region.x1 - bounds.x1, region.y1 - bounds.y1].into_iter().fold(0.0, f64::max);
        if reach.is_finite() { reach.min(MAX_OUTSET) } else { 0.0 }
    }

    /// Run the filter on `data`, `w` × `h` premultiplied RGBA8 pixels lying in the document as
    /// `space` says, its source graphic, whose object bounding box is the box of the pixels that
    /// aren't transparent (the whole raster when all are). Leaves them as they are when the sizes
    /// don't match and when the filter can't be drawn.
    pub fn apply(&self, data: &mut [u8], w: usize, h: usize, space: &PixelSpace) {
        if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(data.len()) {
            return;
        }
        // Art that draws no pixels still has a box: the whole raster stands for it.
        let (x0, y0, x1, y1) = drawn_box(data, w, h).unwrap_or((0, 0, w, h));
        let drawn = Rect::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64);
        let to_user = self.to_doc().inverse() * space.to_doc;
        // The object's box in filter user space, when the raster shows the document turned or
        // mirrored. With `axes` it is measured on the canvas instead.
        let turned = (self.axes == Affine::IDENTITY && !is_upright(space.to_doc)).then(|| mapped_box(data, w, to_user, drawn));
        // Do the canvas's rows and columns run along the raster's, and not along the user space's axes?
        let on_raster = self.axes == Affine::IDENTITY && turned.is_none_or(|b| self.runs_turned(space, b));
        // Filter user space → the small canvas, and the small canvas → the raster's pixels.
        let Some((sw, sh, outer, back)) = self.canvas_on((w, h), drawn, space, on_raster) else { return };
        // On a canvas other than the raster itself, the source and the region are put on the
        // canvas's whole pixels here: resvg would move an edge that falls inside a pixel. A region
        // that is turned on the raster is grown past the pixels it touches ([`covering`]).
        let placed = !self.fitted && (back != Affine::IDENTITY || !lines_up(outer));
        // The source as an image, its size, the map from its pixels to filter user space, and the
        // object's box there, which the region and a primitive's lengths in the object's box are
        // measured against. Without `axes` that is the box of the raster's drawn pixels, also
        // when the image is their average on the canvas's pixels, whose box can be larger. On a
        // canvas along the user space's axes the image is cut to the art on that grid, or to the
        // samples of those pixels for a `fitted` filter. With `axes`, and for a `fitted` filter, which
        // usvg measures itself, the image's box is the object's box in user space.
        let on_grid = |x: usize, y: usize| outer.inverse() * Affine::translate(Vec2::new(x as f64, y as f64));
        let source = if on_raster {
            let place = to_user * Affine::translate(drawn.origin().to_vec2());
            let b = turned.unwrap_or_else(|| place.transform_rect_bbox(Rect::new(0.0, 0.0, drawn.width(), drawn.height())));
            if back == Affine::IDENTITY || self.fitted {
                png_of(data, w, x0, y0, x1, y1).map(|png| (png, x1 - x0, y1 - y0, place, b))
            } else {
                let [across, ..] = back.as_coeffs();
                let (sw, sh) = (sw as usize, sh as usize);
                cut_to_art(&shrunk(data, w, sw, sh, across), sw, sh, || (0, 0, sw, sh)).map(|(png, cx, cy, iw, ih)| (png, iw, ih, on_grid(cx, cy), b))
            }
        } else {
            on_canvas(data, w, h, (sw, sh), outer * to_user, drawn, self.fitted).map(|(png, to_canvas, iw, ih)| {
                let place = outer.inverse() * to_canvas;
                let own = || place.transform_rect_bbox(Rect::new(0.0, 0.0, iw as f64, ih as f64));
                (png, iw, ih, place, turned.filter(|_| !self.fitted).unwrap_or_else(own))
            })
        };
        let Some((png, iw, ih, place, b)) = source else { return };
        let png = Arc::new(png);
        let region = self.region_in(b);
        // What is left of the result on the canvas: the region, within the last primitive's subregion.
        let cut = self.cut_in(region);
        let cells = whole_pixels(cut, outer).filter(|_| placed);
        let unit = if self.box_units { (b.width(), b.height()) } else { (1.0, 1.0) };
        // The image's box is the canvas's, so a `placed` region is always written out from `b`.
        let canvas = Canvas { outer, region, cut, cut_by_last: self.cut.map(|sides| sides.is_some()), unit, placed };
        let in_region = |xml: &str| if placed { canvas.written(xml) } else { canvas.written(&self.with_region(xml, b)?) };
        // An image on the canvas's own pixels is taken pixel for pixel: `outer` and `place` multiply
        // to a move by whole pixels only up to rounding, and smoothing would soften it. A fitted
        // filter can have finer image pixels than the canvas.
        let on_pixels = !self.fitted || ((outer * place).as_coeffs()[0] - 1.0).abs() < 1e-9;
        let rendering = if on_pixels { " style=\"image-rendering:optimizeSpeed\"" } else { "" };
        let encoded = base64(&png);
        let tree_of = |xml: Option<String>| -> Option<usvg::Tree> {
            let drawn = with_id(&xml?, DRAWN_ID)?;
            let svg = format!(
                "<svg xmlns=\"{SVG_NS}\" xmlns:xlink=\"{XLINK_NS}\" width=\"{sw}\" height=\"{sh}\" viewBox=\"0 0 {sw} {sh}\"><defs>{drawn}</defs><g transform=\"{}\"><g filter=\"url(#{DRAWN_ID})\"><image width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\"{rendering} transform=\"{}\" xlink:href=\"data:image/png;base64,{encoded}\"/></g></g></svg>",
                matrix(outer),
                iw,
                ih,
                matrix(place)
            );
            usvg::Tree::from_str(&svg, &options_with(Some(png.clone()), None)).ok().filter(|t| has_filter(t.root()))
        };
        // On coarser pixels than the raster's, or pixels turned against them, a filter that ends by
        // drawing the object unchanged over the rest runs without that layer, and the object is drawn
        // over it afterwards inside the region usvg resolved. That holds only when usvg reads every
        // primitive. With `axes` the object's box is measured on the coarse canvas, so a region
        // measured against it could cut off the object's own edge: there the whole filter runs on
        // the canvas.
        let Some(mut small) = tiny_skia::Pixmap::new(sw, sh) else { return };
        let draws = |pixmap: &tiny_skia::Pixmap| pixmap.pixels().iter().any(|p| p.alpha() > 0);
        let top = self.under.as_ref().filter(|_| back != Affine::IDENTITY && self.axes == Affine::IDENTITY).and_then(|under| {
            let (before, rest) = self.xml.split_at_checked(under.cut.start)?;
            let after = rest.get(under.cut.end.checked_sub(under.cut.start)?..)?;
            let resolved = |filter: &usvg::filter::Filter| {
                let r = filter.rect();
                Rect::new(f64::from(r.left()), f64::from(r.top()), f64::from(r.right()), f64::from(r.bottom()))
            };
            let bare = format!("{before}{}{after}", under.put);
            // A region that isn't written for the canvas is the one usvg reads.
            let around = if placed { region } else { resolved(&*first_filter(tree_of(in_region(&bare))?.root())?) };
            let xml = canvas.uncut(&bare, around, if self.box_units { b.origin() } else { Point::ZERO })?;
            let tree = tree_of(in_region(&xml))?;
            let filter = first_filter(tree.root())?;
            if filter.primitives().len() != under.primitives {
                return None;
            }
            resvg::render(&tree, tiny_skia::Transform::identity(), &mut small.as_mut());
            if !draws(&small) {
                // Set alpha to one across the filter region, even where the source is clear.
                // resvg clears the whole result if any primitive fails.
                let mut probe = xml;
                let end = probe.rfind("</")?;
                probe.insert_str(
                    end,
                    r#"<feComponentTransfer in="SourceAlpha"><feFuncA type="linear" slope="0" intercept="1"/></feComponentTransfer>"#,
                );
                let tree = tree_of(in_region(&probe))?;
                if first_filter(tree.root())?.primitives().len() != under.primitives + 1 {
                    return None;
                }
                resvg::render(&tree, tiny_skia::Transform::identity(), &mut small.as_mut());
                if !draws(&small) {
                    return None;
                }
                small.fill(tiny_skia::Color::TRANSPARENT);
            }
            // The region written for the canvas's whole pixels gives way to the filter's own.
            Some((if placed { region } else { resolved(&filter) }, under.linear))
        });
        if top.is_none() {
            let Some(tree) = tree_of(in_region(&self.xml)) else { return };
            resvg::render(&tree, tiny_skia::Transform::identity(), &mut small.as_mut());
        }
        let out = if back == Affine::IDENTITY {
            // resvg ran the filter on the upright box around a region that is turned on the raster.
            if !lines_up(outer) {
                let Some(mask) = region_mask(w as u32, h as u32, outer, cut) else { return };
                small.apply_mask(&mask);
            }
            small
        } else {
            let Some(mut full) = tiny_skia::Pixmap::new(w as u32, h as u32) else { return };
            if let Some(cells) = cells {
                repeat_edges(&mut small, cells);
            }
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            let [a, b, c, d, e, f] = back.as_coeffs().map(|v| v as f32);
            full.draw_pixmap(0, 0, small.as_ref(), &paint, tiny_skia::Transform::from_row(a, b, c, d, e, f), None);
            // The whole canvas pixels the filter ran on reach past the region and the last
            // primitive's subregion: cut them to both.
            if let Some(cut) = top.map(|(r, _)| r).or(placed.then_some(cut)) {
                let Some(mask) = region_mask(w as u32, h as u32, back * outer, cut) else { return };
                if let Some((_, linear)) = top {
                    source_over(&mut full, data, &mask, linear);
                }
                full.apply_mask(&mask);
            }
            full
        };
        if out.data().len() == data.len() {
            data.copy_from_slice(out.data());
        }
    }

    /// Can the filter run along the rows and columns of a raster that shows the document turned or
    /// mirrored, for an object whose box in filter user space is `b`? It can when it draws the same
    /// whichever way its pixels are turned ([`runs_any_way`]), a blur is as even on them as in user
    /// space, and its region holds all of the object: what it cuts off is then not moved or blurred.
    fn runs_turned(&self, space: &PixelSpace, b: Rect) -> bool {
        let r = self.region_in(b).inflate(1e-9 * b.width(), 1e-9 * b.height());
        let holds = r.x0 <= b.x0 && r.y0 <= b.y0 && r.x1 >= b.x1 && r.y1 >= b.y1;
        self.any_way && !self.fitted && holds && (!self.blurs || crate::reshape::is_similarity(space.to_doc))
    }

    /// The canvas the filter runs on for a `w` × `h` raster lying in the document as `space` says,
    /// whose art draws within `drawn` (raster pixels): along the raster's rows and columns when
    /// `on_raster`, at most as fine as they are ([`Self::resolution`]), and along the axes of the
    /// user space otherwise ([`Self::turned_canvas`], which says what is returned).
    fn canvas_on(&self, (w, h): (usize, usize), drawn: Rect, space: &PixelSpace, on_raster: bool) -> Option<(u32, u32, Affine, Affine)> {
        if !on_raster {
            // That canvas measures the costly lengths in its own pixels.
            return self.turned_canvas(w, h, raster_resolution(space), drawn, space);
        }
        let s = self.resolution(space, drawn.width().max(drawn.height()));
        let side = |n: usize| (n as f64 * s).ceil().max(1.0) as u32;
        Some((side(w), side(h), Affine::scale(s) * space.to_doc.inverse() * self.to_doc(), Affine::scale(1.0 / s)))
    }

    /// The canvas a filter whose user space is turned, skewed or scaled unevenly against the raster
    /// runs on, for a `w` × `h` raster lying in the document as `space` says, at resolution `s`
    /// ([`raster_resolution`]), whose art draws within `drawn` (raster pixels): its axes are the user
    /// space's, so the filter's offsets, blurs and other lengths run along them as SVG 1.1 measures
    /// them, and it covers what the raster shows. Along each of its axes its pixels are about as
    /// large as the raster's at `s`, and coarser when it would hold more than [`TURNED_ROOM`] times
    /// as many pixels as the raster does at `s`, and when a morphology radius or kernel unit would
    /// span more than 32 of its pixels or a blur's standard deviation more than 512 (a length in the
    /// object's box measured against the art's box on the canvas). Returns its size, the map from
    /// user space to it, and the map from it to the raster's pixels; `None` when the spaces can't
    /// be measured.
    fn turned_canvas(&self, w: usize, h: usize, s: f64, drawn: Rect, space: &PixelSpace) -> Option<(u32, u32, Affine, Affine)> {
        let to_px = space.to_doc.inverse() * self.to_doc();
        let from_px = to_px.inverse();
        let ub = from_px.transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        let most = ((w as f64 * s).ceil().max(1.0) * (h as f64 * s).ceil().max(1.0) * TURNED_ROOM).max(1.0);
        // Canvas pixels a unit along each axis of the user space: as many as the raster's at `s`.
        let [a, b, c, d, _, _] = to_px.as_coeffs();
        let (mut qx, mut qy) = (s * a.hypot(b), s * c.hypot(d));
        let pixels = ub.width() * qx * ub.height() * qy;
        if pixels > most {
            let k = (most / pixels).sqrt();
            (qx, qy) = (qx * k, qy * k);
        }
        // A length along an axis spans length × q canvas pixels, or length × the art's box on the
        // canvas along that axis: both shrink with q.
        let art = from_px.transform_rect_bbox(drawn);
        for (length, cap) in [(self.window, MAX_WINDOW_PX), (self.blur, MAX_BLUR_PX)] {
            let px = if self.box_units { length * (art.width() * qx).max(art.height() * qy) } else { length * qx.max(qy) };
            if px > cap {
                let k = cap / px;
                (qx, qy) = (qx * k, qy * k);
            }
        }
        if !(qx.is_finite() && qx > 0.0 && qy.is_finite() && qy > 0.0 && ub.is_finite()) {
            return None;
        }
        let (cw, ch) = ((ub.width() * qx).ceil().max(1.0), (ub.height() * qy).ceil().max(1.0));
        // Rounding up adds at most a row and a column.
        if cw * ch > most + cw + ch + 1.0 {
            return None;
        }
        let outer = Affine::scale_non_uniform(qx, qy) * Affine::translate(Vec2::new(-ub.x0, -ub.y0));
        Some((cw as u32, ch as u32, outer, to_px * outer.inverse()))
    }
}

/// The first filter in `g` or the groups inside it.
fn first_filter(g: &usvg::Group) -> Option<Arc<usvg::filter::Filter>> {
    g.filters().first().cloned().or_else(|| {
        g.children().iter().find_map(|n| match n {
            usvg::Node::Group(g) => first_filter(g),
            _ => None,
        })
    })
}

/// Clip a projected filter region to the raster plus one pixel on each side.
fn clip_region(corners: [Point; 4], w: u32, h: u32) -> Vec<Point> {
    let mut polygon = corners.to_vec();
    let mut clipped = Vec::with_capacity(8);
    for (clip_x, bound, inward) in [(true, -1.0, 1.0), (true, f64::from(w) + 1.0, -1.0), (false, -1.0, 1.0), (false, f64::from(h) + 1.0, -1.0)] {
        let Some(&last) = polygon.last() else { break };
        let distance = |p: Point| {
            let coord = if clip_x { p.x } else { p.y };
            (coord - bound) * inward
        };
        let mut previous = last;
        let mut prev_dist = distance(previous);
        clipped.clear();
        for &point in &polygon {
            let dist = distance(point);
            if (prev_dist >= 0.0) != (dist >= 0.0) {
                // Halve the distances so subtracting them stays finite even for faraway corners.
                let t = (prev_dist * 0.5) / (prev_dist * 0.5 - dist * 0.5);
                let intersection = if clip_x {
                    Point::new(bound, previous.y * (1.0 - t) + point.y * t)
                } else {
                    Point::new(previous.x * (1.0 - t) + point.x * t, bound)
                };
                clipped.push(intersection);
            }
            if dist >= 0.0 {
                clipped.push(point);
            }
            previous = point;
            prev_dist = dist;
        }
        std::mem::swap(&mut polygon, &mut clipped);
    }
    polygon
}

/// How far `region`, which `to_px` maps from filter user space to the pixels of a `w` × `h` raster,
/// covers each of those pixels. `None` when it can't be measured.
fn region_mask(w: u32, h: u32, to_px: Affine, region: Rect) -> Option<tiny_skia::Mask> {
    let corners = [(region.x0, region.y0), (region.x1, region.y0), (region.x1, region.y1), (region.x0, region.y1)];
    let corners = corners.map(|(x, y)| to_px * Point::new(x, y));
    if !corners.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return None;
    }
    let polygon = clip_region(corners, w, h);
    let mut mask = tiny_skia::Mask::new(w, h)?;
    if let Some((first, rest)) = polygon.split_first()
        && rest.len() >= 2
    {
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(first.x as f32, first.y as f32);
        for p in rest {
            pb.line_to(p.x as f32, p.y as f32);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity());
        }
    }
    Some(mask)
}

/// Draw `source`, the object's premultiplied RGBA8 pixels at `full`'s size, over the pixels of
/// `full` that `mask` covers. Mix colors in linear RGB when `linear` (as the filter's last
/// primitive does) and in sRGB otherwise.
fn source_over(full: &mut tiny_skia::Pixmap, source: &[u8], mask: &tiny_skia::Mask, linear: bool) {
    let (top, under) = (source.as_chunks::<4>().0, full.data_mut().as_chunks_mut::<4>().0);
    for ((s, d), m) in top.iter().zip(under.iter_mut()).zip(mask.data()) {
        if s[3] > 0 && *m > 0 {
            *d = over(*s, *d, linear);
        }
    }
}

/// Premultiplied RGBA8 `s` over `d` (source over), its colors mixed in linear RGB when `linear`
/// and in sRGB otherwise.
fn over(s: [u8; 4], d: [u8; 4], linear: bool) -> [u8; 4] {
    use vectorcraft_doc::color::cms::lab::{linear_to_srgb, srgb_to_linear};
    if s[3] == 255 {
        return s;
    }
    const ENCODE_STEPS: usize = 4095;
    static TRANSFER: std::sync::OnceLock<([f32; 256], [f32; ENCODE_STEPS + 1])> = std::sync::OnceLock::new();
    let transfer = linear.then(|| {
        TRANSFER.get_or_init(|| {
            (std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)), std::array::from_fn(|i| linear_to_srgb(i as f32 / ENCODE_STEPS as f32)))
        })
    });
    let alpha = |p: [u8; 4]| f32::from(p[3]) / 255.0;
    // Premultiplied colors from 0 to 1, in the space the colors mix in.
    let decode = |p: [u8; 4]| {
        let a = alpha(p);
        [0, 1, 2].map(|i| {
            let c = f32::from(p[i]) / 255.0;
            if let Some((decode, _)) = transfer
                && a > 0.0
            {
                // Unpremultiplying can land between sRGB bytes.
                let index = (c / a).min(1.0) * 255.0;
                let lower = (index as usize).min(254);
                let fraction = index - lower as f32;
                let (Some(low), Some(high)) = (decode.get(lower), decode.get(lower + 1)) else { return c };
                (low + (high - low) * fraction) * a
            } else {
                c
            }
        })
    };
    let (sa, da) = (alpha(s), alpha(d));
    let (sc, dc) = (decode(s), decode(d));
    let a = sa + da * (1.0 - sa);
    let mixed = [0, 1, 2].map(|i| {
        let c = sc[i] + dc[i] * (1.0 - sa);
        if let Some((_, encode)) = transfer
            && a > 0.0
        {
            let index = ((c / a).min(1.0) * ENCODE_STEPS as f32).round() as usize;
            encode.get(index).map_or(c, |e| e * a)
        } else {
            c
        }
    });
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let out_a = byte(a);
    [byte(mixed[0]).min(out_a), byte(mixed[1]).min(out_a), byte(mixed[2]).min(out_a), out_a]
}

/// The farthest a filter's region reaches beyond the object, in points.
const MAX_OUTSET: f64 = 10_000.0;

/// The box of the pixels of `data` (`w` wide) that aren't transparent: columns x0..x1, rows y0..y1.
fn drawn_box(data: &[u8], w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (i, p) in data.as_chunks::<4>().0.iter().enumerate() {
        if p[3] > 0 {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Does `to_doc`, the map from a raster's pixels to the document, keep the document's axes along the
/// rows and columns, pointing right and down? Not in a view that is turned or mirrored.
fn is_upright(to_doc: Affine) -> bool {
    let [a, b, c, d, _, _] = to_doc.as_coeffs();
    a > 0.0 && d > 0.0 && b.abs() + c.abs() <= 1e-9 * (a + d)
}

/// The box that `map` takes the pixels of `data` (`w` wide) that aren't transparent to, all of them
/// within `drawn` ([`drawn_box`]). Where `map` turns them it is smaller than the box around the turned
/// `drawn`.
fn mapped_box(data: &[u8], w: usize, map: Affine, drawn: Rect) -> Rect {
    let rows = data.chunks_exact(w * 4).enumerate().filter_map(|(y, row)| {
        let row = row.as_chunks::<4>().0;
        let first = row.iter().position(|p| p[3] > 0)?;
        let last = row.iter().rposition(|p| p[3] > 0)?;
        Some(map.transform_rect_bbox(Rect::new(first as f64, y as f64, (last + 1) as f64, (y + 1) as f64)))
    });
    rows.reduce(|a, b| a.union(b)).unwrap_or_else(|| map.transform_rect_bbox(drawn))
}

/// The pixels of `data` (premultiplied RGBA8, `w` × `h`) drawn onto a `cw` × `ch` canvas through
/// `to_canvas` (the raster's pixels → the canvas's), cut to the box of those that aren't transparent (of
/// those under `drawn` when all are). Each canvas pixel is the average of samples taken all over it, about
/// as far apart as the raster's pixels; for a `fitted` filter the image has the samples as its pixels.
/// Returns a PNG of the image, the map from its pixels to the canvas's, and its size.
fn on_canvas(
    data: &[u8],
    w: usize,
    h: usize,
    (cw, ch): (u32, u32),
    to_canvas: Affine,
    drawn: Rect,
    fitted: bool,
) -> Option<(Vec<u8>, Affine, usize, usize)> {
    let size = tiny_skia::IntSize::from_wh(u32::try_from(w).ok()?, u32::try_from(h).ok()?)?;
    let raster = tiny_skia::Pixmap::from_vec(data.to_vec(), size)?;
    // Samples along each side of a canvas pixel, about as far apart as the raster's pixels: its
    // sides are as long as each other there (`turned_canvas`).
    let [a, b, ..] = to_canvas.inverse().as_coeffs();
    let room = (SAMPLE_ROOM * (w as f64 * h as f64) / (f64::from(cw) * f64::from(ch))).sqrt().floor();
    let m = a.hypot(b).round().min(room).max(1.0) as u32;
    let mut fine = tiny_skia::Pixmap::new(cw.checked_mul(m)?, ch.checked_mul(m)?)?;
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    let [a, b, c, d, e, f] = (Affine::scale(f64::from(m)) * to_canvas).as_coeffs().map(|v| v as f32);
    fine.draw_pixmap(0, 0, raster.as_ref(), &paint, tiny_skia::Transform::from_row(a, b, c, d, e, f), None);
    let (canvas, cw, ch, scale) = if fitted || m == 1 {
        (fine.take(), (cw * m) as usize, (ch * m) as usize, f64::from(m))
    } else {
        (averaged(fine.data(), cw as usize, m as usize), cw as usize, ch as usize, 1.0)
    };
    cut_to_art(&canvas, cw, ch, || {
        let b = (Affine::scale(scale) * to_canvas).transform_rect_bbox(drawn);
        let side = |lo: f64, hi: f64, end: usize| {
            let lo = (line_before(lo) as usize).min(end - 1);
            let hi = (line_after(hi) as usize).clamp(lo + 1, end);
            (lo, hi)
        };
        let ((x0, x1), (y0, y1)) = (side(b.x0, b.x1, cw), side(b.y0, b.y1, ch));
        (x0, y0, x1, y1)
    })
    .map(|(png, x, y, iw, ih)| (png, Affine::scale(1.0 / scale) * Affine::translate((x as f64, y as f64)), iw, ih))
}

/// The `cw` × `ch` premultiplied RGBA8 pixels of `canvas` cut to the box of those that aren't
/// transparent (`empty` gives the box when none is drawn): a PNG of them, the box's corner, and its size.
fn cut_to_art(
    canvas: &[u8],
    cw: usize,
    ch: usize,
    empty: impl FnOnce() -> (usize, usize, usize, usize),
) -> Option<(Vec<u8>, usize, usize, usize, usize)> {
    let (x0, y0, x1, y1) = drawn_box(canvas, cw, ch).unwrap_or_else(empty);
    Some((png_of(canvas, cw, x0, y0, x1, y1)?, x0, y0, x1 - x0, y1 - y0))
}

/// The pixels of `data` (premultiplied RGBA8, `w` to a row) on a `cw` × `ch` canvas whose pixels are
/// `across` of them wide and high (at least 1) and start at the same corner: each is the average of
/// the area under it, clear past the raster's edges, so art stays in its place wherever its edges
/// fall in a canvas pixel. Holds the canvas and three rows of it, however large the raster is.
fn shrunk(data: &[u8], w: usize, cw: usize, ch: usize, across: f64) -> Vec<u8> {
    // The first canvas pixel that raster pixel `i` lies in, and its shares of that one and the next.
    let shares = |i: usize, count: usize| {
        let (from, to) = (i as f64 / across, (i + 1) as f64 / across);
        let first = (from as usize).min(count.saturating_sub(1));
        let edge = ((first + 1) as f64).max(from).min(to);
        (first, [edge - from, to - edge])
    };
    let add = |to: &mut [[f64; 4]], at: usize, share: f64, px: [f64; 4]| {
        if let Some(sum) = to.get_mut(at) {
            sum.iter_mut().zip(px).for_each(|(s, c)| *s += share * c);
        }
    };
    let columns: Vec<_> = (0..w).map(|x| shares(x, cw)).collect();
    let clear = || vec![[0.0; 4]; cw];
    let (mut row, mut now, mut next, mut line) = (0, clear(), clear(), clear());
    let mut out = Vec::with_capacity(cw * ch * 4);
    let mut finish = |row: &[[f64; 4]]| out.extend(row.as_flattened().iter().map(|s| (s + 0.5) as u8));
    for (y, pixels) in data.chunks_exact(w * 4).enumerate() {
        let (first, [here, below]) = shares(y, ch);
        while row < first {
            finish(&now);
            std::mem::swap(&mut now, &mut next);
            next.fill([0.0; 4]);
            row += 1;
        }
        line.fill([0.0; 4]);
        for (px, &(x, [left, right])) in pixels.as_chunks::<4>().0.iter().zip(&columns) {
            if px[3] > 0 {
                let px = px.map(f64::from);
                add(&mut line, x, left, px);
                add(&mut line, x + 1, right, px);
            }
        }
        for (x, sum) in line.iter().enumerate() {
            add(&mut now, x, here, *sum);
            add(&mut next, x, below, *sum);
        }
    }
    finish(&now);
    if row + 1 < ch {
        finish(&next);
    }
    out.resize(cw * ch * 4, 0);
    out
}

/// The most pixels the samples of a canvas take ([`on_canvas`]), as a multiple of the raster's.
const SAMPLE_ROOM: f64 = 8.0;

/// The pixels of `fine` (premultiplied RGBA8) averaged in blocks of `m` × `m`, `cw` to a row.
fn averaged(fine: &[u8], cw: usize, m: usize) -> Vec<u8> {
    let count = (m * m) as u64;
    let mut out = Vec::with_capacity(fine.len() / (m * m).max(1));
    for rows in fine.chunks_exact(cw * m * m * 4) {
        let mut sums = vec![[0u64; 4]; cw];
        for row in rows.chunks_exact(cw * m * 4) {
            for (sum, block) in sums.iter_mut().zip(row.chunks_exact(m * 4)) {
                for px in block.as_chunks::<4>().0 {
                    sum.iter_mut().zip(px).for_each(|(s, c)| *s += u64::from(*c));
                }
            }
        }
        out.extend(sums.as_flattened().iter().map(|s| ((s + count / 2) / count) as u8));
    }
    out
}

/// The pixels of `data` (premultiplied RGBA8, `w` wide) in columns x0..x1 and rows y0..y1, as a PNG.
fn png_of(data: &[u8], w: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> Option<Vec<u8>> {
    let px = data.as_chunks::<4>().0;
    let mut straight = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for p in px.get(y * w + x0..y * w + x1)? {
            let a = u32::from(p[3]);
            let un = |c: u8| (u32::from(c) * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
            straight.extend_from_slice(&[un(p[0]), un(p[1]), un(p[2]), p[3]]);
        }
    }
    let raw = craft_image_codecs::Image::from_raw(
        (x1 - x0) as u32,
        (y1 - y0) as u32,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        straight,
    )
    .ok()?;
    let opts = craft_image_codecs::EncodeOptions { png_compression: craft_image_codecs::PngCompression::Fast, ..Default::default() };
    craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &opts).ok()
}

/// `a` as an SVG `matrix(…)`.
fn matrix(a: Affine) -> String {
    let [a, b, c, d, e, f] = a.as_coeffs();
    format!("matrix({a} {b} {c} {d} {e} {f})")
}

/// `bytes` in base64.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [0, 1, 2].map(|i| chunk.get(i).copied().unwrap_or(0));
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= chunk.len() { char::from(ABC[(n >> shift & 63) as usize]) } else { '=' });
        }
    }
    out
}
