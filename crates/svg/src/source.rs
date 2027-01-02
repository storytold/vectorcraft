//! Map edits of a live SVG projection back to the native nodes that produced it.

use std::collections::{BTreeMap, HashMap, HashSet};

use craft_geom::{BezPath, PathData, Point};
use craft_svg::path_data::parse_path_with_quads;
use craft_svg::prefix_path::parse_path_data_bounded;
use craft_svg::tree::usvg::roxmltree::{Document, Node, ParsingOptions};
use serde::{Deserialize, Serialize};
use vectorcraft_doc::{Document as NativeDocument, MAX_COORD, NodeId, SvgSourceId};

pub use crate::export::source_path_data;
use crate::export::{object_id_name, sanitize_id};
use crate::{ExportOptions, ImageMode};

pub const MAX_BYTES: usize = 1024 * 1024;
pub const DECIMALS: u8 = 7;
const KEY: &str = "data-vc-source-node";
pub(crate) const PATH_KEY: &str = "data-vc-source-path";
/// The object whose opacity a filter's group shows, for an object with effects written as filters.
pub(crate) const OPACITY_KEY: &str = "data-vc-source-opacity";
pub(crate) const MAX_CLASSES: usize = 128;
const MAX_CLASS_BYTES: usize = 256;
const MAX_PATH_ELEMENTS: usize = 60_000;

pub struct SourceEdit {
    pub node: NodeId,
    pub id: Option<String>,
    pub class: Option<Vec<String>>,
    pub path: Option<SourcePathEdit>,
    pub opacity: Option<SourceOpacityEdit>,
}

pub struct SourceChanges {
    pub edits: Vec<SourceEdit>,
    /// The projected nodes and their IDs, including nodes without an ID, after an ID change.
    pub ids: Option<HashMap<NodeId, Option<String>>>,
    pub patches: Vec<SourcePatch>,
}

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum SourceAttribute {
    Id,
    Class,
    D,
    Opacity,
}

impl SourceAttribute {
    fn name(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Class => "class",
            Self::D => "d",
            Self::Opacity => "opacity",
        }
    }

    fn owner(self, element: Node<'_, '_>, filtered: &HashSet<NodeId>) -> Option<NodeId> {
        match self {
            Self::Id | Self::Class => key(element),
            Self::Opacity => opacity_owner(element, filtered),
            Self::D if element.tag_name().name() == "path" => key(element).or_else(|| path_owner(element)),
            Self::D => None,
        }
    }

    fn same_projected_value(self, first: Option<&str>, second: Option<&str>) -> bool {
        match self {
            Self::Id => first.unwrap_or_default() == second.unwrap_or_default(),
            Self::Class => first.unwrap_or_default().split_ascii_whitespace().eq(second.unwrap_or_default().split_ascii_whitespace()),
            Self::D => first == second,
            Self::Opacity => parse_opacity(first)
                .ok()
                .zip(parse_opacity(second).ok())
                .is_some_and(|(a, b)| crate::fmt_num(f64::from(a), 3) == crate::fmt_num(f64::from(b), 3)),
        }
    }
}

/// Attribute changes on a single projected object. Actions apply them to a fresh projection.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePatch {
    pub node: NodeId,
    attribute: SourceAttribute,
    before: Option<String>,
    after: Option<String>,
    #[serde(default, rename = "submittedPath", skip_serializing_if = "Option::is_none")]
    submitted_path: Option<String>,
}

impl SourcePatch {
    /// The object whose path geometry this patch records.
    pub fn path_target(&self) -> Option<NodeId> {
        (self.attribute == SourceAttribute::D).then_some(self.node)
    }

    /// The object whose native opacity this patch records.
    pub fn opacity_target(&self) -> Option<NodeId> {
        (self.attribute == SourceAttribute::Opacity).then_some(self.node)
    }

    /// The exact native value, independent of the precision of the SVG projection.
    pub fn matches_committed_opacity(&self, actual: Option<f32>) -> bool {
        self.opacity_target().is_none() || parse_opacity(self.after.as_deref()).is_ok_and(|expected| actual == Some(expected))
    }

    fn committed_path(&self, doc: &NativeDocument) -> Option<String> {
        let path = doc.node(self.path_target()?)?.path_data()?;
        Some(crate::export::source_path_data(path))
    }

    /// Check that a recorded path still has its committed geometry at SVG Source precision.
    pub fn matches_committed_path(&self, doc: &NativeDocument) -> bool {
        self.path_target().is_none() || self.committed_path(doc).is_some_and(|path| Some(path) == self.after)
    }

    /// Use the native geometry after the engine's edit processing, including pixel alignment.
    pub fn capture_committed_path(&mut self, doc: &NativeDocument) {
        if let Some(path) = self.committed_path(doc) {
            self.after = Some(path);
            if self.submitted_path == self.after {
                self.submitted_path = None;
            }
        }
    }
}

/// The live editor's SVG along with the writer's reserved object IDs, including hidden art.
pub struct Projection {
    pub source: String,
    pub assigned_ids: HashMap<NodeId, String>,
}

/// The SVG Source of `doc`, whatever its size.
pub fn project(doc: &NativeDocument) -> Projection {
    projection(doc, None).0
}

/// The SVG Source of `doc` when it has at most `limit` bytes. Past them no further object is written,
/// and the answer is an error with the bytes written by then.
pub fn project_within(doc: &NativeDocument, limit: usize) -> Result<Projection, usize> {
    let (projection, stopped) = projection(doc, Some(limit));
    let written = projection.source.len();
    if stopped || written > limit { Err(written) } else { Ok(projection) }
}

/// The SVG Source of `doc`, and whether objects were left out of it because it passed `limit` bytes.
fn projection(doc: &NativeDocument, limit: Option<usize>) -> (Projection, bool) {
    let opts = ExportOptions { artboard: None, editor_markers: true, decimals: DECIMALS, images: ImageMode::Link, ..Default::default() };
    crate::export::source_projection(doc, &opts, limit)
}

pub struct SourcePathEdit {
    pub path: PathData,
    original: String,
}

pub struct SourceOpacityEdit {
    pub value: f32,
    original: Option<String>,
}

impl SourceOpacityEdit {
    /// The element that holds the object's opacity must show the native value.
    pub fn matches_native(&self, opacity: f32) -> bool {
        opacity_attribute(opacity) == self.original
    }
}

fn opacity_attribute(opacity: f32) -> Option<String> {
    (opacity < 1.0).then(|| crate::fmt_num(f64::from(opacity), 3))
}

fn parse_opacity(value: Option<&str>) -> Result<f32, String> {
    let Some(value) = value.map(str::trim) else { return Ok(1.0) };
    let (number, divisor) = value.strip_suffix('%').map_or((value, 1.0), |percent| (percent, 100.0));
    number
        .parse::<f64>()
        .ok()
        .map(|number| number / divisor)
        .filter(|value| (0.0..=1.0).contains(value))
        .map(|value| value as f32)
        .ok_or_else(|| "Enter an opacity from 0 to 1 or from 0% to 100%".into())
}

