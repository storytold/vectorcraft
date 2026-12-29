//! The `export` and `import` statements between script engines, and a call another engine makes to
//! a function this one exports ([`crate::engines`]).

use std::rc::Rc;

use super::{Abrupt, ErrorType, Interp, JsResult, internal};
use crate::engines::{EngineCall, EngineLinks, Exported, MAX_EXPORTS};
use crate::heap::{Env, Key, OBJECT_BYTES, Prop, imported_bytes, key, string_bytes};
use crate::host::{ArgRead, Data, HostError, HostFunction};
use crate::value::Value;

const NO_ENGINES: &str = "this script cannot use other script engines";

impl Interp {
    fn links(&mut self) -> JsResult<EngineLinks> {
        match &self.engine_links {
            Some(links) => Ok(links.clone()),
            None => Err(self.throw(ErrorType::Error, NO_ENGINES)),
        }
    }

    pub(super) fn op_engine_export(&mut self, n: u32) -> JsResult<()> {
        let name = self.name(n)?;
        let links = self.links()?;
        if let Err(e) = (links.export)() {
            return Err(self.host_error(e)?);
        }
        if self.exports.contains(&name) {
            return Ok(());
        }
        if self.exports.len() >= MAX_EXPORTS {
            return Err(self.throw(ErrorType::Range, &format!("a script engine exports at most {MAX_EXPORTS} names")));
        }
        let bytes = string_bytes(name.len());
        self.reserve_heap(bytes)?;
        self.heap.bytes = self.heap.bytes.saturating_add(bytes);
        self.exports.insert(name);
        Ok(())
    }

    pub(super) fn op_engine_import(&mut self, engine: u32, name: u32) -> JsResult<()> {
        let (engine, name) = (self.name(engine)?, self.name(name)?);
        let mut entries = self.imported(&engine, Some(&name))?.into_iter();
        let Some((imported, exported)) = entries.next() else { return internal("invalid reply to a named import") };
        if entries.next().is_some() || !imported.encode_utf16().eq(name.iter().copied()) {
            return internal("invalid reply to a named import");
        }
        let v = self.import_value(&engine, &imported, exported)?;
        self.push(v)
    }

    pub(super) fn op_engine_import_all(&mut self, engine: u32) -> JsResult<()> {
        let engine = self.name(engine)?;
        for (name, exported) in self.imported(&engine, None)? {
            self.use_fuel()?;
            let v = self.import_value(&engine, &name, exported)?;
            self.declare_import(&key(&name), v)?;
        }
        Ok(())
    }

    /// What the host gives for the export `name` of `engine`, or for every one with `None`.
    fn imported(&mut self, engine: &Key, name: Option<&Key>) -> JsResult<Vec<(String, Exported)>> {
        let links = self.links()?;
        let name = name.map(|n| String::from_utf16_lossy(n));
        match (links.import)(&String::from_utf16_lossy(engine), name.as_deref()) {
            Ok(list) => Ok(list),
            Err(e) => Err(self.host_error(e)?),
        }
    }

    fn import_value(&mut self, engine: &Key, name: &str, exported: Exported) -> JsResult<Value> {
        let engine = String::from_utf16_lossy(engine);
        match exported {
            Exported::Value(d) => self.write_data(d, 0, false),
            Exported::Refused => {
                Err(self.type_error(&format!("{engine}.{name} is an object, and objects cannot pass between script engines; export its source text")))
            }
            Exported::Function => {
                let call = self.links()?.call;
                let (engine, exported, meter): (Rc<str>, Rc<str>, _) = (engine.into(), name.into(), self.meter.clone());
                self.reserve_heap(OBJECT_BYTES.saturating_add(imported_bytes(&engine, &exported)))?;
                let read = ArgRead::Exported { engine: engine.clone(), name: exported.clone() };
                let shown = exported.clone();
                let f: HostFunction =
                    Rc::new(move |args| call(EngineCall { engine: engine.clone(), name: exported.clone(), args, meter: meter.clone() }));
                Ok(Value::Object(self.host_function_named(f, shown, read)))
            }
        }
    }

