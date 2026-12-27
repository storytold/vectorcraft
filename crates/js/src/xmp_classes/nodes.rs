//! The members of `XMPMeta` that reach inside a property's value: structure fields, qualifiers, and
//! the paths that lead to them. A member reads the property into a [`Tree`], and one that changes it
//! puts the whole changed value back, so a call that throws changes nothing.

use super::{
    Target, arg, change_counted, flags, meta_of, namespace, not_alt_text, not_array, not_handled, not_simple, only, out_of_range, property, registry,
    set_lang, spend, spend_tree, spend_work, target, text, this_meta, xml_text, xmp_error,
};
use crate::heap::ObjId;
use crate::interp::{Abrupt, ErrorType, HeldBytes, Interp, JsResult};
use crate::value::Value;
use crate::xmp::path::{checked, local_name};
use crate::xmp::tree::{Data, Fault, New, Tree, position};
use crate::xmp::{self, Form, Item, Prop, Step, XmpError};

/// The options a new value can have.
pub(super) const NEW_VALUE: u32 = xmp::PROP_IS_ARRAY | xmp::ARRAY_IS_ORDERED | xmp::ARRAY_IS_ALTERNATIVE | xmp::PROP_IS_STRUCT;

/// The exception for `fault`, which `what` met at the path `path`.
pub(super) fn faulted(i: &mut Interp, what: &str, path: &str, fault: Fault) -> Abrupt {
    let wrong = match fault {
        Fault::NotArray => return not_array(i, what, path),
        Fault::NotSimple => return not_simple(i, what, path),
        Fault::NotAltText => return not_alt_text(i, what, path),
        Fault::Range(index) => return out_of_range(i, what, index),
        Fault::Kept => return not_handled(i, what, path),
        Fault::NotStruct => "is not a structure",
        Fault::NotField => "is not the field of a structure",
        Fault::Missing => "does not exist",
    };
    let path = super::shown(path);
    i.throw(ErrorType::Error, &format!("{what}: {path} {wrong}"))
}

/// The value a member makes from its value argument and the options `options`: an array or a
/// structure takes no value, and a simple value that is `null` or `undefined` is empty.
pub(super) fn new_value(i: &mut Interp, value: &Value, options: u32, what: &str) -> JsResult<New> {
    only(i, options, NEW_VALUE, what)?;
    let none = matches!(value, Value::Undefined | Value::Null);
    if options == 0 {
        return Ok(New::Text(if none { String::new() } else { xml_text(i, value, what)? }));
    }
    if !none {
        let v = text(i, value)?;
        return Err(not_handled(i, what, &v));
    }
    match options {
        xmp::PROP_IS_STRUCT => Ok(New::Struct),
        o if o & xmp::PROP_IS_STRUCT != 0 => Err(not_handled(i, what, &format!("0x{o:X}"))),
        o => Ok(New::Array(Form::from_options(o))),
    }
}

/// The property at `at` of `o`.
pub(super) fn prop_at(i: &Interp, o: ObjId, at: usize) -> JsResult<&Prop> {
    meta_of(i, o)?.props.get(at).ok_or_else(|| Abrupt::Internal("an XMPMeta lost a property".into()))
}

/// The property at `at` of `o` as a tree in which `steps` are to be followed, or why its value is not
/// read into one.
fn read_tree(i: &mut Interp, o: ObjId, at: usize, steps: &[Step]) -> JsResult<Result<Tree, XmpError>> {
    let bytes = prop_at(i, o, at)?.heap_bytes();
    spend_tree(i, bytes)?;
    let cost = match Tree::cost_to(&prop_at(i, o, at)?.value, steps) {
        Ok(cost) => cost,
        Err(e) => return Ok(Err(e)),
    };
    spend_work(i, cost.lookups)?;
    i.reserve_heap(cost.room)?;
    Ok(Tree::from_value(&prop_at(i, o, at)?.value))
}

