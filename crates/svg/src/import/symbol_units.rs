//! Lengths inside a `<symbol>` with a `viewBox`, as numbers, for usvg.
//!
//! A percentage is of the nearest viewport's size in user units, and a symbol's `viewBox` sets
//! that size for its content as a nested `<svg>`'s does (SVG 2, 8.9 Units; 5.6 The `use` element).
//! usvg takes the percentages of the `<use>`'s width and height instead and then scales the art by
//! the `viewBox`, so it comes out too large and out of place (#1561). Before usvg runs, the
//! percentages that place and size shapes, `<use>`s and nested `<svg>`s are rewritten in the
//! `viewBox`'s units. A missing or unreadable `width` or `height` of a nested `<svg>` or a `<use>` of
//! another symbol is replaced with that side of the `viewBox`. A `<use>` of an `<svg>` gets none: usvg
//! would give that size to the `<svg>`s inside the one it shows too. The percentages of a `<text>` stay:
//! the text import measures them in each viewport that shows the text.

use std::cell::LazyCell;

use craft_svg::doc_style::symbol_percent_basis;
use craft_svg::tree::usvg::roxmltree;

use super::budget::shown_id;
use super::prepass::Edits;
use super::text::view_box_size;
use super::{HashSet, XNode};

/// The elements whose geometry attributes are rewritten.
const PLACED: &[&str] = &["rect", "circle", "ellipse", "line", "image", "use", "svg"];
/// The elements whose content has lengths of its own kind (or a viewport of its own).
const SCOPES: &[&str] = &["symbol", "svg", "pattern", "mask", "clipPath", "marker"];

/// Rewrites the lengths in the symbols of `xml` (parsed from `svg`) that have a `viewBox`. `symbols` holds
/// the ids of all symbols.
pub(super) fn rewrite(svg: &str, xml: &roxmltree::Document, symbols: &HashSet<&str>, edits: &mut Edits) {
    let named = |name: &'static str| xml.descendants().filter(move |n| n.tag_name().name() == name);
    let shown = LazyCell::new(|| named("use").filter_map(shown_id).collect::<HashSet<_>>());
    for symbol in named("symbol") {
        let Some(size) = view_box_size(symbol) else { continue };
        let mut inside: Vec<XNode> = symbol.children().collect();
        while let Some(n) = inside.pop() {
            let name = n.tag_name().name();
            if !SCOPES.contains(&name) {
                inside.extend(n.children());
            }
            let is_viewport = name == "svg" || name == "use" && shown_id(n).is_some_and(|id| symbols.contains(id));
            // Where a `<use>` shows it by itself, its size is of the viewport there.
            let is_sized_here = is_viewport && !n.attribute("id").is_some_and(|id| shown.contains(id));
            if PLACED.contains(&name) && (is_sized_here || name != "svg") {
                write_percentages(n, size, edits);
            }
            if is_sized_here {
                write_sides(svg, n, size, edits);
            }
        }
    }
}

/// Rewrites the percentage geometry of `n`, in a viewport of the size `(width, height)`, as numbers.
fn write_percentages(n: XNode, (width, height): (f64, f64), edits: &mut Edits) {
    for a in n.attributes().filter(|a| a.namespace().is_none()) {
        let Ok(svgtypes::Length { number, unit: svgtypes::LengthUnit::Percent }) = a.value().trim().parse() else { continue };
        if let Some(of) = symbol_percent_basis(a.name(), width, height) {
            edits.replace(a.range_value(), (number / 100.0 * of).to_string());
        }
    }
}

