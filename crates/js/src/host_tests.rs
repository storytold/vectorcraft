//! Resumable runs and the structured values host functions take and give.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;

fn realm(fuel: u64) -> Realm {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel, ..Limits::default() });
    r
}

#[test]
fn non_finite_indexer_keys_reach_the_host_unchanged() {
    let mut r = realm(1_000_000);
    let index: HostFunction = Rc::new(|args| {
        assert!(matches!(args.get(1), Some(Data::Number(n)) if !n.is_finite()), "{args:?}");
        Ok(Data::Bool(true))
    });
    let class = HostClass { name: "Indexed".into(), parent: None, members: vec![], info: Vec::new(), index: Some(index), construct: None };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("Indexed", &[1.0]))]).unwrap();
    let source = "[it[NaN], it[Infinity], it[-Infinity], NaN in it, Infinity in it, -Infinity in it].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("true|true|true|true|true|true".into()));
}

#[test]
fn a_host_class_named_like_a_built_in_global_leaves_the_built_in() {
    let mut r = Realm::with_options(Options { es2015: true, ..Options::default() }, Limits { fuel: 10_000_000, ..Limits::default() });
    let name: HostFunction = Rc::new(|_| Ok(Data::String("art".into())));
    let class = HostClass {
        name: "Symbol".into(),
        parent: None,
        members: vec![("name".into(), HostMember::Get(name))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("Symbol", &[1.0]))]).unwrap();
    let source = "[typeof Symbol(), typeof Symbol.iterator, it.name, it instanceof Symbol].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("symbol|symbol|art|false".into()));
}

#[test]
fn a_host_class_replaces_an_existing_global_other_than_symbol() {
    let mut r = realm(1_000_000);
    let class = HostClass { name: "Math".into(), parent: None, members: vec![], info: Vec::new(), index: None, construct: None };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("Math", &[1.0]))]).unwrap();
    assert_eq!(r.run("it instanceof Math && it.constructor === Math").unwrap(), JsValue::Bool(true));
}

#[test]
fn host_receivers_obey_limits_lowered_after_the_object_was_created() {
    for limits in [DataLimits { depth: 64, bytes: 1_000, entries: 2 }, DataLimits { depth: 64, bytes: 1, entries: 100 }] {
        for expression in ["it[0]", "0 in it", "it.method()", "it.take(it)"] {
            let mut r = realm(1_000_000);
            let calls = Rc::new(Cell::new(0));
            let called = calls.clone();
            let function: HostFunction = Rc::new(move |_| {
                called.set(called.get() + 1);
                Ok(Data::Undefined)
            });
            let class = HostClass {
                name: "Indexed".into(),
                parent: None,
                members: vec![("method".into(), HostMember::Method(function.clone())), ("take".into(), HostMember::Method(function.clone()))],
                info: Vec::new(),
                index: Some(function),
                construct: None,
            };
            r.define_host_classes(vec![class], vec![("it".into(), host_ref("Indexed", &[1.0, 2.0, 3.0]))]).unwrap();
            r.set_data_limits(limits);
            let source = format!("var result = 'called'; try {{ {expression}; }} catch (e) {{ result = e.name; }} result");
            assert_eq!(r.run(&source).unwrap(), JsValue::String("RangeError".into()), "{expression}: {limits:?}");
            assert_eq!(calls.get(), 0, "{expression}");
        }
    }
}

#[test]
fn index_keys_share_the_receivers_data_budget() {
    let mut r = realm(1_000_000);
    let class = HostClass {
        name: "Indexed".into(),
        parent: None,
        members: vec![],
        info: Vec::new(),
        index: Some(Rc::new(|_| Ok(Data::Bool(true)))),
        construct: None,
    };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("Indexed", &[1.0]))]).unwrap();
    r.set_data_limits(DataLimits { depth: 64, bytes: 256, entries: 100 });
    assert_eq!(r.run("it['short']").unwrap(), JsValue::Bool(true));
    let source = "var result = 'called'; try { it[new Array(71).join('x')]; } catch (e) { result = e.name; } result";
    assert_eq!(r.run(source).unwrap(), JsValue::String("RangeError".into()));
}

/// A realm with `host.take(value)`, which records what it was given and returns it.
fn with_take(r: &mut Realm) -> Rc<RefCell<Vec<Data>>> {
    let seen: Rc<RefCell<Vec<Data>>> = Rc::default();
    let log = seen.clone();
    let f: HostFunction = Rc::new(move |mut args| {
        let v = if args.is_empty() { Data::Undefined } else { args.remove(0) };
        log.borrow_mut().push(v.clone());
        Ok(v)
    });
    r.define_host_object("host", vec![("take".into(), HostItem::Function(f))]).unwrap();
    seen
}

fn finish(r: &mut Realm, slice: u64) -> (Result<JsValue, RunError>, u32) {
    let mut slices = 0;
    loop {
        slices += 1;
        match r.advance(slice) {
            Ok(Progress::Paused) => {}
            Ok(Progress::Done(v)) => return (Ok(v), slices),
            Err(e) => return (Err(e), slices),
        }
    }
}

#[test]
fn a_resumed_run_gives_the_result_of_one_run() {
    let source = "var t = 0; for (var i = 0; i < 2000; i++) { t += i; } t";
    let whole = realm(10_000_000).run(source).unwrap();
    let mut r = realm(10_000_000);
    r.start(source).unwrap();
    assert!(r.is_running());
    let (v, slices) = finish(&mut r, 100);
    assert_eq!(v.unwrap(), whole);
    assert!(slices > 10, "the run paused: {slices} slices");
    assert!(!r.is_running());
}

#[test]
fn state_survives_a_pause_and_a_collection_between_slices() {
    let mut r = realm(10_000_000);
    r.start("var o = {a: [1, 2, 3]}; var n = 0; for (var i = 0; i < 500; i++) { n += o.a.length; } n").unwrap();
    assert_eq!(r.advance(50).unwrap(), Progress::Paused);
    r.collect_garbage();
    assert_eq!(finish(&mut r, 50).0.unwrap(), JsValue::Number(1500.0));
}

/// A paused run that is ended leaves no frames behind: the realm starts the next run with its
/// globals, as many times as it is ended.
#[test]
fn an_ended_run_leaves_the_realm_ready_for_the_next() {
    let mut r = realm(u64::MAX);
    for _ in 0..3 {
        r.start("var kept = 'yes'; function deep(n) { return n ? deep(n - 1) : (function () { while (true) {} })(); } deep(50);").unwrap();
        assert_eq!(r.advance(500).unwrap(), Progress::Paused);
        r.end();
        assert!(!r.is_running());
    }
    assert!(r.interp().frames.is_empty() && r.interp().stack.is_empty());
    r.start("kept").unwrap();
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::String("yes".into()));
    r.end();
}

fn paused_for_replacement(promise: bool) -> Realm {
    let mut r = Realm::with_options(Options { es2015: promise, ..Options::default() }, Limits::default());
    let pause = r.pause_flag();
    r.define_function("pauseNow", move |_| {
        pause.set(true);
        Ok(JsValue::Undefined)
    });
    let source = if promise {
        "var kept = 'yes', after = false, queued = false;\n\
         Promise.resolve().then(function () { pauseNow(); after = true; });\n\
         Promise.resolve().then(function () { queued = true; }); 'old'"
    } else {
        "var kept = 'yes', after = false, queued = false; pauseNow(); after = true; 'old'"
    };
    r.start(source).unwrap();
    assert_eq!(r.advance(1_000_000).unwrap(), Progress::Paused);
    assert!(r.is_running());
    if promise {
        assert!(r.interp().promises.draining);
    }
    r
}

fn replacement(r: &mut Realm, sliced: bool, source: &str) -> Result<JsValue, RunError> {
    if sliced {
        r.start(source)?;
        finish(r, 1_000).0
    } else {
        r.run(source)
    }
}

#[test]
fn replacing_a_paused_promise_run_discards_its_reaction_and_queued_jobs() {
    for sliced in [false, true] {
        let mut r = paused_for_replacement(true);
        assert_eq!(replacement(&mut r, sliced, "'new'").unwrap(), JsValue::String("new".into()));
        assert!(!r.is_running());
        assert_eq!(r.run("[kept, after, queued].join('|')").unwrap(), JsValue::String("yes|false|false".into()));
    }
}

#[test]
fn replacing_a_paused_script_discards_its_remaining_code() {
    for sliced in [false, true] {
        let mut r = paused_for_replacement(false);
        assert_eq!(replacement(&mut r, sliced, "'new'").unwrap(), JsValue::String("new".into()));
        assert!(!r.is_running());
        assert_eq!(r.run("[kept, after, queued].join('|')").unwrap(), JsValue::String("yes|false|false".into()));
    }
}

#[test]
fn replacing_a_waiting_run_discards_its_host_call() {
    for sliced in [false, true] {
        let mut r = realm(1_000_000);
        let calls = with_ask(&mut r);
        r.start("var after = false; ask('old'); after = true").unwrap();
        assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
        assert!(r.waits());
        assert_eq!(replacement(&mut r, sliced, "'new'").unwrap(), JsValue::String("new".into()));
        assert!(!r.waits());
        assert_eq!(r.run("after").unwrap(), JsValue::Bool(false));
        assert_eq!(calls.get(), 1);
        assert!(r.answer(Data::Null).is_err());
    }
}

#[test]
fn replacing_a_paused_run_with_invalid_source_still_ends_it() {
    for promise in [false, true] {
        for sliced in [false, true] {
            let mut r = paused_for_replacement(promise);
            assert_eq!(replacement(&mut r, sliced, "(").unwrap_err().kind, RunErrorKind::Syntax);
            assert!(!r.is_running());
            assert_eq!(r.run("[kept, after, queued].join('|')").unwrap(), JsValue::String("yes|false|false".into()));
        }
    }
}

#[test]
fn replacing_a_paused_run_applies_its_pending_language_setting() {
    for sliced in [false, true] {
        let mut r = paused_for_replacement(false);
        r.set_es2015(true);
        assert_eq!(replacement(&mut r, sliced, "let fresh = 7; fresh").unwrap(), JsValue::Number(7.0));
        assert_eq!(r.run("after").unwrap(), JsValue::Bool(false));
    }
}

/// Setting `Folder.current` back for the next run drops what only the last run's uncaught
/// exception held, so a full heap from that exception does not stop the next run.
#[test]
fn resetting_folder_current_drops_the_last_uncaught_exception() {
    let mut r = realm(10_000_000);
    let len = Rc::new(Cell::new(4));
    let n = len.clone();
    let current: HostFunction = Rc::new(move |_| Ok(Data::String("d".repeat(n.get()))));
    r.define_file_classes(vec![("current".into(), HostItem::Function(current))]).unwrap();
    assert!(r.run("throw (function () { var a = []; for (var i = 0; i < 2000; i++) a.push('item ' + i); return a; })();").is_err());
    let interp = r.interp();
    interp.collect_garbage();
    interp.limits.heap_bytes = interp.heap.bytes;
    len.set(200);
    assert_eq!(r.reset_folder_current(), Ok(()));
    r.set_limits(Limits::default());
    assert_eq!(r.run("typeof Folder"), Ok(JsValue::String("function".into())));
}

