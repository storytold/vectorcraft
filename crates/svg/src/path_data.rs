//! SVG path parsing with bounded output.

use craft_geom::BezPath;
use craft_svg::prefix_path::{MAX_PATH_ELEMENTS, parse_path_data_bounded};

/// Parse complete SVG path data, limiting the number of commands and output elements.
/// Paths with arcs allow up to 100,000 elements, with up to four cubics per arc.
/// Paths without arcs allow up to 1,000,000 elements.
pub fn parse_svg_path(data: &str) -> Result<BezPath, String> {
    parse_with_limit(data, MAX_NON_ARC_ELEMENTS)
}

const MAX_NON_ARC_ELEMENTS: usize = 1_000_000;
const CONVERSION_LIMIT: &str = "SVG path exceeds the path conversion limit";

// Match the whitespace accepted by both path readers.
const SVG_SPACE: [char; 5] = [' ', '\t', '\r', '\n', '\x0c'];

/// The prefix reader handles SVG separators while converting arcs. Check the complete
/// command stream separately because that reader intentionally accepts a malformed suffix.
fn validate_commands(data: &str, max_commands: usize) -> Result<bool, String> {
    let invalid = |tail: &str| format!("Invalid SVG path data at byte {}", data.len() - tail.len());
    let mut tail = data.trim_start_matches(SVG_SPACE);
    let mut command = 0;
    let mut commands = 0;
    let mut has_arcs = false;
    while let Some(&first) = tail.as_bytes().first() {
        let explicit = first.is_ascii_alphabetic();
        if explicit {
            command = first.to_ascii_uppercase();
        }
        has_arcs |= command == b'A';
        let limit = if has_arcs { max_commands.min(MAX_PATH_ELEMENTS) } else { max_commands };
        if commands >= limit {
            return Err(CONVERSION_LIMIT.into());
        }
        if commands == 0 && command != b'M' {
            return Err(invalid(tail));
        }

        let arguments = match command {
            b'M' | b'L' | b'T' => 2,
            b'H' | b'V' => 1,
            b'C' => 6,
            b'S' | b'Q' => 4,
            b'A' => 7,
            b'Z' if explicit => 0,
            _ => return Err(invalid(tail)),
        };
        if explicit {
            tail = tail[1..].trim_start_matches(SVG_SPACE);
        }
        for index in 0..arguments {
            if index > 0 {
                tail = skip_comma(tail);
            }
            tail = if command == b'A' && matches!(index, 3 | 4) { tail.strip_prefix(['0', '1']) } else { skip_number(tail) }
                .ok_or_else(|| invalid(tail))?
                .trim_start_matches(SVG_SPACE);
        }
        // Like the numeric parser, allow a comma after the last number before the next command.
        if arguments > 0 {
            tail = skip_comma(tail);
        }
        commands += 1;
    }
    Ok(has_arcs)
}

fn skip_comma(tail: &str) -> &str {
    tail.strip_prefix(',').map_or(tail, |rest| rest.trim_start_matches(SVG_SPACE))
}

fn skip_number(input: &str) -> Option<&str> {
    let digits = |c: char| c.is_ascii_digit();
    let mut tail = input.strip_prefix(['+', '-']).unwrap_or(input).trim_start_matches(digits);
    if let Some(fraction) = tail.strip_prefix('.') {
        tail = fraction.trim_start_matches(digits);
    }
    if let Some(exponent) = tail.strip_prefix(['e', 'E']) {
        tail = exponent.strip_prefix(['+', '-']).unwrap_or(exponent).trim_start_matches(digits);
    }
    let (number, tail) = input.split_at(input.len() - tail.len());
    number.parse::<f64>().ok().filter(|value| value.is_finite()).map(|_| tail)
}

