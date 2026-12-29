const LOADS: [&str; 4] = ["swatch.library.load", "brush.loadLibrary", "symbol.loadLibrary", "graphicStyle.loadLibrary"];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}