#[test]
fn the_fuel_limit_covers_every_slice_together() {
    let mut r = realm(5_000);
    r.start("while (true) {}").unwrap();
    let (v, slices) = finish(&mut r, 100);
    assert!(matches!(v, Err(RunError { kind: RunErrorKind::Limit(LimitKind::Fuel), .. })));
    assert!((40..=60).contains(&slices), "{slices}");
}

#[test]
fn a_set_flag_stops_a_loop_in_a_getter() {
    let mut r = realm(u64::MAX);
    r.start("var o = {}; Object.defineProperty(o, 'x', {get: function () { while (true) {} }}); o.x").unwrap();
    r.interrupt().set();
    let e = r.advance(10).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Interrupted));
}

#[test]
fn a_nested_run_past_the_slice_allowance_is_the_unbroken_limit_and_a_run_with_little_fuel_is_the_fuel_limit() {
    for (total, kind) in [(u64::MAX, LimitKind::Unbroken), (1_000, LimitKind::Fuel)] {
        for source in [
            "var o = {}; Object.defineProperty(o, 'x', {get: function () { while (true) {} }}); o.x",
            "[1].forEach(function () { while (true) {} });",
        ] {
            let mut r = realm(total);
            r.set_unbroken_fuel(5_000);
            r.start(source).unwrap();
            let e = finish(&mut r, 1).0.unwrap_err();
            assert_eq!(e.kind, RunErrorKind::Limit(kind), "{source}");
        }
    }
}

#[test]
fn neither_a_limit_nor_a_stop_can_be_caught() {
    let mut r = realm(1_000);
    r.start("try { while (true) {} } catch (e) { 'caught' } finally { 'ran' }").unwrap();
    assert_eq!(finish(&mut r, 50).0.unwrap_err().kind, RunErrorKind::Limit(LimitKind::Fuel));

    let shared = Interrupt::new();
    let mut r = realm(1_000_000);
    r.share_interrupt(&shared);
    r.start("try { while (true) {} } catch (e) { 'caught' }").unwrap();
    assert_eq!(r.advance(10).unwrap(), Progress::Paused);
    shared.set();
    assert_eq!(r.advance(10).unwrap_err().kind, RunErrorKind::Limit(LimitKind::Interrupted));
}

#[test]
fn a_host_function_can_end_the_slice() {
    let mut r = realm(1_000_000);
    let pause = r.pause_flag();
    let f: HostFunction = Rc::new(move |_| {
        pause.set(true);
        Ok(Data::Null)
    });
    r.define_host_object("host", vec![("yield".into(), HostItem::Function(f))]).unwrap();
    r.start("host.yield(); host.yield(); 7").unwrap();
    assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
    assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
    assert_eq!(r.advance(1_000).unwrap(), Progress::Done(JsValue::Number(7.0)));
}

#[test]
fn plain_values_cross_in_both_directions() {
    let mut r = realm(1_000_000);
    let seen = with_take(&mut r);
    let out = r.run("var v = host.take({a: 1, b: 'x', c: [true, null], d: undefined}); v.c[0] === true && v.b === 'x' && v.d === undefined");
    assert_eq!(out.unwrap(), JsValue::Bool(true));
    let want = Data::Object(vec![
        ("a".into(), Data::Number(1.0)),
        ("b".into(), Data::String("x".into())),
        ("c".into(), Data::Array(vec![Data::Bool(true), Data::Null])),
    ]);
    assert_eq!(seen.borrow().as_slice(), [want]);
}

#[test]
fn a_callback_of_a_built_in_can_call_the_host() {
    let mut r = realm(1_000_000);
    let seen = with_take(&mut r);
    r.start("[1, 2, 3].forEach(function (n) { host.take(n); });").unwrap();
    finish(&mut r, 2).0.unwrap();
    assert_eq!(seen.borrow().len(), 3);
}

/// `value` passed to the host throws an error of type `name` whose message holds `part`.
fn refused(setup: &str, name: &str, part: &str) {
    let mut r = realm(10_000_000);
    r.set_data_limits(DataLimits { depth: 8, bytes: 1_000, entries: 100 });
    let seen = with_take(&mut r);
    let probe = format!("var e; {setup} try {{ host.take(value); }} catch (x) {{ e = x; }} e ? e.name + '|' + e.message : 'none'");
    let JsValue::String(out) = r.run(&probe).unwrap() else { panic!("{setup}") };
    assert!(out.starts_with(name) && out.contains(part), "{setup}: {out}");
    assert!(seen.borrow().is_empty(), "{setup}: the function ran");
}

#[test]
fn values_that_are_not_plain_data_are_refused_with_their_place() {
    refused("var value = {}; value.self = value;", "TypeError", ".self refers to itself");
    refused("var value = [[1]]; value[0][0] = value;", "TypeError", "[0][0][0] refers to itself");
    refused("var value = {f: function () {}};", "TypeError", ".f is a Function");
    refused("var value = {n: 1 / 0};", "TypeError", ".n is not a finite number");
    refused("var value = {n: 0 / 0};", "TypeError", ".n is not a finite number");
    refused("var value = {d: new Date(0)};", "TypeError", ".d is a Date");
    refused("var value = {}; Object.defineProperty(value, 'g', {enumerable: true, get: function () { return 1; }});", "TypeError", ".g is a getter");
    refused("var value = [1, , 3];", "TypeError", "[0][1] is undefined");
    refused("var value = 1; for (var i = 0; i < 20; i++) value = [value];", "RangeError", "nested too deep");
    refused("var value = new Array(5000);", "RangeError", "too many entries");
    refused("var value = 'x'; for (var i = 0; i < 12; i++) value += value;", "RangeError", "too large");
}

#[test]
fn a_value_nested_ten_thousand_deep_is_refused_with_its_place() {
    let mut r = realm(100_000_000);
    let seen = with_take(&mut r);
    let probe = "var v = 1; for (var i = 0; i < 10000; i++) v = {a: v}; var m = 'none'; \
                 try { host.take({args: v}); } catch (e) { m = e.name + '|' + e.message; } m";
    let JsValue::String(out) = r.run(probe).unwrap() else { panic!("not a string") };
    assert!(out.starts_with("RangeError|") && out.contains(".args.a.a.a") && out.contains("nested too deep"), "{out}");
    assert!(seen.borrow().is_empty(), "the function ran");
}

#[test]
fn a_shared_object_is_allowed_and_sharing_cannot_multiply_the_work() {
    let mut r = realm(10_000_000);
    r.set_data_limits(DataLimits { depth: 64, bytes: 16 << 20, entries: 1_000 });
    let seen = with_take(&mut r);
    r.run("var s = {a: 1}; host.take({x: s, y: s, z: [s, s]});").unwrap();
    assert_eq!(seen.borrow().len(), 1);
    // Each level doubles the paths to the bottom: the entry limit ends the walk.
    let JsValue::String(out) =
        r.run("var v = [1]; for (var i = 0; i < 40; i++) v = [v, v]; var m = 'none'; try { host.take(v); } catch (e) { m = e.name; } m").unwrap()
    else {
        panic!()
    };
    assert_eq!(out, "RangeError");
}

#[test]
fn a_host_object_cannot_be_changed_by_a_script() {
    let mut r = realm(1_000_000);
    let args = Data::Object(vec![("list".into(), Data::Array(vec![Data::Number(1.0)]))]);
    r.define_host_object("vc", vec![("args".into(), HostItem::Value(args))]).unwrap();
    let out = r.run(
        "vc.args.list[0] = 2; vc.args.list.push; vc.args.more = 1; vc.extra = 1; var was = vc; vc = 3; \
         [was.args.list[0], was.args.more === undefined, was.extra === undefined, Object.isFrozen(was.args.list)].join()",
    );
    assert_eq!(out.unwrap(), JsValue::String("1,true,true,true".into()));
}

#[test]
fn a_getter_is_read_each_time() {
    let mut r = realm(1_000_000);
    let count = Rc::new(Cell::new(0.0));
    let c = count.clone();
    let f: HostFunction = Rc::new(move |_| {
        c.set(c.get() + 1.0);
        Ok(Data::Number(c.get()))
    });
    r.define_host_object("host", vec![("n".into(), HostItem::Getter(f))]).unwrap();
    assert_eq!(r.run("host.n + host.n").unwrap(), JsValue::Number(3.0));
}

/// A frozen getter gives a new value each time it is read, frozen to its leaves.
#[test]
fn a_frozen_getter_gives_a_frozen_value_each_time() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|_| Ok(Data::Object(vec![("a".into(), Data::Array(vec![Data::Number(1.0)]))])));
    let g = f.clone();
    r.define_host_object("host", vec![("v".into(), HostItem::FrozenGetter(f)), ("open".into(), HostItem::Getter(g))]).unwrap();
    let source = "var v = host.v; v.b = 2; try { v.a.push(2); } catch (e) {} \
                  [Object.isFrozen(v), Object.isFrozen(v.a), v.b === undefined, v.a.length, host.v === host.v, Object.isFrozen(host.open)].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("true,true,true,1,false,false".into()));
}

/// A site getter is told the source tag, line and column of the code that reads it: a function an
/// earlier script or an evaluator's source defined keeps that source's tag, and code that `eval`
/// compiled has none.
#[test]
fn a_site_getter_is_told_where_the_code_that_reads_it_is() {
    let mut r = realm(10_000_000);
    let seen: Rc<RefCell<Vec<CallSite>>> = Rc::default();
    let log = seen.clone();
    let site: SiteFunction = Rc::new(move |s| {
        log.borrow_mut().push(s);
        Ok(Data::Number(f64::from(s.line)))
    });
    let source: HostFunction = Rc::new(|_| Ok(Data::String("\n\nfunction inEval() { return host.site; }".into())));
    let load = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    r.define_host_object("host", vec![("site".into(), HostItem::SiteGetter(site)), ("load".into(), load)]).unwrap();
    r.run("function early() {\n  return  host.site;\n}\nhost.load();").unwrap();
    let first = r.script_tag();
    assert_eq!(r.run("\n\n\n\nhost.site + early() + inEval() + eval('host.site')").unwrap(), JsValue::Number(5.0 + 2.0 + 3.0 + 1.0));
    let second = r.script_tag();
    let sites = seen.borrow().clone();
    assert_eq!(
        sites,
        vec![
            CallSite { source: second, line: 5, column: 1 },
            CallSite { source: first, line: 2, column: 11 },
            CallSite { source: first + 1, line: 3, column: 28 },
            CallSite { source: UNKNOWN_SOURCE, line: 1, column: 1 },
        ]
    );
    seen.borrow_mut().clear();
    // A getter a built-in calls is at the place of the code that called the built-in.
    assert_eq!(r.run("\nObject.getOwnPropertyDescriptor(host, 'site').get.call(host)").unwrap(), JsValue::Number(2.0));
    assert_eq!(seen.borrow().first().map(|s| s.source), Some(r.script_tag()));
}

