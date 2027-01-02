//! Verify that PDF reading and writing use one immutable shared crate and patched backends, that SVG import
//! uses the patched usvg, and that JPEG XL images are read with the patched jxl-oxide.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// The craft-libs repository and commit the workspace pins (Cargo.toml).
pub const REPO: &str = "https://github.com/storytold/craft-libs";
const REV: &str = "96cff4a41b5dfd3f0704814b722b4bb439c2b79e";
const PACKAGES: &[(&str, &str, &str)] = &[
    ("craft-pdf", "0.1.0", REV),
    ("krilla", "0.8.2", REV),
    ("hayro-syntax", "0.7.2", REV),
    ("hayro-interpret", "0.7.0", REV),
    ("hayro-jbig2", "0.3.0", REV),
    ("hayro-cmap", "0.1.0", REV),
    ("hayro-postscript", "0.1.0", REV),
    // The patched JPEG XL decoder also counts ICC profiles, splines, patches and noise toward its memory limit.
    ("jxl-color", "0.11.0", REV),
    ("jxl-frame", "0.13.3", REV),
    ("jxl-oxide", "0.12.6", REV),
    ("jxl-render", "0.12.4", REV),
];
/// The usvg that SVG import reads drawings with. Another dependency resolves an older usvg beside it.
const USVG: (&str, &str, &str) = ("usvg", "0.48.1", REV);
/// The crates that SVG import reads drawings through: its own, and the shared one that gives it the parsed tree.
const SVG_READERS: &[&str] = &["vectorcraft-svg", "craft-svg"];

/// The resolved source of a craft-libs package at `rev`.
fn source(rev: &str) -> String {
    format!("git+{REPO}?rev={rev}#{rev}")
}

/// `cargo xtask pdf-deps`: an error when a PDF, SVG or JPEG XL package that the workspace at `root` resolves
/// has another version or source than the pinned one.
pub fn run(root: &Path) -> Result<(), String> {
    validate(&resolved(root)?)?;
    println!("PDF, SVG and JPEG XL: shared crate, patched backends, patched usvg and patched jxl-oxide match their pinned sources");
    Ok(())
}

/// `cargo metadata` with every package that `Cargo.lock` resolves.
pub fn resolved(root: &Path) -> Result<Value, String> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(root)
        .args(["metadata", "--locked", "--format-version", "1"])
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo metadata: {}", String::from_utf8_lossy(&output.stderr)));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("cargo metadata: {e}"))
}

fn validate(metadata: &Value) -> Result<(), String> {
    let packages = metadata.get("packages").and_then(Value::as_array).ok_or("cargo metadata has no packages")?;
    for &(name, version, rev) in PACKAGES {
        let source = source(rev);
        let package = only(packages, name)?;
        if package.get("version").and_then(Value::as_str) != Some(version) || package.get("source").and_then(Value::as_str) != Some(source.as_str()) {
            return Err(format!("{name}: expected {version} from {source}; got {package}"));
        }
    }
    let nodes = metadata.pointer("/resolve/nodes").and_then(Value::as_array).ok_or("cargo metadata has no resolved dependencies")?;
    let (name, version, rev) = USVG;
    let source = source(rev);
    for reader in SVG_READERS {
        let id = text(only(packages, reader)?, "id");
        let deps = nodes.iter().find(|n| text(n, "id") == id).and_then(|n| n.get("deps")).and_then(Value::as_array);
        let used: Vec<_> = deps.into_iter().flatten().map(|d| text(d, "pkg")).collect();
        let found: Vec<_> = packages
            .iter()
            .filter(|p| text(p, "name") == name && used.contains(&text(p, "id")))
            .map(|p| (text(p, "version"), text(p, "source")))
            .collect();
        if found != [(version, source.as_str())] {
            return Err(format!("{name}: expected {reader} to use {version} from {source}; got {found:?}"));
        }
    }
    Ok(())
}

/// The one package named `name`. A second one could come from another source and go unchecked, so it is an error.
fn only<'a>(packages: &'a [Value], name: &str) -> Result<&'a Value, String> {
    let mut found = packages.iter().filter(|p| text(p, "name") == name);
    let package = found.next().ok_or_else(|| format!("{name}: missing resolved package"))?;
    match found.next() {
        Some(_) => Err(format!("{name}: expected one resolved package")),
        None => Ok(package),
    }
}

