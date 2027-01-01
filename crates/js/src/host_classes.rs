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
//! read of an ancestor or descendant of the held object's class with the same handle gives the
//! object the script holds, now of the class that read names. A read of a class on another branch
//! gives a new object, and the held object keeps its class.
//!
//! Every member function gets the object it is called on (`this`) as its first argument, or
//! `undefined` when `this` is not an object of a host class, followed by the call's arguments; a
//! setter gets `this` and the value assigned. A class with an indexer answers `object[i]` for each
//! array index `i` with it, called with `this` and the index as a number. Other names are looked up
//! as usual, and a name that the object and its prototypes lack goes to the indexer as a string (as
//! a number when it is the text of one, such as `-1`), so the indexer may throw for a name nothing
//! has. Names the engine looks up itself, `toJSON` in `JSON.stringify` and `then` in resolving a
//! promise, do not go to the indexer. Assigning to such a name reads it with the indexer first, so
//! the assignment throws what the read throws; otherwise the value is not kept. `k in object` calls
//! the indexer with `true` as a third argument, and is true when it gives a value other than
//! `undefined`. The `Array.prototype` methods that skip missing elements, such as `forEach` and
//! `map`, read each index of such an object with that one call and take its answer as the element,
//! so an indexer called with `true` for an array index gives the element itself, or `undefined` when
//! there is none.
//!
//! `hasOwnProperty` and `propertyIsEnumerable` are true on an object of a host class for each
//! member of its class and of the classes it descends from, apart from the members that are not
//! available yet ([`HostMember::Unavailable`]). A member a class declares, available or not, hides
//! the member of that name in the classes it descends from. `for`-`in` lists the properties among those members,
//! and not the methods. `Object.keys`, `Object.getOwnPropertyNames` and
//! `Object.getOwnPropertyDescriptor` do not report the members.
//!
//! A script's `reflect` ([`crate::reflect`]) describes an object of a host class, and the class's
//! constructor, from the members installed here and their [`HostClass::info`], so what a script is
//! told always matches what the class has. A class that names a member twice, or describes a member
//! it does not have, is refused.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::heap::{CONFIGURABLE, Class, ENUMERABLE, Func, Key, ObjId, Object, Prop, key};
use crate::host::ArgRead;
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::symbol::PropKey;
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
    /// A property the class lists that is not available yet: the function answers both a read and
    /// an assignment, with an error. It is not reported as the object's own, and `for`-`in` skips it.
    Unavailable(HostFunction),
}

/// What a script's `reflect` tells of a member of a host class ([`HostClass::info`]). The member's
/// name and whether it is read-only, read-write or a method come from the [`HostMember`] itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemberInfo {
    /// The type of the member's value, or of a method's result: `boolean`, `number`, `string`, a
    /// class name, `*` for any type, `null` or `undefined`. Empty reads as `unknown`.
    pub data_type: String,
    pub description: Option<String>,
    pub help: Option<String>,
    /// The value an omitted value means.
    pub default: Option<Data>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// The value, or a method's result, is a collection.
    pub collection: bool,
    /// A method's arguments, in order.
    pub arguments: Vec<ArgInfo>,
    /// The member is installed but throws when used: `reflect` leaves it out.
    pub unavailable: bool,
}

/// What a script's `reflect` tells of an argument of a host class's method ([`MemberInfo::arguments`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArgInfo {
    pub name: String,
    /// As [`MemberInfo::data_type`].
    pub data_type: String,
    pub description: Option<String>,
    pub default: Option<Data>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// A class [`crate::Realm::define_host_classes`] adds.
#[derive(Clone)]
pub struct HostClass {
    pub name: String,
    /// A class defined before this one, or in the same call before it, whose prototype this
    /// class's prototype inherits from.
    pub parent: Option<String>,
    pub members: Vec<(String, HostMember)>,
    /// What `reflect` tells of the members, each under the name of one of `members`. A member
    /// without an entry has the type `unknown` and nothing else.
    pub info: Vec<(String, MemberInfo)>,
    /// What `object[i]` gives for an array index `i`. Called with `true` as a third argument, it
    /// gives the same element, or `undefined` when there is none. The `Array.prototype` methods that
    /// skip missing elements, such as `forEach` and `map`, make that call and use its answer as the
    /// element; reads without the third argument, such as those of `join`, are ordinary reads.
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
    /// The assigned File objects and the paths last sent to their setters.
    pub(crate) files: Vec<(Rc<str>, Value, String)>,
}

