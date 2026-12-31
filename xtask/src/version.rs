//! `cargo xtask version [set X.Y.Z[-pre]]`: the workspace version, the single source of truth.
//! `cargo xtask version set release` takes the `-dev` off for a release. `version next <file>`, `version set next <file>`
//! and `version check <file>` compare the version with the release tags in the file.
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

const USAGE: &str = "usage: cargo xtask version [set X.Y.Z[-pre] | set release]
       cargo xtask version next <release tags file>
       cargo xtask version set next <release tags file>
       cargo xtask version check <release tags file>";

/// Runs `version` with `args` on the workspace in `root`:
///
/// - none prints the version, and `set X.Y.Z[-pre]` sets it;
/// - `set release` takes the `-dev` off, and fails when there is none;
/// - `next <file>` prints the version `main` has after the newest release tag in the file, and `set next <file>` sets it
///   unless the version is already that high;
/// - `check <file>` fails unless the version is higher than every release tag in the file.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let path = root.join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let tags = |file: &str| std::fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"));
    match args {
        [] => println!("{}", read(&text)?),
        ["next", file] => println!("{}", next(newest_release(&tags(file)?)?)),
        ["check", file] => println!("{}", above_releases(&read(&text)?, &tags(file)?)?),
        ["set", "release"] => set(root, &text, &without_dev(&read(&text)?)?)?,
        ["set", "next", file] => {
            let version = read(&text)?;
            match raised(&version, &tags(file)?)? {
                Some(next) => set(root, &text, &next)?,
                None => println!("version: {version} stays, it is not lower than the version after the newest release"),
            }
        }
        ["set", new] if *new != "next" => set(root, &text, new)?,
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// Writes the version `new` to the manifest of `root`, whose text is `manifest`, and to its lock file.
fn set(root: &Path, manifest: &str, new: &str) -> Result<(), String> {
    let path = root.join("Cargo.toml");
    let old = read(manifest)?;
    let updated = replace(manifest, new)?;
    // Write atomically: a half-written root manifest breaks every build in the workspace.
    let tmp = root.join("target").join("Cargo.toml.xtask-version");
    std::fs::create_dir_all(root.join("target")).map_err(|e| format!("create target/: {e}"))?;
    let write = |text: &str| {
        std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("replace {}: {e}", path.display()))
    };
    write(&updated)?;
    // Refresh the workspace members' entries in Cargo.lock (no dependency upgrades).
    let update = |args: &[&str]| {
        let mut c = crate::cargo();
        c.current_dir(root).args(args);
        crate::run(c, &format!("cargo {}", args.join(" ")))
    };
    if update(&["update", "--workspace", "--offline"]).is_err()
        && let Err(error) = update(&["update", "--workspace"])
    {
        // The old version goes back, so that the manifest and the lock file agree and the command can run again.
        write(manifest)?;
        return Err(error);
    }
    println!("version: {old} -> {new}");
    if let Some(reminder) = crate::whats_new::reminder(root, new) {
        println!("{reminder}");
    }
    Ok(())
}

/// The numbers of the version `v`, without its pre-release tag.
pub fn numbers(v: &str) -> Result<[u64; 3], String> {
    validate(v)?;
    let core = v.split_once('-').map_or(v, |(core, _)| core);
    let numbers = core.split('.').map(str::parse).collect::<Result<Vec<u64>, _>>().map_err(|e| format!("`{v}`: {e}"))?;
    numbers.try_into().map_err(|_| format!("`{v}` does not have three numbers"))
}

/// Whether `v` is a version `main` has between releases, like `0.28.0-dev`.
pub fn is_dev(v: &str) -> bool {
    v.split_once('-').is_some_and(|(_, pre)| pre == "dev" || pre.starts_with("dev."))
}

/// The release that the `-dev` version `v` comes before.
fn without_dev(v: &str) -> Result<String, String> {
    validate(v)?;
    match v.split_once('-') {
        Some((release, _)) if is_dev(v) => Ok(release.into()),
        _ => Err(format!("the version is {v}, which has no -dev to take off")),
    }
}

/// The numbers of the newest release of `tags`, which has the tag of one published release a line, without the releases
/// GitHub marks as pre-releases. A release candidate made the latest release keeps its tag, `v1.2.3-rc.1`, and counts as
/// 1.2.3; other tags are left out.
fn newest_release(tags: &str) -> Result<[u64; 3], String> {
    let newest = tags.lines().filter_map(|tag| numbers(tag.trim().strip_prefix('v')?).ok()).max();
    newest.ok_or_else(|| "no release tag like v1.2.3 to compare the version with".into())
}

/// The version of `main` after the release with the numbers `release`: the minor version after it, with `-dev`.
fn next([major, minor, _]: [u64; 3]) -> String {
    format!("{major}.{}.0-dev", minor.saturating_add(1))
}

/// The version after the newest release of `tags`, or `None` when `version` has its numbers or higher ones.
fn raised(version: &str, tags: &str) -> Result<Option<String>, String> {
    let next = next(newest_release(tags)?);
    Ok((numbers(version)? < numbers(&next)?).then_some(next))
}

