//! The `undeclared-read` rule: a file that a crate reads from another crate's folder and does not declare.
//!
//! CI tests only the crates that a pull request reaches: those that own a changed file, those that declare a
//! read of it in `[package.metadata.craft] reads` of their `Cargo.toml`, and those that depend on either. A test
//! that reads `../../apps` without the declaration does not run for a change in `apps`, so the change passes and
//! the main branch fails after the merge.
//!
//! The rule reads the paths that the code writes out: the text of an `include!`, `include_str!` or
//! `include_bytes!`, a `#[path = "…"]` outside a block, and a path from `env!("CARGO_MANIFEST_DIR")`, with
//! `concat!` or with `join`. It reports one that leads to another member of the workspace, or to a folder that
//! holds members, when no entry of `reads` names it or a folder around it. It does not report:
//!
//! - a folder of which `reads` names a part, because code can add the rest of the path to it in a local;
//! - a file of a crate that the crate depends on, also through others, whose changes reach it already;
//! - a file that belongs to no member, such as a font in `assets`;
//! - the root of the workspace, or a path that a local or a function gives.
//!
//! A change of a `Cargo.toml` alone is not checked: the rule looks at the changed lines of the sources.

use std::collections::{BTreeSet, HashMap};

use super::command_params::literal;
use super::flow::{Span, arguments};
use super::plugin_time::{entries, package_of};
use super::{File, Hit, Rule, contains, crate_of, enclosing_open, macro_calls, matching, skip_ws, split_args, words};

/// The macros that read a file next to the source.
pub(super) const INCLUDES: &[&str] = &["include", "include_str", "include_bytes"];

/// What the rule needs of the manifest of a member.
#[derive(Clone, Default)]
struct Manifest {
    name: String,
    reads: Vec<String>,
    /// The packages, not the names that the crate gives them.
    dependencies: BTreeSet<String>,
    /// Those of [`Manifest::dependencies`] that the code and the tests of the crate are compiled with. The dependencies of its
    /// build script are left out.
    in_tests: BTreeSet<String>,
    /// Those of [`Manifest::in_tests`] that a crate which depends on this one gets too. The dependencies of its tests are left
    /// out.
    passed_on: BTreeSet<String>,
}

/// The manifests of the members of the workspace, by folder.
#[derive(Clone, Default)]
pub struct Manifests(HashMap<String, Manifest>);

