//! `ExternalObject` and the XMP classes it loads, as the help pages
//! <https://extendscript.docsforadobe.dev/integrating-external-libraries/externalobject-object/>,
//! <https://extendscript.docsforadobe.dev/scripting-xmp/accessing-the-xmp-scripting-api/> and
//! <https://extendscript.docsforadobe.dev/scripting-xmp/xmpscript-object-reference/> describe them,
//! as built-ins ([`crate::Realm::define_external_object`]). The metadata itself is
//! [`crate::xmp`].
//!
//! `new ExternalObject("lib:AdobeXMPScript")` defines the globals `XMPMeta`, `XMPFile`, `XMPUtils`,
//! `XMPDateTime` ([`mod@date`]) and `XMPConst` and gives a handle whose `terminate()` releases it; the
//! globals and the objects made with them stay. Any other library name throws an `Error`, and no
//! native code is loaded. `ExternalObject.search(name)` is true for that name alone.
//!
//! `XMPMeta` holds its metadata in its object. Its namespace prefixes are the realm's: those a
//! packet declares are registered when it is read, and `XMPMeta.registerNamespace` adds others.
//! `getNamespacePrefix` and `registerNamespace` give a prefix with its colon. A property path is a
//! name, `prefix:name`, and either with steps after it ([`crate::xmp::path`]): `[n]` (from 1),
//! `[last()]`, `[@xml:lang="…"]`, `[?prefix:name="…"]` or `[prefix:field="…"]` for an array item,
//! `/prefix:name` for a structure field and `/?prefix:name` for a qualifier. [`nodes`] follows the
//! steps, [`iterate`] has the iterators, [`aliases`] the aliases and the other static members, and
//! [`utils`] `XMPUtils`.
//! `insertArrayItem` inserts before the last existing item when its index is `ARRAY_LAST_ITEM`.
//! `insertArrayItem` and `setArrayItem` store `null` as an empty item value.
//! Metadata edits charge fuel for size accounting.
//! `getProperty` and `setProperty` convert a value to the value type they are given ([`values`]).
//!
//! `XMPFile` reads a file through the host functions `xmpOpen` and `xmpWrite` of `File` and
//! `Folder` ([`crate::Realm::define_file_classes`]), so it reads and writes only where they may. A
//! file named `.xmp` is read whole as a packet, and any other file, or any file with
//! `OPEN_USE_PACKET_SCANNING`, is scanned for its first packet ([`crate::xmp::find_packet`]).
//! `putXMP` keeps the packet and `closeFile` writes it.
//!
//! `serialize` and `serializeToArray` take the options, the padding, the indent, the newline and the
//! base indent of a packet ([`crate::xmp::write`]). A padding of 0, the default, means the appropriate
//! amount. VectorCraft's own rules for them: that amount is [`write::DEFAULT_PADDING`] characters in a
//! writable packet, which `putXMP` of an `XMPMeta` writes too, and none in a read-only one; an
//! argument of `null` is one left out; an argument of another type or out of range throws; and an
//! exact length counts the bytes of the packet in UTF-8, as `getPacketInfo().length` gives them. The
//! reference gives no numbers for the options.
//!
//! VectorCraft's own rules: only a `.xmp` file opened with `OPEN_FOR_UPDATE` takes `putXMP`;
//! `closeFile` always replaces the file through a temporary one when the folder may hold one, and
//! with `CLOSE_UPDATE_SAFELY` it writes no other way, throwing and keeping the packet instead; an
//! `XMPFile` is open only in the file run that opened it. Closing it successfully or beginning
//! another file run with `Realm::reset_folder_current` releases its packet buffers. A flag, format or
//! option not handled yet throws an error that says so. The part of a value is read and changed when
//! the value has at most [`xmp::tree::MAX_TREE_NODES`] values and qualifiers. A change that throws
//! leaves the metadata as it was. An alias leads to a property and never to another alias.

use crate::builtins::arg;
use crate::heap::{Class, ENUMERABLE, HIDDEN, NativeKind, OBJECT_BYTES, ObjId, Object, PROP_BYTES, Prop, PropMap, key, string_bytes};
use crate::interp::{Abrupt, ErrorType, HeldBytes, Interp, JsResult};
use crate::string_builtins::push_held;
use crate::value::Value;
use crate::xmp::alias::{AliasForm, Aliases};
use crate::xmp::tree::{New, position};
use crate::xmp::write::{self, Layout, Padding};
use crate::xmp::{self, Form, Item, Meta, Registry, Step, XmpError, walk};

mod aliases;
mod date;
mod iterate;
mod nodes;
pub(crate) mod utils;
mod values;

/// The one library `ExternalObject` loads.
const LIBRARY: &str = "lib:AdobeXMPScript"; // brand-ok: the library name scripts load

const FILE_UNKNOWN: u32 = 0x2020_2020;
const FILE_TEXT: u32 = 0x7465_7874;
const FILE_XML: u32 = 0x584D_4C20;
const OPEN_FOR_READ: u32 = 0x1;
const OPEN_FOR_UPDATE: u32 = 0x2;
const OPEN_ONLY_XMP: u32 = 0x4;
const OPEN_USE_PACKET_SCANNING: u32 = 0x40;
const CLOSE_UPDATE_SAFELY: u32 = 0x1;
const SERIALIZE_OMIT_PACKET_WRAPPER: u32 = 0x10;
const SERIALIZE_READ_ONLY_PACKET: u32 = 0x20;
const SERIALIZE_USE_COMPACT_FORMAT: u32 = 0x40;
/// The reference names the option and does not support it.
const SERIALIZE_USE_PLAIN_XMP: u32 = 0x80;
const SERIALIZE_INCLUDE_THUMBNAIL_PAD: u32 = 0x100;
const SERIALIZE_EXACT_PACKET_LENGTH: u32 = 0x200;
const SERIALIZE_WRITE_ALIAS_COMMENTS: u32 = 0x400;

/// The options of `XMPMeta.serialize`.
const SERIALIZE_OPTIONS: [(&str, u32); 7] = [
    ("SERIALIZE_OMIT_PACKET_WRAPPER", SERIALIZE_OMIT_PACKET_WRAPPER),
    ("SERIALIZE_READ_ONLY_PACKET", SERIALIZE_READ_ONLY_PACKET),
    ("SERIALIZE_USE_COMPACT_FORMAT", SERIALIZE_USE_COMPACT_FORMAT),
    ("SERIALIZE_USE_PLAIN_XMP", SERIALIZE_USE_PLAIN_XMP),
    ("SERIALIZE_INCLUDE_THUMBNAIL_PAD", SERIALIZE_INCLUDE_THUMBNAIL_PAD),
    ("SERIALIZE_EXACT_PACKET_LENGTH", SERIALIZE_EXACT_PACKET_LENGTH),
    ("SERIALIZE_WRITE_ALIAS_COMMENTS", SERIALIZE_WRITE_ALIAS_COMMENTS),
];
/// The options that contradict each other: the wrapper holds the read-only mark and the padding, and
/// a set length leaves no padding to add.
const SERIALIZE_CONFLICTS: [(u32, u32); 4] = [
    (SERIALIZE_OMIT_PACKET_WRAPPER, SERIALIZE_READ_ONLY_PACKET),
    (SERIALIZE_OMIT_PACKET_WRAPPER, SERIALIZE_INCLUDE_THUMBNAIL_PAD),
    (SERIALIZE_OMIT_PACKET_WRAPPER, SERIALIZE_EXACT_PACKET_LENGTH),
    (SERIALIZE_INCLUDE_THUMBNAIL_PAD, SERIALIZE_EXACT_PACKET_LENGTH),
];

/// What a format handler does, as `XMPFile.getFormatInfo` tells it.
const HANDLERS: [(&str, u32); 13] = [
    ("HANDLER_CAN_INJECT_XMP", HANDLER_CAN_INJECT_XMP),
    ("HANDLER_CAN_EXPAND", HANDLER_CAN_EXPAND),
    ("HANDLER_CAN_REWRITE", 0x4),
    // The reference spells the name in this way.
    ("HANDLER_PPEFERS_IN_PLACE", 0x8),
    ("HANDLER_PREFERS_IN_PLACE", 0x8),
    ("HANDLER_CAN_RECONCILE", 0x10),
    ("HANDLER_ALLOWS_ONLY_XMP", HANDLER_ALLOWS_ONLY_XMP),
    ("HANDLER_RETURNS_RAW_PACKETS", HANDLER_RETURNS_RAW_PACKETS),
    ("HANDLER_RETURNS_TNAIL", 0x80),
    ("HANDLER_OWNS_FILE", 0x100),
    ("HANDLER_ALLOWS_SAFE_UPDATE", HANDLER_ALLOWS_SAFE_UPDATE),
    ("HANDLER_NEEDS_READONLY_PACKET", 0x400),
    ("HANDLER_USES_SIDECAR_XMP", 0x800),
];
const HANDLER_CAN_INJECT_XMP: u32 = 0x1;
const HANDLER_CAN_EXPAND: u32 = 0x2;
const HANDLER_ALLOWS_ONLY_XMP: u32 = 0x20;
const HANDLER_RETURNS_RAW_PACKETS: u32 = 0x40;
const HANDLER_ALLOWS_SAFE_UPDATE: u32 = 0x200;
/// A `.xmp` file is a packet, which is read and written whole.
const XML_HANDLER: u32 =
    HANDLER_CAN_INJECT_XMP | HANDLER_CAN_EXPAND | HANDLER_ALLOWS_ONLY_XMP | HANDLER_RETURNS_RAW_PACKETS | HANDLER_ALLOWS_SAFE_UPDATE;
/// Any other file is scanned for a packet, which is only read.
const SCAN_HANDLER: u32 = HANDLER_ALLOWS_ONLY_XMP | HANDLER_RETURNS_RAW_PACKETS;

const LIBRARY_SLOT: &str = "__vcLibrary";
const PATH: &str = "__vcXmpPath";
const FORMAT: &str = "__vcXmpFormat";
const FLAGS: &str = "__vcXmpFlags";
const RUN: &str = "__vcXmpRun";
const OPEN: &str = "__vcXmpOpen";
const PACKET: &str = "__vcXmpPacket";
const OFFSET: &str = "__vcXmpOffset";
const LENGTH: &str = "__vcXmpLength";
const WRITEABLE: &str = "__vcXmpWriteable";
const SIDECAR: &str = "__vcXmpSidecar";
const CHAR_FORM: &str = "__vcXmpCharForm";
const PENDING: &str = "__vcXmpPending";

/// The objects of `ExternalObject` and the XMP classes, kept by the realm, and its namespaces and
/// aliases.
#[derive(Debug)]
pub(crate) struct Classes {
    ids: Ids,
    registry: Registry,
    aliases: Aliases,
}

#[derive(Clone, Copy, Debug)]
struct Ids {
    external_proto: ObjId,
    meta: ObjId,
    meta_proto: ObjId,
    file: ObjId,
    file_proto: ObjId,
    constants: ObjId,
    property_proto: ObjId,
    iterator_proto: ObjId,
    alias_proto: ObjId,
    date: ObjId,
    date_proto: ObjId,
    utils: ObjId,
}

impl Classes {
    pub(crate) fn bytes(&self) -> usize {
        self.registry.bytes() + self.aliases.bytes()
    }

    /// The objects a collection keeps.
    pub(crate) fn objects(&self) -> [ObjId; 12] {
        let i = self.ids;
        [
            i.external_proto,
            i.meta,
            i.meta_proto,
            i.file,
            i.file_proto,
            i.constants,
            i.property_proto,
            i.iterator_proto,
            i.alias_proto,
            i.date,
            i.date_proto,
            i.utils,
        ]
    }
}

fn classes_of(i: &Interp) -> JsResult<&Classes> {
    i.xmp.as_ref().ok_or_else(|| Abrupt::Internal("ExternalObject is not installed".into()))
}

fn ids(i: &Interp) -> JsResult<Ids> {
    i.xmp.as_ref().map(|c| c.ids).ok_or_else(|| Abrupt::Internal("ExternalObject is not installed".into()))
}

fn registry(i: &mut Interp) -> JsResult<&mut Registry> {
    i.xmp.as_mut().map(|c| &mut c.registry).ok_or_else(|| Abrupt::Internal("ExternalObject is not installed".into()))
}

// ---- errors ----

fn not_yet(i: &mut Interp, what: &str) -> Abrupt {
    i.throw(ErrorType::Error, &format!("{what} is not available yet"))
}

fn not_handled(i: &mut Interp, what: &str, value: &str) -> Abrupt {
    let value = shown(value);
    i.throw(ErrorType::Range, &format!("{what}: the value {value} is not available yet"))
}

fn wrong_object(i: &mut Interp, what: &str, class: &str) -> Abrupt {
    i.type_error(&format!("{what}: the object is not an {class} object"))
}

/// The first 200 characters of `s`, the most of a script's text an error message holds.
fn shown(s: &str) -> String {
    s.chars().take(200).collect()
}

/// The exception for `e`, which `what` met with the name or path `name`.
fn xmp_error(i: &mut Interp, what: &str, e: XmpError, name: &str) -> Abrupt {
    let name = shown(name);
    match e {
        XmpError::Malformed => i.throw(ErrorType::Error, &format!("{what}: the XMP packet is not well-formed XMP")),
        XmpError::TooLarge | XmpError::Namespaces => i.throw(ErrorType::Range, &format!("{what}: the XMP data is too large")),
        XmpError::BadName => i.throw(ErrorType::Error, &format!("{what}: {name} is not a valid property name")),
        XmpError::BadText => i.throw(ErrorType::Error, &format!("{what}: the text holds a character XML does not allow")),
        XmpError::NotYet => not_handled(i, what, &name),
        XmpError::NoPrefix => i.throw(ErrorType::Error, &format!("{what}: the metadata uses a namespace that is not registered")),
        XmpError::Heap => Abrupt::Limit(crate::LimitKind::Heap),
        XmpError::Length(needed) => i.throw(ErrorType::Range, &format!("{what}: the packet takes {needed} bytes without padding")),
    }
}

