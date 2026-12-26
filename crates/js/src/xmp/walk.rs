//! The walk of an `XMPIterator` over metadata: each property, then its qualifiers, items and fields,
//! depth first.
//!
//! A walk keeps its own copy of the properties it visits, so changes to the metadata do not affect
//! it. It turns one property at a time into a [`Tree`], when it comes to that property. A property too
//! large for a tree is reported, and going into it is [`XmpError::TooLarge`]. The paths have the
//! prefixes that are registered when a step is made.

use std::collections::HashMap;
use std::rc::Rc;

use super::alias::Aliases;
use super::path::{leaf_start, push_step, steps_bytes};
use super::tree::{Cost, Slot, Tree};
use super::{MAX_PREFIX_BYTES, Meta, Prop, Registry, Step, XmpError};

/// Only the children of the property given, or only the top-level properties without one.
pub(crate) const JUST_CHILDREN: u32 = 0x100;
/// Only the nodes with no items and no fields.
pub(crate) const JUST_LEAFNODES: u32 = 0x200;
/// Only the last part of each path.
pub(crate) const JUST_LEAFNAMES: u32 = 0x400;
/// The aliases too, each with the value it leads to.
pub(crate) const INCLUDE_ALIASES: u32 = 0x800;
/// No qualifiers.
pub(crate) const OMIT_QUALIFIERS: u32 = 0x1000;

/// Where a walk begins: a top-level property, an alias or the property a script named.
#[derive(Clone, Debug)]
pub(crate) struct Root {
    /// The namespace and path reported.
    pub(crate) ns: Rc<str>,
    pub(crate) path: String,
    /// The position of the property in [`Walk::props`].
    pub(crate) prop: usize,
    /// The steps from the property to the root.
    pub(crate) steps: Vec<Step>,
    /// How many of `steps`, the first ones, an alias stands for. The path does not have them.
    pub(crate) aliased: usize,
}

impl Root {
    /// The path with the prefixes `registry` has now.
    fn current_path(&self, registry: &Registry) -> Result<String, XmpError> {
        let prefix = registry.prefix_of(&self.ns).ok_or(XmpError::NoPrefix)?;
        let head = self.path.split(['/', '[']).next().unwrap_or(&self.path);
        let name = head.split_once(':').map_or(head, |(_, name)| name);
        let mut path = format!("{prefix}:{name}");
        for step in self.steps.iter().skip(self.aliased) {
            push_step(&mut path, step, registry)?;
        }
        Ok(path)
    }

    /// The estimated bytes the root holds, its steps included.
    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Root>() + self.ns.len() + self.path.len() + steps_bytes(&self.steps)
    }
}

/// What the next step leaves out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Skip {
    #[default]
    Nothing,
    Subtree,
    /// The subtree and the nodes after this one with the same parent; for a top-level property, the
    /// other properties of its namespace.
    Siblings,
}

/// A node the walk is inside.
#[derive(Clone, Debug)]
struct Frame {
    /// The child visited last.
    last: Option<Slot>,
    /// The bytes of the path that lead to the node.
    path: usize,
}

/// The root the walk is inside. `stack` leads from it to the node visited last.
#[derive(Clone, Debug)]
struct Open {
    /// The position of the root in [`Walk::roots`].
    root: usize,
    /// [`Registry::removals`] when `path` was written.
    removals: u64,
    ns: Rc<str>,
    tree: Tree,
    /// `tree` is [`Tree::whole`] for a value too large to be reached by part.
    refused: bool,
    /// The bytes `tree`, which does not change, holds with the namespaces its fields share.
    bytes: usize,
    /// The bytes of the longest text in `tree`.
    longest: usize,
    path: String,
    stack: Vec<Frame>,
}

