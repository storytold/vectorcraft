//! SVG filters → live effects. A filter is read by evaluating its primitives on symbols (the
//! source, its silhouette blurred, moved or inverted, a colour flood, a coloured silhouette…),
//! and the result recognised as one of the effects the canvas draws: Gaussian Blur, Drop Shadow,
//! Outer Glow, Inner Glow or Feather. That covers `feGaussianBlur`, `feDropShadow`, the usual
//! shadow chains (offset, blur, flood or color matrix, composite, merge), blur and shadow graphs
//! with `feBlend` and transparent backdrops (as exported by Figma and others), the object moved and
//! blurred with a fixed amount subtracted from its colors by `feComponentTransfer` (Darkness), and what
//! our export writes, so export → import keeps the effects.

use craft_svg::tree::usvg;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use craft_svg::tree::usvg::filter::{
    ColorInterpolation, ColorMatrixKind, CompositeOperator, Filter, Input, Kind, MorphologyOperator, TransferFunction,
};
use craft_svg::tree::usvg::roxmltree;
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_color::cms::lab::linear_to_srgb;
use vectorcraft_doc::{Document, Effect, SvgFilter};
use vectorcraft_effects::svg_filter::{ClearPrimitives, FilterForm};

use super::filter_budget::{Held, Past};

/// Attribute our export writes on the filter of a shadow or glow whose blend mode isn't normal. The mode
/// comes back on import. A shadow or an Outer Glow lies under the art, and its filter composites normally.
pub(crate) const BLEND: &str = "data-vc-blend";

/// Attribute our export writes on an Inner Glow filter to record its silhouette's alpha gain.
pub(crate) const GLOW_GAIN: &str = "data-vc-glow-gain";

/// Attribute our export writes on the filters of an Inner Glow or a Feather that starts at the outline of
/// its art, whatever the effects of that art paint.
pub(crate) const FROM_OUTLINE: &str = "data-vc-from-outline";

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

/// The wide Feather clips the source to a fade at its outline and then to a softer fade.
/// Each step blurs the solid silhouette with a standard deviation equal to the radius times the
/// first number. It then multiplies the blurred alpha by the second number and adds the third.
pub(crate) const WIDE_FEATHER_STEPS: [(f64, f64, f64); 2] = {
    use vectorcraft_effects::pixel::{WIDE_FEATHER_BLUR, WIDE_FEATHER_CLEAR, WIDE_FEATHER_RANGE};
    [(0.4, 2.0, -1.0), (WIDE_FEATHER_BLUR, 1.0 / WIDE_FEATHER_RANGE, -WIDE_FEATHER_CLEAR / WIDE_FEATHER_RANGE)]
};

/// Editor metadata recorded on an exported filter for reopening it as a live effect.
#[derive(PartialEq)]
pub(super) struct FilterMetadata {
    blend: Option<String>,
    glow_gain: Option<f64>,
    from_outline: bool,
}

/// What our export recorded on the filters of a document ([`filter_metadata`]).
#[derive(Default)]
pub(super) struct RecordedFilters {
    by_id: HashMap<String, FilterMetadata>,
    /// The filters without an `<feImage>`, those without a record included. Empty when nothing is
    /// recorded.
    sources: HashMap<String, Source>,
    /// The ids of the filters in `sources` by the looks of their primitives. Made when first asked for.
    by_looks: std::sync::OnceLock<HashMap<Vec<String>, Vec<String>>>,
}

impl RecordedFilters {
    /// What is recorded on the `<filter>` element that `filter`, on an object with the box `object`
    /// ([`object_box`]), was read from. usvg gives each further element that uses a filter in box units a
    /// copy with an id of its own: that one is found by its primitives. A CSS function has no element, so
    /// nothing is recorded for it.
    fn of(&self, filter: &Filter, object: Rect) -> Option<&FilterMetadata> {
        if self.by_id.is_empty() {
            return None;
        }
        let id = filter.id();
        if self.by_id.contains_key(id) || self.sources.contains_key(id) {
            return self.by_id.get(id);
        }
        if is_function(filter, &self.sources, object) {
            return None;
        }
        let drawn = FilterForm::of(filter);
        let ids = self.by_looks.get_or_init(|| self.ids_by_looks()).get(&looks(&drawn))?;
        let found = read_alike(ids.iter().filter_map(|id| Some((id, self.sources.get(id)?))), &drawn, object);
        // Filters that read alike can record different values.
        let mut records = found.iter().map(|(id, _)| self.by_id.get(*id));
        let first = records.next()??;
        records.all(|r| r == Some(first)).then_some(first)
    }

    /// Whether export recorded [`FROM_OUTLINE`] on one of the filters of `g`.
    pub(super) fn start_at_outline(&self, g: &usvg::Group) -> bool {
        g.filters().iter().any(|f| self.of(f, object_box(g)).is_some_and(|m| m.from_outline))
    }

    fn ids_by_looks(&self) -> HashMap<Vec<String>, Vec<String>> {
        let mut ids: HashMap<Vec<String>, Vec<String>> = HashMap::new();
        for (id, source) in &self.sources {
            if let Some(form) = source.form() {
                ids.entry(looks(form)).or_default().push(id.clone());
            }
        }
        ids
    }
}

/// The looks of the primitives of a filter ([`vectorcraft_effects::svg_filter::PrimitiveForm`]).
fn looks(form: &FilterForm) -> Vec<String> {
    form.primitives.iter().map(|p| p.look.clone()).collect()
}

/// The bounding box of the art in `g` in its user space, which the filters of `g` in box units measure.
pub(super) fn object_box(g: &usvg::Group) -> Rect {
    let b = g.bounding_box();
    Rect::new(b.left().into(), b.top().into(), b.right().into(), b.bottom().into())
}

/// Those of `sources`, each with a key, whose primitives read as those of `drawn`, a filter on an object
/// with the box `object`. When the regions, subregions and color spaces of some can be those of `drawn`, only
/// these.
fn read_alike<'a, K: Copy>(sources: impl Iterator<Item = (K, &'a Source)>, drawn: &FilterForm, object: Rect) -> Vec<(K, &'a Source)> {
    let alike: Vec<_> = sources.filter(|(_, s)| s.reads_as(drawn, object)).collect();
    let near: Vec<_> = alike.iter().copied().filter(|(_, s)| s.may_cover(drawn, object)).collect();
    if near.is_empty() { alike } else { near }
}

/// The blend modes, silhouette gains and [`FROM_OUTLINE`] that our export recorded on the filters of
/// `xml`. `markers` is its text, which can have its data URLs left out ([`super::depth::prescan`]).
pub(super) fn filter_metadata(xml: &roxmltree::Document, markers: &str) -> RecordedFilters {
    if ![BLEND, GLOW_GAIN, FROM_OUTLINE].iter().any(|name| markers.contains(name)) {
        return RecordedFilters::default();
    }
    let by_id: HashMap<_, _> = xml
        .descendants()
        .filter(|n| n.tag_name().name() == "filter")
        .filter_map(|n| {
            let id = n.attribute("id")?;
            let blend = n.attribute(BLEND).map(str::to_owned);
            let glow_gain = n.attribute(GLOW_GAIN).and_then(|v| v.parse::<f64>().ok());
            let from_outline = n.attribute(FROM_OUTLINE) == Some("true");
            (blend.is_some() || glow_gain.is_some() || from_outline).then(|| (id.to_owned(), FilterMetadata { blend, glow_gain, from_outline }))
        })
        .collect();
    if by_id.is_empty() {
        return RecordedFilters::default();
    }
    let mut sources = sources(xml, markers, |_| None);
    // No live effect has an image, and the text of one can be long.
    sources.retain(|_, s| s.primitives.iter().all(|p| p != "feImage"));
    RecordedFilters { by_id, sources, ..Default::default() }
}

