/// One open document with one rectangle.
fn one_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    s
}

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "p.js"}))
}

/// Pumps the run in the app until it ends, or until it waits at a dialog (`None`).
fn pump(s: &mut Session) -> Option<Result<Value>> {
    for _ in 0..10_000 {
        if s.script_dialog().is_some() || s.script_window().is_some() {
            return None;
        }
        if let Some(r) = s.script_pump() {
            return Some(r);
        }
    }
    panic!("the run neither ended nor waited");
}

/// Runs `source` in the app to its end.
fn run_in_app(s: &mut Session, source: &str) -> Value {
    s.script_frames = true;
    assert_eq!(run(s, source).unwrap()["running"], true);
    pump(s).expect("the run ended").unwrap()
}

/// A palette in the engine `tools` with a button (control 1) whose handler counts its clicks and
/// adds a rectangle, and a field (control 2).
const TOOLS: &str = "#targetengine tools\n\
    var clicks = 0; var p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go'); \
    var field = p.add('edittext', undefined, ''); \
    go.onClick = function () { clicks++; vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); vc.log('click ' + clicks); }; \
    field.onChange = function () { vc.log('change ' + field.text); }; p.show(); vc.log('shown');";

fn only_palette(s: &Session) -> u64 {
    let list = s.script_palettes();
    assert_eq!(list.len(), 1, "{list:?}");
    list[0].id
}

/// Shows a palette `p` in the engine `asks`, whose button `b` (control 1) runs `handler`, in the app.
fn asking(s: &mut Session, handler: &str) -> u64 {
    run_in_app(
        s,
        &format!(
            "#targetengine asks\nvar p = new Window('palette'); var b = p.add('button', undefined, 'Go'); b.onClick = function () {{ {handler} }}; p.show();"
        ),
    );
    only_palette(s)
}

/// Clicks control 1 of the palette `id` and pumps its run to its end, or to a dialog (`None`).
fn click(s: &mut Session, id: u64) -> Option<Result<Value>> {
    assert_eq!(s.script_palette_event(id, UiEvent::Click(1)), Ok(Waiting::Added));
    assert!(s.script_palette_start().expect("the click starts its run").is_ok());
    pump(s)
}
