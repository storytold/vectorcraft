//! `Proxy` and `Reflect` in a realm with `Options::es2015`.

use std::cell::RefCell;
use std::rc::Rc;

use crate::{Data, HostFunction, HostItem, JsValue, LimitKind, Limits, Options, Realm, RunError, RunErrorKind};

fn es_options() -> Options {
    Options { es2015: true, ..Options::default() }
}

fn es() -> Realm {
    Realm::with_options(es_options(), Limits::default())
}

/// `type_error(f)` is true when calling `f` throws a `TypeError`.
const PRELUDE: &str = "function type_error(f) { try { f(); } catch (e) { return e instanceof TypeError; } return false; }\n";

fn truth(src: &str) {
    let script = format!("{PRELUDE}{src}");
    match es().run(&script) {
        Ok(v) => assert_eq!(v, JsValue::Bool(true), "{src}"),
        Err(e) => panic!("{src}\n{e:?}"),
    }
}

/// Each script, run after [`PRELUDE`], throws a `TypeError` from its last statement.
fn type_errors(scripts: &[&str]) {
    for src in scripts {
        let script = format!("{PRELUDE}{src}");
        match es().run(&script) {
            Err(RunError { kind: RunErrorKind::Thrown, message, .. }) => assert!(message.starts_with("TypeError"), "{src}: {message}"),
            other => panic!("{src}: {other:?}"),
        }
    }
}

fn limit(src: &str, limits: Limits) -> LimitKind {
    match Realm::with_options(es_options(), limits).run(src) {
        Err(RunError { kind: RunErrorKind::Limit(kind), .. }) => kind,
        other => panic!("{src}: {other:?}"),
    }
}

#[test]
fn the_name_a_trap_is_given_counts_against_the_heap_limit() {
    // The same key fits for an ordinary object, but its copy for the trap does not fit in what
    // is left.
    let limits = Limits { heap_bytes: 4 << 20, ..Limits::default() };
    let make = "var k = 'x'; while (k.length < 1048576) k += k;";
    assert_eq!(Realm::with_options(es_options(), limits.clone()).run(&format!("{make} k in {{}}")), Ok(JsValue::Bool(false)));
    let src = format!("{make} var p = new Proxy({{}}, {{ has: function () {{ return false; }} }}); k in p");
    assert_eq!(limit(&src, limits.clone()), LimitKind::Heap);
    // A key made fresh by converting an object stays counted while its copy is reserved.
    let fresh = "var o = { toString: function () { var k = 'x'; while (k.length < 1048576) k += k; return k; } };";
    assert_eq!(Realm::with_options(es_options(), limits.clone()).run(&format!("{fresh} o in {{}}")), Ok(JsValue::Bool(false)));
    let src = format!("{fresh} var p = new Proxy({{}}, {{ has: function () {{ return false; }} }}); o in p");
    assert_eq!(limit(&src, limits.clone()), LimitKind::Heap);
    assert_eq!(Realm::with_options(es_options(), limits.clone()).run(&format!("{fresh} var t = {{}}; delete t[o]")), Ok(JsValue::Bool(true)));
    let src = format!("{fresh} var p = new Proxy({{}}, {{ deleteProperty: function () {{ return true; }} }}); delete p[o]");
    assert_eq!(limit(&src, limits.clone()), LimitKind::Heap);
    assert_eq!(
        Realm::with_options(es_options(), limits.clone()).run(&format!("{fresh} Object.getOwnPropertyDescriptor({{}}, o) === undefined")),
        Ok(JsValue::Bool(true))
    );
    let src = format!(
        "{fresh} var p = new Proxy({{}}, {{ getOwnPropertyDescriptor: function () {{ return undefined; }} }}); Object.getOwnPropertyDescriptor(p, o)"
    );
    assert_eq!(limit(&src, limits), LimitKind::Heap);
}

// ---- the realm gate ----

#[test]
fn only_a_realm_that_ran_es2015_code_has_proxy_and_reflect() {
    let names = "typeof Proxy + ' ' + typeof Reflect";
    assert_eq!(es().run(names), Ok(JsValue::String("function object".into())));
    assert_eq!(Realm::new().run(names), Ok(JsValue::String("undefined undefined".into())));
    let e4x = Options { e4x: true, ..Options::default() };
    assert_eq!(Realm::with_options(e4x, Limits::default()).run(names), Ok(JsValue::String("undefined undefined".into())));
    // A realm made without the option gets both at its first run with it, once, and keeps them.
    let mut later = Realm::new();
    assert_eq!(later.run(names), Ok(JsValue::String("undefined undefined".into())));
    later.set_es2015(true);
    assert_eq!(later.run(&format!("var first = Proxy, firstReflect = Reflect; {names}")), Ok(JsValue::String("function object".into())));
    later.set_es2015(false);
    assert_eq!(later.run(names), Ok(JsValue::String("function object".into())));
    later.set_es2015(true);
    assert_eq!(later.run("Proxy === first && Reflect === firstReflect"), Ok(JsValue::Bool(true)));
    // A global of either name that an earlier run defined stays as that run left it.
    let mut taken = Realm::new();
    assert_eq!(taken.run("var Proxy = 1; Object.defineProperty(this, 'Reflect', { value: 2 }); 0"), Ok(JsValue::Number(0.0)));
    taken.set_es2015(true);
    assert_eq!(taken.run("Proxy + Reflect"), Ok(JsValue::Number(3.0)));
}

#[test]
fn late_proxy_and_reflect_installation_keeps_their_methods_reachable() {
    let mut realm = Realm::new();
    assert_eq!(realm.run("typeof Proxy + ' ' + typeof Reflect"), Ok(JsValue::String("undefined undefined".into())));
    realm.set_es2015(true);
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let r = realm.run(
        "var pair = Proxy.revocable({ a: 7 }, {});
         var keys = Reflect.ownKeys(pair.proxy);
         var value = pair.proxy.a;
         pair.revoke();
         value === 7 && keys.length === 1 && keys[0] === 'a'",
    );
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert_eq!(r, Ok(JsValue::Bool(true)));
    assert!(realm.interp().heap.collections > 0);
}

#[test]
fn late_proxy_and_reflect_installation_respects_global_extensibility() {
    for operation in ["preventExtensions", "seal", "freeze"] {
        for (setup, has_proxy, has_reflect) in
            [("", false, false), ("var Proxy = 7;", true, false), ("var Reflect = 8;", false, true), ("var Proxy = 7, Reflect = 8;", true, true)]
        {
            let mut realm = Realm::new();
            assert_eq!(realm.run(&format!("{setup} var runs = 0; Object.{operation}(this); 0")), Ok(JsValue::Number(0.0)));
            realm.set_es2015(true);
            if has_proxy && has_reflect {
                assert_eq!(realm.run("Proxy + Reflect"), Ok(JsValue::Number(15.0)));
            } else {
                for _ in 0..2 {
                    let err = realm.run("runs++").unwrap_err();
                    assert_eq!(err.kind, RunErrorKind::Internal);
                    assert!(err.message.contains("Proxy and Reflect could not be installed"), "{err:?}");
                    assert!(err.message.contains("the object is not extensible"), "{err:?}");
                    let missing = if has_proxy { "Reflect" } else { "Proxy" };
                    assert!(err.message.contains(missing), "{err:?}");
                }
            }
            realm.set_es2015(false);
            let check = format!(
                "runs === 0 && !Object.isExtensible(this) && this.hasOwnProperty('Proxy') === {has_proxy}
                 && this.hasOwnProperty('Reflect') === {has_reflect}
                 && (typeof Proxy === 'undefined' || Proxy === 7) && (typeof Reflect === 'undefined' || Reflect === 8)"
            );
            assert_eq!(realm.run(&check), Ok(JsValue::Bool(true)), "{operation}: {setup}");
        }
    }
}

// ---- Proxy ----

#[test]
fn the_constructor_needs_new_and_two_objects() {
    truth("Proxy.length === 2 && Proxy.revocable.length === 2 && Proxy.prototype === undefined");
    type_errors(&["Proxy({}, {})", "new Proxy(1, {})", "new Proxy({}, null)", "new Proxy({})"]);
}

#[test]
fn traps_get_the_target_key_and_receiver_with_the_handler_as_this() {
    truth(
        "var target = { a: 1 }, seen = [];
         var handler = { get: function (t, k, r) { seen.push(this === handler, t === target, k, r === p); return 42; } };
         var p = new Proxy(target, handler);
         p.a === 42 && seen.join() === 'true,true,a,true'",
    );
    truth(
        "var log = [];
         var p = new Proxy({}, { set: function (t, k, v, r) { log.push(k, v, r === p); t[k] = v * 2; return true; } });
         p.x = 3;
         log.join() === 'x,3,true' && p.x === 6",
    );
    truth(
        "var p = new Proxy({}, { has: function (t, k) { return k === 'yes'; } });
         ('yes' in p) && !('no' in p)",
    );
    truth(
        "var p = new Proxy({ a: 1, b: 2 }, { deleteProperty: function (t, k) { delete t[k]; return k === 'a'; } });
         delete p.a && !Reflect.deleteProperty(p, 'b')",
    );
}

#[test]
fn an_absent_trap_forwards_each_operation_to_the_target() {
    truth(
        "var target = { a: 1 };
         var p = new Proxy(target, {});
         p.b = 2;
         Object.defineProperty(p, 'c', { value: 3, enumerable: false });
         var ok = p.a === 1 && target.b === 2 && ('c' in p) && Object.keys(p).join() === 'a,b';
         ok = ok && Reflect.ownKeys(p).join() === 'a,b,c' && delete p.a && !('a' in target);
         ok = ok && Object.getPrototypeOf(p) === Object.prototype && Reflect.setPrototypeOf(p, null) && Object.getPrototypeOf(target) === null;
         Object.preventExtensions(p);
         ok && !Object.isExtensible(target) && Object.isFrozen(Object.freeze(p)) && Object.isFrozen(target)",
    );
}

#[test]
fn callable_and_constructable_proxies() {
    truth(
        "function add(a, b) { return a + b; }
         var p = new Proxy(add, {});
         var q = new Proxy(add, { apply: function (t, self, args) { return [self, args.length, t(args[0], args[1])]; } });
         var r = q.call('me', 2, 3);
         typeof p === 'function' && p(1, 2) === 3 && r[0] === 'me' && r[1] === 2 && r[2] === 5 && p.apply(null, [4, 5]) === 9",
    );
    truth(
        "function Point(x) { this.x = x; }
         var P = new Proxy(Point, {});
         var made = new P(7);
         var C = new Proxy(Point, { construct: function (t, args, nt) { return { args: args.length, nt: nt === C }; } });
         var c = new C(1, 2);
         made.x === 7 && made instanceof Point && c.args === 2 && c.nt",
    );
    type_errors(&[
        "new Proxy({}, {})()",
        "new (new Proxy(function () {}, { construct: function () { return 1; } }))()",
        "new (new Proxy(Math.max, {}))()",
        "var arrow = new Proxy(() => 1, {}); new arrow()",
    ]);
    truth("typeof new Proxy({}, {}) === 'object' && Object.prototype.toString.call(new Proxy(function () {}, {})) === '[object Function]'");
}

#[test]
fn a_revoked_proxy_refuses_every_operation() {
    truth(
        "var r = Proxy.revocable(function () {}, {});
         var p = r.proxy;
         var name = Object.getOwnPropertyDescriptor(r.revoke, 'name');
         var length = Object.getOwnPropertyDescriptor(r.revoke, 'length');
         var descriptors = name.value === '' && !name.writable && !name.enumerable && name.configurable &&
             length.value === 0 && !length.writable && !length.enumerable && length.configurable;
         r.revoke();
         r.revoke();
         var ops = [
             function () { return p.x; }, function () { p.x = 1; }, function () { return 'x' in p; }, function () { delete p.x; },
             function () { Object.keys(p); }, function () { Object.getPrototypeOf(p); }, function () { Object.isExtensible(p); },
             function () { Object.preventExtensions(p); }, function () { Object.defineProperty(p, 'x', {}); },
             function () { Object.getOwnPropertyDescriptor(p, 'x'); }, function () { p(); }, function () { new p(); },
             function () { Array.isArray(p); }, function () { for (var k in p) {} }, function () { JSON.stringify(p); },
             function () { Object.prototype.toString.call(p); }, function () { ({}) instanceof p; },
         ];
         var all = true;
         for (var i = 0; i < ops.length; i++) all = all && type_error(ops[i]);
         all && descriptors && typeof p === 'function' && r.revoke.length === 0 && r.revoke() === undefined",
    );
    // A trap that revokes its own proxy still has its target for the checks that follow.
    truth(
        "var target = {};
         Object.defineProperty(target, 'k', { value: 5 });
         var r = Proxy.revocable(target, { get: function () { r.revoke(); return 5; } });
         r.proxy.k === 5 && type_error(function () { return r.proxy.k; })",
    );
}

// ---- invariants ----

#[test]
fn a_trap_result_that_breaks_an_invariant_is_a_type_error() {
    let fixed = "var t = {}; Object.defineProperty(t, 'k', { value: 1 });";
    let sealed = "var t = { k: 1 }; Object.preventExtensions(t);";
    type_errors(&[
        &format!("{fixed} new Proxy(t, {{ get: function () {{ return 2; }} }}).k"),
        "var t = {}; Object.defineProperty(t, 'k', { set: function () {} }); new Proxy(t, { get: function () { return 1; } }).k",
        &format!("{fixed} 'use strict'; new Proxy(t, {{ set: function () {{ return true; }} }}).k = 2"),
        "var t = {}; Object.defineProperty(t, 'k', { get: function () {} }); Reflect.set(new Proxy(t, { set: function () { return true; } }), 'k', 1)",
        &format!("{fixed} 'k' in new Proxy(t, {{ has: function () {{ return false; }} }})"),
        &format!("{sealed} 'k' in new Proxy(t, {{ has: function () {{ return false; }} }})"),
        &format!("{fixed} delete new Proxy(t, {{ deleteProperty: function () {{ return true; }} }}).k"),
        &format!("{sealed} delete new Proxy(t, {{ deleteProperty: function () {{ return true; }} }}).k"),
        "var t = {}; Object.preventExtensions(t); Object.defineProperty(new Proxy(t, { defineProperty: function () { return true; } }), 'n', { value: 1 })",
        "Object.defineProperty(new Proxy({}, { defineProperty: function () { return true; } }), 'n', { value: 1, configurable: false })",
        "var t = { k: 1 }; Object.defineProperty(new Proxy(t, { defineProperty: function () { return true; } }), 'k', { configurable: false })",
        "var t = {}; Object.defineProperty(t, 'k', { value: 1, writable: true }); \
         Reflect.defineProperty(new Proxy(t, { defineProperty: function () { return true; } }), 'k', { writable: false })",
        &format!("{fixed} Object.getOwnPropertyDescriptor(new Proxy(t, {{ getOwnPropertyDescriptor: function () {{ return undefined; }} }}), 'k')"),
        &format!("{sealed} Object.getOwnPropertyDescriptor(new Proxy(t, {{ getOwnPropertyDescriptor: function () {{ return undefined; }} }}), 'k')"),
        "Object.getOwnPropertyDescriptor(new Proxy({}, { getOwnPropertyDescriptor: function () { return { value: 1 }; } }), 'k')",
        "Object.getOwnPropertyDescriptor(new Proxy({}, { getOwnPropertyDescriptor: function () { return 1; } }), 'k')",
        "var t = {}; Object.defineProperty(t, 'k', { value: 1, writable: true }); \
         Object.getOwnPropertyDescriptor(new Proxy(t, { getOwnPropertyDescriptor: function () { return { value: 1, writable: false }; } }), 'k')",
        "var t = {}; Object.preventExtensions(t); Object.getPrototypeOf(new Proxy(t, { getPrototypeOf: function () { return Array.prototype; } }))",
        "Object.getPrototypeOf(new Proxy({}, { getPrototypeOf: function () { return 1; } }))",
        "var t = {}; Object.preventExtensions(t); Reflect.setPrototypeOf(new Proxy(t, { setPrototypeOf: function () { return true; } }), Array.prototype)",
        "Object.isExtensible(new Proxy({}, { isExtensible: function () { return false; } }))",
        "Object.preventExtensions(new Proxy({}, { preventExtensions: function () { return true; } }))",
        "Object.preventExtensions(new Proxy({}, { preventExtensions: function () { return false; } }))",
        "new Proxy({}, { get: 1 }).k",
    ]);
}