/// A `<filter>` element as written ([`sources`]): its XML, its primitives' element names and its
/// place among the filters in document order, and whether it looks different outside the document
/// ([`vectorcraft_effects::svg_filter::depends_on_styles`]). Its check and its primitives as usvg
/// reads them are worked out once, when first asked for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Source {
    xml: String,
    primitives: Vec<String>,
    /// Whether a primitive has an explicit `result="result"` attribute.
    names_result: bool,
    /// Whether its primitives measure lengths in the object's box (`primitiveUnits="objectBoundingBox"`).
    box_units: bool,
    /// Whether its region is in units of the object's box (`filterUnits`).
    box_region: bool,
    /// Whether its region is in user units and a side of it is not a plain number: a percentage of the
    /// viewport, a length with a unit, or left out.
    viewport_region: bool,
    /// How many of its primitives have a side of their subregion in a unit, such as a percentage of the
    /// viewport. Zero when they are in units of the object's box.
    viewport_subregions: usize,
    /// Whether a primitive sets a side of its subregion.
    has_subregions: bool,
    order: usize,
    styled: bool,
    /// The bytes of its XML that are the data URLs of files it links to, or of all its pictures when it is
    /// longer than [`SvgFilter::MAX_XML`].
    held: usize,
    /// The names of those files.
    files: Vec<Arc<str>>,
    name: std::sync::OnceLock<Option<String>>,
    form: std::sync::OnceLock<Option<FilterForm>>,
    clear: std::sync::OnceLock<Option<ClearPrimitives>>,
}

impl Source {
    /// The filter's name when [`vectorcraft_effects::svg_filter::check`] takes it.
    fn name(&self) -> Option<&String> {
        self.name.get_or_init(|| vectorcraft_effects::svg_filter::check(&self.xml).ok()).as_ref()
    }

    /// The filter as usvg reads it ([`vectorcraft_effects::svg_filter::filter_form`]).
    fn form(&self) -> Option<&FilterForm> {
        self.form.get_or_init(|| vectorcraft_effects::svg_filter::filter_form(&self.xml)).as_ref()
    }

    /// When its primitives read as clear floods ([`ClearPrimitives`]).
    fn clear_primitives(&self) -> Option<&ClearPrimitives> {
        self.clear.get_or_init(|| ClearPrimitives::of(&self.xml)).as_ref()
    }

    /// Are its primitives those of `drawn`, a filter on an object with the box `object`?
    fn reads_as(&self, drawn: &FilterForm, object: Rect) -> bool {
        let size = self.box_units.then_some((object.width() as f32, object.height() as f32));
        self.form().is_some_and(|form| drawn.has_primitives_of(form, size))
    }

    /// Are its region, subregions and color spaces those of `drawn`, a filter on an object with the box
    /// `object`? `None` when some can't be told from the filter element, and the rest does not differ.
    fn covers(&self, drawn: &FilterForm, object: Rect) -> Option<bool> {
        let form = self.form()?;
        let region = (!self.viewport_region).then(|| drawn.has_region_of(form, self.box_region.then_some(object)));
        let spaces = (!self.styled).then(|| drawn.has_color_spaces_of(form));
        let parts = [region, spaces, self.has_subregions_of(drawn, form, object)];
        if parts.contains(&Some(false)) { Some(false) } else { parts.iter().all(Option::is_some).then_some(true) }
    }

    /// Are the subregions of its primitives, which read as `form`, those of `drawn` ([`Self::covers`])? When no
    /// primitive sets a side, each one is the region.
    fn has_subregions_of(&self, drawn: &FilterForm, form: &FilterForm, object: Rect) -> Option<bool> {
        if !self.has_subregions {
            return Some(drawn.fills_region());
        }
        let told = self.box_units == self.box_region && !self.viewport_region && self.viewport_subregions == 0;
        told.then(|| drawn.has_subregions_of(form, self.box_region.then_some(object)))
    }

    /// Can its region, subregions and color spaces be those of `drawn` ([`Self::covers`])?
    fn may_cover(&self, drawn: &FilterForm, object: Rect) -> bool {
        self.covers(drawn, object) != Some(false)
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
    sources_matching(xml, markers, href, |_, _| true)
}

/// The filters `ids` of an SVG image, which its outlined effects need ([`super::outlined`]): without them
/// the silhouettes would paint. The image's other filters are not kept. `href` gives the href of each key, as in
/// [`sources`].
pub(super) fn outlined_sources(
    xml: &roxmltree::Document,
    ids: &HashSet<&str>,
    href: impl Fn(&str) -> Option<(Arc<str>, Option<Arc<str>>)>,
) -> HashMap<String, Source> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let mut sources = sources_matching(xml, xml.input_text(), href, |_, id| ids.contains(id));
    // Without its primitives a source is found by its id alone ([`source_of`]): a filter that is not kept
    // can have the same ones.
    sources.values_mut().for_each(|s| s.primitives.clear());
    sources
}

/// Builds sources only for filters selected by `keep`.
fn sources_matching(
    xml: &roxmltree::Document,
    markers: &str,
    href: impl Fn(&str) -> Option<(Arc<str>, Option<Arc<str>>)>,
    keep: impl Fn(roxmltree::Node, &str) -> bool,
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
            let id = n.attribute("id").filter(|id| keep(n, id))?.to_string();
            // usvg skips the other elements, such as a `<desc>`.
            let (mut names_result, mut has_subregions) = (false, false);
            let mut in_units = 0;
            let primitives = n
                .children()
                .filter(|p| p.tag_name().namespace() == Some(super::SVG_NS) && p.tag_name().name().starts_with("fe"))
                .map(|p| {
                    names_result |= p.attribute("result") == Some("result");
                    has_subregions |= REGION_SIDES.iter().any(|&side| p.has_attribute(side));
                    in_units += usize::from(vectorcraft_effects::svg_filter::measured_sides(p).next().is_some());
                    p.tag_name().name().to_string()
                })
                .collect();
            let (mut xml, mut held, files) = hrefs_as_written(n, vectorcraft_effects::svg_filter::element_xml(n, text)?, &href);
            // A filter of another file is under an id made up for it, with its own as its label.
            // That may be longer than the name of an effect.
            let name: String = n.attribute("data-name").unwrap_or_default().trim().chars().take(vectorcraft_effects::svg_filter::MAX_NAME).collect();
            if super::made_up(&id)
                && !name.is_empty()
                && let Some(named) = vectorcraft_effects::svg_filter::with_id(&xml, &name)
            {
                xml = named;
            }
            if xml.len() > SvgFilter::MAX_XML {
                held = held.max(SvgFilter::pictures(&xml));
            }
            let styled = vectorcraft_effects::svg_filter::depends_on_styles(n, &styles);
            let box_units = n.attribute("primitiveUnits").is_some_and(|u| u.trim() == "objectBoundingBox");
            let box_region = n.attribute("filterUnits") != Some("userSpaceOnUse");
            let viewport_region = !box_region && REGION_SIDES.iter().any(|&a| n.attribute(a).is_none_or(|v| v.trim().parse::<f64>().is_err()));
            let viewport_subregions = if box_units { 0 } else { in_units };
            let source = Source {
                xml,
                primitives,
                names_result,
                box_units,
                box_region,
                viewport_region,
                viewport_subregions,
                has_subregions,
                order,
                held,
                styled,
                files,
                ..Default::default()
            };
            Some((id, source))
        })
        .collect()
}

