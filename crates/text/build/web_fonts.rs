//! `web-fonts.txt` (the craft-fonts faces web builds fetch instead of embedding) and the
//! `WEB_FONTS` fields built from it. Shared by `build.rs` and the crate's tests (`#[path]`-included
//! by both, so it has no dependencies), and by `xtask/src/web_fonts.rs`, which copies the files to [`url`].

use std::path::Path;

/// One line of `web-fonts.txt`: `when | family | style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed<'a> {
    /// `startup` (fetched before the app starts).
    pub startup: bool,
    /// `demand` (fetched only when it is needed). The interface needs the face for a character of one of
    /// its scripts. Type in a document needs it when its own font lacks such a character and no other
    /// loaded font draws and shapes it, or when it names the face as its font. Neither this nor
    /// `startup`: fetched in the background.
    pub demand: bool,
    /// In the web interface's font stack: every face but the `background` ones. A
    /// `background+interface` face is fetched in the background for documents, and by the interface
    /// when it needs the face's script.
    pub interface: bool,
    /// The family name of the face's craft-fonts manifest row.
    pub family: &'a str,
    /// The style name of the face's craft-fonts manifest row.
    pub style: &'a str,
}

/// Parse `web-fonts.txt`. Blank lines and `#` comments are skipped; line numbers are 1-based.
pub fn parse_list(text: &str) -> Result<Vec<Listed<'_>>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(" | ").map(str::trim).collect();
        let [when, family, style] = fields.as_slice() else {
            return Err(format!("web-fonts.txt line {}: expected `when | family | style`", i + 1));
        };
        let (startup, demand, interface) = match *when {
            "startup" => (true, false, true),
            "background" => (false, false, false),
            "background+interface" => (false, false, true),
            "demand" => (false, true, true),
            other => return Err(format!("web-fonts.txt line {}: `{other}` is not startup, background, background+interface or demand", i + 1)),
        };
        if family.is_empty() || style.is_empty() {
            return Err(format!("web-fonts.txt line {}: empty family or style", i + 1));
        }
        out.push(Listed { startup, demand, interface, family, style });
    }
    Ok(out)
}

/// The faces the web build serves to the interface: startup, demand, or background+interface.
/// Background-only faces are not part of its stack.
pub fn interface_faces(text: &str) -> Result<Vec<(String, String)>, String> {
    Ok(parse_list(text)?.into_iter().filter(|face| face.interface).map(|face| (face.family.to_owned(), face.style.to_owned())).collect())
}

