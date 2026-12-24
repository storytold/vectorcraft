//! MCP server properties (in-process, headless backend): tool schemas are valid, every tool
//! survives junk arguments, JSON-RPC framing always answers correctly, and random editing through
//! MCP keeps the document valid.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::TempFolder;
use proptest::prelude::*;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_mcp::{Headless, Server, tool_definitions};
use vectorcraft_testkit::catch_quiet;
use vectorcraft_testkit::invariants::{check_document, doc_json};
use vectorcraft_testkit::strategies::{arb_ops, junk_values};

fn server() -> Server {
    Server::new(Box::new(Headless::with_document()))
}

fn rpc(s: &mut Server, id: u64, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
    let reply = s.handle_line(&line).expect("requests get a reply");
    let v: Value = serde_json::from_str(&reply).expect("reply is JSON");
    assert_eq!(v["jsonrpc"], "2.0");
    assert_eq!(v["id"], id);
    assert!(v.get("result").is_some() != v.get("error").is_some(), "exactly one of result/error: {v}");
    v
}

fn call(s: &mut Server, name: &str, args: Value) -> Value {
    rpc(s, 1, "tools/call", json!({"name": name, "arguments": args}))
}

fn document(s: &mut Server) -> Document {
    let v = rpc(s, 2, "resources/read", json!({"uri": "vectorcraft://document/json"}));
    let text = v["result"]["contents"][0]["text"].as_str().unwrap_or_else(|| panic!("{v}"));
    // The resource uses native file order.
    paths_on_top(serde_json::from_str(text).expect("document JSON"))
}

/// `doc` with each clipping path on top of its clip's art. A command can leave one under the art in
/// an open document, where the resource does not tell, so documents are compared in this order.
fn paths_on_top(mut doc: Document) -> Document {
    vectorcraft_format::put_clipping_paths(&mut doc, vectorcraft_doc::ClippingPathAt::Top);
    doc
}

/// The active document of `s` as [`document`] gives the server's.
fn local_document(s: &vectorcraft_engine::Session) -> Document {
    paths_on_top(Document::clone(&s.doc().unwrap().doc))
}

fn doc_uri_json(s: &mut Server) -> String {
    let list = rpc(s, 3, "resources/list", json!({}));
    list["result"]["resources"].as_array().unwrap().iter().find(|r| r["name"] == "document-json").unwrap()["uri"].as_str().unwrap().to_string()
}

/// Minimal JSON-schema sanity: an object schema with typed properties and consistent `required`.
fn validate_schema(name: &str, schema: &Value) {
    assert_eq!(schema["type"], "object", "{name}: inputSchema.type");
    let props = schema.get("properties").and_then(Value::as_object).unwrap_or_else(|| panic!("{name}: properties must be an object"));
    for (k, p) in props {
        let p = p.as_object().unwrap_or_else(|| panic!("{name}.{k}: property schema must be an object"));
        assert!(
            p.contains_key("type") || p.contains_key("anyOf") || p.contains_key("oneOf") || p.contains_key("enum") || p.contains_key("$ref"),
            "{name}.{k}: property has no type"
        );
        if let Some(t) = p.get("type") {
            let ok = |t: &str| ["object", "array", "string", "number", "integer", "boolean", "null"].contains(&t);
            match t {
                Value::String(t) => assert!(ok(t), "{name}.{k}: bad type {t}"),
                Value::Array(ts) => assert!(ts.iter().all(|t| t.as_str().is_some_and(ok)), "{name}.{k}: bad types"),
                _ => panic!("{name}.{k}: type must be a string"),
            }
            if t == "array" {
                assert!(p.get("items").is_none_or(Value::is_object), "{name}.{k}: items must be a schema");
            }
            if t == "object" {
                assert!(p.get("properties").is_none_or(Value::is_object), "{name}.{k}: nested properties");
            }
        }
        if let Some(e) = p.get("enum") {
            assert!(e.as_array().is_some_and(|a| !a.is_empty()), "{name}.{k}: empty enum");
        }
    }
    if let Some(req) = schema.get("required") {
        for r in req.as_array().unwrap_or_else(|| panic!("{name}: required must be an array")) {
            let r = r.as_str().unwrap();
            assert!(props.contains_key(r), "{name}: required `{r}` is not a property");
        }
    }
}