/// The attributes of the region of a filter and of the subregion of a primitive.
const REGION_SIDES: [&str; 4] = ["x", "y", "width", "height"];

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

/// The element name of a primitive from its look ([`vectorcraft_effects::svg_filter::PrimitiveForm`]).
fn element_name(look: &str) -> String {
    format!("fe{}", look.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default())
}

/// The source of `filter`, which is on `group`: the one with its id, or the one that reads as it on that object.
/// Of several that draw the same there, it is the first in document order. The canvas measures the box with the
/// strokes, so for a stroked object one with its lengths in user units comes before one with lengths in units of
/// the box. `None` when several can differ.
fn source_of<'a>(filter: &Filter, sources: &'a HashMap<String, Source>, group: &usvg::Group) -> Option<&'a Source> {
    use vectorcraft_effects::svg_filter::with_id;
    let object = object_box(group);
    let stroked = group.stroke_bounding_box() != group.bounding_box();
    if let Some(s) = sources.get(filter.id()) {
        return Some(s);
    }
    let drawn = FilterForm::of(filter);
    let names: Vec<String> = drawn.primitives.iter().map(|p| element_name(&p.look)).collect();
    let fits = |s: &Source| s.primitives.len() == names.len() && s.primitives.iter().zip(&names).all(|(own, read)| own == read || read == "feFlood");
    let same: Vec<&Source> = sources.values().filter(|s| fits(s)).collect();
    if let [one] = same.as_slice() {
        return Some(one);
    }
    let alike = read_alike(same.iter().map(|s| ((), *s)), &drawn, object);
    let Some(first) = alike.iter().map(|(_, s)| *s).min_by_key(|s| (stroked && s.box_units, stroked && s.box_region, s.order)) else {
        // An `<feImage>` is placed on the object, and the document's styles can change a filter: neither reads
        // as its source does by itself.
        let mut named = same.into_iter().filter(|s| match s.form() {
            Some(form) => form.primitives.iter().map(|p| element_name(&p.look)).eq(names.iter().map(String::as_str)),
            None => s.primitives == names,
        });
        return named.next().filter(|_| named.next().is_none());
    };
    let unnamed = with_id(&first.xml, "");
    let draws_the_same = |s: &Source| s.covers(&drawn, object) == Some(true);
    (alike.iter().all(|(_, s)| with_id(&s.xml, "") == unnamed) || alike.iter().all(|(_, s)| draws_the_same(s))).then_some(first)
}

/// The element of the one primitive that usvg reads a CSS filter function as, when `filter` can be one.
fn function_element(filter: &Filter) -> Option<&'static str> {
    let [p] = filter.primitives() else { return None };
    let element = match p.kind() {
        Kind::GaussianBlur(_) => "feGaussianBlur",
        Kind::DropShadow(_) => "feDropShadow",
        _ => return None,
    };
    (p.result() == "result" && p.rect() == filter.rect()).then_some(element)
}

/// Is `filter`, on an object with the box `object` ([`object_box`]), a CSS function? One has no filter region
/// of its own. A `<filter>` element that reads as `filter` on that object is taken for its source, as is one
/// with the same region and primitive that the document's styles can change.
pub(super) fn is_function(filter: &Filter, sources: &HashMap<String, Source>, object: Rect) -> bool {
    let Some(element) = function_element(filter) else { return false };
    if sources.contains_key(filter.id()) {
        return false;
    }
    let drawn = FilterForm::of(filter);
    let reads_as = |s: &Source| (s.styled || s.reads_as(&drawn, object)) && s.may_cover(&drawn, object);
    !sources.values().any(|s| s.names_result && s.primitives.as_slice() == [element] && reads_as(s))
}

/// How a filter of a list is imported when the list isn't all live effects ([`steps_kept`]).
enum KeptStep<'a> {
    /// A `<filter>` element with its name, as an Effect › SVG Filters effect. With `region`, that
    /// becomes the filter's region, in its user space. `subregions` are those of its primitives there when
    /// the viewport measures a side of one ([`Source::viewport_subregions`]), and empty otherwise. One is
    /// `None` when it has no area.
    Source { source: &'a Source, name: &'a String, region: Option<Rect>, subregions: Vec<Option<usvg::NonZeroRect>> },
    /// A CSS function, which has no XML to keep, as its live effect.
    Function(Option<Effect>),
}

/// The most a region written into a filter adds to its XML, in bytes: ` filterUnits="userSpaceOnUse"`, and
/// each of `x`, `y`, `width` and `height` as ` height="…"` with a number made from single precision, of
/// up to 17 digits after up to 46 zeros, a sign and a point.
const REGION_XML: usize = 32 + 4 * (10 + 66);

/// The most that the numbers written into the subregion of a primitive add to its XML, in bytes.
const SUBREGION_XML: usize = 4 * 66;

impl KeptStep<'_> {
    /// Store what the viewport measures in user units, as `filter` was read: the filter's region, which one
    /// that runs `later` in a list always needs, and the subregions of its primitives. False when the XML
    /// can't be rewritten so.
    fn resolve_regions(&mut self, filter: &Filter, later: bool) -> bool {
        let KeptStep::Source { source, region, subregions, .. } = self else { return true };
        let needs_region = later || source.viewport_region;
        if !needs_region && source.viewport_subregions == 0 {
            return true;
        }
        let region_xml = if needs_region { REGION_XML } else { 0 };
        if !source.files.is_empty() || source.xml.len() + region_xml + source.viewport_subregions * SUBREGION_XML > SvgFilter::MAX_XML {
            return false;
        }
        if source.viewport_subregions > 0 {
            let Some(read) = source.clear_primitives().and_then(|clear| clear.subregions(filter)) else { return false };
            *subregions = read;
        }
        if needs_region {
            let resolved = super::importer::region_rect(filter.rect());
            if source.box_units || ![resolved.x0, resolved.y0, resolved.x1, resolved.y1].into_iter().all(f64::is_finite) {
                return false;
            }
            *region = Some(resolved);
        }
        true
    }

    /// What the effect will hold, before its XML is copied. `None` for a CSS function.
    fn held(&self) -> Option<Held> {
        let KeptStep::Source { source, region, subregions, .. } = self else { return None };
        let written = if subregions.is_empty() { 0 } else { source.viewport_subregions * SUBREGION_XML };
        let xml = source.xml.len() + region.map_or(0, |_| REGION_XML) + written;
        Some(Held { xml, pictures: source.held, has_files: !source.files.is_empty() })
    }
}

