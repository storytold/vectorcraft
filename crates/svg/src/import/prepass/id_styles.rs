use super::{
    Edits, HashMap, HashSet, INHERITED, SHOWN, UNCLIPPED, XNode, css, css_transform, displayed_entities, drawing_holders, is_holder, roxmltree,
};
use crate::import::budget;
use crate::{SvgError, chunks};

/// The most bytes of declarations written in `style` attributes in place of the style sheets of one SVG,
/// for each chunk of the drawing being imported.
const MAX_STYLES: u64 = crate::MAX_SVGZ;

/// The bytes of declarations that may be written for one SVG: up to [`MAX_STYLES`] for each chunk.
pub(in crate::import) fn styles_room() -> usize {
    styles_room_after(0)
}

/// [`styles_room`] once `spent` bytes are written.
pub(in crate::import) fn styles_room_after(spent: usize) -> usize {
    usize::try_from(chunks::writable_after(MAX_STYLES, spent as u64).0).unwrap_or(usize::MAX)
}

/// The most element and rule pairs to match when resolving or moving style sheets, for each chunk of the
/// drawing being imported.
const MAX_MATCHES: usize = 1_000_000;

struct Element<'a, 'input>(XNode<'a, 'input>);

impl simplecss::Element for Element<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Self)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Self)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        self.0.attribute(name).is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild) && self.0.prev_sibling_element().is_none()
    }
}

fn style_elements<'a, 'input>(xml: &'a roxmltree::Document<'input>) -> impl Iterator<Item = XNode<'a, 'input>> {
    xml.descendants().filter(|n| n.has_tag_name("style") && n.attribute("type").is_none_or(|t| t == "text/css"))
}

pub(super) fn style_texts(xml: &roxmltree::Document) -> Vec<String> {
    style_elements(xml).map(|n| n.children().filter(XNode::is_text).filter_map(|n| n.text()).collect()).collect()
}

fn style_sheet(texts: &[String]) -> simplecss::StyleSheet<'_> {
    let mut sheet = budget::empty_sheet();
    for text in texts {
        sheet.parse_more(text);
    }
    sheet
}

/// The style sheets of the same text nodes that usvg reads: an XML comment splits the text of a `<style>`, and
/// usvg reads the first part.
fn sheet_of_first_texts<'a>(xml: &'a roxmltree::Document) -> simplecss::StyleSheet<'a> {
    let mut sheet = budget::empty_sheet();
    for text in style_elements(xml).filter_map(|style| style.text()) {
        sheet.parse_more(text);
    }
    sheet
}

fn matches_within_limit(xml: &roxmltree::Document, sheet: &simplecss::StyleSheet) -> bool {
    let elements = xml.descendants().filter(XNode::is_element).count();
    elements.saturating_mul(sheet.rules.len()) <= chunks::count(MAX_MATCHES)
}

fn outside_entities(xml: &roxmltree::Document) -> bool {
    let root = xml.root_element();
    root.descendants().all(|n| n.range().start >= root.range().start)
}

#[derive(Clone, Copy)]
pub(super) struct OwnValue<'a> {
    pub(super) text: &'a str,
    pub(super) important: bool,
}

type OwnValues<'a> = [Option<OwnValue<'a>>; 1 + INHERITED.len()];

fn properties() -> impl Iterator<Item = &'static str> {
    std::iter::once("display").chain(INHERITED.iter().copied())
}

/// Resolves the visibility and wrapper properties in usvg's declaration order.
pub(super) struct Resolver<'a> {
    sheet: simplecss::StyleSheet<'a>,
    cache: HashMap<roxmltree::NodeId, OwnValues<'a>>,
}

impl<'a> Resolver<'a> {
    /// Returns `None` for style sheets that exceed the parsing or matching limits, or a `<style>` with
    /// multiple children, since usvg reads only its first child if it is text.
    pub(super) fn new(xml: &roxmltree::Document, texts: &'a [String]) -> Option<Self> {
        if style_elements(xml).any(|style| style.children().nth(1).is_some()) {
            return None;
        }
        let sheet = style_sheet(texts);
        budget::check_whole(&sheet).ok()?;
        matches_within_limit(xml, &sheet).then_some(Self { sheet, cache: HashMap::new() })
    }

    pub(super) fn own(&mut self, node: XNode<'a, '_>, name: &str) -> Option<OwnValue<'a>> {
        let index = properties().position(|property| property == name)?;
        self.cache.entry(node.id()).or_insert_with(|| resolve_own(node, &self.sheet))[index]
    }
}

