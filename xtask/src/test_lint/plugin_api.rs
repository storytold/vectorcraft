//! The `plugin-api` rule: a plug-in manifest in a test that names something newer than its `api`.
//!
//! A manifest names the plug-in API level that the plug-in was made for (`"api": 3`, or 1 when it names none).
//! The app refuses a manifest with a key that a later level brought, such as `"inputScope": "document"` below
//! level 7, so a test that installs the plug-in fails.
//!
//! The rule reads the manifests in test code: each string, also the text of a `format!`, and each `json!` that
//! is an object with the keys `id` and `kind`. It looks at the keys, the permissions and the kind `tool`, and
//! takes their levels from the constants of `crates/plugins` ([`Levels`]).
//!
//! It does not report a key that asks for nothing, such as an empty list, or one that the app ignores below its
//! level (`menu`, `iconSvg`). It also leaves out a manifest
//!
//! - whose level the text does not tell: `"api": TOOL_API`, or no `api` in a text with a `{more}` among its keys;
//! - in a `let mut`, which the test can change;
//! - that the app is expected to refuse: its statement names an error (`unwrap_err`, `is_err`, `Err(…)`), or a
//!   later statement that gets its value through a local, a constant, a closure or a function of the file.
//!
//! The rule does not read the parameters of a plug-in, or a manifest that is put together from several strings.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::flow::{Callable, Span, callables, holder};
use super::loops::{loops, test_only};
use super::{
    File, Hit, Rule, contains, enclosing_open, file_consts, find, in_regions, int_literal, is_ident, let_pattern_end, literals_in, mask, matching,
    norm, norm_words, pattern_names, read_all, skip_ws, split_args, statement_end, statement_start, unescape, words,
};

/// The crate of the plug-ins, and its files with the constants that hold the levels.
const PLUGINS: &str = "crates/plugins";
const SOURCES: [&str; 2] = ["crates/plugins/src/permissions.rs", "crates/plugins/src/events.rs"];

/// The keys that a level after the first one brought, each with the constant that holds the level.
const KEYS: &[(&str, &str)] = &[
    ("appearanceOutput", "APPEARANCE_API"),
    ("context", "CONTEXT_API"),
    ("deleteInputs", "DELETE_INPUTS_API"),
    ("events", "EVENTS_API"),
    ("inputScope", "SCOPE_API"),
    ("inputs", "INPUTS_API"),
    ("outputKinds", "OUTPUT_KINDS_API"),
    ("readsParts", "IMPORT_PARTS_API"),
    ("writes", "WRITES_API"),
];

/// The level that brought `paintOutput`, which has no constant.
const PAINT_OUTPUT_API: usize = 2;

/// The permissions that a level after the first one brought, each with the constant that holds the level.
const PERMISSIONS: &[(&str, &str)] = &[
    ("cache", "PROGRESS_API"),
    ("commands", "PROGRESS_API"),
    ("files.read", "FILES_API"),
    ("progress", "PROGRESS_API"),
    ("settings", "PROGRESS_API"),
    ("ui.hover", "HOVER_API"),
];

/// What a test names where it expects an error.
const REFUSALS: &[&[u8]] = &[b"unwrap_err", b"expect_err", b"is_err", b"is_err_and", b"err", b"Err"];

/// The plug-in API levels that brought what a manifest can name.
#[derive(Clone, Debug, Default)]
pub struct Levels {
    keys: HashMap<&'static str, usize>,
    permissions: HashMap<&'static str, usize>,
    /// The level of the kind `tool`.
    tool: usize,
}

impl Levels {
    /// The levels in the tree at `root`, or none when it has no plug-ins.
    pub(super) fn read(root: &Path) -> Result<Levels, String> {
        if !root.join(PLUGINS).is_dir() {
            return Ok(Levels::default());
        }
        Levels::of(&read_all(root, &SOURCES.map(str::to_owned))?)
    }

