//! SVG filters → live effects. A filter is read by evaluating its primitives on symbols (the
//! source, its silhouette blurred, moved or inverted, a colour flood, a coloured silhouette…),
//! and the result recognised as one of the effects the canvas draws: Gaussian Blur, Drop Shadow,
//! Outer Glow, Inner Glow or Feather. That covers `feGaussianBlur`, `feDropShadow`, the usual
//! shadow chains (offset, blur, flood or color matrix, composite, merge), blur and shadow graphs
//! with `feBlend` and transparent backdrops (as exported by Figma and others), the object moved and
//! blurred with a fixed amount subtracted from its colors by `feComponentTransfer` (Darkness), and what
//! our export writes, so export → import keeps the effects.

use craft_svg::tree::usvg;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use craft_svg::tree::usvg::filter::{
    ColorInterpolation, ColorMatrixKind, CompositeOperator, Filter, Input, Kind, MorphologyOperator, TransferFunction,
};
use craft_svg::tree::usvg::roxmltree;
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Effect};

/// Attribute our export writes on the filter of a shadow or glow whose blend mode isn't normal
/// (filters composite normally; the mode comes back on import).
pub(crate) const BLEND: &str = "data-vc-blend";

/// How our export's Feather fades an object in from its outline. Each step blurs the object's
/// silhouette by a share of the feather's σ (the first number) and maps the blurred alpha to how
/// much of the object shows: none up to one half, where the outline is, then these values in equal
/// steps up to full. The three are laid over each other. On a straight edge that is the canvas's fade,
/// `3t² - 2t³` at `t` radii inside the outline. In corners and in strokes narrower than two radii it is
/// fainter than the canvas's, which follows the distance to the outline. The small blurs keep some ink there.
#[rustfmt::skip]
pub(crate) const FEATHER_STEPS: [(f64, [f32; 21]); 3] = [
    (0.25, [0.0, 0.0, 0.001, 0.002, 0.003, 0.005, 0.007, 0.009, 0.012, 0.016, 0.02, 0.025, 0.031, 0.038, 0.046, 0.054, 0.065, 0.076, 0.087, 0.097, 0.098]),
    (0.5, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.001, 0.002, 0.007, 0.014, 0.027, 0.047, 0.075, 0.111, 0.151, 0.197, 0.247, 0.298, 0.315]),
    (1.0, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.001, 0.004, 0.015, 0.038, 0.08, 0.146, 0.243, 0.371, 0.523, 0.69, 0.865, 0.998, 1.0]),
];

/// The `tableValues` of a step of [`FEATHER_STEPS`].
pub(crate) fn feather_table(shown: &[f32; 21]) -> impl Iterator<Item = f32> {
    std::iter::repeat_n(0.0, shown.len() - 1).chain(shown.iter().copied())
}

/// The blend modes our export recorded ([`BLEND`]), by filter id. `markers` is the text with its
/// data URLs left out ([`super::depth::prescan`]).
pub(super) fn blends(xml: &roxmltree::Document, markers: &str) -> HashMap<String, String> {
    if !markers.contains(BLEND) {
        return HashMap::new();
    }
    xml.descendants()
        .filter(|n| n.tag_name().name() == "filter")
        .filter_map(|n| Some((n.attribute("id")?.to_string(), n.attribute(BLEND)?.to_string())))
        .collect()
}

/// A `<filter>` element as written ([`sources`]): its XML, its primitives' element names and its
/// place among the filters in document order, and whether it looks different outside the document
/// ([`vectorcraft_effects::svg_filter::depends_on_styles`]). Its check and its primitives as usvg
/// reads them are worked out once, when first asked for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Source {
    xml: String,
    primitives: Vec<String>,
    order: usize,
    styled: bool,
    /// The bytes of its XML that are the data URLs of files it links to.
    held: usize,
    /// The names of those files.
    files: Vec<Arc<str>>,
    name: std::cell::OnceCell<Option<String>>,
    forms: std::cell::OnceCell<Option<Vec<String>>>,
}

impl Source {
    /// The filter's name when [`vectorcraft_effects::svg_filter::check`] takes it.
    fn name(&self) -> Option<&String> {
        self.name.get_or_init(|| vectorcraft_effects::svg_filter::check(&self.xml).ok()).as_ref()
    }

    /// Its primitives as usvg reads them ([`vectorcraft_effects::svg_filter::primitive_forms`]).
    fn forms(&self) -> Option<&Vec<String>> {
        self.forms.get_or_init(|| vectorcraft_effects::svg_filter::primitive_forms(&self.xml)).as_ref()
    }
}

