//! The built-in objects (ECMA-262 5.1 section 15): `Object` with `Object.prototype` and the
//! ES5 statics, `Function` with `Function.prototype.call`, `apply`, `bind` and `toString`,
//! `Array`, the error constructors, `Math`, `JSON`, the global functions and constants, Annex
//! B's `escape` and `unescape`, `Boolean` with `Boolean.prototype`'s `toString` and `valueOf`, and
//! the prototypes primitive values look properties up on. `String`, `Number`, `RegExp` and `Date` are in
//! their own modules. A realm with [`crate::Options::es2015`] also has `Symbol` (in `symbol`),
//! the iterators of arrays, strings and `arguments` objects (in `iterator`), the generator
//! objects' prototypes with `GeneratorFunction` (in `generator`), `Map`, `Set`, `WeakMap` and
//! `WeakSet` (in `collections`), `ArrayBuffer`, `DataView` and the typed arrays (in `binary`), and
//! `Proxy` and `Reflect` (in `reflect`).
//!
//! Every loop in a built-in takes a unit of fuel for each step, and every string, array, object
//! or property it makes is checked against the heap limit before it is made, so no built-in can
//! run past [`crate::Limits`].

mod array;
mod async_function;
pub(crate) mod binary;
pub(crate) mod collections;
pub(crate) mod extensions;
mod generator;
mod global;
pub(crate) mod iterator;
mod json;
mod math;
pub(crate) mod object;
pub(crate) mod promise;
pub(crate) mod reflect;
mod symbol;

use std::rc::Rc;

use crate::bytecode::{CodeKind, Source};
use crate::compiler::{CompileFail, compile_constructed_function};
use crate::heap::{
    BOUND_ARG_BYTES, CONFIGURABLE, Class, Func, HIDDEN, Key, NativeFn, NativeKind, OBJECT_BYTES, OPEN, ObjId, Object, PROP_BYTES, Prop, key,
    string_bytes,
};
use crate::interp::{Abrupt, Desc, ErrorType, Interp, JsResult};
use crate::value::{Str, Value, index_key, number_to_str, to_uint32};

fn alloc(interp: &mut Interp, class: Class, proto: Option<ObjId>) -> ObjId {
    interp.heap.alloc_object(Object::new(class, proto))
}

/// A built-in function object.
pub(crate) fn native(interp: &mut Interp, name: &'static str, f: NativeFn, length: u32, kind: NativeKind, constructor: bool) -> JsResult<ObjId> {
    native_with_prefix(interp, "", name, f, length, kind, constructor)
}

/// The function of a built-in accessor `name`: `prefix` is `get ` for its getter and `set ` for
/// its setter.
pub(crate) fn accessor_native(interp: &mut Interp, prefix: &'static str, name: &'static str, f: NativeFn, length: u32) -> JsResult<ObjId> {
    native_with_prefix(interp, prefix, name, f, length, NativeKind::Plain, false)
}

fn native_with_prefix(
    interp: &mut Interp,
    prefix: &'static str,
    name: &'static str,
    f: NativeFn,
    length: u32,
    kind: NativeKind,
    constructor: bool,
) -> JsResult<ObjId> {
    let proto = interp.intrinsics.function_proto;
    let o = alloc(interp, Class::Function(Func::Native { f, kind, constructor, name, prefix }), Some(proto));
    interp.define(o, key("length"), Prop::Data { value: Value::Number(f64::from(length)), flags: 0 })?;
    if interp.builtin_names {
        es2015_native(interp, o, Some(&format!("{prefix}{name}")))?;
    }
    Ok(o)
}

/// A built-in function object that may call the host or a script's function partway
/// ([`crate::interp::Pause`]).
pub(crate) fn pausable(interp: &mut Interp, name: &'static str, f: crate::interp::PausableFn, length: u32) -> JsResult<ObjId> {
    let proto = interp.intrinsics.function_proto;
    let o = alloc(interp, Class::Function(Func::Pausable { f, name }), Some(proto));
    interp.define(o, key("length"), Prop::Data { value: Value::Number(f64::from(length)), flags: 0 })?;
    if interp.builtin_names {
        es2015_native(interp, o, Some(name))?;
    }
    Ok(o)
}

/// A [`pausable`] function defined as `name` on `on` the way [`method`] defines one.
pub(crate) fn pausable_method(interp: &mut Interp, on: ObjId, name: &'static str, f: crate::interp::PausableFn, length: u32) -> JsResult<()> {
    let m = pausable(interp, name, f, length)?;
    interp.define(on, key(name), Prop::Data { value: Value::Object(m), flags: HIDDEN })
}

