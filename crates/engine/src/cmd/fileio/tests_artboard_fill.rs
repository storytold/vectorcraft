//! Artboard background colors in output (#4937): raster, PDF, SVG and EPS exports, Export for
//! Screens and print draw each artboard's color behind its art, inside the artboard;
//! `includeArtboardFill: false` (Include Artboard Fill) leaves it out; the editing data keeps it as
//! the artboard's color, not as art.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_artboard_fill.rs");

#[test]
fn the_ai_editing_copy_for_other_apps_draws_the_color_as_the_pages_do() {
    let mut s = session();
    let opts = LoadOptions { native: false, ..Default::default() };
    for (more, fill) in [(json!({}), true), (json!({"includeArtboardFill": false}), false)] {
        let l = load::load_with("a.ai", &file(&mut s, with(json!({"format": "ai"}), &more)), &opts).unwrap();
        assert!(l.editing_data && !l.restored, "{more}: {:?}", l.warnings);
        let names: Vec<String> = l.doc.layers.iter().filter_map(|l| l.name.clone()).collect();
        assert_eq!(names.iter().any(|n| n == "Artboard Fill"), fill, "{more}: {names:?}");
    }
}
