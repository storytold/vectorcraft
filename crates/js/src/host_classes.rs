//! Classes a host defines ([`crate::Realm::define_host_classes`]): objects that stand for something
//! the host keeps, such as an open document or an object in one, with members the host's functions
//! answer.
//!
//! Each object holds the name of its class and a handle, a list of numbers the host chose, in an
//! internal slot that a script cannot read, write or copy onto another object. A host function sees
//! such an object as the [`Data`] that [`host_ref`] makes, and gives one back the same way; a plain
//! object a script made that carries [`HOST_REF_KEY`] is refused, so a script cannot make an object
//! of a host class from its own data. A class's prototype and constructor are frozen. While a
//! script holds the object for a class and handle, each read of that class and handle gives the
//! same object. Classes that descend from the same class without a parent share their objects: a
//! read of another of them with the same handle gives the object the script holds, now of the
//! class that read names.
//!
//! Every member function gets the object it is called on (`this`) as its first argument, or
//! `undefined` when `this` is not an object of a host class, followed by the call's arguments; a
//! setter gets `this` and the value assigned. A class with an indexer answers `object[i]` for each
//! array index `i` with it, called with `this` and the index, and `i in object` is true when it
//! gives a value other than `undefined`; other names are looked up as usual.

use std::rc::Rc;

use crate::heap::{Class, Func, Key, ObjId, Object, Prop, key};
use crate::host::ArgRead;
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::value::Value;
use crate::{Data, HostError, HostFunction};

/// The one key of the [`Data`] object that stands for an object of a host class ([`host_ref`]).
pub const HOST_REF_KEY: &str = "\u{0}hostRef";

/// A member of a host class's prototype.
#[derive(Clone)]
pub enum HostMember {
    /// A read-only property: the function gives its value each time it is read.
    Get(HostFunction),
    /// A property the function `get` reads and `set` assigns.
    Property { get: HostFunction, set: HostFunction },
    /// A method.
    Method(HostFunction),
}

/// A class [`crate::Realm::define_host_classes`] adds.
#[derive(Clone)]
pub struct HostClass {
    pub name: String,
    /// A class defined before this one, or in the same call before it, whose prototype this
    /// class's prototype inherits from.
    pub parent: Option<String>,
    pub members: Vec<(String, HostMember)>,
    /// What `object[i]` gives for an array index `i`.
    pub index: Option<HostFunction>,
    /// What `new Name(...)` and `Name(...)` give; without it both throw a `TypeError`.
    pub construct: Option<HostFunction>,
}

/// The internal slot of an object of a host class: its class, as an index into the realm's
/// classes, and its handle.
#[derive(Clone, Debug)]
pub(crate) struct HostObj {
    pub(crate) class: u32,
    pub(crate) handle: Rc<[f64]>,
}

/// A class the realm has.
#[derive(Clone)]
pub(crate) struct Entry {
    name: Rc<str>,
    proto: ObjId,
    ctor: ObjId,
    index: Option<HostFunction>,
    /// The class without a parent this class descends from (itself for such a class), as an index
    /// into the realm's classes.
    family: u32,
}

impl Entry {
    pub(crate) fn objects(&self) -> [ObjId; 2] {
        [self.proto, self.ctor]
    }
}

/// A family of classes ([`Entry::family`]) and the bits of a handle.
type MadeKey = (u32, Box<[u64]>);

/// The object made for each family of classes and handle ([`Interp::host_objects`]).
pub(crate) type Made = std::collections::HashMap<MadeKey, ObjId>;

/// Whether `id` is still the object made for `key`, and not a freed cell or another object that
/// was given its cell.
fn is_made(heap: &crate::heap::Heap, classes: &[Entry], id: ObjId, key: &MadeKey) -> bool {
    heap.object(id).is_some_and(|o| match &o.class {
        Class::Host(h) => {
            classes.get(h.class as usize).is_some_and(|e| e.family == key.0) && h.handle.iter().map(|n| n.to_bits()).eq(key.1.iter().copied())
        }
        _ => false,
    })
}

/// Drops the entries of `made` whose objects the last collection freed.
pub(crate) fn forget_collected(made: &mut Made, heap: &crate::heap::Heap, classes: &[Entry]) {
    made.retain(|key, id| is_made(heap, classes, *id, key));
}

