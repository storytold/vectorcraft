/// A PSD file of three layers, the middle one hidden, written by `document.export`.
pub(in crate::dialogs) fn layered() -> Vec<u8> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
    let back = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("layer.setProps", &json!({"id": back, "name": "Back"})).unwrap();
    for (name, color) in [("Back", "#ff0000"), ("Middle", "#00ff00"), ("Front", "#0000ff")] {
        if name != "Back" {
            s.execute("layer.new", &json!({ "name": name })).unwrap();
        }
        s.execute("paint.setFill", &json!({ "color": color })).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
    }
    let middle = s.doc().unwrap().doc.layers[1].id.0;
    s.execute("layer.setProps", &json!({"id": middle, "visible": false})).unwrap();
    let r = s.execute("document.export", &json!({"format": "psd", "hiddenLayers": true})).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

/// `psd` with a slices resource (1050, version 6) holding one user slice over its top-left
/// 10 × 10 px, named "cell".
pub(in crate::dialogs) fn sliced(psd: &[u8]) -> Vec<u8> {
    let ustr = |s: &str| -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut b = (units.len() as u32).to_be_bytes().to_vec();
        b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        b
    };
    let mut data = 6u32.to_be_bytes().to_vec();
    data.extend([0u8; 16]);
    data.extend(ustr(""));
    data.extend(1u32.to_be_bytes());
    // ID, group ID, origin (made by the user), name, type (Image), left, top, right, bottom.
    data.extend([1u32, 0, 2].iter().flat_map(|v| v.to_be_bytes()));
    data.extend(ustr("cell"));
    data.extend([1u32, 0, 0, 10, 10].iter().flat_map(|v| v.to_be_bytes()));
    // URL, target, message, alt text, cell text is HTML, cell text, alignments, color.
    for _ in 0..4 {
        data.extend(ustr(""));
    }
    data.push(0);
    data.extend(ustr(""));
    data.extend([0u8; 12]);
    let u32_at = |at: usize| u32::from_be_bytes(psd[at..at + 4].try_into().unwrap()) as usize;
    let colors = 26 + 4 + u32_at(26);
    let len = u32_at(colors);
    let mut block = b"8BIM".to_vec();
    block.extend(1050u16.to_be_bytes());
    block.extend([0, 0]);
    block.extend((data.len() as u32).to_be_bytes());
    block.extend(&data);
    block.resize(block.len().next_multiple_of(2), 0);
    let mut out = psd[..colors].to_vec();
    out.extend(((len + block.len()) as u32).to_be_bytes());
    out.extend(&psd[colors + 4..colors + 4 + len]);
    out.extend(block);
    out.extend(&psd[colors + 4 + len..]);
    out
}