/// Each `<filter>` element with an id, as written, by id, with the document's style sheets read
/// once for all of them. A source is checked and read by usvg only when art uses it, once.
/// `markers` is the text with its data URLs left out ([`super::depth::prescan`]). `href` gives the
/// href of each key the prepass wrote in place of an `<feImage>` href, as written or as the data URL
/// of the file it links to, with that file's name ([`super::files::Files::data_href`]): the source
/// holds that href.
pub(super) fn sources(
    xml: &roxmltree::Document,
    markers: &str,
    href: impl Fn(&str) -> Option<(Arc<str>, Option<Arc<str>>)>,
) -> HashMap<String, Source> {
    if !markers.contains("<filter") && !markers.contains(":filter") {
        return HashMap::new();
    }
    let text = xml.input_text();
    let styles = vectorcraft_effects::svg_filter::Styles::of(xml);
    xml.descendants()
        .filter(|n| n.has_tag_name((super::SVG_NS, "filter")))
        .enumerate()
        .filter_map(|(order, n)| {
            let id = n.attribute("id")?.to_string();
            let primitives = n.children().filter(roxmltree::Node::is_element).map(|p| p.tag_name().name().to_string()).collect();
            let (mut xml, held, files) = hrefs_as_written(n, vectorcraft_effects::svg_filter::element_xml(n, text)?, &href);
            // A filter of another file is under an id made up for it, with its own as its label.
            // That may be longer than the name of an effect.
            let name: String = n.attribute("data-name").unwrap_or_default().trim().chars().take(vectorcraft_effects::svg_filter::MAX_NAME).collect();
            if super::made_up(&id)
                && !name.is_empty()
                && let Some(named) = vectorcraft_effects::svg_filter::with_id(&xml, &name)
            {
                xml = named;
            }
            let styled = vectorcraft_effects::svg_filter::depends_on_styles(n, &styles);
            Some((id, Source { xml, primitives, order, styled, held, files, ..Default::default() }))
        })
        .collect()
}

/// `xml`, the text of filter `n` ([`vectorcraft_effects::svg_filter::element_xml`]), with each
/// `<feImage>` href that is a key replaced by the href that `href` gives for it, without its tabs and
/// line breaks ([`vectorcraft_effects::dataurl::without_breaks`]) and XML-escaped, and the bytes and
/// the names of those that are files'.
fn hrefs_as_written(
    n: roxmltree::Node,
    mut xml: String,
    href: &impl Fn(&str) -> Option<(Arc<str>, Option<Arc<str>>)>,
) -> (String, usize, Vec<Arc<str>>) {
    let mut held = 0;
    let mut files = vec![];
    // `element_xml` adds namespace declarations to the start tag only, ahead of every child.
    let (start, end) = (n.range().start, n.range().end);
    let Some(shift) = xml.len().checked_sub(end - start) else { return (xml, held, files) };
    let mut written: Vec<_> = n
        .descendants()
        .filter(|p| p.is_element() && p.tag_name().name() == "feImage")
        .flat_map(|p| p.attributes())
        .filter(|a| a.name() == "href" && matches!(a.namespace(), None | Some("http://www.w3.org/1999/xlink")))
        .filter_map(|a| {
            let r = a.range_value();
            // A value written through an entity lies outside the element's text: it stays.
            (r.start > start && r.end < end).then_some(())?;
            Some((r.start - start + shift..r.end - start + shift, a.value(), href(a.value())?))
        })
        .collect();
    written.sort_by_key(|(r, ..)| std::cmp::Reverse(r.start));
    for (r, key, (h, file)) in written {
        if xml.get(r.clone()) == Some(key) {
            let h = vectorcraft_effects::dataurl::without_breaks(&h);
            xml.replace_range(r, &crate::xml_escape(&h));
            if let Some(file) = file {
                held += h.len();
                files.push(file);
            }
        }
    }
    (xml, held, files)
}

/// The element name of primitive `k` (`feGaussianBlur`).
fn element_name(k: &Kind) -> String {
    let debug = format!("{k:?}");
    format!("fe{}", debug.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default())
}

/// The source of `filter` in `sources`: by its id, else (usvg gives each further element that uses
/// a filter a copy with an id of its own) the only source with the same primitives, compared by
/// element name and then as usvg reads them. Sources that differ only in their ids draw alike: the
/// first of them in document order is taken. usvg's tree doesn't say which `<filter>` an element
/// named, so other sources with the same primitives leave the filter without a source.
fn source_of<'a>(filter: &Filter, sources: &'a HashMap<String, Source>) -> Option<&'a Source> {
    use vectorcraft_effects::svg_filter::with_id;
    if let Some(s) = sources.get(filter.id()) {
        return Some(s);
    }
    let names: Vec<String> = filter.primitives().iter().map(|p| element_name(p.kind())).collect();
    let same: Vec<&Source> = sources.values().filter(|s| s.primitives == names).collect();
    if let [one] = same.as_slice() {
        return Some(one);
    }
    let forms: Vec<String> = filter.primitives().iter().map(|p| format!("{:?}", p.kind())).collect();
    let read_alike: Vec<&Source> = same.into_iter().filter(|s| s.forms() == Some(&forms)).collect();
    let first = read_alike.iter().copied().min_by_key(|s| s.order)?;
    let unnamed = |s: &Source| with_id(&s.xml, "");
    read_alike.iter().all(|s| unnamed(s) == unnamed(first)).then_some(first)
}

