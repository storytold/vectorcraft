use proptest::prelude::*;

use crate::{JsValue, LimitKind, Limits, Options, Realm, RunError, RunErrorKind};

fn es_options() -> Options {
    Options { es2015: true, ..Options::default() }
}

fn es() -> Realm {
    Realm::with_options(es_options(), Limits::default())
}

fn run(src: &str) -> JsValue {
    match es().run(src) {
        Ok(v) => v,
        Err(e) => panic!("{src}\n{e:?}"),
    }
}

fn truth(src: &str) {
    assert_eq!(run(src), JsValue::Bool(true), "{src}");
}

#[test]
fn nested_blocks_retain_one_var_name_entry_per_declaration() {
    let declarations = (0..1_000).map(|i| format!("v{i}={i}")).collect::<Vec<_>>().join(",");
    let source = format!("{}var {declarations};{}v999", "{".repeat(64), "}".repeat(64));
    crate::parser::SCOPE_VAR_PEAK.with(|peak| peak.set(0));
    assert_eq!(run(&source), JsValue::Number(999.0));
    let peak = crate::parser::SCOPE_VAR_PEAK.with(std::cell::Cell::get);
    assert_eq!(peak, 1_000, "retained entries for 1,000 names");
}

#[test]
fn nested_var_names_keep_lexical_conflicts_and_function_boundaries() {
    for source in ["{ { var x; } let x; }", "{ let x; { var x; } }", "function f() { { var x; } let x; }"] {
        syntax(source);
    }
    truth("{ function f() { var x; } let x = 3; if (x !== 3) throw 1; } true");
    truth("{ { var x; } { let x = 3; if (x !== 3) throw 1; } } true");
}

fn string(src: &str) -> String {
    match run(src) {
        JsValue::String(s) => s,
        other => panic!("{src}: {other:?}"),
    }
}

/// The script throws an error whose message starts with `name`.
fn throws(src: &str, name: &str) {
    match es().run(src) {
        Err(RunError { kind: RunErrorKind::Thrown, message, .. }) => assert!(message.starts_with(name), "{src}: {message}"),
        other => panic!("{src}: {other:?}"),
    }
}

/// The script does not parse.
fn syntax(src: &str) {
    match es().run(src) {
        Err(RunError { kind: RunErrorKind::Syntax, .. }) => {}
        other => panic!("{src}: {other:?}"),
    }
}

// ---- let and const ----

#[test]
fn let_and_const_are_scoped_to_their_block() {
    truth("let x = 1; { let x = 2; } x === 1");
    truth("var r = []; { const c = 3; r.push(c); } r[0] === 3 && typeof c === 'undefined'");
    truth("function f() { if (true) { let y = 5; } return typeof y; } f() === 'undefined'");
    truth("let a = 1, b = a + 1; b === 2");
    truth("switch (0) { case 0: let s = 6; case 1: s += 1; } typeof s === 'undefined'");
    // The cases share one scope, so a case that skips the declaration finds the binding uninitialized.
    throws("switch (1) { case 0: let s = 0; break; case 1: s = 7; }", "ReferenceError");
    truth("try { throw 1 } catch (e) { let e2 = e + 1; } typeof e2 === 'undefined'");
}

#[test]
fn a_binding_is_unusable_before_its_declaration_runs() {
    throws("x; let x = 1;", "ReferenceError");
    throws("{ x = 2; let x; }", "ReferenceError");
    throws("typeof x; const x = 1;", "ReferenceError");
    throws("function f() { return v; } f(); let v = 1;", "ReferenceError");
    throws("let q = q;", "ReferenceError");
    throws("for (let k in k) {}", "ReferenceError");
    // A declaration without an initializer initializes to undefined where it stands.
    truth("let u; u === undefined");
    // A function that runs after the declaration sees the binding.
    truth("function g() { return w; } let w = 4; g() === 4");
}

#[test]
fn assigning_a_const_is_a_type_error_in_any_code() {
    throws("const c = 1; c = 2;", "TypeError");
    throws("'use strict'; const c = 1; c = 2;", "TypeError");
    throws("const c = 1; c++;", "TypeError");
    throws("const c = 1; c += 1;", "TypeError");
    throws("for (const i = 0; i < 2; i++) {}", "TypeError");
    truth("const o = {}; o.x = 1; o.x === 1");
}

#[test]
fn redeclarations_and_bad_declarations_are_syntax_errors() {
    syntax("let a; let a;");
    syntax("let a; var a;");
    syntax("var a; let a;");
    syntax("const a = 1; function a() {}");
    syntax("{ let a; { var a; } }");
    syntax("function f(p) { let p; }");
    syntax("try {} catch (e) { let e; }");
    syntax("const c;");
    syntax("let let = 1;");
    syntax("let [a];");
    syntax("let [let] = [1];");
    syntax("let [a, a] = [1, 2];");
    syntax("try {} catch ([e]) { let e; }");
    syntax("'use strict'; { function f() {} function f() {} }");
    syntax("for (let x = 1 in {}) {}");
    syntax("if (1) let x = 1;");
    // No statement starts with `let [`, in a statement list or in the body of an `if` or a loop.
    for body in ["if (true) let[0];", "if (false) ; else let[0];", "while (false) let[0];", "for (;false;) let[0];", "lbl: let[0];"] {
        syntax(&format!("var let = [1]; {body}"));
    }
    // Outside strict mode code `let` is still a name where no declaration can start.
    truth("var let = 3; let === 3");
    truth("var let = [1]; var r; if (true) (let[0]); if (true) r = let[0]; r === 1");
    truth("var let = [2]; if (true) let\n; let.length === 1");
    // ECMAScript 5.1 reads it as a property read.
    assert_eq!(Realm::new().run("var let = [1]; if (true) let[0];"), Ok(JsValue::Number(1.0)));
    truth("{ function f() { return 1; } function f() { return 2; } } f() === 2");
    // A labeled function in a block declares its name in the block.
    syntax("{ let f; label: function f() {} }");
    truth("function g() { var f; L: function f() {} return typeof f; } g() === 'function'");
    // A method's parameter names are unique outside strict mode code too.
    syntax("({ m(x, x) {} })");
    truth("function f(x, x) { return x; } f(1, 2) === 2");
}

#[test]
fn a_let_loop_gives_each_iteration_its_own_binding() {
    truth("var fs = []; for (let i = 0; i < 3; i++) { fs.push(function() { return i; }); } fs[0]() === 0 && fs[1]() === 1 && fs[2]() === 2");
    truth("var fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i); i += 0; } fs.map(function(f) { return f(); }).join() === '0,1,2'");
    truth("var fs = []; for (let k in {a: 1, b: 2}) { fs.push(function() { return k; }); } fs[0]() === 'a' && fs[1]() === 'b'");
    truth("var fs = []; for (const k in {a: 1, b: 2}) { fs.push(() => k); } fs[0]() + fs[1]() === 'ab'");
    // `continue` and `break` leave the iteration's environment.
    truth("var s = 0; for (let i = 0; i < 5; i++) { if (i === 1) continue; if (i === 3) break; s += i; } s === 2");
    truth("var s = ''; for (let k in {a: 1, b: 2, c: 3}) { if (k === 'b') continue; s += k; } s === 'ac'");
    truth("var i = 'outer'; for (let i = 0; i < 1; i++) {} i === 'outer'");
}

#[test]
fn functions_declared_in_blocks_are_scoped_to_the_block() {
    truth("'use strict'; { function f() { return 1; } } typeof f === 'undefined'");
    // Outside strict mode code the name is also a variable, assigned when the declaration runs.
    truth("var before = typeof f; { function f() { return 1; } } before === 'undefined' && f() === 1");
    truth("{ let x = 2; function g() { return x; } } g() === 2");
    truth("function h() { if (true) { function inner() { return 'i'; } } return inner(); } h() === 'i'");
    // Only a `let` or `const` around the declaration, a function declared in a block around it, or
    // a parameter keeps the name from being a variable.
    truth("var f; { function f() { return 1; } { function f() { return 2; } } } f() === 1");
    // A function standing alone as an `if` branch is in a block of its own.
    truth("var f; { function f() { return 1; } if (true) function f() { return 2; } } f() === 1");
    truth("var f; if (true) function f() { return 2; } else function f() { return 3; } f() === 2");
    // A labeled function in a block is made when the block is entered.
    truth("{ var result = typeof lf; L: function lf() {} } result === 'function'");
    truth("function f() { { let g; } { function g() {} } return typeof g; } f() === 'function'");
    truth("function f() { let g = 1; { function g() {} } return g; } f() === 1");
    truth("function f() { { let g = 1; { function g() {} } } return typeof g; } f() === 'undefined'");
    truth("function f() { for (let g = 0; g < 1; g++) { function g() {} } return typeof g; } f() === 'undefined'");
    truth("function f(g) { { function g() {} } return g; } f(5) === 5");
    // Each declaration is judged on its own: one inside a `let` of the same name leaves the variable alone.
    truth("function f() { { function g() { return 1; } } { let g; { function g() { return 2; } } } return g(); } f() === 1");
    truth("{ function t() { return 1; } } { let t; { function t() { return 2; } } } t() === 1");
}

#[test]
fn a_block_function_inside_another_of_its_name_leaves_the_variable_alone() {
    truth("var f; { function f() { return 'outer'; } { function f() { return 'inner'; } } } f() === 'outer'");
    truth("function g() { { function f() { return 1; } { function f() { return 2; } } } return f(); } g() === 1");
}

#[test]
fn a_block_function_whose_variable_cannot_be_declared_stays_in_its_block() {
    // A block function of a script or of eval code gets no variable when a `let`, a `const` or a
    // block function out to the variable environment has its name, or when the global object
    // cannot take it (Annex B.3.3.2 and B.3.3.3); its block still has it, and a `var` of the name
    // is still a SyntaxError.
    let mut realm = es();
    assert_eq!(realm.run("let f = 1; 0"), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("var inner; { function f() { return 2; } inner = f(); } inner + f"), Ok(JsValue::Number(3.0)));
    assert!(is_thrown(&realm.run("{ function f() {} } var f;"), "SyntaxError"));
    assert_eq!(realm.run("(0, eval)('{ function f() { return 4; } }'); f"), Ok(JsValue::Number(1.0)));
    truth("function t() { let h = 1; { eval('{ function h() { return 2; } }'); } return h; } t() === 1");
    truth("function t() { let h = 1; eval('{ function h() {} }'); return h; } t() === 1");
    // A `catch` parameter does not stop the variable (Annex B.3.5).
    truth("try { throw 1; } catch (c) { eval('{ function c() { return 5; } }'); } c() === 5");
    let mut realm = es();
    assert_eq!(realm.run("var out; Object.preventExtensions(this); 0"), Ok(JsValue::Number(0.0)));
    let kept = realm.run("{ function n() { return 6; } out = n(); } out + typeof n");
    assert_eq!(kept, Ok(JsValue::String("6undefined".into())));
    assert_eq!(realm.run("(0, eval)('{ function m() { return 7; } out = m(); }'); out + typeof m"), Ok(JsValue::String("7undefined".into())));
}

#[test]
fn block_function_variables_look_up_each_top_level_function_name_once() {
    // 1,000 top-level functions and 1,000 block functions: each block function's variable is
    // decided with one lookup in the names gathered once, not by comparing it with every
    // top-level function.
    let top = (0..1_000).map(|i| format!("function t{i}() {{ return {i}; }}")).collect::<String>();
    let blocks = (0..1_000).map(|i| format!("{{ function b{i}() {{ return {i}; }} }}")).collect::<String>();
    crate::compiler::FUN_DECL_CHECKS.with(|c| c.set(0));
    assert_eq!(run(&format!("{top}{blocks}t999() + b999()")), JsValue::Number(1_998.0));
    let checks = crate::compiler::FUN_DECL_CHECKS.with(std::cell::Cell::get);
    assert_eq!(checks, 2_000, "top-level function names gathered and looked up for 1,000 block functions");
}

#[test]
fn a_block_function_in_eval_in_a_default_parameter_leaves_a_parameter_of_its_name_alone() {
    // A parameter between the eval code and its variable environment has the name, so the block
    // function gets no variable (Annex B.3.2.3) and the parameter keeps its value.
    truth("function f(a = eval('{ function a() {} }'), b = a) { return typeof b; } f() === 'undefined'");
    truth("function f(a = 1, b = eval('{ function a() {} }'), c = a) { return c + typeof a; } f() === '1number'");
    truth("function f(a = 2, b = eval('{ function a() {} }')) { return a; } f() === 2");
    // A name that no parameter has still gets the variable.
    truth("function f(x = eval('{ function a() { return 3; } }'), b = a) { return b(); } f() === 3");
}

#[test]
fn a_labelled_function_in_a_block_is_made_when_the_block_is_entered() {
    truth("let f = 0; { var value = f(); label: function f() { return 7; } } value === 7 && f === 0");
    truth("{ var early = g(); a: b: function g() { return 8; } } early === 8 && g() === 8");
    truth("label: function top() { return 1; } top() === 1");
    syntax("let f; label: function f() {}");
    syntax("label: function f() {} let f;");
    syntax("{ let f; label: function f() {} }");
}

#[test]
fn a_function_standing_alone_as_an_if_branch_has_a_block_of_its_own() {
    truth("var f; if (true) function f() { return f; } var saved = f; f = 0; saved() === saved");
    truth("var g; if (false) ; else function g() { return g; } var kept = g; g = 0; kept() === kept");
    truth("if (true) function h() { return 3; } h() === 3");
}

#[test]
fn global_lexical_bindings_stay_across_runs_and_cannot_be_redeclared() {
    let mut realm = es();
    assert_eq!(realm.run("let kept = 5; const fixed = 1; kept"), Ok(JsValue::Number(5.0)));
    assert_eq!(realm.run("kept + fixed"), Ok(JsValue::Number(6.0)));
    assert_eq!(realm.run("this.kept === undefined"), Ok(JsValue::Bool(true)));
    let again = realm.run("let kept = 6;");
    assert!(matches!(&again, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("SyntaxError")), "{again:?}");
    let var = realm.run("var fixed;");
    assert!(matches!(&var, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("SyntaxError")), "{var:?}");
    assert_eq!(realm.run("kept"), Ok(JsValue::Number(5.0)));
    let restricted = realm.run("let undefined = 1;");
    assert!(is_thrown(&restricted, "SyntaxError"), "{restricted:?}");
}

#[test]
fn a_script_stopped_at_a_limit_before_it_runs_leaves_no_global_lexical_bindings() {
    // The 200 functions take a unit of fuel each after the `let` is declared, so each of these
    // fuel limits stops the script before it runs. A second run with the default limits then
    // declares `pending` again; a thrown error once the script runs keeps the binding.
    let functions: String = (0..200).map(|k| format!("function f{k}() {{}} ")).collect();
    let src = format!("let pending = 1; {functions} pending");
    for fuel in (2..150).step_by(7) {
        let mut realm = Realm::with_options(es_options(), Limits { fuel, ..Limits::default() });
        let e = realm.run(&src).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel), "fuel {fuel}: {e:?}");
        realm.set_limits(Limits::default());
        assert_eq!(realm.run(&src), Ok(JsValue::Number(1.0)), "fuel {fuel}");
    }
    let mut realm = es();
    assert!(realm.run("let thrown = 1; throw 0;").is_err());
    let again = realm.run("let thrown = 2;");
    assert!(matches!(&again, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("SyntaxError")), "{again:?}");
}

#[test]
fn a_var_an_inherited_property_satisfied_does_not_stop_a_later_let() {
    let mut realm = Realm::new();
    assert_eq!(realm.run("Object.prototype.x = 1; true"), Ok(JsValue::Bool(true)));
    let first = realm.run("var x; delete Object.prototype.x && !this.hasOwnProperty('x')");
    assert_eq!(first, Ok(JsValue::Bool(true)));
    realm.set_es2015(true);
    assert_eq!(realm.run("let x = 2; x"), Ok(JsValue::Number(2.0)));
    // A `var` that made an own property still stops one.
    assert_eq!(realm.run("var y; true"), Ok(JsValue::Bool(true)));
    let again = realm.run("let y = 1;");
    assert!(matches!(&again, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("SyntaxError")), "{again:?}");
}

