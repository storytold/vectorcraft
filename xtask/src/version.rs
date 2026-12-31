//! `cargo xtask version [set X.Y.Z[-pre]]`: the workspace version, the single source of truth.
//! `cargo xtask version check <file>` compares it with the release tags in the file.
//!
//! The version lives in `[workspace.package] version` in the root `Cargo.toml`; every crate
//! inherits it with `version.workspace = true`, and the packaging scripts read it from here.

use std::path::Path;

/// The `version = "…"` value inside `[workspace.package]`.
pub fn read(manifest: &str) -> Result<String, String> {
    let (_, line) = find_line(manifest)?;
    let v = line.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string()).unwrap_or_default();
    if v.is_empty() {
        return Err("empty [workspace.package] version".into());
    }
    Ok(v)
}

/// `manifest` with the workspace version replaced; everything else is byte-for-byte unchanged.
pub fn replace(manifest: &str, new: &str) -> Result<String, String> {
    validate(new)?;
    let (idx, _) = find_line(manifest)?;
    let mut out = String::with_capacity(manifest.len() + 8);
    for (i, line) in manifest.split_inclusive('\n').enumerate() {
        if i == idx {
            let eol = if line.ends_with("\r\n") {
                "\r\n"
            } else if line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            out.push_str(&format!("version = \"{new}\"{eol}"));
        } else {
            out.push_str(line);
        }
    }
    Ok(out)
}

/// Semver without build metadata: `MAJOR.MINOR.PATCH` plus an optional `-pre.release` tag.
pub fn validate(v: &str) -> Result<(), String> {
    let bad = || Err(format!("`{v}` is not a version like 1.2.3 or 1.2.3-rc.1"));
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() != 3 || nums.iter().any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || (n.len() > 1 && n.starts_with('0'))) {
        return bad();
    }
    if let Some(p) = pre
        && (p.is_empty()
            || p.split('.').any(|id| {
                id.is_empty()
                    || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    || (id.len() > 1 && id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()))
            }))
    {
        return bad();
    }
    Ok(())
}

/// Index and text of the `version` line in `[workspace.package]`.
fn find_line(manifest: &str) -> Result<(usize, &str), String> {
    let mut in_section = false;
    for (i, line) in manifest.lines().enumerate() {
        let t = line.trim();
        if t.starts_with('[') {
            in_section = t == "[workspace.package]";
            continue;
        }
        if in_section
            && let Some(rest) = t.strip_prefix("version")
            && rest.trim_start().starts_with('=')
        {
            return Ok((i, line));
        }
    }
    Err("no `version = \"…\"` in [workspace.package] of the root Cargo.toml".into())
}

/// Runs `version` with `args`: prints the workspace version of `root`, sets it, or with `check <file>` fails unless it is
/// higher than every release tag in the file.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let path = root.join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    match args {
        [] => {
            println!("{}", read(&text)?);
            Ok(())
        }
        ["set", new] => {
            let old = read(&text)?;
            let updated = replace(&text, new)?;
            // Write atomically: a half-written root manifest breaks every build in the workspace.
            let tmp = root.join("target").join("Cargo.toml.xtask-version");
            std::fs::create_dir_all(root.join("target")).map_err(|e| format!("create target/: {e}"))?;
            std::fs::write(&tmp, updated).map_err(|e| format!("write {}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &path).map_err(|e| format!("replace {}: {e}", path.display()))?;
            // Refresh the workspace members' entries in Cargo.lock (no dependency upgrades).
            let mut c = crate::cargo();
            c.args(["update", "--workspace", "--offline"]);
            if crate::run(c, "cargo update --workspace --offline").is_err() {
                let mut c = crate::cargo();
                c.args(["update", "--workspace"]);
                crate::run(c, "cargo update --workspace")?;
            }
            println!("version: {old} -> {new}");
            if let Some(reminder) = crate::whats_new::reminder(root, new) {
                println!("{reminder}");
            }
            Ok(())
        }
        ["check", file] => {
            let tags = std::fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
            println!("{}", above_releases(&read(&text)?, &tags)?);
            Ok(())
        }
        _ => Err("usage: cargo xtask version [set X.Y.Z[-pre]]\n       cargo xtask version check <release tags file>".into()),
    }
}

/// The numbers of the version `v`, without its pre-release tag.
pub fn numbers(v: &str) -> Result<[u64; 3], String> {
    validate(v)?;
    let core = v.split_once('-').map_or(v, |(core, _)| core);
    let numbers = core.split('.').map(str::parse).collect::<Result<Vec<u64>, _>>().map_err(|e| format!("`{v}`: {e}"))?;
    numbers.try_into().map_err(|_| format!("`{v}` does not have three numbers"))
}

/// Whether `v` is a version `main` has between releases, like `0.29.0-dev`.
pub fn is_dev(v: &str) -> bool {
    v.split_once('-').is_some_and(|(_, pre)| pre == "dev" || pre.starts_with("dev."))
}