/// Standard base64 (RFC 4648, with padding).
pub fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (b(0) << 16) | (b(1) << 8) | b(2);
        for k in 0..4 {
            if k <= chunk.len() {
                let six = ((n >> (18 - 6 * k)) & 63) as usize;
                s.push(TABLE.get(six).map_or('=', |&c| char::from(c)));
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// The Subresource Integrity value (`sha256-<base64>`) for a 64-digit hex SHA-256; `None` if `hex`
/// isn't one.
pub fn sri(hex: &str) -> Option<String> {
    if hex.len() != 64 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..32).map(|i| hex.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    Some(format!("sha256-{}", base64(&bytes?)))
}

/// The site-relative URL a face is served at: `fonts/<first 16 hex digits of its SHA-256>/<file
/// name>`. Relative, so the site works under any path; content-addressed, so it can be cached
/// forever.
pub fn url(sha256: &str, file: &str) -> String {
    // Either separator: on Windows a backslash in supplier data would otherwise pick a folder.
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    format!("fonts/{}/{name}", sha256.get(..16).unwrap_or(sha256))
}

/// The provider-generated interface URL before rebinding to [`url`]. Its `Embed::serve` call uses
/// this fixed prefix followed by the manifest path below `fonts/`.
pub fn interface_url(file: &str) -> String {
    format!("fonts/ui/{}", file.strip_prefix("fonts/").unwrap_or(file))
}

/// Rebind only the faces the provider wrote. An optional checkout can yield an empty table.
pub fn rewrite_served_urls<'a>(path: &Path, entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<(), String> {
    let rewrites: Vec<_> = entries.into_iter().map(|(file, sha)| (interface_url(file), url(sha, file))).collect();
    if rewrites.is_empty() {
        return Ok(());
    }
    let old = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let src = shared_served_urls(&old, &rewrites)?;
    if old != src {
        std::fs::write(path, src).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

/// Rebind the provider-generated interface table's URL fields to the same content-addressed URLs
/// emitted in `WEB_FONTS`.
pub fn shared_served_urls(src: &str, rewrites: &[(String, String)]) -> Result<String, String> {
    let mut table = src.to_owned();
    for (served, shared) in rewrites {
        let old = format!("url: {:?},", served);
        let matches = table.match_indices(&old).count();
        if matches != 1 {
            return Err(format!("expected one {old:?} in the generated interface table, found {matches}"));
        }
        table = table.replacen(&old, &format!("url: {:?},", shared), 1);
    }
    if table.contains("\"fonts/ui/") {
        return Err("generated interface table still contains a fonts/ui URL".into());
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_served_projection_does_not_open_a_table() {
        assert_eq!(rewrite_served_urls(Path::new(""), []), Ok(()));
    }

    #[test]
    fn a_served_table_that_cannot_be_read_is_an_error() {
        let sha = "bdb350398b4b530216cadcc79117304e9eacd4d151950d0193277e18a0c0d01c";
        let e = rewrite_served_urls(Path::new("no-such-folder/served.rs"), [("fonts/a/A.ttf", sha)]).unwrap_err();
        assert!(e.starts_with("no-such-folder/served.rs: "), "{e}");
    }

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (input, want) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64(input.as_bytes()), want, "{input:?}");
        }
    }

    #[test]
    fn sri_of_the_empty_files_sha256() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sri(empty).as_deref(), Some("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="));
        assert_eq!(sri("abc"), None);
        assert_eq!(sri(&"zz".repeat(32)), None);
    }

    #[test]
    fn url_is_relative_and_content_addressed() {
        let sha = "63111b5b2e074dd48cc67692e0a2726d86ee94c1c37fe8598257b7b4e87e869e";
        assert_eq!(url(sha, "fonts/noto-sans-arabic/NotoSansArabic.ttf"), "fonts/63111b5b2e074dd4/NotoSansArabic.ttf");
        assert_eq!(url(sha, "fonts\\..\\..\\NotoSansArabic.ttf"), "fonts/63111b5b2e074dd4/NotoSansArabic.ttf");
        assert!(!url(sha, "x.ttf").starts_with('/'));
    }

    #[test]
    fn interface_faces_share_their_content_addressed_url() {
        let list = "background+interface | NanumGothic | Regular\ndemand | Noto Sans Devanagari | Regular\nbackground | Amiri | Bold\n";
        let interface_faces = interface_faces(list).unwrap();
        assert_eq!(interface_faces, [("NanumGothic".to_owned(), "Regular".to_owned()), ("Noto Sans Devanagari".to_owned(), "Regular".to_owned())]);

        let entries = [
            ("NanumGothic", "fonts/nanum/NanumGothic.ttf", "63111b5b2e074dd48cc67692e0a2726d86ee94c1c37fe8598257b7b4e87e869e"),
            ("Noto Sans Devanagari", "fonts/noto/NotoSansDevanagari.ttf", "bdb350398b4b530216cadcc79117304e9eacd4d151950d0193277e18a0c0d01c"),
        ];
        let rewrites: Vec<_> = entries.iter().map(|(_, file, sha)| (interface_url(file), url(sha, file))).collect();
        let provider_table =
            entries.iter().map(|(_, file, _)| format!("ServedFace {{ url: {:?}, }}", interface_url(file))).collect::<Vec<_>>().join("\n");
        let shared_table = shared_served_urls(&provider_table, &rewrites).unwrap();
        for (_, file, sha) in entries {
            let shared = url(sha, file);
            assert!(shared_table.contains(&format!("url: {shared:?}")), "provider URL was not rebound to {shared}");
        }
        assert!(!shared_table.contains("\"fonts/ui/"), "the second URL namespace is eliminated");
    }

    #[test]
    fn shared_served_urls_rejects_missing_duplicate_and_residual_urls() {
        let mapping = [("fonts/ui/a.ttf".to_owned(), "fonts/1234567890abcdef/a.ttf".to_owned())];
        assert!(shared_served_urls("ServedFace { url: \"fonts/ui/b.ttf\", }", &mapping).is_err(), "zero matches");
        assert!(
            shared_served_urls("ServedFace { url: \"fonts/ui/a.ttf\", }\nServedFace { url: \"fonts/ui/a.ttf\", }", &mapping).is_err(),
            "duplicate matches"
        );
        assert!(
            shared_served_urls("ServedFace { url: \"fonts/ui/a.ttf\", }\nServedFace { url: \"fonts/ui/leftover.ttf\", }", &mapping).is_err(),
            "leftover URL"
        );
    }

    #[test]
    fn list_parsing() {
        let l =
            parse_list("# c\n\nstartup | Noto Sans Arabic | Regular\nbackground | Amiri | Bold Italic\ndemand | NanumGothic | Regular\n").unwrap();
        assert_eq!(
            l,
            [
                Listed { startup: true, demand: false, interface: true, family: "Noto Sans Arabic", style: "Regular" },
                Listed { startup: false, demand: false, interface: false, family: "Amiri", style: "Bold Italic" },
                Listed { startup: false, demand: true, interface: true, family: "NanumGothic", style: "Regular" }
            ]
        );
        assert!(parse_list("soon | A | B").unwrap_err().contains("line 1"));
        assert!(parse_list("startup | A").is_err());
        assert!(parse_list("startup |  | B").is_err());
    }
}