/// The effects of `filters` ([`steps_kept`]), in the order they apply. An Effect › SVG Filters
/// effect holds its filter's XML, in user space mapped to the document by `ts`.
/// `None` when `ts` scales the user space past what the effect measures (0.001 to 1000 points to a unit,
/// as the square root of its area scale) or stretches its axes past what the effect's `axes` hold.
/// Where `ts` moves the user space is the effect's `origin`; a user space that `ts` turns, skews
/// or scales unevenly keeps those directions in the effect's `axes`, so the filter runs in the
/// element's own user space as SVG 1.1 defines it (<https://www.w3.org/TR/SVG11/filters.html#FilterEffectsRegion>).
fn kept(filters: Vec<KeptStep>, ts: Affine) -> Option<Steps> {
    let space = vectorcraft_effects::svg_filter::user_space(ts)?;
    let effect = |step: KeptStep| {
        let (source, name, region, subregions) = match step {
            KeptStep::Source { source, name, region, subregions } => (source, name, region, subregions),
            KeptStep::Function(effect) => return Some(effect),
        };
        #[cfg(test)]
        COPIED.set(COPIED.get() + 1);
        let xml = if region.is_some() || !subregions.is_empty() {
            vectorcraft_effects::svg_filter::with_user_regions(&source.xml, region, &subregions)?
        } else {
            source.xml.clone()
        };
        let mut params = json!({ "name": name, "xml": xml, "scale": space.scale, "origin": space.origin });
        if let Some(axes) = space.axes {
            params["axes"] = json!(axes);
        }
        Some(Some(Effect { id: vectorcraft_effects::SVG_FILTER.into(), params, visible: true }))
    };
    filters.into_iter().map(effect).collect()
}

#[cfg(test)]
thread_local! {
    /// How many times [`kept`] copied a filter's XML on this thread.
    pub(super) static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `filter` as [`kept`] takes it: its source in `sources` with its name, or the live effect that draws a CSS
/// function on `art`. A filter styled by the document is left out rather than drawn differently.
fn step_kept<'a>(
    filter: &Arc<Filter>,
    ts: Affine,
    metadata: &RecordedFilters,
    sources: &'a HashMap<String, Source>,
    art: Art,
) -> Option<KeptStep<'a>> {
    let object = object_box(art.group);
    if is_function(filter, sources, object) {
        // `blur()` and `drop-shadow()` follow the alpha of what they run on, whatever the earlier filters
        // of the list paint, so the function is read by itself.
        return exact_effects(std::slice::from_ref(filter), ts, metadata, art)?.pop().map(KeptStep::Function);
    }
    let source = source_of(filter, sources, art.group).filter(|s| !s.styled)?;
    Some(KeptStep::Source { source, name: source.name()?, region: None, subregions: vec![] })
}

/// `filters` as [`kept`] takes them, when it takes them all. `None` when the source of one
/// isn't in `sources`, looks different outside the document, or isn't a filter the effect draws
/// ([`vectorcraft_effects::svg_filter::check`]) or can't run after the others in a list with a CSS function
/// ([`KeptStep::runs_later`]), when no live effect draws a CSS function exactly,
/// or when [`kept`] doesn't take `ts`. An `alpha_mask` makes paints and live shadows white, which the filters
/// around a function may read, so a list with one isn't taken there. No XML is copied.
fn steps_kept<'a>(
    filters: &[Arc<Filter>],
    ts: Affine,
    metadata: &RecordedFilters,
    sources: &'a HashMap<String, Source>,
    art: Art,
    alpha_mask: bool,
) -> Option<Vec<KeptStep<'a>>> {
    vectorcraft_effects::svg_filter::user_space(ts)?;
    let mut steps = filters.iter().map(|filter| step_kept(filter, ts, metadata, sources, art)).collect::<Option<Vec<_>>>()?;
    let has_function = steps.iter().any(|step| matches!(step, KeptStep::Function(_)));
    if has_function && alpha_mask {
        return None;
    }
    for (at, (step, filter)) in steps.iter_mut().zip(filters).enumerate() {
        if !step.resolve_regions(filter, at > 0) && has_function {
            return None;
        }
    }
    Some(steps)
}

/// The SVG Filters effect that keeps `filter`, which runs on `art` after others of its list, with its region in
/// user units. `None` when it can't be kept ([`steps_kept`]) or `take` refuses what the effect would hold.
pub(super) fn kept_later(
    filter: &Arc<Filter>,
    ts: Affine,
    metadata: &RecordedFilters,
    sources: &HashMap<String, Source>,
    art: Art,
    take: impl FnOnce(Held) -> Result<(), Past>,
) -> Option<Effect> {
    let mut step = step_kept(filter, ts, metadata, sources, art)?;
    if !step.resolve_regions(filter, true) {
        return None;
    }
    take(step.held()?).ok()?;
    kept(vec![step], ts)?.pop()?
}

/// Gives the one primitive of each `<filter>` in an SVG image, `xml`, another result when it is the one of a CSS
/// function ([`is_function`]). The filters of an image are not kept as sources to tell them from functions by.
/// Nothing changes when a style rule could match the name of the result.
pub(super) fn rename_function_results(xml: &roxmltree::Document, edits: &mut super::prepass::Edits) {
    if super::prepass::has_attribute_selectors(xml) {
        return;
    }
    for filter in xml.descendants().filter(|n| n.has_tag_name((super::SVG_NS, "filter"))) {
        let mut primitives = filter.children().filter(|p| p.tag_name().name().starts_with("fe"));
        let (Some(only), None) = (primitives.next(), primitives.next()) else { continue };
        for a in only.attributes().filter(|a| a.name() == "result" && a.value() == "result") {
            edits.set_value(a, "r");
        }
    }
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
    dilated: bool,
    /// Made solid first: any alpha is full.
    solid: bool,
    /// Alpha was scaled by the recorded gain to preserve pixel coverage at the edge of the least
    /// opaque paint.
    normalized: bool,
}

impl Shape {
    /// Unblurred, unmoved, uninverted and undilated, whatever its alpha was multiplied by.
    fn plain(self) -> bool {
        self == Shape { solid: self.solid, normalized: self.normalized, ..Shape::default() }
    }
}