/// `filters` (in the order they apply) as Effect › SVG Filters effects, each holding its filter's
/// XML from `sources` ([`sources`]), in user space mapped to the document by `ts`. `None` when one
/// isn't there, looks different outside the document, or isn't a filter the effect draws
/// ([`vectorcraft_effects::svg_filter::check`]), or
/// when `ts` scales the user space past what the effect measures (0.001 to 1000 points to a unit,
/// as the square root of its area scale) or stretches its axes past what the effect's `axes` hold.
/// Where `ts` moves the user space is the effect's `origin`; a user space that `ts` turns, skews
/// or scales unevenly keeps those directions in the effect's `axes`, so the filter runs in the
/// element's own user space as SVG 1.1 defines it (<https://www.w3.org/TR/SVG11/filters.html#FilterEffectsRegion>).
pub(super) fn kept(filters: &[Arc<Filter>], ts: Affine, sources: &HashMap<String, Source>) -> Option<Vec<Effect>> {
    let space = vectorcraft_effects::svg_filter::user_space(ts)?;
    filters
        .iter()
        .map(|filter| {
            let (source, name) = source_kept(filter, sources)?;
            #[cfg(test)]
            COPIED.set(COPIED.get() + 1);
            let mut params = json!({ "name": name, "xml": source.xml, "scale": space.scale, "origin": space.origin });
            if let Some(axes) = space.axes {
                params["axes"] = json!(axes);
            }
            Some(Effect { id: vectorcraft_effects::SVG_FILTER.into(), params, visible: true })
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    /// How many times [`kept`] copied a filter's XML on this thread.
    pub(super) static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The source of `filter` in `sources` and its name, when an effect can keep it ([`kept`]). A filter
/// styled by the document is left out rather than drawn differently.
fn source_kept<'a>(filter: &Filter, sources: &'a HashMap<String, Source>) -> Option<(&'a Source, &'a String)> {
    let source = source_of(filter, sources).filter(|s| !s.styled)?;
    Some((source, source.name()?))
}

/// Does [`kept`] take `filters`? Nothing is copied to find out.
fn keeps(filters: &[Arc<Filter>], ts: Affine, sources: &HashMap<String, Source>) -> bool {
    vectorcraft_effects::svg_filter::user_space(ts).is_some() && filters.iter().all(|filter| source_kept(filter, sources).is_some())
}

/// The bytes of the data URLs of files that the effects [`kept`] makes of `filters` hold.
pub(super) fn held(filters: &[Arc<Filter>], sources: &HashMap<String, Source>) -> usize {
    filters.iter().filter_map(|filter| source_of(filter, sources)).map(|source| source.held).fold(0, usize::saturating_add)
}

/// The names of the files that the effects [`kept`] made from `sources` hold in `doc`, the art of its
/// symbols, patterns and masks included.
pub(super) fn files_in<'a>(doc: &Document, sources: &'a HashMap<String, Source>) -> BTreeSet<&'a str> {
    let mut names = BTreeSet::new();
    let mut holding: HashMap<&str, &'a Source> = sources.values().filter(|s| !s.files.is_empty()).map(|s| (s.xml.as_str(), s)).collect();
    if holding.is_empty() {
        return names;
    }
    doc.visit_stored(|n, _| {
        for effect in n.appearance.effects.iter().filter(|e| e.id == vectorcraft_effects::SVG_FILTER) {
            if let Some(source) = effect.params["xml"].as_str().and_then(|xml| holding.remove(xml)) {
                names.extend(source.files.iter().map(|name| &**name));
            }
        }
    });
    names
}

/// The images the `<feImage>`s of `filters` show.
pub(super) fn images(filters: &[Arc<Filter>]) -> Vec<&usvg::Image> {
    let primitives = filters.iter().flat_map(|f| f.primitives());
    let mut groups: Vec<&usvg::Group> = primitives
        .filter_map(|p| match p.kind() {
            Kind::Image(image) => Some(image.root()),
            _ => None,
        })
        .collect();
    let mut images: Vec<&usvg::Image> = vec![];
    while let Some(group) = groups.pop() {
        for node in group.children() {
            match node {
                usvg::Node::Group(g) => groups.push(g),
                usvg::Node::Image(i) => images.push(i),
                _ => {}
            }
        }
    }
    images
}

/// The object's alpha, blurred (σ), moved and maybe inverted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Shape {
    sd: f64,
    dx: f64,
    dy: f64,
    moved: bool,
    inverted: bool,
    /// Made solid first: any alpha is full.
    solid: bool,
    /// Alpha was divided by the least opacity of the paint in the object ([`least_opacity`]), which
    /// keeps the coverage of the pixels at its edge.
    normalized: bool,
}

impl Shape {
    /// Unblurred, unmoved and uninverted, whatever its alpha was multiplied by.
    fn plain(self) -> bool {
        self == Shape { solid: self.solid, normalized: self.normalized, ..Shape::default() }
    }
}