/// The [`Data`] that stands for the object of host class `class` with `handle`.
pub fn host_ref(class: &str, handle: &[f64]) -> Data {
    let mut list = Vec::with_capacity(handle.len() + 1);
    list.push(Data::String(class.to_string()));
    list.extend(handle.iter().map(|n| Data::Number(*n)));
    Data::Object(vec![(HOST_REF_KEY.to_string(), Data::Array(list))])
}

/// The class and handle of the object `d` stands for, when it is one [`host_ref`] made.
pub fn host_ref_parts(d: &Data) -> Option<(&str, Vec<f64>)> {
    let Data::Object(items) = d else { return None };
    let [(k, Data::Array(list))] = items.as_slice() else { return None };
    if k != HOST_REF_KEY {
        return None;
    }
    let (Data::String(class), rest) = list.split_first()? else { return None };
    let handle = rest.iter().map(|d| if let Data::Number(n) = d { Some(*n) } else { None }).collect::<Option<Vec<f64>>>()?;
    Some((class.as_str(), handle))
}

impl Interp {
    /// The [`Data`] for the object of a host class `id`, or `None` when it is not one.
    pub(crate) fn host_ref_of(&self, id: ObjId) -> JsResult<Option<Data>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        let name =
            self.host_classes.get(h.class as usize).map(|e| e.name.clone()).ok_or_else(|| Abrupt::Internal("host class out of range".into()))?;
        Ok(Some(host_ref(&name, &h.handle)))
    }

    /// The length in UTF-16 units of the name of host class `class`, or 0 when there is no such
    /// class.
    pub(crate) fn host_class_name_len(&self, class: u32) -> usize {
        self.host_classes.get(class as usize).map_or(0, |e| e.name.encode_utf16().count())
    }

    /// The object of a host class that `d`, which a host function gave, stands for.
    pub(crate) fn write_host_ref(&mut self, d: &Data) -> JsResult<Value> {
        let Some((name, handle)) = host_ref_parts(d) else {
            return Err(self.throw(ErrorType::Type, "a host value names an object of a host class wrongly"));
        };
        let Some((class, entry)) = self.host_classes.iter().enumerate().find(|(_, e)| &*e.name == name) else {
            return Err(self.throw(ErrorType::Type, &format!("a host value names the unknown class {name}")));
        };
        let (proto, family) = (entry.proto, entry.family);
        let class = u32::try_from(class).unwrap_or(u32::MAX);
        let made = (family, handle.iter().map(|n| n.to_bits()).collect::<Box<[u64]>>());
        if let Some(&id) = self.host_objects.get(&made)
            && is_made(&self.heap, &self.host_classes, id, &made)
        {
            // An object of another class of the family becomes one of `class`.
            let o = self.object_mut(id)?;
            if let Class::Host(h) = &mut o.class
                && h.class != class
            {
                h.class = class;
                o.proto = Some(proto);
            }
            return Ok(Value::Object(id));
        }
        let parts = crate::heap::HOST_PART_BYTES.saturating_mul(handle.len());
        self.reserve_heap(crate::heap::OBJECT_BYTES.saturating_add(parts))?;
        let mut o = Object::new(Class::Host(HostObj { class, handle: handle.into() }), Some(proto));
        o.extensible = false;
        let id = self.heap.alloc_object(o);
        self.heap.bytes = self.heap.bytes.saturating_add(parts);
        self.host_objects.insert(made, id);
        Ok(Value::Object(id))
    }

    /// Whether `id` is the constructor of a host class (its other functions are not constructors).
    pub(crate) fn is_host_constructor(&self, id: ObjId) -> bool {
        self.host_classes.iter().any(|e| e.ctor == id)
    }

    /// The indexer of the host class of `id`, when it is an object of a host class that has one.
    pub(crate) fn host_indexer(&self, id: ObjId) -> JsResult<Option<HostFunction>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        Ok(self.host_classes.get(h.class as usize).and_then(|e| e.index.clone()))
    }

    /// `object[index]` of an object of a host class, which its class's indexer `f` answers.
    pub(crate) fn host_index(&mut self, f: &HostFunction, id: ObjId, index: u32) -> JsResult<Value> {
        let d = self.host_index_data(f, id, index)?;
        self.write_hosted(d)
    }

    /// The indexer's answer for `index` as it gave it, before any object is made of it.
    fn host_index_data(&mut self, f: &HostFunction, id: ObjId, index: u32) -> JsResult<Data> {
        self.use_fuel()?;
        let Some(this) = self.host_ref_of(id)? else { return Ok(Data::Undefined) };
        match f(vec![this, Data::Number(f64::from(index))]) {
            Ok(d) => Ok(d),
            Err(HostError::Wait) => Err(Abrupt::Internal("a host class's indexer waited for its result".into())),
            Err(e) => Err(self.host_error(e)?),
        }
    }

    /// [[HasProperty]] of `k` on `id`: for an array index of an object of a host class with an
    /// indexer, whether the indexer gives a value other than `undefined` for it.
    pub(crate) fn has_property_indexed(&mut self, id: ObjId, k: &[u16]) -> JsResult<bool> {
        if let Some(i) = crate::value::array_index(k)
            && let Some(f) = self.host_indexer(id)?
        {
            // Only whether the answer is `undefined` counts, so no object is made of it.
            return Ok(!matches!(self.host_index_data(&f, id, i)?, Data::Undefined));
        }
        self.has_property(id, k)
    }

    /// `d` as a JavaScript value, the objects of host classes in it made from their [`host_ref`].
    pub(crate) fn write_hosted(&mut self, d: Data) -> JsResult<Value> {
        // References and limits are checked before any objects are made.
        let mut pending = vec![(&d, 0)];
        while let Some((item, depth)) = pending.pop() {
            self.check_write_depth(depth)?;
            match item {
                Data::Object(items) if matches!(items.as_slice(), [(k, _)] if k == HOST_REF_KEY) => {
                    let Some((name, _)) = host_ref_parts(item) else {
                        return Err(self.throw(ErrorType::Type, "a host value names an object of a host class wrongly"));
                    };
                    if !self.host_classes.iter().any(|e| &*e.name == name) {
                        return Err(self.throw(ErrorType::Type, &format!("a host value names the unknown class {name}")));
                    }
                }
                Data::Object(items) => {
                    self.check_write_entries(items.len())?;
                    pending.extend(items.iter().rev().map(|(_, v)| (v, depth + 1)));
                }
                Data::Array(list) => {
                    self.check_write_entries(list.len())?;
                    pending.extend(list.iter().rev().map(|v| (v, depth + 1)));
                }
                _ => {}
            }
        }
        let was = std::mem::replace(&mut self.write_hosted, true);
        let r = self.write_data(d, 0, false);
        self.write_hosted = was;
        r
    }
}