/// The estimated bytes an object of a host class holds beyond [`crate::heap::OBJECT_BYTES`] for a
/// handle of `len` numbers: the handle in its slot and the copy in the realm's index of the objects
/// scripts hold.
pub(crate) fn handle_bytes(len: usize) -> usize {
    len.saturating_mul(2 * std::mem::size_of::<f64>())
}

/// A class the realm has.
#[derive(Clone)]
pub(crate) struct Entry {
    name: Rc<str>,
    proto: ObjId,
    ctor: ObjId,
    /// Whether the class was registered with a `construct` function, so scripts can construct it.
    constructible: bool,
    index: Option<HostFunction>,
    /// The class without a parent this class descends from (itself for such a class), as an index
    /// into the realm's classes.
    family: u32,
    /// The class this class's prototype inherits from, as an index into the realm's classes.
    parent: Option<u32>,
    /// The names of the members the class declares, each with whether `hasOwnProperty` reports it:
    /// every member but the unavailable ones.
    own: Rc<HashMap<Key, bool>>,
    /// The class's own members as `reflect` lists them.
    members: Rc<[Reflected]>,
    /// The getter and setter of each File property the class declares, by `Class.member`.
    pub(crate) file_setters: Vec<(Rc<str>, HostFunction, HostFunction)>,
}

/// How a script may use a member of a host class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    ReadOnly,
    ReadWrite,
    Method,
}

/// A member of a host class as `reflect` lists it.
#[derive(Clone, Debug)]
pub(crate) struct Reflected {
    pub(crate) name: Rc<str>,
    pub(crate) access: Access,
    pub(crate) info: MemberInfo,
}

/// Whether class `a` is class `b` or descends from it, both indexes into `classes`.
fn descends(classes: &[Entry], a: u32, b: u32) -> bool {
    let mut at = Some(a);
    while let Some(c) = at {
        if c == b {
            return true;
        }
        at = classes.get(c as usize).and_then(|e| e.parent);
    }
    false
}

impl Entry {
    pub(crate) fn objects(&self) -> [ObjId; 2] {
        [self.proto, self.ctor]
    }
}

/// A family of classes ([`Entry::family`]) and the bits of a handle.
type MadeKey = (u32, Box<[u64]>);

/// The objects made for each family of classes and handle ([`Interp::host_objects`]), one for each
/// branch of the family a read named, oldest first.
pub(crate) type Made = std::collections::HashMap<MadeKey, Vec<ObjId>>;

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
    made.retain(|key, ids| {
        ids.retain(|id| is_made(heap, classes, *id, key));
        !ids.is_empty()
    });
}

/// The [`Data`] that stands for the object of host class `class` with `handle`.
pub fn host_ref(class: &str, handle: &[f64]) -> Data {
    let mut list = Vec::with_capacity(handle.len() + 1);
    list.push(Data::String(class.to_string()));
    list.extend(handle.iter().map(|n| Data::Number(*n)));
    Data::Object(vec![(HOST_REF_KEY.to_string(), Data::Array(list))])
}

/// The one key of the [`Data`] object that stands for a script's `File` in the arguments of a host
/// class's member or of an evaluator ([`file_ref_path`]). A plain object a script made that carries
/// it is refused.
pub const FILE_REF_KEY: &str = "\u{0}fileRef";