/// Every edited opacity must still be represented by one marked element after native editing.
pub fn check_opacity_projection(source: &str, patches: &[SourcePatch]) -> Result<(), String> {
    let mut expected: HashMap<_, _> = patches.iter().filter_map(|patch| patch.opacity_target().map(|id| (id, patch))).collect();
    if expected.is_empty() {
        return Ok(());
    }
    let document = parse(source)?;
    let filtered = filtered_objects(&document);
    let mut seen = HashSet::new();
    for element in document.descendants().filter(|node| node.is_element()) {
        let Some(id) = opacity_owner(element, &filtered) else { continue };
        if seen.contains(&id) {
            return Err("An opacity edit no longer identifies one SVG object".into());
        }
        if let Some(patch) = expected.remove(&id) {
            let value = opacity_attribute(parse_opacity(patch.after.as_deref())?);
            if value.as_deref() != element.attribute("opacity") {
                return Err("An edited object does not show its native opacity in SVG Source".into());
            }
            seen.insert(id);
        }
    }
    if !expected.is_empty() {
        return Err("An edited opacity no longer has an SVG object".into());
    }
    Ok(())
}

impl SourcePathEdit {
    /// SVG projection may write the result of an effect instead of the native path's points.
    pub fn matches_native(&self, path: &PathData) -> bool {
        self.original == crate::export::source_path_data(path)
    }
}

fn parse(text: &str) -> Result<Document<'_>, String> {
    if text.len() > MAX_BYTES {
        return Err("SVG Source is limited to 1 MiB".into());
    }
    parse_xml(text)
}

fn parse_xml(text: &str) -> Result<Document<'_>, String> {
    let options = ParsingOptions { allow_dtd: false, nodes_limit: 60_000, ..Default::default() };
    let xml = Document::parse_with_options(text, options).map_err(|e| e.to_string())?;
    let name = xml.root_element().tag_name();
    if name.name() != "svg" || name.namespace() != Some("http://www.w3.org/2000/svg") {
        return Err("Expected an SVG document".into());
    }
    Ok(xml)
}

fn key(node: Node<'_, '_>) -> Option<NodeId> {
    node.attribute(KEY)?.parse().ok().map(NodeId)
}

fn opacity_key(node: Node<'_, '_>) -> Option<NodeId> {
    node.attribute(OPACITY_KEY)?.parse().ok().map(NodeId)
}

/// The objects whose opacity is on the group of a filter around them.
fn filtered_objects(document: &Document<'_>) -> HashSet<NodeId> {
    document.descendants().filter_map(opacity_key).collect()
}

/// The object whose opacity `node` shows: its filter's group for one of the `filtered` objects
/// ([`filtered_objects`]), else the element that identifies the object.
fn opacity_owner(node: Node<'_, '_>, filtered: &HashSet<NodeId>) -> Option<NodeId> {
    opacity_key(node).or_else(|| key(node).filter(|id| !filtered.contains(id)))
}

fn path_owner(node: Node<'_, '_>) -> Option<NodeId> {
    if node.tag_name().name() != "path" || node.attribute(PATH_KEY) != Some("true") || node.attribute(KEY).is_some() {
        return None;
    }
    node.ancestors().find_map(key)
}

fn payload_text(node: Node<'_, '_>, include_space: bool) -> Vec<(usize, String)> {
    let mut runs: Vec<(usize, String)> = Vec::new();
    let mut position = 0;
    let mut continues_run = false;
    for child in node.children() {
        if child.is_element() {
            position += 1;
            continues_run = false;
        } else if child.is_pi() {
            continues_run = false;
        } else if child.is_text()
            && let Some(text) = child.text()
        {
            if let Some((_, run)) = runs.last_mut().filter(|_| continues_run) {
                run.push_str(text);
            } else {
                runs.push((position, text.to_owned()));
            }
            continues_run = true;
        }
    }
    runs.retain(|(_, text)| include_space || !text.trim().is_empty());
    runs
}

fn other_attrs<'a, 'input>(node: Node<'a, 'input>, identity: bool, path: bool, opacity: bool) -> BTreeMap<(Option<&'a str>, &'a str), &'a str> {
    node.attributes()
        .filter(|a| {
            a.namespace().is_some()
                || !(identity && matches!(a.name(), "id" | "class") || path && a.name() == "d" || opacity && a.name() == "opacity")
        })
        .map(|a| ((a.namespace(), a.name()), a.value()))
        .collect()
}

pub(crate) fn valid_id(value: &str) -> bool {
    if value.len() > 256 {
        return false;
    }
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

pub(crate) fn valid_class_token(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(|ch| ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}'))
}

fn point_in_range(point: Point) -> bool {
    point.x.abs() <= MAX_COORD && point.y.abs() <= MAX_COORD
}

fn parse_path(data: &str, remaining: &mut usize) -> Result<BezPath, String> {
    // The bounded reader accepts a valid prefix. Validate the complete input first.
    parse_path_with_quads(data).map_err(|error| format!("Invalid SVG path: {error}"))?;
    let (path, exceeded) = parse_path_data_bounded(data, *remaining);
    if exceeded {
        return Err("SVG Source can apply up to 60,000 path elements in one edit".into());
    }
    *remaining -= path.elements().len();
    Ok(path)
}

/// A command letter or a number in path data. A number holds its exact decimal value: the sign, the
/// significant digits (split at the decimal point) and the power of ten.
#[derive(Clone, Copy)]
enum PathToken<'a> {
    Command(char),
    Number { negative: bool, whole: &'a str, fraction: &'a str, power: i64 },
}

impl PartialEq for PathToken<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Command(a), Self::Command(b)) => a == b,
            (Self::Number { negative, whole, fraction, power }, Self::Number { negative: n, whole: w, fraction: f, power: p }) => {
                negative == n && power == p && whole.bytes().chain(fraction.bytes()).eq(w.bytes().chain(f.bytes()))
            }
            _ => false,
        }
    }
}

/// A decimal number's exact value, so `10`, `10.0` and `1e1` give the same result while `10` and
/// `10.0000000000000001` do not. Returns `None` for text that is not a number.
fn decimal_token(text: &str) -> Option<PathToken<'_>> {
    let (negative, rest) = match text.as_bytes().first()? {
        b'-' => (true, text.get(1..)?),
        b'+' => (false, text.get(1..)?),
        _ => (false, text),
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(index) => (rest.get(..index)?, Some(rest.get(index + 1..)?)),
        None => (rest, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let exponent_digits = exponent.map(|exponent| exponent.strip_prefix(['+', '-']).unwrap_or(exponent));
    if (whole.is_empty() && fraction.is_empty())
        || !digits(whole)
        || !digits(fraction)
        || exponent_digits.is_some_and(|exponent| exponent.is_empty() || !digits(exponent))
    {
        return None;
    }
    // Leading zeros come off the whole digits first, then the fraction; trailing zeros the other way round.
    let whole_start = whole.trim_start_matches('0');
    let fraction_start = if whole_start.is_empty() { fraction.trim_start_matches('0') } else { fraction };
    let fraction_end = fraction_start.trim_end_matches('0');
    let whole_end = if fraction_end.is_empty() { whole_start.trim_end_matches('0') } else { whole_start };
    if whole_end.is_empty() && fraction_end.is_empty() {
        // Zero, whatever its sign or exponent.
        return Some(PathToken::Number { negative: false, whole: "", fraction: "", power: 0 });
    }
    let trailing_zeros = (fraction_start.len() - fraction_end.len()) + (whole_start.len() - whole_end.len());
    let exponent = exponent.map_or(Some(0), |exponent| exponent.parse::<i64>().ok())?;
    let power = exponent.checked_sub(i64::try_from(fraction.len()).ok()?)?.checked_add(i64::try_from(trailing_zeros).ok()?)?;
    Some(PathToken::Number { negative, whole: whole_end, fraction: fraction_end, power })
}

/// Path data's commands and numbers in order. Text this reader does not take apart yields `None` once, and
/// the tokens stop there. Whitespace, separators and the spelling of a number do not appear in the result.
/// A comma must stand alone between two numbers.
struct PathTokens<'a> {
    data: &'a str,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    after_number: bool,
    comma: bool,
    done: bool,
}

