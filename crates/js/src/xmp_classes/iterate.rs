//! `XMPMeta.iterator` and the `XMPIterator` objects it makes, each of which holds a [`Walk`].

use std::collections::HashSet;

use super::{
    arg, flags, ids, meta_of, method, namespace, only, property, registry, spend, spend_tree, spend_work, target, this_meta, wrong_object, xmp_error,
};
use crate::heap::{Class, OBJECT_BYTES, ObjId, Object};
use crate::interp::{Abrupt, ErrorType, Interp, JsResult};
use crate::value::Value;
use crate::xmp::walk::{INCLUDE_ALIASES, JUST_CHILDREN, JUST_LEAFNAMES, JUST_LEAFNODES, OMIT_QUALIFIERS, Root, Skip, Walk, Walked, roots};

const OPTIONS: u32 = JUST_CHILDREN | JUST_LEAFNODES | JUST_LEAFNAMES | INCLUDE_ALIASES | OMIT_QUALIFIERS;

/// Is the argument `v` left out? An empty string counts as none.
fn absent(v: &Value) -> bool {
    matches!(v, Value::Undefined | Value::Null) || matches!(v, Value::String(s) if s.len() == 0)
}

/// The root of a walk over the one property the arguments name, `None` when there is none.
fn named_root(i: &mut Interp, o: ObjId, args: &[Value], what: &str) -> JsResult<Option<Root>> {
    let t = target(i, o, args, 1, what)?;
    let Some(prop) = meta_of(i, o)?.find(&t.ns, &t.name) else { return Ok(None) };
    let name = t.path.get(..t.path.find(['/', '[']).unwrap_or(t.path.len())).unwrap_or("");
    let path = match (name.contains(':'), registry(i)?.prefix_of(&t.given)) {
        (false, Some(prefix)) => format!("{prefix}:{}", t.path),
        _ => t.path,
    };
    let aliased = usize::from(t.form.step().is_some());
    Ok(Some(Root { ns: t.given.into(), path, prop, steps: t.steps, aliased }))
}

pub(super) fn iterator(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.iterator";
    let o = this_meta(i, &this, what)?;
    let options = flags(i, &arg(args, 0), what)?;
    only(i, options, OPTIONS, what)?;
    let (ns, name) = (arg(args, 1), arg(args, 2));
    let named = !absent(&name);
    if named && absent(&ns) {
        return Err(i.throw(ErrorType::Error, &format!("{what}: a property name needs a namespace")));
    }
    let roots = if named {
        named_root(i, o, args, what)?.into_iter().collect()
    } else {
        let ns = if absent(&ns) { None } else { Some(namespace(i, &ns, what)?) };
        let held = meta_of(i, o)?.props.iter().map(|p| 128 + p.ns.len() + p.name.len()).sum::<usize>();
        let held = held.saturating_add(i.xmp.as_ref().map_or(0, |c| c.aliases.bytes()));
        spend(i, held.saturating_mul(2))?;
        i.reserve_heap(held)?;
        let Some(c) = i.xmp.as_ref() else { return Err(Abrupt::Internal("ExternalObject is not installed".into())) };
        let aliases = (options & INCLUDE_ALIASES != 0).then_some(&c.aliases);
        roots(meta_of(i, o)?, ns.as_deref(), aliases, &c.registry).map_err(|e| xmp_error(i, what, e, ""))?
    };
    // The walk holds its roots and one copy of each property they lead to, which an alias shares.
    let held = roots.iter().map(Root::heap_bytes).sum::<usize>();
    let copied = {
        let m = meta_of(i, o)?;
        let mut counted = HashSet::with_capacity(roots.len());
        let visited = roots.iter().filter(|r| counted.insert(r.prop)).filter_map(|r| m.props.get(r.prop));
        visited.map(crate::xmp::Prop::heap_bytes).sum::<usize>()
    };
    let copied = copied.saturating_add(held);
    spend(i, copied.saturating_mul(2))?;
    i.reserve_heap(OBJECT_BYTES.saturating_add(copied))?;
    let removals = registry(i)?.removals();
    let walk = Walk::new(meta_of(i, o)?, roots, removals, options, named);
    let bytes = walk.heap_bytes();
    let proto = ids(i)?.iterator_proto;
    i.reserve_heap(OBJECT_BYTES.saturating_add(bytes))?;
    let made = i.heap.alloc_object(Object::new(Class::XmpIterator(Box::new(walk)), Some(proto)));
    i.heap.bytes = i.heap.bytes.saturating_add(bytes);
    Ok(Value::Object(made))
}

fn walk_of<'i>(i: &'i mut Interp, this: &Value, what: &str) -> JsResult<&'i mut Walk> {
    let found = this.as_object().filter(|&o| matches!(i.heap.object(o).map(|ob| &ob.class), Some(Class::XmpIterator(_))));
    let Some(o) = found else { return Err(wrong_object(i, what, "XMPIterator")) };
    match i.heap.object_mut(o).map(|ob| &mut ob.class) {
        Some(Class::XmpIterator(walk)) => Ok(walk),
        _ => Err(Abrupt::Internal("an XMPIterator lost its walk".into())),
    }
}

fn next(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPIterator.next";
    loop {
        let removals = registry(i)?.removals();
        let work = walk_of(i, &this, what)?.work(removals);
        spend_tree(i, work)?;
        let cost = walk_of(i, &this, what)?.cost();
        spend_work(i, cost.lookups)?;
        i.reserve_heap(cost.room.saturating_add(work.saturating_mul(2)))?;
        let walked = {
            let Some(o) = this.as_object() else { return Err(wrong_object(i, what, "XMPIterator")) };
            let (Some(c), Some(Class::XmpIterator(walk))) = (i.xmp.as_ref(), i.heap.object_mut(o).map(|ob| &mut ob.class)) else {
                return Err(Abrupt::Internal("an XMPIterator lost its walk".into()));
            };
            let before = walk.heap_bytes();
            let walked = walk.step(&c.registry);
            let after = walk.heap_bytes();
            i.heap.bytes = i.heap.bytes.saturating_add(after).saturating_sub(before);
            walked
        };
        match walked {
            Ok(Walked::Moved) => {}
            Ok(Walked::End) => return Ok(Value::Null),
            Ok(Walked::Found(found)) => {
                spend(i, found.text.as_ref().map_or(0, String::len).saturating_mul(4))?;
                return property(i, &found.ns, &found.path, found.text.as_deref(), found.options, &found.locale);
            }
            Err(e) => return Err(xmp_error(i, what, e, "of the property")),
        }
    }
}

fn skip_siblings(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    walk_of(i, &this, "XMPIterator.skipSiblings")?.skip(Skip::Siblings);
    Ok(Value::Undefined)
}

fn skip_subtree(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    walk_of(i, &this, "XMPIterator.skipSubtree")?.skip(Skip::Subtree);
    Ok(Value::Undefined)
}

pub(super) fn members(i: &mut Interp, proto: ObjId) -> JsResult<()> {
    method(i, proto, "next", next, 0)?;
    method(i, proto, "skipSiblings", skip_siblings, 0)?;
    method(i, proto, "skipSubtree", skip_subtree, 0)
}