/// The path of the `File` that `d`, an argument of a host class's member or of an evaluator
/// ([`crate::HostItem::Evaluator`]), stands for.
pub fn file_ref_path(d: &Data) -> Option<&str> {
    let Data::Object(items) = d else { return None };
    match items.as_slice() {
        [(k, Data::String(path))] if k == FILE_REF_KEY => Some(path),
        _ => None,
    }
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
    /// The getter and setter of File property `name` (`Class.member`) of `class` or of a class it
    /// descends from.
    pub(crate) fn file_accessors(&self, class: u32, name: &str) -> Option<(HostFunction, HostFunction)> {
        let mut at = Some(class);
        for _ in 0..=self.host_classes.len() {
            let entry = self.host_classes.get(at? as usize)?;
            if let Some((_, get, set)) = entry.file_setters.iter().find(|(n, _, _)| &**n == name) {
                return Some((get.clone(), set.clone()));
            }
            at = entry.parent;
        }
        None
    }

    /// Whether `k` is a member that `hasOwnProperty` reports on `id`: `id` is an object of a host
    /// class, and the closest of that class and the classes it descends from that declares `k`
    /// declares it as available.
    pub(crate) fn is_host_member(&self, id: ObjId, k: &[u16]) -> JsResult<bool> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(false) };
        let mut class = Some(h.class);
        while let Some(c) = class {
            let Some(e) = self.host_classes.get(c as usize) else { return Err(Abrupt::Internal("host class out of range".into())) };
            if let Some(available) = e.own.get(k) {
                return Ok(*available);
            }
            class = e.parent;
        }
        Ok(false)
    }

    /// [`Self::is_host_member`] for a property key. A Symbol names no host member.
    pub(crate) fn is_host_member_pk(&self, id: ObjId, k: &PropKey) -> JsResult<bool> {
        match k {
            PropKey::Str(name) => self.is_host_member(id, name),
            PropKey::Sym(_) => Ok(false),
        }
    }

    /// [`Self::has_property_indexed`] for a property key. A Symbol does not go to the indexer.
    pub(crate) fn has_pk_indexed(&mut self, id: ObjId, k: &PropKey) -> JsResult<bool> {
        match k {
            PropKey::Str(name) => self.has_property_indexed(id, name),
            PropKey::Sym(_) => self.has_pk(id, k),
        }
    }

    /// The [`Data`] for the object of a host class `id`, or `None` when it is not one.
    pub(crate) fn host_ref_of(&self, id: ObjId) -> JsResult<Option<Data>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        let name =
            self.host_classes.get(h.class as usize).map(|e| e.name.clone()).ok_or_else(|| Abrupt::Internal("host class out of range".into()))?;
        Ok(Some(host_ref(&name, &h.handle)))
    }

    /// The length of the class name and of the handle of the object of a host class `id`, or `None`
    /// when it is not one.
    pub(crate) fn host_ref_size(&self, id: ObjId) -> JsResult<Option<(usize, usize)>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        let name = self.host_classes.get(h.class as usize).map(|e| e.name.len()).ok_or_else(|| Abrupt::Internal("host class out of range".into()))?;
        Ok(Some((name, h.handle.len())))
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
        // The held object of `class` itself, or else the newest of an ancestor or descendant class,
        // which becomes one of `class`. An object of a class on another branch of the family keeps
        // its class, and a read of `class` with no such object gives a new object.
        let mut found = None;
        for &id in self.host_objects.get(&made).map(Vec::as_slice).unwrap_or_default() {
            if !is_made(&self.heap, &self.host_classes, id, &made) {
                continue;
            }
            let Class::Host(h) = &self.object(id)?.class else { continue };
            if h.class == class {
                found = Some(id);
                break;
            }
            if descends(&self.host_classes, h.class, class) || descends(&self.host_classes, class, h.class) {
                found = Some(id);
            }
        }
        if let Some(id) = found {
            // Its indexer and the indices its prototypes hold can change with its class, so a list
            // of the indices it has is made again ([`crate::heap::Heap::index_epoch`]).
            let o = self.object_mut(id)?;
            if let Class::Host(h) = &mut o.class
                && h.class != class
            {
                h.class = class;
                o.proto = Some(proto);
                self.heap.index_epoch = self.heap.index_epoch.wrapping_add(1);
            }
            return Ok(Value::Object(id));
        }
        let extra = handle_bytes(handle.len());
        self.reserve_heap(crate::heap::OBJECT_BYTES.saturating_add(extra))?;
        let mut o = Object::new(Class::Host(HostObj { class, handle: handle.into(), files: Vec::new() }), Some(proto));
        o.extensible = false;
        let id = self.heap.alloc_object(o);
        self.heap.bytes = self.heap.bytes.saturating_add(extra);
        if let Some(ids) = self.host_objects.get_mut(&made) {
            let (heap, classes) = (&self.heap, &self.host_classes);
            ids.retain(|&old| old != id && is_made(heap, classes, old, &made));
            ids.push(id);
        } else {
            self.host_objects.insert(made, vec![id]);
        }
        Ok(Value::Object(id))
    }

    /// Whether `id` is the constructor of a host class (its other functions are not constructors).
    pub(crate) fn is_host_constructor(&self, id: ObjId) -> bool {
        self.host_classes.iter().any(|e| e.ctor == id)
    }

    /// Whether `id` is the constructor of a host class registered with a `construct` function.
    pub(crate) fn is_constructible_host_class(&self, id: ObjId) -> bool {
        self.host_classes.iter().any(|e| e.ctor == id && e.constructible)
    }

    /// The name of the host class of `id`, when it is an object of a host class.
    pub(crate) fn host_class_name(&self, id: ObjId) -> JsResult<Option<Rc<str>>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        Ok(self.host_classes.get(h.class as usize).map(|e| e.name.clone()))
    }

    /// The name and members of the host class of `id`, an object of the class or its constructor:
    /// the members of its parents first, then its own, a member a class declares again in the place
    /// of its parent's. Members marked [`MemberInfo::unavailable`] are left out. `None` when `id` is
    /// neither.
    pub(crate) fn host_class_members(&self, id: ObjId) -> JsResult<Option<(Rc<str>, Vec<Reflected>)>> {
        let class = match &self.object(id)?.class {
            Class::Host(h) => Some(h.class as usize),
            _ => self.host_classes.iter().position(|e| e.ctor == id),
        };
        let Some(class) = class else { return Ok(None) };
        let Some(entry) = self.host_classes.get(class) else { return Err(Abrupt::Internal("host class out of range".into())) };
        let mut chain = vec![entry];
        while let Some(p) = chain.last().and_then(|e| e.parent) {
            let Some(parent) = self.host_classes.get(p as usize) else { return Err(Abrupt::Internal("host class out of range".into())) };
            chain.push(parent);
        }
        let mut out: Vec<Reflected> = Vec::new();
        for e in chain.iter().rev() {
            for m in e.members.iter() {
                match out.iter_mut().find(|r| r.name == m.name) {
                    Some(slot) => *slot = m.clone(),
                    None => out.push(m.clone()),
                }
            }
        }
        out.retain(|m| !m.info.unavailable);
        Ok(Some((entry.name.clone(), out)))
    }

    /// The indexer of the host class of `id`, when it is an object of a host class that has one.
    pub(crate) fn host_indexer(&self, id: ObjId) -> JsResult<Option<HostFunction>> {
        let Class::Host(h) = &self.object(id)?.class else { return Ok(None) };
        Ok(self.host_classes.get(h.class as usize).and_then(|e| e.index.clone()))
    }

    /// `object[k]` of an object of a host class, which its class's indexer `f` answers: `k` is an
    /// array index as a number, or a name as a string. With `probe`, for `k in object`, the indexer
    /// gets `true` as a third argument and gives the element itself, or `undefined` when there is
    /// none, not a marker.
    pub(crate) fn host_index(&mut self, f: &HostFunction, id: ObjId, k: Data, probe: bool) -> JsResult<Value> {
        self.use_fuel()?;
        if self.host_ref_size(id)?.is_none() {
            return Ok(Value::Undefined);
        }
        // The host reads File properties as the script left them, as it does for a method call. The
        // receiver may be held only here, so it stays rooted while the files sync.
        let mark = self.temp_roots.len();
        self.temp_roots.push(Value::Object(id));
        let synced = self.sync_host_files();
        self.temp_roots.truncate(mark);
        synced?;
        let args = self.read_index_args(id, k, probe)?;
        match f(args) {
            Ok(d) => self.write_hosted(d),
            Err(HostError::Wait) => Err(Abrupt::Internal("a host class's indexer waited for its result".into())),
            Err(e) => Err(self.host_error(e)?),
        }
    }

    /// The key an indexer gets for `k`: a number for an array index and for any other key that is
    /// the text of a number (`-1`, `1.5`, `NaN`), otherwise the name.
    pub(crate) fn indexer_key(k: &[u16]) -> Data {
        if let Some(i) = crate::value::array_index(k) {
            return Data::Number(f64::from(i));
        }
        let name = String::from_utf16_lossy(k);
        match name.parse::<f64>() {
            Ok(n) if crate::number_to_string(n) == name => Data::Number(n),
            _ => Data::String(name),
        }
    }

    /// [[HasProperty]] of `k` on `id`: for an object of a host class with an indexer, an array index,
    /// or a name that the object and its prototypes lack, is there when the indexer gives a value other
    /// than `undefined` for it.
    pub(crate) fn has_property_indexed(&mut self, id: ObjId, k: &Key) -> JsResult<bool> {
        // The lookup runs once, so a proxy's `has` trap is asked once.
        let found = if crate::value::array_index(k).is_some() { None } else { Some(self.has_property(id, k)?) };
        if found != Some(true)
            && let Some(f) = self.host_indexer(id)?
        {
            return Ok(!matches!(self.host_index(&f, id, Self::indexer_key(k), true)?, Value::Undefined));
        }
        match found {
            Some(found) => Ok(found),
            None => self.has_property(id, k),
        }
    }

    /// `d` as a JavaScript value, the objects of host classes in it made from their [`host_ref`].
    pub(crate) fn write_hosted(&mut self, d: Data) -> JsResult<Value> {
        let was = std::mem::replace(&mut self.write_hosted, true);
        let r = self.write_data(d, 0, false);
        self.write_hosted = was;
        r
    }
}