#[test]
fn an_own_keys_result_is_checked_against_the_target() {
    type_errors(&[
        "Object.keys(new Proxy({}, { ownKeys: function () { return ['a', 'a']; } }))",
        "Object.keys(new Proxy({}, { ownKeys: function () { return ['a', 1]; } }))",
        "Object.keys(new Proxy({}, { ownKeys: function () { return 'ab'; } }))",
        "var t = {}; Object.defineProperty(t, 'k', { value: 1 }); Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return []; } }))",
        "var t = { a: 1 }; Object.preventExtensions(t); Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return []; } }))",
        "var t = { a: 1 }; Object.preventExtensions(t); Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return ['a', 'b']; } }))",
    ]);
    truth(
        "var t = { a: 1 }; Object.preventExtensions(t);
         var keys = Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return ['a']; } }));
         var listed = Reflect.ownKeys(new Proxy({}, { ownKeys: function () { return { length: 2, 0: 'x', 1: 'y' }; } }));
         keys.join() === 'a' && listed.join() === 'x,y'",
    );
    let mut realm = es();
    let e = realm.run("Reflect.ownKeys(new Proxy({}, { ownKeys: function () { return { length: 1e9 }; } }))").unwrap_err();
    assert!(e.message.starts_with("RangeError"), "{e:?}");
}

#[test]
fn own_keys_reads_and_validates_the_list_before_rejecting_duplicates() {
    truth(
        "var reads = 0, marker = {}, result = { length: 3, 0: 'x', 1: 'x' };
         var p = new Proxy({}, { ownKeys: function () { return result; } });
         Object.defineProperty(result, '2', { configurable: true, get: function () { reads++; return 'y'; } });
         var duplicate = type_error(function () { Reflect.ownKeys(p); });
         Object.defineProperty(result, '2', { configurable: true, get: function () { reads++; throw marker; } });
         var caught = false;
         try { Reflect.ownKeys(p); } catch (e) { caught = e === marker; }
         Object.defineProperty(result, '2', { get: function () { reads++; return 1; } });
         var invalid = false;
         try { Reflect.ownKeys(p); } catch (e) { invalid = e instanceof TypeError && e.message.indexOf('neither a string nor a Symbol') >= 0; }
         duplicate && caught && invalid && reads === 3",
    );
}

#[test]
fn reflect_has_the_standard_symbol_tag_descriptor() {
    truth(
        "var d = Object.getOwnPropertyDescriptor(Reflect, Symbol.toStringTag);
         var ok = Object.prototype.toString.call(Reflect) === '[object Reflect]' &&
             d.value === 'Reflect' && !d.writable && !d.enumerable && d.configurable;
         Reflect[Symbol.toStringTag] = 'Other';
         ok = ok && Reflect[Symbol.toStringTag] === 'Reflect';
         ok && delete Reflect[Symbol.toStringTag] && Object.prototype.toString.call(Reflect) === '[object Object]'",
    );
}

#[test]
fn transparent_host_constructor_proxies_forward_construction() {
    let calls = Rc::new(RefCell::new(0));
    let count = calls.clone();
    let make: HostFunction = Rc::new(move |_| {
        *count.borrow_mut() += 1;
        Ok(Data::Object(Vec::new()))
    });
    let class = crate::HostClass { name: "Preset".into(), parent: None, members: vec![], info: vec![], index: None, construct: Some(make) };
    let mut realm = es();
    realm.define_host_classes(vec![class], vec![]).unwrap();
    assert_eq!(
        realm.run(&format!(
            "{PRELUDE}var P = new Proxy(Preset, {{}}), Q = new Proxy(P, {{}});
             var a = new P(), b = new Q(), c = Reflect.construct(Q, []);
             function Other() {{}}
             a instanceof Preset && b instanceof Preset && c instanceof Preset &&
                 Object.getPrototypeOf(a) === Preset.prototype &&
                 type_error(function () {{ Reflect.construct(P, [], Other); }}) &&
                 type_error(function () {{ class Child extends P {{}} new Child(); }})"
        )),
        Ok(JsValue::Bool(true))
    );
    assert_eq!(*calls.borrow(), 3);
}

#[test]
fn host_constructors_reject_distinct_proxy_new_targets_before_calling_the_host() {
    let calls = Rc::new(RefCell::new(0));
    let count = calls.clone();
    let make: HostFunction = Rc::new(move |_| {
        *count.borrow_mut() += 1;
        Ok(Data::Object(Vec::new()))
    });
    let class = crate::HostClass { name: "Preset".into(), parent: None, members: vec![], info: vec![], index: None, construct: Some(make) };
    let mut realm = es();
    realm.define_host_classes(vec![class], vec![]).unwrap();
    assert_eq!(
        realm.run(&format!(
            "{PRELUDE}var reads = 0, proto = {{}};
             var P = new Proxy(Preset, {{ get: function (t, k) {{
                 if (k === 'prototype') {{ reads++; return proto; }} return t[k];
             }} }}), Q = new Proxy(P, {{}});
             var rejected = type_error(function () {{ Reflect.construct(Preset, [], P); }}) &&
                 type_error(function () {{ Reflect.construct(Preset, [], Q); }}) &&
                 type_error(function () {{ Reflect.construct(P, [], Q); }});
             var a = new P(), b = Reflect.construct(Q, []), c = Reflect.construct(P, [], P);
             rejected && reads === 0 && Object.getPrototypeOf(a) === Preset.prototype &&
                 Object.getPrototypeOf(b) === Preset.prototype && Object.getPrototypeOf(c) === Preset.prototype"
        )),
        Ok(JsValue::Bool(true))
    );
    assert_eq!(*calls.borrow(), 3);
}

#[test]
fn dynamic_function_constructors_validate_source_before_reading_new_target_prototype() {
    truth(
        "var G = (function* () {}).constructor;
         [Function, G].every(function (C) {
             var reads = 0, log = [], proto = {};
             var nt = new Proxy(function () {}, { get: function (t, k) {
                 if (k === 'prototype') { reads++; log.push('prototype'); throw 17; } return t[k];
             } });
             var syntax = false;
             try { Reflect.construct(C, ['}'], nt); } catch (e) { syntax = e instanceof SyntaxError; }
             var conversion = false;
             try { Reflect.construct(C, [{ toString: function () { throw 23; } }], nt); }
             catch (e) { conversion = e === 23; }
             if (!syntax || !conversion || reads !== 0) return false;
             var thrown = false;
             try { Reflect.construct(C, ['return 1;'], nt); } catch (e) { thrown = e === 17; }
             if (!thrown || reads !== 1) return false;
             log = [];
             nt = new Proxy(function () {}, { get: function (t, k) {
                 if (k === 'prototype') { log.push('prototype'); return proto; } return t[k];
             } });
             var f = Reflect.construct(C, [{ toString: function () { log.push('source'); return 'return 1;'; } }], nt);
             var result = C === Function ? f() : f().next().value;
             return log.join() === 'source,prototype' && Object.getPrototypeOf(f) === proto && result === 1;
         })",
    );
}

#[test]
fn retained_revokers_release_the_proxy_after_the_first_call() {
    fn marker_alive(realm: &mut Realm) -> bool {
        realm.collect_garbage();
        let interp = realm.interp();
        let marker = crate::heap::key("revokerRetentionMarker");
        interp.heap.object_ids().iter().any(|&id| interp.heap.object(id).is_some_and(|o| o.props.get(&marker).is_some()))
    }

    let mut realm = es();
    assert_eq!(
        realm.run(
            "var retainedRevoke;
             (function () {
                 var pair = Proxy.revocable({}, {});
                 pair.proxy[Symbol('saved')] = { revokerRetentionMarker: true };
                 retainedRevoke = pair.revoke;
             })(); true",
        ),
        Ok(JsValue::Bool(true))
    );
    assert!(marker_alive(&mut realm));
    assert_eq!(realm.run("retainedRevoke.call({}) === undefined"), Ok(JsValue::Bool(true)));
    assert!(!marker_alive(&mut realm));
    assert_eq!(realm.run("retainedRevoke() === undefined && retainedRevoke.bind(null)() === undefined"), Ok(JsValue::Bool(true)));
    assert!(!marker_alive(&mut realm));
}

#[test]
fn stringify_array_traversal_keys_stay_charged_until_the_frame_is_dropped() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, PROP_BYTES, Prop, key};
    use crate::value::Value;

    fn live_bytes(interp: &mut crate::interp::Interp, _: Value, _: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        interp.collect_garbage();
        Ok(Value::Number(f64::from(u32::try_from(interp.heap.bytes).unwrap())))
    }

    let mut realm = es();
    let interp = realm.interp();
    let probe = native(interp, "liveBytes", live_bytes, 0, NativeKind::Plain, false).unwrap();
    interp.define(interp.global, key("liveBytes"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
    let src = format!(
        "var hops = 0, retained = 0;
         var handler = {{ get: function (t, k) {{
             if (k === 'length') return 4096;
             if (k !== '0') return null;
             hops++;
             if (hops < 4) return new Proxy([], handler);
             retained = liveBytes(); return null;
         }} }};
         var p = new Proxy([], handler), baseline = liveBytes();
         JSON.stringify(p);
         var released = liveBytes();
         hops === 4 && retained - baseline > {minimum} && released - baseline < {minimum}",
        minimum = 3 * 4096 * PROP_BYTES,
    );
    assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)));
    assert_eq!(
        limit(
            "var hops = 0;
             var handler = { get: function (t, k) {
                 if (k === 'length') return 4096;
                 if (k !== '0') return null;
                 if (++hops === 40) throw 17;
                 return new Proxy([], handler);
             } };
             JSON.stringify(new Proxy([], handler));",
            walk_limits(),
        ),
        LimitKind::Heap
    );
}

#[test]
fn reflect_construct_initializes_collections_with_the_new_target_adder() {
    truth(
        "[Map, Set, WeakMap, WeakSet].every(function (C) {
             var pairs = C === Map || C === WeakMap, name = pairs ? 'set' : 'add';
             var key = {}, calls = 0, receiver, reads = 0;
             function Custom() {} Custom.prototype = {};
             Object.defineProperty(Custom.prototype, name, { get: function () {
                 reads++;
                 return function (k, v) { calls++; receiver = this; return C.prototype[name].call(this, k, v); };
             } });
             var nt = new Proxy(Custom, { get: function (t, k) { return t[k]; } });
             var made = Reflect.construct(new Proxy(C, {}), [pairs ? [[key, 7]] : [key]], nt);
             return calls === 1 && reads === 1 && receiver === made && Object.getPrototypeOf(made) === Custom.prototype &&
                 (pairs ? C.prototype.get.call(made, key) === 7 : C.prototype.has.call(made, key));
         })",
    );
}

#[test]
fn reflect_construct_rejects_missing_collection_adders_before_reading_the_iterable() {
    truth(
        "[Map, Set, WeakMap, WeakSet].every(function (C) {
             function Custom() {} Custom.prototype = {};
             var reads = 0, list = {};
             Object.defineProperty(list, Symbol.iterator, { get: function () { reads++; throw 'iterator'; } });
             var missing = type_error(function () { Reflect.construct(C, [list], Custom); });
             Custom.prototype.set = 1; Custom.prototype.add = 1;
             var invalid = type_error(function () { Reflect.construct(C, [[]], Custom); });
             return missing && invalid && reads === 0 &&
                 Object.getPrototypeOf(Reflect.construct(C, [null], Custom)) === Custom.prototype;
         })",
    );
}

#[test]
fn reflect_construct_closes_the_iterator_when_the_custom_collection_adder_throws() {
    truth(
        "[Map, Set, WeakMap, WeakSet].every(function (C) {
             function Custom() {} var marker = {}, closed = 0, calls = 0;
             Custom.prototype = { set: function () { throw marker; }, add: function () { throw marker; } };
             var list = {};
             list[Symbol.iterator] = function () { return {
                 next: function () { calls++; return { done: false, value: [{}, 7] }; },
                 return: function () { closed++; return {}; }
             }; };
             try { Reflect.construct(C, [list], Custom); } catch (e) { return e === marker && closed === 1 && calls === 1; }
             return false;
         })",
    );
}

// ---- limits ----

#[test]
fn traps_stay_within_the_run_limits() {
    let fuel = Limits { fuel: 200_000, ..Limits::default() };
    assert_eq!(limit("new Proxy({}, { get: function () { while (true) {} } }).x", fuel.clone()), LimitKind::Fuel);
    // A trap that reads its own proxy, a chain of proxies without traps and a handler that is a proxy
    // of itself end at the nested-call limit rather than exhausting the native stack.
    assert_eq!(limit("var p = new Proxy({}, { get: function (t, k, r) { return r[k]; } }); p.x", Limits::default()), LimitKind::Reentry);
    assert_eq!(limit("var p = {}; for (var i = 0; i < 100000; i++) p = new Proxy(p, {}); p.x", Limits::default()), LimitKind::Reentry);
    assert_eq!(
        limit("var h = {}; var p = new Proxy({}, h); h.__proto__ = p; Reflect.setPrototypeOf(h, p); p.x", Limits::default()),
        LimitKind::Reentry
    );
    // A `getPrototypeOf` trap that gives the proxy back makes a chain without end, which the fuel ends.
    let chain = "var p = new Proxy({}, { getPrototypeOf: function () { return p; } });";
    assert_eq!(limit(&format!("{chain} for (var k in p) {{}}"), fuel.clone()), LimitKind::Fuel);
    assert_eq!(limit(&format!("{chain} ({{}}) instanceof function () {{}}; Object.prototype.isPrototypeOf.call({{}}, p)"), fuel), LimitKind::Fuel);
}

// ---- Reflect ----

#[test]
fn reflect_is_a_plain_object_of_functions() {
    truth(
        "var names = Object.getOwnPropertyNames(Reflect).sort().join();
         names === 'apply,construct,defineProperty,deleteProperty,get,getOwnPropertyDescriptor,getPrototypeOf,has,isExtensible,ownKeys,preventExtensions,set,setPrototypeOf'
             && Object.getPrototypeOf(Reflect) === Object.prototype && Reflect.apply.length === 3 && Reflect.construct.length === 2
             && Reflect.set.length === 3",
    );
    type_errors(&["Reflect()", "new Reflect()", "Reflect.get(1, 'x')", "Reflect.ownKeys('abc')", "Reflect.apply(function () {}, null, 1)"]);
}

#[test]
fn reflect_reads_an_argument_list_length_with_to_length() {
    truth(
        "function count() { return arguments.length; }
         function Made() { this.n = arguments.length; }
         Reflect.apply(count, null, { length: -1 }) === 0 && Reflect.apply(count, null, { length: 2.5 }) === 2
             && Reflect.apply(count, null, { length: NaN }) === 0 && new Made().n === 0
             && Reflect.apply(count, null, { length: 65536.5 }) === 65536
             && Reflect.construct(Made, { length: -5 }).n === 0
             && (function () { try { Reflect.apply(count, null, { length: 4294967296 }); } catch (e) { return e instanceof RangeError; } return false; })()",
    );
}

#[test]
fn reflect_methods_answer_with_booleans_and_receivers() {
    truth(
        "var o = {}; Object.defineProperty(o, 'fixed', { value: 1 }); Object.preventExtensions(o);
         !Reflect.defineProperty(o, 'n', { value: 1 }) && !Reflect.deleteProperty(o, 'fixed') && !Reflect.set(o, 'fixed', 2)
             && !Reflect.set(o, 'n', 1) && Reflect.has(o, 'fixed') && !Reflect.isExtensible(o) && Reflect.preventExtensions(o)",
    );
    truth(
        "var base = { get who() { return this.name; }, set who(v) { this.got = v; } };
         var me = { name: 'me' };
         Reflect.get(base, 'who', me) === 'me' && Reflect.set(base, 'who', 5, me) && me.got === 5 && !('got' in base)",
    );
    truth(
        "var data = { v: 1 }, target = {};
         Reflect.set(data, 'v', 2, target) && data.v === 1 && target.v === 2 && Reflect.getOwnPropertyDescriptor(target, 'v').enumerable",
    );
    truth(
        "var a = {}, b = Object.create(a);
         !Reflect.setPrototypeOf(a, b) && !Reflect.setPrototypeOf(Object.prototype, {}) && Reflect.setPrototypeOf(Object.prototype, null)
             && Reflect.setPrototypeOf(b, null) && Reflect.getPrototypeOf(b) === null && type_error(function () { Reflect.setPrototypeOf(b, 1); })",
    );
    truth(
        "function F(x) { this.x = x; } F.prototype.kind = 'F';
         function G() {} G.prototype.kind = 'G';
         var f = Reflect.construct(F, [3]), g = Reflect.construct(F, [4], G);
         f.x === 3 && f.kind === 'F' && g.x === 4 && g.kind === 'G' && Reflect.apply(Math.max, null, [1, 5, 2]) === 5
             && type_error(function () { Reflect.construct(F, [], Math.max); }) && type_error(function () { Reflect.construct(Math.max, []); })",
    );
    truth(
        "var d = Reflect.getOwnPropertyDescriptor({ a: 1 }, 'a');
         d.value === 1 && d.writable && Reflect.getOwnPropertyDescriptor({}, 'a') === undefined && Reflect.ownKeys([1]).join() === '0,length'",
    );
}

