//! Structured values between a script and its host: [`Data`] (JSON's shapes and `undefined`), the
//! checks a value passes on its way across, and the frozen objects a host adds to the global
//! environment.
//!
//! A value read from a script may hold plain objects, arrays, strings, finite numbers, booleans,
//! `null` and `undefined`. A cycle, a value too deep or too large, a function, a getter, a date, a
//! regular expression, a boxed primitive, a hole in an array and a number that is not finite are
//! refused with a `TypeError` or `RangeError` naming where the value is. The same object may appear
//! more than once when it is not its own ancestor; each appearance counts against the size limit,
//! so sharing cannot multiply the work without limit.

use std::rc::Rc;

use crate::LimitKind;
use crate::heap::{Class, ENUMERABLE, Func, Key, OBJECT_BYTES, ObjId, Object, PROP_BYTES, Prop, key, string_bytes};
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::value::{Value, index_key};

/// A value that crosses between a script and the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    /// A string with a surrogate that is not half of a pair, as UTF-16 code units. Only a string that
    /// passes between script engines ([`crate::EngineLinks`]) is given this way.
    Units(Vec<u16>),
    Array(Vec<Data>),
    /// An object's own enumerable properties, in the order the object lists them.
    Object(Vec<(String, Data)>),
}

/// How much one crossing may carry.
/// Host receivers, their handles and explicit arguments share these limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataLimits {
    /// How deeply arrays and objects may nest.
    pub depth: usize,
    /// Estimated bytes of the strings, names and numbers.
    pub bytes: usize,
    /// Array elements and object properties, all of them counted together.
    pub entries: usize,
}

impl Default for DataLimits {
    fn default() -> Self {
        Self { depth: 64, bytes: 16 << 20, entries: 1 << 20 }
    }
}

/// How a host function fails.
#[derive(Clone, Debug, PartialEq)]
pub enum HostError {
    /// Thrown to the script as an `Error`; the script can catch it.
    Error(String),
    /// Thrown to the script as a `TypeError`.
    Type(String),
    /// Thrown to the script as a `RangeError`.
    Range(String),
    /// Thrown to the script as a `SyntaxError`.
    Syntax(String),
    /// Thrown to the script as this value.
    Thrown(Data),
    /// `error`, whose text is a script's own ([`crate::RunError::authored`]).
    Authored(Box<HostError>),
    /// Ends the run with this limit, which a run the function carried on reached. The script cannot
    /// catch it.
    Limit(LimitKind),
    /// Ends the run with [`LimitKind::Host`] and this message. The script cannot catch it.
    Abort(String),
    /// Pauses the run at this call: [`crate::Realm::advance`] returns [`crate::Progress::Paused`],
    /// and the call's result is the value [`crate::Realm::answer`] gives it. A function may return
    /// it only while [`crate::Realm::wait_flag`] is set; otherwise the run ends with an internal
    /// error.
    Wait,
    /// `error`, with a mark the host chose. When the run ends with the exception `error` throws,
    /// or with the limit it ends the run with, [`crate::Realm::error_mark`] gives `mark`. A `catch`
    /// clause that takes the exception drops the mark, so a `throw` of the caught value later
    /// raises it without one; a `finally` block that ends normally keeps it.
    Marked { error: Box<HostError>, mark: u32 },
}

/// A function the host gives a script, with its arguments converted.
pub type HostFunction = Rc<dyn Fn(Vec<Data>) -> Result<Data, HostError>>;

/// The place in the script's code that reads a [`HostItem::SiteGetter`] property: the source tag
/// of that code, as [`crate::Realm::error_tag`] gives one, and the line and column there, counted
/// from 1. A function an earlier script defined keeps its script's tag; code that `eval` or
/// `Function` compiled has [`crate::UNKNOWN_SOURCE`]. A read with none of the script's code
/// running has [`crate::UNKNOWN_SOURCE`] and line and column 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallSite {
    pub source: u32,
    pub line: u32,
    pub column: u32,
}

/// A getter the host gives a script that is told where the code reading it is.
pub type SiteFunction = Rc<dyn Fn(CallSite) -> Result<Data, HostError>>;

/// How one argument of a [`HostItem::Converted`] function is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg {
    /// The string `String(value)` gives.
    Text,
    /// `undefined` as [`Data::Undefined`], any other value as the string `String(value)` gives.
    TextOrUndefined,
    /// The boolean `Boolean(value)` gives.
    Bool,
}

/// How the arguments of a host function are read, and its result given.
#[derive(Clone)]
pub(crate) enum ArgRead {
    /// Each as [`Data`].
    Data,
    DataWithin(DataLimits),
    /// Each as [`Data`], with the result given frozen, as [`HostItem::Value`] gives its value.
    Frozen,
    /// Each as [`Data`], an object or a Symbol refused, for the function another script `engine`
    /// exports as `name`. The function is given the run's fuel and gives back what it left
    /// ([`crate::engines::CallMeter`]).
    Exported {
        engine: Rc<str>,
        name: Rc<str>,
    },
    /// Each as the string `String(value)` gives.
    Text,
    /// One by one as the list says; those past its end are not read.
    Each(Rc<[Arg]>),
    /// None: the function is given the [`CallSite`] of the code that calls it, as three numbers.
    Site,
    /// A member of a host class ([`crate::host_classes`]): `this` first, then each argument as
    /// [`Data`], objects of host classes in them as [`crate::host_ref`] gives them; the objects of
    /// host classes in the result are made from theirs. The arguments of an evaluator
    /// ([`HostItem::Evaluator`]) are read the same way, without a `this`.
    Hosted,
    /// A read of a host property whose reflected type is `File`.
    HostedFileGet,
    /// An assignment to a host property whose reflected type is `File`.
    HostedFileSet,
}