#[test]
fn tool_definitions_are_valid() {
    let tools = tool_definitions();
    assert!(tools.len() >= 15);
    let mut names = std::collections::HashSet::new();
    for t in &tools {
        let name = t["name"].as_str().expect("name");
        assert!(names.insert(name.to_string()), "duplicate tool {name}");
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "tool name {name}");
        assert!(t["description"].as_str().is_some_and(|d| d.len() >= 10), "{name}: description");
        assert!(t["annotations"]["readOnlyHint"].is_boolean(), "{name}: readOnlyHint");
        validate_schema(name, &t["inputSchema"]);
    }
    // tools/list over the protocol returns the same list.
    let mut s = server();
    let v = rpc(&mut s, 1, "tools/list", json!({}));
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), tools.len());
}

#[test]
fn every_tool_survives_empty_and_junk_arguments() {
    let dir = TempFolder::new("mcp-junk");
    let safe = dir.join("junk.vectorcraft").to_string_lossy().to_string();
    let mut failures = vec![];
    for t in tool_definitions() {
        let name = t["name"].as_str().unwrap().to_string();
        let props: Vec<String> = t["inputSchema"]["properties"].as_object().unwrap().keys().cloned().collect();
        let mut cases = vec![json!({}), Value::Null, json!([]), json!("x"), json!(3)];
        for k in &props {
            for v in junk_values() {
                // Never let fuzzed strings name files; keep renders small.
                let v = if k == "path" {
                    json!(safe)
                } else if k == "scale" && v.as_f64().is_some_and(|x| x.abs() > 4.0) {
                    json!(4)
                } else {
                    v
                };
                cases.push(json!({ k.clone(): v }));
            }
        }
        for args in cases {
            let mut s = server();
            let r = catch_quiet(|| {
                let v = call(&mut s, &name, args.clone());
                if let Some(res) = v.get("result") {
                    assert!(res["content"].is_array(), "{name}: result has no content array: {v}");
                }
                check_document(&document(&mut s))
            });
            match r {
                Err(p) => failures.push(format!("PANIC {name} {args}: {p}")),
                Ok(Err(e)) => failures.push(format!("{name} {args}: {e}")),
                Ok(Ok(())) => {}
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// Junk below a root: names, `.`, `..` (at most four, which stay inside the test's folder), a
/// device name, a drive, either separator.
fn junk_tail() -> impl Strategy<Value = String> {
    let seg =
        prop::sample::select(vec!["..", ".", "a", "b.svg", "x.png", "d.vectorcraft", "CON", "nul.txt", "", "c:", "~", "%2e%2e", "ü", "a b", "x."]);
    (prop::collection::vec(seg, 1..=4), prop::sample::select(vec!["/", "\\"])).prop_map(|(segs, sep)| segs.join(sep))
}

/// Every file below `dir`.
fn files_below(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(files_below(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn clipping_resource_matches_local_state_after_offset_and_new_art() {
    use vectorcraft_testkit::strategies::Op;
    let ops = [
        Op::Rect(0.0, 0.0, 97.34728259463317, 16.989273513832785),
        Op::Offset(0.0),
        Op::Rect(0.0, 0.0, 1.0, 1.0),
        Op::Batch(vec![Op::SelectSet(vec![3, 7])]),
        Op::Clip,
        Op::Rect(0.0, 0.0, 1.0, 92.37248073003221),
    ];
    let mut srv = server();
    let mut local = vectorcraft_engine::Session::new();
    let remote = document(&mut srv);
    vectorcraft_testkit::fixtures::exec(&mut local, "file.new", json!({"width":612,"height":792,"created":remote.metadata.created}));
    for op in ops {
        let (id, params) = op.command(&local);
        let ok = local.execute(&id, &params).is_ok();
        let reply = call(&mut srv, "run_command", json!({"command":id,"params":params}));
        assert_eq!(ok, reply["result"]["isError"] != json!(true));
    }
    let (remote, local) = (doc_json(&document(&mut srv)), doc_json(&local_document(&local)));
    assert!(
        vectorcraft_testkit::invariants::json_approx_eq(&remote, &local, 1e-12),
        "{}",
        vectorcraft_testkit::invariants::first_diff(&local, &remote, "$")
    );
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// Confined to one folder (#832), the server takes fuzzed paths, unlike the junk test above:
    /// every reply is well formed, and whatever it writes lands inside the root.
    #[test]
    fn a_confined_server_writes_only_inside_its_root(
        tail in junk_tail(),
        tool in prop::sample::select(vec!["open_file", "save_file", "export", "screenshot"]),
    ) {
        let base = TempFolder::new("mcp-confined");
        let root = base.join("a/b/c/root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(base.join("outside")).unwrap();
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[root.as_path()], &[root.as_path()]).unwrap();
        let mut s = Server::new(Box::new(Headless::with_document().with_automation_roots(roots)));
        let path = format!("{}{}{tail}", root.display(), std::path::MAIN_SEPARATOR);
        let r = catch_quiet(|| call(&mut s, tool, json!({"path": path})));
        prop_assert!(r.is_ok(), "{tool} {path}: panicked");
        let real_root = std::fs::canonicalize(&root).unwrap();
        for f in files_below(&base) {
            let inside = std::fs::canonicalize(&f).map_or_else(|_| f.starts_with(&root), |real| real.starts_with(&real_root));
            prop_assert!(inside, "{tool} {path} wrote {}", f.display());
        }
    }
}

#[test]
fn framing_never_panics_on_malformed_messages() {
    let mut s = server();
    for line in [
        "",
        "null",
        "[]",
        "[1,2,3]",
        "{}",
        "{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"ping\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":5}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"nope\"}}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"run_command\",\"arguments\":[]}}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"resources/read\",\"params\":{\"uri\":\"nope://x\"}}",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"1900-01-01\"}}",
        "\u{0}\u{1}",
        "{\"jsonrpc\":\"2.0\",\"id\":1e400,\"method\":\"ping\"}",
    ] {
        let r = catch_quiet(|| s.handle_line(line));
        assert!(r.is_ok(), "panic on {line:?}");
        if let Ok(Some(reply)) = r {
            let v: Value = serde_json::from_str(&reply).unwrap_or_else(|e| panic!("{line:?} → invalid JSON reply {reply}: {e}"));
            assert!(v.is_object() || v.is_array());
        }
    }
    // Still alive afterwards.
    rpc(&mut s, 7, "ping", json!({}));
}

/// One line of [`limits_and_envelopes_answer_each_line_once`]: `(the line, what must answer it)`.
/// The limits are written out here (64 messages, 256 steps, 16 MiB): they are the protocol that
/// `docs/mcp.md` promises, so changing one must fail a test.
fn limit_line(kind: u8, n: usize, id: u64) -> (String, Value) {
    let ping = |id: Value| json!({"jsonrpc": "2.0", "id": id, "method": "ping", "params": {}});
    match kind {
        0 => (ping(json!(id)).to_string(), json!("result")),
        // No envelope, or another version: refused when it has an id, ignored when it has none.
        1 => (json!({"id": id, "method": "ping"}).to_string(), json!(-32600)),
        2 => (json!({"jsonrpc": "1.0", "id": id, "method": "tools/call", "params": {"name": "undo", "arguments": {}}}).to_string(), json!(-32600)),
        3 => (json!({"method": "notifications/initialized"}).to_string(), Value::Null),
        // A batch answers each message, or is refused whole past 64.
        4 => {
            let n = 1 + n % 80;
            (Value::Array((0..n).map(|i| ping(json!(i))).collect()).to_string(), if n > 64 { json!(-32600) } else { json!(n) })
        }
        // command_batch refuses more than 256 steps before running any.
        5 => {
            let n = 250 + n % 12;
            let steps: Vec<Value> = (0..n).map(|_| json!({"id": "select.all"})).collect();
            let call =
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "command_batch", "arguments": {"steps": steps}}});
            (call.to_string(), json!(if n > 256 { "tool error" } else { "result" }))
        }
        // A line past 16 MiB is answered and skipped.
        _ => ("x".repeat(16 * 1024 * 1024 + 1 + n), json!(-32600)),
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// The limits and the envelope check (#1727, #1728), from the outside: whatever mix of lines
    /// arrives, each is answered once (never, for a notification), the server goes on serving
    /// after every refusal, and no refused line edits the document or initializes the server.
    #[test]
    fn limits_and_envelopes_answer_each_line_once(kinds in prop::collection::vec((0u8..6, 0usize..400), 1..12), overlong_at in prop::option::of(0usize..12)) {
        let mut lines: Vec<(String, Value)> = kinds.iter().enumerate().map(|(i, &(kind, n))| limit_line(kind, n, i as u64)).collect();
        if let Some(at) = overlong_at {
            lines.insert(at.min(lines.len()), limit_line(6, at, 0));
        }
        let mut s = server();
        let before = doc_json(&document(&mut s));
        let input: String = lines.iter().map(|(l, _)| format!("{l}\n")).collect();
        let mut out = Vec::new();
        s.serve(input.as_bytes(), &mut out).unwrap();
        let replies: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let expected: Vec<&Value> = lines.iter().map(|(_, want)| want).filter(|w| !w.is_null()).collect();
        prop_assert_eq!(replies.len(), expected.len(), "one reply per answered line: {:?}", &expected);
        for (reply, want) in replies.iter().zip(expected) {
            match want {
                Value::String(kind) => {
                    prop_assert_eq!(reply["result"]["isError"].as_bool().unwrap_or(false), kind == "tool error", "{}", reply);
                    prop_assert!(reply.get("error").is_none(), "{}", reply);
                }
                Value::Number(n) if n.as_i64() == Some(-32600) => prop_assert_eq!(&reply["error"]["code"], want, "{}", reply),
                _ => prop_assert_eq!(reply.as_array().map(Vec::len), want.as_u64().map(|n| n as usize), "{}", reply),
            }
        }
        prop_assert!(!s.is_initialized(), "a notification without the envelope initialized the server");
        prop_assert_eq!(doc_json(&document(&mut s)), before, "a refused or read-only line changed the document");
    }
}

#[test]
fn resources_are_json() {
    let mut s = server();
    let uri = doc_uri_json(&mut s);
    let v = rpc(&mut s, 1, "resources/read", json!({"uri": uri}));
    let d: Document = serde_json::from_str(v["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    check_document(&d).unwrap();
    let list = rpc(&mut s, 2, "resources/list", json!({}));
    for r in list["result"]["resources"].as_array().unwrap() {
        let v = rpc(&mut s, 3, "resources/read", json!({"uri": r["uri"]}));
        let content = &v["result"]["contents"][0];
        assert_eq!(content["mimeType"], r["mimeType"], "{}", r["uri"]);
        assert_eq!(content["uri"], r["uri"]);
        let text = content["text"].as_str().unwrap();
        if r["mimeType"] == "application/json" {
            serde_json::from_str::<Value>(text).unwrap();
        } else {
            assert_eq!(r["mimeType"], "text/markdown; charset=utf-8", "{}", r["uri"]);
            assert!(text.starts_with("# ") && text.ends_with('\n'), "{}", r["uri"]);
        }
    }
}

// ---------- prompts, completions, templates, subscriptions ----------

/// Every prompt is well formed and renders whatever it is handed.
#[test]
fn prompts_are_valid_and_render_with_junk_arguments() {
    let mut s = server();
    let listed = rpc(&mut s, 1, "prompts/list", json!({}));
    let prompts = listed["result"]["prompts"].as_array().unwrap();
    assert!(!prompts.is_empty());
    let mut failures = vec![];
    for p in prompts {
        let name = p["name"].as_str().unwrap();
        assert!(p["description"].as_str().unwrap().len() > 20, "{name}");
        let args: Vec<&str> = p["arguments"].as_array().map_or(&[][..], Vec::as_slice).iter().filter_map(|a| a["name"].as_str()).collect();
        // Missing, empty, junk and hostile arguments all either render or fail cleanly.
        let mut cases = vec![json!({}), Value::Null, json!([]), json!("x")];
        for a in &args {
            for v in junk_values() {
                cases.push(json!({ *a: v }));
                cases.push(json!({ *a: { "nested": v.clone() } }));
                cases.push(json!({ *a: [v.clone()] }));
            }
        }
        // Filled with every argument, the prompt must render.
        let full: Value = json!(args.iter().map(|a| (*a, "value")).collect::<std::collections::BTreeMap<_, _>>());
        cases.push(full);
        for arguments in cases {
            let r = catch_quiet(|| rpc(&mut s, 2, "prompts/get", json!({"name": name, "arguments": arguments.clone()})));
            match r {
                Err(p) => failures.push(format!("PANIC {name} {arguments}: {p}")),
                Ok(v) => {
                    assert!(v["result"].is_object() || v["error"]["code"] == -32602, "{name} {arguments}: {v}");
                    // Whatever it returned is valid JSON text in a message.
                    if let Some(messages) = v["result"]["messages"].as_array() {
                        for m in messages {
                            assert!(["user", "assistant"].contains(&m["role"].as_str().unwrap()), "{m}");
                            assert!(m["content"]["text"].is_string(), "{m}");
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// `completion/complete` answers for every prompt argument and never panics on junk.
#[test]
fn completions_are_well_formed_and_survive_junk() {
    let mut s = server();
    let listed = rpc(&mut s, 1, "prompts/list", json!({}));
    let mut cases = vec![];
    for p in listed["result"]["prompts"].as_array().unwrap() {
        let name = p["name"].as_str().unwrap();
        for a in p["arguments"].as_array().map_or(&[][..], Vec::as_slice) {
            let arg = a["name"].as_str().unwrap();
            for value in ["", "a", "svg", "%20", "..", &"x".repeat(300)] {
                cases.push(json!({"ref": {"type": "ref/prompt", "name": name}, "argument": {"name": arg, "value": value}}));
            }
        }
        // An argument the prompt does not have, and a prompt that does not exist.
        cases.push(json!({"ref": {"type": "ref/prompt", "name": name}, "argument": {"name": "nope", "value": ""}}));
        cases.push(json!({"ref": {"type": "ref/prompt", "name": "nope"}, "argument": {"name": "x", "value": ""}}));
    }
    for t in templates(&mut s) {
        for v in ["", "1", "%", "vectorcraft://x"] {
            cases.push(json!({"ref": {"type": "ref/resource", "uri": t["uriTemplate"]}, "argument": {"name": "id", "value": v}}));
        }
    }
    // And malformed references of every shape.
    for junk in [json!({}), json!(null), json!([]), json!("x")] {
        cases.push(junk);
    }
    for junk in junk_values().into_iter().take(12) {
        cases.push(junk);
    }

    let mut failures = vec![];
    for params in cases {
        let r = catch_quiet(|| rpc(&mut s, 2, "completion/complete", params.clone()));
        match r {
            Err(p) => failures.push(format!("PANIC {params}: {p}")),
            Ok(v) => {
                assert!(v.get("error").is_none(), "{params}: {v}");
                let completion = &v["result"]["completion"];
                let values = completion["values"].as_array().unwrap_or_else(|| panic!("{params}: no values"));
                assert!(values.len() <= 100, "{params}: {} values", values.len());
                assert!(values.iter().all(Value::is_string), "{params}: {v}");
                if let Some(total) = completion["total"].as_u64() {
                    assert!(total >= values.len() as u64, "{params}: {v}");
                }
                assert_eq!(completion["hasMore"], total_exceeds(completion), "{params}: {v}");
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// `hasMore` is set exactly when the catalogue held more than we sent.
fn total_exceeds(completion: &Value) -> Value {
    let sent = completion["values"].as_array().map_or(0, Vec::len);
    json!(completion["total"].as_u64().is_some_and(|t| t > sent as u64))
}

fn templates(s: &mut Server) -> Vec<Value> {
    rpc(s, 9, "resources/templates/list", json!({}))["result"]["resourceTemplates"].as_array().unwrap().clone()
}

/// Every template lists with a variable, and reading it answers JSON or a clean error.
#[test]
fn resource_templates_are_addressable() {
    let mut s = server();
    let mut failures = vec![];
    for t in templates(&mut s) {
        let uri = t["uriTemplate"].as_str().unwrap();
        assert!(uri.contains('{') && uri.ends_with('}'), "{t}");
        assert!(t["description"].as_str().unwrap().len() > 20, "{t}");
        assert!(t["mimeType"].is_string(), "{t}");
        // A template with its variable left empty, filled with junk, and with a real value.
        let prefix = uri.split('{').next().unwrap();
        let mut uris = vec![prefix.to_string(), format!("{prefix}{{"), format!("{prefix}%20"), format!("{prefix}-1")];
        let made = call(&mut s, "draw_shape", json!({"shape": "rectangle", "x": 1, "y": 1, "width": 20, "height": 20}));
        if let Some(id) =
            made["result"]["content"][0]["text"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| v["id"].as_i64())
        {
            uris.push(format!("{prefix}{id}"));
        }
        for uri in uris {
            let r = catch_quiet(|| rpc(&mut s, 10, "resources/read", json!({"uri": uri.clone()})));
            match r {
                Err(p) => failures.push(format!("PANIC {uri}: {p}")),
                Ok(v) => {
                    if let Some(text) = v["result"]["contents"][0]["text"].as_str() {
                        serde_json::from_str::<Value>(text).unwrap_or_else(|e| panic!("{uri} is not JSON: {e}"));
                    } else {
                        let code = v["error"]["code"].as_i64().unwrap_or_default();
                        assert!(code == -32602 || code == -32002, "{uri}: {v}");
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Anything a client may send for the prompts, completion, logging and template methods leaves the
/// server answering and the document valid.
#[test]
fn the_new_methods_survive_junk_and_keep_the_document_valid() {
    let mut failures = vec![];
    let mut s = server();
    rpc(&mut s, 1, "tools/call", json!({"name": "draw_shape", "arguments": {"shape": "rectangle", "x": 0, "y": 0, "width": 30, "height": 20}}));
    let before = doc_json(&document(&mut s));

    let mut cases: Vec<(&str, Value)> = vec![];
    for uri in ["vectorcraft://document", "vectorcraft://object/1", "vectorcraft://nope", "", "x://y", "%"] {
        cases.push(("resources/read", json!({"uri": uri})));
        cases.push(("resources/read", json!({})));
        cases.push(("resources/read", json!({"uri": 5})));
    }
    for level in [json!("debug"), json!("emergency"), json!(null), json!("shouty"), json!(5), json!([]), json!({})] {
        cases.push(("logging/setLevel", json!({"level": level})));
    }
    cases.push(("logging/setLevel", json!({})));
    for name in [json!("poster"), json!("nope"), json!(""), json!(5), json!(null), json!([])] {
        cases.push(("prompts/get", json!({"name": name})));
        cases.push(("prompts/get", json!({"name": name, "arguments": []})));
    }
    for ref_ in [
        json!({"type": "ref/prompt", "name": "poster"}),
        json!({"type": "ref/resource", "uri": "vectorcraft://object/{id}"}),
        json!({"type": "ref/other"}),
        json!("x"),
        json!([]),
    ] {
        cases.push(("completion/complete", json!({"ref": ref_, "argument": {"name": "brief", "value": ""}})));
        cases.push(("completion/complete", json!({"ref": ref_})));
    }

    for (method, params) in cases {
        let r = catch_quiet(|| rpc(&mut s, 11, method, params.clone()));
        match r {
            Err(p) => failures.push(format!("PANIC {method} {params}: {p}")),
            Ok(v) => {
                assert!(v.get("result").is_some() != v.get("error").is_some(), "{method} {params}: {v}");
                // Whatever it answered, every notification it queued is a JSON-RPC message.
                for line in s.take_notifications() {
                    let n: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad notification {line}: {e}"));
                    assert_eq!(n["jsonrpc"], "2.0", "{n}");
                    assert_eq!(n["method"], "notifications/message", "{n}");
                    assert!(n["params"]["level"].is_string() && n["params"]["data"].is_string(), "{n}");
                }
                check_document(&document(&mut s)).unwrap_or_else(|e| failures.push(format!("{method} {params}: {e}")));
            }
        }
    }
    // None of these edit the document, so it must be exactly as it was.
    assert_eq!(doc_json(&document(&mut s)), before, "a read-only method changed the document");
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// Every capability the server advertises is one it actually answers.
#[test]
fn advertised_capabilities_all_answer() {
    let mut s = server();
    let caps = rpc(&mut s, 1, "initialize", json!({}))["result"]["capabilities"].clone();
    let checks: Vec<(&str, &str, Value)> = vec![
        ("tools", "tools/list", json!({})),
        ("prompts", "prompts/list", json!({})),
        ("completions", "completion/complete", json!({"ref": {"type": "ref/prompt", "name": "poster"}, "argument": {"name": "brief", "value": ""}})),
        ("logging", "logging/setLevel", json!({"level": null})),
        ("resources", "resources/list", json!({})),
        ("resources", "resources/templates/list", json!({})),
        ("resources", "resources/read", json!({"uri": doc_uri_json(&mut s)})),
    ];
    for (capability, method, params) in checks {
        assert!(caps[capability].is_object(), "{capability} is not advertised: {caps}");
        assert!(rpc(&mut s, 2, method, params).get("error").is_none(), "{method} is advertised but does not answer");
    }
    // And nothing is advertised that the server does not answer.
    assert!(caps["resources"].get("subscribe").is_none(), "subscribe is advertised but not implemented: {caps}");
    assert_eq!(err_code(&mut s, 3, "resources/subscribe", json!({"uri": "vectorcraft://document"})), -32601);
}

/// A capability the server advertises must be one it answers, and one it does not advertise must
/// not be there.
fn err_code(s: &mut Server, id: u64, method: &str, params: Value) -> i64 {
    let v = rpc(s, id, method, params);
    v.get("error").and_then(|e| e["code"].as_i64()).unwrap_or_else(|| panic!("{method} should have failed: {v}"))
}

#[test]
fn undo_redo_tools_restore_documents() {
    let mut s = server();
    let d0 = doc_json(&document(&mut s));
    let v = call(&mut s, "draw_shape", json!({"shape": "rectangle", "x": 10, "y": 10, "width": 50, "height": 40, "fill": "#ff0000"}));
    assert!(v["result"]["isError"] != json!(true), "{v}");
    call(&mut s, "draw_shape", json!({"shape": "star", "cx": 100, "cy": 100, "radius1": 40, "radius2": 20}));
    let d2 = doc_json(&document(&mut s));
    // draw + paint are separate undo steps; undo until the original document is back.
    let mut n = 0;
    while doc_json(&document(&mut s)) != d0 {
        let v = call(&mut s, "undo", json!({}));
        assert!(v["result"]["isError"] != json!(true), "undo failed early: {v}");
        n += 1;
        assert!(n < 20);
    }
    for _ in 0..n {
        call(&mut s, "redo", json!({}));
    }
    assert_eq!(doc_json(&document(&mut s)), d2);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    /// Random engine command sequences through `run_command` keep the document valid and the
    /// server responsive; the result equals running the same commands on a local session.
    #[test]
    fn run_command_sequences_match_local_session(ops in arb_ops(5..40)) {
        let mut srv = server();
        // Match the headless default document, dated as it is (File Info dates come from the clock).
        let d_remote = doc_json(&document(&mut srv));
        let mut local = vectorcraft_engine::Session::new();
        let created = &d_remote["metadata"]["created"];
        vectorcraft_testkit::fixtures::exec(&mut local, "file.new", json!({"width": 612, "height": 792, "created": created}));
        let d_local = doc_json(&local_document(&local));
        prop_assume!(d_remote == d_local);
        for op in &ops {
            let (id, params) = op.command(&local);
            let a = local.execute(&id, &params).is_ok();
            let v = call(&mut srv, "run_command", json!({"command": id, "params": params}));
            let b = v["result"]["isError"] != json!(true);
            prop_assert_eq!(a, b, "`{}` {}: local ok={} mcp ok={} ({})", id, params, a, b, v);
        }
        let got = document(&mut srv);
        check_document(&got).map_err(TestCaseError::fail)?;
        { let (g, l) = (doc_json(&got), doc_json(&local_document(&local))); // 1e-12: JSON text round trips aren't bit-exact (serde_json without float_roundtrip; see
        // crates/format/tests/prop_format.rs::bug_f64_bit_exact_roundtrip).
        prop_assert!(vectorcraft_testkit::invariants::json_approx_eq(&g, &l, 1e-12), "MCP and local sessions diverged: {}", vectorcraft_testkit::invariants::first_diff(&l, &g, "$")); }
    }
}

/// Tools driven directly against a Headless backend never leave an interaction open or corrupt
/// the session, whatever the arguments. (A gesture that stops after `drag` legitimately stays open
/// so an agent can continue it in the next call; that case is not listed.)
#[test]
fn tools_never_leave_interactions_open() {
    use vectorcraft_mcp::call_tool;
    use vectorcraft_testkit::invariants::check_session;
    let cases = [
        ("pointer_gesture", json!({"tool": "rectangle", "events": [{"kind": "down", "x": 10, "y": 10}, {"kind": "bogus", "x": 50, "y": 50}]})),
        ("pointer_gesture", json!({"tool": "pen", "events": [{"kind": "down", "x": 10, "y": 10}, {"kind": "drag", "x": "a", "y": 50}]})),
        (
            "pointer_gesture",
            json!({"tool": "selection", "events": [{"kind": "down", "x": 1e308, "y": -1e308}, {"kind": "drag", "x": 1e308, "y": 0}, {"kind": "up", "x": 0, "y": 0}]}),
        ),
        ("pointer_gesture", json!({"tool": "ellipse", "events": [{"kind": "up", "x": 0, "y": 0}]})),
        ("press_key", json!({"key": "Escape"})),
        (
            "run_command",
            json!({"command": "command.batch", "params": {"commands": [{"command": "shape.rectangle", "params": {"x": 0, "y": 0, "width": 5, "height": 5}}, {"command": "nope"}]}}),
        ),
    ];
    let mut failures = vec![];
    for (name, args) in cases {
        let mut h = Headless::with_document();
        let r = catch_quiet(|| call_tool(&mut h, name, &args));
        if r.is_err() {
            failures.push(format!("PANIC {name} {args}"));
            continue;
        }
        // A finished gesture sequence must not leave a drag half-applied.
        if h.session.in_interaction() {
            failures.push(format!("{name} {args}: interaction left open"));
        }
        if let Err(e) = check_session(&h.session) {
            failures.push(format!("{name} {args}: {e}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Requests mixed with `notifications/cancelled` (for ids that are queued, running, finished,
    /// unknown or junk) read from one stream: the server ends, every request nobody cancelled is
    /// answered exactly once, a cancelled one at most once, nothing is answered that wasn't asked,
    /// replies keep the order of the requests, and the document stays valid.
    #[test]
    fn cancellation_never_loses_or_duplicates_an_answer(
        steps in prop::collection::vec((0u8..6, 0u64..10), 1..40),
    ) {
        let mut input = String::new();
        let mut asked: Vec<u64> = vec![];
        let mut cancelled: Vec<u64> = vec![];
        for (i, &(kind, n)) in steps.iter().enumerate() {
            let id = i as u64 + 1;
            let line = match kind {
                0 => json!({"jsonrpc": "2.0", "id": id, "method": "ping"}),
                1 => json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"}),
                2 => json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "draw_shape", "arguments": {"shape": "rectangle", "x": 1, "y": 2, "width": 30, "height": 20}}}),
                3 => json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "command_run", "arguments": {"id": "select.all"}}, "_meta": {"progressToken": id}}),
                // A cancel for an id that may be queued, finished or never asked.
                4 => {
                    let target = n.min(id.saturating_sub(1)).max(1);
                    cancelled.push(target);
                    input.push_str(&format!("{}\n", json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": target}})));
                    continue;
                }
                // Junk cancels never take anything with them.
                _ => {
                    let junk = [json!(null), json!([1]), json!({"a": 1}), json!("nope"), json!(1.5), json!(-1)];
                    input.push_str(&format!("{}\n", json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": junk[n as usize % junk.len()]}})));
                    continue;
                }
            };
            asked.push(id);
            input.push_str(&format!("{line}\n"));
        }
        let mut s = server();
        let mut out = Vec::new();
        s.serve(input.as_bytes(), &mut out).unwrap();
        let ids: Vec<u64> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v.get("method").is_none())
            .map(|v| v["id"].as_u64().unwrap())
            .collect();
        // test-lint: allow all-unguarded steps of cancels alone ask for no answer, and one answer is in order
        prop_assert!(ids.windows(2).all(|w| w[0] < w[1]), "answered once each, in request order: {:?}", ids);
        for id in &asked {
            if !cancelled.contains(id) {
                prop_assert!(ids.contains(id), "request {} was never answered: {:?}", id, ids);
            }
        }
        for id in &ids {
            prop_assert!(asked.contains(id), "answer to a request nobody made: {}", id);
        }
        check_document(&document(&mut s)).unwrap();
    }
}
