//! Every library's doc tests deny unsafe code.
//!
//! Rustdoc compiles each doc test as a crate of its own, without the workspace's `[lints]` table
//! and without the library's own `#![forbid(unsafe_code)]`, so an `unsafe` block in a doc comment
//! passes `cargo test --doc`. Rustdoc adds the attributes in `#![doc(test(attr(...)))]` to every
//! doc test, so each library root carries `#![doc(test(attr(forbid(unsafe_code))))]`, or
//! `deny` where the library itself relies on the workspace's `deny`. `cargo xtask layers` runs
//! this check.

use serde_json::Value;
use std::path::Path;

/// Crate roots larger than this are reported instead of read.
const MAX_ROOT_BYTES: u64 = 8 * 1024 * 1024;

/// The problems found in the workspace's library roots, one line each.
pub fn check(meta: &Value) -> Result<Vec<String>, String> {
    let pkgs = meta["packages"].as_array().ok_or("metadata: no packages array")?;
    let root = Path::new(meta["workspace_root"].as_str().unwrap_or_default());
    let mut out = Vec::new();
    for p in pkgs {
        let name = p["name"].as_str().ok_or("package without name")?;
        for t in p["targets"].as_array().into_iter().flatten() {
            let kinds: Vec<&str> = t["kind"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let doc_tested = t["doctest"].as_bool() == Some(true) && kinds.iter().any(|k| matches!(*k, "lib" | "rlib" | "proc-macro"));
            if !doc_tested {
                continue;
            }
            let path = t["src_path"].as_str().ok_or_else(|| format!("{name}: library target without src_path"))?;
            if let Some(problem) = check_root(name, root, Path::new(path))? {
                out.push(problem);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn check_root(name: &str, root: &Path, path: &Path) -> Result<Option<String>, String> {
    let shown = path.strip_prefix(root).unwrap_or(path).display();
    let len = std::fs::metadata(path).map_err(|e| format!("{shown}: {e}"))?.len();
    if len > MAX_ROOT_BYTES {
        return Ok(Some(format!("{name}: {shown} is larger than {MAX_ROOT_BYTES} bytes")));
    }
    let src = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
    Ok(problem(&src).map(|p| format!("{name}: {shown}: {p}")))
}

/// What a library root is missing, or `None` when its doc tests deny unsafe code at least as
/// strictly as the library does.
fn problem(src: &str) -> Option<&'static str> {
    let attrs: Vec<String> =
        src.lines().map(|l| l.chars().filter(|c| !c.is_whitespace()).collect::<String>()).filter(|l| l.starts_with("#![")).collect();
    let forbids = attrs.iter().any(|a| a == "#![forbid(unsafe_code)]");
    let doc_test = |level: &str| attrs.iter().any(|a| a.starts_with("#![doc(test(") && a.contains(&format!("{level}(unsafe_code)")));
    if doc_test("forbid") {
        None
    } else if forbids {
        Some("forbids unsafe code but its doc tests do not: add #![doc(test(attr(forbid(unsafe_code))))]")
    } else if doc_test("deny") {
        None
    } else {
        Some("its doc tests allow unsafe code: add #![doc(test(attr(deny(unsafe_code))))]")
    }
}

#[cfg(test)]
mod tests {
    use super::problem;

    #[test]
    fn a_forbidding_library_needs_forbid_in_its_doc_tests() {
        assert_eq!(problem("#![forbid(unsafe_code)]\n#![doc(test(attr(forbid(unsafe_code))))]\n"), None);
        assert!(problem("#![forbid(unsafe_code)]\n").is_some_and(|p| p.contains("forbid(unsafe_code))))")));
        assert!(problem("#![forbid(unsafe_code)]\n#![doc(test(attr(deny(unsafe_code))))]\n").is_some_and(|p| p.contains("forbid")));
    }

    #[test]
    fn a_library_on_the_workspace_deny_needs_deny_or_forbid() {
        assert_eq!(problem("//! Docs.\n#![doc(test(attr(deny(unsafe_code))))]\n"), None);
        assert_eq!(problem("#![doc(test(attr(forbid(unsafe_code))))]\n"), None);
        assert!(problem("//! Docs.\npub fn f() {}\n").is_some_and(|p| p.contains("deny(unsafe_code))))")));
    }

    #[test]
    fn comments_other_lints_and_allow_do_not_count() {
        assert!(problem("// #![doc(test(attr(deny(unsafe_code))))]\n").is_some());
        assert!(problem("//! `#![doc(test(attr(deny(unsafe_code))))]`\n").is_some());
        assert!(problem("#![doc(test(attr(allow(unsafe_code))))]\n").is_some());
        assert!(problem("#![doc(test(attr(deny(warnings))))]\n").is_some());
        assert!(problem("#![deny(unsafe_code)]\n").is_some());
    }

    #[test]
    fn spacing_and_other_attributes_in_the_list_are_accepted() {
        assert_eq!(problem("#![doc(test(attr(deny(warnings), forbid( unsafe_code ))))]\n#![forbid(unsafe_code)]\n"), None);
    }
}