/// Gives the built-in functions the `name` and `length` of ECMA-262 2015 section 17: each one's
/// `length` becomes configurable, and it gets a `name` that is not writable, not enumerable and
/// configurable: the name it is installed under, with `get ` or `set ` before it for an accessor's
/// function, and `""` for `Function.prototype`. A realm does this once, at the start of its first
/// run with [`crate::Options::es2015`], under the limits set for that run; [`native`] and
/// [`pausable`] do it for the functions made after that. The bytes of the new properties
/// are checked against the heap limit first: when they do not fit, nothing changes and the error
/// is returned, and the next run with the option tries again.
pub(crate) fn es2015_names(interp: &mut Interp) -> JsResult<()> {
    if interp.builtin_names {
        return Ok(());
    }
    // Functions no script can reach any more are collected first, so the plan names only the
    // ones that stay.
    interp.collect_garbage();
    let plan = es2015_name_plan(interp);
    let bytes = plan
        .iter()
        .filter_map(|(_, name)| name.as_ref())
        .map(|name| PROP_BYTES + string_bytes("name".len()) + string_bytes(name.len()))
        .sum::<usize>();
    interp.reserve_heap(bytes)?;
    let thrower = interp.intrinsics.throw_type_error;
    for (id, name) in plan {
        // A function the reservation's collection freed needs no name.
        if interp.heap.object(id).is_none() {
            continue;
        }
        if id == thrower {
            // %ThrowTypeError% keeps its fixed `length`, and its `name` is fixed too (ECMA-262
            // 2020 section 9.2.9.1).
            if name.is_some() {
                interp.define(id, key("name"), Prop::Data { value: Value::str(""), flags: 0 })?;
            }
        } else {
            es2015_native(interp, id, name.as_deref())?;
        }
    }
    interp.builtin_names = true;
    Ok(())
}

/// The built-in functions, each with the `name` [`es2015_names`] gives it, or `None` when it has
/// one already (a script may have defined it).
fn es2015_name_plan(interp: &Interp) -> Vec<(ObjId, Option<String>)> {
    let thrower = interp.intrinsics.throw_type_error;
    let mut plan = Vec::new();
    for id in interp.heap.object_ids() {
        let Some(o) = interp.heap.object(id) else { continue };
        // A function a script made non-extensible (frozen, sealed or locked) keeps its properties
        // as they are.
        if !o.extensible && id != thrower {
            continue;
        }
        let name = match &o.class {
            _ if id == thrower => String::new(),
            Class::Function(Func::Native { name, prefix, .. }) => format!("{prefix}{name}"),
            Class::Function(Func::Pausable { name, .. }) => (*name).to_string(),
            _ => continue,
        };
        plan.push((id, (!o.props.contains(&key("name"))).then_some(name)));
    }
    plan
}

/// Makes built-in function `f`'s `length` configurable and gives it the `name` `name`, when there
/// is one, unless it has a `name` already. A function that is not extensible keeps its properties
/// as they are. The new property's bytes are checked against the heap limit first, with `f` held
/// as a root.
fn es2015_native(interp: &mut Interp, f: ObjId, name: Option<&str>) -> JsResult<()> {
    if !interp.object_mut(f)?.extensible {
        return Ok(());
    }
    if let Some(Prop::Data { flags, .. }) = interp.object_mut(f)?.props.get_mut(&key("length")) {
        *flags |= CONFIGURABLE;
    }
    let Some(name) = name.filter(|_| !interp.heap.object(f).is_some_and(|o| o.props.contains(&key("name")))) else { return Ok(()) };
    interp.rooted(&[Value::Object(f)], |i| i.reserve_heap(PROP_BYTES + string_bytes("name".len()) + string_bytes(name.len())))?;
    let o = interp.object_mut(f)?;
    // `name` comes right after `length`, as the built-ins list them.
    o.props.insert_after(&key("length"), key("name"), Prop::Data { value: Value::str(name), flags: CONFIGURABLE });
    interp.heap.bytes = interp.heap.bytes.saturating_add(PROP_BYTES + string_bytes("name".len()) + string_bytes(name.len()));
    Ok(())
}

pub(crate) fn method(interp: &mut Interp, on: ObjId, name: &'static str, f: NativeFn, length: u32) -> JsResult<()> {
    let m = native(interp, name, f, length, NativeKind::Plain, false)?;
    interp.define(on, key(name), Prop::Data { value: Value::Object(m), flags: HIDDEN })
}

pub(crate) fn data(interp: &mut Interp, on: ObjId, name: &str, value: Value, flags: u8) -> JsResult<()> {
    interp.define(on, key(name), Prop::Data { value, flags })
}

/// Links a constructor and its prototype and makes the constructor a global.
pub(crate) fn constructor(interp: &mut Interp, name: &'static str, ctor: ObjId, proto: ObjId) -> JsResult<()> {
    data(interp, ctor, "prototype", Value::Object(proto), 0)?;
    data(interp, proto, "constructor", Value::Object(ctor), HIDDEN)?;
    let global = interp.global;
    data(interp, global, name, Value::Object(ctor), HIDDEN)
}

/// Creates the built-ins and the global object's properties. The caller installs them before it
/// sets the realm's limits, so no limit stops the install. If it fails, the failure is kept in
/// `interp.install_error` and every run of the realm ends with it.
pub(crate) fn install(interp: &mut Interp) {
    if let Err(e) = try_install(interp) {
        let reason = match e {
            Abrupt::Throw(v) => interp.describe(&v),
            Abrupt::Limit(kind) => format!("limit reached: {kind:?}"),
            Abrupt::Internal(message) => message,
        };
        interp.install_error = Some(format!("the built-ins could not be installed: {reason}"));
    }
}

/// Adds `Proxy` and `Reflect` to a realm that does not have them yet, for a run with
/// [`crate::Options::es2015`] in a realm made without it. A `Proxy` or `Reflect` global that an
/// earlier run defined stays as it is.
pub(crate) fn install_es2015(interp: &mut Interp) -> JsResult<()> {
    if interp.es2015_installed { Ok(()) } else { reflect::install(interp, true) }
}