/// Gives `n` (in `svg`) the sides of the viewport around it where its own are missing or unreadable.
fn write_sides(svg: &str, n: XNode, (width, height): (f64, f64), edits: &mut Edits) {
    for (name, side) in [("width", width), ("height", height)] {
        if n.attribute(name).is_none_or(|value| value.trim().parse::<svgtypes::Length>().is_err()) {
            edits.set(svg, n, name, &side.to_string());
        }
    }
    // usvg cuts the art of an `<svg>` at its sides only when it has both.
    let both = n.has_attribute("width") && n.has_attribute("height");
    if !both && n.tag_name().name() == "svg" && !n.has_attribute("overflow") {
        edits.add(svg, n, "overflow", " overflow=\"visible\"".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `svg` with the lengths in its symbols rewritten.
    fn rewritten(svg: &str) -> String {
        let xml = roxmltree::Document::parse(svg).unwrap();
        let symbols = xml.descendants().filter(|n| n.tag_name().name() == "symbol").filter_map(|n| n.attribute("id")).collect();
        let mut edits = Edits::default();
        rewrite(svg, &xml, &symbols, &mut edits);
        edits.apply(svg).into_owned()
    }

    #[test]
    fn percentages_in_a_symbol_are_of_its_view_box() {
        let art = |[x, y, width, height, cx, r, x2, y2]: [&str; 8]| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="50%"/>
            <symbol id="a" viewBox="0 0 200 100"><rect x="{x}" y="{y}" width="{width}" height="{height}" rx="5"/><circle cx="{cx}" r="{r}"/>
              <linearGradient x2="100%"/><pattern><rect width="100%"/></pattern><text x="75%">T</text><g><line x2="{x2}" y2="{y2}"/></g>
              <rect width="50 %"/></symbol>
            <symbol id="b"><rect width="100%"/></symbol><use href="#a" width="30%"/></svg>"##
            )
        };
        let r = (200.0f64 * 200.0 / 2.0 + 100.0 * 100.0 / 2.0).sqrt().to_string();
        let percentages = art(["10%", "10%", "100%", "50%", "50%", "100%", "25%", " 25% "]);
        assert_eq!(rewritten(&percentages), art(["20", "10", "200", "50", "100", r.as_str(), "50", "25"]));
    }

    /// A symbol with a `viewBox` sizes the `<svg>`s in it, and the other symbols that `<use>`s in it show.
    /// What is in those stays, and so do an `<svg>` that a `<use>` shows by itself and a `<use>` of an `<svg>`.
    #[test]
    fn viewports_in_a_symbol_are_sized_by_its_view_box() {
        let doc = |art: &str| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg"><symbol id="a" viewBox="0 0 200 100">{art}</symbol>
            <symbol id="b"><rect width="50%"/><svg/></symbol><defs><svg id="c" width="9"/></defs><use href="#d"/></svg>"##
            )
        };
        for (art, sized) in [
            (r#"<svg x="10%" width="50%" height="50%"/>"#, r#"<svg x="20" width="100" height="50"/>"#),
            (r#"<svg viewBox="0 0 9 9"/>"#, r#"<svg width="200" height="100" overflow="visible" viewBox="0 0 9 9"/>"#),
            (r#"<svg width="bad" height="9"/>"#, r#"<svg width="200" height="9"/>"#),
            (r#"<svg width="50 %" height="9"/>"#, r#"<svg width="200" height="9"/>"#),
            (r#"<g><svg width="9" overflow="hidden"/></g>"#, r#"<g><svg height="100" width="9" overflow="hidden"/></g>"#),
            (r#"<svg width="9" height="9"><svg/><rect width="50%"/></svg>"#, r#"<svg width="9" height="9"><svg/><rect width="50%"/></svg>"#),
            (r#"<svg id="d" width="50%"/>"#, r#"<svg id="d" width="50%"/>"#),
            (r##"<use href="#b"/>"##, r##"<use width="200" height="100" href="#b"/>"##),
            (r##"<use href="#b" width="50%" height="9"/>"##, r##"<use href="#b" width="100" height="9"/>"##),
            (r##"<use href="#b" width="9" height="bad"/>"##, r##"<use href="#b" width="9" height="100"/>"##),
            (r##"<use href="#c"/>"##, r##"<use href="#c"/>"##),
        ] {
            assert_eq!(rewritten(&doc(art)), doc(sized), "{art}");
        }
    }
}