impl ArgRead {
    fn hosted(&self) -> bool {
        matches!(self, Self::Hosted | Self::HostedFileGet | Self::HostedFileSet)
    }
}

/// A member of an object the host adds to the global environment.
#[derive(Clone)]
pub enum HostItem {
    /// A read-only copy of a value.
    Value(Data),
    Function(HostFunction),
    /// A function whose explicit arguments use `limits`. The realm's other crossings keep their
    /// configured limits. The result uses the realm's limits.
    FunctionWithLimits {
        limits: DataLimits,
        function: HostFunction,
    },
    /// A function whose arguments arrive as strings, each the string `String(value)` gives.
    TextFunction(HostFunction),
    /// A function whose arguments arrive converted one by one as the list says. Arguments past the
    /// end of the list are not read and do not reach the function.
    Converted(Vec<Arg>, HostFunction),
    /// A property whose value the function gives each time it is read.
    Getter(HostFunction),
    /// A property whose value the function gives each time it is read, frozen as
    /// [`HostItem::Value`] gives its value.
    FrozenGetter(HostFunction),
    /// A property whose value the function gives each time it is read, given the [`CallSite`] of
    /// the code that reads it.
    SiteGetter(SiteFunction),
    /// A property whose value `get` gives each time it is read, and that `set` is given each value
    /// assigned to it, as its one argument; an error from `set` is thrown to the script.
    Property {
        get: HostFunction,
        set: HostFunction,
    },
    /// A frozen object with these members.
    Object(Vec<(String, HostItem)>),
    /// A function whose host function gives JavaScript source as a string, which then runs as
    /// global code in the realm, as an indirect `eval` runs it, with the run's fuel and limits:
    /// the call gives that code's completion value, and its declarations become globals. A result
    /// that is not a string is the call's result. `end` is called when the source has run,
    /// normally or not. Each source given has the next tag of [`crate::Realm::error_source`],
    /// from 1. `strict_writes`, called after `source`, gives [`crate::Realm::set_strict_writes`]
    /// for that source alone; with `None` it takes the calling code's. With `site`, `source` is
    /// given the [`CallSite`] of the code that calls it first, as the three numbers its source
    /// tag, line and column, and the arguments after them. Each argument arrives as [`Data`], a
    /// `File` as [`crate::file_ref_path`] reads it and an object of a host class as
    /// [`crate::host_ref`] gives it.
    Evaluator {
        source: HostFunction,
        end: Rc<dyn Fn()>,
        strict_writes: Rc<dyn Fn() -> Option<bool>>,
        site: bool,
    },
    /// A read-only property that reads the interpreter's own state.
    Script(ScriptItem),
}

/// The interpreter's own state a host object can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptItem {
    /// The global object itself, with every global the script has made.
    Global,
    /// The last `Error` object thrown in the current run, caught or not, or `null` before one.
    LastError,
    /// The line of the script's code that reads it, counted from 1.
    Line,
    /// The running frames of the script's code, outermost first, one a line as `name:line`: the
    /// global code is `[global]` and a function without a name `[anonymous]`. At most 64 frames
    /// are listed, the innermost ones, after a line `…` when some are left out. A first line
    /// `[name]` names the running script when the realm has its name
    /// ([`crate::Realm::set_script_name`]).
    Stack,
}

enum Step {
    Name(Key),
    Index(u32),
}

/// A value being read: what it has used so far, and where the reader is.
struct Reading {
    limits: DataLimits,
    bytes: usize,
    entries: usize,
    ancestors: Vec<ObjId>,
    path: Vec<Step>,
    function: Rc<str>,
    /// Objects of host classes are read as [`crate::host_ref`] gives them, a `File` or a `Folder` as its
    /// path under [`crate::FILE_REF_KEY`] or [`crate::FOLDER_REF_KEY`], and a plain object that has
    /// one of those keys is refused.
    hosted: bool,
}

impl Reading {
    fn place(&self) -> String {
        let mut s = String::new();
        for step in &self.path {
            match step {
                Step::Index(i) => s.push_str(&format!("[{i}]")),
                Step::Name(k) => {
                    s.push('.');
                    s.push_str(&String::from_utf16_lossy(k));
                }
            }
        }
        s
    }
}

enum Shape {
    Array(u32),
    Plain(Vec<(Key, Prop)>),
}

impl Interp {
    fn data_error(&mut self, r: &Reading, t: ErrorType, what: &str) -> Abrupt {
        let message = format!("{}: argument{} {what}", r.function, r.place());
        self.throw(t, &message)
    }

    fn charge_reading(&mut self, r: &mut Reading, bytes: usize) -> JsResult<()> {
        r.bytes = r.bytes.saturating_add(bytes);
        if r.bytes > r.limits.bytes {
            return Err(self.data_error(r, ErrorType::Range, "is too large"));
        }
        Ok(())
    }

    fn charge_entries(&mut self, r: &mut Reading, n: usize) -> JsResult<()> {
        r.entries = r.entries.saturating_add(n);
        if r.entries > r.limits.entries {
            return Err(self.data_error(r, ErrorType::Range, "has too many entries"));
        }
        Ok(())
    }