impl<'a> PathTokens<'a> {
    fn new(data: &'a str) -> Self {
        Self { data, chars: data.char_indices().peekable(), after_number: false, comma: false, done: false }
    }

    fn token(&mut self) -> Option<Option<PathToken<'a>>> {
        while let Some(&(start, ch)) = self.chars.peek() {
            if ch.is_ascii_whitespace() {
                self.chars.next();
            } else if ch == ',' {
                if self.comma || !self.after_number {
                    return Some(None);
                }
                self.comma = true;
                self.chars.next();
            } else if ch.is_ascii_alphabetic() && !matches!(ch, 'e' | 'E') {
                if self.comma {
                    return Some(None);
                }
                self.chars.next();
                self.after_number = false;
                return Some(Some(PathToken::Command(ch)));
            } else {
                self.comma = false;
                let mut end = start;
                let mut previous = None;
                let mut seen_point = false;
                let mut seen_exponent = false;
                while let Some(&(index, ch)) = self.chars.peek() {
                    let sign = matches!(ch, '+' | '-') && (index == start || matches!(previous, Some('e' | 'E')));
                    let point = ch == '.' && !seen_point && !seen_exponent;
                    let exponent = matches!(ch, 'e' | 'E') && !seen_exponent && index != start;
                    if !(ch.is_ascii_digit() || sign || point || exponent) {
                        break;
                    }
                    seen_point |= point;
                    seen_exponent |= exponent;
                    previous = Some(ch);
                    end = index + ch.len_utf8();
                    self.chars.next();
                }
                self.after_number = true;
                return Some(self.data.get(start..end).and_then(decimal_token));
            }
        }
        self.comma.then_some(None)
    }
}

impl<'a> Iterator for PathTokens<'a> {
    type Item = Option<PathToken<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let token = self.token();
        self.done = !matches!(token, Some(Some(_)));
        token
    }
}

/// Whether a draft's path data differs from the projection only in whitespace, separators or number spelling.
/// Any other change, including a coordinate past SVG Source's precision or a rewrite into other commands, is an edit.
/// The comparison stops at the first difference.
fn only_formatting_changed(projected: &str, draft: &str) -> bool {
    let mut draft = PathTokens::new(draft);
    for projected in PathTokens::new(projected) {
        match (projected, draft.next()) {
            (Some(a), Some(Some(b))) if a == b => {}
            _ => return false,
        }
    }
    draft.next().is_none()
}

/// An edit may change the ID, CSS class list and path data of an existing object. Structure and
/// other attributes must match the projection, so an unsupported edit cannot silently lose native art.
pub fn changes(original: &str, draft: &str) -> Result<Vec<SourceEdit>, String> {
    Ok(changes_with_ids(original, draft)?.edits)
}

/// Validates changes and retains the draft's projected IDs after an intentional ID edit.
pub fn changes_with_ids(original: &str, draft: &str) -> Result<SourceChanges, String> {
    compare_draft(parse(original)?, parse(draft)?, draft)
}

/// Validate a replay using the bounds on its projection and recorded attributes.
pub fn replay_changes(source: &str, patches: &[SourcePatch]) -> Result<SourceChanges, String> {
    let draft = replay_draft(source, patches)?;
    // The reconstructed XML includes projection whitespace that the original draft could omit.
    compare_draft(parse(source)?, parse_xml(&draft)?, &draft)
}