#[test]
fn reflect_keeps_symbol_keys_as_symbols() {
    truth(
        "var s = Symbol('x'), o = { a: 1 }; o[s] = 7;
         var read = Reflect.get(o, s) === 7 && Reflect.has(o, s) && !Reflect.has(o, Symbol('x'))
             && Reflect.getOwnPropertyDescriptor(o, s).value === 7;
         var written = Reflect.set(o, s, 8) && o[s] === 8;
         var r = {}, base = {}; Object.defineProperty(base, s, { value: 1, writable: true });
         var received = Reflect.set(base, s, 2, r) && r[s] === 2 && base[s] === 1;
         var fixed = {}; Object.defineProperty(fixed, s, { value: 1 });
         var refused = !Reflect.set(fixed, s, 2) && !Reflect.deleteProperty(fixed, s);
         var t = Symbol('t'), defined = Reflect.defineProperty(o, t, { value: 3, configurable: true }) && o[t] === 3;
         var deleted = Reflect.deleteProperty(o, t) && !(t in o) && o['Symbol(t)'] === undefined;
         var keys = Reflect.ownKeys(o);
         read && written && received && refused && defined && deleted && keys.length === 2 && keys[0] === 'a' && keys[1] === s",
    );
    // A proxy's Symbol keys are its target's.
    truth(
        "var s = Symbol('x'), t = { a: 1 }; t[s] = 1;
         var keys = Reflect.ownKeys(new Proxy(t, {}));
         keys.length === 2 && keys[0] === 'a' && keys[1] === s",
    );
}

#[test]
fn a_subclassable_built_in_runs_the_outer_get_trap_of_a_new_target_whose_inner_proxy_is_revoked() {
    // The outer trap runs; its invariant check then reads the revoked target and throws
    // (ECMA-262 2020 section 9.5.8, step 9).
    truth(
        "class DerivedArray extends Array {}
         var P = {}, inner = Proxy.revocable(function () {}, {}), reads = 0;
         var outer = new Proxy(inner.proxy, { get: function (t, k) { if (k === 'prototype') { reads++; return P; } } });
         inner.revoke();
         type_error(function () { Reflect.construct(DerivedArray, [], outer); }) && reads === 1",
    );
}

#[test]
fn reflect_construct_gives_a_built_in_object_the_prototype_of_new_target() {
    truth(
        "function F() {} F.prototype.kind = 'F';
         var a = Reflect.construct(Array, [1, 2], F), e = Reflect.construct(Error, ['m'], F), d = Reflect.construct(Date, [0], F);
         Object.getPrototypeOf(a) === F.prototype && a.length === 2 && Array.isArray(a) && a.kind === 'F'
             && Object.getPrototypeOf(e) === F.prototype && e.message === 'm' && Object.getPrototypeOf(d) === F.prototype",
    );
    // A `newTarget` whose `prototype` is not an object leaves the built-in's own. `Object` with a
    // different `newTarget` makes a new object and leaves its argument alone.
    truth(
        "function G() {} G.prototype = 1; function F() {} var o = {};
         var made = Reflect.construct(Object, [o], F), plain = Reflect.construct(Object, [o], G);
         Object.getPrototypeOf(Reflect.construct(Array, [], G)) === Array.prototype
             && made !== o && Object.getPrototypeOf(made) === F.prototype && Object.getPrototypeOf(o) === Object.prototype
             && plain !== o && Object.getPrototypeOf(plain) === Object.prototype && Reflect.construct(Object, [o]) === o",
    );
}

#[test]
fn reflect_construct_reads_new_target_prototype_after_number_and_string_convert() {
    // `Number`, `String`, `Date` and `Function` convert their arguments before they read
    // `newTarget.prototype`; `Array` and the error types read it first.
    let made = "var log = [];
         var nt = new Proxy(function () {}, { get: function (t, k) { log.push(k); return t[k]; } });
         var arg = { valueOf: function () { log.push('valueOf'); return 3; }, toString: function () { log.push('toString'); return 's'; } };
         var n = Reflect.construct(Number, [arg], nt), numberLog = log.join(); log = [];
         var s = Reflect.construct(String, [arg], nt), stringLog = log.join(); log = [];
         var d = Reflect.construct(Date, [arg], nt), dateLog = log.join(); log = [];
         var e = Reflect.construct(Error, [arg], nt), errorLog = log.join(); log = [];
         var proto = nt.prototype;";
    assert_eq!(
        es().run(&format!("{made} [numberLog, stringLog, dateLog, errorLog].join(' | ')")),
        Ok(JsValue::String("valueOf,prototype | toString,prototype | valueOf,prototype | prototype,toString".into()))
    );
    truth(&format!(
        "{made} Object.getPrototypeOf(n) === proto && Number.prototype.valueOf.call(n) === 3
             && Object.getPrototypeOf(s) === proto && String.prototype.toString.call(s) === 's'
             && Object.getPrototypeOf(d) === proto && Date.prototype.getTime.call(d) === 3 && Object.getPrototypeOf(e) === proto"
    ));
    // A conversion that throws reads nothing from `newTarget`.
    truth(
        "var log = [];
         var nt = new Proxy(function () {}, { get: function (t, k) { log.push(k); return t[k]; } });
         var bad = { valueOf: function () { throw 1; }, toString: function () { throw 1; } };
         var thrown = 0;
         try { Reflect.construct(Number, [bad], nt); } catch (e) { thrown++; }
         try { Reflect.construct(String, [bad], nt); } catch (e) { thrown++; }
         thrown === 2 && log.length === 0",
    );
    // `Proxy` does not read `newTarget.prototype`.
    truth(
        "var nt = new Proxy(function () {}, { get: function (t, k) { if (k === 'prototype') throw new Error('read'); return t[k]; } });
         var p = Reflect.construct(Proxy, [{ a: 1 }, {}], nt);
         p.a === 1",
    );
}

/// Runs `src` with a collection at every heap reservation, and checks that it gives `true`.
fn truth_collecting(src: &str) {
    let mut realm = es();
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let r = realm.run(&format!("{PRELUDE}{src}"));
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert_eq!(r, Ok(JsValue::Bool(true)), "{src}");
    assert!(realm.interp().heap.collections > 0, "{src}");
}

#[test]
fn a_descriptor_a_trap_makes_stays_reachable_while_it_is_read() {
    let trap = "var p = new Proxy({}, { getOwnPropertyDescriptor: function () { return { value: { v: 7 }, configurable: true }; } });";
    let accessor = "var q = new Proxy({}, { getOwnPropertyDescriptor: function () {
                        return { get: function () { return 8; }, configurable: true }; } });";
    truth_collecting(&format!(
        "{trap} Object.getOwnPropertyDescriptor(p, 'x').value.v === 7 && Reflect.getOwnPropertyDescriptor(p, 'x').value.v === 7"
    ));
    truth_collecting(&format!("{accessor} Object.getOwnPropertyDescriptor(q, 'x').get() === 8"));
}

// ---- proxies elsewhere in the language ----

#[test]
fn proxy_with_bindings_honor_unscopables() {
    truth_collecting(
        "var x = 'outer', result, log = [], scope, blocked;
         var p = new Proxy({ x: 'inner' }, {
             has: function (t, k) { if (k === 'x') log.push('has'); return Reflect.has(t, k); },
             get: function (t, k, r) {
                 if (k === Symbol.unscopables) {
                     scope = r;
                     return new Proxy({ x: true }, { get: function (t, k, r) {
                         log.push(k); blocked = r; return t[k];
                     } });
                 }
                 throw 'unexpected binding read';
             }
         });
         with (p) { result = x; }
         result === 'outer' && scope === p && typeof blocked === 'object' && log.join() === 'has,x'",
    );
    for blocked in ["undefined", "null", "false", "1", "{}", "{ x: false }"] {
        truth(&format!(
            "var x = 'outer', result, t = {{ x: 'inner' }};
             t[Symbol.unscopables] = {blocked};
             with (new Proxy(t, {{}})) {{ result = x; }}
             result === 'inner'"
        ));
    }
    truth(
        "var x = 'outer', kind, result, t = { x: 'inner' };
         t[Symbol.unscopables] = { x: true };
         with (new Proxy(t, {})) { x = 'changed'; kind = typeof x; result = delete x; }
         x === 'changed' && t.x === 'inner' && kind === 'string' && result === false",
    );
    for trap in ["return new Proxy({}, { get: function () { throw marker; } });", "throw marker;"] {
        truth(&format!(
            "var marker = {{}}, caught = false;
             var p = new Proxy({{ x: 1 }}, {{ get: function (t, k) {{
                 if (k === Symbol.unscopables) {{ {trap} }} return t[k];
             }} }});
             try {{ with (p) {{ x; }} }} catch (e) {{ caught = e === marker; }}
             caught"
        ));
    }
    let mut realm = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
    assert_eq!(
        realm.run(
            "function method() { return 'outer'; }
             var t = { method: function () { return 'inner'; } }, result;
             t[Symbol.unscopables] = { method: true };
             with (new Proxy(t, {})) { result = method(); }
             result === 'outer'"
        ),
        Ok(JsValue::Bool(true))
    );
}

#[test]
fn transparent_proxies_preserve_object_key_order() {
    truth_collecting(
        "var o = { z: 0, 10: 10, 2: 2, a: 1 }, a = [1, 2]; a.label = 'a';
         [o, a].every(function (target) {
             var p = new Proxy(new Proxy(target, {}), {});
             return Object.keys(p).join() === Object.keys(target).join() &&
                 Object.getOwnPropertyNames(p).join() === Object.getOwnPropertyNames(target).join() &&
                 Reflect.ownKeys(p).join() === Reflect.ownKeys(target).join();
         })",
    );
    truth(
        "var calls = 0, p = new Proxy({ a: 1, b: 2 }, { ownKeys: function () { calls++; return ['b', 'a']; } });
         var q = new Proxy(p, {});
         Object.keys(q).join() === 'b,a' && Object.getOwnPropertyNames(q).join() === 'b,a' &&
             Reflect.ownKeys(q).join() === 'b,a' && calls === 3",
    );
}

#[test]
fn concat_honors_proxy_spreadability_overrides() {
    truth_collecting(
        "var reads = 0, receiver, p = new Proxy([1, 2], { get: function (t, k, r) {
             if (k === Symbol.isConcatSpreadable) { reads++; receiver = r; return false; }
             return Reflect.get(t, k, r);
         } });
         var a = [].concat(p), b = p.concat(3);
         a.length === 1 && a[0] === p && b.length === 2 && b[0] === p && b[1] === 3 && reads === 2 && receiver === p",
    );
    truth_collecting(
        "var reads = [], receiver;
         var p = new Proxy({ 0: 'a', 2: 'c', length: 3 }, { get: function (t, k, r) {
             if (k === Symbol.isConcatSpreadable) { reads.push('spread'); receiver = r; return true; }
             reads.push(k); return Reflect.get(t, k, r);
         } });
         var a = [].concat(p);
         a.length === 3 && a[0] === 'a' && !(1 in a) && a[2] === 'c' && receiver === p && reads.join() === 'spread,length,0,2'",
    );
    truth(
        "var p = new Proxy([1, 2], {}), t = [3, 4]; t[Symbol.isConcatSpreadable] = null;
         var q = new Proxy(t, {}), a = [].concat(p, q);
         a.length === 3 && a[0] === 1 && a[1] === 2 && a[2] === q",
    );
    truth(
        "var marker = {}, caught = false;
         var p = new Proxy([], { get: function (t, k) { if (k === Symbol.isConcatSpreadable) throw marker; return t[k]; } });
         try { [].concat(p); } catch (e) { caught = e === marker; }
         caught",
    );
    type_errors(&["var p = Proxy.revocable([], {}); p.revoke(); [].concat(p.proxy)"]);
}

#[test]
fn spreadability_and_unscopables_kept_from_an_earlier_run_apply_only_with_the_option() {
    let mut realm = es();
    let setup = "var a = [1, 2]; a[Symbol.isConcatSpreadable] = false;
                 var o = { x: 'own' }; o[Symbol.unscopables] = { x: true }; var x = 'outer'; true";
    assert_eq!(realm.run(setup), Ok(JsValue::Bool(true)));
    realm.set_es2015(false);
    assert_eq!(realm.run("var c = [].concat(a), w; with (o) { w = x; } c.length === 2 && c[0] === 1 && w === 'own'"), Ok(JsValue::Bool(true)));
    realm.set_es2015(true);
    assert_eq!(realm.run("var c = [].concat(a), w; with (o) { w = x; } c.length === 1 && c[0] === a && w === 'outer'"), Ok(JsValue::Bool(true)));
}

#[test]
fn define_properties_defines_array_index_keys_in_ascending_order() {
    truth(
        "var log = [], bag = {}; bag.b = { value: 0 }; bag[2] = { value: 2 }; bag[1] = { value: 1 };
         var p = new Proxy({}, { defineProperty: function (t, k, d) { log.push(k); return Reflect.defineProperty(t, k, d); } });
         Object.defineProperties(p, bag);
         var wrapped = [], q = new Proxy({}, { defineProperty: function (t, k, d) { wrapped.push(k); return Reflect.defineProperty(t, k, d); } });
         Object.defineProperties(q, new Proxy(bag, {}));
         log.join() === '1,2,b' && wrapped.join() === '1,2,b'",
    );
    // Without the option, descriptors are read in the order for-in visits the names.
    let mut realm = Realm::new();
    let src = "var order = [], bag = {}; bag.b = 0; bag[2] = 0; bag[1] = 0;
               var seen = [], descs = {};
               for (var k in bag) { order.push(k); (function (k) { Object.defineProperty(descs, k, { enumerable: true, get: function () { seen.push(k); return { value: 0 }; } }); })(k); }
               Object.defineProperties({}, descs);
               seen.join() === order.join()";
    assert_eq!(realm.run(src), Ok(JsValue::Bool(true)));
}

#[test]
fn typed_array_statics_construct_through_proxy_receivers() {
    truth_collecting(
        "var p = new Proxy(Uint8Array, {}), a = p.of(257, 2), b = p.from([3, 260]);
         a instanceof Uint8Array && a.length === 2 && a[0] === 1 && a[1] === 2 &&
             b instanceof Uint8Array && b.length === 2 && b[0] === 3 && b[1] === 4",
    );
    truth_collecting(
        "var calls = [], receiver, context = { add: 1 };
         var p = new Proxy(Uint8Array, { construct: function (t, args, nt) {
             calls.push(t === Uint8Array, args.length, args[0], nt === p);
             return new Uint16Array(args[0]);
         } });
         var a = p.of(257, 2), b = p.from({ 0: 300, length: 1 }, function (v, i) { receiver = this; return v + i + this.add; }, context);
         a instanceof Uint16Array && a[0] === 257 && a[1] === 2 && b instanceof Uint16Array && b[0] === 301 &&
             receiver === context && calls.join() === 'true,1,2,true,true,1,1,true'",
    );
    for method in ["of(1, 2)", "from([1, 2])"] {
        for result in ["{}", "new Uint8Array(1)", "new Proxy(new Uint8Array(2), {})"] {
            truth(&format!(
                "var p = new Proxy(Uint8Array, {{ construct: function () {{ return {result}; }} }});
                 type_error(function () {{ p.{method}; }})"
            ));
        }
        truth(&format!(
            "var marker = {{}}, caught = false;
             var p = new Proxy(Uint8Array, {{ construct: function () {{ throw marker; }} }});
             try {{ p.{method}; }} catch (e) {{ caught = e === marker; }}
             caught"
        ));
    }
    truth(
        "var pair = Proxy.revocable(Uint8Array, {}), p = pair.proxy;
         pair.revoke();
         type_error(function () { Uint8Array.of.call(p, 1); }) && type_error(function () { Uint8Array.from.call(p, [1]); })",
    );
}

