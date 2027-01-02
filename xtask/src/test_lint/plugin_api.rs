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
//! level (`menu`, `iconSvg`). A value, or an item of a list, counts when it is written out, and not when other code
//! makes it (`scope.unwrap_or("document")`). The rule also leaves out a manifest
//!
//! - whose level the text does not tell: `"api": TOOL_API`, or no `api` in a text with a `{more}` among its keys;
//! - that a `let mut` holds, also as JSON that `serde_json::from_str` read, since the test can change it. One that the
//!   `let mut` gives to other code (`let mut plugin = install(MANIFEST);`) is read;
//! - that the app is expected to refuse: the code that gets its value names an error (`unwrap_err`, `is_err`,
//!   `Err(…)`), also through a local, a constant, a closure or a function of the file ([`expected_error`]).
//!
//! The rule does not read the parameters of a plug-in, or a manifest that is put together from several strings. A change
//! of a level in the constants does not make it read the tests that did not change.
//!
//! [`expected_error`]: super::expected_error

use std::collections::HashMap;
use std::path::Path;

use super::expected_error::{statement_around, taken_by};
use super::flow::{Span, unborrowed};
use super::loops::{is_word, test_only};
use super::{
    File, Hit, Rule, contains, enclosing_open, file_consts, find, in_regions, int_literal, is_ident, literals_in, mask, matching, norm, read_all,
    skip_ws, split_args, turbofish_head, unescape, words,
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

/// The functions that give the manifest in another form.
const READERS: &[&[u8]] = &[b"from", b"from_slice", b"from_str", b"from_value", b"to_value"];

/// The types whose `new` holds the manifest inside the new value.
const WRAPPERS: &[&[u8]] = &[b"Box", b"Rc", b"Arc", b"RefCell", b"Cell", b"Mutex", b"RwLock"];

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
    for ((at, end), text, decode) in objects(file, &in_tests) {
        let Some(note) = Manifest::of(text, decode).and_then(|manifest| manifest.fault(levels)) else { continue };
        if is_changeable(&file.m, at) {
            continue;
        }
        let Some(statements) = taken_by(file, (at, end + 1)) else { continue };
        let mut hit = file.hit(at, Rule::PluginApi, file.test_at(at), note);
        hit.last = file.lines.of(end);
        // A change to one of them can take out the error that the test expected.
        for (from, to) in statements {
            hit.gates.extend(file.lines.of(skip_ws(&file.m, from))..=file.lines.of(to));
        }
        hits.push(hit);
    }
    hits
}

/// Whether a `let mut` holds the manifest at `at`, so that the test can change it before it installs the plug-in. One that
/// holds what other code makes from the manifest (`let mut plugin = install(MANIFEST);`) does not.
fn is_changeable(m: &[u8], at: usize) -> bool {
    let first = skip_ws(m, statement_around(m, at).0);
    let is_mutable = is_word(m, first, b"let") && is_word(m, skip_ws(m, first + "let".len()), b"mut");
    let mut around = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open > first);
    is_mutable && around.all(|open| keeps_manifest(m, open))
}

/// Whether a manifest in the bracket at `open` is still one outside it: in a list, in a macro, in the value of a type
/// (`Some(…)`), in a [`WRAPPERS`] constructor or in the call of one of the [`READERS`].
fn keeps_manifest(m: &[u8], open: usize) -> bool {
    let head = turbofish_head(m[..open].trim_ascii_end());
    let name = head.rsplit(|&c| !is_ident(c)).next().unwrap_or_default();
    let wrapper = name == b"new"
        && head[..head.len() - name.len()].trim_ascii_end().strip_suffix(b"::").is_some_and(|owner| {
            let owner = turbofish_head(owner.trim_ascii_end());
            WRAPPERS.contains(&owner.rsplit(|&c| !is_ident(c)).next().unwrap_or_default())
        });
    m[open] != b'(' || name.first().is_none_or(u8::is_ascii_uppercase) || READERS.contains(&name) || wrapper
}

