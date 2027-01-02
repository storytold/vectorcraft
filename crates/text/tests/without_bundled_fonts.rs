//! The `bundled-fonts` feature turned off, as by an embedder that supplies its own fonts at run
//! time: a database starts without the bundled fonts, text in no font lays out with no glyphs
//! instead of failing, and the fonts added later are used. Run with
//! `cargo test -p vectorcraft-text --no-default-features --test without_bundled_fonts`.
#![cfg(not(feature = "bundled-fonts"))]
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kurbo::Point;
use vectorcraft_doc::CharStyle;
use vectorcraft_text::{CRAFT_FONTS, FALLBACK_FAMILY, FontDb, TextObject, layout};

#[test]
fn fonts_come_from_the_embedder() {
    // No system fonts, as on the web.
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    let families = db.families();
    for bundled in ["Source Sans 3", "Source Serif 4", "Inter", "JetBrains Mono"] {
        assert!(!families.iter().any(|f| f == bundled), "{bundled} is bundled: {families:?}");
    }
    let t = TextObject::point(Point::ZERO, "Hello", CharStyle { size: 24.0, ..CharStyle::default() });
    if CRAFT_FONTS.is_empty() {
        assert!(families.is_empty(), "{families:?}");
        assert!(db.face(FALLBACK_FAMILY, "Regular").is_none());
        assert!(layout(&db, &t).glyphs.is_empty(), "no font, no glyphs");
    }
    // The embedder adds its fonts: text lays out in them, and a family the database lacks (the
    // default style's Source Sans 3 too) falls back to them.
    // The crate's folder where the test runs, which a test archive can take to another machine.
    let krate = std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    let font = |file: &str| std::fs::read(std::path::Path::new(&krate).join("../../assets/fonts").join(file)).unwrap();
    assert_eq!(db.add_font(font("Inter-Regular.ttf")), 1);
    assert!(db.families().iter().any(|f| f == "Inter"));
    if CRAFT_FONTS.is_empty() {
        assert_eq!(db.face("No Such Font", "Regular").unwrap().family, "Inter");
    }
    let l = layout(&db, &t);
    assert_eq!(l.glyphs.len(), 5);
    assert!(l.glyphs.iter().all(|g| g.advance > 0.0));
    // With Source Sans 3 added, the usual fallback is back.
    assert_eq!(db.add_font(font("SourceSans3-Regular.ttf")), 1);
    assert_eq!(db.face("No Such Font", "Regular").unwrap().family, FALLBACK_FAMILY);
}

/// With no face to draw type in meanwhile, type set in a family a host's font index lists still asks
/// for its face (RFC-0034): an embedder that supplies every font gets them.
#[test]
fn type_asks_the_host_for_its_face_with_no_face_loaded() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    if !CRAFT_FONTS.is_empty() {
        return;
    }
    let sha256 = craft_font_store::sha256_hex(b"inter");
    let index = format!(
        r#"{{"schema": 1, "version": "1.0", "source": "test-host", "commit": "0000000000000000000000000000000000000000",
            "source_info": {{"id": "test-host", "name": "A test's fonts", "file_urls": ["https://fonts.test/{{path}}"]}},
            "families": [{{"family": "Inter", "license": "OFL", "files": [{{"path": "i/Inter.ttf", "size": 5, "sha256": "{sha256}", "style": "normal", "weight": 400}}]}}]}}"#
    );
    db.set_host_indexes(vec![("page".into(), index.into_bytes())]).unwrap();
    let style = CharStyle { font_family: "Inter".into(), font_style: "Regular".into(), ..CharStyle::default() };
    assert!(db.style_face(&style).is_none(), "no face meanwhile");
    assert_eq!(db.take_face_requests(usize::MAX).iter().map(|r| r.family.as_str()).collect::<Vec<_>>(), ["Inter"]);
}
