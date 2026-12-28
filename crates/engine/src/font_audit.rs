//! Lists, glyph by glyph, the artwork problems that stop or change Create Font export.
//!
//! A problem is something that makes export fail, leaves artwork out of a glyph or puts it past an artboard's edge.
//! Each check runs on the outlines export builds, and a problem in one glyph does not hide the problems of another.

use crate::cmd::bad;
use crate::font_design::Letters;
use crate::font_export::{
    Features, GLYPH_ADVANCE_RANGE, GlyphIdentity, KEY, OutlineSource, artboard_to_font, audit_outlines, default_baseline, default_margin,
    glyph_artboards, named_glyph_artboards, outline_path, outline_sources, resolved_fill, rounded_advance,
};
use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_doc::Document;

const INVALID_SIZE: &str = "The glyph artboard has an invalid size.";
const AMBIGUOUS: &str = "Overlapping artboards make the mapping ambiguous.";
const CENTERED_OUTSIDE: &str = "Artwork crosses this artboard but is centered outside it. Export does not include it in this glyph.";
const OUTSIDE: &str = "The outline extends outside its artboard.";
const ZERO_SIZE: &str = "The outline has zero width or height.";
const NO_OUTLINE: &str = "This glyph artboard has no filled outline.";
const MASTER_SKIPPED: &str = "Weight masters with their own issues were not compared with this glyph.";
const COMPONENTS: &str = "The glyph components could not be built.";
const COMPONENT_FAILED: &str = "This glyph uses a component that could not be built.";
const METRIC_COMPONENTS: &str = "Weight masters built from components with custom glyph metrics were not compared with this glyph.";

const METRIC_UNCHECKED: &str = "This glyph uses components with custom glyph metrics, so its outline was not checked against TrueType limits.";
/// Recipes the audit builds one at a time to find the one that fails when the error names no glyph, and failed
/// builds it retries without the failing recipes.
const MAX_ISOLATED_RECIPES: usize = 64;

/// Issues that leave the exported outline usable for a weight master comparison.
const NON_BLOCKING: [&str; 7] = [CENTERED_OUTSIDE, OUTSIDE, ZERO_SIZE, NO_OUTLINE, MASTER_SKIPPED, METRIC_COMPONENTS, METRIC_UNCHECKED];

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineIssue {
    pub character: char,
    /// Zero-based index of the glyph's artboard.
    pub index: usize,
    /// English text, translated when shown.
    pub message: String,
    /// Untranslated detail such as the master rule or the geometry error.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedOutlineIssue {
    pub glyph: String,
    pub index: usize,
    pub message: String,
    pub detail: String,
}

/// A prepared outline in the selected weight master family. An unavailable drawing is left empty.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterOutline {
    pub character: char,
    pub index: Option<usize>,
    pub outline: Option<BezPath>,
}

/// The selected pair of prepared master outlines, with the other sources available for comparison.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterCompatibility {
    pub base: char,
    pub sources: Vec<char>,
    pub regular: MasterOutline,
    pub comparison: MasterOutline,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineAudit {
    pub issues: Vec<OutlineIssue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named_issues: Vec<NamedOutlineIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation_error: Option<String>,
    /// The weight master rules could not be read, so no master contours were compared.
    pub weight_error: Option<String>,
    /// A component recipe or anchor error that no mapped glyph can show. The recipes it affects are not compared.
    pub component_error: Option<String>,
}

/// Readiness and OpenType roles used to narrow the mapped glyph list in Create Font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlyphFilter {
    #[default]
    All,
    EmptyOutline,
    AuditFindings,
    ComponentSources,
    ComposedGlyphs,
    CustomMetrics,
    AttachedMarks,
    WeightMasters,
    WeightMasterFindings,
    WeightMastersClear,
}

impl GlyphFilter {
    /// `None` means all mapped characters. Use the sorted result of `glyph_artboards` and the completed outline check.
    pub fn characters(self, mapped: &[(char, usize)], features: &Features, audit: Option<&OutlineAudit>) -> Result<Option<BTreeSet<char>>, String> {
        let audit = || audit.ok_or_else(|| "Run Check to use this filter.".to_owned());
        let selected = match self {
            Self::All => return Ok(None),
            Self::EmptyOutline => audit()?.issues.iter().filter(|issue| issue.message == NO_OUTLINE).map(|issue| issue.character).collect(),
            Self::AuditFindings => audit()?.issues.iter().map(|issue| issue.character).collect(),
            Self::ComponentSources => crate::font_components::component_roles(&features.components, mapped)?.1,
            Self::ComposedGlyphs => crate::font_components::component_roles(&features.components, mapped)?.0,
            Self::CustomMetrics => features.glyph_metrics.keys().copied().collect(),
            Self::AttachedMarks => crate::font_components::checked_attached_marks(&features.base_anchors, &features.mark_anchors, mapped)?,
            Self::WeightMasters => weight_glyphs(mapped, features, None, false)?,
            Self::WeightMasterFindings => weight_glyphs(mapped, features, Some(audit()?), true)?,
            Self::WeightMastersClear => weight_glyphs(mapped, features, Some(audit()?), false)?,
        };
        Ok(Some(selected))
    }
}

/// A comparison affects a family together. Include the regular glyph and all corresponding weight sources.
fn weight_glyphs(mapped: &[(char, usize)], features: &Features, audit: Option<&OutlineAudit>, with_findings: bool) -> Result<BTreeSet<char>, String> {
    let masters = features.metric_masters()?;
    for ch in masters.iter().flat_map(|(base, sources)| std::iter::once(base).chain(sources)) {
        if mapped.binary_search_by_key(ch, |(character, _)| *character).is_err() {
            return Err(format!("Use one mapped character.\n{ch}"));
        }
    }
    let findings = if let Some(audit) = audit {
        if audit.weight_error.is_some() || (!with_findings && audit.component_error.is_some()) {
            return Err("Correct the outline check errors before filtering weight master families.".into());
        }
        Some(audit.issues.iter().map(|issue| issue.character).collect::<BTreeSet<_>>())
    } else {
        None
    };
    Ok(masters
        .into_iter()
        .filter(|(base, sources)| {
            findings.as_ref().is_none_or(|found| (found.contains(base) || sources.iter().any(|source| found.contains(source))) == with_findings)
        })
        .flat_map(|(base, sources)| std::iter::once(base).chain(sources))
        .collect())
}

