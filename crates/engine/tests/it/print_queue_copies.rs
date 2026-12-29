//! Queue copies preserve each sheet's imposed artwork through the public print command.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

fn print(s: &mut Session, params: Value) -> (Vec<u8>, Value) {
    let reply = s.execute("file.print", &params).unwrap();
    let bytes = vectorcraft_format::base64_decode(reply["dataBase64"].as_str().unwrap()).unwrap();
    (bytes, reply)
}

#[test]
fn queue_copies_preserve_the_imposed_artwork() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 144, "height": 252})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 144, "height": 252})).unwrap();
    // The bounds of each path, and whether it draws.
    let paths = |bytes: &[u8]| {
        let mut bounds = Vec::new();
        let count = vectorcraft_pdf::info(bytes, None).unwrap().pages.len();
        for page in 0..count {
            let options = vectorcraft_pdf::ImportOptions { pages: Some(vec![page]), ..Default::default() };
            vectorcraft_pdf::import_with_report(bytes, &options).unwrap().document.walk(|node| {
                if let Some(b) = node.path_data().and_then(|p| p.bounds()) {
                    let draws = node.appearance.has_drawn_fill() || node.appearance.has_drawn_stroke();
                    bounds.push((b.x0.round() as i64, b.y0.round() as i64, b.x1.round() as i64, b.y1.round() as i64, draws));
                }
            });
        }
        bounds.sort();
        bounds
    };
    for imposed in [false, true] {
        let settings = json!({"copies": 3, "copiesPerSheet": imposed, "gutter": 18});
        let (all, _) = print(&mut s, json!({"settings": settings}));
        let (one, reply) = print(&mut s, json!({"settings": settings, "spoolerCopies": true, "maxPages": 3}));
        let (all, one) = (paths(&all), paths(&one));
        assert!(one.iter().any(|&(.., draws)| draws), "nothing in the PDF draws: {one:?}");
        let mut repeated = one.repeat(3);
        repeated.sort();
        assert_eq!(all, repeated, "queue copies keep each sheet's artwork, imposed: {imposed}");
        let (plain, _) = print(&mut s, json!({"settings": {"copies": 1}}));
        assert_eq!(one.len() > paths(&plain).len(), imposed, "imposition remains in the PDF");
        assert_eq!(reply["copies"], 3);
        let limited = s.execute("file.print", &json!({"settings": settings, "spoolerCopies": true, "maxPages": 2})).unwrap();
        assert_eq!(limited, json!({"pages": 3, "format": "pdf"}));
    }
}