/// The strings and the `json!` in test code that hold an object with the word `kind`: where each of them
/// stands, the text of its object and how that text writes a string.
fn objects(file: &File, in_tests: &dyn Fn(usize) -> bool) -> Vec<(Span, String, Decode)> {
    let (m, src) = (&file.m, std::str::from_utf8(file.src).unwrap_or_default());
    let text_of = |from: usize, to: usize| src.get(from..to).filter(|text| text.contains("kind"));
    let string = |&[open, close]: &[usize; 2]| {
        let text = text_of(open + 1, close).filter(|_| in_tests(open))?;
        let is_raw = m[..open].iter().rev().find(|&&c| c != b'#') == Some(&b'r');
        let text = if is_raw { text.to_owned() } else { unescape(text) };
        let text = text.trim();
        let text = if text.starts_with("{{") { filled(text) } else { text.to_owned() };
        text.starts_with('{').then_some(((open, close), text, json_string as Decode))
    };
    let quotes: Vec<usize> = (0..m.len()).filter(|&at| m[at] == b'"').collect();
    let strings = quotes.as_chunks::<2>().0.iter().filter_map(string);
    let json = |at: usize| {
        let bang = skip_ws(m, at + "json".len());
        let open = skip_ws(m, bang + 1);
        let close = matching(m, open).filter(|_| m.get(bang) == Some(&b'!') && in_tests(at))?;
        let from = skip_ws(m, open + 1);
        let text = text_of(from, close).filter(|text| text.starts_with('{'))?;
        Some(((at, close), text.to_owned(), unescape as Decode))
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

/// Gives the value of a string from what stands between its quotes.
type Decode = fn(&str) -> String;

/// [`Decode`] for a string in JSON. One that JSON does not take is kept as written.
fn json_string(text: &str) -> String {
    serde_json::from_str(&format!("\"{text}\"")).unwrap_or_else(|_| text.to_owned())
}

/// The keys of an object with the places of their values.
type Entries = Vec<(String, Span)>;

/// A plug-in manifest in a test.
struct Manifest {
    /// Its JSON, with a `?` for each value that a `format!` fills in.
    text: String,
    /// The text with empty strings ([`mask`]).
    m: Vec<u8>,
    decode: Decode,
    entries: Entries,
    /// Whether a `?` among the keys can stand for more of them.
    open: bool,
}

impl Manifest {
    /// The manifest in `text`, which starts with its brace. `None` for another object, and for a part of one.
    fn of(text: String, decode: Decode) -> Option<Manifest> {
        let m = mask(&text);
        let parts = split_args(&m, 1, matching(&m, 0)?);
        let entries = entries(&text, &m, &parts, decode);
        let more = |&(from, to): &Span| to - from > 1 && m[from..to].ends_with(b"?");
        let open = entries.len() < parts.len() || entries.iter().any(|(_, value)| more(value));
        let manifest = Manifest { text, m, decode, entries, open };
        (manifest.value("id").is_some() && manifest.value("kind").is_some()).then_some(manifest)
    }

    fn value(&self, key: &str) -> Option<Span> {
        self.entries.iter().find(|(name, _)| name == key).map(|&(_, value)| value)
    }

    /// The code of a value without spaces, and with empty strings.
    fn code(&self, (from, to): Span) -> String {
        norm(&self.m[from..to])
    }

    /// Whether the code of the value is `wanted` ([`Manifest::code`]), also with the `?` of a `{more}` after it, which adds
    /// other entries or items.
    fn is(&self, value: Span, wanted: &str) -> bool {
        let code = self.code(value);
        code.strip_suffix('?').unwrap_or(&code) == wanted
    }

    /// The string that the value is. `None` for a value that other code makes, such as `scope.unwrap_or("document")`.
    fn string(&self, value: Span) -> Option<String> {
        let found = literals_in(self.text.as_bytes(), &self.m, value.0, value.1).pop().filter(|_| self.is(value, "\"\""))?;
        Some((self.decode)(&String::from_utf8_lossy(&found)))
    }

    /// The items of the list (`[`) or the object (`{`) that the value is, also with the `?` of a `{more}` after it. None for
    /// a value that other code makes, such as `["files.read"].iter().filter(allowed)`, and for a list without its end.
    fn items(&self, value: Span, open: u8) -> Vec<Span> {
        let (from, to) = unborrowed(&self.m, value);
        let is_all = |&close: &usize| self.m.get(close + 1..to).is_some_and(|rest| matches!(rest.trim_ascii(), b"" | b"?"));
        let close = matching(&self.m, from).filter(|_| self.m[from] == open).filter(is_all);
        close.map_or_else(Vec::new, |close| split_args(&self.m, from + 1, close))
    }

    /// Whether the value asks for something: it is `true` or a list with an item. A `{value}` of a `format!` that is alone
    /// in its list can give no item.
    fn asks(&self, value: Span) -> bool {
        let items = self.items(value, b'[');
        self.is(value, "true") || items.len() > 1 || items.first().is_some_and(|&item| self.code(item) != "?")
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
        if self.string(self.value("kind")?).as_deref() == Some("tool") {
            named.push((levels.tool, "the kind `tool`".to_owned()));
        }
        for (key, value) in &self.entries {
            named.extend(levels.keys.get(key.as_str()).filter(|_| self.asks(*value)).map(|&level| (level, format!("`{key}`"))));
        }
        named.extend(levels.keys.get("inputScope").filter(|_| self.reads_more()).map(|&level| (level, "`inputScope`".to_owned())));
        let permissions = self.value("permissions").map(|list| self.items(list, b'[')).unwrap_or_default();
        for name in permissions.into_iter().filter_map(|item| self.string(item)) {
            named.extend(levels.permissions.get(name.as_str()).map(|&level| (level, format!("the permission `{name}`"))));
        }
        let (level, what) = named.into_iter().max()?;
        (level > api).then(|| format!("{what} needs `api` {level}, and {has}"))
    }

    /// Whether the manifest or one of its commands has an `inputScope` other than `selection`.
    fn reads_more(&self) -> bool {
        let commands = self.value("commands").map(|list| self.items(list, b'[')).unwrap_or_default();
        let commands = commands.into_iter().flat_map(|command| entries(&self.text, &self.m, &self.items(command, b'{'), self.decode));
        let mut scopes = self.entries.iter().cloned().chain(commands).filter(|(key, _)| key == "inputScope");
        scopes.any(|(_, value)| self.string(value).is_some_and(|scope| scope != "selection" && !scope.contains('?')))
    }
}

/// The entries in the `parts` of an object that have a key in quotes.
fn entries(text: &str, m: &[u8], parts: &[Span], decode: Decode) -> Entries {
    let entry = |&(from, to): &Span| {
        let from = skip_ws(m, from);
        let end = find(m, b"\"", from + 1).filter(|&end| end < to && m[from] == b'"')?;
        let colon = skip_ws(m, end + 1);
        let value = skip_ws(m, colon + 1).min(to);
        (m[colon] == b':').then(|| (decode(&text[from + 1..end]), (value, value + m[value..to].trim_ascii_end().len())))
    };
    parts.iter().filter_map(entry).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file, touches};
    use super::{Hit, Levels, Manifest, Rule, SOURCES, json_string};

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
            (
                r##"format!(r#"{{"id":"a","kind":"filter","api":6,"inputScope":"document"{more}}}"#)"##,
                "`inputScope` needs `api` 7, and the manifest has 6",
            ),
            (
                r##"format!(r#"{{"id":"a","kind":"importer","api":9,"readsParts":true{more}}}"#)"##,
                "`readsParts` needs `api` 10, and the manifest has 9",
            ),
            // The list has an item, whatever the values are.
            (
                r##"format!(r#"{{"id":"a","kind":"exporter","api":1,"inputs":[{first},{second}]}}"#)"##,
                "`inputs` needs `api` 2, and the manifest has 1",
            ),
            // A name, a key and a value with an escape.
            (r##"r#"{"id":"a","kind":"\u0074ool","api":7}"#"##, "the kind `tool` needs `api` 8, and the manifest has 7"),
            (r##"r#"{"id":"a","kind":"filter","api":6,"input\u0053cope":"document"}"#"##, "`inputScope` needs `api` 7, and the manifest has 6"),
            (
                r#"json!({"id": id, "kind": "filter", "api": 7, "permissions": ["files\u{2e}read"]})"#,
                "the permission `files.read` needs `api` 8, and the manifest has 7",
            ),
            // One item comes from other code, and the next ones are written out.
            (
                r#"json!({"id": id, "kind": "filter", "api": 6, "permissions": &[granted, "doc.read", "files.read"]})"#,
                "the permission `files.read` needs `api` 8, and the manifest has 6",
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
            r##"r#"{"id":"a","kind":"filter","api":1,"inputScope":"\u0073election"}"#"##,
            r#""{\"id\":\"a\",\"kind\":\"filter\",\"inputScope\":\"\\u0073election\"}""#,
            r#"json!({"id": "a", "kind": "filter", "api": 1, "inputScope": "\u{73}election"})"#,
            // The app ignores these below their level, and keys of other objects are not the ones of the manifest.
            r##"r#"{"id":"a","kind":"filter","iconSvg":"<svg/>","commands":[{"id":"c","menu":{"context":["canvas"]}}]}"#"##,
            r##"r#"{"id":"a","kind":"filter","metadata":{"inputScope":"document"}}"#"##,
            // The text does not tell the level, or what a key asks for.
            r#"json!({"id": "a", "kind": "tool", "api": TOOL_API})"#,
            r##"format!(r#"{{"id":"a","kind":"tool","api":{api}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"tool"{more}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"tool",{more}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"filter","inputScope":"{scope}","inputs":{inputs}}}"#)"##,
            r##"format!(r#"{{"id":"a","kind":"filter","api":1,"inputs":[{inputs}],"deleteInputs":[]{more}}}"#)"##,
            // Other code makes the value, and the one that is written out may not be it.
            r#"json!({"id": "a", "kind": "filter", "api": 6, "inputScope": scope.unwrap_or("document")})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 6, "inputScope": if all { "document" } else { scope }})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 6, "commands": [{"id": "c", "inputScope": scope.unwrap_or("document")}]})"#,
            r#"json!({"id": "a", "kind": kind.unwrap_or("tool"), "api": 7})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 7, "permissions": granted.unwrap_or(vec!["files.read"])})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 7, "permissions": [if files { "files.read" } else { "doc.read" }]})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 7, "permissions": ["files.read"].iter().filter(allowed).collect::<Vec<_>>()})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 1, "inputs": &[first, second][..0]})"#,
            r#"json!({"id": "a", "kind": "filter", "api": 6, "commands": [{"id": "c", "inputScope": "document"}][1..]})"#,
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
            format!("{}{constant}", in_test("assert!(install(MANIFEST).is_err());")),
            format!("#[test]\n#[should_panic]\nfn t() {{\n    install({OLD}).unwrap();\n}}\n"),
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

    /// How many hits a test with the code `body` has after the code `before` it, where `OLD` stands for a manifest that the
    /// app refuses.
    fn hits_of_old(before: &str, body: &str) -> usize {
        let src = format!("{before}\n{}", in_test(body));
        hits(&src.replace("OLD", r##"r#"{"id":"a","kind":"tool","api":7}"#"##)).len()
    }

    #[test]
    fn an_expected_error_is_found_where_the_manifest_goes() {
        for (before, body) in [
            // A helper gets it as an argument, as its `self`, from a list and in a closure.
            ("fn refused(old: &str) { assert!(install(old).is_err()); }", "refused(OLD);"),
            ("impl Kit { fn refuses(&self, old: &str) { self.install(old).unwrap_err(); } }", "kit.refuses(OLD);"),
            ("impl Manifest { fn is_refused(&self) -> bool { install(self.0).is_err() } }", "assert!(Manifest(OLD).is_refused());"),
            ("fn refused(old: &&str) { install(old).unwrap_err(); }", "[OLD].iter().for_each(refused);"),
            ("fn refused(run: impl Fn() -> Installed) { assert!(run().is_err()); }", "refused(|| install(OLD));"),
            ("fn refused(run: impl Fn() -> Installed) { assert!(run().is_err()); }", "refused(|| { prepare(); install(OLD) });"),
            // A field and a pattern have it, and a name in a format string.
            ("pub(super) const CASE: Case = Case { old: OLD };", "assert!(install(CASE.old).is_err());"),
            ("", "for Case { old, says } in [Case { old: OLD, says }] { assert_eq!(install(old).unwrap_err(), says); }"),
            ("", "if let Some(old) = Some(OLD) { assert!(install(old).is_err()); }"),
            ("", "match Some(OLD) { Some(old) => assert!(install(old).is_err()), None => {} }"),
            ("", "let old = OLD; assert!(install(&format!(\"{old}\")).is_err());"),
            // The name has its type with it.
            ("", "let old: &str = OLD; install(old).unwrap_err();"),
            ("", "let mut done: Installed = install(OLD); assert!(done.is_err());"),
            // It is the value of a block.
            ("", "let old = if long { OLD } else { SHORT }; assert!(install(old).is_err());"),
            ("", "let old = match count { 1 => OLD, _ => SHORT }; assert!(install(old).is_err());"),
            ("", "let old = { prepare(); OLD }; assert!(install(old).is_err());"),
            ("fn old() -> Text { let text = OLD; text }", "assert!(install(old()).is_err());"),
            // The error is beside it, or comes after other calls.
            ("", "match install(OLD) { Ok(_) => panic!(\"no error\"), Err(e) => assert_eq!(e, \"level 8\") }"),
            ("", "if let Ok(_) = install(OLD) { panic!(\"no error\"); }"),
            ("", "assert!(matches!(install(OLD), Err(_)));"),
            ("", "assert_eq! { install(OLD), Err(\"level 8\") }"),
            ("", "[OLD].into_iter().map(install).collect::<Result<Vec<_>, _>>().unwrap_err();"),
            ("", "let caught = catch_unwind(|| { install(OLD).unwrap(); }); assert!(caught.is_err());"),
            // It is said not to be taken.
            ("", "assert!(!install(OLD).is_ok());"),
            ("", "assert!(!(install(OLD).is_ok()));"),
            ("", "assert!(install(OLD).is_ok() == false);"),
            ("", "assert!(!!install(OLD).is_err());"),
            ("", "assert_eq!(install(OLD).is_ok(), false);"),
            ("", "assert_ne!(install(OLD).is_ok(), true, \"{says}\");"),
            ("", "assert_eq!((1, install(OLD).is_ok()), (1, false));"),
            ("", "assert!(!matches!(install(OLD), Ok(_)));"),
            ("", "if !install(OLD).is_ok() { return; }"),
            ("", "assert!(![OLD].iter().any(|old| install(old).is_ok()));"),
        ] {
            assert_eq!(hits_of_old(before, body), 0, "{before}\n{body}");
        }
    }

    #[test]
    fn an_error_of_other_code_does_not_hide_a_manifest() {
        for (before, body) in [
            ("fn installs(old: &str) { install(old).unwrap(); assert!(unrelated().is_err()); }", "installs(OLD);"),
            ("", "let installs = |old: &str| { install(old).unwrap(); assert!(unrelated().is_err()); }; installs(OLD);"),
            ("", "for old in [OLD] { install(old).unwrap(); assert!(unrelated().is_err()); }"),
            ("", "for old in [OLD] { install(old).unwrap(); let e = unrelated(); assert!(e.is_err()); }"),
            ("", "[OLD].iter().for_each(|old| { install(old).unwrap(); assert!(unrelated().is_err()); });"),
            // The error fails the test.
            ("", "match install(OLD) { Ok(_) => {} Err(e) => { panic!(\"{e}\") } }"),
            ("", "if let Err(e) = install(OLD) { panic!(\"{e}\"); }"),
            // In the same statement, and in the blocks after it.
            ("", "assert!(install(OLD).is_ok() && unrelated().is_err());"),
            ("", "assert_eq!((install(OLD).is_ok(), unrelated().is_err()), (true, true));"),
            ("", "if install(OLD).is_ok() { assert!(unrelated().is_err()); }"),
            ("", "match read(OLD) { Some(old) => install(old).unwrap(), None => assert!(matches!(unrelated(), Err(_))) }"),
            ("", "match kind { Some(_) => install(OLD).unwrap(), None => assert!(unrelated().is_err()) }"),
            // Another manifest is refused: the other argument, a later local of the name and another call of the helper.
            ("fn both(old: &str, bad: &str) { install(old).unwrap(); assert!(install(bad).is_err()); }", "both(OLD, BAD);"),
            ("", "let plugin = install(OLD); plugin.unwrap(); let plugin = install(BAD); assert!(plugin.is_err());"),
            (
                "fn try_install(old: &str) -> Installed { install(old) }\n#[test]\nfn other() { assert!(try_install(BAD).is_err()); }",
                "try_install(OLD).unwrap();",
            ),
            ("", "let s = session(); s.install(OLD).unwrap(); s.run(\"x\").unwrap_err();"),
            // The next function is no part of the one that gives the manifest.
            ("const TEXT: Text = OLD;\nfn old() -> Text { TEXT }\n#[test]\nfn other() { assert!(unrelated().is_err()); }", "install(old());"),
            // Names that are no calls.
            ("", "install(OLD).unwrap_or_else(|err| panic!(\"{err}\"));"),
            ("", "let r = install(OLD); r.unwrap(); assert!(parse(r#\"{}\"#).is_err());"),
            // It is said to give no error.
            ("", "assert!(!install(OLD).is_err());"),
            ("", "assert!(!(install(OLD).is_err()), \"{says}\");"),
            ("", "assert!(install(OLD).is_err() == false);"),
            ("", "assert_eq!(install(OLD).is_err(), false);"),
            ("", "assert!(!matches!(install(OLD), Err(_)));"),
            ("", "let done = install(OLD); assert!(!done.is_err());"),
            ("", "assert!([OLD].iter().all(|old| install(old).is_ok()));"),
        ] {
            assert_eq!(hits_of_old(before, body), 1, "{before}\n{body}");
        }
    }

    #[test]
    fn a_change_of_the_check_after_a_manifest_counts() {
        const OLD: &str = r##"r#"{"id":"a","kind":"tool","api":7}"#"##;
        let helper = "fn installs(old: &str) {\n    install(old).unwrap();\n}\n";
        let src = format!("{helper}{}", in_test(&format!("let old = {OLD};\n    prepare();\n    installs(old);\n    finish();")));
        let found = hits(&src);
        assert_eq!(found.iter().map(|hit| hit.line).collect::<Vec<_>>(), [6]);
        let counted: Vec<usize> = (1..=11).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(counted, [2, 6, 8], "the manifest, the call and the line of the helper that takes it");
    }

    #[test]
    fn a_manifest_that_may_be_refused_is_not_reported() {
        for (before, body) in [
            // Another local can hold it.
            ("", "let store = Store::new(); store.add(OLD); assert!(store.load().is_err());"),
            ("", "let mut list = vec![]; list.push(OLD); for old in &list { assert!(install(old).is_err()); }"),
            // The code does not tell whether the manifest or something else gives the error.
            ("fn refused(old: &str) { install(old); assert!(last().is_err()); }", "refused(OLD);"),
            ("fn refusal(says: &str) -> Installed { Err(says.to_owned()) }", "assert_eq!(install(OLD), refusal(\"level 8\"));"),
            ("", "for (old, says) in [(OLD, false)] { assert_eq!(install(old).is_ok(), says); }"),
            ("fn installs(old: &str) -> bool { install(old).is_ok() }", "assert!(!installs(OLD));"),
            ("", "let done = install(OLD).is_ok(); assert!(!done);"),
            ("", "assert!(install(OLD).is_ok() || is_old());"),
            ("", "with_plugin(OLD, || assert!(load().is_err())).unwrap();"),
            // Other code reads it from a file.
            ("", "let path = dir.join(\"a\"); std::fs::write(&path, OLD).unwrap(); assert!(load(&dir).is_err());"),
            ("", "let mut file = create(); writeln!(file, \"{}\", OLD).unwrap(); assert!(load().is_err());"),
            ("fn put(old: &str) { std::fs::write(\"a\", old).unwrap(); }", "put(OLD); assert!(load().is_err());"),
        ] {
            assert_eq!(hits_of_old(before, body), 0, "{before}\n{body}");
        }
    }

    #[test]
    fn a_manifest_that_the_test_can_change_is_not_reported() {
        let manifest = r#"manifest = json!({"id": "a", "kind": "tool"});"#;
        for start in ["let mut ", "let /* changed below */ mut ", "let\n        mut "] {
            assert!(hits(&in_test(&format!("{start}{manifest}\n    manifest[\"api\"] = json!(8);"))).is_empty(), "{start}");
        }
        let boxed = r#"let mut manifest = std::boxed::Box::<Value>::new(json!({"id":"a","kind":"tool","api":7}));
    manifest["api"] = json!(8);
    install(&mut session, *manifest);"#;
        assert!(hits(&in_test(boxed)).is_empty());
        assert_eq!(hits(&in_test(&format!("let {manifest}\n    install(&mut session, manifest);"))).len(), 1);
        // The binding holds the manifest in another form, or what other code makes from it.
        for (value, count) in [
            ("OLD.to_owned()", 0),
            ("String::from(OLD)", 0),
            ("serde_json::from_str::<Value>(OLD).unwrap()", 0),
            ("Some(OLD)", 0),
            ("vec![(\"old\", OLD)]", 0),
            ("install(OLD).unwrap()", 1),
            ("kit.install::<Tool>(&mut session, &[OLD])?", 1),
            ("Some(install(OLD))", 1),
            ("Plugin::new(OLD)", 1),
            ("Plugin::parse(&Value::from(OLD)).unwrap()", 1),
        ] {
            assert_eq!(hits_of_old("", &format!("let mut value = {value}; value.change();")), count, "{value}");
        }
    }

    #[test]
    fn a_manifest_with_a_wrong_character_is_read_to_its_end() {
        assert_eq!(hits(&in_test(r##"install(r#"{"id":"a","kind":"filter","inputs":[} ]"#);"##)).len(), 0);
        let levels = Levels::read(&crate::root()).unwrap();
        // test-lint: allow plugin-api the test reads the fault of this manifest
        let text = r#"{"id":"a","kind":"filter","api":1,"inputs":["type"],"commands":[{"id":"c","inputScope":"all"}]}"#;
        let fault = |text: &str| Manifest::of(text.to_owned(), json_string).and_then(|manifest| manifest.fault(&levels));
        assert!(fault(text).is_some());
        for at in 1..text.len() {
            for wrong in ["", "{", "}", "[", "]", "\"", ",", ":", "&", "?", "\\"] {
                // Some of these texts are still a manifest with a fault, and none of them stops the lint.
                fault(&format!("{}{wrong}{}", &text[..at], &text[at + 1..]));
            }
        }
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