impl Manifests {
    /// The manifests of the members that have a file in `files`.
    pub(super) fn of(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Manifests {
        let members: BTreeSet<String> = files.iter().map(|path| crate_of(path)).collect();
        let manifest = |member: String| {
            let text = read(&format!("{member}/Cargo.toml"))?;
            Some((member, parse(&text)))
        };
        Manifests(members.into_iter().filter_map(manifest).collect())
    }

    /// What the member `own` reads at `path` without saying so: the other member, or the folder with members.
    fn undeclared(&self, own: &str, path: &str) -> Option<String> {
        let around = |outer: &str, inner: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        let manifest = self.0.get(own)?;
        if path.is_empty() || around(own, path) || manifest.reads.iter().any(|read| around(read, path) || around(path, read)) {
            return None;
        }
        if let Some((folder, other)) = self.0.iter().find(|(folder, _)| around(folder, path)) {
            return (!self.depends(&manifest.dependencies, &other.name, |manifest| &manifest.dependencies)).then(|| folder.clone());
        }
        self.0.keys().any(|folder| around(path, folder)).then(|| path.to_owned())
    }

    /// Whether the crate around `path` or its tests are compiled with the package `name`: the manifest names it for them, or a
    /// member that they depend on brings it with it. A dependency for one target counts for every target.
    pub(super) fn has_package(&self, path: &str, name: &str) -> bool {
        self.0.get(&crate_of(path)).is_some_and(|own| self.depends(&own.in_tests, name, |manifest| &manifest.passed_on))
    }

    /// Whether `own`, the dependencies of a member, lead to the package `name`, directly or through other members. `further` gives
    /// the dependencies of such a member that count.
    fn depends(&self, own: &BTreeSet<String>, name: &str, further: fn(&Manifest) -> &BTreeSet<String>) -> bool {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut next: Vec<&BTreeSet<String>> = vec![own];
        while let Some(dependencies) = next.pop() {
            for dependency in dependencies {
                if dependency == name {
                    return true;
                }
                if seen.insert(dependency) {
                    next.extend(self.0.values().filter(|other| other.name == *dependency).map(further));
                }
            }
        }
        false
    }
}

fn parse(text: &str) -> Manifest {
    let mut manifest = Manifest::default();
    // The package of each dependency, by its table and the name that the crate gives it.
    let mut packages: HashMap<(String, String), String> = HashMap::new();
    for (key, value) in entries(text) {
        if key == "package.name" {
            manifest.name = value.trim_matches(['"', '\'']).to_owned();
        } else if key == "package.metadata.craft.reads" {
            manifest.reads = value.split(['"', '\'']).skip(1).step_by(2).map(|read| read.trim_end_matches('/').to_owned()).collect();
        } else if let Some((table, dependency)) = key.rsplit_once("dependencies.") {
            let (name, field) = dependency.split_once('.').unwrap_or((dependency, ""));
            let name = name.trim_matches(['"', '\'']).to_owned();
            let package = packages.entry((table.to_owned(), name.clone())).or_insert(name);
            if let Some(other) = package_of(field, &value) {
                *package = other.to_owned();
            }
        }
    }
    let without = |kinds: &[&str]| -> BTreeSet<String> {
        let counts = |table: &str| !kinds.iter().any(|&kind| table.ends_with(kind));
        packages.iter().filter(|((table, _), _)| counts(table)).map(|(_, package)| package.clone()).collect()
    };
    (manifest.in_tests, manifest.passed_on) = (without(&["build-"]), without(&["build-", "dev-"]));
    manifest.dependencies = packages.into_values().collect();
    manifest
}

pub(super) fn hits(file: &File, manifests: &Manifests) -> Vec<Hit> {
    let own = crate_of(file.path);
    let mut hits = vec![];
    for ((at, end), path) in paths(file, &own) {
        let Some(other) = manifests.undeclared(&own, &path) else { continue };
        let note =
            format!("reads `{path}`, and the `reads` of `{own}/Cargo.toml` do not name it: a change in `{other}` does not run this crate's tests");
        let mut hit = file.hit(at, Rule::UndeclaredRead, file.test_at(at), note);
        hit.last = file.lines.of(end);
        hits.push(hit);
    }
    hits
}

/// The paths from the root of the workspace that the file writes out, with the code of each.
fn paths(file: &File, own: &str) -> Vec<(Span, String)> {
    let m = &file.m;
    let folder = file.path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut found = vec![];
    if INCLUDES.iter().any(|name| contains(m, name.as_bytes())) || contains(m, b"env") {
        for call in macro_calls(m, 0, m.len()) {
            let [arg] = call.args[..] else { continue };
            let Some(text) = string(file, arg) else { continue };
            if INCLUDES.contains(&call.name.as_str()) {
                found.extend(resolved(folder, &text).map(|path| ((call.at, arg.1), path)));
            } else if call.name == "env"
                && text == "CARGO_MANIFEST_DIR"
                && let Some((rest, end)) = joined(file, call.at)
            {
                found.extend(resolved(own, &rest).map(|path| ((call.at, end), path)));
            }
        }
    }
    for at in words(m, b"path", 0, m.len()) {
        let is_attribute = m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|head| head.trim_ascii_end().ends_with(b"#"));
        // In a block, the path starts at the folder of the modules around it.
        if !is_attribute || file.depths[at] > 0 {
            continue;
        }
        let equals = skip_ws(m, at + "path".len());
        let Some(close) = enclosing_open(m, at).and_then(|open| matching(m, open)).filter(|_| m[equals] == b'=') else { continue };
        let text = string(file, (skip_ws(m, equals + 1), close));
        found.extend(text.and_then(|text| resolved(folder, &text)).map(|path| ((at, close), path)));
    }
    found.sort();
    found
}