/// The property at `at` of `o` as a tree in which `steps` are to be followed, `None` when it is too
/// large to be read by part.
pub(super) fn tree_within(i: &mut Interp, o: ObjId, at: usize, steps: &[Step], what: &str) -> JsResult<Option<Tree>> {
    match read_tree(i, o, at, steps)? {
        Ok(tree) => Ok(Some(tree)),
        Err(XmpError::TooLarge) => Ok(None),
        Err(e) => Err(xmp_error(i, what, e, "")),
    }
}

/// [`read_tree`], throwing when the value is not read.
pub(super) fn tree_at(i: &mut Interp, o: ObjId, at: usize, steps: &[Step], what: &str) -> JsResult<Tree> {
    read_tree(i, o, at, steps)?.map_err(|e| xmp_error(i, what, e, ""))
}

/// A copy of the node `t` names, `None` when there is no such node.
pub(super) fn copy(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<Option<Tree>> {
    let Some(at) = meta_of(i, o)?.find(&t.ns, &t.name) else { return Ok(None) };
    let Some((mut tree, steps)) = reach(i, o, at, t, what)? else { return Ok(None) };
    let found = tree.find_mut(steps).and_then(|node| match node {
        Some(Tree { data: Data::Kept { .. }, .. }) => Err(Fault::Kept),
        node => Ok(node.map(|node| std::mem::replace(node, Tree::leaf(String::new(), false)))),
    });
    found.map_err(|fault| faulted(i, what, &t.path, fault))
}

/// The tree that has the node `t` names and the steps to the node in it. The tree is the property at
/// `at` of `o`, or one item of an array of simple items, which is read without the others however long
/// the array is. `None` when there is no such item.
fn reach<'t>(i: &mut Interp, o: ObjId, at: usize, t: &'t Target, what: &str) -> JsResult<Option<(Tree, &'t [Step])>> {
    let (xmp::Value::Array { items, .. }, Some((step @ (Step::Item(_) | Step::Lang(_)), rest))) = (&prop_at(i, o, at)?.value, t.steps.split_first())
    else {
        return Ok(Some((tree_at(i, o, at, &t.steps, what)?, &t.steps)));
    };
    // Counting the languages visits each item, and a search compares them. A position is not searched for.
    let scanned = match step {
        Step::Lang(_) => {
            items.iter().map(|item| std::mem::size_of::<Item>() + item.lang.as_ref().map_or(0, String::len)).fold(0, usize::saturating_add)
        }
        _ => 0,
    };
    spend(i, scanned)?;
    let Some(item) = Tree::simple_item(&prop_at(i, o, at)?.value, step) else { return Ok(None) };
    let copied = item.text.len() + item.lang.as_ref().map_or(0, String::len);
    spend(i, copied)?;
    // The caller copies the text again beside the tree.
    i.reserve_heap(copied.saturating_mul(2).saturating_add(2 * std::mem::size_of::<Tree>()))?;
    let item = Tree::part(&prop_at(i, o, at)?.value, std::slice::from_ref(step)).map_err(|e| xmp_error(i, what, e, ""))?;
    Ok(item.map(|tree| (tree, rest)))
}

/// What `f` gives for the node `t` names, `None` when there is no such node.
pub(super) fn read<T>(i: &mut Interp, o: ObjId, t: &Target, what: &str, f: impl FnOnce(&Tree) -> Result<T, Fault>) -> JsResult<Option<T>> {
    let Some(at) = meta_of(i, o)?.find(&t.ns, &t.name) else { return Ok(None) };
    let Some((tree, steps)) = reach(i, o, at, t, what)? else { return Ok(None) };
    match tree.find(steps).and_then(|node| node.map(f).transpose()) {
        Ok(found) => Ok(found),
        Err(fault) => Err(faulted(i, what, &t.path, fault)),
    }
}

