//! The `export` and `import` statements between script engines, and the runs that call an exported
//! function.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

fn options() -> Options {
    Options { engine_statements: true, ..Options::default() }
}

fn limits() -> Limits {
    Limits { fuel: 10_000_000, ..Limits::default() }
}

/// Two realms: `library`, which has run `source`, and one that imports from it as the engine
/// `library` and runs each call to its end inside the host function.
fn linked(source: &str) -> (Rc<RefCell<Realm>>, Realm) {
    linked_with(options(), source)
}

/// [`linked`] with a `library` that has the options `with`.
fn linked_with(with: Options, source: &str) -> (Rc<RefCell<Realm>>, Realm) {
    let mut library = Realm::with_options(with, limits());
    library.set_engine_links(EngineLinks {
        export: Rc::new(|| Ok(())),
        import: Rc::new(|_, _| Err(HostError::Error("no other engine".into()))),
        call: Rc::new(|_| Err(HostError::Error("no other engine".into()))),
    });
    library.run(source).unwrap();
    let library = Rc::new(RefCell::new(library));
    let (importing, calling) = (library.clone(), library.clone());
    let mut importer = Realm::with_options(options(), limits());
    importer.set_engine_links(EngineLinks {
        export: Rc::new(|| Err(HostError::Error("no engine to export from".into()))),
        import: Rc::new(move |_, name| {
            let realm = importing.borrow();
            let names = name.map_or_else(|| realm.exports(), |n| vec![n.to_string()]);
            Ok(names.into_iter().filter_map(|n| realm.exported(&n).map(|x| (n, x))).collect())
        }),
        call: Rc::new(move |c| {
            let realm = &mut *calling.borrow_mut();
            realm.set_source_parsed(c.meter.parsed.get());
            let started = realm.start_call(&c.name, c.args, c.meter.fuel.get(), c.meter.depth.get());
            let ended = started.and_then(|()| {
                loop {
                    if let Progress::Done(v) = realm.advance(1000)? {
                        return Ok(v);
                    }
                }
            });
            c.meter.fuel.set(realm.fuel_left());
            c.meter.parsed.set(realm.source_parsed());
            match ended {
                Ok(JsValue::Number(n)) => Ok(Data::Number(n)),
                Ok(_) => Ok(Data::Undefined),
                Err(e) if e.kind == RunErrorKind::Thrown => Err(realm.thrown_error()),
                Err(e) => match e.kind {
                    RunErrorKind::Limit(kind) => Err(HostError::Limit(kind)),
                    _ => Err(HostError::Abort(e.message)),
                },
            }
        }),
    });
    (library, importer)
}

