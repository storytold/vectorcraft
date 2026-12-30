//! `export name;` and `import engine.name;`: the values and functions one named engine gives a
//! script in another, and what a called function shares with the run that calls it.

use serde_json::{Value, json};

use crate::script::{CallStep, DialogAnswer, PANIC_IN_CALL, PANIC_IN_SLICE};
use crate::*;

include!("support/script_engines.rs");
include!("support/script_dialogs.rs");

/// A session with the engine `library`, made by a run of `source`.
fn with_library(source: &str) -> Session {
    let mut s = one_doc();
    run(&mut s, &format!("#engine library\n{source}")).unwrap();
    s
}

/// What the script `source` logs as its first entry.
fn first(s: &mut Session, source: &str) -> Value {
    log(s, source)[0].clone()
}

/// The message of the error the run of `source` ends with.
fn error(s: &mut Session, source: &str) -> String {
    run(s, source).unwrap_err().to_string()
}

#[test]
fn a_script_imports_the_values_and_functions_another_engine_exports() {
    let mut s = with_library("export next, version;\nvar version = '1.2', count = 0;\nfunction next(by) { count += by; return count; }");
    assert_eq!(first(&mut s, "import library.next, library.version;\nvc.log([version, next(2), next(3)]);"), json!(["1.2", 2, 5]));
    assert_eq!(first(&mut s, "import library.*;\nvc.log([version, next(1)]);"), json!(["1.2", 6]), "the engine keeps its globals");
    let own = "#engine other\nvar count = 40;\nimport library.next;\nvc.log([next(1), count, typeof version]);";
    assert_eq!(first(&mut s, own), json!([7, 40, "undefined"]), "each engine has its own globals");
    assert_eq!(first(&mut s, "#engine other\nvc.log(next(1));"), json!(8), "an imported function lasts as long as its importer");
    assert_eq!(first(&mut s, "vc.log((function () { import library.version; return version; })() + typeof version);"), json!("1.2undefined"));
}

/// Script text reads `const` statements beside `export` and `import`: the constant stays read-only in its own
/// engine, and the importer has a variable of its own with the value.
#[test]
fn an_exported_constant_is_a_variable_where_it_is_imported() {
    let mut s = with_library("const scale = 3;\nexport scale, times;\nfunction times(n) { scale = 9; return n * scale; }");
    assert_eq!(first(&mut s, "import library.scale, library.times;\nscale = scale + 1;\nvc.log([scale, times(2)]);"), json!([4, 6]));
}

#[test]
fn an_import_copies_the_value_the_name_has_when_it_runs() {
    let mut s = with_library("export version, set;\nfunction set(v) { version = v; }");
    assert!(error(&mut s, "import library.version;").contains("exports no value named version"), "it has no value yet");
    assert_eq!(first(&mut s, "import library.*;\nvc.log(typeof version);"), json!("undefined"));
    let source =
        "import library.set;\nset(1);\nimport library.version;\nset(2);\nvar before = version;\nimport library.version;\nvc.log([before, version]);";
    assert_eq!(first(&mut s, source), json!([1, 2]));
}

#[test]
fn an_imported_wrapper_looks_up_the_current_export_on_each_call() {
    let mut s = with_library("export next;\nfunction next() { return 1; }");
    assert_eq!(first(&mut s, "#engine caller\nimport library.next;\nvar saved = next;\nvc.log(saved());"), json!(1));
    run(&mut s, "#engine library\nnext = function () { return 2; };").unwrap();
    assert_eq!(first(&mut s, "#engine caller\nvc.log(saved());"), json!(2));
    run(&mut s, "#engine library\nnext = 3;").unwrap();
    let source = "#engine caller\ntry { saved(); } catch (e) { vc.log(e instanceof TypeError); }";
    assert_eq!(first(&mut s, source), json!(true));
}

#[test]
fn names_that_cannot_be_exported_or_imported_throw() {
    let mut s = with_library("export a;\nvar a = 1, hidden = 2;");
    for (source, message) in [
        ("export a;", "export: only a script in a named engine exports names"),
        ("import library.hidden;", "exports no value named hidden"),
        ("import missing.a;", "there is no script engine named"),
        ("import missing.*;", "there is no script engine named"),
        ("#engine library\nimport library.a;", "is running already"),
    ] {
        let e = error(&mut s, source);
        assert!(e.contains(message), "{source}: {e}");
    }
    assert_eq!(first(&mut s, "try { eval('import missing.a;'); } catch (e) { vc.log(e.name); }"), json!("Error"));
}

