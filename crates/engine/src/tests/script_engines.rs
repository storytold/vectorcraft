//! `#targetengine`: named engines whose globals last between the runs that name them, their names
//! and places, their limits, `script.engines` and `script.engine.drop`.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::script::{PANIC_IN_SLICE, TEST_ENGINE_HEAP, TEST_KEPT_MAP_BYTES, engines_on_this_thread, releases_kept_for};
use crate::*;

include!("support/script_engines.rs");

/// `$.fileName` in code an earlier run of a named engine kept names the file that code is in: that
/// run's script, a file it included or a file `$.evalFile` gave, not the file of the run that calls
/// it. Code from a script given as text, and code whose place the engine no longer keeps, has no
/// name; a dropped engine takes its functions with it.
#[test]
fn a_kept_function_reads_the_file_name_of_the_file_it_is_in() {
    let base: PathBuf = std::env::temp_dir().join(format!("vc-script-engines-file-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for dir in ["a", "b"] {
        std::fs::create_dir_all(base.join(dir)).unwrap();
    }
    std::fs::write(base.join("a/inc.jsxinc"), "function fromInclude() { return $.fileName; }").unwrap();
    std::fs::write(base.join("a/ev.jsxinc"), "\nfunction fromEval() { return $.fileName; }").unwrap();
    let def = base.join("a/def.jsx");
    std::fs::write(&def, "#targetengine e\nfunction where() { return $.fileName; }\n#include \"inc.jsxinc\"\n$.evalFile('ev.jsxinc');").unwrap();
    let caller = base.join("b/caller.jsx");
    let call = |s: &mut Session, text: &str| -> Vec<String> {
        std::fs::write(&caller, text).unwrap();
        let r = s.execute("script.run", &json!({"path": caller.to_string_lossy()})).unwrap();
        r["log"][0].as_array().unwrap().iter().map(|v| v.as_str().unwrap().replace('\\', "/")).collect()
    };
    let mut s = Session::new();
    s.execute("script.run", &json!({"path": def.to_string_lossy()})).unwrap();
    let from_file = call(&mut s, "#targetengine e\nvc.log([where(), fromInclude(), fromEval(), $.fileName]);");
    let from_text = log(&mut s, "#targetengine e\nvc.log([where(), $.fileName, eval('where()'), eval('$.fileName')]);");
    run(&mut s, "#targetengine e\nfunction fromText() { return $.fileName; }").unwrap();
    let text_kept = call(&mut s, "#targetengine e\nvc.log([fromText(), $.fileName]);");
    // Each run's own place takes the room of the ones before, so def.jsx's places go.
    TEST_KEPT_MAP_BYTES.with(|b| b.set(Some(300)));
    for _ in 0..20 {
        run(&mut s, "#targetengine e\nvar x = 1;").unwrap();
    }
    let evicted = call(&mut s, "#targetengine e\nvc.log([where(), fromEval(), $.fileName]);");
    TEST_KEPT_MAP_BYTES.with(|b| b.set(None));
    s.execute("script.engine.drop", &json!({"name": "e"})).unwrap();
    let dropped = log(&mut s, "#targetengine e\nvc.log(typeof where);");
    let _ = std::fs::remove_dir_all(&base);
    let ends = |names: &[String], ends: &[&str]| names.len() == ends.len() && names.iter().zip(ends).all(|(n, e)| n.ends_with(e));
    assert!(ends(&from_file, &["a/def.jsx", "a/inc.jsxinc", "a/ev.jsxinc", "b/caller.jsx"]), "{from_file:?}");
    let shown: Vec<String> = from_text[0].as_array().unwrap().iter().map(|v| v.as_str().unwrap().replace('\\', "/")).collect();
    assert!(ends(&shown, &["a/def.jsx", "", "a/def.jsx", ""]) && shown[1].is_empty() && shown[3].is_empty(), "{shown:?}");
    assert!(text_kept[0].is_empty() && text_kept[1].ends_with("b/caller.jsx"), "{text_kept:?}");
    assert!(evicted[0].is_empty() && evicted[1].is_empty() && evicted[2].ends_with("b/caller.jsx"), "{evicted:?}");
    assert_eq!(dropped, json!(["undefined"]));
}

/// A named engine keeps the places of its earlier runs' code within its budget, the oldest going
/// first, and the code still runs once its place is gone.
#[test]
fn an_engine_keeps_the_newest_places_within_its_budget() {
    let mut s = Session::new();
    run(&mut s, "#targetengine e\nfunction a() { throw new Error('a'); }").unwrap();
    TEST_KEPT_MAP_BYTES.with(|b| b.set(Some(300)));
    run(&mut s, "#targetengine e\n\nfunction b() { throw new Error('b'); }").unwrap();
    for _ in 0..20 {
        run(&mut s, "#targetengine e\nvar x = 1;").unwrap();
    }
    run(&mut s, "#targetengine e\n\n\nfunction c() { throw new Error('c'); }").unwrap();
    // Each run's own map takes the room of the one before, so c is called first.
    assert!(run(&mut s, "#targetengine e\nc();").is_err());
    let c_place = place(&s);
    let a = run(&mut s, "#targetengine e\na();").map(drop);
    let a_place = place(&s);
    TEST_KEPT_MAP_BYTES.with(|b| b.set(Some(1)));
    run(&mut s, "#targetengine e\n\n\n\nfunction d() { throw new Error('d'); }").unwrap();
    assert!(run(&mut s, "#targetengine e\nd();").is_err());
    let d_place = place(&s);
    TEST_KEPT_MAP_BYTES.with(|b| b.set(None));
    assert!(a.is_err());
    assert_eq!((a_place.0, a_place.1, a_place.2), (None, 0, 0), "a's place went to make room");
    assert_eq!((c_place.0.as_deref(), c_place.1), (Some("t.js"), 4));
    assert_eq!((d_place.0, d_place.1, d_place.2), (None, 0, 0), "a map larger than the budget is not kept");
}

/// `$.line` and `$.stack` in code an earlier run of a named engine compiled give the line of that
/// run's file: its script, or a file it included; a script given as text is named by that run's
/// name. Code `eval` and `Function` compiled keeps its own line, in `[eval]`, and code whose place
/// the engine did not keep is at line 0 of `[unknown]`.
#[test]
fn the_line_and_the_stack_of_code_an_earlier_run_kept_are_at_that_runs_files() {
    use super::script_include::short_stack;
    let base: PathBuf = std::env::temp_dir().join(format!("vc-script-engines-line-stack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("inc.jsxinc"), "\n\nfunction fromInclude() {\n  return [$.line, $.stack];\n}").unwrap();
    let def = base.join("def.jsx");
    std::fs::write(&def, "#targetengine e\nvar pad = 1;\n#include \"inc.jsxinc\"\nfunction fromMain() {\n  return fromInclude();\n}").unwrap();
    let mut s = Session::new();
    s.execute("script.run", &json!({"path": def.to_string_lossy()})).unwrap();
    run(&mut s, "#targetengine e\n\nfunction fromText() {\n  return $.stack;\n}").unwrap();
    let call = |s: &mut Session, code: &str| {
        let r = s.execute("script.run", &json!({"source": format!("#targetengine e\n\n{code}"), "name": "caller.js"}));
        r.unwrap_or_else(|e| panic!("{code}: {e}"))["log"][0].clone()
    };
    let r = call(&mut s, "vc.log(fromMain());");
    assert_eq!(r[0], 4, "{r}");
    assert_eq!(
        short_stack(&r[1]),
        "[caller.js]\n[global]@caller.js:3\nfromMain@def.jsx:5\nfromInclude@inc.jsxinc:4\n",
        "the first line names the run that is calling, not the one that defined the function"
    );
    assert_eq!(short_stack(&call(&mut s, "vc.log(fromText());")), "[caller.js]\n[global]@caller.js:3\nfromText@t.js:4\n");
    assert_eq!(call(&mut s, "vc.log(eval('\\n\\n$.line'));"), 3);
    assert_eq!(call(&mut s, "vc.log(eval('\\n$.stack'));"), "[caller.js]\n[global]@caller.js:3\n[global]@[eval]:2\n");
    let r = call(&mut s, "vc.log(new Function('\\nreturn $.stack;')());");
    assert_eq!(r, "[caller.js]\n[global]@caller.js:3\n[anonymous]@[eval]:4\n", "the line of the function source `Function` compiles");
    // A map larger than the budget is not kept.
    TEST_KEPT_MAP_BYTES.with(|b| b.set(Some(1)));
    let lost = run(&mut s, "#targetengine e\n\n\nfunction lost() {\n  return [$.line, $.stack];\n}");
    let r = lost.map(|_| call(&mut s, "vc.log(lost());"));
    TEST_KEPT_MAP_BYTES.with(|b| b.set(None));
    let r = r.unwrap();
    assert_eq!(r, json!([0, "[caller.js]\n[global]@caller.js:3\nlost@[unknown]:0\n"]));
    let _ = std::fs::remove_dir_all(base);
}

/// A run of a named engine whose script does not compile defines no code, so it keeps no place
/// and pushes out none of the places kept before. An included file without a preprocessor line is
/// first parsed with the script it joins, so its syntax error ends the run as it starts.
#[test]
fn a_run_that_does_not_compile_keeps_no_place() {
    let base: PathBuf = std::env::temp_dir().join(format!("vc-script-engines-uncompiled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    // A kept place counts the names of the files the run read: four places of the failed run's size
    // would not fit in the budget.
    let mut text = String::from("#targetengine e\n");
    for k in 0..10 {
        std::fs::write(base.join(format!("ok{k}.jsxinc")), "var ok = 1;").unwrap();
        text.push_str(&format!("#include \"ok{k}.jsxinc\"\n"));
    }
    std::fs::write(base.join("bad.jsxinc"), "var = ;").unwrap();
    text.push_str("#include \"bad.jsxinc\"");
    let bad = base.join("bad.jsx");
    std::fs::write(&bad, text).unwrap();
    let mut s = Session::new();
    run(&mut s, "#targetengine e\nvar x = 1;").unwrap();
    TEST_KEPT_MAP_BYTES.with(|b| b.set(Some(3000)));
    run(&mut s, "#targetengine e\n\n\nfunction c() { throw new Error('c'); }").unwrap();
    let mut kinds = vec![];
    for _ in 0..5 {
        assert!(s.execute("script.run", &json!({"path": bad.to_string_lossy()})).is_err());
        kinds.push(s.script_report().unwrap()["kind"].clone());
    }
    assert!(run(&mut s, "#targetengine e\nc();").is_err());
    let c_place = place(&s);
    TEST_KEPT_MAP_BYTES.with(|b| b.set(None));
    let _ = std::fs::remove_dir_all(base);
    assert!(kinds.iter().all(|k| k == "syntax"), "{kinds:?}");
    assert_eq!((c_place.0.as_deref(), c_place.1), (Some("t.js"), 4));
}

#[test]
fn a_named_engine_has_its_own_heap_limit_and_stays_usable() {
    TEST_ENGINE_HEAP.with(|h| h.set(Some(8 << 20)));
    let mut s = Session::new();
    let big = run(&mut s, "#targetengine big\nvar marker = 'set', keep = [];\nfor (var i = 0; i < 10000000; i++) keep.push('item ' + i);");
    // The next run starts on the nearly full heap even with large `args`, and can free memory.
    let big_args = json!({"big": "x".repeat(1 << 19)});
    let free = json!({"source": "#targetengine big\nkeep = null;\nvc.log(marker);", "name": "t.js", "args": big_args});
    let kept = s.execute("script.run", &free).unwrap()["log"].clone();
    let after = s.execute("script.engines", &json!({})).unwrap();
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert!(big.unwrap_err().to_string().contains("Heap"));
    assert_eq!(kept, json!(["set"]), "the globals set before the limit stay, and the engine still runs");
    assert!(after["engines"][0]["heapBytes"].as_u64().unwrap() < 8 << 20, "{after}");
    // A run without #targetengine keeps the larger heap of one run.
    assert_eq!(log(&mut s, "var keep = [];\nfor (var i = 0; i < 300000; i++) keep.push('item ' + i);\nvc.log(keep.length);"), json!([300000]));
}

/// The engines stay on the thread that made them: a session used on another thread starts there
/// with none, and the engines it left, or that a session dropped elsewhere held, are dropped on
/// their own thread when it next uses its engines.
#[test]
fn a_session_moved_to_another_thread_starts_with_no_engines_and_lets_the_old_ones_go() {
    let mut s = Session::new();
    run(&mut s, "#targetengine e\nvar kept = 1;").unwrap();
    assert_eq!(engines_on_this_thread(), 1);
    let (mut s, there, listed, thread) = std::thread::spawn(move || {
        let there = log(&mut s, "#targetengine e\nvc.log(typeof kept);");
        let listed = names(&mut s);
        (s, there, listed, std::thread::current().id())
    })
    .join()
    .unwrap();
    assert_eq!((there, listed), (json!(["undefined"]), vec!["e".to_string()]));
    assert!(!releases_kept_for(thread), "a thread that ended keeps no list of engines to let go");
    // Back here, the first engine has been let go: the run gets a new one.
    assert_eq!(log(&mut s, "#targetengine e\nvc.log(typeof kept);"), json!(["undefined"]));
    assert_eq!(engines_on_this_thread(), 1);
    assert!(!releases_kept_for(thread), "letting go of the ended thread's engines adds nothing for it");
    std::thread::spawn(move || drop(s)).join().unwrap();
    let mut other = Session::new();
    assert!(names(&mut other).is_empty());
    assert_eq!(engines_on_this_thread(), 0, "the engine of the session dropped on another thread is dropped here");
}

#[test]
fn an_internal_error_drops_the_engine() {
    let mut s = Session::new();
    assert_eq!(log(&mut s, "#targetengine p\nvar a = 1;\nvc.log(a);"), json!([1]));
    assert_eq!(log(&mut s, "#targetengine p\nvc.log(a);"), json!([1]));
    s.script_frames = true;
    run(&mut s, "#targetengine p\nwhile (true) {}").unwrap();
    PANIC_IN_SLICE.with(|p| p.set(true));
    let r = s.script_pump().unwrap();
    PANIC_IN_SLICE.with(|p| p.set(false));
    assert!(r.is_err());
    assert!(names(&mut s).is_empty());
    s.script_frames = false;
    assert_eq!(log(&mut s, "#targetengine p\nvc.log(typeof a);"), json!(["undefined"]));
}

/// A run whose job is gone took its engine's realm with it: the engine is dropped, so the next run
/// that names it starts it new and other engines stay.
#[test]
fn a_run_whose_job_is_gone_drops_its_engine() {
    for abandon in [true, false] {
        let mut s = Session::new();
        run(&mut s, "#targetengine kept\nvar k = 1;").unwrap();
        run(&mut s, "#targetengine lost\nvar a = 1;").unwrap();
        s.script_frames = true;
        run(&mut s, "#targetengine lost\nwhile (true) {}").unwrap();
        assert!(s.script_pump().is_none());
        assert!(crate::script::forget_job(&s));
        if abandon {
            assert!(s.script_abandon());
        } else {
            assert!(s.script_pump().unwrap().is_err());
        }
        s.script_frames = false;
        assert_eq!(names(&mut s), ["kept"], "abandon: {abandon}");
        assert_eq!(log(&mut s, "#targetengine lost\nvc.log(typeof a);"), json!(["undefined"]), "abandon: {abandon}");
        assert_eq!(log(&mut s, "#targetengine kept\nvc.log(k);"), json!([1]), "abandon: {abandon}");
    }
}