    /// The levels in the constants of `files`. An error when one of them is gone or is no number.
    fn of(files: &[(String, String)]) -> Result<Levels, String> {
        let constants: HashMap<String, usize> = files.iter().flat_map(|(_, src)| file_consts(&mask(src))).collect();
        let level = |name: &str| {
            let missing = || format!("plugin-api: no constant `{name}` with a number in {}: change {}", SOURCES.join(" or "), file!());
            constants.get(name).copied().ok_or_else(missing)
        };
        let levels = |rows: &[(&'static str, &str)]| -> Result<HashMap<&'static str, usize>, String> {
            rows.iter().map(|&(name, constant)| Ok((name, level(constant)?))).collect()
        };
        let mut keys = levels(KEYS)?;
        keys.insert("paintOutput", PAINT_OUTPUT_API);
        Ok(Levels { keys, permissions: levels(PERMISSIONS)?, tool: level("TOOL_API")? })
    }
}

/// The hits of a file. `module_cfgs` are the `cfg` attributes that its module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String], levels: &Levels) -> Vec<Hit> {
    if !contains(file.src, b"kind") {
        return vec![];
    }
    let loaded_by_tests = module_cfgs.iter().any(|pred| test_only(pred));
    let in_tests = |at: usize| loaded_by_tests || in_regions(&file.regions, at);
    let mut hits = vec![];
    for ((at, end), text) in objects(file, &in_tests) {
        let Some(note) = Manifest::of(text).and_then(|manifest| manifest.fault(levels)) else { continue };
        // The test can change a manifest in a `let mut` before it installs the plug-in.
        let first = skip_ws(&file.m, statement(&file.m, at).0);
        if file.m[first..].starts_with(b"let mut ") || is_refused(file, at) {
            continue;
        }
        let mut hit = file.hit(at, Rule::PluginApi, file.test_at(at), note);
        hit.last = file.lines.of(end);
        hits.push(hit);
    }
    hits
}

/// The strings and the `json!` in test code that hold an object with the word `kind`: where each of them
/// stands, and the text of its object.
fn objects(file: &File, in_tests: &dyn Fn(usize) -> bool) -> Vec<(Span, String)> {
    let (m, src) = (&file.m, std::str::from_utf8(file.src).unwrap_or_default());
    let text_of = |from: usize, to: usize| src.get(from..to).filter(|text| text.contains("kind"));
    let string = |&[open, close]: &[usize; 2]| {
        let text = text_of(open + 1, close).filter(|_| in_tests(open))?;
        let is_raw = m[..open].iter().rev().find(|&&c| c != b'#') == Some(&b'r');
        let text = if is_raw { text.to_owned() } else { unescape(text) };
        let text = text.trim();
        let text = if text.starts_with("{{") { filled(text) } else { text.to_owned() };
        text.starts_with('{').then_some(((open, close), text))
    };
    let quotes: Vec<usize> = (0..m.len()).filter(|&at| m[at] == b'"').collect();
    let strings = quotes.as_chunks::<2>().0.iter().filter_map(string);
    let json = |at: usize| {
        let bang = skip_ws(m, at + "json".len());
        let open = skip_ws(m, bang + 1);
        let close = matching(m, open).filter(|_| m.get(bang) == Some(&b'!') && in_tests(at))?;
        let from = skip_ws(m, open + 1);
        let text = text_of(from, close).filter(|text| text.starts_with('{'))?;
        Some(((at, close), text.to_owned()))
    };
    strings.chain(words(m, b"json", 0, m.len()).into_iter().filter_map(json)).collect()
}

/// What the text of a `format!` gives, with a `?` for each value that it fills in.
fn filled(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let brace = &rest[at..];
        if brace.starts_with("{{") || brace.starts_with("}}") {
            out.push_str(&brace[..1]);
            rest = &brace[2..];
        } else {
            out.push('?');
            rest = brace.find('}').map_or("", |end| &brace[end + 1..]);
        }
    }
    out + rest
}

/// The keys of an object with the places of their values.
type Entries = Vec<(String, Span)>;

/// A plug-in manifest in a test.
struct Manifest {
    /// Its JSON, with a `?` for each value that a `format!` fills in.
    text: String,
    /// The text with empty strings ([`mask`]).
    m: Vec<u8>,
    entries: Entries,
    /// Whether a `?` among the keys can stand for more of them.
    open: bool,
}