/// Adds `classes` and the global objects `instances`, each made from the [`host_ref`] given. Every
/// class's name, parent and members are checked before any class is added, and a failure part way
/// through removes the classes and globals this call added, so a failed call leaves the realm as it
/// was.
pub(crate) fn install(i: &mut Interp, classes: Vec<HostClass>, instances: Vec<(String, Data)>) -> JsResult<()> {
    let members = match checked_members(&i.host_classes, &classes) {
        Ok(m) => m,
        Err(message) => return Err(i.throw(ErrorType::Type, &message)),
    };
    let mark = i.temp_roots.len();
    let mut undo = Undo { classes: i.host_classes.len(), globals: Vec::new(), objects: Vec::new() };
    let r = install_checked(i, classes, members, instances, &mut undo);
    if r.is_err() {
        undo.roll_back(i);
    }
    i.temp_roots.truncate(mark);
    r
}

/// What [`install`] puts back when it fails part way.
struct Undo {
    /// How many classes the realm had before the call.
    classes: usize,
    /// Each global the call defined, with the property it replaced, in the order defined. The
    /// replaced values stay in the interpreter's temporary roots until [`install`] returns, so a
    /// collection during the call does not free them.
    globals: Vec<(Key, Option<Prop>)>,
    /// The class and prototype of each object made for a family and handle before the call. An
    /// instance of the call can give such an object one of the call's classes.
    objects: Vec<(MadeKey, ObjId, u32, Option<ObjId>)>,
}