/// The value of `arg` when it is one string.
fn string(file: &File, arg: Span) -> Option<String> {
    literal(file.src, &file.m, arg)
}

/// The text that the code puts after the folder of the manifest at `at`, and where it ends:
/// `concat!(env!(…), "/../x")`, or `Path::new(env!(…)).join("../x").join("src")`.
fn joined(file: &File, at: usize) -> Option<(String, usize)> {
    let m = &file.m;
    let open = enclosing_open(m, at)?;
    let mut rest = String::new();
    if m[..open].trim_ascii_end().ends_with(b"concat!") {
        let close = matching(m, open)?;
        let parts: Vec<Span> = split_args(m, open + 1, close).into_iter().skip_while(|&(_, to)| to <= at).skip(1).collect();
        rest.extend(parts.into_iter().map_while(|part| string(file, part)));
        return (!rest.is_empty()).then_some((rest, close));
    }
    let mut end = matching(m, skip_ws(m, skip_ws(m, at + "env".len()) + 1))? + 1;
    // `Path::new(env!(…))` and `PathBuf::from(env!(…))`.
    if m.get(skip_ws(m, end)) == Some(&b')') {
        end = skip_ws(m, end) + 1;
    }
    loop {
        let dot = skip_ws(m, end);
        let name = skip_ws(m, dot + 1);
        if m.get(dot) != Some(&b'.') || !m[name..].starts_with(b"join") {
            break;
        }
        let [part] = arguments(m, name)[..] else { break };
        let Some(text) = string(file, part) else { break };
        // `Path::join` puts an absolute path in the place of the one before it.
        if is_absolute(&text) {
            return None;
        }
        rest.push('/');
        rest.push_str(&text);
        end = matching(m, skip_ws(m, name + "join".len()))? + 1;
    }
    (!rest.is_empty()).then_some((rest, end))
}

/// Whether the path starts at the root of a file system: `/tmp`, `\\server`, `C:/tmp`.
fn is_absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':')
}