/// What a filter primitive's result is, as far as the effects go.
#[derive(Clone, Debug)]
enum V {
    /// `SourceGraphic`.
    Graphic,
    /// The source blurred (σ), on linear RGB values when `true`.
    Blurred(f64, bool),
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
    /// The source inside its blurred raw alpha (σ), and then in its own alpha when `clipped`: a Feather that
    /// follows the raw alpha.
    RawFeather {
        sd: f64,
        clipped: bool,
    },
    /// A Feather with its fade and clip applied.
    Feathered(f64),
    /// The solid silhouette blurred (σ) and faded as this step of [`FEATHER_STEPS`].
    Fade(f64, usize),
    /// The combined feather fade clipped to the solid, unblurred silhouette.
    ClippedFade(f64),
    /// This is the solid silhouette blurred by the given standard deviation and mapped by the given step.
    WideFade(f64, usize),
    /// This is the source clipped to the first wide Feather step, at the given standard deviation.
    WideEdge(f64),
    /// This is a wide Feather with the given radius.
    WideFeathered(f64),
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

/// A flood at or below this opacity paints nothing.
const CLEAR: f32 = 1e-6;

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
            V::Graphic => V::Blurred(sd, linear),
            V::Blurred(a, l) => V::Blurred(add(a), l || linear),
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
            V::Blurred(sd, linear) => V::Shade { sd, linear, dx, dy, keep: 1.0, subtract: 0.0, opacity: 1.0 },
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
            V::Blurred(sd, linear) => (sd, linear, 0.0, 0.0, 1.0, 0.0, 1.0),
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
            // A different mask changes the paint unless it is transparent. A repeated clip multiplies
            // fractional coverage again unless it is solid; the live effect only clips once.
            (V::Paint { shape, color, opacity, clipped }, V::Alpha(s))
                if s.plain() && (opacity == 0.0 || s.solid == shape.solid && s.normalized == shape.normalized && (s.solid || !clipped)) =>
            {
                V::Paint { shape, color, opacity, clipped: true }
            }
            (V::Graphic, V::Alpha(s)) if !s.moved && !s.inverted && !s.normalized && !s.dilated => {
                if s.solid {
                    V::Feathered(s.sd)
                } else {
                    V::RawFeather { sd: s.sd, clipped: false }
                }
            }
            (V::RawFeather { sd, clipped: false }, V::Alpha(s)) if s == Shape::default() => V::RawFeather { sd, clipped: true },
            (V::Graphic, V::Stack(steps)) if feather_sd(&steps)? == 0.0 => V::Feathered(0.0),
            (V::Stack(steps), V::Alpha(s)) if s == (Shape { solid: true, ..Shape::default() }) => V::ClippedFade(feather_sd(&steps)?),
            (V::Graphic, V::ClippedFade(0.0)) => V::Feathered(0.0),
            // A Feather blurs the sRGB values of its source by the σ of its fade.
            (V::Blurred(blur, false), V::ClippedFade(sd)) if (blur - sd).abs() < 1e-6 => V::Feathered(sd),
            (V::Graphic, V::WideFade(sd, 0)) => V::WideEdge(sd),
            (V::WideEdge(edge), V::WideFade(soft, 1)) => V::WideFeathered(wide_feather_radius(edge, soft)?),
            _ => return None,
        })
    }

    /// A silhouette (or the blurred source, by its alpha) painted by a colour matrix that ignores
    /// the colour channels: the matrix's constant colour, at its alpha scale. The matrix works on linear
    /// RGB values when `linear`.
    fn color_matrix(self, m: &[f32], linear: bool, blurs: Blurs) -> Option<V> {
        let shape = match self {
            V::Alpha(s) => s,
            V::Blurred(sd, _) => Shape { sd, ..Shape::default() },
            _ => return None,
        };
        let row = |r: usize| m.get(r * 5..r * 5 + 5);
        let (Some(r), Some(g), Some(b), Some(a)) = (row(0), row(1), row(2), row(3)) else { return None };
        let colour_only = [r, g, b].iter().all(|row| row.iter().take(4).all(|v| *v == 0.0));
        let alpha_only = a.iter().take(3).all(|v| *v == 0.0) && a.get(4) == Some(&0.0);
        let (Some(cr), Some(cg), Some(cb), Some(k)) = (r.get(4), g.get(4), b.get(4), a.get(3)) else { return None };
        // Multiplying fractional alpha by more than 1 isn't an opacity. A solid silhouette has none until
        // it is blurred.
        let fractional = !shape.solid || shape.sd > 0.0;
        let stronger = (shape.normalized || blurs == Blurs::Exact && fractional) && *k > 1.0;
        let channel = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            if linear { linear_to_srgb(v) } else { v }
        };
        (colour_only && alpha_only && !stronger).then(|| V::Paint {
            shape,
            color: Color::rgb(channel(*cr), channel(*cg), channel(*cb)),
            opacity: k.clamp(0.0, 1.0),
            clipped: false,
        })
    }
}

/// This checks whether `s` equals `share` times `sd`, allowing for export rounding to three decimals.
fn is_share(s: f64, share: f64, sd: f64) -> bool {
    // usvg reads them in single precision.
    let slack = |v: f64| 1e-9 + 1e-6 * v;
    let rounded = |v: f64| (v - (v * 1000.0).round() / 1000.0).abs() <= slack(v);
    let off = (s - share * sd).abs();
    // Rounding moves the step by up to half a thousandth, and the whole σ by as much.
    off <= slack(sd) || rounded(s) && rounded(sd) && off <= 5e-4 * (1.0 + share) + slack(sd)
}

/// This returns the standard deviation if each layer is its expected share from [`FEATHER_STEPS`].
fn feather_sd(layers: &[V]) -> Option<f64> {
    let Some(&V::Fade(sd, _)) = layers.last() else { return None };
    let step = |(at, (v, (share, _))): (usize, (&V, &(f64, _)))| matches!(v, V::Fade(s, step) if *step == at && is_share(*s, *share, sd));
    (layers.len() == FEATHER_STEPS.len() && layers.iter().zip(&FEATHER_STEPS).enumerate().all(step)).then_some(sd)
}

/// This returns the wide Feather radius if both standard deviations match [`WIDE_FEATHER_STEPS`].
fn wide_feather_radius(edge: f64, soft: f64) -> Option<f64> {
    let [(edge_share, ..), (soft_share, ..)] = WIDE_FEATHER_STEPS;
    is_share(edge, edge_share / soft_share, soft).then_some(soft / soft_share)
}

/// This finds the step whose alpha transfer matches exactly or after export rounding to four decimals.
fn wide_feather_step(alpha: &TransferFunction) -> Option<usize> {
    let TransferFunction::Linear { slope, intercept } = alpha else { return None };
    // usvg reads them in single precision.
    let is = |read: f32, v: f64| [v, (v * 1e4).round() / 1e4].iter().any(|v| *v as f32 == read);
    WIDE_FEATHER_STEPS.iter().position(|(_, s, i)| is(*slope, *s) && is(*intercept, *i))
}

/// A primitive cuts the filter's region if its own region leaves part of the filter's region out.
/// A clear flood cuts nothing.
fn cuts(f: &Filter) -> bool {
    let region = f.rect();
    // usvg works the sides out from the size again, in single precision.
    let slack = 1e-6 * [region.left(), region.top(), region.right(), region.bottom()].into_iter().fold(0.0_f32, |most, v| most.max(v.abs()));
    f.primitives().iter().any(|p| {
        if matches!(p.kind(), Kind::Flood(flood) if flood.opacity().get() <= CLEAR) {
            return false;
        }
        let r = p.rect();
        r.left() > region.left() + slack
            || r.top() > region.top() + slack
            || r.right() < region.right() - slack
            || r.bottom() < region.bottom() - slack
    })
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

/// How [`effects`] reads what the effects don't draw: a blur that differs by direction in the document, a
/// blur or an offset past their limits, a primitive that cuts its result ([`cuts`]), a color matrix that
/// multiplies fractional alpha by more than 1, a moved solid silhouette of translucent art ([`glows`]), and an
/// Inner Glow or raw Feather whose silhouette differs from the canvas's
/// ([`Painted::draws`], [`Painted::draws_feather`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blurs {
    /// Not as an effect: the filter is left for an SVG Filters effect ([`kept`]), which draws it.
    Exact,
    /// Each as the nearest an effect has: the even blur of the mean standard deviation, the limit, an effect
    /// (other than a Feather) without the cut, full opacity, a shadow of the art's own alpha, and an Inner
    /// Glow or a Feather of the silhouette the canvas uses. The import warns about it.
    Nearest,
}