impl Manifest {
    /// The manifest in `text`, which starts with its brace. `None` for another object, and for a part of one.
    fn of(text: String) -> Option<Manifest> {
        let m = mask(&text);
        let parts = split_args(&m, 1, matching(&m, 0)?);
        let entries = entries(&text, &m, &parts);
        let more = |&(from, to): &Span| to - from > 1 && m[from..to].ends_with(b"?");
        let open = entries.len() < parts.len() || entries.iter().any(|(_, value)| more(value));
        let manifest = Manifest { text, m, entries, open };
        (manifest.value("id").is_some() && manifest.value("kind").is_some()).then_some(manifest)
    }

    fn value(&self, key: &str) -> Option<Span> {
        self.entries.iter().find(|(name, _)| name == key).map(|&(_, value)| value)
    }

    /// The code of a value without spaces, and with empty strings.
    fn code(&self, (from, to): Span) -> String {
        norm(&self.m[from..to])
    }

    /// The strings in a value.
    fn strings(&self, (from, to): Span) -> Vec<String> {
        literals_in(self.text.as_bytes(), &self.m, from, to).iter().map(|text| String::from_utf8_lossy(text).into_owned()).collect()
    }

    /// What the manifest names that is newer than its `api`. `None` when it names nothing newer, or does not
    /// tell its level.
    fn fault(&self, levels: &Levels) -> Option<String> {
        let (api, has) = match self.value("api") {
            Some(value) => {
                let api = int_literal(&self.code(value))?;
                (api, format!("the manifest has {api}"))
            }
            None if self.open => return None,
            None => (1, "a manifest without `api` has 1".to_owned()),
        };
        let mut named: Vec<(usize, String)> = vec![];
        if self.strings(self.value("kind")?) == ["tool"] {
            named.push((levels.tool, "the kind `tool`".to_owned()));
        }
        for (key, value) in &self.entries {
            let code = self.code(*value);
            // An empty list asks for nothing.
            let asks = code == "true" || (code.starts_with('[') && code != "[]");
            named.extend(levels.keys.get(key.as_str()).filter(|_| asks).map(|&level| (level, format!("`{key}`"))));
        }
        named.extend(levels.keys.get("inputScope").filter(|_| self.reads_more()).map(|&level| (level, "`inputScope`".to_owned())));
        for name in self.value("permissions").map(|list| self.strings(list)).unwrap_or_default() {
            named.extend(levels.permissions.get(name.as_str()).map(|&level| (level, format!("the permission `{name}`"))));
        }
        let (level, what) = named.into_iter().max()?;
        (level > api).then(|| format!("{what} needs `api` {level}, and {has}"))
    }

    /// Whether the manifest or one of its commands has an `inputScope` other than `selection`.
    fn reads_more(&self) -> bool {
        let (text, m) = (&self.text, &self.m);
        // The items of a list or an object.
        let items = |at: usize| matching(m, at).map_or_else(Vec::new, |close| split_args(m, at + 1, close));
        let commands = self.value("commands").map_or_else(Vec::new, |(from, _)| items(from));
        let commands = commands.into_iter().flat_map(|(from, _)| entries(text, m, &items(skip_ws(m, from))));
        let scopes = self.entries.iter().cloned().chain(commands).filter(|(key, _)| key == "inputScope");
        scopes.map(|(_, value)| self.strings(value)).any(|scope| matches!(&scope[..], [scope] if scope != "selection" && !scope.contains('?')))
    }
}

/// The entries in the `parts` of an object that have a key in quotes.
fn entries(text: &str, m: &[u8], parts: &[Span]) -> Entries {
    let entry = |&(from, to): &Span| {
        let from = skip_ws(m, from);
        let end = find(m, b"\"", from + 1).filter(|&end| end < to && m[from] == b'"')?;
        let colon = skip_ws(m, end + 1);
        let value = skip_ws(m, colon + 1).min(to);
        (m[colon] == b':').then(|| (text[from + 1..end].to_owned(), (value, value + m[value..to].trim_ascii_end().len())))
    };
    parts.iter().filter_map(entry).collect()
}