fn text(r: Result<JsValue, RunError>) -> String {
    match r {
        Ok(JsValue::String(s)) => s,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_statements_are_read_only_with_their_option_and_never_in_a_module() {
    let valid = [
        "export a;",
        "export a, b\nvar a, b;",
        "import lib.a;",
        "import lib.a, other.b, lib.*;",
        "import lib.*\nvar x;",
        "function f() { import lib.a; return a; }",
        "if (1) import lib.a; else export b;",
        "import if.a, null.*;",
    ];
    for source in valid {
        assert!(parse(source, &options()).is_ok(), "{source}");
        assert!(parse(source, &Options::default()).is_err(), "{source} without the option");
        assert!(parse_module(source, &options()).is_err(), "{source} in a module");
    }
    for source in [
        "export;",
        "export *;",
        "export {a};",
        "export default 1;",
        "export null;",
        "export a, if;",
        "export var a;",
        "export a.b;",
        "export a,;",
        "import a;",
        "import 'lib';",
        "import lib.;",
        "import lib.a.b;",
        "import lib.a b;",
        "import lib['a'];",
        "import a from 'lib';",
        "import lib.if;",
        "'use strict'; import lib.eval;",
    ] {
        assert!(parse(source, &options()).is_err(), "{source}");
    }
}

#[test]
fn a_realm_exports_its_global_variables_and_lets_and_not_its_getters() {
    let source = "export a, f, o, missing, late, hidden, a;\nvar a = 'x', o = {}, own = 1;\nfunction f() {}\n\
                  Object.defineProperty(this, 'hidden', {get: function () { return 1; }});";
    let (library, _) = linked(source);
    let library = library.borrow();
    assert_eq!(library.exports(), ["a", "f", "hidden", "late", "missing", "o"]);
    assert_eq!(library.exported("a"), Some(Exported::Value(Data::String("x".into()))));
    assert_eq!(library.exported("f"), Some(Exported::Function));
    assert_eq!((library.exported("o"), library.exported("hidden")), (Some(Exported::Refused), Some(Exported::Refused)));
    assert_eq!((library.exported("missing"), library.exported("own")), (None, None));
    let mut es2015 = Realm::with_options(Options { es2015: true, ..options() }, limits());
    es2015.set_engine_links(EngineLinks {
        export: Rc::new(|| Ok(())),
        import: Rc::new(|_, _| Ok(Vec::new())),
        call: Rc::new(|_| Ok(Data::Undefined)),
    });
    es2015.run("export a, s;\nlet a = 2;\nconst s = Symbol('s');").unwrap();
    assert_eq!((es2015.exported("a"), es2015.exported("s")), (Some(Exported::Value(Data::Number(2.0))), Some(Exported::Refused)));
}

#[test]
fn a_realm_exports_a_limited_number_of_names() {
    let (library, _) = linked("var a = 1;");
    let names: Vec<String> = (0..MAX_EXPORTS).map(|n| format!("n{n}")).collect();
    let mut library = library.borrow_mut();
    library.run(&format!("export {};", names.join(", "))).unwrap();
    library.run("export n0;").unwrap();
    let e = library.run("export another;").unwrap_err();
    assert!(e.message.starts_with("RangeError"), "{e}");
}

#[test]
fn a_realm_without_links_throws_at_the_statements() {
    for source in ["export a;", "import lib.a;", "import lib.*;"] {
        let e = Realm::with_options(options(), limits()).run(source).unwrap_err();
        assert!(e.kind == RunErrorKind::Thrown && e.message.starts_with("Error: "), "{source}: {e}");
    }
}

#[test]
fn an_import_of_all_names_declares_global_variables() {
    let (_library, mut importer) = linked("export a, f;\nvar a = 1;\nfunction f(n) { return n + a; }");
    let source = "function g() { import lib.*; }\ng();\n[a, f(2), delete a, typeof a, f.length].join()";
    assert_eq!(text(importer.run(source)), "1,3,false,number,0");
    let mut es2015 = importer;
    es2015.set_es2015(true);
    let e = es2015.run("let b = 1;\nlet f2 = 2;\nimport lib.*;\nlet a2 = a;").err();
    assert_eq!(e, None);
    let (_library, mut importer) = linked("export a;\nvar a = 1;");
    importer.set_es2015(true);
    let e = importer.run("let a = 5;\nimport lib.*;").unwrap_err();
    assert!(e.message.starts_with("SyntaxError: redeclaration of 'a'"), "{e}");
}

#[test]
fn a_named_import_requires_one_entry_with_the_requested_name() {
    let entry = |name: &str| (name.to_string(), Exported::Value(Data::Number(1.0)));
    for entries in [vec![], vec![entry("extra"), entry("value")], vec![entry("other")]] {
        let mut importer = Realm::with_options(options(), limits());
        importer.set_engine_links(EngineLinks {
            export: Rc::new(|| Ok(())),
            import: Rc::new(move |_, _| Ok(entries.clone())),
            call: Rc::new(|_| Ok(Data::Undefined)),
        });
        let e = importer.run("import lib.value;").unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Internal);
        assert_eq!(e.message, "invalid reply to a named import");
    }
}

#[test]
fn non_strict_imports_leave_read_only_globals_alone() {
    let (_library, mut importer) = linked("export a, b;\nvar a = 2, b = 3;");
    importer.run("Object.defineProperty(this, 'a', {value: 1});").unwrap();
    assert_eq!(text(importer.run("import lib.a;\n[a, typeof b].join()")), "1,undefined");
    assert_eq!(text(importer.run("import lib.*;\n[a, b].join()")), "1,3");
}

/// A call that ends before its first statement leaves the caller the fuel it gave. Here the realm gets the globals of
/// another language version at the call and its global object takes no new property.
#[test]
fn a_call_that_cannot_begin_leaves_the_callers_fuel() {
    let source = "export spin;\nfunction spin() {}\nObject.preventExtensions(this);";
    let (library, _importer) = linked_with(Options { es2015: false, ..options() }, source);
    let mut library = library.borrow_mut();
    assert_eq!(library.exported("spin"), Some(Exported::Function));
    library.set_es2015(true);
    library.start_call("spin", vec![], 1234, 0).unwrap_err();
    assert_eq!(library.fuel_left(), 1234);
}

/// The run's fuel is the caller's: what a call uses is gone from it, and a call that uses it up ends
/// the run.
#[test]
fn a_call_uses_the_fuel_of_the_run_that_makes_it() {
    let (_library, mut importer) = linked("export spin;\nfunction spin(n) { for (var i = 0; i < n; i++) {} }");
    importer.run("import lib.spin;\nspin(1);").unwrap();
    let short = importer.fuel_left();
    importer.run("spin(10000);").unwrap();
    assert!(importer.fuel_left() + 10_000 < short);
    let e = importer.run("try { spin(1 / 0); } catch (e) {}").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel));
    assert_eq!(importer.fuel_left(), 0);
}

