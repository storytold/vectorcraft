//! `script.run` and `script.stop`: one transaction per run, the rollback after a throw, a limit, a
//! stop or a panic, the mutation lease between slices, ids, growth and what a run reports.

use std::cell::Cell;

use serde_json::{Value, json};

use crate::script::{PANIC_IN_SLICE, TEST_GROWTH, TEST_GROWTH_BYTES, TEST_RESULT_BYTES};
use crate::*;

fn rect(x: i64) -> Value {
    json!({"x": x, "y": 0, "width": 10, "height": 10})
}

/// Two open documents, each with one rectangle, the second one active.
fn two_docs() -> Session {
    let mut s = Session::new();
    for x in [0, 50] {
        s.execute("file.new", &json!({})).unwrap();
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    s
}

/// What a rollback has to put back.
fn state(s: &Session) -> Value {
    let docs: Vec<Value> = s
        .documents()
        .iter()
        .map(|d| {
            json!({
                "uid": d.uid,
                "art": format!("{:?}", d.doc.layers),
                "selection": d.selection.objects.iter().map(|i| i.0).collect::<Vec<_>>(),
                "undo": d.history.undo.iter().map(|e| e.label.clone()).collect::<Vec<_>>(),
                "redo": d.history.redo.len(),
                "path": d.path,
                "dirty": d.is_dirty(),
            })
        })
        .collect();
    json!({"docs": docs, "active": s.active().map(|d| d.uid), "journal": s.journal.len(), "paint": format!("{:?}", s.paint)})
}

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

fn objects(s: &Session, doc: usize) -> usize {
    s.documents()[doc].doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

/// A framed run of `source`, one slice in.
fn paused(s: &mut Session, source: &str) {
    s.script_frames = true;
    assert_eq!(run(s, source).unwrap()["running"], true);
    assert!(s.script_pump().is_none());
    assert!(s.script_running());
}

fn two_rect_script() -> String {
    "vc.run('shape.rectangle', {x:100,y:0,width:5,height:5});\
     vc.run('shape.rectangle', {x:110,y:0,width:5,height:5});\
     vc.run('document.activate', {index:0});\
     vc.run('shape.rectangle', {x:120,y:0,width:5,height:5});\
     vc.run('document.activate', {index:1});"
        .to_string()
}

#[test]
fn a_run_is_one_undo_step_in_each_document_it_changed() {
    let mut s = two_docs();
    let before = state(&s);
    let r = run(&mut s, &two_rect_script()).unwrap();
    assert_eq!(r["ok"], true);
    assert_eq!((objects(&s, 0), objects(&s, 1)), (2, 3));
    assert_eq!(s.documents()[0].history.undo.last().unwrap().label, "Run Script");
    assert_eq!(s.documents()[1].history.undo.last().unwrap().label, "Run Script");
    assert_eq!(s.documents()[1].history.undo.len(), before["docs"][1]["undo"].as_array().unwrap().len() + 1);
    let after = format!("{:?}", s.documents()[1].doc.layers);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s, 1), 1);
    assert_eq!(format!("{:?}", s.documents()[1].doc.layers), before["docs"][1]["art"].as_str().unwrap());
    assert_eq!(s.documents()[1].selection.objects.len(), before["docs"][1]["selection"].as_array().unwrap().len());
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(format!("{:?}", s.documents()[1].doc.layers), after);
}

#[test]
fn a_run_that_changes_nothing_leaves_no_step_no_mark_and_no_journal_entry() {
    let dir = fresh_folder("noop");
    for source in ["", "var a = 1 + 2;", "vc.log(vc.document); vc.commands.length;"] {
        let mut s = two_docs();
        s.execute("document.save", &json!({"path": dir.join("noop.svg").to_string_lossy()})).unwrap();
        let before = state(&s);
        let revisions = |s: &Session| s.documents().iter().map(|d| d.revision).collect::<Vec<_>>();
        let revisions_before = revisions(&s);
        let r = run(&mut s, source).unwrap();
        assert_eq!(r["changed"], json!([]), "{source}");
        assert_eq!(state(&s), before, "{source}");
        assert_eq!(revisions(&s), revisions_before, "{source}");
    }
}

#[test]
fn a_caught_command_failure_leaves_nothing_behind_and_the_script_goes_on() {
    let mut s = two_docs();
    let source = "var m = '';\
        try { vc.run('command.batch', {commands: [\
            {command:'shape.rectangle', params:{x:1,y:1,width:1,height:1}},\
            {command:'no.such', params:{}}]}); } catch (e) { m = e.message; }\
        try { vc.run('shape.rectangle', {x:'bad'}); } catch (e) { m += '|' + e.name; }\
        vc.log(m); vc.run('shape.rectangle', {x:200,y:0,width:5,height:5});";
    let r = run(&mut s, source).unwrap();
    assert_eq!(objects(&s, 1), 2, "{r}");
    assert!(r["log"][0].as_str().unwrap().contains("|Error"), "{r}");
}

#[test]
fn a_failure_puts_back_every_document_and_the_session() {
    enum How {
        Throw,
        Fuel,
        Stop,
        Panic,
    }
    for how in [How::Throw, How::Fuel, How::Stop, How::Panic] {
        let mut s = two_docs();
        let before = state(&s);
        let edits = two_rect_script();
        let r = match how {
            How::Throw => run(&mut s, &format!("{edits} throw new Error('boom');")),
            How::Fuel => s.execute("script.run", &json!({"source": format!("{edits} while (true) {{}}"), "maxFuel": 2_000_000})),
            How::Stop => {
                paused(&mut s, &format!("{edits} while (true) {{}}"));
                assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
                assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
                s.script_pump().unwrap()
            }
            How::Panic => {
                paused(&mut s, &format!("{edits} while (true) {{}}"));
                PANIC_IN_SLICE.with(|p| p.set(true));
                let r = s.script_pump().unwrap();
                PANIC_IN_SLICE.with(|p| p.set(false));
                r
            }
        };
        assert!(r.is_err());
        assert_eq!(state(&s), before);
        assert!(!s.script_running());
        s.script_frames = false;
        assert_eq!(run(&mut s, "1").unwrap()["ok"], true, "a later run starts");
    }
}

#[test]
fn a_stop_with_no_run_reports_it() {
    assert_eq!(Session::new().execute("script.stop", &json!({})).unwrap()["stopped"], false);
}

#[test]
fn an_error_names_the_script_its_place_and_kind() {
    let mut s = two_docs();
    let e = run(&mut s, "var a;\n  throw new TypeError('no');").unwrap_err().to_string();
    assert_eq!(e, "t.js: line 2, column 3: TypeError: no (thrown)");
    let e = run(&mut s, "var = 1;").unwrap_err().to_string();
    assert!(e.starts_with("t.js: line 1,") && e.ends_with("(syntax)"), "{e}");
    assert!(run(&mut s, "new BridgeTalk();").unwrap_err().to_string().contains("`vc`"));
    // The application's members need no `app.`, so naming one alone is not an error.
    assert_eq!(run(&mut s, "activeDocument;").unwrap()["ok"], true);
    assert!(run(&mut s, "#targetengine 9x\n1").unwrap_err().to_string().contains("#targetengine needs a name of letters, digits and _"));
    assert_eq!(s.script_report().unwrap()["line"], 1);
}

/// A failed run's report keeps its message and kind and says where the message came from: text the
/// script supplied, or one of the app's own errors. The status text and the console line read the
/// same either way, and only the app's own errors get advice about other applications' objects.
#[test]
fn failed_script_report_keeps_message_and_adds_origin() {
    let mut s = two_docs();
    for (source, kind, message, origin) in [
        ("throw new Error('invalid array length');", "thrown", "Error: invalid array length", "script"),
        ("throw new RangeError('invalid array length');", "thrown", "RangeError: invalid array length", "script"),
        ("throw 'invalid array length';", "thrown", "invalid array length", "script"),
        // Names the app's own reference errors give a hint for: a script's own text keeps none.
        ("throw 'ReferenceError: BridgeTalk is not defined';", "thrown", "ReferenceError: BridgeTalk is not defined", "script"),
        ("throw new ReferenceError('BridgeTalk is not defined');", "thrown", "ReferenceError: BridgeTalk is not defined", "script"),
        ("throw 'ReferenceError: Window is not defined';", "thrown", "ReferenceError: Window is not defined", "script"),
        ("throw new ReferenceError('Window is not defined');", "thrown", "ReferenceError: Window is not defined", "script"),
        ("throw 'ReferenceError: activeDocument is not defined';", "thrown", "ReferenceError: activeDocument is not defined", "script"),
        ("throw new ReferenceError('activeDocument is not defined');", "thrown", "ReferenceError: activeDocument is not defined", "script"),
        ("try { new Array(-1); } catch (e) { throw new Error(e.message); }", "thrown", "Error: invalid array length", "script"),
        ("new Array(-1);", "thrown", "RangeError: invalid array length", "built-in"),
        ("try { new Array(-1); } catch (e) { throw e; }", "thrown", "RangeError: invalid array length", "built-in"),
        ("vc.run();", "thrown", "TypeError: vc.run: give a command id, as a string", "built-in"),
    ] {
        let e = run(&mut s, source).unwrap_err().to_string();
        let report = s.script_report().unwrap().clone();
        assert_eq!(
            (report["kind"].as_str(), report["message"].as_str(), report["messageOrigin"].as_str()),
            (Some(kind), Some(message), Some(origin)),
            "{source}"
        );
        let (line, column) = (&report["line"], &report["column"]);
        let before = format!("t.js: line {line}, column {column}: ");
        assert_eq!(e, format!("{before}{message} ({kind})"), "{source}");
        assert_eq!(s.script_failure_text().as_deref(), Some(e.as_str()));
        let authored = s.script_authored_failure();
        assert_eq!(authored, (origin == "script").then(|| (before.clone(), message, format!(" ({kind})"))), "{source}");
        let console = s.execute("script.console", &json!({})).unwrap();
        let error = console["lines"].as_array().unwrap().iter().rev().find(|l| l["kind"] == "error").map(|l| l["text"].clone());
        assert_eq!(error, Some(json!(format!("t.js:{line}:{column}: {message}"))), "{source}");
    }
    // The app's own reference error names the `vc` object; the same text a script threw does not.
    run(&mut s, "new BridgeTalk();").unwrap_err();
    assert!(s.script_report().unwrap()["message"].as_str().unwrap().contains("`vc`"));
    assert_eq!(s.script_report().unwrap()["messageOrigin"], "built-in");
    // An error in code `eval` compiled keeps where its message came from.
    let e = run(&mut s, "eval(\"throw new Error('invalid array length')\");").unwrap_err().to_string();
    assert_eq!(e, "t.js: Error: invalid array length (thrown)");
    assert_eq!(s.script_authored_failure(), Some(("t.js: ".to_string(), "Error: invalid array length", " (thrown)".to_string())));
    // Syntax errors and limits are the app's own.
    run(&mut s, "var = 1;").unwrap_err();
    assert_eq!((s.script_report().unwrap()["kind"].as_str(), s.script_authored_failure()), (Some("syntax"), None));
    s.execute("script.run", &json!({"source": "while (true) {}", "name": "t.js", "maxFuel": 100_000})).unwrap_err();
    assert_eq!((s.script_report().unwrap()["messageOrigin"].as_str(), s.script_authored_failure()), (Some("built-in"), None));
    // A run that completes has no failure to split.
    run(&mut s, "throw 'x';").unwrap_err();
    run(&mut s, "1").unwrap();
    assert_eq!(s.script_authored_failure(), None);
}