fn resolve_own<'a>(node: XNode<'a, '_>, sheet: &simplecss::StyleSheet<'a>) -> OwnValues<'a> {
    let mut values = [None; 1 + INHERITED.len()];
    for (slot, name) in values.iter_mut().zip(properties()) {
        *slot = node.attribute(name).map(|value| OwnValue { text: value.trim(), important: false });
    }
    // The first important declaration wins. Otherwise each declaration replaces the previous one.
    let mut put = |declaration: &simplecss::Declaration<'a>| {
        if let Some(index) = properties().position(|name| name == declaration.name)
            && values[index].is_none_or(|value| !value.important)
        {
            values[index] = Some(OwnValue { text: declaration.value.trim(), important: declaration.important });
        }
    };
    for rule in sheet.rules.iter().filter(|rule| rule.selector.matches(&Element(node))) {
        for declaration in &rule.declarations {
            put(declaration);
        }
    }
    for declaration in simplecss::DeclarationTokenizer::from(node.attribute("style").unwrap_or_default()) {
        put(&declaration);
    }
    values
}

/// Does the element's own `display`, as usvg reads it, hide `node`?
fn is_hidden<'a>(node: XNode<'a, '_>, sheet: &simplecss::StyleSheet<'a>) -> bool {
    resolve_own(node, sheet)[0].is_some_and(|display| display.text == "none")
}

/// Is `node` hidden ([`is_hidden`]) and made by an entity that displays the same element in another place?
/// `displayed` keeps the [`displayed_entities`], found once something needs them.
fn is_displayed_elsewhere<'a>(
    xml: &roxmltree::Document,
    node: XNode<'a, '_>,
    sheet: &simplecss::StyleSheet<'a>,
    displayed: &mut Option<HashSet<usize>>,
) -> bool {
    let start = node.range().start;
    start < xml.root_element().range().start
        && is_hidden(node, sheet)
        && displayed.get_or_insert_with(|| displayed_entities(xml, &css::Styles::new(xml), |n| is_hidden(n, sheet))).contains(&start)
}

/// Does usvg leave out any of `nodes`, hidden objects that an entity displays in another place? Not a group that holds
/// nothing to draw, nor one whose `style`, which the elements of the entity share, displays it with `edits`, or that
/// only a rule usvg doesn't read hides. Once the rules have moved, the hidden ones are visible too
/// ([`preserve_within`]).
pub(super) fn leaves_out_any(xml: &roxmltree::Document, edits: &Edits, nodes: &[XNode]) -> bool {
    if edits.moved || nodes.is_empty() {
        return false;
    }
    let drawing = drawing_holders(xml);
    let nodes: Vec<XNode> = nodes.iter().copied().filter(|n| !is_holder(*n) || drawing.contains(&n.id())).collect();
    if nodes.is_empty() {
        return false;
    }
    let sheet = sheet_of_first_texts(xml);
    if !matches_within_limit(xml, &sheet) {
        return true;
    }
    let is_shown = |start: usize| edits.styles.get(&start).is_some_and(|added| added.declarations.split(';').any(|d| d.starts_with("display:")));
    nodes
        .iter()
        .any(|n| resolve_own(*n, &sheet)[0].is_some_and(|display| display.text == "none" && (display.important || !is_shown(n.range().start))))
}

fn append(out: &mut String, declaration: &simplecss::Declaration<'_>, remaining: &mut usize) -> Result<(), SvgError> {
    let transform = if declaration.name == "transform" { css_transform::to_svg(declaration.value) } else { None };
    let resolved = simplecss::Declaration { value: transform.as_deref().unwrap_or(declaration.value), ..*declaration };
    append_resolved(out, &resolved, remaining)
}

/// Copy a declaration already passed through the artwork rewrite, escaping it for XML once.
fn append_resolved(out: &mut String, declaration: &simplecss::Declaration<'_>, remaining: &mut usize) -> Result<(), SvgError> {
    let important = if declaration.important { "!important" } else { "" };
    let text = crate::xml_escape(&format!("{}:{}{important};", declaration.name, declaration.value));
    let Some(left) = remaining.checked_sub(text.len()) else {
        *remaining = 0;
        if chunks::is_short(MAX_STYLES) {
            return Err(SvgError::NoMemory);
        }
        return Err(SvgError::TooBig("expanded SVG styles exceed the import size limit".into()));
    };
    *remaining = left;
    out.push_str(&text);
    Ok(())
}

