//! Async functions and `await` in realms with [`Options::es2017`].

use super::*;

fn realm() -> Realm {
    Realm::with_options(Options { es2017: true, ..Options::default() }, Limits::default())
}

/// Runs `src`, which writes to the global `log`, and gives `log` after the jobs ran.
fn log(src: &str) -> String {
    let mut r = realm();
    if let Err(e) = r.run(&format!("var log = [];\n{src}")) {
        panic!("{src}\n{e:?}");
    }
    match r.run("log.join(' ')") {
        Ok(JsValue::String(s)) => s,
        other => panic!("{src}: {other:?}"),
    }
}

fn syntax_error(r: &mut Realm, src: &str) {
    match r.run(src) {
        Err(e) if e.kind == RunErrorKind::Syntax => {}
        other => panic!("{src}: {other:?}"),
    }
}

#[test]
fn awaits_resume_in_the_job_order_promise_reactions_have() {
    let src = "async function f() { log.push('f1'); await null; log.push('f2'); await null; log.push('f3'); }\n\
               f();\n\
               Promise.resolve().then(function () { log.push('t1'); }).then(function () { log.push('t2'); });\n\
               log.push('sync');";
    assert_eq!(log(src), "f1 sync f2 t1 f3 t2");
}

#[test]
fn the_function_returns_a_promise_its_return_resolves_and_its_throw_rejects() {
    let src = "async function ok(x) { return x + 1; }\n\
               async function bad() { throw new TypeError('no'); }\n\
               var p = ok(1); log.push(p instanceof Promise);\n\
               p.then(function (v) { log.push('ok ' + v); });\n\
               bad().then(null, function (e) { log.push(e instanceof TypeError); });";
    assert_eq!(log(src), "true ok 2 true");
}

#[test]
fn a_rejected_await_throws_where_it_stands_and_finally_runs_after_an_await() {
    let src = "async function f() {\n\
                 try { await Promise.reject('r'); log.push('not here'); }\n\
                 catch (e) { log.push('caught ' + e); }\n\
                 finally { await 1; log.push('finally'); }\n\
                 return 'end';\n\
               }\n\
               f().then(function (v) { log.push(v); });";
    assert_eq!(log(src), "caught r finally end");
    let rethrow = "async function g() { try { await Promise.reject(new Error('x')); } finally { log.push('cleanup'); } }\n\
                   g().catch(function (e) { log.push('rejected ' + e.message); });";
    assert_eq!(log(rethrow), "cleanup rejected x");
}

#[test]
fn arrows_expressions_and_methods_can_be_async() {
    let src = "var a = async x => (await x) * 2;\n\
               var b = async (x, y) => { return await x + y; };\n\
               var c = async function named() { return typeof named; };\n\
               var o = { async m(v) { return this.k + await v; }, k: 'k' };\n\
               Promise.all([a(2), b(Promise.resolve(1), 2), c(), o.m('v')]).then(function (r) { log.push(r.join(',')); });";
    assert_eq!(log(src), "4,3,function,kv");
}

#[test]
fn a_comma_may_follow_an_arrow_functions_last_parameter_but_not_a_rest_parameter() {
    let src = "var f = async (x,) => x; var g = async (x, ...xs) => xs.length; var h = (a, b,) => a + b;\n\
               var async = function () { return arguments.length; }; log.push(async(...[1, 2],));\n\
               Promise.all([f(1), g(1, 2, 3), h(1, 2), h.length]).then(function (r) { log.push(r.join(',')); });";
    assert_eq!(log(src), "2 1,2,3,2");
    let mut r = realm();
    for src in ["async (...xs,) => xs", "async (a, ...xs,) => xs", "(...xs,) => xs", "(a, ...xs,) => xs", "(a,);", "(a, b,);"] {
        syntax_error(&mut r, src);
    }
}

#[test]
fn async_functions_are_not_constructors_and_have_no_prototype() {
    let src = "async function f() {}\n\
               log.push(f.hasOwnProperty('prototype'));\n\
               try { new f(); } catch (e) { log.push(e instanceof TypeError); }\n\
               var AF = Object.getPrototypeOf(f).constructor;\n\
               log.push(AF !== Function, typeof AF, Object.getPrototypeOf(AF) === Function);\n\
               log.push(typeof this.AsyncFunction);\n\
               var g = AF('a', 'return await a;');\n\
               log.push(Object.getPrototypeOf(g) === Object.getPrototypeOf(f));\n\
               g(5).then(function (v) { log.push(v); });\n\
               log.push(String(async function h() { await 0; }));";
    assert_eq!(log(src), "false true true function true undefined true async function h() { await 0; } 5");
}