/// Adds `classes` and the global objects `instances`, each made from the [`host_ref`] given. The
/// whole batch is checked and its heap reserved first; when a later step fails, the classes it
/// added are taken out again, each global it wrote gets its earlier property back in its place,
/// and each earlier object of a host class it made one of a new class gets its class back, so a
/// corrected batch can be given next.
pub(crate) fn install(i: &mut Interp, classes: Vec<HostClass>, instances: Vec<(String, Data)>) -> JsResult<()> {
    check_batch(i, &classes, &instances)?;
    let bytes = batch_bytes(i.object(i.global)?, &classes, &instances);
    i.reserve_heap(bytes)?;
    let count = i.host_classes.len();
    let made: Vec<(ObjId, u32, Option<ObjId>)> = i
        .host_objects
        .values()
        .filter_map(|&id| match i.heap.object(id) {
            Some(Object { class: Class::Host(h), proto, .. }) => Some((id, h.class, *proto)),
            _ => None,
        })
        .collect();
    let mut globals: Vec<(Key, Option<Prop>)> = Vec::new();
    // The properties a batch replaces stay reachable until it is known whether they come back.
    let mark = i.temp_roots.len();
    let r = install_all(i, classes, instances, &mut globals);
    i.temp_roots.truncate(mark);
    if r.is_err() {
        i.host_classes.truncate(count);
        let global = i.global;
        if let Ok(o) = i.object_mut(global) {
            for (k, before) in globals.into_iter().rev() {
                match before {
                    Some(p) => {
                        if let Some(now) = o.props.get_mut(&k) {
                            *now = p;
                        } else {
                            o.props.insert(k, p);
                        }
                    }
                    None => {
                        o.props.remove(&k);
                    }
                }
            }
        }
        for (id, class, proto) in made {
            if let Ok(o) = i.object_mut(id)
                && let Class::Host(h) = &mut o.class
            {
                h.class = class;
                o.proto = proto;
            }
        }
        let heap = &i.heap;
        i.host_objects.retain(|_, id| matches!(heap.object(*id).map(|o| &o.class), Some(Class::Host(h)) if (h.class as usize) < count));
    }
    r
}