#[test]
fn objects_do_not_pass_between_engines() {
    let mut s = with_library(
        "export list, size, make, source;\nvar list = [1, 2];\nfunction size(x) { return x.length; }\n\
         function make() { return {a: 1}; }\nfunction source() { return list.toSource(); }",
    );
    for source in [
        "import library.list;",
        "import library.*;",
        "import library.size;\nsize([1]);",
        "import library.make;\nmake();",
        "import library.make;\n[1].map(function () { return make(); });",
    ] {
        let e = error(&mut s, source);
        assert!(e.contains("TypeError") && e.contains("cannot pass between script engines"), "{source}: {e}");
    }
    assert_eq!(first(&mut s, "import library.source, library.size;\nvc.log([eval(source()), size('abc')]);"), json!([[1, 2], 3]));
    let numbers = "import library.size;\nvc.log([size(NaN), size(-1 / 0)].length);";
    assert_eq!(first(&mut s, numbers), json!(2), "a number that is not finite passes");
}

#[test]
fn an_error_in_an_imported_function_reaches_its_caller() {
    let mut s = with_library(
        "export fail;\nfunction fail(what) {\n  if (what === 'text') throw 'stop';\n  if (what === 'type') throw new TypeError('bad');\n  \
         if (what === 'own') { var e = new Error('mine'); e.name = 'Own'; throw e; }\n  return missing;\n}",
    );
    let caught = "import library.fail;\nfunction get(w) { try { fail(w); } catch (e) { return e instanceof Error ? [e.name, e.message] : e; } }\n\
                  vc.log([get('text'), get('type'), get('own'), get()]);\nvc.log([1].map(function () { return get('type'); })[0]);";
    let expected =
        json!([["stop", ["TypeError", "bad"], ["Error", "Own: mine"], ["Error", "ReferenceError: missing is not defined"]], ["TypeError", "bad"]]);
    assert_eq!(log(&mut s, caught), expected);
    for source in ["import library.fail;\n\n\n\n\n\n\nfail('type');", "import library.fail;\n[1].map(function () { fail('type'); });"] {
        assert!(error(&mut s, source).contains("TypeError: bad"), "{source}");
        let (file, line, _) = place(&s);
        assert_eq!((file.as_deref(), line), (Some("t.js"), 5), "{source}: the error is at its place in the exporting script");
        assert_eq!(s.script_report().unwrap()["messageOrigin"], "script");
    }
}

#[test]
fn an_imported_function_refreshes_its_engines_palette_on_return_and_throw() {
    let mut s = one_doc();
    s.script_frames = true;
    run(
        &mut s,
        "#engine library\nvar p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 10); p.show();\n\
         export setBar, fail;\nfunction setBar() { bar.value = 3; return bar.value; }\n\
         function fail() { bar.value = 7; throw new Error('changed'); }",
    )
    .unwrap();
    pump(&mut s).unwrap().unwrap();
    let palette = |s: &Session| {
        let palettes = s.script_palettes();
        assert_eq!(palettes.len(), 1);
        let p = &palettes[0];
        assert_eq!(p.engine, "library");
        (p.id, p.dialog.nodes[1].value)
    };
    let (id, value) = palette(&s);
    assert_eq!(value, 0.0);
    run(&mut s, "#engine caller\nimport library.setBar, library.fail;\nvc.log(setBar());").unwrap();
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!([3]));
    assert_eq!(palette(&s), (id, 3.0));
    run(&mut s, "#engine caller\ntry { fail(); } catch (e) { vc.log(e.message); }").unwrap();
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!(["changed"]));
    assert_eq!(palette(&s), (id, 7.0));
}

#[test]
fn a_primitive_thrown_by_an_imported_function_keeps_its_place_through_finally() {
    let mut s = with_library("export fail;\nfunction fail() {\n  throw 'stop';\n}");
    for (body, expected) in [
        ("try { fail(); } finally { 1; }", (Some("t.js"), 4)),
        ("try { fail(); } finally {\n  throw 'stop';\n}", (None, 3)),
        ("try { fail(); } catch (e) {\n  throw 'stop';\n} finally { 1; }", (None, 3)),
    ] {
        assert!(error(&mut s, &format!("import library.fail;\n{body}")).contains("stop"), "{body}");
        let (file, line, _) = place(&s);
        assert_eq!((file.as_deref(), line), expected, "{body}");
    }
}