fn try_install(interp: &mut Interp) -> JsResult<()> {
    let object_proto = alloc(interp, Class::Ordinary, None);
    interp.intrinsics.object_proto = object_proto;
    let function_proto = alloc(
        interp,
        Class::Function(Func::Native { f: function_proto_call, kind: NativeKind::Plain, constructor: false, name: "", prefix: "" }),
        Some(object_proto),
    );
    interp.intrinsics.function_proto = function_proto;
    data(interp, function_proto, "length", Value::Number(0.0), 0)?;
    let global = interp.global;
    if let Some(g) = interp.heap.object_mut(global) {
        g.proto = Some(object_proto);
    }
    interp.intrinsics.array_proto = alloc(interp, Class::Array { length: 0, length_writable: true }, Some(object_proto));
    interp.intrinsics.string_proto = alloc(interp, Class::String(Str::from("")), Some(object_proto));
    interp.intrinsics.number_proto = alloc(interp, Class::Number(0.0), Some(object_proto));
    let boolean_proto = alloc(interp, Class::Boolean(false), Some(object_proto));
    interp.intrinsics.boolean_proto = boolean_proto;
    interp.intrinsics.regexp_proto = alloc(interp, Class::Ordinary, Some(object_proto));
    let thrower = native(interp, "", throw_type_error, 0, NativeKind::Plain, false)?;
    if let Some(t) = interp.heap.object_mut(thrower) {
        t.extensible = false;
    }
    interp.intrinsics.throw_type_error = thrower;

    data(interp, global, "NaN", Value::Number(f64::NAN), 0)?;
    data(interp, global, "Infinity", Value::Number(f64::INFINITY), 0)?;
    data(interp, global, "undefined", Value::Undefined, 0)?;
    let eval = native(interp, "eval", eval, 1, NativeKind::Eval, false)?;
    interp.intrinsics.eval = eval;
    data(interp, global, "eval", Value::Object(eval), HIDDEN)?;

    let object = native(interp, "Object", object_ctor, 1, NativeKind::Plain, true)?;
    interp.intrinsics.object_ctor = object;
    constructor(interp, "Object", object, object_proto)?;
    method(interp, object_proto, "toString", object_to_string, 0)?;
    method(interp, object_proto, "toLocaleString", object_to_locale_string, 0)?;
    method(interp, object_proto, "valueOf", object_value_of, 0)?;
    method(interp, object_proto, "hasOwnProperty", has_own_property, 1)?;
    method(interp, object_proto, "isPrototypeOf", is_prototype_of, 1)?;
    method(interp, object_proto, "propertyIsEnumerable", property_is_enumerable, 1)?;

    let function = native(interp, "Function", function_ctor, 1, NativeKind::Plain, true)?;
    interp.intrinsics.function_ctor = function;
    constructor(interp, "Function", function, function_proto)?;
    let call = native(interp, "call", unreachable_native, 1, NativeKind::Call, false)?;
    data(interp, function_proto, "call", Value::Object(call), HIDDEN)?;
    let apply = native(interp, "apply", unreachable_native, 2, NativeKind::Apply, false)?;
    data(interp, function_proto, "apply", Value::Object(apply), HIDDEN)?;
    method(interp, function_proto, "bind", function_bind, 1)?;
    method(interp, function_proto, "toString", function_to_string, 0)?;

    let boolean = native(interp, "Boolean", boolean_ctor, 1, NativeKind::Plain, true)?;
    constructor(interp, "Boolean", boolean, boolean_proto)?;
    method(interp, boolean_proto, "toString", boolean_to_string, 0)?;
    method(interp, boolean_proto, "valueOf", boolean_value_of, 0)?;

    install_errors(interp, object_proto)?;
    object::install(interp, object)?;
    array::install(interp)?;
    math::install(interp)?;
    json::install(interp)?;
    global::install(interp)?;
    crate::string_builtins::install(interp)?;
    crate::number_builtins::install(interp)?;
    crate::regexp_builtins::install(interp)?;
    crate::date_builtins::install(interp)?;
    if interp.options.es2015 {
        symbol::install(interp, object)?;
        iterator::install(interp)?;
        generator::install(interp, function)?;
    }
    if interp.options.e4x {
        crate::xml_builtins::install(interp)?;
    }
    if interp.options.es2015 {
        promise::install(interp)?;
        collections::install(interp)?;
        binary::install(interp)?;
        reflect::install(interp, false)?;
    }
    Ok(())
}

// ---- helpers for the built-ins ----

/// ToInteger (section 9.4).
fn to_integer(interp: &mut Interp, v: &Value) -> JsResult<f64> {
    let n = interp.to_number(v)?;
    Ok(if n.is_nan() { 0.0 } else { n.trunc() })
}

/// The property name of the index `n`, which may be past the largest array index.
fn key_of(n: f64) -> Key {
    if (0.0..4_294_967_295.0).contains(&n) && n.fract() == 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        return index_key(n as u32);
    }
    number_to_str(n).flat()
}

/// ToUint32 of an object's `length`. While a `%TypedArray%.prototype` method runs the array
/// method it shares, the typed array's length is its element count, whatever its `length`
/// property says (ECMA-262 6.0 section 22.2.3).
fn length_of(interp: &mut Interp, o: ObjId) -> JsResult<u32> {
    if interp.typed_length == Some(o) {
        interp.typed_length = None;
        if let Some(Class::TypedArray(view)) = interp.heap.object(o).map(|obj| &obj.class) {
            return Ok(u32::try_from(view.length).unwrap_or(u32::MAX));
        }
    }
    let len = interp.get_from(o, &key("length"), &Value::Object(o))?;
    Ok(to_uint32(interp.to_number(&len)?))
}