/// An evaluator made with `site` is given the place of the code that calls it before its
/// arguments; one made without it is given only the arguments.
#[test]
fn an_evaluator_with_site_is_told_where_it_is_called() {
    let mut r = realm(10_000_000);
    let given: Rc<RefCell<Vec<Vec<Data>>>> = Rc::default();
    let evaluator = |site: bool| {
        let log = given.clone();
        let source: HostFunction = Rc::new(move |a| {
            log.borrow_mut().push(a);
            Ok(Data::String("1".into()))
        });
        HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site }
    };
    r.define_host_object("host", vec![("at".into(), evaluator(true)), ("plain".into(), evaluator(false))]).unwrap();
    r.run("\n\n  host.at('x');\nhost.plain('y');").unwrap();
    let tag = f64::from(r.script_tag());
    let given = given.borrow();
    assert_eq!(given.len(), 2, "{given:?}");
    assert_eq!(given[0].len(), 4, "{given:?}");
    assert_eq!((&given[0][..2], &given[0][3]), (&[Data::Number(tag), Data::Number(3.0)][..], &Data::String("x".into())), "{given:?}");
    assert_eq!(given[0][2], Data::Number(3.0), "{given:?}");
    assert_eq!(given[1], vec![Data::String("y".into())]);
}

/// The arguments of an evaluator hold a `File` as its path and an object of a host class as its
/// class and handle.
#[test]
fn an_evaluator_is_given_a_file_as_its_path() {
    let (mut r, _) = file_property_realm();
    let given: Rc<RefCell<Vec<Data>>> = Rc::default();
    let log = given.clone();
    let source: HostFunction = Rc::new(move |a| {
        log.borrow_mut().extend(a);
        Ok(Data::String("7".into()))
    });
    let load = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    r.define_host_object("host", vec![("load".into(), load)]).unwrap();
    assert_eq!(r.run("host.load(new File('/a'), it, 'b')"), Ok(JsValue::Number(7.0)));
    assert_eq!(*given.borrow(), [file_ref("/a"), host_ref("Child", &[1.0]), Data::String("b".into())]);
}

#[test]
fn a_text_function_takes_each_argument_as_string_gives_it() {
    let mut r = realm(1_000_000);
    let seen: Rc<RefCell<Vec<Data>>> = Rc::default();
    let log = seen.clone();
    let f: HostFunction = Rc::new(move |args| {
        log.borrow_mut().extend(args);
        Ok(Data::Undefined)
    });
    r.define_host_object("host", vec![("text".into(), HostItem::TextFunction(f))]).unwrap();
    r.run("host.text(1 / 0, NaN, undefined, null, 0.1, [1, [2]], {toString: function () { return 'own'; }}, function f() {}, '\\ud800x')").unwrap();
    let texts: Vec<String> = seen.borrow().iter().map(|d| if let Data::String(s) = d { s.clone() } else { format!("{d:?}") }).collect();
    assert_eq!(texts[..7], ["Infinity", "NaN", "undefined", "null", "0.1", "1,2", "own"]);
    assert!(texts[7].starts_with("function f()"), "{}", texts[7]);
    assert_eq!(texts[8], "\u{fffd}x", "a lone surrogate becomes U+FFFD");
    let e = r.run("host.text({toString: function () { throw new Error('no text'); }})").unwrap_err();
    assert!(e.message.contains("no text"), "{}", e.message);
}

#[test]
fn a_symbol_crosses_as_the_text_string_gives_it_and_never_as_data() {
    let mut r = Realm::with_options(Options { es2015: true, ..Options::default() }, Limits { fuel: 10_000_000, ..Limits::default() });
    let seen = with_take(&mut r);
    let texts: Rc<RefCell<Vec<Data>>> = Rc::default();
    let log = texts.clone();
    let f: HostFunction = Rc::new(move |args| {
        log.borrow_mut().extend(args);
        Ok(Data::Undefined)
    });
    r.define_host_object("text", vec![("of".into(), HostItem::TextFunction(f))]).unwrap();
    r.run("text.of(Symbol('tag'), Symbol())").unwrap();
    assert_eq!(texts.borrow().as_slice(), [Data::String("Symbol(tag)".into()), Data::String("Symbol()".into())]);
    // An enumerable Symbol-keyed property is refused; one that is not enumerable is left out.
    let probe = "var e = 'none'; var v = {a: 1}; v[Symbol('k')] = 2; try { host.take(v); } catch (x) { e = x.name + '|' + x.message; } e";
    let JsValue::String(out) = r.run(probe).unwrap() else { panic!("not a string") };
    assert!(out.starts_with("TypeError|") && out.contains("has a Symbol-keyed property"), "{out}");
    let probe = "var e = 'none'; var v = [1]; v[Symbol('k')] = 2; try { host.take({list: v}); } catch (x) { e = x.name + '|' + x.message; } e";
    let JsValue::String(out) = r.run(probe).unwrap() else { panic!("not a string") };
    assert!(out.starts_with("TypeError|") && out.contains(".list has a Symbol-keyed property"), "{out}");
    assert!(seen.borrow().is_empty(), "the function ran");
    r.run("var v = {a: 1}; Object.defineProperty(v, Symbol('k'), {value: 2}); host.take(v);").unwrap();
    assert_eq!(seen.borrow().as_slice(), [Data::Object(vec![("a".into(), Data::Number(1.0))])]);
}

#[test]
fn checking_the_symbol_keys_of_a_value_takes_fuel() {
    // Making the 20,000 hidden keys takes well under 3,000,000 units, in a run of its own; the 500
    // crossings check 10,000,000 keys.
    let mut r = Realm::with_options(Options { es2015: true, ..Options::default() }, Limits { fuel: 3_000_000, ..Limits::default() });
    with_take(&mut r);
    let setup = "var v = {}; for (var i = 0; i < 20000; i++) Object.defineProperty(v, Symbol(), {value: i}); true";
    assert_eq!(r.run(setup), Ok(JsValue::Bool(true)));
    match r.run("for (var j = 0; j < 500; j++) host.take(v);") {
        Err(RunError { kind: RunErrorKind::Limit(LimitKind::Fuel), .. }) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn errors_from_the_host_can_be_caught_and_an_abort_cannot() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|a| match a.first() {
        Some(Data::String(k)) if k == "type" => Err(HostError::Type("bad type".into())),
        Some(Data::String(k)) if k == "range" => Err(HostError::Range("bad range".into())),
        Some(Data::String(k)) if k == "abort" => Err(HostError::Abort("stopped by the host".into())),
        _ => Err(HostError::Error("bad".into())),
    });
    r.define_host_object("host", vec![("f".into(), HostItem::Function(f))]).unwrap();
    let out = r.run(
        "var a = []; ['type', 'range', 'x'].forEach(function (k) { try { host.f(k); } catch (e) { a.push(e.name + ':' + e.message); } }); a.join()",
    );
    assert_eq!(out.unwrap(), JsValue::String("TypeError:bad type,RangeError:bad range,Error:bad".into()));
    let e = r.run("try { host.f('abort'); } catch (e) { 'caught' }").unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (RunErrorKind::Limit(LimitKind::Host), "stopped by the host"));
}

#[test]
fn a_marked_host_error_keeps_its_mark_only_while_no_catch_takes_it() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|a| {
        let error = match a.first() {
            Some(Data::String(k)) if k == "abort" => HostError::Abort("stopped".into()),
            _ => HostError::Syntax("bad file".into()),
        };
        Err(HostError::Marked { error: Box::new(error), mark: 7 })
    });
    r.define_host_object("host", vec![("f".into(), HostItem::Function(f))]).unwrap();
    let cases = [
        ("host.f();", Some(7)),
        ("try { host.f(); } finally { var x = 1; }", Some(7)),
        ("try { try { host.f(); } finally { 1; } } finally { 2; }", Some(7)),
        ("function g() { host.f(); }\ng();", Some(7)),
        ("try { host.f(); } finally { try { try { host.f(); } finally { 1; } } catch (e) {} }", Some(7)),
        ("var saved; try { host.f(); } catch (e) { saved = e; }\nthrow saved;", None),
        ("try { host.f(); } catch (e) { throw e; }", None),
        ("try { try { host.f(); } finally { 1; } } catch (e) { throw e; }", None),
        ("var m; try { host.f(); } catch (e) { m = e.message; }\nthrow new SyntaxError(m);", None),
        ("do { try { host.f(); } finally { break; } } while (false);\nthrow new Error('other');", None),
        ("try { host.f('abort'); } catch (e) { 'caught' }", Some(7)),
    ];
    for (source, mark) in cases {
        assert!(r.run(source).is_err(), "{source}");
        assert_eq!(r.error_mark(), mark, "{source}");
    }
    assert_eq!(r.run("1").unwrap(), JsValue::Number(1.0));
    assert_eq!(r.error_mark(), None, "a later run that ends normally has no mark");
}

/// Marked errors that `finally` blocks discard with `return`, `break` or `continue` are collected
/// with the rest of the garbage, so a run that discards many of them stays within its heap.
#[test]
fn marked_errors_a_finally_block_discards_are_collected() {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel: 200_000_000, heap_bytes: 1 << 20, ..Limits::default() });
    let f: HostFunction = Rc::new(|_| Err(HostError::Marked { error: Box::new(HostError::Syntax("bad file".into())), mark: 7 }));
    r.define_host_object("host", vec![("f".into(), HostItem::Function(f))]).unwrap();
    let cases = [
        "function d() { try { host.f(); } finally { return; } }\nfor (var i = 0; i < 20000; i++) d();",
        "for (var i = 0; i < 20000; i++) { try { host.f(); } finally { continue; } }",
        "for (var i = 0; i < 20000; i++) { do { try { host.f(); } finally { break; } } while (false); }",
    ];
    for source in cases {
        r.run(source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        assert_eq!(r.error_mark(), None, "{source}");
    }
    assert!(r.run("try { host.f(); } finally { 1; }").is_err());
    assert_eq!(r.error_mark(), Some(7));
}

#[test]
fn an_error_says_where_in_the_source_it_was_raised() {
    let mut r = realm(1_000_000);
    r.start("var a = 1;\n  throw new TypeError('no');").unwrap();
    let e = finish(&mut r, 1).0.unwrap_err();
    assert_eq!((e.kind, e.line), (RunErrorKind::Thrown, 2));
    assert_eq!(e.column, 3);
    assert_eq!(e.message, "TypeError: no");
}