/// What a filter primitive's result is, as far as the effects go.
#[derive(Clone, Debug)]
enum V {
    /// `SourceGraphic`.
    Graphic,
    /// The source blurred (σ), on linear RGB values when `true` for some blur in it, and the σ of the
    /// blurs after the last of those.
    Blurred(f64, bool, f64),
    /// A black silhouette.
    Alpha(Shape),
    Flood(Color, f32),
    /// A silhouette painted a colour and opacity; `clipped` to the object's own shape.
    Paint {
        shape: Shape,
        color: Color,
        opacity: f32,
        clipped: bool,
    },
    /// The source inside its own blurred silhouette (σ).
    Feathered(f64),
    /// The source blurred (σ `before`, on linear RGB values when `linear`) and then feathered (σ `sd`),
    /// along the silhouette it had before the blur.
    BlurFeathered {
        before: f64,
        linear: bool,
        sd: f64,
    },
    /// The solid silhouette blurred (σ) and faded as this step of [`FEATHER_STEPS`].
    Fade(f64, usize),
    /// The source blurred (σ `sd`, on linear RGB values when `linear`), moved, its colors
    /// scaled by `keep` with `subtract` removed before blur, and alpha times `opacity`.
    /// Only fixed subtraction and the black endpoint map to live Darkness.
    Shade {
        sd: f64,
        linear: bool,
        dx: f64,
        dy: f64,
        keep: f32,
        subtract: f32,
        opacity: f32,
    },
    /// Layers, bottom first.
    Stack(Vec<V>),
}

/// The most layers a filter result may stack: a result combined with itself again and again
/// would otherwise double each time. A filter past it is left as it is (not editable).
const MAX_LAYERS: usize = 64;

impl V {
    /// `layers` stacked, `None` past [`MAX_LAYERS`].
    fn stack(layers: Vec<V>) -> Option<V> {
        (layers.len() <= MAX_LAYERS).then_some(V::Stack(layers))
    }

    fn layers(self) -> Vec<V> {
        match self {
            V::Stack(l) => l,
            v => vec![v],
        }
    }

    /// Blurred by σ `sd` (blurs add up as variances), on linear RGB values when `linear`.
    fn blur(self, sd: f64, linear: bool) -> Option<V> {
        let add = |a: f64| (a * a + sd * sd).sqrt();
        Some(match self {
            v if sd <= 0.0 => v,
            V::Graphic => V::Blurred(sd, linear, if linear { 0.0 } else { sd }),
            V::Blurred(a, l, after) => V::Blurred(add(a), l || linear, if linear { 0.0 } else { add(after) }),
            V::Alpha(s) => V::Alpha(Shape { sd: add(s.sd), ..s }),
            V::Paint { shape, color, opacity, clipped: false } => {
                V::Paint { shape: Shape { sd: add(shape.sd), ..shape }, color, opacity, clipped: false }
            }
            V::Shade { sd: s, linear: l, dx, dy, keep, subtract, opacity } => {
                V::Shade { sd: add(s), linear: l || linear, dx, dy, keep, subtract, opacity }
            }
            _ => return None,
        })
    }

    fn offset(self, dx: f64, dy: f64) -> Option<V> {
        let moved = |s: Shape| Shape { dx: s.dx + dx, dy: s.dy + dy, moved: true, ..s };
        Some(match self {
            V::Alpha(s) => V::Alpha(moved(s)),
            V::Paint { shape, color, opacity, clipped: false } => V::Paint { shape: moved(shape), color, opacity, clipped: false },
            v @ (V::Graphic | V::Blurred(..)) if dx == 0.0 && dy == 0.0 => v,
            V::Graphic => V::Shade { sd: 0.0, linear: false, dx, dy, keep: 1.0, subtract: 0.0, opacity: 1.0 },
            V::Blurred(sd, linear, _) => V::Shade { sd, linear, dx, dy, keep: 1.0, subtract: 0.0, opacity: 1.0 },
            V::Shade { sd, linear, dx: x, dy: y, keep, subtract, opacity } => {
                V::Shade { sd, linear, dx: x + dx, dy: y + dy, keep, subtract, opacity }
            }
            _ => return None,
        })
    }

    /// The source, blurred or moved, with each color channel times `keep` and its alpha times
    /// `opacity` (`feComponentTransfer` with linear functions through 0).
    fn scaled(self, keep: f32, opacity: f32) -> Option<V> {
        let (sd, linear, dx, dy, k, subtract, o) = match self {
            V::Graphic => (0.0, false, 0.0, 0.0, 1.0, 0.0, 1.0),
            V::Blurred(sd, linear, _) => (sd, linear, 0.0, 0.0, 1.0, 0.0, 1.0),
            V::Shade { sd, linear, dx, dy, keep, subtract, opacity } => (sd, linear, dx, dy, keep, subtract, opacity),
            _ => return None,
        };
        Some(V::Shade { sd, linear, dx, dy, keep: k * keep, subtract: subtract * keep, opacity: o * opacity })
    }

