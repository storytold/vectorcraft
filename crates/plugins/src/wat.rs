//! Minimal plug-ins in WebAssembly text (WAT): the skeleton `docs/plugins.md` describes, which the
//! tests turn into modules (with the `wat` crate) to exercise the host.

/// Where [`returning`] keeps its output in memory (the manifest sits at 16).
const OUTPUT_AT: usize = 0x1_0000;

/// `s` as the body of a WAT string literal (every byte that isn't a letter, digit or space
/// escaped).
pub fn string(s: &str) -> String {
    bytes(s.as_bytes())
}

/// `data` as the body of a WAT string literal, every byte that isn't an ASCII letter, digit or
/// space escaped (so it may hold any bytes, UTF-8 or not).
pub fn bytes(data: &[u8]) -> String {
    data.iter().map(|&b| if b.is_ascii_alphanumeric() || b == b' ' { char::from(b).to_string() } else { format!("\\{b:02x}") }).collect()
}

/// `vc_alloc`, which grows memory by whole pages, so its blocks never overlap data segments.
const ALLOC: &str = r#"(func (export "vc_alloc") (param $n i32) (result i32) (local $old i32)
    (local.set $old (memory.grow (i32.shr_u (i32.add (local.get $n) (i32.const 65535)) (i32.const 16))))
    (if (result i32) (i32.eq (local.get $old) (i32.const -1)) (then (i32.const 0)) (else (i32.mul (local.get $old) (i32.const 65536)))))"#;

/// A plug-in module: `manifest` (JSON), a `vc_run` whose body is `run` (parameters `$in $il $pp
/// $pl`, result i64), extra module fields `extra` and `pages` of initial memory (at least 1: with
/// none, the first `vc_alloc` block would start at 0, which the host refuses). `vc_alloc` grows
/// memory by whole pages, so its blocks never overlap data segments. The manifest comes from the
/// `vc_manifest` export, which the host calls when it loads the module ([`sectioned`] carries it in
/// a custom section instead).
pub fn module(manifest: &str, run: &str, extra: &str, pages: u32) -> String {
    format!(
        r#"(module
  {extra}
  (memory (export "memory") {pages})
  (data (i32.const 16) "{data}")
  (func (export "vc_abi_version") (result i32) (i32.const 1))
  (func (export "vc_manifest") (result i64) (i64.or (i64.shl (i64.const {len}) (i64.const 32)) (i64.const 16)))
  {ALLOC}
  (func (export "vc_run") (param $in i32) (param $il i32) (param $pp i32) (param $pl i32) (result i64)
    {run}))"#,
        pages = pages.max(1),
        data = string(manifest),
        len = manifest.len(),
    )
}

/// A custom section named `name` holding `data`, as a module field.
pub fn custom_section(name: &str, data: &[u8]) -> String {
    format!(r#"(@custom "{}" "{}")"#, string(name), bytes(data))
}

/// A plug-in module like [`module`] that carries `manifest` in its `vc_manifest` custom section
/// ([`crate::manifest::MANIFEST_SECTION`]) and exports only `memory`, `vc_alloc` and `vc_run`: the
/// host reads the manifest without running any of its code. The host loads it only when `manifest`
/// gives `"abi": 1`. It has `pages` of initial memory, at least 1, as [`module`] has.
pub fn sectioned(manifest: &str, run: &str, extra: &str, pages: u32) -> String {
    format!(
        r#"(module
  {section}
  {extra}
  (memory (export "memory") {pages})
  {ALLOC}
  (func (export "vc_run") (param $in i32) (param $il i32) (param $pp i32) (param $pl i32) (result i64)
    {run}))"#,
        section = custom_section(crate::manifest::MANIFEST_SECTION, manifest.as_bytes()),
        pages = pages.max(1),
    )
}

/// `module` (a module in WebAssembly text that starts with `(module`, after any white space) with
/// the module field `field` added first, after the module's `$name` when it has one, such as a
/// [`custom_section`]; `None` when `module` does not start with `(module`.
pub fn with_field(module: &str, field: &str) -> Option<String> {
    let rest = module.trim_start().strip_prefix("(module")?;
    let Some(id) = rest.trim_start().strip_prefix('$') else {
        return Some(format!("(module\n  {field}{rest}"));
    };
    let (name, rest) = id.split_at(id.find(|c: char| c.is_whitespace() || c == '(' || c == ')').unwrap_or(id.len()));
    Some(format!("(module ${name}\n  {field}{rest}"))
}