/// Says that `version` is higher than every release of `tags`, or fails. `tags` has the tag of one published release a
/// line, without the releases GitHub marks as pre-releases. A release candidate made the latest release keeps its tag,
/// `v1.2.3-rc.1`, and counts as 1.2.3; other tags are left out.
fn above_releases(version: &str, tags: &str) -> Result<String, String> {
    let newest = tags.lines().filter_map(|tag| numbers(tag.trim().strip_prefix('v')?).ok()).max();
    let [major, minor, patch] = newest.ok_or("no release tag like v1.2.3 to compare the version with")?;
    // A pre-release comes before the release with its numbers, so only higher numbers are above it.
    if numbers(version)? > [major, minor, patch] {
        return Ok(format!("version: {version} is higher than the newest release, {major}.{minor}.{patch}"));
    }
    Err(format!(
        "the version is {version}, which is not higher than the newest release, {major}.{minor}.{patch}: run `cargo xtask version set {major}.{}.0-dev` on main (docs/releasing.md)",
        minor.saturating_add(1)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[workspace]\nmembers = [\"a\"]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace.dependencies]\nfoo = { version = \"1\" }\n";

    #[test]
    fn reads_the_workspace_version() {
        assert_eq!(read(MANIFEST).unwrap(), "0.1.0");
        assert!(read("[package]\nversion = \"1.0.0\"\n").is_err());
    }

    #[test]
    fn replaces_only_the_workspace_version() {
        let out = replace(MANIFEST, "1.2.3-rc.1").unwrap();
        assert_eq!(read(&out).unwrap(), "1.2.3-rc.1");
        assert_eq!(out, MANIFEST.replace("version = \"0.1.0\"", "version = \"1.2.3-rc.1\""));
        assert!(out.contains("foo = { version = \"1\" }"));
    }

    #[test]
    fn keeps_crlf_line_endings() {
        let crlf = MANIFEST.replace('\n', "\r\n");
        let out = replace(&crlf, "2.0.0").unwrap();
        assert_eq!(out, crlf.replace("\"0.1.0\"", "\"2.0.0\""));
    }

    #[test]
    fn validates_versions() {
        for ok in ["0.1.0", "1.20.300", "1.0.0-rc.1", "1.0.0-alpha", "1.0.0-x-y.2", "1.0.0-0", "1.0.0-rc.0", "1.0.0-01a", "1.0.0-01-2"] {
            assert!(validate(ok).is_ok(), "{ok}");
        }
        for bad in ["1.0", "1.0.0.0", "v1.0.0", "01.0.0", "1.0.0-", "1.0.0-a..b", "1.0.0+meta", "1.a.0", "", "1.0.0-00", "1.0.0-rc.01"] {
            assert!(validate(bad).is_err(), "{bad}");
        }
        assert!(replace(MANIFEST, "nope").is_err());
        assert!(replace(MANIFEST, "1.0.0-rc.01").is_err());
    }

    /// Release tags in no order; the last two are no versions to compare with.
    const TAGS: &str = "v0.9.0\nv0.27.0\nv0.26.4\nnightly\n1.0.0\n";

    #[test]
    fn a_version_above_the_newest_release_passes() {
        for version in ["0.27.1", "0.28.0", "0.28.0-dev", "0.28.0-rc.1", "0.29.0-dev", "0.100.0", "1.0.0-dev"] {
            assert_eq!(above_releases(version, TAGS), Ok(format!("version: {version} is higher than the newest release, 0.27.0")));
        }
    }

    #[test]
    fn a_version_that_is_released_or_older_names_the_next_one() {
        for version in ["0.27.0", "0.27.0-dev", "0.27.0-rc.9", "0.25.3", "0.9.10"] {
            let error = above_releases(version, TAGS).unwrap_err();
            assert!(error.contains(&format!("the version is {version},")) && error.contains("version set 0.28.0-dev`"), "{error}");
        }
    }

    #[test]
    fn a_candidate_made_the_latest_release_counts() {
        let tags = format!("{TAGS}v0.29.0-rc.1\n");
        assert!(above_releases("0.29.0-dev", &tags).unwrap_err().contains("version set 0.30.0-dev`"));
        assert!(above_releases("0.30.0-dev", &tags).unwrap().contains("the newest release, 0.29.0"));
    }

    #[test]
    fn the_check_reads_the_manifest_and_the_tags() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), MANIFEST).unwrap();
        let tags = dir.path().join("tags");
        let file = tags.to_str().unwrap();
        assert!(run(dir.path(), &["check", file]).unwrap_err().contains(&format!("read {file}: ")));
        std::fs::write(&tags, "v0.0.9\n").unwrap();
        assert_eq!(run(dir.path(), &["check", file]), Ok(()));
        std::fs::write(&tags, "v0.1.0\n").unwrap();
        assert!(run(dir.path(), &["check", file]).unwrap_err().contains("the version is 0.1.0,"));
    }

    #[test]
    fn versions_that_cannot_be_compared_are_errors() {
        for tags in ["", "nightly\n1.0.0\n"] {
            assert!(above_releases("0.29.0-dev", tags).unwrap_err().contains("no release tag like"), "{tags}");
        }
        assert!(above_releases("0.29", TAGS).unwrap_err().contains("`0.29` is not a version"));
        assert!(above_releases("99999999999999999999.0.0", TAGS).unwrap_err().contains("99999999999999999999.0.0"));
    }

    #[test]
    fn only_the_dev_tag_marks_a_version_between_releases() {
        for (version, dev) in [
            ("0.29.0-dev", true),
            ("0.29.0-dev.3", true),
            ("0.29.0", false),
            ("0.29.0-rc.1", false),
            ("0.29.0-device", false),
            ("0.29.0-rc.dev", false),
        ] {
            assert_eq!(is_dev(version), dev, "{version}");
        }
    }

    #[test]
    fn the_real_manifest_has_a_valid_version() {
        let text = std::fs::read_to_string(crate::root().join("Cargo.toml")).unwrap();
        assert_eq!(validate(&read(&text).unwrap()), Ok(()));
    }
}
