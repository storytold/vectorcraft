//! `cargo xtask grant-sites`: the shipped code that records a plug-in grant. Only the engine's
//! install approval and its load of the plug-in folder's grants file make a `GrantToken` and call
//! `registry::grant`, `registry::install_checked` or `registry::install_for_load`. A new call site
//! fails this check until it is added to the list. It checks the source, not what native code can
//! do at run time.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `(text, file, how many times)` for every place shipped code may name it.
const EXPECTED: &[(&str, &str, usize)] = &[
    ("GrantToken::after_engine_approval", "crates/engine/src/cmd/plugin.rs", 1),
    ("GrantToken::from_engine_grants_file", "crates/engine/src/store.rs", 2),
    ("registry::grant", "crates/engine/src/store.rs", 1),
    ("registry::install_checked", "crates/engine/src/cmd/plugin.rs", 1),
    ("registry::install_for_load", "crates/engine/src/store.rs", 2),
];

/// This file lists the names it counts.
const SELF: &str = "xtask/src/grant_sites.rs";

/// The names the audit counts.
const NAMES: [&str; 5] = [
    "GrantToken::after_engine_approval",
    "GrantToken::from_engine_grants_file",
    "registry::grant",
    "registry::install_checked",
    "registry::install_for_load",
];

pub fn run(root: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    for top in ["crates", "apps", "xtask"] {
        sources(&root.join(top), &mut files);
    }
    if files.len() <= 100 {
        return Err(format!("grant-sites: found only {} source files under {}", files.len(), root.display()));
    }
    let found = scan(root, &files)?;
    let expected: BTreeMap<(&str, String), usize> = EXPECTED.iter().map(|&(name, file, n)| ((name, file.to_string()), n)).collect();
    if found == expected {
        println!("grant-sites: only the listed shipped code makes a grant token or records a grant");
        return Ok(());
    }
    let list =
        |m: &BTreeMap<(&str, String), usize>| m.iter().map(|((name, file), n)| format!("{file}: {name} x{n}")).collect::<Vec<_>>().join("\n  ");
    Err(format!(
        "shipped code that makes a grant token or records a grant differs from EXPECTED in xtask/src/grant_sites.rs\nfound:\n  {}\nexpected:\n  {}",
        list(&found),
        list(&expected)
    ))
}

/// How many times each name occurs in the shipped lines of each of `files`, keyed by the file's
/// path relative to `root`. This file is left out.
fn scan(root: &Path, files: &[PathBuf]) -> Result<BTreeMap<(&'static str, String), usize>, String> {
    let mut found = BTreeMap::new();
    for file in files {
        let rel = file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/");
        if rel == SELF {
            continue;
        }
        let text = std::fs::read_to_string(file).map_err(|e| format!("grant-sites: {}: {e}", file.display()))?;
        for line in shipped(&text) {
            for name in NAMES {
                let n = count(line, name);
                if n > 0 {
                    *found.entry((name, rel.clone())).or_default() += n;
                }
            }
        }
    }
    Ok(found)
}

/// Every `.rs` file under `dir`, without test files and folders.
pub fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    collect(dir, false, out);
}

/// [`sources`], with the test files and the folders `tests` and `benches`.
pub fn sources_and_tests(dir: &Path, out: &mut Vec<PathBuf>) {
    collect(dir, true, out);
}

fn collect(dir: &Path, with_tests: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            let is_left_out =
                matches!(name.as_str(), "examples" | "target" | "fuzz") || (!with_tests && matches!(name.as_str(), "tests" | "benches"));
            if !is_left_out {
                collect(&path, with_tests, out);
            }
        } else if name.ends_with(".rs") && (with_tests || (name != "tests.rs" && !name.starts_with("tests_") && !name.ends_with("_tests.rs"))) {
            out.push(path);
        }
    }
}

/// The lines of `text` that ship: not comments, and nothing from a top-level `#[cfg(test)] mod x {`
/// on.
fn shipped(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let opens_test_module = |i: usize| {
        lines[i] == "#[cfg(test)]"
            && lines[i + 1..].iter().find(|l| !l.trim().is_empty()).is_some_and(|l| l.starts_with("mod ") && l.trim_end().ends_with('{'))
    };
    let end = (0..lines.len()).find(|&i| opens_test_module(i)).unwrap_or(lines.len());
    lines[..end].iter().copied().filter(|l| !l.trim_start().starts_with("//")).collect()
}

/// How many times `name` occurs in `line` as a whole path (`registry::grant`, not `registry::granted`).
fn count(line: &str, name: &str) -> usize {
    line.match_indices(name).filter(|(at, _)| !line[at + name.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The audit's own filters: a test module and comments are left out, a longer name isn't counted.
    #[test]
    fn the_audit_skips_test_code_and_comments() {
        let text = "fn a() { registry::grant(t); }\n// registry::grant(t)\nfn b() { registry::granted(id); }\n\n#[cfg(test)]\n\nmod tests {\n    registry::grant(t);\n}\n";
        let lines = shipped(text);
        assert_eq!(lines.iter().map(|l| count(l, "registry::grant")).sum::<usize>(), 1, "{lines:?}");
    }

    /// The walk leaves out test files and folders and this file; a shipped call site is counted.
    #[test]
    fn the_audit_counts_shipped_files_only() {
        let dir = std::env::temp_dir().join(format!("vc-grant-sites-{}", std::process::id()));
        let file = |p: &str| {
            let path = dir.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "fn f() { registry::grant(t); }\n").unwrap();
        };
        for p in [
            "crates/x/src/lib.rs",
            "crates/x/src/tests.rs",
            "crates/x/src/a_tests.rs",
            "crates/x/tests/it.rs",
            "crates/x/benches/b.rs",
            "xtask/src/grant_sites.rs",
        ] {
            file(p);
        }
        let mut files = Vec::new();
        for top in ["crates", "apps", "xtask"] {
            sources(&dir.join(top), &mut files);
        }
        let found = scan(&dir, &files);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.unwrap(), BTreeMap::from([(("registry::grant", "crates/x/src/lib.rs".to_owned()), 1)]));
    }
}
