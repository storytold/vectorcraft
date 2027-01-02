//! The size of the app's icons: each drawing of `assets/icons` fills its box of [`BOX`] units and stays inside it.
//!
//! The drawing is rendered with the line widths of its file, so lines, line ends and clip paths count.

use std::collections::BTreeSet;
use std::ops::Range;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Tree};

use super::DRAWINGS;
use crate::test_lint::parallel;

/// The side of an icon's box, in the units of its `viewBox`.
const BOX: u32 = 24;

/// The least length of the longer side of an icon's ink, in units. Lucide icons keep 2 units clear on each side.
const LEAST: u32 = 20;

/// The pixels a unit is rendered with. Ink is measured in whole pixels, rounded outward.
const PIXELS: u32 = 10;

/// The units rendered around the box, where ink past the box is found.
const AROUND: u32 = 12;

/// Drawings whose ink is smaller than [`LEAST`] by design.
pub(super) struct Small {
    why: &'static str,
    /// The names, without `.svg`.
    names: &'static [&'static str],
}

/// The app's drawings that are small by design. Every other drawing needs [`LEAST`] units.
pub(super) const SMALL: &[Small] = &[
    Small { why: "a chevron beside a label or a list", names: &["chevron-down", "chevron-left", "chevron-right", "chevrons-left", "chevrons-right"] },
    Small { why: "a plain sign", names: &["minus", "plus", "x"] },
    Small { why: "the dots or the lines of a menu button", names: &["ellipsis", "menu"] },
    Small { why: "a plain arrow that shows a direction", names: &["dc-arrow-down", "dc-arrow-left", "dc-arrow-right", "dc-arrow-up"] },
    Small { why: "the small picture at one end of a zoom slider", names: &["dc-zoom-small"] },
    Small {
        why: "the path of dc-stroke-outside at the same size, with a stroke that adds less to it",
        names: &["dc-stroke-center", "dc-stroke-inside"],
    },
    Small { why: "the fill inside the lines of dc-shared-points", names: &["dc-shared-points-fill"] },
    Small {
        why: "Auriga's drawing, kept at the size the artist gave it",
        names: &[
            "dc-pathtools-remove-keep-shape",
            "dc-quick-pen-arc-larger",
            "dc-rotate-tool",
            "dc-rotate-view-reset",
            "dc-select-by-path",
            "dc-simplify-anchors",
            "dc-switch-units",
            "dc-variable-bind",
        ],
    },
];

/// The one drawing without ink, for an empty place in a row of icons.
const BLANK: &str = "dc-blank";

/// What is wrong with the size of the drawings, given as path and text, and with the entries of `small`.
pub(super) fn hits(drawings: &[(String, String)], small: &[Small]) -> Vec<String> {
    let mut hits: Vec<String> = parallel::map(drawings, |(path, svg)| hit(path, svg, small)).into_iter().flatten().collect();
    let names: BTreeSet<&str> = drawings.iter().map(|(path, _)| name(path)).collect();
    let listed = small.iter().flat_map(|entry| entry.names);
    hits.extend(
        listed
            .filter(|listed| !names.contains(*listed))
            .map(|gone| format!("`{gone}` is in `SMALL` of {}, but {DRAWINGS}{gone}.svg does not exist. Remove the entry", file!())),
    );
    hits
}

/// The name of the drawing at `path`.
fn name(path: &str) -> &str {
    let file = path.strip_prefix(DRAWINGS).unwrap_or(path);
    file.strip_suffix(".svg").unwrap_or(file)
}

