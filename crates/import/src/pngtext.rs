//! PNG text chunks (`tEXt`, uncompressed `iTXt`) read back; the PNG writer adds them
//! ([`vectorcraft_render::encode::png::with_text`]).

/// The `tEXt` and uncompressed `iTXt` entries of a PNG before its image data: (keyword, text).
pub fn text(png: &[u8]) -> Vec<(String, String)> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return vec![];
    }
    super::ppi::png_chunks(png)
        .take_while(|(ty, _)| *ty != b"IDAT")
        .filter_map(|(ty, data)| {
            let nul = data.iter().position(|b| *b == 0)?;
            let keyword: String = data.get(..nul)?.iter().map(|b| char::from(*b)).collect();
            let rest = data.get(nul + 1..)?;
            let text = match ty {
                b"tEXt" => rest.iter().map(|b| char::from(*b)).collect(),
                // Compression flag 0, method, then the language tag and translated keyword.
                b"iTXt" if rest.first() == Some(&0) => {
                    let mut parts = rest.get(2..)?.splitn(3, |b| *b == 0);
                    let (_, _, text) = (parts.next()?, parts.next()?, parts.next()?);
                    String::from_utf8_lossy(text).into_owned()
                }
                _ => return None,
            };
            Some((keyword, text))
        })
        .collect()
}