/// Is there a node `t` names? A step that the value there cannot have leads to none.
pub(super) fn exists(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<Value> {
    let Some(at) = meta_of(i, o)?.find(&t.ns, &t.name) else { return Ok(Value::Bool(false)) };
    if t.steps.is_empty() {
        return Ok(Value::Bool(true));
    }
    let Some((tree, steps)) = reach(i, o, at, t, what)? else { return Ok(Value::Bool(false)) };
    match tree.find(steps) {
        Ok(found) => Ok(Value::Bool(found.is_some())),
        Err(Fault::Kept) => Err(not_handled(i, what, &t.path)),
        Err(_) => Ok(Value::Bool(false)),
    }
}

/// Is there no node `t` names in the property at `at` of `o`? No when the property cannot be read by
/// part, since that does not tell.
pub(super) fn is_missing(i: &mut Interp, o: ObjId, at: usize, t: &Target, what: &str) -> JsResult<bool> {
    let by_item = matches!(t.steps.first(), Some(Step::Item(_) | Step::Lang(_)));
    if t.steps.is_empty() || (by_item && matches!(prop_at(i, o, at)?.value, xmp::Value::Array { .. })) {
        return Ok(!matches!(exists(i, o, t, what)?, Value::Bool(true)));
    }
    let Some(tree) = tree_within(i, o, at, &t.steps, what)? else { return Ok(false) };
    Ok(match tree.find(&t.steps) {
        Ok(found) => found.is_none(),
        Err(fault) => !matches!(fault, Fault::Kept),
    })
}

/// Changes the property `t` names with `f`, which says whether it changed anything. `f` is given the
/// property's tree and whether the node `t` names is new: with `make`, a property that does not
/// exist is made, and so is the array item an alias stands for.
fn edit(i: &mut Interp, o: ObjId, t: &Target, what: &str, make: bool, f: impl FnOnce(&mut Tree, bool) -> Result<bool, Fault>) -> JsResult<()> {
    edit_within(i, o, t, what, make, |_| 0, f)
}

/// [`edit`] for a change that copies more than the one text it is given: `room` gives the bytes `f`
/// takes for the tree as it is.
pub(super) fn edit_within(
    i: &mut Interp,
    o: ObjId,
    t: &Target,
    what: &str,
    make: bool,
    room: impl FnOnce(&Tree) -> usize,
    f: impl FnOnce(&mut Tree, bool) -> Result<bool, Fault>,
) -> JsResult<()> {
    let at = meta_of(i, o)?.find(&t.ns, &t.name);
    let mut tree = match (at, t.form.array()) {
        (Some(at), _) => tree_at(i, o, at, &t.steps, what)?,
        (None, _) if !make => return Ok(()),
        (None, Some(form)) => Tree::array(form, Vec::new()),
        (None, None) => Tree::fresh(t.steps.first()).map_err(|fault| faulted(i, what, &t.path, fault))?,
    };
    let room = room(&tree);
    if room != 0 {
        spend(i, room)?;
        // The change is made beside the tree.
        i.reserve_heap(room.saturating_add(tree.heap_bytes()))?;
    }
    // The steps an alias leads through come first.
    let alias = t.form.step().filter(|_| make);
    let fresh = match &alias {
        Some(step) => tree.add_alias_item(step, t.steps.get(1)),
        None => Ok(at.is_none()),
    };
    let changed = fresh.and_then(|fresh| f(&mut tree, fresh && t.steps.len() == usize::from(alias.is_some())));
    if !changed.map_err(|fault| faulted(i, what, &t.path, fault))? {
        return Ok(());
    }
    // The value made from the tree is held beside it.
    spend_tree(i, tree.heap_bytes())?;
    i.reserve_heap(tree.heap_bytes().saturating_add(tree.value_room()))?;
    let value = tree.to_value(&t.ns, &t.name, registry(i)?).map_err(|e| xmp_error(i, what, e, &t.path))?;
    let prop = Prop { ns: t.ns.as_str().into(), name: t.name.clone(), value };
    let added = prop.heap_bytes();
    spend_tree(i, added)?;
    let removed = at.and_then(|at| meta_of(i, o).ok()?.props.get(at)).map_or(0, Prop::heap_bytes);
    change_counted(i, o, added, Some((removed, added)), |m, _| match at.and_then(|at| m.props.get_mut(at)) {
        Some(old) => old.value = prop.value,
        None => m.props.push(prop),
    })
}

/// Sets the node `t` names to `new`, making it when there is none.
pub(super) fn put(i: &mut Interp, o: ObjId, t: &Target, new: New, what: &str) -> JsResult<Value> {
    edit(i, o, t, what, true, |tree, fresh| {
        let (node, made) = tree.make(&t.steps)?;
        node.put(new, made || fresh)
    })?;
    Ok(Value::Undefined)
}

/// Takes out the node `t` names, which is not a whole property; one that is not there is left.
pub(super) fn remove(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<Value> {
    edit(i, o, t, what, false, |tree, _| tree.remove(&t.steps))?;
    Ok(Value::Undefined)
}

/// The `XMPProperty` of the node `t` names, with the path `t.path`, `undefined` when there is none.
pub(super) fn node_property(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<Value> {
    let qualifier = matches!(t.steps.last(), Some(Step::Qual { .. }));
    let found = read(i, o, t, what, |n| Ok((n.text().map(str::to_string), n.options_as(qualifier), n.lang().unwrap_or("").to_string())))?;
    let Some((value, options, locale)) = found else { return Ok(Value::Undefined) };
    spend(i, value.as_ref().map_or(0, String::len).saturating_mul(4))?;
    property(i, &t.given, &t.path, value.as_deref(), options, &locale)
}

/// The `XMPProperty` of the whole property at `at`, whose value has a language. The language of a
/// value that is not read by part is left empty.
pub(super) fn whole_property(i: &mut Interp, o: ObjId, at: usize, ns: &str, path: &str) -> JsResult<Value> {
    let locale = read_tree(i, o, at, &[])?.ok().and_then(|tree| tree.lang().map(str::to_string)).unwrap_or_default();
    let value = &prop_at(i, o, at)?.value;
    let (options, bytes) = (value.options(), value.text().map_or(0, str::len));
    spend(i, bytes.saturating_mul(4))?;
    i.reserve_heap(bytes)?;
    let text = prop_at(i, o, at)?.value.text().map(str::to_string);
    property(i, ns, path, text.as_deref(), options, &locale)
}

// ---- arrays inside a value ----

/// How many items the array `t` names has, 0 when there is none.
pub(super) fn count(i: &mut Interp, o: ObjId, t: &Target, what: &str) -> JsResult<usize> {
    Ok(read(i, o, t, what, |n| Ok(n.items()?.len()))?.unwrap_or(0))
}

/// The `XMPProperty` of the item at `index` of the array `t` names, `undefined` when there is none.
pub(super) fn item_property(i: &mut Interp, o: ObjId, t: &Target, index: i64, what: &str) -> JsResult<Value> {
    let found = read(i, o, t, what, |n| {
        let items = n.items()?;
        let item = position(index, items.len()).and_then(|at| Some((at, items.get(at)?)));
        Ok(item.map(|(at, n)| (at + 1, n.text().map(str::to_string), n.options(), n.lang().unwrap_or("").to_string())))
    })?;
    let Some((at, value, options, locale)) = found.flatten() else { return Ok(Value::Undefined) };
    spend(i, value.as_ref().map_or(0, String::len).saturating_mul(4))?;
    property(i, &t.given, &format!("{}[{at}]", t.path), value.as_deref(), options, &locale)
}

/// Inserts `new` into the array `t` names at the position `index`, or at the end with `None`. An
/// array that is not there is made in `form`, when one is given.
pub(super) fn insert(i: &mut Interp, o: ObjId, t: &Target, index: Option<i64>, new: New, form: Option<Form>, what: &str) -> JsResult<()> {
    edit(i, o, t, what, true, |tree, fresh| {
        let node = match form {
            Some(form) => {
                let (node, made) = tree.make(&t.steps)?;
                if made || fresh {
                    node.put(New::Array(form), true)?;
                }
                node
            }
            None => tree.find_mut(&t.steps)?.ok_or(Fault::NotArray)?,
        };
        let items = node.items_mut()?;
        let at = super::insertion(index, items.len()).ok_or(Fault::Range(index.unwrap_or(-1)))?;
        items.insert(at, Tree::from_new(new));
        Ok(true)
    })
}

/// Sets the item at `index` of the array `t` names to `new`, or adds it one past the last.
pub(super) fn set(i: &mut Interp, o: ObjId, t: &Target, index: i64, new: New, what: &str) -> JsResult<()> {
    edit(i, o, t, what, true, |tree, _| {
        let items = tree.find_mut(&t.steps)?.ok_or(Fault::NotArray)?.items_mut()?;
        let next = items.len() + 1;
        match position(index, items.len()) {
            Some(at) => items.get_mut(at).ok_or(Fault::Range(index))?.put(new, false),
            None if usize::try_from(index).is_ok_and(|n| n == next) => {
                items.push(Tree::from_new(new));
                Ok(true)
            }
            None => Err(Fault::Range(index)),
        }
    })
}

/// Deletes the item at `index` of the array `t` names.
pub(super) fn delete(i: &mut Interp, o: ObjId, t: &Target, index: i64, what: &str) -> JsResult<()> {
    if meta_of(i, o)?.find(&t.ns, &t.name).is_none() {
        return Err(out_of_range(i, what, index));
    }
    edit(i, o, t, what, false, |tree, _| {
        let items = tree.find_mut(&t.steps)?.ok_or(Fault::Range(index))?.items_mut()?;
        let at = position(index, items.len()).ok_or(Fault::Range(index))?;
        items.remove(at);
        Ok(true)
    })
}

/// The items of the language alternative `node`, refused when one has a qualifier besides its
/// language.
fn alt_items(node: &Tree) -> Result<Vec<Item>, Fault> {
    let items = node.items()?;
    if !node.is_alt_text() {
        return Err(Fault::NotAltText);
    }
    items.iter().map(Tree::to_item).collect::<Option<Vec<_>>>().ok_or(Fault::Kept)
}

/// The `XMPProperty` `getLocalizedText` gives for the language alternative `t` names.
pub(super) fn alt_text(i: &mut Interp, o: ObjId, t: &Target, (generic, specific): (&str, &str), what: &str) -> JsResult<Value> {
    let found = read(i, o, t, what, |n| {
        let mut items = alt_items(n)?;
        Ok(super::pick_lang(&items, generic, specific).map(|at| items.swap_remove(at)))
    })?;
    let Some(item) = found.flatten() else { return Ok(Value::Undefined) };
    spend(i, item.text.len().saturating_mul(4))?;
    property(i, "", "", Some(&item.text), item.options(), item.lang.as_deref().unwrap_or(""))
}

/// Sets the text of the language alternative `t` names as [`set_lang`] does, making the array when
/// there is none.
pub(super) fn set_alt_text(i: &mut Interp, o: ObjId, t: &Target, (generic, specific): (&str, &str), value: String, what: &str) -> JsResult<()> {
    let each = 64 + value.len() + specific.len();
    // An item and the `x-default` item change, or every item with the text of the `x-default` one.
    let room = |tree: &Tree| {
        let Ok(Some(node)) = tree.find(&t.steps) else { return 2 * each };
        let items = node.items().unwrap_or_default();
        let is_default = |item: &&Tree| super::same_lang(item.lang(), "x-default");
        let changed = match items.iter().find(is_default).map(Tree::text) {
            Some(old) if specific.eq_ignore_ascii_case("x-default") => items.iter().filter(|item| item.text() == old).count().max(2),
            _ => 2,
        };
        changed.saturating_mul(each).saturating_add(node.heap_bytes())
    };
    edit_within(i, o, t, what, true, room, |tree, fresh| {
        let (node, made) = tree.make(&t.steps)?;
        if made || fresh {
            node.put(New::Array(Form::Alt), true)?;
        }
        let mut items = alt_items(node)?;
        set_lang(&mut items, generic, specific, value);
        let xml = xmp::XML.into();
        *node.items_mut()? = items.into_iter().map(|item| Tree::from_item(item, &xml)).collect();
        Ok(true)
    })
}

// ---- structure fields and qualifiers ----

/// The four name arguments of a field or qualifier member: the path of the value and the name of
/// its field, or of its qualifier.
fn member(i: &mut Interp, o: ObjId, args: &[Value], qualifier: bool, what: &str) -> JsResult<Target> {
    let mut t = target(i, o, args, 0, what)?;
    let ns = namespace(i, &arg(args, 2), what)?;
    let name = text(i, &arg(args, 3))?;
    let found = {
        let known = registry(i)?;
        let prefix = known.prefix_of(&ns).unwrap_or("").to_string();
        local_name(&name, &ns, known).and_then(|local| {
            let path = format!("{}{prefix}:{local}", if qualifier { "/?" } else { "/" });
            let step = if qualifier { Step::Qual { ns, name: local } } else { Step::Field { ns, name: local } };
            Ok((checked(step)?, path))
        })
    };
    let (step, path) = found.map_err(|e| xmp_error(i, what, e, &name))?;
    t.held.add(i, xmp::path::steps_bytes(std::slice::from_ref(&step)) + path.len())?;
    t.steps.push(step);
    t.path.push_str(&path);
    Ok(t)
}

fn get_member(i: &mut Interp, this: &Value, args: &[Value], qualifier: bool, what: &str) -> JsResult<Value> {
    let o = this_meta(i, this, what)?;
    let t = member(i, o, args, qualifier, what)?;
    node_property(i, o, &t, what)
}

fn set_member(i: &mut Interp, this: &Value, args: &[Value], qualifier: bool, what: &str) -> JsResult<Value> {
    let o = this_meta(i, this, what)?;
    let t = member(i, o, args, qualifier, what)?;
    let options = flags(i, &arg(args, 5), what)?;
    let new = new_value(i, &arg(args, 4), options, what)?;
    if !qualifier {
        return put(i, o, &t, new, what);
    }
    // A qualifier is set on a value that is there.
    if meta_of(i, o)?.find(&t.ns, &t.name).is_none() {
        return Err(faulted(i, what, &t.path, Fault::Missing));
    }
    edit(i, o, &t, what, false, |tree, _| {
        let (last, value) = t.steps.split_last().ok_or(Fault::Missing)?;
        let (node, made) = tree.find_mut(value)?.ok_or(Fault::Missing)?.make(std::slice::from_ref(last))?;
        node.put(new, made)
    })?;
    Ok(Value::Undefined)
}

fn delete_member(i: &mut Interp, this: &Value, args: &[Value], qualifier: bool, what: &str) -> JsResult<Value> {
    let o = this_meta(i, this, what)?;
    let t = member(i, o, args, qualifier, what)?;
    remove(i, o, &t, what)
}

fn member_exists(i: &mut Interp, this: &Value, args: &[Value], qualifier: bool, what: &str) -> JsResult<Value> {
    let o = this_meta(i, this, what)?;
    let t = member(i, o, args, qualifier, what)?;
    exists(i, o, &t, what)
}

pub(super) fn get_struct_field(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    get_member(i, &this, args, false, "XMPMeta.getStructField")
}

pub(super) fn set_struct_field(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    set_member(i, &this, args, false, "XMPMeta.setStructField")
}

pub(super) fn delete_struct_field(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    delete_member(i, &this, args, false, "XMPMeta.deleteStructField")
}

pub(super) fn does_struct_field_exist(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    member_exists(i, &this, args, false, "XMPMeta.doesStructFieldExist")
}

pub(super) fn get_qualifier(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    get_member(i, &this, args, true, "XMPMeta.getQualifier")
}

pub(super) fn set_qualifier(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    set_member(i, &this, args, true, "XMPMeta.setQualifier")
}

pub(super) fn delete_qualifier(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    delete_member(i, &this, args, true, "XMPMeta.deleteQualifier")
}

pub(super) fn does_qualifier_exist(i: &mut Interp, this: Value, args: &[Value], _: bool) -> JsResult<Value> {
    member_exists(i, &this, args, true, "XMPMeta.doesQualifierExist")
}

// ---- sorting ----

/// `XMPMeta.sort()`: the properties by the prefix of their namespace and then by name, and each value
/// as [`Tree::sort`] does. A value too large to be changed by part keeps its order.
pub(super) fn sort(i: &mut Interp, this: Value, _: &[Value], _: bool) -> JsResult<Value> {
    let what = "XMPMeta.sort";
    let o = this_meta(i, &this, what)?;
    let count = meta_of(i, o)?.props.len();
    let mut values = Vec::new();
    let mut held = HeldBytes::new(i);
    let mut grow = 0usize;
    for at in 0..count {
        if matches!(meta_of(i, o)?.props.get(at).map(|p| &p.value), None | Some(xmp::Value::Simple { .. })) {
            continue;
        }
        let mut tree = match read_tree(i, o, at, &[])? {
            Err(XmpError::TooLarge) => continue,
            read => read.map_err(|e| xmp_error(i, what, e, ""))?,
        };
        // Sorting holds the qualified names, and then the sorted value is held beside the tree.
        spend_tree(i, tree.heap_bytes())?;
        i.reserve_heap(tree.heap_bytes().saturating_add(tree.value_room()))?;
        let known = registry(i)?;
        if tree.sort(known).map_err(|e| xmp_error(i, what, e, ""))? {
            let sorted = {
                let (Some(classes), Some(p)) = (i.xmp.as_ref(), meta_of(i, o)?.props.get(at)) else { continue };
                tree.to_value(&p.ns, &p.name, &classes.registry).map(|value| Prop { ns: std::rc::Rc::clone(&p.ns), name: p.name.clone(), value })
            };
            let prop = match sorted {
                Err(XmpError::TooLarge) => continue,
                sorted => sorted.map_err(|e| xmp_error(i, what, e, ""))?,
            };
            grow = grow.saturating_add(prop.heap_bytes());
            spend_tree(i, prop.heap_bytes())?;
            held.add(i, prop.heap_bytes())?;
            values.push((at, prop));
        }
    }
    let names = meta_of(i, o)?.props.iter().map(|p| 64 + p.name.len()).sum::<usize>();
    spend(i, names.saturating_mul(16))?;
    // The keys and the list of properties sorted by them.
    let keyed = names.saturating_add(count.saturating_mul(xmp::MAX_PREFIX_BYTES + 2 * std::mem::size_of::<Prop>()));
    i.reserve_heap(keyed)?;
    let keys = {
        let (Some(classes), props) = (i.xmp.as_ref(), &meta_of(i, o)?.props) else { return Ok(Value::Undefined) };
        let keys = props.iter().map(|p| Some((classes.registry.prefix_of(&p.ns)?.to_string(), p.name.clone())));
        keys.collect::<Option<Vec<_>>>()
    };
    let Some(keys) = keys else { return Err(xmp_error(i, what, XmpError::NoPrefix, "")) };
    // The change counts the sorted values.
    drop(held);
    super::change(i, o, grow, |m, _| {
        for (at, prop) in values {
            if let Some(old) = m.props.get_mut(at) {
                *old = prop;
            }
        }
        let mut keyed: Vec<_> = keys.into_iter().zip(std::mem::take(&mut m.props)).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        m.props = keyed.into_iter().map(|(_, p)| p).collect();
    })?;
    Ok(Value::Undefined)
}