/// An error a `finally` block passes on unchanged is reported where it was raised; one the block
/// throws itself, or a catch throws again, is reported at that new throw. Each finally block holds
/// a statement, so its end is not at the throw's position.
#[test]
fn an_error_that_passes_through_a_finally_block_says_where_it_was_raised() {
    let mut r = realm(1_000_000);
    let cases = [
        ("try {\n  throw new Error('x');\n} finally {\n  var z=1;\n}", (2, 3), "Error: x"),
        ("try {\n  null();\n} finally {\n  var z=1;\n}", (2, 3), "TypeError: the value is not a function"),
        ("try {\n  throw 5;\n} finally {\n  var z=1;\n}", (2, 3), "5"),
        ("try {\n  try { throw new Error('x'); } finally { var z=1; }\n} catch (e) { throw e; }", (3, 15), "Error: x"),
        ("try {\n  try { throw new Error('x'); } finally { var z=1; }\n} finally { var z=1; }", (2, 9), "Error: x"),
        ("function f() {\n  try { throw new Error('x'); } finally { var z=1; }\n}\nf();", (2, 9), "Error: x"),
        ("try { throw new Error('x'); } catch (e) {\n  throw e;\n}", (2, 3), "Error: x"),
        ("try { throw new Error('x'); } finally {\n  throw new Error('y');\n}", (2, 3), "Error: y"),
        ("var e = new Error('x');\ntry {\n  throw e;\n} finally {\n  throw e;\n}", (5, 3), "Error: x"),
        ("try {\n  throw new Error('outer');\n} finally {\n  try { throw new Error('inner'); } catch (e) {}\n}", (2, 3), "Error: outer"),
        ("function g(){ try { throw new Error('inner'); } catch(e) {} }\ntry { throw new Error('outer'); } finally { g(); }", (2, 7), "Error: outer"),
        (
            "for (var i = 0; i < 2000; i++) { try { throw 1; } finally { continue; } }\ntry {\n  throw new Error('x');\n} finally {\n  var z=1;\n}",
            (3, 3),
            "Error: x",
        ),
    ];
    for (source, (line, column), message) in cases {
        let e = r.run(source).unwrap_err();
        assert_eq!((e.kind, e.line, e.column, e.message.as_str()), (RunErrorKind::Thrown, line, column, message), "{source}");
    }
    let mut nested = String::new();
    for _ in 0..40 {
        nested.push_str("try {\n");
    }
    nested.push_str("  throw new Error('deep');\n");
    for _ in 0..40 {
        nested.push_str("} finally { var z=1; }\n");
    }
    let e = r.run(&nested).unwrap_err();
    assert_eq!((e.line, e.column), (41, 3), "forty finally blocks");
    for source in [
        "function f(){ try { throw new Error('x'); } finally { return 4; } }\nf();",
        "while(true) { try { throw new Error('x'); } finally { break; } }\n7;",
        "for(var i=0;i<1;i++){ try { throw new Error('x'); } finally { continue; } }\n7;",
    ] {
        assert!(r.run(source).is_ok(), "{source}");
    }
}

#[test]
fn a_resumed_run_reports_an_error_that_passes_through_a_finally_block_where_it_was_raised() {
    let mut r = realm(1_000_000);
    r.start("try {\n  throw new Error('x');\n} finally {\n  var a=1;\n}").unwrap();
    let e = finish(&mut r, 1).0.unwrap_err();
    assert_eq!((e.kind, e.line, e.column), (RunErrorKind::Thrown, 2, 3));
}

#[test]
fn a_marked_host_error_that_passes_through_a_finally_block_says_where_it_was_raised() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|_| Err(HostError::Marked { error: Box::new(HostError::Syntax("bad file".into())), mark: 7 }));
    r.define_host_object("host", vec![("f".into(), HostItem::Function(f))]).unwrap();
    let e = r.run("try {\n  host.f();\n} finally { var z=1; }").unwrap_err();
    assert_eq!((e.kind, e.line, e.column), (RunErrorKind::Thrown, 2, 3));
    assert_eq!(r.error_mark(), Some(7));
}

/// A realm with a 1 MiB heap, the size that the `finally` blocks of these tests collect garbage in.
fn small_heap_realm() -> Realm {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel: 200_000_000, heap_bytes: 1 << 20, ..Limits::default() });
    r
}

/// Begins a run of `source` and advances it one instruction at a time until a `finally` block runs
/// for an exception whose throw site is saved.
fn start_until_a_throw_site_is_saved(r: &mut Realm, source: &str) {
    r.start(source).unwrap();
    while r.interp().finally_sites.is_empty() {
        assert_eq!(r.advance(1), Ok(Progress::Paused), "{source}");
    }
}

/// The collections that a `finally` block's allocations cause under a small heap limit keep the
/// site its exception was raised at, and the run's end leaves no saved site behind.
#[test]
fn an_error_that_passes_through_a_finally_block_that_collects_garbage_says_where_it_was_raised() {
    let mut r = small_heap_realm();
    let source = "try {\n  throw new Error('original');\n} finally {\n  for (var i = 0; i < 20000; i++) { var waste = [i, i + 1, i + 2]; }\n}";
    start_until_a_throw_site_is_saved(&mut r, source);
    r.collect_garbage();
    let collections = r.interp().heap.collections;
    let e = loop {
        match r.advance(1_000) {
            Ok(Progress::Paused) => assert_eq!(r.interp().finally_sites.len(), 1, "the site stays saved while the block runs"),
            Ok(Progress::Done(v)) => panic!("the run ended with {v:?}"),
            Err(e) => break e,
        }
    };
    assert!(r.interp().heap.collections > collections, "the block's allocations collect garbage");
    assert_eq!((e.kind, e.line, e.column, e.message.as_str()), (RunErrorKind::Thrown, 2, 3, "Error: original"));
    assert!(r.interp().finally_sites.is_empty());
}

/// The code of a saved throw site stays live through a collection: direct `eval` code that
/// threw is not part of the code of any frame still running.
#[test]
fn a_saved_throw_site_keeps_its_code_live() {
    let mut r = small_heap_realm();
    let source = "try {\n  eval(\"var unused = 'padding padding padding padding';\\nthrow new Error('original');\");\n} finally {\n  for (var i = 0; i < 2000; i++) { var waste = [i]; }\n}";
    start_until_a_throw_site_is_saved(&mut r, source);
    let with_site = r.collect_garbage();
    let sites = std::mem::take(&mut r.interp().finally_sites);
    let without_site = r.collect_garbage();
    r.interp().finally_sites = sites;
    assert_eq!(r.collect_garbage(), with_site, "the saved site's code is counted again");
    assert!(with_site > without_site, "{with_site} <= {without_site}");
    let e = finish(&mut r, 1_000).0.unwrap_err();
    assert_eq!((e.kind, e.line, e.message.as_str()), (RunErrorKind::Thrown, 2, "Error: original"));
    assert!(r.interp().finally_sites.is_empty());
}

/// A run that a host function stops inside a `finally` block leaves no saved throw site behind.
#[test]
fn a_run_stopped_in_a_finally_block_leaves_no_saved_throw_site() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|_| Err(HostError::Abort("stopped".into())));
    r.define_host_object("host", vec![("abort".into(), HostItem::Function(f))]).unwrap();
    let e = r.run("try { throw new Error('original'); } finally { host.abort(); }").unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (RunErrorKind::Limit(LimitKind::Host), "stopped"));
    assert!(r.interp().finally_sites.is_empty());
    assert_eq!(r.run("1").unwrap(), JsValue::Number(1.0));
    assert!(r.interp().finally_sites.is_empty());
}

/// A `finally` block that `break`, `continue` or `return` leaves drops the saved site of the
/// exception it ran for as it leaves, before the stack grows back over that site's slot.
#[test]
fn leaving_a_finally_block_early_drops_its_saved_throw_site() {
    let mut r = realm(1_000_000);
    let marked = Rc::new(Cell::new(false));
    let seen = marked.clone();
    let f: HostFunction = Rc::new(move |_| {
        seen.set(true);
        Ok(Data::Undefined)
    });
    r.define_host_object("host", vec![("mark".into(), HostItem::Function(f))]).unwrap();
    for source in [
        "do { try { throw new Error('x'); } finally { break; } } while (false);\nhost.mark(); var a = [1, 2, 3];",
        "for (var i = 0; i < 1; i++) { try { throw new Error('x'); } finally { continue; } }\nhost.mark(); var a = [1, 2, 3];",
        "function f() { try { throw new Error('x'); } finally { return 1; } }\nf(); host.mark(); var a = [f, f, f];",
    ] {
        marked.set(false);
        let mut saved = false;
        r.start(source).unwrap();
        while r.advance(1).unwrap() == Progress::Paused {
            saved |= !r.interp().finally_sites.is_empty();
            if marked.get() {
                assert!(r.interp().finally_sites.is_empty(), "{source}");
            }
        }
        assert!(saved && marked.get(), "{source}");
    }
}

#[test]
fn advancing_without_a_run_is_an_error() {
    let mut r = realm(1_000);
    let e = r.advance(10).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (RunErrorKind::Internal, "no run to advance"));
}

/// A realm with the global `ask(question)`, which waits for its answer where it can and throws an
/// `Error` where it cannot. → how many times it was called.
fn with_ask(r: &mut Realm) -> Rc<Cell<u32>> {
    let calls: Rc<Cell<u32>> = Rc::default();
    let (count, can_wait) = (calls.clone(), r.wait_flag());
    let f: HostFunction = Rc::new(move |_| {
        count.set(count.get() + 1);
        if can_wait.get() { Err(HostError::Wait) } else { Err(HostError::Error("cannot wait here".into())) }
    });
    r.define_host_function("ask", vec![Arg::Text], f).unwrap();
    calls
}

#[test]
fn a_waiting_call_pauses_at_the_call_and_takes_its_answer_once() {
    let mut r = realm(1_000_000);
    let calls = with_ask(&mut r);
    r.start("var a = ask('first'); var b = ask('second'); a + '|' + b").unwrap();
    assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
    assert!(r.waits());
    let fuel = r.fuel_left();
    let e = r.advance(1_000).unwrap_err();
    assert_eq!((e.kind, e.message.as_str()), (RunErrorKind::Internal, "the run waits for a host function's result"));
    assert_eq!(r.fuel_left(), fuel, "no fuel is spent while the call waits");
    r.answer(Data::String("one".into())).unwrap();
    assert!(!r.waits());
    assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
    assert!(r.waits());
    r.answer(Data::Null).unwrap();
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::String("one|null".into()));
    assert_eq!(calls.get(), 2, "each call ran once");
    let e = r.answer(Data::Null).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Internal);
}

#[test]
fn only_the_scripts_own_code_in_a_resumable_run_can_wait() {
    let mut r = realm(1_000_000);
    with_ask(&mut r);
    let caught = "var out = []; [1].forEach(function () { try { ask('x'); } catch (e) { out.push(e.message); } }); \
                  var o = {}; Object.defineProperty(o, 'g', {get: function () { try { ask('y'); } catch (e) { out.push(e.message); } }}); o.g; \
                  try { String({toString: function () { return ask('z'); }}); } catch (e) { out.push(e.message); } out.join()";
    r.start(caught).unwrap();
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::String("cannot wait here,cannot wait here,cannot wait here".into()));
    let e = r.run("ask('q')").unwrap_err();
    assert!(e.message.contains("cannot wait here"), "a run that cannot pause cannot wait: {}", e.message);
    r.start("var f = ask; ask.call(null, 'q'); f.apply(null, ['r'])").unwrap();
    assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
    assert!(r.waits(), "call and apply from the script's own code wait");
}