    /// `self` in the alpha of `mask` (`feComposite operator="in"`).
    fn inside(self, mask: V) -> Option<V> {
        // The source's alpha is its silhouette.
        let mask = match mask {
            V::Graphic => V::Alpha(Shape::default()),
            m => m,
        };
        Some(match (self, mask) {
            (V::Flood(color, opacity), V::Alpha(shape)) => V::Paint { shape, color, opacity, clipped: false },
            // A repeated normalized clip multiplies fractional coverage again; the live effect only clips once.
            (V::Paint { shape, color, opacity, clipped }, V::Alpha(s))
                if s.plain() && s.normalized == shape.normalized && (!s.normalized || !clipped) =>
            {
                V::Paint { shape, color, opacity, clipped: true }
            }
            (V::Graphic, V::Alpha(s)) if !s.moved && !s.inverted && !s.normalized => V::Feathered(s.sd),
            (f @ V::Feathered(_), V::Alpha(s)) if s.plain() && !s.normalized => f,
            (V::Graphic, V::Stack(steps)) if feather_sd(&steps)? == 0.0 => V::Feathered(0.0),
            (V::Blurred(all, linear, after), V::Stack(steps)) => {
                // Blurs add up as variances: what the feather's own leaves is a blur before it. The
                // feather's blurs sRGB values, so one on linear values comes whole before it.
                let sd = feather_sd(&steps)?;
                if linear && (after - sd).abs() > 1e-6 {
                    return None;
                }
                let before = (all * all - sd * sd).max(0.0).sqrt();
                match (before > 5e-4, linear) {
                    (true, _) => V::BlurFeathered { before, linear, sd },
                    (false, false) if all >= sd => V::Feathered(sd),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    /// A silhouette (or the blurred source, by its alpha) painted by a colour matrix that ignores
    /// the colour channels: the matrix's constant colour, at its alpha scale.
    fn color_matrix(self, m: &[f32]) -> Option<V> {
        let shape = match self {
            V::Alpha(s) => s,
            V::Blurred(sd, ..) => Shape { sd, ..Shape::default() },
            _ => return None,
        };
        let row = |r: usize| m.get(r * 5..r * 5 + 5);
        let (Some(r), Some(g), Some(b), Some(a)) = (row(0), row(1), row(2), row(3)) else { return None };
        let colour_only = [r, g, b].iter().all(|row| row.iter().take(4).all(|v| *v == 0.0));
        let alpha_only = a.iter().take(3).all(|v| *v == 0.0) && a.get(4) == Some(&0.0);
        let (Some(cr), Some(cg), Some(cb), Some(k)) = (r.get(4), g.get(4), b.get(4), a.get(3)) else { return None };
        // A glow drawn stronger than its normalized silhouette is no live effect: opacity stops at 100%.
        let stronger = shape.normalized && *k > 1.0;
        (colour_only && alpha_only && !stronger).then(|| V::Paint {
            shape,
            color: Color::rgb(cr.clamp(0.0, 1.0), cg.clamp(0.0, 1.0), cb.clamp(0.0, 1.0)),
            opacity: k.clamp(0.0, 1.0),
            clipped: false,
        })
    }
}

/// The σ of the feather whose [`FEATHER_STEPS`] `layers` are, each step's σ being its share of it as
/// rounded in the file.
fn feather_sd(layers: &[V]) -> Option<f64> {
    let Some(V::Fade(sd, _)) = layers.last() else { return None };
    let step = |(at, (v, (share, _))): (usize, (&V, &(f64, _)))| matches!(v, V::Fade(s, step) if *step == at && (s - share * sd).abs() < 1.1e-3);
    (layers.len() == FEATHER_STEPS.len() && layers.iter().zip(&FEATHER_STEPS).enumerate().all(step)).then_some(*sd)
}

/// Is `f` a color matrix that makes everything white and keeps its alpha? The cairo graphics library
/// writes one around the art of each mask that stands for a group's opacity.
pub(super) fn whitens(f: &Filter) -> bool {
    let [p] = f.primitives() else { return false };
    // A primitive with a region of its own cuts the art there.
    p.rect() == f.rect()
        && matches!(p.kind(), Kind::ColorMatrix(c)
            if matches!(c.input(), Input::SourceGraphic | Input::SourceAlpha)
                && matches!(c.kind(), ColorMatrixKind::Matrix(m) if m.as_slice() == WHITE))
}

/// The color matrix [`whitens`] finds, by rows: red, green, blue and alpha.
#[rustfmt::skip]
const WHITE: [f32; 20] = [
    0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 0.0, 1.0, 0.0,
];

/// σ of a blur with standard deviations `x`, `y` in a user space the document scales by the same
/// amount in every direction when `even` (turned, flipped or scaled alike along both axes). The
/// effects blur evenly: `None` when the blur differs by direction in the document, unless `blurs`
/// is [`Blurs::Nearest`], which takes the mean.
fn sd(x: f32, y: f32, even: bool, blurs: Blurs) -> Option<f64> {
    let uneven = (x > 0.0 || y > 0.0) && (x != y || !even);
    (blurs == Blurs::Nearest || !uneven).then_some((x as f64 + y as f64) / 2.0)
}

/// How [`effects`] reads a blur that differs by direction in the document, which the effects
/// draw the same in every direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blurs {
    /// Not as an effect: the filter is left for an SVG Filters effect ([`kept`]), which draws it.
    Exact,
    /// As the even blur of the mean standard deviation.
    Nearest,
}

/// Whether the linear part of `ts` scales every direction by the same amount (a turn, a flip and
/// an even scale), so an even blur stays even in the document.
fn even_space(ts: Affine) -> bool {
    let [a, b, c, d, _, _] = ts.as_coeffs();
    let tol = 1e-9 * ts.determinant().abs().sqrt().max(1.0);
    let near = |p: f64, q: f64| (p - q).abs() <= tol;
    (near(a, d) && near(b, -c)) || (near(a, -d) && near(b, c))
}

/// The filters of `group` (in the order they apply) as the live effects they draw as ([`effects`]), in
/// user space mapped to the document by `ts`; `None` when they draw as none.
pub(super) fn exact_effects(group: &usvg::Group, ts: Affine, blends: &HashMap<String, String>) -> Option<Vec<Effect>> {
    effects(group, ts, blends, Blurs::Exact)
}

/// The filters of `group` that [`exact_effects`] doesn't take, as SVG Filters effects that keep their
/// XML ([`kept`]), else as the live effects nearest them (a blur that differs by direction drawn as an
/// even one). With whether they are live effects. `None` when neither takes them.
pub(super) fn fallback_effects(
    group: &usvg::Group,
    ts: Affine,
    blends: &HashMap<String, String>,
    sources: &HashMap<String, Source>,
) -> Option<(Vec<Effect>, bool)> {
    if let Some(fx) = kept(group.filters(), ts, sources) {
        return Some((fx, false));
    }
    effects(group, ts, blends, Blurs::Nearest).map(|fx| (fx, true))
}

/// The least opacity of the fills and strokes in `group`, with the opacity of the groups in it. An
/// image counts as opaque, and what draws nothing is left out. `None` when a filter or a mask in it
/// changes the alpha, when it holds text, and when nothing in it draws.
fn least_opacity(group: &usvg::Group) -> Option<f64> {
    let mut least: Option<f64> = None;
    let mut groups = vec![(group, 1.0)];
    while let Some((g, around)) = groups.pop() {
        for child in g.children() {
            let paints = match child {
                usvg::Node::Group(g) => {
                    if !g.filters().is_empty() || g.mask().is_some() {
                        return None;
                    }
                    let opacity = f64::from(g.opacity().get());
                    if opacity > 0.0 {
                        groups.push((g, around * opacity));
                    }
                    continue;
                }
                usvg::Node::Path(p) if p.is_visible() => {
                    [p.fill().map(|f| (f.paint(), f.opacity())), p.stroke().map(|s| (s.paint(), s.opacity()))].map(|paint| {
                        let (paint, opacity) = paint?;
                        let opacity = f64::from(opacity.get());
                        (opacity > 0.0).then(|| opacity * least_stop(paint))
                    })
                }
                usvg::Node::Image(image) if image.is_visible() => [Some(1.0), None],
                usvg::Node::Path(_) | usvg::Node::Image(_) => continue,
                usvg::Node::Text(_) => return None,
            };
            least = paints.into_iter().flatten().map(|o| o * around).chain(least).reduce(f64::min);
        }
    }
    least
}

/// The least opacity of the stops of `paint`; 1 without stops.
fn least_stop(paint: &usvg::Paint) -> f64 {
    let stops = match paint {
        usvg::Paint::LinearGradient(g) => g.stops(),
        usvg::Paint::RadialGradient(g) => g.stops(),
        usvg::Paint::Color(_) | usvg::Paint::Pattern(_) => return 1.0,
    };
    stops.iter().map(|s| f64::from(s.opacity().get())).fold(1.0, f64::min)
}

/// Does the import make live effects of the filters of `group` ([`exact_effects`],
/// [`fallback_effects`])? No filter's XML is copied to find out.
pub(super) fn live(group: &usvg::Group, ts: Affine, blends: &HashMap<String, String>, sources: &HashMap<String, Source>) -> bool {
    let draws = |blurs| effects(group, ts, blends, blurs).is_some();
    draws(Blurs::Exact) || draws(Blurs::Nearest) && !keeps(group.filters(), ts, sources)
}

fn color(c: usvg::Color) -> Color {
    Color::rgb8(c.red, c.green, c.blue)
}

/// Transfer functions on the source or its silhouette, separately from filter graph traversal.
/// `source`: the group whose own alpha they apply to, when no other primitive or filter is before them.
fn transferred(v: V, [r, g, b, a]: [&TransferFunction; 4], srgb: bool, source: Option<&usvg::Group>) -> Option<V> {
    let identity = [r, g, b].iter().all(|f| matches!(f, TransferFunction::Identity));
    let invert = match a {
        TransferFunction::Table(t) => t.as_slice() == [1.0, 0.0],
        TransferFunction::Linear { slope, intercept } => *slope == -1.0 && *intercept == 1.0,
        _ => false,
    };
    let scale = |f: &TransferFunction| match f {
        TransferFunction::Identity => Some(1.0),
        TransferFunction::Linear { slope, intercept } if *intercept == 0.0 && (0.0..=1.0).contains(slope) => Some(*slope),
        _ => None,
    };
    let keep = match [r, g, b].map(scale) {
        [Some(r), Some(g), Some(b)] if r == g && g == b && (srgb || r == 0.0 || r == 1.0) => Some(r),
        _ => None,
    };
    let normalized = matches!(a, TransferFunction::Linear { slope, intercept }
        if *slope > 1.0 && *slope < 255.0 && *intercept == 0.0
            && source.and_then(least_opacity).is_some_and(|least| (f64::from(*slope) * least - 1.0).abs() <= 1e-4));
    let solid = matches!(a,TransferFunction::Linear {slope,intercept} if *slope>=255.0 && *intercept==0.0);
    let subtract = |f: &TransferFunction| match f {
        TransferFunction::Linear { slope, intercept } if *slope == 1.0 && (-1.0..=0.0).contains(intercept) => Some(-*intercept),
        _ => None,
    };
    let darkness = match [r, g, b].map(subtract) {
        [Some(r), Some(g), Some(b)] if r == g && g == b && srgb => Some(r),
        _ => None,
    };
    let opacity = scale(a);
    if matches!(v, V::Graphic)
        && let (Some(d), Some(opacity)) = (darkness, opacity)
    {
        return Some(V::Shade { sd: 0.0, linear: false, dx: 0.0, dy: 0.0, keep: 1.0, subtract: d, opacity });
    }
    let fade = match a {
        TransferFunction::Table(t) => FEATHER_STEPS.iter().position(|(_, shown)| feather_table(shown).eq(t.iter().copied())),
        _ => None,
    };
    if let (V::Alpha(s), Some(step), true) = (&v, fade, identity)
        && *s == (Shape { sd: s.sd, solid: true, ..Shape::default() })
    {
        return Some(V::Fade(s.sd, step));
    }
    match (v, keep, opacity) {
        (V::Alpha(s), _, _) if identity && invert && s.sd == 0.0 => Some(V::Alpha(Shape { inverted: !s.inverted, ..s })),
        (V::Alpha(s), _, _) if identity && solid && s.plain() && !s.normalized => Some(V::Alpha(Shape { solid: true, ..s })),
        (V::Alpha(s), _, _) if identity && normalized && s == Shape::default() => Some(V::Alpha(Shape { normalized: true, ..s })),
        (v @ (V::Graphic | V::Blurred(..) | V::Shade { .. }), Some(keep), Some(opacity)) => v.scaled(keep, opacity),
        _ => None,
    }
}

/// Evaluate one filter's primitives, `k` the scale from its user space to the document, `even`
/// when that scale is the same in every direction ([`even_space`]), blurs read as `blurs` says.
/// `source`: the group that `f` is the first filter of. `None` when a primitive does something the
/// effects cannot represent.
fn eval(f: &Filter, k: f64, even: bool, blurs: Blurs, source: Option<&usvg::Group>) -> Option<V> {
    let mut results: HashMap<&str, V> = HashMap::new();
    let mut last = V::Graphic;
    for (index, p) in f.primitives().iter().enumerate() {
        let input = |i: &Input| -> Option<V> {
            match i {
                Input::SourceGraphic => Some(V::Graphic),
                Input::SourceAlpha => Some(V::Alpha(Shape::default())),
                Input::Reference(r) => results.get(r.as_str()).cloned(),
            }
        };
        let v = match p.kind() {
            Kind::GaussianBlur(b) => {
                let linear = p.color_interpolation() == ColorInterpolation::LinearRGB;
                input(b.input())?.blur(sd(b.std_dev_x().get(), b.std_dev_y().get(), even, blurs)?, linear)?
            }
            Kind::Offset(o) => input(o.input())?.offset(o.dx() as f64, o.dy() as f64)?,
            Kind::Flood(fl) => V::Flood(color(fl.color()), fl.opacity().get()),
            Kind::Blend(b) => {
                let (a, b_in) = (input(b.input1())?, input(b.input2())?);
                let transparent = |v: &V| matches!(v, V::Flood(_, o) if *o <= 1e-6);
                if transparent(&b_in) {
                    a
                } else if transparent(&a) {
                    b_in
                } else if b.mode() == usvg::BlendMode::Normal {
                    V::stack(b_in.layers().into_iter().chain(a.layers()).collect())?
                } else {
                    return None;
                }
            }
            Kind::Composite(c) => {
                let (a, b) = (input(c.input1())?, input(c.input2())?);
                let transparent = |v: &V| matches!(v, V::Flood(_, o) if *o <= 1e-6);
                match c.operator() {
                    CompositeOperator::In => a.inside(b)?,
                    CompositeOperator::Over => {
                        if transparent(&b) {
                            a
                        } else if transparent(&a) {
                            b
                        } else {
                            V::stack(b.layers().into_iter().chain(a.layers()).collect())?
                        }
                    }
                    _ => return None,
                }
            }
            Kind::Merge(m) => {
                let mut layers: Vec<V> = m
                    .inputs()
                    .iter()
                    .map(input)
                    .collect::<Option<Vec<_>>>()?
                    .into_iter()
                    .flat_map(V::layers)
                    .filter(|v| !matches!(v, V::Flood(_, o) if *o <= 1e-6))
                    .collect();
                match layers.len() {
                    0 => return None,
                    1 => layers.remove(0),
                    _ => V::stack(layers)?,
                }
            }
            Kind::ColorMatrix(c) => match c.kind() {
                ColorMatrixKind::Matrix(m) => input(c.input())?.color_matrix(m)?,
                _ => return None,
            },
            Kind::ComponentTransfer(c) => {
                let source = source.filter(|_| index == 0 && matches!(c.input(), Input::SourceAlpha));
                let srgb = p.color_interpolation() == ColorInterpolation::SRGB;
                transferred(input(c.input())?, [c.func_r(), c.func_g(), c.func_b(), c.func_a()], srgb, source)?
            }
            // Our Outer Glow's silhouette grown by a quarter raster pixel (`export`): a dilation of a
            // plain silhouette by up to that much at 72 ppi is that step.
            Kind::Morphology(m)
                if m.operator() == MorphologyOperator::Dilate
                    && m.radius_x().get() == m.radius_y().get()
                    && f64::from(m.radius_x().get()) * k <= 0.25 + 1e-6 =>
            {
                match input(m.input())? {
                    V::Alpha(s) if s.plain() && !s.normalized => V::Alpha(s),
                    _ => return None,
                }
            }
            Kind::DropShadow(d) if matches!(input(d.input())?, V::Graphic) => {
                let sd = sd(d.std_dev_x().get(), d.std_dev_y().get(), even, blurs)?;
                let shape = Shape { sd, dx: d.dx() as f64, dy: d.dy() as f64, moved: true, ..Shape::default() };
                V::Stack(vec![V::Paint { shape, color: color(d.color()), opacity: d.opacity().get(), clipped: false }, V::Graphic])
            }
            _ => return None,
        };
        results.insert(p.result(), v.clone());
        last = v;
    }
    Some(last)
}

/// The live effects the filters of `group` (in the order they apply) stand for, in user space mapped
/// to the document by `ts`; `blends`: the modes our export recorded ([`blends`]); `blurs`: how a blur
/// that differs by direction reads ([`Blurs`]). `None` when one of them isn't an effect the
/// canvas draws.
fn effects(group: &usvg::Group, ts: Affine, blends: &HashMap<String, String>, blurs: Blurs) -> Option<Vec<Effect>> {
    let k = ts.determinant().abs().sqrt();
    let even = even_space(ts);
    let [a, b, c, d, _, _] = ts.as_coeffs();
    let along = |dx: f64, dy: f64| Vec2::new(a * dx + c * dy, b * dx + d * dy);
    let num = |v: f64| (v * 1000.0).round() / 1000.0;
    let mut out = vec![];
    for (index, f) in group.filters().iter().enumerate() {
        let blur =|sd: f64| num(2.0 * sd * k);
        let mode = blends.get(f.id()).map_or("normal", String::as_str);
        let paint = |c: Color, o: f32| (c.to_hex(), num(o as f64 * 100.0));
        let (id, params) = match eval(f, k, even, blurs, (index == 0).then_some(group))? {
            V::Graphic => continue,
            // SVG blurs in linear light unless the filter asks for sRGB (`color-interpolation-filters`).
            V::Blurred(sd, true, _) => ("blur.gaussian", json!({ "radius": blur(sd), "linear": true })),
            V::Blurred(sd, false, _) => ("blur.gaussian", json!({ "radius": blur(sd) })),
            V::Feathered(sd) => ("stylize.feather", json!({ "radius": blur(sd) })),
            V::BlurFeathered { before, linear, sd } => {
                let params = if linear { json!({ "radius": blur(before), "linear": true }) } else { json!({ "radius": blur(before) }) };
                out.push(Effect { id: "blur.gaussian".into(), params, visible: true });
                ("stylize.feather", json!({ "radius": blur(sd) }))
            }
            V::Stack(layers) => match layers.as_slice() {
                [V::Paint { shape, color, opacity, clipped: false }, V::Graphic] if !shape.inverted && !shape.normalized => {
                    let (color, opacity) = paint(*color, *opacity);
                    if shape.moved {
                        let v = along(shape.dx, shape.dy);
                        let p = json!({ "x": num(v.x), "y": num(v.y), "blur": blur(shape.sd), "color": color, "opacity": opacity, "mode": mode });
                        ("stylize.dropShadow", p)
                    } else {
                        ("stylize.outerGlow", json!({ "blur": blur(shape.sd), "color": color, "opacity": opacity, "mode": mode }))
                    }
                }
                // A fixed subtraction before blur maps to Darkness; proportional intermediate
                // color filters must not be reinterpreted as a different-looking effect.
                [V::Shade { sd, linear, dx, dy, keep, subtract, opacity }, V::Graphic] if *keep == 0.0 || !*linear && *keep == 1.0 => {
                    let v = along(*dx, *dy);
                    let (darkness, opacity) = (num(if *keep == 0.0 { 100.0 } else { *subtract as f64 * 100.0 }), num(*opacity as f64 * 100.0));
                    let p = json!({ "x": num(v.x), "y": num(v.y), "blur": blur(*sd), "shade": "darkness", "darkness": darkness, "opacity": opacity, "mode": mode });
                    ("stylize.dropShadow", p)
                }
                [V::Graphic, V::Paint { shape, color, opacity, clipped: true }] if !shape.moved => {
                    let (color, opacity) = paint(*color, *opacity);
                    let source = if shape.inverted { "edge" } else { "center" };
                    ("stylize.innerGlow", json!({ "blur": blur(shape.sd), "color": color, "opacity": opacity, "mode": mode, "source": source }))
                }
                _ => return None,
            },
            _ => return None,
        };
        out.push(Effect { id: id.into(), params, visible: true });
    }
    Some(out)
}