#[test]
fn a_thrown_value_keeps_its_kind_and_whose_text_it_is() {
    let source = "export f;\nfunction f(n) {\n  if (n === 0) throw null;\n  if (n === 1) throw new RangeError('r: s');\n  \
                  if (n === 2) throw {};\n  if (n === 3) throw new SyntaxError();\n  \
                  if (n === 5) throw {name: 'TypeError: custom', message: 'm'};\n  undefined.x;\n}";
    let (library, _) = linked(source);
    let library = &mut *library.borrow_mut();
    let mut thrown = |n: f64| {
        library.start_call("f", vec![Data::Number(n)], 1_000_000, 0).unwrap();
        library.advance(1_000_000).unwrap_err();
        library.thrown_error()
    };
    let authored = |e: HostError| HostError::Authored(Box::new(e));
    assert_eq!(thrown(0.0), HostError::Thrown(Data::Null));
    assert_eq!(thrown(1.0), authored(HostError::Range("r: s".into())));
    assert!(matches!(thrown(2.0), HostError::Authored(_)));
    assert_eq!(thrown(3.0), authored(HostError::Syntax(String::new())));
    assert_eq!(thrown(5.0), authored(HostError::Error("TypeError: custom: m".into())));
    assert!(matches!(thrown(4.0), HostError::Type(_)), "the interpreter's own error");
}

#[test]
fn a_thrown_symbol_reaches_the_caller_as_an_error() {
    let es2015 = Options { es2015: true, ..options() };
    let (_library, mut importer) = linked_with(es2015, "export fail;\nfunction fail() { throw Symbol('stop'); }");
    let source = "import lib.fail;\nvar caught;\ntry { fail(); } catch (e) { caught = [e instanceof Error, e.name, e.message].join(); }\ncaught";
    assert_eq!(text(importer.run(source)), "true,Error,Symbol(stop)");
}

#[test]
fn an_exported_call_checks_its_reentry_depth_before_running() {
    let (library, _) = linked("export f;\nvar calls = 0;\nfunction f() { return ++calls; }");
    let mut library = library.borrow_mut();
    library.set_limits(Limits { reentry: 2, ..limits() });
    for depth in [2, usize::MAX] {
        let e = library.start_call("f", vec![], 1_000, depth).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Reentry), "{depth}");
        assert!(!library.is_running(), "{depth}");
    }
    library.start_call("f", vec![], 1_000, 1).unwrap();
    assert_eq!(library.advance(1_000).unwrap(), Progress::Done(JsValue::Number(1.0)));
}

#[test]
fn an_exported_call_refuses_object_arguments_before_running() {
    let (library, _) = linked("export f;\nvar calls = 0;\nfunction f() { ++calls; }");
    let mut library = library.borrow_mut();
    for arg in [Data::Array(vec![]), Data::Object(vec![])] {
        let e = library.start_call("f", vec![arg], 1_000, 0).unwrap_err();
        assert_eq!(e.kind, RunErrorKind::Thrown);
        assert_eq!(e.message, "TypeError: objects cannot pass between script engines");
    }
    assert_eq!(library.run("calls").unwrap(), JsValue::Number(0.0));
}

/// A call that waits gets its answer, or an error the script can catch, from outside the run.
#[test]
fn a_waiting_call_can_be_answered_with_an_error() {
    let mut r = Realm::with_options(options(), limits());
    r.define_host_function("ask", Vec::new(), Rc::new(|_| Err(HostError::Wait))).unwrap();
    r.start("var got = []; try { ask(); } catch (e) { got.push(e.message); } got.push(ask()); got.join()").unwrap();
    assert_eq!(r.advance(1000).unwrap(), Progress::Paused);
    r.answer_error(HostError::Error("gone".into())).unwrap();
    assert_eq!(r.advance(1000).unwrap(), Progress::Paused);
    r.set_fuel_left(500);
    r.answer(Data::Number(4.0)).unwrap();
    assert_eq!(r.advance(1000).unwrap(), Progress::Done(JsValue::String("gone,4".into())));
    assert!(r.fuel_left() < 500);
    assert_eq!(r.answer_error(HostError::Abort("x".into())).unwrap_err().kind, RunErrorKind::Internal, "no call waits");
}

#[test]
fn a_string_with_half_a_surrogate_pair_passes_unchanged() {
    let (library, mut importer) = linked("export half, same;\nvar half = '\\uD800x';\nfunction same(s) { return s === half ? s.length : -1; }");
    assert_eq!(text(importer.run("import lib.*;\n[half === '\\uD800x', same(half)].join()")), "true,2");
    let library = &mut *library.borrow_mut();
    library.run("export give;\nfunction give(s) { return half; }").unwrap();
    library.start_call("give", Vec::new(), 1000, 0).unwrap();
    library.advance(1000).unwrap();
    assert_eq!(library.returned(), Some(Data::Units(vec![0xD800, u16::from(b'x')])));
}