impl Undo {
    fn define_global(&mut self, i: &mut Interp, name: &str, prop: Prop) -> JsResult<()> {
        let global = i.global;
        let k = key(name);
        let was = i.object(global)?.props.get(&k).cloned();
        match &was {
            Some(Prop::Data { value, .. }) => i.temp_roots.push(value.clone()),
            Some(Prop::Accessor { get, set, .. }) => i.temp_roots.extend(get.iter().chain(set).map(|&f| Value::Object(f))),
            None => {}
        }
        i.define(global, k.clone(), prop)?;
        self.globals.push((k, was));
        Ok(())
    }

    fn roll_back(self, i: &mut Interp) {
        let global = i.global;
        for (k, was) in self.globals.into_iter().rev() {
            let Ok(o) = i.object_mut(global) else { break };
            match was {
                Some(prop) => {
                    o.props.insert(k, prop);
                }
                None => {
                    o.props.remove(&k);
                    i.heap.bytes = i.heap.bytes.saturating_sub(crate::interp::binding_bytes(k.len()));
                }
            }
        }
        for (made, id, class, proto) in self.objects {
            if i.host_objects.get(&made).is_some_and(|ids| ids.contains(&id))
                && is_made(&i.heap, &i.host_classes, id, &made)
                && let Ok(o) = i.object_mut(id)
                && let Class::Host(h) = &mut o.class
            {
                h.class = class;
                o.proto = proto;
            }
        }
        i.host_classes.truncate(self.classes);
        forget_collected(&mut i.host_objects, &i.heap, &i.host_classes);
    }
}

