fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A library "Brand" holding a graphic, a colour and a character style, each added from the
/// selection → (session, the graphic's id, the colour's name, the style's name).
fn brand() -> (Session, String, String, String) {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#336699", "ids": [r]}));
    run(&mut s, "select.set", json!({"ids": [r]}));
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "name": "Logo"}))["id"].as_str().unwrap().to_string();
    let c = run(&mut s, "library.add", json!({"kind": "fillColor"}))["name"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "Type", "size": 18}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let st = run(&mut s, "library.add", json!({"kind": "charStyle"}))["name"].as_str().unwrap().to_string();
    (s, g, c, st)
}

/// The first graphic of library `lib` as it is stored.
fn graphic(s: &Session, lib: &str) -> cmd::library::LibraryGraphic {
    s.libraries.get(lib).unwrap().graphics[0].clone()
}

/// A library `name` with the items `lists` gives by kind, made current → its id.
fn import(s: &mut Session, name: &str, mut lists: Value) -> String {
    lists["name"] = json!(name);
    run(s, "library.import", json!({"data": lists.to_string()}))["id"].as_str().unwrap().to_string()
}

/// Text styles of the library file format, named and sized by `names`.
fn styles(names: &[(&str, f64)]) -> Value {
    names.iter().map(|(name, size)| json!({"name": name, "attrs": {"size": size}})).collect()
}

/// Library `lib` as `library.get` reports it.
fn get(s: &mut Session, lib: &str) -> Value {
    run(s, "library.get", json!({"library": lib}))
}

/// The names of `lib`'s `list`, in its order.
fn names_in(s: &mut Session, lib: &str, list: &str) -> Vec<String> {
    get(s, lib)[list].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap().to_string()).collect()
}