#[test]
fn a_script_stopped_at_the_heap_limit_declares_no_global_lexical_name() {
    // The `let` names and the variables each fit in the heap at some limits, but not together.
    // A run that stops at the heap limit adds none of the names, so the same script runs once the
    // limit is raised.
    let names = |prefix: &str| (0..100).map(|i| format!("{prefix}{i:0>60}")).collect::<Vec<_>>().join(", ");
    let src = format!("let {} = 1; var {}; 0", names("l"), names("v"));
    let mut measure = Realm::with_options(es_options(), Limits::default());
    measure.interp().collect_garbage();
    let base = measure.interp().heap.bytes;
    let mut stopped = 0;
    for extra in (0..200).map(|k| k * 512) {
        let heap_bytes = base + extra;
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
        match realm.run(&src) {
            Ok(v) => assert_eq!(v, JsValue::Number(0.0), "{heap_bytes}"),
            Err(e) => {
                assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{heap_bytes}: {e:?}");
                stopped += 1;
                realm.set_limits(Limits::default());
                assert_eq!(realm.run(&src), Ok(JsValue::Number(0.0)), "{heap_bytes}: run again");
            }
        }
    }
    assert!(stopped > 0, "no limit stopped the script");
}

#[test]
fn functions_from_earlier_runs_see_later_global_lexical_bindings() {
    let mut realm = Realm::new();
    let first = realm.run("function read() { return x; } function call(f) { return f(); }");
    assert!(first.is_ok(), "{first:?}");
    let made = realm.run("(0, eval)('function viaEval() { return x; }'); var made = new Function('return x');");
    assert!(made.is_ok(), "{made:?}");
    realm.set_es2015(true);
    assert_eq!(realm.run("let x = 7; read() + call(() => x) + viaEval() + made()"), Ok(JsValue::Number(28.0)));
    realm.set_es2015(false);
    assert_eq!(realm.run("function later() { return x; } later() + read()"), Ok(JsValue::Number(14.0)));
}

#[test]
fn a_function_eval_declares_on_the_global_object_sees_global_lexical_bindings() {
    // Without the option, eval code's functions close over its variable environment; on the
    // global object that is the global scope, which holds the scripts' `let` and `const` names.
    let mut realm = es();
    assert_eq!(realm.run("let x = 7; 0"), Ok(JsValue::Number(0.0)));
    realm.set_es2015(false);
    // The `with` object's `x` would be read if the function closed over the eval's lexical
    // environment.
    assert_eq!(realm.run("with ({ x: 99 }) { eval('function read() { return x; }'); } read()"), Ok(JsValue::Number(7.0)));
    // In a function, the variable environment is the function's own, which holds its `var x`.
    let local = "function g() { var x = 8; with ({ x: 99 }) { eval('function inner() { return x; }'); } return inner(); } g()";
    assert_eq!(realm.run(local), Ok(JsValue::Number(8.0)));
}

#[test]
fn eval_without_the_option_cannot_redeclare_an_earlier_runs_let() {
    // An earlier run's `let` stays a `let` when the option is turned off: an eval `var` or
    // function of the same name is a `SyntaxError`, and the binding keeps its value.
    let mut realm = es();
    assert_eq!(realm.run("let x = 1; 0"), Ok(JsValue::Number(0.0)));
    realm.set_es2015(false);
    for src in ["eval('var x = 2')", "eval('function x() {}')", "(0, eval)('var x = 2')"] {
        let r = realm.run(src);
        assert!(is_thrown(&r, "SyntaxError"), "{src}: {r:?}");
    }
    assert_eq!(realm.run("x === 1 && !this.hasOwnProperty('x')"), Ok(JsValue::Bool(true)));
    // A name no `let` holds is still declared.
    assert_eq!(realm.run("eval('var y = 3'); y"), Ok(JsValue::Number(3.0)));
}

#[test]
fn a_global_var_makes_its_own_property_over_an_inherited_one() {
    // ECMA-262 2015 section 8.1.1.4.17 reads the global object's own property, so `var` makes a
    // new one even when the global object inherits the name.
    let mut realm = es();
    assert_eq!(realm.run("Object.prototype.inherited = 1; Object.prototype.viaEval = 2; 0"), Ok(JsValue::Number(0.0)));
    let own = "var inherited; (0, eval)('var viaEval'); this.hasOwnProperty('inherited') && inherited === undefined \
               && this.hasOwnProperty('viaEval') && viaEval === undefined";
    assert_eq!(realm.run(own), Ok(JsValue::Bool(true)));
    // Without the option, the inherited property counts as declared (ECMA-262 5.1 section 10.5).
    let mut realm = Realm::new();
    assert_eq!(realm.run("Object.prototype.inherited = 1; 0"), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("var inherited; !this.hasOwnProperty('inherited') && inherited === 1"), Ok(JsValue::Bool(true)));
}

#[test]
fn a_var_an_inherited_property_declared_does_not_stop_a_later_let() {
    // Without the option, `var x` uses the inherited `x` and makes no own property, so a later
    // run with the option may declare `x` with `let`.
    let mut realm = Realm::new();
    assert_eq!(realm.run("Object.prototype.x = 1; 0"), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("var x; delete this.x"), Ok(JsValue::Bool(true)));
    realm.set_es2015(true);
    assert_eq!(realm.run("let x = 2; x"), Ok(JsValue::Number(2.0)));
}

#[test]
fn a_global_function_that_cannot_be_declared_declares_nothing() {
    let mut realm = es();
    let failed = realm.run("let retained = 1; function undefined() {}");
    assert!(matches!(&failed, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("TypeError")), "{failed:?}");
    assert_eq!(realm.run("typeof retained"), Ok(JsValue::String("undefined".into())));
    assert_eq!(realm.run("let retained = 2; retained"), Ok(JsValue::Number(2.0)));
}

#[test]
fn a_global_variable_that_cannot_be_declared_declares_nothing() {
    // A global object that is not extensible takes no new variable (ECMA-262 2015 sections 15.1.8
    // and 18.2.1.2, CanDeclareGlobalVar), and nothing else the code declares is declared.
    let mut realm = es();
    assert_eq!(realm.run("var kept = 1; Object.preventExtensions(this); 0"), Ok(JsValue::Number(0.0)));
    for decl in ["let pending = 1; var missing;", "eval('var missing;')", "(0, eval)('var missing;')"] {
        let failed = realm.run(decl);
        assert!(
            matches!(&failed, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("TypeError")),
            "{decl}: {failed:?}"
        );
    }
    assert_eq!(realm.run("typeof pending === 'undefined' && !this.hasOwnProperty('missing')"), Ok(JsValue::Bool(true)));
    assert_eq!(realm.run("var kept = 2; kept"), Ok(JsValue::Number(2.0)));
}

#[test]
fn a_global_function_is_judged_by_the_global_objects_own_property() {
    // ECMA-262 2015 sections 8.1.1.4.16 and 8.1.1.4.18 read the global object's own property, so
    // a fixed property the global object inherits does not stop the declaration.
    let mut realm = es();
    let setup = "Object.defineProperty(Object.prototype, 'fixed', { value: 1 }); \
                 Object.defineProperty(Object.prototype, 'getter', { get: function () { return 1; } }); 0";
    assert_eq!(realm.run(setup), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("function fixed() { return 2; } function getter() { return 3; } fixed() + getter()"), Ok(JsValue::Number(5.0)));
    let own = "var d = Object.getOwnPropertyDescriptor(this, 'fixed'); d.writable && d.enumerable && !d.configurable && ({}).fixed === 1";
    assert_eq!(realm.run(own), Ok(JsValue::Bool(true)));
    // A global object that is not extensible takes no new function, inherited name or not, and
    // a function declared next to one it cannot take is not declared either.
    let mut realm = es();
    assert_eq!(realm.run(&format!("{setup}; var kept = 1; Object.preventExtensions(this); 0")), Ok(JsValue::Number(0.0)));
    for decl in [
        "function fixed() {}",
        "function fresh() {}",
        "(0, eval)('function fixed() {}')",
        "(0, eval)('function fresh() {}')",
        "(0, eval)('function kept() {} function fresh() {}')",
    ] {
        let failed = realm.run(decl);
        assert!(
            matches!(&failed, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("TypeError")),
            "{decl}: {failed:?}"
        );
    }
    assert_eq!(realm.run("this.hasOwnProperty('fixed') || this.hasOwnProperty('fresh') || kept !== 1"), Ok(JsValue::Bool(false)));
}

fn is_thrown(result: &Result<JsValue, RunError>, name: &str) -> bool {
    matches!(result, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with(name))
}

#[test]
fn a_global_var_stops_a_later_let_even_on_a_configurable_property() {
    // ECMA-262 2015 section 15.1.8 checks the names global `var` declarations made, not only the
    // property attributes.
    let mut realm = es();
    assert_eq!(realm.run("this.x = 1; this.y = 1; 0"), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("var x; 0"), Ok(JsValue::Number(0.0)));
    let again = realm.run("let x = 2;");
    assert!(is_thrown(&again, "SyntaxError"), "{again:?}");
    // A property no `var` declared still takes a `let`.
    assert_eq!(realm.run("let y = 2; y"), Ok(JsValue::Number(2.0)));
    // A variable eval code declared can be deleted, and then its name takes a `let`.
    assert_eq!(realm.run("(0, eval)('var z = 1'); 0"), Ok(JsValue::Number(0.0)));
    assert!(is_thrown(&realm.run("let z;"), "SyntaxError"));
    assert_eq!(realm.run("delete z"), Ok(JsValue::Bool(true)));
    assert_eq!(realm.run("let z = 3; z"), Ok(JsValue::Number(3.0)));
    // Deleting the property itself, not through the global environment, keeps the record
    // (ECMA-262 2015 sections 12.5.3.2 and 8.1.1.4.7).
    // Deleting the global object's property, not the variable, leaves the name declared
    // (ECMA-262 2015 section 8.1.1.4.7 runs only for `delete w`).
    assert_eq!(realm.run("(0, eval)('var w = 1'); delete this.w"), Ok(JsValue::Bool(true)));
    let after_property = realm.run("let w = 4; w");
    assert!(is_thrown(&after_property, "SyntaxError"), "{after_property:?}");
    assert_eq!(realm.run("(0, eval)('var v = 1'); with (this) delete v"), Ok(JsValue::Bool(true)));
    let after_with = realm.run("let v = 4; v");
    assert!(is_thrown(&after_with, "SyntaxError"), "{after_with:?}");
    assert_eq!(realm.run("(0, eval)('var u = 1'); with (this) { delete u; }"), Ok(JsValue::Bool(true)));
    assert!(is_thrown(&realm.run("let u = 5;"), "SyntaxError"));
    // Deleting a name the global object only inherits deletes no variable.
    assert_eq!(realm.run("(0, eval)('var t = 1'); delete this.t; Object.prototype.t = 2; delete t"), Ok(JsValue::Bool(true)));
    assert!(is_thrown(&realm.run("let t = 6;"), "SyntaxError"));
}

#[test]
fn a_5_1_var_on_an_inherited_name_is_not_a_global_var() {
    // The 5.1 edition's `var` on a name the global object only inherits makes no property, so the
    // name does not stop a later `let` once the inherited property is gone.
    let mut realm = Realm::new();
    assert_eq!(realm.run("Object.prototype.x = 1; Object.prototype.y = 1; this.y = 2; 0"), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("var x, y; this.hasOwnProperty('x')"), Ok(JsValue::Bool(false)));
    assert_eq!(realm.run("delete Object.prototype.x"), Ok(JsValue::Bool(true)));
    realm.set_es2015(true);
    assert_eq!(realm.run("let x = 1; x"), Ok(JsValue::Number(1.0)));
    // A `var` on an own property is still recorded.
    assert!(is_thrown(&realm.run("let y = 3;"), "SyntaxError"));
}

#[test]
fn a_global_var_that_cannot_be_declared_declares_nothing() {
    let mut realm = es();
    assert_eq!(realm.run("var kept = 1; Object.preventExtensions(this); 0"), Ok(JsValue::Number(0.0)));
    for decl in ["let x = 1; var y;", "(0, eval)('var y;');", "(0, eval)('let w; var y;');"] {
        let failed = realm.run(decl);
        assert!(is_thrown(&failed, "TypeError"), "{decl}: {failed:?}");
    }
    assert_eq!(realm.run("this.hasOwnProperty('y')"), Ok(JsValue::Bool(false)));
    // `x` was not declared, and a `var` the global object already has stays allowed.
    assert_eq!(realm.run("let x = 2; var kept; x + kept"), Ok(JsValue::Number(3.0)));
}

#[test]
fn a_script_stopped_by_the_frame_limit_declares_no_let() {
    let mut realm = Realm::with_options(es_options(), Limits { frames: 0, ..Limits::default() });
    let stopped = realm.run("let early = 1; const fixed = 2;");
    assert!(matches!(&stopped, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Frames)), "{stopped:?}");
    realm.set_limits(Limits::default());
    assert_eq!(realm.run("let early = 3; const fixed = 4; early + fixed"), Ok(JsValue::Number(7.0)));
}

#[test]
fn a_script_stopped_by_the_heap_limit_declares_no_let() {
    // The `let` and `const` names of a script go in before its functions are made; a heap too
    // small for both stops the script before any name is declared.
    let lets: String = (0..200).map(|i| format!("let a_long_lexical_name_{i} = {i}; ")).collect();
    let decls: String = (0..40).map(|i| format!("function f{i}() {{ return {i}; }} ")).collect();
    let src = format!("let early = 1; const fixed = 2; {lets}{decls}");
    let mut stopped = 0;
    for spare in (40_000..200_000).step_by(97) {
        let mut realm = es();
        let live = realm.collect_garbage();
        realm.set_limits(Limits { heap_bytes: live + spare, ..Limits::default() });
        match realm.run(&src) {
            Ok(_) => continue,
            Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Heap) => stopped += 1,
            Err(e) => panic!("{spare}: {e:?}"),
        }
        realm.set_limits(Limits::default());
        assert_eq!(realm.run("let early = 3; const fixed = 4; early + fixed"), Ok(JsValue::Number(7.0)), "{spare}");
    }
    assert!(stopped > 0);
}

#[test]
fn eval_code_keeps_its_let_and_const_to_itself() {
    truth("eval('let e = 1; e') === 1 && typeof e === 'undefined'");
    truth("function f() { eval('var v = 2; let l = 3;'); return v + typeof l; } f() === '2undefined'");
    truth("let outer = 4; eval('outer') === 4");
    truth("(0, eval)('let g = 5; g') === 5");
    // A variable eval code declares cannot take the name of a `let` or `const` around it.
    throws("let x; eval('var x;');", "SyntaxError");
    throws("let x; (0, eval)('var x;');", "SyntaxError");
    throws("function f() { let y; { eval('var y;'); } } f();", "SyntaxError");
    throws("{ let z; eval('function z() {}'); }", "SyntaxError");
    throws("{ function w() {} eval('var w;'); }", "SyntaxError");
    truth("function f() { let y; return eval(\"'use strict'; var y = 1; y\"); } f() === 1");
    truth("try { throw 1; } catch (e) { eval('var e = 2;'); } true");
    truth("function f() { { let v; } eval('var v = 3;'); return v; } f() === 3");
    // Nor, in a default parameter's value, the name of a parameter; the body can.
    throws("var n = 0; function f(a = eval('var a = 1')) { n++; } try { f(); } finally { n === 0 || ok; }", "SyntaxError");
    truth("function f(a = eval('var b = 1; b')) { return a; } f() === 1");
    truth("function f(a = 0) { eval('var a = 2;'); return a; } f() === 2");
    // Nothing is declared when the check fails.
    truth("let a; try { eval('var b; var a;'); } catch (e) {} typeof b === 'undefined'");
}