#[derive(Clone, Debug)]
pub(crate) struct Walk {
    options: u32,
    /// The walk is over one property a script named.
    named: bool,
    props: Vec<Prop>,
    roots: Vec<Root>,
    /// [`Registry::removals`] when the paths of `roots` were written.
    removals: u64,
    next: usize,
    open: Option<Open>,
    skip: Skip,
    /// The bytes held besides those of `open`, and those of `open`.
    fixed: usize,
    held: usize,
}

/// A node the walk reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) ns: Rc<str>,
    pub(crate) path: String,
    pub(crate) text: Option<String>,
    pub(crate) options: u32,
    pub(crate) locale: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Walked {
    Found(Found),
    /// A move that reports nothing.
    Moved,
    End,
}

/// The most bytes of `path`, which has `parts` parts, after it is written again with other prefixes. A
/// quote in a selector can be doubled.
fn renamed_bytes(path: &str, parts: usize) -> usize {
    path.len().saturating_mul(2).saturating_add(parts.saturating_mul(MAX_PREFIX_BYTES + 4))
}

/// Adds the part of the path that leads from `node` to its child in `slot`.
fn push_part(path: &mut String, node: &Tree, slot: Slot, registry: &Registry) -> Result<(), XmpError> {
    match (node.field(slot), slot) {
        (Some(field), Slot::Qual(_)) => path.push_str(&format!("/?{}", field.qualified(registry)?)),
        (Some(field), Slot::Child(_)) => path.push_str(&format!("/{}", field.qualified(registry)?)),
        (None, Slot::Child(n) | Slot::Qual(n)) => path.push_str(&format!("[{}]", n + 1)),
    }
    Ok(())
}

/// The path to the node of `tree` at the end of `stack`, with the prefixes `registry` has now. `tree` is
/// the value of `root`.
fn current_path(root: &Root, tree: &Tree, stack: &mut [Frame], registry: &Registry) -> Result<String, XmpError> {
    let mut path = root.current_path(registry)?;
    let mut node = tree;
    let last = stack.len().saturating_sub(1);
    for (at, frame) in stack.iter_mut().enumerate() {
        frame.path = path.len();
        // The path ends at the last node and does not go into its child.
        if at == last {
            break;
        }
        if let Some((slot, child)) = frame.last.and_then(|slot| Some((slot, node.child(slot)?))) {
            push_part(&mut path, node, slot, registry)?;
            node = child;
        }
    }
    Ok(path)
}

/// The roots of a walk over the properties of `meta`, or over those in `ns`, grouped by namespace in
/// the order the namespaces are first met, with the aliases to them when `aliases` are given.
pub(crate) fn roots(meta: &Meta, ns: Option<&str>, aliases: Option<&Aliases>, registry: &Registry) -> Result<Vec<Root>, XmpError> {
    let within = |uri: &str| ns.is_none_or(|ns| ns == uri);
    let mut order: HashMap<Rc<str>, usize> = HashMap::new();
    let mut found = Vec::new();
    let mut add = |ns: Rc<str>, name: &str, prop: usize, steps: Vec<Step>| -> Result<(), XmpError> {
        let prefix = registry.prefix_of(&ns).ok_or(XmpError::NoPrefix)?;
        let next = order.len();
        let group = *order.entry(Rc::clone(&ns)).or_insert(next);
        found.push((group, Root { path: format!("{prefix}:{name}"), ns, prop, aliased: steps.len(), steps }));
        Ok(())
    };
    for (at, p) in meta.props.iter().enumerate().filter(|(_, p)| within(&p.ns)) {
        add(Rc::clone(&p.ns), &p.name, at, Vec::new())?;
    }
    if let Some(aliases) = aliases {
        let by_name: HashMap<(&str, &str), usize> = meta.props.iter().enumerate().map(|(at, p)| ((&*p.ns, p.name.as_str()), at)).collect();
        for (ns, name, alias) in aliases.iter().filter(|(ns, _, _)| within(ns)) {
            // A property with the alias's own name comes before the alias.
            if !by_name.contains_key(&(ns, name))
                && let Some(&at) = by_name.get(&(alias.ns.as_str(), alias.name.as_str()))
            {
                add(ns.into(), name, at, alias.form.step().into_iter().collect())?;
            }
        }
    }
    found.sort_by_key(|(group, _)| *group);
    Ok(found.into_iter().map(|(_, root)| root).collect())
}

