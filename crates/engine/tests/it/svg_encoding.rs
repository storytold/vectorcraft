//! SVG files in the encodings that their XML declaration names.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

/// An SVG in windows-1253 with one rectangle, named by `name`, as base64.
fn greek(name: &[u8]) -> String {
    let start = b"<?xml version='1.0' encoding='windows-1253'?><svg xmlns='http://www.w3.org/2000/svg' width='90' height='90'><rect id='";
    vectorcraft_format::base64_encode(&[start.as_slice(), name, b"' width='9' height='9'/></svg>"].concat())
}

/// The name of the first object of the open document.
fn first_name(s: &Session) -> String {
    let layers = &s.doc().unwrap().doc.layers;
    layers.iter().find_map(|layer| layer.children()?.first()?.name.clone()).expect("one named object")
}

#[test]
fn an_svg_in_another_encoding_opens_and_loads_into_the_clipboard() {
    for (name, text, warned) in [(b"\xc1\xe1", "\u{391}\u{3b1}", 0), (b"\xc1\xaa", "\u{391}\u{fffd}", 1)] {
        let data = greek(name);
        let warnings = |reply: &Value| {
            let warnings = reply["warnings"].as_array().unwrap();
            warnings.iter().filter(|w| w.as_str().unwrap().contains("U+FFFD")).count()
        };

        let mut s = Session::new();
        let opened = s.execute("document.open", &json!({"name": "art.svg", "dataBase64": data})).unwrap();
        assert_eq!((first_name(&s).as_str(), warnings(&opened)), (text, warned), "opened");

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 90, "height": 90})).unwrap();
        let loaded = s.execute("clipboard.importSvg", &json!({"dataBase64": data})).unwrap();
        s.execute("edit.pasteInPlace", &json!({})).unwrap();
        assert_eq!((first_name(&s).as_str(), warnings(&loaded)), (text, warned), "pasted");
    }
}