#[test]
fn eval_code_keeps_its_environments_through_collections() {
    // With a collection on every heap reservation, eval code's own environment and the scope of
    // its `let` and `const` names stay while its declarations are made: the scope of a function
    // the code declares leads out to the global scope without coming back to itself.
    use crate::heap::{Class, Env, Func, key};
    use crate::value::Value;
    let cases = [
        ("function g() { var o = 1; return eval(\"'use strict'; let x = 2; var y = 3; function f() { return x + y + o; } f\"); }", 6.0),
        ("function g() { return (0, eval)(\"'use strict'; let x = 5; var y = 6; function f() { return x + y; } f\"); }", 11.0),
        ("function g() { return (0, eval)(\"let x = 7; function f() { return x; } f\"); }", 7.0),
    ];
    for (setup, want) in cases {
        let mut realm = es();
        crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
        let made = realm.run(&format!("{setup} var f = g(); 0"));
        crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
        assert_eq!(made, Ok(JsValue::Number(0.0)), "{setup}");
        let interp = realm.interp();
        let global = interp.global;
        let f = match interp.get_from(global, &key("f"), &Value::Object(global)) {
            Ok(Value::Object(f)) => f,
            other => panic!("{setup}: {other:?}"),
        };
        let mut cur = match interp.heap.object(f).map(|o| &o.class) {
            Some(Class::Function(Func::Closure { env, .. })) => Some(*env),
            _ => panic!("{setup}: not a closure"),
        };
        let mut seen = std::collections::HashSet::new();
        while let Some(e) = cur {
            assert!(seen.insert(e), "{setup}: the scope chain comes back to {e:?}");
            if e == interp.global_lex {
                break;
            }
            cur = match interp.heap.env(e) {
                Some(Env::Decl { outer, .. } | Env::Obj { outer, .. }) => *outer,
                None => panic!("{setup}: {e:?} was freed"),
            };
        }
        assert_eq!(cur, Some(interp.global_lex), "{setup}");
        assert_eq!(realm.run("f()"), Ok(JsValue::Number(want)), "{setup}");
    }
}

// ---- arrow functions ----

#[test]
fn arrow_functions_take_this_and_arguments_from_around_them() {
    truth("var o = { v: 1, f: function() { return () => this.v; } }; o.f()() === 1");
    truth("var o = { v: 1, f: function() { return () => () => this.v; } }; o.f()()() === 1");
    truth("function f() { return (() => arguments[0])(); } f(7) === 7");
    truth("var o = { v: 2, f: function() { var g = () => this.v; return g.call({ v: 3 }); } }; o.f() === 2");
    truth("var o = { f: function() { return () => eval('this'); } }; o.f()() === o");
    truth("(() => this)() === this");
}

#[test]
fn arrow_functions_have_expression_and_block_bodies() {
    truth("var f = x => x * 2; f(4) === 8");
    truth("var f = (a, b) => a + b; f(1, 2) === 3");
    truth("var f = () => { return 3; }; f() === 3");
    truth("var f = () => ({ a: 1 }); f().a === 1");
    truth("var f = (a = 2, ...r) => a + r.length; f(undefined, 1, 2) === 4");
    truth("var f = x => y => x + y; f(1)(2) === 3");
    truth("var t = true ? () => 1 : () => 2; t() === 1");
    truth("[1, 2, 3].map(x => x + 1).join() === '2,3,4'");
    truth("var f = (x) => x in { a: 1 }; f('a')");
    truth("var f = a => {}; f() === undefined");
}

#[test]
fn arrow_functions_cannot_be_constructed() {
    truth("var f = () => 1; f.prototype === undefined && f.length === 0 && !f.hasOwnProperty('prototype')");
    throws("var f = () => 1; new f();", "TypeError");
    throws("var f = () => 1; var b = f.bind(null); new b();", "TypeError");
    truth("((a, b) => 0).length === 2");
}

#[test]
fn an_arrow_functions_length_is_configurable_and_read_only() {
    truth(
        "var d = Object.getOwnPropertyDescriptor((a) => a, 'length'); \
         d.configurable && !d.writable && !d.enumerable && d.value === 1",
    );
    truth("var f = (a, b) => 0; delete f.length && !f.hasOwnProperty('length')");
    // In ECMAScript 2015 code the other functions' `length` is configurable too (section 19.2.4.1).
    truth("var d = Object.getOwnPropertyDescriptor(function (a) {}, 'length'); d.configurable && !d.writable && !d.enumerable");
}

#[test]
fn bad_arrow_functions_are_syntax_errors() {
    syntax("var f = x\n=> x;");
    syntax("var f = (x, x) => 1;");
    syntax("var f = (a, ...b, c) => 1;");
    syntax("var f = ((a)) => 1;");
    syntax("var f = (a + 1) => 1;");
    syntax("var f = (...a);");
    syntax("var f = ();");
    syntax("'use strict'; var f = eval => 1;");
    syntax("var f = (a = 1) => { 'use strict'; };");
    syntax("1 + () => 2;");
}

// ---- template literals ----

#[test]
fn template_literals_join_their_pieces_and_substitutions() {
    assert_eq!(string("`a${1 + 1}b${'c'}`"), "a2bc");
    assert_eq!(string("``"), "");
    assert_eq!(string("`${'x'}`"), "x");
    assert_eq!(string("var o = { toString: function() { return 'T'; }, valueOf: function() { return 'V'; } }; `${o}`"), "T");
    assert_eq!(string("`a${`b${'c'}d`}e`"), "abcde");
    assert_eq!(string("`line\nnext`"), "line\nnext");
    assert_eq!(string("`cr\r\nlf`"), "cr\nlf");
    assert_eq!(string("`\\u{41}\\x42\\u0043`"), "ABC");
    assert_eq!(string("`a\\\nb`"), "ab");
    assert_eq!(string("`{${1}}`"), "{1}");
    assert_eq!(string("`$`"), "$");
    assert_eq!(string("`\\${1}`"), "${1}");
    // Substitutions run left to right.
    assert_eq!(string("var s = ''; `${s += 'a'}${s += 'b'}`; s"), "ab");
}

#[test]
fn tagged_templates_get_one_frozen_strings_object_for_each_site() {
    truth("function tag(s, a, b) { return s.length === 3 && s[0] === 'x' && s[1] === '' && s[2] === 'y' && a === 1 && b === 2; } tag`x${1}${2}y`");
    truth("function tag(s) { return s.raw[0]; } tag`a\\nb` === 'a\\\\nb'");
    truth("function tag(s) { return s[0]; } tag`a\\nb` === 'a\\nb'");
    truth("function tag(s) { return s; } function f() { return tag`k`; } f() === f()");
    truth("function tag(s) { return s; } tag`k` !== tag`k`");
    truth(
        "function tag(s) { return Object.isFrozen(s) && Object.isFrozen(s.raw) && !Object.getOwnPropertyDescriptor(s, 'raw').enumerable; } tag`a${0}b`",
    );
    truth("var o = { v: 1, m: function(s) { return this.v; } }; o.m`x` === 1");
    truth("function tag(s) { return s.raw.join('|'); } tag`a\r\nb${0}\\\r\nc` === 'a\\nb|\\\\\\nc'");
}

#[test]
fn unreachable_closures_release_their_template_objects_in_one_collection() {
    let mut realm = es();
    assert_eq!(
        realm.run("function tag(value) { return value; } var site = function () { return tag`gone`; }; site(); site = null; 0"),
        Ok(JsValue::Number(0.0)),
    );
    assert_eq!(realm.interp().template_objects.len(), 1);
    realm.collect_garbage();
    assert_eq!(realm.interp().template_objects.len(), 0);
}

#[test]
fn template_objects_go_once_their_code_cannot_run() {
    // Each eval makes code with two template sites; once it has run, nothing can run that code.
    let mut realm = es();
    let src = "function tag(s) { return s; } for (var i = 0; i < 50; i++) eval('tag`a`; tag`b`;'); 0";
    assert_eq!(realm.run(src), Ok(JsValue::Number(0.0)));
    realm.collect_garbage();
    assert_eq!(realm.interp().template_objects.len(), 0);
    // While the code can run, both of its sites keep their objects.
    assert_eq!(realm.run("var sites = function () { return [tag`a`, tag`b`]; }; var first = sites(); 0"), Ok(JsValue::Number(0.0)));
    realm.collect_garbage();
    assert_eq!(realm.interp().template_objects.len(), 2);
    assert_eq!(realm.run("var again = sites(); again[0] === first[0] && again[1] === first[1]"), Ok(JsValue::Bool(true)));
}

#[test]
fn a_preprocessor_line_does_not_start_after_a_template_that_spans_lines() {
    let options = Options { es2015: true, preprocessor_lines: true, ..Options::default() };
    assert!(crate::parse("var t = `${1}\n` #strict on", &options).is_err());
    let p = crate::parse("var t = `${1}\n`\n#strict on", &options);
    assert!(p.as_ref().is_ok_and(|p| p.directives.len() == 1), "{p:?}");
}

#[test]
fn bad_template_literals_are_syntax_errors() {
    syntax("`abc");
    syntax("`${1`");
    syntax("`\\01`");
    syntax("`\\1`");
    syntax("`\\xZ`");
    syntax("`\\u{110000}`");
    syntax("function t() {} t`\\u`");
}

// ---- default and rest parameters ----

#[test]
fn default_parameters_apply_to_undefined_arguments_in_order() {
    truth("function f(a, b = a + 1) { return b; } f(1) === 2 && f(1, 5) === 5 && f(1, undefined) === 2 && f(1, null) === null");
    truth("var n = 0; function f(a = ++n, b = ++n) { return [a, b].join(); } f() === '1,2' && f(9) === '9,3'");
    throws("function f(a = b, b) {} f();", "ReferenceError");
    throws("function f(a = a) {} f();", "ReferenceError");
    truth("function f(a, b = 1, c) {} f.length === 1");
    truth("function f(a, ...r) {} f.length === 1");
    // A function with defaults has an arguments object that does not follow the parameters.
    truth("function f(a = 0) { a = 9; return arguments[0]; } f(1) === 1");
    truth("function f(a = 0) { arguments[0] = 9; return a; } f(1) === 1");
    // The body's variables start with the parameter's value and are kept apart from it.
    truth("function f(a = 1) { var a; return a; } f() === 1");
    truth("function f(a = 1, g = () => a) { var a = 2; return g(); } f() === 1");
    truth("var x = 'outer'; function f(a = () => x) { var x = 'inner'; return a(); } f() === 'outer'");
}

#[test]
fn rest_parameters_collect_the_remaining_arguments() {
    truth("function f(a, ...r) { return Array.isArray(r) && r.length === 2 && r[0] === 2 && r[1] === 3; } f(1, 2, 3)");
    truth("function f(...r) { return r.length; } f() === 0");
    truth("function f(...r) { r.push(1); return r.length; } f(0) === 2");
    // Without default values the parameters and the body share one environment, so a `var` of a
    // parameter's name, in the body or in direct eval, is the parameter.
    truth("function f(...r) { return eval('var r; r[0]'); } f(3) === 3");
    truth("function f(a, ...r) { eval('var a = 5; var r = 6'); return a + r; } f(1, 2) === 11");
    truth("function f(...r) { var r; return r[0]; } f(4) === 4");
    // The arguments object still does not follow the parameters, and its callee throws.
    truth("function f(a, ...r) { a = 9; return arguments[0]; } f(1) === 1");
    throws("function f(...r) { return arguments.callee; } f();", "TypeError");
    syntax("function f(...r, a) {}");
    syntax("function f(...r = []) {}");
    syntax("function f(a, a = 1) {}");
    syntax("function f(...a) { 'use strict'; }");
    // Already strict mode code too.
    syntax("'use strict'; function f(a = 1) { 'use strict'; }");
    syntax("'use strict'; var f = (...a) => { 'use strict'; };");
    syntax("var o = { set s(...v) {} };");
}

// ---- spread ----

#[test]
fn spread_expands_what_an_iterator_gives() {
    truth("var a = [1, 2]; var b = [0, ...a, 3]; b.join() === '0,1,2,3' && b.length === 4");
    truth("var b = [...'a\\uD83D\\uDE00b']; b.length === 3 && b[1] === '\\uD83D\\uDE00'");
    truth("function f() { return [...arguments]; } f(1, 2).join() === '1,2'");
    // Any object with an @@iterator method spreads, in the order its iterator gives.
    truth(
        "var n = 0; var it = { [Symbol.iterator]: function () { return { next: function () { n++; return { value: n, done: n > 3 }; } }; } }; \
         var b = [...it]; b.join() === '1,2,3' && n === 4",
    );
    truth("var a = [1, 2]; a[Symbol.iterator] = function () { return [9][Symbol.iterator](); }; [...a].join() === '9'");
    truth("var b = [...[1, , 3]]; b.length === 3 && 1 in b && b[1] === undefined");
    truth("var b = [, ...[1]]; b.length === 2 && !(0 in b)");
    truth("function f() { return arguments.length; } f(...[1, 2], 3, ...[]) === 3");
    truth("function f(a, b) { return a + b; } f(...[1, 2]) === 3");
    truth("var o = { v: 1, m: function(x) { return this.v + x; } }; o.m(...[1]) === 2");
    truth("function C(a, b) { this.s = a + b; } new C(...[1, 2]).s === 3");
    truth("Math.max(...[1, 5, 2]) === 5");
    truth("var s = ''; function f() {} f((s += 'a', 0), ...(s += 'b', []), (s += 'c', 0)); s === 'abc'");
    truth("function f() { return arguments; } var a = f(...'ab'); a[0] === 'a' && a[1] === 'b'");
    truth("eval(...['1 + 1']) === 2");
}

#[test]
fn spread_reads_a_string_object_by_code_point() {
    truth("var b = [...new String('a\\uD83D\\uDE00')]; b.length === 2 && b[0] === 'a' && b[1] === '\\uD83D\\uDE00'");
    truth("function f() { return arguments.length; } f(...new String('\\uD83D\\uDE00\\uD83D\\uDE00')) === 2");
}

#[test]
fn spread_reads_an_array_s_length_again_before_each_element() {
    let shrink = "var a = [1, 2]; Object.defineProperty(a, 0, { get: function () { a.length = 1; return 'v'; } }); \
                  var b = [...a]; b.length === 1 && b[0] === 'v'";
    truth(shrink);
    let grow = "var a = [1]; Object.defineProperty(a, 0, { get: function () { a.push(2); return 'v'; } }); \
                var b = [...a]; b.join() === 'v,2'";
    truth(grow);
    // An object without an iterator is not spread by its length.
    throws("var o = { length: 2, 0: 'v', 1: 'w' }; [...o];", "TypeError");
}