#[test]
fn a_proxy_works_as_a_prototype_and_a_with_scope() {
    truth(
        "var p = new Proxy({}, { get: function (t, k, r) { return k === 'hi' ? 'from proxy' : undefined; },
                                 has: function (t, k) { return k === 'hi'; } });
         var o = Object.create(p);
         o.own = 1;
         var r;
         with (p) { r = hi; }
         o.hi === 'from proxy' && ('hi' in o) && r === 'from proxy' && p.isPrototypeOf === undefined",
    );
    truth(
        "var log = [];
         var p = new Proxy({}, { set: function (t, k, v, r) { log.push(k, r === o); return true; } });
         var o = Object.create(p);
         o.x = 1;
         log.join() === 'x,true' && !o.hasOwnProperty('x')",
    );
    truth("var o = {}; Object.prototype.isPrototypeOf.call(Object.prototype, new Proxy(o, {}))");
}

#[test]
fn typeof_reads_the_binding_a_with_scope_reported_once() {
    // GetBindingValue asks `has` again, and a binding gone by then reads as undefined without `get`.
    truth(
        "var asked = 0, got = 0, unscopables = 0;
         var p = new Proxy({}, { has: function (t, k) { return k === 'x' && asked++ === 0; },
                                 get: function (t, k) {
                                     if (k === Symbol.unscopables) { unscopables++; return undefined; }
                                     got++; return k === 'x' ? function () {} : undefined;
                                 } });
         var r;
         with (p) { r = typeof x; }
         r === 'undefined' && asked === 2 && got === 0 && unscopables === 1",
    );
    // A plain read of the same binding takes the same path.
    truth(
        "var asked = 0, got = 0, unscopables = 0;
         var p = new Proxy({}, { has: function (t, k) { return k === 'x' && asked++ === 0; },
                                 get: function (t, k) {
                                     if (k === Symbol.unscopables) { unscopables++; return undefined; }
                                     got++; return 1;
                                 } });
         var r;
         with (p) { r = x; }
         r === undefined && asked === 2 && got === 0 && unscopables === 1",
    );
}

#[test]
fn e4x_bare_calls_resolve_proxy_scopes_once() {
    for present in ["asked++ < 2", "asked++ === 0", "false"] {
        let mut realm = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
        let src = format!(
            "var asked = 0, got = 0, outer = 0, unscopables = 0, receiver;
             function method() {{ outer++; return 'outer'; }}
             var p = new Proxy({{}}, {{
                 has: function (t, k) {{ return k === 'method' && ({present}); }},
                 get: function (t, k) {{
                     if (k === Symbol.unscopables) {{ unscopables++; return undefined; }}
                     got++; return function () {{ receiver = this; return 'proxy'; }};
                 }}
             }});
             var result, caught = false;
             try {{ with (p) {{ result = method(); }} }} catch (e) {{ caught = e instanceof TypeError; }}
             ({expected}) && unscopables === {unscopables}",
            unscopables = usize::from(present != "false"),
            expected = match present {
                "asked++ < 2" => "result === 'proxy' && receiver === p && asked === 2 && got === 1 && outer === 0 && !caught",
                "asked++ === 0" => "caught && asked === 2 && got === 0 && outer === 0",
                _ => "result === 'outer' && got === 0 && outer === 1 && !caught",
            }
        );
        assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)), "{present}");
    }
    let mut realm = Realm::with_options(Options { e4x: true, ..es_options() }, Limits::default());
    assert_eq!(realm.run("var result; with (<root>text</root>) { result = toString(); } result === 'text'"), Ok(JsValue::Bool(true)));
}

#[test]
fn concat_proxy_array_lengths_use_to_length() {
    truth(
        "var lengths = [-1, -Infinity, NaN, -0, 0.9], reads = 0, spreadReads = 0;
         var empty = lengths.every(function (length) {
             var p = new Proxy([7], {
                 get: function (t, k) {
                     if (k === Symbol.isConcatSpreadable) { spreadReads++; return undefined; }
                     if (k === 'length') return length;
                     reads++; return t[k];
                 },
                 has: function () { reads++; return true; }
             });
             return [3].concat(new Proxy(p, {}), 9).join() === '3,9';
         });
         var p = new Proxy([7, 8], { get: function (t, k) { return k === 'length' ? '1.9' : t[k]; } });
         empty && reads === 0 && spreadReads === lengths.length &&
             [].concat(p).join() === '7' && Array.prototype.concat.call(p, 9).join() === '7,9'",
    );
}

#[test]
fn reviver_proxy_array_lengths_use_to_length() {
    truth(
        "var lengths = [-1, -Infinity, NaN, -0, 0.9, '1.9'];
         lengths.every(function (length) {
             var reads = 0, seen = [];
             var p = new Proxy([7, 8], { get: function (t, k) {
                 if (k === 'length') return length;
                 reads++; return t[k];
             } });
             var result = JSON.parse('{\"first\":0,\"next\":null}', function (k, v) {
                 if (k === 'first') this.next = new Proxy(p, {});
                 seen.push(k); return v;
             });
             return result.next !== null && (length === '1.9'
                 ? reads === 1 && seen.join() === 'first,0,next,'
                 : reads === 0 && seen.join() === 'first,next,');
         })",
    );
}

#[test]
fn concat_and_reviver_proxy_lengths_check_limits_before_reading_elements() {
    for length in ["4294967296", "Infinity"] {
        let setup = format!(
            "var p = new Proxy([], {{
                 get: function (t, k) {{
                     if (k === Symbol.isConcatSpreadable) return undefined;
                     if (k === 'length') return {length};
                     throw new Error('element read');
                 }},
                 has: function () {{ throw new Error('element checked'); }}
             }});"
        );
        assert_eq!(limit(&format!("{setup} [].concat(p)"), Limits::default()), LimitKind::Fuel);
        let src = format!("{setup} JSON.parse('{{\"first\":0,\"next\":null}}', function (k, v) {{ if (k === 'first') this.next = p; return v; }})");
        assert_eq!(limit(&src, Limits::default()), LimitKind::Heap);
    }
    let src = "var p = new Proxy([], { get: function (t, k) {
         if (k === 'length') return 300000; throw new Error('element read');
     } }); JSON.parse('{\"first\":0,\"next\":null}', function (k, v) { if (k === 'first') this.next = p; return v; })";
    assert_eq!(limit(src, Limits { fuel: 200_000, ..Limits::default() }), LimitKind::Fuel);
    type_errors(&["var p = new Proxy([], { get: function () { return Infinity; } }); [0].concat(p)"]);
}

#[test]
fn arrays_json_for_in_and_keys_read_a_proxy_through_its_traps() {
    truth(
        "var p = new Proxy([1, 2], {});
         Array.isArray(p) && JSON.stringify(p) === '[1,2]' && JSON.stringify({ a: p }) === '{\"a\":[1,2]}'
             && Object.prototype.toString.call(p) === '[object Array]' && [0].concat(p).length === 3",
    );
    truth(
        "var p = new Proxy({}, {
             ownKeys: function () { return ['b', 'a', 'hidden']; },
             getOwnPropertyDescriptor: function (t, k) { return { value: k, enumerable: k !== 'hidden', configurable: true }; },
             get: function (t, k) { return k.toUpperCase(); }
         });
         var seen = [];
         for (var k in p) seen.push(k);
         seen.join() === 'b,a' && Object.keys(p).join() === 'b,a' && JSON.stringify(p) === '{\"b\":\"B\",\"a\":\"A\"}'",
    );
    // A proxy on the prototype chain lists its names, and its `has` trap does not hide them.
    truth(
        "var p = new Proxy({ x: 1 }, { has: function () { return false; } });
         var seen = [];
         for (var k in Object.create(p)) seen.push(k);
         seen.join() === 'x'",
    );
    // A name deleted or made non-enumerable during the loop is not visited, a name from the
    // proxy's prototype still is, and the `has` trap is not asked.
    truth(
        "var t = { a: 1, b: 2, c: 3 }, asked = false;
         var p = new Proxy(t, { has: function () { asked = true; return true; } });
         Reflect.setPrototypeOf(t, { d: 4 });
         var seen = [];
         for (var k in p) { seen.push(k); if (k === 'a') { delete t.b; Object.defineProperty(t, 'c', { enumerable: false }); } }
         seen.join() === 'a,d' && !asked",
    );
    // A proxy on an array's prototype chain answers for indices the array's own properties do not
    // show, so a long array method visits every index rather than only the stored ones.
    truth(
        "var p = new Proxy({}, { has: function (t, k) { return k === '5000'; }, get: function (t, k) { return k === '5000' ? 'x' : undefined; } });
         var a = []; a.length = 20000; Reflect.setPrototypeOf(a, p);
         Array.prototype.indexOf.call(a, 'x') === 5000",
    );
    // A new prototype set during a long array method brings its indices with it.
    truth(
        "var proto = Object.create(Array.prototype); proto[19999] = 'z';
         var a = []; a.length = 20000; a[0] = 0;
         var seen = [];
         a.forEach(function (v, i) { seen.push(i); if (i === 0) Reflect.setPrototypeOf(a, proto); });
         seen.join() === '0,19999'",
    );
}

#[test]
fn for_in_reads_ordinary_and_proxy_names_by_the_same_rules() {
    // A name made non-enumerable during the loop is skipped on an ordinary object, as on a proxy.
    truth(
        "var o = { a: 1, b: 2, c: 3 }, seen = [];
         for (var k in o) { seen.push(k); if (k === 'a') Object.defineProperty(o, 'b', { enumerable: false }); }
         var p = new Proxy({ a: 1, b: 2 }, {}), proxySeen = [];
         for (var k in Object.create(p)) { proxySeen.push(k); if (k === 'a') Object.defineProperty(p, 'b', { enumerable: false }); }
         seen.join() === 'a,c' && proxySeen.join() === 'a'",
    );
    // A name the `ownKeys` trap lists without a descriptor does not hide an enumerable one further
    // up the chain; a non-enumerable own property does.
    truth(
        "var p = new Proxy(Object.create({ x: 1, y: 2 }), {
             ownKeys: function () { return ['x', 'y']; },
             getOwnPropertyDescriptor: function (t, k) { return k === 'y' ? { value: 0, enumerable: false, configurable: true } : undefined; }
         });
         var seen = [];
         for (var k in p) seen.push(k);
         seen.join() === 'x'",
    );
}

/// A `getPrototypeOf` trap that gives a new proxy of a large array each time it is called, 40
/// times, and then `null`: the chain it makes holds far more than the heap limit of
/// [`walk_limits`] at once.
const FRESH_CHAIN: &str = "var hops = 0;
     function big() { var t = []; for (var i = 0; i < 3000; i++) t[i] = i; return t; }
     var tail = { getPrototypeOf: function () { hops++; return hops > 40 ? null : new Proxy(big(), tail); } };";

fn walk_limits() -> Limits {
    Limits { heap_bytes: 4 << 20, ..Limits::default() }
}

#[test]
fn non_enumerable_names_retained_from_proxy_prototypes_count_against_the_heap_limit() {
    let setup = "var hops = 0;
        var handler = {
            ownKeys: function () { var k = 'x'; while (k.length < 65536) k += k; return [k + hops]; },
            getOwnPropertyDescriptor: function () { return { value: 1, enumerable: false, configurable: true }; },
            getPrototypeOf: function () { hops++; return hops < 80 ? new Proxy({}, handler) : null; }
        };";
    let control =
        format!("{setup} var p = new Proxy({{}}, handler); while (p !== null) {{ Reflect.ownKeys(p); p = Reflect.getPrototypeOf(p); }} hops === 80");
    assert_eq!(Realm::with_options(es_options(), walk_limits()).run(&control), Ok(JsValue::Bool(true)));
    let src = format!("{setup} for (var k in new Proxy({{}}, handler)) {{}} hops");
    assert_eq!(limit(&src, walk_limits()), LimitKind::Heap);
}

/// A proxy the prototype chain comes back to is one entry of the list, however often it is met.
#[test]
fn a_proxy_met_again_on_the_prototype_chain_is_charged_once() {
    let src = "var hops = 0, p = new Proxy({}, {
            ownKeys: function () { return []; },
            getPrototypeOf: function () { hops++; return hops < 60000 ? p : null; }
        });
        for (var k in p) {} hops";
    assert_eq!(Realm::with_options(es_options(), walk_limits()).run(src), Ok(JsValue::Number(60000.0)));
}

#[test]
fn transparent_builtin_constructors_read_the_proxy_new_target_prototype() {
    truth(
        "var M = new Proxy(Map, {}), U = new Proxy(Uint8Array, {});
         var m = new M(), u = new U(3);
         m.set('x', 7); u[1] = 9;
         var reads = 0;
         var P = new Proxy(M, { get: function (t, k) { if (k === 'prototype') reads++; return t[k]; } });
         var other = new P(); other.set('y', 8);
         m.get('x') === 7 && u.length === 3 && u[1] === 9 &&
             Object.getPrototypeOf(m) === Map.prototype && Object.getPrototypeOf(u) === Uint8Array.prototype &&
             Object.getPrototypeOf(other) === Map.prototype && other.get('y') === 8 && reads === 1",
    );
}

#[test]
fn proxy_integrity_operations_reach_the_targets_symbol_properties() {
    truth(
        "var s = Symbol('x'), t = {}; t[s] = 1;
         var p = new Proxy(new Proxy(t, {}), {});
         var before = Object.isSealed(p);
         Object.freeze(p);
         var d = Object.getOwnPropertyDescriptor(t, s);
         !before && Object.isFrozen(p) && Object.isSealed(p) && !d.writable && !d.configurable && t[s] === 1",
    );
    truth(
        "var s = Symbol('x'), p = new Proxy({}, {}); p[s] = 1;
         Object.seal(p);
         var d = Object.getOwnPropertyDescriptor(p, s);
         Object.isSealed(p) && !Object.isFrozen(p) && d.writable && !d.configurable",
    );
}

#[test]
fn symbol_keys_on_a_proxy_reach_its_target_without_traps() {
    truth(
        "var s = Symbol('s'), t = {}; t[s] = 1;
         var p = new Proxy(t, {});
         var syms = Object.getOwnPropertySymbols(p), d = Reflect.getOwnPropertyDescriptor(p, s);
         p[s] = 2;
         var other = Symbol('other'); p[other] = 3;
         Object.defineProperty(p, Symbol.iterator, { value: 4, configurable: true });
         var deleted = delete p[other];
         syms.length === 1 && syms[0] === s && d.value === 1 && t[s] === 2 && p[s] === 2 && s in p &&
             deleted && !(other in t) && t[Symbol.iterator] === 4 &&
             Object.getOwnPropertySymbols(p).length === 2 && Reflect.ownKeys(p)[1] === Symbol.iterator",
    );
    // A write through a proxy keeps the target's read-only and getter-only properties.
    truth(
        "var s = Symbol('s'), g = Symbol('g'), t = {};
         Object.defineProperty(t, s, { value: 1, writable: false, configurable: true });
         Object.defineProperty(t, g, { get: function () { return 5; }, configurable: true });
         var p = new Proxy(t, {}); p[s] = 2; p[g] = 6;
         t[s] === 1 && t[g] === 5 && !Reflect.set(p, s, 2) && !Reflect.set(p, g, 6) &&
             type_error(function () { 'use strict'; p[s] = 2; })",
    );
    // An object that inherits from a proxy sets its own property through the proxy's [[Set]].
    truth(
        "var s = Symbol('s'), t = {}, child = Object.create(new Proxy(t, {}));
         child[s] = 1;
         Object.getOwnPropertySymbols(child).length === 1 && !(s in t) && child[s] === 1",
    );
}

