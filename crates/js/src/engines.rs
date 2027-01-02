//! What script engines share through `export` and `import`
//! ([`crate::Options::engine_statements`]). An engine is a [`Realm`] of its own, so no object
//! passes between two of them: a name's value is copied when it is imported, and an imported
//! function is called in the engine that exports it, with values that are not objects.
//!
//! The host finds the engine a script names ([`EngineLinks`]), and runs a call there with
//! [`Realm::start_call`] and [`Realm::advance`]. The calling run may wait for the result as it does
//! for any host function ([`HostError::Wait`]). Where it cannot, the host runs the call to its end
//! inside the host function. [`CallMeter`] then carries the run's fuel to the call and back.

use std::cell::Cell;
use std::rc::Rc;

use crate::LimitKind;
use crate::heap::{Class, Func};
use crate::host::{ArgRead, Data, HostError};
use crate::interp::Abrupt;
use crate::realm::{Realm, RunError};
use crate::value::Value;

/// The most names one engine exports.
pub const MAX_EXPORTS: usize = 4096;

/// What an engine exports under a name.
#[derive(Clone, Debug, PartialEq)]
pub enum Exported {
    /// A value that is not an object.
    Value(Data),
    /// The importer gets a wrapper that calls the exporting engine by name.
    Function,
    /// An object, a Symbol or a property with a getter, none of which passes between engines.
    Refused,
}

/// The fuel, the count of source parsed and the nesting a call to another engine shares with the run
/// that makes it. They are set as the call is made. The host leaves the fuel the call did not use
/// and the count with what the call parsed.
#[derive(Debug, Default)]
pub struct CallMeter {
    /// The fuel remaining in the run, updated by the host after the call.
    pub fuel: Cell<u64>,
    /// [`Realm::source_parsed`].
    pub parsed: Cell<usize>,
    /// The nested runs under the call, itself included, for [`Realm::start_call`].
    pub depth: Cell<usize>,
}

/// A call to a function another engine exports.
#[derive(Clone, Debug)]
pub struct EngineCall {
    /// The name of the exporting engine.
    pub engine: Rc<str>,
    /// The exported name to look up when the call runs.
    pub name: Rc<str>,
    /// The arguments, none of them an object.
    pub args: Vec<Data>,
    /// The run's shared fuel, source count, and nesting depth.
    pub meter: Rc<CallMeter>,
}

/// Whether the running script may export names.
type MayExport = Rc<dyn Fn() -> Result<(), HostError>>;
/// What an engine exports under a name, or under all its names for `None`.
type Import = Rc<dyn Fn(&str, Option<&str>) -> Result<Vec<(String, Exported)>, HostError>>;
type Call = Rc<dyn Fn(EngineCall) -> Result<Data, HostError>>;

/// How a realm reaches the host's other engines.
#[derive(Clone)]
pub struct EngineLinks {
    /// Checks permission for each name when an `export` statement runs.
    pub export: MayExport,
    /// Looks up exports when an `import` statement runs. A named lookup returns one entry with
    /// that name. A wildcard lookup receives `None` and returns all exports with values.
    pub import: Import,
    /// Runs when an imported function is called. It may return [`HostError::Wait`] while the
    /// calling realm's [`Realm::wait_flag`] is set.
    pub call: Call,
}

impl Realm {
    /// Has the realm's `export` and `import` statements use `links`. Without them the statements
    /// throw.
    pub fn set_engine_links(&mut self, links: EngineLinks) {
        self.interp.engine_links = Some(links);
    }

    /// The names the realm's scripts have exported, in code unit order.
    pub fn exports(&self) -> Vec<String> {
        self.interp.exports.iter().map(|k| String::from_utf16_lossy(k)).collect()
    }

    /// What the realm exports as `name`: the value its global variable has now. `None` for a name
    /// it does not export, or that has no value yet.
    pub fn exported(&self, name: &str) -> Option<Exported> {
        let value = self.interp.exported_value(name)?;
        Some(match value {
            None => Exported::Refused,
            Some(v) if self.interp.is_callable(&v) => Exported::Function,
            Some(v) => primitive(&v).map_or(Exported::Refused, Exported::Value),
        })
    }

    /// The engine and the name of the function the realm exports as `name`, when it imported that
    /// function itself.
    pub fn imported_from(&self, name: &str) -> Option<(Rc<str>, Rc<str>)> {
        let f = self.interp.exported_value(name)??.as_object()?;
        match &self.interp.heap.object(f)?.class {
            Class::Function(Func::Data { read: ArgRead::Exported { engine, name }, .. }) => Some((engine.clone(), name.clone())),
            _ => None,
        }
    }