fn compare_draft(old: Document<'_>, new: Document<'_>, draft: &str) -> Result<SourceChanges, String> {
    if draft.contains("<?xml-stylesheet") && new.descendants().any(|node| node.pi().is_some_and(|pi| pi.target == "xml-stylesheet")) {
        return Err("SVG Source cannot apply stylesheet processing instructions".into());
    }
    let mut keys = HashMap::new();
    let mut paths = HashMap::new();
    let mut opacities = HashMap::new();
    let filtered = filtered_objects(&old);
    for n in old.descendants().filter(|n| n.is_element()) {
        if let Some(key) = key(n) {
            *keys.entry(key).or_insert(0_u32) += 1;
        }
        if let Some(owner) = opacity_owner(n, &filtered) {
            *opacities.entry(owner).or_insert(0_u32) += 1;
        }
        if let Some(owner) = path_owner(n) {
            *paths.entry(owner).or_insert(0_u32) += 1;
        }
    }
    let mut all_ids = HashSet::new();
    let mut parents = HashMap::new();
    let mut after = new.descendants().filter(|n| n.is_element());
    let mut changes: Vec<SourceEdit> = Vec::new();
    let mut patches = Vec::new();
    let mut indices = HashMap::new();
    let mut remaining_path_elements = MAX_PATH_ELEMENTS;
    for a in old.descendants().filter(|n| n.is_element()) {
        let Some(b) = after.next() else { return Err("Adding or removing SVG elements is unavailable in SVG Source".into()) };
        let edit_key = key(a).filter(|id| keys.get(id) == Some(&1));
        let geometry_key = path_owner(a).filter(|id| keys.get(id) == Some(&1) && paths.get(id) == Some(&1));
        let path_key = edit_key.or(geometry_key);
        let opacity_key = opacity_owner(a, &filtered).filter(|id| opacities.get(id) == Some(&1));
        let parent = a.parent_element().and_then(|parent| parents.get(&parent.id())).copied();
        let include_space = parent.is_some_and(|(_, include_space)| include_space) || matches!(a.tag_name().name(), "text" | "tspan" | "textPath");
        if a.tag_name() != b.tag_name()
            || parent.map(|(id, _)| id) != b.parent_element().map(|parent| parent.id())
            || a.attribute(KEY) != b.attribute(KEY)
            || payload_text(a, include_space) != payload_text(b, include_space)
            || other_attrs(a, edit_key.is_some(), path_key.is_some(), opacity_key.is_some())
                != other_attrs(b, edit_key.is_some(), path_key.is_some(), opacity_key.is_some())
        {
            return Err("SVG Source can edit the ID, classes, opacity, and path data on existing objects".into());
        }
        parents.insert(a.id(), (b.id(), include_space));
        if let Some(id) = b.attribute("id").filter(|id| !id.is_empty())
            && !all_ids.insert(id)
        {
            return Err("SVG element IDs must be unique".into());
        }
        let Some(node) = path_key.or(opacity_key) else { continue };
        let different = |name| (a.attribute(name) != b.attribute(name)).then(|| b.attribute(name).unwrap_or_default());
        let id = edit_key.and_then(|_| different("id")).map(str::to_owned);
        if id.as_ref().is_some_and(|id| !id.is_empty() && !valid_id(id)) {
            return Err("Use an SVG ID beginning with a letter or underscore, with letters, numbers, periods, hyphens or underscores".into());
        }
        if id.as_ref().is_some_and(|id| id.starts_with(crate::import::MADE_UP_ID)) {
            return Err(format!("SVG IDs starting with {} are reserved for SVG import", crate::import::MADE_UP_ID));
        }
        // A repeated class counts once, as when a file is opened.
        let mut seen = HashSet::new();
        let class = edit_key
            .and_then(|_| different("class"))
            .map(|classes| classes.split_ascii_whitespace().filter(|class| seen.insert(*class)).map(str::to_owned).collect::<Vec<_>>());
        if class.as_ref().is_some_and(|classes| classes.len() > MAX_CLASSES || classes.iter().any(|c| c.len() > MAX_CLASS_BYTES)) {
            return Err(format!("SVG Source supports up to {MAX_CLASSES} classes per object, each up to {MAX_CLASS_BYTES} bytes"));
        }
        if class.as_ref().is_some_and(|classes| classes.iter().any(|class| !valid_class_token(class))) {
            return Err("SVG Source classes must use characters that SVG export can preserve".into());
        }
        let opacity = if opacity_key.is_some() && a.attribute("opacity") != b.attribute("opacity") {
            let original = parse_opacity(a.attribute("opacity"))?;
            let value = parse_opacity(b.attribute("opacity"))?;
            // A native opacity just below 1 may project as opacity="1". Removing its attribute
            // still restores full opacity, even when the projected number is already 1.
            (original != value || b.attribute("opacity").is_none())
                .then(|| SourceOpacityEdit { value, original: a.attribute("opacity").map(str::to_owned) })
        } else {
            None
        };
        let path = different("d")
            // A change of path formatting alone keeps the native path, which can hold more precision than the projection.
            .filter(|value| a.tag_name().name() != "path" || !only_formatting_changed(a.attribute("d").unwrap_or_default(), value))
            .map(|value| -> Result<SourcePathEdit, String> {
                let bezier = parse_path(value, &mut remaining_path_elements)?;
                let path = PathData::from_bezpath(&bezier);
                if a.tag_name().name() != "path" || path.is_empty() {
                    return Err("Enter a nonempty path description in the d attribute".into());
                }
                let valid = path
                    .subpaths
                    .iter()
                    .flat_map(|subpath| &subpath.anchors)
                    .all(|anchor| [anchor.p, anchor.h_in, anchor.h_out].into_iter().all(point_in_range));
                if !valid {
                    return Err("Path coordinates are outside VectorCraft's drawing range".into());
                }
                Ok(SourcePathEdit { path, original: a.attribute("d").unwrap_or_default().to_owned() })
            })
            .transpose()?;
        if id.is_some() || class.is_some() || path.is_some() || opacity.is_some() {
            let attribute_edits = [
                (SourceAttribute::Id, id.is_some()),
                (SourceAttribute::Class, class.is_some()),
                (SourceAttribute::D, path.is_some()),
                (SourceAttribute::Opacity, opacity.is_some()),
            ];
            for (attribute, changed) in attribute_edits {
                if changed {
                    let after = match attribute {
                        SourceAttribute::Id => id.as_ref().filter(|value| !value.is_empty()).cloned(),
                        SourceAttribute::Class => class.as_ref().filter(|classes| !classes.is_empty()).map(|classes| classes.join(" ")),
                        SourceAttribute::D => path.as_ref().map(|edit| crate::export::source_path_data(&edit.path)),
                        SourceAttribute::Opacity => opacity.as_ref().filter(|edit| edit.value != 1.0).map(|edit| edit.value.to_string()),
                    };
                    let submitted_path = if attribute == SourceAttribute::D { different("d").map(str::to_owned) } else { None };
                    patches.push(SourcePatch { node, attribute, before: a.attribute(attribute.name()).map(str::to_owned), after, submitted_path });
                }
            }
            let index = *indices.entry(node).or_insert(changes.len());
            if let Some(change) = changes.get_mut(index) {
                change.id = id.or(change.id.take());
                change.class = class.or(change.class.take());
                change.path = path.or(change.path.take());
                change.opacity = opacity.or(change.opacity.take());
            } else {
                changes.push(SourceEdit { node, id, class, path, opacity });
            }
        }
    }
    if after.next().is_some() {
        return Err("Adding or removing SVG elements is unavailable in SVG Source".into());
    }
    let ids = changes.iter().any(|edit| edit.id.is_some()).then(|| {
        new.descendants()
            .filter(|n| n.is_element())
            .filter_map(|n| {
                let node = key(n).filter(|id| keys.get(id) == Some(&1))?;
                let id = n.attribute("id").filter(|id| !id.is_empty()).map(str::to_owned);
                Some((node, id))
            })
            .collect()
    });
    Ok(SourceChanges { edits: changes, ids, patches })
}

/// Rebuild a draft from recorded attribute changes. Refuse missing, conflicting or ambiguous targets.
/// The normal source validator still checks the result before the native document is changed.
pub fn replay_draft(source: &str, patches: &[SourcePatch]) -> Result<String, String> {
    let bytes = patches.iter().flat_map(|patch| [patch.before.as_deref(), patch.after.as_deref()]).flatten().map(str::len).sum::<usize>();
    let submitted_bytes = patches.iter().filter_map(|patch| patch.submitted_path.as_deref()).map(str::len).sum::<usize>();
    if patches.len() > 60_000 || bytes > 2 * MAX_BYTES || submitted_bytes > MAX_BYTES {
        return Err("The recorded SVG Source edit is too large".into());
    }
    if patches.iter().any(|patch| patch.attribute != SourceAttribute::D && patch.submitted_path.is_some()) {
        return Err("Only SVG Source path edits can have submitted path data".into());
    }
    for patch in patches.iter().filter(|patch| patch.attribute == SourceAttribute::Opacity) {
        parse_opacity(patch.before.as_deref())?;
        parse_opacity(patch.after.as_deref())?;
    }
    let pending: HashMap<_, _> = patches.iter().map(|patch| ((patch.node, patch.attribute), patch)).collect();
    if pending.len() != patches.len() {
        return Err("The recorded SVG Source edit repeats a target attribute".into());
    }
    let document = parse(source)?;
    let filtered = filtered_objects(&document);
    let mut seen = HashSet::new();
    let mut replacements = Vec::new();
    for element in document.descendants().filter(|node| node.is_element()) {
        for attribute in [SourceAttribute::Id, SourceAttribute::Class, SourceAttribute::D, SourceAttribute::Opacity] {
            let Some(target) = attribute.owner(element, &filtered).map(|node| (node, attribute)) else { continue };
            let Some(patch) = pending.get(&target) else { continue };
            let name = attribute.name();
            if !seen.insert(target) {
                return Err("The recorded SVG Source target is ambiguous".into());
            }
            let current = element.attribute_node(name);
            let value = current.map(|attr| attr.value());
            let needs_submitted_path = patch.submitted_path.is_some() && patch.after == patch.before;
            let needs_submitted_opacity = attribute == SourceAttribute::Opacity
                && patch.before != patch.after
                && attribute.same_projected_value(patch.before.as_deref(), patch.after.as_deref());
            if attribute.same_projected_value(value, patch.after.as_deref()) && !needs_submitted_path && !needs_submitted_opacity {
                continue;
            }
            if !attribute.same_projected_value(value, patch.before.as_deref()) {
                return Err("A recorded SVG Source attribute has changed".into());
            }
            let range = match current {
                Some(attr) => attr.range(),
                None => {
                    let start = element.range().start;
                    let name_end =
                        source[start..].find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>')).ok_or("Missing SVG tag end")?;
                    let insertion = start + name_end;
                    insertion..insertion
                }
            };
            let replacement = patch.submitted_path.as_ref().or(patch.after.as_ref()).map_or_else(String::new, |value| {
                let space = if current.is_none() { " " } else { "" };
                format!("{space}{name}=\"{}\"", craft_xml::esc_attr(value))
            });
            replacements.push((range, replacement));
        }
    }
    if seen.len() != pending.len() {
        return Err("A recorded SVG Source object is missing".into());
    }
    replacements.sort_by_key(|(range, _)| (range.start, range.end));
    let mut draft = String::with_capacity(source.len());
    let mut last = 0;
    for (range, replacement) in replacements {
        draft.push_str(&source[last..range.start]);
        draft.push_str(&replacement);
        last = range.end;
    }
    draft.push_str(&source[last..]);
    Ok(draft)
}