/// An error raised where the run has no place for it, such as in code `eval` compiled, is named
/// with the script and its kind alone, with one colon after the script's name.
#[test]
fn an_error_without_a_place_names_the_script_and_kind() {
    let mut s = two_docs();
    let e = run(&mut s, "eval(\"throw new TypeError('no')\");").unwrap_err().to_string();
    assert_eq!(s.script_report().unwrap()["line"], 0);
    assert_eq!(e, "t.js: TypeError: no (thrown)");
}

#[test]
fn a_batch_omits_nested_undefined_command_parameters() {
    let mut s = two_docs();
    let before = state(&s);
    let source = "vc.run('command.batch', {commands: [{command: 'object.move', params: {dx: 5, copy: undefined}}]});";
    assert_eq!(run(&mut s, source).unwrap()["ok"], true);
    assert_ne!(state(&s)["docs"][1]["art"], before["docs"][1]["art"], "the selected object moved");
    assert_eq!(objects(&s, 1), 1, "the omitted copy switch does not duplicate it");
}

#[test]
fn an_undefined_command_parameter_takes_its_default() {
    let mut s = two_docs();
    let before = state(&s);
    run(&mut s, "vc.run('object.move', {dx: 5, copy: undefined});").unwrap();
    assert_ne!(state(&s)["docs"][1]["art"], before["docs"][1]["art"], "the selected object moved");
    assert_eq!(objects(&s, 1), 1, "the omitted copy switch does not duplicate it");
}

#[test]
fn a_batch_refuses_nested_explicit_null_command_parameters() {
    let mut s = two_docs();
    let before = state(&s);
    let source = "vc.run('command.batch', {commands: [{command: 'object.move', params: {dx: 5, copy: null}}]});";
    let error = run(&mut s, source).unwrap_err().to_string();
    assert!(error.contains("`copy` must be true or false"), "{error}");
    assert_eq!(state(&s), before, "the refused batch changes nothing");
}

#[test]
fn bad_parameters_are_refused_before_anything_runs() {
    let mut s = two_docs();
    let before = state(&s);
    let mut deep = json!(1);
    for _ in 0..100 {
        deep = json!([deep]);
    }
    for p in [
        json!({}),
        json!({"source": "1", "args": {"a": deep}}),
        json!({"path": "a", "source": "b"}),
        json!({"path": ""}),
        json!({"path": 1}),
        json!({"source": "1", "nope": 1}),
        json!({"source": "1", "args": []}),
        json!({"source": "1", "args": {"a": "x".repeat(1 << 20)}}),
        json!({"source": "1", "answers": {"a": 1}}),
        json!({"source": "1", "answers": 1}),
        json!({"source": "1", "maxFuel": 0}),
        json!({"source": "1", "maxFuel": -1}),
        json!({"source": "1", "maxFuel": 1.5}),
        json!({"source": "1", "maxFuel": "9"}),
        json!({"source": "1", "maxFuel": 100_000_000_001u64}),
    ] {
        assert!(matches!(s.execute("script.run", &p), Err(EngineError::BadParams { .. })), "{p}");
    }
    assert_eq!(state(&s), before);
}

