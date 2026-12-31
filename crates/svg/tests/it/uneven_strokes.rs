//! Strokes that a transform scales more in one direction than in the other (#14058): SVG makes them
//! thicker one way than the other. They come in as live strokes with the mean width, and a warning
//! counts and names them where that shows.

use vectorcraft_svg::import_with_report;

/// The warnings about uneven strokes of a drawing `size` large holding `body`.
fn notes(size: f64, body: &str) -> Vec<String> {
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 200 200">{body}</svg>"#);
    let (_, warnings) = import_with_report(&svg).unwrap();
    warnings.into_iter().filter(|w| w.contains("one direction")).collect()
}

/// A circle with stroke attributes `stroke` and id `id` under `transform`.
fn ring(id: &str, transform: &str, stroke: &str) -> String {
    format!(r#"<g transform="{transform}"><circle id="{id}" cx="100" cy="100" r="50" fill="none" stroke="red" {stroke}/></g>"#)
}

#[test]
fn uneven_strokes_are_counted_and_named() {
    let one = notes(200.0, &ring("ring", "scale(1 .3)", r#"stroke-width="20""#));
    assert!(one.len() == 1 && one[0].starts_with("a stroke") && one[0].ends_with(": 'ring'"), "{one:?}");
    // A skew makes a stroke uneven too.
    let skewed = notes(200.0, &ring("ring", "skewX(40)", r#"stroke-width="20""#));
    assert!(skewed.len() == 1, "{skewed:?}");
    // One warning for all of them, which doesn't grow with the file.
    let many: String = (0..50).map(|i| ring(&format!("r{i}"), "scale(1 .3)", r#"stroke-width="20""#)).collect();
    let many = notes(200.0, &many);
    assert!(many.len() == 1 && many[0].starts_with("50 strokes") && many[0].contains("'r0'"), "{many:?}");
    assert!(!many[0].contains("'r49'") && many[0].len() < 200, "{many:?}");
    // A name listed stands for all its strokes, and the ellipsis only for others.
    let twice = |more: &str| {
        let ring = |id: &str| ring(id, "scale(1 .3)", r#"stroke-width="20" data-name="ring""#);
        notes(200.0, &format!("{}{}{more}", ring("r1"), ring("r2")))
    };
    let listed = twice("");
    assert!(listed.len() == 1 && listed[0].starts_with("2 strokes") && listed[0].ends_with(": 'ring'"), "{listed:?}");
    let other = twice(r#"<path transform="scale(1 .3)" d="M10 10H110V80" fill="none" stroke="red" stroke-width="20"/>"#);
    assert!(other.len() == 1 && other[0].starts_with("3 strokes") && other[0].ends_with(": 'ring', …"), "{other:?}");
    // An object without an id is counted, and no made-up id shows.
    let unnamed = notes(200.0, r#"<circle transform="scale(1 .3)" cx="100" cy="100" r="50" stroke="red" stroke-width="20"/>"#);
    assert!(unnamed.len() == 1 && !unnamed[0].contains('\''), "{unnamed:?}");
    // Art of a symbol that a `<use>` can't show as an instance is read twice, and counted once.
    let symbol = format!(
        r##"<symbol id="s" overflow="visible">{}</symbol><use href="#s" transform="scale(2)"/>"##,
        ring("ring", "scale(1 .3)", r#"stroke-width="20""#)
    );
    let symbol = notes(200.0, &symbol);
    assert!(symbol.len() == 1 && symbol[0].starts_with("a stroke"), "{symbol:?}");
    // The stroke `paint-order` puts under type is the object's own, with one width as well.
    let text = r#"<text id="t" transform="scale(1 .3)" y="300" font-size="60" stroke="red" stroke-width="10" paint-order="stroke">Ab</text>"#;
    let text = notes(200.0, text);
    assert!(text.len() == 1 && text[0].ends_with(": 't'"), "{text:?}");
}

#[test]
fn strokes_that_come_in_as_drawn_are_not_noted() {
    let wide = r#"stroke-width="20""#;
    for body in [
        ring("a", "translate(5 5) rotate(30) scale(2)", wide),
        ring("a", "scale(-2 2)", wide),
        ring("a", "scale(1 .3)", r#"stroke-width="20" vector-effect="non-scaling-stroke""#),
        // Also where the stroke can't keep its width, which has a warning of its own.
        format!(
            r##"<defs>{}</defs><use href="#a" transform="scale(1 .3)"/>"##,
            ring("a", "", r#"stroke-width="20" vector-effect="non-scaling-stroke""#)
        ),
        ring("a", "scale(1 .3)", r#"stroke-width="0""#),
        // A dash longer than its path: the line is whole, or left out, under either scale.
        ring("a", "scale(1 .99)", r#"stroke-width="2" stroke-dasharray="1000""#),
        r#"<path transform="scale(1 .99)" d="M10 10H110" stroke="red" stroke-dasharray="1000" stroke-dashoffset="1000"/>"#.to_string(),
        // Uneven inside a symbol, and evened out where it is placed.
        format!(
            r##"<symbol id="s" overflow="visible"><g opacity=".9">{}</g></symbol><use href="#s" transform="scale(1 4)"/>"##,
            ring("a", "scale(1 .25)", wide)
        ),
        // A difference too small to see: in the scale, and in a thin stroke.
        ring("a", "scale(1 .99)", wide),
        ring("a", "scale(1 .7)", r#"stroke-width=".5""#),
        r#"<circle transform="scale(1 .3)" cx="100" cy="100" r="50"/>"#.to_string(),
        // Characters keep the stretch of their text, and their strokes with it.
        r#"<text transform="scale(1 .3)" y="300" font-size="60" stroke="red" stroke-width="10">Ab</text>"#.to_string(),
    ] {
        let found = notes(200.0, &body);
        assert!(found.is_empty(), "{body}: {found:?}");
    }
}

/// What shows depends on the size of the stroke in the drawing, not on the units the file uses, up
/// to half a point, which shows in a drawing of any size.
#[test]
fn an_uneven_stroke_shows_at_the_size_of_the_drawing() {
    let (seen, thin) = (ring("a", "scale(1 .7)", r#"stroke-width="4""#), ring("a", "scale(1 .7)", r#"stroke-width=".5""#));
    for size in [16.0, 200.0, 500.0] {
        assert_eq!((notes(size, &seen).len(), notes(size, &thin).len()), (1, 0), "{size}");
    }
    assert_eq!(notes(4000.0, &thin).len(), 1, "a stroke 10 pt wide");
    // Dashes come in longer or shorter than they are drawn, however thin the stroke is.
    assert_eq!(notes(200.0, &ring("a", "scale(1 .7)", r#"stroke-width=".5" stroke-dasharray="30 10""#)).len(), 1);
}

/// One that starts or ends on its path shows, wherever the pattern starts.
#[test]
fn a_dash_that_ends_on_its_path_is_measured() {
    let line = |dashes: &str| format!(r#"<path transform="scale(1 .7)" d="M10 10H110" stroke="red" stroke-width=".5" {dashes}/>"#);
    for (dashes, noted) in [
        (r#"stroke-dasharray="1000""#, false),
        (r#"stroke-dasharray="1000" stroke-dashoffset="950""#, true),
        (r#"stroke-dasharray="1000" stroke-dashoffset="-50""#, true),
        (r#"stroke-dasharray="60 20""#, true),
        // Only a short dash is drawn, before a gap longer than the path.
        (r#"stroke-dasharray=".1 1000""#, false),
        // Whole in the file, and cut as it comes in: the dash is shorter there.
        (r#"stroke-dasharray="110 110""#, true),
        (r#"stroke-dasharray="130 130""#, false),
        // usvg reads this offset as infinite.
        (r#"stroke-dasharray="5" stroke-dashoffset="1e39""#, false),
    ] {
        assert_eq!(!notes(200.0, &line(dashes)).is_empty(), noted, "{dashes}");
    }
    // Dashes start again on each subpath: two whole lines, together longer than the dash.
    let two =
        |dash: f64| format!(r#"<path transform="scale(1 .7)" d="M10 10H70M10 20H70" stroke="red" stroke-width=".5" stroke-dasharray="{dash}"/>"#);
    assert_eq!((notes(200.0, &two(100.0)).len(), notes(200.0, &two(50.0)).len()), (0, 1));
}

/// A shape that can't keep its non-scaling stroke has a warning of its own, and hides no other.
#[test]
fn a_reused_non_scaling_stroke_hides_no_uneven_one() {
    let reused = r##"<defs><path id="tick" d="M0 0H20" stroke="#000" stroke-width="20" vector-effect="non-scaling-stroke"/></defs><use href="#tick" transform="scale(1 .3)"/>"##;
    assert!(notes(200.0, reused).is_empty());
    let found = notes(200.0, &format!(r#"{reused}<path transform="scale(1 .3)" d="M10 10H110V80" fill="none" stroke="red" stroke-width="20"/>"#));
    assert!(found.len() == 1 && found[0].starts_with("a stroke") && !found[0].contains('\''), "{found:?}");
    // Nor does it hide that of a shape an entity holds.
    let uneven = "<path transform='scale(1 .3)' d='M10 10H110V80' fill='none' stroke='red' stroke-width='20'/>";
    let svg = format!(
        r#"<!DOCTYPE svg [<!ENTITY r "{uneven}">]><svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 200 200">{reused}&r;</svg>"#
    );
    let (_, warnings) = import_with_report(&svg).unwrap();
    assert_eq!(warnings.into_iter().filter(|w| w.contains("one direction")).collect::<Vec<_>>(), found);
    let tile = r#"<!ENTITY p "<pattern id='a' width='4' height='4'><path d='M0 0H3' stroke='red' vector-effect='non-scaling-stroke'/></pattern>">"#;
    assert!(
        import_with_report(&format!(r#"<!DOCTYPE svg [{tile}]><svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">&p;</svg>"#)).is_ok()
    );
}

/// Strokes in a pattern or symbol are measured at the size they are placed at, the largest one for a
/// pattern used several times.
#[test]
fn uneven_strokes_in_patterns_and_symbols_are_measured_where_they_are_placed() {
    let fine = r#"<path id="p" transform="scale(1 .3)" d="M0 0H3V9" fill="none" stroke="red" stroke-width=".05"/>"#;
    let pattern = |xf: &str| {
        let tile = |id: &str, rest: &str| format!(r#"<pattern id="{id}" patternUnits="userSpaceOnUse" width="4" height="4" {rest}</pattern>"#);
        format!(r##"{}<rect width="200" height="200" fill="url(#a)"/>"##, tile("a", &format!(r#"patternTransform="{xf}">{fine}"#)))
    };
    let symbol = |xf: &str| format!(r##"<symbol id="s" overflow="visible">{fine}</symbol><use href="#s" transform="{xf}"/>"##);
    for (placed, large) in [("scale(1)", 0), ("scale(100)", 1)] {
        assert_eq!(notes(200.0, &pattern(placed)).len(), large, "pattern {placed}");
        assert_eq!(notes(200.0, &symbol(placed)).len(), large, "symbol {placed}");
    }
    // A small and then a large shape with one pattern in their own space.
    let twice = |size: &str| {
        let shape = |xf: &str| format!(r##"<g transform="{xf}"><rect width="2" height="2" fill="url(#a)"/></g>"##);
        let tile = format!(r#"<pattern id="a" patternUnits="userSpaceOnUse" width="4" height="4">{fine}</pattern>"#);
        notes(200.0, &format!("{tile}{}{}", shape("scale(1)"), shape(size)))
    };
    assert!(twice("scale(2)").is_empty());
    assert_eq!(twice("scale(100)").len(), 1);
}

/// A saved guide in a layer with a filter has the art read once before the import: its strokes count
/// once all the same.
#[test]
fn art_read_before_the_import_counts_once() {
    let settings = r#"<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="12" layer="Destination"/></vc:settings></metadata>"#;
    let layers = r##"<defs><filter id="Blur" filterUnits="userSpaceOnUse" x="0" y="0" width="10" height="10"><feGaussianBlur stdDeviation="2"/></filter></defs><g id="Parent"><g id="First" data-name="Destination" data-vc-layer="sublayer" filter="url(#Blur)"><rect width="20" height="20"/></g><g id="Second" data-name="Destination" data-vc-layer="sublayer"/></g>"##;
    let found = notes(200.0, &format!("{settings}{layers}{}", ring("ring", "scale(1 .3)", r#"stroke-width="20""#)));
    assert!(found.len() == 1 && found[0].starts_with("a stroke"), "{found:?}");
}