    fn read_data(&mut self, v: &Value, r: &mut Reading) -> JsResult<Data> {
        match v {
            Value::Undefined => Ok(Data::Undefined),
            Value::Null => Ok(Data::Null),
            Value::Bool(b) => Ok(Data::Bool(*b)),
            Value::Number(n) if n.is_finite() => Ok(Data::Number(*n)),
            Value::Number(_) => Err(self.data_error(r, ErrorType::Type, "is not a finite number")),
            Value::String(s) => {
                self.charge_reading(r, s.len().saturating_mul(3).saturating_add(2))?;
                Ok(Data::String(s.to_rust_string()))
            }
            Value::Object(id) => self.read_object(*id, r),
            Value::Symbol(_) => Err(self.data_error(r, ErrorType::Type, "is a Symbol, not plain data")),
        }
    }

    /// `v` for a function of another script engine, which takes any number and no object.
    fn read_primitive(&mut self, v: &Value, r: &mut Reading) -> JsResult<Data> {
        match v {
            Value::Object(_) => Err(self.data_error(r, ErrorType::Type, "is an object, and objects cannot pass between script engines")),
            Value::Number(n) => Ok(Data::Number(*n)),
            Value::String(s) => {
                self.charge_reading(r, s.len().saturating_mul(3).saturating_add(2))?;
                Ok(crate::engines::primitive(v).unwrap_or(Data::Undefined))
            }
            v => self.read_data(v, r),
        }
    }

    fn read_object(&mut self, id: ObjId, r: &mut Reading) -> JsResult<Data> {
        self.use_fuel()?;
        if r.ancestors.contains(&id) {
            return Err(self.data_error(r, ErrorType::Type, "refers to itself"));
        }
        if r.ancestors.len() >= r.limits.depth {
            return Err(self.data_error(r, ErrorType::Range, "is nested too deep"));
        }
        // A `File` or a `Folder` reads as its path ([`crate::FILE_REF_KEY`], [`crate::FOLDER_REF_KEY`]).
        if r.hosted
            && let Some(file) = self.file_ref_of(id)?
        {
            let len: usize = match &file {
                Data::Object(items) => items.iter().map(|(_, v)| if let Data::String(p) = v { p.len() } else { 0 }).sum(),
                _ => 0,
            };
            self.charge_reading(r, len.saturating_add(16))?;
            return Ok(file);
        }
        let shape = match &self.object(id)?.class {
            Class::Host(_) if r.hosted => return self.read_host_ref(id, r),
            Class::Host(_) => return Err(self.data_error(r, ErrorType::Type, "is an object of a host class, not plain data")),
            Class::Array { length, .. } => Shape::Array(*length),
            Class::Ordinary | Class::FsEntry(..) => {
                let o = self.object(id)?;
                if o.props.len() > r.limits.entries {
                    return Err(self.data_error(r, ErrorType::Range, "has too many entries"));
                }
                Shape::Plain(o.props.iter().filter(|(_, p)| p.enumerable()).map(|(k, p)| (k.clone(), p.clone())).collect())
            }
            // A host reads plain data without running script, so a proxy, whose traps are script,
            // is refused, as is any other object that is not plain data.
            Class::Proxy(_) => return Err(self.data_error(r, ErrorType::Type, "is a proxy, not plain data")),
            other => {
                let what = format!("is a {}, not plain data", other.name());
                return Err(self.data_error(r, ErrorType::Type, &what));
            }
        };
        // Each Symbol key the scan may visit takes a unit of fuel first.
        let syms = self.object(id)?.syms.as_ref().map_or(0, |m| m.len());
        if syms > 0 {
            crate::regexp_vm::use_fuel_n(self, syms as u64)?;
        }
        if self.object(id)?.syms.as_ref().is_some_and(|m| m.iter().any(|(_, p)| p.enumerable())) {
            return Err(self.data_error(r, ErrorType::Type, "has a Symbol-keyed property, not plain data"));
        }
        r.ancestors.push(id);
        let out = match shape {
            Shape::Array(length) => self.read_array(id, length, r),
            Shape::Plain(props) => self.read_plain(props, r),
        };
        r.ancestors.pop();
        out
    }

    /// The [`crate::host_ref`] of the object of a host class `id`, its key, class name and handle
    /// charged to `r` as the plain data they are before they are copied.
    fn read_host_ref(&mut self, id: ObjId, r: &mut Reading) -> JsResult<Data> {
        let Some((name, len)) = self.host_ref_size(id)? else { return Err(Abrupt::Internal("host object without a class".into())) };
        self.charge_entries(r, len.saturating_add(2))?;
        let key = crate::HOST_REF_KEY.len().saturating_mul(3).saturating_add(8);
        self.charge_reading(r, key.saturating_add(name.saturating_mul(3)).saturating_add(2))?;
        self.host_ref_of(id)?.ok_or_else(|| Abrupt::Internal("host object without a class".into()))
    }

    fn read_array(&mut self, id: ObjId, length: u32, r: &mut Reading) -> JsResult<Data> {
        self.charge_entries(r, length as usize)?;
        let mut items = Vec::with_capacity(length as usize);
        for i in 0..length {
            self.use_fuel()?;
            r.path.push(Step::Index(i));
            let prop = self.object(id)?.props.get(&index_key(i)).cloned();
            let item = match prop {
                Some(Prop::Data { value: Value::Undefined, .. }) | None => Err(self.data_error(r, ErrorType::Type, "is undefined")),
                Some(Prop::Data { value, .. }) => self.read_data(&value, r),
                Some(Prop::Accessor { .. }) => Err(self.data_error(r, ErrorType::Type, "is a getter, not plain data")),
            }?;
            r.path.pop();
            items.push(item);
        }
        Ok(Data::Array(items))
    }