#[test]
fn symbol_keys_on_a_proxy_run_its_traps() {
    truth(
        "var s = Symbol('s'), log = [];
         var p = new Proxy({}, {
             get: function (t, k, r) { log.push('get'); return k === s ? 'from trap' : undefined; },
             has: function (t, k) { log.push('has'); return k === s; },
             set: function (t, k, v) { log.push('set'); return k === s; },
             deleteProperty: function (t, k) { log.push('delete'); return k === s; },
             defineProperty: function (t, k, d) { log.push('define'); return k === s; },
             getOwnPropertyDescriptor: function (t, k) { log.push('gopd'); return undefined; }
         });
         var child = Object.create(p);
         var read = p[s] === 'from trap' && child[s] === 'from trap' && s in p && s in child;
         p[s] = 1;
         var set = Reflect.set(p, s, 1) && !Reflect.set(p, Symbol('x'), 1);
         var del = delete p[s] && Reflect.deleteProperty(p, s);
         var def = Reflect.defineProperty(p, s, { value: 1, configurable: true });
         var gopd = Reflect.getOwnPropertyDescriptor(p, s) === undefined;
         read && set && del && def && gopd &&
             log.join() === 'get,get,has,has,set,set,set,delete,delete,define,gopd'",
    );
    // A `super` write with a Symbol key that reaches a proxy is its [[Set]], with `this` as the
    // receiver; the descriptor trap does not run.
    truth(
        "var s = Symbol('s'), seen = null;
         var proto = new Proxy({}, {
             set: function (t, k, v, r) { seen = [k, v, r]; return true; },
             getOwnPropertyDescriptor: function () { throw 'descriptor'; }
         });
         class C { write() { super[s] = 3; } }
         Object.setPrototypeOf(C.prototype, proto);
         var o = new C();
         o.write();
         seen[0] === s && seen[1] === 3 && seen[2] === o",
    );
    // A Symbol write on a primitive whose prototype chain reaches a proxy is the proxy's [[Set]],
    // with the primitive as the receiver.
    truth(
        "var s = Symbol('s'), seen = null;
         Object.setPrototypeOf(Number.prototype, new Proxy({}, {
             set: function (t, k, v, r) { seen = [k, v, r]; return true; },
             getOwnPropertyDescriptor: function () { throw 'descriptor'; }
         }));
         (1)[s] = 2;
         seen[0] === s && seen[1] === 2 && seen[2] === 1",
    );
    // An outer proxy checks its trap's keys against an inner proxy target's keys in that
    // target's trap order.
    truth(
        "var s = Symbol('s'), order = [];
         var inner = new Proxy({}, {
             ownKeys: function () { return [s, 'x']; },
             getOwnPropertyDescriptor: function (t, k) { order.push(k); return undefined; }
         });
         var outer = new Proxy(inner, { ownKeys: function () { return []; } });
         Reflect.ownKeys(outer);
         order.length === 2 && order[0] === s && order[1] === 'x'",
    );
    // A trap that breaks an invariant for a Symbol key is a TypeError.
    type_errors(&[
        "var s = Symbol('s'), t = {}; Object.defineProperty(t, s, { value: 1 });
         var p = new Proxy(t, { get: function () { return 2; } }); p[s];",
        "var s = Symbol('s'), t = {}; Object.defineProperty(t, s, { value: 1 });
         var p = new Proxy(t, { has: function () { return false; } }); s in p;",
    ]);
}

#[test]
fn own_keys_traps_give_symbols_and_are_checked_against_the_targets_symbols() {
    truth(
        "var s = Symbol('s'), u = Symbol('s');
         var p = new Proxy({}, { ownKeys: function () { return [s, 'a', u]; } });
         var keys = Reflect.ownKeys(p), syms = Object.getOwnPropertySymbols(p);
         keys.length === 3 && keys[0] === s && keys[1] === 'a' && keys[2] === u &&
             syms.length === 2 && syms[0] === s && Object.getOwnPropertyNames(p).length === 1",
    );
    // `Object.defineProperties` reads the descriptors in the trap's order.
    truth(
        "var s = Symbol('s'), order = [];
         var source = new Proxy({ a: {}, [s]: {} }, {
             ownKeys: function () { return [s, 'a']; },
             getOwnPropertyDescriptor: function (t, k) { order.push(k); return Reflect.getOwnPropertyDescriptor(t, k); }
         });
         Object.defineProperties({}, source);
         order.length === 2 && order[0] === s && order[1] === 'a'",
    );
    type_errors(&[
        // The same Symbol twice.
        "var s = Symbol('s'); var p = new Proxy({}, { ownKeys: function () { return [s, s]; } }); Reflect.ownKeys(p);",
        // A value that is neither a string nor a Symbol.
        "var p = new Proxy({}, { ownKeys: function () { return [1]; } }); Reflect.ownKeys(p);",
        // A non-configurable Symbol of the target left out.
        "var s = Symbol('s'), t = {}; Object.defineProperty(t, s, { value: 1 });
         var p = new Proxy(t, { ownKeys: function () { return []; } }); Reflect.ownKeys(p);",
        // A Symbol of a non-extensible target left out.
        "var s = Symbol('s'), t = {}; t[s] = 1; Object.preventExtensions(t);
         var p = new Proxy(t, { ownKeys: function () { return []; } }); Reflect.ownKeys(p);",
        // A Symbol a non-extensible target does not have.
        "var t = Object.preventExtensions({});
         var p = new Proxy(t, { ownKeys: function () { return [Symbol('s')]; } }); Reflect.ownKeys(p);",
    ]);
    // The target's non-configurable Symbol, given back, passes.
    truth(
        "var s = Symbol('s'), t = {}; Object.defineProperty(t, s, { value: 1 });
         var p = new Proxy(t, { ownKeys: function () { return [s]; } });
         Reflect.ownKeys(p)[0] === s",
    );
}

#[test]
fn a_revoked_proxy_is_neither_a_target_nor_a_handler() {
    type_errors(&[
        "var r = Proxy.revocable({}, {}); r.revoke(); new Proxy(r.proxy, {});",
        "var r = Proxy.revocable({}, {}); r.revoke(); new Proxy({}, r.proxy);",
        "var r = Proxy.revocable({}, {}); r.revoke(); Proxy.revocable(r.proxy, {});",
        "var r = Proxy.revocable({}, {}); r.revoke(); Proxy.revocable({}, r.proxy);",
    ]);
    // A proxy that is not revoked is still a valid target and handler.
    truth("var p = new Proxy({ x: 1 }, {}); new Proxy(p, new Proxy({}, {})).x === 1");
}

#[test]
fn a_typed_array_receiver_converts_the_value_for_an_index_it_lacks() {
    truth(
        "var a = new Uint8Array(1), reads = 0, v = { valueOf: function () { reads++; return 1; } };
         var set = Reflect.set(Object.create(a), '2', v, a);
         var other = {}, ignored = Reflect.set(Object.create(a), '2', v, other);
         set && reads === 1 && ignored && reads === 1 && !('2' in other) && a.length === 1",
    );
}

#[test]
fn symbol_keys_pass_through_a_proxy_to_its_target() {
    truth(
        "var s = Symbol('x'), t = {}, p = new Proxy(t, {});
         Object.defineProperty(p, s, { value: 7, writable: true, configurable: true });
         var defined = t[s] === 7 && p[s] === 7 && Object.getOwnPropertySymbols(p)[0] === s;
         p[s] = 8;
         var written = t[s] === 8;
         delete p[s];
         var self = null, u = {}; Object.defineProperty(u, s, { set: function () { self = this; } });
         var q = new Proxy(u, {}); q[s] = 1;
         defined && written && !(s in t) && self === q && type_error(function () {
             var pair = Proxy.revocable({}, {}); pair.revoke(); Object.defineProperty(pair.proxy, s, { value: 1 });
         })",
    );
}

fn namespace_script(source: &str) -> Realm {
    let mut realm = es();
    assert!(realm.run("var out = false;").is_ok());
    let mut load = |_: &str, _: &str| -> Result<crate::LoadedModule, crate::LoadError> {
        Ok(crate::LoadedModule { key: "exports.mjs".into(), source: Some("export let x = 1;".into()) })
    };
    assert_eq!(realm.run_module("main.mjs", source, crate::ModuleLimits::default(), &mut load), Ok(JsValue::Undefined));
    realm
}

#[test]
fn assignment_stops_at_a_descriptor_before_a_namespace_prototype() {
    let mut realm = namespace_script(
        "import * as ns from './exports.mjs';
         var middle = Object.create(ns), o = Object.create(middle), receiver;
         Object.defineProperty(middle, 'x', { value: 2, writable: true });
         Object.defineProperty(middle, 'saved', { value: 0, writable: true });
         Object.defineProperty(middle, 'y', { set: function (v) { receiver = this; this.saved = v; } });
         o.x = 3; o.y = 4;
         var direct = o.x === 3 && ns.x === 1 && receiver === o && o.saved === 4;
         var r = Object.create(middle);
         out = direct && Reflect.set(middle, 'x', 5, r) && Reflect.set(middle, 'y', 6, r) &&
             r.x === 5 && receiver === r && r.saved === 6;",
    );
    assert_eq!(realm.run("out"), Ok(JsValue::Bool(true)));
}

#[test]
fn reflected_and_forwarded_namespace_writes_always_fail() {
    let mut realm = es();
    assert!(realm.run("var out = false;").is_ok());
    let mut load = |_: &str, _: &str| -> Result<crate::LoadedModule, crate::LoadError> {
        Ok(crate::LoadedModule { key: "exports.mjs".into(), source: Some("export let x = 1;".into()) })
    };
    let source = "import * as ns from './exports.mjs';
        var targets = [ns, new Proxy(ns, {}), Object.create(ns)], r = {}, ok = true;
        targets.forEach(function (t) {
            ok = ok && !Reflect.set(t, 'x', 1) && !Reflect.set(t, 'missing', 2) &&
                !Reflect.set(t, 'x', 1, r) && !Reflect.set(t, 'missing', 2, r);
        });
        out = ok && !('x' in r) && !('missing' in r) && ns.x === 1;";
    assert_eq!(realm.run_module("main.mjs", source, crate::ModuleLimits::default(), &mut load), Ok(JsValue::Undefined));
    assert_eq!(realm.run("out"), Ok(JsValue::Bool(true)));
}

#[test]
fn reflected_and_forwarded_namespace_descriptors_preserve_the_temporal_dead_zone() {
    let mut realm = es();
    assert!(realm.run("var out = [];").is_ok());
    let mut load = |_: &str, specifier: &str| -> Result<crate::LoadedModule, crate::LoadError> {
        let (key, source) = if specifier == "main" {
            ("main.mjs", None)
        } else {
            (
                "cycle.mjs",
                Some(
                    "import * as ns from 'main';
                var p = new Proxy(ns, {});
                [function () { Reflect.getOwnPropertyDescriptor(ns, 'x'); },
                 function () { Reflect.getOwnPropertyDescriptor(p, 'x'); },
                 function () { Object.getOwnPropertyDescriptor(p, 'x'); }].forEach(function (f) {
                    try { f(); out.push(false); } catch (e) { out.push(e instanceof ReferenceError); }
                });"
                    .into(),
                ),
            )
        };
        Ok(crate::LoadedModule { key: key.into(), source })
    };
    assert_eq!(
        realm.run_module("main.mjs", "import './cycle.mjs'; export let x = 1;", crate::ModuleLimits::default(), &mut load),
        Ok(JsValue::Undefined)
    );
    assert_eq!(realm.run("out.join()"), Ok(JsValue::String("true,true,true".into())));
}

#[test]
fn a_prototype_walk_keeps_only_the_prototype_it_has_reached() {
    // Declaring a function without the option reads the global object's inherited property.
    let mut realm = Realm::with_options(es_options(), walk_limits());
    assert_eq!(realm.run(&format!("{FRESH_CHAIN} Reflect.setPrototypeOf(this,new Proxy({{}}, tail)); 0")), Ok(JsValue::Number(0.0)));
    realm.set_es2015(false);
    assert_eq!(realm.run("function declared() { return 5; } declared() + hops"), Ok(JsValue::Number(46.0)));
    // `for-in` reads the chain again for a name deleted during the loop.
    let mut realm = Realm::with_options(es_options(), walk_limits());
    let src = format!(
        "{FRESH_CHAIN}
         var armed = false;
         var head = new Proxy({{}}, {{ getPrototypeOf: function () {{ return armed ? new Proxy(big(), tail) : null; }} }});
         var o = Object.create(head); o.a = 1; o.b = 2;
         var seen = [];
         for (var k in o) {{ seen.push(k); if (k === 'a') {{ armed = true; delete o.b; }} }}
         seen.join() + ' ' + hops"
    );
    assert_eq!(realm.run(&src), Ok(JsValue::String("a 41".into())));
}

#[test]
fn a_function_stays_reachable_while_a_trap_runs_as_it_is_declared() {
    let mut realm = es();
    let proto = "Reflect.setPrototypeOf(this, new Proxy(Object.prototype, {
                     getOwnPropertyDescriptor: function (t, k) { var junk = [[1], [2], [3]]; return Reflect.getOwnPropertyDescriptor(t, k); } })); 0";
    assert_eq!(realm.run(proto), Ok(JsValue::Number(0.0)));
    realm.set_es2015(false);
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let r = realm.run("function declared() { return 5; } declared()");
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert_eq!(r, Ok(JsValue::Number(5.0)));
    assert!(realm.interp().heap.collections > 0);
}

#[test]
fn spread_lets_a_proxy_shrink_the_array_it_reads() {
    // A proxy's `get` trap answers for the indices the array does not hold, so the length is not
    // refused before the elements are read. The array keeps the array iterator as its own.
    truth(
        "var a = []; a.length = 4294967295; a[Symbol.iterator] = Array.prototype[Symbol.iterator];
         Reflect.setPrototypeOf(a, new Proxy({}, { get: function (t, k) { if (k === '0') a.length = 1; return 'v'; } }));
         var r = [...a];
         r.length === 1 && r[0] === 'v'",
    );
    // A proxy of an array is spread as an array: its length is read again before each element.
    truth(
        "var t = [1, 2, 3];
         var p = new Proxy(t, { get: function (o, k) { if (k === '0') t.length = 1; return o[k]; } });
         var r = [...p];
         r.length === 1 && r[0] === 1",
    );
    // A proxy that its `length` read revokes spreads as the empty array that length gives.
    truth(
        "var made = Proxy.revocable([], { get: function (t, k) { if (k === 'length') { made.revoke(); return 0; } return t[k]; } });
         [...made.proxy].length === 0",
    );
    // A proxy of an array is not asked whether it has a `length`.
    truth(
        "var asked = false;
         var p = new Proxy([1, 2], { has: function (t, k) { asked = true; return k in t; } });
         [...p].join() === '1,2' && !asked",
    );
    // Without a proxy or a getter, the array iterator reads every index of the length, and the
    // result stops at the heap limit.
    assert_eq!(limit("var a = []; a.length = 4294967295; [...a]", walk_limits()), LimitKind::Heap);
}

#[test]
fn instanceof_and_typeof_read_a_proxy() {
    truth(
        "function F() {}
         var f = new F();
         var PF = new Proxy(F, { get: function (t, k) { return k === 'prototype' ? Array.prototype : t[k]; } });
         var viaProto = new Proxy({}, { getPrototypeOf: function () { return F.prototype; } });
         [] instanceof PF && !(f instanceof PF) && viaProto instanceof F && typeof PF === 'function'",
    );
}

// ---- host functions ----

#[test]
fn a_host_function_refuses_a_proxy_and_names_the_argument() {
    let mut realm = es();
    let seen: Rc<RefCell<Vec<Data>>> = Rc::default();
    let log = seen.clone();
    let f: HostFunction = Rc::new(move |mut args| {
        let v = if args.is_empty() { Data::Undefined } else { args.remove(0) };
        log.borrow_mut().push(v.clone());
        Ok(v)
    });
    realm.define_host_object("host", vec![("take".into(), HostItem::Function(f))]).unwrap();
    for (src, place) in
        [("host.take(new Proxy({}, {}))", "argument[0] is a proxy"), ("host.take({ a: [new Proxy([], {})] })", "argument[0].a[0] is a proxy")]
    {
        match realm.run(src) {
            Err(RunError { kind: RunErrorKind::Thrown, message, .. }) => {
                assert!(message.starts_with("TypeError") && message.contains(place), "{src}: {message}");
            }
            other => panic!("{src}: {other:?}"),
        }
    }
    assert!(seen.borrow().is_empty(), "the host function did not run");
    // The same argument with a trap is refused too, before the host function or the trap runs.
    let mut realm = es();
    let calls = Rc::new(RefCell::new(0usize));
    let counter = calls.clone();
    let f: HostFunction = Rc::new(move |_| {
        *counter.borrow_mut() += 1;
        Ok(Data::Undefined)
    });
    realm.define_host_object("host", vec![("take".into(), HostItem::Function(f))]).unwrap();
    let r = realm.run(
        "var ran = false, threw = false;
         try { host.take(new Proxy({}, { ownKeys: function () { ran = true; return []; } })); }
         catch (e) { threw = e instanceof TypeError; }
         threw && !ran",
    );
    assert_eq!(r, Ok(JsValue::Bool(true)));
    assert_eq!(*calls.borrow(), 0, "the host function did not run");
}