#[test]
fn a_host_function_that_waits_where_it_cannot_ends_the_run() {
    let mut r = realm(1_000_000);
    let f: HostFunction = Rc::new(|_| Err(HostError::Wait));
    r.define_host_function("ask", vec![], f).unwrap();
    let e = r.run("try { ask(); } catch (e) { 'caught' }").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Internal);
}

/// The host class `Thing` with the method `fetch`, which waits for its answer where it can, the
/// getter `id`, the first number of the object's handle, and the constructor `make`; and the
/// global `thing`, the `Thing` with the handle `[1]`.
fn with_thing(r: &mut Realm, make: Option<HostFunction>) {
    let can_wait = r.wait_flag();
    let fetch: HostFunction = Rc::new(move |_| if can_wait.get() { Err(HostError::Wait) } else { Err(HostError::Error("cannot wait here".into())) });
    let id: HostFunction = Rc::new(|a| Ok(a.first().and_then(host_ref_parts).and_then(|(_, h)| h.first().copied()).map_or(Data::Null, Data::Number)));
    let members = vec![("fetch".to_string(), HostMember::Method(fetch)), ("id".to_string(), HostMember::Get(id))];
    let class = HostClass { name: "Thing".into(), parent: None, members, info: Vec::new(), index: None, construct: make };
    r.define_host_classes(vec![class], vec![("thing".into(), host_ref("Thing", &[1.0]))]).unwrap();
}

#[test]
fn host_classes_that_do_not_fit_the_heap_end_with_the_heap_limit() {
    let mut r = realm(1_000_000);
    let interp = r.interp();
    interp.collect_garbage();
    interp.limits.heap_bytes = interp.heap.bytes;
    let class = HostClass { name: "Empty".into(), parent: None, members: Vec::new(), info: Vec::new(), index: None, construct: None };
    let e = r.define_host_classes(vec![class], Vec::new()).unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap));
}

/// A new object of a host class adds its handle to the heap's total as well as itself, so objects
/// made one after another count each other's handles before a collection does.
#[test]
fn an_object_of_a_host_class_counts_its_handle_toward_the_heap() {
    let mut r = realm(1_000_000);
    with_thing(&mut r, None);
    let interp = r.interp();
    let handle: Vec<f64> = (0..64).map(f64::from).collect();
    let before = interp.heap.bytes;
    interp.write_host_ref(&host_ref("Thing", &handle)).unwrap();
    let added = interp.heap.bytes - before;
    assert!(added >= crate::heap::OBJECT_BYTES + crate::host_classes::handle_bytes(handle.len()), "{added}");
}

#[test]
fn the_answer_to_a_waiting_member_of_a_host_class_is_an_object_of_its_class() {
    let mut r = realm(1_000_000);
    with_thing(&mut r, None);
    r.start("var t = thing.fetch(), u = thing.fetch(); [t instanceof Thing, t.id, t === u, t === thing].join()").unwrap();
    for _ in 0..2 {
        assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
        assert!(r.waits());
        r.answer(host_ref("Thing", &[2.0])).unwrap();
    }
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::String("true,2,true,false".into()));
}

/// An answer that cannot be read as a value, for a global function or a member of a host class,
/// is thrown at the call that waited, where the script catches it, and the run goes on.
#[test]
fn an_answer_that_cannot_be_read_is_thrown_at_the_waiting_call() {
    let mut nested = Data::Null;
    for _ in 0..20 {
        nested = Data::Array(vec![nested]);
    }
    for call in ["ask('x')", "thing.fetch()"] {
        let source = format!("var m = 'none'; try {{ {call}; }} catch (e) {{ m = e.name + '|' + e.message; }} m + '|after'");
        let mut r = realm(1_000_000);
        with_ask(&mut r);
        with_thing(&mut r, None);
        r.set_data_limits(DataLimits { depth: 8, bytes: 16 << 20, entries: 1_000 });
        r.start(&source).unwrap();
        assert_eq!(r.advance(1_000).unwrap(), Progress::Paused);
        assert!(r.waits());
        r.answer(nested.clone()).unwrap();
        let JsValue::String(out) = finish(&mut r, 1_000).0.unwrap() else { panic!("{call}: not a string") };
        assert!(out.starts_with("RangeError|") && out.contains("nested too deep") && out.ends_with("|after"), "{call}: {out}");
    }
}

/// A realm with the host class `Thing`: `make(n)` gives the `Thing` whose handle is `n` followed by
/// zeros, `len` numbers in all, and `take()` gives `undefined`; and the global `thing`, the `Thing`
/// with the handle `[0]`.
fn with_long_things(r: &mut Realm, len: usize) {
    let make: HostFunction = Rc::new(move |a| {
        let mut handle = vec![if let Some(Data::Number(n)) = a.get(1) { *n } else { 0.0 }];
        handle.resize(len, 0.0);
        Ok(host_ref("Thing", &handle))
    });
    let take: HostFunction = Rc::new(|_| Ok(Data::Undefined));
    let members = vec![("make".to_string(), HostMember::Method(make)), ("take".to_string(), HostMember::Method(take))];
    let class = HostClass { name: "Thing".into(), parent: None, members, info: Vec::new(), index: None, construct: None };
    r.define_host_classes(vec![class], vec![("thing".into(), host_ref("Thing", &[0.0]))]).unwrap();
}

#[test]
fn the_handles_of_host_objects_given_to_the_host_count_toward_the_data_limits() {
    let mut r = realm(100_000_000);
    with_long_things(&mut r, 1024);
    // 100 references to an object with a handle of 1,024 numbers are more than 100,000 entries.
    r.set_data_limits(DataLimits { depth: 64, bytes: 16 << 20, entries: 100_000 });
    let probe = "var t = thing.make(1), list = []; for (var i = 0; i < 100; i++) list.push(t); var m = 'none'; \
                 try { thing.take(list); } catch (e) { m = e.name + '|' + e.message; } m";
    let JsValue::String(out) = r.run(probe).unwrap() else { panic!("not a string") };
    assert!(out.starts_with("RangeError|") && out.contains("too many entries"), "{out}");
    // The object a member is called on counts too.
    r.set_data_limits(DataLimits { depth: 64, bytes: 16 << 20, entries: 1_000 });
    let probe = "var m = 'none'; try { thing.make(2).take(); } catch (e) { m = e.name + '|' + e.message; } m";
    let JsValue::String(out) = r.run(probe).unwrap() else { panic!("not a string") };
    assert!(out.starts_with("RangeError|") && out.contains("too many entries"), "{out}");
    // Short handles stay within the limits.
    assert_eq!(r.run("thing.take([thing, thing]) === undefined").unwrap(), JsValue::Bool(true));
}

#[test]
fn a_read_of_a_class_on_another_branch_gives_a_new_object() {
    let mut r = realm(1_000_000);
    let class = |name: &str, parent: Option<&str>| HostClass {
        name: name.into(),
        parent: parent.map(Into::into),
        members: Vec::new(),
        info: Vec::new(),
        index: None,
        construct: None,
    };
    let get: HostFunction = Rc::new(|a| match a.get(1) {
        Some(Data::String(name)) => Ok(host_ref(name, &[1.0])),
        _ => Ok(Data::Null),
    });
    let mut maker = class("Maker", None);
    maker.members.push(("get".into(), HostMember::Method(get)));
    let classes = vec![class("Base", None), class("Left", Some("Base")), class("Right", Some("Base")), class("Leaf", Some("Left")), maker];
    r.define_host_classes(classes, vec![("maker".into(), host_ref("Maker", &[]))]).unwrap();
    let script = "function get(n) { return maker.get(n); } var l = get('Left'), b = get('Base'), f = get('Leaf'); var r = get('Right'); \
                  [l === b, b === f, f instanceof Leaf, r === l, r instanceof Right, l instanceof Leaf, get('Leaf') === l, \
                  get('Right') === r, get('Base') === r].join()";
    assert_eq!(r.run(script).unwrap(), JsValue::String("true,true,true,false,true,true,true,true,true".into()));
}

/// The path of a `File` a member of a host class gives is charged to the heap.
#[test]
fn the_path_of_a_file_a_host_class_gives_is_charged_to_the_heap() {
    let bytes_after = |len: usize| {
        let mut r = realm(1_000_000);
        let current: HostFunction = Rc::new(|_| Ok(Data::String("d".into())));
        // The host's `parse` gives the path it is handed as the platform path.
        let parse: HostFunction = Rc::new(|a| {
            let text = match a.first() {
                Some(Data::String(s)) => s.clone(),
                _ => String::new(),
            };
            Ok(Data::Object(vec![("fs".into(), Data::String(text))]))
        });
        r.define_file_classes(vec![("current".into(), HostItem::Function(current)), ("parse".into(), HostItem::Function(parse))]).unwrap();
        let file: HostFunction = Rc::new(move |_| Ok(file_ref(&"p".repeat(len))));
        let members = vec![("file".to_string(), HostMember::Method(file))];
        let maker = HostClass { name: "Maker".into(), parent: None, members, info: Vec::new(), index: None, construct: None };
        r.define_host_classes(vec![maker], vec![("maker".into(), host_ref("Maker", &[]))]).unwrap();
        assert_eq!(r.run("var f = maker.file(); f instanceof File"), Ok(JsValue::Bool(true)));
        r.interp().heap.bytes
    };
    let (short, long) = (bytes_after(1), bytes_after(100_000));
    assert!(long >= short + 2 * 99_999, "{short} {long}");
}

#[test]
fn a_host_class_constructor_called_with_new_cannot_wait() {
    let mut r = realm(1_000_000);
    let could: Rc<Cell<Option<bool>>> = Rc::default();
    let (seen, can_wait) = (could.clone(), r.wait_flag());
    let make: HostFunction = Rc::new(move |_| {
        seen.set(Some(can_wait.get()));
        if can_wait.get() { Err(HostError::Wait) } else { Ok(Data::Object(Vec::new())) }
    });
    with_thing(&mut r, Some(make));
    r.start("var c = new Thing(); c instanceof Thing").unwrap();
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::Bool(true));
    assert_eq!(could.get(), Some(false));
}

#[test]
fn a_host_class_constructor_called_with_new_cannot_give_a_primitive() {
    let mut r = realm(1_000_000);
    let make: HostFunction = Rc::new(|_| Ok(Data::Number(7.0)));
    with_thing(&mut r, Some(make));
    r.start("var r; try { r = new Thing(); } catch (e) { r = e instanceof TypeError; } r").unwrap();
    assert_eq!(finish(&mut r, 1_000).0.unwrap(), JsValue::Bool(true));
}