    fn read_plain(&mut self, props: Vec<(Key, Prop)>, r: &mut Reading) -> JsResult<Data> {
        self.charge_entries(r, props.len())?;
        let mut out = Vec::with_capacity(props.len());
        for (k, prop) in props {
            self.use_fuel()?;
            self.charge_reading(r, k.len().saturating_mul(3).saturating_add(8))?;
            let name = String::from_utf16_lossy(&k);
            if r.hosted && (name == crate::HOST_REF_KEY || name == crate::FILE_REF_KEY || name == crate::FOLDER_REF_KEY) {
                return Err(self.data_error(r, ErrorType::Type, "is not plain data"));
            }
            r.path.push(Step::Name(k));
            let item = match prop {
                // A property holding `undefined` reads as one left out.
                Prop::Data { value: Value::Undefined, .. } => None,
                Prop::Data { value, .. } => Some(self.read_data(&value, r)?),
                Prop::Accessor { .. } => return Err(self.data_error(r, ErrorType::Type, "is a getter, not plain data")),
            };
            r.path.pop();
            if let Some(item) = item {
                out.push((name, item));
            }
        }
        Ok(Data::Object(out))
    }

    /// A host value as a JavaScript value, `frozen` when a script may not change it. A value
    /// deeper or longer than the limits throws a `RangeError`.
    pub(crate) fn write_data(&mut self, d: Data, depth: usize, frozen: bool) -> JsResult<Value> {
        if depth > self.data_limits.depth {
            return Err(self.throw(ErrorType::Range, "a host value is nested too deep"));
        }
        // A host member's `File` or `Folder` ([`crate::file_ref`], [`crate::folder_ref`]).
        if self.write_hosted
            && let Data::Object(items) = &d
            && let [(k, Data::String(path))] = items.as_slice()
            && (k == crate::FILE_REF_KEY || k == crate::FOLDER_REF_KEY)
        {
            return self.write_fs_ref(path, k == crate::FOLDER_REF_KEY);
        }
        Ok(match d {
            Data::Undefined => Value::Undefined,
            Data::Null => Value::Null,
            Data::Bool(b) => Value::Bool(b),
            Data::Number(n) => Value::Number(n),
            Data::String(s) => {
                let bytes = string_bytes(s.encode_utf16().count());
                self.reserve_heap(bytes)?;
                self.heap.bytes = self.heap.bytes.saturating_add(bytes);
                Value::str(&s)
            }
            Data::Units(units) => {
                let bytes = string_bytes(units.len());
                self.reserve_heap(bytes)?;
                self.heap.bytes = self.heap.bytes.saturating_add(bytes);
                Value::String(crate::value::Str::from_units(units))
            }
            Data::Array(items) => {
                self.write_container(items.into_iter().enumerate().map(|(i, d)| (Slot::Index(i), d)).collect(), true, depth, frozen)?
            }
            Data::Object(items) if self.write_hosted && matches!(items.as_slice(), [(k, _)] if k == crate::HOST_REF_KEY) => {
                self.write_host_ref(&Data::Object(items))?
            }
            Data::Object(items) => self.write_container(items.into_iter().map(|(k, d)| (Slot::Name(k), d)).collect(), false, depth, frozen)?,
        })
    }

    fn write_container(&mut self, items: Vec<(Slot, Data)>, array: bool, depth: usize, frozen: bool) -> JsResult<Value> {
        if items.len() > self.data_limits.entries {
            return Err(self.throw(ErrorType::Range, "a host value has too many entries"));
        }
        let flags = if frozen { ENUMERABLE } else { crate::heap::OPEN };
        self.reserve_heap(OBJECT_BYTES.saturating_add(PROP_BYTES.saturating_mul(items.len())))?;
        let id = if array {
            let proto = self.intrinsics.array_proto;
            self.heap.alloc_object(Object::new(Class::Array { length: 0, length_writable: !frozen }, Some(proto)))
        } else {
            self.new_object()
        };
        let mark = self.temp_roots.len();
        self.temp_roots.push(Value::Object(id));
        let mut result = Ok(());
        for (slot, d) in items {
            let name = match slot {
                Slot::Index(i) => index_key(u32::try_from(i).unwrap_or(u32::MAX)),
                Slot::Name(n) => key(&n),
            };
            result = self.write_data(d, depth + 1, frozen).and_then(|value| self.define(id, name, Prop::Data { value, flags }));
            if result.is_err() {
                break;
            }
        }
        self.temp_roots.truncate(mark);
        result?;
        if frozen {
            self.object_mut(id)?.extensible = false;
        }
        Ok(Value::Object(id))
    }

    /// Calls host function `f`: reads its arguments as `how` says, runs it, and gives its result to
    /// the script.
    pub(crate) fn call_data(&mut self, f: &crate::heap::DataFn, name: &Rc<str>, this: &Value, args: &[Value], how: &ArgRead) -> JsResult<Value> {
        // The receiver and the arguments may be held only here (an `apply` of an array-like): they
        // stay rooted while the files sync, the host runs and the assigned File is kept.
        let mark = self.temp_roots.len();
        self.temp_roots.push(this.clone());
        self.temp_roots.extend(args.iter().cloned());
        let r = self.call_data_rooted(f, name, this, args, how);
        self.temp_roots.truncate(mark);
        r
    }