/// The text at `key`, or nothing when there is none.
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The pinned packages, then the patched usvg, then the crates that read drawings with it.
    fn metadata() -> Value {
        let mut packages: Vec<_> =
            PACKAGES.iter().map(|(name, version, rev)| json!({"name":name, "version":version, "source":source(rev)})).collect();
        let (name, version, rev) = USVG;
        packages.push(json!({"id":"patched usvg", "name":name, "version":version, "source":source(rev)}));
        packages.extend(SVG_READERS.iter().map(|name| json!({"id":name, "name":name})));
        let nodes: Vec<_> = SVG_READERS.iter().map(|name| json!({"id":name, "deps":[{"name":"usvg", "pkg":"patched usvg"}]})).collect();
        json!({"packages": packages, "resolve": {"nodes": nodes}})
    }

    #[test]
    fn accepts_pinned_pdf_packages_without_changing_printer_transport() {
        let mut m = metadata();
        m["packages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"craft-print", "version":"0.1.0", "source":"git+https://github.com/storytold/craft-libs?rev=d991bf6792f8ade99c51358bf3c1d902c8cd96b5#d991bf6792f8ade99c51358bf3c1d902c8cd96b5"}));
        assert_eq!(validate(&m), Ok(()));
    }

    #[test]
    fn rejects_missing_or_duplicate_pdf_packages() {
        for index in 0..PACKAGES.len() {
            let mut m = metadata();
            m["packages"].as_array_mut().unwrap().remove(index);
            assert!(validate(&m).is_err());
            let mut m = metadata();
            let duplicate = m["packages"][index].clone();
            m["packages"].as_array_mut().unwrap().push(duplicate);
            assert!(validate(&m).is_err());
        }
    }

    /// A second copy of a crate that reads drawings could use a usvg that nothing checks.
    #[test]
    fn rejects_missing_or_duplicate_svg_readers() {
        for reader in SVG_READERS {
            let mut m = metadata();
            m["packages"].as_array_mut().unwrap().retain(|p| text(p, "name") != *reader);
            assert_eq!(validate(&m), Err(format!("{reader}: missing resolved package")));
            let mut m = metadata();
            m["packages"].as_array_mut().unwrap().push(json!({"id":"second copy", "name":reader}));
            assert_eq!(validate(&m), Err(format!("{reader}: expected one resolved package")));
        }
    }

    /// An older usvg from the registry may be there too, but the one SVG import uses is the patched copy.
    #[test]
    fn usvg_of_svg_import_is_the_patched_copy() {
        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let mut m = metadata();
        let older = json!({"id":"older usvg", "name":"usvg", "version":"0.45.1", "source":registry});
        m["packages"].as_array_mut().unwrap().push(older);
        assert_eq!(validate(&m), Ok(()));

        // One of the crates that read drawings takes another usvg, the copy and another, or none, while the copy is
        // still resolved for the other crate.
        let (copy, other) = (json!({"name":"usvg", "pkg":"patched usvg"}), json!({"name":"older", "pkg":"older usvg"}));
        for (index, reader) in SVG_READERS.iter().enumerate() {
            for deps in [json!([other]), json!([copy, other]), json!([])] {
                let mut m = m.clone();
                m["resolve"]["nodes"][index]["deps"] = deps;
                assert!(validate(&m).unwrap_err().starts_with(&format!("usvg: expected {reader} to use 0.48.1 ")));
            }
        }

        // The patch line is gone, or a newer usvg from the registry takes the place of the copy.
        for (field, value) in [("source", registry), ("version", "0.51.0")] {
            let mut m = m.clone();
            m["packages"][PACKAGES.len()][field] = json!(value);
            assert!(validate(&m).unwrap_err().starts_with("usvg: "));
        }
    }

    #[test]
    fn rejects_registry_local_version_and_revision_drift() {
        for index in 0..PACKAGES.len() {
            for (field, value) in [
                ("source", Value::Null),
                ("source", json!("registry+https://github.com/rust-lang/crates.io-index")),
                ("source", json!("git+https://github.com/storytold/craft-libs?branch=main#other")),
                ("source", json!(source("92d392cff132eaf53e13afff77f38b5c11b73aa0"))),
                ("version", json!("0.99.0")),
            ] {
                let mut m = metadata();
                m["packages"][index][field] = value;
                assert!(validate(&m).is_err());
            }
        }
    }
}