fn get_at(interp: &mut Interp, o: ObjId, k: f64) -> JsResult<Value> {
    interp.get_from(o, &key_of(k), &Value::Object(o))
}

/// The element at `k` when the object or its prototypes have one: [[HasProperty]], then [[Get]].
/// An object of a host class with an indexer answers an array index with one call of the indexer,
/// made as `k in object` makes it, and has the element when the answer is not `undefined`.
fn element_at(interp: &mut Interp, o: ObjId, k: f64) -> JsResult<Option<Value>> {
    let key = key_of(k);
    if crate::value::array_index(&key).is_some()
        && let Some(f) = interp.host_indexer(o)?
    {
        let v = interp.host_index(&f, o, crate::Data::Number(k), true)?;
        return Ok((!matches!(v, Value::Undefined)).then_some(v));
    }
    if !interp.has_property_indexed(o, &key)? {
        return Ok(None);
    }
    interp.get_from(o, &key, &Value::Object(o)).map(Some)
}

/// The estimated bytes a new element adds.
const ELEMENT_BYTES: usize = PROP_BYTES + 32 + 2 * 10;

/// `o[k] = v` as the array methods assign: a failure throws. When `o` has no own property `k`, `v`
/// stays rooted while heap is reserved for the new element, since the caller may hold it nowhere
/// else; overwriting an own property reserves nothing.
pub(crate) fn put_at(interp: &mut Interp, o: ObjId, k: f64, v: Value) -> JsResult<()> {
    let k = key_of(k);
    if interp.heap.object(o).is_some_and(|obj| obj.props.contains(&k)) {
        return interp.put(o, k, v, true);
    }
    interp.rooted(std::slice::from_ref(&v), |i| {
        i.reserve_heap(ELEMENT_BYTES)?;
        i.put(o, k.clone(), v.clone(), true)
    })
}

fn delete_at(interp: &mut Interp, o: ObjId, k: f64) -> JsResult<()> {
    interp.delete(o, &key_of(k), true).map(drop)
}

/// Defines `a[k]` as a writable, enumerable and configurable data property, as the methods that
/// build a new array do (DefineOwnProperty with `throw` false). `v` stays rooted while heap is
/// reserved for it.
fn create_at(interp: &mut Interp, a: ObjId, k: f64, v: Value) -> JsResult<()> {
    interp.rooted(std::slice::from_ref(&v), |i| {
        i.reserve_heap(ELEMENT_BYTES)?;
        i.define_own_property(a, key_of(k), &Desc::data(v.clone(), OPEN), false).map(drop)
    })
}

/// A new array with the given length and no elements.
fn new_array(interp: &mut Interp, length: u32) -> JsResult<ObjId> {
    interp.reserve_heap(OBJECT_BYTES)?;
    let proto = interp.intrinsics.array_proto;
    Ok(interp.heap.alloc_object(Object::new(Class::Array { length, length_writable: true }, Some(proto))))
}

/// A new string from code units, checked against the heap limit and charged to the heap.
fn new_string(interp: &mut Interp, units: Vec<u16>) -> JsResult<Value> {
    let bytes = string_bytes(units.len());
    interp.reserve_heap(bytes)?;
    interp.heap.bytes = interp.heap.bytes.saturating_add(bytes);
    Ok(Value::String(Str::from_units(units)))
}

/// Code units a built-in may write into a string for one unit of fuel.
const UNITS_PER_FUEL: usize = 16;

/// A string the built-ins build piece by piece: each piece takes fuel for its length, is checked
/// against the longest string the heap limit allows, and has its bytes reserved before it is
/// added. The buffer's bytes count toward the heap until `finish` or until the native call that
/// made the builder returns. Everything the caller still needs must be reachable from the roots.
pub(crate) struct Builder {
    units: Vec<u16>,
    /// Code units already reserved and charged to the heap.
    charged: usize,
    /// Code units written since fuel was last taken, fewer than `UNITS_PER_FUEL`.
    unpaid: usize,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Builder { units: Vec::new(), charged: 0, unpaid: 0 }
    }

    /// Checks that `more` code units fit, reserving heap for them, and takes fuel for writing them.
    fn make_room(&mut self, interp: &mut Interp, more: usize) -> JsResult<()> {
        let want = self.units.len().saturating_add(more);
        if want > interp.limits.heap_bytes / 4 {
            return Err(Abrupt::Limit(crate::LimitKind::Heap));
        }
        self.unpaid += more;
        let fuel = (self.unpaid / UNITS_PER_FUEL) as u64;
        self.unpaid %= UNITS_PER_FUEL;
        if fuel > 0 {
            if interp.fuel < fuel {
                interp.fuel = 0;
                return Err(Abrupt::Limit(crate::LimitKind::Fuel));
            }
            // The last unit goes through `use_fuel`, which also checks for an interrupt.
            interp.fuel -= fuel - 1;
            interp.use_fuel()?;
        }
        if want > self.charged {
            let grow = (want - self.charged).max(self.charged / 2).max(256).min((interp.limits.heap_bytes / 4).saturating_sub(self.charged));
            interp.reserve_heap(2 * grow)?;
            interp.heap.bytes = interp.heap.bytes.saturating_add(2 * grow);
            interp.held_bytes = interp.held_bytes.saturating_add(2 * grow);
            self.charged += grow;
        }
        Ok(())
    }

    pub(crate) fn push_units(&mut self, interp: &mut Interp, units: &[u16]) -> JsResult<()> {
        self.make_room(interp, units.len())?;
        self.units.extend_from_slice(units);
        Ok(())
    }

    /// Appends `units` `count` times. Nothing is written for an empty `units`, however large
    /// `count` is.
    pub(crate) fn push_repeated(&mut self, interp: &mut Interp, units: &[u16], count: u64) -> JsResult<()> {
        if units.is_empty() || count == 0 {
            return Ok(());
        }
        let more = usize::try_from(count).unwrap_or(usize::MAX).saturating_mul(units.len());
        self.make_room(interp, more)?;
        for _ in 0..count {
            self.units.extend_from_slice(units);
        }
        Ok(())
    }

    pub(crate) fn push_str(&mut self, interp: &mut Interp, s: &str) -> JsResult<()> {
        let units: Vec<u16> = s.encode_utf16().collect();
        self.push_units(interp, &units)
    }

    /// The string built, whose bytes were charged as it grew. From here on the heap counts them
    /// as the string's.
    pub(crate) fn finish(self, interp: &mut Interp) -> Value {
        interp.held_bytes = interp.held_bytes.saturating_sub(2 * self.charged);
        Value::String(Str::from_units(self.units))
    }
}