    fn call_data_rooted(&mut self, f: &crate::heap::DataFn, name: &Rc<str>, this: &Value, args: &[Value], how: &ArgRead) -> JsResult<Value> {
        if how.hosted() {
            self.sync_host_files()?;
        }
        let data = match how {
            ArgRead::Site => site_data(self.call_site()),
            how if how.hosted() => self.read_args(name, Some(this), args, how)?,
            _ => self.read_args(name, None, args, how)?,
        };
        // Only the script's own code, in a run that can pause, can wait for a result, and a host
        // class's constructor called with `new` cannot.
        let can_wait = self.own_code() && !self.constructing;
        self.can_wait.set(can_wait);
        let metered = matches!(how, ArgRead::Exported { .. });
        if metered {
            self.meter.fuel.set(self.fuel);
            self.meter.parsed.set(self.source_units);
            self.meter.depth.set(self.reentry.saturating_add(1));
        }
        let result = f(data);
        self.can_wait.set(false);
        if metered {
            self.settle_meter(&result)?;
        }
        if result.is_ok()
            && let Some(id) = this.as_object()
        {
            if matches!(how, ArgRead::HostedFileSet) {
                let file = args.first().cloned().unwrap_or(Value::Undefined);
                self.keep_host_file(id, name.clone(), file)?;
            } else if matches!(how, ArgRead::HostedFileGet)
                && let Class::Host(h) = &self.object(id)?.class
                && let Some((_, file, kept)) = h.files.iter().find(|(n, _, _)| n == name)
                && let Ok(d) = &result
            {
                // The assigned File keeps its identity while the getter still names its file;
                // otherwise the host changed the property, and the getter's value is given.
                let (file, kept, d) = (file.clone(), kept.clone(), d.clone());
                let (same, got) = self.names_file(d, &kept)?;
                if same {
                    return Ok(file);
                }
                self.keep_host_file(id, name.clone(), Value::Undefined)?;
                return match got {
                    Some(got) => Ok(got),
                    None => Ok(Value::Undefined),
                };
            }
        }
        match result {
            Ok(d) if how.hosted() => self.write_hosted(d),
            Ok(d) => self.write_data(d, 0, matches!(how, ArgRead::Frozen)),
            Err(HostError::Wait) if can_wait => {
                self.waiting = true;
                self.waiting_hosted = how.hosted();
                self.pause.set(true);
                Ok(Value::Undefined)
            }
            Err(HostError::Wait) => Err(Abrupt::Internal(format!("{name} waited for its result where the run cannot pause"))),
            Err(e) => Err(self.host_error(e)?),
        }
    }

    fn keep_host_file(&mut self, id: ObjId, name: Rc<str>, file: Value) -> JsResult<()> {
        let path = match file.as_object() {
            Some(file) => crate::file_classes::file_path(self, file)?,
            None => None,
        };
        let Class::Host(h) = &self.object(id)?.class else { return Ok(()) };
        let before = h.files.iter().find(|(n, _, _)| n == &name).map_or(0, |(n, _, p)| PROP_BYTES + n.len() + p.len());
        let after = path.as_ref().map_or(0, |p| PROP_BYTES + name.len() + p.len());
        if after > before {
            self.reserve_heap(after - before)?;
        }
        self.heap.bytes = self.heap.bytes.saturating_sub(before).saturating_add(after);
        if let Class::Host(h) = &mut self.object_mut(id)?.class {
            h.files.retain(|(n, _, _)| n != &name);
            if let Some(path) = path {
                h.files.push((name, file, path));
            }
        }
        if after > 0 && !self.host_file_objects.contains(&id) {
            self.host_file_objects.push(id);
        } else if after == 0 && matches!(&self.object(id)?.class, Class::Host(h) if h.files.is_empty()) {
            self.host_file_objects.retain(|&kept| kept != id);
        }
        Ok(())
    }

    /// Whether the host's value `d` is a File for `path`, compared as the File the script receives
    /// for it; with the File made to compare it, when one was made.
    fn names_file(&mut self, d: Data, path: &str) -> JsResult<(bool, Option<Value>)> {
        if crate::file_ref_path(&d) == Some(path) {
            return Ok((true, None));
        }
        let got = self.write_hosted(d)?;
        let same = match got.as_object() {
            Some(g) => crate::file_classes::file_path(self, g)?.as_deref() == Some(path),
            None => false,
        };
        Ok((same, Some(got)))
    }

