//! Verify bounded HTTPS downloads before publishing files into a pinned corpus.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{run, sha256};

const MAX_FILE: u64 = 1024 * 1024;
const MAX_TOTAL: u64 = 16 * MAX_FILE;
const MAX_FILES: usize = 256;

#[derive(Debug)]
pub(crate) struct Entry<'a> {
    pub sha: &'a str,
    pub bytes: u64,
    pub name: &'a str,
}

pub(crate) fn entries<'a>(manifest: &'a str, label: &str, valid_name: impl Fn(&str) -> bool) -> Result<Vec<Entry<'a>>, String> {
    let mut result = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0u64;
    for line in manifest.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [sha, size, name] = fields.as_slice() else { return Err(format!("invalid {label} manifest row")) };
        if !valid_name(name) {
            return Err(format!("unexpected {label} filename: {name}"));
        }
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(format!("invalid {label} sha256: {name}"));
        }
        let bytes = size.parse::<u64>().map_err(|_| format!("invalid {label} size: {name}"))?;
        if bytes == 0 || bytes > MAX_FILE || bytes > MAX_TOTAL.saturating_sub(total) || result.len() >= MAX_FILES || !names.insert(*name) {
            return Err(format!("{label} manifest budget or duplicate filename: {name}"));
        }
        total += bytes;
        result.push(Entry { sha, bytes, name });
    }
    Ok(result)
}

fn verified(path: &Path, entry: &Entry<'_>) -> Result<bool, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if !metadata.file_type().is_file() {
        return Err(format!("{}: expected a regular corpus file", path.display()));
    }
    if metadata.len() != entry.bytes {
        return Ok(false);
    }
    let mut data = Vec::new();
    File::open(path).and_then(|f| f.take(entry.bytes + 1).read_to_end(&mut data)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(data.len() as u64 == entry.bytes && sha256::hex(&data) == entry.sha)
}

struct Download(PathBuf);
impl Drop for Download {
    fn drop(&mut self) {
        // Best-effort removal of our disposable download on success, rejection or network failure.
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn fetch_into(
    dest: &Path,
    entries: Vec<Entry<'_>>,
    manifest: &str,
    url_for: impl Fn(&str) -> Result<String, String>,
    mut download: impl FnMut(&str, &Path, u64) -> Result<(), String>,
) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    if !fs::symlink_metadata(dest).map_err(|e| e.to_string())?.file_type().is_dir() {
        return Err("corpus destination must be a regular directory".into());
    }
    for entry in entries {
        let out = dest.join(entry.name);
        if !verified(&out, &entry)? {
            let temporary = dest.join(format!(".{}-{}.download", entry.name, std::process::id()));
            // Reserve a new regular file, never reuse somebody else's stale download or link.
            OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|e| format!("{}: {e}", temporary.display()))?;
            let temporary = Download(temporary);
            download(&url_for(entry.name)?, &temporary.0, entry.bytes)?;
            if !verified(&temporary.0, &entry)? {
                return Err(format!("{}: size or sha256 does not match {manifest}", entry.name));
            }
            fs::rename(&temporary.0, &out).map_err(|e| format!("publish {}: {e}", out.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn supported_curl(version: &str) -> bool {
    let Some(version) = version.strip_prefix("curl ").and_then(|s| s.split_whitespace().next()) else { return false };
    let mut parts = version.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok());
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok());
    matches!((major, minor), (Some(major), Some(minor)) if (major, minor) >= (8, 4))
}

pub(crate) fn https_downloader() -> impl FnMut(&str, &Path, u64) -> Result<(), String> {
    let mut checked_curl = false;
    move |url, path, bytes| {
        if !checked_curl {
            // Older curl only bounds responses whose length is known before downloading.
            let version = Command::new("curl").args(["-q", "--version"]).output().map_err(|e| format!("curl --version: {e}"))?;
            if !version.status.success() || !supported_curl(&String::from_utf8_lossy(&version.stdout)) {
                return Err("Corpus downloading requires curl 8.4 or newer to bound unknown-length responses".into());
            }
            checked_curl = true;
        }
        let mut curl = Command::new("curl");
        curl.args([
            "-q", // Keep ~/.curlrc from changing the verified download.
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "60",
            "--retry",
            "2",
            "--max-filesize",
        ])
        .arg(bytes.to_string())
        .arg("-o")
        .arg(path)
        .arg(url);
        run(curl, &format!("curl {url}"))
    }
}