impl Walk {
    /// A walk over `roots`, whose [`Root::prop`] are positions in `meta`. `named` tells a walk over one
    /// property a script named, and `removals` is [`Registry::removals`] when `roots` was made.
    pub(crate) fn new(meta: &Meta, mut roots: Vec<Root>, removals: u64, options: u32, named: bool) -> Walk {
        let mut kept: HashMap<usize, usize> = HashMap::new();
        let mut props = Vec::new();
        for root in &mut roots {
            root.prop = *kept.entry(root.prop).or_insert_with(|| {
                props.extend(meta.props.get(root.prop).cloned());
                props.len().saturating_sub(1)
            });
        }
        let fixed = props.iter().map(Prop::heap_bytes).sum::<usize>() + roots.iter().map(Root::heap_bytes).sum::<usize>();
        Walk { options, named, props, roots, removals, next: 0, open: None, skip: Skip::Nothing, fixed, held: 0 }
    }

    /// The estimated bytes the walk holds.
    pub(crate) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Walk>() + self.fixed + self.held
    }

    pub(crate) fn skip(&mut self, skip: Skip) {
        self.skip = skip;
    }

    /// The bytes of metadata the next step reads, and of the path it writes again when `removals`, the
    /// [`Registry::removals`] now, is not the one the path was written at.
    pub(crate) fn work(&self, removals: u64) -> usize {
        let steps = |root: usize| self.roots.get(root).map_or(0, |root| root.steps.len());
        match (&self.open, self.roots.get(self.next)) {
            (Some(open), _) if open.removals == removals => open.path.len(),
            (Some(open), _) => renamed_bytes(&open.path, 1 + steps(open.root) + open.stack.len()),
            (None, Some(root)) => {
                let renamed = if self.removals == removals { 0 } else { renamed_bytes(&root.path, 1 + root.steps.len()) };
                self.props.get(root.prop).map_or(0, Prop::heap_bytes).saturating_add(renamed)
            }
            (None, None) => 0,
        }
    }

    /// What the next step takes, besides copies of its [`Walk::work`]: a copy of a text of the property
    /// it is in, or what is read of the next property into a tree.
    pub(crate) fn cost(&self) -> Cost {
        if let Some(open) = &self.open {
            return Cost { room: open.longest, lookups: 0 };
        }
        let next = self.roots.get(self.next).and_then(|root| Some((root, self.props.get(root.prop)?)));
        next.and_then(|(root, prop)| Tree::part_cost(&prop.value, &root.steps).ok()).unwrap_or_default()
    }

    /// Moves the walk on by one node. The walk goes on with the next property after an error.
    pub(crate) fn step(&mut self, registry: &Registry) -> Result<Walked, XmpError> {
        self.held = 0;
        let Some(mut open) = self.open.take() else { return self.open_next(registry) };
        match std::mem::take(&mut self.skip) {
            Skip::Nothing => {}
            Skip::Subtree => {
                open.stack.pop();
            }
            Skip::Siblings => {
                open.stack.pop();
                if open.stack.pop().is_none() {
                    while self.roots.get(self.next).is_some_and(|r| r.ns == open.ns) {
                        self.next += 1;
                    }
                }
            }
        }
        let walked = self.visit(&mut open, registry)?;
        if !open.stack.is_empty() {
            self.hold(open);
        }
        Ok(walked)
    }

    fn hold(&mut self, open: Open) {
        self.held = open.bytes + open.path.capacity() + open.stack.capacity() * std::mem::size_of::<Frame>();
        self.open = Some(open);
    }

    /// Goes to the next child of the node the walk is at, or back to its parent.
    fn visit(&self, open: &mut Open, registry: &Registry) -> Result<Walked, XmpError> {
        let depth = open.stack.len();
        let deepest = if self.options & JUST_CHILDREN == 0 { usize::MAX } else { usize::from(self.named) };
        let mut node = &open.tree;
        for frame in open.stack.iter().take(depth.saturating_sub(1)) {
            let Some(child) = frame.last.and_then(|slot| node.child(slot)) else { return Ok(Walked::Moved) };
            node = child;
        }
        let Some(frame) = open.stack.last_mut() else { return Ok(Walked::Moved) };
        let omit = self.options & OMIT_QUALIFIERS != 0;
        // A value with a text has only qualifiers.
        if open.refused && depth <= deepest && !(omit && node.text().is_some()) {
            return Err(XmpError::TooLarge);
        }
        let next = if depth <= deepest { node.next_child(frame.last, omit) } else { None };
        let Some((slot, child)) = next.and_then(|slot| Some((slot, node.child(slot)?))) else {
            open.stack.pop();
            return Ok(Walked::Moved);
        };
        frame.last = Some(slot);
        if open.removals == registry.removals() {
            open.path.truncate(frame.path);
        } else {
            let Some(root) = self.roots.get(open.root) else { return Ok(Walked::Moved) };
            open.path = current_path(root, &open.tree, &mut open.stack, registry)?;
            open.removals = registry.removals();
        }
        push_part(&mut open.path, node, slot, registry)?;
        let walked = self.report((child, child.is_leaf()), &open.ns, &open.path, matches!(slot, Slot::Qual(_)));
        open.stack.push(Frame { last: None, path: open.path.len() });
        Ok(walked)
    }

    fn open_next(&mut self, registry: &Registry) -> Result<Walked, XmpError> {
        self.skip = Skip::Nothing;
        let at = self.next;
        let Some(root) = self.roots.get(at) else { return Ok(Walked::End) };
        self.next += 1;
        let removals = registry.removals();
        let path = if self.removals == removals { root.path.clone() } else { root.current_path(registry)? };
        let Some(prop) = self.props.get(root.prop) else { return Ok(Walked::Moved) };
        let (tree, refused) = match Tree::part(&prop.value, &root.steps) {
            Ok(Some(tree)) => (tree, false),
            Ok(None) => return Ok(Walked::Moved),
            // A property too large to be reached by part is still reported.
            Err(XmpError::TooLarge) if root.steps.is_empty() => (Tree::whole(&prop.value), true),
            Err(e) => return Err(e),
        };
        let leaf = if refused { tree.text().is_some() } else { tree.is_leaf() };
        // The children of a named property are asked for without the property itself.
        let walked = if self.named && self.options & JUST_CHILDREN != 0 {
            Walked::Moved
        } else {
            self.report((&tree, leaf), &root.ns, &path, matches!(root.steps.last(), Some(Step::Qual { .. })))
        };
        let stack = vec![Frame { last: None, path: path.len() }];
        let bytes = tree.heap_bytes() + tree.namespace_bytes();
        let open = Open { root: at, removals, ns: Rc::clone(&root.ns), path, stack, bytes, longest: tree.longest_text(), tree, refused };
        self.hold(open);
        Ok(walked)
    }

    /// What the walk gives for a node, which comes with whether it is a leaf.
    fn report(&self, (node, leaf): (&Tree, bool), ns: &Rc<str>, path: &str, qualifier: bool) -> Walked {
        if self.options & JUST_LEAFNODES != 0 && !leaf {
            return Walked::Moved;
        }
        let start = if self.options & JUST_LEAFNAMES != 0 { leaf_start(path) } else { 0 };
        Walked::Found(Found {
            ns: Rc::clone(ns),
            path: path.get(start..).unwrap_or(path).to_string(),
            text: node.text().map(str::to_string),
            options: node.options_as(qualifier),
            locale: node.lang().unwrap_or("").to_string(),
        })
    }
}
