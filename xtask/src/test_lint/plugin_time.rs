//! The `plugin-time` rule: tests that run a plug-in's events with the time that the app gives them.
//!
//! An event of a plug-in tool and an event handler (`vc_event`) end after 200 ms, which can pass on a
//! machine that also compiles or runs other tests. The feature `test-steady` of `vectorcraft-plugins`
//! gives them at least a minute in test builds, unless their time is 0. Each crate turns it on for its own tests, because a shard
//! can build the crate without the others that do.
//!
//! The rule reads the test code of the crates whose manifest names a `vectorcraft-` crate and does not turn
//! the feature on. A file is reported once, at the first place that makes such a plug-in:
//!
//! - a manifest of the kind `tool`, in `json!` or in a string (`"kind": "tool"`);
//! - a string that holds `vc_event`;
//! - a call of `tool`, `tool_keeping_input` or `reacting` of `vectorcraft_plugins::wat`.
//!
//! A change to any of these places or to the test around it counts as a change to the hit. A parent module
//! edit counts if the file had no hit at the base. When a change to the manifest takes the feature away,
//! every hit in the crate counts ([`shortened`]).

use std::collections::HashSet;
use std::path::Path;

use super::flow::path_start;
use super::loops::test_only;
use super::{
    File, Hit, MAX_FILE, Rule, allows, calls_at, can_run_in_tests, cfgs_at, contains, crate_of, find, git, in_regions, mask_parts, matching, norm,
    norm_words, read_git_blob, read_small, skip_turbofish, skip_ws, statement_end, use_leaves, words,
};

/// The package that has the feature, its folder, and the feature.
const PLUGINS: &str = "vectorcraft-plugins";
const PLUGINS_DIR: &str = "crates/plugins";
const FEATURE: &str = "test-steady";

/// The functions of `vectorcraft_plugins::wat` that write a tool or a plug-in with an event handler.
const BUILDERS: &[&str] = &["tool", "tool_keeping_input", "reacting"];

/// The crates of `crates` whose tests run plug-in events with the time that the app gives them.
pub(super) fn short_crates<'a>(crates: impl IntoIterator<Item = &'a String>, read: &dyn Fn(&str) -> Option<String>) -> HashSet<String> {
    crates.into_iter().filter(|name| read(&format!("{name}/Cargo.toml")).is_some_and(|manifest| is_short(&manifest))).cloned().collect()
}

/// The crates whose manifest turned the feature on at `base` and does not now.
pub(super) fn shortened(root: &Path, base: &str) -> Result<HashSet<String>, String> {
    let changed = git(root, &["diff", "--name-only", "-z", "--no-renames", base, "--", ":(glob)crates/*/Cargo.toml", ":(glob)apps/*/Cargo.toml"])?;
    let short_now = |path: &str| read_small(root, path).is_some_and(|manifest| is_short(&manifest));
    let long_before = |path: &str| read_git_blob(root, base, path, MAX_FILE).is_some_and(|manifest| !is_short(&manifest));
    Ok(changed.split('\0').filter(|&path| !path.is_empty() && short_now(path) && long_before(path)).map(crate_of).collect())
}

/// Whether the manifest names a non-build dependency in the workspace and leaves the feature off
/// in the plain `[dev-dependencies]` table.
fn is_short(manifest: &str) -> bool {
    let mut in_workspace = false;
    for (key, value) in entries(manifest) {
        // `dev-dependencies.NAME`, `target.'cfg(unix)'.dependencies.NAME.features`.
        let Some((kind, dependency)) = key.rsplit_once("dependencies.") else { continue };
        if kind.ends_with("build-") {
            continue;
        }
        let name = dependency.split('.').next().unwrap_or_default().trim_matches(['"', '\'']);
        // The plain table enables the feature in the crate's own test builds on every target.
        if name == PLUGINS && kind == "dev-" && value.split(['"', '\'']).any(|part| part == FEATURE) {
            return false;
        }
        in_workspace |= name.starts_with("vectorcraft-");
    }
    in_workspace
}