#[test]
fn new_on_a_host_constructor_that_gives_a_value_other_than_an_object_throws() {
    let mut r = realm(1_000_000);
    let make: HostFunction = Rc::new(|_| Ok(Data::Undefined));
    with_thing(&mut r, Some(make));
    let out = r.run("var e; try { new Thing(); } catch (x) { e = x; } [e instanceof TypeError, typeof Thing()].join()").unwrap();
    assert_eq!(out, JsValue::String("true,undefined".into()));
}

#[test]
fn an_array_method_visits_every_element_after_its_object_takes_a_class_with_an_indexer() {
    let mut r = realm(10_000_000);
    // `Base` has a length of 5,000, an element `0` on its prototype and no indexer; `Indexed`, of
    // the same family, gives `list[i]` for each index. `upgrade()` gives the same object as an
    // `Indexed`.
    let length: HostFunction = Rc::new(|_| Ok(Data::Number(5_000.0)));
    let zero: HostFunction = Rc::new(|_| Ok(Data::Number(0.0)));
    let upgrade: HostFunction = Rc::new(|_| Ok(host_ref("Indexed", &[1.0])));
    let members = vec![
        ("length".to_string(), HostMember::Get(length)),
        ("0".to_string(), HostMember::Get(zero)),
        ("upgrade".to_string(), HostMember::Method(upgrade)),
    ];
    let base = HostClass { name: "Base".into(), parent: None, members, info: Vec::new(), index: None, construct: None };
    let index: HostFunction = Rc::new(|a| Ok(a.get(1).cloned().unwrap_or(Data::Undefined)));
    let indexed =
        HostClass { name: "Indexed".into(), parent: Some("Base".into()), members: Vec::new(), info: Vec::new(), index: Some(index), construct: None };
    r.define_host_classes(vec![base, indexed], vec![("list".into(), host_ref("Base", &[1.0]))]).unwrap();
    let out = r
        .run("var n = 0; Array.prototype.forEach.call(list, function () { if (n === 0) list.upgrade(); n++; }); [list instanceof Indexed, n].join()")
        .unwrap();
    assert_eq!(out, JsValue::String("true,5000".into()));
}

#[test]
fn array_methods_visit_every_element_of_a_long_host_list() {
    let mut r = realm(10_000_000);
    // `list[i]` is `i` below 5,000, past the span the array methods visit without listing.
    let index: HostFunction = Rc::new(|a| {
        let i = a.get(1).and_then(|i| if let Data::Number(n) = i { Some(*n) } else { None });
        Ok(i.filter(|n| *n < 5_000.0).map_or(Data::Undefined, Data::Number))
    });
    let length: HostFunction = Rc::new(|_| Ok(Data::Number(5_000.0)));
    let members = vec![("length".to_string(), HostMember::Get(length))];
    let class = HostClass { name: "List".into(), parent: None, members, info: Vec::new(), index: Some(index), construct: None };
    r.define_host_classes(vec![class], vec![("list".into(), host_ref("List", &[1.0]))]).unwrap();
    let out = r
        .run(
            "var n = 0; Array.prototype.forEach.call(list, function () { n++; });\
             [Array.prototype.indexOf.call(list, 4999), Array.prototype.lastIndexOf.call(list, 0), n].join()",
        )
        .unwrap();
    assert_eq!(out, JsValue::String("4999,0,5000".into()));
}