fn not_array(i: &mut Interp, what: &str, name: &str) -> Abrupt {
    let name = shown(name);
    i.throw(ErrorType::Error, &format!("{what}: {name} is not an array"))
}

fn not_simple(i: &mut Interp, what: &str, name: &str) -> Abrupt {
    let name = shown(name);
    i.throw(ErrorType::Error, &format!("{what}: {name} is not a simple property"))
}

fn not_alt_text(i: &mut Interp, what: &str, name: &str) -> Abrupt {
    let name = shown(name);
    i.throw(ErrorType::Error, &format!("{what}: {name} is not a language alternative array"))
}

fn out_of_range(i: &mut Interp, what: &str, index: i64) -> Abrupt {
    i.throw(ErrorType::Range, &format!("{what}: the array index {index} is out of range"))
}

fn unregistered(i: &mut Interp, what: &str, uri: &str) -> Abrupt {
    let uri = shown(uri);
    i.throw(ErrorType::Error, &format!("{what}: the namespace {uri} is not registered"))
}

// ---- small helpers ----

/// An argument's value as text. Takes the fuel for copying it and reading it through first.
fn text(i: &mut Interp, v: &Value) -> JsResult<String> {
    let s = i.to_str(v)?;
    spend(i, s.len())?;
    Ok(s.to_rust_string())
}

/// A string argument's value as plain text, refused when it holds a character XML does not allow.
fn xml_text(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let s = text(i, v)?;
    if !xmp::is_text(&s) {
        return Err(xmp_error(i, what, XmpError::BadText, ""));
    }
    Ok(s)
}

/// A flags argument: `undefined` and `null` are 0, any other value a whole number from 0 to
/// 2^32 - 1, refused with a `RangeError` otherwise.
fn flags(i: &mut Interp, v: &Value, what: &str) -> JsResult<u32> {
    if matches!(v, Value::Undefined | Value::Null) {
        return Ok(0);
    }
    let n = i.to_number(v)?;
    if n.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&n) {
        let shown = crate::number::to_string(n);
        return Err(not_handled(i, what, &shown));
    }
    Ok(n as u32)
}

/// Refuses the bits of `value` outside `allowed`, naming the first.
fn only(i: &mut Interp, value: u32, allowed: u32, what: &str) -> JsResult<()> {
    let extra = value & !allowed;
    if extra != 0 {
        let bit = 1u32 << extra.trailing_zeros();
        return Err(not_handled(i, what, &format!("0x{bit:X}")));
    }
    Ok(())
}

/// Takes fuel for reading or writing `bytes` bytes of XMP.
fn spend(i: &mut Interp, bytes: usize) -> JsResult<()> {
    spend_work(i, bytes as u64)
}

/// [`spend`] for `bytes` that are compared and not held, which can be more than a `usize` counts.
fn spend_work(i: &mut Interp, bytes: u64) -> JsResult<()> {
    crate::regexp_vm::use_fuel_n(i, 1 + bytes / 256)
}

/// The bytes the fuel left does not pay for: [`spend_work`] of that many throws.
fn fuel_bytes(i: &Interp) -> u64 {
    i.fuel.saturating_mul(256)
}

/// Takes fuel for turning a value of `bytes` bytes into a tree or a tree into the value, which a
/// script can ask for again with each call.
fn spend_tree(i: &mut Interp, bytes: usize) -> JsResult<()> {
    spend_work(i, (bytes as u64).saturating_mul(64))
}

fn slot(i: &Interp, o: ObjId, name: &str) -> JsResult<Value> {
    if let Some(Class::XmpFile(fields)) = i.heap.object(o).map(|object| &object.class) {
        return Ok(fields.get(&key(name)).cloned().unwrap_or(Value::Undefined));
    }
    Ok(match i.ordinary_own_property(o, &key(name))? {
        Some(Prop::Data { value, .. }) => value,
        _ => Value::Undefined,
    })
}

fn set_slot(i: &mut Interp, o: ObjId, name: &str, value: Value) -> JsResult<()> {
    set_slot_with_charge(i, o, name, value, true)
}

fn set_slot_with_charge(i: &mut Interp, o: ObjId, name: &str, value: Value, charged: bool) -> JsResult<()> {
    if let Some(Class::XmpFile(fields)) = i.heap.object(o).map(|object| &object.class) {
        let name = key(name);
        let added = if fields.contains(&name) { 0 } else { PROP_BYTES + string_bytes(name.len()) };
        let strings = if charged {
            0
        } else if let Value::String(s) = &value {
            string_bytes(s.len())
        } else {
            0
        };
        return i.rooted(&[Value::Object(o), value.clone()], |i| {
            i.reserve_heap(added + strings)?;
            if let Some(Class::XmpFile(fields)) = i.heap.object_mut(o).map(|object| &mut object.class) {
                fields.insert(name, value);
                i.heap.bytes = i.heap.bytes.saturating_add(added);
            }
            Ok(())
        });
    }
    if let Value::String(s) = &value {
        i.rooted(std::slice::from_ref(&value), |i| i.reserve_heap(PROP_BYTES + string_bytes(s.len())))?;
    }
    i.define(o, key(name), Prop::Data { value, flags: 0 })
}

pub(crate) fn reset_file_state(fields: &mut PropMap<Value>) {
    if let Some(packet) = fields.get_mut(&key(PACKET)) {
        *packet = Value::Null;
    }
    if let Some(pending) = fields.get_mut(&key(PENDING)) {
        *pending = Value::Undefined;
    }
}

/// A string value, charged to the heap.
fn string(i: &mut Interp, s: &str) -> JsResult<Value> {
    let bytes = string_bytes(s.encode_utf16().count());
    i.reserve_heap(bytes)?;
    i.heap.bytes = i.heap.bytes.saturating_add(bytes);
    Ok(Value::str(s))
}

/// [`string`] of a text made for it, which counts toward the heap limit until the string is made.
fn string_of(i: &mut Interp, s: String) -> JsResult<Value> {
    let mut held = HeldBytes::new(i);
    held.add(i, s.capacity())?;
    string(i, &s)
}