/// The global property `name` as it is before the batch writes it, its values kept reachable.
fn global_before(i: &mut Interp, name: &str) -> JsResult<(Key, Option<Prop>)> {
    let k = key(name);
    let before = i.object(i.global)?.props.get(&k).cloned();
    match &before {
        Some(Prop::Data { value, .. }) => i.temp_roots.push(value.clone()),
        Some(Prop::Accessor { get, set, .. }) => i.temp_roots.extend(get.iter().chain(set.iter()).map(|f| Value::Object(*f))),
        _ => {}
    }
    Ok((k, before))
}

fn install_all(i: &mut Interp, classes: Vec<HostClass>, instances: Vec<(String, Data)>, globals: &mut Vec<(Key, Option<Prop>)>) -> JsResult<()> {
    for class in classes {
        globals.push(global_before(i, &class.name)?);
        install_class(i, class)?;
    }
    for (name, d) in instances {
        let v = i.write_hosted(d)?;
        let mark = i.temp_roots.len();
        i.temp_roots.push(v.clone());
        // The value is made and must fit, and so must its global property when the name is new.
        let bytes = if i.object(i.global)?.props.contains(&key(&name)) { 0 } else { prop_bytes(&name) };
        let room = i.reserve_heap(bytes);
        i.temp_roots.truncate(mark);
        room?;
        globals.push(global_before(i, &name)?);
        let global = i.global;
        i.define(global, key(&name), Prop::Data { value: v, flags: 0 })?;
    }
    Ok(())
}

/// The heap bytes of a property named `name`.
fn prop_bytes(name: &str) -> usize {
    crate::heap::PROP_BYTES.saturating_add(crate::heap::string_bytes(name.encode_utf16().count()))
}

/// Throws the error the first part of a batch that cannot be added gives: a class name defined
/// before or twice in the batch, a parent defined neither before nor earlier in the batch, or an
/// instance that names a class defined neither before nor in the batch. An instance that cannot
/// fail then does not change an object of an earlier batch's family before a later one fails.
fn check_batch(i: &mut Interp, classes: &[HostClass], instances: &[(String, Data)]) -> JsResult<()> {
    let mut names: Vec<&str> = Vec::new();
    let known: Vec<String> = i.host_classes.iter().map(|e| e.name.to_string()).collect();
    for class in classes {
        if known.contains(&class.name) || names.contains(&class.name.as_str()) {
            return Err(i.throw(ErrorType::Type, &format!("the host class {} is defined twice", class.name)));
        }
        if let Some(p) = &class.parent
            && !known.contains(p)
            && !names.contains(&p.as_str())
        {
            return Err(i.throw(ErrorType::Type, &format!("the host class {p} is not defined")));
        }
        names.push(&class.name);
    }
    for (_, d) in instances {
        if let Some((class, _)) = host_ref_parts(d)
            && !known.iter().any(|k| k == class)
            && !names.contains(&class)
        {
            return Err(i.throw(ErrorType::Type, &format!("a host value names the unknown class {class}")));
        }
    }
    Ok(())
}