    pub(crate) fn sync_host_files(&mut self) -> JsResult<()> {
        let mut updates = Vec::new();
        let mut untracked = Vec::new();
        for id in self.host_file_objects.clone() {
            self.use_fuel()?;
            let Some(object) = self.heap.object(id) else { continue };
            let Class::Host(h) = &object.class else { continue };
            let class = h.class;
            for (name, file, previous) in &h.files {
                let Some(file_id) = file.as_object() else { continue };
                match crate::file_classes::file_path(self, file_id)? {
                    // An object that is no longer a File (its prototype changed) is not tracked
                    // any more, and the host keeps the path it has.
                    None => untracked.push((id, name.clone())),
                    Some(path) if path != *previous => {
                        if let Some((get, set)) = self.file_accessors(class, name) {
                            updates.push((id, name.clone(), file.clone(), previous.clone(), get, set));
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        for (id, name) in untracked {
            self.keep_host_file(id, name, Value::Undefined)?;
        }
        for (id, name, file, previous, get, set) in updates {
            self.use_fuel()?;
            // A property the host changed since the assignment no longer holds this File: it is
            // not tracked any more, and the host's value stays.
            let this = self.read_args(&name, Some(&Value::Object(id)), &[], &ArgRead::Hosted)?;
            let same = match get(this) {
                Ok(d) => self.names_file(d, &previous).map(|(same, _)| same),
                Err(error) => Err(self.host_error(error).unwrap_or_else(|e| e)),
            };
            match same {
                Ok(true) => {}
                Ok(false) => {
                    self.keep_host_file(id, name, Value::Undefined)?;
                    continue;
                }
                Err(e) => {
                    // A getter that fails stops tracking too, so the error is thrown once.
                    self.keep_host_file(id, name, Value::Undefined)?;
                    return Err(e);
                }
            }
            let data = self.read_args(&name, Some(&Value::Object(id)), std::slice::from_ref(&file), &ArgRead::Hosted)?;
            if let Err(error) = set(data) {
                // The host refused the new path: the File is no longer tracked, so the error is
                // thrown once and a later assignment can replace it.
                self.keep_host_file(id, name, Value::Undefined)?;
                return Err(self.host_error(error)?);
            }
            self.keep_host_file(id, name, file)?;
        }
        Ok(())
    }

    /// Where the innermost frame of the script's code is: its source's tag and the line and column
    /// of the instruction it is running.
    fn call_site(&self) -> CallSite {
        match self.script_frames().last() {
            Some((code, pc, _)) => {
                let (line, column) = code.line_column(pc.saturating_sub(1));
                CallSite { source: code.source.tag, line, column }
            }
            None => CallSite { source: crate::UNKNOWN_SOURCE, line: 0, column: 0 },
        }
    }

    /// Calls evaluator `f` ([`HostItem::Evaluator`]): reads its arguments, runs it, and runs the
    /// source it gives as global code, as an indirect `eval` does, giving that code's completion
    /// value. A result that is not a string is given to the script as it is. `end` is called once
    /// the source has run, normally or not. `strict_writes` gives the source's
    /// [`crate::bytecode::Source::strict_writes`], or `None` for the calling code's. With `site`,
    /// `f` is given the calling code's [`CallSite`] before the arguments.
    pub(crate) fn call_evaluator(
        &mut self,
        f: &crate::heap::DataFn,
        end: &Rc<dyn Fn()>,
        strict_writes: &Rc<dyn Fn() -> Option<bool>>,
        name: &Rc<str>,
        args: &[Value],
        site: bool,
    ) -> JsResult<Value> {
        let caller = site.then(|| self.call_site());
        let mut data = self.read_args(name, None, args, &ArgRead::Hosted)?;
        if let Some(caller) = caller {
            data.splice(0..0, site_data(caller));
        }
        let source = match f(data) {
            Ok(Data::String(source)) => source,
            Ok(d) => return self.write_data(d, 0, false),
            Err(e) => return Err(self.host_error(e)?),
        };
        let writes = strict_writes().unwrap_or_else(|| self.writes_mode());
        self.evaluated = crate::realm::next_tag(self.evaluated);
        let tag = std::mem::replace(&mut self.source_tag, self.evaluated);
        // UTF-8 takes at most 3 bytes for each UTF-16 code unit, so the fuel for a third of the
        // bytes is taken before the source is encoded, and the rest after. A source within the
        // source limit must fit in the heap whole before it is encoded; a longer one is refused as
        // a syntax error when it is encoded.
        let floor = source.len().div_ceil(3);
        let fits = |interp: &mut Self| {
            let units = source.encode_utf16().count();
            if interp.check_source_units(units).is_ok() { interp.reserve_heap(string_bytes(units)) } else { Ok(()) }
        };
        let code = self.prepare_source(floor).and_then(|()| fits(self)).map(|()| {
            let units = self.encode_source(&source);
            let rest = match &units {
                Ok(units) => self.prepare_source(units.len().saturating_sub(floor)),
                Err(_) => Ok(()),
            };
            rest.map(|()| {
                units.and_then(|units| {
                    self.observe_code(&units);
                    self.compile_source_writes(&units, false, writes, crate::bytecode::CodeKind::Eval)
                })
            })
        });
        let code = code.and_then(|c| c);
        self.source_tag = tag;
        let r = match code {
            Ok(Ok(code)) => self.run_global(code, true),
            Ok(Err(e)) => Err(self.compile_error_to_abrupt(e)),
            Err(limit) => Err(limit),
        };
        end();
        r
    }

    /// The arguments of host function `name` as [`Data`], read as `how` says. With `this`, the
    /// first is the object `this` stands for, or `undefined` when it is not an object of a host
    /// class, charged to the same limits as the arguments.
    fn read_args(&mut self, name: &Rc<str>, this: Option<&Value>, args: &[Value], how: &ArgRead) -> JsResult<Vec<Data>> {
        let mut reading = Reading {
            limits: match how {
                ArgRead::DataWithin(limits) => *limits,
                _ => self.data_limits,
            },
            bytes: 0,
            entries: 0,
            ancestors: Vec::new(),
            path: Vec::new(),
            function: name.clone(),
            hosted: how.hosted(),
        };
        let args = match how {
            ArgRead::Each(list) => args.get(..list.len().min(args.len())).unwrap_or(args),
            _ => args,
        };
        let mut data = Vec::with_capacity(args.len() + 1);
        if let Some(this) = this {
            let this = match this {
                Value::Object(o) if self.host_ref_size(*o)?.is_some() => self.read_host_ref(*o, &mut reading)?,
                _ => Data::Undefined,
            };
            data.push(this);
        }
        // A conversion can run the script's own `toString`, which may collect garbage.
        let mark = self.temp_roots.len();
        if !matches!(how, ArgRead::Data | ArgRead::DataWithin(_) | ArgRead::Frozen) && !how.hosted() {
            self.temp_roots.extend(args.iter().cloned());
        }
        let mut read = Ok(());
        for (i, a) in args.iter().enumerate() {
            reading.path.push(Step::Index(u32::try_from(i).unwrap_or(u32::MAX)));
            let d = match how {
                ArgRead::Data
                | ArgRead::DataWithin(_)
                | ArgRead::Frozen
                | ArgRead::Site
                | ArgRead::Hosted
                | ArgRead::HostedFileGet
                | ArgRead::HostedFileSet => self.read_data(a, &mut reading),
                ArgRead::Exported { .. } => self.read_primitive(a, &mut reading),
                ArgRead::Text => self.read_text(a, &mut reading),
                ArgRead::Each(list) => match list.get(i) {
                    Some(Arg::TextOrUndefined) if matches!(a, Value::Undefined) => Ok(Data::Undefined),
                    Some(Arg::Bool) => Ok(Data::Bool(a.truthy())),
                    _ => self.read_text(a, &mut reading),
                },
            };
            match d {
                Ok(d) => data.push(d),
                Err(e) => {
                    read = Err(e);
                    break;
                }
            }
            reading.path.pop();
        }
        self.temp_roots.truncate(mark);
        read?;
        Ok(data)
    }

    pub(crate) fn read_index_args(&mut self, id: ObjId, key: Data, probe: bool) -> JsResult<Vec<Data>> {
        let mut reading = Reading {
            limits: self.data_limits,
            bytes: 0,
            entries: 0,
            ancestors: Vec::new(),
            path: Vec::new(),
            function: Rc::from("host indexer"),
            hosted: true,
        };
        let receiver = self.read_host_ref(id, &mut reading)?;
        match &key {
            Data::String(s) => self.charge_reading(&mut reading, s.encode_utf16().count().saturating_mul(3).saturating_add(2))?,
            Data::Number(_) => {}
            _ => return Err(Abrupt::Internal("a host indexer key is not a number or string".into())),
        }
        let mut args = vec![receiver, key];
        if probe {
            args.push(Data::Bool(true));
        }
        Ok(args)
    }

    /// What host error `e` throws, or the limit it ends the run with. A function that waits
    /// ([`HostError::Wait`]) where its caller does not handle the wait ends the run with an internal
    /// error.
    pub(crate) fn host_error(&mut self, e: HostError) -> JsResult<Abrupt> {
        match e {
            HostError::Wait => Ok(Abrupt::Internal("a host function waited for its result where the run cannot pause".into())),
            HostError::Abort(message) => {
                self.host_abort = Some(message);
                Ok(Abrupt::Limit(LimitKind::Host))
            }
            HostError::Error(message) => self.throw_host(ErrorType::Error, &message),
            HostError::Type(message) => self.throw_host(ErrorType::Type, &message),
            HostError::Range(message) => self.throw_host(ErrorType::Range, &message),
            HostError::Syntax(message) => self.throw_host(ErrorType::Syntax, &message),
            HostError::Thrown(d) => Ok(Abrupt::Throw(self.write_data(d, 0, false)?)),
            HostError::Authored(error) => {
                let abrupt = self.host_error(*error)?;
                if let Abrupt::Throw(Value::Object(o)) = &abrupt {
                    self.object_mut(*o)?.class = Class::Error(None);
                }
                Ok(abrupt)
            }
            HostError::Limit(kind) => Ok(Abrupt::Limit(kind)),
            HostError::Marked { error, mark } => {
                let abrupt = self.host_error(*error)?;
                self.thrown_mark = Some(mark);
                Ok(abrupt)
            }
        }
    }

    /// `v` as the string `String(v)` gives, within the limits of a crossing.
    fn read_text(&mut self, v: &Value, r: &mut Reading) -> JsResult<Data> {
        let s = match v {
            // `String(symbol)` gives `Symbol(description)` (ECMA-262 11th edition, section 21.1.1.1).
            Value::Symbol(k) => match self.descriptive_string(k)? {
                Value::String(s) => s,
                _ => return Err(Abrupt::Internal("a Symbol's descriptive string is not a string".into())),
            },
            _ => self.to_str(v)?,
        };
        self.charge_reading(r, s.len().saturating_mul(3).saturating_add(2))?;
        Ok(Data::String(s.to_rust_string()))
    }

    /// The exception for a host error, charged to the heap.
    fn throw_host(&mut self, t: ErrorType, message: &str) -> JsResult<Abrupt> {
        let bytes = string_bytes(message.encode_utf16().count());
        self.reserve_heap(bytes)?;
        self.heap.bytes = self.heap.bytes.saturating_add(bytes);
        Ok(self.throw(t, message))
    }

    /// Adds the frozen object `name` with `items` to the global environment.
    pub(crate) fn install_host_object(&mut self, name: &str, items: Vec<(String, HostItem)>) -> JsResult<()> {
        let o = self.host_object(name, items)?;
        let global = self.global;
        self.define(global, key(name), Prop::Data { value: Value::Object(o), flags: 0 })
    }

    pub(crate) fn host_object(&mut self, path: &str, items: Vec<(String, HostItem)>) -> JsResult<ObjId> {
        let o = self.new_object();
        let mark = self.temp_roots.len();
        self.temp_roots.push(Value::Object(o));
        let mut result = Ok(());
        for (name, item) in items {
            result = self.install_item(o, path, name, item);
            if result.is_err() {
                break;
            }
        }
        self.temp_roots.truncate(mark);
        result?;
        self.object_mut(o)?.extensible = false;
        Ok(o)
    }

    fn install_item(&mut self, o: ObjId, path: &str, name: String, item: HostItem) -> JsResult<()> {
        let full = format!("{path}.{name}");
        let prop = match item {
            HostItem::Value(d) => Prop::Data { value: self.write_data(d, 0, true)?, flags: ENUMERABLE },
            HostItem::Getter(f) => Prop::Accessor { get: Some(self.host_function(f, &full, ArgRead::Data)), set: None, flags: ENUMERABLE },
            HostItem::FrozenGetter(f) => Prop::Accessor { get: Some(self.host_function(f, &full, ArgRead::Frozen)), set: None, flags: ENUMERABLE },
            HostItem::SiteGetter(f) => {
                let get: HostFunction = Rc::new(move |data| f(read_site(&data)));
                Prop::Accessor { get: Some(self.host_function(get, &full, ArgRead::Site)), set: None, flags: ENUMERABLE }
            }
            HostItem::Property { get, set } => Prop::Accessor {
                get: Some(self.host_function(get, &full, ArgRead::Data)),
                set: Some(self.host_function(set, &full, ArgRead::Data)),
                flags: ENUMERABLE,
            },
            HostItem::Object(items) => Prop::Data { value: Value::Object(self.host_object(&full, items)?), flags: ENUMERABLE },
            HostItem::Function(f) => Prop::Data { value: Value::Object(self.host_function(f, &full, ArgRead::Data)), flags: ENUMERABLE },
            HostItem::FunctionWithLimits { limits, function } => {
                Prop::Data { value: Value::Object(self.host_function(function, &full, ArgRead::DataWithin(limits))), flags: ENUMERABLE }
            }
            HostItem::TextFunction(f) => Prop::Data { value: Value::Object(self.host_function(f, &full, ArgRead::Text)), flags: ENUMERABLE },
            HostItem::Converted(list, f) => {
                Prop::Data { value: Value::Object(self.host_function(f, &full, ArgRead::Each(list.into()))), flags: ENUMERABLE }
            }
            HostItem::Evaluator { source, end, strict_writes, site } => {
                let proto = self.intrinsics.function_proto;
                let func = Func::Eval { f: source, end, strict_writes, name: full.into(), site };
                let f = self.heap.alloc_object(Object::new(Class::Function(func), Some(proto)));
                Prop::Data { value: Value::Object(f), flags: ENUMERABLE }
            }
            HostItem::Script(item) => match crate::builtins::extensions::getter(item) {
                None => Prop::Data { value: Value::Object(self.global), flags: ENUMERABLE },
                Some((name, f)) => {
                    let get = crate::builtins::accessor_native(self, "get ", name, f, 0)?;
                    Prop::Accessor { get: Some(get), set: None, flags: ENUMERABLE }
                }
            },
        };
        self.define(o, key(&name), prop)
    }

    /// Adds the global function `name` with its arguments converted as `args` says. A script may
    /// replace or delete it, as it may a built-in function.
    pub(crate) fn install_host_function(&mut self, name: &str, args: Vec<Arg>, f: HostFunction) -> JsResult<()> {
        let o = self.host_function(f, name, ArgRead::Each(args.into()));
        let global = self.global;
        self.define(global, key(name), Prop::Data { value: Value::Object(o), flags: crate::heap::HIDDEN })
    }

    pub(crate) fn host_function(&mut self, f: HostFunction, name: &str, read: ArgRead) -> ObjId {
        self.host_function_named(f, name.into(), read)
    }

    /// [`Interp::host_function`] with a `name` that `read` or `f` may share.
    pub(crate) fn host_function_named(&mut self, f: HostFunction, name: Rc<str>, read: ArgRead) -> ObjId {
        let proto = self.intrinsics.function_proto;
        self.heap.alloc_object(Object::new(Class::Function(Func::Data { f, name, read }), Some(proto)))
    }
}

enum Slot {
    Index(usize),
    Name(String),
}

/// `site` as the three numbers [`ArgRead::Site`] gives its function.
fn site_data(site: CallSite) -> Vec<Data> {
    vec![Data::Number(f64::from(site.source)), Data::Number(f64::from(site.line)), Data::Number(f64::from(site.column))]
}

/// The [`CallSite`] that [`site_data`] gave as `data`.
fn read_site(data: &[Data]) -> CallSite {
    let at = |i: usize, missing: u32| match data.get(i) {
        // Each number is a `u32` that `site_data` gave, so the conversion is exact.
        Some(Data::Number(n)) => *n as u32,
        _ => missing,
    };
    CallSite { source: at(0, crate::UNKNOWN_SOURCE), line: at(1, 0), column: at(2, 0) }
}

#[cfg(test)]
mod argument_limit_tests {
    use super::*;

    #[test]
    fn a_binding_argument_budget_does_not_change_other_crossings() {
        let mut realm = crate::Realm::with_options(crate::Options::default(), crate::Limits::default());
        let function: HostFunction = Rc::new(|_| Ok(Data::Bool(true)));
        realm
            .define_host_object(
                "h",
                vec![
                    ("normal".into(), HostItem::Function(function.clone())),
                    ("wide".into(), HostItem::FunctionWithLimits { limits: DataLimits { bytes: 64, ..DataLimits::default() }, function }),
                ],
            )
            .unwrap();
        realm.set_data_limits(DataLimits { bytes: 16, ..DataLimits::default() });
        assert_eq!(realm.run("h.wide('abcdefgh')").unwrap(), crate::JsValue::Bool(true));
        assert_eq!(realm.run("try { h.normal('abcdefgh'); false } catch (e) { e instanceof RangeError }").unwrap(), crate::JsValue::Bool(true));
        assert_eq!(
            realm.run("try { h.wide('abcdefghijklmnopqrstuvwxyz'); false } catch (e) { e instanceof RangeError }").unwrap(),
            crate::JsValue::Bool(true)
        );
    }
}