#[test]
fn a_bound_proxy_inherits_from_the_prototype_its_trap_gives() {
    truth(
        "var p = new Proxy(function () { return 7; }, {});
         var b = p.bind(null);
         Object.getPrototypeOf(b) === Function.prototype && typeof b.call === 'function' && b() === 7",
    );
    // A prototype the trap makes stays the bound function's while `length` and `name` are read.
    truth_collecting(
        "var target = function () {}, reads = [];
         Object.defineProperty(target, 'length', { get: function () { reads.push({ key: 'length' }); return 2; } });
         Object.defineProperty(target, 'name', { get: function () { reads.push({ key: 'name' }); return 'target'; } });
         var q = new Proxy(target, { getPrototypeOf: function () { return { tag: 'made' }; } });
         var c = q.bind(null);
         Object.getPrototypeOf(c).tag === 'made' && c.length === 2 && c.name === 'bound target'
             && reads.length === 2 && reads[0].key === 'length' && reads[1].key === 'name'",
    );
}

#[test]
fn in_asks_a_proxy_s_has_trap_once() {
    truth(
        "var n = 0, p = new Proxy({}, { has: function () { n++; return false; } });
         !('a' in p) && n === 1 && !(0 in p) && n === 2",
    );
}

#[test]
fn to_string_reads_the_tag_of_a_proxy_s_target() {
    truth(
        "var t = {}; t[Symbol.toStringTag] = 'Thing';
         Object.prototype.toString.call(new Proxy(t, {})) === '[object Thing]'
             && Object.prototype.toString.call(new Proxy([], {})) === '[object Array]'",
    );
}

#[test]
fn reflect_set_writes_a_typed_array_element_and_ignores_a_key_outside_the_view() {
    truth(
        "var a = new Uint8Array(1);
         var converted = false, big = { valueOf: function () { converted = true; return 5; } };
         Reflect.set(a, '0', 300) && a[0] === 44 && Reflect.set(a, '3', big) && converted && a.length === 1
             && !a.hasOwnProperty('3')
             && (function () { var r = {}; return Reflect.set(a, '0', 7, r) && a[0] === 44 && r[0] === 7; })()
             && (function () { var r = {}; return Reflect.set(a, '5', 7, r) && !r.hasOwnProperty('5'); })()",
    );
}

#[test]
fn a_super_assignment_runs_the_set_trap_of_a_proxy_on_the_chain() {
    truth(
        "var seen = [];
         var base = new Proxy({}, { set: function (t, k, v, r) { seen.push(k); return true; } });
         var o = { m() { super.x = 1; } };
         Reflect.setPrototypeOf(o, base);
         o.m();
         seen.join() === 'x' && !o.hasOwnProperty('x')",
    );
}

#[test]
fn reflect_construct_allows_distinct_new_targets_for_collections_and_typed_arrays() {
    truth(
        "function Custom() {} Custom.prototype = { custom: true };
         var m = Reflect.construct(Map, [], Custom), s = Reflect.construct(Set, [], Custom);
         Map.prototype.set.call(m, 'x', 7); Set.prototype.add.call(s, 8);
         var u = Reflect.construct(Uint8Array, [2], Custom); u[1] = 9;
         var proxied = Reflect.construct(new Proxy(Map, {}), [], Custom);
         Object.getPrototypeOf(m) === Custom.prototype && Map.prototype.get.call(m, 'x') === 7 &&
             Object.getPrototypeOf(s) === Custom.prototype && Set.prototype.has.call(s, 8) &&
             Object.getPrototypeOf(u) === Custom.prototype && u[1] === 9 &&
             Object.getPrototypeOf(proxied) === Custom.prototype &&
             type_error(function () { class M extends Map {} new M(); }) &&
             type_error(function () { class U extends Uint8Array {} new U(1); })",
    );
}

#[test]
fn for_in_keeps_a_proxy_reachable_after_its_own_keys_trap_detaches_it() {
    truth_collecting(
        "var o, reads = 0;
         o = Object.create(new Proxy({ first: 1, second: 2 }, {
             ownKeys: function () { Reflect.setPrototypeOf(o, null); return ['first', 'second']; },
             getPrototypeOf: function () { reads++; return null; }
         }));
         var seen = [];
         for (var k in o) seen.push(k);
         reads === 1 && seen.length === 0 && Object.getPrototypeOf(o) === null",
    );
}

#[test]
fn reflect_construct_validates_promise_executors_before_reading_the_prototype() {
    for trap in ["return t[k];", "throw 'prototype read';"] {
        truth(&format!(
            "var reads = 0;
             var nt = new Proxy(function () {{}}, {{ get: function (t, k) {{
                 if (k === 'prototype') {{ reads++; {trap} }} return t[k];
             }} }});
             var invalid = [undefined, null, false, 1, 'executor', {{}}, new Proxy({{}}, {{}})], rejected = 0;
             for (var i = 0; i < invalid.length; i++) {{
                 if (type_error(function () {{ Reflect.construct(Promise, [invalid[i]], nt); }})) rejected++;
             }}
             rejected === invalid.length && type_error(function () {{ Reflect.construct(Promise, [], nt); }}) && reads === 0"
        ));
    }
    truth_collecting(
        "var log = [], proto = {};
         var nt = new Proxy(function () {}, { get: function (t, k) {
             if (k === 'prototype') { log.push('prototype'); return proto; } return t[k];
         } });
         var p = Reflect.construct(Promise, [function (resolve) { log.push('executor'); resolve(7); }], nt);
         log.join() === 'prototype,executor' && Object.getPrototypeOf(p) === proto",
    );
    truth(
        "var ran = false, marker = {}, caught = false;
         var nt = new Proxy(function () {}, { get: function (t, k) { if (k === 'prototype') throw marker; return t[k]; } });
         try { Reflect.construct(Promise, [function () { ran = true; }], nt); } catch (e) { caught = e === marker; }
         caught && !ran",
    );
}

#[test]
fn for_in_checks_proxy_descriptors_only_when_each_candidate_is_reached() {
    truth(
        "var calls = [], seen = [], first = true;
         var p = new Proxy({}, {
             ownKeys: function () { return ['x', 'y']; },
             getOwnPropertyDescriptor: function (t, k) {
                 calls.push(k);
                 if (!first) return undefined;
                 first = false;
                 return { value: 1, enumerable: true, configurable: true };
             }
         });
         for (var k in p) { seen.push(k); calls.push('body'); }
         seen.join() === 'x' && calls.join() === 'x,body,y'",
    );
}

#[test]
fn reflect_own_keys_orders_indices_and_preserves_proxy_trap_order() {
    truth(
        "var a = []; a[2] = 2; a[1] = 1; a.label = 'a';
         var o = {}; o.z = 0; o[10] = 10; o[2] = 2; o['01'] = 1; o['4294967295'] = 3; o.a = 4;
         var p = new Proxy(a, { ownKeys: function () { return ['label', '2', 'length', '1']; } });
         Reflect.ownKeys(a).join() === '1,2,length,label' &&
             Reflect.ownKeys(o).join() === '2,10,z,01,4294967295,a' &&
             Reflect.ownKeys(new Proxy(a, {})).join() === '1,2,length,label' &&
             Reflect.ownKeys(p).join() === 'label,2,length,1' &&
             Reflect.ownKeys(new Proxy(p, {})).join() === 'label,2,length,1'",
    );
}

#[test]
fn deleting_a_with_binding_does_not_read_its_descriptor() {
    truth(
        "var deleted = false, result = false;
         var p = new Proxy({}, {
             has: function (t, k) { return k === 'x'; },
             getOwnPropertyDescriptor: function () { throw new Error('descriptor'); },
             deleteProperty: function (t, k) { deleted = k === 'x'; return true; }
         });
         with (p) { result = delete x; }
         result && deleted",
    );
}

#[test]
fn target_descriptor_values_stay_reachable_after_a_nested_proxy_is_revoked() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, Prop, key};
    use crate::value::Value;

    fn descriptor_alive(interp: &mut crate::interp::Interp, _: Value, _: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        let marker = key("savedDescriptorMarker");
        Ok(Value::Bool(interp.heap.object_ids().iter().any(|&id| interp.heap.object(id).is_some_and(|o| o.props.get(&marker).is_some()))))
    }

    for field in ["value", "get", "set"] {
        let mut realm = es();
        let interp = realm.interp();
        let probe = native(interp, "descriptorAlive", descriptor_alive, 0, NativeKind::Plain, false).unwrap();
        interp.define(interp.global, key("descriptorAlive"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
        let src = format!(
            "var pair, alive = false;
             (function () {{
                 var saved = function () {{}}; saved.savedDescriptorMarker = true;
                 var t = {{}}; Object.defineProperty(t, 'x', {{ {field}: saved, configurable: true }});
                 pair = Proxy.revocable(t, {{ isExtensible: function () {{ pair.revoke(); return true; }} }});
             }})();
             var p = new Proxy(pair.proxy, {{ getOwnPropertyDescriptor: function () {{ return {{
                 get enumerable() {{ var junk = [{{}}, {{}}]; alive = descriptorAlive(); return false; }}, configurable: true
             }}; }} }});
             Reflect.getOwnPropertyDescriptor(p, 'x'); alive"
        );
        crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
        let result = realm.run(&src);
        crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
        assert_eq!(result, Ok(JsValue::Bool(true)), "{field}");
        assert!(realm.interp().heap.collections > 0);
    }
}

#[test]
fn typed_array_prototypes_ignore_invalid_numeric_indices_during_assignment() {
    truth(
        "var a = new Uint8Array(1), o = Object.create(a), r = {}, converted = false;
         var value = { valueOf: function () { converted = true; return 9; } };
         var ok = Reflect.set(o, '2', value) && Reflect.set(o, '-0', 9) && Reflect.set(o, 'NaN', 9) &&
             Reflect.set(o, 'Infinity', 9) && Reflect.set(o, '0.5', 9) && Reflect.set(o, '2', 9, r);
         o[3] = 9;
         ok && !converted && !o.hasOwnProperty('2') && !o.hasOwnProperty('-0') && !o.hasOwnProperty('NaN') &&
             !o.hasOwnProperty('Infinity') && !o.hasOwnProperty('0.5') && !o.hasOwnProperty('3') && !r.hasOwnProperty('2') &&
             Reflect.set(o, '0', 7) && o.hasOwnProperty('0') && o[0] === 7 && a[0] === 0 &&
             Reflect.set(o, 'label', 8) && o.label === 8",
    );
}

#[test]
fn proxy_key_lists_stay_charged_during_nested_descriptor_callbacks() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, Prop, key};
    use crate::value::Value;

    fn live_bytes(interp: &mut crate::interp::Interp, _: Value, _: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        interp.collect_garbage();
        Ok(Value::Number(f64::from(u32::try_from(interp.heap.bytes).unwrap())))
    }

    for operation in ["Object.keys(p)", "JSON.stringify(p)"] {
        let mut realm = es();
        let interp = realm.interp();
        let probe = native(interp, "liveBytes", live_bytes, 0, NativeKind::Plain, false).unwrap();
        interp.define(interp.global, key("liveBytes"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
        let src = format!(
            "var name = 'x'; while (name.length < 65536) name += name;
             var names = [name], depth = 0, retained = 0;
             var inner = new Proxy({{}}, {{
                 ownKeys: function () {{ return names; }},
                 getOwnPropertyDescriptor: function () {{
                     depth++;
                     if (depth < 3) {{ {operation}; }} else {{ retained = liveBytes(); }}
                     depth--;
                     return {{ configurable: true, enumerable: false }};
                 }}
             }});
             var p = new Proxy(inner, {{}}), baseline = liveBytes();
             {operation};
             retained - baseline > 5 * name.length * 2"
        );
        assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)), "{operation}");
    }
}

#[test]
fn symbol_keys_stay_counted_when_descriptor_traps_delete_the_target_properties() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, Prop, key};
    use crate::value::Value;

    fn live_bytes(interp: &mut crate::interp::Interp, _: Value, _: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        interp.collect_garbage();
        Ok(Value::Number(f64::from(u32::try_from(interp.heap.bytes).unwrap())))
    }

    for operation in ["Object.freeze(p)", "Object.isFrozen(p)", "Object.isSealed(p)"] {
        let mut realm = es();
        realm.define_function("makeSymbol", |_| Ok(JsValue::Symbol(Some("x".repeat(65536)))));
        let interp = realm.interp();
        let probe = native(interp, "liveBytes", live_bytes, 0, NativeKind::Plain, false).unwrap();
        interp.define(interp.global, key("liveBytes"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
        let src = format!(
            "var t = {{}}, retained = 0, cleared = false;
             t[makeSymbol()] = 1; t[makeSymbol()] = 2;
             Object.preventExtensions(t);
             function clear() {{ Object.getOwnPropertySymbols(t).forEach(function (s) {{ delete t[s]; }}); }}
             var p = new Proxy(t, {{ getOwnPropertyDescriptor: function () {{
                 if (!cleared) {{ clear(); cleared = true; }}
                 retained = liveBytes(); return undefined;
             }} }});
             var baseline = liveBytes();
             {operation};
             cleared && retained > baseline - 65536 && liveBytes() < retained - 65536"
        );
        assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)), "{operation}");
    }
}

#[test]
fn forwarded_symbol_key_lists_stay_charged_until_released() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, Prop, key};
    use crate::interp::KEY_ENTRY_BYTES;
    use crate::value::Value;

    fn check_list(interp: &mut crate::interp::Interp, _: Value, args: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        let Value::Object(o) = args[0] else { panic!("expected an object") };
        interp.collect_garbage();
        let before = interp.heap.bytes;
        let keys = interp.own_keys_and_symbols(o)?;
        assert!(!keys.syms.is_empty());
        interp.collect_garbage();
        let retained = interp.heap.bytes;
        assert!(retained >= before + keys.syms.len() * KEY_ENTRY_BYTES);
        drop(keys);
        interp.collect_garbage();
        assert!(interp.heap.bytes < retained);
        Ok(Value::Bool(true))
    }

    let mut realm = es();
    let interp = realm.interp();
    let probe = native(interp, "checkList", check_list, 1, NativeKind::Plain, false).unwrap();
    interp.define(interp.global, key("checkList"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
    assert_eq!(
        realm.run(
            "var t = {}; t[Symbol('a')] = 1; t[Symbol('b')] = 2;
             checkList(t) && checkList(new Proxy(t, {})) && checkList(new Proxy(new Proxy(t, {}), {}))"
        ),
        Ok(JsValue::Bool(true))
    );
}

#[test]
fn reviver_traversal_keys_stay_charged_until_the_frame_is_dropped() {
    use crate::builtins::native;
    use crate::heap::{HIDDEN, NativeKind, PROP_BYTES, Prop, key};
    use crate::value::Value;

    fn live_bytes(interp: &mut crate::interp::Interp, _: Value, _: &[Value], _: bool) -> crate::interp::JsResult<Value> {
        interp.collect_garbage();
        Ok(Value::Number(f64::from(u32::try_from(interp.heap.bytes).unwrap())))
    }

    for array in [false, true] {
        let mut realm = es();
        let interp = realm.interp();
        let probe = native(interp, "liveBytes", live_bytes, 0, NativeKind::Plain, false).unwrap();
        interp.define(interp.global, key("liveBytes"), Prop::Data { value: Value::Object(probe), flags: HIDDEN }).unwrap();
        let src = format!(
            "var name = 'x'; while (name.length < 65536) name += name;
             var names = [name], hops = 0, retained = 0;
             var handler = {{
                 ownKeys: function () {{ return names; }},
                 getOwnPropertyDescriptor: function () {{ return {{ configurable: true, enumerable: true }}; }},
                 get: function (t, k) {{
                     if (k === 'length') return 4096;
                     if (k !== {first}) return null;
                     hops++; return hops < 4 ? new Proxy({target}, handler) : null;
                 }}
             }};
             var p = new Proxy({target}, handler), baseline = liveBytes();
             JSON.parse('{{\"first\":0,\"next\":null}}', function (k, v) {{
                 if (k === 'first') this.next = p;
                 if (hops === 4 && retained === 0) retained = liveBytes();
                 if (k !== 'first' && k !== 'next' && k !== '' && k !== {first}) return undefined;
                 return v;
             }});
             p = null;
             var released = liveBytes();
             retained - baseline > {minimum} && released - baseline < {minimum}",
            first = if array { "'0'" } else { "name" },
            target = if array { "[]" } else { "{}" },
            minimum = if array { 3 * 4096 * PROP_BYTES } else { 3 * 65536 * 2 },
        );
        assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)), "array: {array}");
    }
}

