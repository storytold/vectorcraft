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