/// A `vc_run` body returning the input unchanged.
pub const ECHO: &str = "(i64.or (i64.shl (i64.extend_i32_u (local.get $il)) (i64.const 32)) (i64.extend_i32_u (local.get $in)))";

/// A plug-in that reacts to events ([`crate::events`]): `manifest` (JSON that lists `events`), the
/// module fields `imports` before the others, a `vc_event` whose body is `handler` (parameters
/// `$ep $el`, result i32) and a `vc_run` that returns its input.
pub fn reacting(manifest: &str, imports: &str, handler: &str) -> String {
    let extra = format!(r#"{imports} (func (export "vc_event") (param $ep i32) (param $el i32) (result i32) {handler})"#);
    module(manifest, ECHO, &extra, 1)
}

/// A `vc_event` body that writes the event it is given as an information log line (with
/// [`HOST_IMPORTS`]) and returns 0.
pub const LOG_EVENT: &str = "(drop (call $vc_log (i32.const 2) (local.get $ep) (local.get $el))) (i32.const 0)";

/// A plug-in that always returns `output` (whatever it is given).
pub fn returning(manifest: &str, output: &str) -> String {
    then_returning(manifest, "", output)
}

/// A plug-in whose `vc_run` runs `first` (instructions, with the locals it declares first), then
/// returns `output`.
fn then_returning(manifest: &str, first: &str, output: &str) -> String {
    with_imports(manifest, "", first, output)
}

/// A plug-in with the module fields `imports` before the others, whose `vc_run` runs `first`, then
/// returns `output`.
pub fn with_imports(manifest: &str, imports: &str, first: &str, output: &str) -> String {
    let run = format!("{first} (i64.or (i64.shl (i64.const {}) (i64.const 32)) (i64.const {OUTPUT_AT}))", output.len());
    let extra = format!(r#"{imports} (data (i32.const {OUTPUT_AT}) "{}")"#, string(output));
    module(manifest, &run, &extra, (OUTPUT_AT + output.len()).div_ceil(0x1_0000) as u32 + 1)
}

/// A tool plug-in ([`crate::tool`]) that answers an event of each type named in `answers` with the
/// output beside it. An event with an empty output, or of a type not listed, makes it stop with an
/// error.
pub fn tool(manifest: &str, answers: &[(&str, &str)]) -> String {
    let mut at = OUTPUT_AT;
    let mut data = String::new();
    let mut run = String::new();
    for (event, output) in answers {
        let sought = format!(r#""type":"{event}""#);
        let (seek, out) = (at, at + sought.len());
        at = out + output.len();
        data.push_str(&format!(r#"(data (i32.const {seek}) "{}{}")"#, string(&sought), string(output)));
        let answer = match output.len() {
            0 => "(unreachable)".to_string(),
            len => format!("(return (i64.or (i64.shl (i64.const {len}) (i64.const 32)) (i64.const {out})))"),
        };
        run.push_str(&format!(
            "(if (call $has (local.get $in) (local.get $il) (i32.const {seek}) (i32.const {})) (then {answer}))\n    ",
            sought.len()
        ));
    }
    run.push_str("(unreachable)");
    let extra = format!(
        r#"{data}
  (func $has (param $in i32) (param $il i32) (param $s i32) (param $sl i32) (result i32) (local $i i32) (local $j i32)
    (block $none (loop $next
      (br_if $none (i32.gt_u (i32.add (local.get $i) (local.get $sl)) (local.get $il)))
      (local.set $j (i32.const 0))
      (block $differs (loop $same
        (br_if $differs (i32.ne (i32.load8_u (i32.add (local.get $in) (i32.add (local.get $i) (local.get $j))))
          (i32.load8_u (i32.add (local.get $s) (local.get $j)))))
        (local.set $j (i32.add (local.get $j) (i32.const 1)))
        (br_if $same (i32.lt_u (local.get $j) (local.get $sl)))
        (return (i32.const 1))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $next)))
    (i32.const 0))"#
    );
    module(manifest, &run, &extra, at.div_ceil(0x1_0000) as u32 + 1)
}

/// A tool plug-in that keeps its whole input as its state and returns nothing else, so the state
/// holds the last event with the state before it inside.
pub fn tool_keeping_input(manifest: &str) -> String {
    let (open, close) = (r#"{"state":"#, "}");
    let run = format!(
        r#"(local $o i32)
    (local.set $o (call $alloc (i32.add (local.get $il) (i32.const {}))))
    (memory.copy (local.get $o) (i32.const {OUTPUT_AT}) (i32.const {open}))
    (memory.copy (i32.add (local.get $o) (i32.const {open})) (local.get $in) (local.get $il))
    (i32.store8 (i32.add (local.get $o) (i32.add (local.get $il) (i32.const {open}))) (i32.const 125))
    (i64.or (i64.shl (i64.extend_i32_u (i32.add (local.get $il) (i32.const {}))) (i64.const 32)) (i64.extend_i32_u (local.get $o)))"#,
        open.len() + close.len(),
        open.len() + close.len(),
        open = open.len(),
    );
    let extra = format!(
        r#"(data (i32.const {OUTPUT_AT}) "{}")
  (func $alloc (param $n i32) (result i32)
    (i32.mul (memory.grow (i32.shr_u (i32.add (local.get $n) (i32.const 65535)) (i32.const 16))) (i32.const 65536)))"#,
        string(open)
    );
    module(manifest, &run, &extra, 2)
}

/// The host imports of plug-in API level 2 ([`crate::host::IMPORTS`]), as `$vc_progress`,
/// `$vc_cancelled` and `$vc_log`.
pub const HOST_IMPORTS: &str = r#"(import "env" "vc_progress" (func $vc_progress (param i64 i64)))
  (import "env" "vc_cancelled" (func $vc_cancelled (result i32)))
  (import "env" "vc_log" (func $vc_log (param i32 i32 i32) (result i32)))"#;

/// The storage imports of plug-in API level 2 ([`crate::host::IMPORTS`]), as `$vc_settings_get`,
/// `$vc_settings_set`, `$vc_settings_delete`, `$vc_cache_read`, `$vc_cache_write` and
/// `$vc_cache_clear`; a manifest that uses them lists `settings` and `cache`.
pub const STORAGE_IMPORTS: &str = r#"(import "env" "vc_settings_get" (func $vc_settings_get (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_settings_set" (func $vc_settings_set (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_settings_delete" (func $vc_settings_delete (param i32 i32) (result i32)))
  (import "env" "vc_cache_read" (func $vc_cache_read (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_cache_write" (func $vc_cache_write (param i32 i32 i32 i32) (result i32)))
  (import "env" "vc_cache_clear" (func $vc_cache_clear (param i32 i32) (result i32)))"#;

/// The file import of plug-in API level 8 ([`crate::host::IMPORTS`]), as `$vc_file_read`; a manifest
/// that uses it lists `files.read`.
pub const FILE_IMPORT: &str = r#"(import "env" "vc_file_read" (func $vc_file_read (param i32 i64 i32 i32) (result i32)))"#;

/// The import of plug-in API level 10 that reads the file being opened ([`crate::host::IMPORTS`]), as
/// `$vc_import_read`; a manifest that uses it sets `readsParts`.
pub const IMPORT_READ: &str = r#"(import "env" "vc_import_read" (func $vc_import_read (param i64 i32 i32) (result i32)))"#;

/// An importer of API level 10 whose `vc_run` runs `first`, which may call the import
/// ([`IMPORT_READ`]), then returns the `cap` bytes, or the fewer there are, at `at` in its file. A read
/// that fails traps.
pub fn returning_part(manifest: &str, first: &str, at: u64, cap: usize) -> String {
    let run = format!(
        r#"(local $got i32) {first}
    (local.set $got (call $vc_import_read (i64.const {at}) (i32.const {OUTPUT_AT}) (i32.const {cap})))
    (if (i32.lt_s (local.get $got) (i32.const 0)) (then unreachable))
    (i64.or (i64.shl (i64.extend_i32_u (local.get $got)) (i64.const 32)) (i64.const {OUTPUT_AT}))"#
    );
    module(manifest, &run, IMPORT_READ, (OUTPUT_AT + cap).div_ceil(0x1_0000) as u32 + 1)
}

/// A plug-in of API level 8 whose `vc_run` runs `first`, which may call the file import
/// ([`FILE_IMPORT`]), then returns at most `cap` bytes of the run's first picked file, or `none`
/// when it can't read the file with handle 1.
pub fn returning_file(manifest: &str, first: &str, cap: usize, none: &str) -> String {
    let run = format!(
        r#"(local $got i32) {first}
    (local.set $got (call $vc_file_read (i32.const 1) (i64.const 0) (i32.const {OUTPUT_AT}) (i32.const {cap})))
    (if (i32.lt_s (local.get $got) (i32.const 0))
      (then (return (i64.or (i64.shl (i64.const {len}) (i64.const 32)) (i64.const {STOPPED_AT})))))
    (i64.or (i64.shl (i64.extend_i32_u (local.get $got)) (i64.const 32)) (i64.const {OUTPUT_AT}))"#,
        len = none.len(),
    );
    let extra = format!(r#"{FILE_IMPORT} (data (i32.const {STOPPED_AT}) "{}")"#, string(none));
    module(manifest, &run, &extra, (OUTPUT_AT + cap).div_ceil(0x1_0000) as u32 + 1)
}

/// A plug-in of API level 2 (its manifest gives `api` 2 and lists `progress`) that imports the
/// host functions ([`HOST_IMPORTS`]) and whose `vc_run` runs `first`, which may call them, then
/// returns `output`.
pub fn reporting(manifest: &str, first: &str, output: &str) -> String {
    with_imports(manifest, HOST_IMPORTS, first, output)
}

/// A plug-in of API level 2 that counts `steps` down, reporting each step's progress and checking
/// `vc_cancelled` before it: when that says the run was cancelled it returns `stopped`, else
/// `output` once the steps are done.
pub fn cooperating(manifest: &str, steps: u64, stopped: &str, output: &str) -> String {
    let first = format!(
        r#"(local $n i64) (local.set $n (i64.const {steps}))
    (block $done (loop $step
      (br_if $done (i64.le_s (local.get $n) (i64.const 0)))
      (call $vc_progress (i64.sub (i64.const {steps}) (local.get $n)) (i64.const {steps}))
      (if (call $vc_cancelled) (then (return (i64.or (i64.shl (i64.const {len}) (i64.const 32)) (i64.const {STOPPED_AT})))))
      (local.set $n (i64.sub (local.get $n) (i64.const 1)))
      (br $step)))"#,
        len = stopped.len(),
    );
    let imports = format!(r#"{HOST_IMPORTS} (data (i32.const {STOPPED_AT}) "{}")"#, string(stopped));
    with_imports(manifest, &imports, &first, output)
}

/// Where [`cooperating`] keeps what it returns when it is cancelled, and [`returning_file`] what it
/// returns when it can't read its file.
const STOPPED_AT: usize = 0x8000;

/// A plug-in that counts `steps` down before it returns `output`. Each step costs a few
/// instructions, so a test picks work that a light budget can't finish and a heavy one can, or
/// that runs until it is cancelled.
pub fn spinning(manifest: &str, steps: u64, output: &str) -> String {
    let spin = format!(
        "(local $n i64) (local.set $n (i64.const {steps}))
    (block $done (loop $step
      (br_if $done (i64.le_s (local.get $n) (i64.const 0)))
      (local.set $n (i64.sub (local.get $n) (i64.const 1)))
      (br $step)))"
    );
    then_returning(manifest, &spin, output)
}

/// What [`when_given`] looks through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Given {
    /// The input JSON (the objects).
    Input,
    /// The parameters JSON, `_context` included.
    Params,
}

/// Where [`when_given`] keeps the text it looks for.
const NEEDLE_AT: usize = 0x8000;

/// A plug-in that returns `output` when what it is given (`given`) holds the text `needle`, and
/// its input unchanged otherwise. A live effect made from it draws one shape or the other, so a
/// test sees from the geometry whether the host handed the plug-in something.
pub fn when_given(manifest: &str, given: Given, needle: &str, output: &str) -> String {
    given_or(manifest, given, needle, output, None)
}

/// A plug-in that returns `output` when what it is given (`given`) holds the text `needle`, and
/// `otherwise` when it does not.
pub fn when_given_else(manifest: &str, given: Given, needle: &str, output: &str, otherwise: &str) -> String {
    given_or(manifest, given, needle, output, Some(otherwise))
}

/// [`when_given`], returning `otherwise` in place of the input when it is given.
fn given_or(manifest: &str, given: Given, needle: &str, output: &str, otherwise: Option<&str>) -> String {
    let (src, len) = match given {
        Given::Input => ("$in", "$il"),
        Given::Params => ("$pp", "$pl"),
    };
    let n = needle.len();
    // `otherwise` sits right after `output`.
    let other_at = OUTPUT_AT + output.len();
    let (none, other) = match otherwise {
        Some(o) => (
            format!("(i64.or (i64.shl (i64.const {}) (i64.const 32)) (i64.const {other_at}))", o.len()),
            format!(r#" (data (i32.const {other_at}) "{}")"#, string(o)),
        ),
        None => (ECHO.to_string(), String::new()),
    };
    // For each place `$i` the needle fits, compare it byte by byte (`$j`).
    let run = format!(
        r#"(local $i i32) (local $j i32)
    (block $found
      (block $none
        (loop $at
          (br_if $none (i32.gt_u (i32.add (local.get $i) (i32.const {n})) (local.get {len})))
          (local.set $j (i32.const 0))
          (block $next
            (loop $cmp
              (br_if $found (i32.eq (local.get $j) (i32.const {n})))
              (br_if $next (i32.ne (i32.load8_u (i32.add (local.get {src}) (i32.add (local.get $i) (local.get $j))))
                                   (i32.load8_u (i32.add (i32.const {NEEDLE_AT}) (local.get $j)))))
              (local.set $j (i32.add (local.get $j) (i32.const 1)))
              (br $cmp)))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $at)))
      (return {none}))
    (i64.or (i64.shl (i64.const {out}) (i64.const 32)) (i64.const {OUTPUT_AT}))"#,
        out = output.len(),
    );
    let extra = format!(r#"(data (i32.const {NEEDLE_AT}) "{}") (data (i32.const {OUTPUT_AT}) "{}"){other}"#, string(needle), string(output));
    let end = other_at + otherwise.map_or(0, str::len);
    module(manifest, &run, &extra, end.div_ceil(0x1_0000) as u32 + 1)
}

/// The manifest of a test plug-in `id` of `kind` with `params` (a JSON object of specs).
pub fn manifest(id: &str, kind: &str, params: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"{kind}","params":{params}}}"#)
}

/// The manifest of a test live effect `id` without parameters, at the API level that lets it show
/// an overlay ([`crate::permissions::OVERLAY_API`]).
pub fn showing_effect(id: &str) -> String {
    let api = crate::permissions::OVERLAY_API;
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":{api},"params":{{}}}}"#)
}

/// The permissions a test panel lists ([`panel`]), which installing it has to grant: its panel,
/// the objects and data it is given, and the commands its answers run.
pub const PANEL_PERMISSIONS: &str = r#"["ui.panel","doc.read","state","commands"]"#;

/// The manifest of a test panel `id` whose answers may run the commands `allowlist` names (a
/// non-empty JSON list), asking for `panel_events` (a JSON list).
pub fn panel(id: &str, allowlist: &str, panel_events: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"panel","api":2,"permissions":{PANEL_PERMISSIONS},"commandAllowlist":{allowlist},"panelEvents":{panel_events},"params":{{}}}}"#
    )
}

/// The manifest of a test exporter `id` writing `extensions` (a JSON list) with `params`.
pub fn exporter(id: &str, extensions: &str, params: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"exporter","extensions":{extensions},"params":{params}}}"#)
}

/// The manifest of a test importer `id` reading `extensions` (a JSON list) with `params`.
pub fn importer(id: &str, extensions: &str, params: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"importer","extensions":{extensions},"params":{params}}}"#)
}

/// The manifest of a test generator `id` with `params` (a JSON object of specs).
pub fn generator(id: &str, params: &str) -> String {
    manifest(id, "generator", params)
}

/// What [`echo_exporter`] writes as its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Echo {
    /// The input: the document, as the host hands it over.
    Input,
    /// The parameters JSON, `_context` included.
    Params,
}

/// Where [`echo_exporter`] keeps the base64 alphabet, then its output's opening and closing text.
const ALPHABET_AT: usize = 0x8000;

/// An exporter (manifest `manifest`) whose file is exactly what it is given (`echo`), so a test
/// reads back what the host hands a plug-in: it returns `{"dataBase64": "…"}`, encoding the bytes
/// in base64 itself, three bytes to four characters, the last group padded with `=`.
pub fn echo_exporter(manifest: &str, echo: Echo) -> String {
    let (src, len) = match echo {
        Echo::Input => ("$in", "$il"),
        Echo::Params => ("$pp", "$pl"),
    };
    let (open, close) = (r#"{"dataBase64":""#, r#""}"#);
    let (open_at, close_at) = (ALPHABET_AT + 64, ALPHABET_AT + 96);
    // One character of the alphabet: the six bits of `$b` from `shift` up.
    let char_at = |shift: u32| {
        format!("(i32.load8_u (i32.add (i32.const {ALPHABET_AT}) (i32.and (i32.shr_u (local.get $b) (i32.const {shift})) (i32.const 63))))")
    };
    let byte = |k: u32| format!("(i32.load8_u (i32.add (local.get {src}) (i32.add (local.get $i) (i32.const {k}))))");
    let run = format!(
        r#"(local $o i32) (local $n i32) (local $w i32) (local $i i32) (local $b i32) (local $rest i32)
    (local.set $n (i32.add (i32.const {frame}) (i32.mul (i32.const 4) (i32.div_u (i32.add (local.get {len}) (i32.const 2)) (i32.const 3)))))
    (local.set $o (memory.grow (i32.add (i32.shr_u (local.get $n) (i32.const 16)) (i32.const 1))))
    (if (i32.eq (local.get $o) (i32.const -1)) (then (return (i64.const -1))))
    (local.set $o (i32.mul (local.get $o) (i32.const 65536)))
    (memory.copy (local.get $o) (i32.const {open_at}) (i32.const {open_len}))
    (local.set $w (i32.add (local.get $o) (i32.const {open_len})))
    (block $done (loop $triple
      (br_if $done (i32.gt_u (i32.add (local.get $i) (i32.const 3)) (local.get {len})))
      (local.set $b (i32.or (i32.or (i32.shl {b0} (i32.const 16)) (i32.shl {b1} (i32.const 8))) {b2}))
      (i32.store8 (local.get $w) {c18}) (i32.store8 offset=1 (local.get $w) {c12})
      (i32.store8 offset=2 (local.get $w) {c6}) (i32.store8 offset=3 (local.get $w) {c0})
      (local.set $w (i32.add (local.get $w) (i32.const 4)))
      (local.set $i (i32.add (local.get $i) (i32.const 3)))
      (br $triple)))
    (local.set $rest (i32.sub (local.get {len}) (local.get $i)))
    (if (i32.ne (local.get $rest) (i32.const 0)) (then
      (local.set $b (i32.shl {b0} (i32.const 16)))
      (if (i32.eq (local.get $rest) (i32.const 2)) (then (local.set $b (i32.or (local.get $b) (i32.shl {b1} (i32.const 8))))))
      (i32.store8 (local.get $w) {c18}) (i32.store8 offset=1 (local.get $w) {c12})
      (i32.store8 offset=2 (local.get $w) (if (result i32) (i32.eq (local.get $rest) (i32.const 2)) (then {c6}) (else (i32.const 61))))
      (i32.store8 offset=3 (local.get $w) (i32.const 61))
      (local.set $w (i32.add (local.get $w) (i32.const 4)))))
    (memory.copy (local.get $w) (i32.const {close_at}) (i32.const {close_len}))
    (i64.or (i64.shl (i64.extend_i32_u (local.get $n)) (i64.const 32)) (i64.extend_i32_u (local.get $o)))"#,
        frame = open.len() + close.len(),
        open_len = open.len(),
        close_len = close.len(),
        b0 = byte(0),
        b1 = byte(1),
        b2 = byte(2),
        c18 = char_at(18),
        c12 = char_at(12),
        c6 = char_at(6),
        c0 = char_at(0),
    );
    let extra = format!(
        r#"(data (i32.const {ALPHABET_AT}) "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/")
  (data (i32.const {open_at}) "{}")
  (data (i32.const {close_at}) "{}")"#,
        string(open),
        string(close)
    );
    module(manifest, &run, &extra, 1)
}