/// A function called where the run can stop waits at its dialog; in a callback of a built-in the
/// dialog throws, as it does for the script's own functions.
#[test]
fn an_imported_function_opens_a_dialog_of_the_run() {
    let mut s = with_library("export ask;\nfunction ask(text) { return confirm(text) ? $.engineName : 'no'; }");
    framed(&mut s, "import library.ask;\nvc.log([ask('Go?'), ask('Again?')]);");
    for answer in [true, false] {
        assert!(pump(&mut s).is_none(), "the run waits at the dialog");
        assert!(matches!(s.execute("script.engine.drop", &json!({"name": "library"})), Err(EngineError::Busy)));
        assert!(s.script_answer(DialogAnswer::Confirm(answer)));
    }
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!([["library", "no"]]));
    // This run ends in its first slice.
    let source = "import library.ask;\n[1].map(function () { ask('Go?'); });";
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "d.js"})).unwrap()["running"], true);
    assert!(pump(&mut s).expect("no dialog opens").is_err());
    s.script_frames = false;
    let answers = json!([{"kind": "confirm", "value": true}, {"kind": "confirm", "value": false}]);
    let answered = headless(&mut s, "import library.ask;\nvc.log([1, 2].map(function (n) { return ask('' + n); }));", answers);
    assert_eq!(answered.unwrap()["log"], json!([["library", "no"]]));
}

#[test]
fn a_stop_in_an_imported_function_ends_the_run_and_keeps_both_engines() {
    let mut s = with_library("export ask;\nvar kept = 3;\nfunction ask() { kept++; confirm('?'); return kept; }");
    framed(&mut s, "#engine caller\nvar mine = 1;\nimport library.ask;\nask();");
    assert!(pump(&mut s).is_none());
    s.script_interrupt().set();
    assert!(s.script_pump().expect("the run ends").is_err());
    s.script_frames = false;
    assert_eq!(names(&mut s), ["library", "caller"]);
    assert_eq!(first(&mut s, "#engine caller\nvc.log(mine);"), json!(1));
    assert_eq!(first(&mut s, "#engine library\nvc.log([kept, $.engineName]);"), json!([4, "library"]));
}

#[test]
fn an_imported_function_uses_the_fuel_and_the_documents_of_the_run() {
    let mut s = with_library(
        "export spin, spend, draw;\nfunction spin() { while (true) {} }\nfunction spend() { for (var i = 0; i < 20000; i++) {} }\n\
         function draw() { vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5}); }",
    );
    let fuel = |s: &mut Session, source: &str| run(s, source).unwrap()["fuelUsed"].as_u64().unwrap();
    let idle = fuel(&mut s, "import library.spend;");
    for source in ["import library.spend;\nspend();", "import library.spend;\n[1].map(function () { spend(); });"] {
        assert!(fuel(&mut s, source) > idle + 20_000, "{source}");
    }
    let undo = s.doc().unwrap().history.undo.len();
    for call in ["spin();", "[1].map(function () { spin(); });"] {
        let source = format!("import library.*;\ndraw();\ntry {{ {call} }} catch (e) {{ vc.log('caught'); }}");
        let r = s.execute("script.run", &json!({"source": source, "name": "t.js", "maxFuel": 200_000}));
        assert!(r.unwrap_err().to_string().contains("Fuel"), "{call}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "the run's changes are put back");
        assert_eq!(s.script_report().unwrap()["log"], json!([]), "a script cannot catch the limit");
    }
    run(&mut s, "import library.draw;\ndraw();\ndraw();").unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "the run is one step");
}

/// An import of more than a run may pass between a script and its host ends the run before the
/// values are all copied.
#[test]
fn an_import_of_all_names_is_held_to_the_data_a_run_may_pass() {
    use crate::script::TEST_BRIDGE_BYTES;
    let source = "export a, b, c, get, fail;\nvar a = new Array(1001).join('x'), b = a, c = a;\n\
                  function get() { return a; }\nfunction fail() { throw a; }";
    let mut s = with_library(source);
    TEST_BRIDGE_BYTES.with(|b| b.set(Some(2500)));
    let one = run(&mut s, "import library.a;");
    let over = [
        "try { import library.*; } catch (e) {}",
        "import library.get;\nget(); get(); get();",
        "import library.fail;\nfor (var i = 0; i < 3; i++) { try { fail(); } catch (e) {} }",
    ]
    .map(|source| run(&mut s, source));
    TEST_BRIDGE_BYTES.with(|b| b.set(None));
    assert!(one.is_ok());
    for r in over {
        assert!(r.unwrap_err().to_string().contains("passed more data"));
    }
}