#[test]
fn legacy_reflection_rejects_proxy_receivers_without_enumerating_them() {
    let mut realm = es();
    realm.add_script_extensions().unwrap();
    let src = format!(
        "{PRELUDE}
         var calls = 0;
         var p = new Proxy({{}}, {{
             ownKeys: function () {{ calls++; return {{ length: 10001 }}; }},
             getOwnPropertyDescriptor: function () {{ calls++; throw 1; }}
         }});
         var getter = Object.getOwnPropertyDescriptor(Object.prototype, 'reflect').get;
         type_error(function () {{ p.reflect; }}) && type_error(function () {{ getter.call(p); }}) && calls === 0"
    );
    assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)));
}

#[test]
fn legacy_reflect_find_reads_a_proxy_receiver_without_its_traps() {
    let mut realm = es();
    realm.add_script_extensions().unwrap();
    let src = format!(
        "{PRELUDE}
         var r = ({{ a: 1 }}).reflect, find = r.find, calls = 0;
         var p = new Proxy(r, {{ getOwnPropertyDescriptor: function (t, k) {{ calls++; return Object.getOwnPropertyDescriptor(t, k); }} }});
         find.call(r, 'a') !== null && type_error(function () {{ find.call(p, 'a'); }}) && calls === 0"
    );
    assert_eq!(realm.run(&src), Ok(JsValue::Bool(true)));
}

#[test]
fn transparent_proxy_and_reflect_membership_use_host_indexers() {
    let index: HostFunction = Rc::new(|args| {
        assert_eq!(args.get(2), Some(&Data::Bool(true)));
        Ok(match args.get(1) {
            Some(Data::Number(n)) if *n == 0.0 => Data::Bool(true),
            Some(Data::String(s)) if s == "named" => Data::Bool(true),
            _ => Data::Undefined,
        })
    });
    let class = crate::HostClass { name: "Indexed".into(), parent: None, members: vec![], info: vec![], index: Some(index), construct: None };
    let mut realm = es();
    realm.define_host_classes(vec![class], vec![("indexed".into(), crate::host_ref("Indexed", &[1.0]))]).unwrap();
    assert_eq!(
        realm.run(
            "var p = new Proxy(new Proxy(indexed, {}), {});
             var ok = [indexed, p].every(function (t) {
                 return 0 in t && 'named' in t && !(1 in t) && !('missing' in t) &&
                     Reflect.has(t, 0) && Reflect.has(t, 'named') && !Reflect.has(t, 1) && !Reflect.has(t, 'missing');
             });
             var calls = 0;
             var trapped = new Proxy(indexed, { has: function () { calls++; return false; } });
             ok && !Reflect.has(trapped, 0) && calls === 1",
        ),
        Ok(JsValue::Bool(true))
    );
}

#[test]
fn binary_constructors_validate_arguments_before_reading_new_target_prototype() {
    truth(
        "var reads = 0, proto = {};
         var nt = new Proxy(function () {}, { get: function () { reads++; return proto; } });
         var constructors = [ArrayBuffer, Int8Array, Uint8Array, Uint8ClampedArray, Int16Array,
             Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array];
         var ok = constructors.every(function (C) {
             try { Reflect.construct(C, [-1], nt); } catch (e) { return e instanceof RangeError && reads === 0; }
             return false;
         });
         var buffer = new ArrayBuffer(4);
         ok = ok && [[TypeError, function () { Reflect.construct(DataView, [{}], nt); }],
             [RangeError, function () { Reflect.construct(DataView, [buffer, -1], nt); }],
             [RangeError, function () { Reflect.construct(DataView, [buffer, 5], nt); }],
             [RangeError, function () { Reflect.construct(DataView, [buffer, 0, 5], nt); }]].every(function (c) {
                 try { c[1](); } catch (e) { return e instanceof c[0] && reads === 0; }
                 return false;
             });
         var a = Reflect.construct(ArrayBuffer, [2], nt), u = Reflect.construct(Uint8Array, ['2'], nt);
         var d = Reflect.construct(DataView, [buffer, 1, 2], nt);
         ok && reads === 3 && Object.getPrototypeOf(a) === proto && Object.getPrototypeOf(u) === proto &&
             Object.getPrototypeOf(d) === proto && Uint8Array.prototype.join.call(u) === '0,0'",
    );
    truth(
        "var log = [], proto = {};
         var nt = new Proxy(function () {}, { get: function () { log.push('prototype'); return proto; } });
         var length = { valueOf: function () { log.push('length'); return 2; } };
         var offset = { valueOf: function () { log.push('offset'); return 1; } };
         Reflect.construct(ArrayBuffer, [length], nt);
         Reflect.construct(DataView, [new ArrayBuffer(4), offset, length], nt);
         log.join() === 'length,prototype,offset,length,prototype'",
    );
}

#[test]
fn a_new_target_revoked_while_its_prototype_is_read_is_a_type_error() {
    type_errors(&[
        "var r = Proxy.revocable(function () {}, { get: function () { r.revoke(); return 1; } });
         var ran = false;
         Reflect.construct(function () { ran = true; }, [], r.proxy);",
        "var r = Proxy.revocable(function () {}, { get: function () { r.revoke(); return 1; } });
         Reflect.construct(Array, [], r.proxy);",
    ]);
    truth(
        "var proto = {};
         var r = Proxy.revocable(function () {}, { get: function () { r.revoke(); return proto; } });
         Object.getPrototypeOf(Reflect.construct(function () {}, [], r.proxy)) === proto",
    );
}

#[test]
fn long_names_from_an_own_keys_trap_take_fuel_by_length() {
    let src = "var k = 'x'; while (k.length < 262144) k += k;
         var p = new Proxy({}, { ownKeys: function () { return [k]; } });
         for (var i = 0; i < 20; i++) Reflect.ownKeys(p);";
    assert_eq!(limit(src, Limits { fuel: 200_000, ..Limits::default() }), LimitKind::Fuel);
}

#[test]
fn for_in_over_a_proxy_visits_an_inherited_name_the_proxy_did_not_list() {
    truth(
        "var proto = { x: 1 };
         var p = new Proxy(Object.create(proto), {
             ownKeys: function () { return []; },
             getOwnPropertyDescriptor: function () { return { value: 0, enumerable: false, configurable: true }; },
             getPrototypeOf: function () { return proto; }
         });
         var seen = [];
         for (var name in p) seen.push(name);
         seen.join() === 'x'",
    );
    truth(
        "var b = new Proxy({ x: 1 }, {});
         var a = new Proxy(Object.create(b), {
             ownKeys: function () { return ['x']; },
             getOwnPropertyDescriptor: function () { return undefined; },
             getPrototypeOf: function () { return b; }
         });
         var seen = [];
         for (var name in a) seen.push(name);
         seen.join() === 'x'",
    );
}

#[test]
fn for_in_asks_only_the_proxies_that_listed_a_name() {
    // `a` lists `x` and has no descriptor for it; `b` did not list `x`, so its descriptor does
    // not hide `c`'s.
    let chain = |a_desc: &str| {
        format!(
            "var c = {{ x: 1 }};
             var b = new Proxy({{}}, {{
                 ownKeys: function () {{ return []; }},
                 getOwnPropertyDescriptor: function () {{ return {{ value: 0, enumerable: false, configurable: true }}; }},
                 getPrototypeOf: function () {{ return c; }}
             }});
             var a = new Proxy({{}}, {{
                 ownKeys: function () {{ return ['x']; }},
                 getOwnPropertyDescriptor: function () {{ return {a_desc}; }},
                 getPrototypeOf: function () {{ return b; }}
             }});
             var seen = [];
             for (var name in a) seen.push(name);"
        )
    };
    truth(&format!("{} seen.join() === 'x'", chain("undefined")));
    // A non-enumerable descriptor from the proxy that listed `x` still hides `c`'s.
    truth(&format!("{} seen.join() === ''", chain("{ value: 0, enumerable: false, configurable: true }")));
    // The proxy that listed `y` is asked after a prototype change moves it nearer the start.
    truth(
        "var b = new Proxy({}, {
             ownKeys: function () { return ['x', 'y']; },
             getOwnPropertyDescriptor: function () { return { value: 1, enumerable: true, configurable: true }; }
         });
         var a = new Proxy({}, { ownKeys: function () { return []; }, getPrototypeOf: function () { return b; } });
         var o = Object.create(a);
         var seen = [];
         for (var name in o) { seen.push(name); if (name === 'x') Object.setPrototypeOf(o, b); }
         seen.join() === 'x,y'",
    );
}

#[test]
fn for_in_visits_a_name_from_a_prototype_trap_that_returns_a_new_proxy_each_time() {
    // Each [[GetPrototypeOf]] gives a new proxy of `t`: the one asked before each name is not the
    // one whose ownKeys listed it.
    truth_collecting(
        "var t = { a: 1, b: 2 };
         var o = new Proxy({}, { ownKeys: function () { return []; }, getPrototypeOf: function () { return new Proxy(t, {}); } });
         var seen = [];
         for (var name in o) seen.push(name);
         seen.join() === 'a,b'",
    );
    // A non-enumerable descriptor from such a proxy still does not hide a name further on.
    truth(
        "var c = { x: 1 };
         var o = new Proxy({}, {
             ownKeys: function () { return []; },
             getPrototypeOf: function () {
                 return new Proxy({}, {
                     ownKeys: function () { return []; },
                     getOwnPropertyDescriptor: function () { return { value: 0, enumerable: false, configurable: true }; },
                     getPrototypeOf: function () { return c; }
                 });
             }
         });
         var seen = [];
         for (var name in o) seen.push(name);
         seen.join() === 'x'",
    );
    // Two proxies of one target on the chain: the one that listed nothing does not decide for the
    // one that listed `x`.
    truth(
        "var t = {};
         var b = new Proxy(t, {
             ownKeys: function () { return ['x']; },
             getOwnPropertyDescriptor: function () { return { value: 1, enumerable: true, configurable: true }; }
         });
         var a = new Proxy(t, {
             ownKeys: function () { return []; },
             getOwnPropertyDescriptor: function () { return { value: 0, enumerable: false, configurable: true }; },
             getPrototypeOf: function () { return b; }
         });
         var seen = [];
         for (var name in a) seen.push(name);
         seen.join() === 'x'",
    );
}

#[test]
fn for_in_keeps_the_names_a_proxy_listed_before_it_returns_itself_as_its_prototype() {
    // The first visit lists `x`; the proxy is its own prototype once, and the second visit lists
    // nothing. The name from the first visit is still visited.
    truth(
        "var keysCalls = 0, protoCalls = 0;
         var p = new Proxy({}, {
             ownKeys: function () { return keysCalls++ === 0 ? ['x'] : []; },
             getOwnPropertyDescriptor: function () { return { value: 1, enumerable: true, configurable: true }; },
             getPrototypeOf: function () { return protoCalls++ === 0 ? p : null; }
         });
         var seen = [];
         for (var name in p) seen.push(name);
         seen.join() === 'x'",
    );
}

#[test]
fn for_in_matches_nested_fresh_wrappers_to_their_prototype_lookups() {
    truth_collecting(
        "var t = { a: 1, b: 2 }, middle = {};
         var handler = {
             ownKeys: function () { return []; },
             getPrototypeOf: function () { return new Proxy(t, {}); }
         };
         var o = new Proxy({}, {
             ownKeys: function () { return []; },
             getPrototypeOf: function () { return new Proxy(middle, handler); }
         });
         var seen = [];
         for (var name in o) seen.push(name);
         seen.join() === 'a,b'",
    );
}

#[test]
fn for_in_does_not_ask_an_inserted_proxy_of_a_listing_proxys_target() {
    truth_collecting(
        "var t = { a: 1, b: 2 }, reads = 0;
         var listed = new Proxy(t, {});
         var o = Object.create(listed), seen = [];
         for (var name in o) {
             seen.push(name);
             if (name === 'a') {
                 Object.setPrototypeOf(o, new Proxy(t, {
                     getOwnPropertyDescriptor: function () {
                         reads++;
                         return { value: 0, enumerable: false, configurable: true };
                     },
                     getPrototypeOf: function () { return listed; }
                 }));
             }
         }
         seen.join() === 'a,b' && reads === 0",
    );
}

#[test]
fn for_in_walks_many_empty_proxies_before_inherited_names() {
    truth(
        "var base = {}, depth = 256, count = 32, walks = 0, reads = 0;
         for (var i = 0; i < count; i++) base['key' + i] = i;
         function wrap(next) {
             return new Proxy({}, {
                 ownKeys: function () { return []; },
                 getOwnPropertyDescriptor: function () { reads++; return undefined; },
                 getPrototypeOf: function () { walks++; return next; }
             });
         }
         var o = base;
         for (var j = 0; j < depth; j++) o = wrap(o);
         var seen = [];
         for (var name in o) seen.push(name);
         seen.length === count && seen.every(function (name, index) { return name === 'key' + index; }) &&
             reads === 0 && walks === depth * (count + 1)",
    );
}

#[test]
fn for_in_reaches_a_name_past_a_typed_array_without_that_element() {
    truth(
        "var ta = new Uint8Array(1);
         Object.setPrototypeOf(ta, { 2: 'x' });
         var seen = [];
         for (var name in ta) seen.push(name);
         var p = new Proxy({}, { ownKeys: function () { return []; }, getPrototypeOf: function () { return ta; } });
         var viaProxy = [];
         for (var name in p) viaProxy.push(name);
         seen.join() === '0,2' && viaProxy.join() === '0,2'",
    );
}

#[test]
fn apply_reads_the_list_length_with_to_length_in_es2015() {
    truth(
        "function count() { return arguments.length; }
         var p = new Proxy(count, {});
         count.apply(null, { length: -1 }) === 0 && p.apply(null, { length: -1 }) === 0 && count.apply(null, null) === 0
             && count.apply(null, { length: 2.5 }) === 2",
    );
    // Without the option the length is read with ToUint32, so -1 is too many arguments.
    let legacy = Realm::with_options(Options::default(), Limits::default()).run(
        "function count() { return arguments.length; }
         (function () { try { count.apply(null, { length: -1 }); } catch (e) { return e instanceof RangeError; } return false; })()",
    );
    assert_eq!(legacy, Ok(JsValue::Bool(true)));
}

#[test]
fn a_subclassable_built_in_does_not_unwrap_a_revoked_new_target() {
    truth(
        "class C extends Number { constructor(v) { r.revoke(); super(v); } }
         var r = Proxy.revocable(C, {});
         var thrown = {}, caught;
         try { Reflect.construct(C, [{ valueOf: function () { throw thrown; } }], r.proxy); } catch (e) { caught = e; }
         caught === thrown",
    );
}

#[test]
fn proxy_invariants_preserve_namespace_initialization_errors() {
    let mut realm = es();
    assert!(realm.run("var out = [];").is_ok());
    let mut load = |_: &str, specifier: &str| -> Result<crate::LoadedModule, crate::LoadError> {
        let (key, source) = if specifier == "main" {
            ("main.mjs", None)
        } else {
            (
                "cycle.mjs",
                Some(
                    "import * as ns from 'main';
                     var p = new Proxy(ns, {
                         get: function () { return 9; }, set: function () { return true; },
                         has: function () { return false; }, deleteProperty: function () { return true; },
                         defineProperty: function () { return true; }, ownKeys: function () { return ['x']; }
                     });
                     [function () { p.x; }, function () { p.x = 9; }, function () { 'x' in p; },
                      function () { delete p.x; }, function () { Reflect.defineProperty(p, 'x', { value: 9 }); },
                      function () { Reflect.ownKeys(p); }].forEach(function (f) {
                         try { f(); out.push(false); } catch (e) { out.push(e instanceof ReferenceError); }
                     });"
                    .into(),
                ),
            )
        };
        Ok(crate::LoadedModule { key: key.into(), source })
    };
    assert_eq!(
        realm.run_module("main.mjs", "import './cycle.mjs'; export let x = 1;", crate::ModuleLimits::default(), &mut load),
        Ok(JsValue::Undefined)
    );
    assert_eq!(realm.run("out.join()"), Ok(JsValue::String("true,true,true,true,true,true".into())));
}