#[test]
fn an_array_s_spread_is_checked_against_the_elements_it_reads() {
    // The array starts at the longest length, and its first element's getter shrinks it, so
    // only one element is read and the result fits.
    let shrink = "var a = []; a.length = 4294967295; Object.defineProperty(a, 0, { get: function () { a.length = 1; return 7; } }); \
                  var b = [...a]; b.length === 1 && b[0] === 7";
    truth(shrink);
    let then_more = "var a = []; a.length = 4294967295; Object.defineProperty(a, 0, { get: function () { a.length = 1; return 7; } }); \
                     var b = [...a, ...[1, 2]]; b.join() === '7,1,2'";
    truth(then_more);
    // An array's iterator steps through every index, so a long array ends at the fuel limit.
    let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
    let long = realm.run("var a = []; a.length = 4294967295; [...a]");
    assert!(matches!(&long, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{long:?}");
    // An object without an iterator is not spread by its length.
    throws("[0, ...{ length: 4294967295 }];", "TypeError");
}

#[test]
fn an_index_setter_without_a_getter_does_not_run_when_the_array_is_spread() {
    // The iterator reads the element and the new array defines its own, so a setter on the array
    // or on its prototype does not run, and the long array ends at the fuel limit.
    for setter in ["a", "Array.prototype"] {
        let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
        let src = format!(
            "var ran = false; var a = []; a.length = 4294967295; Object.defineProperty({setter}, 0, {{ set: function () {{ ran = true; }} }}); [...a]"
        );
        let long = realm.run(&src);
        assert!(matches!(&long, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{setter}: {long:?}");
        realm.set_limits(Limits::default());
        assert_eq!(realm.run("ran"), Ok(JsValue::Bool(false)), "{setter}");
    }
}

#[test]
fn a_prototype_getter_behind_an_own_element_is_not_read_by_the_spread() {
    // The array's own element 0 is read instead of the getter on its prototype, so the getter does
    // not shrink it, and the long array ends at the fuel limit.
    let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
    let src = "var a = [7]; Object.defineProperty(Array.prototype, 0, { get: function () { a.length = 1; return 0; } }); \
               a.length = 4294967295; [...a]";
    let long = realm.run(src);
    assert!(matches!(&long, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Fuel)), "{long:?}");
    realm.set_limits(Limits::default());
    assert_eq!(realm.run("a.length"), Ok(JsValue::Number(4294967295.0)));
    // A getter on the prototype with no own element in front of it is read, and shrinks the array.
    let shrink = "var a = []; a.length = 4294967295; \
                  Object.defineProperty(Array.prototype, 0, { get: function () { a.length = 1; return 7; } }); \
                  var b = [...a]; b.length === 1 && b[0] === 7";
    truth(shrink);
}

#[test]
fn spread_counts_each_index_name_against_the_heap() {
    // The elements' properties, with their index names and a string's characters, fit in the
    // heap or the run ends with the heap limit, at every limit in the range.
    for spread in ["[...a]", "[...s]"] {
        let setup = "var a = Array(4000); var s = new Array(4001).join('x'); 0";
        let mut measure = Realm::with_options(es_options(), Limits::default());
        assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
        measure.interp().collect_garbage();
        let base = measure.interp().heap.bytes;
        let mut spread_all = 0;
        // The realm of the first limit that the setup fits in, which the greater limits use again.
        let mut made: Option<Realm> = None;
        let mut emptied = None;
        for extra in (0..1280usize).map(|k| k * 2048) {
            let heap_bytes = base + extra;
            let limits = Limits { heap_bytes, ..Limits::default() };
            let mut realm = if let Some(mut realm) = made.take() {
                realm.set_limits(Limits::default());
                assert_eq!(realm.run("var b; b = undefined; 0"), Ok(JsValue::Number(0.0)));
                let left = realm.collect_garbage();
                assert_eq!(*emptied.get_or_insert(left), left, "{spread} at {heap_bytes}: each run starts with the same heap");
                realm.set_limits(limits);
                realm
            } else {
                let mut realm = Realm::with_options(es_options(), limits);
                // Only the heap limit may stop the setup.
                if let Err(e) = realm.run(setup) {
                    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "setup at {heap_bytes}: {e:?}");
                    continue;
                }
                realm
            };
            match realm.run(&format!("var b = {spread}; b.length")) {
                Ok(v) => {
                    assert_eq!(v, JsValue::Number(4000.0), "{spread} at {heap_bytes}");
                    spread_all += 1;
                }
                Err(e) => assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{spread} at {heap_bytes}: {e:?}"),
            }
            // A collection counts what is live, without the bytes the spread held while it ran.
            realm.interp().collect_garbage();
            assert!(realm.interp().heap.bytes <= heap_bytes, "{spread}: {} > {heap_bytes}", realm.interp().heap.bytes);
            made = Some(realm);
        }
        assert!(spread_all > 0, "{spread}: no limit in the range fit the whole spread");
    }
}

#[test]
fn spread_stops_at_the_heap_limit_before_the_next_step_runs() {
    // With room for about half the elements, the spread stops with the heap limit while it reads
    // them. Each run's fuel ends somewhere in the steps just after the spread, so a check made
    // only at the next step would end the run for lack of fuel first, with the elements over the
    // limit until a collection.
    for spread in ["[...a]", "[...s]"] {
        let setup = "var a = Array(4000); var s = new Array(4001).join('x'); 0";
        let run = format!("var b = {spread}; 0");
        let mut measure = Realm::with_options(es_options(), Limits::default());
        assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
        measure.interp().collect_garbage();
        let base = measure.interp().heap.bytes;
        assert_eq!(measure.run(&run), Ok(JsValue::Number(0.0)));
        let fuel = Limits::default().fuel - measure.interp().fuel;
        measure.interp().collect_garbage();
        let need = measure.interp().heap.bytes - base;
        let heap_bytes = base + need / 2;
        for f in fuel.saturating_sub(40).max(1)..=fuel {
            let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
            assert_eq!(realm.run(setup), Ok(JsValue::Number(0.0)), "{spread}");
            realm.interp().collect_garbage();
            realm.set_limits(Limits { heap_bytes, fuel: f, ..Limits::default() });
            let e = realm.run(&run).unwrap_err();
            assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{spread} at fuel {f}: {e:?}");
            let bytes = realm.interp().settled_heap_bytes();
            assert!(bytes <= heap_bytes, "{spread} at fuel {f}: {bytes} > {heap_bytes}");
        }
        // With room for twice the elements, the spread completes.
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: base + need * 2, ..Limits::default() });
        assert_eq!(realm.run(setup), Ok(JsValue::Number(0.0)), "{spread}");
        assert_eq!(realm.run(&format!("var b = {spread}; b.length")), Ok(JsValue::Number(4000.0)), "{spread}");
    }
}

#[test]
fn a_template_object_stays_within_the_heap_limit() {
    // The template object's two arrays, the index name of each string and the `raw` property are
    // reserved before they are made, so the heap stays within each limit tried.
    let setup = "function t(s) { return s.length; } 0";
    let run = format!("t`{}`", (0..10).map(|i| format!("p{i}${{{i}}}")).collect::<String>());
    let mut measure = Realm::with_options(es_options(), Limits::default());
    assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
    measure.interp().collect_garbage();
    let base = measure.interp().heap.bytes;
    assert_eq!(measure.run(&run), Ok(JsValue::Number(11.0)));
    let need = measure.interp().settled_heap_bytes() - base;
    let mut stopped = 0;
    for heap_bytes in (base..=base + need).step_by(4) {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
        if realm.run(setup).is_err() {
            continue;
        }
        realm.interp().collect_garbage();
        let r = realm.run(&run);
        stopped += usize::from(r.is_err());
        assert!(
            matches!(&r, Ok(JsValue::Number(_))) || matches!(&r, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Heap)),
            "{heap_bytes}: {r:?}"
        );
        let bytes = realm.interp().settled_heap_bytes();
        assert!(bytes <= heap_bytes, "{bytes} > {heap_bytes}");
    }
    assert!(stopped > 0, "no limit stopped the run");
}

#[test]
fn spreading_other_values_is_a_type_error() {
    throws("[...1];", "TypeError");
    throws("[...null];", "TypeError");
    throws("[...undefined];", "TypeError");
    throws("[...{}];", "TypeError");
    // An object with a length is not iterable for that.
    throws("[...{ length: 2, 0: 'x', 1: 'y' }];", "TypeError");
    throws("[...{ [Symbol.iterator]: function () { return 1; } }];", "TypeError");
    throws("[...{ [Symbol.iterator]: function () { return { next: function () { return 1; } }; } }];", "TypeError");
    throws("Math.max(...true);", "TypeError");
    throws("new Array(...{ a: 1 });", "TypeError");
}

/// Runs `setup`, which gives `true`, and collects its garbage, then `call` once to measure the
/// bytes it adds. Then, for every room from none to one byte less than that, in steps of 8
/// bytes, it runs `call` in a new realm with that room: the run ends with the heap limit or a
/// collection makes room, and the heap does not pass the limit either way.
fn stays_within_every_limit(setup: &str, call: &str) {
    let ready = || {
        let mut realm = es();
        assert_eq!(realm.run(setup), Ok(JsValue::Bool(true)), "{setup}");
        realm.collect_garbage();
        realm
    };
    let mut realm = ready();
    let before = realm.interp().heap.bytes;
    assert!(realm.run(call).is_ok(), "{call}");
    let added = realm.interp().heap.bytes.saturating_sub(before);
    for room in (0..added).rev().step_by(8) {
        let mut realm = ready();
        let limit = realm.interp().heap.bytes + room;
        realm.set_limits(Limits { heap_bytes: limit, ..Limits::default() });
        let r = realm.run(call);
        let used = realm.interp().heap.bytes;
        assert!(r.is_ok() || matches!(&r, Err(e) if e.kind == RunErrorKind::Limit(LimitKind::Heap)), "{call} with {room}: {r:?}");
        assert!(used <= limit, "{call} with {room}: {used} of {limit}");
    }
}

#[test]
fn iterator_results_and_template_objects_stay_within_the_heap_limit() {
    stays_within_every_limit("var it = [1, 2][Symbol.iterator](), r; true", "r = it.next(); true");
    stays_within_every_limit("var it = [][Symbol.iterator](), r; true", "r = it.next(); true");
    let parts = (0..60).map(|i| format!("part{i}${{{i}}}")).collect::<String>();
    stays_within_every_limit(&format!("var r; function tag(s) {{ return s; }} function go() {{ r = tag`{parts}end`; return true; }} true"), "go()");
}

#[test]
fn declarations_stay_within_the_heap_limit() {
    let lets = (0..40).map(|i| format!("let a_long_global_lexical_name_{i} = {i};")).collect::<String>();
    stays_within_every_limit("true", &format!("{lets} const fixed = 1; true"));
    let body = (0..30).map(|i| format!("let a_long_body_lexical_name_{i} = {i}; function a_long_body_function_name_{i}() {{}}")).collect::<String>();
    stays_within_every_limit(&format!("function f(a = 1) {{ {body} return true; }} true"), "f()");
}

#[test]
fn code_stopped_by_the_frame_limit_declares_nothing() {
    let mut realm = es();
    realm.set_limits(Limits { frames: 0, ..Limits::default() });
    let e = realm.run("let kept = 1; var also = 2;").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Frames), "{e:?}");
    realm.set_limits(Limits { frames: 1, ..Limits::default() });
    let e = realm.run("eval('var leaked = 1; let inner = 2;')").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Frames), "{e:?}");
    realm.set_limits(Limits::default());
    assert_eq!(realm.run("let kept = 3; typeof also === 'undefined' && typeof leaked === 'undefined' && kept === 3"), Ok(JsValue::Bool(true)));
}

#[test]
fn spread_and_templates_stay_within_the_limits() {
    let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
    let endless = "{ [Symbol.iterator]: function () { return { next: function () { return { value: 1, done: false }; } }; } }";
    let e = realm.run(&format!("[...{endless}]")).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel), "{e:?}");
    let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
    let e = realm.run("var a = []; a.length = 4294967294; [0, ...a];").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel), "{e:?}");
    let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: 4 << 20, ..Limits::default() });
    let e = realm.run("var s = 'x'; for (var i = 0; i < 22; i++) s += s; [...s]").unwrap_err();
    assert!(matches!(e.kind, RunErrorKind::Limit(_)), "{e:?}");
    throws("function f() {} var a = []; a.length = 100000; f(...a);", "RangeError");
}

#[test]
fn spreading_a_rope_counts_its_flattened_length_first() {
    // `mk` returns a rope whose left half is a flat string of about half the heap, held by
    // nothing else. Its flattened copy is the other half, so the two don't fit together. Making
    // the left half takes about 16,400 fuel, and the elements read before the heap fills would
    // take more than the rest, so only the check before the copy ends the run with the heap limit.
    let build = "var s = 'x'; for (var i = 0; i < 18; i++) s = s + s; function f(c) { return s + c; } \
                 function mk() { var a = f('a'); a[0]; return a + 'b'; }";
    let limits = Limits { heap_bytes: 4 * 262_146, fuel: 20_000, ..Limits::default() };
    for spread in ["[...mk()]", "Math.max(...mk())", "var [c] = mk()", "for (var c of mk()) break"] {
        let e = Realm::with_options(es_options(), limits.clone()).run(&format!("{build} {spread}; 0")).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{spread}: {e:?}");
        // A realm without `Symbol.iterator` walks the string, and flattens it the same way.
        let mut walking = Realm::with_options(Options::default(), limits.clone());
        walking.set_es2015(true);
        let e = walking.run(&format!("{build} {spread}; 0")).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "walking {spread}: {e:?}");
    }
    let made = Realm::with_options(es_options(), limits).run(&format!("{build} mk(); 0"));
    assert_eq!(made, Ok(JsValue::Number(0.0)), "the rope is made within the fuel");
}

#[test]
fn spreading_a_string_counts_the_string_it_makes_for_each_character() {
    // Each of the 16,384 elements is a property and a one-character string of its own. The
    // smaller heap has room for the properties alone but not for the strings as well, so the
    // spread stops with the heap limit. The larger heap holds the array, its keys and the
    // strings. The spread steps the string's iterator, so the fuel is set well above what it
    // takes.
    const N: usize = 16_384;
    let property = crate::heap::PROP_BYTES;
    let string = crate::heap::string_bytes(1);
    let setup = "var s = 'x'; for (var i = 0; i < 14; i++) s = s + s; s[0]; 0";
    let cases = [(property + string / 2, N * 1000, Err(LimitKind::Heap)), (2 * (property + string) + 8, N * 1000, Ok(N as f64))];
    for (per_element, fuel, expected) in cases {
        let mut r = es();
        assert_eq!(r.run(setup), Ok(JsValue::Number(0.0)));
        r.interp().collect_garbage();
        let heap_bytes = r.interp().heap.bytes + N * per_element;
        r.set_limits(Limits { heap_bytes, fuel: fuel as u64, ..Limits::default() });
        match (r.run("var a = [...s]; a.length"), expected) {
            (Ok(JsValue::Number(n)), Ok(m)) if n == m => {}
            (Err(e), Err(kind)) if e.kind == RunErrorKind::Limit(kind) => {}
            (result, expected) => panic!("{per_element} bytes for each element: {result:?}, expected {expected:?}"),
        }
    }
}

#[test]
fn the_strings_a_string_spread_makes_stay_counted_while_the_array_holds_them() {
    const N: u32 = 4096;
    let mut r = es();
    assert_eq!(r.run("var s = 'x'; for (var i = 0; i < 12; i++) s = s + s; s[0]; 0"), Ok(JsValue::Number(0.0)));
    r.interp().collect_garbage();
    let before = r.interp().heap.bytes;
    assert_eq!(r.run("var a = [...s]; a.length"), Ok(JsValue::Number(f64::from(N))));
    // Takes the bytes the spread held while it ran off the estimate.
    r.interp().reserve_heap(0).unwrap();
    let element = |i: u32| crate::heap::PROP_BYTES + crate::heap::string_bytes(i.to_string().len()) + crate::heap::string_bytes(1);
    let least = before + (0..N).map(element).sum::<usize>();
    assert!(r.interp().heap.bytes >= least, "{} < {least}", r.interp().heap.bytes);
}

#[test]
fn a_rest_parameter_checks_the_heap_before_its_array_is_made() {
    // The 20,000 arguments fit in the room left over, and the rest array of them does not, so
    // the call ends with the heap limit before the heap estimate passes it.
    let setup = "function f(...r) { return r.length; } var big = Array(20000); 0";
    let mut measure = Realm::with_options(es_options(), Limits::default());
    assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
    measure.interp().collect_garbage();
    let heap_bytes = measure.interp().heap.bytes + (512 << 10);
    let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
    assert_eq!(realm.run(setup), Ok(JsValue::Number(0.0)));
    assert_eq!(realm.run("f.apply(null, Array(10))"), Ok(JsValue::Number(10.0)));
    let e = realm.run("f.apply(null, big)").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{e:?}");
    assert!(realm.interp().heap.bytes <= heap_bytes, "{} > {heap_bytes}", realm.interp().heap.bytes);
}

#[test]
fn a_body_after_default_parameters_checks_the_heap_before_its_scope_is_made() {
    // The default value fills the heap a little more each run, so at some count the room left
    // after it is smaller than the body's long variable names need. The call then ends with the
    // heap limit before the heap estimate passes it. Only a run that stops after `fill` has
    // returned counts as stopped by the body.
    let vars = (0..200).map(|i| format!("v{i:0>60}")).collect::<Vec<_>>().join(", ");
    let setup = format!(
        "var keep = [], filled = false; function fill(k) {{ for (var i = 0; i < k; i++) keep.push(i); filled = true; }} \
         function f(a = fill(count)) {{ var {vars}; return 1; }} 0"
    );
    let mut measure = Realm::with_options(es_options(), Limits::default());
    assert_eq!(measure.run(&setup), Ok(JsValue::Number(0.0)));
    measure.interp().collect_garbage();
    let heap_bytes = measure.interp().heap.bytes + (256 << 10);
    let mut stopped = 0;
    for count in (0..4000).step_by(20) {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
        assert_eq!(realm.run(&setup), Ok(JsValue::Number(0.0)));
        let result = realm.run(&format!("var count = {count}; f()"));
        // The estimate is read before the next run, whose code may make the collector run.
        let bytes = realm.interp().heap.bytes;
        assert!(bytes <= heap_bytes, "{count}: {bytes} > {heap_bytes}");
        match result {
            Ok(v) => assert_eq!(v, JsValue::Number(1.0), "{count}"),
            Err(e) => {
                assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{count}: {e:?}");
                if realm.run("filled") == Ok(JsValue::Bool(true)) {
                    stopped += 1;
                }
            }
        }
    }
    assert!(stopped > 0, "no count reached the heap limit after the default value was made");
}