/// What is wrong with the size of one drawing.
fn hit(path: &str, svg: &str, small: &[Small]) -> Option<String> {
    let [across, down] = match ink(svg) {
        Ok(ink) => ink,
        Err(problem) => return Some(format!("{path}: {problem}")),
    };
    if across.is_empty() {
        return (name(path) != BLANK).then(|| format!("{path}: the drawing has no ink"));
    }
    let inside = AROUND * PIXELS..(AROUND + BOX) * PIXELS;
    let units = |pixels: u32| f64::from(pixels) / f64::from(PIXELS);
    if [&across, &down].iter().any(|ink| ink.start < inside.start || ink.end > inside.end) {
        let place = |ink: &Range<u32>| [ink.start, ink.end].map(|at| units(at) - f64::from(AROUND));
        let ([left, right], [top, bottom]) = (place(&across), place(&down));
        return Some(format!(
            "{path}: the ink runs from {left:.1} to {right:.1} across and from {top:.1} to {bottom:.1} down, past the box of 0 to {BOX}"
        ));
    }
    let long = across.len().max(down.len());
    let fills = long >= (LEAST * PIXELS) as usize;
    let entry = small.iter().find(|entry| entry.names.contains(&name(path)));
    match entry {
        None if !fills => Some(format!(
            "{path}: the ink is {:.1} by {:.1} units, and its longer side needs at least {LEAST} of {BOX}. \
             Enlarge the drawing, or list a symbol that is small by design in `SMALL` of {}",
            units(across.end - across.start),
            units(down.end - down.start),
            file!()
        )),
        Some(entry) if fills => {
            Some(format!("{path}: the drawing fills its box, but `SMALL` of {} lists it as small ({}). Remove the entry", file!(), entry.why))
        }
        _ => None,
    }
}