fn require_callable(interp: &mut Interp, v: &Value, what: &str) -> JsResult<()> {
    if interp.is_callable(v) {
        return Ok(());
    }
    Err(interp.type_error(&format!("{what} is not a function")))
}

fn install_errors(interp: &mut Interp, object_proto: ObjId) -> JsResult<()> {
    let kinds: [(&'static str, NativeFn); 7] = [
        ("Error", error_ctor),
        ("EvalError", eval_error_ctor),
        ("RangeError", range_error_ctor),
        ("ReferenceError", reference_error_ctor),
        ("SyntaxError", syntax_error_ctor),
        ("TypeError", type_error_ctor),
        ("URIError", uri_error_ctor),
    ];
    let mut error_proto = object_proto;
    for (i, (name, f)) in kinds.into_iter().enumerate() {
        // Error.prototype and each NativeError prototype are Error objects (sections 15.11.4 and
        // 15.11.7.7).
        let proto = alloc(interp, Class::Error(None), Some(if i == 0 { object_proto } else { error_proto }));
        if i == 0 {
            error_proto = proto;
            method(interp, proto, "toString", error_to_string, 0)?;
        }
        if let Some(slot) = interp.intrinsics.error_protos.get_mut(i) {
            *slot = proto;
        }
        data(interp, proto, "name", Value::str(name), HIDDEN)?;
        data(interp, proto, "message", Value::str(""), HIDDEN)?;
        let ctor = native(interp, name, f, 1, NativeKind::Plain, true)?;
        constructor(interp, name, ctor, proto)?;
    }
    Ok(())
}

pub(crate) fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::Undefined)
}

fn unreachable_native(_: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    Err(Abrupt::Internal("a built-in the interpreter runs itself reached its native body".into()))
}

fn throw_type_error(interp: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    Err(interp.type_error("'caller', 'callee' and 'arguments' cannot be used on strict mode functions"))
}

fn function_proto_call(_: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    Ok(Value::Undefined)
}

// ---- Object ----

/// `Object(value)` and `new Object(value)` (sections 15.2.1 and 15.2.2).
fn object_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let v = arg(args, 0);
    if v.is_nullish() {
        return Ok(Value::Object(interp.new_object()));
    }
    interp.to_object(&v).map(Value::Object)
}

/// `Object.prototype.toString` (section 15.2.4.2). In a run with [`crate::Options::es2015`], a
/// string `@@toStringTag` takes the place of the class name (ECMA-262 11th edition, section
/// 19.1.3.6).
fn object_to_string(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    // With `$.localize` on, a localization object gives its text for the current locale.
    if interp.localization.enabled()
        && let Value::Object(id) = this
        && let Some(text) = extensions::localized_text(interp, id)?
    {
        return Ok(text);
    }
    let class = match &this {
        Value::Undefined => "Undefined",
        Value::Null => "Null",
        // A proxy reads as an array when its target is one, and a revoked proxy is a
        // `TypeError` (ECMA-262 2020 section 19.1.3.6).
        Value::Object(o) if interp.is_proxy(*o) => {
            let array = interp.is_array(&this)?;
            // `Symbol.toStringTag` is read through the proxy to its target.
            let o = *o;
            if let Some(tag) = interp.rooted(std::slice::from_ref(&this), |i| i.string_tag_of(o))? {
                let roots = [Value::String(tag.clone())];
                return interp.rooted(&roots, |i| i.wrap_str("[object ", Some(&tag), "]"));
            }
            if array { "Array" } else { interp.heap.object(o).map_or("Object", |o| o.class.name()) }
        }
        _ => {
            let o = interp.to_object(&this)?;
            // The tag's getter can run script that collects, and the object of a primitive is
            // reachable from nowhere else.
            let tag = interp.rooted(&[Value::Object(o)], |i| i.string_tag_of(o))?;
            if let Some(tag) = tag {
                let roots = [Value::String(tag.clone())];
                return interp.rooted(&roots, |i| i.wrap_str("[object ", Some(&tag), "]"));
            }
            interp.heap.object(o).map_or("Object", |o| o.class.name())
        }
    };
    Ok(Value::str(&format!("[object {class}]")))
}