#[test]
fn a_fuel_limit_in_an_imported_function_is_reported_in_its_engine() {
    let mut s = with_library("export spin;\nfunction spin() {\n  while (true) {}\n}");
    for call in ["spin();", "[1].map(function () { spin(); });"] {
        let source = format!("import library.spin;\n{call}");
        let r = s.execute("script.run", &json!({"source": source, "name": "caller.js", "maxFuel": 200_000}));
        assert!(r.unwrap_err().to_string().contains("Fuel"), "{call}");
        let (file, line, _) = place(&s);
        assert_eq!((file.as_deref(), line), (Some("t.js"), 4), "{call}");
    }
}

#[test]
fn an_import_of_all_names_checks_the_engine_heap_before_returning_the_copies() {
    use crate::script::{TEST_BRIDGE_BYTES, TEST_ENGINE_HEAP};
    let mut s = with_library("export a, b, c;\nvar a = new Array(1001).join('x'), b = a, c = a;");
    TEST_ENGINE_HEAP.with(|h| h.set(Some(2500)));
    let source = "try { import library.*; } catch (e) { vc.log('caught'); }";
    let heap = run(&mut s, source);
    TEST_BRIDGE_BYTES.with(|b| b.set(Some(1500)));
    let bridge = run(&mut s, source);
    TEST_BRIDGE_BYTES.with(|b| b.set(None));
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert!(heap.unwrap_err().to_string().contains("Heap"));
    assert!(bridge.unwrap_err().to_string().contains("passed more data"));
}

#[test]
fn a_chain_of_reexports_can_revisit_an_engine_and_open_a_dialog() {
    let mut s = with_library("export ask;\nfunction ask(text) { return confirm(text) ? $.engineName : 'no'; }");
    run(&mut s, "#engine middle\nimport library.ask;\nvar askAgain = ask;\nexport askAgain;").unwrap();
    run(&mut s, "#engine library\nimport middle.askAgain;\nvar askThird = askAgain;\nexport askThird;").unwrap();
    run(&mut s, "#engine middle\nimport library.askThird;\nvar askFourth = askThird;\nexport askFourth;").unwrap();
    framed(&mut s, "import middle.askFourth;\nvc.log(askFourth('Go?'));");
    assert!(pump(&mut s).is_none(), "the run waits at the dialog");
    assert!(s.script_answer(DialogAnswer::Confirm(true)));
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!(["library"]));
}

#[test]
fn an_engine_in_use_cannot_be_called_back() {
    let mut s = with_library("export through, back;\nfunction back() { return 1; }\nfunction through() { return outer(); }");
    run(&mut s, "#engine middle\nexport outer;\nimport library.back;\nfunction outer() { return back(); }").unwrap();
    run(&mut s, "#engine library\nimport middle.outer;").unwrap();
    let caught =
        "import library.through;\nfunction get() { try { return through(); } catch (e) { return e.message; } }\nvc.log([get(), [1].map(get)[0]]);";
    let r = first(&mut s, caught);
    for message in r.as_array().unwrap() {
        assert!(message.as_str().unwrap().contains("\"library\" is running already"), "{r}");
    }
    assert_eq!(first(&mut s, "import middle.outer;\nvc.log(outer());"), json!(1), "a chain of engines works");
}

#[test]
fn an_internal_error_in_an_imported_function_drops_the_engine_it_ran_in() {
    let mut s = with_library("export spin;\nfunction spin() { while (true) {} }");
    framed(&mut s, "#engine caller\nvar mine = 1;\nimport library.spin;\nspin();");
    PANIC_IN_SLICE.with(|p| p.set(true));
    let r = s.script_pump().unwrap();
    PANIC_IN_SLICE.with(|p| p.set(false));
    assert!(r.is_err());
    s.script_frames = false;
    assert_eq!(names(&mut s), ["caller"]);
    assert_eq!(first(&mut s, "#engine caller\nvc.log(mine);"), json!(1));
    let e = error(&mut s, "#engine caller\nspin();");
    assert!(e.contains("there is no script engine named"), "{e}");
}