/// A new ordinary object with the prototype `proto` and the read-only data properties `fields`.
fn record(i: &mut Interp, proto: Option<ObjId>, fields: Vec<(&'static str, Value)>) -> JsResult<Value> {
    i.rooted(&fields.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(), |i| {
        let keys: usize = fields.iter().map(|(name, _)| string_bytes(name.encode_utf16().count())).sum();
        i.reserve_heap(OBJECT_BYTES + PROP_BYTES * fields.len() + keys)?;
        let o = i.heap.alloc_object(Object::new(Class::Ordinary, proto.or(Some(i.intrinsics.object_proto))));
        for (name, value) in &fields {
            i.define(o, key(name), Prop::Data { value: value.clone(), flags: ENUMERABLE })?;
        }
        Ok(Value::Object(o))
    })
}

// ---- ExternalObject ----

fn external_ctor(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let name = text(i, &arg(args, 0))?;
    if name != LIBRARY {
        let name = shown(&name);
        let what = "ExternalObject";
        return Err(i.throw(ErrorType::Error, &format!("{what}: the library {name} is not available")));
    }
    let ids = ids(i)?;
    let global = i.global;
    i.reserve_heap(OBJECT_BYTES + PROP_BYTES)?;
    let o = i.heap.alloc_object(Object::new(Class::Ordinary, Some(ids.external_proto)));
    i.rooted(&[Value::Object(o)], |i| {
        let library = string(i, LIBRARY)?;
        data(i, o, LIBRARY_SLOT, library, 0)?;
        let members = [
            ("XMPMeta", ids.meta),
            ("XMPFile", ids.file),
            ("XMPUtils", ids.utils),
            ("XMPDateTime", ids.date),
            ("XMPConst", ids.constants),
        ];
        let mut added = 0;
        for (name, _) in members {
            if i.get_own_property(global, &key(name))?.is_none() {
                added += PROP_BYTES + string_bytes(name.len());
            }
        }
        i.reserve_heap(added)?;
        for (name, value) in members {
            crate::builtins::data(i, global, name, Value::Object(value), HIDDEN)?;
        }
        Ok(())
    })?;
    Ok(Value::Object(o))
}

fn external_search(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    Ok(Value::Bool(text(i, &arg(args, 0))? == LIBRARY))
}

fn external_terminate(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let handle = this.as_object().filter(|&o| matches!(slot(i, o, LIBRARY_SLOT), Ok(Value::String(_))));
    let Some(o) = handle else { return Err(wrong_object(i, "ExternalObject.terminate", "ExternalObject")) };
    set_slot(i, o, LIBRARY_SLOT, Value::Bool(false))?;
    Ok(Value::Undefined)
}

// ---- XMPMeta ----

fn is_meta(i: &Interp, v: &Value) -> Option<ObjId> {
    v.as_object().filter(|&o| matches!(i.heap.object(o).map(|ob| &ob.class), Some(Class::Xmp(_))))
}

fn this_meta(i: &mut Interp, this: &Value, what: &str) -> JsResult<ObjId> {
    match is_meta(i, this) {
        Some(o) => Ok(o),
        None => Err(wrong_object(i, what, "XMPMeta")),
    }
}

fn meta_of(i: &Interp, o: ObjId) -> JsResult<&Meta> {
    match i.heap.object(o).map(|ob| &ob.class) {
        Some(Class::Xmp(m)) => Ok(m),
        _ => Err(Abrupt::Internal("an XMPMeta lost its metadata".into())),
    }
}

/// Changes the metadata of `o` with `f`, given `grow`, the most bytes the change adds, and charges
/// the heap for what it added or frees what it took out.
fn change<T>(i: &mut Interp, o: ObjId, grow: usize, f: impl FnOnce(&mut Meta, &Registry) -> T) -> JsResult<T> {
    let accounting = meta_of(i, o)?.heap_bytes().saturating_mul(3).saturating_add(grow);
    spend(i, accounting)?;
    change_counted(i, o, grow, None, f)
}

fn change_counted<T>(i: &mut Interp, o: ObjId, grow: usize, delta: Option<(usize, usize)>, f: impl FnOnce(&mut Meta, &Registry) -> T) -> JsResult<T> {
    i.reserve_heap(grow)?;
    let Some(c) = i.xmp.as_ref() else { return Err(Abrupt::Internal("ExternalObject is not installed".into())) };
    let Some(Class::Xmp(m)) = i.heap.object_mut(o).map(|ob| &mut ob.class) else {
        return Err(Abrupt::Internal("an XMPMeta lost its metadata".into()));
    };
    let before = delta.map_or_else(|| m.heap_bytes(), |(removed, _)| removed);
    let r = f(m, &c.registry);
    let after = delta.map_or_else(|| m.heap_bytes(), |(_, added)| added);
    i.heap.bytes = if after >= before { i.heap.bytes.saturating_add(after - before) } else { i.heap.bytes.saturating_sub(before - after) };
    Ok(r)
}

/// A new `XMPMeta` holding `meta`.
fn new_meta(i: &mut Interp, meta: Meta) -> JsResult<Value> {
    let ids = ids(i)?;
    let bytes = meta.heap_bytes();
    i.reserve_heap(OBJECT_BYTES.saturating_add(bytes))?;
    let o = i.heap.alloc_object(Object::new(Class::Xmp(Box::new(meta)), Some(ids.meta_proto)));
    i.heap.bytes = i.heap.bytes.saturating_add(bytes);
    Ok(Value::Object(o))
}

/// The metadata of the packet `text`, read for `what`.
fn parse_packet(i: &mut Interp, what: &str, text: &str) -> JsResult<Meta> {
    let mut staged = registry(i)?.clone();
    let copied = staged.bytes();
    spend(i, text.len().saturating_add(2 * copied))?;
    i.collect_garbage();
    // Reading takes two copies of the namespaces.
    let room = xmp::tree::packet_room(text).saturating_add(2 * copied);
    i.reserve_heap(room)?;
    let budget = i.limits.heap_bytes.saturating_sub(i.heap.bytes).saturating_sub(room).saturating_sub(OBJECT_BYTES);
    staged.limit_work(fuel_bytes(i));
    let read = xmp::parse_within(text, &mut staged, budget);
    spend_work(i, staged.take_work())?;
    let meta = read.map_err(|e| xmp_error(i, what, e, ""))?;
    let growth = staged.bytes().saturating_sub(copied);
    i.reserve_heap(OBJECT_BYTES.saturating_add(meta.heap_bytes()).saturating_add(growth))?;
    *registry(i)? = staged;
    i.heap.bytes = i.heap.bytes.saturating_add(growth);
    Ok(meta)
}

/// The text of a packet argument: a string, or an array of the packet's bytes in UTF-8 or UTF-16.
fn packet_text(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let Value::Object(o) = *v else { return text(i, v) };
    if !matches!(i.heap.object(o).map(|ob| &ob.class), Some(Class::Array { .. })) {
        return text(i, v);
    }
    let length = i.get_from(o, &key("length"), v)?;
    let length = i.to_number(&length)?;
    let limit = 2 * xmp::MAX_BYTES;
    let Some(length) = u32::try_from(limit).ok().filter(|limit| length <= f64::from(*limit)).map(|_| length as u32) else {
        return Err(xmp_error(i, what, XmpError::TooLarge, ""));
    };
    // Reading an element can run script code while the bytes read so far are held.
    let mut held = HeldBytes::new(i);
    let mut bytes = Vec::new();
    for n in 0..length {
        i.use_fuel()?;
        match i.get_from(o, &crate::value::index_key(n), v)? {
            Value::Number(b) if b.fract() == 0.0 && (0.0..=255.0).contains(&b) => push_held(i, &mut held, &mut bytes, b as u8)?,
            _ => return Err(i.throw(ErrorType::Range, &format!("{what}: a packet's bytes are whole numbers from 0 to 255"))),
        }
    }
    spend(i, bytes.len().saturating_mul(2))?;
    i.reserve_heap(2 * bytes.len())?;
    xmp::text_of_bytes(&bytes).map_err(|e| xmp_error(i, what, e, ""))
}

fn meta_ctor(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let meta = match arg(args, 0) {
        Value::Undefined => Meta::default(),
        v => {
            let packet = packet_text(i, &v, "XMPMeta")?;
            parse_packet(i, "XMPMeta", &packet)?
        }
    };
    new_meta(i, meta)
}

/// The namespace argument `v`, refused when it is not registered.
fn namespace(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    let uri = text(i, v)?;
    if registry(i)?.prefix_of(&uri).is_none() {
        return Err(unregistered(i, what, &uri));
    }
    Ok(uri)
}

/// The namespace and path arguments at `at`, each converted once.
struct Target {
    /// The namespace and name of the property, which are those an alias leads to when an alias was
    /// given, and the steps to a part of its value.
    ns: String,
    name: String,
    steps: Vec<Step>,
    /// The namespace and path as given.
    given: String,
    path: String,
    /// The form of the alias given, whose step is the first of `steps`; `Simple` without an alias.
    form: AliasForm,
    /// The bytes of the strings, which are held while the later arguments run script code.
    held: HeldBytes,
}

/// The namespace and path arguments at `at` of a member of `o`. A property of `o` with the name of an
/// alias comes before the alias.
fn target(i: &mut Interp, o: ObjId, args: &[Value], at: usize, what: &str) -> JsResult<Target> {
    let ns = namespace(i, &arg(args, at), what)?;
    let path = text(i, &arg(args, at + 1))?;
    // A packet holds no property in the RDF or XML namespace.
    if ns == xmp::RDF || ns == xmp::XML {
        return Err(xmp_error(i, what, XmpError::BadName, &path));
    }
    spend(i, path.len())?;
    let r = xmp::path::parse_path(&path, &ns, registry(i)?);
    let (name, mut steps) = r.map_err(|e| xmp_error(i, what, e, &path))?;
    // A short path can name a long namespace in each of its steps.
    let bytes = xmp::path::steps_bytes(&steps);
    spend(i, bytes)?;
    let mut held = HeldBytes::new(i);
    held.add(i, bytes + 2 * (ns.len() + name.len()) + path.len())?;
    let mut alias = i.xmp.as_ref().and_then(|c| c.aliases.get(&ns, &name)).cloned();
    if alias.is_some() && meta_of(i, o)?.find(&ns, &name).is_some() {
        alias = None;
    }
    Ok(match alias {
        None => Target { given: ns.clone(), ns, name, steps, path, form: AliasForm::Simple, held },
        Some(alias) => {
            steps.splice(0..0, alias.form.step());
            Target { ns: alias.ns, name: alias.name, steps, given: ns, path, form: alias.form, held }
        }
    })
}

/// What the steps of a [`Target`] lead to in a value that is no [`xmp::Value::Other`].
#[derive(Clone, Copy)]
enum Direct {
    Whole,
    Item(i64),
}

/// Does `t` lead to a whole property, or to an item of an array of simple items? `None` when
/// [`nodes`] is to follow its steps.
fn direct(i: &Interp, o: ObjId, t: &Target) -> JsResult<Option<Direct>> {
    let m = meta_of(i, o)?;
    let other = m.find(&t.ns, &t.name).and_then(|at| m.props.get(at)).is_some_and(|p| matches!(p.value, xmp::Value::Other { .. }));
    Ok(match t.steps.as_slice() {
        [] => Some(Direct::Whole),
        [Step::Item(index)] if !other => Some(Direct::Item(*index)),
        _ => None,
    })
}

/// Is what `t` names a whole property that is no [`xmp::Value::Other`], or is not there?
fn is_plain(i: &Interp, o: ObjId, t: &Target) -> JsResult<bool> {
    let m = meta_of(i, o)?;
    let other = m.find(&t.ns, &t.name).and_then(|at| m.props.get(at)).is_some_and(|p| matches!(p.value, xmp::Value::Other { .. }));
    Ok(t.steps.is_empty() && !other)
}

/// An item position argument: a whole number from 1, or -1 for the last.
fn item_index(i: &mut Interp, v: &Value, what: &str) -> JsResult<i64> {
    let n = i.to_number(v)?;
    if n.fract() != 0.0 || !(n == -1.0 || (1.0..=1e15).contains(&n)) {
        return Err(out_of_range(i, what, if n.is_finite() { n as i64 } else { 0 }));
    }
    Ok(n as i64)
}

/// An `XMPProperty` for `path` in `ns`. The texts, which the caller copied, count beside the strings.
fn property(i: &mut Interp, ns: &str, path: &str, value: Option<&str>, options: u32, locale: &str) -> JsResult<Value> {
    let proto = ids(i)?.property_proto;
    let mut held = HeldBytes::new(i);
    held.add(i, ns.len() + path.len() + value.map_or(0, str::len) + locale.len())?;
    let ns = string(i, ns)?;
    let path = i.rooted(std::slice::from_ref(&ns), |i| string(i, path))?;
    let value = match value {
        Some(v) => i.rooted(&[ns.clone(), path.clone()], |i| string(i, v))?,
        None => Value::Undefined,
    };
    let locale = i.rooted(&[ns.clone(), path.clone(), value.clone()], |i| string(i, locale))?;
    let fields = vec![("namespace", ns), ("path", path), ("value", value), ("options", Value::Number(f64::from(options))), ("locale", locale)];
    record(i, Some(proto), fields)
}

fn property_to_string(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let v = match this.as_object() {
        Some(o) => slot(i, o, "value")?,
        None => Value::Undefined,
    };
    if matches!(v, Value::Undefined) { Ok(Value::str("")) } else { Ok(Value::String(i.to_str(&v)?)) }
}

fn property_parts(value: &xmp::Value, item: Option<usize>) -> Option<(Option<&str>, u32, &str)> {
    match item {
        None => Some((value.text(), value.options(), "")),
        Some(index) => match value {
            xmp::Value::Array { items, .. } => {
                items.get(index).map(|item| (Some(item.text.as_str()), item.options(), item.lang.as_deref().unwrap_or("")))
            }
            _ => None,
        },
    }
}

fn property_at(i: &mut Interp, o: ObjId, at: usize, item: Option<usize>, ns: &str, path: &str) -> JsResult<Value> {
    let scan_bytes = match (&meta_of(i, o)?.props[at].value, item) {
        (xmp::Value::Array { form: Form::Alt, items }, None) => items.len().saturating_mul(std::mem::size_of::<Item>()).saturating_mul(2),
        _ => 0,
    };
    if scan_bytes != 0 {
        spend(i, scan_bytes)?;
    }
    let bytes = {
        let Some((text, _, locale)) = property_parts(&meta_of(i, o)?.props[at].value, item) else { return Ok(Value::Undefined) };
        text.map_or(0, str::len).saturating_add(locale.len())
    };
    spend(i, bytes.saturating_mul(4))?;
    let Some((text, options, locale)) = property_parts(&meta_of(i, o)?.props[at].value, item) else { return Ok(Value::Undefined) };
    let (text, locale) = (text.map(str::to_owned), locale.to_owned());
    property(i, ns, path, text.as_deref(), options, &locale)
}

fn get_property(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.getProperty";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let value_type = values::argument(i, &arg(args, 2), what)?;
    let found = property_of(i, o, t, what)?;
    match value_type {
        Some(value_type) => values::typed(i, found, value_type, what),
        None => Ok(found),
    }
}

/// The `XMPProperty` of what `t` names, `undefined` when it is not there.
fn property_of(i: &mut Interp, o: ObjId, t: Target, what: &str) -> JsResult<Value> {
    let Some(step) = direct(i, o, &t)? else { return nodes::node_property(i, o, &t, what) };
    let Target { ns, name, given, path, .. } = t;
    let found = {
        let m = meta_of(i, o)?;
        match m.find(&ns, &name) {
            None => Ok(None),
            Some(at) => match step {
                Direct::Whole => Ok(Some((at, None))),
                Direct::Item(index) => match &m.props[at].value {
                    xmp::Value::Array { items, .. } => Ok(position(index, items.len()).map(|p| (at, Some(p)))),
                    _ => Err(()),
                },
            },
        }
    };
    let found = found.map_err(|()| not_array(i, what, &name))?;
    let Some((at, item)) = found else { return Ok(Value::Undefined) };
    let value = &meta_of(i, o)?.props[at].value;
    if matches!(value, xmp::Value::Other { .. }) && value.options() & xmp::PROP_HAS_LANG != 0 {
        return nodes::whole_property(i, o, at, &given, &path);
    }
    property_at(i, o, at, item, &given, &path)
}

fn set_property(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.setProperty";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let (options, value_type) = values::options_and_type(i, args, what)?;
    let options = flags(i, &options, what)?;
    // A value type is that of a simple value, which takes no options.
    only(i, options, if value_type.is_some() { 0 } else { nodes::NEW_VALUE }, what)?;
    let value = arg(args, 2);
    if matches!(t.steps.as_slice(), [Step::Item(_)]) && !matches!(value, Value::Undefined | Value::Null) {
        // An array item that has a value is a simple one, which takes no options.
        only(i, options, 0, what)?;
    }
    // Text that is not given is "undefined" or "null" here, and empty in the other members.
    let new = if let Some(value_type) = value_type {
        New::Text(values::value_text(i, &value, value_type, what)?)
    } else if options == 0 {
        New::Text(xml_text(i, &value, what)?)
    } else {
        nodes::new_value(i, &value, options, what)?
    };
    let v = match (direct(i, o, &t)?, new) {
        (Some(Direct::Item(index)), New::Text(v)) if t.form == AliasForm::Simple => return set_item(i, o, &t.ns, &t.name, index, v, false, what),
        (Some(Direct::Whole), New::Text(v)) if is_plain(i, o, &t)? => v,
        // An array of simple items stays as it is, however long it is.
        (Some(Direct::Whole), New::Array(_))
            if meta_of(i, o)?.props.iter().any(|p| *p.ns == *t.ns && p.name == t.name && matches!(p.value, xmp::Value::Array { .. })) =>
        {
            return Ok(Value::Undefined);
        }
        // An array or a structure is made empty; one that exists is left as it is.
        (_, new) => return nodes::put(i, o, &t, new, what),
    };
    let Target { ns, name, .. } = t;
    let simple = {
        let m = meta_of(i, o)?;
        m.find(&ns, &name).map(|at| (at, matches!(m.props[at].value, xmp::Value::Simple { .. })))
    };
    let new = xmp::Value::Simple { text: v, uri: false };
    match simple {
        Some((_, false)) => Err(not_simple(i, what, &name)),
        Some((at, true)) => {
            let grow = 96 + new.text().map_or(0, str::len);
            change(i, o, grow, |m, _| {
                if let Some(p) = m.props.get_mut(at) {
                    p.value = new;
                }
            })
        }
        None => {
            let prop = xmp::Prop { ns: ns.into(), name, value: new };
            change(i, o, prop.heap_bytes(), |m, _| m.props.push(prop))
        }
    }
    .map(|()| Value::Undefined)
}

fn delete_property(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.deleteProperty";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    delete_node(i, o, &t, what)
}

/// Deletes the property or the part of a value `t` names; one that is not there is left.
fn delete_node(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<Value> {
    match direct(i, o, t)? {
        Some(Direct::Whole) => {
            let at = meta_of(i, o)?.find(&t.ns, &t.name);
            if let Some(at) = at {
                change(i, o, 0, |m, _| m.props.remove(at))?;
            }
            Ok(Value::Undefined)
        }
        Some(Direct::Item(index)) => delete_item(i, o, &t.ns, &t.name, index, what, true),
        None => nodes::remove(i, o, t, what),
    }
}

fn does_property_exist(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.doesPropertyExist";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let Some(step) = direct(i, o, &t)? else { return nodes::exists(i, o, &t, what) };
    let m = meta_of(i, o)?;
    let exists = match (m.find(&t.ns, &t.name).map(|at| &m.props[at].value), step) {
        (None, _) => false,
        (Some(_), Direct::Whole) => true,
        (Some(xmp::Value::Array { items, .. }), Direct::Item(index)) => position(index, items.len()).is_some(),
        (Some(_), Direct::Item(_)) => false,
    };
    Ok(Value::Bool(exists))
}

/// The items of the array `name` in `ns` of `o`, `None` when it has no such property, refused when
/// the property is not an array.
fn array_items(i: &mut Interp, o: ObjId, ns: &str, name: &str, what: &str) -> JsResult<Option<(usize, Form, usize)>> {
    let found = {
        let m = meta_of(i, o)?;
        m.find(ns, name).map(|at| match &m.props[at].value {
            xmp::Value::Array { form, items } => Some((at, *form, items.len())),
            _ => None,
        })
    };
    match found {
        None => Ok(None),
        Some(Some(a)) => Ok(Some(a)),
        Some(None) => Err(not_array(i, what, name)),
    }
}

/// How many items the array `t` names has, 0 when there is none.
fn array_len(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<usize> {
    if !is_plain(i, o, t)? {
        return nodes::count(i, o, t, what);
    }
    Ok(array_items(i, o, &t.ns, &t.name, what)?.map_or(0, |(_, _, len)| len))
}

fn count_array_items(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.countArrayItems";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    Ok(Value::Number(array_len(i, o, &t, what)? as f64))
}

fn get_array_item(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.getArrayItem";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let index = item_index(i, &arg(args, 2), what)?;
    if !is_plain(i, o, &t)? {
        return nodes::item_property(i, o, &t, index, what);
    }
    let Some((at, _, len)) = array_items(i, o, &t.ns, &t.name, what)? else { return Ok(Value::Undefined) };
    let Some(p) = position(index, len) else { return Ok(Value::Undefined) };
    let path = format!("{}[{}]", t.path, p + 1);
    property_at(i, o, at, Some(p), &t.given, &path)
}

fn does_array_item_exist(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.doesArrayItemExist";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let index = item_index(i, &arg(args, 2), what)?;
    let len = array_len(i, o, &t, what)?;
    Ok(Value::Bool(position(index, len).is_some()))
}

/// The value and item options arguments of an array member.
fn new_item(i: &mut Interp, value: &Value, options: &Value, what: &str) -> JsResult<New> {
    let options = flags(i, options, what)?;
    nodes::new_value(i, value, options, what)
}

/// Where an item inserted at the position `index` (from 1; one past the last appends, and -1 is
/// before the last) goes in an array of `len` items, at the end with `None`.
fn insertion(index: Option<i64>, len: usize) -> Option<usize> {
    match index {
        None => Some(len),
        Some(-1) => len.checked_sub(1),
        Some(n) => usize::try_from(n).ok().filter(|n| (1..=len + 1).contains(n)).map(|n| n - 1),
    }
}

/// [`insert_item`] for the array `t` names and an item of any kind.
fn insert_new(i: &mut Interp, o: ObjId, t: &Target, index: Option<i64>, new: New, form: Option<Form>, what: &str) -> JsResult<Value> {
    match new {
        New::Text(value) if is_plain(i, o, t)? => insert_item(i, o, &t.ns, &t.name, index, value, form, what),
        new => nodes::insert(i, o, t, index, new, form, what).map(|()| Value::Undefined),
    }
}

/// Adds `value` to the array `name` in `ns` of `o` at the position `index` (from 1; one past the
/// last appends), making the array in `form` when it has none.
#[allow(clippy::too_many_arguments)]
fn insert_item(i: &mut Interp, o: ObjId, ns: &str, name: &str, index: Option<i64>, value: String, form: Option<Form>, what: &str) -> JsResult<Value> {
    let found = array_items(i, o, ns, name, what)?;
    let len = found.map_or(0, |(_, _, len)| len);
    let Some(p) = insertion(index, len) else { return Err(out_of_range(i, what, index.unwrap_or(-1))) };
    let grow = 48 + value.len();
    spend(i, len.saturating_sub(p).saturating_mul(std::mem::size_of::<Item>()))?;
    match found {
        Some((at, _, _)) => change_counted(i, o, grow, Some((0, grow)), |m, _| {
            if let Some(xmp::Value::Array { items, .. }) = m.props.get_mut(at).map(|pr| &mut pr.value) {
                items.insert(p.min(items.len()), Item { text: value, lang: None });
            }
        })?,
        None => {
            let Some(form) = form else { return Err(not_array(i, what, name)) };
            let prop =
                xmp::Prop { ns: ns.into(), name: name.to_string(), value: xmp::Value::Array { form, items: vec![Item { text: value, lang: None }] } };
            change(i, o, prop.heap_bytes(), |m, _| m.props.push(prop))?;
        }
    }
    Ok(Value::Undefined)
}

/// Replaces the item at `index` of the array `name` in `ns` of `o` with `value`, or appends it at
/// one past the last when `append` allows.
#[allow(clippy::too_many_arguments)]
fn set_item(i: &mut Interp, o: ObjId, ns: &str, name: &str, index: i64, value: String, append: bool, what: &str) -> JsResult<Value> {
    let Some((at, _, len)) = array_items(i, o, ns, name, what)? else { return Err(not_array(i, what, name)) };
    let p = match position(index, len) {
        Some(p) => p,
        None if append && usize::try_from(index).is_ok_and(|n| n == len + 1) => {
            return insert_item(i, o, ns, name, Some(index), value, None, what);
        }
        None => return Err(out_of_range(i, what, index)),
    };
    let grow = 48 + value.len();
    change(i, o, grow, |m, _| {
        if let Some(xmp::Value::Array { items, .. }) = m.props.get_mut(at).map(|pr| &mut pr.value)
            && let Some(item) = items.get_mut(p)
        {
            item.text = value;
        }
    })?;
    Ok(Value::Undefined)
}

/// Deletes the item at `index` of the array `name` in `ns` of `o`; a missing item or array is left
/// as it is when `quiet`.
fn delete_item(i: &mut Interp, o: ObjId, ns: &str, name: &str, index: i64, what: &str, quiet: bool) -> JsResult<Value> {
    let found = array_items(i, o, ns, name, what)?;
    let target = found.and_then(|(at, _, len)| position(index, len).map(|p| (at, p)));
    match target {
        Some((at, p)) => {
            change(i, o, 0, |m, _| {
                if let Some(xmp::Value::Array { items, .. }) = m.props.get_mut(at).map(|pr| &mut pr.value)
                    && p < items.len()
                {
                    items.remove(p);
                }
            })?;
            Ok(Value::Undefined)
        }
        None if quiet => Ok(Value::Undefined),
        None => Err(out_of_range(i, what, index)),
    }
}

fn append_array_item(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.appendArrayItem";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    // Full calls keep their argument positions. Short calls can omit `itemOptions`.
    let third = arg(args, 2);
    let positional = args.len() >= 5
        || matches!(&third, Value::Number(_) | Value::Undefined)
        || (matches!(&third, Value::Null) && matches!(arg(args, 3), Value::String(_)));
    let (options, value, array_options) = if positional { (third, arg(args, 3), arg(args, 4)) } else { (Value::Undefined, third, arg(args, 3)) };
    let options = flags(i, &options, what)?;
    let array_options = flags(i, &array_options, what)?;
    only(i, array_options, xmp::PROP_IS_ARRAY | xmp::ARRAY_IS_ORDERED | xmp::ARRAY_IS_ALTERNATIVE, what)?;
    let new = nodes::new_value(i, &value, options, what)?;
    let form = (array_options != 0).then(|| Form::from_options(array_options));
    insert_new(i, o, &t, None, new, form, what)
}

fn insert_array_item(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.insertArrayItem";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let index = item_index(i, &arg(args, 2), what)?;
    let new = new_item(i, &arg(args, 3), &arg(args, 4), what)?;
    insert_new(i, o, &t, Some(index), new, None, what)
}

fn set_array_item(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.setArrayItem";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let index = item_index(i, &arg(args, 2), what)?;
    match new_item(i, &arg(args, 3), &arg(args, 4), what)? {
        New::Text(value) if is_plain(i, o, &t)? => set_item(i, o, &t.ns, &t.name, index, value, true, what),
        new => nodes::set(i, o, &t, index, new, what).map(|()| Value::Undefined),
    }
}

fn delete_array_item(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.deleteArrayItem";
    let o = this_meta(i, &this, what)?;
    let t = target(i, o, args, 0, what)?;
    let index = item_index(i, &arg(args, 2), what)?;
    if !is_plain(i, o, &t)? {
        return nodes::delete(i, o, &t, index, what).map(|()| Value::Undefined);
    }
    delete_item(i, o, &t.ns, &t.name, index, what, false)
}

/// Does language tag `lang` match `want`, ignoring case?
fn same_lang(lang: Option<&str>, want: &str) -> bool {
    lang.is_some_and(|l| l.eq_ignore_ascii_case(want))
}

/// Is language tag `lang` the language `generic`, or one of its variants (`generic-…`), ignoring
/// case? Never for an empty `generic`.
fn generic_lang(lang: Option<&str>, generic: &str) -> bool {
    !generic.is_empty()
        && lang.is_some_and(|l| {
            l.eq_ignore_ascii_case(generic)
                || l.len() > generic.len()
                    && l.get(..generic.len()).is_some_and(|p| p.eq_ignore_ascii_case(generic))
                    && l.as_bytes().get(generic.len()) == Some(&b'-')
        })
}

/// The item of `items` for `specific`, else one whose language starts with `generic`, else the
/// `x-default` item, else the first.
fn pick_lang(items: &[Item], generic: &str, specific: &str) -> Option<usize> {
    items
        .iter()
        .position(|i| same_lang(i.lang.as_deref(), specific))
        .or_else(|| items.iter().position(|i| generic_lang(i.lang.as_deref(), generic)))
        .or_else(|| items.iter().position(|i| same_lang(i.lang.as_deref(), "x-default")))
        .or_else(|| (!items.is_empty()).then_some(0))
}

/// A language argument: `null` and `undefined` are empty.
fn lang(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    if matches!(v, Value::Null | Value::Undefined) { Ok(String::new()) } else { xml_text(i, v, what) }
}

/// Is the property at `at` of `o` a language alternative: an `rdf:Alt` whose items, if it has any,
/// all have a language? An item with `xml:lang=""` has none.
fn is_alt_text(i: &Interp, o: ObjId, at: usize) -> JsResult<bool> {
    Ok(match meta_of(i, o)?.props.get(at).map(|p| &p.value) {
        Some(xmp::Value::Array { form: Form::Alt, items }) => items.iter().all(Item::has_lang),
        _ => false,
    })
}

/// The namespace and array name arguments of a language alternative. An alias for its `x-default`
/// item names the array.
fn alt_target(i: &mut Interp, o: ObjId, args: &[Value], what: &str) -> JsResult<Target> {
    let mut t = target(i, o, args, 0, what)?;
    if t.form == AliasForm::Default && t.steps.len() == 1 {
        t.steps.clear();
        t.form = AliasForm::Simple;
    }
    Ok(t)
}

fn get_localized_text(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.getLocalizedText";
    let o = this_meta(i, &this, what)?;
    let mut t = alt_target(i, o, args, what)?;
    let generic = lang(i, &arg(args, 2), what)?;
    t.held.add(i, generic.len())?;
    let specific = lang(i, &arg(args, 3), what)?;
    if !is_plain(i, o, &t)? {
        return nodes::alt_text(i, o, &t, (&generic, &specific), what);
    }
    let Target { ns, name, .. } = t;
    let Some((at, _, len)) = array_items(i, o, &ns, &name, what)? else { return Ok(Value::Undefined) };
    spend(i, len.saturating_mul(std::mem::size_of::<Item>()).saturating_mul(6))?;
    let language_bytes = match &meta_of(i, o)?.props[at].value {
        xmp::Value::Array { items, .. } => items.iter().fold(0usize, |bytes, item| bytes.saturating_add(item.lang.as_ref().map_or(0, String::len))),
        _ => 0,
    };
    spend(i, language_bytes.saturating_mul(3))?;
    if !is_alt_text(i, o, at)? {
        return Err(not_alt_text(i, what, &name));
    }
    let found = match &meta_of(i, o)?.props[at].value {
        xmp::Value::Array { items, .. } => pick_lang(items, &generic, &specific),
        _ => None,
    };
    match found {
        Some(item) => property_at(i, o, at, Some(item), "", ""),
        None => Ok(Value::Undefined),
    }
}

fn set_localized_text(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.setLocalizedText";
    let o = this_meta(i, &this, what)?;
    let mut t = alt_target(i, o, args, what)?;
    let generic = lang(i, &arg(args, 2), what)?;
    t.held.add(i, generic.len())?;
    let specific = lang(i, &arg(args, 3), what)?;
    t.held.add(i, specific.len())?;
    if specific.is_empty() || specific.contains(char::is_whitespace) {
        return Err(not_handled(i, what, &specific));
    }
    let value = xml_text(i, &arg(args, 4), what)?;
    if !is_plain(i, o, &t)? {
        return nodes::set_alt_text(i, o, &t, (&generic, &specific), value, what).map(|()| Value::Undefined);
    }
    let Target { ns, name, .. } = t;
    let found = array_items(i, o, &ns, &name, what)?;
    // A new array is added in the same change that sets its item, so a refused change adds nothing.
    let (at, new) = match found {
        Some((at, _, _)) if !is_alt_text(i, o, at)? => return Err(not_alt_text(i, what, &name)),
        Some((at, _, _)) => (Some(at), None),
        None => (None, Some(xmp::Prop { ns: ns.into(), name, value: xmp::Value::Array { form: Form::Alt, items: Vec::new() } })),
    };
    // An item and the `x-default` item change, or every item with the text of the `x-default` one.
    let changed = match at.and_then(|at| meta_of(i, o).ok()?.props.get(at)).map(|p| &p.value) {
        Some(xmp::Value::Array { items, .. }) if specific.eq_ignore_ascii_case("x-default") => {
            let old = items.iter().find(|i| same_lang(i.lang.as_deref(), "x-default")).map(|i| &i.text);
            items.iter().filter(|i| Some(&i.text) == old).count().max(2)
        }
        _ => 2,
    };
    let grow = changed.saturating_mul(64 + value.len() + specific.len()).saturating_add(new.as_ref().map_or(0, xmp::Prop::heap_bytes));
    change(i, o, grow, |m, _| {
        let at = match new {
            Some(prop) => {
                m.props.push(prop);
                m.props.len() - 1
            }
            None => at.unwrap_or(usize::MAX),
        };
        let Some(xmp::Value::Array { items, .. }) = m.props.get_mut(at).map(|p| &mut p.value) else { return };
        set_lang(items, &generic, &specific, value);
    })?;
    Ok(Value::Undefined)
}

#[cfg(test)]
thread_local! {
    /// Tests: the items [`set_lang`] has copied a text of the `x-default` item into.
    pub(crate) static TEXT_COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Sets the item of `items` in `specific` to `value`, or, when there is none, the one item in the
/// language `generic` or a variant of it. VectorCraft's own rule: the `x-default` item is first; it
/// is added with the value when there is none, and follows a change to an item that had the same
/// text; a change to the `x-default` item also changes the items that had its text.
fn set_lang(items: &mut Vec<Item>, generic: &str, specific: &str, value: String) {
    // An `x-default` item a packet gave later moves to the front; the others keep their order.
    if let Some(d) = items.iter().position(|i| same_lang(i.lang.as_deref(), "x-default"))
        && d > 0
    {
        let item = items.remove(d);
        items.insert(0, item);
    }
    let default = items.iter().position(|i| same_lang(i.lang.as_deref(), "x-default"));
    if specific.eq_ignore_ascii_case("x-default") {
        match default.and_then(|d| items.get(d)).map(|i| i.text.clone()) {
            Some(old) => {
                for item in items.iter_mut().filter(|i| i.text == old) {
                    #[cfg(test)]
                    TEXT_COPIES.with(|c| c.set(c.get() + 1));
                    item.text.clone_from(&value);
                }
            }
            None => items.insert(0, Item { text: value, lang: Some("x-default".into()) }),
        }
        return;
    }
    let old = items.iter().position(|i| same_lang(i.lang.as_deref(), specific)).or_else(|| {
        let mut generic_items =
            items.iter().enumerate().filter(|(_, i)| !same_lang(i.lang.as_deref(), "x-default") && generic_lang(i.lang.as_deref(), generic));
        match (generic_items.next(), generic_items.next()) {
            (Some((at, _)), None) => Some(at),
            _ => None,
        }
    });
    let follows = match (old, default) {
        (Some(o), Some(d)) => items.get(o).map(|i| &i.text) == items.get(d).map(|i| &i.text),
        (None, Some(_)) => false,
        (_, None) => true,
    };
    match old {
        Some(o) => {
            if let Some(item) = items.get_mut(o) {
                item.text.clone_from(&value);
            }
        }
        None => items.push(Item { text: value.clone(), lang: Some(specific.to_string()) }),
    }
    match default {
        Some(d) if follows => {
            if let Some(item) = items.get_mut(d) {
                item.text = value;
            }
        }
        None => items.insert(0, Item { text: value, lang: Some("x-default".into()) }),
        Some(_) => {}
    }
}

/// The packet `o` serializes to in `layout`.
fn serialized(i: &mut Interp, o: ObjId, layout: &Layout, what: &str) -> JsResult<String> {
    let values = {
        let Some(classes) = i.xmp.as_ref() else { return Err(Abrupt::Internal("ExternalObject is not installed".into())) };
        let meta = meta_of(i, o)?;
        let prefixes = meta
            .props
            .iter()
            .filter(|property| !matches!(property.value, xmp::Value::Other { .. }))
            .fold(0usize, |bytes, property| bytes.saturating_add(classes.registry.prefix_of(&property.ns).map_or(0, str::len)));
        meta.heap_bytes().saturating_mul(6).saturating_add(prefixes.saturating_mul(3))
    };
    // Counting the bytes of the layout goes through the kept values, which this pays for.
    spend(i, values)?;
    let added = {
        let Some(classes) = i.xmp.as_ref() else { return Err(Abrupt::Internal("ExternalObject is not installed".into())) };
        layout.bytes(meta_of(i, o)?, &classes.aliases)
    };
    spend(i, added)?;
    let work = values.saturating_add(added);
    // A packet being added to can have room for twice its bytes.
    i.reserve_heap(work.min(xmp::MAX_BYTES).saturating_mul(2).saturating_add(work.min(write::PARENTS_BYTES)))?;
    let r = {
        let Some(c) = i.xmp.as_ref() else { return Err(Abrupt::Internal("ExternalObject is not installed".into())) };
        write::write(meta_of(i, o)?, &c.registry, &c.aliases, layout)
    };
    r.map_err(|e| xmp_error(i, what, e, ""))
}

/// The number argument `v` called `name`: `undefined` and `null` are 0, any other value a whole
/// number from 0 to `most`.
fn count(i: &mut Interp, v: &Value, most: usize, what: &str, name: &str) -> JsResult<usize> {
    match v {
        Value::Undefined | Value::Null => Ok(0),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=most as f64).contains(n) => Ok(*n as usize),
        Value::Number(_) => Err(i.throw(ErrorType::Range, &format!("{what}: {name} is a whole number from 0 to {most}"))),
        _ => Err(i.type_error(&format!("{what}: {name} is not a number"))),
    }
}

/// The string argument `v` called `name`, an indent or a newline: `None` for `undefined` and `null`.
/// Any character but XML whitespace would be text beside the properties.
fn spacing(i: &mut Interp, v: &Value, what: &str, name: &str) -> JsResult<Option<String>> {
    let s = match v {
        Value::Undefined | Value::Null => return Ok(None),
        Value::String(s) => s,
        _ => return Err(i.type_error(&format!("{what}: {name} is not a string"))),
    };
    if s.len() <= write::MAX_SPACING {
        let s = s.to_rust_string();
        if s.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')) {
            return Ok(Some(s));
        }
    }
    let message = format!("{what}: {name} holds at most {} spaces, tabs, carriage returns and line feeds", write::MAX_SPACING);
    Err(i.throw(ErrorType::Range, &message))
}

/// The layout the arguments of `serialize` or `serializeToArray` ask for.
fn layout_of(i: &mut Interp, args: &[Value], what: &str) -> JsResult<Layout> {
    let options = arg(args, 0);
    if !matches!(options, Value::Undefined | Value::Null | Value::Number(_)) {
        return Err(i.type_error(&format!("{what}: options is not a number")));
    }
    let options = flags(i, &options, what)?;
    let known = SERIALIZE_OPTIONS.iter().fold(0, |all, (_, n)| all | n);
    only(i, options, known & !SERIALIZE_USE_PLAIN_XMP, what)?;
    for (a, b) in SERIALIZE_CONFLICTS {
        if options & a != 0 && options & b != 0 {
            let name = |bit| SERIALIZE_OPTIONS.iter().find(|(_, n)| *n == bit).map_or("", |(name, _)| *name);
            return Err(i.throw(ErrorType::Error, &format!("{what}: {} and {} cannot be combined", name(a), name(b))));
        }
    }
    let has = |bit| options & bit != 0;
    let padding = count(i, &arg(args, 1), xmp::MAX_BYTES, what, "padding")?;
    if has(SERIALIZE_OMIT_PACKET_WRAPPER) && padding != 0 {
        return Err(i.throw(ErrorType::Error, &format!("{what}: padding needs a packet wrapper")));
    }
    let indent = spacing(i, &arg(args, 2), what, "indent")?;
    let newline = spacing(i, &arg(args, 3), what, "newline")?;
    let base_indent = count(i, &arg(args, 4), write::MAX_BASE_INDENT, what, "baseIndent")?;
    let default = Layout::default();
    Ok(Layout {
        wrapper: !has(SERIALIZE_OMIT_PACKET_WRAPPER),
        read_only: has(SERIALIZE_READ_ONLY_PACKET),
        compact: has(SERIALIZE_USE_COMPACT_FORMAT),
        thumbnail_pad: has(SERIALIZE_INCLUDE_THUMBNAIL_PAD),
        alias_comments: has(SERIALIZE_WRITE_ALIAS_COMMENTS),
        padding: match padding {
            n if has(SERIALIZE_EXACT_PACKET_LENGTH) => Padding::Fill(n),
            0 => Padding::Default,
            n => Padding::Add(n),
        },
        indent: indent.unwrap_or(default.indent),
        newline: newline.unwrap_or(default.newline),
        base_indent,
    })
}

/// The packet the arguments of `serialize` or `serializeToArray` ask for.
fn packet_of(i: &mut Interp, this: &Value, args: &[Value], what: &str) -> JsResult<String> {
    let o = this_meta(i, this, what)?;
    let layout = layout_of(i, args, what)?;
    serialized(i, o, &layout, what)
}

fn serialize(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let s = packet_of(i, &this, args, "XMPMeta.serialize")?;
    string_of(i, s)
}

/// `XMPMeta.serializeToArray`: the packet's bytes in UTF-8, one number each.
fn serialize_to_array(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let s = packet_of(i, &this, args, "XMPMeta.serializeToArray")?;
    // The packet is held while the array is made.
    let mut held = HeldBytes::new(i);
    held.add(i, s.capacity())?;
    i.reserve_heap(OBJECT_BYTES.saturating_add(s.len().saturating_mul(PROP_BYTES)))?;
    i.rooted(&[], |i| {
        let array = crate::string_builtins::new_array(i);
        for (n, byte) in s.bytes().enumerate() {
            crate::string_builtins::set_element(i, array, n, Value::Number(f64::from(byte)))?;
        }
        Ok(Value::Object(array))
    })
}

/// `XMPMeta.dumpObject`: the metadata as RDF, without a packet wrapper.
fn dump_object(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.dumpObject";
    let o = this_meta(i, &this, what)?;
    let s = serialized(i, o, &Layout { wrapper: false, ..Layout::default() }, what)?;
    string_of(i, s)
}

fn register_namespace(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.registerNamespace";
    let uri = text(i, &arg(args, 0))?;
    // Converting the prefix can run script code while the namespace is held.
    let mut held = HeldBytes::new(i);
    held.add(i, uri.len())?;
    let suggested = text(i, &arg(args, 1))?;
    let found = registry(i)?.registration(&uri, &suggested);
    let work = registry(i)?.take_work();
    spend_work(i, work)?;
    let (prefix, growth) = found.map_err(|e| xmp_error(i, what, e, &suggested))?;
    i.reserve_heap(growth.saturating_add(string_bytes(prefix.len() + 1)))?;
    registry(i)?.add(&uri, &prefix, growth);
    i.heap.bytes = i.heap.bytes.saturating_add(growth);
    string(i, &format!("{prefix}:"))
}

fn get_namespace_prefix(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let uri = text(i, &arg(args, 0))?;
    let found = registry(i)?.prefix_of(&uri).map(|p| format!("{p}:"));
    match found {
        Some(p) => string(i, &p),
        None => Ok(Value::Undefined),
    }
}

fn get_namespace_uri(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let prefix = text(i, &arg(args, 0))?;
    let prefix = prefix.strip_suffix(':').unwrap_or(&prefix).to_string();
    let found = registry(i)?.uri_of(&prefix).map(str::to_string);
    match found {
        Some(u) => string(i, &u),
        None => Ok(Value::Undefined),
    }
}

// ---- XMPFile ----

/// The `XMPFile` `this`, refused when the `XMPFile` constructor did not make it.
fn this_file(i: &mut Interp, this: &Value, what: &str) -> JsResult<ObjId> {
    if let Some(o) = this.as_object()
        && matches!(i.heap.object(o).map(|ob| &ob.class), Some(Class::XmpFile(_)))
        && matches!(slot(i, o, PATH)?, Value::String(_))
    {
        return Ok(o);
    }
    Err(wrong_object(i, what, "XMPFile"))
}

/// The `XMPFile` `this` while it is open in this run, refused when it is closed.
fn open_file(i: &mut Interp, this: &Value, what: &str) -> JsResult<ObjId> {
    let o = this_file(i, this, what)?;
    let this_run = matches!(slot(i, o, RUN)?, Value::Number(n) if Some(n) == crate::file_classes::run_count(i));
    if !this_run || !slot(i, o, OPEN)?.truthy() {
        return Err(i.throw(ErrorType::Error, &format!("{what}: the file is closed")));
    }
    Ok(o)
}

fn file_ctor(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile";
    if i.files.is_none() {
        return Err(not_yet(i, "XMPFile without File and Folder"));
    }
    let format = match arg(args, 1) {
        Value::Undefined | Value::Null => FILE_UNKNOWN,
        v => flags(i, &v, what)?,
    };
    if ![FILE_UNKNOWN, FILE_TEXT, FILE_XML].contains(&format) {
        return Err(not_handled(i, what, &format!("0x{format:08X}")));
    }
    let open_flags = flags(i, &arg(args, 2), what)?;
    // `OPEN_ONLY_XMP` asks for the XMP alone, which is all an `XMPFile` reads.
    only(i, open_flags, OPEN_FOR_READ | OPEN_FOR_UPDATE | OPEN_ONLY_XMP | OPEN_USE_PACKET_SCANNING, what)?;
    let update = open_flags & OPEN_FOR_UPDATE != 0;
    let scan = open_flags & OPEN_USE_PACKET_SCANNING != 0;
    let path = crate::file_classes::platform_path(i, &arg(args, 0))?;
    let r = i.rooted(std::slice::from_ref(&path), |i| {
        crate::file_classes::call_host(i, "xmpOpen", &[path.clone(), Value::Bool(update), Value::Bool(scan)])
    })?;
    let keep = [path.clone(), r.clone()];
    i.rooted(&keep, |i| {
        let error = crate::file_classes::record_field(i, &r, "error")?;
        if let Value::String(_) = error {
            let m = text(i, &error)?;
            return Err(i.throw(ErrorType::Error, &m));
        }
        let field = |i: &mut Interp, name: &str| crate::file_classes::record_field(i, &r, name);
        let sidecar = field(i, "sidecar")?.truthy();
        let reported = if format == FILE_UNKNOWN && sidecar { FILE_XML } else { format };
        let file_proto = ids(i)?.file_proto;
        let state_bytes = std::mem::size_of::<PropMap<Value>>();
        i.reserve_heap(OBJECT_BYTES + state_bytes + 12 * PROP_BYTES)?;
        let o = i.heap.alloc_object(Object::new(Class::XmpFile(Box::default()), Some(file_proto)));
        i.heap.bytes = i.heap.bytes.saturating_add(state_bytes);
        i.rooted(&[Value::Object(o)], |i| {
            let packet = field(i, "packet")?;
            let fields = [
                (PATH, path.clone()),
                (FORMAT, Value::Number(f64::from(reported))),
                (FLAGS, Value::Number(f64::from(open_flags))),
                (RUN, crate::file_classes::run_count(i).map_or(Value::Undefined, Value::Number)),
                (OPEN, Value::Bool(true)),
                (PACKET, if matches!(packet, Value::String(_)) { packet } else { Value::Null }),
                (OFFSET, field(i, "offset")?),
                (LENGTH, field(i, "length")?),
                (WRITEABLE, Value::Bool(field(i, "writeable")?.truthy())),
                (SIDECAR, Value::Bool(sidecar)),
                (CHAR_FORM, field(i, "charForm")?),
                (PENDING, Value::Undefined),
            ];
            for (name, value) in fields {
                set_slot(i, o, name, value)?;
            }
            Ok(Value::Object(o))
        })
    })
}

fn get_xmp(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.getXMP";
    let o = open_file(i, &this, what)?;
    let pending = slot(i, o, PENDING)?;
    let packet = if matches!(pending, Value::String(_)) { pending } else { slot(i, o, PACKET)? };
    if !matches!(packet, Value::String(_)) {
        return Ok(Value::Null);
    }
    let text = text(i, &packet)?;
    let meta = if text.trim_matches([' ', '\t', '\r', '\n']).is_empty() { Meta::default() } else { parse_packet(i, what, &text)? };
    new_meta(i, meta)
}

fn get_packet_info(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.getPacketInfo";
    let o = open_file(i, &this, what)?;
    let packet = slot(i, o, PACKET)?;
    if !matches!(packet, Value::String(_)) {
        return Ok(Value::Null);
    }
    let char_form = slot(i, o, CHAR_FORM)?;
    // The padding is counted in bytes: two for each character of a UTF-16 packet.
    let unit = if matches!(char_form, Value::Number(n) if n == 2.0 || n == 3.0) { 2 } else { 1 };
    let packet_text = text(i, &packet)?;
    spend(i, packet_text.len())?;
    let pad = crate::xmp::pad_size(&packet_text) * unit;
    let fields = vec![
        ("charForm", char_form),
        ("length", slot(i, o, LENGTH)?),
        ("offset", slot(i, o, OFFSET)?),
        ("packet", packet),
        ("padSize", Value::Number(pad as f64)),
        ("writeable", slot(i, o, WRITEABLE)?),
    ];
    record(i, None, fields)
}

fn get_file_info(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.getFileInfo";
    let o = open_file(i, &this, what)?;
    let handler = if slot(i, o, SIDECAR)?.truthy() { XML_HANDLER } else { SCAN_HANDLER };
    let fields = vec![
        ("filePath", slot(i, o, PATH)?),
        ("format", slot(i, o, FORMAT)?),
        ("handlerFlags", Value::Number(f64::from(handler))),
        ("openFlags", slot(i, o, FLAGS)?),
    ];
    record(i, None, fields)
}

/// `XMPFile.getFormatInfo`: the handler flags of a file format, 0 for one the constructor refuses
/// and for `FILE_UNKNOWN`, which names none.
fn get_format_info(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let handler = match flags(i, &arg(args, 0), "XMPFile.getFormatInfo")? {
        FILE_XML => XML_HANDLER,
        FILE_TEXT => SCAN_HANDLER,
        _ => 0,
    };
    Ok(Value::Number(f64::from(handler)))
}

/// Can `o` take a packet: opened for update, and a `.xmp` file?
fn can_update(i: &Interp, o: ObjId) -> JsResult<bool> {
    let open_flags = match slot(i, o, FLAGS)? {
        Value::Number(n) => n as u32,
        _ => 0,
    };
    Ok(open_flags & OPEN_FOR_UPDATE != 0 && slot(i, o, SIDECAR)?.truthy())
}

/// The packet the argument `v` of `putXMP` or `canPutXMP` gives: an `XMPMeta` serialized with its
/// wrapper, or a string or an array of bytes, which must be a packet that can be read.
fn packet_arg(i: &mut Interp, v: &Value, what: &str) -> JsResult<String> {
    if let Some(m) = is_meta(i, v) {
        return serialized(i, m, &Layout::default(), what);
    }
    let s = packet_text(i, v, what)?;
    if s.len() > xmp::MAX_BYTES {
        return Err(xmp_error(i, what, XmpError::TooLarge, ""));
    }
    // A packet is checked by reading it into a copy of the realm's namespaces, so checking it
    // registers nothing.
    let mut scratch = registry(i)?.clone();
    let copied = scratch.bytes();
    spend(i, s.len().saturating_add(2 * copied))?;
    let room = xmp::tree::packet_room(&s).saturating_add(2 * copied);
    i.reserve_heap(room)?;
    scratch.limit_work(fuel_bytes(i));
    let checked = xmp::validate_within(&s, &mut scratch, i.limits.heap_bytes.saturating_sub(i.heap.bytes).saturating_sub(room));
    spend_work(i, scratch.take_work())?;
    checked.map_err(|e| xmp_error(i, what, e, ""))?;
    Ok(s)
}

fn can_put_xmp(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.canPutXMP";
    let o = open_file(i, &this, what)?;
    if !can_update(i, o)? {
        return Ok(Value::Bool(false));
    }
    let packet = packet_arg(i, &arg(args, 0), what);
    match packet {
        // Converting the argument runs script code, which may have closed the file.
        Ok(_) => {
            let o = open_file(i, &this, what)?;
            Ok(Value::Bool(can_update(i, o)?))
        }
        Err(Abrupt::Throw(_)) => Ok(Value::Bool(false)),
        Err(e) => Err(e),
    }
}

fn put_xmp(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.putXMP";
    let o = open_file(i, &this, what)?;
    if !can_update(i, o)? {
        return Err(i.throw(ErrorType::Error, &format!("{what}: the file cannot be updated")));
    }
    let packet = packet_arg(i, &arg(args, 0), what)?;
    // Converting the argument runs script code, which may have closed the file.
    let o = open_file(i, &this, what)?;
    if !can_update(i, o)? {
        return Err(i.throw(ErrorType::Error, &format!("{what}: the file cannot be updated")));
    }
    let v = string_of(i, packet)?;
    i.rooted(std::slice::from_ref(&v), |i| set_slot_with_charge(i, o, PENDING, v.clone(), true))?;
    Ok(Value::Undefined)
}

fn close_file(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPFile.closeFile";
    let o = this_file(i, &this, what)?;
    let close_flags = flags(i, &arg(args, 0), what)?;
    only(i, close_flags, CLOSE_UPDATE_SAFELY, what)?;
    let this_run = matches!(slot(i, o, RUN)?, Value::Number(n) if Some(n) == crate::file_classes::run_count(i));
    let pending = slot(i, o, PENDING)?;
    if this_run && slot(i, o, OPEN)?.truthy() && matches!(pending, Value::String(_)) {
        let path = slot(i, o, PATH)?;
        let safely = Value::Bool(close_flags & CLOSE_UPDATE_SAFELY != 0);
        let r =
            i.rooted(&[path.clone(), pending.clone()], |i| crate::file_classes::call_host(i, "xmpWrite", &[path.clone(), pending.clone(), safely]))?;
        let error = i.rooted(std::slice::from_ref(&r), |i| crate::file_classes::record_field(i, &r, "error"))?;
        if let Value::String(_) = error {
            // The file stays open with its packet, so a later `closeFile` tries again.
            let m = text(i, &error)?;
            return Err(i.throw(ErrorType::Error, &m));
        }
    }
    set_slot(i, o, PENDING, Value::Undefined)?;
    set_slot(i, o, PACKET, Value::Null)?;
    set_slot(i, o, OPEN, Value::Bool(false))?;
    Ok(Value::Undefined)
}

// ---- install ----

fn native(i: &mut Interp, name: &'static str, f: crate::heap::NativeFn, length: u32, kind: NativeKind, constructor: bool) -> JsResult<ObjId> {
    i.reserve_heap(OBJECT_BYTES + PROP_BYTES + string_bytes("length".len()))?;
    crate::builtins::native(i, name, f, length, kind, constructor)
}

fn data(i: &mut Interp, on: ObjId, name: &str, value: Value, flags: u8) -> JsResult<()> {
    let added = if i.get_own_property(on, &key(name))?.is_some() { 0 } else { PROP_BYTES + string_bytes(name.encode_utf16().count()) };
    i.rooted(&[Value::Object(on), value.clone()], |i| {
        i.reserve_heap(added)?;
        crate::builtins::data(i, on, name, value, flags)
    })
}

fn method(i: &mut Interp, on: ObjId, name: &'static str, f: crate::heap::NativeFn, length: u32) -> JsResult<()> {
    i.rooted(&[Value::Object(on)], |i| {
        let method = native(i, name, f, length, NativeKind::Plain, false)?;
        data(i, on, name, Value::Object(method), HIDDEN)
    })
}

/// The enumerable property `name` of `on`, which `get` reads and `set` sets.
fn accessor(i: &mut Interp, on: ObjId, name: &'static str, get: crate::heap::NativeFn, set: crate::heap::NativeFn) -> JsResult<()> {
    let function = OBJECT_BYTES + PROP_BYTES + string_bytes("length".len());
    i.rooted(&[Value::Object(on)], |i| {
        i.reserve_heap(function)?;
        let get = crate::builtins::accessor_native(i, "get ", name, get, 0)?;
        i.rooted(&[Value::Object(get)], |i| {
            i.reserve_heap(function)?;
            let set = crate::builtins::accessor_native(i, "set ", name, set, 1)?;
            i.rooted(&[Value::Object(set)], |i| i.reserve_heap(PROP_BYTES + string_bytes(name.len())))?;
            i.define(on, key(name), Prop::Accessor { get: Some(get), set: Some(set), flags: ENUMERABLE })
        })
    })
}

/// A data property of `XMPConst`: read-only, enumerable.
fn constant(i: &mut Interp, on: ObjId, name: &str, value: Value) -> JsResult<()> {
    data(i, on, name, value, ENUMERABLE)
}

fn constants(i: &mut Interp) -> JsResult<ObjId> {
    i.reserve_heap(OBJECT_BYTES)?;
    let o = i.new_object();
    i.rooted(&[Value::Object(o)], |i| {
        let namespaces = [
            ("NS_DC", xmp::DC),
            ("NS_RDF", xmp::RDF),
            ("NS_XML", xmp::XML),
            ("NS_XMP", xmp::XMP),
            ("NS_XMP_RIGHTS", xmp::XMP_RIGHTS),
            ("NS_PDF", xmp::PDF),
            ("NS_PHOTOSHOP", xmp::PHOTOSHOP), // brand-ok: the constant's name in the reference
        ];
        for (name, uri) in namespaces {
            let value = string(i, uri)?;
            constant(i, o, name, value)?;
        }
        for (name, value_type, _) in values::TYPES {
            let value = string(i, value_type)?;
            constant(i, o, name, value)?;
        }
        let numbers: [(&str, f64); 13] = [
            ("FILE_UNKNOWN", f64::from(FILE_UNKNOWN)),
            ("FILE_TEXT", f64::from(FILE_TEXT)),
            ("FILE_XML", f64::from(FILE_XML)),
            ("OPEN_FOR_READ", f64::from(OPEN_FOR_READ)),
            ("OPEN_FOR_UPDATE", f64::from(OPEN_FOR_UPDATE)),
            ("OPEN_ONLY_XMP", f64::from(OPEN_ONLY_XMP)),
            ("OPEN_USE_PACKET_SCANNING", f64::from(OPEN_USE_PACKET_SCANNING)),
            ("CLOSE_UPDATE_SAFELY", f64::from(CLOSE_UPDATE_SAFELY)),
            ("PROP_IS_ARRAY", f64::from(xmp::PROP_IS_ARRAY)),
            ("PROP_IS_STRUCT", f64::from(xmp::PROP_IS_STRUCT)),
            ("ARRAY_IS_ORDERED", f64::from(xmp::ARRAY_IS_ORDERED)),
            ("ARRAY_IS_ALTERNATIVE", f64::from(xmp::ARRAY_IS_ALTERNATIVE)),
            ("ARRAY_LAST_ITEM", -1.0),
        ];
        for (name, n) in numbers {
            constant(i, o, name, Value::Number(n))?;
        }
        let iterators = [
            ("ITERATOR_JUST_CHILDREN", walk::JUST_CHILDREN),
            ("ITERATOR_JUST_LEAFNODES", walk::JUST_LEAFNODES),
            ("ITERATOR_JUST_LEAFNAMES", walk::JUST_LEAFNAMES),
            ("ITERATOR_INCLUDE_ALIASES", walk::INCLUDE_ALIASES),
            ("ITERATOR_OMIT_QUALIFIERS", walk::OMIT_QUALIFIERS),
        ];
        let aliases = AliasForm::ALL.map(|(name, _, n)| (name, n));
        for (name, n) in iterators.into_iter().chain(aliases).chain(HANDLERS).chain(SERIALIZE_OPTIONS).chain(utils::OPTIONS) {
            constant(i, o, name, Value::Number(f64::from(n)))?;
        }
        i.object_mut(o)?.extensible = false;
        Ok(o)
    })
}

fn meta_members(i: &mut Interp, ctor: ObjId, proto: ObjId) -> JsResult<()> {
    method(i, proto, "getProperty", get_property, 2)?;
    method(i, proto, "setProperty", set_property, 3)?;
    method(i, proto, "deleteProperty", delete_property, 2)?;
    method(i, proto, "doesPropertyExist", does_property_exist, 2)?;
    method(i, proto, "countArrayItems", count_array_items, 2)?;
    method(i, proto, "getArrayItem", get_array_item, 3)?;
    method(i, proto, "appendArrayItem", append_array_item, 3)?;
    method(i, proto, "insertArrayItem", insert_array_item, 4)?;
    method(i, proto, "setArrayItem", set_array_item, 4)?;
    method(i, proto, "deleteArrayItem", delete_array_item, 3)?;
    method(i, proto, "doesArrayItemExist", does_array_item_exist, 3)?;
    method(i, proto, "getLocalizedText", get_localized_text, 4)?;
    method(i, proto, "setLocalizedText", set_localized_text, 5)?;
    method(i, proto, "serialize", serialize, 0)?;
    method(i, proto, "iterator", iterate::iterator, 3)?;
    method(i, proto, "serializeToArray", serialize_to_array, 0)?;
    method(i, proto, "dumpObject", dump_object, 0)?;
    method(i, proto, "sort", nodes::sort, 0)?;
    method(i, proto, "getStructField", nodes::get_struct_field, 4)?;
    method(i, proto, "setStructField", nodes::set_struct_field, 5)?;
    method(i, proto, "deleteStructField", nodes::delete_struct_field, 4)?;
    method(i, proto, "doesStructFieldExist", nodes::does_struct_field_exist, 4)?;
    method(i, proto, "getQualifier", nodes::get_qualifier, 4)?;
    method(i, proto, "setQualifier", nodes::set_qualifier, 5)?;
    method(i, proto, "deleteQualifier", nodes::delete_qualifier, 4)?;
    method(i, proto, "doesQualifierExist", nodes::does_qualifier_exist, 4)?;
    method(i, ctor, "registerNamespace", register_namespace, 2)?;
    method(i, ctor, "getNamespacePrefix", get_namespace_prefix, 1)?;
    method(i, ctor, "getNamespaceURI", get_namespace_uri, 1)?;
    method(i, ctor, "dumpNamespaces", aliases::dump_namespaces, 0)?;
    method(i, ctor, "registerAlias", aliases::register_alias, 5)?;
    method(i, ctor, "resolveAlias", aliases::resolve_alias, 2)?;
    method(i, ctor, "dumpAliases", aliases::dump_aliases, 0)?;
    method(i, ctor, "deleteAlias", aliases::delete_alias, 2)?;
    method(i, ctor, "deleteNamespace", aliases::delete_namespace, 1)
}

fn file_members(i: &mut Interp, ctor: ObjId, proto: ObjId) -> JsResult<()> {
    method(i, proto, "getXMP", get_xmp, 0)?;
    method(i, proto, "putXMP", put_xmp, 1)?;
    method(i, proto, "canPutXMP", can_put_xmp, 1)?;
    method(i, proto, "getPacketInfo", get_packet_info, 0)?;
    method(i, proto, "getFileInfo", get_file_info, 0)?;
    method(i, proto, "closeFile", close_file, 1)?;
    method(i, ctor, "getFormatInfo", get_format_info, 1)
}

/// Links the constructor `ctor` and its prototype `proto`, without making it a global.
fn link(i: &mut Interp, ctor: ObjId, proto: ObjId) -> JsResult<()> {
    data(i, ctor, "prototype", Value::Object(proto), 0)?;
    data(i, proto, "constructor", Value::Object(ctor), HIDDEN)
}

/// Adds the global `ExternalObject`, which defines `XMPMeta`, `XMPFile`, `XMPUtils`, `XMPDateTime` and
/// `XMPConst` when a script loads the XMP library ([`crate::Realm::define_external_object`]). A call
/// after a successful installation is refused and preserves registered namespaces. A failed
/// installation can be retried.
pub(crate) fn install(i: &mut Interp) -> JsResult<()> {
    if i.xmp.is_some() {
        return Err(Abrupt::Internal("ExternalObject is already added".into()));
    }
    let object_proto = i.intrinsics.object_proto;
    i.reserve_heap(8 * OBJECT_BYTES)?;
    let objects: [ObjId; 8] = std::array::from_fn(|_| i.heap.alloc_object(Object::new(Class::Ordinary, Some(object_proto))));
    let [external_proto, meta_proto, file_proto, property_proto, iterator_proto, alias_proto, date_proto, utils] = objects;
    let keep = objects.map(Value::Object);
    let installed = i.rooted(&keep, |i| {
        let date = native(i, "XMPDateTime", date::ctor, 1, NativeKind::Plain, true)?;
        let meta = i.rooted(&[Value::Object(date)], |i| native(i, "XMPMeta", meta_ctor, 1, NativeKind::Plain, true))?;
        i.rooted(&[Value::Object(date), Value::Object(meta)], |i| {
            let file = native(i, "XMPFile", file_ctor, 3, NativeKind::Plain, true)?;
            i.rooted(&[Value::Object(file)], |i| {
                let constants = constants(i)?;
                let registry = Registry::default();
                i.rooted(&[Value::Object(constants)], |i| i.reserve_heap(registry.bytes()))?;
                i.heap.bytes = i.heap.bytes.saturating_add(registry.bytes());
                let ids = Ids {
                    external_proto,
                    meta,
                    meta_proto,
                    file,
                    file_proto,
                    constants,
                    property_proto,
                    iterator_proto,
                    alias_proto,
                    date,
                    date_proto,
                    utils,
                };
                i.xmp = Some(Classes { ids, registry, aliases: Aliases::default() });
                link(i, meta, meta_proto)?;
                link(i, file, file_proto)?;
                meta_members(i, meta, meta_proto)?;
                file_members(i, file, file_proto)?;
                iterate::members(i, iterator_proto)?;
                link(i, date, date_proto)?;
                date::members(i, date_proto)?;
                utils::members(i, utils)?;
                method(i, property_proto, "toString", property_to_string, 0)?;
                let external = native(i, "ExternalObject", external_ctor, 1, NativeKind::Plain, true)?;
                i.rooted(&[Value::Object(external)], |i| {
                    method(i, external, "search", external_search, 1)?;
                    method(i, external_proto, "terminate", external_terminate, 0)?;
                    link(i, external, external_proto)?;
                    data(i, i.global, "ExternalObject", Value::Object(external), HIDDEN)
                })
            })
        })
    });
    if installed.is_err() {
        i.xmp = None;
    }
    installed
}

#[cfg(test)]
mod namespace_heap_tests {
    use super::*;

    #[test]
    fn non_xml_whitespace_sidecars_are_not_empty_metadata() {
        for text in ["\u{a0}", "\u{2003}", "\u{85}", " \t\r\n"] {
            let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
            crate::file_classes::install(
                &mut interp,
                vec![("current".into(), crate::HostItem::Function(std::rc::Rc::new(|_| Ok(crate::Data::String(String::new())))))],
            )
            .unwrap();
            install(&mut interp).unwrap();
            let mut fields = PropMap::default();
            fields.insert(key(PATH), Value::str("packet.xmp"));
            fields.insert(key(OPEN), Value::Bool(true));
            fields.insert(key(RUN), Value::Number(crate::file_classes::run_count(&interp).unwrap()));
            fields.insert(key(PACKET), Value::str(text));
            let object = interp.heap.alloc_object(Object::new(Class::XmpFile(Box::new(fields)), Some(ids(&interp).unwrap().file_proto)));
            let value = Value::Object(object);
            interp
                .rooted(std::slice::from_ref(&value), |interp| {
                    let result = get_xmp(interp, value.clone(), &[], false);
                    if text == " \t\r\n" {
                        assert!(result.is_ok());
                    } else {
                        assert!(matches!(result, Err(Abrupt::Throw(_))), "{text:?}: {result:?}");
                    }
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn selected_property_values_charge_for_copying_their_text() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let text = "x".repeat(1024 * 1024);
        let value = new_meta(
            &mut interp,
            Meta {
                props: vec![
                    xmp::Prop { ns: xmp::DC.into(), name: "value".into(), value: xmp::Value::Simple { text: text.clone(), uri: false } },
                    xmp::Prop {
                        ns: xmp::DC.into(),
                        name: "items".into(),
                        value: xmp::Value::Array { form: Form::Alt, items: vec![Item { text, lang: Some("en-US".into()) }] },
                    },
                ],
                ..Meta::default()
            },
        )
        .unwrap();
        interp
            .rooted(std::slice::from_ref(&value), |interp| {
                let mut limited = Vec::new();
                for fuel in [1_000, 100_000] {
                    for getter in 0..3 {
                        interp.fuel = fuel;
                        let result = match getter {
                            0 => get_property(interp, value.clone(), &[Value::str(xmp::DC), Value::str("value")], false),
                            1 => get_array_item(interp, value.clone(), &[Value::str(xmp::DC), Value::str("items"), Value::Number(1.0)], false),
                            _ => get_localized_text(
                                interp,
                                value.clone(),
                                &[Value::str(xmp::DC), Value::str("items"), Value::str("fr"), Value::str("fr-FR")],
                                false,
                            ),
                        };
                        if fuel == 1_000 {
                            limited.push(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Fuel))));
                        } else {
                            assert!(result.is_ok(), "getter {getter} failed with sufficient fuel");
                        }
                    }
                }
                assert_eq!(limited, [true; 3]);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn localized_text_lookup_charges_for_language_scans() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let value = new_meta(
            &mut interp,
            Meta {
                props: vec![xmp::Prop {
                    ns: xmp::DC.into(),
                    name: "items".into(),
                    value: xmp::Value::Array { form: Form::Alt, items: vec![Item { text: "text".into(), lang: Some("en-US".into()) }; 10_000] },
                }],
                ..Meta::default()
            },
        )
        .unwrap();
        interp
            .rooted(std::slice::from_ref(&value), |interp| {
                let args = [Value::str(xmp::DC), Value::str("items"), Value::str("fr"), Value::str("fr-FR")];
                interp.fuel = 1_000;
                let result = get_localized_text(interp, value.clone(), &args, false);
                assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Fuel))), "{result:?}");
                interp.fuel = 1_000;
                let result = get_property(interp, value.clone(), &args[..2], false);
                assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Fuel))), "whole-array options did not charge for their scan");
                interp.fuel = 1_000_000;
                assert!(get_localized_text(interp, value.clone(), &args, false).is_ok());
                assert!(get_property(interp, value.clone(), &args[..2], false).is_ok());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn inserting_array_items_charges_for_shifted_items() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let meta = Meta {
            props: vec![xmp::Prop {
                ns: xmp::DC.into(),
                name: "items".into(),
                value: xmp::Value::Array { form: Form::Bag, items: vec![Item { text: "text".into(), lang: None }; 1000] },
            }],
            ..Meta::default()
        };
        let value = new_meta(&mut interp, meta).unwrap();
        let object = value.as_object().unwrap();
        interp
            .rooted(&[value], |interp| {
                interp.fuel = 100;
                let result = insert_item(interp, object, xmp::DC, "items", Some(1), "insert".into(), None, "insert");
                assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Fuel))), "{result:?}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn result_records_reserve_their_retained_property_keys() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        interp.collect_garbage();
        let name = "a_property_name_with_retained_key_storage";
        interp.limits.heap_bytes = interp.heap.bytes + OBJECT_BYTES + PROP_BYTES + string_bytes(name.len()) - 1;
        let result = record(&mut interp, None, vec![(name, Value::Number(1.0))]);
        assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Heap))), "{result:?}");
    }

    #[test]
    fn replacing_array_items_charges_metadata_accounting_work() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let meta = Meta {
            props: vec![xmp::Prop {
                ns: xmp::DC.into(),
                name: "items".into(),
                value: xmp::Value::Array { form: Form::Bag, items: vec![Item { text: "text".into(), lang: None }; 1000] },
            }],
            ..Meta::default()
        };
        let value = new_meta(&mut interp, meta).unwrap();
        interp
            .rooted(std::slice::from_ref(&value), |interp| {
                interp.fuel = 100;
                let result =
                    set_array_item(interp, value.clone(), &[Value::str(xmp::DC), Value::str("items"), Value::Number(1.0), Value::str("edit")], false);
                assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Fuel))), "{result:?}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn unrelated_namespaces_do_not_spend_serialization_fuel() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        for index in 0..400 {
            registry(&mut interp).unwrap().register(&format!("urn:unused:{index}:{}", "x".repeat(990)), &format!("unused_{index}")).unwrap();
        }
        let value = new_meta(&mut interp, Meta::default()).unwrap();
        let object = value.as_object().unwrap();
        interp
            .rooted(&[value], |interp| {
                interp.fuel = 10_000;
                let packet = serialized(interp, object, &Layout::default(), "serialize").unwrap();
                assert!(packet.contains("<x:xmpmeta") && !packet.contains("urn:unused"), "{packet}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn repeated_library_handles_fit_their_retained_size() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        external_ctor(&mut interp, Value::Undefined, &[Value::str(LIBRARY)], true).unwrap();
        for room in 0..2048 {
            interp.collect_garbage();
            let baseline = interp.heap.bytes;
            interp.limits.heap_bytes = baseline + room;
            if let Ok(value) = external_ctor(&mut interp, Value::Undefined, &[Value::str(LIBRARY)], true) {
                interp
                    .rooted(&[value], |interp| {
                        interp.collect_garbage();
                        assert_eq!(room, interp.heap.bytes - baseline, "extra heap reservation for a retained handle");
                        Ok(())
                    })
                    .unwrap();
                return;
            }
        }
        panic!("no library handle fit");
    }

    #[test]
    fn a_failed_external_constructor_publishes_no_partial_globals() {
        let mut failures = 0;
        let mut successes = 0;
        for room in (0..4096).step_by(16) {
            let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
            install(&mut interp).unwrap();
            interp.collect_garbage();
            interp.limits.heap_bytes = interp.heap.bytes + room;
            let result = external_ctor(&mut interp, Value::Undefined, &[Value::str(LIBRARY)], true);
            if result.is_err() {
                failures += 1;
                for name in ["XMPMeta", "XMPFile", "XMPUtils", "XMPDateTime", "XMPConst"] {
                    assert!(interp.get_own_property(interp.global, &key(name)).unwrap().is_none(), "partial global {name}, room={room}");
                }
            } else if let Ok(value) = result {
                successes += 1;
                interp
                    .rooted(&[value], |interp| {
                        interp.collect_garbage();
                        assert!(
                            interp.heap.bytes <= interp.limits.heap_bytes,
                            "constructor retained {} bytes with limit {}",
                            interp.heap.bytes,
                            interp.limits.heap_bytes
                        );
                        Ok(())
                    })
                    .unwrap();
            }
        }
        assert!(failures > 0 && successes > 0);
    }

    #[test]
    fn packet_info_charges_fuel_for_scanning_the_packet() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        crate::file_classes::install(
            &mut interp,
            vec![("current".into(), crate::HostItem::Function(std::rc::Rc::new(|_| Ok(crate::Data::String(String::new())))))],
        )
        .unwrap();
        install(&mut interp).unwrap();
        let mut fields = PropMap::default();
        fields.insert(key(PATH), Value::str("packet.xmp"));
        fields.insert(key(OPEN), Value::Bool(true));
        fields.insert(key(RUN), Value::Number(crate::file_classes::run_count(&interp).unwrap()));
        fields.insert(key(PACKET), Value::str(&" ".repeat(4096)));
        let object = interp.heap.alloc_object(Object::new(Class::XmpFile(Box::new(fields)), Some(ids(&interp).unwrap().file_proto)));
        let this = Value::Object(object);
        interp
            .rooted(std::slice::from_ref(&this), |interp| {
                interp.fuel = 1000;
                get_packet_info(interp, this.clone(), &[], false)?;
                assert!(interp.fuel <= 983, "packet scan used only {} fuel", 1000 - interp.fuel);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn staging_a_packet_charges_its_string_only_once() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        crate::file_classes::install(
            &mut interp,
            vec![("current".into(), crate::HostItem::Function(std::rc::Rc::new(|_| Ok(crate::Data::String(String::new())))))],
        )
        .unwrap();
        install(&mut interp).unwrap();
        let mut fields = PropMap::default();
        for (name, value) in [
            (PATH, Value::str("packet.xmp")),
            (RUN, Value::Number(crate::file_classes::run_count(&interp).unwrap())),
            (OPEN, Value::Bool(true)),
            (FLAGS, Value::Number(f64::from(OPEN_FOR_UPDATE))),
            (SIDECAR, Value::Bool(true)),
            (PENDING, Value::Undefined),
        ] {
            fields.insert(key(name), value);
        }
        let object = interp.heap.alloc_object(Object::new(Class::XmpFile(Box::new(fields)), Some(ids(&interp).unwrap().file_proto)));
        let this = Value::Object(object);
        interp
            .rooted(std::slice::from_ref(&this), |interp| {
                let packet = format!(
                    "<rdf:RDF xmlns:rdf=\"{}\"><rdf:Description xmlns:a=\"urn:test\"><a:value>{}</a:value></rdf:Description></rdf:RDF>",
                    xmp::RDF,
                    "x".repeat(4096)
                );
                let argument = string(interp, &packet)?;
                interp.rooted(std::slice::from_ref(&argument), |interp| {
                    interp.collect_garbage();
                    let before = interp.heap.bytes;
                    let result = put_xmp(interp, this.clone(), std::slice::from_ref(&argument), false);
                    assert!(result.is_ok(), "{result:?}");
                    let (added, once) = (interp.heap.bytes - before, string_bytes(packet.encode_utf16().count()));
                    assert!((once..=once + 512).contains(&added), "the pending packet added {added} bytes, and its string takes {once}");
                    Ok(())
                })
            })
            .unwrap();
    }

    #[test]
    fn storing_an_open_packet_reuses_its_charged_string() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let packet = string(&mut interp, &"x".repeat(4096)).unwrap();
        interp
            .rooted(std::slice::from_ref(&packet), |interp| {
                let object = interp.heap.alloc_object(Object::new(Class::XmpFile(Box::default()), Some(ids(interp)?.file_proto)));
                interp.rooted(&[Value::Object(object)], |interp| {
                    interp.collect_garbage();
                    interp.limits.heap_bytes = interp.heap.bytes + 512;
                    set_slot(interp, object, PACKET, packet.clone())
                })
            })
            .unwrap();
    }

    #[test]
    fn a_failed_serialization_charges_its_escaping_work() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let meta = Meta {
            props: vec![xmp::Prop {
                ns: xmp::DC.into(),
                name: "value".into(),
                value: xmp::Value::Simple { text: "&".repeat(xmp::MAX_BYTES / 4), uri: false },
            }],
            ..Meta::default()
        };
        let value = new_meta(&mut interp, meta).unwrap();
        let object = value.as_object().unwrap();
        interp
            .rooted(&[value], |interp| {
                interp.fuel = 100_000;
                let result = serialized(interp, object, &Layout::default(), "serialize");
                assert!(matches!(result, Err(Abrupt::Throw(_))), "{result:?}");
                assert!(interp.fuel < 100_000, "failed escaping left its work unpaid");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn indexed_property_reads_copy_only_the_selected_item() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let meta = Meta {
            props: vec![xmp::Prop {
                ns: xmp::DC.into(),
                name: "items".into(),
                value: xmp::Value::Array { form: Form::Bag, items: vec![Item { text: "text".into(), lang: None }; 1000] },
            }],
            ..Meta::default()
        };
        let value = new_meta(&mut interp, meta).unwrap();
        interp
            .rooted(std::slice::from_ref(&value), |interp| {
                xmp::ITEM_COPIES.with(|copies| copies.set(0));
                for index in 1..=1000 {
                    get_property(interp, value.clone(), &[Value::str(xmp::DC), Value::str(&format!("items[{index}]"))], false).unwrap();
                }
                let copies = xmp::ITEM_COPIES.with(|copies| copies.get());
                assert!(copies <= 1000, "copied {copies} items for 1000 indexed reads");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn appending_array_items_has_linear_accounting_work() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let value = new_meta(&mut interp, Meta::default()).unwrap();
        let object = value.as_object().unwrap();
        interp
            .rooted(&[value], |interp| {
                xmp::ACCOUNTING_ITEM_VISITS.with(|visits| visits.set(0));
                for _ in 0..1000 {
                    insert_item(interp, object, xmp::DC, "items", None, "text".into(), Some(Form::Bag), "append").unwrap();
                }
                let visits = xmp::ACCOUNTING_ITEM_VISITS.with(|visits| visits.get());
                assert!(visits <= 2000, "accounting visited {visits} items for 1000 appends");
                Ok(())
            })
            .unwrap();
    }

    /// The prefixes `p_1_`, `p_2_` and on are tried until a free one is found, also after a namespace
    /// is deleted and in a packet.
    #[test]
    fn prefixes_tried_for_a_namespace_take_fuel() {
        const TAKEN: usize = 500;
        fn used(interp: &mut Interp, f: impl FnOnce(&mut Interp) -> JsResult<()>) -> usize {
            let before = interp.fuel;
            f(interp).unwrap();
            usize::try_from(before - interp.fuel).unwrap()
        }
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        for index in 0..TAKEN {
            registry(&mut interp).unwrap().register(&format!("urn:taken:{index}"), "p").unwrap();
        }
        registry(&mut interp).unwrap().take_work();
        let uri = Value::str("urn:new");
        let register = |interp: &mut Interp, prefix: &str| {
            used(interp, |i| register_namespace(i, Value::Undefined, &[uri.clone(), Value::str(prefix)], false).map(|_| ()))
        };
        let free = register(&mut interp, "q");
        for _ in 0..2 {
            aliases::delete_namespace(&mut interp, Value::Undefined, std::slice::from_ref(&uri), false).unwrap();
            let taken = register(&mut interp, "p");
            assert!(taken >= free + TAKEN, "{taken} fuel for a taken prefix and {free} for a free one");
        }
        let parse = |interp: &mut Interp, prefix: &str| {
            let packet = format!(
                "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:{prefix}=\"urn:packet:{prefix}\">\
                 <rdf:Description><{prefix}:a>v</{prefix}:a></rdf:Description></rdf:RDF>"
            );
            used(interp, |i| parse_packet(i, "XMPMeta", &packet).map(|_| ()))
        };
        let (free, taken) = (parse(&mut interp, "r"), parse(&mut interp, "p"));
        assert!(taken >= free + TAKEN, "{taken} fuel for a taken prefix and {free} for a free one");
    }

    /// Each name in a packet is looked up among the namespaces declared around it.
    #[test]
    fn reading_a_packet_takes_fuel_for_its_namespace_lookups() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        for (declared, enough) in [(1, true), (500, false)] {
            let declarations: String = (0..declared).map(|n| format!(" xmlns:n{n}=\"urn:{n}\"")).collect();
            let packet = format!(
                "<rdf:RDF xmlns:rdf=\"{}\" xmlns:dc=\"{}\"><rdf:Description{declarations}><dc:p><rdf:Bag>{}</rdf:Bag></dc:p></rdf:Description></rdf:RDF>",
                xmp::RDF,
                xmp::DC,
                vec!["<rdf:li rdf:parseType=\"Resource\"/>"; 1000].concat()
            );
            interp.fuel = 50_000;
            let read = parse_packet(&mut interp, "XMPMeta", &packet);
            assert!(if enough { read.is_ok() } else { matches!(read, Err(Abrupt::Limit(crate::LimitKind::Fuel))) }, "{declared}: {read:?}");
        }
    }

    /// Each name of a value is looked up among the namespaces declared around it.
    #[test]
    fn reading_a_value_takes_fuel_for_its_namespace_lookups() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        let xml = format!(
            "<dc:p xmlns:dc=\"{}\" xmlns:rdf=\"{}\"><rdf:Bag>{}</rdf:Bag></dc:p>",
            xmp::DC,
            xmp::RDF,
            vec!["<rdf:li rdf:parseType=\"Resource\"/>"; 1000].concat()
        );
        let value = |decls| xmp::Value::Other {
            xml: xml.clone(),
            expanded_bytes: xml.len(),
            options: xmp::PROP_IS_ARRAY | xmp::PROP_IS_STRUCT,
            text: None,
            decls,
        };
        let props = [("few", 2), ("many", 1000)].map(|(name, decls)| xmp::Prop { ns: xmp::DC.into(), name: name.into(), value: value(decls) });
        let meta = new_meta(&mut interp, Meta { props: props.into(), ..Meta::default() }).unwrap();
        interp
            .rooted(std::slice::from_ref(&meta), |interp| {
                interp.fuel = 100_000;
                let few = count_array_items(interp, meta.clone(), &[Value::str(xmp::DC), Value::str("few")], false);
                assert!(matches!(few, Ok(Value::Number(1000.0))), "{few:?}");
                interp.fuel = 100_000;
                let many = count_array_items(interp, meta.clone(), &[Value::str(xmp::DC), Value::str("many")], false);
                assert!(matches!(many, Err(Abrupt::Limit(crate::LimitKind::Fuel))), "{many:?}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn parsed_namespaces_fit_with_the_metadata_before_registration() {
        let mut interp = Interp::new(crate::Options::default(), crate::Limits::default());
        install(&mut interp).unwrap();
        interp.collect_garbage();
        interp.limits.heap_bytes = interp.heap.bytes + (24 << 10);
        let mut declarations = String::new();
        let mut properties = String::new();
        let mut first_uri = String::new();
        for index in 0..16 {
            let uri = format!("urn:{index}:{}", "x".repeat(950));
            if index == 0 {
                first_uri.clone_from(&uri);
            }
            declarations.push_str(&format!(" xmlns:n{index}=\"{uri}\""));
            properties.push_str(&format!("<n{index}:value>text</n{index}:value>"));
        }
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"{declarations}><rdf:Description>{properties}</rdf:Description></rdf:RDF>"
        );
        let result = parse_packet(&mut interp, "XMPMeta", &packet).and_then(|meta| new_meta(&mut interp, meta));
        assert!(matches!(result, Err(Abrupt::Limit(crate::LimitKind::Heap))), "{result:?}");
        assert!(registry(&mut interp).unwrap().prefix_of(&first_uri).is_none(), "a failed allocation leaves the namespaces unchanged");
    }
}