/// The entries of a manifest, with each key prefixed by its table name. Arrays and inline tables can span
/// several lines. Multiline strings are unsupported, and no workspace manifest uses them.
fn entries(manifest: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = vec![];
    let (mut table, mut depth) = (String::new(), 0);
    for line in manifest.lines() {
        let line = uncommented(line).trim();
        if depth > 0 {
            if let Some((_, value)) = found.last_mut() {
                value.push_str(line);
            }
            depth += nesting(line);
        } else if line.starts_with('[') {
            table = line.trim_matches(['[', ']']).trim().to_owned();
        } else if let Some((key, value)) = line.split_once('=') {
            let key = if table.is_empty() { key.trim().to_owned() } else { format!("{table}.{}", key.trim()) };
            found.push((key, value.trim().to_owned()));
            depth = nesting(value);
        }
    }
    found
}

/// The line without the comment at its end.
fn uncommented(line: &str) -> &str {
    outside_strings(line).find(|&(_, c)| c == '#').map_or(line, |(at, _)| &line[..at])
}

/// How many more brackets and braces the text opens than it closes.
fn nesting(text: &str) -> i32 {
    outside_strings(text)
        .map(|(_, c)| match c {
            '[' | '{' => 1,
            ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

/// The characters of a line of a manifest that are in no string, with their places.
fn outside_strings(line: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let (mut quote, mut escaped) = (None, false);
    line.char_indices().filter(move |&(_, c)| match quote {
        Some(open) => {
            // Only a string in double quotes has escapes.
            let escapes = !escaped && open == '"' && c == '\\';
            if c == open && !escaped {
                quote = None;
            }
            escaped = escapes;
            false
        }
        None if matches!(c, '"' | '\'') => {
            quote = Some(c);
            false
        }
        None => true,
    })
}

/// Whether a file with this source can have a hit.
pub(super) fn concerns(src: &[u8]) -> bool {
    [b"vc_event".as_slice(), b"tool", b"reacting"].iter().any(|word| contains(src, word))
}

/// The hit of a file of one of the crates `short`.
pub(super) fn hits(file: &File, module_cfgs: &[String], short: &HashSet<String>) -> Vec<Hit> {
    let name = crate_of(file.path);
    if !short.contains(&name) || !concerns(file.src) {
        return vec![];
    }
    if module_cfgs.iter().any(|pred| !can_run_in_tests(pred)) {
        return vec![];
    }
    let loaded_by_tests = module_cfgs.iter().any(|pred| test_only(pred));
    let mut places = places(file);
    // An exemption is for its own place: the others of the file still count.
    let allows = allows(std::str::from_utf8(file.src).unwrap_or_default(), &file.m);
    let allowed = |line: usize| allows.iter().any(|&(above, rule)| rule == Rule::PluginTime && (above..=above + 1).contains(&line));
    places.retain(|&(at, _)| {
        (loaded_by_tests || in_regions(&file.regions, at))
            && cfgs_at(&file.cfgs, at).iter().all(|(pred, _, _)| can_run_in_tests(pred))
            && !allowed(file.lines.of(at))
    });
    let Some(&(first, _)) = places.iter().min() else { return vec![] };
    let note = format!("runs events of a plug-in with the 200 ms that the app gives them: {name}/Cargo.toml does not turn on `{FEATURE}`");
    let mut hit = file.hit(first, Rule::PluginTime, file.test_at(first), note);
    for (at, end) in places {
        let (from, to) = file.tests.iter().find(|t| (t.attr..=t.close).contains(&at)).map_or((at, end), |t| (t.attr, t.close));
        hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
    }
    vec![hit]
}

/// Where the file makes a plug-in tool or an event handler, in any code: the start and the end of each place.
fn places(file: &File) -> Vec<(usize, usize)> {
    let m = &file.m;
    // With the text of the strings, and without the comments.
    let code = mask_parts(std::str::from_utf8(file.src).unwrap_or_default(), true, false);
    let in_string = |at: usize| m[at] == b' ';
    let mut found: Vec<(usize, usize)> = all_of(&code, b"vc_event").filter(|&at| in_string(at)).map(|at| (at, at)).collect();
    found.extend(all_of(&code, b"kind").filter(|&at| in_string(at)).filter_map(|at| Some((at, tool_kind_end(&code, at)?))));
    let imports = Imports::of(m, crate_of(file.path) == PLUGINS_DIR);
    found.extend(calls_at(m, 0, m.len()).into_iter().filter(|(at, name, method)| !method && imports.builds(m, *at, name)).filter_map(
        |(at, name, _)| {
            let open = skip_turbofish(m, skip_ws(m, at + name.len()));
            Some((at, matching(m, open)?))
        },
    ));
    found
}

/// Every start of `text` in `code`.
fn all_of<'a>(code: &'a [u8], text: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    std::iter::successors(find(code, text, 0), move |&at| find(code, text, at + text.len()))
}

/// The end of the `tool` whose key is the `kind` at `at` (`"kind": "tool"`), also with escaped quotes.
fn tool_kind_end(code: &[u8], at: usize) -> Option<usize> {
    let quoted = |text: &[u8]| {
        let escapes = text.iter().take_while(|&&c| c == b'\\').count();
        (text.get(escapes) == Some(&b'"')).then_some(escapes + 1)
    };
    if !code[..at].ends_with(b"\"") {
        return None;
    }
    let text = &code[at + "kind".len()..];
    let text = text[quoted(text)?..].trim_ascii_start().strip_prefix(b":")?.trim_ascii_start();
    let text = text[quoted(text)?..].strip_prefix(b"tool")?;
    quoted(text).map(|_| code.len() - text.len())
}

/// The names under which a file imports `vectorcraft_plugins::wat` and its [`BUILDERS`].
struct Imports {
    modules: HashSet<String>,
    builders: HashSet<String>,
    /// Whether the file is in the crate that has the module.
    own: bool,
}

impl Imports {
    fn of(m: &[u8], own: bool) -> Imports {
        let mut imports = Imports { modules: HashSet::new(), builders: HashSet::new(), own };
        // A glob from an ancestor can bring `wat` in, unless another import has that name.
        let (mut glob, mut elsewhere) = (false, false);
        for at in words(m, b"use", 0, m.len()) {
            for leaf in use_leaves(&norm_words(&m[at + "use".len()..statement_end(m, at)])) {
                let (source, alias) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(source, alias)| (source, Some(alias)));
                let source = source.trim_end_matches("::self");
                let (module, item) = source.rsplit_once("::").unwrap_or(("", source));
                let name = alias.unwrap_or(item).to_owned();
                if imports.is_wat(source) {
                    imports.modules.insert(name);
                } else if imports.is_wat(module) {
                    if item == "*" {
                        imports.builders.extend(BUILDERS.iter().map(|&builder| builder.to_owned()));
                    } else if BUILDERS.contains(&item) {
                        imports.builders.insert(name);
                    }
                } else {
                    glob |= item == "*" && module.split("::").all(|part| part == "super");
                    elsewhere |= name == "wat";
                }
            }
        }
        if glob && !elsewhere {
            imports.modules.insert("wat".to_owned());
        }
        imports
    }

    /// Whether the path names `vectorcraft_plugins::wat`, which is `crate::wat` or `super::wat` in its own crate.
    fn is_wat(&self, path: &str) -> bool {
        path.trim_start_matches("::") == "vectorcraft_plugins::wat" || (self.own && path.rsplit("::").next() == Some("wat"))
    }

    /// Whether the call of `name` at `at` is one of a builder.
    fn builds(&self, m: &[u8], at: usize, name: &str) -> bool {
        let path = norm(&m[path_start(m, at)..at]);
        match path.trim_end_matches("::") {
            "" => self.builders.contains(name),
            module => BUILDERS.contains(&name) && (self.modules.contains(module) || self.is_wat(module)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, git, lint_file, run, touches};
    use super::{is_short, short_crates};

    const SHORT: &str = "[package]\nname = \"x\"\n\n[dependencies]\nvectorcraft-plugins = { workspace = true }\n";
    const STEADY: &str = "[package]\nname = \"x\"\n\n[dependencies]\nvectorcraft-plugins = { workspace = true }\n\n[dev-dependencies]\nvectorcraft-plugins = { workspace = true, features = [\"test-steady\"] }\n";

    fn hits_at(path: &str, src: &str, manifest: &str, cfgs: &[&str]) -> Vec<super::Hit> {
        let read = |p: &str| (p != "crates/y/Cargo.toml").then(|| manifest.to_owned());
        let ctx = Ctx {
            short_crates: short_crates(&["crates/x".to_owned(), "crates/y".to_owned(), "crates/plugins".to_owned()], &read),
            module_cfgs: [(path.to_owned(), cfgs.iter().map(|&cfg| cfg.to_owned()).collect())].into(),
            ..Ctx::default()
        };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "plugin-time").collect()
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        hits_at("crates/x/src/tests.rs", src, SHORT, &[])
    }

    #[test]
    fn a_test_that_makes_a_tool_or_a_handler_is_reported() {
        for (uses, body) in [
            ("", "let manifest = json!({\"id\": \"a\", \"kind\": \"tool\"});"),
            ("", "let manifest = json!({\"kind\":\n    \"tool\"});"),
            ("", "let manifest = r#\"{\"id\":\"a\",\"kind\":\"tool\"}\"#;"),
            ("", "let manifest = \"{\\\"kind\\\": \\\"tool\\\"}\";"),
            ("", "let handler = r#\"(func (export \"vc_event\") (param i32 i32))\"#;"),
            ("", "load(&vectorcraft_plugins::wat::reacting(&manifest, imports, handler));"),
            ("use vectorcraft_plugins::wat;\n", "load(&wat::tool(&manifest, &[]));"),
            ("use vectorcraft_plugins::{Limits, wat as module};\n", "load(&module::tool_keeping_input(&manifest));"),
            ("use vectorcraft_plugins::wat::{self as tpl, Given};\n", "load(&tpl::reacting(&manifest, imports, handler));"),
            ("use vectorcraft_plugins::wat::{reacting as listening};\n", "load(&listening(&manifest, imports, handler));"),
            ("use vectorcraft_plugins::wat::*;\n", "load(&tool(&manifest, &[]));"),
            ("use super::*;\n", "load(&wat::tool(&manifest, &[]));"),
            ("use super::super::*;\n", "load(&wat::tool(&manifest, &[]));"),
        ] {
            assert_eq!(hits(&format!("{uses}#[test]\nfn t() {{\n{body}\n}}\n")).len(), 1, "{uses}{body}");
        }
    }

    #[test]
    fn other_plug_ins_and_other_functions_of_the_names_are_not_reported() {
        for (uses, body) in [
            ("use vectorcraft_plugins::wat as tpl;\n", "load(&tpl::returning(&tpl::manifest(\"a\", \"effect\", \"{}\"), output));"),
            ("", "let manifest = r#\"{\"id\":\"a\",\"kind\":\"filter\"}\"#;"),
            ("", "let manifest = r#\"{\"kind\":\"toolbar\"}\"#;"),
            ("", "assert_eq!(listed[\"kind\"], \"tool\");"),
            ("", "// `vc_event` and \"kind\": \"tool\"\nrun();"),
            ("", "vc_event(1, 2);"),
            ("use crate::menus as module;\n", "assert!(module::tool(\"pen\").is_some());"),
            ("", "assert!(tool(\"pen\").is_some());"),
            ("", "assert!(crate::wat::tool(\"pen\").is_some());"),
            ("use crate::fixtures::*;\n", "assert!(wat::tool(\"pen\").is_some());"),
            ("use super::*;\nuse crate::wat;\n", "assert!(wat::tool(\"pen\").is_some());"),
            ("use crate::wat::tool;\n", "assert!(tool(\"pen\").is_some());"),
            ("use vectorcraft_plugins::wat as tpl;\n", "app.tool(\"pen\");\ntpl::string(\"a\");"),
        ] {
            assert_eq!(hits(&format!("{uses}#[test]\nfn t() {{\n{body}\n}}\n")), [], "{uses}{body}");
        }
    }

    #[test]
    fn the_crate_of_the_module_names_it_by_its_own_paths() {
        for (uses, body) in
            [("", "load(&crate::wat::tool(&manifest, &[]));"), ("use super::wat;\n", "load(&wat::reacting(&manifest, imports, handler));")]
        {
            let src = format!("{uses}#[test]\nfn t() {{\n{body}\n}}\n");
            assert_eq!(hits_at("crates/plugins/src/tests.rs", &src, SHORT, &[]).len(), 1, "{uses}{body}");
            assert_eq!(hits(&src), [], "{uses}{body}");
        }
    }

    #[test]
    fn only_test_code_of_a_crate_without_the_feature_is_reported() {
        let src = "fn made() -> Value {\n    json!({\"kind\": \"tool\"})\n}\n";
        let count = |path: &str, manifest: &str, cfgs: &[&str]| hits_at(path, src, manifest, cfgs).len();
        assert_eq!(count("crates/x/src/tests.rs", SHORT, &[]), 1);
        assert_eq!(count("crates/x/src/tests.rs", STEADY, &[]), 0);
        assert_eq!(count("crates/y/src/tests.rs", SHORT, &[]), 0, "a crate without a manifest");
        assert_eq!(count("crates/x/src/made.rs", SHORT, &[]), 0, "code that ships");
        assert_eq!(count("crates/x/src/made.rs", SHORT, &["test"]), 1, "a file that only test builds load");
        assert_eq!(count("crates/x/src/tests.rs", SHORT, &["any()"]), 0, "a file that no build loads");
        assert!(hits("#[cfg(any())]\n#[test]\nfn disabled() { load(\"vc_event\"); }\n").is_empty());
    }

    #[test]
    fn a_manifest_turns_the_feature_on_in_each_form_of_a_dependency() {
        let on = "features = [\"test-steady\"]";
        for manifest in [
            STEADY.to_owned(),
            STEADY.replace("name = \"x\"", "name = \"x\"\ndescription = \"a \\\" and a [ # in a string\""),
            format!("[dev-dependencies]\nvectorcraft-plugins = {{ path = \"../plugins\", {on} }}\n"),
            format!("{SHORT}[dev-dependencies.vectorcraft-plugins]\nworkspace = true\n{on}\n"),
            format!("{SHORT}[dev-dependencies]\nvectorcraft-plugins.workspace = true\nvectorcraft-plugins.{on}\n"),
            format!("dev-dependencies.vectorcraft-plugins.workspace = true\ndev-dependencies.vectorcraft-plugins.{on}\n"),
            format!(
                "{SHORT}[dev-dependencies]\nvectorcraft-plugins = {{ workspace = true, features = [\n  \"other\", # a ] in a comment\n  'test-steady',\n] }}\n"
            ),
        ] {
            assert!(!is_short(&manifest), "{manifest}");
        }
        for manifest in [
            SHORT.to_owned(),
            "[dependencies]\nvectorcraft-engine = { workspace = true }\n".to_owned(),
            format!("{SHORT}[dev-dependencies]\n# vectorcraft-plugins = {{ workspace = true, {on} }}\n"),
            format!("[dependencies]\nvectorcraft-plugins = {{ workspace = true, optional = true, {on} }}\n"),
            format!("{SHORT}[build-dependencies]\nvectorcraft-plugins = {{ workspace = true, {on} }}\n"),
            format!("[target.'cfg(not(target_arch = \"wasm32\"))'.dev-dependencies]\nvectorcraft-plugins = {{ workspace = true, {on} }}\n"),
            format!("{SHORT}[target.x86_64-unknown-linux-gnu.dev-dependencies]\nvectorcraft-plugins = {{ workspace = true, {on} }}\n"),
            format!("{SHORT}[dev-dependencies]\nvectorcraft-other = {{ workspace = true, {on} }}\n"),
            format!("{SHORT}[features]\ntesting = [\"vectorcraft-plugins/test-steady\"]\n"),
        ] {
            assert!(is_short(&manifest), "{manifest}");
        }
        assert!(!is_short("[package]\nname = \"vectorcraft-x\"\n\n[dependencies]\nserde_json = \"1\"\n"), "no crate of the workspace");
    }

    #[test]
    fn a_file_has_one_hit_that_each_of_its_places_changes() {
        let src = "#[test]\nfn plain() {\nrun();\n}\nfn made() -> Value {\njson!({\"kind\": \"tool\"})\n}\n#[test]\nfn handled() {\nlet a = 1;\nload(\"vc_event\");\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str())).collect();
        assert_eq!(shown, [(6, "")]);
        for (line, counts) in [(6, true), (11, true), (10, true), (3, false), (5, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), counts, "line {line}");
        }
        // The value of `kind` is on a line of its own.
        let split = hits("fn made() -> Value {\njson!({\"kind\":\n\"tool\"})\n}\n");
        assert_eq!(split.len(), 1);
        assert!(touches(&split[0], Some(&[3].into())), "the line of the value");
        let builder = hits("fn made() -> Vec<u8> {\nvectorcraft_plugins::wat::tool(\n    &manifest,\n    &[],\n)\n}\n");
        assert_eq!(builder.len(), 1);
        for line in 3..=5 {
            assert!(touches(&builder[0], Some(&[line].into())), "builder call line {line}");
        }
        assert!(!touches(&builder[0], Some(&[6].into())), "the line after the builder call");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("plugin-time") && failed.contains("crates/x/Cargo.toml") && failed.contains("[dev-dependencies]"), "{failed}");
        let allowed = src.replace("json!", "// test-lint: allow plugin-time the time of the app is under test\njson!");
        assert_ne!(src, allowed);
        let left: Vec<_> = hits(&allowed).iter().map(|h| h.test.clone()).collect();
        assert_eq!(left, ["handled"], "an exemption is for its own place");
        let allowed = allowed.replace("load(", "// test-lint: allow plugin-time the time of the app is under test\nload(");
        assert_eq!(hits(&allowed), []);
    }

    #[test]
    fn a_manifest_that_loses_the_feature_fails_the_check_of_unchanged_tests() {
        let repo = tempfile::Builder::new().prefix("test-lint-plugin-time-").tempdir().unwrap();
        let root = repo.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let test = "#[test]\nfn t() {\n    assert_eq!(load(json!({\"kind\": \"tool\"})), 1);\n}\n";
        write("crates/x/Cargo.toml", STEADY);
        write("crates/x/src/lib.rs", "#[cfg(test)]\nmod tests;\n");
        write("crates/x/src/tests.rs", test);
        // A crate that never had the feature: its hit is on lines that do not change.
        write("crates/y/Cargo.toml", SHORT);
        write("crates/y/src/lib.rs", "#[cfg(test)]\nmod tests;\n");
        write("crates/y/src/tests.rs", test);
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "."]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let base = git(root, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit-tree", &tree, "-m", "base"]).unwrap();
        let check = || run(root, &["--base", &base]);
        assert_eq!(check(), Ok(()));

        write("crates/y/Cargo.toml", &format!("{SHORT}serde_json = \"1\"\n"));
        assert_eq!(check(), Ok(()), "a manifest that did not turn the feature on before");

        write("crates/x/Cargo.toml", SHORT);
        let failed = check().unwrap_err();
        assert!(failed.contains("crates/x/src/tests.rs:3: [plugin-time]") && !failed.contains("crates/y"), "{failed}");

        // The file has a change too, on another line.
        write("crates/x/src/tests.rs", &format!("{test}\nfn more() {{}}\n"));
        let failed = check().unwrap_err();
        assert_eq!(failed.matches("[plugin-time]").count(), 1, "{failed}");
    }

    #[test]
    fn a_parent_edit_counts_only_new_plugin_time_hits() {
        let repo = tempfile::Builder::new().prefix("test-lint-plugin-gates-").tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir_all(root.join("crates/x/src")).unwrap();
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        let parent = "crates/x/src/lib.rs";
        let cases = "crates/x/src/cases.rs";
        let already = "crates/x/src/already.rs";
        let test = "#[test]\nfn t() {\n    assert_eq!(load(json!({\"kind\": \"tool\"})), 1);\n}\n";
        write("crates/x/Cargo.toml", SHORT);
        write(parent, "#[cfg(any())]\nmod cases;\n#[cfg(test)]\nmod already;\n");
        write(cases, test);
        write(already, test);
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "."]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        let base = git(root, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit-tree", &tree, "-m", "base"]).unwrap();
        let check = || run(root, &["--base", &base]);
        assert_eq!(check(), Ok(()));

        write(parent, "#[cfg(test)]\nmod cases;\n#[cfg(test)]\n#[allow(dead_code)]\nmod already;\n");
        let assert_new_hit = || {
            let failed = check().unwrap_err();
            assert!(failed.contains("crates/x/src/cases.rs:3: [plugin-time]") && !failed.contains(already), "{failed}");
        };
        assert_new_hit();

        // A change outside each test leaves the parent edit to determine whether the hit counts.
        for path in [cases, already] {
            write(path, &format!("{test}\nfn more() {{}}\n"));
        }
        assert_new_hit();
    }
}