/// Says that `version` is higher than every release of `tags`, or fails and names the version after the newest one.
fn above_releases(version: &str, tags: &str) -> Result<String, String> {
    let release = newest_release(tags)?;
    let [major, minor, patch] = release;
    // A pre-release comes before the release with its numbers, so only higher numbers are above it.
    if numbers(version)? > release {
        return Ok(format!("version: {version} is higher than the newest release, {major}.{minor}.{patch}"));
    }
    Err(format!(
        "the version is {version}, which is not higher than the newest release, {major}.{minor}.{patch}: run `cargo xtask version set {}` on main (docs/releasing.md)",
        next(release)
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
    fn the_next_version_is_the_minor_version_after_the_newest_release() {
        for (tags, version) in [
            ("v0.27.0\n", "0.28.0-dev"),
            ("v0.27.0\nv0.27.3\n", "0.28.0-dev"),
            // A patch release of an older line, published last.
            ("v0.26.4\nv0.27.0\nv0.26.3\n", "0.28.0-dev"),
            ("v0.9.0\nv0.10.0\n", "0.11.0-dev"),
            ("v0.27.0\nv1.0.0\n", "1.1.0-dev"),
            ("v0.27.0\nnightly\n", "0.28.0-dev"),
        ] {
            assert_eq!(newest_release(tags).map(next).as_deref(), Ok(version), "{tags}");
        }
    }

    #[test]
    fn the_version_is_raised_and_never_lowered() {
        for version in ["0.25.3", "0.27.0", "0.27.0-dev", "0.27.4-dev"] {
            assert_eq!(raised(version, TAGS), Ok(Some("0.28.0-dev".into())), "{version}");
        }
        for version in ["0.28.0-dev", "0.28.0-rc.1", "0.28.0", "0.28.1-dev", "0.29.0-dev", "1.0.0"] {
            assert_eq!(raised(version, TAGS), Ok(None), "{version}");
        }
    }

    #[test]
    fn only_a_dev_version_becomes_a_release() {
        assert_eq!(without_dev("0.28.0-dev").as_deref(), Ok("0.28.0"));
        assert_eq!(without_dev("0.28.1-dev.2").as_deref(), Ok("0.28.1"));
        for version in ["0.28.0", "0.28.0-rc.1", "0.28.0-device"] {
            assert!(without_dev(version).unwrap_err().contains(&format!("the version is {version},")), "{version}");
        }
        assert!(without_dev("0.28.0-dev.01").unwrap_err().contains("`0.28.0-dev.01` is not a version"));
    }

    #[test]
    fn set_next_and_set_release_write_the_manifest_and_the_lock_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = |file: &str| dir.path().join(file);
        let manifest = "[workspace]\nmembers = [\"a\"]\nresolver = \"3\"\n\n[workspace.package]\nversion = \"0.27.0\"\n";
        std::fs::write(path("Cargo.toml"), manifest).unwrap();
        std::fs::create_dir_all(path("a/src")).unwrap();
        std::fs::write(path("a/Cargo.toml"), "[package]\nname = \"a\"\nversion.workspace = true\nedition = \"2024\"\n").unwrap();
        std::fs::write(path("a/src/lib.rs"), "").unwrap();
        std::fs::write(path("tags"), TAGS).unwrap();
        let tags = path("tags");
        let next = ["set", "next", tags.to_str().unwrap()];
        let has = |version: &str| {
            assert_eq!(std::fs::read_to_string(path("Cargo.toml")).unwrap(), manifest.replace("0.27.0", version));
            let lock = std::fs::read_to_string(path("Cargo.lock")).unwrap();
            assert!(lock.contains(&format!("name = \"a\"\nversion = \"{version}\"\n")), "{lock}");
        };

        assert_eq!(run(dir.path(), &next[1..]), Ok(()));
        assert_eq!(std::fs::read_to_string(path("Cargo.toml")).unwrap(), manifest, "`next` only prints");
        assert!(run(dir.path(), &["next", "no-such-file"]).unwrap_err().contains("read no-such-file: "));
        assert!(run(dir.path(), &["set", "release"]).unwrap_err().contains("has no -dev"));
        assert_eq!(run(dir.path(), &next), Ok(()));
        has("0.28.0-dev");
        assert_eq!(run(dir.path(), &["set", "release"]), Ok(()));
        has("0.28.0");
        assert_eq!(run(dir.path(), &next), Ok(()));
        has("0.28.0");
        assert_eq!(run(dir.path(), &["set", "next"]), Err(USAGE.into()));
        has("0.28.0");
    }

    #[test]
    fn a_failed_update_of_the_lock_file_puts_the_old_version_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Cargo.toml");
        // The member has no folder, so cargo cannot read the workspace.
        std::fs::write(&path, MANIFEST).unwrap();
        assert!(run(dir.path(), &["set", "0.2.0"]).unwrap_err().contains("cargo update --workspace"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), MANIFEST);
    }

    #[test]
    fn versions_that_cannot_be_compared_are_errors() {
        for tags in ["", "nightly\n1.0.0\n"] {
            assert!(above_releases("0.29.0-dev", tags).unwrap_err().contains("no release tag like"), "{tags}");
            assert!(raised("0.29.0-dev", tags).unwrap_err().contains("no release tag like"), "{tags}");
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
