//! SVG path parsing with a work bound for arc conversion.

use craft_geom::BezPath;
use craft_svg::path_data::parse_path_with_quads;
use craft_svg::prefix_path::{MAX_PATH_ELEMENTS, parse_path_data_bounded};

/// Parse SVG path data while limiting the work needed to expand elliptical arcs.
pub fn parse_svg_path(data: &str) -> Result<BezPath, String> {
    if data.contains(['a', 'A']) { parse_arcs(data, MAX_PATH_ELEMENTS) } else { BezPath::from_svg(data).map_err(|error| error.to_string()) }
}

fn parse_arcs(data: &str, max_elements: usize) -> Result<BezPath, String> {
    // The bounded reader accepts a valid prefix. Validate the complete input first.
    parse_path_with_quads(data).map_err(|error| error.to_string())?;
    let (path, exceeded) = parse_path_data_bounded(data, max_elements);
    if exceeded { Err("SVG path exceeds the path conversion limit".into()) } else { Ok(path) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_arcs_after_shortcuts_and_a_closed_subpath_keep_their_shape() {
        let data = "M5 10 h5 v5 z m15 5 a10 6 15 0 1 15 12";
        let original = BezPath::from_svg(data).unwrap();
        assert_eq!(parse_svg_path(data).unwrap(), original);
    }

    #[test]
    fn ordinary_arc_expansion_is_reported_at_the_limit() {
        let data = "M0 0 A10 10 0 1 1 10 10";
        let elements = parse_svg_path(data).unwrap().elements().len();
        assert!(elements > 2);
        assert!(parse_arcs(data, elements).is_ok());
        assert!(parse_arcs(data, elements - 1).unwrap_err().contains("conversion limit"));
    }

    #[test]
    fn incomplete_arc_commands_are_rejected_without_returning_a_partial_path() {
        assert!(parse_svg_path("M0 0 L5 5 A10").is_err());
    }
}