#[test]
fn revoked_proxies_reject_symbol_operations_on_their_own_properties() {
    truth(
        "var s = Symbol('saved'), missing = Symbol('missing'), pair = Proxy.revocable({}, {}), p = pair.proxy;
         p[s] = 7;
         var child = Object.create(p);
         var ok = p[s] === 7 && s in p && Object.getOwnPropertyDescriptor(p, s).value === 7;
         pair.revoke();
         ok && [function () { p[s]; }, function () { p[missing]; }, function () { child[s]; },
             function () { s in p; }, function () { p[s] = 8; }, function () { p[missing] = 8; },
             function () { delete p[s]; }, function () { delete p[missing]; },
             function () { Object.getOwnPropertyDescriptor(p, s); },
             function () { Object.defineProperty(p, s, { value: 8 }); },
             function () { Object.defineProperty(p, missing, { value: 8 }); },
             function () { Object.getOwnPropertySymbols(p); }].every(type_error)",
    );
}

#[test]
fn json_proxy_array_lengths_use_to_length() {
    truth(
        "var lengths = [-1, -Infinity, NaN, -0, 0.9], reads = 0;
         var empty = lengths.every(function (length) {
             var p = new Proxy([7], { get: function (t, k) {
                 if (k === 'length') return length;
                 if (k === '0') reads++;
                 return t[k];
             } });
             return JSON.stringify(new Proxy(p, {})) === '[]';
         });
         var p = new Proxy([7, 8], { get: function (t, k) { return k === 'length' ? '1.9' : t[k]; } });
         empty && reads === 0 && JSON.stringify(p) === '[7]'",
    );
}

#[test]
fn json_proxy_replacer_lengths_use_to_length() {
    truth(
        "var lengths = [-1, -Infinity, NaN, -0, 0.9], reads = 0;
         var empty = lengths.every(function (length) {
             var p = new Proxy(['a'], { get: function (t, k) {
                 if (k === 'length') return length;
                 if (k === '0') reads++;
                 return t[k];
             } });
             return JSON.stringify({ a: 7 }, new Proxy(p, {})) === '{}';
         });
         var p = new Proxy(['a', 'b'], { get: function (t, k) { return k === 'length' ? '1.9' : t[k]; } });
         empty && reads === 0 && JSON.stringify({ a: 7, b: 8 }, p) === '{\"a\":7}'",
    );
}

#[test]
fn json_replacer_lists_charge_only_the_names_they_keep() {
    // A long, sparse replacer array keeps one name, so only that name counts against the heap.
    let limits = Limits { heap_bytes: 4 << 20, ..Limits::default() };
    let src = "var r = ['a']; r.length = 50000; JSON.stringify({ a: 1, b: 2 }, r) === '{\"a\":1}'";
    assert_eq!(Realm::with_options(es_options(), limits).run(src), Ok(JsValue::Bool(true)));
}

#[test]
fn json_proxy_lengths_check_limits_before_reading_elements() {
    for length in ["4294967296", "Infinity"] {
        let setup = format!(
            "var p = new Proxy([], {{ get: function (t, k) {{
                 if (k === 'length') return {length};
                 if (k === 'toJSON') return undefined;
                 throw new Error('element read');
             }} }});"
        );
        assert_eq!(limit(&format!("{setup} JSON.stringify(p)"), Limits::default()), LimitKind::Heap);
        assert_eq!(limit(&format!("{setup} JSON.stringify({{}}, p)"), Limits::default()), LimitKind::Fuel);
    }
    let limits = Limits { fuel: 200_000, ..Limits::default() };
    assert_eq!(
        limit(
            "var p = new Proxy([], { get: function (t, k) {
                 if (k === 'length') return 300000;
                 if (k === 'toJSON') return undefined;
                 throw new Error('element read');
             } }); JSON.stringify(p)",
            limits,
        ),
        LimitKind::Fuel
    );
    // A replacer list's length alone is not charged to the heap; the names it keeps are.
    let limits = Limits { heap_bytes: 4 << 20, ..Limits::default() };
    assert_eq!(
        Realm::with_options(es_options(), limits.clone()).run(
            "var p = new Proxy([], { get: function (t, k) { return k === 'length' ? 200000 : undefined; } });
             JSON.stringify({ a: 1 }, p) === '{}'"
        ),
        Ok(JsValue::Bool(true))
    );
    assert_eq!(
        limit(
            "var p = new Proxy([], { get: function (t, k) { return k === 'length' ? 200000 : 'name' + k; } });
             JSON.stringify({}, p)",
            limits,
        ),
        LimitKind::Heap
    );
}

#[test]
fn transparent_proxies_construct_bound_builtins_without_allowing_subclasses() {
    truth(
        "var B = Map.bind(null, [[1, 7]]), proto = Object.create(Map.prototype);
         Object.defineProperty(B, 'prototype', { value: proto });
         var P = new Proxy(B, {}), Q = new Proxy(P, {});
         var a = new P(), b = new Q(), c = Reflect.construct(Q, []);
         var R = new Proxy(Q.bind(null), {}), d = new R();
         var U = new Proxy(Uint8Array.bind(null, [7, 8]), {}), u = new U();
         a.get(1) === 7 && b.get(1) === 7 && c.get(1) === 7 && d.get(1) === 7 &&
             Object.getPrototypeOf(a) === proto && Object.getPrototypeOf(b) === proto && Object.getPrototypeOf(c) === proto &&
             Object.getPrototypeOf(d) === Map.prototype && u.length === 2 && u[1] === 8 &&
             type_error(function () { class Child extends P {} new Child(); })",
    );
}

#[test]
fn own_keys_traps_may_give_symbols_and_keep_the_symbol_invariants() {
    truth(
        "var s = Symbol('s'), hidden = Symbol('h'), t = {}; t[hidden] = 1;
         var calls = 0;
         var open = new Proxy(t, { ownKeys: function () { calls++; return ['a', s]; } });
         var listed = Reflect.ownKeys(open);
         var syms = Object.getOwnPropertySymbols(open);
         listed.length === 2 && listed[0] === 'a' && listed[1] === s && syms.length === 1 && syms[0] === s && calls === 2",
    );
    truth(
        "var s = Symbol('s');
         var mixed = Reflect.ownKeys(new Proxy({}, { ownKeys: function () { return [s, 'a', 'b']; } }));
         mixed.length === 3 && mixed[0] === s && mixed[1] === 'a' && mixed[2] === 'b'",
    );
    type_errors(&[
        "var s = Symbol('s'); var t = {}; Object.defineProperty(t, s, { value: 1 });
         Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return []; } }))",
        "var s = Symbol('s'); Reflect.ownKeys(new Proxy({}, { ownKeys: function () { return [s, s]; } }))",
        "var s = Symbol('s'); Reflect.ownKeys(new Proxy(Object.preventExtensions({}), { ownKeys: function () { return [s]; } }))",
        "Reflect.ownKeys(new Proxy({}, { ownKeys: function () { return [1]; } }))",
    ]);
    truth(
        "var s = Symbol('s'); var t = {}; Object.defineProperty(t, s, { value: 1 });
         Reflect.ownKeys(new Proxy(t, { ownKeys: function () { return [s]; } })).length === 1",
    );
}

#[test]
fn own_keys_checks_target_descriptors_in_combined_key_order() {
    truth(
        "var s = Symbol('s'), u = Symbol('u'), t = { a: 1, b: 2 };
         t[s] = 3; t[u] = 4;
         var reads = [], extensible = 0;
         var target = new Proxy(t, {
             ownKeys: function () { return [s, 'a', u, 'b']; },
             isExtensible: function () { extensible++; return true; },
             getOwnPropertyDescriptor: function (t, k) {
                 reads.push(String(k));
                 if (k === s) Object.defineProperty(t, u, { configurable: false });
                 return Object.getOwnPropertyDescriptor(t, k);
             }
         });
         // The descriptor of `s`, read first, makes `u` non-configurable before `u` is read, so the
         // outer trap that leaves `u` out breaks the invariant.
         var threw = type_error(function () { Reflect.ownKeys(new Proxy(target, { ownKeys: function () { return ['b', 'a', s]; } })); });
         var ok = Reflect.ownKeys(new Proxy(target, { ownKeys: function () { return ['b', u, 'a']; } }));
         threw && reads.slice(0, 4).join() === 'Symbol(s),a,Symbol(u),b' && extensible === 2 && ok.length === 3",
    );
    truth(
        "var s = Symbol('s'), t = { a: 1 }, marker = {};
         Object.defineProperty(t, s, { value: 2 });
         var target = new Proxy(t, {
             ownKeys: function () { return [s, 'a']; },
             getOwnPropertyDescriptor: function () { throw marker; }
         });
         var caught;
         try { Reflect.ownKeys(new Proxy(target, { ownKeys: function () { return []; } })); }
         catch (e) { caught = e; }
         caught === marker",
    );
}

#[test]
fn own_keys_consumers_keep_interleaved_trap_keys() {
    truth(
        "var s = Symbol('s'), u = Symbol('u');
         var p = new Proxy({}, { ownKeys: function () { return ['a', s, 'b', u, 'c']; } });
         var keys = Reflect.ownKeys(p);
         keys.length === 5 && keys[0] === 'a' && keys[1] === s && keys[2] === 'b' && keys[3] === u && keys[4] === 'c'",
    );
    truth(
        "var s = Symbol('s'), t = { a: { value: 1 }, b: { value: 3 } };
         t[s] = { value: 2 };
         var order = [];
         var props = new Proxy(t, {
             ownKeys: function () { return ['a', s, 'b']; },
             get: function (t, k) { order.push(k); return t[k]; }
         });
         var o = Object.defineProperties({}, props);
         order.length === 3 && order[0] === 'a' && order[1] === s && order[2] === 'b' && o.a === 1 && o[s] === 2 && o.b === 3",
    );
}

#[test]
fn symbol_reads_through_a_proxy_call_its_get_trap() {
    truth(
        "var s = Symbol('s'); var seen;
         var p = new Proxy({}, { get: function (t, k, r) { seen = [k, r]; return 5; } });
         var child = Object.create(p);
         p[s] === 5 && seen[0] === s && seen[1] === p && child[s] === 5 && seen[1] === child",
    );
    truth(
        "var s = Symbol('s'); var t = {}; t[s] = 3;
         new Proxy(t, {})[s] === 3 && Object.create(new Proxy(t, {}))[s] === 3",
    );
    type_errors(&["var s = Symbol('s'); var t = {}; Object.defineProperty(t, s, { value: 1 });
         new Proxy(t, { get: function () { return 2; } })[s]"]);
    truth(
        "var p = new Proxy({}, { get: function (t, k) { if (k === Symbol.toPrimitive) return function () { return 9; }; } });
         +p === 9",
    );
}

#[test]
fn json_transparent_host_proxies_skip_indexers_but_call_get_traps() {
    let calls = Rc::new(RefCell::new(0));
    let count = calls.clone();
    let index: HostFunction = Rc::new(move |_| {
        *count.borrow_mut() += 1;
        Err(crate::HostError::Error("unknown item".into()))
    });
    let class = crate::HostClass { name: "Indexed".into(), parent: None, members: vec![], info: vec![], index: Some(index), construct: None };
    let mut realm = es();
    realm.define_host_classes(vec![class], vec![("indexed".into(), crate::host_ref("Indexed", &[1.0]))]).unwrap();
    assert_eq!(
        realm.run(
            "var p = new Proxy(new Proxy(indexed, {}), {});
             var plain = JSON.stringify(indexed);
             var ok = JSON.stringify(p) === plain;
             var receiver, reads = 0;
             var trapped = new Proxy(indexed, { get: function (t, k, r) {
                 if (k === 'toJSON') { reads++; receiver = r; return function () { return this === outer ? 7 : 0; }; }
                 return Reflect.get(t, k, r);
             } });
             var outer = new Proxy(trapped, {});
             ok && JSON.stringify(outer) === '7' && reads === 1 && receiver === outer",
        ),
        Ok(JsValue::Bool(true))
    );
    assert_eq!(*calls.borrow(), 0);
    assert_eq!(realm.run("var caught = false; try { p.missing; } catch (e) { caught = true; } caught"), Ok(JsValue::Bool(true)));
    assert_eq!(*calls.borrow(), 1);
}

#[test]
fn array_prototype_lists_its_unscopable_methods() {
    let names = crate::builtins::iterator::UNSCOPABLES.join(",");
    truth(&format!(
        "var u = Array.prototype[Symbol.unscopables], all = true;
         for (var k in u) all = all && u[k] === true;
         var d = Object.getOwnPropertyDescriptor(Array.prototype, Symbol.unscopables);
         all && Object.getPrototypeOf(u) === null && Object.keys(u).join() === '{names}'
             && !d.writable && !d.enumerable && d.configurable",
    ));
    truth(
        "var values = 'outer values', keys = 'outer keys', entries = 'outer entries', seen;
         with ([1, 2]) { seen = [values, keys, entries, length].join(); }
         seen === 'outer values,outer keys,outer entries,2'",
    );
}

/// A bound function passes its arguments on without fuel, so the list made for the trap takes it.
#[test]
fn the_arguments_a_call_trap_is_given_take_fuel() {
    for (trap, call) in [("apply", "b()"), ("construct", "new b()")] {
        let src = format!(
            "var args = [null]; for (var i = 0; i < 20000; i++) args.push(0);
             var p = new Proxy(function () {{}}, {{ {trap}: function () {{ return {{}}; }} }});
             var b = Function.prototype.bind.apply(p, args);
             for (var j = 0; j < 300; j++) {call};"
        );
        assert_eq!(limit(&src, Limits { fuel: 4_000_000, ..Limits::default() }), LimitKind::Fuel, "{trap}");
    }
}

#[test]
fn the_reservation_of_a_revocable_proxy_covers_what_it_makes() {
    let mut realm = es();
    let made = |realm: &mut Realm, src: &str| {
        let before = realm.interp().heap.bytes;
        realm.run(src).unwrap();
        realm.interp().heap.bytes - before
    };
    // Two functions compiled before, called by scripts of one length, so only what they make differs.
    made(&mut realm, "var t = {}, h = {}, a = null; function one() { return new Proxy(t, h); } function two() { return Proxy.revocable(t, h); }");
    let proxy = made(&mut realm, "a = one();");
    let pair = made(&mut realm, "a = two();");
    let reserved = crate::builtins::reflect::revocable_bytes();
    assert!(pair > proxy && pair - proxy <= reserved, "{pair} - {proxy} > {reserved}");
}

/// The constructor of a new target is asked for its prototype only after the target itself accepts the call.
#[test]
fn a_constructor_that_refuses_new_throws_before_the_prototype_is_read() {
    for target in ["Symbol", "Object.getPrototypeOf(Int8Array)"] {
        truth(&format!(
            "var read = 0, nt = new Proxy(function () {{}}, {{ get: function (t, k) {{ if (k === 'prototype') {{ read++; throw 'read'; }} return t[k]; }} }});
             type_error(function () {{ Reflect.construct({target}, [], nt); }}) && read === 0"
        ));
    }
}

#[test]
fn define_properties_takes_no_error_from_a_descriptor_proxy_revoked_with_no_keys() {
    truth(
        "var pair = Proxy.revocable({}, { ownKeys: function () { pair.revoke(); return []; } }), o = {};
         Object.defineProperties(o, pair.proxy) === o",
    );
}

#[test]
fn promise_statics_make_promises_through_a_proxy_of_the_constructor() {
    truth(
        "var P = new Proxy(Promise, {}), one = Promise.resolve.call(P, 1);
         one instanceof Promise && Promise.reject.call(P, 1).then(null, function () {}) instanceof Promise
             && Promise.all.call(P, []) instanceof Promise && Promise.race.call(P, []) instanceof Promise",
    );
}
