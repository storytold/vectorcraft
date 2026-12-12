//! Fetch the original pinned PngSuite inputs and redistribution notices.
use std::path::Path;

use crate::{corpus_fetch, root};

const SOURCE: &str = "https://raw.githubusercontent.com/lunapaint/pngsuite/8cd768dd0d0063195174d0d01cacbd5a7d1e5605";
const MANIFEST: &str = include_str!("../pngsuite.sha256");

fn entries(manifest: &str) -> Result<Vec<corpus_fetch::Entry<'_>>, String> {
    let entries = corpus_fetch::entries(manifest, "PngSuite", |name| {
        name.strip_suffix(".png").is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
            || matches!(name, "LICENSE" | "PngSuite.README")
    })?;
    if !entries.iter().any(|e| e.name.ends_with(".png")) {
        return Err("PngSuite manifest has no PNG files".into());
    }
    Ok(entries)
}

fn fetch_into(dest: &Path, manifest: &str, download: impl FnMut(&str, &Path, u64) -> Result<(), String>) -> Result<usize, String> {
    let entries = entries(manifest)?;
    let count = entries.iter().filter(|entry| entry.name.ends_with(".png")).count();
    corpus_fetch::fetch_into(
        dest,
        entries,
        "xtask/pngsuite.sha256",
        |name| {
            let folder = if name.ends_with(".png") { "/png" } else { "" };
            Ok(format!("{SOURCE}{folder}/{name}"))
        },
        download,
    )?;
    Ok(count)
}

pub fn fetch() -> Result<(), String> {
    let dest = root().join("corpus/pngsuite");
    let count = fetch_into(&dest, MANIFEST, corpus_fetch::https_downloader())?;
    println!("PngSuite: {count} PNG files verified in {}", dest.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{corpus_fetch::supported_curl, sha256};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::{fs, path::PathBuf};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("vectorcraft-pngsuite-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn manifest(data: &[u8]) -> String {
        format!("{} {} test.png\n", sha256::hex(data), data.len())
    }

    #[test]
    fn substituted_and_oversized_downloads_never_replace_corpus_files() {
        let temp = Temp::new();
        let out = temp.0.join("test.png");
        let good = b"original PNG oracle";
        for replacement in [b"substitutePNGoracle".as_slice(), &[0; 100]] {
            fs::write(&out, b"old corpus data").unwrap();
            let error = fetch_into(&temp.0, &manifest(good), |_, path, limit| {
                assert_eq!(limit, good.len() as u64);
                fs::write(path, replacement).unwrap();
                Ok(())
            })
            .unwrap_err();
            assert!(error.contains("size or sha256"));
            assert_eq!(fs::read(&out).unwrap(), b"old corpus data");
            assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
        }
    }

    #[test]
    fn verified_cache_is_reused_and_corrupt_cache_is_repaired() {
        let temp = Temp::new();
        let data = b"verified oracle";
        let m = manifest(data);
        let mut requests = 0;
        for _ in 0..2 {
            assert_eq!(
                fetch_into(&temp.0, &m, |url, path, _| {
                    requests += 1;
                    assert!(url.starts_with(SOURCE) && url.ends_with("/png/test.png"));
                    fs::write(path, data).unwrap();
                    Ok(())
                })
                .unwrap(),
                1
            );
        }
        assert_eq!(requests, 1);
        fs::write(temp.0.join("test.png"), b"wrong oracle!!!").unwrap();
        fetch_into(&temp.0, &m, |_, path, _| {
            fs::write(path, data).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read(temp.0.join("test.png")).unwrap(), data);
    }

    #[test]
    fn network_failures_clean_staging_and_nonregular_targets_are_rejected() {
        let temp = Temp::new();
        let m = manifest(b"png");
        assert!(
            fetch_into(&temp.0, &m, |_, path, _| {
                fs::write(path, b"partial").unwrap();
                Err("network failed".into())
            })
            .is_err()
        );
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
        fs::create_dir(temp.0.join("test.png")).unwrap();
        let e = fetch_into(&temp.0, &m, |_, _, _| panic!("must not download over a nonregular file")).unwrap_err();
        assert!(e.contains("regular corpus file"));
    }

    #[test]
    fn stale_download_is_never_overwritten() {
        let temp = Temp::new();
        let stale = temp.0.join(format!(".test.png-{}.download", std::process::id()));
        fs::write(&stale, b"keep this earlier download").unwrap();
        assert!(fetch_into(&temp.0, &manifest(b"png"), |_, _, _| panic!("must not reuse an existing staging file")).is_err());
        assert_eq!(fs::read(stale).unwrap(), b"keep this earlier download");
        assert!(!temp.0.join("test.png").exists());
    }

    #[test]
    fn manifest_rejects_unexpected_names_duplicates_and_resource_budgets() {
        let sha = sha256::hex(b"png");
        for name in ["../test.png", "a/b.png", "a\\b.png", "a:stream.png", "script.exe", "a..png"] {
            assert!(entries(&format!("{sha} 3 {name}\n")).is_err());
        }
        for m in [format!("{sha} 0 a.png"), format!("{sha} {} a.png", 1024 * 1024 + 1), format!("{sha} 3 a.png\n{sha} 3 a.png"), "bad 3 a.png".into()]
        {
            assert!(entries(&m).is_err());
        }
        let m: String = (0..17).map(|i| format!("{sha} 1048576 a{i}.png\n")).collect();
        assert!(entries(&m).is_err());
        let m: String = (0..257).map(|i| format!("{sha} 1 a{i}.png\n")).collect();
        assert!(entries(&m).is_err());
    }

    #[test]
    fn pinned_manifest_contains_the_original_175_pngs_and_redistribution_notice() {
        let e = entries(MANIFEST).unwrap();
        assert_eq!(e.iter().filter(|e| e.name.ends_with(".png")).count(), 175);
        assert!(e.iter().any(|e| e.name == "LICENSE"));
        assert!(e.iter().any(|e| e.name == "PngSuite.README"));
    }

    #[test]
    fn old_curl_without_unknown_length_download_limits_is_rejected() {
        for version in ["curl 7.88.1", "curl 8.3.0", "curl invalid", "not curl"] {
            assert!(!supported_curl(version));
        }
        for version in ["curl 8.4.0 libcurl/8.4.0", "curl 8.21.0 (Windows)", "curl 9.0.0"] {
            assert!(supported_curl(version));
        }
    }
}