/// Records the emitted IDs, preserving names still assigned outside the projection.
pub fn retain_ids(doc: &mut NativeDocument, ids: &HashMap<NodeId, Option<String>>, previous: &HashMap<NodeId, String>) -> Result<(), String> {
    let projected: HashSet<_> = ids.values().filter_map(Option::as_deref).collect();
    if let Some(id) = previous.iter().filter_map(|(node, id)| (!ids.contains_key(node) && projected.contains(id.as_str())).then_some(id)).min() {
        return Err(format!("SVG ID is already assigned to an object outside SVG Source: {id}"));
    }
    let changed_ids: HashSet<_> =
        ids.iter().filter_map(|(node, id)| previous.get(node).filter(|old| id.as_ref() != Some(*old)).map(String::as_str)).collect();
    let mut retained = Vec::with_capacity(previous.len());
    let mut breaks_link = false;
    doc.walk(|node| {
        if !breaks_link
            && !changed_ids.is_empty()
            && let Some(fragment) = node.url().and_then(|url| url.trim_ascii().strip_prefix('#'))
        {
            breaks_link =
                changed_ids.contains(fragment) || (fragment.contains('%') && changed_ids.contains(crate::import::percent_decoded(fragment).as_str()));
        }
        let Some(base) = object_id_name(node, true).map(sanitize_id) else { return };
        let id = match ids.get(&node.id) {
            Some(id) => id.as_deref(),
            None => previous.get(&node.id).map(String::as_str),
        };
        if let Some(id) = id {
            retained.push(SvgSourceId { node: node.id, id: id.to_owned(), base });
        }
    });
    if breaks_link {
        return Err("Changing this SVG ID would break a link to an object in this drawing".into());
    }
    doc.retain_svg_source_ids(retained);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"><path data-vc-source-node="42" id="mark" d="M0 0 L10 10"/></svg>"#;

    #[test]
    fn svg_source_import_preserves_custom_object_and_layer_ids() {
        let input = r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="100">
            <g id="custom-layer" data-name="Layer Name">
                <path id="custom-path" data-name="Path Name" d="M10 10 L50 10 L50 50 Z"/>
                <path d="M60 10 L100 10 L100 50 Z"/>
            </g>
            <g id="other-layer"><path d="M10 60 L50 60 L50 90 Z"/></g>
        </svg>"#;
        for id in ["custom-layer", "Layer_Name-2"] {
            let doc = crate::import(&input.replace("custom-layer", id)).unwrap();
            let children = doc.layers[0].children().unwrap();
            assert_eq!(children[1].name, None);
            assert!(children[1].extras().attrs.as_ref().is_none_or(|attrs| attrs.svg_id.is_none()));
            let exported = crate::export(&doc, &Default::default());
            assert!(exported.contains(&format!("id=\"{id}\"")) && exported.contains("data-name=\"Layer Name\""), "{exported}");
            assert!(exported.contains("id=\"custom-path\"") && exported.contains("data-name=\"Path Name\""), "{exported}");
        }

        for id in ["Logo-2", "u012345abcd-Logo-2"] {
            let input = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="{id}" data-name="Logo" d="M10 10 L50 10 L50 50 Z"/></svg>"#);
            let doc = crate::import(&input).unwrap();
            let path = &doc.layers[0].children().unwrap()[0];
            assert_eq!(path.extras().attrs.as_ref().and_then(|attrs| attrs.svg_id.as_deref()), Some(id));
            let exported = crate::export(&doc, &Default::default());
            assert!(exported.contains(&format!(r#"id="{id}" data-name="Logo""#)), "{exported}");
        }

        let root = r#"<svg xmlns="http://www.w3.org/2000/svg" id="custom-root" data-name="Root Layer" width="120" height="100">
            <path d="M10 10 L50 10 L50 50 Z"/>
        </svg>"#;
        let exported = crate::export(&crate::import(root).unwrap(), &Default::default());
        assert!(exported.contains("id=\"custom-root\"") && exported.contains("data-name=\"Root Layer\""), "{exported}");
    }

    #[test]
    fn svg_source_import_leaves_derived_and_unsupported_ids_unset() {
        for (id, label) in [
            ("Layer_Name", "Layer Name"),
            ("u0123456789-Layer_Name", "Layer Name"),
            ("custom:layer", "Layer Name"),
            (&"a".repeat(257), "Layer Name"),
            ("unchanged", ""),
        ] {
            let label_attr = if label.is_empty() { String::new() } else { format!(r#" data-name="{label}""#) };
            let path = r#"<path d="M10 10 L50 10 L50 50 Z"/>"#;
            for input in [
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg" id="{id}"{label_attr}>{path}</svg>"#),
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="{id}"{label_attr}>{path}</g></svg>"#),
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><path id="{id}"{label_attr} d="M10 10 L50 10 L50 50 Z"/></svg>"#),
            ] {
                let doc = crate::import(&input).unwrap();
                let mut found = false;
                doc.walk(|node| {
                    found |= node.name.as_deref() == Some(if label.is_empty() { id } else { label });
                    assert!(node.extras().attrs.as_deref().is_none_or(|attrs| attrs.svg_id.is_none()), "{input}");
                });
                assert!(found, "{input}");
            }
        }

        let input = r#"<svg xmlns="http://www.w3.org/2000/svg">
            <path id="Logo_A" data-name="Logo A" d="M10 10 L50 10 L50 50 Z"/>
            <path id="second" d="M60 10 L100 10 L100 50 Z"/>
        </svg>"#;
        let mut original = crate::import(input).unwrap();
        original.node_mut_at(&[0, 1]).unwrap().name = Some("Logo_A".into());
        for opts in [ExportOptions::default(), ExportOptions { object_ids: crate::ObjectIds::Unique, ..Default::default() }] {
            let exported = crate::export(&original, &opts);
            assert!(exported.contains(r#"Logo_A" data-name="Logo A""#), "{exported}");
            assert!(exported.contains(r#"Logo_A-2" data-name="Logo_A""#), "{exported}");
            let mut imported = crate::import(&exported).unwrap();
            let children = imported.layers[0].children().unwrap();
            assert_eq!(children.len(), 2);
            assert_eq!(children[0].name.as_deref(), Some("Logo A"));
            assert_eq!(children[1].name.as_deref(), Some("Logo_A"));
            for child in children {
                assert!(child.extras().attrs.as_ref().is_none_or(|attrs| attrs.svg_id.is_none()), "{exported}");
            }
            imported.node_mut_at(&[0, 1]).unwrap().name = Some("Renamed Logo".into());
            let renamed = crate::export(&imported, &opts);
            assert!(renamed.contains(r#"Renamed_Logo" data-name="Renamed Logo""#), "{renamed}");
        }
    }

    #[test]
    fn only_supported_attributes_are_changed() {
        let next = SOURCE.replace("id=\"mark\"", "id=\"icon\" class=\"brand primary\"").replace("L10 10", "L20 15");
        let edits = changes(SOURCE, &next).unwrap();
        let [edit] = edits.as_slice() else { panic!("expected exactly one edit") };
        assert_eq!(edit.node, NodeId(42));
        assert_eq!(edit.id.as_deref(), Some("icon"));
        assert_eq!(edit.class.as_deref(), Some(["brand".to_owned(), "primary".to_owned()].as_slice()));
        assert!(edit.path.is_some());
        assert!(changes(SOURCE, &next.replace("node=\"42\"", "node=\"43\"")).is_err());
        assert!(changes(SOURCE, &next.replace("L20 15", "Lbad")).is_err());
        assert!(changes(SOURCE, &next.replace("id=\"icon\"", "id=\"icon\" fill-opacity=\"0.5\"")).is_err());
    }

    #[test]
    fn opacity_edits_support_defaults_percentages_and_precise_recording() {
        let original = SOURCE.replace("id=\"mark\"", "id=\"mark\" opacity=\"0.375\"");
        let draft = original.replace("0.375\"", "37.5125%\"");
        let edits = changes_with_ids(&original, &draft).unwrap();
        assert_eq!(edits.edits[0].opacity.as_ref().unwrap().value, 0.375125);
        assert_eq!(replay_changes(&original, &edits.patches).unwrap().edits[0].opacity.as_ref().unwrap().value, 0.375125);
        assert!(changes(&original, &original.replace("0.375\"", "37.5%\"")).unwrap().is_empty());
        assert_eq!(changes(&original, SOURCE).unwrap()[0].opacity.as_ref().unwrap().value, 1.0);
        let rounded_full = SOURCE.replace("id=\"mark\"", "id=\"mark\" opacity=\"1\"");
        assert_eq!(changes(&rounded_full, SOURCE).unwrap()[0].opacity.as_ref().unwrap().value, 1.0);
        assert!(changes(SOURCE, &SOURCE.replace("id=\"mark\"", "id=\"mark\" opacity=\"100%\"")).unwrap().is_empty());
        for invalid in ["", "NaN", "inf", "-0.01", "1.001", "101%", "inherit"] {
            let invalid = original.replace("0.375\"", &format!("{invalid}\""));
            assert!(changes(&original, &invalid).is_err());
        }
        assert!(changes(SOURCE, &SOURCE.replace("<svg ", "<svg opacity=\"0.5\" ")).is_err());
        assert!(changes(SOURCE, &SOURCE.replace("id=\"mark\"", "id=\"mark\" style=\"opacity:0.5\"")).is_err());
    }

    /// An object with effects shows its opacity on the group of its outermost filter, the only
    /// element that takes an opacity edit; its other attributes stay on the element inside.
    #[test]
    fn a_filtered_objects_opacity_is_edited_on_its_filter_group() {
        let original = SOURCE
            .replace("<path", r#"<g filter="url(#f)" data-vc-source-opacity="42"><g filter="url(#g)"><path"#)
            .replace("</svg>", "</g></g></svg>");
        let marker = r#"data-vc-source-opacity="42""#;
        let faded = original.replace(marker, &format!(r#"{marker} opacity="25%""#)).replace("mark", "icon");
        let edits = changes_with_ids(&original, &faded).unwrap();
        let [edit] = edits.edits.as_slice() else { panic!("expected one edited object") };
        assert_eq!((edit.node, edit.id.as_deref()), (NodeId(42), Some("icon")));
        let opacity = edit.opacity.as_ref().unwrap();
        assert!(opacity.value == 0.25 && opacity.matches_native(1.0) && !opacity.matches_native(0.5));
        // A replay writes the opacity on the same group.
        let replayed = replay_draft(&original, &edits.patches).unwrap();
        let projected = original.replace("<g filter=\"url(#f)\"", "<g opacity=\"0.25\" filter=\"url(#f)\"").replace("mark", "icon");
        assert_eq!(replayed, projected);
        assert!(check_opacity_projection(&projected, &edits.patches).is_ok());
        assert!(check_opacity_projection(&original, &edits.patches).is_err());
        // Neither the element inside nor an inner filter's group takes one.
        assert!(changes(&original, &original.replace("id=\"mark\"", "id=\"mark\" opacity=\"0.5\"")).is_err());
        assert!(changes(&original, &original.replace("url(#g)\"", "url(#g)\" opacity=\"0.5\"")).is_err());
        // The marker, the filter and the group's other attributes stay as they are.
        for other in [original.replace("opacity=\"42\"", "opacity=\"43\""), original.replace("url(#f)\"", "url(#f)\" id=\"new\"")] {
            assert!(changes(&original, &other).is_err(), "{other}");
        }
        // Two groups for one object are ambiguous.
        let twice = original.replace("</svg>", &format!("<g {marker}/></svg>"));
        assert!(changes(&twice, &twice.replacen(marker, &format!(r#"{marker} opacity="0.5""#), 1)).is_err());
    }

    #[test]
    fn source_rejects_reserved_import_ids() {
        let reserved = SOURCE.replace("id=\"mark\"", "id=\"vectorcraft-id-12\"");
        let Err(error) = changes(SOURCE, &reserved) else { panic!("expected a reserved ID error") };
        assert!(error.contains("reserved for SVG import"), "{error}");

        let draft = SOURCE.replace("id=\"mark\"", "id=\"brand-12\"");
        let edits = changes(SOURCE, &draft).unwrap();
        assert_eq!(edits[0].id.as_deref(), Some("brand-12"));
        assert!(changes(&reserved, &reserved.replace("L10 10", "L20 20")).is_ok());
    }

    #[test]
    fn svg_source_patch_records_committed_geometry() {
        let mut doc = NativeDocument::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let id = doc.alloc_id();
        let original = SOURCE.replace("node=\"42\"", &format!("node=\"{}\"", id.0));
        let requested = original.replace("L10 10", "L20 10.2");
        let committed = original.replace("L10 10", "L20 10");
        let path = PathData::from_bezpath(&BezPath::from_svg("M0 0 L20 10").unwrap());
        let node = vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut patches = changes_with_ids(&original, &requested).unwrap().patches;
        for patch in &mut patches {
            patch.capture_committed_path(&doc);
        }
        assert_eq!(replay_draft(&committed, &patches).unwrap(), committed);
    }

    #[test]
    fn svg_source_replays_a_path_edit_that_used_space_from_indentation() {
        let indent = MAX_BYTES - SOURCE.len() - 1;
        let original = SOURCE.replace("<path", &format!("\n{}<path", " ".repeat(indent)));
        let requested = format!("L20{}10.123456789", " ".repeat(256));
        let growth = requested.len() - "L10 10".len();
        let draft = SOURCE.replace("<path", &format!("\n{}<path", " ".repeat(indent - growth))).replace("L10 10", &requested);
        let changes = changes_with_ids(&original, &draft).unwrap();
        let untrimmed = original.replace("L10 10", &requested);
        assert!(untrimmed.len() > MAX_BYTES);
        assert!(changes_with_ids(&original, &untrimmed).is_err());

        let replay = replay_changes(&original, &changes.patches).unwrap();
        let [edit] = replay.edits.as_slice() else { panic!("expected one path edit") };
        let path = &edit.path.as_ref().unwrap().path;
        assert_eq!(path.subpaths[0].anchors[1].p, Point::new(20.0, 10.123456789));
    }

    #[test]
    fn svg_source_refuses_classes_that_export_would_discard() {
        let rejected = SOURCE.replace("id=\"mark\"", "id=\"mark\" class=\"a&#x7f;b\"");
        assert!(changes(SOURCE, &rejected).is_err());
    }

    #[test]
    fn a_repeated_class_counts_once() {
        let repeated = SOURCE.replace("id=\"mark\"", "id=\"mark\" class=\"b a b\ta\"");
        assert_eq!(changes(SOURCE, &repeated).unwrap()[0].class.as_deref(), Some(&["b".to_string(), "a".to_string()][..]));
        // Also toward the most classes an object can have.
        let many = format!("id=\"mark\" class=\"{}\"", "a ".repeat(MAX_CLASSES + 1));
        assert_eq!(changes(SOURCE, &SOURCE.replace("id=\"mark\"", &many)).unwrap()[0].class.as_deref(), Some(&["a".to_string()][..]));
    }

    #[test]
    fn a_projection_past_the_limit_stops_writing_objects() {
        let mut doc = NativeDocument::new(1000.0, 1000.0);
        let layer = doc.layers[0].id;
        for i in 0..200 {
            let path = vectorcraft_doc::Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(craft_geom::Rect::new(f64::from(i), 0.0, f64::from(i) + 10.0, 10.0)),
                vectorcraft_doc::Appearance::default_art(),
            );
            doc.insert(Some(layer), usize::MAX, path).unwrap();
        }
        let whole = project(&doc).source.len();
        assert_eq!(project_within(&doc, whole).map(|projection| projection.source.len()).ok(), Some(whole));
        assert_eq!(project_within(&doc, whole - 1).err(), Some(whole));
        // One object more than the limit holds is written, not the other 190.
        let limit = whole / 20;
        let written = project_within(&doc, limit).err().unwrap();
        assert!(written > limit && written < 3 * limit, "{written} of {whole} bytes for a limit of {limit}");
    }

    /// Text that is put together before it goes into the file counts toward the limit: the art around a
    /// pattern tile, an opacity mask or a symbol being written, and the elements of a knockout group.
    #[test]
    fn a_projection_past_the_limit_stops_inside_nested_art() {
        use craft_geom::{Affine, Rect, shapes::rectangle};
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Knockout, Node, NodeKind, OpacityMask, PatternDef, Symbol, color::Paint, pattern::pattern_paint};

        let row = |doc: &mut NativeDocument| {
            let squares = (0..100).map(|i| {
                let x = 10.0 + f64::from(i);
                Arc::new(Node::path(doc.alloc_id(), rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), Appearance::default_art()))
            });
            let squares = squares.collect();
            Node::group(doc.alloc_id(), squares)
        };
        for nesting in ["pattern", "mask", "symbol", "knockout"] {
            let mut doc = NativeDocument::new(1000.0, 1000.0);
            let mut art = row(&mut doc);
            // The last object of each row draws the row before it.
            for level in 0..4 {
                let (id, name) = (doc.alloc_id(), level.to_string());
                let square = rectangle(Rect::new(200.0, 200.0, 900.0, 900.0));
                let last = match nesting {
                    "pattern" => {
                        let tile = Rect::new(0.0, 0.0, 1000.0, 1000.0);
                        doc.patterns.push(PatternDef { tile, ..PatternDef::new(&name, vec![art.into()]) });
                        Node::path(id, square, Appearance::basic(pattern_paint(&name), Paint::None, 0.0))
                    }
                    "mask" => Node::path(id, square, Appearance::default_art()).with_mask(Some(Box::new(OpacityMask::new(art, true)))),
                    "symbol" => {
                        doc.symbols.push(Symbol { name: name.clone(), art: art.into(), dynamic: false });
                        Node::new(id, NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY })
                    }
                    _ => {
                        art.opacity = 0.5;
                        art
                    }
                };
                art = row(&mut doc);
                art.children_mut().unwrap().push(last.into());
                if nesting == "knockout" {
                    art.knockout = Knockout::On;
                }
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, art).unwrap();

            let whole = project(&doc).source.len();
            assert_eq!(project_within(&doc, whole).map(|projection| projection.source.len()).ok(), Some(whole), "{nesting}");
            assert_eq!(project_within(&doc, whole - 1).err(), Some(whole), "{nesting}");
            // The limit holds more than one row. The rows put together for it are several times as long.
            let limit = whole / 3;
            let written = project_within(&doc, limit).err().unwrap();
            assert!(written > limit && written < limit * 3 / 2, "{nesting}: {written} of {whole} bytes for a limit of {limit}");
        }
    }

    #[test]
    fn svg_source_id_limits_apply_only_to_new_ids() {
        let legacy = SOURCE.replace("mark", "café");
        let with_class = legacy.replace("id=\"café\"", "id=\"café\" class=\"primary\"");
        assert_eq!(changes(&legacy, &with_class).unwrap()[0].id, None);
        let allowed = format!("_A9-.{}", "a".repeat(251));
        let draft = legacy.replace("café", &allowed);
        assert_eq!(changes(&legacy, &draft).unwrap()[0].id.as_deref(), Some(allowed.as_str()));
        for value in ["café2", "1new", "new:name", &format!("{allowed}a")] {
            assert!(changes(&legacy, &legacy.replace("café", value)).is_err(), "{value}");
        }
    }

    #[test]
    fn empty_ids_clear_multiple_projected_objects() {
        let original = SOURCE.replace("</svg>", "<path data-vc-source-node=\"43\" id=\"other\"/></svg>");
        let draft = original.replace("id=\"mark\"", "id=\"\"").replace("id=\"other\"", "id=\"\"");
        let changes = changes_with_ids(&original, &draft).unwrap();
        assert_eq!(changes.edits.len(), 2);
        assert_eq!(changes.ids.unwrap(), HashMap::from([(NodeId(42), None), (NodeId(43), None)]));
    }

    #[test]
    fn path_edits_require_the_original_native_geometry() {
        let edits = changes(SOURCE, &SOURCE.replace("L10 10", "L20 15")).unwrap();
        let edit = edits[0].path.as_ref().unwrap();
        let path = |text| PathData::from_bezpath(&BezPath::from_svg(text).unwrap());
        assert!(edit.matches_native(&path("M0 0 L10 10")));
        assert!(!edit.matches_native(&path("M0 0 L5 5")));
        let outside = SOURCE.replace("L10 10", &format!("L{} 10", MAX_COORD * 2.0));
        assert!(changes(SOURCE, &outside).is_err());
    }

    #[test]
    fn path_formatting_changes_keep_the_native_path() {
        let projected = source_path_data(&PathData::from_bezpath(&BezPath::from_svg("M0 0 C1 2 3 4 10 10").unwrap()));
        let original = SOURCE.replace("M0 0 L10 10", &projected);
        let reformatted = format!(" {} ", projected.replace(' ', "  ").replace('C', "\nC "));
        assert_ne!(reformatted, projected);
        let kept = changes_with_ids(&original, &original.replace(&projected, &reformatted)).unwrap();
        assert!(kept.edits.is_empty());
        assert!(kept.patches.is_empty());
        // 10.0000000000000001 and 10 read as the same f64, but the draft names a different decimal value.
        for end in ["10  11", "10  10.00000001", "10  10.0000000000000001"] {
            let moved = original.replace(&projected, &reformatted.replace("10  10", end));
            assert!(changes_with_ids(&original, &moved).unwrap().edits[0].path.is_some(), "{end}");
        }
        let spelled = SOURCE.replace("M0 0 L10 10", "M0,0L1e1+10.0");
        assert!(changes(SOURCE, &spelled).unwrap().is_empty());
        assert!(only_formatting_changed("M0 0 L10 10", "M0,0 L10 , 10"));
        // Zero is zero whatever its sign or exponent, even one outside the i64 range.
        assert!(only_formatting_changed("M0 0 L10 10", "M-0.0 0e9223372036854775808 L10 10"));
        assert!(only_formatting_changed("M0.5 0 L10 10", "M50e-2 0 L1000.000e-2 10"));
        assert!(!only_formatting_changed("M0 0 L10 10", "M0e 0 L10 10"));
        assert!(!only_formatting_changed("M0 0 L10 10", "M0 0 L10 10 L"));
        for misplaced in [",M0 0 L10 10", "M,0 0 L10 10", "M0 0,L10 10", "M0,,0 L10 10", "M0 0 L10 10,"] {
            assert!(!only_formatting_changed("M0 0 L10 10", misplaced), "{misplaced}");
        }
        let relative = SOURCE.replace("M0 0 L10 10", "M0.1 0 L0.3 0");
        assert!(changes(&relative, &relative.replace("L0.3 0", "l0.2 0")).unwrap()[0].path.is_some());
        let far = SOURCE.replace("L10 10", "L1000000 10");
        assert!(changes(&far, &far.replace("L1000000", "L1000000.000000001")).unwrap()[0].path.is_some());
        // A handle may reach past the drawing range on valid artwork. Reformatting does not reject it.
        let outside = SOURCE.replace("L10 10", &format!("C{} 0 10 10 10 10", MAX_COORD * 2.0));
        assert!(changes(&outside, &outside.replace(" C", "  C")).unwrap().is_empty());
    }

    #[test]
    fn path_formatting_changes_do_not_use_the_path_edit_budget() {
        // More elements than one edit may apply, and more than the path parsers read.
        let long = format!("M0 0{}", " L1 1".repeat(100_010));
        let short = r#"<path data-vc-source-node="43" d="M0 0 L5 5"/>"#;
        let long_first = SOURCE.replace("M0 0 L10 10", &long).replace("</svg>", &format!("{short}</svg>"));
        let short_first = SOURCE.replace("M0 0 L10 10", &long).replace("<path", &format!("{short}<path"));
        for original in [long_first, short_first] {
            let draft = original.replace(&long, &long.replace(" L", "  L")).replace("L5 5", "L6 6");
            let edits = changes(&original, &draft).unwrap();
            let [edit] = edits.as_slice() else { panic!("expected only the moved path") };
            assert_eq!(edit.node, NodeId(43));
            // A misplaced comma is not formatting, so the long path still goes through the path reader and fails.
            assert!(changes(&original, &draft.replace(&long.replace(" L", "  L"), &format!(",{long}"))).is_err());
        }
    }

    #[test]
    fn svg_source_accepts_normal_arcs_and_bounds_the_conversion() {
        let arc = "M0 0 h10 v10 a10 10 0 0 1 10 10 z";
        let edited = SOURCE.replace("M0 0 L10 10", arc);
        assert!(changes(SOURCE, &edited).unwrap()[0].path.is_some());
        assert!(parse_path(arc, &mut 3).unwrap_err().contains("path elements"));
        let outside = SOURCE.replace("L10 10", &format!("A10 10 0 0 1 {} 10", MAX_COORD * 2.0));
        assert!(changes(SOURCE, &outside).is_err_and(|error| error.contains("drawing range")));
    }

    #[test]
    fn formatting_is_ignored_except_where_text_whitespace_is_visible() {
        let original = r#"<svg xmlns="http://www.w3.org/2000/svg"><g><text><tspan> a</tspan></text></g></svg>"#;
        let formatted = original.replace("<g>", "\n <g>").replace("<text>", "<!-- group --> <text>");
        assert!(changes(original, &formatted).unwrap().is_empty());
        assert!(changes(original, &formatted.replace("> a<", ">a<")).is_err());
        assert!(changes(original, &formatted.replace("<g>", "<g/>").replace("</g>", "")).is_err());
    }

    #[test]
    fn svg_source_ignores_comments_inside_text_runs() {
        let original = r#"<svg xmlns="http://www.w3.org/2000/svg"><text>ab<tspan>cd</tspan>ef</text></svg>"#;
        let commented = original.replace(">ab<", ">a<!-- note -->b<").replace(">cd<", ">c<!-- note -->d<");
        assert_eq!(changes(original, &commented).unwrap().len(), 0);
        let changed = commented.replace("-->d", "-->x");
        assert!(changes(original, &changed).is_err_and(|error| error.contains("can edit the ID, classes, opacity, and path data")));
        let reordered = original.replace("ab<tspan>cd</tspan>ef", "a<tspan>cd</tspan>bef");
        assert!(changes(original, &reordered).is_err_and(|error| error.contains("can edit the ID, classes, opacity, and path data")));
        let moved = original.replace("ab<tspan>cd</tspan>ef", "<tspan>cd</tspan>ab<g/>ef");
        let original = original.replace("</tspan>ef", "</tspan><g/>ef");
        assert!(changes(&original, &moved).is_err_and(|error| error.contains("can edit the ID, classes, opacity, and path data")));
    }

    #[test]
    fn stylesheet_processing_instructions_are_rejected() {
        let draft = format!("<?xml-stylesheet type=\"text/css\"?>\n{SOURCE}");
        assert_eq!(changes(SOURCE, &draft).err().as_deref(), Some("SVG Source cannot apply stylesheet processing instructions"));
        let comment = format!("<!-- <?xml-stylesheet type=\"text/css\"?> -->\n{SOURCE}");
        assert!(changes(SOURCE, &comment).unwrap().is_empty());
    }
}