/// The path that `text` leads to from `folder`. `None` when it leaves the workspace.
fn resolved(folder: &str, text: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in text.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Manifests, resolved};

    const VIEW: &str = "[package]\nname = \"view\"\n[dependencies]\nengine = { workspace = true }\n[dev-dependencies.testkit]\nworkspace = true\n\
         # The files outside this crate that its tests read.\n[package.metadata.craft]\nreads = [\n    \"crates/plugins/tests/fixtures\", # one\n    \
         \"crates/dialogs/src/list.rs\",\n]\n";

    fn ctx(view: &str) -> Ctx {
        let members = ["apps/web", "crates/base", "crates/dialogs", "crates/engine", "crates/plugins", "crates/testkit", "crates/view"];
        let files: Vec<String> = members.into_iter().map(|member| format!("{member}/src/lib.rs")).collect();
        let read = |path: &str| {
            let name = path.strip_suffix("/Cargo.toml")?.rsplit('/').next()?;
            let dependencies = if name == "testkit" { "[dependencies]\nbase = { workspace = true }\ntestkit.workspace = true\n" } else { "" };
            Some(if name == "view" { view.to_owned() } else { format!("[package]\nname = \"{name}\"\n{dependencies}") })
        };
        Ctx { manifests: Manifests::of(&files, &read), ..Ctx::default() }
    }

    fn hits(src: &str, ctx: &Ctx) -> Vec<super::Hit> {
        lint_file("crates/view/src/i18n/tests.rs", src, ctx).into_iter().filter(|h| h.rule.id() == "undeclared-read").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n"), &ctx(VIEW)).len()
    }

    #[test]
    fn a_read_of_another_member_without_a_declaration_is_reported() {
        for body in [
            // As it was in the tests of the interface.
            "let apps = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../apps\");",
            "let web = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../apps/web/src\");",
            "let web = PathBuf::from(env!(\"CARGO_MANIFEST_DIR\"))\n    .join(\"..\")\n    .join(\"plugins/src/lib.rs\");",
            "let text = std::fs::read(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../dialogs/src/lib.rs\")).unwrap();",
            "let text = include_str!(\"../../../dialogs/src/lib.rs\");",
            "let bytes = include_bytes!(\n    \"../../../plugins/a.wasm\"\n);",
            "let text = include_str!(r\"../../../dialogs/src/lib.rs\");",
            "let text = include_str!(r#\"../../../dialogs/src/lib.rs\"#);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        assert_eq!(hits("#[path = \"../../../dialogs/src/kit.rs\"]\nmod kit;\n", &ctx(VIEW)).len(), 1);
    }

    #[test]
    fn a_declared_read_or_one_that_ci_follows_is_not_reported() {
        for body in [
            "let list = include_str!(\"../../../dialogs/src/list.rs\");",
            "let folder = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../dialogs/src\");",
            "let folder = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"..\");",
            "let module = include_bytes!(\"../../../plugins/tests/fixtures/a.wasm\");",
            // The crate depends on them.
            "let text = include_str!(\"../../../engine/src/lib.rs\");",
            "let text = include_str!(\"../../../testkit/src/lib.rs\");",
            // Through `testkit`.
            "let text = include_str!(\"../../../base/src/lib.rs\");",
            // Its own files, and files of no member.
            "let text = include_str!(\"../lib.rs\");",
            "let own = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"src\");",
            "let own = Path::new(env!(\"CARGO_MANIFEST_DIR\"));",
            "let font = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../assets/fonts\").join(file);",
            "let root = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../..\");",
            // An absolute path takes the place of the folder.
            "let tmp = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../dialogs\").join(\"/tmp\");",
            "let tmp = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(r\"C:\\dialogs\").join(\"../../dialogs\");",
            // Another variable, another method, and no code.
            "let out = Path::new(env!(\"OUT_DIR\")).join(\"../../apps\");",
            "let ok = Path::new(env!(\"CARGO_MANIFEST_DIR\")).ends_with(\"../../apps\");",
            "let src = \"include_str!(\\\"../../../dialogs/src/lib.rs\\\")\";",
            "// include_str!(\"../../../dialogs/src/lib.rs\")",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let nested = "mod inner {\n    #[path = \"../../../dialogs/src/kit.rs\"]\n    mod kit;\n}\n";
        assert_eq!(hits(nested, &ctx(VIEW)).len(), 0, "the path starts at the folder of `inner`");
        let renamed = VIEW.replace("engine = { workspace = true }", "dialogs = { package = \"engine\", path = \"../engine\" }");
        assert_ne!(renamed, VIEW);
        let reads = |file: &str| hits(&format!("fn f() {{\nlet a = include_str!(\"../../../{file}/src/lib.rs\");\n}}\n"), &ctx(&renamed)).len();
        assert_eq!((reads("engine"), reads("dialogs")), (0, 1), "a dependency with another name");
        let declared = VIEW.replace("reads = [", "reads = [\n    \"apps\",");
        assert_ne!(declared, VIEW);
        assert_eq!(hits("fn f() {\nlet a = Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../apps\");\n}\n", &ctx(&declared)).len(), 0);
        assert_eq!(hits("fn f() {\nlet a = include_str!(\"../../../dialogs/src/lib.rs\");\n}\n", &Ctx::default()).len(), 0, "no manifests");
    }

    #[test]
    fn the_hit_names_the_path_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet text = include_str!(\"../../../dialogs/src/lib.rs\");\n}\n";
        let found = hits(src, &ctx(VIEW));
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        let note = "reads `crates/dialogs/src/lib.rs`, and the `reads` of `crates/view/Cargo.toml` do not name it: a change in `crates/dialogs` does \
                    not run this crate's tests";
        assert_eq!(shown, [(3, "t", note)]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("undeclared-read") && failed.contains("[package.metadata.craft]"), "{failed}");
        for split in [
            "fn f() {\nlet text = include_str!(\n\"../../../dialogs/src/lib.rs\"\n);\n}\n",
            "fn f() {\nlet apps = Path::new(env!(\"CARGO_MANIFEST_DIR\"))\n.join(\"../../apps\");\n}\n",
            "fn f() {\nlet text = read(concat!(env!(\"CARGO_MANIFEST_DIR\"),\n\"/../../apps/web/src/main.rs\"));\n}\n",
        ] {
            let found = hits(split, &ctx(VIEW));
            assert_eq!(found.len(), 1, "{split}");
            assert!(touches(&found[0], Some(&[3].into())), "the line of the path changed: {split}");
            assert!(!touches(&found[0], Some(&[1].into())), "another line: {split}");
        }
        let allowed = src.replace("let text", "// test-lint: allow undeclared-read the file never changes\nlet text");
        assert_ne!(src, allowed);
        assert!(hits(&allowed, &ctx(VIEW)).is_empty());
    }

    #[test]
    fn a_package_comes_from_the_manifest_of_a_crate_or_through_a_member() {
        // `own` is the crate that the question is about. `base` has the package, and `kit` can depend on either.
        let has = |own: &str, kit: &str| {
            let read = |path: &str| {
                let (name, dependencies) = match path {
                    "crates/own/Cargo.toml" => ("own", own),
                    "crates/kit/Cargo.toml" => ("kit", kit),
                    "crates/base/Cargo.toml" => ("base", "[dependencies]\nserde_json = { workspace = true }"),
                    _ => return None,
                };
                Some(format!("[package]\nname = \"{name}\"\n{dependencies}\n"))
            };
            let files = ["own", "kit", "base"].map(|member| format!("crates/{member}/src/lib.rs"));
            Manifests::of(&files, &read).has_package("crates/own/src/view/tests.rs", "serde_json")
        };
        for (own, expected) in [
            ("[dependencies]\nserde_json = { workspace = true }", true),
            ("[dependencies]\nserde_json.workspace = true", true),
            ("[dev-dependencies]\nserde_json = \"1\"", true),
            ("[target.'cfg(unix)'.dependencies]\nserde_json = \"1\"", true),
            ("[dependencies]\njson = { package = \"serde_json\", version = \"1\" }", true),
            ("[build-dependencies]\nserde_json = \"1\"\n[dev-dependencies]\nserde_json = \"1\"", true),
            ("[build-dependencies]\nserde_json = \"1\"", false),
            ("[target.'cfg(unix)'.build-dependencies]\nserde_json = \"1\"", false),
            ("[dependencies]\nserde_json = { package = \"other\", version = \"1\" }", false),
            ("[dependencies]\nserde = \"1\"", false),
            ("", false),
        ] {
            assert_eq!(has(own, ""), expected, "{own}");
        }
        for (kit, expected) in [
            ("[dependencies]\nserde_json = \"1\"", true),
            ("[dependencies.serde_json]\nversion = \"1\"", true),
            ("[target.'cfg(unix)'.dependencies]\nserde_json = \"1\"", true),
            ("[dependencies]\nbase = { workspace = true }", true),
            ("[dependencies]\nkit = { workspace = true }", false),
            ("[dev-dependencies]\nserde_json = \"1\"", false),
            ("[dev-dependencies]\nbase = { workspace = true }", false),
            ("[build-dependencies]\nserde_json = \"1\"", false),
            ("[target.'cfg(unix)'.dev-dependencies]\nserde_json = \"1\"", false),
        ] {
            for own in ["[dependencies]\nkit = { workspace = true }", "[dev-dependencies]\nkit = { workspace = true }"] {
                assert_eq!(has(own, kit), expected, "{own}\n{kit}");
            }
            for own in ["", "[build-dependencies]\nkit = { workspace = true }"] {
                assert!(!has(own, kit), "a crate that is compiled without the member: {own}\n{kit}");
            }
        }
        assert!(!Manifests::default().has_package("crates/own/src/lib.rs", "serde_json"), "a crate without a manifest");
    }

    #[test]
    fn a_path_is_followed_from_its_folder() {
        assert_eq!(resolved("crates/view/src", "../../dialogs/./src//lib.rs").as_deref(), Some("crates/dialogs/src/lib.rs"));
        assert_eq!(resolved("crates/view", "/../../apps").as_deref(), Some("apps"));
        assert_eq!(resolved("crates/view", "../..").as_deref(), Some(""));
        assert_eq!(resolved("crates/view", "../../../other"), None);
    }
}