/// A panic in the called engine loses that engine only, whether the script's own code or a callback
/// of a built-in function made the call.
#[test]
fn a_panic_in_an_imported_function_keeps_the_engine_that_called_it() {
    for step in [CallStep::Ready, CallStep::Finish] {
        for call in ["give();", "[1].map(function () { return give(); });"] {
            let mut s = with_library("export give;\nfunction give() { return 1; }");
            run(&mut s, "#engine caller\nvar mine = 1;\nimport library.give;").unwrap();
            PANIC_IN_CALL.set(Some(step));
            let e = error(&mut s, &format!("#engine caller\nmine = 2;\n{call}"));
            assert_eq!(PANIC_IN_CALL.take(), None, "{step:?} {call}: no call was made");
            assert!(e.contains("the called engine failed"), "{step:?} {call}: {e}");
            assert_eq!(names(&mut s), ["caller"], "{step:?} {call}");
            assert_eq!(first(&mut s, "#engine caller\nvc.log([mine, $.engineName]);"), json!([2, "caller"]), "{step:?} {call}");
        }
    }
}

/// What a called function used before it panicked counts as the run's.
#[test]
fn a_panic_in_a_callback_counts_the_fuel_the_imported_function_used() {
    let mut s = with_library("export spin;\nfunction spin() { for (var i = 0; i < 10000; i++) {} }");
    PANIC_IN_CALL.set(Some(CallStep::Finish));
    let e = error(&mut s, "import library.spin;\n[1].map(function () { spin(); });");
    assert!(e.contains("the called engine failed"), "{e}");
    let used = s.script_report().unwrap()["fuelUsed"].as_u64().unwrap();
    assert!(used > 10_000, "{used}");
}

/// The report lists the rejections an imported function left without a handler with the run's own.
#[test]
fn the_report_lists_the_unhandled_rejections_of_an_imported_function() {
    let dir = vectorcraft_testkit::TempDir::new("script-engine-names-rejections");
    let library = dir.join("library.js");
    std::fs::write(&library, "#engine library\nexport reject;\nfunction reject() {\n  Promise.reject('theirs');\n}").unwrap();
    let mut s = Session::new();
    s.execute("script.run", &json!({"path": library.to_string_lossy()})).unwrap();
    let r = run(&mut s, "import library.reject;\nreject();\nreject();").unwrap();
    assert_eq!(r["unhandledRejectionCount"], 2, "{r}");
    let first = &r["unhandledRejections"][0];
    assert_eq!((&first["message"], &first["line"]), (&json!("theirs"), &json!(4)), "{r}");
    assert!(first["file"].as_str().unwrap().ends_with("library.js"), "{r}");
}

#[test]
fn the_report_places_rejections_from_files_loaded_by_imported_functions() {
    let dir = vectorcraft_testkit::TempDir::new("script-engine-names-eval-rejections");
    let library = dir.join("library.js");
    let caller = dir.join("caller.js");
    std::fs::write(&library, "#engine library\nexport reject;\nfunction reject() { $.evalFile('reject.js'); }").unwrap();
    std::fs::write(&caller, "import library.reject;\nreject();\nreject();").unwrap();
    std::fs::write(dir.join("reject.js"), "\n\nPromise.reject('from file');\n").unwrap();
    let mut s = Session::new();
    s.execute("script.run", &json!({"path": library.to_string_lossy()})).unwrap();
    let r = s.execute("script.run", &json!({"path": caller.to_string_lossy()})).unwrap();
    assert_eq!(r["unhandledRejectionCount"], 2, "{r}");
    let rejections = r["unhandledRejections"].as_array().unwrap();
    assert_eq!(rejections.len(), 2, "{r}");
    for rejection in rejections {
        assert_eq!(rejection["line"], 3, "{r}");
        assert!(rejection["file"].as_str().unwrap().ends_with("reject.js"), "{r}");
    }
}

/// A rejection that a later call of the run gives a handler is not in the report.
#[test]
fn the_report_leaves_out_a_rejection_a_later_call_handles() {
    let dir = vectorcraft_testkit::TempDir::new("script-engine-names-handled");
    let library = dir.join("library.js");
    let source = "#engine library\nexport reject, handle;\nvar p;\nfunction reject() { p = Promise.reject('late'); }\n\
                  function handle() { p.catch(function () {}); }";
    std::fs::write(&library, source).unwrap();
    let mut s = Session::new();
    s.execute("script.run", &json!({"path": library.to_string_lossy()})).unwrap();
    let r = run(&mut s, "import library.*;\nreject();\nhandle();").unwrap();
    assert!(r.get("unhandledRejections").is_none(), "{r}");
    let r = run(&mut s, "import library.*;\nreject();\n[1].map(function () { handle(); });\nreject();").unwrap();
    assert_eq!(r["unhandledRejectionCount"], 1, "{r}");
}