#[test]
fn declarations_are_checked_after_the_let_and_const_names_take_their_room() {
    // The `let` names and the variables each fit in the heap, but not always together. Each run
    // stops for lack of fuel at a different point, before a collection could correct the
    // estimate, and the estimate is within the limit at every one of them: in a body after
    // default parameters, in a plain function's body and in eval code.
    let names = |prefix: &str| (0..100).map(|i| format!("{prefix}{i:0>60}")).collect::<Vec<_>>().join(", ");
    let (lets, vars) = (names("l"), names("v"));
    let bodies = [
        format!("function f(a = 0) {{ let {lets}; var {vars}; return 1; }} 0"),
        format!("function f() {{ let {lets}; var {vars}; return 1; }} 0"),
        format!("function f() {{ eval('let {lets}; var {vars};'); return 1; }} 0"),
    ];
    for setup in &bodies {
        let mut measure = Realm::with_options(es_options(), Limits::default());
        assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
        measure.interp().collect_garbage();
        let base = measure.interp().heap.bytes;
        assert_eq!(measure.run("f()"), Ok(JsValue::Number(1.0)));
        let fuel = Limits::default().fuel - measure.interp().fuel;
        for extra in (0..100).map(|k| k * 2048) {
            let heap_bytes = base + extra;
            let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
            if realm.run(setup).is_err() {
                continue;
            }
            // The declarations are made in the last 600 units of fuel, after any parsing, and
            // the estimate stays past the limit for as many units as variables made after it
            // passed, so every fourth stop there finds it.
            for f in (fuel.saturating_sub(600).max(1)..=fuel).step_by(4) {
                realm.interp().collect_garbage();
                realm.set_limits(Limits { heap_bytes, fuel: f, ..Limits::default() });
                let at = &setup[..24];
                match realm.run("f()") {
                    Ok(v) => assert_eq!(v, JsValue::Number(1.0), "{at}: {heap_bytes}, {f}"),
                    Err(e) => assert!(matches!(e.kind, RunErrorKind::Limit(LimitKind::Heap | LimitKind::Fuel)), "{at}: {heap_bytes}, {f}: {e:?}"),
                }
                assert!(realm.interp().heap.bytes <= heap_bytes, "{at}: {heap_bytes}, {f}: {}", realm.interp().heap.bytes);
            }
        }
    }
}

#[test]
fn the_arguments_object_is_checked_after_the_let_and_const_names_take_their_room() {
    // The `let` names and the `arguments` object of 1,000 arguments each fit in the heap, but not
    // always together. Each run stops for lack of fuel at a different point while the variables
    // after the object are made, before a collection could correct the estimate, and the
    // estimate is within the limit at every one of them.
    let names = |prefix: &str, n: usize| (0..n).map(|i| format!("{prefix}{i:0>60}")).collect::<Vec<_>>().join(", ");
    let (lets, vars) = (names("l", 300), names("v", 100));
    let zeros = vec!["0"; 1000].join(", ");
    let setup = format!("function f() {{ let {lets}; var {vars}; return arguments.length; }} function g() {{ return f({zeros}); }} 0");
    let call = "g()";
    let mut measure = Realm::with_options(es_options(), Limits::default());
    assert_eq!(measure.run(&setup), Ok(JsValue::Number(0.0)));
    measure.interp().collect_garbage();
    let base = measure.interp().heap.bytes;
    assert_eq!(measure.run(call), Ok(JsValue::Number(1000.0)));
    let fuel = Limits::default().fuel - measure.interp().fuel;
    let mut stopped = 0;
    for extra in (0..150).map(|k| k * 2048) {
        let heap_bytes = base + extra;
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes, ..Limits::default() });
        if realm.run(&setup).is_err() {
            continue;
        }
        // The variables are made before the body runs its 300 `let` declarations, which take
        // about 700 units of fuel, so every third stop in the last 800 units finds them.
        for f in (fuel.saturating_sub(800).max(1)..=fuel).step_by(3) {
            realm.interp().collect_garbage();
            realm.set_limits(Limits { heap_bytes, fuel: f, ..Limits::default() });
            match realm.run(call) {
                Ok(v) => assert_eq!(v, JsValue::Number(1000.0), "{heap_bytes}, {f}"),
                Err(e) => {
                    assert!(matches!(e.kind, RunErrorKind::Limit(LimitKind::Heap | LimitKind::Fuel)), "{heap_bytes}, {f}: {e:?}");
                    stopped += usize::from(e.kind == RunErrorKind::Limit(LimitKind::Heap));
                }
            }
            assert!(realm.interp().heap.bytes <= heap_bytes, "{heap_bytes}, {f}: {}", realm.interp().heap.bytes);
        }
    }
    assert!(stopped > 0, "no run reached the heap limit");
}

#[test]
fn new_scopes_survive_collections_while_they_are_made() {
    // Heaps just big enough make the collector run while function bodies and blocks set up their
    // scopes; each run gives the right total or stops at the heap limit.
    let src = "var total = 0; \
        function f(a = 1, ...r) { let x = a + r.length; const y = 1; function g() { return x + y; } function h() { return g(); } var junk = [a, a, a]; return h(); } \
        function p(c) { let x = c; function q() { return x + arguments.length; } return q(); } \
        for (var i = 0; i < 300; i++) { { let b = i; function k() { return b; } function m() { return k(); } total += f(1, 2) + m() - i + p(1) - 1; } } total";
    let mut completed = 0;
    for kib in (16..400).step_by(2) {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: kib << 10, ..Limits::default() });
        match realm.run(src) {
            Ok(v) => {
                assert_eq!(v, JsValue::Number(900.0), "{kib} KiB");
                completed += 1;
            }
            Err(e) => assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{kib} KiB: {e:?}"),
        }
    }
    assert!(completed > 0);
}

/// Runs `src` with a collection at every heap reservation, and checks that it gives `true`.
fn truth_collecting(src: &str) {
    let mut realm = es();
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let r = realm.run(src);
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert_eq!(r, Ok(JsValue::Bool(true)), "{src}");
    assert!(realm.interp().heap.collections > 0, "{src}");
}

#[test]
fn values_a_call_enters_with_stay_reachable_while_its_scopes_are_made() {
    truth_collecting("function C() { let x = 1; this.x = x; } var o = new C(); o.x === 1 && o instanceof C");
    truth_collecting("function f(a) { let x = 1; return arguments[1].v; } f(0, { v: 3 }) === 3");
    truth_collecting("function g() { 'use strict'; let x = 1; return this.v + x; } g.call({ v: 4 }) === 5");
}

#[test]
fn strict_eval_environments_stay_reachable_while_their_scopes_are_made() {
    truth_collecting("(function () { 'use strict'; var v = 5; return eval('let x = 1; var y = 2; x + y + v'); })() === 8");
    truth_collecting("(0, eval)(\"'use strict'; let x = 1; var y = 2; x + y\") === 3");
}

#[test]
fn new_scopes_survive_a_collection_at_each_reservation() {
    // The sweep below makes collections fall where the heap size puts them; this one runs one at
    // every reservation, so every scope is made across a collection.
    truth_collecting(
        "var total = 0; \
         function f(a = 1, ...r) { let x = a + r.length; const y = 1; function g() { return x + y; } function h() { return g(); } return h(); } \
         for (var i = 0; i < 20; i++) { { let b = i; function k() { return b; } total += f(1, 2) + k() - i; } } total === 60",
    );
}

#[test]
fn calls_and_strict_eval_survive_collections_while_their_scopes_are_made() {
    // Heaps just big enough make the collector run while a call's or a strict eval's scopes are
    // made; the receiver, the arguments and eval's own environment stay reachable.
    let src = "var total = 0; \
        for (var i = 0; i < 300; i++) { \
        total += (function () { 'use strict'; let x = i; return this.marker + x - i; }).call({ marker: 1 }); \
        total += (function (a) { let y = a; return arguments.length + y.v; })({ v: 1 }, {}, {}); \
        total += eval(\"'use strict'; var x = 7; let y = 1; function g() { return x; } x + y + g() + i - i\"); \
        total += (0, eval)(\"'use strict'; var x = 2; let y = 1; function g() { return x; } x + y + g() + i - i\"); } total";
    let mut completed = 0;
    for kib in 16..400 {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: kib << 10, ..Limits::default() });
        match realm.run(src) {
            Ok(v) => {
                assert_eq!(v, JsValue::Number(7500.0), "{kib} KiB");
                completed += 1;
            }
            Err(e) => assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{kib} KiB: {e:?}"),
        }
    }
    assert!(completed > 0);
}

#[test]
fn strict_eval_keeps_its_environment_through_a_collection_while_its_scope_is_made() {
    // The scope of 500 names is the biggest piece eval code makes, so the collector runs while it
    // is made at many heap sizes; eval's own environment, with `x` in it, stays.
    let lets: Vec<String> = (0..500).map(|k| format!("l{k}")).collect();
    let src = format!(
        "var total = 0; var src = \"'use strict'; var x = 7; let {}; function g() {{ return x; }} x + g() + i - i\"; \
         for (var i = 0; i < 10; i++) {{ total += eval(src) + (0, eval)(src); }} total",
        lets.join(", ")
    );
    let mut completed = 0;
    for kib in (64..1024).step_by(2) {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: kib << 10, ..Limits::default() });
        match realm.run(&src) {
            Ok(v) => {
                assert_eq!(v, JsValue::Number(280.0), "{kib} KiB");
                completed += 1;
            }
            Err(e) => assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{kib} KiB: {e:?}"),
        }
    }
    assert!(completed > 0);
}

#[test]
fn template_objects_go_when_their_code_does() {
    // Two sites in one function share its code; both strings objects go once the function does.
    let mut realm = es();
    let src = "function tag(s) { return s; } (function () { tag`a`; tag`b`; })(); (function () { tag`c`; })(); 0";
    assert_eq!(realm.run(src), Ok(JsValue::Number(0.0)));
    realm.interp().collect_garbage();
    realm.interp().collect_garbage();
    assert_eq!(realm.interp().template_objects.len(), 0);
}

#[test]
fn a_directive_after_a_template_over_lines_must_start_its_line() {
    let options = Options { preprocessor_lines: true, ..es_options() };
    let p = crate::parse("var s = `${1}\nx` //@include \"missing.jsx\"\nvar t = `a\nb` //@include \"other.jsx\"", &options).unwrap();
    assert!(p.directives.is_empty(), "{:?}", p.directives);
    assert!(crate::parse("var s = `${1}\nx` #include x", &options).is_err());
    assert_eq!(crate::parse("var s = `${1}\nx`\n//@include \"a.jsx\"", &options).unwrap().directives.len(), 1);
}

#[test]
fn nested_arrows_and_templates_stay_within_the_depth_limit() {
    for deep in [format!("{}0", "x => ".repeat(400)), format!("{}1{}", "`${".repeat(300), "}`".repeat(300))] {
        let kind = crate::tests::with_stack(1 << 20, || es().run(&deep).unwrap_err().kind);
        assert_eq!(kind, RunErrorKind::Syntax, "{}", &deep[..20]);
    }
    assert_eq!(string(&format!("{}1{}", "`${".repeat(50), "}`".repeat(50))), "1");
}

#[test]
fn for_each_takes_let_and_const_with_e4x() {
    let mut realm = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
    let src = "var fs = []; for each (let v in [1, 2]) { fs.push(() => v); } \
               var s = 0; for each (const w in { a: 3, b: 4 }) { s += w; } \
               fs[0]() + fs[1]() + s === 10 && typeof v === 'undefined'";
    assert_eq!(realm.run(src), Ok(JsValue::Bool(true)));
    let e = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default()).run("for each (let a = 1 in []) {}").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Syntax, "{e:?}");
}

// ---- classes ----

#[test]
fn classes_make_constructors_with_methods_on_their_prototype() {
    truth("class A { constructor(x) { this.x = x; } get() { return this.x; } } new A(3).get() === 3");
    truth(
        "class A {} typeof A === 'function' && Object.getPrototypeOf(A) === Function.prototype && Object.getPrototypeOf(A.prototype) === Object.prototype",
    );
    truth("class A { m() {} } var d = Object.getOwnPropertyDescriptor(A.prototype, 'm'); d.writable && !d.enumerable && d.configurable");
    truth("class A {} var d = Object.getOwnPropertyDescriptor(A, 'prototype'); !d.writable && !d.enumerable && !d.configurable");
    truth("class A {} var d = Object.getOwnPropertyDescriptor(A.prototype, 'constructor'); d.value === A && !d.enumerable");
    truth("class A { m() {} } !A.prototype.m.hasOwnProperty('prototype')");
    truth("var k = 'dyn'; class A { [k + 1]() { return 1; } } new A().dyn1() === 1");
    truth("var C = class Named { who() { return Named; } }; new C().who() === C && typeof Named === 'undefined'");
    truth("class A { ;; m() { return 2; }; } new A().m() === 2");
    assert!(string("class A { m() { return 1; } } String(A)").starts_with("class A"));
    // A class body is strict mode code.
    truth("class A { m() { return this; } } A.prototype.m.call(undefined) === undefined");
    throws("class A { m() { undeclared = 1; } } new A().m();", "ReferenceError");
}

#[test]
fn classes_and_their_methods_are_named_after_their_keys() {
    let named = |f: &str| {
        format!(
            "(function (f) {{ var d = Object.getOwnPropertyDescriptor(f, 'name'); return d.value + (d.writable || d.enumerable ? '!' : '') + (d.configurable ? '' : '!'); }})({f})"
        )
    };
    let src = "var d = Symbol('d'), e = Symbol(); class A { m() {} get g() {} set s(v) {} static [Symbol.iterator]() {} static [d]() {} [e]() {} ['c' + 1]() {} }";
    assert_eq!(string(&format!("{src} {}", named("A"))), "A");
    assert_eq!(string(&format!("{src} {}", named("A.prototype.m"))), "m");
    assert_eq!(string(&format!("{src} {}", named("Object.getOwnPropertyDescriptor(A.prototype, 'g').get"))), "get g");
    assert_eq!(string(&format!("{src} {}", named("Object.getOwnPropertyDescriptor(A.prototype, 's').set"))), "set s");
    assert_eq!(string(&format!("{src} {}", named("A[Symbol.iterator]"))), "[Symbol.iterator]");
    assert_eq!(string(&format!("{src} {}", named("A.prototype.c1"))), "c1");
    truth(&format!("{src} A[d].name === '[d]' && A.prototype[e].name === ''"));
    // A static `name` member replaces the class's name.
    truth("class B { static name() { return 1; } } typeof B.name === 'function' && B.name() === 1");
    // An anonymous class takes the name of what it is assigned to.
    truth("var C = class {}; var o = { D: class {} }; C.name === 'C' && o.D.name === 'D' && (class {}).name === ''");
    truth("var E = class { static name() {} }; typeof E.name === 'function'");
    truth("var G = class { static ['foo']() {} static [Symbol.iterator]() {} }; G.name === 'G'");
    truth("var H = class { static ['na' + 'me']() {} }; typeof H.name === 'function'");
    truth("var I = class { static get name() { return 'x'; } }; I.name === 'x'");
    truth("var F = class Inner {}; F.name === 'Inner'");
}

#[test]
fn classes_have_generator_methods() {
    let src = "class P { *items() { yield 1; } } class A extends P { *m(n) { yield n; yield* super.items(); } static *[Symbol.iterator]() { yield 'a'; yield 'b'; } }";
    truth(&format!("{src} var it = new A().m(5); it.next().value === 5 && it.next().value === 1 && it.next().done"));
    truth(&format!("{src} [...A].join() === 'a,b' && A.prototype.m.name === 'm'"));
    truth(&format!(
        "{src} var d = Object.getOwnPropertyDescriptor(A.prototype, 'm'); !d.enumerable && Object.getPrototypeOf(new A().m()) === A.prototype.m.prototype"
    ));
    throws(&format!("{src} new A.prototype.m()"), "TypeError");
    syntax("class A { static *prototype() {} }");
    syntax("class A { *m() { yield = 1; } }");
    truth("class A { *get() { yield 2; } } new A().get().next().value === 2");
}

#[test]
fn computed_methods_and_accessors_of_object_literals_have_a_home_object() {
    let src = "var p = { x: 1 }; var k = Symbol('k'); var o = { __proto__: p, ['m']() { return super.x; }, get [k]() { return super.x + 1; }, set ['s'](v) { super.x = v; } };";
    truth(&format!("{src} o.m() === 1 && o[k] === 2 && o.m.name === 'm'"));
    truth(&format!("{src} o.s = 5; o.x === 5 && p.x === 1 && Object.getOwnPropertyDescriptor(o, k).get.name === 'get [k]'"));
    truth(&format!("{src} Object.getOwnPropertyDescriptor(o, 'm').enumerable && !o.m.hasOwnProperty('prototype')"));
    throws(&format!("{src} new o.m()"), "TypeError");
}

