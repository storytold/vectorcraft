//! The static members of `XMPMeta` that list and delete namespaces, and those of the realm's
//! aliases ([`crate::xmp::alias`]).

use super::{Classes, arg, flags, ids, namespace, not_handled, record, registry, shown, spend, string, string_of, text, unregistered, xmp_error};
use crate::interp::{Abrupt, ErrorType, HeldBytes, Interp, JsResult};
use crate::value::Value;
use crate::xmp::alias::{Alias, AliasForm, Aliases, Refused};
use crate::xmp::path::local_name;
use crate::xmp::{self, Registry, XmpError};

fn classes(i: &mut Interp) -> JsResult<&mut Classes> {
    i.xmp.as_mut().ok_or_else(|| Abrupt::Internal("ExternalObject is not installed".into()))
}

/// The namespace and name arguments at `at`: a simple name, or one with the prefix of the namespace.
fn name_args(i: &mut Interp, args: &[Value], at: usize, what: &str) -> JsResult<(String, String)> {
    let ns = namespace(i, &arg(args, at), what)?;
    let name = text(i, &arg(args, at + 1))?;
    let local = if ns == xmp::RDF || ns == xmp::XML { Err(XmpError::BadName) } else { local_name(&name, &ns, registry(i)?) };
    match local {
        Ok(local) => Ok((ns, local)),
        Err(e) => Err(xmp_error(i, what, e, &name)),
    }
}

pub(super) fn register_alias(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.registerAlias";
    // Converting an argument can run script code while the names before it are held.
    let mut held = HeldBytes::new(i);
    let (ns, name) = name_args(i, args, 0, what)?;
    held.add(i, ns.len() + name.len())?;
    let (actual_ns, actual) = name_args(i, args, 2, what)?;
    held.add(i, actual_ns.len() + actual.len())?;
    let number = flags(i, &arg(args, 4), what)?;
    let Some(form) = AliasForm::from_number(number) else { return Err(not_handled(i, what, &format!("0x{number:X}"))) };
    // Converting the later arguments can delete a namespace.
    for ns in [&ns, &actual_ns] {
        if registry(i)?.prefix_of(ns).is_none() {
            return Err(unregistered(i, what, ns));
        }
    }
    let alias = Alias { ns: actual_ns, name: actual, form };
    let registered = classes(i)?.aliases.bytes();
    spend(i, registered)?;
    let growth = classes(i)?.aliases.growth(&ns, &name, &alias);
    let growth = match growth {
        Ok(growth) => growth,
        Err(Refused::TooMany) => return Err(xmp_error(i, what, XmpError::TooLarge, "")),
        Err(Refused::Conflict) => {
            let name = shown(&name);
            return Err(i.throw(ErrorType::Error, &format!("{what}: the alias {name} conflicts with an alias registered before")));
        }
    };
    i.reserve_heap(growth)?;
    classes(i)?.aliases.add(ns, name, alias, growth);
    i.heap.bytes = i.heap.bytes.saturating_add(growth);
    Ok(Value::Undefined)
}

pub(super) fn resolve_alias(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (ns, name) = name_args(i, args, 0, "XMPMeta.resolveAlias")?;
    let Some(alias) = classes(i)?.aliases.get(&ns, &name).cloned() else { return Ok(Value::Undefined) };
    let proto = ids(i)?.alias_proto;
    let ns = string(i, &alias.ns)?;
    let name = i.rooted(std::slice::from_ref(&ns), |i| string(i, &alias.name))?;
    let form = Value::Number(f64::from(alias.form.number()));
    record(i, Some(proto), vec![("arrayForm", form), ("name", name), ("namespace", ns)])
}

/// Takes out the aliases `gone` picks.
fn remove(i: &mut Interp, gone: impl Fn(&str, &str, &Alias) -> bool) -> JsResult<()> {
    let held = classes(i)?.aliases.bytes();
    spend(i, held)?;
    let freed = classes(i)?.aliases.remove(gone);
    i.heap.bytes = i.heap.bytes.saturating_sub(freed);
    Ok(())
}

pub(super) fn delete_alias(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let (ns, name) = name_args(i, args, 0, "XMPMeta.deleteAlias")?;
    remove(i, |alias_ns, alias, _| alias_ns == ns && alias == name)?;
    Ok(Value::Undefined)
}

/// `XMPMeta.deleteNamespace`: the namespace's aliases go with it. VectorCraft's own rule: a namespace
/// every realm knows stays, since the packets written use some of them.
pub(super) fn delete_namespace(i: &mut Interp, _: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.deleteNamespace";
    let uri = text(i, &arg(args, 0))?;
    if Registry::is_built_in(&uri) {
        let uri = shown(&uri);
        return Err(i.throw(ErrorType::Error, &format!("{what}: the namespace {uri} cannot be deleted")));
    }
    remove(i, |ns, _, alias| ns == uri || alias.ns == uri)?;
    let freed = registry(i)?.remove(&uri);
    i.heap.bytes = i.heap.bytes.saturating_sub(freed);
    Ok(Value::Undefined)
}

pub(super) fn dump_namespaces(i: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let held = registry(i)?.bytes();
    spend(i, held.saturating_mul(4))?;
    i.reserve_heap(held)?;
    let dump = registry(i)?.dump();
    string_of(i, dump)
}

pub(super) fn dump_aliases(i: &mut Interp, _: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.dumpAliases";
    // Each alias counts more than the text around its names, and its line has two prefixes.
    let held = classes(i)?.aliases.bytes();
    let held = held.saturating_add(classes(i)?.aliases.iter().count() * 2 * xmp::MAX_PREFIX_BYTES);
    spend(i, held.saturating_mul(4))?;
    i.reserve_heap(held)?;
    let c = classes(i)?;
    match Aliases::dump(&c.aliases, &c.registry) {
        Ok(dump) => string_of(i, dump),
        Err(e) => Err(xmp_error(i, what, e, "")),
    }
}
