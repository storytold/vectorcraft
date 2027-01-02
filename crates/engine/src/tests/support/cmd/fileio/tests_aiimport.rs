fn open(s: &mut Session, name: &str, bytes: &[u8], params: Value) -> Result<Value> {
    let mut p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), params.as_object()) {
        p.extend(extra.clone());
    }
    s.execute("document.open", &p)
}

/// The `.ai` private data of `data`, compressed as older `.ai` files compress it.
fn compressed(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    [&b"%AI12_CompressedData"[..], &e.finish().unwrap()].concat()
}

fn names(nodes: &[Arc<Node>]) -> Vec<String> {
    nodes.iter().map(|n| n.name.clone().unwrap_or_default()).collect()
}

/// A page showing only a placeholder line, as a `.ai` saved without PDF compatibility has.
const PLACEHOLDER: &str = "BT /F1 12 Tf 10 50 Td (Saved without its PDF part) Tj ET";

/// Editing data with one layer, "Art", holding one left-aligned story, "Hi", 14 pt Helvetica,
/// anchored at the canvas centre (the template box's centre), as the editing data's text document
/// gives it; compressed.
fn typed_data() -> Vec<u8> {
    compressed(typed_document("Helvetica").as_bytes())
}

/// The editing data of [`typed_data`], not compressed, with the story set in the font of
/// PostScript name `font`.
fn typed_document(font: &str) -> String {
    typed_document_in_frame(font, "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>")
}

/// Editing data for the story in [`typed_document`] with the supplied text frame record.
fn typed_document_in_frame(font: &str, frame: &str) -> String {
    typed_document_in_frames(font, &[((8191.5, 8191.5), frame.to_string())])
}

/// [`typed_document_in_frame`] with a story and a text object for each of `frames`: where its line
/// starts on the canvas, and its frame record.
fn typed_document_in_frames(font: &str, frames: &[((f64, f64), String)]) -> String {
    let story = |(i, ((x, y), _)): (usize, &((f64, f64), String))| {
        format!(
            "<< /0 << /0 (Hi\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 3 >> ] >> \
             /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 3 >> ] >> >> \
             /1 << /0 [ << /0 {i} >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ {x} {y} ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
             << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 3 >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>"
        )
    };
    let stories: Vec<String> = frames.iter().enumerate().map(story).collect();
    let records: Vec<&str> = frames.iter().map(|(_, frame)| frame.as_str()).collect();
    let document = format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 ({font}) >> >> >> ] >> /8 << /0 [ {} ] >> >>\n/1 << /1 [ {} ] /2 << /1 12.0 >> >>\n",
        records.join(" "),
        stories.join(" ")
    );
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let text: String =
        (0..frames.len()).map(|i| format!("/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n{i} /StoryIndex ,\n2 /TextAntialiasing ,\n;\n")).collect();
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_NumLayers: 1\n{}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        ai::layer("Art", &text),
        lines.join("\n")
    )
}

const CARRIED_FONT_TEXT: &str = "BT /F1 14 Tf 50 50 Td (Hi) Tj ET";

/// A `.ai` with PDF page `content` and art box `art`. The page has an embedded font resource
/// (`Zyxwvu-Serif`, with the bundled Source Serif 4's program) that the editing data sets type in.
fn carried_font_ai(content: &str, art: Option<[f64; 4]>) -> Vec<u8> {
    let data = std::fs::read(vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSerif4-Regular.ttf")).unwrap();
    let face = vectorcraft_text::FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let widths: Vec<String> =
        (32u8..=126).map(|c| format!("{:.0}", face.advance(face.glyph_for(char::from(c))) * 1000.0 / face.units_per_em())).collect();
    carried_font_pdf(content, art, &typed_document("Zyxwvu-Serif"), &data, &widths.join(" "), "Zyxwvu-Serif")
}

/// Wrap the editing copy in a PDF with the supplied embedded font as resource `/F1`.
fn carried_font_pdf(content: &str, art: Option<[f64; 4]>, private: &str, data: &[u8], widths: &str, postscript: &str) -> Vec<u8> {
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    let n = first_extra(1);
    let page = PdfPage {
        resources: format!("/Font << /F1 {} 0 R >>", n + 1),
        entries: format!("/PieceInfo << /Illustrator << /Private << /AIPrivateData1 {n} 0 R /NumBlock 1 >> >> >>"),
        art,
        ..PdfPage::new(100.0, 100.0, content)
    };
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+{postscript} /FirstChar 32 /LastChar 126 /Widths [{widths}] /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
        n + 2
    );
    let descriptor = format!(
        "<< /Type /FontDescriptor /FontName /ABCDEF+{postscript} /Flags 34 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 900 /Descent -300 /CapHeight 660 /StemV 80 /FontFile2 {} 0 R >>",
        n + 3
    );
    let file = format!("<< /Length {} /Filter /ASCIIHexDecode >>\nstream\n{hex}>\nendstream", hex.len() + 1);
    pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{private}\nendstream", private.len()), &font, &descriptor, &file], None)
}

/// The font `Zyxwvu-Serif` with the letters `chars` alone, each 0.4 em wide.
fn narrow_font(chars: &[char]) -> Vec<u8> {
    let info = vectorcraft_text::FileFontInfo {
        family: "Zyxwvu Serif".into(),
        style: "Regular".into(),
        postscript: "Zyxwvu-Serif".into(),
        ascent: 280.0,
        descent: -100.0,
        fs_type: None,
    };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(20.0, 0.0, 300.0, 250.0), 0.1);
    let glyphs: Vec<_> = chars.iter().map(|&ch| vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 400.0 }).collect();
    vectorcraft_text::build_file_font(&info, &glyphs).unwrap()
}

/// A `.ai` whose page carries the [`narrow_font`] of `chars`.
fn built_carried_font_ai(content: &str, art: Option<[f64; 4]>, private: &str, chars: &[char]) -> Vec<u8> {
    carried_font_pdf(content, art, private, &narrow_font(chars), &"400 ".repeat(95), "Zyxwvu-Serif")
}

/// How many text objects and how many paths the open document holds.
fn texts_and_paths(s: &Session) -> (usize, usize) {
    let (mut texts, mut paths) = (0, 0);
    s.doc().unwrap().doc.walk(|c| {
        texts += usize::from(matches!(c.kind, NodeKind::Text(_)));
        paths += usize::from(matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }));
    });
    (texts, paths)
}

/// `data` as ASCII85, up to the `~>`.
fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(4) {
        let mut x = chunk.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (24 - 8 * i));
        let mut d = [0u8; 5];
        for c in d.iter_mut().rev() {
            *c = (x % 85) as u8 + b'!';
            x /= 85;
        }
        out.extend(d.iter().take(chunk.len() + 1).map(|c| char::from(*c)));
    }
    out.push_str("~>");
    out
}