#[test]
fn reflect_construct_rejects_an_async_function_as_new_target() {
    let src = "async function f() {}\n\
               var ran = false;\n\
               function C() { ran = true; }\n\
               try { Reflect.construct(C, [], f); } catch (e) { log.push(e instanceof TypeError); }\n\
               log.push(ran);\n\
               try { Reflect.construct(C, [], new Proxy(f, {})); } catch (e) { log.push(e instanceof TypeError); }";
    assert_eq!(log(src), "true false true");
}

#[test]
fn async_function_inherits_from_the_built_in_function_after_a_script_replaced_its_constructor() {
    let mut r = Realm::new();
    assert_eq!(r.run("Function.prototype.constructor = {}; 0"), Ok(JsValue::Number(0.0)));
    r.add_es2015();
    r.set_es2017(true);
    let src = "var AF = Object.getPrototypeOf(async function () {}).constructor; Object.getPrototypeOf(AF) === Function && typeof AF.call";
    assert_eq!(r.run(src), Ok(JsValue::String("function".into())));
}

#[test]
fn with_e4x_async_before_a_double_colon_is_a_qualified_name() {
    let options = Options { es2017: true, e4x: true, ..Options::default() };
    assert!(parse("async::b", &options).is_ok());
    let mut r = Realm::with_options(options, Limits::default());
    let src = "var async = new Namespace('u'); var x = <a xmlns:p='u'><p:b>7</p:b><b>8</b></a>; String(x.async::b)";
    assert_eq!(r.run(src), Ok(JsValue::String("7".into())));
}

#[test]
fn await_is_an_identifier_outside_async_functions() {
    let src = "var await = 3; function f(await) { return await; } log.push(f(await));\n\
               var async = function (x) { return x; }; log.push(async(1));\n\
               async\nfunction g() {}\n\
               log.push(typeof g);";
    assert_eq!(log(src), "3 1 function");
    // A function in an async arrow function's parameters reads `await` as its own body does,
    // and an async function declared in a script may be named `await`.
    let nested = "var g = async (x = function () { return await; }) => x;\n\
                  var h = async (x = async function () { await 0; }) => x;\n\
                  async function await() { return 1; }\n\
                  log.push(typeof g, typeof h, typeof await);";
    assert_eq!(log(nested), "function function function");
    // An arrow function in an async arrow function's parameters reads `await` as its own body does.
    let arrow = "var await = 7; var f = async (cb = () => await) => cb(); f().then(function (v) { log.push(v); });";
    assert_eq!(log(arrow), "7");
    let mut r = realm();
    syntax_error(&mut r, "async function f() { var await; }");
    syntax_error(&mut r, "async function f(await) {}");
    syntax_error(&mut r, "async function f(x = await 1) {}");
    syntax_error(&mut r, "function f() { await 1; }");
    syntax_error(&mut r, "if (1) async function f() {}");
    syntax_error(&mut r, "async (x = await 1) => x");
    syntax_error(&mut r, "async\n(x) => x");
    syntax_error(&mut r, "async (a = (...await) => {}) => {}");
}

#[test]
fn a_suspended_function_survives_a_collection_and_an_unreachable_one_is_freed() {
    let mut r = realm();
    r.run(
        "var resume; var gate = new Promise(function (res) { resume = res; });\n\
           var out = [];\n\
           async function f() { var local = { n: 41 }; var v = await gate; out.push(local.n + v); }\n\
           f();",
    )
    .unwrap();
    r.interp().collect_garbage();
    r.run("resume(1);").unwrap();
    assert_eq!(r.run("out.join()").unwrap(), JsValue::String("42".into()));
    // A function waiting on a promise nothing can settle is collected with it.
    r.interp().collect_garbage();
    let before = r.interp().heap.live_cells();
    r.run("(function () { async function w() { var big = []; for (var i = 0; i < 200; i++) big.push({ i: i }); await new Promise(function () {}); } w(); })();")
        .unwrap();
    r.interp().collect_garbage();
    let after = r.interp().heap.live_cells();
    assert!(after < before + 50, "{before} {after}");
}