/// `Boolean(value)` and `new Boolean(value)` (sections 15.6.1 and 15.6.2).
fn boolean_ctor(interp: &mut Interp, _: Value, args: &[Value], construct: bool) -> JsResult<Value> {
    let b = args.first().is_some_and(Value::truthy);
    if !construct {
        return Ok(Value::Bool(b));
    }
    let proto = interp.intrinsics.boolean_proto;
    Ok(Value::Object(interp.heap.alloc_object(Object::new(Class::Boolean(b), Some(proto)))))
}

/// The Boolean a `Boolean.prototype` method was called on (sections 15.6.4.2 and 15.6.4.3): a
/// primitive, or the primitive value of a Boolean object.
fn this_boolean(interp: &mut Interp, this: &Value, name: &str) -> JsResult<bool> {
    let b = match this {
        Value::Bool(b) => Some(*b),
        Value::Object(o) => match interp.heap.object(*o).map(|x| &x.class) {
            Some(Class::Boolean(b)) => Some(*b),
            _ => None,
        },
        _ => None,
    };
    b.ok_or_else(|| interp.type_error(&format!("Boolean.prototype.{name} was called on a value that is not a Boolean")))
}

/// `Boolean.prototype.toString` (section 15.6.4.2).
fn boolean_to_string(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let b = this_boolean(interp, &this, "toString")?;
    Ok(Value::str(if b { "true" } else { "false" }))
}

/// `Boolean.prototype.valueOf` (section 15.6.4.3).
fn boolean_value_of(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    this_boolean(interp, &this, "valueOf").map(Value::Bool)
}

/// `Object.prototype.toLocaleString` (section 15.2.4.3).
fn object_to_locale_string(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let o = interp.to_object(&this)?;
    let receiver = Value::Object(o);
    let f = interp.get_from(o, &key("toString"), &receiver)?;
    if !interp.is_callable(&f) {
        return Err(interp.type_error("toString is not a function"));
    }
    interp.call(&f, &receiver, &[])
}

fn object_value_of(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    interp.to_object(&this).map(Value::Object)
}

fn has_own_property(interp: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let k = interp.to_prop_key(&arg(args, 0))?;
    let o = interp.to_object(&this)?;
    Ok(Value::Bool(interp.own_pk(o, &k)?.is_some() || interp.is_host_member_pk(o, &k)?))
}

/// `Object.prototype.isPrototypeOf` (section 15.2.4.6). The chain is read with
/// [[GetPrototypeOf]], so a proxy on it answers with its trap; the object being read and `this`
/// stay rooted.
fn is_prototype_of(interp: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let Value::Object(mut v) = arg(args, 0) else { return Ok(Value::Bool(false)) };
    let o = interp.to_object(&this)?;
    let slot = interp.temp_roots.len();
    interp.temp_roots.extend([Value::Object(o), Value::Object(v)]);
    let r = loop {
        let p = match interp.get_prototype_of(v) {
            Ok(Some(p)) => p,
            Ok(None) => break Ok(Value::Bool(false)),
            Err(e) => break Err(e),
        };
        if p == o {
            break Ok(Value::Bool(true));
        }
        v = p;
        if let Some(root) = interp.temp_roots.get_mut(slot + 1) {
            *root = Value::Object(v);
        }
        if let Err(e) = interp.use_fuel() {
            break Err(e);
        }
    };
    interp.temp_roots.truncate(slot);
    r
}

fn property_is_enumerable(interp: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let k = interp.to_prop_key(&arg(args, 0))?;
    let o = interp.to_object(&this)?;
    Ok(Value::Bool(interp.own_pk(o, &k)?.is_some_and(|p| p.enumerable()) || interp.is_host_member_pk(o, &k)?))
}

// ---- Function ----

/// `Function(p1, …, body)` and `new Function(…)` (section 15.3.2.1): the source is read as
/// `(function anonymous(p1,…\n) {\nbody\n})` and must be exactly that one function.
fn function_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    create_dynamic_function(interp, args, false, false)
}