/// Whether the code that gets the value of the manifest at `at` expects an error.
fn is_refused(file: &File, at: usize) -> bool {
    let m = &file.m;
    let all = callables(m);
    let scope = |c: &Callable| c.scope.unwrap_or((0, m.len()));
    // `let refused = |text: &str| parse(text).unwrap_err();`
    let checks: Vec<&Callable> = all.iter().filter(|c| expects(m, c.body)).collect();
    let (mut places, mut seen) = (vec![at], HashSet::new());
    while let Some(at) = places.pop() {
        let (from, to) = statement(m, at);
        let calls = |c: &&Callable| !words(m, c.name.as_bytes(), from.max(scope(c).0), to.min(scope(c).1)).is_empty();
        if expects(m, (from, to)) || checks.iter().any(calls) {
            return true;
        }
        if !seen.insert(from) {
            continue;
        }
        let around = holder(&all, at).map(|index| &all[index]);
        let end = around.map_or(m.len(), |c| c.body.1);
        places.extend(given_names(m, from, at).iter().flat_map(|name| words(m, name.as_bytes(), to, end)));
        // What a closure or a helper gives goes where the file calls it.
        if let Some(c) = around.filter(|c| file.tests.iter().all(|test| test.open != c.body.0)) {
            let (from, to) = scope(c);
            places.extend(words(m, c.name.as_bytes(), from, to).into_iter().filter(|call| !(c.span.0..c.span.1).contains(call)));
        }
    }
    false
}

/// Whether the code in `from..to` expects an error. An arm that fails the test for one (`Err(e) => panic!(…)`) does
/// not count.
fn expects(m: &[u8], (from, to): Span) -> bool {
    let fails = |at: usize| {
        let Some(close) = m[at..].strip_prefix(b"Err").and_then(|_| matching(m, skip_ws(m, at + "Err".len()))) else { return false };
        let arm = m[close + 1..].trim_ascii_start().strip_prefix(b"=>").unwrap_or_default().trim_ascii_start();
        arm.starts_with(b"panic!") || arm.starts_with(b"unreachable!")
    };
    REFUSALS.iter().flat_map(|word| words(m, word, from, to)).any(|at| !fails(at))
}

/// The statement around `at`: a loop when `at` is in its head, or else the code from the statement before it up
/// to its `;` or the end of its block.
fn statement(m: &[u8], mut at: usize) -> Span {
    if let Some(around) = loops(m).iter().rev().find(|l| (l.start..l.open).contains(&at)) {
        return (around.start, around.close);
    }
    let mut block = enclosing_open(m, at);
    // The brackets of a call or a list, and the braces of a `json!`, are in the statement.
    let is_part = |open: usize| m[open] != b'{' || matches!(m[..open].trim_ascii_end().last(), Some(b'(' | b'[' | b'{' | b',' | b':'));
    while let Some(open) = block.filter(|&open| is_part(open)) {
        at = open;
        block = enclosing_open(m, open);
    }
    let to = block.and_then(|open| matching(m, open)).unwrap_or(m.len());
    (statement_start(m, block.map_or(0, |open| open + 1), at), statement_end(&m[..to], at))
}