#[test]
fn a_run_that_ends_with_awaits_pending_ends_cleanly() {
    let mut r = realm();
    let v = r.run("async function f() { await new Promise(function () {}); return 1; } f(); 'done'").unwrap();
    assert_eq!(v, JsValue::String("done".into()));
    assert!(!r.is_running());
    assert_eq!(r.run("1 + 1").unwrap(), JsValue::Number(2.0));
}

#[test]
fn async_function_prototype_has_its_to_string_tag() {
    let src = "var AFP = Object.getPrototypeOf(async function () {});\n\
               var d = Object.getOwnPropertyDescriptor(AFP, Symbol.toStringTag);\n\
               log.push(d.value, d.writable, d.enumerable, d.configurable, Object.prototype.toString.call(async function () {}));";
    assert_eq!(log(src), "AsyncFunction false false true [object AsyncFunction]");
}

#[test]
fn a_class_extends_async_function_and_its_instances_inherit_from_the_class() {
    // CreateDynamicFunction takes the prototype from `new.target` (ECMA-262 2017 section
    // 19.2.1.1.1).
    let src = "var AF = Object.getPrototypeOf(async function () {}).constructor;\n\
               class X extends AF { tag() { return 'x'; } }\n\
               var f = new X('a', 'return a + 1');\n\
               log.push(Object.getPrototypeOf(f) === X.prototype, f instanceof AF, f.tag(), Object.prototype.toString.call(f));\n\
               f(1).then(function (v) { log.push(v); });";
    assert_eq!(log(src), "true true x [object AsyncFunction] 2");
    // The source is parsed before `new.target.prototype` is read.
    let order = "var AF = Object.getPrototypeOf(async function () {}).constructor;\n\
                 var NT = new Proxy(function () {}, { get: function (t, k) { if (k === 'prototype') log.push('read'); return t[k]; } });\n\
                 try { Reflect.construct(AF, ['(('], NT); } catch (e) { log.push(e instanceof SyntaxError); }";
    assert_eq!(log(order), "true");
}

#[test]
fn an_await_stays_within_the_heap_limit() {
    // The activation, its two reactions, the derived promise and the suspended frame's bytes all
    // fit in the heap limit, or the run stops at the `await`. The frame waits with 40 operands on
    // a promise that never settles, so its bytes stay charged after the run. A suspension that
    // went past the limit would be stopped only later, at the end of the run, so the largest
    // heap that still stops the run must stop it at the `await`.
    let operands: String = (0..40).map(|i| format!("{i}, ")).collect();
    let setup =
        format!("var gate = new Promise(function () {{}}); function g() {{ return 0; }} async function f() {{ return g({operands}await gate); }} 0");
    let setup = setup.as_str();
    let await_column = setup.find("await gate").map(|i| i + 1);
    let run = "f(); 0";
    let mut measure = realm();
    assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
    let base = measure.collect_garbage();
    assert_eq!(measure.run(run), Ok(JsValue::Number(0.0)));
    let need = measure.interp().settled_heap_bytes().saturating_sub(base) + 1024;
    let mut last_stop = None;
    let mut over = Vec::new();
    for spare in (0..=need).step_by(4) {
        let mut r = realm();
        assert_eq!(r.run(setup), Ok(JsValue::Number(0.0)));
        let heap_bytes = r.collect_garbage() + spare;
        r.set_limits(Limits { heap_bytes, ..Limits::default() });
        let out = r.run(run);
        match &out {
            Ok(JsValue::Number(_)) => {}
            Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Heap) => last_stop = Some((spare, e.line, e.column)),
            other => panic!("{spare}: {other:?}"),
        }
        let bytes = r.interp().settled_heap_bytes();
        if out.is_ok() && bytes > heap_bytes {
            over.push((spare, bytes - heap_bytes));
        }
    }
    assert!(over.is_empty(), "runs that suspended past the limit (spare bytes, bytes over): {over:?}");
    let Some((spare, line, column)) = last_stop else { panic!("no limit stopped the run") };
    assert_eq!((line, usize::try_from(column).ok()), (1, await_column), "the run with {spare} spare bytes stopped away from the await");
}

/// The fewest frames with which `src` runs to its end.
fn fewest_frames(src: &str) -> usize {
    for frames in 1..64 {
        let mut r = Realm::with_options(Options { es2017: true, ..Options::default() }, Limits { frames, ..Limits::default() });
        if r.run(src).is_ok() {
            return frames;
        }
    }
    panic!("{src} did not run");
}

