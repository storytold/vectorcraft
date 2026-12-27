/// A document with overlapping transparency: a half-opaque rectangle, a Multiply ellipse, a
/// gradient fading out, a drop shadow and a PNG with see-through pixels, in an isolated page.
fn session() -> Session {
    let mut s = Session::new();
    let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    run(&mut s, "file.new", json!({"width": 200, "height": 160}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 90, "height": 70}));
    run(&mut s, "paint.setFill", json!({"color": "#2060e0"}));
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 40, "width": 90, "height": 70}));
    run(&mut s, "paint.setFill", json!({"color": "#f02010"}));
    run(&mut s, "transparency.set", json!({"opacity": 50}));
    run(&mut s, "shape.ellipse", json!({"x": 90, "y": 20, "width": 80, "height": 80}));
    run(&mut s, "paint.setFill", json!({"color": "#20c040"}));
    run(&mut s, "transparency.set", json!({"blend": "multiply"}));
    let shadowed = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 100, "width": 50, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#e0c020"}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [shadowed]}));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(8, 8, |x, _| image::Rgba([0, 120, 255, if x < 4 { 0 } else { 255 }]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    run(&mut s, "file.place", json!({"name": "dots.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [150, 120]}));
    s
}

fn export(s: &mut Session, p: Value) -> (Vec<u8>, Vec<String>) {
    let v = s.execute("document.exportPdf", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    (bytes, v["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect())
}

/// Whether `b` ends a PDF token: white space or a delimiter.
fn ends_token(b: u8) -> bool {
    b.is_ascii_whitespace() || b"()<>[]{}/%".contains(&b)
}

/// The offset of object `number generation` in the cross-reference tables of `pdf`, starting at the
/// `startxref` at `startxref` and following `/Prev`.
fn xref_offset(pdf: &[u8], number: usize, generation: usize, startxref: usize) -> Option<usize> {
    let mut offset = String::from_utf8_lossy(&pdf[startxref + b"startxref".len()..]).split_ascii_whitespace().next()?.parse::<usize>().ok()?;
    let mut visited = vec![];
    loop {
        if visited.contains(&offset) {
            return None;
        }
        visited.push(offset);
        let table = String::from_utf8_lossy(pdf.get(offset..)?);
        let mut words = table.split_ascii_whitespace();
        if words.next()? != "xref" {
            return None;
        }
        loop {
            let first = words.next()?;
            if first == "trailer" {
                break;
            }
            let first = first.parse::<usize>().ok()?;
            let count = words.next()?.parse::<usize>().ok()?;
            for index in 0..count {
                let at = words.next()?.parse::<usize>().ok()?;
                let entry_generation = words.next()?.parse::<usize>().ok()?;
                let status = words.next()?;
                if first.checked_add(index)? == number {
                    return (status == "n" && entry_generation == generation).then_some(at);
                }
            }
        }
        let trailer = table.split_once("trailer")?.1.split_once(">>")?.0;
        let mut words = trailer.split(|c: char| c.is_ascii_whitespace() || "/<>[]".contains(c)).filter(|w| !w.is_empty());
        words.find(|&w| w == "Prev")?;
        offset = words.next()?.parse().ok()?;
    }
}

/// The `/Length` of the stream dictionary that ends `text`, read from the outermost dictionary
/// after the object's `obj` keyword. The keyword counts only at the start of `text` or after white
/// space, so a name such as `/Tag/obj` is not taken for it. An indirect length is read from its
/// object in `pdf`. `None` when it is missing or cannot be read.
fn stream_length(text: &[u8], pdf: &[u8]) -> Option<usize> {
    let from = text
        .windows(3)
        .enumerate()
        .rev()
        .find(|&(at, w)| w == b"obj" && (at == 0 || matches!(text[at - 1], b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')))
        .map_or(0, |(at, _)| at + 3);
    let dict = &text[from..];
    let mut i = dict.windows(2).position(|w| w == b"<<")? + 2;
    let mut depth = 1usize;
    let mut length = None;
    while i < dict.len() && depth > 0 {
        let rest = &dict[i..];
        if rest.starts_with(b"<<") {
            depth += 1;
            i += 2;
        } else if rest.starts_with(b">>") {
            depth -= 1;
            i += 2;
        } else if rest[0] == b'<' {
            // A hex string.
            i += rest.iter().position(|&b| b == b'>').map_or(rest.len(), |at| at + 1);
        } else if depth == 1 && rest.starts_with(b"/Length") && rest.get(7).is_none_or(|&b| ends_token(b)) {
            let value = String::from_utf8_lossy(&rest[7..]);
            let words: Vec<&str> = value.split(|c: char| c.is_ascii_whitespace() || "/<>[]".contains(c)).filter(|w| !w.is_empty()).take(3).collect();
            length = match words[..] {
                // `n g R` is an indirect length: the integer in object `n g`.
                [n, g, "R", ..] => {
                    let header = format!("{n} {g} obj");
                    let read_length = |at: usize| {
                        let body = String::from_utf8_lossy(&pdf[at + header.len()..]);
                        match body.split_ascii_whitespace().take(2).collect::<Vec<_>>()[..] {
                            [n, "endobj"] => n.parse::<usize>().ok(),
                            _ => None,
                        }
                    };
                    if let Some(startxref) = pdf.windows(b"startxref".len()).rposition(|w| w == b"startxref") {
                        let at =
                            xref_offset(pdf, n.parse().ok()?, g.parse().ok()?, startxref).expect("stream /Length reference is missing from xref");
                        let object = pdf.get(at..).expect("stream /Length xref offset is outside the file");
                        assert!(object.starts_with(header.as_bytes()), "stream /Length xref offset has a different object");
                        read_length(at)
                    } else {
                        pdf.windows(header.len())
                            .enumerate()
                            // An object header starts a line, and the length object holds one integer.
                            .filter(|&(at, w)| w == header.as_bytes() && (at == 0 || matches!(pdf[at - 1], b'\r' | b'\n')))
                            .find_map(|(at, _)| read_length(at))
                    }
                }
                [n, ..] => n.parse::<usize>().ok(),
                [] => None,
            };
            i += 7;
        } else {
            i += 1;
        }
    }
    length
}

/// The transparency `pdf` has, in its dictionaries. Stream data and literal strings are left out:
/// the file ID, in the trailer and in the XMP stream, is base64 that changes with the export time
/// and can spell `/BM`.
fn transparency(pdf: &[u8]) -> Vec<&'static str> {
    let mut text = Vec::with_capacity(pdf.len());
    let mut i = 0;
    while i < pdf.len() {
        let rest = &pdf[i..];
        // A keyword follows white space or a dictionary's `>>`; after `/` it is part of a name.
        let keyword_start = i == 0 || pdf[i - 1].is_ascii_whitespace() || pdf[i - 1] == b'>';
        if keyword_start && rest.starts_with(b"endstream") {
            text.extend_from_slice(b"endstream");
            i += b"endstream".len();
        } else if keyword_start && rest.starts_with(b"stream") && matches!(rest.get(b"stream".len()), Some(b'\r' | b'\n')) {
            // Stream data is the dictionary's `/Length` bytes after the end of line (else it runs to
            // `endstream`); its bytes are not PDF syntax.
            let start = i + b"stream".len() + if rest[b"stream".len()..].starts_with(b"\r\n") { 2 } else { 1 };
            i = match stream_length(&text, pdf) {
                Some(n) => {
                    let mut end = start.checked_add(n).filter(|&end| end <= pdf.len()).expect("stream /Length is inconsistent with endstream");
                    while matches!(pdf.get(end), Some(b'\r' | b'\n')) {
                        end += 1;
                    }
                    assert!(pdf[end..].starts_with(b"endstream"), "stream /Length is inconsistent with endstream");
                    end
                }
                None => i + rest.windows(b"endstream".len()).position(|w| w == b"endstream").expect("stream has no endstream"),
            };
        } else if rest[0] == b'(' {
            // A literal string: balanced parentheses, with `\` escaping the next byte.
            let mut depth = 0usize;
            while i < pdf.len() {
                match pdf[i] {
                    b'\\' => i += 1,
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 {
                    break;
                }
            }
        } else {
            text.push(rest[0]);
            i += 1;
        }
    }
    let text = String::from_utf8_lossy(&text);
    let mut found = vec![];
    for (what, there) in [
        ("soft masks", text.contains("/SMask") && !text.contains("/SMask/None")),
        ("blend modes", text.contains("/BM") && !text.contains("/BM/Normal")),
        ("transparency groups", text.contains("/S/Transparency")),
        ("opacity", text.contains("/ca 0.") || text.contains("/CA 0.")),
    ] {
        if there {
            found.push(what);
        }
    }
    found
}

/// A 551 × 551 pt document with `paths` in paint order, filled black without a stroke, the last
/// one at 50% opacity, or with `faded`, filled with a gradient that fades out.
fn see_through_over(paths: Vec<craft_geom::PathData>, faded: bool) -> Session {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 551, "height": 551})).unwrap();
    s.edit("Add Paths", |doc, _| {
        let layer = doc.default_layer().unwrap();
        let last = paths.len() - 1;
        for (i, path) in paths.into_iter().enumerate() {
            let clear = GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::BLACK) };
            let fading = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), clear]);
            let fill = if faded && i == last { Paint::Gradient(Box::new(GradientPaint::new(fading))) } else { Paint::solid(Color::BLACK) };
            let mut n = Node::path(doc.alloc_id(), path, Appearance::basic(fill, Paint::None, 0.0));
            n.opacity = if i == last && !faded { 0.5 } else { 1.0 };
            doc.insert(Some(layer), i, n).unwrap();
        }
        Ok(())
    })
    .unwrap();
    s
}