#[test]
fn super_properties_read_and_write_symbol_keys() {
    let src = "var s = Symbol('s'); class P {} P.prototype[s] = 5; class Q extends P { f() { return super[s]; } g() { super[s] = 7; return this[s]; } h() { super[s]++; return this[s]; } }";
    truth(&format!("{src} new Q().f() === 5"));
    truth(&format!("{src} var q = new Q(); q.g() === 7 && q.hasOwnProperty(s) && P.prototype[s] === 5"));
    truth(&format!("{src} new Q().h() === 6"));
    truth("var s = Symbol(); var o = { __proto__: { [s]() { return 3; } }, m() { return super[s](); } }; o.m() === 3");
}

#[test]
fn static_and_accessor_members_go_on_the_constructor_and_prototype() {
    truth("class A { static make() { return new A(); } } A.make() instanceof A");
    truth("class A { static get n() { return 4; } } A.n === 4 && !A.prototype.hasOwnProperty('n')");
    truth(
        "class A { constructor() { this._v = 1; } get v() { return this._v; } set v(x) { this._v = x * 2; } } var a = new A(); a.v = 5; a.v === 10",
    );
    truth(
        "class A { get v() { return 1; } set v(x) {} } var d = Object.getOwnPropertyDescriptor(A.prototype, 'v'); typeof d.get === 'function' && typeof d.set === 'function' && !d.enumerable",
    );
    truth(
        "class A { static() { return 's'; } get() { return 'g'; } set() { return 't'; } } var a = new A(); a.static() + a.get() + a.set() === 'sgt'",
    );
    throws("class A { static ['proto' + 'type']() {} }", "TypeError");
    syntax("class A { static prototype() {} }");
}

#[test]
fn subclasses_inherit_and_reach_the_superclass_through_super() {
    truth(
        "class A { constructor(x) { this.x = x; } m() { return 'A' + this.x; } } \
           class B extends A { constructor(x) { super(x + 1); } m() { return 'B' + super.m(); } } \
           var b = new B(1); b.m() === 'BA2' && b instanceof A && Object.getPrototypeOf(B) === A",
    );
    truth("class A { constructor(...a) { this.n = a.length; } } class B extends A {} new B(1, 2, 3).n === 3");
    truth("class A { static s() { return 1; } } class B extends A { static s() { return super.s() + 1; } } B.s() === 2");
    truth("class A {} class B extends A { m() { super.x = 5; return this.x; } } var b = new B(); b.m() === 5 && !A.prototype.hasOwnProperty('x')");
    // A super property is a target of destructuring and of `for-of` as well.
    truth(
        "class A {} class B extends A { m() { [super.x, super['y']] = [1, 2]; ({ z: super.z } = { z: 3 }); for (super.w of [4]) {} \
           return this.x * 1000 + this.y * 100 + this.z * 10 + this.w; } } new B().m() === 1234 && !A.prototype.hasOwnProperty('x')",
    );
    truth(
        "class A { get v() { return this.w; } } class B extends A { constructor() { super(); this.w = 7; } get v() { return super.v + 1; } } new B().v === 8",
    );
    // `super.n` reads the prototype's property and writes the instance's.
    truth(
        "class A {} A.prototype.n = 1; class B extends A { m() { super.n += 2; var a = this.n; super['n']++; return a * 10 + this.n; } } new B().m() === 32 && A.prototype.n === 1",
    );
    truth("class A { constructor() { this.made = new.target; } } class B extends A {} new B().made === B && new A().made === A");
    truth("class A {} class B extends A { constructor() { var f = () => super(); f(); this.ok = true; } } new B().ok");
    truth("function F() { this.f = 1; } class B extends F {} new B().f === 1");
    truth("class E extends Error { constructor(m) { super(m); } } var e = new E('x'); e instanceof E && e instanceof Error && e.message === 'x'");
    truth("class L extends Array {} var l = new L(); l.push(1); l instanceof L && l.length === 1");
    throws("class A {} class B extends A { m() { delete super.x; } } new B().m();", "ReferenceError");
    // The constructor's home object is the prototype (section 14.5.14, step 12), so `super.x` in
    // it reads the superclass's prototype, not the superclass.
    truth(
        "class A { m() { return 'p'; } static m() { return 's'; } } \
           class B extends A { constructor() { super(); this.r = super.m(); } } new B().r === 'p'",
    );
}

#[test]
fn object_literal_methods_are_enumerable_and_reach_super() {
    truth("var o = { m(x) { return x + 1; } }; o.m(1) === 2 && Object.keys(o).join() === 'm'");
    truth("var o = { m() {} }; !o.m.hasOwnProperty('prototype')");
    throws("var o = { m() {} }; new o.m();", "TypeError");
    // `super` reads the home object's prototype, `Object.prototype`, as it is at the access.
    truth(
        "Object.prototype.hi = function () { return 'base ' + this.n; }; var o = { n: 1, hi() { return 'o ' + super.hi(); } }; o.hi() === 'o base 1'",
    );
    truth("Object.prototype.v = 1; var o = { v: 9, m() { return super.v; } }; var a = o.m(); Object.prototype.v = 2; a === 1 && o.m() === 2");
    truth("Object.prototype.v = 3; var o = { v: 9, get g() { return super.v; } }; o.g === 3");
    truth("Object.prototype.v = 4; var o = { v: 9, m() { return (() => super.v)(); } }; o.m() === 4");
    truth("var o = { get: 1, set: 2, get() { return 3; } }; o.get() === 3 && o.set === 2");
    // A `super` write that cannot be made does nothing outside strict mode code.
    truth("var o = { m() { super.x = 1; Object.freeze(o); super.y = 2; return 1; } }; o.m() === 1 && o.x === 1 && !('y' in o)");
    throws("var o = { m() { 'use strict'; Object.freeze(o); super.y = 2; } }; o.m();", "TypeError");
    // So does a realm's strict writes setting.
    let mut realm = es();
    realm.set_strict_writes(true);
    let failed = realm.run("var o = { m() { Object.freeze(o); super.y = 2; } }; o.m();");
    assert!(matches!(&failed, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("TypeError")), "{failed:?}");
    syntax("var o = { m() { super(); } };");
    syntax("var o = { f: function () { return super.x; } };");
    let r = Realm::new().run("var o = { m() {} };");
    assert!(matches!(r, Err(RunError { kind: RunErrorKind::Syntax, .. })), "{r:?}");
}

#[test]
fn this_before_super_is_a_reference_error() {
    throws("class A {} class B extends A { constructor() { this.x = 1; super(); } } new B();", "ReferenceError");
    throws("class A {} class B extends A { constructor() { var f = () => this; f(); super(); } } new B();", "ReferenceError");
    throws("class A {} class B extends A { constructor() {} } new B();", "ReferenceError");
    throws("class A {} class B extends A { constructor() { super(); super(); } } new B();", "ReferenceError");
    throws("class A {} class B extends A { constructor() { return 1; } } new B();", "TypeError");
    truth("class A {} class B extends A { constructor() { return { o: 1 }; } } new B().o === 1");
    truth("class A {} class B extends A { constructor() { var f = () => this; super(); this.f = f; } } var b = new B(); b.f() === b");
    // A handler in the constructor does not catch what its return throws.
    throws("class A {} class B extends A { constructor() { try { return; } catch (e) {} } } new B();", "ReferenceError");
    // Direct eval reads the constructor's `this` binding when it runs.
    throws("class A {} class B extends A { constructor() { eval('this'); super(); } } new B();", "ReferenceError");
    truth("class A {} class B extends A { constructor() { eval('1'); super(); this.ok = eval('this') === this; } } new B().ok");
    truth("class A {} class B extends A { constructor() { var f = eval('() => this'); super(); this.f = f; } } var b = new B(); b.f() === b");
    truth(
        "var seen; class A {} class B extends A { constructor() { var o = { g() { return eval('this'); } }; seen = o.g() === o; super(); } } new B(); seen",
    );
}

#[test]
fn for_each_takes_an_assignment_pattern_with_e4x() {
    let mut realm = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
    let src = "var x, y; for each ([x] in { a: [7] }); for each ({ p: y } in [{ p: 8 }]); x + y";
    assert_eq!(realm.run(src), Ok(JsValue::Number(15.0)));
    let legacy = Realm::with_options(Options { e4x: true, ..Options::default() }, Limits::default()).run("var x; for each ([x] in {});");
    assert!(matches!(&legacy, Err(e) if e.kind == RunErrorKind::Syntax), "{legacy:?}");
}

// ---- for-of and destructuring ----

/// An iterable whose iterator gives 1 to `n` and counts the calls to its `return` method in
/// `closed`.
const COUNTED: &str = "var closed = 0; function it(n) { var i = 0; return { [Symbol.iterator]: function () { return this; }, \
     next: function () { i++; return { value: i, done: i > n }; }, return: function () { closed++; return {}; } }; } ";

fn counted(src: &str) {
    truth(&format!("{COUNTED}{src}"));
}

#[test]
fn for_of_runs_the_body_for_each_value() {
    truth("var s = ''; for (var x of ['a', 'b']) s += x; s === 'ab' && x === 'b'");
    truth("var s = []; for (var c of 'a\\uD83D\\uDE00') s.push(c); s.length === 2 && s[1] === '\\uD83D\\uDE00'");
    truth("var n = 0; for (var x of []) n++; n === 0");
    truth("var o = {}; for (o.p of [1, 2]); o.p === 2");
    truth("var r = []; for (var [a, b] of [[1, 2], [3, 4]]) r.push(a + b); r.join() === '3,7'");
    truth("var a, b; for ([a, { b }] of [[1, { b: 2 }]]); a === 1 && b === 2");
    truth("var r = []; outer: for (var i = 0; i < 2; i++) { for (var x of [1, 2]) { if (x === 2) continue outer; r.push(i); } } r.join() === '0,1'");
    truth("var s = 0; for (var x of [1, 2, 3]) { if (x === 2) continue; s += x; } s === 4");
    truth("eval('1; for (var x of []) {}') === undefined && eval('1; for (var x of [2]) { break; }') === undefined");
    truth("eval('1; for (var x of [2, 3]) { x; }') === 3");
}

#[test]
fn loops_whose_body_never_completes_give_undefined() {
    for src in [
        "42; for (let i = 0; i < 0; i++) {}",
        "42; for (const k in {}) {}",
        "42; for (let k in {}) {}",
        "42; for (var i = 0; i < 0; i++) {}",
        "42; for (var k in {}) {}",
        "42; while (false) {}",
        "42; do { break; } while (true)",
    ] {
        assert_eq!(es().run(src), Ok(JsValue::Undefined), "{src}");
    }
    assert_eq!(es().run("42; for (let i = 0; i < 2; i++) { i; }"), Ok(JsValue::Number(1.0)));
    assert_eq!(es().run("42; for (let k in { a: 1 }) { k; }"), Ok(JsValue::String("a".into())));
    // ECMAScript 5.1 code keeps the value before the loop.
    assert_eq!(Realm::new().run("42; for (var i = 0; i < 0; i++) {}"), Ok(JsValue::Number(42.0)));
    assert_eq!(Realm::new().run("42; while (false) {}"), Ok(JsValue::Number(42.0)));
}

#[test]
fn if_switch_with_and_try_without_a_value_give_undefined() {
    for src in [
        "for (let i = 0; i < 2; i++) { if (i === 0) 7; }",
        "42; if (false) 7;",
        "42; if (true) {}",
        "42; switch (1) { case 2: 7; }",
        "42; with ({}) {}",
        "42; try {} finally {}",
        "42; try { 7; throw 1; } catch (e) {}",
        "42; do { 7; if (true) break; } while (false)",
    ] {
        assert_eq!(es().run(src), Ok(JsValue::Undefined), "{src}");
        assert_eq!(es().run(&format!("eval({src:?})")), Ok(JsValue::Undefined), "{src}");
    }
    assert_eq!(es().run("42; ;"), Ok(JsValue::Number(42.0)));
    assert_eq!(es().run("42; if (true) 7;"), Ok(JsValue::Number(7.0)));
    assert_eq!(es().run("42; try { 7; } catch (e) {}"), Ok(JsValue::Number(7.0)));
    // ECMAScript 5.1 code keeps the earlier value.
    assert_eq!(Realm::new().run("42; if (false) 7;"), Ok(JsValue::Number(42.0)));
    assert_eq!(Realm::new().run("42; try { 7; throw 1; } catch (e) {}"), Ok(JsValue::Number(7.0)));
}

#[test]
fn for_of_let_and_const_get_a_binding_for_each_iteration() {
    truth("var fs = []; for (let x of [1, 2]) fs.push(function () { return x; }); fs[0]() === 1 && fs[1]() === 2");
    truth("var fs = []; for (const [k, v] of [[1, 2], [3, 4]]) fs.push(() => k + v); fs[0]() === 3 && fs[1]() === 7");
    truth("for (let x of [1]) {} typeof x === 'undefined'");
    throws("for (const x of [1]) x = 2;", "TypeError");
    // The iterable is read where the head's names are not yet initialized.
    throws("let x = [1]; for (let x of x) {}", "ReferenceError");
}

#[test]
fn for_of_closes_the_iterator_when_the_loop_is_left_early() {
    counted("for (var x of it(5)) break; closed === 1 && x === 1");
    counted("function f() { for (var x of it(5)) return x * 10; } f() === 10 && closed === 1");
    counted("try { for (var x of it(5)) throw 1; } catch (e) {} closed === 1");
    counted("outer: for (var i = 0; i < 2; i++) for (var x of it(5)) continue outer; closed === 2");
    counted("for (var x of it(5)) for (var y of it(5)) break; closed === 5");
    counted("try { for (var x of it(5)) { try { break; } finally { closed += 10; } } } finally {} closed === 11");
    counted(
        "var t = it(5); t.next = function () { return { value: [], done: false }; }; \
         var r; try { for (var [a = (function () { throw 7; })()] of t); } catch (e) { r = e; } r === 7 && closed === 1",
    );
    // An iterator that finishes, or whose own next method throws, is not closed.
    counted("for (var x of it(2)); closed === 0");
    counted("var t = it(5); t.next = function () { throw 3; }; try { for (var x of t); } catch (e) {} closed === 0");
    // Nor is one whose result's `value` getter throws (sections 13.7.5.13 and 13.3.3.6).
    let bad_value = "var t = it(5); t.next = function () { return { done: false, get value() { throw 4; } }; };";
    counted(&format!("{bad_value} var r; try {{ for (var x of t); }} catch (e) {{ r = e; }} r === 4 && closed === 0"));
    counted(&format!("{bad_value} var r; try {{ var [a] = t; }} catch (e) {{ r = e; }} r === 4 && closed === 0"));
}

#[test]
fn closing_an_iterator_reports_a_bad_return_unless_an_exception_is_on_its_way() {
    let bad = "var bad = { [Symbol.iterator]: function () { return this; }, next: function () { return { value: 1, done: false }; }, \
               return: function () { return 1; } }; ";
    throws(&format!("{bad} for (var x of bad) break;"), "TypeError");
    truth(&format!("{bad} var r; try {{ for (var x of bad) throw new RangeError('x'); }} catch (e) {{ r = e; }} r instanceof RangeError"));
    let throwing = "var t = { [Symbol.iterator]: function () { return this; }, next: function () { return { value: 1, done: false }; }, \
                    return: function () { throw new SyntaxError('r'); } }; ";
    throws(&format!("{throwing} for (var x of t) break;"), "SyntaxError");
    truth(&format!("{throwing} var r; try {{ for (var x of t) throw 5; }} catch (e) {{ r = e; }} r === 5"));
    // A close that throws when `return` or a jump to an outer statement leaves the loop reaches
    // the enclosing catch clause. Inner iterators are closed first, and a throwing inner close
    // still closes the outer iterators.
    let caught = |src: &str| format!("{COUNTED}{throwing} var r; try {{ {src} }} catch (e) {{ r = e; }} r instanceof SyntaxError");
    for src in [
        "(function () { for (var x of t) return 1; })();",
        "(function () { for (var x of [1]) for (var y of t) return 1; })();",
        "outer: for (var i = 0; i < 2; i++) for (var x of t) continue outer;",
        "outer: for (var x of t) for (var y of [1, 2]) break outer;",
        "outer: for (var x of t) for (var y of it(5)) for (var z of it(5)) break outer;",
    ] {
        truth(&format!("{} && closed === {}", caught(src), src.matches("it(5)").count()));
    }
    truth(&format!("{} && closed === 1", caught("outer: for (var x of it(5)) for (var y of t) break outer;")));
    truth(&format!("{} && closed === 1", caught("(function () { for (var x of it(5)) for (var y of t) return 1; })();")));
}

