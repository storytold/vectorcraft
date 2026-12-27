const SET: &str = "addon.packaging.setFoldAngle";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
    s
}

fn path(s: &mut Session, d: &str) -> u64 {
    s.execute("path.create", &json!({ "d": d })).unwrap()["id"].as_u64().unwrap()
}

fn role(s: &mut Session, role: &str, ids: &[u64]) {
    s.execute("addon.packaging.setRole", &json!({ "role": role, "ids": ids })).unwrap();
}

/// A tray blank: a 100 pt base (x 140 to 240, y 140 to 240) with a 40 pt wall on each side →
/// (outline, creases: top, right, bottom, left).
fn tray(s: &mut Session) -> (u64, Vec<u64>) {
    let outline = path(s, "M140 100 L240 100 L240 140 L280 140 L280 240 L240 240 L240 280 L140 280 L140 240 L100 240 L100 140 L140 140 Z");
    let creases = vec![path(s, "M140 140 L240 140"), path(s, "M240 140 L240 240"), path(s, "M240 240 L140 240"), path(s, "M140 240 L140 140")];
    role(s, "cut", &[outline]);
    role(s, "crease", &creases);
    s.execute("select.none", &json!({})).unwrap();
    (outline, creases)
}