/// The members of each of `classes` as `reflect` lists them ([`reflected_members`]), once every
/// class has a name that neither `existing` nor an earlier class of `classes` has, and a parent
/// that one of them has. → the error's message for the first class that does not.
fn checked_members(existing: &[Entry], classes: &[HostClass]) -> Result<Vec<Rc<[Reflected]>>, String> {
    let mut names: HashSet<&str> = existing.iter().map(|e| &*e.name).collect();
    let mut out = Vec::with_capacity(classes.len());
    for class in classes {
        if names.contains(class.name.as_str()) {
            return Err(format!("the host class {} is defined twice", class.name));
        }
        if let Some(p) = &class.parent
            && !names.contains(p.as_str())
        {
            return Err(format!("the host class {p} is not defined"));
        }
        out.push(reflected_members(class)?);
        names.insert(&class.name);
    }
    Ok(out)
}

/// [`install`] once [`checked_members`] has passed, recording in `undo` what it changes.
fn install_checked(
    i: &mut Interp,
    classes: Vec<HostClass>,
    members: Vec<Rc<[Reflected]>>,
    instances: Vec<(String, Data)>,
    undo: &mut Undo,
) -> JsResult<()> {
    for (class, members) in classes.into_iter().zip(members) {
        install_class(i, class, members, undo)?;
    }
    if !instances.is_empty() {
        for (made, ids) in &i.host_objects {
            for &id in ids {
                if is_made(&i.heap, &i.host_classes, id, made)
                    && let Ok(o) = i.object(id)
                    && let Class::Host(h) = &o.class
                {
                    undo.objects.push((made.clone(), id, h.class, o.proto));
                }
            }
        }
    }
    for (name, d) in instances {
        let v = i.write_hosted(d)?;
        undo.define_global(i, &name, Prop::Data { value: v, flags: 0 })?;
    }
    // The prototypes, constructors and members are made without a reservation of their own.
    i.reserve_heap(0)
}

/// Adds the global properties `globals`, each read with its getter and assigned with its setter as
/// a member of a host class is. Assigning one without a setter keeps its value, and throws in strict
/// mode code.
pub(crate) fn install_globals(i: &mut Interp, globals: Vec<(String, HostFunction, Option<HostFunction>)>) -> JsResult<()> {
    let global = i.global;
    for (name, get, set) in globals {
        let mark = i.temp_roots.len();
        let get = hosted_function(i, get, &name);
        i.temp_roots.push(Value::Object(get));
        let set = set.map(|f| hosted_function(i, f, &name));
        i.temp_roots.truncate(mark);
        i.define(global, key(&name), Prop::Accessor { get: Some(get), set, flags: CONFIGURABLE })?;
    }
    Ok(())
}

/// Adds `class`, which [`checked_members`] passed with `members`.
fn install_class(i: &mut Interp, class: HostClass, members: Rc<[Reflected]>, undo: &mut Undo) -> JsResult<()> {
    let own = u32::try_from(i.host_classes.len()).unwrap_or(u32::MAX);
    let (parent, family, parent_class) = match &class.parent {
        None => (i.intrinsics.object_proto, own, None),
        Some(p) => match i.host_classes.iter().enumerate().find(|(_, e)| *e.name == **p) {
            Some((n, e)) => (e.proto, e.family, u32::try_from(n).ok()),
            None => return Err(Abrupt::Internal(format!("the host class {p} was checked but is not defined"))),
        },
    };
    let proto = i.heap.alloc_object(Object::new(Class::Ordinary, Some(parent)));
    let mark = i.temp_roots.len();
    i.temp_roots.push(Value::Object(proto));
    let r = fill_class(i, proto, &class);
    i.temp_roots.truncate(mark);
    let ctor = r?;
    let own = class.members.iter().map(|(name, m)| (key(name), !matches!(m, HostMember::Unavailable(_)))).collect();
    i.host_classes.push(Entry {
        name: class.name.as_str().into(),
        proto,
        ctor,
        constructible: class.construct.is_some(),
        index: class.index,
        family,
        parent: parent_class,
        own: Rc::new(own),
        members,
        file_setters: class
            .members
            .iter()
            .filter_map(|(name, member)| {
                let HostMember::Property { get, set } = member else { return None };
                if !class.info.iter().any(|(n, info)| n == name && info.data_type == "File") {
                    return None;
                }
                Some((format!("{}.{name}", class.name).into(), get.clone(), set.clone()))
            })
            .collect(),
    });
    // The host class named `Symbol` keeps the built-in `Symbol` global. Its objects use the host prototype.
    let global = i.global;
    if class.name == "Symbol" && i.get_own_property(global, &key(&class.name))?.is_some() {
        return Ok(());
    }
    undo.define_global(i, &class.name, Prop::Data { value: Value::Object(ctor), flags: crate::heap::HIDDEN })
}