#[test]
fn objects_of_a_host_class_report_its_available_members_as_their_own() {
    let mut r = realm(1_000_000);
    let value: HostFunction = Rc::new(|_| Ok(Data::Number(1.0)));
    let missing: HostFunction = Rc::new(|_| Err(HostError::Error("not here yet".into())));
    let base = HostClass {
        name: "Base".into(),
        parent: None,
        members: vec![
            ("size".to_string(), HostMember::Get(value.clone())),
            ("shape".to_string(), HostMember::Property { get: value.clone(), set: value.clone() }),
            ("grow".to_string(), HostMember::Method(value.clone())),
            ("later".to_string(), HostMember::Unavailable(missing)),
        ],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    let leaf = HostClass {
        name: "Leaf".into(),
        parent: Some("Base".into()),
        members: vec![("leaf".to_string(), HostMember::Get(value))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    r.define_host_classes(vec![base, leaf], vec![("it".into(), host_ref("Leaf", &[1.0]))]).unwrap();
    r.start(
        "var own = Object.prototype.hasOwnProperty, keys = [];\
         for (var k in it) keys.push(k);\
         [it.hasOwnProperty('size'), it.hasOwnProperty('shape'), it.hasOwnProperty('grow'), it.hasOwnProperty('leaf'),\
          own.call(it, 'size'), it.propertyIsEnumerable('grow'),\
          it.hasOwnProperty('later'), it.propertyIsEnumerable('later'), it.hasOwnProperty('nope'),\
          it.hasOwnProperty('hasOwnProperty'), it.hasOwnProperty('constructor'), 'later' in it,\
          keys.sort().join(' '), Leaf.prototype.hasOwnProperty('size'), ({}).hasOwnProperty('size')].join()",
    )
    .unwrap();
    assert_eq!(
        finish(&mut r, 1_000_000).0.unwrap(),
        JsValue::String("true,true,true,true,true,true,false,false,false,false,false,true,leaf shape size,false,false".into())
    );
}

#[test]
fn a_member_a_class_declares_hides_the_one_its_parent_declares() {
    let mut r = realm(1_000_000);
    let value: HostFunction = Rc::new(|_| Ok(Data::Number(1.0)));
    let missing: HostFunction = Rc::new(|_| Err(HostError::Error("not here yet".into())));
    let base = HostClass {
        name: "Base".into(),
        parent: None,
        members: vec![
            ("size".to_string(), HostMember::Get(value.clone())),
            ("later".to_string(), HostMember::Unavailable(missing.clone())),
            ("kept".to_string(), HostMember::Get(value.clone())),
        ],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    let leaf = HostClass {
        name: "Leaf".into(),
        parent: Some("Base".into()),
        members: vec![("size".to_string(), HostMember::Unavailable(missing)), ("later".to_string(), HostMember::Get(value))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    r.define_host_classes(vec![base, leaf], vec![("it".into(), host_ref("Leaf", &[1.0]))]).unwrap();
    r.start(
        "var read; try { it.size; read = 'read'; } catch (e) { read = 'threw'; }\
         [it.hasOwnProperty('size'), it.propertyIsEnumerable('size'), read, it.hasOwnProperty('later'),\
          it.propertyIsEnumerable('later'), it.hasOwnProperty('kept')].join()",
    )
    .unwrap();
    assert_eq!(finish(&mut r, 1_000_000).0.unwrap(), JsValue::String("false,false,threw,true,true,true".into()));
}

#[test]
fn an_unavailable_member_hides_the_member_its_parent_class_has() {
    let mut r = realm(1_000_000);
    let value: HostFunction = Rc::new(|_| Ok(Data::Number(1.0)));
    let missing: HostFunction = Rc::new(|_| Err(HostError::Error("not here yet".into())));
    let class = |name: &str, parent: Option<&str>, member: HostMember| HostClass {
        name: name.into(),
        parent: parent.map(Into::into),
        members: vec![("size".to_string(), member)],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    let classes = vec![class("Base", None, HostMember::Get(value)), class("Leaf", Some("Base"), HostMember::Unavailable(missing))];
    let objects = vec![("it".into(), host_ref("Leaf", &[1.0])), ("base".into(), host_ref("Base", &[2.0]))];
    r.define_host_classes(classes, objects).unwrap();
    r.start("[it.hasOwnProperty('size'), it.propertyIsEnumerable('size'), base.hasOwnProperty('size')].join()").unwrap();
    assert_eq!(finish(&mut r, 1_000_000).0.unwrap(), JsValue::String("false,false,true".into()));
}

#[test]
fn a_member_a_class_declares_unavailable_is_not_its_own_when_its_parent_has_it() {
    let mut r = realm(1_000_000);
    let value: HostFunction = Rc::new(|_| Ok(Data::Number(1.0)));
    let missing: HostFunction = Rc::new(|_| Err(HostError::Error("not here yet".into())));
    let base = HostClass {
        name: "Base".into(),
        parent: None,
        members: vec![("size".to_string(), HostMember::Get(value.clone())), ("grow".to_string(), HostMember::Method(value))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    let leaf = HostClass {
        name: "Leaf".into(),
        parent: Some("Base".into()),
        members: vec![("size".to_string(), HostMember::Unavailable(missing))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    r.define_host_classes(vec![base, leaf], vec![("it".into(), host_ref("Leaf", &[1.0]))]).unwrap();
    r.start("[it.hasOwnProperty('size'), it.propertyIsEnumerable('size'), it.hasOwnProperty('grow')].join()").unwrap();
    assert_eq!(finish(&mut r, 1_000_000).0.unwrap(), JsValue::String("false,false,true".into()));
}

/// A class named `name` with the parent `parent` and one read-only member `size`.
fn sized_class(name: &str, parent: Option<&str>) -> HostClass {
    let value: HostFunction = Rc::new(|_| Ok(Data::Number(1.0)));
    HostClass {
        name: name.into(),
        parent: parent.map(Into::into),
        members: vec![("size".to_string(), HostMember::Get(value))],
        info: Vec::new(),
        index: None,
        construct: None,
    }
}

#[test]
fn a_rejected_class_leaves_the_earlier_classes_of_its_call_undefined() {
    let doubled = || {
        let mut c = sized_class("Bad", None);
        c.members.push(c.members[0].clone());
        c
    };
    for (bad, message) in [(sized_class("Bad", Some("Missing")), "Missing is not defined"), (doubled(), "names the member size twice")] {
        let mut r = realm(1_000_000);
        let e = r.define_host_classes(vec![sized_class("First", None), bad], vec![("first".into(), host_ref("First", &[1.0]))]).unwrap_err();
        assert!(e.message.contains(message), "{}", e.message);
        assert_eq!(r.run("[typeof First, typeof first, typeof Bad].join()").unwrap(), JsValue::String("undefined,undefined,undefined".into()));
        r.define_host_classes(vec![sized_class("First", None)], vec![("first".into(), host_ref("First", &[1.0]))]).unwrap();
        assert_eq!(r.run("first.size").unwrap(), JsValue::Number(1.0));
    }
}

#[test]
fn a_child_class_may_follow_its_parent_in_the_same_call_but_not_precede_it() {
    let mut r = realm(1_000_000);
    let e = r.define_host_classes(vec![sized_class("Leaf", Some("Base")), sized_class("Base", None)], Vec::new()).unwrap_err();
    assert!(e.message.contains("Base is not defined"), "{}", e.message);
    assert_eq!(r.run("typeof Leaf + typeof Base").unwrap(), JsValue::String("undefinedundefined".into()));
    r.define_host_classes(vec![sized_class("Base", None), sized_class("Leaf", Some("Base"))], vec![("it".into(), host_ref("Leaf", &[1.0]))]).unwrap();
    assert_eq!(r.run("it instanceof Base && it.size === 1").unwrap(), JsValue::Bool(true));
}

#[test]
fn a_failed_instance_removes_the_classes_and_globals_of_its_call_and_restores_held_objects() {
    let mut r = realm(1_000_000);
    r.define_host_classes(vec![sized_class("Base", None)], vec![("held".into(), host_ref("Base", &[1.0]))]).unwrap();
    r.run("var keep = 'kept'").unwrap();
    let instances = vec![("keep".into(), host_ref("Leaf", &[1.0])), ("other".into(), host_ref("Missing", &[2.0]))];
    let e = r.define_host_classes(vec![sized_class("Leaf", Some("Base"))], instances).unwrap_err();
    assert!(e.message.contains("unknown class Missing"), "{}", e.message);
    let source = "[keep, typeof Leaf, typeof other, held.constructor === Base, held.hasOwnProperty('size'), held.size].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("kept,undefined,undefined,true,true,1".into()));
}

#[test]
fn a_failed_call_restores_a_replaced_global_that_a_collection_in_the_call_would_free() {
    let mut r = realm(1_000_000);
    r.define_host_classes(vec![sized_class("Base", None)], Vec::new()).unwrap();
    r.run("var keep = { sentinel: 1 }").unwrap();
    let instances =
        vec![("keep".into(), host_ref("Base", &[1.0])), ("next".into(), host_ref("Base", &[2.0])), ("other".into(), host_ref("Missing", &[3.0]))];
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let e = r.define_host_classes(Vec::new(), instances);
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert!(e.unwrap_err().message.contains("unknown class Missing"));
    assert_eq!(r.run("[keep.sentinel, typeof next].join()").unwrap(), JsValue::String("1,undefined".into()));
}

#[test]
fn assigning_a_name_a_prototype_has_does_not_call_the_indexer() {
    let mut r = realm(1_000_000);
    let calls: Rc<Cell<u32>> = Rc::default();
    let seen = calls.clone();
    let index: HostFunction = Rc::new(move |a| {
        seen.set(seen.get() + 1);
        match a.get(1) {
            Some(Data::Number(_)) => Ok(Data::Undefined),
            _ => Err(HostError::Error("no such member".into())),
        }
    });
    let class = HostClass { name: "List".into(), parent: None, members: Vec::new(), info: Vec::new(), index: Some(index), construct: None };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("List", &[1.0]))]).unwrap();
    r.start("Object.prototype.extra = 1; it.extra = 2; it.extra").unwrap();
    assert_eq!(finish(&mut r, 1_000_000).0.unwrap(), JsValue::Number(1.0));
    assert_eq!(calls.get(), 0);
    // A name nothing has still goes to the indexer, which throws.
    r.start("it.nope = 2").unwrap();
    assert!(finish(&mut r, 1_000_000).0.is_err());
    assert_eq!(calls.get(), 1);
}

/// A realm with `it`, a host collection of `len` numbers whose element `i` is `i`, and the count
/// of the indexer's calls.
fn numbers(len: usize) -> (Realm, Rc<Cell<u32>>) {
    let mut r = realm(10_000_000);
    let calls: Rc<Cell<u32>> = Rc::default();
    let seen = calls.clone();
    let index: HostFunction = Rc::new(move |a| {
        seen.set(seen.get() + 1);
        match a.get(1) {
            Some(Data::Number(n)) if *n < len as f64 => Ok(Data::Number(*n)),
            _ => Ok(Data::Undefined),
        }
    });
    let length: HostFunction = Rc::new(move |_| Ok(Data::Number(len as f64)));
    let class = HostClass {
        name: "Numbers".into(),
        parent: None,
        members: vec![("length".into(), HostMember::Get(length))],
        info: Vec::new(),
        index: Some(index),
        construct: None,
    };
    r.define_host_classes(vec![class], vec![("it".into(), host_ref("Numbers", &[1.0]))]).unwrap();
    (r, calls)
}

#[test]
fn array_methods_visit_every_element_of_a_long_host_collection() {
    let (mut r, _) = numbers(5000);
    let source = "var n = 0; Array.prototype.forEach.call(it, function () { n++; }); \
                  var m = Array.prototype.map.call(it, function (x) { return x; }); \
                  [n, m.length, m[4999], Array.prototype.lastIndexOf.call(it, 0), Array.prototype.indexOf.call(it, 4999)].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("5000,5000,4999,0,4999".into()));
}

#[test]
fn array_methods_call_the_indexer_once_for_each_element() {
    let (mut r, calls) = numbers(3);
    let source = "var s = 0; Array.prototype.forEach.call(it, function (x) { s += x; }); s";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(3.0));
    assert_eq!(calls.get(), 3);
}

#[test]
fn a_converted_function_reads_each_argument_as_its_list_says() {
    let mut r = realm(1_000_000);
    let seen: Rc<RefCell<Vec<Vec<Data>>>> = Rc::default();
    let log = seen.clone();
    let f: HostFunction = Rc::new(move |args| {
        log.borrow_mut().push(args);
        Ok(Data::Undefined)
    });
    r.define_host_function("conv", vec![Arg::Text, Arg::TextOrUndefined, Arg::Bool], f).unwrap();
    r.run("conv(42, undefined, 'x', function () {}); conv(undefined, null, 0); conv({toString: function () { return 'own'; }}); conv()").unwrap();
    let s = |t: &str| Data::String(t.into());
    let want = vec![vec![s("42"), Data::Undefined, Data::Bool(true)], vec![s("undefined"), s("null"), Data::Bool(false)], vec![s("own")], vec![]];
    assert_eq!(*seen.borrow(), want, "arguments past the list are not read");
    let out = r.run("var a = typeof conv; conv = 1; a + ' ' + conv").unwrap();
    assert_eq!(out, JsValue::String("function 1".into()), "a script may replace the function");
}

#[test]
fn error_sources_count_from_the_last_script_and_code_from_an_earlier_one_is_unknown() {
    let mut r = realm(10_000_000);
    let source: HostFunction = Rc::new(|_| Ok(Data::String("\nthrow new Error('in eval')".into())));
    let load = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    r.define_host_object("host", vec![("load".into(), load)]).unwrap();
    r.run("function late() { throw new Error('late'); }").unwrap();
    assert!(r.run("host.load()").is_err());
    assert_eq!(r.error_source(), 1, "the first source the evaluator gave in this run");
    assert!(r.run("\nlate()").is_err());
    assert_eq!(r.error_source(), UNKNOWN_SOURCE, "an earlier script defined late");
    assert!(r.run("\nthrow 1").is_err());
    assert_eq!(r.error_source(), 0);
    assert!(r.run("host.load()").is_err());
    assert_eq!(r.error_source(), 1, "counted again from this run's script");
    assert!(r.run("var = 1").is_err());
    assert_eq!(r.error_source(), 0, "a syntax error is in the script");
}

#[test]
fn the_code_observer_sees_every_source_evaluated_at_run_time() {
    let mut r = realm(10_000_000);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let s = seen.clone();
    r.observe_code(move |units| s.borrow_mut().push(String::from_utf16_lossy(units)));
    let source: HostFunction = Rc::new(|_| Ok(Data::String("40 + 2".into())));
    let load = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    r.define_host_object("host", vec![("load".into(), load)]).unwrap();
    let out = r.run("function f() { return eval('1 + 1'); } f() + (0, eval)('2') + Function('a', 'return a')(3) + host.load()").unwrap();
    assert_eq!(out, JsValue::Number(49.0));
    let want = ["1 + 1", "2", "(function anonymous(a\n) {\nreturn a\n})", "40 + 2"];
    assert_eq!(*seen.borrow(), want, "the script's own text is not observed");
    seen.borrow_mut().clear();
    r.run("eval(7); Function.prototype.toString.call(f)").unwrap();
    assert!(seen.borrow().is_empty(), "eval of a value that is not a string compiles nothing");
}

#[test]
fn error_tags_stay_the_same_from_run_to_run_and_are_never_shared() {
    let mut r = realm(10_000_000);
    let source: HostFunction = Rc::new(|_| Ok(Data::String("function inEval() { throw new Error('in eval'); }".into())));
    let load = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    r.define_host_object("host", vec![("load".into(), load)]).unwrap();
    assert_eq!(r.script_tag(), UNKNOWN_SOURCE, "no script yet");
    r.run("function late() { throw new Error('late'); }\nhost.load(); host.load();").unwrap();
    let first = r.script_tag();
    assert_ne!(first, UNKNOWN_SOURCE);
    assert!(r.run("\nlate()").is_err());
    let second = r.script_tag();
    assert!(second > first + 2, "the evaluator's two sources took the tags after the first script");
    assert_eq!((r.error_source(), r.error_tag()), (UNKNOWN_SOURCE, first), "late keeps its script's tag");
    assert!(r.run("inEval()").is_err());
    assert_eq!(r.error_tag(), first + 2, "the second source the evaluator gave in the first run");
    assert!(r.run("\nthrow 1").is_err());
    assert_eq!((r.error_source(), r.error_tag()), (0, r.script_tag()));
    // Once the tags are used up, a source gets no tag rather than one an earlier source has.
    r.set_last_tag(UNKNOWN_SOURCE - 3);
    r.run("function nearEnd() { throw 1; }\nhost.load(); host.load(); host.load();").unwrap();
    assert_eq!(r.script_tag(), UNKNOWN_SOURCE - 2);
    assert!(r.run("nearEnd()").is_err());
    assert_eq!(r.script_tag(), UNKNOWN_SOURCE, "a script after the last tag");
    assert_eq!(r.error_tag(), UNKNOWN_SOURCE - 2);
    assert!(r.run("inEval()").is_err());
    assert_eq!(r.error_tag(), UNKNOWN_SOURCE, "the third source came after the last tag");
    assert!(r.run("\nthrow 1").is_err());
    assert_eq!((r.error_source(), r.error_tag()), (UNKNOWN_SOURCE, UNKNOWN_SOURCE));
}

#[test]
fn an_evaluators_source_takes_fuel_before_it_is_parsed() {
    // The evaluator gives 131,072 spaces and a number: far more code units than the fuel left.
    let ends = Rc::new(Cell::new(0));
    let ended = ends.clone();
    let source: HostFunction = Rc::new(|_| Ok(Data::String(format!("{}7", " ".repeat(1 << 17)))));
    let item = HostItem::Evaluator { source, end: Rc::new(move || ended.set(ended.get() + 1)), strict_writes: Rc::new(|| None), site: false };
    let mut r = realm(10_000);
    r.define_host_object("host", vec![("evaluate".into(), item)]).unwrap();
    let e = r.run("host.evaluate()").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Fuel));
    assert_eq!(ends.get(), 1, "the evaluator's end runs once");
    // This fuel covers a third of the source's bytes but not all of its code units.
    r.set_limits(Limits { fuel: 60_000, ..Limits::default() });
    assert_eq!(r.run("host.evaluate()").unwrap_err().kind, RunErrorKind::Limit(LimitKind::Fuel));
    assert_eq!(ends.get(), 2);
    r.set_limits(Limits { fuel: 1_000_000, ..Limits::default() });
    assert_eq!(r.run("host.evaluate()"), Ok(JsValue::Number(7.0)));
    assert_eq!(ends.get(), 3);
}

#[test]
fn an_evaluators_whole_source_must_fit_in_the_heap_before_it_is_parsed() {
    // A third of the source and the other two thirds each fit in the heap; the whole does not.
    // The source does not parse, so a parse would throw a syntax error instead.
    let n = (1 << 17) + 1;
    let source: HostFunction = Rc::new(move |_| Ok(Data::String(format!("{}(", " ".repeat(n - 1)))));
    let item = HostItem::Evaluator { source, end: Rc::new(|| {}), strict_writes: Rc::new(|| None), site: false };
    let mut r = realm(1_000_000);
    r.define_host_object("host", vec![("evaluate".into(), item)]).unwrap();
    r.interp().collect_for_room();
    let heap_bytes = r.interp().heap.bytes + crate::heap::string_bytes(n * 5 / 6);
    r.set_limits(Limits { fuel: 1_000_000, heap_bytes, ..Limits::default() });
    assert_eq!(r.run("host.evaluate()").unwrap_err().kind, RunErrorKind::Limit(LimitKind::Heap));
    // With room for the whole source, it is parsed.
    r.set_limits(Limits { fuel: 1_000_000, ..Limits::default() });
    assert_eq!(r.run("host.evaluate()").unwrap_err().kind, RunErrorKind::Thrown);
}

/// A realm with the host class `Big` and `host.make(i, len)`, which gives the object of `Big` whose
/// handle is `i` followed by `len - 1` zeros.
fn big_handles() -> Realm {
    let mut r = realm(10_000_000);
    let make: HostFunction = Rc::new(|args| {
        let (Some(Data::Number(i)), Some(Data::Number(len))) = (args.get(1), args.get(2)) else { panic!("{args:?}") };
        let mut handle = vec![0.0; *len as usize];
        handle[0] = *i;
        Ok(host_ref("Big", &handle))
    });
    let big = HostClass { name: "Big".into(), parent: None, members: vec![], info: Vec::new(), index: None, construct: None };
    let maker = HostClass {
        name: "Maker".into(),
        parent: None,
        members: vec![("make".into(), HostMember::Method(make))],
        info: Vec::new(),
        index: None,
        construct: None,
    };
    r.define_host_classes(vec![big, maker], vec![("host".into(), host_ref("Maker", &[0.0]))]).unwrap();
    r
}

#[test]
fn a_host_objects_handle_must_fit_in_the_heap() {
    let len = 8192;
    let mut r = big_handles();
    r.interp().collect_for_room();
    // Room for the object and the call, and not for its handle.
    let heap_bytes = r.interp().heap.bytes + crate::heap::OBJECT_BYTES + (32 << 10);
    assert!(crate::host_classes::handle_bytes(len) > 2 * (32 << 10));
    r.set_limits(Limits { fuel: 10_000_000, heap_bytes, ..Limits::default() });
    assert_eq!(r.run(&format!("host.make(1, {len})")).unwrap_err().kind, RunErrorKind::Limit(LimitKind::Heap));
    r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
    assert!(r.run(&format!("host.make(1, {len})")).is_ok());
}

#[test]
fn each_host_objects_handle_counts_toward_the_heap() {
    let mut r = big_handles();
    // The growth from 100 objects to 200, so the script's own code and strings cancel out.
    let mut per_hundred = |len: usize| {
        let mut grown = |count: usize| {
            r.run("var kept = [];").unwrap();
            let before = r.collect_garbage();
            r.run(&format!("for (var i = 0; i < {count}; i++) kept.push(host.make(i, {len}));")).unwrap();
            r.collect_garbage() - before
        };
        grown(200) - grown(100)
    };
    // The first runs also leave bindings and names the later ones reuse.
    per_hundred(1);
    let short = per_hundred(1);
    let long = per_hundred(65);
    assert_eq!(long - short, 100 * crate::host_classes::handle_bytes(64));
}

proptest::proptest! {
    /// A slice size does not change what a script computes.
    #[test]
    fn any_slice_size_gives_the_same_result(slice in 1u64..500, n in 0u32..300) {
        let source = format!("var a = []; for (var i = 0; i < {n}; i++) a.push(i * 2); a.join().length");
        let whole = realm(50_000_000).run(&source).unwrap();
        let mut r = realm(50_000_000);
        r.start(&source).unwrap();
        proptest::prop_assert_eq!(finish(&mut r, slice).0.unwrap(), whole);
    }

    /// Hostile text for a value never makes the bridge panic.
    #[test]
    fn hostile_values_end_with_a_value_or_a_script_error(depth in 0usize..120, width in 0usize..6, cycle in proptest::bool::ANY) {
        let mut r = realm(5_000_000);
        with_take(&mut r);
        let mut s = String::from("var v = [];");
        for _ in 0..depth {
            s.push_str(&format!("v = [v{}];", ",v".repeat(width.min(2))));
        }
        if cycle {
            s.push_str("var c = {}; c.c = c; v = [v, c];");
        }
        s.push_str("var ok = 'ok'; try { host.take(v); } catch (e) { ok = e.name; } ok");
        let JsValue::String(out) = r.run(&s).unwrap() else { panic!() };
        proptest::prop_assert!(matches!(out.as_str(), "ok" | "RangeError" | "TypeError"), "{}", out);
    }
}

/// A realm whose global `it` is a `Child` that inherits the File property `file` from `Base`. The
/// setter records each path it is given and refuses one containing `bad`; `clear()` sets the
/// property to null and `touch()` does nothing.
fn file_property_realm() -> (Realm, Rc<RefCell<Vec<String>>>) {
    file_property_realm_indexed(false)
}

/// [`file_property_realm`], with an indexer on `Child` when `indexed` that gives the last path the
/// setter was given when it is called.
fn file_property_realm_indexed(indexed: bool) -> (Realm, Rc<RefCell<Vec<String>>>) {
    let mut r = realm(10_000_000);
    let parse: HostFunction = Rc::new(|a| {
        let fs = match a.first() {
            Some(Data::String(s)) => s.clone(),
            _ => String::new(),
        };
        let name = fs.trim_start_matches('/').to_string();
        let fields = [("fs", fs.clone()), ("uri", fs), ("name", name.clone()), ("display", name), ("path", "/".into()), ("parent", "/".into())];
        Ok(Data::Object(fields.into_iter().map(|(k, v)| (k.to_string(), Data::String(v))).collect()))
    });
    let messages = ["notOpen", "badMode"].map(|k| (k.to_string(), HostItem::Value(Data::String(k.into()))));
    r.define_file_classes(vec![
        ("text".into(), HostItem::Object(messages.to_vec())),
        ("current".into(), HostItem::Function(Rc::new(|_| Ok(Data::String("/".into()))))),
        ("parse".into(), HostItem::Function(parse)),
    ])
    .unwrap();
    let stored = Rc::new(RefCell::new(Data::Null));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (get_stored, set_stored, clear_stored) = (stored.clone(), stored.clone(), stored);
    let log = seen.clone();
    let get: HostFunction = Rc::new(move |_| Ok(get_stored.borrow().clone()));
    let set: HostFunction = Rc::new(move |args| {
        let path = args.last().and_then(file_ref_path).unwrap_or("?").to_string();
        if path.contains("bad") {
            return Err(HostError::Error(format!("{path} is refused")));
        }
        log.borrow_mut().push(path.clone());
        *set_stored.borrow_mut() = file_ref(&path);
        Ok(Data::Undefined)
    });
    let clear: HostFunction = Rc::new(move |_| {
        *clear_stored.borrow_mut() = Data::Null;
        Ok(Data::Undefined)
    });
    let info = MemberInfo { data_type: "File".into(), ..MemberInfo::default() };
    let base = HostClass {
        name: "Base".into(),
        parent: None,
        members: vec![
            ("file".into(), HostMember::Property { get, set }),
            ("clear".into(), HostMember::Method(clear)),
            ("touch".into(), HostMember::Method(Rc::new(|_| Ok(Data::Undefined)))),
        ],
        info: vec![("file".into(), info)],
        index: None,
        construct: None,
    };
    let last = seen.clone();
    let index: Option<HostFunction> =
        indexed.then(|| -> HostFunction { Rc::new(move |_| Ok(last.borrow().last().map_or(Data::Null, |p| Data::String(p.clone())))) });
    let child = HostClass { name: "Child".into(), parent: Some("Base".into()), members: vec![], info: Vec::new(), index, construct: None };
    r.define_host_classes(vec![base, child], vec![("it".into(), host_ref("Child", &[1.0]))]).unwrap();
    (r, seen)
}

#[test]
fn an_inherited_file_property_follows_its_files_new_path() {
    let (mut r, seen) = file_property_realm();
    r.run("var f = new File('/a'); it.file = f; f.changePath('/b'); it.touch();").unwrap();
    assert_eq!(*seen.borrow(), ["/a", "/b"]);
}

#[test]
fn an_indexed_read_follows_a_file_propertys_new_path() {
    let (mut r, seen) = file_property_realm_indexed(true);
    assert_eq!(r.run("var f = new File('/a'); it.file = f; f.changePath('/b'); it[0]").unwrap(), JsValue::String("/b".into()));
    assert_eq!(*seen.borrow(), ["/a", "/b"]);
}

#[test]
fn the_getter_gives_its_own_value_once_the_host_changes_a_file_property() {
    let (mut r, _) = file_property_realm();
    let source = "var f = new File('/a'); it.file = f; var same = it.file === f; it.clear(); [same, it.file === null].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("true|true".into()));
}

#[test]
fn a_path_change_does_not_restore_a_property_the_host_cleared() {
    let (mut r, seen) = file_property_realm();
    let source = "var f = new File('/a'); it.file = f; it.clear(); f.changePath('/b'); it.touch(); it.file === null";
    assert_eq!(r.run(source).unwrap(), JsValue::Bool(true));
    assert_eq!(*seen.borrow(), ["/a"]);
}

#[test]
fn a_refused_path_change_is_thrown_once() {
    let (mut r, seen) = file_property_realm();
    let source = "var f = new File('/a'); it.file = f; f.changePath('/bad'); var first = 'none'; try { it.touch(); } catch (e) { first = e.message; }\n\
                  it.touch(); it.file = new File('/good'); first";
    let JsValue::String(first) = r.run(source).unwrap() else { panic!("not a string") };
    assert!(first.contains("refused"), "{first}");
    assert_eq!(*seen.borrow(), ["/a", "/good"]);
}

#[test]
fn a_file_whose_prototype_changes_is_no_longer_tracked() {
    let (mut r, seen) = file_property_realm();
    r.set_es2015(true);
    let source = "var f = new File('/a'); it.file = f; Reflect.setPrototypeOf(f, Object.prototype); it.touch(); it.touch(); it.file !== f && it.file instanceof File";
    assert_eq!(r.run(source).unwrap(), JsValue::Bool(true));
    assert_eq!(*seen.borrow(), ["/a"]);
}