/// A proxy's `apply` trap runs as the call starts, in the fuel a run may take without a pause.
#[test]
fn a_call_that_cannot_pause_as_it_starts_ends_at_the_unbroken_limit() {
    let mut library = Realm::with_options(Options { es2015: true, ..options() }, limits());
    library.set_engine_links(EngineLinks {
        export: Rc::new(|| Ok(())),
        import: Rc::new(|_, _| Ok(Vec::new())),
        call: Rc::new(|_| Ok(Data::Undefined)),
    });
    library.run("export spin;\nvar spin = new Proxy(function () {}, {apply: function () { while (true) {} }});").unwrap();
    library.set_unbroken_fuel(1000);
    let e = library.start_call("spin", Vec::new(), 1_000_000, 0).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Unbroken));
    assert_eq!(library.fuel_left(), 999_000);
}

/// The source a call evaluates counts as source of the run that makes it.
#[test]
fn a_run_counts_the_source_its_calls_parse() {
    let (_library, mut importer) = linked("export f;\nfunction f(s) { return eval(s); }");
    let source = "import lib.f;\nf('1 + 1');";
    importer.run(source).unwrap();
    assert_eq!(importer.source_parsed(), source.len() + "1 + 1".len());
}

/// The calls of one run share the source the realm may parse.
#[test]
fn the_calls_of_a_run_parse_a_limited_amount_of_source_together() {
    let mut library = Realm::with_options(Options { max_source_units: 200, ..options() }, limits());
    library.set_engine_links(EngineLinks {
        export: Rc::new(|| Ok(())),
        import: Rc::new(|_, _| Ok(Vec::new())),
        call: Rc::new(|_| Ok(Data::Undefined)),
    });
    library.run("export f;\nfunction f(s) { return eval(s); }").unwrap();
    let mut call = |fresh: bool| {
        if fresh {
            library.set_source_parsed(0);
        }
        library.start_call("f", vec![Data::String(format!("1{}", " ".repeat(150)))], 100_000, 0).unwrap();
        library.advance(100_000).is_ok()
    };
    assert_eq!([call(true), call(false), call(true)], [true, false, true]);
}

/// The arguments of a call count together in the heap of the engine that runs it, also when making
/// one of them collects garbage.
#[test]
fn the_arguments_of_a_call_count_together_in_the_heap() {
    let (library, _) = linked("export total;\nfunction total(a, b) { return a.length + b.length; }");
    let mut library = library.borrow_mut();
    let mut call = |spare: usize| {
        let heap_bytes = library.collect_garbage() + spare;
        library.set_limits(Limits { heap_bytes, ..limits() });
        // 2 MiB each.
        let args = vec![Data::String("a".repeat(1 << 20)), Data::String("b".repeat(1 << 20))];
        library.start_call("total", args, 100_000, 0).map_err(|e| e.kind)?;
        library.advance(100_000).map_err(|e| e.kind)?;
        Ok(library.returned())
    };
    assert_eq!(call(3 << 20), Err(RunErrorKind::Limit(LimitKind::Heap)));
    assert_eq!(call(5 << 20), Ok(Some(Data::Number(2_097_152.0))));
}

/// The names an imported function holds count in the heap as it is made and after a collection.
#[test]
fn the_names_of_imported_functions_count_in_the_heap() {
    let name = "f".repeat(10_000);
    let (_library, mut importer) = linked(&format!("export {name};\nfunction {name}() {{}}"));
    importer.run(&format!("var kept = [];\nimport lib.{name};")).unwrap();
    let before = importer.collect_garbage();
    let source = format!("for (var i = 0; i < 50; i++) {{ import lib.{name}; kept.push({name}); }}");
    importer.run(&source).unwrap();
    let counted = importer.interp().settled_heap_bytes();
    let live = importer.collect_garbage();
    assert!(live > before + 40 * name.len(), "{live} bytes live after {before}");
    assert!(counted >= live, "{counted} bytes counted with {live} live");
    importer.set_limits(Limits { heap_bytes: live + 30 * name.len(), ..limits() });
    let e = importer.run(&source).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap));
}

/// A built-in function an engine exports runs as the call starts, and the run ends with its result.
#[test]
fn a_built_in_function_can_be_called_from_another_engine() {
    let (_library, mut importer) = linked("export half, isNaN;\nvar half = Math.floor;");
    let source = "import lib.half, lib.isNaN;\nvar at = []; try { half({}); } catch (e) { at.push(e.name); }\n[half(2.5), at].join()";
    assert_eq!(text(importer.run(source)), "2,TypeError");
}