struct Issues<K = char>(BTreeSet<(K, &'static str, String)>);

impl<K: Copy + Ord + std::fmt::Display> Issues<K> {
    fn add(&mut self, ch: K, message: &'static str) {
        self.0.insert((ch, message, String::new()));
    }

    fn add_error(&mut self, ch: K, error: &str) {
        let (message, detail) = error.split_once('\n').unwrap_or((error, ""));
        // Export errors name the glyph on their second line; the issue already carries it.
        let detail =
            detail.strip_prefix(ch.to_string().as_str()).filter(|rest| rest.is_empty() || rest.starts_with(' ')).map_or(detail, str::trim_start);
        match known_message(message) {
            Some(message) => self.0.insert((ch, message, detail.into())),
            None => self.0.insert((ch, "The outline cannot be exported.", error.replace('\n', " "))),
        };
    }

    fn blocks(&self, ch: K) -> bool {
        self.0.range((ch, "", String::new())..).take_while(|(issue, _, _)| *issue == ch).any(|(_, message, _)| !NON_BLOCKING.contains(message))
    }

    fn has(&self, ch: K) -> bool {
        self.0.range((ch, "", String::new())..).next().is_some_and(|(issue, _, _)| *issue == ch)
    }
}

/// Export and master errors come from a fixed set of English sentences.
fn known_message(message: &str) -> Option<&'static str> {
    const KNOWN: &[&str] = &[
        "Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.",
        "Convert the artwork to paths.",
        "Apply a fill or expand strokes before exporting.",
        "The glyph outline is invalid.",
        "Close all paths on this artboard.",
        "The glyph paths could not be combined.",
        "TrueType could not encode this outline.",
        "Use a nonempty outline and margins that fit a 16,000-unit advance.",
        "Use matching contour counts, point order and curve types for weight masters.",
        "Match contour counts, point order and curve types for all weight masters.",
        "Match the winding of corresponding weight contours.",
        "Simplify the weight master curves.",
        "Simplify the variable glyph to at most 12,000 points.",
        "Use one mapped glyph character.",
        "Remove drawn outlines from the artboard that uses components.",
        "Start a spacing glyph with a component that has an advance.",
        "Draw a closed outline for this component source.",
        "Use fewer or simpler glyph components.",
        "Glyph components could not be joined.",
        "Use at most 32,000 outline elements per composed glyph.",
        "Start a component recipe with its base glyph.",
        "Set matching base and mark anchors before attaching the accent.",
        "Use a smaller component offset.",
        "Enter component offsets as x:y in font units.",
        "Use one recipe of up to eight components per glyph.",
        "Use at most eight levels of glyph components without cycles.",
        "Set glyph metrics on the first component instead of the composed glyph.",
        "Draw the weight masters of a glyph with custom metrics instead of composing them.",
        "Add a matching base anchor for this combining mark.",
        "Use an advance of 0 for a positioned combining mark.",
        "Use an advance of 0 for a combining mark in a font that positions marks.",
        "Use matching anchors on the glyph and its weight master.",
        "Use a weight master with an advance for a spacing glyph.",
        "Add a master where a weight and an optical size combine. The other masters leave this glyph no advance there.",
        "Add a master where a weight and an optical size combine. The other masters move the outline of this glyph too far there.",
        "Use fewer masters for this glyph, or turn off the width or slant axis.",
        "Use a mapped glyph and metrics within 16,000 font units.",
        "Keep outlines within 16,000 units of the origin.",
    ];
    KNOWN.iter().find(|known| **known == message).copied()
}

fn has_extent(rect: Rect) -> bool {
    rect.width() > 0. && rect.height() > 0.
}

/// Checks every glyph artboard in one pass and lists each problem with the glyph it belongs to.
/// Masters are compared from `features.weight_masters`, `features.intermediate_masters` and `features.location_masters`.
pub fn outline_audit(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
) -> Result<OutlineAudit, String> {
    outline_audit_with_master(doc, sequence, baseline, auto_space, margin, features, None).map(|(audit, _)| audit)
}

struct MasterFamily {
    base: char,
    sources: Vec<char>,
    comparison: char,
}

fn requested_master_family(features: &Features, base: char, source: Option<char>) -> Result<MasterFamily, String> {
    let sources = features.metric_masters()?.remove(&base).ok_or("Choose a regular glyph with weight masters.")?;
    let comparison =
        source.or_else(|| sources.first().copied()).filter(|source| sources.contains(source)).ok_or("Choose a source of the regular glyph.")?;
    Ok(MasterFamily { base, sources, comparison })
}

fn outline_audit_with_master(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
    master: Option<(char, Option<char>)>,
) -> Result<(OutlineAudit, Option<MasterCompatibility>), String> {
    if baseline > 1000 {
        return Err("Use an integer baseline from 0 to 1,000.".into());
    }
    if margin > 500 {
        return Err("Use an integer margin from 0 to 500.".into());
    }
    let master_family = master.map(|(base, source)| requested_master_family(features, base, source)).transpose()?;
    let doc = &*doc.without_edit_modes();
    let mapped = glyph_artboards(doc, sequence)?;
    let named = named_glyph_artboards(doc)?;
    if mapped.is_empty() && named.is_empty() {
        return Err("Name each glyph artboard with a character or a code such as U+0041.".into());
    }
    let indices: BTreeMap<_, _> = mapped.iter().copied().collect();
    let variation_error = features.check_variation_mappings(|ch| indices.contains_key(&ch), |name| named.contains_key(name)).err();
    let metric_glyphs: BTreeSet<char> = features.glyph_metrics.keys().copied().collect();
    let (advances, shapes, mut issues, named_issues) = if named.is_empty() {
        let mut issues = Issues(BTreeSet::new());
        let (advances, boards) = measure_artboards(doc, &mapped, baseline, auto_space, &metric_glyphs, &mut issues);
        let shapes = collect_shapes(doc, &boards, &mut issues);
        (advances, shapes, issues, Vec::new())
    } else {
        audit_named_artboards(doc, &mapped, &named, baseline, auto_space, margin, &metric_glyphs)
    };
    // Component recipes build these glyphs, so their artboards may stay empty.
    let (composed, mut component_error) = match crate::font_components::targets(&features.components) {
        Ok(composed) => (composed, None),
        // The rules that can be read still name glyphs whose artboards components fill.
        Err(error) => {
            let readable = features
                .components
                .split(',')
                .filter_map(|rule| {
                    let (target, _) = rule.split_once('=')?;
                    crate::font_components::targets(rule).ok().or_else(|| single_char(target).map(|ch| BTreeSet::from([ch])))
                })
                .flatten()
                .collect();
            (readable, Some(error))
        }
    };
    let glyphs = advances.into_iter().map(|(ch, advance)| (ch, (BezPath::new(), advance))).collect();
    let mut letters = Letters {
        baseline: baseline as i16,
        glyphs,
        named_glyphs: Default::default(),
        plan: Default::default(),
        fitted_offsets: Default::default(),
        stand_ins: None,
    };
    build_glyphs(&mut letters, shapes, &composed, auto_space, margin, features, &mut issues);
    // Export gives glyphs with custom metrics their advance before it builds components.
    let mut metric_error = None;
    for (&ch, metric) in &features.glyph_metrics {
        let Some(glyph) = letters.glyphs.get_mut(&ch) else {
            metric_error.get_or_insert_with(|| format!("Use a mapped glyph and metrics within 16,000 font units.\n{ch}"));
            continue;
        };
        // An advance or bearing export rejects is reported and kept out of the master comparison.
        if metric.advance > 16000 || !(-16000..=16000).contains(&metric.left_bearing) {
            issues.add_error(ch, &format!("Use a mapped glyph and metrics within 16,000 font units.\n{ch}"));
        } else {
            glyph.1 = metric.advance;
        }
    }
    // Export's own checks of placement, anchors and metrics run last, on the glyphs before components are built.
    let export_checks = Features {
        weight_masters: features.weight_masters.clone(),
        intermediate_masters: features.intermediate_masters.clone(),
        optical_size: features.optical_size,
        location_masters: features.location_masters.clone(),
        glyph_metrics: features.glyph_metrics.clone(),
        components: features.components.clone(),
        base_anchors: features.base_anchors.clone(),
        mark_anchors: features.mark_anchors.clone(),
        width_axis: features.width_axis,
        slant_axis: features.slant_axis,
        true_type_bearings: features.true_type_bearings,
        ..Default::default()
    };
    let unbuilt = (!features.location_masters.is_empty()
        || !features.glyph_metrics.is_empty()
        || [&features.components, &features.base_anchors, &features.mark_anchors].iter().any(|text| !text.trim().is_empty()))
    .then(|| Letters {
        baseline: letters.baseline,
        glyphs: letters.glyphs.clone(),
        named_glyphs: Default::default(),
        plan: Default::default(),
        fitted_offsets: letters.fitted_offsets.clone(),
        stand_ins: None,
    });
    let masters = Features {
        weight_masters: features.weight_masters.clone(),
        intermediate_masters: features.intermediate_masters.clone(),
        optical_size: features.optical_size,
        location_masters: features.location_masters.clone(),
        ..Default::default()
    };
    // This reads the rules alone. The comparison reports a master without an advance on its glyph.
    let weight_error = masters.validate_draft(&mut letters, auto_space).err();
    let mut placeable: BTreeSet<char> = letters
        .glyphs
        .iter()
        .filter(|&(&ch, (outline, _))| !outline.is_empty() && !composed.contains(&ch) && !issues.blocks(ch))
        .map(|(&ch, _)| ch)
        .collect();
    if weight_error.is_some() {
        // A base glyph is placed with its weight masters, which rules that cannot be read do not name.
        for family in features.weight_master_families() {
            placeable.remove(&family[0]);
        }
    }
    let mut components = Components { skipped: composed.clone(), ..Default::default() };
    if component_error.is_none() {
        // Anchors and components move with the custom bearings of their glyphs, as in export.
        let mut bearings = Bearings::default();
        for &ch in features.glyph_metrics.keys() {
            let usable = |master| placeable.contains(&master);
            let offset = if usable(ch) { features.custom_offset(&letters, ch, usable) } else { None };
            bearings.offsets.extend(offset.map(|offset| (ch, offset)));
            // The bearing is measured over the whole weight family, so a master that is left out can change it.
            if offset.is_none() || !letters.plan.weight_sources(ch).all(usable) {
                bearings.unknown.insert(ch);
            }
        }
        components = build_components(&mut letters, features, &composed, &bearings, &indices, &mut issues);
        component_error = components.error.take();
    }
    let composed_metrics: Vec<char> = features.glyph_metrics.keys().copied().filter(|ch| composed.contains(ch)).collect();
    for &ch in &composed_metrics {
        let error = format!("Set glyph metrics on the first component instead of the composed glyph.\n{ch}");
        if indices.contains_key(&ch) {
            issues.add_error(ch, &error);
        } else {
            component_error.get_or_insert(error);
        }
    }
    component_error = component_error.or(metric_error);
    let master_view = if weight_error.is_none() {
        // Every glyph of a weight rule has an artboard once the rules read without an error.
        for ch in features.composed_metric_masters(&composed, features.weight_master_families()) {
            issues.add_error(ch, &format!("Draw the weight masters of a glyph with custom metrics instead of composing them.\n{ch}"));
        }
        // Capture only the requested pair before the export comparison removes unavailable sources.
        let view = master_family.map(|family| master_compatibility(family, &letters, &components, &issues, &indices));
        compare_masters(&mut letters, &components, &mut issues);
        view
    } else {
        None
    };
    if let Some(mut unbuilt) = unbuilt {
        let exports = weight_error.is_none() && component_error.is_none() && issues.0.iter().all(|(_, message, _)| NON_BLOCKING.contains(message));
        // The bearing of a usable glyph is checked whatever the other glyphs report.
        if !features.glyph_metrics.is_empty() && (weight_error.is_some() || masters.validate_draft(&mut unbuilt, auto_space).is_ok()) {
            place_metric_glyphs(&mut unbuilt, features, &placeable, &mut issues);
        }
        // When nothing else stops export, check the outlines at their export positions.
        if exports && let Err(error) = check_export_outlines(export_checks, unbuilt, &mut issues) {
            match error_glyph(&error).filter(|ch| indices.contains_key(ch)) {
                Some(ch) => issues.add_error(ch, &error),
                None => component_error = Some(error),
            }
        }
    }

    let mut issues: Vec<_> = issues
        .0
        .into_iter()
        .map(|(character, message, detail)| OutlineIssue { character, index: indices[&character], message: message.into(), detail })
        .collect();
    issues.sort_by(|a, b| (a.index, &a.message, &a.detail).cmp(&(b.index, &b.message, &b.detail)));
    Ok((OutlineAudit { issues, named_issues, variation_error, weight_error, component_error }, master_view))
}

fn check_export_outlines(checks: Features, mut letters: Letters, issues: &mut Issues) -> Result<(), String> {
    checks.apply(&mut letters)?;
    for (ch, error) in crate::font_opentype::optical_variation_errors(&letters) {
        issues.add_error(ch, &error);
    }
    Ok(())
}

/// Audit named and nominal artwork with the same source traversal, then return the nominal data for
/// the existing character-based OpenType feature checks.
fn audit_named_artboards(
    doc: &Document,
    mapped: &[(char, usize)],
    named: &BTreeMap<&str, usize>,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    metric_glyphs: &BTreeSet<char>,
) -> (BTreeMap<char, u16>, Shapes, Issues, Vec<NamedOutlineIssue>) {
    let mut all: Vec<_> = mapped.iter().map(|&(character, index)| (GlyphIdentity::Nominal(character), index)).collect();
    all.extend(named.iter().map(|(&name, &index)| (GlyphIdentity::Named(name), index)));
    let metrics = metric_glyphs.iter().copied().map(GlyphIdentity::Nominal).collect();
    let mut issues = Issues(BTreeSet::new());
    let (advances, boards) = measure_artboards(doc, &all, baseline, auto_space, &metrics, &mut issues);
    let mut shapes = collect_shapes(doc, &boards, &mut issues);
    for &name in named.keys() {
        let identity = GlyphIdentity::Named(name);
        if issues.blocks(identity) {
            continue;
        }
        let Some(paths) = shapes.remove(&identity) else {
            issues.add(identity, NO_OUTLINE);
            continue;
        };
        let result = resolved_fill(identity, &paths).and_then(|outline| {
            if outline.is_empty() {
                return Err(NO_OUTLINE.to_owned());
            }
            let outline = if auto_space { crate::font_spacing::spacing_from_visible(&outline, &outline, margin)?.0 } else { outline };
            crate::font_design::outline(&outline).map(|_| ())
        });
        if let Err(error) = result {
            if error == NO_OUTLINE {
                issues.add(identity, NO_OUTLINE);
            } else {
                issues.add_error(identity, &error);
            }
        }
    }
    let nominal = |identity| match identity {
        GlyphIdentity::Nominal(character) => Some(character),
        GlyphIdentity::Named(_) => None,
    };
    let advances = advances.into_iter().filter_map(|(identity, advance)| nominal(identity).map(|character| (character, advance))).collect();
    let shapes = shapes.into_iter().filter_map(|(identity, paths)| nominal(identity).map(|character| (character, paths))).collect();
    let mut character_issues = Issues(BTreeSet::new());
    let mut named_issues = Vec::new();
    for (identity, message, detail) in issues.0 {
        match identity {
            GlyphIdentity::Nominal(character) => {
                character_issues.0.insert((character, message, detail));
            }
            GlyphIdentity::Named(name) => {
                named_issues.push(NamedOutlineIssue { glyph: name.to_owned(), index: named[name], message: message.to_owned(), detail })
            }
        }
    }
    named_issues.sort_by(|a, b| (a.index, &a.message, &a.detail).cmp(&(b.index, &b.message, &b.detail)));
    (advances, shapes, character_issues, named_issues)
}
type Boards<K = char> = Vec<(K, Rect, Affine)>;

/// Reads each glyph artboard's advance and font transform, and reports artboards with an invalid size.
fn measure_artboards<K: Copy + Ord + std::fmt::Display>(
    doc: &Document,
    mapped: &[(K, usize)],
    baseline: u16,
    auto_space: bool,
    metric_glyphs: &BTreeSet<K>,
    issues: &mut Issues<K>,
) -> (BTreeMap<K, u16>, Boards<K>) {
    let mut advances = BTreeMap::new();
    let mut boards = Vec::new();
    for &(ch, index) in mapped {
        let r = doc.artboards[index].rect;
        let scale = 1000. / r.height();
        if !r.is_finite() || !has_extent(r) || !scale.is_finite() {
            issues.add(ch, INVALID_SIZE);
            advances.insert(ch, 0);
            continue;
        }
        let width = rounded_advance(r.width(), r.height());
        // Export uses the custom advance of a glyph with custom metrics instead of the artboard's width.
        if !auto_space && !GLYPH_ADVANCE_RANGE.contains(&width) && !metric_glyphs.contains(&ch) {
            issues.add(ch, INVALID_SIZE);
        }
        // Auto Space sets the advance from the outline, and export starts each glyph at 1.
        advances.insert(ch, if auto_space { 1 } else { width.clamp(0., f64::from(u16::MAX)) as u16 });
        boards.push((ch, r, artboard_to_font(r, baseline, scale)));
    }
    (advances, boards)
}

type Shapes<K = char> = BTreeMap<K, Vec<(PathData, FillRule)>>;

/// Assigns artwork to glyphs as export does and reports artwork export cannot use.
fn collect_shapes<K: Copy + Ord + std::fmt::Display>(doc: &Document, boards: &Boards<K>, issues: &mut Issues<K>) -> Shapes<K> {
    let mut shapes = Shapes::new();
    for source in outline_sources(doc, &doc.symbol_boxes(), |_| {}, |source, _| source) {
        if let Some((ch, shape)) = source_shape(doc, boards, &source, issues) {
            shapes.entry(ch).or_default().push(shape);
        }
    }
    shapes
}

/// The glyph a piece of artwork belongs to and its outline in font units, or `None` after reporting why export skips it.
fn source_shape<K: Copy + Ord + std::fmt::Display>(
    doc: &Document,
    boards: &Boards<K>,
    source: &OutlineSource<'_>,
    issues: &mut Issues<K>,
) -> Option<(K, (PathData, FillRule))> {
    let &OutlineSource { bounds, rule, node, clipped, filled } = source;
    let center = bounds.center();
    let Some(&(ch, board, matrix)) = boards.iter().find(|(_, r, _)| r.contains(center)) else {
        for &(ch, board, _) in boards {
            if has_extent(board.intersect(bounds)) {
                issues.add(ch, CENTERED_OUTSIDE);
            }
        }
        return None;
    };
    if doc.artboards.iter().filter(|other| other.rect.contains(center)).nth(1).is_some() {
        for &(ch, _, _) in boards.iter().filter(|(_, r, _)| r.contains(center)) {
            issues.add(ch, AMBIGUOUS);
        }
        return None;
    }
    if bounds.x0 < board.x0 || bounds.y0 < board.y0 || bounds.x1 > board.x1 || bounds.y1 > board.y1 {
        issues.add(ch, OUTSIDE);
        for &(other, other_board, _) in boards {
            if other != ch && has_extent(other_board.intersect(bounds)) {
                issues.add(other, CENTERED_OUTSIDE);
            }
        }
    }
    let shape = || {
        if clipped {
            return Err("Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.");
        }
        let rule = rule.ok_or("Convert the artwork to paths.")?;
        if !filled {
            return if node.appearance.has_drawn_stroke() { Err("Apply a fill or expand strokes before exporting.") } else { Ok(None) };
        }
        let transformed = matrix * outline_path(node).ok_or("Convert the artwork to paths.")?;
        if !transformed.is_finite() {
            return Err("The glyph outline is invalid.");
        }
        let data = PathData::from_bezpath(&transformed);
        if data.subpaths.iter().any(|contour| !contour.closed) {
            return Err("Close all paths on this artboard.");
        }
        Ok(Some((data, rule)))
    };
    let (data, rule) = shape().unwrap_or_else(|error| {
        issues.add_error(ch, error);
        None
    })?;
    if data.subpaths.iter().any(|contour| {
        let mut path = BezPath::new();
        contour.to_bezpath_into(&mut path);
        !has_extent(path.bounding_box())
    }) {
        issues.add(ch, ZERO_SIZE);
    }
    Some((ch, (data, rule)))
}

/// Builds the glyph outlines with export's own code and reports outlines export cannot write. Drawings with problems
/// and weight masters without a usable drawing are left out, so the other glyphs are built as if those were fixed.
fn build_glyphs(
    letters: &mut Letters,
    mut shapes: Shapes,
    composed: &BTreeSet<char>,
    auto_space: bool,
    margin: u16,
    features: &Features,
    issues: &mut Issues,
) {
    shapes.retain(|&ch, _| !issues.blocks(ch));
    let drawn = |ch: &char| shapes.contains_key(ch) || composed.contains(ch);
    // Export gives a glyph no advance through its custom metrics, as an attached mark, or through its first component.
    let attached = crate::font_components::attached_marks(&features.base_anchors, &features.mark_anchors);
    let own = |ch: char| attached.contains(&ch) || features.glyph_metrics.get(&ch).is_some_and(|metric| metric.advance == 0);
    let source = crate::font_components::first_sources_until(&features.components, own).ok();
    let no_advance = |&ch: &char| own(source.as_ref().map_or(ch, |source| source(ch)));
    let mut families = features.weight_master_families();
    families.retain_mut(|family| {
        let base = family[0];
        // A spacing glyph cannot use a master without an advance, so that master does not choose the family's contours.
        family.retain(|ch| drawn(ch) && (no_advance(&base) || !no_advance(ch)));
        family.first() == Some(&base) && family.len() > 1
    });
    let empty = letters.glyphs.clone();
    let mut rejected = BTreeSet::new();
    loop {
        letters.glyphs.clone_from(&empty);
        letters.fitted_offsets.clear();
        let mut errors = Vec::new();
        audit_outlines(letters, shapes.clone(), families.clone(), auto_space, margin, features, |ch, error| errors.push((ch, error.to_owned())));
        for (&ch, (outline, _)) in letters.glyphs.iter().filter(|(_, (outline, _))| !outline.is_empty()) {
            if let Err(error) = crate::font_design::outline(outline) {
                errors.push((ch, format!("TrueType could not encode this outline.\n{error}")));
            }
        }
        // A master export cannot write does not choose the contours of its family, so the family is built again without it.
        let masters: BTreeSet<char> = families.iter().flat_map(|family| &family[1..]).copied().collect();
        let failed: BTreeSet<char> = errors.iter().map(|&(ch, _)| ch).filter(|ch| masters.contains(ch)).collect();
        for (ch, error) in &errors {
            if failed.contains(ch) || failed.is_empty() && !rejected.contains(ch) {
                issues.add_error(*ch, error);
            }
        }
        if failed.is_empty() {
            break;
        }
        families.retain_mut(|family| {
            let base = family[0];
            family.retain(|ch| *ch == base || !failed.contains(ch));
            family.len() > 1
        });
        rejected.extend(failed);
    }
    for (&ch, (outline, _)) in &letters.glyphs {
        if !issues.has(ch) && outline.is_empty() && !composed.contains(&ch) {
            issues.add(ch, NO_OUTLINE);
        }
    }
}

/// Where custom glyph metrics place their glyphs.
#[derive(Default)]
struct Bearings {
    /// How far export moves each glyph, measured without the weight masters that have problems.
    offsets: BTreeMap<char, i32>,
    /// Glyphs whose offset in export is not known, because they or their weight masters have problems.
    unknown: BTreeSet<char>,
}

/// Composed glyphs the master comparison leaves out.
#[derive(Default)]
struct Components {
    /// Recipes that could not be built, or that use a component with issues of its own.
    skipped: BTreeSet<char>,
    /// Recipes that use a component with custom glyph metrics, which export places at its bearing.
    metric: BTreeSet<char>,
    /// A recipe error that names no mapped glyph.
    error: Option<String>,
}

/// A character written alone or as a `\u{...}` escape, as export errors and recipes name a glyph.
fn single_char(text: &str) -> Option<char> {
    crate::font_components::glyph_character(text)
}

/// The glyph an export error names on its second line, alone or as the base of an `A=B` rule.
fn error_glyph(error: &str) -> Option<char> {
    let (_, detail) = error.split_once('\n')?;
    single_char(detail).or_else(|| single_char(detail.split_once('=')?.0))
}

/// The weight master error export gives a spacing glyph whose master has no advance.
const SPACING_MASTER: &str = "Use a weight master with an advance for a spacing glyph.";

/// The recipe targets in `components` that use `source`, including `source` itself when it is a target.
fn users_of(components: &str, targets: &[char], source: char) -> Vec<char> {
    targets
        .iter()
        .copied()
        .filter(|&target| {
            let mut sources = BTreeSet::from([target]);
            crate::font_components::include_sources(&mut sources, components).is_ok() && sources.contains(&source)
        })
        .collect()
}

/// Builds each recipe with the recipes it uses and returns the targets that fail, each with its error. Returns nothing
/// when the error does not depend on any recipe, as with an invalid anchor setting.
fn failing_recipes(letters: &Letters, features: &Features, remaining: &[(char, String)], placement: &dyn Fn(char) -> i32) -> Vec<(char, String)> {
    let build = |text: &str| {
        let mut copy = Letters {
            plan: Default::default(),
            baseline: letters.baseline,
            glyphs: letters.glyphs.clone(),
            named_glyphs: Default::default(),
            fitted_offsets: letters.fitted_offsets.clone(),
            stand_ins: None,
        };
        crate::font_components::apply(&mut copy, text, &features.base_anchors, &features.mark_anchors, None, true, placement).err()
    };
    if remaining.len() > MAX_ISOLATED_RECIPES || build("").is_some() {
        return Vec::new();
    }
    let all = remaining.iter().map(|(_, rule)| rule.as_str()).collect::<Vec<_>>().join(",");
    remaining
        .iter()
        .filter_map(|&(target, _)| {
            let mut used = BTreeSet::from([target]);
            crate::font_components::include_sources(&mut used, &all).ok()?;
            let text = remaining.iter().filter(|(ch, _)| used.contains(ch)).map(|(_, rule)| rule.as_str()).collect::<Vec<_>>().join(",");
            build(&text).map(|error| (target, error))
        })
        .collect()
}

/// Builds the glyphs that component recipes compose. A recipe that cannot be built is reported on its glyph and left
/// out, and the other recipes are built without it.
fn build_components(
    letters: &mut Letters,
    features: &Features,
    composed: &BTreeSet<char>,
    bearings: &Bearings,
    indices: &BTreeMap<char, usize>,
    issues: &mut Issues,
) -> Components {
    let placement = |ch: char| bearings.offsets.get(&ch).copied().unwrap_or_default();
    let mut result = Components::default();
    if [&features.components, &features.base_anchors, &features.mark_anchors].iter().all(|text| text.trim().is_empty()) {
        return result;
    }
    let mut remaining = Vec::new();
    for (target, recipe) in crate::font_opentype::rules(&features.components).unwrap_or_default() {
        let rule = format!("{target}={recipe}");
        match crate::font_components::targets(&rule).unwrap_or_default().first() {
            Some(&ch) => remaining.push((ch, rule)),
            // Export rejects a target that is not one character, as it rejects an unmapped one.
            None => {
                result.error.get_or_insert_with(|| format!("Use one mapped glyph character.\n{}", target.trim()));
            }
        }
    }
    let mut builds = 0;
    let (text, anchors) = loop {
        let text = remaining.iter().map(|(_, rule)| rule.as_str()).collect::<Vec<_>>().join(",");
        let targets: Vec<char> = remaining.iter().map(|&(ch, _)| ch).collect();
        let error = match crate::font_components::apply(letters, &text, &features.base_anchors, &features.mark_anchors, None, true, &placement) {
            Ok(anchors) => break (text, anchors),
            Err(error) => error,
        };
        builds += 1;
        let mut affected: Vec<(char, String)> = Vec::new();
        if builds <= MAX_ISOLATED_RECIPES {
            // Join errors name the glyph before a colon; other errors name it alone.
            let culprit = error.split_once('\n').and_then(|(_, detail)| single_char(detail).or_else(|| single_char(detail.split_once(": ")?.0)));
            affected = culprit
                .map(|source| users_of(&text, &targets, source))
                .unwrap_or_default()
                .into_iter()
                .map(|target| (target, error.clone()))
                .collect();
            if affected.is_empty() {
                // An error that names no glyph may still come from one recipe, such as an offset or a missing anchor.
                affected = failing_recipes(letters, features, &remaining, &placement);
            }
        }
        if affected.is_empty() {
            result.skipped.extend(composed.iter().copied());
            result.error = Some(error);
            return result;
        }
        let used: BTreeMap<char, BTreeSet<char>> = affected
            .iter()
            .map(|&(target, _)| {
                let mut sources = BTreeSet::from([target]);
                let read = crate::font_components::include_sources(&mut sources, &text);
                (target, if read.is_ok() { sources } else { BTreeSet::new() })
            })
            .collect();
        for (target, error) in &affected {
            let (first, rest) = error.split_once('\n').unwrap_or((error, ""));
            if PLACED.contains(&first) && uses_unknown_bearing(&text, *target, bearings) {
                // Export may place these components elsewhere once their problems are fixed.
                result.metric.insert(*target);
                if indices.contains_key(target) {
                    issues.add(*target, METRIC_UNCHECKED);
                }
            } else if let Some(component) = failed_component(&affected, &used, *target, error).filter(|_| indices.contains_key(target)) {
                issues.0.insert((*target, COMPONENT_FAILED, component.to_string()));
            } else if indices.contains_key(target) {
                match known_message(first) {
                    Some(message) => issues.0.insert((*target, message, rest.into())),
                    None => issues.0.insert((*target, COMPONENTS, error.replace('\n', " "))),
                };
            } else {
                result.error.get_or_insert_with(|| error.clone());
            }
        }
        result.skipped.extend(affected.iter().map(|&(target, _)| target));
        remaining.retain(|(ch, _)| !affected.iter().any(|(target, _)| target == ch));
    };
    for &(target, _) in &remaining {
        let mut sources = BTreeSet::from([target]);
        if crate::font_components::include_sources(&mut sources, &text).is_err() {
            result.skipped.insert(target);
            continue;
        }
        let others = || sources.iter().copied().filter(|&source| source != target);
        if others().any(|source| issues.blocks(source)) {
            result.skipped.insert(target);
        } else if others().any(|source| features.glyph_metrics.contains_key(&source)) {
            // Export's final check covers these glyphs, so neither their masters nor their TrueType limits are checked here.
            result.metric.insert(target);
            issues.add(target, METRIC_UNCHECKED);
            continue;
        }
        if let Some((outline, _)) = letters.glyphs.get(&target)
            && let Err(error) = crate::font_design::outline(outline)
        {
            issues.add_error(target, &format!("TrueType could not encode this outline.\n{error}"));
        }
    }
    for (ch, error) in anchors.unmatched_marks() {
        if indices.contains_key(&ch) {
            issues.add_error(ch, &error);
        } else {
            result.error.get_or_insert(error);
        }
    }
    result
}

/// The component whose own recipe fails when `target` fails with the same `error` only because it uses that component.
/// `used` holds the glyphs each recipe in `affected` uses, itself included.
fn failed_component(affected: &[(char, String)], used: &BTreeMap<char, BTreeSet<char>>, target: char, error: &str) -> Option<char> {
    // Two recipes that use each other form a cycle, and both fail on their own.
    let depends = |ch: char, other: char| ch != other && used[&ch].contains(&other) && !used[&other].contains(&ch);
    let failed = || affected.iter().filter(|(_, other)| other == error).map(|&(ch, _)| ch);
    failed().find(|&ch| depends(target, ch) && !failed().any(|other| depends(ch, other)))
}

/// Component errors whose outcome depends on where custom bearings place the components.
const PLACED: [&str; 3] = [
    "Use a smaller component offset.",
    "Keep anchors within the font coordinate range after fitting margins.",
    "Glyph components could not be joined.",
];

/// Whether the custom bearing of a component of `target`, followed through nested recipes, is not known.
fn uses_unknown_bearing(components: &str, target: char, bearings: &Bearings) -> bool {
    let mut sources = BTreeSet::from([target]);
    crate::font_components::include_sources(&mut sources, components).is_ok()
        && sources.iter().any(|&source| source != target && bearings.unknown.contains(&source))
}

/// Whether the existing export comparison can use this prepared outline.
fn usable_master(ch: char, path: &BezPath, components: &Components, issues: &Issues) -> bool {
    !issues.blocks(ch)
        && !components.skipped.contains(&ch)
        && !components.metric.contains(&ch)
        && !path.is_empty()
        && path.subpaths().all(|contour| has_extent(contour.bounding_box()))
}

fn master_compatibility(
    family: MasterFamily,
    letters: &Letters,
    components: &Components,
    issues: &Issues,
    indices: &BTreeMap<char, usize>,
) -> MasterCompatibility {
    let outline = |character| MasterOutline {
        character,
        index: indices.get(&character).copied(),
        outline: letters.glyphs.get(&character).filter(|(path, _)| usable_master(character, path, components, issues)).map(|(path, _)| path.clone()),
    };
    MasterCompatibility { base: family.base, sources: family.sources, regular: outline(family.base), comparison: outline(family.comparison) }
}

/// Compares each usable glyph with its usable weight masters and lists the masters left out.
fn compare_masters(letters: &mut Letters, components: &Components, issues: &mut Issues) {
    let usable: BTreeSet<char> =
        letters.glyphs.iter().filter(|&(&ch, (path, _))| usable_master(ch, path, components, issues)).map(|(&ch, _)| ch).collect();
    let usable = |ch: char| usable.contains(&ch);
    let mut skipped = Vec::new();
    let mut errors = Vec::new();
    for base in letters.plan.family_bases() {
        // Export rejects a spacing glyph whose weight master has no advance. Its other masters are still compared.
        // The advance of a recipe that was not built, or of an artboard with an invalid size, is unknown.
        let advance = |ch: char| {
            let known = !components.skipped.contains(&ch) && !issues.0.contains(&(ch, INVALID_SIZE, String::new()));
            letters.glyphs.get(&ch).filter(|_| known).map(|&(_, advance)| advance)
        };
        let unspaced: BTreeSet<char> = if advance(base).is_some_and(|advance| advance > 0) {
            letters.plan.weight_sources(base).filter(|&master| advance(master) == Some(0)).collect()
        } else {
            BTreeSet::new()
        };
        letters.plan.drop_weight_sources(base, |master| !unspaced.contains(&master));
        errors.extend(unspaced.iter().map(|master| (base, format!("{SPACING_MASTER}\n{base}={master}"))));
        if components.metric.contains(&base) {
            let rules: Vec<_> = letters.plan.weight_sources(base).map(|master| format!("{base}={master}")).collect();
            if !rules.is_empty() {
                skipped.push((base, METRIC_COMPONENTS, rules.join(" ")));
            }
            continue;
        }
        if !usable(base) {
            continue;
        }
        // Masters with their own issues are left out; the rest are still compared with the base.
        let dropped = letters.plan.drop_weight_sources(base, usable);
        for (message, metric) in [(MASTER_SKIPPED, false), (METRIC_COMPONENTS, true)] {
            let rules: Vec<_> =
                dropped.iter().filter(|master| components.metric.contains(master) == metric).map(|master| format!("{base}={master}")).collect();
            if !rules.is_empty() {
                skipped.push((base, message, rules.join(" ")));
            }
        }
        if letters.plan.weight_sources(base).next().is_some()
            && let Err(error) = crate::font_opentype::check_weight_masters(letters, base)
        {
            errors.push((base, error));
        }
    }
    for (base, message, rules) in skipped {
        issues.0.insert((base, message, rules));
    }
    for (base, error) in errors {
        issues.add_error(base, &error);
    }
}

/// Converts each `usable` glyph with custom metrics at its custom bearing, as export does, together with its usable
/// weight masters, and reports outlines that move past TrueType's coordinate limits.
fn place_metric_glyphs(letters: &mut Letters, features: &Features, usable: &BTreeSet<char>, issues: &mut Issues) {
    for &ch in features.glyph_metrics.keys().filter(|ch| usable.contains(ch)) {
        letters.plan.drop_weight_sources(ch, |master| usable.contains(&master));
        if let Err(error) = features.check_bearing(letters, ch) {
            issues.add_error(ch, &error);
        }
    }
}

/// Text features the audit reads, with the error for a value that is not text.
const TEXT_FEATURES: [(&str, &str); 4] = [
    ("weightMasters", "weightMasters must be text."),
    ("components", "components must be text."),
    ("baseAnchors", "baseAnchors must be text."),
    ("markAnchors", "markAnchors must be text."),
];

pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.auditFontOutlines";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify font audit options."))?;
    if options
        .keys()
        .any(|key| !matches!(key.as_str(), "sequence" | "baseline" | "autoSpace" | "margin" | "features" | "masterCharacter" | "masterSource"))
    {
        return Err(bad(CMD, "Unknown font audit option."));
    }
    let master = p
        .get("masterCharacter")
        .map(|value| value.as_str().and_then(single_char).ok_or_else(|| bad(CMD, "Choose a regular glyph with weight masters.")))
        .transpose()?;
    let source = p
        .get("masterSource")
        .map(|value| value.as_str().and_then(single_char).ok_or_else(|| bad(CMD, "Choose a source of the regular glyph.")))
        .transpose()?;
    if source.is_some() && master.is_none() {
        return Err(bad(CMD, "Choose a regular glyph with weight masters."));
    }
    let master = master.map(|base| (base, source));
    let explicit = match p.get("features") {
        None => None,
        Some(Value::Object(features)) => {
            if features.keys().any(|key| {
                !TEXT_FEATURES.iter().any(|(name, _)| name == key)
                    && !matches!(
                        key.as_str(),
                        "intermediateMasters"
                            | "opticalSize"
                            | "locationMasters"
                            | "glyphMetrics"
                            | "trueTypeBearings"
                            | "widthAxis"
                            | "slantAxis"
                            | "variationSequences"
                    )
            }) {
                return Err(bad(
                    CMD,
                    "The audit accepts only weightMasters, intermediateMasters, opticalSize, locationMasters, glyphMetrics, components, baseAnchors, markAnchors, trueTypeBearings, widthAxis, slantAxis and variationSequences as features.",
                ));
            }
            Some(features)
        }
        Some(_) => return Err(bad(CMD, "Use an object for font features.")),
    };
    let doc = &session.doc()?.doc;
    let saved = doc.unknown.get(KEY);
    let option = |key| p.get(key).or_else(|| saved.and_then(|saved| saved.get(key)));
    let sequence = option("sequence").map(|value| value.as_str().ok_or_else(|| bad(CMD, "The character sequence must be text."))).transpose()?;
    let bounded = |key, limit: u64, error| {
        option(key)
            .map(|value| value.as_u64().filter(|&number| number <= limit).map(|number| number as u16).ok_or_else(|| bad(CMD, error)))
            .transpose()
    };
    let baseline = bounded("baseline", 1000, "Use an integer baseline from 0 to 1,000.")?.unwrap_or_else(default_baseline);
    let margin = bounded("margin", 500, "Use an integer margin from 0 to 500.")?.unwrap_or_else(default_margin);
    let auto_space =
        option("autoSpace").map(|value| value.as_bool().ok_or_else(|| bad(CMD, "autoSpace must be a boolean."))).transpose()?.unwrap_or_default();
    let saved_features = saved.and_then(|saved| saved.get("features"));
    let source = match explicit {
        Some(features) => Some(features),
        None => match saved_features {
            None => None,
            Some(Value::Object(features)) => Some(features),
            Some(_) => return Err(bad(CMD, "Use an object for the saved font features.")),
        },
    };
    let mut features = Features::default();
    if let Some(source) = source {
        for (key, error) in TEXT_FEATURES {
            if let Some(value) = source.get(key) {
                let text = value.as_str().ok_or_else(|| bad(CMD, error))?.to_owned();
                match key {
                    "weightMasters" => features.weight_masters = text,
                    "components" => features.components = text,
                    "baseAnchors" => features.base_anchors = text,
                    _ => features.mark_anchors = text,
                }
            }
        }
        if let Some(value) = source.get("intermediateMasters") {
            features.intermediate_masters = serde_json::from_value(value.clone())
                .map_err(|_| bad(CMD, "intermediateMasters must map weights from 401 to 899 to master rules."))?;
        }
        if let Some(value) = source.get("opticalSize") {
            features.optical_size =
                serde_json::from_value(value.clone()).map_err(|_| bad(CMD, "opticalSize must be a whole number of points from 1 to 1,000."))?;
        }
        if let Some(value) = source.get("locationMasters") {
            features.location_masters = serde_json::from_value(value.clone())
                .map_err(|_| bad(CMD, "locationMasters must be a list of weight, opticalSize and rules entries."))?;
        }
        if let Some(value) = source.get("glyphMetrics") {
            features.glyph_metrics =
                serde_json::from_value(value.clone()).map_err(|_| bad(CMD, "glyphMetrics must map characters to an advance and a left bearing."))?;
        }
        if let Some(value) = source.get("variationSequences") {
            features.variation_sequences = serde_json::from_value(value.clone())
                .map_err(|_| bad(CMD, "variationSequences must be a list of base, selector and optional glyph mappings."))?;
        }
        let axis = |key, error| match source.get(key) {
            None => Ok(false),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => Err(bad(CMD, error)),
        };
        features.width_axis = axis("widthAxis", "widthAxis must be a boolean.")?;
        features.slant_axis = axis("slantAxis", "slantAxis must be a boolean.")?;
        features.true_type_bearings = match source.get("trueTypeBearings") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => return Err(bad(CMD, "trueTypeBearings must be a boolean.")),
        };
    }
    let (audit, master_view) = outline_audit_with_master(doc, sequence.unwrap_or_default(), baseline, auto_space, margin, &features, master)
        .map_err(|error| bad(CMD, error))?;
    let mut result = json!(audit);
    if let Some(view) = master_view {
        result["masterCompatibility"] = json!(view);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::{Gradient, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, Node};

    fn glyph_doc(names: &[&str], paths: Vec<PathData>) -> crate::Result<Document> {
        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards[0].clone();
        doc.artboards.clear();
        for (index, name) in names.iter().enumerate() {
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = (*name).into();
            board.rect = Rect::new(index as f64 * 640., 0., index as f64 * 640. + 600., 1000.);
            doc.artboards.push(board);
        }
        let layer = doc.layers[0].id;
        for (index, path) in paths.into_iter().enumerate() {
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("audit", error.to_string()))?;
        }
        Ok(doc)
    }

    fn polygon(points: &[(f64, f64)]) -> PathData {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        for &point in &points[1..] {
            path.line_to(point);
        }
        path.close_path();
        PathData::from_bezpath(&path)
    }

    fn messages(audit: &OutlineAudit, ch: char) -> Vec<&str> {
        audit.issues.iter().filter(|issue| issue.character == ch).map(|issue| issue.message.as_str()).collect()
    }

    fn audit(doc: &Document, auto_space: bool, features: &Features) -> crate::Result<OutlineAudit> {
        outline_audit(doc, "", 800, auto_space, 50, features).map_err(|error| bad("audit", error))
    }

    /// The drawing with its first artboard as the glyph O at `board`.
    fn with_board(doc: &Document, board: Rect) -> Document {
        let mut doc = doc.clone();
        doc.artboards.truncate(1);
        doc.artboards[0].name = "O".into();
        doc.artboards[0].rect = board;
        doc
    }

    /// The box of all the art in `doc`.
    fn art_box(doc: &Document) -> crate::Result<Rect> {
        doc.layers.iter().filter_map(|layer| layer.geometric_bounds()).reduce(|a, b| a.union(b)).ok_or_else(|| bad("audit", "Expected art."))
    }

    /// Type reaches as far as its letters do, also turned, in an area and in perspective, so Create Outlines does not
    /// change whether it is reported as outside its artboard.
    #[test]
    fn audit_measures_live_type_by_its_letters() -> crate::Result<()> {
        let cases = [
            ("level", json!({"x": 430, "y": 400, "text": "O", "size": 100})),
            ("turned", json!({"x": 430, "y": 400, "text": "O", "size": 100, "rotation": 45})),
            ("area", json!({"x": 430, "y": 300, "text": "O", "size": 100, "area": {"width": 300, "height": 200}})),
            ("perspective", json!({"x": 430, "y": 400, "text": "O", "size": 100})),
        ];
        for (case, text) in cases {
            let mut session = crate::Session::new();
            session.execute("file.new", &json!({"width": 800, "height": 600}))?;
            let id = session.execute("text.create", &text)?["id"].clone();
            if case == "perspective" {
                session.execute("perspective.grid.preset", &json!({"kind": 2}))?;
                session.execute("perspective.attach", &json!({"ids": [id], "plane": "right"}))?;
            }
            session.execute("select.set", &json!({"ids": [id]}))?;
            let live = Document::clone(&session.doc()?.doc);
            session.execute("type.createOutlines", &json!({}))?;
            let outlined = Document::clone(&session.doc()?.doc);
            let (layout, letters) = (art_box(&live)?, art_box(&outlined)?);
            let holds = letters.inflate(1., 1.);
            assert_ne!(holds.union(layout), holds, "{case}: the layout box {layout:?} reaches past {holds:?}");
            let cuts = Rect { x1: letters.x1 - 1., ..holds };
            let node = live.layers[0].children().and_then(|children| children.first()).ok_or_else(|| bad("audit", "Expected type."))?;
            assert_eq!(node.projection().is_some(), case == "perspective", "{case}");
            for (state, doc) in [("live", &live), ("outlined", &outlined)] {
                let fits = audit(&with_board(doc, holds), false, &Features::default())?;
                assert!(!messages(&fits, 'O').contains(&OUTSIDE), "{case}, {state}: the letters fit {holds:?}");
                assert_eq!(messages(&fits, 'O').contains(&"Convert the artwork to paths."), state == "live", "{case}, {state}");
                let passes = audit(&with_board(doc, cuts), false, &Features::default())?;
                assert!(messages(&passes, 'O').contains(&OUTSIDE), "{case}, {state}: the letters pass the right edge of {cuts:?}");
            }
        }
        Ok(())
    }

    /// The painted frame of area type becomes a path as well, so it counts. A frame without paint does not.
    #[test]
    fn audit_measures_the_painted_frame_of_area_type() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(600., 1000.), None);
        let area = json!({"x": 100, "y": 100, "text": "O", "size": 100, "area": {"width": 300, "height": 200}});
        session.execute("text.create", &area)?;
        let plain = Document::clone(&session.doc()?.doc);
        let id = plain.layers[0].children().and_then(|children| children.first()).ok_or_else(|| bad("audit", "Expected type."))?.id;
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let transparent = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        // Holds the letter and the middle of the frame, but not the right part of the frame.
        let board = Rect::new(50., 50., 350., 350.);
        for (case, paint, outside) in
            [("no paint", None, false), ("transparent", Some(transparent), false), ("painted", Some(Appearance::default_art()), true)]
        {
            let mut doc = with_board(&plain, board);
            if let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind) {
                text.type_path_paint = paint.map(Box::new);
            }
            let found = audit(&doc, false, &Features::default())?;
            assert_eq!(messages(&found, 'O').contains(&OUTSIDE), outside, "{case}: {:?}", found.issues);
        }
        Ok(())
    }

    /// Type belongs to the artboard its letters are on, for the check and for the letters of the font. A painted frame
    /// belongs to the artboard it is centered on, as the path that Create Outlines makes of it does.
    #[test]
    fn area_type_belongs_to_the_glyph_its_letters_are_on() -> crate::Result<()> {
        const CONVERT: &str = "Convert the artwork to paths.";
        let mut session = crate::Session::new();
        session.add_document(glyph_doc(&["A", "B"], vec![])?, None);
        // The middle of the frame is on B, and its letter is on A.
        let area = json!({"x": 100, "y": 100, "text": "O", "size": 100, "area": {"width": 1140, "height": 200}});
        session.execute("text.create", &area)?;
        let mut doc = Document::clone(&session.doc()?.doc);
        let drawn = |doc: &Document| {
            let letters = crate::font_letters::letters(doc, "", "").map_err(|error| bad("audit", error))?;
            crate::Result::Ok(letters.iter().filter(|letter| letter.drawn).map(|letter| letter.character).collect::<String>())
        };
        let found = audit(&doc, false, &Features::default())?;
        assert_eq!(messages(&found, 'A'), [CONVERT]);
        assert_eq!(messages(&found, 'B'), [NO_OUTLINE]);
        assert_eq!(drawn(&doc)?, "A");

        let id = doc.layers[0].children().and_then(|children| children.first()).ok_or_else(|| bad("audit", "Expected type."))?.id;
        if let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind) {
            text.type_path_paint = Some(Box::new(Appearance::default_art()));
        }
        let found = audit(&doc, false, &Features::default())?;
        for ch in ['A', 'B'] {
            assert!(messages(&found, ch).contains(&CONVERT), "{ch}: {:?}", found.issues);
        }
        assert_eq!(drawn(&doc)?, "AB");
        Ok(())
    }

    /// Letters of one type object on two artboards belong to both glyphs, also when their middle is between the artboards.
    #[test]
    fn each_letter_of_live_type_belongs_to_the_glyph_it_is_on() -> crate::Result<()> {
        let typed = |x: f64| -> crate::Result<Document> {
            let mut session = crate::Session::new();
            session.add_document(glyph_doc(&["A", "B"], vec![])?, None);
            session.execute("text.create", &json!({"x": x, "y": 600, "text": "OO", "size": 400}))?;
            Ok(Document::clone(&session.doc()?.doc))
        };
        let letters = |doc: &Document| match doc.layers[0].children().and_then(|children| children.first()).map(|node| &node.kind) {
            Some(vectorcraft_doc::NodeKind::Text(text)) => {
                text.ink().flatten().map(|ink| text.xf.transform_rect_bbox(ink)).ok_or_else(|| bad("audit", "Expected letters."))
            }
            _ => Err(bad("audit", "Expected type.")),
        };
        // Centered on the gap, which is from 600 to 640.
        let doc = typed(620. - letters(&typed(0.)?)?.center().x)?;
        let middle = letters(&doc)?.center();
        assert!(doc.artboards.iter().all(|board| !board.rect.contains(middle)), "{middle:?} is between the artboards");
        let found = audit(&doc, false, &Features::default())?;
        for ch in ['A', 'B'] {
            assert_eq!(messages(&found, ch), ["Convert the artwork to paths."], "{ch}");
        }
        Ok(())
    }

    /// The painted run contributes the same glyph artwork wherever the artboard edge falls after it.
    #[test]
    fn audit_skips_unpainted_letters_when_live_type_crosses_artboards() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(glyph_doc(&["A", "B"], vec![])?, None);
        session.execute("text.create", &json!({"x": 100, "y": 600, "text": "OO", "size": 400}))?;
        let mut doc = Document::clone(&session.doc()?.doc);
        let id = doc.layers[0].children().and_then(|children| children.first()).ok_or_else(|| bad("audit", "Expected type."))?.id;
        let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind) else {
            return Err(bad("audit", "Expected type."));
        };
        let painted = text.first_style();
        let unpainted = vectorcraft_doc::CharStyle { fill: Paint::None, ..painted.clone() };
        text.runs = vec![vectorcraft_doc::TextRun::new("O", painted), vectorcraft_doc::TextRun::new("O", unpainted)];
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
        let [left, right] = layout.glyphs.as_slice() else { return Err(bad("audit", "Expected two letters.")) };
        let left = (text.xf * &left.outline).bounding_box();
        let right = (text.xf * &right.outline).bounding_box();
        // Between the letters, through the unpainted letter, and past both letters.
        for edge in [f64::midpoint(left.x1, right.x0), right.center().x, right.x1 + 10.] {
            doc.artboards[0].rect.x1 = edge;
            doc.artboards[1].rect.x0 = edge;
            let found = audit(&doc, false, &Features::default())?;
            assert_eq!(messages(&found, 'A'), ["Convert the artwork to paths."]);
            assert_eq!(messages(&found, 'B'), [NO_OUTLINE]);
            let symbols = doc.symbol_boxes();
            let mut sources = outline_sources(&doc, &symbols, |_| {}, |source, _| source.bounds);
            assert!(sources.next().is_some_and(|bounds| bounds.x1 < right.x0), "artboard edge at {edge}");
            assert!(sources.next().is_none());
        }
        // A fill on the layer paints both letters, so both glyphs need it expanded. An effect of the layer paints neither.
        let expand = "Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.";
        let edge = f64::midpoint(left.x1, right.x0);
        doc.artboards[0].rect.x1 = edge;
        doc.artboards[1].rect.x0 = edge;
        let mut effect = Appearance::default();
        effect.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
        let layer = doc.layers[0].id;
        for (appearance, unpainted) in [(Appearance::default_art(), expand), (effect, NO_OUTLINE)] {
            doc.node_mut(layer).ok_or_else(|| bad("audit", "Expected a layer."))?.appearance = appearance.into();
            let found = audit(&doc, false, &Features::default())?;
            assert_eq!(messages(&found, 'A'), [expand]);
            assert_eq!(messages(&found, 'B'), [unpainted]);
        }
        Ok(())
    }

    /// Blank type still has to go before export, but it has no letters that could be outside.
    #[test]
    fn audit_does_not_place_blank_type_outside_its_artboard() -> crate::Result<()> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(600., 1000.), None);
        session.execute("text.create", &json!({"x": 100, "y": 100, "text": "   ", "size": 100}))?;
        let doc = &session.doc()?.doc;
        let layout = art_box(doc)?;
        let quarter = layout.height() / 4.;
        assert!(quarter > 0., "blank type has a line height: {layout:?}");
        // The layout box passes the top and the bottom edge.
        let board = Rect::new(layout.x0 - 50., layout.y0 + quarter, layout.x1 + 50., layout.y1 - quarter);
        assert_eq!(messages(&audit(&with_board(doc, board), false, &Features::default())?, 'O'), ["Convert the artwork to paths."]);
        Ok(())
    }

    #[test]
    fn audit_compares_the_masters_of_an_optical_size() -> crate::Result<()> {
        let doc = glyph_doc(
            &["A", "B", "C"],
            vec![
                shapes::rectangle(Rect::new(100., 100., 300., 300.)),
                polygon(&[(740., 100.), (960., 100.), (960., 340.)]),
                shapes::rectangle(Rect::new(1400., 100., 1500., 300.)),
            ],
        )?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let master = |optical_size: u16, rules: &str| json!({"opticalSize": optical_size, "rules": rules});
        let mut run = |features: Value| session.execute("document.auditFontOutlines", &json!({"features": features, "masterCharacter": "A"}));
        let report = run(json!({"locationMasters": [master(8, "A=B"), master(72, "A=C")]}))?;
        assert!(report["weightError"].is_null(), "{report}");
        let issues: Vec<_> = report["issues"].as_array().into_iter().flatten().filter(|issue| issue["character"] == "A").collect();
        assert_eq!(issues.len(), 1, "only the triangle differs from the regular drawing: {report}");
        assert_eq!(report["masterCompatibility"]["comparison"]["character"], "B");
        let matching = run(json!({"locationMasters": [master(72, "A=C")]}))?;
        assert_eq!(matching["issues"], json!([]), "{matching}");
        // The size of the regular drawings cannot have masters of its own.
        assert!(run(json!({"opticalSize": 72, "locationMasters": [master(72, "A=C")]})).is_err());
        Ok(())
    }

    const CORNER_ADVANCE: &str = "Add a master where a weight and an optical size combine. The other masters leave this glyph no advance there.";
    const CORNER_OUTLINE: &str =
        "Add a master where a weight and an optical size combine. The other masters move the outline of this glyph too far there.";
    const CORNER: &str = "weight 900, optical size 72";

    fn run_audit_command(doc: Document, params: Value) -> crate::Result<OutlineAudit> {
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let report = session.execute("document.auditFontOutlines", &params)?;
        serde_json::from_value(report).map_err(|error| bad("audit", error.to_string()))
    }

    fn optical_corner_features() -> Features {
        Features {
            weight_masters: "A=B".into(),
            location_masters: vec![crate::font_opentype::LocationMaster { weight: 400, optical_size: 72, rules: "A=C".into() }],
            ..Default::default()
        }
    }

    fn corner_artboards(names: &[&str], advances: [u16; 3]) -> crate::Result<Document> {
        let paths = (0..3)
            .map(|index| {
                let x = f64::from(index) * 640.;
                shapes::rectangle(Rect::new(x + 20., 100., x + 120., 300.))
            })
            .collect();
        let mut doc = glyph_doc(names, paths)?;
        for (board, advance) in doc.artboards.iter_mut().zip(advances) {
            board.rect.x1 = board.rect.x0 + f64::from(advance);
        }
        Ok(doc)
    }

    fn assert_variation_issue(audit: OutlineAudit, message: &str, detail: &str) {
        assert_eq!(audit.issues.len(), 1, "{audit:?}");
        let issue = &audit.issues[0];
        assert_eq!((issue.character, issue.message.as_str(), issue.detail.as_str()), ('A', message, detail));
    }

    #[test]
    fn audit_reports_the_same_undrawn_corner_as_export() -> crate::Result<()> {
        let incomplete = corner_artboards(&["A", "B", "C", "D"], [600, 200, 200])?;
        let mut doc = incomplete.clone();
        doc.artboards.truncate(3);
        let mut features = optical_corner_features();
        assert_eq!(export_error(&doc, false, &features), Some(format!("{CORNER_ADVANCE}\nA {CORNER}")));
        let run = |doc, features: &Features| {
            run_audit_command(doc, json!({"features": {"weightMasters": features.weight_masters, "locationMasters": features.location_masters}}))
        };
        assert_variation_issue(run(doc, &features)?, CORNER_ADVANCE, CORNER);
        features.location_masters.push(crate::font_opentype::LocationMaster { weight: 900, optical_size: 72, rules: "A=D".into() });
        assert_eq!(messages(&run(incomplete, &features)?, 'A'), [MASTER_SKIPPED]);
        Ok(())
    }

    #[test]
    fn audit_checks_optical_variations_at_custom_bearings() -> crate::Result<()> {
        let doc = corner_artboards(&["A", "B", "C"], [600; 3])?;
        let mut features = optical_corner_features();
        assert_eq!(export_error(&doc, false, &features), None);
        features.glyph_metrics = [('A', -15000), ('B', 15000), ('C', 15000)]
            .map(|(ch, left_bearing)| (ch, crate::font_opentype::GlyphMetrics { advance: 600, left_bearing }))
            .into();
        assert_eq!(export_error(&doc, false, &features), Some(format!("{CORNER_OUTLINE}\nA {CORNER}")));
        let report = run_audit_command(
            doc,
            json!({"features": {
                "weightMasters": features.weight_masters, "locationMasters": features.location_masters, "glyphMetrics": features.glyph_metrics,
            }}),
        )?;
        assert_variation_issue(report, CORNER_OUTLINE, CORNER);
        Ok(())
    }

    #[test]
    fn audit_checks_the_narrow_end_with_the_saved_width_axis() -> crate::Result<()> {
        let mut doc = corner_artboards(&["A", "B", "C"], [601, 299, 303])?;
        let mut features = optical_corner_features();
        assert_eq!(export_error(&doc, false, &features), None);
        features.width_axis = true;
        assert_eq!(export_error(&doc, false, &features), Some(format!("{CORNER_ADVANCE}\nA {CORNER}")));
        doc.unknown.insert(KEY.into(), json!({"features": features}));
        assert_variation_issue(run_audit_command(doc, json!({}))?, CORNER_ADVANCE, CORNER);
        Ok(())
    }

    #[test]
    fn audit_checks_the_truetype_variation_limit() -> crate::Result<()> {
        let rect = |x, right, top| shapes::rectangle(Rect::new(x + 20., top, x + right, 500.));
        let doc = glyph_doc(&["A", "B", "C"], vec![rect(0., 200., 200.), rect(640., 300., 100.), rect(1280., 100., 300.)])?;
        let location_masters = (13..=28)
            .map(|optical_size| crate::font_opentype::LocationMaster {
                weight: 400,
                optical_size,
                rules: if optical_size.is_multiple_of(2) { "A=B" } else { "A=C" }.into(),
            })
            .collect();
        let mut features = Features { location_masters, ..Default::default() };
        let message = "Use fewer masters for this glyph, or turn off the width or slant axis.";
        assert_eq!(export_error(&doc, false, &features), None);
        for (width_axis, slant_axis) in [(true, false), (false, true)] {
            features.width_axis = width_axis;
            features.slant_axis = slant_axis;
            assert_eq!(export_error(&doc, false, &features), Some(format!("{message}\nA")));
            let report = run_audit_command(
                doc.clone(),
                json!({"features": {"locationMasters": features.location_masters, "widthAxis": width_axis, "slantAxis": slant_axis}}),
            )?;
            assert_variation_issue(report, message, "");
        }
        Ok(())
    }

    #[test]
    fn master_view_uses_the_same_prepared_outlines_and_audit() -> crate::Result<()> {
        let doc = glyph_doc(
            &["A", "B", "C"],
            vec![shapes::rectangle(Rect::new(100., 100., 300., 300.)), polygon(&[(740., 100.), (960., 100.), (960., 340.)])],
        )?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters": "A=B", "intermediateMasters": {"600": "A=C"}});
        let report = session.execute("document.auditFontOutlines", &json!({"features": features}))?;
        assert!(report.get("masterCompatibility").is_none());
        let mut compared =
            session.execute("document.auditFontOutlines", &json!({"features": features, "masterCharacter": "A", "masterSource": "B"}))?;
        let view: MasterCompatibility =
            serde_json::from_value(compared["masterCompatibility"].clone()).map_err(|error| bad("audit", error.to_string()))?;
        assert_eq!(view.base, 'A');
        assert_eq!(view.regular.index, Some(0));
        assert_eq!(view.comparison.character, 'B');
        assert_eq!(view.comparison.index, Some(1));
        let (Some(regular), Some(master)) = (&view.regular.outline, &view.comparison.outline) else {
            return Err(bad("audit", "Expected both prepared drawings."));
        };
        assert_ne!(regular.elements().len(), master.elements().len(), "the unmatched outlines remain visible");
        compared.as_object_mut().ok_or_else(|| bad("audit", "Expected a report."))?.remove("masterCompatibility");
        assert_eq!(compared, report, "the ordinary audit result is unchanged");
        let missing = session.execute("document.auditFontOutlines", &json!({"features": features, "masterCharacter": "A", "masterSource": "C"}))?;
        let view: MasterCompatibility =
            serde_json::from_value(missing["masterCompatibility"].clone()).map_err(|error| bad("audit", error.to_string()))?;
        assert_eq!(view.comparison.character, 'C');
        assert_eq!(view.comparison.index, Some(2));
        assert!(view.comparison.outline.is_none(), "an empty master must not invent a contour");
        assert!(session.execute("document.auditFontOutlines", &json!({"features": features, "masterCharacter": "A", "masterSource": "Z"})).is_err());
        assert!(session.execute("document.auditFontOutlines", &json!({"features": features, "masterCharacter": "Z"})).is_err());
        Ok(())
    }

    #[test]
    fn master_view_identifies_families_with_a_reused_source() {
        let features = Features { weight_masters: "A=B,C=B".into(), ..Default::default() };
        let first = requested_master_family(&features, 'A', None).unwrap();
        let second = requested_master_family(&features, 'C', Some('B')).unwrap();
        assert_eq!((first.base, first.comparison), ('A', 'B'));
        assert_eq!((second.base, second.comparison), ('C', 'B'));
    }

    #[test]
    fn named_glyph_audit_reports_every_outline_and_invalid_variation_mapping() -> crate::Result<()> {
        let mut open = BezPath::new();
        open.move_to((2020., 100.));
        open.line_to((2220., 100.));
        open.line_to((2220., 300.));
        let doc = glyph_doc(
            &["A", "glyph:A.alt", "glyph:empty", "glyph:open"],
            vec![
                shapes::rectangle(Rect::new(100., 100., 300., 300.)),
                shapes::rectangle(Rect::new(740., 100., 940., 300.)),
                PathData::from_bezpath(&open),
            ],
        )?;
        let features = Features {
            variation_sequences: vec![crate::font_opentype::VariationSequence { base: 'A', selector: '\u{FE00}', glyph: Some("missing".into()) }],
            ..Default::default()
        };
        let result = audit(&doc, false, &features)?;
        assert!(result.issues.is_empty());
        assert_eq!(
            result.named_issues.iter().map(|issue| (issue.glyph.as_str(), issue.index, issue.message.as_str())).collect::<Vec<_>>(),
            vec![("empty", 2, NO_OUTLINE), ("open", 3, "Close all paths on this artboard.")]
        );
        assert!(result.variation_error.as_deref().is_some_and(|error| error.contains("missing")));
        let valid = Features {
            variation_sequences: vec![crate::font_opentype::VariationSequence { base: 'A', selector: '\u{FE00}', glyph: Some("A.alt".into()) }],
            ..Default::default()
        };
        assert!(audit(&doc, true, &valid)?.variation_error.is_none());
        Ok(())
    }

    #[test]
    fn audit_command_checks_saved_and_explicit_variation_mappings() -> crate::Result<()> {
        let doc = glyph_doc(
            &["A", "glyph:A.alt"],
            vec![shapes::rectangle(Rect::new(100., 100., 300., 300.)), shapes::rectangle(Rect::new(740., 100., 940., 300.))],
        )?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"variationSequences": [{"base": "A", "selector": "\u{FE01}", "glyph": "A.alt"}]});
        session.execute("document.setFontSettings", &json!({"family": "Variation Audit", "features": features}))?;
        assert!(session.execute("document.auditFontOutlines", &json!({}))?["variationError"].is_null());
        session.edit("Rename alternate", |doc, _| {
            doc.artboards[1].name = "glyph:A.renamed".into();
            Ok(())
        })?;
        let saved = session.execute("document.auditFontOutlines", &json!({}))?;
        assert!(saved["variationError"].as_str().is_some_and(|error| error.contains("A.alt")));
        let explicit = session.execute(
            "document.auditFontOutlines",
            &json!({"features": {
                "variationSequences": [{"base": "A", "selector": "\u{FE01}", "glyph": "A.renamed"}]
            }}),
        )?;
        assert!(explicit["variationError"].is_null());
        let missing_base = session.execute(
            "document.auditFontOutlines",
            &json!({"features": {
                "variationSequences": [{"base": "Z", "selector": "\u{FE00}"}]
            }}),
        )?;
        assert!(missing_base["variationError"].is_string());
        assert!(session.execute("document.auditFontOutlines", &json!({"features": {}}))?["variationError"].is_null());
        assert!(session.execute("document.auditFontOutlines", &json!({"features": {"variationSequences": "invalid"}})).is_err());
        Ok(())
    }

    #[test]
    fn glyph_filters_reuse_outline_findings_and_weight_master_comparison() -> crate::Result<()> {
        let square = |x: f64| shapes::rectangle(Rect::new(x + 100., 100., x + 300., 300.));
        let doc = glyph_doc(
            &["A", "B", "C", "D", "E", "F"],
            vec![square(0.), polygon(&[(740., 100.), (940., 100.), (840., 300.)]), square(2560.), square(3200.)],
        )?;
        let features = Features { components: "D=A".into(), weight_masters: "A=B,E=F".into(), ..Default::default() };
        let mapped = glyph_artboards(&doc, "").map_err(|error| bad("audit", error))?;
        let report = audit(&doc, false, &features)?;
        for (filter, expected) in [
            (GlyphFilter::EmptyOutline, "C"),
            (GlyphFilter::AuditFindings, "AC"),
            (GlyphFilter::WeightMasters, "ABEF"),
            (GlyphFilter::WeightMasterFindings, "AB"),
            (GlyphFilter::WeightMastersClear, "EF"),
        ] {
            assert_eq!(filter.characters(&mapped, &features, Some(&report)), Ok(Some(expected.chars().collect())), "{filter:?}: {report:?}");
        }
        assert!(GlyphFilter::EmptyOutline.characters(&mapped, &features, None).is_err());
        assert!(GlyphFilter::WeightMastersClear.characters(&mapped, &features, None).is_err());
        let incomplete = OutlineAudit { weight_error: Some("Invalid master rule".into()), ..report };
        assert!(GlyphFilter::WeightMastersClear.characters(&mapped, &features, Some(&incomplete)).is_err());
        Ok(())
    }

    #[test]
    fn command_reports_each_glyph_in_artboard_order() -> crate::Result<()> {
        let mut open = BezPath::new();
        open.move_to((100., 100.));
        open.line_to((300., 100.));
        open.line_to((300., 300.));
        let paths = vec![PathData::from_bezpath(&open), shapes::rectangle(Rect::new(600., 100., 900., 300.))];
        let doc = glyph_doc(&["A", "B", "C"], paths)?;
        let mut session = crate::Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 1000}))?;
        session.edit("Draw audit example", move |current, _| {
            *current = doc;
            Ok(())
        })?;
        // The first command lays the replaced document out in the current fonts.
        session.execute("document.auditFontOutlines", &json!({}))?;
        let revision = session.doc()?.revision;
        let result = session.execute("document.auditFontOutlines", &json!({}))?;
        assert_eq!(session.doc()?.revision, revision);
        let audit: OutlineAudit = serde_json::from_value(result).map_err(|error| bad("audit", error.to_string()))?;
        let found: Vec<_> = audit.issues.iter().map(|issue| (issue.character, issue.index, issue.message.as_str())).collect();
        assert_eq!(found, [('A', 0, "Close all paths on this artboard."), ('B', 1, OUTSIDE), ('C', 2, NO_OUTLINE)]);
        assert_eq!(audit.weight_error, None);

        let result = session.execute("document.auditFontOutlines", &json!({"features": {"weightMasters": "A=Z"}}))?;
        assert!(result["weightError"].is_string());
        assert_eq!(result["issues"].as_array().map(Vec::len), Some(3));
        session.edit("Save audit settings", |doc, _| {
            doc.unknown.insert(KEY.into(), json!({"features": {"weightMasters": "A=Z"}}));
            Ok(())
        })?;
        assert!(session.execute("document.auditFontOutlines", &json!({}))?["weightError"].is_string());
        assert!(session.execute("document.auditFontOutlines", &json!({"features": {}}))?["weightError"].is_null());
        for invalid in [
            json!({"baseline": 1001}),
            json!({"baseline": null}),
            json!({"margin": -1}),
            json!({"autoSpace": "yes"}),
            json!({"sequence": 3}),
            json!({"features": {"ligatures": "fi=A"}}),
            json!({"features": {"components": 3}}),
            json!({"features": {"intermediateMasters": {"500": 3}}}),
            json!({"features": {"opticalSize": 1.5}}),
            json!({"features": {"widthAxis": "yes"}}),
            json!({"features": {"slantAxis": 1}}),
            json!({"features": {"locationMasters": {"8": "A=B"}}}),
            json!({"features": {"locationMasters": [{"weight": 400, "rules": "A=B"}]}}),
            json!({"features": []}),
            json!({"pairs": ""}),
            json!([]),
        ] {
            assert!(session.execute("document.auditFontOutlines", &invalid).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn audit_reports_artboard_sizes_overlaps_and_artwork_outside_glyphs() -> crate::Result<()> {
        let paths = vec![
            shapes::rectangle(Rect::new(100., 100., 300., 300.)),
            shapes::rectangle(Rect::new(740., 100., 900., 300.)),
            // Centered in the gap between A and B, crossing into A.
            shapes::rectangle(Rect::new(560., 400., 680., 500.)),
        ];
        let mut doc = glyph_doc(&["A", "B", "C"], paths)?;
        let found = audit(&doc, false, &Features::default())?;
        assert_eq!(messages(&found, 'A'), [CENTERED_OUTSIDE]);
        assert_eq!(messages(&found, 'B'), [CENTERED_OUTSIDE]);
        assert_eq!(messages(&found, 'C'), [NO_OUTLINE]);

        doc.artboards[2].rect.y1 = doc.artboards[2].rect.y0;
        let found = audit(&doc, true, &Features::default())?;
        assert_eq!(messages(&found, 'C'), [INVALID_SIZE]);
        doc.artboards[0].rect.x1 = 1000.;
        let found = audit(&doc, true, &Features::default())?;
        assert!(messages(&found, 'A').contains(&AMBIGUOUS));
        assert!(messages(&found, 'B').contains(&AMBIGUOUS));

        let mut narrow = glyph_doc(&["A"], vec![shapes::rectangle(Rect::new(0.1, 100., 0.2, 300.))])?;
        narrow.artboards[0].rect = Rect::new(0., 0., 0.3, 1000.);
        assert_eq!(messages(&audit(&narrow, false, &Features::default())?, 'A'), [INVALID_SIZE]);
        // Auto spacing sets the advance from the outline, so the artboard's width is no longer an issue.
        assert!(!messages(&audit(&narrow, true, &Features::default())?, 'A').contains(&INVALID_SIZE));
        // So does a custom advance.
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let custom = Features { glyph_metrics: [('A', metrics)].into(), ..Default::default() };
        assert!(!messages(&audit(&narrow, false, &custom)?, 'A').contains(&INVALID_SIZE));

        // Artwork that belongs to A but crosses into B is reported on both artboards.
        let crossing = glyph_doc(&["A", "B"], vec![shapes::rectangle(Rect::new(100., 100., 700., 300.))])?;
        let found = audit(&crossing, false, &Features::default())?;
        assert_eq!(messages(&found, 'A'), [OUTSIDE]);
        // Export writes the artwork in A, so the message speaks of B alone.
        let crossed = "Artwork crosses this artboard but is centered outside it. Export does not include it in this glyph.";
        assert!(messages(&found, 'B').contains(&crossed), "{:?}", found.issues);

        // Overlapping artboards with no artwork centered in the overlap still export, so they are not an issue.
        let mut overlapping = glyph_doc(&["A", "B"], vec![shapes::rectangle(Rect::new(100., 100., 300., 300.))])?;
        overlapping.artboards[1].rect.x0 = 500.;
        let square = Node::path(overlapping.alloc_id(), shapes::rectangle(Rect::new(800., 100., 900., 300.)), Appearance::default_art());
        let layer = overlapping.layers[0].id;
        overlapping.insert(Some(layer), 1, square).map_err(|error| bad("audit", error.to_string()))?;
        assert_eq!(export_error(&overlapping, false, &Features::default()), None);
        assert!(audit(&overlapping, false, &Features::default())?.issues.is_empty());
        Ok(())
    }

    #[test]
    fn audit_compares_usable_masters_after_a_collapsed_contour() -> crate::Result<()> {
        let mut first = BezPath::new();
        first.move_to((80., 100.));
        first.line_to((220., 100.));
        first.line_to((220., 320.));
        first.close_path();
        first.move_to((290., 100.));
        first.line_to((290., 250.));
        first.close_path();
        let paths = vec![PathData::from_bezpath(&first), shapes::rectangle(Rect::new(730., 100., 900., 320.))];
        let doc = glyph_doc(&["A", "B"], paths)?;
        let features = Features { weight_masters: "A=B".into(), ..Default::default() };
        let found = audit(&doc, true, &features)?;
        let a = messages(&found, 'A');
        assert!(a.contains(&ZERO_SIZE), "{a:?}");
        assert!(a.iter().any(|message| message.contains("contour counts")), "{a:?}");
        assert!(found.issues.iter().any(|issue| issue.character == 'A' && issue.detail == "A=B"));
        assert!(messages(&found, 'B').is_empty());
        Ok(())
    }

    #[test]
    fn audit_accepts_matching_masters_and_checks_intermediate_masters() -> crate::Result<()> {
        let regular = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let heavy = polygon(&[(720., 80.), (960., 80.), (960., 320.), (720., 320.)]);
        let middle = polygon(&[(1380., 100.), (1500., 100.), (1500., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![regular, heavy, middle])?;
        let features = Features { weight_masters: "A=B".into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);
        // A master's custom advance outside the font range is reported instead of compared.
        let wide = crate::font_opentype::GlyphMetrics { advance: 40000, left_bearing: 0 };
        let found = audit(&doc, false, &Features { glyph_metrics: [('B', wide)].into(), ..features.clone() })?;
        assert_eq!(messages(&found, 'B'), ["Use a mapped glyph and metrics within 16,000 font units."], "{:?}", found.issues);
        let features = Features { intermediate_masters: [(600, "A=C".to_string())].into(), ..features };
        let found = audit(&doc, false, &features)?;
        assert_eq!(found.issues.iter().map(|issue| (issue.character, issue.detail.as_str())).collect::<Vec<_>>(), [('A', "A=B A=C")]);
        Ok(())
    }

    #[test]
    fn audit_compares_the_heavy_master_when_an_intermediate_master_has_an_issue() -> crate::Result<()> {
        let regular = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let heavy = polygon(&[(720., 80.), (960., 80.), (960., 320.)]);
        let mut open = BezPath::new();
        open.move_to((1380., 100.));
        open.line_to((1500., 100.));
        open.line_to((1500., 300.));
        let doc = glyph_doc(&["A", "B", "C"], vec![regular, heavy, PathData::from_bezpath(&open)])?;
        let features = Features { weight_masters: "A=B".into(), intermediate_masters: [(600, "A=C".to_string())].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        let a: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'A').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert!(a.contains(&(MASTER_SKIPPED, "A=C")), "{a:?}");
        assert!(a.iter().any(|(message, detail)| message.contains("contour counts") && *detail == "A=B"), "{a:?}");
        assert_eq!(messages(&found, 'C'), ["Close all paths on this artboard."]);
        Ok(())
    }

    #[test]
    fn audit_builds_composed_glyphs_before_comparing_their_masters() -> crate::Result<()> {
        let regular = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let heavy = polygon(&[(720., 80.), (960., 80.), (960., 320.), (720., 320.)]);
        let doc = glyph_doc(&["A", "B", "C", "D"], vec![regular, heavy])?;
        let features = Features { components: "C=A,D=B".into(), weight_masters: "C=D".into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);

        let triangle = polygon(&[(720., 80.), (960., 80.), (960., 320.)]);
        let doc = glyph_doc(&["A", "B", "C", "D"], vec![polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]), triangle])?;
        let found = audit(&doc, false, &features)?;
        let c: Vec<_> = found.issues.iter().filter(|issue| issue.character == 'C').map(|issue| issue.detail.as_str()).collect();
        assert_eq!(c, ["C=D"], "{:?}", found.issues);
        assert!(messages(&found, 'D').is_empty());

        // A component whose own glyph has an issue leaves the composed glyph out of the comparison.
        let mut open = BezPath::new();
        open.move_to((720., 80.));
        open.line_to((960., 80.));
        open.line_to((960., 320.));
        let doc = glyph_doc(
            &["A", "B", "C", "D"],
            vec![polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]), PathData::from_bezpath(&open)],
        )?;
        let found = audit(&doc, false, &features)?;
        assert_eq!(messages(&found, 'B'), ["Close all paths on this artboard."]);
        assert_eq!(
            found
                .issues
                .iter()
                .filter(|issue| issue.character == 'C')
                .map(|issue| (issue.message.as_str(), issue.detail.as_str()))
                .collect::<Vec<_>>(),
            [(MASTER_SKIPPED, "C=D")]
        );

        let d: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'D').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert_eq!(d, [("Draw a closed outline for this component source.", "B")], "{:?}", found.issues);
        assert_eq!(found.component_error, None);

        // A composed outline is checked for TrueType after the components join.
        let features = Features { components: "C=A@16000:0".into(), ..Default::default() };
        let found = audit(&doc_with_squares()?, false, &features)?;
        assert_eq!(found.component_error, None);
        assert_eq!(messages(&found, 'C'), ["TrueType could not encode this outline."], "{:?}", found.issues);

        // A glyph whose component has custom metrics is left to export's final check.
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features = Features { glyph_metrics: [('A', metrics)].into(), ..features };
        let found = audit(&doc_with_squares()?, false, &features)?;
        assert_eq!(messages(&found, 'C'), [METRIC_UNCHECKED], "{:?}", found.issues);

        // An error that names no mapped glyph is reported for the whole font.
        for (components, bases) in [("Z=A", ""), ("C=", ""), ("AB=A", ""), ("C=A", "A=middle:0:0")] {
            let features = Features { components: components.into(), base_anchors: bases.into(), ..Default::default() };
            let found = audit(&doc_with_squares()?, false, &features)?;
            assert!(found.component_error.is_some(), "{components}: {:?}", found.issues);
        }

        // An error from one recipe that names no glyph is reported on that recipe's glyph.
        let features = Features { components: "C=A+B@anchor".into(), ..Default::default() };
        let found = audit(&doc_with_squares()?, false, &features)?;
        assert_eq!(found.component_error, None);
        assert_eq!(messages(&found, 'C'), ["Set matching base and mark anchors before attaching the accent."], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_compares_composed_masters_when_another_recipe_fails() -> crate::Result<()> {
        let mut open = BezPath::new();
        open.move_to((1380., 80.));
        open.line_to((1560., 80.));
        open.line_to((1560., 320.));
        let paths = vec![
            polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]),
            polygon(&[(720., 80.), (960., 80.), (960., 320.)]),
            PathData::from_bezpath(&open),
        ];
        let doc = glyph_doc(&["A", "B", "F", "C", "D", "E"], paths)?;
        let features = Features { components: "C=A,D=B,E=F".into(), weight_masters: "C=D".into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert!(found.issues.iter().any(|issue| issue.character == 'C' && issue.detail == "C=D"), "{:?}", found.issues);
        assert_eq!(messages(&found, 'E'), ["Draw a closed outline for this component source."]);
        assert_eq!(found.component_error, None);

        // A recipe error that names no glyph leaves the other recipes built and compared.
        let offset = Features { components: "C=A,D=B,E=A@20000:0".into(), ..features.clone() };
        let found = audit(&doc, false, &offset)?;
        assert!(found.issues.iter().any(|issue| issue.character == 'C' && issue.detail == "C=D"), "{:?}", found.issues);
        assert_eq!(messages(&found, 'E'), ["Enter component offsets as x:y in font units."]);
        assert_eq!(found.component_error, None);

        // Export places a component with custom metrics at its bearing, so the audit does not compare its users.
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features = Features { glyph_metrics: [('A', metrics)].into(), components: "C=A,D=B".into(), ..features };
        let found = audit(&doc, false, &features)?;
        let c: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'C').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert_eq!(c, [(METRIC_UNCHECKED, ""), (METRIC_COMPONENTS, "C=D")]);

        // An unfinished recipe stops every recipe in export, so the audit reports it for the font and lists no glyph as empty.
        let unfinished = Features { components: "C=A,D=B,E=".into(), glyph_metrics: Default::default(), ..features.clone() };
        let found = audit(&doc, false, &unfinished)?;
        assert!(found.component_error.is_some());
        assert!(!found.issues.iter().any(|issue| issue.message == NO_OUTLINE), "{:?}", found.issues);

        // Export rejects custom metrics on a composed glyph.
        let composed = Features { glyph_metrics: [('C', metrics)].into(), ..features.clone() };
        let found = audit(&doc, false, &composed)?;
        assert_eq!(messages(&found, 'C'), ["Set glyph metrics on the first component instead of the composed glyph."], "{:?}", found.issues);

        // Export builds components with the custom advance, and a spacing glyph cannot start with a zero advance.
        let zero = crate::font_opentype::GlyphMetrics { advance: 0, left_bearing: 50 };
        let zero = Features { glyph_metrics: [('A', zero)].into(), weight_masters: String::new(), ..features };
        let found = audit(&doc, false, &zero)?;
        assert!(messages(&found, 'C').contains(&"Start a spacing glyph with a component that has an advance."), "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_checks_anchors_and_component_offsets_as_export_does() -> crate::Result<()> {
        // A combining mark anchor without a matching base anchor stops export even without component recipes.
        let doc = glyph_doc(
            &["A", "U+0301"],
            vec![
                polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]),
                polygon(&[(740., 100.), (940., 100.), (940., 300.), (740., 300.)]),
            ],
        )?;
        let features = Features { mark_anchors: r"\u{0301}=top:100:700".into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert_eq!(messages(&found, '\u{301}'), ["Add a matching base anchor for this combining mark."], "{:?}", found.issues);
        assert_eq!(found.component_error, None);

        // An offset that is too large is reported on its glyph, also where a custom bearing moves the components.
        let doc = glyph_doc(
            &["A", "U+0301", "C"],
            vec![
                polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]),
                polygon(&[(740., 100.), (940., 100.), (940., 300.), (740., 300.)]),
            ],
        )?;
        let far = Features {
            components: r"C=A@1000:0+\u{0301}@anchor".into(),
            base_anchors: "A=top:16000:700".into(),
            mark_anchors: r"\u{0301}=top:-16000:700".into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &far)?;
        assert_eq!(messages(&found, 'C'), ["Use a smaller component offset."], "{:?}", found.issues);
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        // The offset is still too large at the custom bearing, as in export, whatever an unrelated glyph reports.
        let far = Features { glyph_metrics: [('A', metrics)].into(), ..far };
        assert_eq!(export_error(&doc, false, &far).as_deref(), Some("Use a smaller component offset."));
        let mut open = BezPath::new();
        open.move_to((2020., 100.));
        open.line_to((2220., 100.));
        open.line_to((2220., 300.));
        let squares = [0., 640.].map(|x| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]));
        let with_open = glyph_doc(&["A", "U+0301", "C", "D"], squares.into_iter().chain([PathData::from_bezpath(&open)]).collect())?;
        for doc in [&doc, &with_open] {
            let found = audit(doc, false, &far)?;
            assert_eq!(messages(&found, 'C'), ["Use a smaller component offset."], "{:?}", found.issues);
            assert_eq!(found.component_error, None);
        }

        // The bearing of a component with problems of its own is not known.
        let mut broken = with_open;
        broken.artboards[3].name = "A".into();
        broken.artboards[0].name = "D".into();
        let found = audit(&broken, false, &far)?;
        assert_eq!(messages(&found, 'C'), [METRIC_UNCHECKED], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_reports_metrics_on_an_unmapped_glyph_beside_other_issues() -> crate::Result<()> {
        let mut open = BezPath::new();
        open.move_to((100., 100.));
        open.line_to((300., 100.));
        open.line_to((300., 300.));
        let square = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features = Features { glyph_metrics: [('Z', metrics)].into(), ..Default::default() };
        for (path, expected) in [(square, vec![]), (PathData::from_bezpath(&open), vec!["Close all paths on this artboard."])] {
            let found = audit(&glyph_doc(&["A"], vec![path])?, false, &features)?;
            assert_eq!(messages(&found, 'A'), expected);
            assert_eq!(found.component_error.as_deref(), Some("Use a mapped glyph and metrics within 16,000 font units.\nZ"));
        }
        Ok(())
    }

    #[test]
    fn audit_reports_every_mark_without_a_matching_base_anchor() -> crate::Result<()> {
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "U+0300", "U+0301", "U+0316"], (0..4).map(|index| square(f64::from(index) * 640.)).collect())?;
        let features = Features {
            base_anchors: "A=bottom:200:0".into(),
            mark_anchors: r"\u{0300}=top:200:700,\u{0301}=top:200:700,\u{0316}=bottom:200:0".into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &features)?;
        let unmatched = "Add a matching base anchor for this combining mark.";
        let marks: Vec<_> = found.issues.iter().map(|issue| (issue.character, issue.message.as_str())).collect();
        assert_eq!(marks, [('\u{300}', unmatched), ('\u{301}', unmatched)]);
        Ok(())
    }

    #[test]
    fn audit_chooses_contours_without_a_master_that_does_not_convert() -> crate::Result<()> {
        // A draws its square twice, so it matches C only after combining. B is centered in its artboard and too wide.
        let mut twice = BezPath::new();
        for _ in 0..2 {
            twice.move_to((100., 100.));
            twice.line_to((300., 100.));
            twice.line_to((300., 300.));
            twice.line_to((100., 300.));
            twice.close_path();
        }
        let wide = polygon(&[(-17000., 100.), (18800., 100.), (18800., 300.)]);
        let middle = polygon(&[(1380., 100.), (1580., 100.), (1580., 300.), (1380., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![PathData::from_bezpath(&twice), wide, middle])?;
        let features = Features { weight_masters: "A=B".into(), intermediate_masters: [(600, "A=C".to_string())].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert_eq!(messages(&found, 'A'), [CENTERED_OUTSIDE, MASTER_SKIPPED], "{:?}", found.issues);
        assert_eq!(messages(&found, 'B'), [OUTSIDE, "TrueType could not encode this outline."], "{:?}", found.issues);
        assert_eq!(messages(&found, 'C'), [CENTERED_OUTSIDE], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_leaves_the_anchors_of_a_glyph_that_was_not_fitted() -> crate::Result<()> {
        // The outline is too wide for Auto Space, and it starts 18,000 units from its artboard's edge.
        let mut doc = glyph_doc(&["A"], vec![shapes::rectangle(Rect::new(1800., 10., 3500., 30.))])?;
        doc.artboards[0].rect = Rect::new(0., 0., 3600., 100.);
        let features = Features { base_anchors: "A=top:-16000:700".into(), ..Default::default() };
        let found = audit(&doc, true, &features)?;
        assert_eq!(messages(&found, 'A'), ["Use a nonempty outline and margins that fit a 16,000-unit advance."]);
        assert_eq!(found.component_error, None);
        Ok(())
    }

    #[test]
    fn audit_checks_mark_advances_as_export_does() -> crate::Result<()> {
        let doc = glyph_doc(
            &["A", "U+0301", "C"],
            vec![
                polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]),
                polygon(&[(740., 100.), (940., 100.), (940., 300.), (740., 300.)]),
            ],
        )?;
        // Export rejects a custom advance on a positioned mark, which the component build sets to 0.
        let marked = Features {
            components: r"C=A+\u{0301}@anchor".into(),
            base_anchors: "A=top:200:700".into(),
            mark_anchors: r"\u{0301}=top:100:0".into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &marked)?;
        assert!(found.issues.is_empty());
        assert_eq!(found.component_error, None);
        for (width_axis, slant_axis) in [(true, false), (false, true), (true, true)] {
            let switched = Features { width_axis, slant_axis, ..marked.clone() };
            let found = audit(&doc, false, &switched)?;
            assert!(found.issues.is_empty());
            assert_eq!(found.component_error.as_deref(), Some("Turn off the width and slant axes to position combining marks."));
        }
        let wide = crate::font_opentype::GlyphMetrics { advance: 300, left_bearing: 0 };
        let found = audit(&doc, false, &Features { glyph_metrics: [('\u{301}', wide)].into(), ..marked })?;
        assert!(messages(&found, '\u{301}').contains(&"Use an advance of 0 for a positioned combining mark."), "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_checks_weight_anchors_as_export_does() -> crate::Result<()> {
        // Export rejects a weight master whose anchor moves vertically.
        let doc = glyph_doc(
            &["A", "B", "U+0301"],
            vec![
                polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]),
                polygon(&[(740., 100.), (940., 100.), (940., 300.), (740., 300.)]),
                polygon(&[(1380., 100.), (1580., 100.), (1580., 300.), (1380., 300.)]),
            ],
        )?;
        let anchored = |heavy: &str| Features {
            weight_masters: "A=B".into(),
            base_anchors: format!("A=top:200:700,B=top:200:{heavy}"),
            mark_anchors: r"\u{0301}=top:100:0".into(),
            ..Default::default()
        };
        assert!(audit(&doc, false, &anchored("700"))?.issues.is_empty());
        let found = audit(&doc, false, &anchored("800"))?;
        let a: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'A').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert_eq!(a, [("Use matching anchors on the glyph and its weight master.", "A=B")], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_checks_the_bearing_mode_as_export_does() -> crate::Result<()> {
        // With point bearings, export asks for drawn weight masters of a glyph with custom metrics; without them it does not.
        let doc = doc_with_squares()?;
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features =
            Features { components: "C=B".into(), weight_masters: "A=C".into(), glyph_metrics: [('A', metrics)].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        let drawn = "Draw the weight masters of a glyph with custom metrics instead of composing them.";
        assert!(found.issues.iter().any(|issue| issue.message == drawn), "{:?}", found.issues);
        let cff = Features { true_type_bearings: Some(false), ..features };
        let found = audit(&doc, false, &cff)?;
        assert!(!found.issues.iter().any(|issue| issue.message == drawn), "{:?}", found.issues);

        let mut session = crate::Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 1000}))?;
        session.edit("Draw audit example", move |current, _| {
            *current = doc;
            Ok(())
        })?;
        let params = json!({"features": {"trueTypeBearings": "no"}});
        assert!(session.execute("document.auditFontOutlines", &params).is_err());
        let params = json!({"features": {"trueTypeBearings": false}});
        session.execute("document.auditFontOutlines", &params)?;
        Ok(())
    }

    #[test]
    fn audit_reads_the_glyph_an_error_names() {
        assert_eq!(error_glyph("Use matching anchors on the glyph and its weight master.\nA=B"), Some('A'));
        assert_eq!(error_glyph("Use one mapped glyph character.\n\\u{0301}"), Some('\u{301}'));
        assert_eq!(error_glyph("Use at most 32,000 outline elements per composed glyph."), None);
    }

    fn doc_with_squares() -> crate::Result<Document> {
        let a = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let b = polygon(&[(740., 100.), (940., 100.), (940., 300.), (740., 300.)]);
        glyph_doc(&["A", "B", "C"], vec![a, b])
    }

    #[test]
    fn audit_uses_the_contours_export_chooses_for_a_weight_family() -> crate::Result<()> {
        // A square drawn twice in one path combines into one contour, which matches the heavy square.
        let mut overlapping = BezPath::new();
        for _ in 0..2 {
            overlapping.move_to((100., 100.));
            overlapping.line_to((300., 100.));
            overlapping.line_to((300., 300.));
            overlapping.line_to((100., 300.));
            overlapping.close_path();
        }
        let heavy = polygon(&[(720., 80.), (1000., 80.), (1000., 320.), (720., 320.)]);
        let doc = glyph_doc(&["A", "B"], vec![PathData::from_bezpath(&overlapping), heavy])?;
        let features = Features { weight_masters: "A=B".into(), ..Default::default() };
        assert!(audit(&doc, true, &features)?.issues.is_empty());
        // Custom metrics do not change the contours of the family: the combined fills match, and export uses those.
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let custom = Features { glyph_metrics: [('A', metrics)].into(), ..features.clone() };
        for (auto_space, features) in [(true, &custom), (false, &custom), (false, &features)] {
            let found = audit(&doc, auto_space, features)?;
            assert_eq!(export_error(&doc, auto_space, features), None);
            assert!(found.issues.is_empty(), "{:?}", found.issues);
        }
        Ok(())
    }

    /// The error of a TrueType export of the same drawing with the same settings.
    fn export_error(doc: &Document, auto_space: bool, features: &Features) -> Option<String> {
        crate::font_export::collect_with_metrics(doc, "", 800, auto_space, 50, features, "ttf")
            .and_then(|mut letters| {
                features.apply(&mut letters)?;
                crate::font_export::export(&letters, "Audit", "", "ttf")
            })
            .err()
    }

    #[test]
    fn audit_keeps_the_source_origin_of_a_base_glyph_as_export_does() -> crate::Result<()> {
        // Fitted to the margin the outline rounds to 200 units wide; drawn at its source origin it is 199 units wide.
        let paths = vec![shapes::rectangle(Rect::new(0.6, 100., 200.2, 300.)), shapes::rectangle(Rect::new(640.6, 100., 840.2, 300.))];
        let doc = glyph_doc(&["A", "B"], paths)?;
        let at = |left_bearing| Features {
            weight_masters: "A=B".into(),
            glyph_metrics: [('A', crate::font_opentype::GlyphMetrics { advance: 16000, left_bearing })].into(),
            ..Default::default()
        };
        assert_eq!(export_error(&doc, true, &at(15801)), None);
        let found = audit(&doc, true, &at(15801))?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);
        assert!(export_error(&doc, true, &at(15802)).is_some());
        let found = audit(&doc, true, &at(15802))?;
        assert_eq!(messages(&found, 'A'), ["Keep outlines within 16,000 units of the origin."], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_compares_an_intermediate_master_when_the_heavy_master_has_no_advance() -> crate::Result<()> {
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![square(0.), square(640.), polygon(&[(1380., 100.), (1580., 100.), (1580., 300.)])])?;
        let zero = crate::font_opentype::GlyphMetrics { advance: 0, left_bearing: 100 };
        let features = Features {
            weight_masters: "A=B".into(),
            intermediate_masters: [(600, "A=C".to_string())].into(),
            glyph_metrics: [('B', zero)].into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &features)?;
        let a: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'A').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert!(a.contains(&(SPACING_MASTER, "A=B")), "{a:?}");
        assert!(a.iter().any(|(message, detail)| message.contains("contour counts") && *detail == "A=C"), "{a:?}");
        assert_eq!(a.len(), 2, "{a:?}");
        Ok(())
    }

    #[test]
    fn audit_starts_auto_spaced_glyphs_with_exports_advance() -> crate::Result<()> {
        let mut doc = glyph_doc(&["A", "B"], vec![polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)])])?;
        // This width rounds to an advance of 0, which export does not read with Auto Space on.
        doc.artboards[1].rect.x1 = doc.artboards[1].rect.x0 + 0.3;
        let features = Features { weight_masters: "A=B".into(), ..Default::default() };
        let found = audit(&doc, true, &features)?;
        assert_eq!(messages(&found, 'B'), [NO_OUTLINE]);
        assert_eq!(messages(&found, 'A'), [MASTER_SKIPPED], "{:?}", found.issues);
        // With Auto Space off the artboard is the problem, and the glyph that uses it is not blamed for the advance.
        let found = audit(&doc, false, &features)?;
        assert_eq!(messages(&found, 'B'), [INVALID_SIZE]);
        assert_eq!(messages(&found, 'A'), [MASTER_SKIPPED], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_names_the_failed_component_on_the_glyphs_that_use_it() -> crate::Result<()> {
        // C is drawn and composed, so its recipe fails, and D and E fail only because they use it.
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "C", "D", "E"], vec![square(0.), square(640.)])?;
        let issue = |found: &OutlineAudit, ch| {
            found.issues.iter().filter(|issue| issue.character == ch).map(|issue| (issue.message.clone(), issue.detail.clone())).collect::<Vec<_>>()
        };
        let components = |text: &str| Features { components: text.into(), ..Default::default() };
        let found = audit(&doc, false, &components("C=A,D=C,E=D"))?;
        assert_eq!(messages(&found, 'C'), ["Remove drawn outlines from the artboard that uses components."]);
        for ch in ['D', 'E'] {
            assert_eq!(issue(&found, ch), [(COMPONENT_FAILED.to_string(), "C".to_string())], "{:?}", found.issues);
        }

        // Each recipe of a cycle fails on its own.
        let doc = glyph_doc(&["A", "C", "D"], vec![square(0.)])?;
        let found = audit(&doc, false, &components("C=D,D=C"))?;
        for ch in ['C', 'D'] {
            assert_eq!(messages(&found, ch), ["Use at most eight levels of glyph components without cycles."], "{:?}", found.issues);
        }
        Ok(())
    }

    #[test]
    fn audit_reports_metrics_on_a_composed_glyph_with_invalid_weight_rules() -> crate::Result<()> {
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features =
            Features { components: "C=A".into(), weight_masters: "A=Z".into(), glyph_metrics: [('C', metrics)].into(), ..Default::default() };
        let found = audit(&doc_with_squares()?, false, &features)?;
        assert!(found.weight_error.is_some());
        assert_eq!(messages(&found, 'C'), ["Set glyph metrics on the first component instead of the composed glyph."], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_reports_a_composed_master_beside_metrics_on_another_composed_glyph() -> crate::Result<()> {
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "B", "C", "D"], vec![square(0.), square(640.)])?;
        let metrics = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 50 };
        let features = Features {
            components: "C=A,D=B".into(),
            weight_masters: "A=D".into(),
            glyph_metrics: [('A', metrics), ('C', metrics)].into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &features)?;
        assert!(messages(&found, 'C').contains(&"Set glyph metrics on the first component instead of the composed glyph."), "{:?}", found.issues);
        let drawn = "Draw the weight masters of a glyph with custom metrics instead of composing them.";
        assert_eq!(messages(&found, 'D'), [drawn], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_chooses_contours_without_a_master_that_has_no_advance() -> crate::Result<()> {
        // A draws its square twice, so it matches C only after combining, and B matches neither.
        let mut twice = BezPath::new();
        for _ in 0..2 {
            twice.move_to((100., 100.));
            twice.line_to((300., 100.));
            twice.line_to((300., 300.));
            twice.line_to((100., 300.));
            twice.close_path();
        }
        let heavy = polygon(&[(740., 100.), (940., 100.), (940., 300.)]);
        let middle = polygon(&[(1380., 100.), (1580., 100.), (1580., 300.), (1380., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![PathData::from_bezpath(&twice), heavy, middle])?;
        let zero = crate::font_opentype::GlyphMetrics { advance: 0, left_bearing: 100 };
        let features = Features {
            weight_masters: "A=B".into(),
            intermediate_masters: [(600, "A=C".to_string())].into(),
            glyph_metrics: [('B', zero)].into(),
            ..Default::default()
        };
        let found = audit(&doc, false, &features)?;
        let issues: Vec<_> = found.issues.iter().map(|issue| (issue.character, issue.message.as_str(), issue.detail.as_str())).collect();
        assert_eq!(issues, [('A', SPACING_MASTER, "A=B")]);
        // Export agrees once the rule with that master is gone.
        let remaining = Features { weight_masters: "A=C".into(), intermediate_masters: Default::default(), ..features };
        assert_eq!(export_error(&doc, false, &remaining), None);
        Ok(())
    }

    #[test]
    fn audit_keeps_the_weight_family_of_a_positioned_mark() -> crate::Result<()> {
        // Export gives an attached mark an advance of 0, so its weight master can have one as well.
        let mut twice = BezPath::new();
        for _ in 0..2 {
            twice.move_to((740., 100.));
            twice.line_to((940., 100.));
            twice.line_to((940., 300.));
            twice.line_to((740., 300.));
            twice.close_path();
        }
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "U+0301", "U+0300"], vec![square(0.), PathData::from_bezpath(&twice), square(1280.)])?;
        let zero = crate::font_opentype::GlyphMetrics { advance: 0, left_bearing: 100 };
        let features = Features {
            weight_masters: "\u{301}=\u{300}".into(),
            base_anchors: "A=top:200:700".into(),
            mark_anchors: r"\u{0301}=top:100:0,\u{0300}=top:100:0".into(),
            glyph_metrics: [('\u{300}', zero)].into(),
            ..Default::default()
        };
        assert_eq!(export_error(&doc, false, &features), None);
        let found = audit(&doc, false, &features)?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_checks_anchors_at_the_custom_bearing() -> crate::Result<()> {
        // Auto Space moves A about 18,000 units left, and the bearing moves it part of the way back.
        let mut doc = glyph_doc(&["A"], vec![shapes::rectangle(Rect::new(1800., 10., 1820., 30.))])?;
        doc.artboards[0].rect = Rect::new(0., 0., 1900., 100.);
        let at = |left_bearing| Features {
            base_anchors: "A=top:-16000:700".into(),
            glyph_metrics: [('A', crate::font_opentype::GlyphMetrics { advance: 600, left_bearing })].into(),
            ..Default::default()
        };
        assert_eq!(export_error(&doc, true, &at(2000)), None);
        let found = audit(&doc, true, &at(2000))?;
        assert_eq!((found.issues, found.component_error), (Vec::new(), None));
        // At this bearing the anchor stays past the range, in export as well.
        let error = export_error(&doc, true, &at(50));
        assert!(error.is_some());
        assert_eq!(audit(&doc, true, &at(50))?.component_error, error);
        Ok(())
    }

    #[test]
    fn audit_checks_a_custom_bearing_whatever_other_glyphs_report() -> crate::Result<()> {
        let mut open = BezPath::new();
        open.move_to((1380., 100.));
        open.line_to((1580., 100.));
        open.line_to((1580., 300.));
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![square(0.), square(640.), PathData::from_bezpath(&open)])?;
        let far = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 15900 };
        let limit = "Keep outlines within 16,000 units of the origin.";
        // C is a weight master of A as well, so A is placed with its usable master.
        for (weights, middle) in [("", None), ("A=B", Some((600, "A=C".to_string()))), ("B=Z", None)] {
            let features = Features {
                weight_masters: weights.into(),
                intermediate_masters: middle.into_iter().collect(),
                glyph_metrics: [('A', far)].into(),
                ..Default::default()
            };
            let found = audit(&doc, false, &features)?;
            assert!(messages(&found, 'A').contains(&limit), "{weights}: {:?}", found.issues);
            assert_eq!(messages(&found, 'C'), ["Close all paths on this artboard."], "{weights}");
        }
        Ok(())
    }

    #[test]
    fn audit_fits_only_the_origin_of_auto_spaced_glyphs_with_custom_metrics() -> crate::Result<()> {
        // 15,100.4 units of ink and two 500-unit margins do not fit an automatic advance, but fit a custom one.
        let mut doc = glyph_doc(&["A"], vec![shapes::rectangle(Rect::new(100., 0., 15200.4, 200.))])?;
        doc.artboards[0].rect = Rect::new(0., 0., 16000., 1000.);
        let spaced = outline_audit(&doc, "", 800, true, 500, &Features::default()).map_err(|error| bad("audit", error))?;
        assert_eq!(messages(&spaced, 'A'), ["Use a nonempty outline and margins that fit a 16,000-unit advance."]);
        let metrics = crate::font_opentype::GlyphMetrics { advance: 15800, left_bearing: 900 };
        let custom = Features { glyph_metrics: [('A', metrics)].into(), ..Default::default() };
        let found = outline_audit(&doc, "", 800, true, 500, &custom).map_err(|error| bad("audit", error))?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_checks_outlines_at_their_custom_bearing() -> crate::Result<()> {
        let doc = doc_with_squares()?;
        let near = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 15800 };
        let placed = audit(&doc, false, &Features { glyph_metrics: [('A', near)].into(), ..Default::default() })?;
        assert!(messages(&placed, 'A').is_empty(), "{:?}", placed.issues);
        // The 200-unit square reaches 16,100 units at this bearing.
        let far = crate::font_opentype::GlyphMetrics { advance: 600, left_bearing: 15900 };
        let found = audit(&doc, false, &Features { glyph_metrics: [('A', far)].into(), ..Default::default() })?;
        assert_eq!(messages(&found, 'A'), ["Keep outlines within 16,000 units of the origin."], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_reports_a_master_without_an_advance_on_its_glyph_and_compares_the_others() -> crate::Result<()> {
        let square = |x: f64| polygon(&[(x + 100., 100.), (x + 300., 100.), (x + 300., 300.), (x + 100., 300.)]);
        let triangle = polygon(&[(2020., 100.), (2220., 100.), (2220., 300.)]);
        let doc = glyph_doc(&["A", "B", "C", "D"], vec![square(0.), square(640.), square(1280.), triangle])?;
        let zero = crate::font_opentype::GlyphMetrics { advance: 0, left_bearing: 100 };
        let features = Features { weight_masters: "A=B,C=D".into(), glyph_metrics: [('B', zero)].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert_eq!(found.weight_error, None);
        let issues: Vec<_> = found.issues.iter().map(|issue| (issue.character, issue.message.as_str(), issue.detail.as_str())).collect();
        assert!(issues.contains(&('A', SPACING_MASTER, "A=B")), "{issues:?}");
        assert!(issues.iter().any(|&(ch, message, detail)| ch == 'C' && message.contains("contour counts") && detail == "C=D"), "{issues:?}");
        Ok(())
    }

    #[test]
    fn audit_compares_usable_intermediate_masters_when_the_heavy_master_has_an_issue() -> crate::Result<()> {
        let regular = polygon(&[(100., 100.), (300., 100.), (300., 300.), (100., 300.)]);
        let mut open = BezPath::new();
        open.move_to((720., 80.));
        open.line_to((960., 80.));
        open.line_to((960., 320.));
        let middle = polygon(&[(1380., 100.), (1500., 100.), (1500., 300.)]);
        let doc = glyph_doc(&["A", "B", "C"], vec![regular, PathData::from_bezpath(&open), middle])?;
        let features = Features { weight_masters: "A=B".into(), intermediate_masters: [(600, "A=C".to_string())].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        let a: Vec<_> =
            found.issues.iter().filter(|issue| issue.character == 'A').map(|issue| (issue.message.as_str(), issue.detail.as_str())).collect();
        assert!(a.contains(&(MASTER_SKIPPED, "A=B")), "{a:?}");
        assert!(a.iter().any(|(message, detail)| message.contains("contour counts") && *detail == "A=C"), "{a:?}");
        Ok(())
    }

    #[test]
    fn audit_keeps_the_source_origin_when_only_it_fits_at_the_custom_bearing() -> crate::Result<()> {
        // Fitted to the margin the outline rounds to 200 units wide; drawn at its source origin it is 199 units wide.
        let doc = glyph_doc(&["A"], vec![shapes::rectangle(Rect::new(0.6, 100., 200.2, 300.))])?;
        let at = |left_bearing| Features {
            glyph_metrics: [('A', crate::font_opentype::GlyphMetrics { advance: 16000, left_bearing })].into(),
            ..Default::default()
        };
        let found = audit(&doc, true, &at(15801))?;
        assert!(found.issues.is_empty(), "{:?}", found.issues);
        let found = audit(&doc, true, &at(15802))?;
        assert_eq!(messages(&found, 'A'), ["Keep outlines within 16,000 units of the origin."], "{:?}", found.issues);
        Ok(())
    }

    #[test]
    fn audit_reports_a_bearing_past_the_limits_on_the_weight_master_that_has_it() -> crate::Result<()> {
        let doc = doc_with_squares()?;
        let metric = |left_bearing| crate::font_opentype::GlyphMetrics { advance: 600, left_bearing };
        let features =
            Features { weight_masters: "A=B".into(), glyph_metrics: [('A', metric(50)), ('B', metric(15900))].into(), ..Default::default() };
        let found = audit(&doc, false, &features)?;
        assert_eq!(messages(&found, 'A'), Vec::<&str>::new(), "{:?}", found.issues);
        assert_eq!(messages(&found, 'B'), ["Keep outlines within 16,000 units of the origin."], "{:?}", found.issues);
        Ok(())
    }
}