/// The heap bytes the classes of a batch and the global properties of its instances take: each
/// class's prototype and constructor, their properties, its member functions and its global.
fn batch_bytes(global: &Object, classes: &[HostClass], instances: &[(String, Data)]) -> usize {
    use crate::heap::{OBJECT_BYTES, PROP_BYTES, string_bytes};
    let prop = |name: &str| PROP_BYTES.saturating_add(string_bytes(name.encode_utf16().count()));
    let mut names = std::collections::HashSet::new();
    let mut global_prop = |name: &str| {
        if global.props.contains(&key(name)) || !names.insert(name.to_string()) { 0 } else { prop(name) }
    };
    let classes = classes.iter().fold(0usize, |sum, c| {
        // A prototype property key is charged once: a repeated member name, or one named
        // `constructor`, replaces the property and only its functions take more heap.
        let mut keys = std::collections::HashSet::from(["constructor"]);
        let members = c.members.iter().fold(0usize, |m, (name, member)| {
            let functions = if matches!(member, HostMember::Property { .. }) { 2 } else { 1 };
            let key = if keys.insert(name.as_str()) { prop(name) } else { 0 };
            m.saturating_add(key).saturating_add(OBJECT_BYTES.saturating_mul(functions))
        });
        sum.saturating_add(OBJECT_BYTES.saturating_mul(2))
            .saturating_add(prop("prototype"))
            .saturating_add(prop("constructor"))
            .saturating_add(global_prop(&c.name))
            .saturating_add(members)
    });
    instances.iter().fold(classes, |sum, (name, _)| sum.saturating_add(global_prop(name)))
}

fn install_class(i: &mut Interp, class: HostClass) -> JsResult<()> {
    let own = u32::try_from(i.host_classes.len()).unwrap_or(u32::MAX);
    let (parent, family) = match &class.parent {
        None => (i.intrinsics.object_proto, own),
        Some(p) => match i.host_classes.iter().find(|e| *e.name == **p) {
            Some(e) => (e.proto, e.family),
            None => return Err(i.throw(ErrorType::Type, &format!("the host class {p} is not defined"))),
        },
    };
    let proto = i.heap.alloc_object(Object::new(Class::Ordinary, Some(parent)));
    let mark = i.temp_roots.len();
    i.temp_roots.push(Value::Object(proto));
    let r = fill_class(i, proto, &class);
    i.temp_roots.truncate(mark);
    let ctor = r?;
    i.host_classes.push(Entry { name: class.name.as_str().into(), proto, ctor, index: class.index, family });
    let global = i.global;
    i.define(global, key(&class.name), Prop::Data { value: Value::Object(ctor), flags: crate::heap::HIDDEN })
}

/// Puts the members of `class` on `proto` and makes its constructor. → the constructor.
fn fill_class(i: &mut Interp, proto: ObjId, class: &HostClass) -> JsResult<ObjId> {
    let path = &class.name;
    for (name, member) in &class.members {
        let full = format!("{path}.{name}");
        let prop = match member {
            HostMember::Get(f) => Prop::Accessor { get: Some(hosted_function(i, f.clone(), &full)), set: None, flags: 0 },
            HostMember::Property { get, set } => {
                let get = hosted_function(i, get.clone(), &full);
                i.temp_roots.push(Value::Object(get));
                Prop::Accessor { get: Some(get), set: Some(hosted_function(i, set.clone(), &full)), flags: 0 }
            }
            HostMember::Method(f) => Prop::Data { value: Value::Object(hosted_function(i, f.clone(), &full)), flags: 0 },
        };
        i.define(proto, key(name), prop)?;
    }
    let construct = class.construct.clone().unwrap_or_else(|| {
        let message = format!("{path} cannot be constructed by a script");
        Rc::new(move |_| Err(HostError::Type(message.clone())))
    });
    let ctor = hosted_function(i, construct, path);
    i.define(ctor, key("prototype"), Prop::Data { value: Value::Object(proto), flags: 0 })?;
    i.define(proto, key("constructor"), Prop::Data { value: Value::Object(ctor), flags: 0 })?;
    i.object_mut(proto)?.extensible = false;
    i.object_mut(ctor)?.extensible = false;
    Ok(ctor)
}

fn hosted_function(i: &mut Interp, f: HostFunction, name: &str) -> ObjId {
    let proto = i.intrinsics.function_proto;
    i.heap.alloc_object(Object::new(Class::Function(Func::Data { f, name: name.into(), read: ArgRead::Hosted }), Some(proto)))
}