/// The root element's declarations of the properties that are `relevant`, escaped for XML. Keep
/// their order and importance for usvg to resolve, using the same selector adapter as the artwork
/// pre-pass.
pub(in crate::import) fn root_style(xml: &roxmltree::Document, relevant: impl Fn(&str) -> bool) -> Result<String, SvgError> {
    // This XML has already passed through the artwork pre-pass.
    let sheet = sheet_of_first_texts(xml);
    budget::check_whole(&sheet)?;
    let root = xml.root_element();
    let mut out = String::new();
    let mut remaining = styles_room();
    for rule in sheet.rules.iter().filter(|r| r.selector.matches(&Element(root))) {
        for declaration in rule.declarations.iter().filter(|d| relevant(d.name)) {
            append_resolved(&mut out, declaration, &mut remaining)?;
        }
    }
    for declaration in simplecss::DeclarationTokenizer::from(root.attribute("style").unwrap_or_default()).filter(|d| relevant(d.name)) {
        append_resolved(&mut out, &declaration, &mut remaining)?;
    }
    Ok(out)
}

/// Checks whether [`preserve_matches`] can move the style sheets within the matching and size limits
/// and without writing into XML entity values or adding rules usvg doesn't read: it reads only the first
/// child of a `<style>`, if that is text, and an XML comment splits the text.
pub(super) fn can_preserve(svg: &str, xml: &roxmltree::Document) -> bool {
    can_preserve_within(svg, xml, styles_room())
}

/// [`can_preserve`] for [`preserve_within`], with room for `remaining` bytes of declarations.
pub(super) fn can_preserve_within(svg: &str, xml: &roxmltree::Document, mut remaining: usize) -> bool {
    let is_unread = |child: XNode| child.text().is_some_and(|text| child.is_text() && !text.trim().is_empty());
    if !outside_entities(xml) || style_elements(xml).any(|style| style.children().skip(1).any(is_unread)) {
        return false;
    }
    let mut warnings = vec![];
    preserve_within(svg, xml, &mut Edits::default(), &mut warnings, &mut remaining).is_ok() && warnings.is_empty()
}

/// [`preserve_within`] for the imported SVG itself: up to [`styles_room`].
pub(super) fn preserve_matches(svg: &str, xml: &roxmltree::Document, edits: &mut Edits, warnings: &mut Vec<String>) -> Result<(), SvgError> {
    let mut remaining = styles_room();
    preserve_within(svg, xml, edits, warnings, &mut remaining)
}