/// The columns and the rows of the rendered square that have ink. They count from [`AROUND`] units before the box.
/// Both are empty for a drawing without ink. A shape that reaches past the rendered square is an error.
fn ink(svg: &str) -> Result<[Range<u32>; 2], String> {
    // The app's icons show no `<image>`.
    let no_images = ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) };
    let options = Options { image_href_resolver: no_images, ..Options::default() };
    let tree = Tree::from_str(svg, &options).map_err(|e| format!("the drawing is not read ({e})"))?;
    let size = tree.size();
    if [size.width(), size.height()] != [BOX as f32; 2] {
        return Err(format!("the drawing is {} by {} units instead of {BOX} by {BOX}", size.width(), size.height()));
    }
    if !tree.filters().is_empty() {
        return Err("the drawing has a filter, whose ink is not measured. Draw it with shapes".to_owned());
    }
    // Clipped parts count here, so a clipped shape has to end within the rendered square too.
    let shapes = tree.root().abs_stroke_bounding_box();
    let (from, to) = (-(AROUND as f32), (BOX + AROUND) as f32);
    if shapes.left() < from || shapes.top() < from || shapes.right() > to || shapes.bottom() > to {
        return Err(format!("a shape reaches more than {AROUND} units past the box of 0 to {BOX}. Remove it, or shorten it when it is clipped"));
    }
    let side = (BOX + 2 * AROUND) * PIXELS;
    let mut picture = Pixmap::new(side, side).ok_or("the size of the rendered square is not valid")?;
    let (scale, start) = (PIXELS as f32, (AROUND * PIXELS) as f32);
    resvg::render(&tree, Transform::from_row(scale, 0.0, 0.0, scale, start, start), &mut picture.as_mut());
    let (mut across, mut down) = (side..0, side..0);
    for (pixel, at) in picture.pixels().iter().zip(0..) {
        if pixel.alpha() > 0 {
            let (x, y) = (at % side, at / side);
            across = across.start.min(x)..across.end.max(x + 1);
            down = down.start.min(y)..down.end.max(y + 1);
        }
    }
    Ok(if across.is_empty() { [0..0, 0..0] } else { [across, down] })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drawing of the box with `body` in it.
    fn drawing(name: &str, body: &str) -> (String, String) {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">{body}</svg>"#
        );
        (format!("{DRAWINGS}{name}.svg"), svg)
    }

    /// What the check says of the drawing `dot` with `body`, when `dot` is not listed as small.
    fn said(body: &str) -> Vec<String> {
        hits(&[drawing("dot", body)], &[])
    }

    /// The one entry for the drawing `dot`.
    const DOT: &[Small] = &[Small { why: "a dot", names: &["dot"] }];

    #[test]
    fn the_line_width_counts_and_the_longer_side_decides() {
        // The line adds 1 unit on each side: 20 by 6 units, then 19 by 6.
        assert_eq!(said(r#"<path d="M3 10H21V14H3Z"/>"#), Vec::<String>::new());
        let short = said(r#"<path d="M3 10H20V14H3Z"/>"#);
        assert_eq!(short.len(), 1);
        assert!(short[0].starts_with("assets/icons/dot.svg: the ink is 19.0 by 6.0 units"), "{short:?}");
    }

    #[test]
    fn ink_past_the_box_is_found_unless_it_is_clipped() {
        let past = said(r#"<path d="M0 2V22"/>"#);
        assert_eq!(past.len(), 1);
        assert!(past[0].contains("from -1.0 to 1.0 across and from 2.0 to 22.0 down"), "{past:?}");
        let clipped = r#"<clipPath id="box"><path d="M0 0H24V24H0Z"/></clipPath><path d="M0 2V22" clip-path="url(#box)"/>"#;
        assert_eq!(said(clipped), Vec::<String>::new());
    }

    #[test]
    fn a_shape_far_from_the_box_is_found() {
        let clip = r#"<clipPath id="box"><path d="M0 0H24V24H0Z"/></clipPath>"#;
        for far in ["M80 12H82", "M-60 12H-58", "M12 80V82", "M12 -60V-58"] {
            for clipped in ["", r##"clip-path="url(#box)""##] {
                let found = said(&format!(r#"{clip}<path d="M1 12H23"/><path d="{far}" {clipped}/>"#));
                assert_eq!(found.len(), 1, "{far} {clipped}");
                assert!(found[0].contains("a shape reaches more than 12 units past the box"), "{far} {clipped}: {found:?}");
            }
        }
    }

    #[test]
    fn an_image_is_no_ink() {
        let image = "<svg xmlns='http://www.w3.org/2000/svg' width='22' height='22'><path d='M0 0H22V22H0Z'/></svg>";
        let href = image.bytes().map(|byte| format!("%{byte:02X}")).collect::<String>();
        let found = said(&format!(r#"<image x="1" y="1" width="22" height="22" href="data:image/svg+xml,{href}"/>"#));
        assert_eq!(found, ["assets/icons/dot.svg: the drawing has no ink"]);
    }

    #[test]
    fn a_filter_is_found() {
        let filter = r#"<filter id="copy" x="0" y="0" width="99" height="24" filterUnits="userSpaceOnUse"><feOffset dx="60"/></filter>"#;
        let found = said(&format!(r##"{filter}<path d="M1 12H23"/><path d="M1 9H23" filter="url(#copy)"/>"##));
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("the drawing has a filter"), "{found:?}");
    }

    #[test]
    fn a_small_symbol_needs_its_entry_and_an_entry_its_small_symbol() {
        let small = [drawing("dot", r#"<path d="M11 12H13"/>"#)];
        assert_eq!(hits(&small, &[]).len(), 1);
        assert_eq!(hits(&small, DOT), Vec::<String>::new());

        let large = hits(&[drawing("dot", r#"<path d="M1 12H23"/>"#)], DOT);
        assert_eq!(large.len(), 1);
        assert!(large[0].contains("lists it as small (a dot)"), "{large:?}");

        let gone = hits(&[], DOT);
        assert_eq!(gone.len(), 1);
        assert!(gone[0].contains("assets/icons/dot.svg does not exist"), "{gone:?}");
    }

    #[test]
    fn an_entry_does_not_allow_ink_past_the_box() {
        let past = hits(&[drawing("dot", r#"<path d="M23 12H25"/>"#)], DOT);
        assert_eq!(past.len(), 1);
        assert!(past[0].contains("past the box"), "{past:?}");
    }

    #[test]
    fn a_drawing_without_ink_or_with_another_box_is_found() {
        let empty = [drawing("dot", "")];
        let no_ink = ["assets/icons/dot.svg: the drawing has no ink"];
        assert_eq!(hits(&empty, &[]), no_ink);
        assert_eq!(hits(&empty, DOT), no_ink, "an entry of a small symbol does not allow an empty drawing");
        assert_eq!(hits(&[drawing(BLANK, "")], &[]), Vec::<String>::new());

        let (path, svg) = drawing("dot", r#"<path d="M1 12H23"/>"#);
        let other = hits(&[(path.clone(), svg.replace("24", "32"))], &[]);
        assert_eq!(other, [format!("{path}: the drawing is 32 by 32 units instead of 24 by 24")]);
        let unread = hits(&[(path, "<svg".to_owned())], &[]);
        assert_eq!(unread.len(), 1);
        assert!(unread[0].contains("the drawing is not read"), "{unread:?}");
    }
}
