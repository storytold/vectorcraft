//! Document fonts served next to the web app. Reuses the craft-fonts manifest grammar.

use std::collections::HashMap;

pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_FILES: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub struct FontFile {
    pub path: String,
    pub integrity: String,
}

/// Accept the standard craft-fonts manifest and the short family/style/file form.
/// Individual invalid rows are ignored; collection faces sharing a file are fetched once.
pub fn parse(text: &str) -> Vec<FontFile> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Vec::new();
    }
    let mut files = Vec::<FontFile>::new();
    let mut paths = HashMap::<String, usize>::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let mut fields: Vec<_> = line.split(" | ").collect();
        if fields.len() < 3 {
            continue;
        }
        // The shared build parser expects script/licence/hash/source columns even if a host
        // has no metadata for its own fonts.
        if fields.len() == 3 {
            fields.push("Zyyy");
        }
        fields.resize(fields.len().max(8), "-");
        let normalized = fields.join(" | ");
        let Ok(entries) = vectorcraft_text::parse_font_manifest(&normalized) else { continue };
        let Some(entry) = entries.into_iter().next() else { continue };
        if !font_path(&entry.file) {
            continue;
        }
        let Some(integrity) = integrity(&entry.sha256) else { continue };
        if let Some(&index) = paths.get(&entry.file) {
            // A short row and a hashed collection row may describe the same file. Retain the
            // supplied integrity when available.
            if files[index].integrity.is_empty() {
                files[index].integrity = integrity;
            }
            continue;
        }
        if files.len() == MAX_FILES {
            continue;
        }
        paths.insert(entry.file.clone(), files.len());
        files.push(FontFile { path: entry.file, integrity });
    }
    files
}

/// Paths are relative to the site's font directory. Disallow encoded paths and URL syntax.
fn font_path(path: &str) -> bool {
    path.starts_with("fonts/")
        && !path.contains(['\\', ':', '?', '#', '%'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
        && path.rsplit_once('.').is_some_and(|(_, ext)| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"))
}

/// Optional SHA-256 in hex becomes a browser Subresource Integrity value.
fn integrity(hash: &str) -> Option<String> {
    if hash.is_empty() || hash == "-" {
        return Some(String::new());
    }
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Vec<_> = (0..64).step_by(2).map(|start| u8::from_str_radix(&hash[start..start + 2], 16).ok()).collect::<Option<_>>()?;
    Some(format!("sha256-{}", vectorcraft_format::base64_encode(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_accepts_short_and_full_rows_and_deduplicates_collections() {
        let text = format!(
            "Family | Regular | fonts/one.ttf\nFamily | Regular | fonts/collection.ttc#0 | Latn | OFL | licence | {} | source\nFamily | Bold | fonts/collection.ttc#1",
            "00".repeat(32)
        );
        assert_eq!(
            parse(&text),
            [
                FontFile { path: "fonts/one.ttf".into(), integrity: String::new() },
                FontFile { path: "fonts/collection.ttc".into(), integrity: format!("sha256-{}=", "A".repeat(43)) },
            ]
        );
    }

    #[test]
    fn invalid_paths_and_digests_are_skipped() {
        let text = "A | B | fonts/../other.ttf\nA | B | https://example.invalid/a.ttf\nA | B | fonts/%2e%2e/a.ttf\nA | B | fonts/a.ttf?x\nA | B | fonts/b.ttf | Latn | OFL | licence | broken | source\nA | B | fonts/c.otf";
        assert_eq!(parse(text), [FontFile { path: "fonts/c.otf".into(), integrity: String::new() }]);
        assert!(parse(&"x".repeat(MAX_MANIFEST_BYTES + 1)).is_empty());
    }
}