#[test]
fn files_are_checked_before_they_are_read() {
    let dir = fresh_folder("checked");
    let write = |name: &str, bytes: &[u8]| {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let ok = write("Bézier (1) & co.js", b"\xef\xbb\xbfvc.log(1);\r\nvc.log(2);\r\n");
    let r = s.execute("script.run", &path(&ok)).unwrap();
    assert_eq!((r["log"].clone(), r["name"].as_str()), (json!([1, 2]), Some("Bézier (1) & co.js")));
    let invalid = write("a.js", b"var a = '\xff';");
    assert!(s.execute("script.run", &path(&invalid)).unwrap_err().to_string().contains("UTF-8"));
    let huge = write("huge.js", &vec![b' '; script::MAX_SOURCE_BYTES + 1]);
    assert!(s.execute("script.run", &path(&huge)).unwrap_err().to_string().contains("too large"));
    let compiled = write("b.jsxbin", b"@JSXBIN@ES@2.0@");
    assert!(s.execute("script.run", &path(&compiled)).unwrap_err().to_string().contains("compiled"));
    let renamed = write("c.js", b"@JSXBIN@ES@2.0@");
    assert!(s.execute("script.run", &path(&renamed)).unwrap_err().to_string().contains("compiled"));
    assert!(s.execute("script.run", &path(&dir.to_string_lossy())).is_err());
    let huge_source = " ".repeat(script::MAX_SOURCE_BYTES + 1);
    assert!(run(&mut s, &huge_source).unwrap_err().to_string().contains("too large"));
    let other = write("notes.txt", b"vc.log(1);");
    assert!(matches!(s.execute("script.run", &path(&other)), Err(EngineError::BadParams { .. })), "a text file that is not a script");
    let upper = write("UP.JSX", b"vc.log(3);");
    assert_eq!(s.execute("script.run", &path(&upper)).unwrap()["log"], json!([3]));
    std::fs::create_dir_all(dir.join("folder.js")).unwrap();
    assert!(s.execute("script.run", &path(&dir.join("folder.js").to_string_lossy())).is_err());
}

/// `$.evalFile` also tries a path in a `File`'s URI notation, as `File.parent` gives
/// it: on Windows `/c/…` as the drive path `C:/…`, and on every platform with its escapes decoded,
/// after the path as written misses. Relative, share, device and `..` forms are not tried.
#[test]
fn include_paths_in_uri_notation_name_a_windows_drive() {
    use crate::script::include::uri_forms;
    assert_eq!(uri_forms("/c/Users/Test/more.jsx", true), ["C:/Users/Test/more.jsx"]);
    assert_eq!(uri_forms("/d", true), ["D:/"]);
    assert_eq!(uri_forms("/c/My%20Scripts/more.jsx", true), ["C:/My Scripts/more.jsx", "C:/My%20Scripts/more.jsx"]);
    assert_eq!(uri_forms("/home/My%20Scripts/more.jsx", false), ["/home/My Scripts/more.jsx"]);
    assert!(uri_forms("/c/Users/Test/more.jsx", false).is_empty());
    for kept in
        ["//host/share/more.jsx", "//?/c/more.jsx", "/c/x/../more.jsx", "/Users/more.jsx", "more.jsx", "my%20file.jsx", "C:/more.jsx", "/1/more.jsx"]
    {
        assert!(uri_forms(kept, true).is_empty(), "{kept}: {:?}", uri_forms(kept, true));
    }
    assert_eq!(uri_forms("/c/%2E%2E/more.jsx", true), ["C:/%2E%2E/more.jsx"], "an escaped `..` is not decoded into a parent name");
    // From a folder whose name has a space, `File.parent` gives `%20`, and the sibling is read.
    let dir = fresh_folder("uri forms");
    std::fs::write(dir.join("more.jsx"), "'more';").unwrap();
    let main = dir.join("main.jsx");
    std::fs::write(&main, "vc.log(File($.fileName).parent + '');\nvc.log($.evalFile(File($.fileName).parent + '/more.jsx'));\n").unwrap();
    let r = two_docs().execute("script.run", &json!({"path": main.to_string_lossy()})).unwrap();
    assert!(r["log"][0].as_str().is_some_and(|p| p.contains("uri%20forms")), "{r}");
    assert_eq!(r["log"][1], "more", "{r}");
    // A file whose name holds `%20` as written is read before the decoded name.
    std::fs::write(dir.join("part%20one.jsx"), "'literal';").unwrap();
    std::fs::write(dir.join("part one.jsx"), "'decoded';").unwrap();
    let literal = dir.join("part%20one.jsx").to_string_lossy().replace('\\', "/");
    std::fs::write(&main, format!("vc.log($.evalFile({literal:?}));\n")).unwrap();
    let r = two_docs().execute("script.run", &json!({"path": main.to_string_lossy()})).unwrap();
    assert_eq!(r["log"], json!(["literal"]), "{r}");
}

#[test]
fn a_js_script_reads_ecmascript_2015_and_a_jsx_script_does_not() {
    let dir = fresh_folder("es2015");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    write("lib.jsxinc", "const k = 2;\nvar twice = n => n * k;\n");
    write("more.jsx", "let m = `m${k}`;\nm;\n");
    let modern = "#include \"lib.jsxinc\"\nlet x = [1, ...[2]];\nvc.log(`${twice(x[1])}`);\nvc.log(eval('let e = 5; e'));\nvc.log(new Function('a = 6', 'return a')());\nvc.log($.evalFile(File($.fileName).parent + '/more.jsx'));\n";
    let r = s.execute("script.run", &path(&write("modern.js", modern))).unwrap();
    assert_eq!(r["log"], json!(["4", 5, 6, "m2"]), "{r}");
    let upper = s.execute("script.run", &path(&write("UPPER.JS", "let u = 1; vc.log(u);"))).unwrap();
    assert_eq!(upper["log"], json!([1]), "{upper}");
    for (name, text) in [("legacy.jsx", "let x = 1;"), ("arrow.jsx", "var f = () => 1;"), ("template.jsx", "vc.log(`t`);")] {
        let e = s.execute("script.run", &path(&write(name, text))).unwrap_err().to_string();
        assert!(e.contains("SyntaxError"), "{name}: {e}");
    }
    // Script text given without a file keeps the ExtendScript language.
    assert!(run(&mut s, "const c = 1;").unwrap_err().to_string().contains("SyntaxError"));
    // A named engine reads each run the way that run's script does.
    s.execute("script.run", &path(&write("first.jsx", "#targetengine kept\nvar kept = 1;"))).unwrap();
    let modern = s.execute("script.run", &path(&write("second.js", "#targetengine kept\nlet k2 = kept + 1;\nvc.log(k2);"))).unwrap();
    assert_eq!(modern["log"], json!([2]), "{modern}");
    let legacy = s.execute("script.run", &path(&write("third.jsx", "#targetengine kept\nvc.log(k2);\nconst c = 1;")));
    assert!(legacy.unwrap_err().to_string().contains("SyntaxError"));
    let fourth = "#targetengine kept\nvc.log(k2 + kept);\ntry { eval('let x = 1'); } catch (e) { vc.log(e.name); }";
    let legacy = s.execute("script.run", &path(&write("fourth.jsx", fourth))).unwrap();
    assert_eq!(legacy["log"], json!([3, "SyntaxError"]), "{legacy}");
    // `for`-`of` and destructuring, in a new engine and in one a `.jsx` script made.
    let loops = "var s = 0;\nfor (const [a, { b = 1 }] of [[1, {}], [2, { b: 3 }]]) s += a + b;\nvar { p, q: [r] } = { p: 4, q: [5] };\nvc.log(s);\nvc.log(p + r);\nvc.log(typeof Symbol);";
    let r = s.execute("script.run", &path(&write("loops.js", loops))).unwrap();
    assert_eq!(r["log"], json!([7, 9, "function"]), "{r}");
    let kept = s
        .execute("script.run", &path(&write("fifth.js", "#targetengine kept\nfor (const [i, ...j] of [[kept, 'x', 'y']]) vc.log(i + j.join(''));")))
        .unwrap();
    assert_eq!(kept["log"], json!(["1xy"]), "{kept}");
    let e = s.execute("script.run", &path(&write("pattern.jsx", "var [a] = [1];"))).unwrap_err().to_string();
    assert!(e.contains("SyntaxError"), "{e}");
}

#[test]
fn a_js_script_reads_object_literal_extensions_and_function_names_and_a_jsx_script_does_not() {
    let dir = fresh_folder("es2015-objects");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let modern = "var k = 'b';\nvar a = 1;\nvar o = { a, [k + 1]: 2, m() { return 3; }, f: () => 4 };\n\
                  vc.log(o.a + o.b1 + o.m() + o.f());\nvc.log(o.m.name + ',' + o.f.name + ',' + o.f.bind().name + ',' + Math.max.name);\n";
    let r = s.execute("script.run", &path(&write("objects.js", modern))).unwrap();
    assert_eq!(r["log"], json!([10, "m,f,bound f,max"]), "{r}");
    for (name, text) in [("short.jsx", "var a = 1; var o = { a };"), ("computed.jsx", "var o = { ['b']: 1 };"), ("method.jsx", "var o = { m() {} };")]
    {
        let e = s.execute("script.run", &path(&write(name, text))).unwrap_err().to_string();
        assert!(e.contains("SyntaxError"), "{name}: {e}");
    }
    let legacy = s.execute("script.run", &path(&write("names.jsx", "var f = function () {};\nvc.log(f.hasOwnProperty('name'));"))).unwrap();
    assert_eq!(legacy["log"], json!([false]), "{legacy}");
    // Script text given without a file keeps the ExtendScript language.
    assert!(run(&mut s, "var a = 1; var o = { a };").unwrap_err().to_string().contains("SyntaxError"));
}

#[test]
fn a_js_script_has_proxy_and_reflect_and_a_jsx_script_does_not() {
    let dir = fresh_folder("proxy");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        json!({"path": p.to_string_lossy()})
    };
    let mut s = two_docs();
    let names = "vc.log(typeof Proxy + ' ' + typeof Reflect);";
    let modern = s.execute("script.run", &write("names.js", names)).unwrap();
    assert_eq!(modern["log"], json!(["function object"]), "{modern}");
    let legacy = s.execute("script.run", &write("names.jsx", names)).unwrap();
    assert_eq!(legacy["log"], json!(["undefined undefined"]), "{legacy}");
    assert_eq!(run(&mut s, names).unwrap()["log"], json!(["undefined undefined"]));
    // A proxy given to the app is refused by name, and its traps do not run.
    let given = "var ran = false;\nvar p = new Proxy({}, { ownKeys: function () { ran = true; return []; } });\n\
                 try { vc.run('document.list', p); } catch (e) { vc.log(e.name + ': ' + e.message); }\nvc.log(ran);";
    let r = s.execute("script.run", &write("given.js", given)).unwrap();
    let log = r["log"].as_array().unwrap();
    assert!(log[0].as_str().is_some_and(|m| m.starts_with("TypeError") && m.contains("is a proxy")), "{r}");
    assert_eq!(log[1], json!(false), "{r}");
    // An engine that `#targetengine` keeps gets both at its first `.js` run, after a `.jsx` one.
    let kept = format!("#targetengine proxykept\n{names}");
    let first = s.execute("script.run", &write("kept.jsx", &kept)).unwrap();
    assert_eq!(first["log"], json!(["undefined undefined"]), "{first}");
    let second = s.execute("script.run", &write("kept.js", &kept)).unwrap();
    assert_eq!(second["log"], json!(["function object"]), "{second}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_js_script_runs_async_functions_and_a_jsx_script_does_not_read_them() {
    let dir = fresh_folder("es2017");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let src = "async function twice(p) { return 2 * await p; }\nvar half = async x => x / 2;\n\
               twice(Promise.resolve(3)).then(function (v) { vc.log(v); });\n\
               (async function () { try { await Promise.reject(new Error('no')); } catch (e) { vc.log(await half(8) + e.message); } })();\n\
               vc.log('sync');\n";
    let r = s.execute("script.run", &path(&write("async.js", src))).unwrap();
    assert_eq!(r["log"], json!(["sync", 6, "4no"]), "{r}");
    for (name, text) in [("async.jsx", "async function f() {}"), ("arrow.jsx", "var f = async x => x;")] {
        let e = s.execute("script.run", &path(&write(name, text))).unwrap_err().to_string();
        assert!(e.contains("SyntaxError"), "{name}: {e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An async function returns a collection, and `await` gives it, without looking up an object named
/// `then` in it.
#[test]
fn async_functions_return_and_await_collections() {
    let dir = fresh_folder("await-collections");
    let file = dir.join("await.js");
    std::fs::write(
        &file,
        "var d = app.activeDocument;\n\
         var lists = [app.documents, d.pageItems, d.symbolItems, d.placedItems, d.rasterItems, d.textFrames, app.textFonts,\n\
                      d.swatches, d.brushes, d.characterStyles, d.variables, d.dataSets, d.tags];\n\
         async function same(list) { return list; }\n\
         (async function () {\n\
           var n = 0;\n\
           for (var i = 0; i < lists.length; i++) { var got = await same(lists[i]); if (got.typename === lists[i].typename) n++; }\n\
           vc.log(n === lists.length);\n\
         })().then(null, function (e) { vc.log(e.message); });\n",
    )
    .unwrap();
    let mut s = two_docs();
    let r = s.execute("script.run", &json!({"path": file.to_string_lossy()})).unwrap();
    assert_eq!(r["log"], json!([true]), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_js_script_reads_optional_chains_and_coalescing_and_a_jsx_script_does_not() {
    let dir = fresh_folder("es2020");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let modern = "var o = { a: { f: function () { return this.n; }, n: 3 } }, none = null;\n\
                  vc.log(none?.a.b ?? 'none');\nvc.log(o.a?.f());\nvc.log(0 ?? 1);\nvc.log(eval('none?.[0] ?? 2'));\n";
    let r = s.execute("script.run", &path(&write("modern.js", modern))).unwrap();
    assert_eq!(r["log"], json!(["none", 3, 0, 2]), "{r}");
    for (name, text) in [("chain.jsx", "var o; vc.log(o?.a);"), ("coalesce.jsx", "vc.log(null ?? 1);"), ("mixed.js", "vc.log(1 || 2 ?? 3);")] {
        let e = s.execute("script.run", &path(&write(name, text))).unwrap_err().to_string();
        assert!(e.contains("SyntaxError"), "{name}: {e}");
    }
    // Script text given without a file keeps the ExtendScript language.
    assert!(run(&mut s, "vc.log(null ?? 1);").unwrap_err().to_string().contains("SyntaxError"));
}

#[test]
fn a_js_script_runs_generators_and_a_jsx_script_does_not_read_them() {
    let dir = fresh_folder("generators");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let source = "function* ids(n) { for (let i = 0; i < n; i++) yield `id${i}`; }\n\
                  function* all() { yield* ids(2); yield* [vc.document ? 'doc' : 'none']; return 'end'; }\n\
                  const it = all(); let s;\nwhile (!(s = it.next()).done) vc.log(s.value);\nvc.log(s.value);\n";
    let r = s.execute("script.run", &path(&write("gen.js", source))).unwrap();
    assert_eq!(r["log"], json!(["id0", "id1", "doc", "end"]), "{r}");
    let e = s.execute("script.run", &path(&write("gen.jsx", "function* g() {}"))).unwrap_err().to_string();
    assert!(e.contains("SyntaxError"), "{e}");
    // `yield` stays a name in a `.jsx` script.
    let r = s.execute("script.run", &path(&write("name.jsx", "var yield = 4; vc.log(yield);"))).unwrap();
    assert_eq!(r["log"], json!([4]), "{r}");
    // An engine a `.jsx` run made has no generator built-ins for a later `.js` run.
    s.execute("script.run", &path(&write("keep.jsx", "#targetengine genkept\nvar a = 1;"))).unwrap();
    let e = s.execute("script.run", &path(&write("keep.js", "#targetengine genkept\nfunction* g() {}\ng();"))).unwrap_err().to_string();
    assert!(e.contains("TypeError"), "{e}");
}

#[test]
fn every_script_reads_e4x_and_has_the_xml_objects() {
    let dir = fresh_folder("e4x");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    // Script text: literals, selectors, for each and the four constructors.
    let text = "var x = <list><item id=\"a\">1</item><item id=\"b\">2</item></list>;\n\
                vc.log(x.item.length() + ' ' + x.item.(@id == 'b').toString() + ' ' + x..item[0].@id);\n\
                var sum = 0; for each (var i in x.item) sum += Number(i); vc.log(sum);\n\
                vc.log(new XML('<a><b/></a>').b.length() + new XMLList('<c/><c/>').length());\n\
                vc.log(new Namespace('p', 'urn:p').prefix + ' ' + new QName('urn:q', 'n').localName + ' ' + isXMLName('ok'));\n\
                vc.log(typeof setDefaultXMLNamespace + ' ' + (1 < 2));\n";
    let r = run(&mut s, text).unwrap();
    assert_eq!(r["log"], json!(["2 2 a", 3, 3, "p n true", "function true"]), "{r}");
    // A .js file, a file it includes, eval, Function and $.evalFile read XML as well.
    write("lib.jsxinc", "var fromLib = <lib n=\"7\"/>.@n.toString();\n");
    write("more.jsx", "<m>{fromLib}</m>.toString();\n");
    let modern = "#include \"lib.jsxinc\"\nlet tag = <t>{fromLib}</t>;\nvc.log(tag.toString());\n\
                  vc.log(eval('<e>5</e>').toString());\nvc.log(new Function('return <f>6</f>.toString()')());\n\
                  vc.log($.evalFile(File($.fileName).parent + '/more.jsx'));\n";
    let r = s.execute("script.run", &path(&write("modern.js", modern))).unwrap();
    assert_eq!(r["log"], json!(["7", "5", "6", "7"]), "{r}");
    // A named engine first made by a .js run gives a later .jsx run the XML objects too.
    s.execute("script.run", &path(&write("first.js", "#targetengine xmlkept\nlet k = 1;"))).unwrap();
    let later = s.execute("script.run", &path(&write("second.jsx", "#targetengine xmlkept\nvc.log(XML('<k>2</k>').toString());"))).unwrap();
    assert_eq!(later["log"], json!(["2"]), "{later}");
}

#[test]
fn a_js_script_defines_classes_and_a_jsx_script_cannot() {
    let dir = fresh_folder("es2015-classes");
    let write = |name: &str, text: &str| {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    let mut s = two_docs();
    let path = |p: &str| json!({"path": p});
    let modern = "class Shape { constructor(n) { this.n = n; } sides() { return this.n; } }\n\
                  class Square extends Shape { constructor() { super(4); } sides() { return super.sides() * 10; } }\n\
                  vc.log(new Square().sides());\nvc.log(eval('class E {} typeof E'));\n";
    let r = s.execute("script.run", &path(&write("shapes.js", modern))).unwrap();
    assert_eq!(r["log"], json!([40, "function"]), "{r}");
    for (name, text) in [("legacy.jsx", "class A {}"), ("object.jsx", "var o = { m() {} };")] {
        let e = s.execute("script.run", &path(&write(name, text))).unwrap_err().to_string();
        assert!(e.contains("SyntaxError"), "{name}: {e}");
    }
    assert!(run(&mut s, "var C = class {};").unwrap_err().to_string().contains("SyntaxError"));
}

/// A new empty folder for test `name`, removed when dropped, also when the test fails.
fn fresh_folder(name: &str) -> vectorcraft_testkit::TempDir {
    vectorcraft_testkit::TempDir::new(&format!("script-run-{name}"))
}

/// Starts `source` in the app after a folder dialog it opens first, and allows the script the folder
/// `dir` there once.
fn start_allowed(s: &mut Session, dir: &std::path::Path, source: &str) {
    s.script_frames = true;
    assert_eq!(run(s, &format!("Folder.selectDialog('Folder');\n{source}")).unwrap()["running"], true);
    for _ in 0..10_000 {
        if s.script_picker().is_some() {
            let paths = vec![dir.to_string_lossy().into_owned()];
            assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths, always: false }));
            return;
        }
        assert!(s.script_pump().is_none(), "the run waits at its folder dialog");
    }
    panic!("the run did not open its folder dialog");
}

/// Runs `source` in the app as [`start_allowed`] starts it, to its end.
fn run_allowed(s: &mut Session, dir: &std::path::Path, source: &str) -> Result<Value> {
    start_allowed(s, dir, source);
    let r = loop {
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    s.script_frames = false;
    r
}

#[test]
fn a_failed_batch_puts_back_the_session_and_names_a_file_it_wrote() {
    let dir = fresh_folder("batch");
    let path = dir.join("out.svg");
    let p = path.to_string_lossy().into_owned();
    let mut s = two_docs();
    let source = format!(
        "try {{ vc.run('command.batch', {{commands: [\
            {{command: 'view.guides.lock', params: {{locked: true}}}},\
            {{command: 'document.export', params: {{path: {p:?}, format: 'svg'}}}},\
            {{command: 'no.such', params: {{}}}}]}}); }} catch (e) {{ vc.log(e.name); }}"
    );
    let r = run_allowed(&mut s, &dir, &source).unwrap();
    assert_eq!(r["log"], json!(["Error"]), "{r}");
    assert!(!s.guides_locked(), "the failed batch's Lock Guides does not stay");
    assert!(path.exists());
    assert_eq!(r["written"], json!([p]), "{r}");
}

#[test]
fn an_export_that_fails_names_no_file() {
    let dir = fresh_folder("no-folder");
    let path = dir.join("missing").join("out.svg");
    let p = path.to_string_lossy().into_owned();
    let mut s = two_docs();
    let source = format!("try {{ vc.run('document.export', {{path: {p:?}, format: 'svg'}}); }} catch (e) {{ vc.log(e.name); }}");
    let r = run_allowed(&mut s, &dir, &source).unwrap();
    assert_eq!(r["log"], json!(["Error"]), "{r}");
    assert!(!path.exists());
    assert_eq!(r["written"], json!([]), "{r}");
}

/// The commands a script runs read and write only where its `File` and `Folder` objects may (its
/// temporary folder and what a person allowed it, here), and the files of the open documents,
/// also in a run the person started.
#[test]
fn a_scripts_commands_reach_only_its_own_places_and_the_open_documents() {
    let dir = fresh_folder("gate");
    let (inside, outside) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let call = |id: &str, path: &std::path::Path| {
        let p = path.to_string_lossy().into_owned();
        let format = if id == "document.export" { ", format: 'svg'" } else { "" };
        format!(
            "try {{ vc.run('{id}', {{path: {p:?}{format}}}); vc.log('ok'); }} catch (e) {{ vc.log(String(e.message).indexOf('Script file access denied') >= 0 ? 'denied' : e.message); }}\n"
        )
    };
    let mut s = two_docs();
    let r = run(&mut s, &call("document.export", &outside.join("a.svg"))).unwrap();
    assert_eq!(r["log"], json!(["denied"]), "a script given as text writes nowhere: {r}");
    assert!(!outside.join("a.svg").exists());
    let source = format!("{}{}", call("document.export", &inside.join("b.svg")), call("document.export", &outside.join("c.svg")));
    let r = run_allowed(&mut s, &inside, &source).unwrap();
    assert_eq!(r["log"], json!(["ok", "denied"]), "{r}");
    assert!(inside.join("b.svg").exists() && !outside.join("c.svg").exists());
    let r = run(&mut s, "var t = Folder.temp.fsName + '/t.svg'; vc.run('document.export', {path: t, format: 'svg'}); vc.log(new File(t).exists);")
        .unwrap();
    assert_eq!(r["log"], json!([true]), "the run's temporary folder: {r}");
    let own = outside.join("own.svg");
    s.execute("document.save", &json!({"path": own.to_string_lossy()})).unwrap();
    std::fs::copy(&own, outside.join("copy.svg")).unwrap();
    let source = format!(
        "vc.run('shape.rectangle', {{x: 1, y: 1, width: 1, height: 1}});\n{}{}{}{}",
        call("document.save", &own),
        call("document.open", &own),
        call("document.open", &outside.join("copy.svg")),
        call("document.save", &outside.join("other.svg"))
    );
    let r = run(&mut s, &source).unwrap();
    assert_eq!(r["log"], json!(["ok", "ok", "denied", "denied"]), "an open document's own file, and no other: {r}");
    assert!(!outside.join("other.svg").exists());
    let source = format!("{}{}", call("document.open", &own), call("document.open", &outside.join("copy.svg")));
    let r = crate::file_access::unconfined(|| run(&mut s, &source)).unwrap();
    assert_eq!(r["log"], json!(["ok", "denied"]), "a run the person starts reads through the gate as well: {r}");
    std::fs::remove_file(&own).unwrap();
    let r = run(&mut s, &call("document.save", &own)).unwrap();
    assert_eq!(r["log"], json!(["ok"]), "a document's own file that was removed is made again: {r}");
    assert!(own.exists());
}

/// The color at the middle of the PNG at `path`.
fn middle_color(path: &std::path::Path) -> [u8; 3] {
    let img = craft_image_codecs::decode(&std::fs::read(path).unwrap()).unwrap();
    let (w, h) = img.dimensions();
    let rgba = img.to_rgba8();
    let i = ((h / 2 * w + w / 2) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// A script's export of a document open when the run began draws the file its image links to,
/// also outside the script's places. A file the script names itself, a link it points at such a
/// file, writing to the linked file and the links of a document the script opens are refused all
/// the same.
#[test]
fn a_scripts_export_reads_the_files_the_documents_open_before_it_link_to() {
    use crate::tests_links::{BLUE, RED, near, open, place, png, save, session, write};
    let dir = fresh_folder("gate-links");
    let (inside, art) = (dir.join("in"), dir.join("art"));
    std::fs::create_dir_all(&inside).unwrap();
    let p = |f: std::path::PathBuf| f.to_string_lossy().into_owned();
    let (pic, secret, poster, other) =
        (p(art.join("photo.png")), p(art.join("secret.png")), p(art.join("poster.vectorcraft")), p(inside.join("other.vectorcraft")));
    write(&pic, &png(600, 300, RED));
    write(&secret, &png(600, 300, RED));
    let mut s = session();
    place(&mut s, &pic);
    save(&mut s, &poster);
    s.execute("file.close", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    place(&mut s, &secret);
    save(&mut s, &other);
    s.execute("file.close", &json!({})).unwrap();
    // The files change after the saves: each document holds only the red preview of its image.
    write(&pic, &png(600, 300, BLUE));
    write(&secret, &png(600, 300, BLUE));
    open(&mut s, &poster);
    let (first, second) = (inside.join("first.png"), inside.join("second.png"));
    let call = |id: &str, params: String| {
        format!(
            "try {{ var r = vc.run('{id}', {params}); vc.log(r.warnings ? r.warnings.length : 0); }} \
             catch (e) {{ vc.log(String(e.message).indexOf('Script file access denied') >= 0 ? 'denied' : e.message); }}\n"
        )
    };
    let export = |to: &std::path::Path| format!("{{path: {:?}, format: 'png', background: 'white'}}", p(to.to_path_buf()));
    let source = [
        call("document.export", export(&first)),
        call("file.place", format!("{{path: {secret:?}, at: [200, 150]}}")),
        "vc.run('select.all', {});\n".to_string(),
        call("links.relink", format!("{{path: {secret:?}}}")),
        call("document.export", format!("{{path: {pic:?}, format: 'png'}}")),
        call("document.open", format!("{{path: {other:?}}}")),
        call("document.export", export(&second)),
    ]
    .concat();
    let r = run_allowed(&mut s, &inside, &source).unwrap();
    assert_eq!(r["log"], json!([0, "denied", "denied", "denied", 0, 1]), "{r}");
    assert!(near(middle_color(&first), BLUE), "the linked file, not its preview: {:?}", middle_color(&first));
    assert!(near(middle_color(&second), RED), "a document the script opened gets no linked file: {:?}", middle_color(&second));
    assert_eq!(std::fs::read(&pic).unwrap(), png(600, 300, BLUE), "the linked file is not written");
}

/// A script line that runs command `id` with `params` and logs `ok`, or `denied` when the gate
/// refuses a file.
fn tried(id: &str, params: &str) -> String {
    format!(
        "try {{ vc.run('{id}', {params}); vc.log('ok'); }} \
         catch (e) {{ vc.log(String(e.message).indexOf('Script file access denied') >= 0 ? 'denied' : e.message); }}\n"
    )
}

/// A document a script opened from a file that only a link let it read is not written in that run
/// or a later one, and gives a later run no access to its file once no document the person left
/// links to it.
#[test]
fn a_document_a_script_opened_from_a_linked_file_stays_read_only_in_later_runs() {
    use crate::tests_links::{RED, open, place, png, save, session, write};
    let root = fresh_folder("gate-linked-runs");
    let art = root.join("art");
    std::fs::create_dir_all(&art).unwrap();
    let p = |f: std::path::PathBuf| f.to_string_lossy().into_owned();
    let (pic, inner, poster) = (p(art.join("photo.png")), p(art.join("inner.vectorcraft")), p(art.join("poster.vectorcraft")));
    write(&pic, &png(60, 30, RED));
    let mut s = session();
    place(&mut s, &pic);
    save(&mut s, &inner);
    s.execute("file.close", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    place(&mut s, &inner);
    save(&mut s, &poster);
    s.execute("file.close", &json!({})).unwrap();
    open(&mut s, &poster);
    let bytes = std::fs::read(&inner).unwrap();
    let opened = run(&mut s, &[tried("document.open", &format!("{{path: {inner:?}}}")), tried("document.save", "{}")].concat()).unwrap();
    assert_eq!(opened["log"], json!(["ok", "denied"]), "{opened}");
    assert_eq!(s.doc().unwrap().path.as_deref(), Some(inner.as_str()));
    let mut log = vec![];
    let next = run(&mut s, &tried("document.save", "{}")).unwrap();
    log.push(next["log"][0].clone());
    // The person closes the document that links to it.
    let at = s.documents().iter().position(|d| d.path.as_deref() == Some(poster.as_str())).unwrap();
    assert!(s.set_active(at));
    s.execute("file.close", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let later = run(&mut s, &tried("file.place", &format!("{{path: {inner:?}, at: [200, 150]}}"))).unwrap();
    log.push(later["log"][0].clone());
    assert_eq!(log, [json!("denied"), json!("denied")], "a save in the next run, then a read once nothing the person left links to it");
    assert_eq!(std::fs::read(&inner).unwrap(), bytes, "the linked file is as it was");
}

/// A data set value a script gives a document, and a document a script opens, let no later run
/// read the files they name; once the person saves the document, the files its data sets name are
/// read again.
#[test]
fn what_a_script_adds_to_the_documents_lets_no_later_run_read_more() {
    use crate::tests_links::{RED, place, png, session, write};
    let dir = fresh_folder("gate-linked-later");
    let (inside, art) = (dir.join("in"), dir.join("art"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&art).unwrap();
    let p = |f: std::path::PathBuf| f.to_string_lossy().into_owned();
    let (secret, other, mine) = (p(art.join("secret.png")), p(inside.join("other.vectorcraft")), p(inside.join("mine.vectorcraft")));
    write(&secret, &png(60, 30, RED));
    let mut s = session();
    place(&mut s, &secret);
    s.execute("document.save", &json!({"path": other})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let read_secret = tried("file.place", &format!("{{path: {secret:?}, at: [200, 150]}}"));
    let set = format!(
        "vc.run('variable.define', {{name: 'Photo', kind: 'image'}});\nvc.run('dataset.new', {{name: 'X', values: {{Photo: {secret:?}}}}});\n"
    );
    run(&mut s, &set).unwrap();
    let mut log = vec![];
    log.push(run(&mut s, &read_secret).unwrap()["log"][0].clone());
    let own = s.active_index().unwrap();
    let r = run_allowed(&mut s, &inside, &tried("document.open", &format!("{{path: {other:?}}}"))).unwrap();
    assert_eq!(r["log"], json!(["ok"]), "{r}");
    log.push(run(&mut s, &read_secret).unwrap()["log"][0].clone());
    assert_eq!(log, [json!("denied"), json!("denied")], "after a data set value, then after a document a script opened");
    assert!(s.set_active(own));
    s.execute("document.save", &json!({"path": mine})).unwrap();
    let saved = run(&mut s, &read_secret).unwrap();
    assert_eq!(saved["log"], json!(["ok"]), "saved by the person: {saved}");
}

/// A save the person started before a script's command changed the document, and that finishes
/// after it, does not let a later run read the files that change names.
#[test]
fn a_save_started_before_a_scripts_change_lets_no_later_run_read_more() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};
    use crate::tests_links::{RED, png, session, write};
    let dir = fresh_folder("gate-linked-save");
    let p = |f: std::path::PathBuf| f.to_string_lossy().into_owned();
    let (secret, mine) = (p(dir.join("secret.png")), p(dir.join("mine.vectorcraft")));
    write(&secret, &png(60, 30, RED));
    let mut s = session();
    let uid = s.doc().unwrap().uid;
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": mine})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let set = format!(
        "vc.run('variable.define', {{name: 'Photo', kind: 'image'}});\nvc.run('dataset.new', {{name: 'X', values: {{Photo: {secret:?}}}}});\n"
    );
    run(&mut s, &set).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    job.complete(&mut s, uid);
    let r = run(&mut s, &tried("file.place", &format!("{{path: {secret:?}, at: [200, 150]}}"))).unwrap();
    assert_eq!(r["log"], json!(["denied"]), "{r}");
}

/// A command a script runs does not save into the app's own libraries; the same command run
/// outside a script does.
#[test]
fn a_scripts_commands_do_not_save_into_the_apps_libraries() {
    let dir = fresh_folder("gate-library");
    let user = dir.join("user");
    let mut s = two_docs();
    s.swatch_libraries.set_user_dir(Some(user.to_string_lossy().into_owned()));
    let source = "try { vc.run('swatch.library.save', {user: true, name: 'Mine'}); vc.log('ok'); } \
                  catch (e) { vc.log(String(e.message).indexOf('Script file access denied') >= 0 ? 'denied' : e.message); }";
    let r = run(&mut s, source).unwrap();
    assert_eq!(r["log"], json!(["denied"]), "{r}");
    assert!(std::fs::read_dir(&user).map_or(true, |mut d| d.next().is_none()), "nothing is written in the user library folder");
    s.execute("swatch.library.save", &json!({"user": true, "name": "Mine"})).unwrap();
    assert_eq!(std::fs::read_dir(&user).unwrap().count(), 1);
}

#[test]
fn a_failed_run_puts_back_the_choices_its_commands_made() {
    let mut s = two_docs();
    let before = s.global_edit_options.clone();
    let source = "vc.run('select.globalEditOptions', {appearance: !vc.run('select.globalEditOptions', {}).appearance}); throw new Error('x');";
    assert!(run(&mut s, source).is_err());
    assert_eq!(s.global_edit_options, before);
    let source = "try { vc.run('command.batch', {commands: [\
        {command: 'select.globalEditOptions', params: {size: true}},\
        {command: 'no.such', params: {}}]}); } catch (e) {}";
    run(&mut s, source).unwrap();
    assert_eq!(s.global_edit_options, before, "the failed command's choice went back");

    let source = "vc.run('shape.rectangle', {x: 0, y: 0, width: 10, height: 10}); \
        if (vc.run('select.similar', {by: 'opacity'}).by !== 'opacity') throw new Error('not run'); throw new Error('x');";
    assert!(matches!(run(&mut s, source), Err(e) if !format!("{e:?}").contains("not run")));
    assert_eq!(s.select_similar, "all", "the Select Similar Objects attribute went back");

    assert!(!s.caps_lock);
    assert!(run(&mut s, "vc.run('view.capsLock', {on: true}); throw new Error('x');").is_err());
    assert!(!s.caps_lock, "the Caps Lock state went back");
    assert!(!s.caps_lock_set, "the failed run's `view.capsLock` call went back with it");
    run(&mut s, "vc.run('view.capsLock', {on: true});").unwrap();
    assert!(s.caps_lock, "a finished run keeps it");
    assert!(s.caps_lock_set, "a finished run keeps its `view.capsLock` call");
}

#[test]
fn a_failed_run_puts_back_the_preferences_its_commands_changed() {
    let mut s = two_docs();
    let basic = s.prefs.new_art_basic;
    assert!(run(&mut s, &format!("vc.run('appearance.setNewArtBasic', {{on: {}}}); throw new Error('x');", !basic)).is_err());
    assert_eq!(s.prefs.new_art_basic, basic);
}

#[test]
fn a_finished_run_keeps_its_preferences_and_the_ones_the_app_changed_meanwhile() {
    let mut s = two_docs();
    let (basic, increment) = (s.prefs.new_art_basic, s.prefs.keyboard_increment);
    paused(&mut s, &format!("vc.run('appearance.setNewArtBasic', {{on: {}}}); for (var i = 0; i < 2000000; i++) {{}}", !basic));
    assert_eq!(s.prefs.new_art_basic, basic, "between slices the app sees the preferences before the run");
    s.prefs.keyboard_increment = increment + 1.0;
    s.execute("view.capsLock", &json!({"on": true})).unwrap();
    while s.script_pump().is_none() {}
    assert_eq!((s.prefs.new_art_basic, s.prefs.keyboard_increment), (!basic, increment + 1.0));
    assert!(s.caps_lock, "the Caps Lock state the app reported during the run stays");
    assert!(s.caps_lock_set, "the app's `view.capsLock` call during the run stays");
}

#[test]
fn a_script_cannot_load_the_place_cursor() {
    let mut s = two_docs();
    let e = run(&mut s, "vc.run('file.place.queue', {paths: []});").unwrap_err().to_string();
    assert!(e.contains("a script cannot run `file.place.queue`"), "{e}");
    let listed = run(&mut s, "vc.log(vc.commands.some(function (c) { return c.id === 'file.place.queue'; }));").unwrap();
    assert_eq!(listed["log"], json!([false]), "{listed}");
}

#[test]
fn a_command_whose_result_cannot_cross_is_put_back() {
    TEST_RESULT_BYTES.with(|b| b.set(Some(1)));
    let mut s = two_docs();
    let r = run(&mut s, "try { vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); } catch (e) { vc.log(e.name); }");
    TEST_RESULT_BYTES.with(|b| b.set(None));
    let r = r.unwrap();
    assert_eq!(r["log"], json!(["RangeError"]), "{r}");
    assert_eq!(r["changed"], json!([]), "{r}");
    assert_eq!((objects(&s, 0), objects(&s, 1)), (1, 1));
}

#[test]
fn an_abandoned_run_reports_the_files_it_wrote() {
    let dir = fresh_folder("abandon");
    let path = dir.join("out.svg");
    let p = path.to_string_lossy().into_owned();
    let mut s = two_docs();
    start_allowed(&mut s, &dir, &format!("vc.run('document.export', {{path: {p:?}, format: 'svg'}}); while (true) {{}}"));
    assert!(s.script_pump().is_none());
    assert!(path.exists(), "the slice after the dialog exported");
    assert!(s.script_abandon());
    let report = s.script_report().unwrap();
    assert_eq!((report["kind"].as_str(), report["written"].clone()), (Some("stopped"), json!([p])), "{report}");
    assert!(s.script_failure_text().unwrap().contains(&p));
}

#[test]
fn a_run_that_only_closes_a_document_keeps_its_journal_entry() {
    let mut s = two_docs();
    let journal = s.journal.len();
    let r = run(&mut s, "vc.run('file.close', {index: 1});").unwrap();
    assert_eq!(r["changed"], json!([]), "{r}");
    assert_eq!(s.documents().len(), 1);
    assert_eq!(s.journal.len(), journal + 1);
    assert_eq!(s.journal.iter().last().unwrap().0, "file.close");
}

#[test]
fn a_command_that_can_fail_after_copying_has_the_clipboard_put_back() {
    let mut s = two_docs();
    let keep_clipboard = |s: &mut Session, id: &str| {
        let save = script::Savepoint::take(s, id);
        s.clipboard.source_artboard = Some(Default::default());
        save.restore(s);
    };
    keep_clipboard(&mut s, "edit.cut");
    assert_eq!(s.clipboard.source_artboard, None, "put back");
    s.clipboard.source_artboard = Some(Default::default());
    keep_clipboard(&mut s, "shape.rectangle");
    assert!(s.clipboard.source_artboard.is_some(), "only those commands pay for a copy of the clipboard");
}

#[test]
fn a_commands_savepoint_copies_the_same_number_of_undo_steps_however_long_the_runs_history() {
    let copied = |n: usize| {
        let mut s = two_docs();
        crate::history::ENTRY_CLONES.with(|c| c.set(0));
        let r = run(&mut s, &format!("for (var i = 0; i < {n}; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});")).unwrap();
        assert_eq!(r["ok"], true);
        assert_eq!(objects(&s, 1), n + 1);
        crate::history::ENTRY_CLONES.with(Cell::get)
    };
    let (few, many) = (copied(20), copied(200));
    // Each command copies at most its document's newest step, whatever the history holds.
    assert!(many <= 200 + few, "{few} steps copied for 20 commands, {many} for 200");
}

#[test]
fn undo_redo_and_a_long_redo_stack_copy_the_same_number_of_steps_per_command() {
    let copied = |n: usize| {
        let mut s = two_docs();
        crate::history::ENTRY_CLONES.with(|c| c.set(0));
        let source = format!(
            "for (var i = 0; i < {n}; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});\
             for (var i = 0; i < {n}; i++) vc.run('edit.undo');\
             for (var i = 0; i < {n}; i++) vc.run('select.none');\
             for (var i = 0; i < {n}; i++) vc.run('edit.redo');"
        );
        let r = run(&mut s, &source).unwrap();
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(objects(&s, 1), n + 1);
        crate::history::ENTRY_CLONES.with(Cell::get)
    };
    let (few, many) = (copied(20), copied(200));
    // Ten times the commands copy about ten times the steps: each command copies its document's
    // newest undo and redo steps, whatever the stacks hold.
    assert!(many <= 12 * few, "{few} steps copied for 80 commands, {many} for 800");
}

#[test]
fn a_failed_command_gives_back_the_redo_steps_and_an_undo_it_made() {
    let mut s = two_docs();
    for x in 1..=3 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    let before = state(&s);
    let save = script::Savepoint::take(&mut s, "shape.rectangle");
    s.execute("shape.rectangle", &rect(9)).unwrap();
    assert_eq!(s.documents()[1].history.redo.len(), 0);
    assert!(save.restore(&mut s), "the redo steps the new step cleared are put back");
    assert_eq!(state(&s), before);
    let save = script::Savepoint::take(&mut s, "edit.undo");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(save.restore(&mut s));
    assert_eq!(state(&s), before);
    for _ in 0..2 {
        s.execute("edit.redo", &json!({})).unwrap();
    }
    assert_eq!(objects(&s, 1), 4);
}

#[test]
fn a_failed_command_at_the_history_limit_keeps_the_oldest_step() {
    let mut s = two_docs();
    s.docs[1].history.limit = 5;
    let before = state(&s);
    for x in 1..=5 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    let save = script::Savepoint::take(&mut s, "shape.rectangle");
    s.execute("shape.rectangle", &rect(9)).unwrap();
    assert!(save.restore(&mut s), "the step the limit would have let go is put back");
    assert_eq!(objects(&s, 1), 6);
    for _ in 0..5 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(state(&s)["docs"][1]["art"], before["docs"][1]["art"]);
}

#[test]
fn a_snapshot_too_large_to_cross_throws_instead_of_reading_as_no_document() {
    let mut s = two_docs();
    s.docs[1].path = Some("x".repeat(17 << 20));
    let r = run(&mut s, "var m = ''; try { vc.document; m = 'read'; } catch (e) { m = e.name + ': ' + e.message; } vc.log(m);").unwrap();
    let m = r["log"][0].as_str().unwrap();
    assert!(m.starts_with("RangeError: vc.document.") && m.ends_with("is too large for a script"), "{m}");
}

#[test]
fn recovery_copies_made_between_slices_hold_the_art_before_the_run() {
    let store = std::sync::Arc::new(cmd::recovery::MemoryStore::default());
    let mut s = two_docs();
    s.recovery.set_store(store.clone());
    paused(&mut s, &format!("{} while (true) {{}}", two_rect_script()));
    cmd::recovery::save_copies(&mut s).unwrap();
    s.script_abandon();
    drop(s);
    let mut s = Session::new();
    s.recovery.set_store(store);
    let r = s.execute("file.recovery.restore", &json!({})).unwrap();
    assert_eq!(r["restored"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!((objects(&s, 0), objects(&s, 1)), (1, 1), "the copies hold the art from before the run");
}

#[test]
fn values_that_cannot_cross_are_named_and_shared_ones_can() {
    let mut s = two_docs();
    let cases = [
        ("var a = {}; a.a = a; vc.run('shape.rectangle', a);", "RangeError|TypeError"),
        ("var a = {}, c = a; for (var i = 0; i < 100; i++) { c.n = {}; c = c.n; } vc.run('shape.rectangle', a);", "RangeError|TypeError"),
        ("vc.run('shape.rectangle', {x: 1/0});", "RangeError|TypeError"),
        ("vc.run('shape.rectangle', {x: function () {}});", "RangeError|TypeError"),
        ("vc.run('shape.rectangle', 7);", "TypeError"),
        ("vc.run(7);", "TypeError"),
    ];
    for (source, kinds) in cases {
        let e = run(&mut s, source).unwrap_err().to_string();
        assert!(kinds.split('|').any(|k| e.contains(k)), "{source}: {e}");
    }
    let r = run(&mut s, "var p = {w: 5}; vc.log({a: p, b: p}); var l = ''; for (var i = 0; i < 20; i++) l += 'xxxxxxxxxx'; vc.log(l);").unwrap();
    assert_eq!(r["log"][0], json!({"a": {"w": 5}, "b": {"w": 5}}));
    assert_eq!(r["log"][1].as_str().unwrap().len(), 200);
}

#[test]
fn commands_outside_the_documents_are_refused_in_a_batch_too() {
    let mut s = two_docs();
    for source in [
        "vc.run('prefs.set', {key: 'a', value: 1});",
        "vc.run('script.run', {source: '1'});",
        "vc.run('script.stop');",
        "vc.run('edit.undoGroup.begin', {});",
        "vc.run('view.proofColors', {on: true});",
        "vc.run('view.proofSetup', {});",
        "vc.run('view.overprintPreview', {on: true});",
        "vc.run('view.separationsPreview', {});",
        "vc.run('command.batch', {commands: [{command: 'prefs.reset', params: {}}]});",
    ] {
        let e = run(&mut s, source).unwrap_err().to_string();
        assert!(e.contains("cannot run"), "{source}: {e}");
    }
    let r = run(&mut s, "var c = vc.commands; var n = 0; for (var i = 0; i < c.length; i++) if (c[i].id.indexOf('prefs.') === 0) n++; vc.log(n); vc.log(c.length > 100);").unwrap();
    assert_eq!(r["log"], json!([0, true]));
}

#[test]
fn a_script_cannot_clear_the_undo_steps_from_before_its_run() {
    let mut s = two_docs();
    let steps = s.documents()[1].history.undo.len();
    let source = "vc.run('shape.rectangle', {x:9,y:9,width:1,height:1});\
        var m = ''; try { vc.run('edit.clearHistory'); } catch (e) { m = e.message; } vc.log(m);";
    let r = run(&mut s, source).unwrap();
    assert_eq!(r["log"], json!(["a script cannot run `edit.clearHistory`"]), "{r}");
    assert_eq!(s.documents()[1].history.undo.len(), steps + 1);
}

#[test]
fn the_vc_object_reads_the_active_document_and_cannot_be_changed() {
    let mut s = two_docs();
    let r = s
        .execute(
            "script.run",
            &json!({"name": "x", "args": {"n": 2}, "source": "vc.args.n = 9; vc.api.version = 'x'; vc.log(vc.args.n); vc.log(vc.api.version); vc.log(vc.api.has('run')); vc.log(vc.api.has('nope')); vc.log(vc.document.artboards); vc.log(typeof vc.document.path);"}),
        )
        .unwrap();
    assert_eq!(r["log"], json!([2, "1.0", true, false, 1, "object"]));
    let mut empty = Session::new();
    assert_eq!(run(&mut empty, "vc.log(vc.document === null);").unwrap()["log"], json!([true]));
    assert!(run(&mut empty, "vc.run('shape.rectangle', {x:0,y:0,width:1,height:1});").unwrap_err().to_string().contains("Error"));
}

#[test]
fn the_log_is_bounded_and_a_script_can_catch_that() {
    let mut s = two_docs();
    let r = run(
        &mut s,
        "var n = 0; try { while (true) { vc.log(n); n++; } } catch (e) { vc.run('document.inspect', {}); throw new Error(e.name + ' at ' + n); }",
    );
    let e = r.unwrap_err().to_string();
    assert!(e.contains(&format!("RangeError at {}", script::MAX_LOG_LINES)), "{e}");
}

#[test]
fn between_slices_every_change_is_refused_and_readers_see_the_committed_art() {
    let mut s = two_docs();
    let before = state(&s);
    paused(&mut s, &format!("{} while (true) {{}}", two_rect_script()));
    assert_eq!(state(&s), before);
    for (id, p) in [
        ("shape.rectangle", rect(1)),
        ("clipboard.importSvg", json!({})),
        ("clipboard.importImage", json!({})),
        ("clipboard.importText", json!({})),
        ("clipboard.importPdf", json!({})),
        ("clipboard.importEmf", json!({})),
        ("clipboard.importEps", json!({})),
        ("clipboard.importFreeHand", json!({})),
        ("object.repeater.geometry.copy", json!({})),
        ("edit.undo", json!({})),
        ("file.new", json!({})),
        ("file.close", json!({})),
        ("file.revert", json!({})),
        ("file.recovery.restore", json!({})),
        ("action.batch", json!({})),
        ("command.batch", json!({"commands": []})),
        ("effect.apply", json!({})),
        ("script.run", json!({"source": "1"})),
    ] {
        assert!(matches!(s.execute(id, &p), Err(EngineError::Busy)), "{id}");
    }
    assert!(matches!(s.begin_interaction("x"), Err(EngineError::Busy)));
    assert!(matches!(s.edit("x", |_, _| Ok(())), Err(EngineError::Busy)));
    assert!(matches!(s.preview("shape.rectangle", &rect(1)), Err(EngineError::Busy)));
    let press = tools::PointerEvent {
        kind: tools::PointerKind::Down,
        ..serde_json::from_value(json!({"kind": "move", "pos": {"x": 0.0, "y": 0.0}})).unwrap()
    };
    assert!(matches!(s.pointer(&press, ViewInfo::default()), Err(EngineError::Busy)));
    assert!(matches!(s.tool_value_box_edit(tools::value_box::ValueEdit::Clear, ViewInfo::default()), Err(EngineError::Busy)));
    let inspected = s.execute("document.inspect", &json!({})).unwrap();
    assert_eq!(inspected["layers"][0]["children"].as_array().map(Vec::len), Some(1), "{inspected}");
    assert_eq!(state(&s), before, "the refused commands changed nothing");
    s.script_abandon();
    assert_eq!(state(&s), before);
    assert!(s.execute("shape.rectangle", &rect(1)).unwrap()["id"].is_u64());
}

#[test]
fn a_document_closed_or_opened_in_a_run_follows_the_run() {
    let closing = "vc.run('file.close', {index: 0}); vc.run('file.new', {}); vc.run('shape.rectangle', {x:1,y:1,width:1,height:1});";
    let mut s = two_docs();
    let before = state(&s);
    assert!(run(&mut s, &format!("{closing} throw new Error('x');")).is_err());
    assert_eq!(state(&s), before);
    let first = s.documents()[0].uid;
    run(&mut s, closing).unwrap();
    assert_eq!(s.documents().len(), 2);
    assert!(s.documents().iter().all(|d| d.uid != first));
    assert_eq!(s.documents()[1].history.undo.len(), 0, "a document the script made starts with no undo steps");
}

#[test]
fn undo_in_a_run_reaches_only_the_runs_own_steps_and_old_ids_stay_dead() {
    let mut s = two_docs();
    let history = s.documents()[1].history.undo.len();
    let source = "var p = vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}).id;\
        vc.run('edit.undo');\
        var q = vc.run('shape.rectangle', {x:2,y:2,width:1,height:1}).id;\
        var why = '';\
        try { vc.run('edit.clear', {ids: [p]}); } catch (e) { why = e.message; }\
        vc.run('edit.undo');\
        try { vc.run('edit.undo'); why += '|undid a step from before the run'; } catch (e) { why += '|stopped'; }\
        vc.log({same: p === q, why: why});\
        vc.run('shape.rectangle', {x:3,y:3,width:1,height:1});";
    let r = run(&mut s, source).unwrap();
    assert_eq!(r["log"][0]["same"], false, "{r}");
    let why = r["log"][0]["why"].as_str().unwrap();
    assert!(why.ends_with("|stopped") && why.len() > "|stopped".len(), "{why}");
    assert_eq!(objects(&s, 1), 2);
    assert_eq!(s.documents()[1].history.undo.len(), history + 1);
}

#[test]
fn a_string_over_the_crossing_limit_does_not_cross() {
    let limits = vectorcraft_js::DataLimits { bytes: 20, ..vectorcraft_js::DataLimits::default() };
    assert!(script::to_data(&json!("four"), &limits, 0, &mut (0, 0)).is_ok());
    assert_eq!(script::to_data(&json!("fives"), &limits, 0, &mut (0, 0)), Err(String::new()));
}

#[test]
fn a_result_too_large_to_cross_names_its_place() {
    let limits = vectorcraft_js::DataLimits { bytes: 90, ..vectorcraft_js::DataLimits::default() };
    let v = json!({"a": [1, {"name": "x".repeat(40)}]});
    assert_eq!(script::to_data(&v, &limits, 0, &mut (0, 0)), Err(".a[1].name".to_string()));
}

#[test]
fn ids_given_out_in_an_abandoned_run_are_not_given_out_again() {
    let mut s = two_docs();
    let before = s.active().unwrap().doc.peek_next_id();
    paused(&mut s, &format!("{} while (true) {{}}", two_rect_script()));
    assert!(s.script_abandon());
    assert!(s.active().unwrap().doc.peek_next_id() > before);
}

#[test]
fn ids_given_out_in_a_failed_run_are_not_given_out_again() {
    let mut s = two_docs();
    let e =
        run(&mut s, "var p = vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}).id; throw new Error('id=' + p + ';');").unwrap_err().to_string();
    let used: u64 = e.split("id=").nth(1).unwrap().split(';').next().unwrap().parse().unwrap();
    let dirty = s.documents()[1].is_dirty();
    let id = s.execute("shape.rectangle", &rect(3)).unwrap()["id"].as_u64().unwrap();
    assert!(id > used, "{id} after {used}");
    assert!(dirty);
}

#[test]
fn a_rollback_keeps_the_history_after_an_undo_in_the_run() {
    let mut s = two_docs();
    let before = state(&s);
    let source = "vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); vc.run('edit.undo'); throw new Error('x');";
    assert!(run(&mut s, source).is_err());
    assert_eq!(state(&s), before);
}

#[test]
fn a_batch_joins_the_runs_one_step() {
    let mut s = two_docs();
    let undo = s.documents()[1].history.undo.len();
    let source = "vc.run('command.batch', {commands: [\
        {command:'shape.rectangle', params:{x:1,y:1,width:1,height:1}},\
        {command:'shape.rectangle', params:{x:2,y:2,width:1,height:1}}]});";
    run(&mut s, source).unwrap();
    assert_eq!(s.documents()[1].history.undo.len(), undo + 1);
    assert_eq!(objects(&s, 1), 3);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(objects(&s, 1), 1);
}

#[test]
fn a_run_with_nobody_to_ask_ends_at_its_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    let before = state(&s);
    let source = "try { while (true) vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); } catch (e) { vc.run('shape.rectangle', {x:2,y:1,width:1,height:1}); }";
    let e = run(&mut s, source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

#[test]
fn a_document_a_run_opens_counts_toward_its_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let rects: String = (0..30).map(|i| format!(r#"<rect x="{i}" y="0" width="1" height="1"/>"#)).collect();
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{rects}</svg>"#);
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let mut s = two_docs();
    let before = state(&s);
    let source = format!("try {{ vc.run('document.open', {{name: 'a.svg', dataBase64: '{data}'}}); }} catch (e) {{}}");
    let e = run(&mut s, &source).unwrap_err().to_string();
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);

    // A document whose art is all in a symbol counts it too.
    let mut maker = Session::new();
    maker.execute("file.new", &json!({})).unwrap();
    for x in 0..30 {
        maker.execute("shape.rectangle", &rect(x)).unwrap();
    }
    maker.execute("select.all", &json!({})).unwrap();
    let instance = maker.execute("symbol.new", &json!({"name": "Many"})).unwrap()["id"].as_u64().unwrap();
    maker.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
    assert_eq!(objects(&maker, 0), 0);
    let data = maker.execute("document.serialize", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let source = format!("vc.run('document.open', {{name: 'b.vectorcraft', dataBase64: '{data}'}});");
    let e = run(&mut s, &source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

#[test]
fn graph_design_art_counts_toward_the_growth_allowance() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    for x in 0..30 {
        s.execute("shape.rectangle", &rect(x)).unwrap();
    }
    let before = state(&s);
    let designs = |s: &Session| s.documents().iter().map(|d| d.doc.graph_designs.len()).collect::<Vec<_>>();
    let designs_before = designs(&s);
    // A design saved from the selection in an open document.
    let e = run(&mut s, "vc.run('select.all'); vc.run('graph.design', {new: 'Many'});").unwrap_err().to_string();
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
    assert_eq!(designs(&s), designs_before);

    // A document a run opens whose art is all in a graph design.
    let mut maker = Session::new();
    maker.execute("file.new", &json!({})).unwrap();
    let ids: Vec<u64> = (0..30).map(|x| maker.execute("shape.rectangle", &rect(x)).unwrap()["id"].as_u64().unwrap()).collect();
    maker.execute("select.all", &json!({})).unwrap();
    maker.execute("graph.design", &json!({"new": "Many"})).unwrap();
    maker.execute("edit.clear", &json!({"ids": ids})).unwrap();
    assert_eq!(objects(&maker, 0), 0);
    assert_eq!(maker.documents()[0].doc.graph_designs[0].art.count_with_masks(), 31);
    let data = maker.execute("document.serialize", &json!({})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let source = format!("vc.run('document.open', {{name: 'g.vectorcraft', dataBase64: '{data}'}});");
    let e = run(&mut s, &source).unwrap_err().to_string();
    TEST_GROWTH.with(|g| g.set(None));
    assert!(e.contains("objects and data"), "{e}");
    assert_eq!(state(&s), before);
}

/// Drops `v` one level at a time.
fn drop_flat(v: Value) {
    let mut stack = vec![v];
    while let Some(mut v) = stack.pop() {
        match &mut v {
            Value::Object(o) => stack.extend(std::mem::take(o).into_iter().map(|(_, x)| x)),
            Value::Array(a) => stack.append(a),
            _ => {}
        }
    }
}

#[test]
fn args_nested_ten_thousand_deep_in_a_script_throw_a_range_error_with_their_place() {
    let mut s = two_docs();
    let before = state(&s);
    let source = "var v = 1; for (var i = 0; i < 10000; i++) v = {a: v}; var m = 'none'; \
                  try { vc.run('script.run', {source: '', args: v}); } catch (e) { m = e.name + '|' + e.message; } vc.log(m);";
    let r = run(&mut s, source).unwrap();
    let m = r["log"][0].as_str().unwrap_or_default();
    assert!(m.starts_with("RangeError|") && m.contains(".args.a.a.a") && m.contains("nested too deep"), "{r}");
    assert_eq!(state(&s), before);
}

#[test]
fn args_nested_ten_thousand_deep_from_a_caller_are_refused_with_their_place() {
    let mut s = two_docs();
    let before = state(&s);
    // Built by moving each level in: `json!` would copy the value through `to_value`, one call per level.
    let wrap = |key: &str, v: Value| Value::Object(std::iter::once((key.to_string(), v)).collect());
    let mut deep = json!(1);
    for _ in 0..10_000 {
        deep = wrap("a", deep);
    }
    let mut params = wrap("args", wrap("b", deep));
    params["source"] = json!("");
    let e = s.execute("script.run", &params).unwrap_err().to_string();
    drop_flat(params);
    assert!(e.contains("`args.b.a.a.a") && e.contains("nested more than 64 levels deep"), "{e}");
    assert_eq!(state(&s), before);
}

#[test]
fn a_person_can_let_a_growing_run_go_on_or_stop_it() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let run_to_the_question = |s: &mut Session| {
        s.script_frames = true;
        run(s, "for (var i = 0; i < 25; i++) vc.run('shape.rectangle', {x:i,y:1,width:1,height:1});").unwrap();
        let slices = Cell::new(0);
        while !s.script_waiting() {
            assert!(s.script_pump().is_none());
            slices.set(slices.get() + 1);
            assert!(slices.get() < 1_000);
        }
        // Waiting takes no fuel, however often the frame comes round.
        assert!(s.script_pump().is_none());
    };
    let mut s = two_docs();
    run_to_the_question(&mut s);
    s.script_continue();
    assert!(!s.script_waiting());
    let done = loop {
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(objects(&s, 1), 26);

    let mut s = two_docs();
    let before = state(&s);
    run_to_the_question(&mut s);
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    assert!(!s.script_waiting());
    assert!(s.script_pump().unwrap().is_err());
    TEST_GROWTH.with(|g| g.set(None));
    assert_eq!(state(&s), before);
}

#[test]
fn point_changes_written_as_the_script_ends_wait_for_the_growth_answer() {
    // The point change waits in the object model until the script ends.
    let source = "app.activeDocument.pathItems[0].pathPoints[0].anchor = [3, -4];";
    let mut s = two_docs();
    let start = s.documents()[1].doc.clone();
    assert_eq!(run(&mut s, source).unwrap()["ok"], true);
    let added = start.retained_bytes_each(&s.documents()[1].doc).1 as u64;
    assert!(added >= 3, "{added}");
    // The change goes past this allowance and stays within twice it.
    TEST_GROWTH_BYTES.with(|g| g.set(Some(added * 2 / 3)));
    let run_to_the_question = |s: &mut Session| {
        s.script_frames = true;
        run(s, source).unwrap();
        for _ in 0..1_000 {
            if s.script_waiting() {
                break;
            }
            assert!(s.script_pump().is_none());
        }
        assert!(s.script_waiting());
        assert!(s.script_pump().is_none());
        assert!(s.script_running());
    };
    let mut s = two_docs();
    let before = state(&s);
    let undo = s.documents()[1].history.undo.len();
    run_to_the_question(&mut s);
    assert_eq!(state(&s), before);
    s.script_continue();
    assert!(!s.script_waiting());
    let done = s.script_pump().expect("the run ends once it may go on");
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(s.documents()[1].history.undo.len(), undo + 1);
    assert_ne!(state(&s), before);

    let mut s = two_docs();
    let before = state(&s);
    run_to_the_question(&mut s);
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    let ended = s.script_pump().expect("a stopped run ends");
    TEST_GROWTH_BYTES.with(|g| g.set(None));
    assert!(ended.is_err());
    assert_eq!(s.script_report().unwrap()["kind"], "stopped");
    assert!(!s.script_running());
    assert_eq!(state(&s), before);
}

/// A script that ends past the allowance the person's last answer gave is asked again before its
/// changes are kept.
#[test]
fn a_finished_run_past_its_last_allowance_asks_again() {
    let draw = "vc.run('shape.rectangle', {x:1,y:1,width:1,height:1}); vc.run('shape.rectangle', {x:2,y:1,width:1,height:1});";
    let point = "var P = app.activeDocument.pathItems, q = P[0];\
                 for (var k = 1; k < P.length; k++) if (P[k].pathPoints.length > q.pathPoints.length) q = P[k];\
                 var p = q.pathPoints; for (var i = 0; i < p.length; i++) p[i].anchor = [i * 3, -4 - i];";
    // The path the script moves has 600 anchors, so its point changes weigh more than the
    // rectangles do.
    let two_docs = || {
        let mut s = two_docs();
        let id = s.documents()[1].doc.layers[0].children().unwrap()[0].id;
        let anchors: Vec<Value> = (0..600)
            .map(|i| json!({"x": f64::from(i), "y": f64::from(i % 7), "in": [f64::from(i), 0.0], "out": [f64::from(i), 0.0], "smooth": false}))
            .collect();
        s.execute("path.setAnchors", &json!({"id": id.0, "subpaths": [{"anchors": anchors, "closed": false}]})).unwrap();
        s
    };
    let added = |source: &str| {
        let mut s = two_docs();
        let start = s.documents()[1].doc.clone();
        assert_eq!(run(&mut s, source).unwrap()["ok"], true);
        start.retained_bytes_each(&s.documents()[1].doc).1 as u64
    };
    let whole = format!("{draw} {point}");
    let (m, p) = (added(draw), added(&whole) - added(draw));
    // The rectangles go past one object, which asks once, and stay within twice the bytes; the
    // point changes, written as the script ends, then go past the second allowance and also past
    // the third.
    let b = (m + p - 1) / 3;
    assert!(m <= 2 * b && 3 * b < m + p && m + p <= 4 * b, "m {m}, p {p}, b {b}");
    TEST_GROWTH.with(|g| g.set(Some(1)));
    TEST_GROWTH_BYTES.with(|g| g.set(Some(b)));
    let mut s = two_docs();
    s.script_frames = true;
    run(&mut s, &whole).unwrap();
    let mut questions = 0;
    let done = loop {
        assert!(questions < 10);
        if s.script_waiting() {
            questions += 1;
            s.script_continue();
        }
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    TEST_GROWTH.with(|g| g.set(None));
    TEST_GROWTH_BYTES.with(|g| g.set(None));
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(questions, 3, "asked mid-run, as the script ended, and again for the third allowance");
}

/// A script that ends with nothing left to write, past the allowance the person's last answer
/// gave, is asked again before its changes are kept.
#[test]
fn a_run_that_ends_past_its_last_allowance_with_nothing_to_write_asks_again() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    // 21 rectangles go past the first allowance, and the 45 the document opens go past the
    // second and stay within twice it, which leaves them past the third.
    let rects: String = (0..45).map(|i| format!(r#"<rect x="{i}" y="0" width="1" height="1"/>"#)).collect();
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{rects}</svg>"#);
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let source = format!(
        "for (var i = 0; i < 21; i++) vc.run('shape.rectangle', {{x:i,y:1,width:1,height:1}});\
         vc.run('document.open', {{name: 'a.svg', dataBase64: '{data}'}});"
    );
    let mut s = two_docs();
    s.script_frames = true;
    run(&mut s, &source).unwrap();
    let mut questions = 0;
    let done = loop {
        assert!(questions < 10);
        if s.script_waiting() {
            questions += 1;
            s.script_continue();
        }
        if let Some(r) = s.script_pump() {
            break r;
        }
    };
    TEST_GROWTH.with(|g| g.set(None));
    assert_eq!(done.unwrap()["ok"], true);
    assert_eq!(questions, 3, "asked for the rectangles, for the document, and again as the script ended");
}

#[test]
fn a_run_waiting_to_grow_stops_at_the_next_slice_once_its_work_is_canceled() {
    TEST_GROWTH.with(|g| g.set(Some(20)));
    let mut s = two_docs();
    let before = state(&s);
    s.script_frames = true;
    run(&mut s, "for (var i = 0; i < 25; i++) vc.run('shape.rectangle', {x:i,y:1,width:1,height:1});").unwrap();
    let token = crate::cancel::CancelToken::new();
    for _ in 0..1_000 {
        if s.script_waiting() {
            break;
        }
        assert!(crate::cancel::scope(&token, None, || s.script_pump()).is_none());
    }
    assert!(s.script_waiting());
    token.cancel();
    let ended = crate::cancel::scope(&token, None, || s.script_pump());
    TEST_GROWTH.with(|g| g.set(None));
    assert!(ended.expect("the run goes on waiting for Continue").is_err());
    assert_eq!(s.script_report().unwrap()["kind"], "stopped");
    assert!(!s.script_running());
    assert_eq!(state(&s), before);
}

#[test]
fn a_file_saved_before_a_failure_stays_written_and_is_named() {
    let dir = fresh_folder("save");
    let path = dir.join("out.svg");
    let p = path.to_string_lossy().into_owned();
    let mut s = two_docs();
    let before = state(&s);
    let source =
        format!("vc.run('file.saveAs', {{path: {p:?}}}); vc.run('shape.rectangle', {{x:1,y:1,width:1,height:1}}); throw new Error('later');");
    let e = run_allowed(&mut s, &dir, &source).unwrap_err().to_string();
    assert!(path.exists());
    assert!(e.contains(&p), "{e}");
    assert_eq!(s.script_report().unwrap()["written"], json!([p]));
    assert_eq!(state(&s), before, "the document does not keep the new path");
}

/// A run in the app's frames keeps the file-access scope its `script.run` came in, whatever scope
/// the frames that advance it run in.
#[test]
fn a_framed_run_keeps_the_file_access_scope_it_started_in() {
    let dir = fresh_folder("scope");
    let (allowed, outside) = (dir.join("allowed"), dir.join("outside"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[&allowed], &[&allowed]).unwrap().unwrap();
    let export = |target: &std::path::Path| {
        let p = target.to_string_lossy().into_owned();
        format!("try {{ vc.run('document.export', {{path: {p:?}, format: 'svg'}}); vc.log('ok'); }} catch (e) {{ vc.log(e.name); }}")
    };
    let finish = |s: &mut Session| {
        loop {
            if let Some(r) = s.script_pump() {
                return r;
            }
        }
    };
    let mut s = two_docs();
    let confined_target = outside.join("confined.svg");
    crate::file_access::confine(Some(&roots), || start_allowed(&mut s, &dir, &export(&confined_target)));
    let r = crate::file_access::unconfined(|| finish(&mut s)).unwrap();
    assert_eq!(r["log"], json!(["Error"]), "a confined caller's run stays confined: {r}");
    assert!(!confined_target.exists());
    let user_target = outside.join("user.svg");
    crate::file_access::unconfined(|| start_allowed(&mut s, &dir, &export(&user_target)));
    let r = crate::file_access::confine(Some(&roots), || finish(&mut s)).unwrap();
    assert_eq!(r["log"], json!(["ok"]), "a run the person started is not confined by a later caller: {r}");
    assert!(user_target.exists());
}

#[test]
fn a_committed_run_exports_what_it_drew() {
    let dir = fresh_folder("export");
    let path = dir.join("export.svg");
    let p = path.to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let source = "for (var i = 0; i < 7; i++) vc.run('shape.rectangle', {x:i*20,y:5,width:10,height:10});";
    run(&mut s, source).unwrap();
    s.execute("document.save", &json!({"path": p})).unwrap();
    let svg = std::fs::read_to_string(&path).unwrap();
    assert_eq!(svg.matches("<rect").count() + svg.matches("<path").count(), 7, "{svg}");
    let inspected = s.execute("document.inspect", &json!({})).unwrap();
    assert_eq!(inspected["layers"][0]["children"].as_array().map(Vec::len), Some(7));
}

#[test]
fn a_run_needing_a_recovery_copy_it_cannot_write_does_not_start() {
    let mut s = two_docs();
    s.script_copy_first = true;
    let before = state(&s);
    let e = run(&mut s, "vc.run('shape.rectangle', {x:1,y:1,width:1,height:1});").unwrap_err().to_string();
    assert!(e.contains("recovery copy"), "{e}");
    assert_eq!(state(&s), before);
    assert!(!s.script_running());
}

#[test]
fn a_run_does_not_start_while_a_complex_document_goes_without_a_copy() {
    let store = std::sync::Arc::new(cmd::recovery::MemoryStore::default());
    let mut s = Session::new();
    s.recovery.set_store(store);
    s.script_copy_first = true;
    let mut d = vectorcraft_doc::Document::new(1000.0, 1000.0);
    let layer = d.layers[0].id;
    for i in 0..cmd::recovery::COMPLEX_OBJECTS {
        let id = d.alloc_id();
        let r = craft_geom::Rect::new((i % 200) as f64, (i / 200) as f64, (i % 200) as f64 + 1.0, (i / 200) as f64 + 1.0);
        let n = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
        d.insert(Some(layer), i, n).unwrap();
    }
    s.add_document(d, None);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.prefs.recovery_off_for_complex = true;
    let e = run(&mut s, "1").unwrap_err().to_string();
    assert!(e.contains("recovery copy"), "{e}");
    assert!(!s.script_running());
    s.prefs.recovery_off_for_complex = false;
    assert_eq!(run(&mut s, "1").unwrap()["ok"], true);
}

#[test]
fn an_open_undo_group_stops_a_run_from_starting() {
    let mut s = two_docs();
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    assert!(run(&mut s, "1").unwrap_err().to_string().contains("undo group"));
    s.execute("edit.undoGroup.end", &json!({})).unwrap();
    assert_eq!(run(&mut s, "1").unwrap()["ok"], true);
}

#[test]
fn a_cancel_from_the_caller_stops_a_headless_run() {
    let mut s = two_docs();
    let before = state(&s);
    let stop = s.script_interrupt();
    stop.set();
    assert!(s.execute("script.run", &json!({"source": "1", "maxFuel": 10_000})).is_ok(), "a run clears a flag left from before");
    assert!(!stop.is_set());
    assert_eq!(state(&s), before);
}

/// Script text: pieces that change documents, throw or loop, mixed with arbitrary text.
fn source_text() -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::prelude::*;
    let piece = prop_oneof![
        Just("vc.run('shape.rectangle', {x:1,y:1,width:5,height:5});".to_string()),
        Just("vc.run('select.all'); vc.run('edit.clear');".to_string()),
        Just("vc.run('file.new', {});".to_string()),
        Just("vc.run('document.activate', {index:0});".to_string()),
        Just("vc.run('no.such');".to_string()),
        Just("vc.log(vc.document);".to_string()),
        Just("throw new Error('x');".to_string()),
        Just("vc.run('shape.rectangle', {x:2,y:2,width:5,height:5}); throw new Error('y');".to_string()),
        Just("while (true) {}".to_string()),
        Just("var o = {}; o.o = o; vc.run('shape.rectangle', o);".to_string()),
        Just("{".to_string()),
        Just("try {".to_string()),
        Just("} catch (e) {}".to_string()),
        Just("\n#include \"x.jsxinc\"\n".to_string()),
        Just("\n//@include 'x\n".to_string()),
        Just("\n#includepath \";;..;\"\n".to_string()),
        Just("\n#script \"\"\n".to_string()),
        Just("\n#target\n".to_string()),
        Just("\n#strict on\n".to_string()),
        Just("\n#\u{0}\n".to_string()),
        Just("try { $.evalFile('x.jsx', NaN); } catch (e) {}".to_string()),
        "\n#[a-z]{0,12}[ -~]{0,20}\n",
        "[ -~]{0,30}",
        "\\PC{0,10}",
    ];
    proptest::collection::vec(piece, 0..12).prop_map(|p| p.concat())
}

/// Every field of each open document but its next id, and the rest of what a rollback puts back.
/// A failed run raises the next id past the ids it gave out, which [`next_ids`] reads.
fn saved(s: &Session) -> (Value, Vec<String>) {
    let docs = s
        .documents()
        .iter()
        .map(|d| {
            let mut doc = (*d.doc).clone();
            doc.raise_next_id(1 << 50);
            format!("{doc:?}")
        })
        .collect();
    (state(s), docs)
}

fn next_ids(s: &Session) -> Vec<u64> {
    s.documents().iter().map(|d| d.doc.peek_next_id()).collect()
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(48))]

    /// Any script text ends with a report or a script error, and a run that fails leaves every
    /// document as it was.
    #[test]
    fn any_source_ends_with_a_report_or_a_script_error(source in source_text()) {
        let mut s = two_docs();
        let (before, ids) = (saved(&s), next_ids(&s));
        match s.execute("script.run", &json!({"source": source, "maxFuel": 200_000})) {
            Ok(r) => proptest::prop_assert_eq!(&r["ok"], &json!(true), "{}", r),
            Err(e) => {
                proptest::prop_assert!(matches!(e, EngineError::Other(_)), "{:?}", e);
                let kind = s.script_report.as_ref().map(|r| r["kind"].clone());
                proptest::prop_assert!(kind.as_ref().is_some_and(|k| k != "internal"), "{:?}: {}", kind, e);
                proptest::prop_assert_eq!(saved(&s), before);
                proptest::prop_assert_eq!((next_ids(&s).len(), ids.len()), (2, 2));
                proptest::prop_assert!(next_ids(&s).iter().zip(&ids).all(|(after, was)| after >= was), "{:?} after {:?}", next_ids(&s), ids);
            }
        }
    }
}