/// Whether the linear part of `ts` scales every direction by the same amount (a turn, a flip and
/// an even scale), so an even blur stays even in the document.
pub(super) fn even_space(ts: Affine) -> bool {
    let [a, b, c, d, _, _] = ts.as_coeffs();
    let tol = 1e-9 * ts.determinant().abs().sqrt().max(1.0);
    let near = |p: f64, q: f64| (p - q).abs() <= tol;
    (near(a, d) && near(b, -c)) || (near(a, -d) && near(b, c))
}

/// The live effect of each filter, in order. `None` means the filter has no live effect.
/// Its filter region still clips the art.
pub(super) type Steps = Vec<Option<Effect>>;

/// The live effects for `filters` in order, mapped to the document by `ts`, on `art`.
/// Returns `None` if any filter cannot be represented as a live effect.
pub(super) fn exact_effects(filters: &[Arc<Filter>], ts: Affine, metadata: &RecordedFilters, art: Art) -> Option<Steps> {
    effects(filters, ts, metadata, art, Blurs::Exact)
}

/// `filters` that [`exact_effects`] doesn't take, as SVG Filters effects that keep their XML, with
/// the CSS functions among them as live effects ([`kept`]), else all as the live effects nearest them
/// ([`Blurs::Nearest`]). With whether they are the latter. `None` when neither takes them. `take` counts what effects that keep
/// the filters will hold before any XML is copied; what it refuses is the error. In an `alpha_mask` the
/// nearest live effects come first when a shadow or glow paints a color other than white.
pub(super) fn fallback_effects(
    filters: &[Arc<Filter>],
    ts: Affine,
    metadata: &RecordedFilters,
    sources: &HashMap<String, Source>,
    art: Art,
    alpha_mask: bool,
    take: impl FnOnce(Held) -> Result<(), Past>,
) -> Result<Option<(Steps, bool)>, Past> {
    if let Some(fx) = alpha_mask.then(|| nearest_in_alpha_mask(filters, ts, metadata, art)).flatten() {
        return Ok(Some((fx, true)));
    }
    let Some(steps) = steps_kept(filters, ts, metadata, sources, art, alpha_mask) else {
        return Ok(effects(filters, ts, metadata, art, Blurs::Nearest).map(|fx| (fx, true)));
    };
    take(steps.iter().filter_map(KeptStep::held).fold(Held::default(), Held::and))?;
    Ok(kept(steps, ts).map(|fx| (fx, false)))
}

/// Does the import make live effects of all `filters` ([`exact_effects`], [`fallback_effects`])? No filter's
/// XML is copied to find out.
pub(super) fn live(
    filters: &[Arc<Filter>],
    ts: Affine,
    metadata: &RecordedFilters,
    sources: &HashMap<String, Source>,
    art: Art,
    alpha_mask: bool,
) -> bool {
    let draws = |blurs| effects(filters, ts, metadata, art, blurs).is_some();
    draws(Blurs::Exact)
        || alpha_mask && nearest_in_alpha_mask(filters, ts, metadata, art).is_some()
        || draws(Blurs::Nearest) && steps_kept(filters, ts, metadata, sources, art, alpha_mask).is_none()
}

/// The nearest live effects when a shadow or glow has positive opacity and paints a color other than
/// white. An alpha mask makes live shadows and glows white. An SVG Filters effect keeps its color.
fn nearest_in_alpha_mask(filters: &[Arc<Filter>], ts: Affine, metadata: &RecordedFilters, art: Art) -> Option<Steps> {
    let paints = |e: &Effect| match e.id.as_str() {
        "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow" => {
            let nonwhite = if e.params["shade"] == "darkness" {
                e.params["darkness"].as_f64().is_some_and(|percent| percent > 0.0)
            } else {
                e.params["color"] != "#ffffff"
            };
            e.params["opacity"].as_f64().is_some_and(|percent| percent > 0.0) && nonwhite
        }
        _ => false,
    };
    effects(filters, ts, metadata, art, Blurs::Nearest).filter(|fx| fx.iter().flatten().any(paints))
}

fn color(c: usvg::Color) -> Color {
    Color::rgb8(c.red, c.green, c.blue)
}