/// CreateDynamicFunction (ECMA-262 11th edition, section 19.2.1.1.1) for `Function`, with
/// `generator` for `GeneratorFunction`, whose source is read as `(function* anonymous(…`, and with
/// `is_async` for `AsyncFunction` (ECMA-262 2017 section 25.5.1.1), whose source is read as
/// `(async function anonymous(…`. An async function's source is read with
/// [`crate::Options::es2017`] whatever the realm reads scripts with, since only an async function
/// leads a script to `AsyncFunction`.
pub(crate) fn create_dynamic_function(interp: &mut Interp, args: &[Value], generator: bool, is_async: bool) -> JsResult<Value> {
    let head: &str = match (generator, is_async) {
        (true, _) => "(function* anonymous(",
        (false, true) => "(async function anonymous(",
        (false, false) => "(function anonymous(",
    };
    const MID: &str = "\n) {\n";
    const TAIL: &str = "\n})";
    let mut parts = Vec::with_capacity(args.len());
    for a in args {
        parts.push(interp.to_str(a)?);
    }
    let body = parts.pop().unwrap_or_else(|| Str::from(""));
    // The length is checked against the source limit before any argument is flattened or copied.
    let total = parts
        .iter()
        .map(Str::len)
        .chain([parts.len().saturating_sub(1), head.len() + MID.len() + TAIL.len(), body.len()])
        .fold(0usize, usize::saturating_add);
    interp.check_source_units(total).map_err(|e| interp.compile_error_to_abrupt(e))?;
    interp.prepare_source(total)?;
    let mut units = Vec::with_capacity(total);
    units.extend(head.encode_utf16());
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            units.push(u16::from(b','));
        }
        units.extend_from_slice(&p.flat());
    }
    units.extend(MID.encode_utf16());
    units.extend_from_slice(&body.flat());
    units.extend(TAIL.encode_utf16());
    interp.observe_code(&units);
    interp.source_units = interp.source_units.saturating_add(units.len());
    let remaining = interp.options.max_source_units.saturating_sub(interp.source_units.saturating_sub(units.len()));
    let es2017 = interp.options.es2017 || is_async;
    let options = crate::Options { strict: false, max_source_units: remaining, es2017, ..interp.options.clone() };
    let program = match crate::parse_utf16(&units, &options) {
        Ok(p) => p,
        Err(e) => return Err(interp.throw(ErrorType::Syntax, &e.message)),
    };
    let source = Rc::new(Source { lines: program.lines.clone(), text: units.into(), tag: interp.source_tag, strict_writes: interp.writes_mode() });
    let code = match compile_constructed_function(&program, &source) {
        Ok(Some(code)) if code.generator == generator && code.is_async == is_async => code,
        Ok(_) => return Err(interp.throw(ErrorType::Syntax, "the parameters or body do not form one function")),
        Err(CompileFail::Syntax(e)) => return Err(interp.throw(ErrorType::Syntax, &e.message)),
        Err(CompileFail::Internal(m)) => return Err(Abrupt::Internal(m)),
    };
    interp.charge_code(&code, 0)?;
    let env = interp.global_scope();
    interp.make_closure(code, env).map(Value::Object)
}

/// `Function.prototype.toString` (section 15.3.4.2): a function's source text, or a stand-in
/// for a built-in.
fn function_to_string(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let func = this.as_object().and_then(|o| interp.heap.object(o)).and_then(|o| match &o.class {
        Class::Function(f) => Some(f.clone()),
        _ => None,
    });
    let text = match func {
        Some(Func::Closure { code, .. }) => {
            let (start, end) = (code.span.0 as usize, code.span.1 as usize);
            let units = code.source.text.get(start..end).unwrap_or_default();
            let bytes = string_bytes(units.len());
            interp.reserve_heap(bytes)?;
            interp.heap.bytes = interp.heap.bytes.saturating_add(bytes);
            return Ok(Value::String(Str::from_units(units.to_vec())));
        }
        Some(Func::Native { name, .. } | Func::Pausable { name, .. }) => format!("function {name}() {{ [native code] }}"),
        Some(Func::Host { name, .. } | Func::Data { name, .. } | Func::Eval { name, .. }) => format!("function {name}() {{ [native code] }}"),
        Some(Func::Bound { .. }) => "function () { [native code] }".to_string(),
        None if interp.is_callable(&this) => "function () { [native code] }".to_string(),
        None => return Err(interp.type_error("Function.prototype.toString was called on a value that is not a function")),
    };
    Ok(Value::str(&text))
}

/// `Function.prototype.bind` (section 15.3.4.5).
fn function_bind(interp: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    require_callable(interp, &this, "the value bind was called on")?;
    let Some(target) = this.as_object() else { return Err(interp.type_error("the value bind was called on is not a function")) };
    let bound_this = arg(args, 0);
    let bound_args: Rc<[Value]> = args.get(1..).unwrap_or_default().into();
    // With ECMAScript 2015 the bound function inherits from the target's prototype, read before
    // `length` and `name` (ECMA-262 2020 section 9.4.1.3 step 2), so a bound generator function
    // inherits from %GeneratorFunction.prototype%. A proxy's prototype comes from its
    // `getPrototypeOf` trap, and it stays reachable while `length` and `name` are read.
    let target_proto = if interp.options.es2015 { interp.get_prototype_of(target)? } else { interp.heap.object(target).and_then(|o| o.proto) };
    let mark = interp.temp_roots.len();
    interp.temp_roots.extend(target_proto.map(Value::Object));
    let r = bind_from(interp, &this, target, target_proto, bound_this, bound_args);
    interp.temp_roots.truncate(mark);
    r
}

/// The steps of `Function.prototype.bind` after the target's prototype is read.
fn bind_from(
    interp: &mut Interp,
    this: &Value,
    target: ObjId,
    target_proto: Option<ObjId>,
    bound_this: Value,
    bound_args: Rc<[Value]>,
) -> JsResult<Value> {
    // A host function's `length` is an ordinary property a script can set, so it is converted
    // to an integer first, as later editions specify. With ECMAScript 2015 only an own `length` is
    // read (ECMA-262 2020 section 19.2.3.2 step 4), so an inherited getter does not run.
    let has_length = !interp.options.es2015 || interp.get_own_property(target, &key("length"))?.is_some();
    let length_value = if has_length { interp.get_from(target, &key("length"), this)? } else { Value::Undefined };
    let target_length = match length_value {
        Value::Number(n) if n.is_nan() => 0.0,
        Value::Number(n) => n.trunc(),
        _ => 0.0,
    };
    // Adding 0 turns a negative zero into 0.
    let length = (target_length - bound_args.len() as f64).max(0.0) + 0.0;
    if interp.options.es2015 {
        return bind_es2015(interp, target, target_proto, bound_this, bound_args, length);
    }
    interp.reserve_heap(OBJECT_BYTES + prop_bytes(&["length", "caller", "arguments"]) + BOUND_ARG_BYTES * bound_args.len())?;
    let proto = interp.intrinsics.function_proto;
    let class = Class::Function(Func::Bound { target, this: bound_this, args: bound_args.clone() });
    let f = interp.heap.alloc_object(Object::new(class, Some(proto)));
    interp.heap.bytes = interp.heap.bytes.saturating_add(BOUND_ARG_BYTES * bound_args.len());
    interp.define(f, key("length"), Prop::Data { value: Value::Number(length), flags: 0 })?;
    let thrower = Some(interp.intrinsics.throw_type_error);
    for name in ["caller", "arguments"] {
        interp.define(f, key(name), Prop::Accessor { get: thrower, set: thrower, flags: 0 })?;
    }
    Ok(Value::Object(f))
}

