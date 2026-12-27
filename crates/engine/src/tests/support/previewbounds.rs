fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A rectangle with a `weight` pt stroke (0: no stroke).
fn rect(s: &mut Session, x: f64, w: f64, weight: f64) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": w, "height": 50}))["id"].as_u64().unwrap());
    if weight > 0.0 {
        run(s, "stroke.set", json!({"weight": weight}));
    } else {
        run(s, "paint.setStroke", json!({"none": true}));
    }
    id
}

fn preview(s: &mut Session, on: bool) {
    run(s, "prefs.set", json!({"key": "usePreviewBounds", "value": on}));
}

/// A 100 pt square at (`x`, 100) without a stroke, with Offset Path 10.
fn offset_square(s: &mut Session, x: f64) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(s, "paint.setStroke", json!({"none": true}));
    run(s, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 10}, "ids": [id.0], "item": null}));
    id
}

/// Holds the fonts, the hyphenation exceptions and the plug-ins steady on other threads: the memo
/// also answers for them ([`vectorcraft_doc::hit::live_inputs`]), and a test that counts what it
/// measures or checks must not count a refresh that another test's change caused.
pub(super) fn steady_live_inputs() -> (vectorcraft_text::test_fonts::SteadyFonts, vectorcraft_plugins::steady::SteadyPlugins) {
    (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins())
}

/// What `run` gives in a run during which no other test read a placed file, which the memo also
/// answers for ([`vectorcraft_doc::placed_document::reads_revision`]).
pub(super) fn with_steady_reads<T>(mut run: impl FnMut() -> T) -> T {
    loop {
        let reads = vectorcraft_doc::placed_document::reads_revision();
        let out = run();
        if vectorcraft_doc::placed_document::reads_revision() == reads {
            return out;
        }
    }
}