/// Write what the style sheets of `xml` (the text `svg`) set in the `style` attributes of the elements
/// they match, and empty the sheets. The declarations written take their bytes from `remaining`: an
/// error, with none left, when there are too few. [`SvgError::TooManyStyles`] when the texts of the sheets,
/// read as one, have more rules and declarations than `simplecss` keeps. An element that an entity hides in one
/// place and displays in another is displayed in both, as the two share a `style`.
pub(super) fn preserve_within(
    svg: &str,
    xml: &roxmltree::Document,
    edits: &mut Edits,
    warnings: &mut Vec<String>,
    remaining: &mut usize,
) -> Result<(), SvgError> {
    let texts = style_texts(xml);
    let sheet = style_sheet(&texts);
    budget::check_whole(&sheet)?;
    if !matches_within_limit(xml, &sheet) {
        warnings.push("the style sheet is too large to match against every element: attribute selectors may not apply to linked objects".into());
        return Ok(());
    }
    // The declarations added before to the elements written so far, by where those start: the elements that an
    // entity repeats share them.
    let mut taken: HashMap<usize, String> = HashMap::new();
    let mut displayed = None;
    for node in xml.descendants().filter(XNode::is_element) {
        let mut declarations = String::new();
        // The clip path that marks a group takes the place of its own: `none`, which may be `!important`.
        // So do the `display` that shows an undisplayed object and the properties in `replaced`.
        let start = node.range().start;
        let added = taken.get(&start).or_else(|| edits.styles.get(&start).map(|added| &added.declarations));
        let writes = |what: &str| added.is_some_and(|added| added.contains(what));
        let replaces = |name: &'static str| edits.replaced.contains(&(node.id(), name));
        let (is_marked, is_shown) = (writes(UNCLIPPED) || replaces("clip-path") || replaces("mask"), writes(SHOWN));
        let is_left_visible = !is_shown && is_displayed_elsewhere(xml, node, &sheet, &mut displayed);
        let is_kept = |declaration: &simplecss::Declaration<'_>| {
            let is_written = match declaration.name {
                "clip-path" => writes(UNCLIPPED),
                "display" => is_shown || is_left_visible,
                _ => false,
            };
            !is_written && !edits.replaced.contains(&(node.id(), declaration.name))
        };
        let style = node.attribute("style").unwrap_or_default();
        for rule in sheet.rules.iter().filter(|r| r.selector.matches(&Element(node))) {
            for declaration in rule.declarations.iter().filter(|d| is_kept(d)) {
                append(&mut declarations, declaration, remaining)?;
            }
        }
        if declarations.is_empty() && !is_left_visible && !((is_marked || is_shown) && style.contains("important")) {
            edits.compare(node, "", "");
            edits.compare(node, "display", "");
            continue;
        }
        for declaration in simplecss::DeclarationTokenizer::from(style).filter(is_kept) {
            append(&mut declarations, &declaration, remaining)?;
        }
        if is_left_visible {
            append_resolved(&mut declarations, &simplecss::Declaration { name: "display", value: "inline", important: false }, remaining)?;
        }
        edits.compare(node, "", &declarations);
        edits.compare(node, "display", if is_left_visible { "none" } else { "" });
        let added = taken.entry(start).or_insert_with(|| edits.styles.remove(&start).map(|added| added.declarations).unwrap_or_default());
        declarations.push_str(added.strip_prefix(';').unwrap_or(added));
        if let Some(attribute) = node.attributes().find(|a| a.name() == "style" && a.namespace().is_none()) {
            edits.set_value(attribute, &declarations);
        } else {
            edits.style(svg, node, &declarations);
        }
    }
    for style in style_elements(xml) {
        edits.list.extend(style.children().map(|child| (child.range(), String::new())));
    }
    edits.moved = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_styles_are_bounded() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>circle {fill:red}</style><circle/><circle/></svg>"#;
        let xml = roxmltree::Document::parse(svg).unwrap();
        // `fill:red;` for each circle.
        let preserve = |mut remaining: usize| {
            let result = preserve_within(svg, &xml, &mut Edits::default(), &mut vec![], &mut remaining);
            (matches!(result, Err(SvgError::TooBig(_))), remaining)
        };
        assert_eq!(preserve(64), (false, 64 - 2 * "fill:red;".len()));
        assert_eq!(preserve(2 * "fill:red;".len()), (false, 0));
        assert_eq!(preserve(2 * "fill:red;".len() - 1), (true, 0));
    }

    #[test]
    fn selector_matching_is_bounded_even_without_matches() {
        let rules = "circle[missing]{fill:red}".repeat(1001);
        let elements = "<circle/>".repeat(1000);
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{rules}</style>{elements}</svg>"#);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let (mut edits, mut warnings) = (Edits::default(), vec![]);
        assert!(preserve_matches(&svg, &xml, &mut edits, &mut warnings).is_ok(), "the file still opens");
        assert!(edits.list.is_empty() && edits.styles.is_empty(), "nothing is edited");
        assert_eq!(warnings.len(), 1, "{warnings:?}");

        #[cfg(not(target_family = "wasm"))]
        {
            warnings.clear();
            let in_two_chunks = || crate::chunks::reading(&svg, || preserve_matches(&svg, &xml, &mut edits, &mut warnings));
            assert!(crate::chunks::with_at_least(2, in_two_chunks).is_ok());
            assert!(!edits.list.is_empty() && warnings.is_empty(), "{warnings:?}");
        }
    }

    #[test]
    fn stylesheet_text_after_comments_is_preserved() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>circle[id]{fill:red}<!-- -->text{font-size:30px}</style><text>x</text></svg>"#;
        let xml = roxmltree::Document::parse(svg).unwrap();
        let mut edits = Edits::default();
        preserve_matches(svg, &xml, &mut edits, &mut vec![]).unwrap();
        let output = edits.apply(svg);
        let xml = roxmltree::Document::parse(&output).unwrap();
        let text = xml.descendants().find(|n| n.has_tag_name("text")).unwrap();
        assert_eq!(text.attribute("style"), Some("font-size:30px;"));
    }
}