#[test]
fn an_exception_that_closes_an_iterator_keeps_where_it_was_thrown() {
    let src = "var t = { [Symbol.iterator]: function () { return this; }, next: function () { return { value: 1, done: false }; }, \
               return: function () { return {}; } };\nfor (var x of t) {\n  if (x) throw 1;\n  x = String(x);\n}";
    // A collection runs at each reservation, so one runs while `return` is called.
    let mut realm = es();
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let r = realm.run(src);
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    let e = r.unwrap_err();
    assert_eq!((&e.kind, e.line, e.column), (&RunErrorKind::Thrown, 3, 10), "{e:?}");
    // A `return` getter that throws does not replace the exception (ECMA-262 2023 section 7.4.8).
    truth(
        "var t = { [Symbol.iterator]: function () { return this; }, next: function () { return { value: 1, done: false }; }, \
         get return() { throw 2; } }; var r; try { for (var x of t) throw 1; } catch (e) { r = e; } r === 1",
    );
}

#[test]
fn extends_null_and_bad_heritage() {
    truth("class N extends null {} Object.getPrototypeOf(N.prototype) === null && Object.getPrototypeOf(N) === Function.prototype");
    truth("class N extends null { constructor() { return Object.create(N.prototype); } } new N() instanceof N");
    throws("class N extends null {} new N();", "TypeError");
    throws("class B extends 3 {}", "TypeError");
    throws("var f = () => {}; class B extends f {}", "TypeError");
    throws("function F() {} F.prototype = 3; class B extends F {}", "TypeError");
    throws("class B extends B {}", "ReferenceError");
    throws("class A { m() {} } class B extends A.prototype.m {}", "TypeError");
}

#[test]
fn class_heritage_and_computed_keys_run_as_strict_mode_code() {
    throws("var o = {}; Object.defineProperty(o, 'x', { value: 1 }); class C { [(o.x = 2)]() {} }", "TypeError");
    throws("class C extends (undeclared = Object) {}", "ReferenceError");
    throws("var C = class { static [(undeclared = 'k')]() {} };", "ReferenceError");
    // The code around the class stays sloppy, after the class and in a handler of what it throws.
    truth("class C extends Object {} after = 1; after === 1");
    truth("try { class C extends (function () { throw 1; })() {} } catch (e) { caught = e; } caught === 1");
    truth("try { class C { [(function () { throw 2; })()]() {} } } catch (e) { caught = e; } caught === 2");
}

#[test]
fn a_class_extends_other_built_ins_but_new_on_it_throws() {
    let e4x = || Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
    assert_eq!(e4x().run("class X extends XML {} typeof X === 'function' && Object.getPrototypeOf(X) === XML"), Ok(JsValue::Bool(true)));
    for src in ["class X extends XML {} new X('<a/>');", "class X extends XML { constructor() { super('<a/>'); } } new X();"] {
        match e4x().run(src) {
            Err(RunError { kind: RunErrorKind::Thrown, message, .. }) => assert!(message.starts_with("TypeError"), "{src}: {message}"),
            other => panic!("{src}: {other:?}"),
        }
    }
    truth("class E extends RangeError {} var e = new E('m'); e instanceof E && e instanceof RangeError && e.message === 'm'");
}

#[test]
fn a_class_is_called_only_with_new() {
    throws("class A {} A();", "TypeError");
    throws("class A {} A.call({});", "TypeError");
    throws("class A { m() {} } new A.prototype.m();", "TypeError");
    throws("class A { static m() {} } new A.m();", "TypeError");
    throws("class A {} class B extends A {} B();", "TypeError");
    truth("class A {} var Bound = A.bind(null); new Bound() instanceof A");
}

#[test]
fn class_bindings_follow_let_rules() {
    throws("new A(); class A {}", "ReferenceError");
    truth("class A {} { class A { m() { return 2; } } } typeof A.prototype.m === 'undefined'");
    throws("class A { m() { A = 1; } } new A().m();", "TypeError");
    // The inner name is initialized only after every method is defined (section 14.5.14, steps
    // 21 and 23), so a computed key that reads it is a `ReferenceError`.
    throws("class A { [A]() {} }", "ReferenceError");
    throws("var C = class D { static [D]() {} };", "ReferenceError");
    truth("class A {} A = 1; A === 1");
    syntax("class A {} class A {}");
    syntax("if (1) class A {}");
    syntax("class {}");
    syntax("class A { constructor() {} constructor() {} }");
    syntax("class A { get constructor() {} }");
    syntax("class A { *constructor() {} }");
    syntax("class A { m() { super(); } }");
    syntax("class A extends Object { m() { super(); } }");
    syntax("function f() { super.x; }");
    syntax("super.x");
    syntax("new.target");
    syntax("class A { constructor() { var o = { f: function () { super.x; } }; } }");
}

#[test]
fn new_target_names_the_constructor_new_was_applied_to() {
    truth("function F() { return new.target; } new F() === F && F() === undefined");
    truth("function F() { return (() => new.target)(); } new F() === F");
    truth("function F() { this.t = new.target; } var B = F.bind(null); new B().t === F");
}

/// A direct `eval` inside a function reads the function's `new.target`, from an arrow function
/// and a nested `eval` too; outside a function, and through an indirect `eval`, it is a
/// `SyntaxError`.
#[test]
fn eval_inside_a_function_reads_its_new_target() {
    truth("function F() { return eval('new.target'); } new F() === F && F() === undefined");
    truth("function F() { 'use strict'; return eval('new.target'); } new F() === F");
    truth("function F() { return (() => eval('new.target'))(); } new F() === F");
    truth("function F() { return eval('eval(\"new.target\")'); } new F() === F");
    truth("class A { constructor() { this.t = eval('new.target'); } } class B extends A {} new B().t === B");
    throws("eval('new.target')", "SyntaxError");
    throws("(() => eval('new.target'))()", "SyntaxError");
    throws("function F() { return (0, eval)('new.target'); } new F()", "SyntaxError");
}

/// A direct `eval` inside a method reads `super` properties of the method's home object, from an
/// arrow function and a nested `eval` too; in a function that is not a method, at the top of a
/// script, through an indirect `eval` and in a `Function` body it is a `SyntaxError`.
#[test]
fn eval_inside_a_method_reads_super_properties() {
    truth("class A { get x() { return 'a' + this.n; } } class B extends A { m() { this.n = 1; return eval('super.x'); } } new B().m() === 'a1'");
    truth("class A { f() { return 3; } } class B extends A { m() { return (() => eval('super.f()'))(); } } new B().m() === 3");
    truth("class A { f() { return 3; } } class B extends A { m() { return eval('eval(\"super[\\'f\\']()\")'); } } new B().m() === 3");
    truth("class A { f() { return 3; } } class B extends A { m() { return eval('() => super.f()')(); } } new B().m() === 3");
    truth("class A {} class B extends A { m() { eval('super.y = 5'); return this.y; } } new B().m() === 5");
    truth("class A { static s() { return 4; } } class B extends A { static s() { return eval('super.s()'); } } B.s() === 4");
    truth("class A { constructor() { this.t = eval('super.constructor'); } } new A().t === Object");
    truth("var o = { __proto__: { x: 2 }, m() { 'use strict'; return eval('super.x'); } }; o.m() === 2");
    throws("function F() { return eval('super.x'); } F()", "SyntaxError");
    throws("eval('super.x')", "SyntaxError");
    throws("class A { m() { return (function () { return eval('super.x'); })(); } } new A().m()", "SyntaxError");
    throws("class A { m() { return (0, eval)('super.x'); } } new A().m()", "SyntaxError");
    throws("class A { m() { return Function('return super.x'); } } new A().m()", "SyntaxError");
}

/// A direct `eval` inside a derived class's constructor calls the superclass's constructor with
/// `super(…)` and binds `this` once; elsewhere `super(…)` in eval code is a `SyntaxError`.
#[test]
fn eval_inside_a_derived_constructor_calls_super() {
    let a = "class A { constructor(v) { this.a = v; this.t = new.target; } } ";
    truth(&format!(
        "{a}class B extends A {{ constructor() {{ eval('super(1)'); this.b = 2; }} }} var b = new B(); b.a === 1 && b.b === 2 && b.t === B && b instanceof B"
    ));
    truth(&format!("{a}class B extends A {{ constructor() {{ var r = eval('super(1)'); this.r = r === this; }} }} new B().r"));
    truth(&format!("{a}class B extends A {{ constructor() {{ (() => eval('super(1)'))(); }} }} new B().a === 1"));
    truth(&format!("{a}class B extends A {{ constructor() {{ 'use strict'; eval('super(1)'); }} }} new B().a === 1"));
    throws(&format!("{a}class B extends A {{ constructor() {{ super(1); eval('super(2)'); }} }} new B()"), "ReferenceError");
    throws(&format!("{a}class B extends A {{ constructor() {{ eval('super(1); super(2)'); }} }} new B()"), "ReferenceError");
    throws(&format!("{a}class B extends A {{ constructor() {{ eval('this'); super(1); }} }} new B()"), "ReferenceError");
    throws("class A { constructor() { eval('super()'); } } new A()", "SyntaxError");
    throws(&format!("{a}class B extends A {{ m() {{ eval('super()'); }} }} new B(1).m()"), "SyntaxError");
    throws(&format!("{a}class B extends A {{ constructor() {{ (function () {{ eval('super(1)'); }})(); }} }} new B()"), "SyntaxError");
    throws(&format!("{a}class B extends A {{ constructor() {{ (0, eval)('super(1)'); }} }} new B()"), "SyntaxError");
    throws(&format!("{a}class B extends A {{ constructor() {{ Function('super(1)'); }} }} new B()"), "SyntaxError");
    throws("function F() { eval('super()'); } F()", "SyntaxError");
    throws("eval('super()')", "SyntaxError");
}

/// A `Function` body reads its own `new.target`, wherever the `Function` constructor is called.
#[test]
fn a_function_body_reads_its_own_new_target() {
    truth("var G = Function('return new.target'); new G() === G && G() === undefined");
    truth("class A { m() { return Function('return new.target')(); } } new A().m() === undefined");
}

/// Eval code that uses `super` or `new.target` where it may not is a `SyntaxError` before any of
/// it runs, so `x = 1` ahead of the forbidden form leaves `x` at 0 (ECMA-262 2015 sections
/// 18.2.1.1 and 15.1.1).
#[test]
fn eval_code_with_a_forbidden_super_or_new_target_runs_none_of_it() {
    let a = "class A { constructor(v) { this.a = v; } } ";
    let calls = [
        "eval('x = 1; super.y');".to_string(),
        "class C { m() { (0, eval)('x = 1; super.y'); } } new C().m();".to_string(),
        "function F() { eval('x = 1; super.y'); } F();".to_string(),
        "class C { m() { (function () { eval('x = 1; super.y'); })(); } } new C().m();".to_string(),
        "eval('x = 1; super()');".to_string(),
        "class C { constructor() { eval('x = 1; super()'); } } new C();".to_string(),
        format!("{a}class B extends A {{ m() {{ eval('x = 1; super(1)'); }} }} new B(1).m();"),
        format!("{a}class B extends A {{ constructor() {{ (0, eval)('x = 1; super(1)'); }} }} new B();"),
        format!("{a}class B extends A {{ constructor() {{ (function () {{ eval('x = 1; super(1)'); }})(); }} }} new B();"),
        "function F() { eval('x = 1; super()'); } F();".to_string(),
        "eval('x = 1; new.target');".to_string(),
        "(() => eval('x = 1; new.target'))();".to_string(),
        "function F() { (0, eval)('x = 1; new.target'); } new F();".to_string(),
    ];
    let ran: Vec<&String> = calls
        .iter()
        .filter(|call| {
            let src = format!("var x = 0, e; try {{ {call} }} catch (err) {{ e = err; }} x === 0 && e instanceof SyntaxError");
            run(&src) != JsValue::Bool(true)
        })
        .collect();
    assert!(ran.is_empty(), "eval code ran or did not throw a SyntaxError: {ran:#?}");
}

/// The `Function` constructor throws the `SyntaxError` for `super` in the body or a parameter
/// itself, so it returns no function to call and `x = 1` in the body never runs (ECMA-262 2015
/// section 19.2.1.1.1).
#[test]
fn a_function_body_with_super_is_not_made() {
    let a = "class A { constructor(v) { this.a = v; } } ";
    let calls = [
        "class C { m() { f = Function('x = 1; super.y'); } } new C().m();".to_string(),
        "class C { m() { f = Function('a = super.y', 'x = 1'); } } new C().m();".to_string(),
        "f = Function('x = 1; super.y');".to_string(),
        format!("{a}class B extends A {{ constructor() {{ super(1); f = Function('x = 1; super(1)'); }} }} new B();"),
        "f = Function('x = 1; super()');".to_string(),
    ];
    let made: Vec<&String> = calls
        .iter()
        .filter(|call| {
            let src =
                format!("var x = 0, f, e; try {{ {call} f(); }} catch (err) {{ e = err; }} f === undefined && x === 0 && e instanceof SyntaxError");
            run(&src) != JsValue::Bool(true)
        })
        .collect();
    assert!(made.is_empty(), "Function made a function or did not throw a SyntaxError: {made:#?}");
}

#[test]
fn deep_class_chains_stay_within_the_limits() {
    let src = "var C = class {}; for (var i = 0; i < 2000; i++) { C = class extends C {}; } new C();";
    let e = Realm::with_options(es_options(), Limits { frames: 500, ..Limits::default() }).run(src).unwrap_err();
    assert!(matches!(e.kind, RunErrorKind::Limit(_)), "{e:?}");
    let mut realm = Realm::with_options(es_options(), Limits { fuel: 50_000, ..Limits::default() });
    let e = realm.run("class A { constructor() { new B(); } } class B extends A {} new B();").unwrap_err();
    assert!(matches!(e.kind, RunErrorKind::Limit(_)), "{e:?}");
}

#[test]
fn classes_survive_collections_while_they_are_made() {
    let src = "var total = 0; for (var i = 0; i < 200; i++) { \
        class A { constructor(x) { this.x = x; } m() { return this.x; } static s() { return 1; } get g() { return 1; } } \
        class B extends A { constructor() { super(1); } m() { return super.m() + 1; } } \
        total += new B().m() + B.s() + new B().g; } total";
    let mut completed = 0;
    for kib in (16..400).step_by(4) {
        let mut realm = Realm::with_options(es_options(), Limits { heap_bytes: kib << 10, ..Limits::default() });
        match realm.run(src) {
            Ok(v) => {
                assert_eq!(v, JsValue::Number(800.0), "{kib} KiB");
                completed += 1;
            }
            Err(e) => assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{kib} KiB: {e:?}"),
        }
    }
    assert!(completed > 0);
}

#[test]
fn array_patterns_step_the_iterator_and_close_it() {
    truth("var [a, , b = 3, ...c] = [1, 2, undefined, 4, 5]; a === 1 && b === 3 && c.join() === '4,5'");
    truth("var [a, b] = 'xy'; a + b === 'xy'");
    truth("var [a, b] = [1]; a === 1 && b === undefined");
    truth("let [[a], [b]] = [[1], [2]]; a + b === 3");
    truth("var [...[a, b]] = [1, 2]; a + b === 3");
    counted("var [a] = it(5); closed === 1 && a === 1");
    counted("var [a, ...r] = it(2); closed === 0 && r.join() === '2'");
    counted("var [] = it(5); closed === 1");
    counted("var [a, b] = it(1); closed === 0 && b === undefined");
    // A hole steps the iterator without reading the result's `value`.
    let bad_value = "var t = it(5); t.next = function () { return { done: false, get value() { throw 4; } }; };";
    counted(&format!("{bad_value} var [,] = t; closed === 1"));
    counted(&format!("{bad_value} [,] = t; for (let [,] of [t]); closed === 2"));
    counted("try { var [a = (function () { throw 1; })()] = it(0); } catch (e) {} closed === 0");
    counted("try { var [a, b = (function () { throw 1; })()] = [1]; } catch (e) {} closed === 0");
    counted("var o = { set p(v) { throw 2; } }; try { [o.p] = it(5); } catch (e) {} closed === 1");
    throws("var [a] = {};", "TypeError");
    throws("var [a] = 1;", "TypeError");
}