/// Transfer functions on the source or its silhouette, separately from filter graph traversal.
fn transferred(v: V, [r, g, b, a]: [&TransferFunction; 4], srgb: bool, glow_gain: Option<f32>) -> Option<V> {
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
            && glow_gain == Some(*slope));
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
    if let (V::Alpha(s), Some(step), true) = (&v, wide_feather_step(a), identity)
        && *s == (Shape { sd: s.sd, solid: true, ..Shape::default() })
    {
        return Some(V::WideFade(s.sd, step));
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
/// `recorded` holds the values recorded for this filter. Returns `None` when a primitive does
/// something the effects cannot represent.
fn eval(f: &Filter, k: f64, even: bool, blurs: Blurs, recorded: Option<&FilterMetadata>) -> Option<V> {
    // usvg stores the transfer slope in single precision.
    let glow_gain = recorded.and_then(|m| m.glow_gain).map(|gain| gain as f32);
    // An Inner Glow blends with the art as our export wrote it, and gets its mode from the record.
    let glow_blends = |mode, over: &V, under: &V| {
        matches!((over, under), (V::Paint { clipped: true, .. }, V::Graphic))
            && recorded.and_then(|m| m.blend.as_deref()) == Some(crate::css::blend_css(super::convert::blend(mode)))
    };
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
                let transparent = |v: &V| matches!(v, V::Flood(_, o) if *o <= CLEAR);
                if transparent(&b_in) {
                    a
                } else if transparent(&a) {
                    b_in
                } else if b.mode() == usvg::BlendMode::Normal || glow_blends(b.mode(), &a, &b_in) {
                    V::stack(b_in.layers().into_iter().chain(a.layers()).collect())?
                } else {
                    return None;
                }
            }
            Kind::Composite(c) => {
                let (a, b) = (input(c.input1())?, input(c.input2())?);
                let transparent = |v: &V| matches!(v, V::Flood(_, o) if *o <= CLEAR);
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
                    .filter(|v| !matches!(v, V::Flood(_, o) if *o <= CLEAR))
                    .collect();
                match layers.len() {
                    0 => return None,
                    1 => layers.remove(0),
                    _ => V::stack(layers)?,
                }
            }
            Kind::ColorMatrix(c) => match c.kind() {
                ColorMatrixKind::Matrix(m) => {
                    let linear = p.color_interpolation() == ColorInterpolation::LinearRGB;
                    input(c.input())?.color_matrix(m, linear, blurs)?
                }
                _ => return None,
            },
            Kind::ComponentTransfer(c) => {
                let glow_gain = glow_gain.filter(|_| index == 0 && matches!(c.input(), Input::SourceAlpha));
                let srgb = p.color_interpolation() == ColorInterpolation::SRGB;
                transferred(input(c.input())?, [c.func_r(), c.func_g(), c.func_b(), c.func_a()], srgb, glow_gain)?
            }
            // Outer Glow grows its silhouette by up to a quarter point.
            Kind::Morphology(m)
                if m.operator() == MorphologyOperator::Dilate
                    && m.radius_x().get() == m.radius_y().get()
                    && f64::from(m.radius_x().get()) * k <= 0.25 + 1e-6 =>
            {
                match input(m.input())? {
                    V::Alpha(s) if s.plain() && !s.normalized => V::Alpha(Shape { dilated: true, ..s }),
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

fn num(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Round a finite length within the live effect's limits.
fn live_length(v: f64, min: f64, max: f64, blurs: Blurs) -> Option<f64> {
    if !v.is_finite() {
        return None;
    }
    match blurs {
        // Clamp before rounding to avoid overflow.
        Blurs::Nearest => Some(num(v.clamp(min, max))),
        Blurs::Exact => {
            let rounded = num(v);
            (min..=max).contains(&rounded).then_some(rounded)
        }
    }
}

/// The live effects for `filters` in the order they apply, mapped to the document by `ts`.
/// `metadata` holds the values recorded by [`filter_metadata`], `art` is what the first filter runs on,
/// and `blurs` controls how to read what the effects don't draw. Returns `None` when the canvas
/// cannot draw one of the effects.
fn effects(filters: &[Arc<Filter>], ts: Affine, metadata: &RecordedFilters, art: Art, blurs: Blurs) -> Option<Steps> {
    let object = object_box(art.group);
    let mut painted = Painted { art, translucent: art.translucent, earlier_silhouette: false, image: art.is_image() };
    let k = ts.determinant().abs().sqrt();
    let even = even_space(ts);
    let [a, b, c, d, _, _] = ts.as_coeffs();
    // An offset in the document. The canvas draws one up to a limit too.
    let along = |dx: f64, dy: f64| {
        let limit = vectorcraft_effects::SHADOW_MAX_OFFSET;
        Some(Vec2::new(live_length(a * dx + c * dy, -limit, limit, blurs)?, live_length(b * dx + d * dy, -limit, limit, blurs)?))
    };
    let mut out = vec![];
    let radius = |sd: f64| live_length(2.0 * sd * k, 0.0, vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS, blurs);
    for f in filters {
        let cut = cuts(f);
        if cut && blurs == Blurs::Exact {
            return None;
        }
        let recorded = metadata.of(f, object);
        let mode = recorded.and_then(|m| m.blend.as_deref()).unwrap_or("normal");
        let paint = |c: Color, o: f32| (c.to_hex(), num(o as f64 * 100.0));
        let glow_gain = recorded.and_then(|m| m.glow_gain);
        // Our export wrote the effect from the outline of the art, where the canvas starts it over any paint.
        let from_outline = recorded.is_some_and(|m| m.from_outline);
        let (id, params) = match eval(f, k, even, blurs, recorded)? {
            V::Graphic => {
                out.push(None);
                continue;
            }
            // SVG blurs in linear light unless the filter asks for sRGB (`color-interpolation-filters`).
            V::Blurred(sd, true) => ("blur.gaussian", json!({ "radius": radius(sd)?, "linear": true })),
            V::Blurred(sd, false) => ("blur.gaussian", json!({ "radius": radius(sd)? })),
            // A step with a region of its own can cut the art, which a Feather doesn't.
            V::Feathered(_) | V::RawFeather { .. } | V::WideFeathered(_) if cut => return None,
            V::RawFeather { clipped, .. } if blurs == Blurs::Exact && !from_outline && !painted.draws_feather(clipped) => return None,
            V::Feathered(sd) | V::RawFeather { sd, .. } => ("stylize.feather", json!({ "radius": radius(sd)? })),
            V::WideFeathered(r) => ("stylize.feather", json!({ "radius": radius(r / 2.0)?, "wide": true })),
            V::Stack(layers) => match layers.as_slice() {
                [V::Paint { shape, color, opacity, clipped: false }, V::Graphic] if !shape.inverted && !shape.normalized => {
                    let (color, opacity) = paint(*color, *opacity);
                    if glows(*shape, painted.translucent, blurs)? {
                        ("stylize.outerGlow", json!({ "blur": radius(shape.sd)?, "color": color, "opacity": opacity, "mode": mode }))
                    } else {
                        let v = along(shape.dx, shape.dy)?;
                        let p = json!({ "x": v.x, "y": v.y,"blur": radius(shape.sd)?, "color": color, "opacity": opacity, "mode": mode });
                        ("stylize.dropShadow", p)
                    }
                }
                // A fixed subtraction before blur maps to Darkness; proportional intermediate
                // color filters must not be reinterpreted as a different-looking effect.
                [V::Shade { sd, linear, dx, dy, keep, subtract, opacity }, V::Graphic] if *keep == 0.0 || !*linear && *keep == 1.0 => {
                    let v = along(*dx, *dy)?;
                    let (darkness, opacity) = (num(if *keep == 0.0 { 100.0 } else { *subtract as f64 * 100.0 }), num(*opacity as f64 * 100.0));
                    let p = json!({ "x": v.x, "y": v.y, "blur": radius(*sd)?, "shade": "darkness", "darkness": darkness, "opacity": opacity, "mode": mode });
                    ("stylize.dropShadow", p)
                }
                [V::Graphic, V::Paint { shape, color, opacity, clipped: true }]
                    if !shape.moved
                        && !shape.dilated
                        && (blurs == Blurs::Nearest
                            || *opacity == 0.0
                            || from_outline
                            || painted.draws(*shape, shape.normalized || glow_gain == Some(255.0))) =>
                {
                    let (color, opacity) = paint(*color, *opacity);
                    let source = if shape.inverted { "edge" } else { "center" };
                    ("stylize.innerGlow", json!({ "blur": radius(shape.sd)?, "color": color, "opacity": opacity, "mode": mode, "source": source }))
                }
                _ => return None,
            },
            _ => return None,
        };
        // An Inner Glow keeps the alpha of opaque art, and so does a shadow or glow at no opacity. The
        // others paint soft edges.
        painted.translucent |= id != "stylize.innerGlow" && params["opacity"].as_f64() != Some(0.0);
        let effect = Effect { id: id.into(), params, visible: true };
        painted.earlier_silhouette =
            vectorcraft_effects::paints_silhouette(painted.earlier_silhouette, &vectorcraft_effects::raster_effects(std::slice::from_ref(&effect)));
        out.push(Some(effect));
    }
    Some(out)
}

/// What the next filter of a list runs on.
struct Painted<'a> {
    /// The art under the filters.
    art: Art<'a>,
    /// Whether it can be partly transparent.
    translucent: bool,
    /// Whether earlier effects painted a silhouette of their own.
    earlier_silhouette: bool,
    /// Whether the art is a raster image.
    image: bool,
}

impl Painted<'_> {
    /// Does the Inner Glow match the filter? `recorded` confirms the gain for a solid or normalized
    /// silhouette. Over an image or an earlier effect, the canvas follows the painted alpha.
    fn draws(&self, shape: Shape, recorded: bool) -> bool {
        let by_alpha = self.image || self.earlier_silhouette;
        if shape.solid || shape.normalized { recorded || !by_alpha || !self.translucent } else { by_alpha || !self.art.is_faint(false) }
    }

    /// Does a raw Feather match? The canvas follows the outer edge of the painted art. Export uses
    /// raw alpha with a final clip when the art holds a filter and no earlier effect painted a silhouette.
    fn draws_feather(&self, clipped: bool) -> bool {
        !self.translucent || clipped && !self.earlier_silhouette && !self.art.is_faint(true)
    }
}

/// Is the live effect for `shape`, painted below the art, an Outer Glow? It is a Drop Shadow otherwise.
/// A Drop Shadow follows the alpha of the art. An Outer Glow follows a solid silhouette and can't be
/// moved. Over opaque art the two silhouettes are the same. `None` when neither effect draws
/// the shape, unless `blurs` is [`Blurs::Nearest`].
fn glows(shape: Shape, translucent: bool, blurs: Blurs) -> Option<bool> {
    let glows = if translucent { shape.solid && shape.dx == 0.0 && shape.dy == 0.0 } else { !shape.moved };
    let drawn = glows || !shape.dilated && !(translucent && shape.solid);
    (drawn || blurs == Blurs::Nearest).then_some(glows)
}

/// The art in a group, which the filters of the group run on.
#[derive(Clone, Copy)]
pub(super) struct Art<'a> {
    group: &'a usvg::Group,
    /// Whether it can be partly transparent ([`translucent`]).
    translucent: bool,
}

impl<'a> Art<'a> {
    /// Classify the art that the group's filters run on.
    pub(super) fn of(group: &'a usvg::Group) -> Self {
        Self { group, translucent: translucent(group) }
    }

    /// Is it a raster image and nothing else? usvg puts an image in a group that places it.
    fn is_image(self) -> bool {
        let mut group = self.group;
        loop {
            match group.children() {
                [usvg::Node::Image(i)] => return !matches!(i.kind(), usvg::ImageKind::SVG(_)),
                [usvg::Node::Group(g)]
                    if g.opacity().get() == 1.0
                        && g.blend_mode() == usvg::BlendMode::Normal
                        && g.clip_path().is_none()
                        && g.mask().is_none()
                        && g.filters().is_empty() =>
                {
                    group = g;
                }
                _ => return false,
            }
        }
    }

    /// Check for partly transparent paint in unfiltered art, including patterns and masks.
    /// Raster images count in luminance masks and, for Feather, wherever they can have alpha.
    fn is_faint(self, feather: bool) -> bool {
        self.translucent && fades(self.group, feather)
    }
}

/// [`Art::is_faint`] without a look at [`Art::translucent`]. The art of a mask counts when it isn't all black
/// and white: a hard mask, such as the one of a stroke outside its path, leaves the art opaque.
fn fades(g: &usvg::Group, feather: bool) -> bool {
    let mut fades = false;
    // Check shared art once per context.
    let mut seen = HashSet::new();
    // Each group with its mask mode, if any.
    let mut groups = vec![(g, None)];
    while let Some((g, mask_luminance)) = groups.pop() {
        let luminance = mask_luminance == Some(true);
        for n in g.children() {
            match n {
                usvg::Node::Group(g) if g.opacity().get() > 0.0 => {
                    if !g.filters().is_empty() {
                        if mask_luminance.is_none() {
                            return false;
                        }
                        fades = true;
                        continue;
                    }
                    fades |= g.opacity().get() < 1.0;
                    groups.push((g, mask_luminance));
                    let masks = std::iter::successors(g.mask(), |m| m.mask());
                    groups.extend(
                        masks
                            .map(|m| (m.root(), Some(m.kind() == usvg::MaskType::Luminance)))
                            .filter(|(g, mode)| seen.insert((std::ptr::from_ref(*g), *mode))),
                    );
                }
                usvg::Node::Path(p) if p.is_visible() => {
                    let fill = p.fill().map(|f| (f.paint(), f.opacity()));
                    for (paint, opacity) in fill.into_iter().chain(p.stroke().map(|s| (s.paint(), s.opacity()))) {
                        if opacity.get() <= 0.0 {
                            continue;
                        }
                        if let usvg::Paint::Pattern(pattern) = paint {
                            fades |= opacity.get() < 1.0;
                            if seen.insert((std::ptr::from_ref(pattern.root()), mask_luminance)) {
                                groups.push((pattern.root(), mask_luminance));
                            }
                        } else {
                            fades |= translucent_paint(paint, opacity) || luminance && !black_or_white(paint);
                        }
                    }
                }
                usvg::Node::Image(i) if i.is_visible() => {
                    if let usvg::ImageKind::SVG(tree) = i.kind() {
                        groups.push((tree.root(), mask_luminance));
                    } else {
                        fades |= luminance || feather && !matches!(i.kind(), usvg::ImageKind::JPEG(_));
                    }
                }
                // Text comes in opaque, as in [`translucent`].
                _ => {}
            }
        }
    }
    fades
}

/// Is `paint` solid black or white, which a luminance mask hides or shows in full?
fn black_or_white(paint: &usvg::Paint) -> bool {
    matches!(paint, usvg::Paint::Color(c) if matches!((c.red, c.green, c.blue), (0, 0, 0) | (255, 255, 255)))
}

/// Can the art in `g`, which the filters of `g` run on, be partly transparent? Art with a filter or a mask
/// of its own, patterns, and images other than JPEGs count as such without a closer look. Smoothed
/// edges don't count.
fn translucent(g: &usvg::Group) -> bool {
    g.children().iter().any(|n| match n {
        usvg::Node::Group(g) => {
            let opacity = g.opacity().get();
            opacity > 0.0 && (opacity < 1.0 || !g.filters().is_empty() || g.mask().is_some() || translucent(g))
        }
        usvg::Node::Path(p) => {
            let fill = p.fill().is_some_and(|f| translucent_paint(f.paint(), f.opacity()));
            p.is_visible() && (fill || p.stroke().is_some_and(|s| translucent_paint(s.paint(), s.opacity())))
        }
        usvg::Node::Image(i) => i.is_visible() && !matches!(i.kind(), usvg::ImageKind::JPEG(_)),
        // The importer reads text itself. Its place is held by paths with its gradients, and its solid
        // colors come in opaque, whatever `fill-opacity` it has.
        usvg::Node::Text(_) => false,
    })
}

/// Does `paint` at `opacity` paint partly transparent color? A pattern counts as doing so.
fn translucent_paint(paint: &usvg::Paint, opacity: usvg::Opacity) -> bool {
    let faded = |stops: &[usvg::Stop]| stops.iter().any(|s| s.opacity().get() < 1.0);
    let opacity = opacity.get();
    opacity > 0.0
        && (opacity < 1.0
            || match paint {
                usvg::Paint::Color(_) => false,
                usvg::Paint::LinearGradient(g) => faded(g.stops()),
                usvg::Paint::RadialGradient(g) => faded(g.stops()),
                usvg::Paint::Pattern(_) => true,
            })
}
