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

/// Many library patterns whose art links to global colors are added with a few reads of the names in the
/// document and in the library, whichever of the two holds many others. Each color goes behind the swatch
/// of its pattern, or into its color group when that is picked, and the next call finds them all.
#[test]
fn library_patterns_that_bring_colors_are_added_with_a_few_reads_of_the_names() {
    use crate::Session;
    use crate::cmd::clipboard::resources::counts::names_read;
    use serde_json::{Value, json};
    use vectorcraft_color::{Color, Paint, Swatch, SwatchGroup};
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{Appearance, Document, Node, PatternDef};
    const N: usize = 40;
    const OTHERS: usize = 300;
    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }
    /// Pattern `name` of a square in `paint`.
    fn pattern(d: &mut Document, name: &str, paint: Paint) -> PatternDef {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(paint, Paint::None, 0.0));
        let tile = craft_geom::Rect::new(0.0, 0.0, 8.0, 8.0);
        PatternDef { tile, ..PatternDef::new(name, vec![std::sync::Arc::new(square)]) }
    }
    fn add_others(s: &mut Session) {
        s.edit("Others", |d, _| {
            for i in 0..OTHERS {
                let other = pattern(d, &format!("Other{i}"), Paint::solid(Color::BLACK));
                d.patterns.push(other);
                let paint = Paint::solid(Color::rgb8(0, (i / 256) as u8, (i % 256) as u8));
                d.swatches.push(Swatch { name: format!("Shade{i}"), paint, global: false, spot: false });
            }
            Ok(())
        })
        .unwrap();
    }
    let doc = |s: &Session| s.doc().unwrap().doc.clone();
    let color = |i: usize| Color::rgb8(i as u8, 0x34, 0x56);
    let swatches: Vec<String> = (0..N).flat_map(|i| [format!("Tiles{i}"), format!("Ink{i}")]).collect();
    // Each pattern swatch is picked before its color, and every second color with its color group.
    let picks: Vec<String> = (0..N).flat_map(|i| [format!("Tiles{i}"), if i % 2 == 0 { format!("Ink{i}") } else { format!("Inks{i}") }]).collect();
    for others_in_library in [false, true] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        s.edit("Patterns", |d, _| {
            for i in 0..N {
                let (ink, squares) = (format!("Ink{i}"), format!("Squares{i}"));
                let own = pattern(d, &squares, Paint::Solid { color: color(i), swatch: Some(ink.clone()), tint: 1.0 });
                d.patterns.push(own);
                d.swatches.push(Swatch { name: format!("Tiles{i}"), paint: pattern_paint(&squares), global: false, spot: false });
                let ink = Swatch { name: ink, paint: Paint::solid(color(i)), global: true, spot: false };
                if i % 2 == 0 {
                    d.swatches.push(ink);
                } else {
                    d.swatch_groups.push(SwatchGroup { name: format!("Inks{i}"), swatches: vec![ink] });
                }
            }
            Ok(())
        })
        .unwrap();
        if others_in_library {
            add_others(&mut s);
        }
        let library = doc(&s);
        let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
        let id = run(&mut s, "swatch.library.load", json!({"dataBase64": b64, "name": "Squares.vectorcraft"}))["library"].clone();
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        if !others_in_library {
            add_others(&mut s);
        }
        let had = doc(&s);
        // What one read of all the lists takes.
        let held: usize = [&library, &had].iter().map(|d| d.swatches_iter().count() + d.patterns.len()).sum();
        let before = names_read();
        let r = run(&mut s, "swatch.library.add", json!({"library": id, "names": picks}));
        let read = names_read() - before;
        assert!(read <= 4 * held, "{read} names read for lists of {held}, others in the library: {others_in_library}");
        assert_eq!((&r["added"], &r["existing"]), (&json!(swatches), &json!([])), "{r}");
        let d = doc(&s);
        let ungrouped: Vec<String> = d.swatches.iter().skip(had.swatches.len()).map(|w| w.name.clone()).collect();
        let in_groups = |name: &String| name.strip_prefix("Ink").and_then(|i| i.parse().ok()).is_some_and(|i: usize| i % 2 == 1);
        assert_eq!(ungrouped, swatches.iter().filter(|name| !in_groups(name)).cloned().collect::<Vec<_>>());
        let groups: Vec<(String, Vec<String>)> = d
            .swatch_groups
            .iter()
            .skip(had.swatch_groups.len())
            .map(|g| (g.name.clone(), g.swatches.iter().map(|w| w.name.clone()).collect()))
            .collect();
        assert_eq!(groups, (1..N).step_by(2).map(|i| (format!("Inks{i}"), vec![format!("Ink{i}")])).collect::<Vec<_>>());
        // The name of each pattern with the swatch and the color of its square.
        let filled = |p: &PatternDef| {
            let Paint::Solid { color, swatch, .. } = p.art[0].appearance.fill_paint() else { panic!("{} is filled with a color", p.name) };
            (p.name.clone(), swatch, color.to_hex())
        };
        let brought: Vec<(String, Option<String>, String)> = d.patterns.iter().skip(had.patterns.len()).map(filled).collect();
        assert_eq!(brought, (0..N).map(|i| (format!("Squares{i}"), Some(format!("Ink{i}")), color(i).to_hex())).collect::<Vec<_>>());
        let before = names_read();
        let again = run(&mut s, "swatch.library.add", json!({"library": id, "names": picks}));
        let read = names_read() - before;
        assert!(read <= 4 * held, "{read} names read for lists of {held} to find them, others in the library: {others_in_library}");
        assert_eq!((&again["added"], &again["existing"]), (&json!([]), &json!(swatches)), "{again}");
        assert_eq!(doc(&s), d);
    }
}