fn parse_with_limit(data: &str, max_elements: usize) -> Result<BezPath, String> {
    let has_arcs = validate_commands(data, max_elements)?;

    if has_arcs {
        let (path, exceeded) = parse_path_data_bounded(data, max_elements.min(MAX_PATH_ELEMENTS));
        return if exceeded { Err(format!("{CONVERSION_LIMIT} or contains non-finite geometry")) } else { Ok(path) };
    }

    // Preserve the non-arc reader's move-only subpaths and Bézier handles.
    let path = BezPath::from_svg(data).map_err(|error| error.to_string())?;
    if path.elements().len() > max_elements {
        return Err(CONVERSION_LIMIT.into());
    }
    if !path.is_finite() {
        return Err("SVG path contains non-finite geometry".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{PathEl, Point, Shape};

    #[test]
    fn relative_arcs_after_shortcuts_and_a_closed_subpath_keep_their_shape() {
        let relative = parse_svg_path("M5 10 h5 v5 z m15 5 a10 6 15 0 1 15 12").unwrap();
        let absolute = parse_svg_path("M5 10 L10 10 L10 15 Z M20 15 A10 6 15 0 1 35 27").unwrap();
        assert_eq!(relative, absolute);
        assert!(matches!(relative.elements().last(), Some(PathEl::CurveTo(_, _, end)) if *end == Point::new(35.0, 27.0)));
    }

    #[test]
    fn small_positive_arc_radii_are_corrected_before_degeneracy_checks() {
        let arc = parse_svg_path("M0 0 A0.000001 0.000001 0 0 1 100 0").unwrap();
        assert!(matches!(arc.elements(), [PathEl::MoveTo(_), PathEl::CurveTo(..), PathEl::CurveTo(..)]));
        assert!((arc.bounding_box().height() - 50.0).abs() < 1e-9);

        let line = parse_svg_path("M0 0 A0 0.000001 0 0 1 100 0 A10 10 0 0 1 100 0").unwrap();
        assert_eq!(line.elements(), &[PathEl::MoveTo(Point::ORIGIN), PathEl::LineTo(Point::new(100.0, 0.0))]);
    }

    #[test]
    fn a_large_quarter_turn_uses_one_cubic() {
        let arc = parse_with_limit("M0 0 A10000 10000 0 0 1 10000 10000", 2).unwrap();
        assert!(matches!(arc.elements(), [PathEl::MoveTo(_), PathEl::CurveTo(..)]));
    }

    #[test]
    fn the_final_arc_cubic_ends_exactly_at_the_supplied_point() {
        let arc = parse_svg_path("M0 0 A10 10 0 0 1 20 0").unwrap();
        assert!(matches!(arc.elements().last(), Some(PathEl::CurveTo(_, _, end)) if *end == Point::new(20.0, 0.0)));
    }

    #[test]
    fn arc_flags_accept_whitespace_before_commas() {
        let expected = parse_svg_path("M0 0 A10 10 0 0 1 20 0").unwrap();
        for data in ["M0 0 A10 10 0 0 , 1 20 0", "M0 0 A10 10 0 0 1 , 20 0", "M0 0 a10 10 0 0\t,1\r\n,20 0", "M0 0 A10 10 0 0120 0"] {
            assert_eq!(parse_svg_path(data).unwrap_or_else(|error| panic!("{data}: {error}")), expected);
        }
        let repeated = parse_svg_path("M0 0 a10 10 0 0120 0 10 10 0 0 , 1 , 20 0").unwrap();
        assert_eq!(repeated, parse_svg_path("M0 0 A10 10 0 0 1 20 0 A10 10 0 0 1 40 0").unwrap());
        assert!(parse_svg_path("M0 0 A10 10 0 0 , , 1 20 0").is_err());
    }

    #[test]
    fn ordinary_arc_expansion_is_reported_at_the_limit() {
        let data = "M0 0 A10 10 0 1 1 10 10";
        let elements = parse_svg_path(data).unwrap().elements().len();
        assert!(elements > 2);
        assert!(parse_with_limit(data, elements).is_ok());
        assert!(parse_with_limit(data, elements - 1).unwrap_err().contains("conversion limit"));
    }

    #[test]
    fn terminal_close_fits_at_the_arc_element_cap() {
        let lines = "h1 ".repeat(MAX_PATH_ELEMENTS - 4);
        let data = format!("M0 0 A10 10 0 0 1 20 0 {lines}Z");
        let path = parse_svg_path(&data).unwrap();
        assert_eq!(path.elements().len(), MAX_PATH_ELEMENTS);
        assert_eq!(path.elements().last(), Some(&PathEl::ClosePath));
        assert!(parse_svg_path(&format!("{data} l5 6")).unwrap_err().contains("conversion limit"));

        let continued = parse_svg_path("M0 0 A10 10 0 0 1 20 0 Z l5 6").unwrap();
        assert_eq!(continued.elements()[4..], [PathEl::MoveTo(Point::ORIGIN), PathEl::LineTo(Point::new(5.0, 6.0))]);
    }

    #[test]
    fn large_paths_without_arcs_can_exceed_the_shared_arc_budget() {
        let lines = "h1 ".repeat(MAX_NON_ARC_ELEMENTS - 2);
        let data = format!("M0 0 {lines}Z");
        let path = parse_svg_path(&data).unwrap();
        assert_eq!(path.elements().len(), MAX_NON_ARC_ELEMENTS);
        assert_eq!(path.elements().last(), Some(&PathEl::ClosePath));
        assert!(parse_svg_path(&format!("{data} h1")).unwrap_err().contains("conversion limit"));

        let prefix = "h1 ".repeat(MAX_PATH_ELEMENTS);
        let late_arc = format!("M0 0 {prefix} a1 1 0 0 1 0 0");
        assert!(parse_svg_path(&late_arc).unwrap_err().contains("conversion limit"));
    }

    #[test]
    fn coincident_arcs_count_toward_the_command_cap() {
        let arcs = "a1 1 0 0 1 0 0 ".repeat(MAX_PATH_ELEMENTS - 1);
        let at_cap = format!("M0 0 {arcs}");
        assert!(matches!(parse_svg_path(&at_cap).unwrap().elements(), [PathEl::MoveTo(p)] if *p == Point::ORIGIN));
        assert!(parse_svg_path(&format!("{at_cap} a1 1 0 0 1 0 0")).unwrap_err().contains("conversion limit"));
    }

    #[test]
    fn form_feed_separates_svg_path_arguments() {
        let data = "M0\x0c0 L10 2";
        let expected = BezPath::from_svg("M0 0 L10 2").unwrap();
        assert_eq!(BezPath::from_svg(data).unwrap(), expected);
        assert_eq!(parse_svg_path(data).unwrap(), expected);
    }

    #[test]
    fn malformed_svg_paths_are_rejected_without_returning_a_partial_path() {
        for data in ["M0 0 L5 5 A10", "A10 10 0 0 1 20 0", "M0 0 L5 5 Z 10 20", "M0 0 A10 10 0 0 2 20 0", "M0 0 l1e+ 0", "M0 0 L∞ 1"] {
            assert!(parse_svg_path(data).is_err(), "{data}");
        }
    }

    #[test]
    fn compact_arc_numbers_and_flags_keep_their_boundaries() {
        let compact = parse_svg_path("m.5-.5 a1e1,1E+1,0,01+2.0e1-.5 10 10 0 0 , 1 , 20 0").unwrap();
        let spaced = parse_svg_path("M0.5 -0.5 a10 10 0 0 1 20 -0.5 a10 10 0 0 1 20 0").unwrap();
        assert_eq!(compact, spaced);
    }

    #[test]
    fn paths_without_arcs_also_obey_the_conversion_limit() {
        assert_eq!(parse_with_limit("M1 2", 1).unwrap().elements(), &[PathEl::MoveTo(Point::new(1.0, 2.0))]);
        assert!(parse_with_limit("M0 0 H1 H2", 2).unwrap_err().contains("conversion limit"));

        let after_close = "M0 0 L1 0 Z L2 0";
        assert!(parse_with_limit(after_close, 5).is_ok());
        assert!(parse_with_limit(after_close, 4).unwrap_err().contains("conversion limit"));
    }

    #[test]
    fn resolved_path_coordinates_must_be_finite() {
        assert!(parse_svg_path("M1e308 0 l1e308 0").unwrap_err().contains("non-finite geometry"));
        assert!(parse_svg_path("M1e308 0 a1 1 0 0 1 1e308 0").unwrap_err().contains("non-finite geometry"));
    }
}