#[test]
fn object_patterns_read_properties_by_name() {
    truth("let { x, y: z = 2, ['w' + 1]: w } = { x: 1, w1: 4 }; x === 1 && z === 2 && w === 4");
    truth("const [{ a: [b] }] = [{ a: [7] }]; b === 7");
    truth("var { length } = 'abc'; length === 3");
    truth("var s = Symbol(); var { [s]: v } = { [s]: 9 }; v === 9");
    truth("var { 0: a, 'b c': b } = { 0: 1, 'b c': 2 }; a + b === 3");
    truth(
        "var order = []; var o = { get a() { order.push('a'); return 1; }, get b() { order.push('b'); return 2; } }; \
           var { b, a } = o; order.join() === 'b,a'",
    );
    // A `var` pattern's names are resolved before their values are read (sections 13.3.3.6
    // and 13.3.3.7).
    truth(
        "var o = { x: 0 }; var t = { [Symbol.iterator]: function () { return this; }, \
         next: function () { delete o.x; return { value: 1, done: false }; }, return: function () { return {}; } }; \
         with (o) { var [x] = t; } o.x === 1 && x === undefined",
    );
    truth("var o = { y: 0 }; with (o) { var { a: y } = { get a() { delete o.y; return 2; } }; } o.y === 2 && y === undefined");
}

#[test]
fn destructuring_assignment_writes_to_any_assignment_target() {
    truth("var a = 1, b = 2; [a, b] = [b, a]; a === 2 && b === 1");
    truth("var a; var v = [1, 2]; var r = ([a] = v); r === v && a === 1");
    truth("var o = {}; [o.a, o['b']] = [1, 2]; ({ c: o.c } = { c: 3 }); o.a + o.b + o.c === 6");
    truth("var a, b; ({ a, b = 5 } = { a: 1 }); a === 1 && b === 5");
    truth("var x, y; [x = 1, [y] = [2]] = []; x === 1 && y === 2");
    truth("var r = []; var a; [a = r.push('default')] = [undefined]; a === 1 && r.length === 1");
}

#[test]
fn destructured_parameters_and_catch_clauses() {
    truth("function f([a, b], { c } = { c: 3 }) { return a + b + c; } f([1, 2]) === 6");
    truth("(([a], { b }) => a + b)([1], { b: 2 }) === 3");
    truth("function f(...[a, b]) { return a + b; } f(1, 2) === 3");
    truth("function f(a, [b], c = 1) {} f.length === 2");
    truth("function f({ a }, b) {} f.length === 2");
    truth("function f([a], b = a) { return b; } f([4]) === 4");
    truth("function f({ a }) { var a; return a; } f({ a: 6 }) === 6");
    truth("var r; try { throw { m: 'x', d: [1] }; } catch ({ m, d: [n] }) { r = m + n; } r === 'x1'");
    truth("var r; try { throw [1, 2]; } catch ([a, b]) { r = function () { return a + b; }; } r() === 3");
    // A function in a block is not also made a `var` when that `var` would clash with a
    // destructured catch parameter (ECMA-262 11th edition sections B.3.3 and B.3.5).
    truth("function g() { try { throw [1]; } catch ([f]) { { function f() {} } } return typeof f; } g() === 'undefined'");
    truth("try { throw {}; } catch ({ h }) { { function h() {} } } typeof h === 'undefined'");
    truth("function g() { try { throw 1; } catch (f) { { function f() {} } } return typeof f; } g() === 'function'");
    throws("function f({ a }) {} f();", "TypeError");
    throws("try { throw null; } catch ({ a }) {}", "TypeError");
    throws("function f([a], b = a) {} f([]); f(undefined);", "TypeError");
}

#[test]
fn defaults_run_only_for_undefined() {
    truth(
        "var n = 0; function d() { n++; return 5; } var [a = d()] = [null]; var { b = d() } = { b: 0 }; var [c = d()] = []; \
         var { e = d() } = { e: undefined }; a === null && b === 0 && c === 5 && e === 5 && n === 2",
    );
    truth("var n = 0; function f([a = n++] = [], { b = n++ } = {}) { return a + b; } f([3], { b: 4 }) === 7 && n === 0");
}

#[test]
fn destructuring_undefined_or_null_is_a_type_error() {
    throws("var { a } = null;", "TypeError");
    throws("var {} = undefined;", "TypeError");
    throws("var [a] = null;", "TypeError");
    throws("({ a } = undefined);", "TypeError");
    throws("for (var { a } of [null]);", "TypeError");
    throws("let { a: { b } } = { a: null };", "TypeError");
    truth("var { toFixed } = 1; typeof toFixed === 'function'");
}

#[test]
fn object_literals_take_shorthand_and_computed_names() {
    truth("var a = 1; var o = { a, ['b' + 1]: 2 }; o.a === 1 && o.b1 === 2");
    truth("var s = Symbol('k'); var o = { [s]: 3 }; o[s] === 3 && Object.keys(o).length === 0");
    truth("var o = { get ['x' + 1]() { return 4; }, set ['x' + 1](v) { this.y = v; } }; o.x1 = 5; o.x1 === 4 && o.y === 5");
    truth("var order = []; var o = { [(order.push(1), 'a')]: order.push(2) }; order.join() === '1,2' && o.a === 2");
}

#[test]
fn bad_patterns_are_syntax_errors() {
    for src in [
        "({ a = 1 });",
        "var o = { a = 1 };",
        "[...a, b] = [];",
        "[...a,] = [];",
        "var [...a, b] = [];",
        "({ get a() { return 1; } } = {});",
        "([a]) = [];",
        "[(a = 1)] = [];",
        "[a()] = [];",
        "[a + 1] = [];",
        "'use strict'; [eval] = [];",
        "'use strict'; var { arguments } = {};",
        "var [a];",
        "const { a };",
        "for (var x = 1 of []) ;",
        "for (let x = 1 of []) ;",
        "for (var [x] = 1 in {}) ;",
        "for (x of [], []) ;",
        "for (let.x of []) ;",
        "for (async of []) ;",
        "for (var x of []) let\n[a] = 0;",
        "if (1) let [a] = [];",
        "for (a() of []) ;",
        "function f([a]) { 'use strict'; }",
        "function f([a, a]) {}",
        "function f(a, [a]) {}",
        "([a, a]) => 1;",
        "try {} catch ([e, e]) {}",
        "try {} catch ([e]) { for (var e of []); }",
        "({ a: 1 } = {});",
        "[...[a] = []] = [];",
        "var a; [a = { b = 1 }] = [];",
        "var a; ({ a = { b = 1 } } = {});",
        "var a; ({ [{ b = 1 }]: a } = {});",
        "for ([a = { b = 1 }] of []) ;",
        "(a = { b = 1 }) => 0;",
        "([a = { b = 1 }]) => 0;",
    ] {
        syntax(src);
    }
    // A shorthand property with an initializer is a target only in the pattern that holds it.
    truth("var a, b; [{ b = 1 }] = [{}]; ({ a: { b = 2 } = {} } = {}); b === 2");
    truth("var f = ({ a = 1 }, [{ b = 2 }] = [{}]) => a + b; f({}) === 3");
    // `of` stays a name.
    truth("var of = [1]; var n = 0; for (var x of of) n += x; n === 1");
}

#[test]
fn large_patterns_take_their_shorthand_defaults() {
    let defaults = (0..20_000).map(|i| format!("a{i} = {i}")).collect::<Vec<_>>().join(", ");
    truth(&format!("({{ {defaults} }} = {{}}); a0 === 0 && a19999 === 19999"));
    truth(&format!("var f = ({{ {defaults} }}) => a19999; f({{}}) === 19999"));
    // A shorthand default inside a default value or a computed name is still an error.
    syntax(&format!("({{ {defaults}, b = {{ c = 1 }} }} = {{}});"));
    syntax(&format!("({{ [{{ c = 1 }}]: b, {defaults} }} = {{}});"));
    let small = "[{ b = 1 }] = [{}]; ".repeat(20_000);
    truth(&format!("var b; {small} b === 1"));
    syntax(&format!("var b; {small} ({{ c = 1 }});"));
}

#[test]
fn a_realm_without_the_later_built_ins_walks_arrays_arguments_and_strings() {
    let mut realm = Realm::new();
    realm.set_es2015(true);
    let src = "var s = ''; for (var x of [1, 2]) s += x; for (var c of 'a\\uD83D\\uDE00') s += c.length; \
               (function () { for (var a of arguments) s += a; })(3); var [p, ...q] = 'xyz'; \
               s === '1212' + '3' && [...[4, 5]].length === 2 && p === 'x' && q.join('') === 'yz'";
    assert_eq!(realm.run(src), Ok(JsValue::Bool(true)));
    let boxed = "var b = new String('ab'); b.toString = function () { return 'cd'; }; \
                 [...new String('ab')].join() === 'a,b' && [...b].join() === 'c,d'";
    assert_eq!(realm.run(boxed), Ok(JsValue::Bool(true)));
    let r = realm.run("for (var x of {}) {}");
    assert!(matches!(&r, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("TypeError")), "{r:?}");
}

#[test]
fn for_of_and_patterns_stay_within_the_limits() {
    let endless = "{ [Symbol.iterator]: function () { return { next: function () { return { value: 1, done: false }; } }; } }";
    for src in [format!("for (var x of {endless});"), format!("var [...r] = {endless};")] {
        let mut realm = Realm::with_options(es_options(), Limits { fuel: 10_000, ..Limits::default() });
        let e = realm.run(&src).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel), "{src}: {e:?}");
    }
    // Spread and a rest element reserve each new element's whole size, its index name included,
    // so the run ends at the heap limit without passing it, wherever the limit falls. A realm
    // without `Symbol.iterator` walks the array by index and makes no result objects.
    let walking = |limits: Limits| {
        let mut realm = Realm::with_options(Options::default(), limits);
        realm.set_es2015(true);
        realm
    };
    let setup = "var a = []; for (var i = 0; i < 2000; i++) a.push(i); 0";
    let mut measure = walking(Limits::default());
    assert_eq!(measure.run(setup), Ok(JsValue::Number(0.0)));
    measure.interp().collect_garbage();
    let base = measure.interp().heap.bytes + 100_000;
    let mut wrong = Vec::new();
    for src in ["var b = [...a]; 0", "var [...b] = a; 0"] {
        for heap_bytes in (base..base + 128).step_by(2) {
            let mut realm = walking(Limits { heap_bytes, ..Limits::default() });
            assert_eq!(realm.run(setup), Ok(JsValue::Number(0.0)));
            let r = realm.run(src).map_err(|e| e.kind);
            let bytes = realm.interp().heap.bytes;
            if r != Err(RunErrorKind::Limit(LimitKind::Heap)) || bytes > heap_bytes {
                wrong.push((src, heap_bytes, r, bytes));
            }
        }
    }
    assert!(wrong.is_empty(), "runs that ended past the heap limit: {wrong:?}");
    // Patterns nested past the nesting limit are a SyntaxError.
    for src in [format!("var {}a{} = 1;", "[".repeat(5000), "]".repeat(5000)), format!("({}a{} = 1);", "[".repeat(5000), "]".repeat(5000))] {
        let kind = crate::tests::with_stack(1 << 20, || es().run(&src).unwrap_err().kind);
        assert_eq!(kind, RunErrorKind::Syntax, "{}", &src[..20]);
    }
}

// ---- the language mode ----

#[test]
fn without_the_option_the_new_forms_are_syntax_errors() {
    for src in [
        "let x = 1; x",
        // Off, [`Options::var_constants`] reads no `const` either.
        "const c = 1;",
        "var f = x => x;",
        "`t`",
        "function f(a = 1) {}",
        "function f(...r) {}",
        "f(...a)",
        "[...a]",
        "class A {}",
        "var C = class {};",
        "function F() { return new.target; }",
        "for (var x of []) {}",
        "var [a] = [1];",
        "var { a } = {};",
        "({ a } = {});",
        "function f([a]) {}",
        "try {} catch ({ a }) {}",
        "var o = { ['a']: 1 };",
    ] {
        let r = Realm::new().run(src);
        assert!(matches!(r, Err(RunError { kind: RunErrorKind::Syntax, .. })), "{src}: {r:?}");
        let extendscript = Options { e4x: true, preprocessor_lines: true, ..Options::default() };
        let r = Realm::with_options(extendscript, Limits::default()).run(src);
        assert!(matches!(r, Err(RunError { kind: RunErrorKind::Syntax, .. })), "{src}: {r:?}");
    }
    // `let` stays a name outside strict mode code.
    assert_eq!(Realm::new().run("var let = 1; let"), Ok(JsValue::Number(1.0)));
}

#[test]
fn code_made_at_run_time_reads_the_realm_s_language() {
    truth("eval('let a = 1; `${a}`') === '1'");
    truth("new Function('a = 2', 'return a')() === 2");
    truth("Function('...r', 'return r.length')(1, 2) === 2");
    let legacy = Realm::new().run("eval('let a = 1;')");
    assert!(matches!(&legacy, Err(RunError { kind: RunErrorKind::Thrown, message, .. }) if message.starts_with("SyntaxError")), "{legacy:?}");
}

/// Starts `src` with the option `start`, turns it to `!start` once the run has paused, and gives
/// the run's value.
fn run_switching_language(src: &str, start: bool) -> Result<JsValue, RunError> {
    let mut realm = Realm::with_options(Options { es2015: start, ..Options::default() }, Limits::default());
    realm.start(src)?;
    assert_eq!(realm.advance(20)?, crate::Progress::Paused);
    realm.set_es2015(!start);
    loop {
        if let crate::Progress::Done(v) = realm.advance(1000)? {
            assert_eq!(realm.interp().options.es2015, !start, "the new language applies once the run ends");
            return Ok(v);
        }
    }
}

#[test]
fn a_run_keeps_its_language_for_the_code_it_evaluates() {
    let src = "for (var i = 0; i < 200; i++) {} ";
    assert_eq!(run_switching_language(&format!("{src} eval('let a = 1; a')"), true), Ok(JsValue::Number(1.0)));
    let legacy = run_switching_language(&format!("{src} var r; try {{ eval('let a = 1; a'); }} catch (e) {{ r = e.name; }} r"), false);
    assert_eq!(legacy, Ok(JsValue::String("SyntaxError".into())));
}

// ---- robustness ----

const FRAGMENTS: &[&str] = &[
    " of ",
    "...",
    "let ",
    "const ",
    "var ",
    "x",
    "y",
    "=",
    "=>",
    "(",
    ")",
    "{",
    "}",
    "[",
    "]",
    "...",
    ",",
    ";",
    "`",
    "${",
    "a",
    "1",
    "+",
    "function ",
    "f",
    "return ",
    "for (",
    " in ",
    "if (",
    "this",
    "arguments",
    "new ",
    "\n",
    "'use strict';",
    ".",
    "?",
    ":",
    "\\",
    "switch (",
    "case ",
    "default:",
    "break;",
    "class ",
    " extends ",
    "super",
    "static ",
    "get ",
    "constructor",
    "new.target",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn arbitrary_es2015_fragment_programs_never_panic(parts in proptest::collection::vec(0..FRAGMENTS.len(), 0..60)) {
        let src: String = parts.iter().map(|&i| FRAGMENTS[i]).collect();
        let mut realm = Realm::with_options(es_options(), Limits { fuel: 20_000, heap_bytes: 1 << 20, frames: 200, reentry: 8 });
        if let Err(e) = realm.run(&src) {
            prop_assert!(e.kind != RunErrorKind::Internal, "{src:?}: {e:?}");
        }
    }

    #[test]
    fn arbitrary_es2015_text_never_panics(src in "[`$\\{\\}=>.()a-c1 ;,\\[\\]\\\\\n]{0,80}") {
        let mut realm = Realm::with_options(es_options(), Limits { fuel: 20_000, heap_bytes: 1 << 20, frames: 200, reentry: 8 });
        if let Err(e) = realm.run(&src) {
            prop_assert!(e.kind != RunErrorKind::Internal, "{src:?}: {e:?}");
        }
    }
}