/// The bytes [`Interp::define`] counts for new properties with these names.
fn prop_bytes(names: &[&str]) -> usize {
    names.iter().map(|n| PROP_BYTES + string_bytes(n.len())).sum()
}

/// The rest of `Function.prototype.bind` with [`crate::Options::es2015`] (ECMA-262 2020 section
/// 19.2.3.2): the bound function's `length` is configurable, its `name` is `bound ` and the
/// target's `name` when that is a string (read after `length`, so a getter for it runs), and its
/// prototype is `proto`, the target's. It keeps the `caller` and `arguments` that throw, as
/// without the option.
fn bind_es2015(interp: &mut Interp, target: ObjId, proto: Option<ObjId>, bound_this: Value, bound_args: Rc<[Value]>, length: f64) -> JsResult<Value> {
    let target_name = match interp.get_from(target, &key("name"), &Value::Object(target))? {
        Value::String(s) => s,
        _ => Str::from(""),
    };
    let name_len = "bound ".len().saturating_add(target_name.len());
    // A rope name is flattened first, with the copy's bytes reserved and its units charged as fuel.
    let target_units = crate::string_builtins::flat_charged(interp, &target_name)?;
    interp.rooted(&[Value::String(target_name.clone())], |i| {
        i.reserve_heap(
            OBJECT_BYTES + prop_bytes(&["length", "name", "caller", "arguments"]) + BOUND_ARG_BYTES * bound_args.len() + string_bytes(name_len),
        )
    })?;
    crate::string_builtins::charge_units(interp, name_len)?;
    let mut units: Vec<u16> = "bound ".encode_utf16().collect();
    units.extend_from_slice(&target_units);
    let class = Class::Function(Func::Bound { target, this: bound_this, args: bound_args.clone() });
    let f = interp.heap.alloc_object(Object::new(class, proto));
    interp.heap.bytes = interp.heap.bytes.saturating_add(BOUND_ARG_BYTES * bound_args.len() + string_bytes(name_len));
    interp.define(f, key("length"), Prop::Data { value: Value::Number(length), flags: CONFIGURABLE })?;
    interp.define(f, key("name"), Prop::Data { value: Value::String(Str::from_units(units)), flags: CONFIGURABLE })?;
    let thrower = Some(interp.intrinsics.throw_type_error);
    for name in ["caller", "arguments"] {
        interp.define(f, key(name), Prop::Accessor { get: thrower, set: thrower, flags: 0 })?;
    }
    Ok(Value::Object(f))
}

/// The global `eval` called indirectly (section 15.1.2.1.1): global code in the global
/// environment.
fn eval(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let x = arg(args, 0);
    let Value::String(s) = &x else { return Ok(x) };
    interp.check_source_units(s.len()).map_err(|e| interp.compile_error_to_abrupt(e))?;
    interp.prepare_source(s.len())?;
    let units = s.flat();
    interp.observe_code(&units);
    let code = interp.compile_source(&units, false, CodeKind::Eval).map_err(|e| interp.compile_error_to_abrupt(e))?;
    interp.run_global(code, true)
}

// ---- errors ----

fn make_error(interp: &mut Interp, t: ErrorType, args: &[Value]) -> JsResult<Value> {
    let message = arg(args, 0);
    let text = if matches!(message, Value::Undefined) { None } else { Some(interp.to_str(&message)?) };
    let o = interp.error_object(t, "");
    if let Some(text) = text {
        interp.define(o, key("message"), Prop::Data { value: Value::String(text), flags: HIDDEN })?;
    }
    Ok(Value::Object(o))
}

fn error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Error, args)
}

fn eval_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Eval, args)
}

fn range_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Range, args)
}

fn reference_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Reference, args)
}

fn syntax_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Syntax, args)
}

fn type_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Type, args)
}

fn uri_error_ctor(interp: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    make_error(interp, ErrorType::Uri, args)
}

/// `Error.prototype.toString` (section 15.11.4.4).
fn error_to_string(interp: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let Value::Object(o) = this else { return Err(interp.type_error("Error.prototype.toString was called on a value that is not an object")) };
    let name = interp.get_from(o, &key("name"), &this)?;
    let name = if matches!(name, Value::Undefined) { Str::from("Error") } else { interp.to_str(&name)? };
    let message = interp.get_from(o, &key("message"), &this)?;
    let message = if matches!(message, Value::Undefined) { Str::from("") } else { interp.to_str(&message)? };
    if name.len() == 0 {
        return Ok(Value::String(message));
    }
    if message.len() == 0 {
        return Ok(Value::String(name));
    }
    let sep = Str::from(": ");
    let head = interp.concat(&name, &sep)?;
    interp.concat(&head, &message).map(Value::String)
}