    /// Declares the global variable `name` with the value `v`, as a script's `var name = v` does.
    fn declare_import(&mut self, name: &Key, v: Value) -> JsResult<()> {
        if self.global_binding(name).is_some() {
            let ident = String::from_utf16_lossy(name);
            return Err(self.throw(ErrorType::Syntax, &format!("redeclaration of '{ident}'")));
        }
        let mark = self.temp_roots.len();
        self.temp_roots.push(v.clone());
        let global = self.global;
        let throw = self.strict_writes();
        let declared = self
            .declare(self.global_env, name, None, 0)
            .and_then(|()| self.note_global_var(true, name))
            .and_then(|()| self.put(global, name.clone(), v, throw));
        self.temp_roots.truncate(mark);
        declared
    }

    /// The value of the global `let` or `const` `name`, `None` inside for one that is not
    /// initialized; `None` for a name no script declared that way.
    fn global_binding(&self, name: &Key) -> Option<Option<Value>> {
        match self.heap.env(self.global_lex) {
            Some(Env::Decl { bindings, .. }) => bindings.get(name).map(|b| (!b.uninitialized).then(|| b.value.clone())),
            _ => None,
        }
    }

    /// The value of the global variable the engine exports as `name`, `None` inside for a property
    /// with a getter; `None` for a name it does not export or that has no value yet.
    pub(crate) fn exported_value(&self, name: &str) -> Option<Option<Value>> {
        let name = key(name);
        if !self.exports.contains(&name) {
            return None;
        }
        if let Some(value) = self.global_binding(&name) {
            return value.map(Some);
        }
        match self.heap.object(self.global)?.props.get(&name)? {
            Prop::Data { value, .. } => Some(Some(value.clone())),
            Prop::Accessor { .. } => Some(None),
        }
    }

    /// Enters a call to the exported function `name`, with no frame running. A built-in function
    /// runs now, and its result is the run's.
    pub(crate) fn enter_export(&mut self, name: &str, args: Vec<Data>) -> JsResult<()> {
        let Some(f) = self.exported_value(name).flatten().filter(|f| self.is_callable(f)) else {
            return Err(self.type_error(&format!("the engine exports no function named {name}")));
        };
        if args.iter().any(|arg| matches!(arg, Data::Array(_) | Data::Object(_))) {
            return Err(self.type_error("objects cannot pass between script engines"));
        }
        // Each argument stays reachable, and so counted, while the next one is made and the call
        // starts: both can collect.
        let mark = self.temp_roots.len();
        let started = self.write_rooted(args).and_then(|args| self.start_call(f, Value::Undefined, args));
        self.temp_roots.truncate(mark);
        if let Some(v) = started? {
            self.end_with(v);
        }
        Ok(())
    }

    /// The values of `args`, each of them in `temp_roots` too, which the caller cuts back.
    fn write_rooted(&mut self, args: Vec<Data>) -> JsResult<Vec<Value>> {
        let mut values = Vec::with_capacity(args.len());
        for d in args {
            let v = self.write_data(d, 0, false)?;
            self.temp_roots.push(v.clone());
            values.push(v);
        }
        Ok(values)
    }

    /// Has the call that waited throw `thrown`. A built-in that waited with the call fails first. A
    /// stop that failure gives ends the run before the error is thrown.
    pub(crate) fn fail_wait(&mut self, thrown: Value) -> JsResult<()> {
        self.stack.pop();
        if let Some(r) = self.take_resumption() {
            r.fail(self, Some(&thrown))?;
        }
        self.answer_throws = true;
        self.push(thrown)
    }

    /// Takes the call's fuel and source count. If it used all the fuel, the run ends with the
    /// call's limit or with the fuel limit.
    pub(crate) fn settle_meter(&mut self, result: &Result<Data, HostError>) -> JsResult<()> {
        self.source_units = self.meter.parsed.get().max(self.source_units);
        self.fuel = self.meter.fuel.get().min(self.fuel);
        if self.fuel != 0 {
            return Ok(());
        }
        let mut error = result.as_ref().err();
        while let Some(HostError::Marked { error: inner, .. } | HostError::Authored(inner)) = error {
            error = Some(inner.as_ref());
        }
        if matches!(error, Some(HostError::Limit(_) | HostError::Abort(_))) {
            return Ok(());
        }
        Err(Abrupt::Limit(crate::LimitKind::Fuel))
    }
}
