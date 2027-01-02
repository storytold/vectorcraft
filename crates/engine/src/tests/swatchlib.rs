//! Swatch libraries: listing, reading, adding to the document (deduped, one undo step, applied)
//! and Default Swatches.

/// #3602: a library titled with a Windows device name is saved under a name that is not one.
#[test]
fn a_library_file_name_is_never_a_windows_device_name() {
    use crate::cmd::swatchlib::library_file_name;
    for (title, ext) in [
        ("CON", "json"),
        ("nul", "json"),
        ("Com1", "acb"),
        ("LPT9", "ase"),
        ("aux.", "json"),
        ("CON.txt", "json"),
        ("nul.tar.gz", "acb"),
        ("COM¹", "json"),
        ("lpt³.x", "ase"),
    ] {
        let file = library_file_name(title, ext);
        assert!(!crate::file_access::is_device_name(&file), "{title}: {file}");
        assert!(
            file.ends_with(&format!(".{ext}"))
                && file.to_ascii_lowercase().starts_with(&title.split('.').next().unwrap_or_default().to_ascii_lowercase()),
            "{title}: {file}"
        );
    }
    assert_eq!(library_file_name("Console", "json"), "Console.json");
    assert_eq!(library_file_name("COM10", "json"), "COM10.json");
}

/// Many pattern swatches added in one call each come in with their pattern, and are found again by the
/// next call. The index their swatches are found in takes the document's swatches once for all of them,
/// and then those that come in.
#[test]
fn many_library_patterns_are_added_with_one_index_of_the_swatches() {
    use crate::Session;
    use crate::cmd::swatchlib::counts::swatches_noted;
    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::pattern::pattern_paint;
    const N: usize = 40;
    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }
    let doc = |s: &Session| s.doc().unwrap().doc.clone();
    let names: Vec<String> = (0..N).map(|i| format!("Tiles{i}")).collect();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s.edit("Patterns", |d, _| {
        for (i, name) in names.iter().enumerate() {
            let black = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
            let square = std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), square, black));
            let tile = craft_geom::Rect::new(0.0, 0.0, 8.0 + i as f64, 8.0);
            let pattern = format!("Squares{i}");
            d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(&pattern, vec![square]) });
            d.swatches.push(vectorcraft_color::Swatch { name: name.clone(), paint: pattern_paint(&pattern), global: false, spot: false });
        }
        Ok(())
    })
    .unwrap();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let (had, had_patterns) = (doc(&s).swatches_iter().count(), doc(&s).patterns.len());
    let before = swatches_noted();
    let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
    // The document's, the swatch each pattern brings, and the library swatch that takes its place.
    let noted = swatches_noted() - before;
    assert!(noted <= had + 2 * N, "{noted} swatches indexed");
    assert_eq!((&r["added"], &r["existing"]), (&json!(names), &json!([])), "{r}");
    assert_eq!(doc(&s).swatches.iter().rev().take(N).rev().map(|w| w.name.clone()).collect::<Vec<_>>(), names);
    assert_eq!((doc(&s).swatches_iter().count(), doc(&s).patterns.len()), (had + N, had_patterns + N));
    let before = swatches_noted();
    let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": names}));
    let noted = swatches_noted() - before;
    assert!(noted <= had + N, "{noted} swatches indexed");
    assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(names)), "{again}");
}