    /// Begins a run that calls the exported function `name` with `args`, for [`Realm::advance`] to
    /// carry on. The run gets `fuel`, whatever [`Realm::limits`] says, and keeps the count of the
    /// source parsed ([`Realm::set_source_parsed`]) and the rejections noted since
    /// [`Realm::join_run`]. With a `depth` above 0 it counts that many nested runs under it, and none
    /// of its host functions can wait. A depth at or above the re-entry limit ends the call
    /// with [`LimitKind::Reentry`]. A call that cannot begin leaves `fuel` as it is
    /// ([`Realm::fuel_left`]). A built-in function or a proxy runs here, for at most
    /// [`Realm::set_unbroken_fuel`].
    pub fn start_call(&mut self, name: &str, args: Vec<Data>, fuel: u64, depth: usize) -> Result<(), RunError> {
        self.end();
        self.interp.called = true;
        if depth >= self.limits().reentry {
            self.interp.fuel = fuel;
            return self.outcome(Err(Abrupt::Limit(LimitKind::Reentry))).map(drop);
        }
        if let Err(e) = self.reset_run() {
            self.interp.fuel = fuel;
            return Err(e);
        }
        let cap = if depth == 0 { fuel.min(self.unbroken_fuel) } else { fuel };
        let interp = &mut self.interp;
        interp.fuel = cap;
        interp.returned = None;
        interp.reentry = depth;
        // Code the call evaluates is numbered from this tag, which no source has.
        interp.evaluated = crate::realm::next_tag(interp.evaluated);
        self.script_tag = interp.evaluated;
        let r = interp.enter_export(name, args);
        interp.fuel = fuel - (cap - interp.fuel);
        match r {
            Ok(()) => Ok(()),
            Err(Abrupt::Limit(LimitKind::Fuel)) if fuel > cap => self.outcome(Err(Abrupt::Limit(LimitKind::Unbroken))).map(drop),
            Err(e) => self.outcome(Err(e)).map(drop),
        }
    }

    /// What the function of the last run [`Realm::start_call`] began returned, once it has ended;
    /// `None` for an object or a Symbol.
    pub fn returned(&mut self) -> Option<Data> {
        self.interp.returned.take()
    }

    /// What the last run threw, for another engine to throw: a value that is not an object as it
    /// is, and an error with its kind and message. An error of another kind keeps its name in the
    /// message.
    pub fn thrown_error(&mut self) -> HostError {
        let thrown = self.interp.last_thrown.clone();
        if let Some(d) = primitive(&thrown) {
            return HostError::Thrown(d);
        }
        let (name, message) = thrown.as_object().map_or((None, None), |o| self.interp.name_and_message(o, usize::MAX));
        let error = match name.as_deref() {
            Some("TypeError") => HostError::Type(message.unwrap_or_default()),
            Some("RangeError") => HostError::Range(message.unwrap_or_default()),
            Some("SyntaxError") => HostError::Syntax(message.unwrap_or_default()),
            Some("Error") => HostError::Error(message.unwrap_or_default()),
            _ => HostError::Error(self.interp.describe(&thrown)),
        };
        if self.interp.thrown_by_script(&thrown) { HostError::Authored(Box::new(error)) } else { error }
    }

    /// Has the call that waits ([`HostError::Wait`]) fail with `error`, as if its host function had
    /// returned it.
    pub fn answer_error(&mut self, error: HostError) -> Result<(), RunError> {
        self.take_wait()?;
        let failed = self.interp.host_error(error).and_then(|abrupt| match abrupt {
            Abrupt::Throw(thrown) => self.interp.fail_wait(thrown),
            abrupt => Err(abrupt),
        });
        match failed {
            Ok(()) => Ok(()),
            Err(e) => self.outcome(Err(e)).map(drop),
        }
    }

    /// Sets the fuel the run has left.
    pub fn set_fuel_left(&mut self, fuel: u64) {
        self.interp.fuel = fuel;
    }

    /// Readies this realm for the calls a run of another realm makes ([`Realm::start_call`]): it uses
    /// that realm's flags `pause` and `can_wait` ([`Realm::pause_flag`], [`Realm::wait_flag`]) in
    /// place of its own, and forgets the rejections of its last run.
    pub fn join_run(&mut self, pause: &Rc<Cell<bool>>, can_wait: &Rc<Cell<bool>>) {
        self.interp.pause = pause.clone();
        self.interp.can_wait = can_wait.clone();
        self.interp.end_jobs(false);
    }

    /// Makes the report of unhandled rejections ([`Realm::unhandled_rejections`]) again, for all the
    /// calls since [`Realm::join_run`]: it leaves out a promise that has a handler now.
    pub fn report_rejections(&mut self) {
        // The host has moved the last call's source maps to its kept maps.
        self.script_tag = crate::UNKNOWN_SOURCE;
        self.rejections = self.interp.unhandled();
    }

    /// How many UTF-16 code units of source the run has parsed, of the
    /// [`crate::Options::max_source_units`] it may.
    pub fn source_parsed(&self) -> usize {
        self.interp.source_units
    }

    /// Sets what [`Realm::source_parsed`] gives, to count what another realm parsed for the run.
    pub fn set_source_parsed(&mut self, units: usize) {
        self.interp.source_units = units;
    }
}

/// `v` for another engine; `None` for an object or a Symbol.
pub(crate) fn primitive(v: &Value) -> Option<Data> {
    Some(match v {
        Value::Undefined => Data::Undefined,
        Value::Null => Data::Null,
        Value::Bool(b) => Data::Bool(*b),
        Value::Number(n) => Data::Number(*n),
        Value::String(s) => {
            let units = s.flat();
            String::from_utf16(&units).map_or_else(|_| Data::Units(units.to_vec()), Data::String)
        }
        Value::Object(_) | Value::Symbol(_) => return None,
    })
}