#[test]
fn a_then_getter_on_a_returned_value_runs_after_the_async_frame_ends() {
    let setup = "function rec(n) { return n ? rec(n - 1) : 0; }\n\
                 var o = { get then() { rec(5); return undefined; } };\n";
    let direct = fewest_frames(&format!("{setup}o.then; 0"));
    let returned = fewest_frames(&format!("{setup}async function f() {{ return o; }} f(); 0"));
    assert_eq!(returned, direct);
    // Returning the function's own promise rejects it with a TypeError.
    let own = "async function f() { await 0; return p; } var p = f(); p.catch(function (e) { log.push(e instanceof TypeError); });";
    assert_eq!(log(own), "true");
}

#[test]
fn an_async_arrow_head_reads_patterns_with_defaults_and_rejects_a_shorthand_await() {
    let src = "var f = async ({a = 1}) => a; var g = async ({await: x}) => x; var h = async ([b = 2]) => b;\n\
               Promise.all([f({}), g({ await: 3 }), h([])]).then(function (r) { log.push(r.join(',')); });";
    assert_eq!(log(src), "1,3,2");
    let mut r = realm();
    syntax_error(&mut r, "var async = function () {}; async({a = 1});");
    syntax_error(&mut r, "async ({await}) => 0");
    syntax_error(&mut r, "async ({a = await}) => 0");
}

#[test]
fn each_resume_takes_fuel() {
    let mut r = realm();
    r.set_limits(Limits { fuel: 20_000, ..Limits::default() });
    let e = r.run("async function f() { for (;;) await 0; } f();").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel));
}

#[test]
fn es5_and_extendscript_realms_do_not_read_async_functions() {
    let mut es2015 = Realm::with_options(Options { es2015: true, ..Options::default() }, Limits::default());
    syntax_error(&mut es2015, "async function f() {}");
    assert_eq!(es2015.run("var async = 1, await = 2; async + await").unwrap(), JsValue::Number(3.0));
    syntax_error(&mut Realm::with_options(Options::default(), Limits::default()), "async function f() {}");
    syntax_error(&mut Realm::new(), "var f = async () => 1;");
}

/// Starts `src` in a realm with `start`, calls `change` once the run has paused, runs it to its
/// end, and gives the run's value and the realm's options after it.
fn run_changing_language(src: &str, start: Options, change: impl FnOnce(&mut Realm)) -> (Result<JsValue, RunError>, Options) {
    let mut realm = Realm::with_options(start, Limits::default());
    if let Err(e) = realm.start(src) {
        return (Err(e), realm.interp().options.clone());
    }
    match realm.advance(20) {
        Ok(crate::Progress::Paused) => {}
        other => panic!("{other:?}"),
    }
    change(&mut realm);
    loop {
        match realm.advance(1000) {
            Ok(crate::Progress::Done(v)) => return (Ok(v), realm.interp().options.clone()),
            Ok(_) => {}
            Err(e) => return (Err(e), realm.interp().options.clone()),
        }
    }
}

#[test]
fn language_changes_during_a_run_apply_after_it_in_the_order_they_were_made() {
    let src = "for (var i = 0; i < 200; i++) {} eval('(async function () {})'); 1";
    let es2017 = Options { es2017: true, ..Options::default() };
    let es2015 = Options { es2015: true, ..Options::default() };
    let (v, o) = run_changing_language(src, es2017.clone(), |r| r.set_es2017(false));
    assert_eq!(v, Ok(JsValue::Number(1.0)), "the run keeps async functions for the code it evaluates");
    assert!(o.es2015 && !o.es2017, "{o:?}");
    let (v, o) = run_changing_language(src, es2017.clone(), |r| {
        r.set_es2015(false);
        r.set_es2017(true);
    });
    assert_eq!(v, Ok(JsValue::Number(1.0)));
    assert!(o.es2015 && o.es2017, "the later call wins: {o:?}");
    let (v, o) = run_changing_language(src, es2017, |r| {
        r.set_es2017(true);
        r.set_es2015(false);
    });
    assert_eq!(v, Ok(JsValue::Number(1.0)));
    assert!(!o.es2015 && !o.es2017, "turning es2015 off turns es2017 off: {o:?}");
    let (v, o) = run_changing_language("for (var i = 0; i < 200; i++) {} 1", es2015, |r| r.set_es2017(true));
    assert_eq!(v, Ok(JsValue::Number(1.0)));
    assert!(o.es2015 && o.es2017, "{o:?}");
}