/// The names that the `let`, the `const` or the `static` in `from..at` gives its value.
fn given_names(m: &[u8], from: usize, at: usize) -> Vec<String> {
    let keyword = [&b"let"[..], b"const", b"static"].iter().find_map(|word| Some(words(m, word, from, at).first()? + word.len()));
    let Some(start) = keyword else { return vec![] };
    let pattern = norm_words(&m[start..let_pattern_end(m, start)]);
    let pattern = pattern.strip_prefix("mut ").unwrap_or(&pattern);
    let (name, rest) = pattern.split_at(pattern.bytes().take_while(|&c| is_ident(c)).count());
    let is_name = !name.is_empty() && (rest.is_empty() || rest.starts_with(':'));
    if is_name { vec![name.to_owned()] } else { pattern_names(pattern).collect() }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file};
    use super::{Hit, Levels, Rule, SOURCES};

    /// The hits of a file at `path` whose module inherits `cfgs`, with the levels of the app.
    fn hits_at(path: &str, src: &str, cfgs: &[&str]) -> Vec<Hit> {
        let ctx = Ctx {
            levels: Levels::read(&crate::root()).unwrap(),
            module_cfgs: [(path.to_owned(), cfgs.iter().map(|&cfg| cfg.to_owned()).collect())].into(),
            ..Ctx::default()
        };
        lint_file(path, src, &ctx).into_iter().filter(|hit| hit.rule == Rule::PluginApi).collect()
    }

    fn hits(src: &str) -> Vec<Hit> {
        hits_at("crates/x/src/tests.rs", src, &[])
    }

    /// A test with the code `body`.
    fn in_test(body: &str) -> String {
        format!("#[test]\nfn t() {{\n    {body}\n}}\n")
    }

    #[test]
    fn a_manifest_that_names_something_newer_than_its_level_is_reported() {
        for (manifest, note) in [
            (
                r##"format!(r#"{{"id":"{PLUGIN}","name":"Paint","kind":"filter","api":3,"inputScope":"document","params":{{}}}}"#)"##,
                "`inputScope` needs `api` 7, and the manifest has 3",
            ),
            (
                r#"json!({"id": id, "kind": "filter", "api": 6, "commands": [{"id": "all", "inputScope": "activeLayer"}]})"#,
                "`inputScope` needs `api` 7, and the manifest has 6",
            ),
            (
                r#""{\"id\":\"a\",\"kind\":\"importer\",\"outputKinds\":[\"type\"]}""#,
                "`outputKinds` needs `api` 4, and a manifest without `api` has 1",
            ),
            (r##"br#"{"id":"a","kind":"importer","api":9,"readsParts":true}"#"##, "`readsParts` needs `api` 10, and the manifest has 9"),
            (r##"r#"{"id":"a","kind":"effect","paintOutput":true}"#"##, "`paintOutput` needs `api` 2, and a manifest without `api` has 1"),
            (r##"r#"{"id":"a","kind":"tool","api":7,"permissions":["ui.tool"]}"#"##, "the kind `tool` needs `api` 8, and the manifest has 7"),
            (
                r##"r#"{"id":"a","kind":"filter","api":7,"permissions":["files.read"]}"#"##,
                "the permission `files.read` needs `api` 8, and the manifest has 7",
            ),
            // The key with the highest level is named. A value among the keys does not hide the `api` of the text.
            (
                r##"format!(r#"{{"id":"a","kind":"filter","api":1,"inputs":["type"],"deleteInputs":["type"]{more}}}"#)"##,
                "`deleteInputs` needs `api` 9, and the manifest has 1",
            ),
        ] {
            let found: Vec<String> = hits(&in_test(&format!("install({manifest});"))).into_iter().map(|hit| hit.note).collect();
            assert_eq!(found, [note], "{manifest}");
        }
    }

    #[test]
    fn a_manifest_that_the_app_takes_or_without_a_known_level_is_not_reported() {
        for manifest in [
            r##"r#"{"id":"a","kind":"filter","api":7,"permissions":["doc.read"],"inputScope":"document"}"#"##,
            // These ask for nothing that is newer.
            r##"r#"{"id":"a","kind":"filter","inputScope":"selection","inputs":[],"permissions":["doc.read"]}"#"##,
            // The app ignores these below their level, and keys of other objects are not the ones of the manifest.
            r##"r#"{"id":"a","kind":"filter","iconSvg":"<svg/>","commands":[{"id":"c","menu":{"context":["canvas"]}}]}"#"##,
            r##"r#"{"id":"a","kind":"filter","metadata":{"inputScope":"document"}}"#"##,
            // The text does not tell the level, or what a key asks for.
            r#"json!({"id": "a", "kind": "tool", "api": TOOL_API})"#,
            r##"format!(r#"{{"id":"a","kind":"tool","api":{api}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"tool"{more}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"tool",{more}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"filter","inputScope":"{scope}","inputs":{inputs}}}"#)"##,
            // Another object, and a part of a manifest.
            r#"json!({"id": "a", "permissions": ["settings"], "of": "kind"})"#,
            r##"concat!(r#"{"id":"a","kind":"tool","#, r#""api":8}"#)"##,
        ] {
            assert!(hits(&in_test(&format!("install({manifest});"))).is_empty(), "{manifest}");
        }
    }

    #[test]
    fn a_manifest_that_a_test_expects_to_be_refused_is_not_reported() {
        const OLD: &str = r##"r#"{"id":"a","kind":"tool","api":7}"#"##;
        let helper = format!("fn old() -> &'static str {{\n    {OLD}\n}}\n");
        let constant = format!("const MANIFEST: &str = {OLD};\n");
        for refused in [
            in_test(&format!("let e = install({OLD}).unwrap_err();")),
            in_test(&format!("let Err(e) = install({OLD}) else {{ panic!() }};")),
            in_test(&format!("let data = encode({OLD});\n    let done = run(&json!({{\"data\": data}}));\n    assert!(done.is_err());")),
            in_test(&format!("for (old, says) in [({OLD}, \"level 8\")] {{\n        assert_eq!(install(old).unwrap_err(), says);\n    }}")),
            in_test(&format!("let refused = |old: &str| install(old).unwrap_err();\n    assert_eq!(refused({OLD}), \"level 8\");")),
            in_test(&format!("let installed = || install({OLD});\n    assert!(installed().is_err());")),
            format!("{helper}{}", in_test("assert!(install(old()).is_err());")),
            format!("{constant}{}", in_test("assert!(install(MANIFEST).is_err());")),
        ] {
            assert!(hits(&refused).is_empty(), "{refused}");
        }
        // The error is the one of something else, or fails the test.
        let other = "#[test]\nfn other() {\n    let installed = || f().unwrap_err();\n    assert_eq!(installed(), \"level 8\");\n}\n";
        for (src, line) in [
            (in_test(&format!("match install({OLD}) {{\n        Ok(plugin) => run(&plugin),\n        Err(e) => panic!(\"{{e}}\"),\n    }}")), 3),
            (format!("{}{other}", in_test(&format!("let installed = || install({OLD});\n    installed().unwrap();"))), 3),
            (in_test(&format!("let plugin = install({OLD});\n    let e = run(\"file.new\").unwrap_err();")), 3),
            (in_test(&format!("for old in [{OLD}] {{\n        install(old);\n    }}\n    assert!(run(\"file.new\").is_err());")), 3),
            (format!("{helper}{}{other}", in_test("install(old());")), 2),
            (format!("{constant}{}{other}", in_test("install(MANIFEST);")), 1),
        ] {
            let found: Vec<usize> = hits(&src).iter().map(|hit| hit.line).collect();
            assert_eq!(found, [line], "{src}");
        }
    }

    #[test]
    fn a_manifest_that_the_test_can_change_is_not_reported() {
        let manifest = r#"manifest = json!({"id": "a", "kind": "tool"});"#;
        assert!(hits(&in_test(&format!("let mut {manifest}\n    manifest[\"api\"] = json!(8);"))).is_empty());
        assert_eq!(hits(&in_test(&format!("let {manifest}\n    install(&mut session, manifest);"))).len(), 1);
    }

    #[test]
    fn the_rule_reads_test_code_and_every_line_of_a_manifest() {
        let src = "fn sample() -> Value {\n    json!({\n        \"id\": \"a\", \"kind\": \"tool\",\n        \"api\": 7\n    })\n}\n";
        let path = "crates/x/src/sample.rs";
        assert!(hits_at(path, src, &[]).is_empty(), "code that ships");
        let lines: Vec<(usize, usize, usize)> = hits_at(path, src, &["test"]).iter().map(|hit| (hit.line, hit.first, hit.last)).collect();
        assert_eq!(lines, [(2, 2, 5)]);
    }

    #[test]
    fn the_levels_are_the_constants_of_the_plug_ins() {
        let levels = Levels::read(&crate::root()).unwrap();
        assert_eq!((levels.keys["inputScope"], levels.permissions["files.read"], levels.tool), (7, 8, 8));
        let file = |src: &str| vec![(SOURCES[0].to_owned(), src.to_owned())];
        for src in ["pub const CONTEXT_API: u32 = 3;\n", "pub const APPEARANCE_API: u32 = CONTEXT_API;\npub const CONTEXT_API: u32 = 3;\n"] {
            let error = Levels::of(&file(src)).unwrap_err();
            assert!(error.contains("no constant `APPEARANCE_API` with a number in crates/plugins/src/permissions.rs"), "{error}");
        }
        let empty = tempfile::Builder::new().prefix("test-lint-plugin-api-").tempdir().unwrap();
        assert!(Levels::read(empty.path()).unwrap().keys.is_empty(), "a tree without plug-ins");
    }
}