/// The members of `class` as `reflect` lists them, each with its [`HostClass::info`] entry. → the
/// error's message when a member is named twice, or an entry names no member or is given twice.
fn reflected_members(class: &HostClass) -> Result<Rc<[Reflected]>, String> {
    let mut out: Vec<Reflected> = Vec::with_capacity(class.members.len());
    for (name, member) in &class.members {
        if out.iter().any(|r| *r.name == **name) {
            return Err(format!("the host class {} names the member {name} twice", class.name));
        }
        // The prototype's `constructor` is the class's own constructor.
        if name == "constructor" {
            return Err(format!("the host class {} names a member constructor, which is the name of its constructor", class.name));
        }
        let access = match member {
            HostMember::Get(_) => Access::ReadOnly,
            HostMember::Property { .. } | HostMember::Unavailable(_) => Access::ReadWrite,
            HostMember::Method(_) => Access::Method,
        };
        let unavailable = matches!(member, HostMember::Unavailable(_));
        out.push(Reflected { name: name.as_str().into(), access, info: MemberInfo { unavailable, ..MemberInfo::default() } });
    }
    let mut seen: Vec<&str> = Vec::with_capacity(class.info.len());
    for (name, info) in &class.info {
        if seen.contains(&name.as_str()) {
            return Err(format!("the host class {} describes the member {name} twice", class.name));
        }
        seen.push(name);
        let Some(slot) = out.iter_mut().find(|r| *r.name == **name) else {
            return Err(format!("the host class {} describes {name}, which is not one of its members", class.name));
        };
        let unavailable = slot.info.unavailable || info.unavailable;
        slot.info = MemberInfo { unavailable, ..info.clone() };
    }
    Ok(out.into())
}

/// Puts the members of `class` on `proto` and makes its constructor. → the constructor.
fn fill_class(i: &mut Interp, proto: ObjId, class: &HostClass) -> JsResult<ObjId> {
    let path = &class.name;
    for (name, member) in &class.members {
        let full = format!("{path}.{name}");
        let prop = match member {
            HostMember::Get(f) => Prop::Accessor { get: Some(hosted_function(i, f.clone(), &full)), set: None, flags: ENUMERABLE },
            HostMember::Property { get, set } => {
                let file = class.info.iter().any(|(n, info)| n == name && info.data_type == "File");
                let get = hosted_function_read(i, get.clone(), &full, if file { ArgRead::HostedFileGet } else { ArgRead::Hosted });
                i.temp_roots.push(Value::Object(get));
                let set = hosted_function_read(i, set.clone(), &full, if file { ArgRead::HostedFileSet } else { ArgRead::Hosted });
                Prop::Accessor { get: Some(get), set: Some(set), flags: ENUMERABLE }
            }
            HostMember::Method(f) => Prop::Data { value: Value::Object(hosted_function(i, f.clone(), &full)), flags: 0 },
            HostMember::Unavailable(f) => {
                let f = hosted_function(i, f.clone(), &full);
                Prop::Accessor { get: Some(f), set: Some(f), flags: 0 }
            }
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
    hosted_function_read(i, f, name, ArgRead::Hosted)
}

fn hosted_function_read(i: &mut Interp, f: HostFunction, name: &str, read: ArgRead) -> ObjId {
    let proto = i.intrinsics.function_proto;
    i.heap.alloc_object(Object::new(Class::Function(Func::Data { f, name: name.into(), read }), Some(proto)))
}
