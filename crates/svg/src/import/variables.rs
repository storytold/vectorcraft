//! CSS custom properties (`--name`) and `var()`, which usvg doesn't read, worked out in the SVG text
//! before anything reads its styles (<https://www.w3.org/TR/css-variables-1/>).
//!
//! A custom property is inherited: `var(--name)` has the value of the element or its nearest
//! ancestor that sets it, in a style sheet or a `style` attribute, else its fallback. The value
//! with its `var()`s replaced goes in the element's `style`, or in the presentation attribute that
//! held it. A property whose `var()` has no value counts as not set: it is inherited, or has its
//! initial value.
//!
//! usvg stops reading a block at a custom property, and at a function in a `var()`, so the
//! declarations with either are taken out of the style sheets and `style` attributes.
//!
//! A color import can't read once it is replaced counts as not set too ([`Given`]). Another value usvg
//! can't read then has usvg's own default, as one written that way has.
//!
//! The style sheets count wherever they are, in `<metadata>`, `<foreignObject>` or `<switch>` too, as
//! in browsers. Nothing is said of the elements usvg doesn't read, with all they hold: they draw
//! nothing, unless a `<use>` shows them.
//!
//! What a `<use>` shows inherits from the `<use>`. That isn't followed: it has the values of the
//! place it is written in, and a warning names the properties a `<use>` would change.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_svg::tree::usvg::roxmltree;

use super::colors::{Given, Unread};
use super::css::{self, Styles, XNode, parse_decls, split_decls, strip_comments, strip_comments_in_declarations};
use super::prepass::without_sheets;
use super::{Edits, SVG_NS, budget, text};
use crate::chunks;

/// The most bytes a value may have once its `var()`s are replaced: properties that each hold the
/// one before twice double in size. Past it a value can't be used, as in browsers, which have
/// limits of their own.
const MAX_VALUE: usize = 64 << 10;

/// The most bytes `var()`s may put in the values of a document, all together, for each chunk of the drawing
/// being imported.
const MAX_ADDED: usize = 16 << 20;

/// The most custom properties a warning names.
const NAMED: usize = 3;

/// The most elements a `<use>` shows around one reference that are looked at for a warning.
const MAX_INSIDE: usize = 8;

/// The most bytes the custom properties around `<use>`s take, each counted at each `<use>`, that are
/// looked at for a warning, for each chunk of the drawing being imported while there is the memory for them.
const MAX_AT_USES: usize = 4 << 20;

/// The most characters of a name in a warning.
const NAME_LEN: usize = 60;

/// The properties import reads, each with its value when it counts as not set.
const PROPERTIES: [(&str, &str); 62] = [
    ("alignment-baseline", "baseline"),
    ("baseline-shift", "baseline"),
    ("clip-path", "none"),
    ("clip-rule", "inherit"),
    ("color", "inherit"),
    ("color-interpolation", "inherit"),
    ("color-interpolation-filters", "inherit"),
    ("direction", "inherit"),
    ("display", "inline"),
    ("dominant-baseline", "inherit"),
    ("fill", "inherit"),
    ("fill-opacity", "inherit"),
    ("fill-rule", "inherit"),
    ("filter", "none"),
    ("flood-color", "black"),
    ("flood-opacity", "1"),
    ("font-family", "inherit"),
    ("font-feature-settings", "inherit"),
    ("font-kerning", "inherit"),
    ("font-optical-sizing", "inherit"),
    ("font-size", "inherit"),
    ("font-stretch", "inherit"),
    ("font-style", "inherit"),
    ("font-variant", "inherit"),
    ("font-variation-settings", "inherit"),
    ("font-weight", "inherit"),
    ("image-rendering", "inherit"),
    ("isolation", "auto"),
    ("kerning", "inherit"),
    ("letter-spacing", "inherit"),
    ("lighting-color", "white"),
    ("marker-end", "inherit"),
    ("marker-mid", "inherit"),
    ("marker-start", "inherit"),
    ("mask", "none"),
    ("mask-type", "luminance"),
    ("mix-blend-mode", "normal"),
    ("opacity", "1"),
    ("overflow", "visible"),
    ("paint-order", "inherit"),
    ("shape-rendering", "inherit"),
    ("stop-color", "black"),
    ("stop-opacity", "1"),
    ("stroke", "inherit"),
    ("stroke-dasharray", "inherit"),
    ("stroke-dashoffset", "inherit"),
    ("stroke-linecap", "inherit"),
    ("stroke-linejoin", "inherit"),
    ("stroke-miterlimit", "inherit"),
    ("stroke-opacity", "inherit"),
    ("stroke-width", "inherit"),
    ("text-anchor", "inherit"),
    ("text-decoration", "none"),
    ("text-rendering", "inherit"),
    ("transform", "none"),
    ("transform-origin", "0 0"),
    ("unicode-bidi", "normal"),
    ("vector-effect", "none"),
    ("visibility", "inherit"),
    ("white-space", "inherit"),
    ("word-spacing", "inherit"),
    ("writing-mode", "inherit"),
];

/// A piece of a property's value.
enum Token<'v> {
    Text(&'v str),
    /// The start of a `var(`: the custom property it names, and whether a fallback follows.
    Var(&'v str, bool),
    /// Another `(`.
    Open,
    /// The `)` of either.
    Close,
}

pub(super) fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_')
}

/// The tokens of `value`, whose parentheses in quotes are text.
fn tokens(value: &str) -> Vec<Token<'_>> {
    let mut out = vec![];
    let (mut from, mut quote, mut escaped) = (0, None, false);
    for (i, c) in value.char_indices() {
        // In a name already read.
        if i < from {
            continue;
        }
        if std::mem::take(&mut escaped) {
            continue;
        }
        match quote {
            _ if c == '\\' => escaped = true,
            Some(q) => quote = quote.filter(|_| c != q),
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if matches!(c, '(' | ')') => {
                let before = value.get(from..i).unwrap_or_default();
                let head = before.len().checked_sub(3).and_then(|at| before.split_at_checked(at));
                let var = head.filter(|(head, name)| c == '(' && name.eq_ignore_ascii_case("var") && !head.ends_with(is_name));
                out.push(Token::Text(var.map_or(before, |(head, _)| head)));
                from = i + 1;
                if var.is_some() {
                    let rest = value.get(from..).unwrap_or_default();
                    let end = rest.find([',', ')']).unwrap_or(rest.len());
                    let fallback = rest.get(end..).is_some_and(|s| s.starts_with(','));
                    out.push(Token::Var(rest.get(..end).unwrap_or_default().trim(), fallback));
                    from += end + usize::from(fallback);
                } else {
                    out.push(if c == '(' { Token::Open } else { Token::Close });
                }
            }
            None => {}
        }
    }
    out.push(Token::Text(value.get(from..).unwrap_or_default()));
    out
}

/// Does each `var()` in `value` name a custom property? CSS leaves out a declaration in which one
/// doesn't. One longer than [`MAX_VALUE`] couldn't be used, so it isn't read either.
pub(super) fn is_valid(value: &str) -> bool {
    let names_one = |t: &Token| !matches!(t, Token::Var(name, _) if !name.starts_with("--") || name.contains(char::is_whitespace));
    !has_var(value) || value.len() <= MAX_VALUE && tokens(value).iter().all(names_one)
}

/// Does the `value` of a declaration that is valid ([`is_valid`]) have a `var()`? One in quotes is
/// text. None longer than [`MAX_VALUE`] does, and those aren't searched.
pub(super) fn has_reference(value: &str) -> bool {
    value.len() <= MAX_VALUE && has_var(value) && tokens(value).iter().any(|t| matches!(t, Token::Var(..)))
}

/// Does `css` have a `var(`, in any case?
pub(super) fn has_var(css: &str) -> bool {
    css.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"var("))
}

/// The `style` attribute `css` without the declarations of custom properties and those with a `var()`, and without
/// comments. `None` when it has none.
fn without_variables(css: &str) -> Option<String> {
    without_variables_in(css, strip_comments_in_declarations)
}

/// [`without_variables`], for a style sheet too: `stripped` takes the comments out of it.
fn without_variables_in(css: &str, stripped: fn(&str) -> String) -> Option<String> {
    if !css.contains("--") && !has_var(css) {
        return None;
    }
    let css = stripped(css);
    let mut out = String::with_capacity(css.len());
    let mut left_out = false;
    // What the text so far ends with, white space aside: usvg reads no block or `style` attribute
    // past a `;` it starts with, so none follows a declaration left out there.
    let mut last = None;
    for (i, part) in split_decls(&css).into_iter().enumerate() {
        if i > 0 && !matches!(last, None | Some('{' | '}' | ';')) {
            out.push(';');
            last = Some(';');
        }
        // The braces of a style sheet end a declaration too: `} .a { --b: 1px }`.
        for piece in part.split_inclusive(['{', '}']) {
            let brace = piece.len() - usize::from(piece.ends_with(['{', '}']));
            let (text, brace) = piece.split_at_checked(brace).unwrap_or((piece, ""));
            let declared = text.split_once(':').filter(|_| brace != "{");
            if declared.is_some_and(|(name, value)| name.trim_start().starts_with("--") || has_var(value)) {
                left_out = true;
            } else {
                out.push_str(text);
                last = text.trim_end().chars().next_back().or(last);
            }
            out.push_str(brace);
            last = brace.chars().next().or(last);
        }
    }
    left_out.then_some(out)
}

/// The order to work out custom properties in, `refers[i]` the ones property `i` refers to: each
/// after those, with whether it is in a cycle (Tarjan's strongly connected components, without
/// recursion).
fn ordered(refers: &[Vec<usize>]) -> Vec<(usize, bool)> {
    /// Its number in the order of the search (0 before it is reached), and the lowest one it leads
    /// back to; 0 again once it is in the order.
    #[derive(Clone, Copy, Default)]
    struct Seen {
        number: usize,
        lowest: usize,
    }
    let mut out = Vec::with_capacity(refers.len());
    let mut seen = vec![Seen::default(); refers.len()];
    let mut count = 0;
    // The properties reached that aren't in the order yet, and those being searched, each with the
    // reference it is at.
    let (mut open, mut search) = (vec![], vec![]);
    for start in 0..refers.len() {
        if seen.get(start).is_some_and(|s| s.number == 0) {
            search.push((start, 0));
        }
        while let Some((at, next)) = search.last_mut() {
            let (at, refs) = (*at, refers.get(*at).map(Vec::as_slice).unwrap_or_default());
            if *next == 0 {
                count += 1;
                open.push(at);
                if let Some(s) = seen.get_mut(at) {
                    *s = Seen { number: count, lowest: count };
                }
            }
            let to = refs.get(*next).copied();
            *next += 1;
            let reached = match to {
                Some(to) => match seen.get(to) {
                    Some(Seen { number: 0, .. }) => {
                        search.push((to, 0));
                        continue;
                    }
                    // One in the order already leads nowhere back.
                    Some(Seen { lowest: 0, .. }) | None => continue,
                    Some(s) => (at, s.number),
                },
                None => {
                    search.pop();
                    let Some(done) = seen.get(at).copied() else { continue };
                    if done.lowest == done.number {
                        let group = open.split_off(open.iter().rposition(|i| *i == at).unwrap_or(open.len()));
                        let cycle = group.len() > 1 || refs.contains(&at);
                        for i in group {
                            out.push((i, cycle));
                            if let Some(s) = seen.get_mut(i) {
                                s.lowest = 0;
                            }
                        }
                        continue;
                    }
                    let Some((parent, _)) = search.last() else { continue };
                    (*parent, done.lowest)
                }
            };
            if let Some(s) = seen.get_mut(reached.0) {
                s.lowest = s.lowest.min(reached.1);
            }
        }
    }
    out
}

/// The value of a custom property; `None` when it has none.
type Value = Option<Rc<str>>;

/// A value, and whether an element a `<use>` shows, or one in it, sets it.
type Set = (Value, bool);

/// The custom properties set where the walk through the document is.
#[derive(Default)]
struct Scope {
    /// The values of each, the nearest element's last.
    values: HashMap<String, Vec<Set>>,
    /// What is left of [`MAX_ADDED`].
    room: usize,
    /// A value was left out as it was longer than that.
    is_short: bool,
}

impl Scope {
    /// Takes `len` bytes for a value that has `written` so far. False, and nothing is taken, when that is more
    /// than a value may have or than is left for all of them.
    fn takes(&mut self, len: usize, written: usize) -> bool {
        if len > MAX_VALUE.saturating_sub(written) {
            return false;
        }
        let left = self.room.checked_sub(len);
        self.is_short |= left.is_none();
        self.room = left.unwrap_or(self.room);
        left.is_some()
    }

    fn get(&self, name: &str) -> Value {
        self.values.get(name)?.last()?.0.clone()
    }

    /// Is custom property `name` set by an element a `<use>` shows, or one in it?
    fn is_shown(&self, name: &str) -> bool {
        self.values.get(name).and_then(|all| all.last()).is_some_and(|(_, shown)| *shown)
    }

    /// `value` with its `var()`s replaced by the values `get` gives. In its place, the name of the
    /// custom property that has none, or is too long.
    fn replaced<'v>(&mut self, value: &'v str, get: impl Fn(&Self, &str) -> Value) -> Result<String, &'v str> {
        let mut out = String::new();
        // The `(`s inside each `var()` still open, and whether what is in it is used.
        let mut open = vec![(0usize, true)];
        // The last custom property named.
        let mut last = "";
        // Next to what a `var()` gave, a name or number is another one: `var(--n)px` isn't a length.
        let mut apart = false;
        for token in tokens(value) {
            let in_var = open.len() > 1;
            let Some((depth, used)) = open.last_mut() else { break };
            let text = match token {
                Token::Var(name, fallback) => {
                    last = name;
                    let found = if *used { get(self, name) } else { None };
                    let needed = *used && found.is_none();
                    if needed && !fallback {
                        return Err(name);
                    }
                    open.push((0, needed));
                    apart = true;
                    if let Some(found) = found {
                        if !self.takes(found.len(), out.len()) {
                            return Err(name);
                        }
                        if out.ends_with(|c| is_name(c) || matches!(c, '#' | '.')) {
                            out.push(' ');
                        }
                        out.push_str(&found);
                    }
                    continue;
                }
                Token::Close if *depth == 0 && in_var => {
                    open.pop();
                    apart = true;
                    continue;
                }
                Token::Text(text) if *used => text,
                Token::Open => {
                    *depth += 1;
                    if *used { "(" } else { "" }
                }
                Token::Close => {
                    *depth = depth.saturating_sub(1);
                    if *used { ")" } else { "" }
                }
                Token::Text(_) => "",
            };
            // A fallback counts as a value does.
            if in_var && !self.takes(text.len(), out.len()) {
                return Err(last);
            }
            if !text.is_empty() {
                if std::mem::take(&mut apart) && text.starts_with(|c| is_name(c) || matches!(c, '.' | '%' | '(')) && out.ends_with(is_name) {
                    out.push(' ');
                }
                out.push_str(text);
            }
        }
        Ok(out)
    }

    /// The values the custom properties `declared` on an element have.
    fn computed<'d>(&mut self, declared: &'d HashMap<String, String>) -> HashMap<&'d str, Value> {
        let own: Vec<(&str, &str)> = declared.iter().filter(|(k, _)| k.starts_with("--")).map(|(k, v)| (k.as_str(), v.as_str())).collect();
        if own.is_empty() {
            return HashMap::new();
        }
        let at: HashMap<&str, usize> = own.iter().enumerate().map(|(i, (name, _))| (*name, i)).collect();
        let named = |token| if let Token::Var(name, _) = token { at.get(name).copied() } else { None };
        // One in the fallback counts too.
        let refers: Vec<Vec<usize>> =
            own.iter().map(|(_, value)| if has_var(value) { tokens(value).into_iter().filter_map(named).collect() } else { vec![] }).collect();
        let mut out = HashMap::new();
        for (i, cycle) in ordered(&refers) {
            let Some((name, value)) = own.get(i).copied() else { continue };
            let replaced = if cycle {
                None
            } else if has_var(value) {
                self.replaced(value, |scope, name| out.get(name).cloned().unwrap_or_else(|| scope.get(name))).ok()
            } else {
                Some(value.to_string())
            };
            let value = replaced.and_then(|v| match css::trim_value(name, &v).to_ascii_lowercase().as_str() {
                "initial" => None,
                "inherit" | "unset" | "revert" | "revert-layer" => self.get(name),
                // Too long to be used.
                _ => Some(css::trim_value(name, &v).into()).filter(|v: &Rc<str>| v.len() <= MAX_VALUE),
            });
            out.insert(name, value);
        }
        out
    }
}

/// Are two values the same? Long ones only when they come from the same declaration.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b) || a.len() <= 1024 && a == b,
        _ => a.is_none() && b.is_none(),
    }
}

/// What the custom properties set on or around a `<use>` would change in what it shows.
#[derive(Default)]
struct Uses<'a> {
    /// The ids `<use>`s show, each with its place in `shown`.
    ids: HashMap<&'a str, usize>,
    /// For each: the custom properties the element refers to and doesn't set, each with a value it
    /// has there, and whether it has others.
    shown: Vec<HashMap<String, (Value, bool)>>,
    /// Whether the walk has met the element: an id is the first one's that has it.
    met: Vec<bool>,
    /// The elements around the walk that `<use>`s show, by their place in `shown`.
    inside: Vec<usize>,
    /// What each `<use>` shows, with a custom property set around it and its value there.
    at_use: Vec<(usize, String, Value)>,
    /// The bytes `at_use` takes ([`MAX_AT_USES`]).
    at_use_bytes: usize,
}

impl<'a> Uses<'a> {
    fn new(xml: &'a roxmltree::Document) -> Self {
        let mut ids = HashMap::new();
        for id in xml.descendants().filter(|n| n.tag_name().name() == "use").filter_map(budget::shown_id) {
            let next = ids.len();
            ids.entry(id).or_insert(next);
        }
        Uses { shown: vec![HashMap::new(); ids.len()], met: vec![false; ids.len()], ids, ..Default::default() }
    }

    /// Note that what `<use>`s may show refers to custom property `name`.
    fn refers(&mut self, name: &str, scope: &Scope) {
        if scope.is_shown(name) {
            return;
        }
        let value = scope.get(name);
        for at in self.inside.iter().rev().take(MAX_INSIDE) {
            let Some(names) = self.shown.get_mut(*at) else { continue };
            match names.get_mut(name) {
                Some((first, others)) => *others = *others || !same(first, &value),
                None => {
                    names.insert(name.to_string(), (value.clone(), false));
                }
            }
        }
    }

    /// The custom properties a `<use>` would give what it shows another value of.
    fn changed(self) -> impl Iterator<Item = String> {
        let shown = self.shown;
        let changes = move |(at, name, value): &(usize, String, Value)| {
            shown.get(*at).and_then(|names| names.get(name)).is_some_and(|(first, others)| *others || !same(first, value))
        };
        self.at_use.into_iter().filter(changes).map(|(_, name, _)| name)
    }
}

/// The warning for the variables `names`, which have no usable value.
fn left_out_warning(names: impl Iterator<Item = String>) -> Option<String> {
    let (names, more) = listed(names)?;
    Some(if more {
        format!("CSS variables without a usable value were left out: {names} and others")
    } else {
        format!("CSS variables without a usable value were left out: {names}")
    })
}

/// The warning for the variables `names`, which a `<use>` or an element around it sets without effect.
fn unchanged_use_warning(names: impl Iterator<Item = String>) -> Option<String> {
    let (names, more) = listed(names)?;
    Some(if more {
        format!("CSS variables set on or around a <use> don't change what it shows: {names} and others")
    } else {
        format!("CSS variables set on or around a <use> don't change what it shows: {names}")
    })
}

/// The first [`NAMED`] of `names`, each once, for a warning, and whether there are more. `None` without a name.
fn listed(names: impl Iterator<Item = String>) -> Option<(String, bool)> {
    let mut each: Vec<String> = vec![];
    for name in names {
        let name = name.chars().take(NAME_LEN).collect();
        if !each.contains(&name) {
            each.push(name);
        }
        if each.len() > NAMED {
            break;
        }
    }
    let more = each.len() > NAMED;
    each.truncate(NAMED);
    (!each.is_empty()).then(|| (each.join(", "), more))
}

/// An element the walk is in.
struct Open<'a, 'i> {
    node: XNode<'a, 'i>,
    /// The custom properties it sets, and those of them whose value that changes.
    names: Vec<String>,
    changed: Vec<String>,
    /// Does a `<use>` show it?
    shown: bool,
    /// Does it draw: do usvg or a `<use>` read it?
    draws: bool,
    /// Its `paint-order`, which is written where it is inherited: usvg reads no `inherit` for it.
    paint_order: Rc<str>,
}

/// The walk through the document.
struct Walk<'a, 'i> {
    scope: Scope,
    uses: Uses<'a>,
    /// The elements it is in, the root first.
    open: Vec<Open<'a, 'i>>,
    /// The custom properties that have no value where one is needed.
    missing: Vec<String>,
    /// Reads the colors.
    colors: Given<'a>,
    /// Something was written `color:inherit`.
    inherits_color: bool,
}

impl<'a, 'i> Walk<'a, 'i> {
    /// Leave the last element entered.
    fn leave(&mut self) {
        let Some(left) = self.open.pop() else { return };
        for name in left.names {
            self.scope.values.get_mut(&name).and_then(Vec::pop);
        }
        if left.shown {
            self.uses.inside.pop();
        }
    }

    /// Enter element `n`, on which `declared` is set: its parent is the last one entered.
    fn enter(&mut self, n: XNode<'a, 'i>, declared: &HashMap<String, String>) {
        let own = self.scope.computed(declared);
        let shown = n.attribute("id").and_then(|id| self.uses.ids.get(id)).copied();
        let shown = shown.filter(|at| self.uses.met.get_mut(*at).is_some_and(|met| !std::mem::replace(met, true)));
        self.uses.inside.extend(shown);
        // A value that is the parent's too changes nothing for what a `<use>` shows.
        let changed = own.iter().filter(|(name, value)| !same(&self.scope.get(name), value)).map(|(name, _)| name.to_string()).collect();
        let names = own.keys().map(|name| name.to_string()).collect();
        for (name, value) in own {
            self.scope.values.entry(name.to_string()).or_default().push((value, !self.uses.inside.is_empty()));
        }
        // Text import reads `<flowRoot>` too.
        let is_read = budget::svg_name(n).is_some() || n.tag_name().name().starts_with("flow");
        let draws = shown.is_some() || is_read && self.open.last().is_none_or(|o| o.draws);
        let paint_order = self.open.last().map_or_else(|| "normal".into(), |o| o.paint_order.clone());
        self.open.push(Open { node: n, names, changed, shown: shown.is_some(), draws, paint_order });
        if let Some(at) = budget::shown_id(n).filter(|_| draws && n.tag_name().name() == "use").and_then(|id| self.uses.ids.get(id)).copied() {
            for name in self.open.iter().flat_map(|o| &o.changed) {
                let more = name.len() + size_of::<(usize, String, Value)>();
                let all = self.uses.at_use_bytes.saturating_add(more);
                if chunks::fits(all as u64, MAX_AT_USES as u64, more as u64).is_err() {
                    // No other is looked at, nor the free memory for it.
                    self.uses.at_use_bytes = usize::MAX;
                    break;
                }
                self.uses.at_use_bytes = all;
                self.uses.at_use.push((at, name.clone(), self.scope.get(name)));
            }
        }
    }

    /// `value` of property `name`, that is `unset` when it counts as not set. `counts`: nothing else sets
    /// the property.
    fn value(&mut self, name: &str, value: &str, unset: &str, counts: bool) -> String {
        let font = value.strip_prefix(css::UNSPLIT_FONT);
        let value = font.unwrap_or(value);
        if !self.uses.inside.is_empty() {
            for token in tokens(value) {
                if let Token::Var(name, _) = token {
                    self.uses.refers(name, &self.scope);
                }
            }
        }
        let counts = counts && self.open.last().is_some_and(|o| o.draws);
        match self.scope.replaced(value, Scope::get) {
            Ok(v) => match css::trim_value(name, &v).to_ascii_lowercase().as_str() {
                "" | "unset" | "revert" | "revert-layer" => unset.to_string(),
                "initial" if name == "paint-order" => "normal".into(),
                "inherit" if name == "paint-order" => unset.to_string(),
                // usvg doesn't read `initial`, and gives an inherited property its initial value then.
                "initial" if unset != "inherit" => unset.to_string(),
                // Text import takes one for the inherited size and weight.
                "initial" if name == "font-size" => css::initial_font_size(),
                "initial" if name == "font-optical-sizing" => "auto".into(),
                "initial" if name.starts_with("font-") && name != "font-family" => "normal".into(),
                "inherit" => "inherit".into(),
                v if name == "white-space" && !css::is_white_space(v) => unset.to_string(),
                _ if font.is_some() => {
                    css::font_longhands(v.trim()).into_iter().find(|(k, _)| *k == name).map_or_else(|| unset.to_string(), |(_, v)| v)
                }
                // It counts as not set, and nothing it overrode is used instead.
                _ if !text::is_value(name, v.trim()) => unset.to_string(),
                _ => self.colors.read(name, v.trim(), counts).unwrap_or_else(|| unset.to_string()),
            },
            Err(name) => {
                if counts && self.missing.len() <= NAMED && !self.missing.iter().any(|m| m == name) {
                    self.missing.push(name.to_string());
                }
                unset.to_string()
            }
        }
    }

    /// `value` of property `name` as it is written on the last element entered. usvg passes over
    /// `color:inherit` where no element above has a `color`: nothing is above the root, and
    /// [`resolve`] gives the root one for the others. It takes `font-size:inherit` for the length above as
    /// written, and one in `em` would count twice.
    fn written(&mut self, name: &str, value: String) -> String {
        if name == "font-size" && value == "inherit" {
            return css::INHERITED_FONT_SIZE.into();
        }
        if name != "color" || value != "inherit" {
            return value;
        }
        if self.open.len() == 1 {
            return "black".into();
        }
        self.inherits_color = true;
        value
    }

    /// The last element entered has the `paint-order` `value`; none, `inherit` and one too long to be one
    /// leave its parent's.
    fn set_paint_order(&mut self, value: Option<&str>) {
        let value = value.map(str::trim).filter(|v| v.len() <= 64 && !v.eq_ignore_ascii_case("inherit"));
        if let (Some(value), Some(here)) = (value, self.open.last_mut()) {
            here.paint_order = value.into();
        }
    }

    /// Set the properties of element `n` that `declared`, or its attributes, give with a `var()`. Those of
    /// `declared` in `important` keep that priority, over those of the style sheets. Others don't need it, and
    /// usvg would pass it on with `inherit`.
    fn write(&mut self, svg: &str, n: XNode, declared: &HashMap<String, String>, important: &HashSet<String>, edits: &mut Edits) {
        let (mut style, mut resolved) = (vec![], HashSet::new());
        let paint_order = self.open.iter().rev().nth(1).map(|o| o.paint_order.clone());
        for (name, unset) in PROPERTIES {
            let unset = paint_order.as_deref().filter(|_| name == "paint-order").unwrap_or(unset);
            let own = declared.get(name);
            let mut set = own.filter(|v| !has_var(v)).cloned();
            if let Some(value) = own.filter(|v| has_var(v)) {
                let value = self.value(name, value, unset, true);
                let value = self.written(name, value);
                // Text import runs the cascade again, where this value has to win over any it won over here. usvg reads the
                // others, and gives the importance of a value to what inherits it.
                let important = priority(name == "white-space" || important.contains(name));
                style.push(format!("{name}:{value}{important}"));
                resolved.insert(name);
                set = Some(value);
            }
            // Browsers don't read a `var()` in a `transform` attribute.
            let attribute = n.attributes().find(|a| a.name() == name && a.namespace().is_none() && name != "transform");
            if let Some(a) = attribute.filter(|a| has_var(a.value())) {
                let value = strip_comments_in_declarations(a.value());
                let value = if is_valid(&value) { self.value(name, &value, unset, own.is_none()) } else { unset.to_string() };
                // usvg takes the importance of the parent's value with `inherit`, over what overrides it here.
                let value = if value == "inherit" && own.is_some() { "unset".to_string() } else { self.written(name, value) };
                edits.set_value(a, &crate::xml_escape(&value));
                set.get_or_insert(value);
            }
            if name == "paint-order" {
                self.set_paint_order(set.as_deref().or(attribute.map(|a| a.value())));
            }
        }
        let written = css::style(n).unwrap_or_default();
        let kept = without_variables(written);
        if kept.is_some() || !style.is_empty() {
            let kept = kept.unwrap_or_else(|| strip_comments_in_declarations(written));
            let wins = |d: &String| parse_decls(d).iter().all(|(name, value, _)| declared.get(name).is_none_or(|v| v == value));
            let kept = split_decls(&kept).into_iter().filter(|d| !d.trim().is_empty()).flat_map(longhands);
            // One usvg can't read whole goes last, where it would win over those that override it.
            // An overridden `inherit` is left out: usvg gives it the importance of the value above.
            let inherits = |d: &String| parse_decls(d).iter().any(|(_, value, _)| value.eq_ignore_ascii_case("inherit"));
            // So is an important one that a value written here overrides: usvg keeps the first of two.
            let loses = |d: &String| parse_decls(d).iter().any(|(name, _, important)| *important && resolved.contains(name.as_str()));
            let kept = kept.filter(|d| !loses(d) && (is_whole(d) && !inherits(d) || wins(d)));
            let (whole, partly): (Vec<String>, Vec<String>) = kept.chain(style).partition(|d| is_whole(d));
            edits.set(svg, n, "style", &crate::xml_escape(&[whole, partly].concat().join(";")));
        }
    }
}

/// Do the style sheets `css` select by an attribute that is written here (`[style]`, `[fill="var(--c)"]`)?
fn select_written(css: &str) -> bool {
    let css = strip_comments(css);
    let mut names = css.split('[').skip(1).map(|rest| rest.trim_start().split(|c| !is_name(c)).next().unwrap_or_default());
    names.any(|name| name == "style" || PROPERTIES.iter().any(|(p, _)| *p == name))
}

/// Where the content of element `n` is in `svg`; `None` when it has none.
pub(super) fn content(svg: &str, n: XNode) -> Option<std::ops::Range<usize>> {
    n.first_child()?;
    // Past the attributes, whose values may hold a `>`.
    let from = n.attributes().map(|a| a.range().end).max().unwrap_or(n.range().start);
    let start = from + svg.get(from..)?.find('>')? + 1;
    let end = svg.get(..n.range().end)?.rfind("</")?;
    (start <= end).then_some(start..end)
}

/// `svg` (its XML `xml`) with `edits` made, which take the variables out of its style sheets, without
/// those in its `style` attributes, and with what the sheets set in the attributes ([`without_sheets`]).
/// `None` when it can't be read then, has other elements, or takes more than `room`. With it, the bytes
/// the last step writes again for elements an entity repeats; those the first one does go in `again`.
fn inline(
    svg: &str,
    xml: &roxmltree::Document,
    mut edits: Edits,
    warnings: &mut Vec<String>,
    room: &mut usize,
    again: &mut usize,
) -> Option<(String, usize)> {
    for n in xml.descendants().filter(XNode::is_element) {
        if let Some(css) = css::style(n).and_then(without_variables) {
            edits.set(svg, n, "style", &crate::xml_escape(&css));
        }
    }
    let (plain, first) = edits.apply_counting(svg);
    *again = first;
    let (text, repeated) = without_sheets(&plain, &super::parse(&plain).ok()?, warnings, room)?;
    let count = |xml: &roxmltree::Document| xml.descendants().filter(XNode::is_element).count();
    (count(&super::parse(&text).ok()?) == count(xml)).then_some((text, repeated))
}

/// Declaration `decl`, a `font` or `marker` as its longhands: those after it may override some of them.
fn longhands(decl: &str) -> Vec<String> {
    let name = decl.split_once(':').map_or("", |(name, _)| name.trim());
    if !["font", "marker"].iter().any(|k| name.eq_ignore_ascii_case(k)) {
        return vec![decl.to_string()];
    }
    parse_decls(decl).into_iter().map(|(name, value, important)| format!("{name}:{value}{}", priority(important))).collect()
}

/// What follows the value of a declaration that is `important`, or isn't.
fn priority(important: bool) -> &'static str {
    if important { "!important" } else { "" }
}

/// Does usvg read declaration `decl` whole? It reads nothing after one it doesn't, such as one with a
/// function in a function.
fn is_whole(decl: &str) -> bool {
    let Some((_, value)) = decl.split_once(':') else { return decl.trim().is_empty() };
    let read = simplecss::DeclarationTokenizer::from(decl).next();
    let rest = read.and_then(|d| value.trim().strip_prefix(d.value));
    rest.is_some_and(|rest| matches!(rest.trim_start().chars().next(), None | Some('!')))
}

/// The warning for an SVG that can't be read with its custom properties worked out: too large then,
/// or edited twice where an entity stands for the element. It is read as it is written.
pub(super) const UNRESOLVED: &str = "CSS variables couldn't be worked out";

/// An SVG without custom properties or `var()`s.
pub(super) struct Resolved {
    pub(super) svg: String,
    pub(super) warnings: Vec<String>,
    /// The colors that can't be read, where there is no other.
    pub(super) unread: Unread,
    /// The bytes written that `svg` doesn't hold: those for an element an entity repeats, past the first
    /// time, those of its style sheets where they stay as they are, and all of them when `svg` does.
    pub(super) dropped: usize,
}

/// `svg`, whose XML is `xml`, with its custom properties worked out (see the module); `None` when it
/// has none. `markers`: `svg`, or [`Prescan::markers`](super::depth::Prescan::markers) of it. `room` is
/// how many bytes of its style sheets may be written in `style` attributes ([`without_sheets`]), and
/// becomes how many are left: none when they take more, and the sheets then stay as they are. Values
/// worked out for an SVG that then stays as it is written take from it too.
pub(super) fn resolve(svg: &str, markers: &str, xml: &roxmltree::Document, room: &mut usize) -> Option<Resolved> {
    let given = *room;
    let elements = || xml.descendants().filter(XNode::is_element);
    let has_any = |n: XNode| css::style(n).is_some_and(|css| css.contains("--"));
    let sheets: Vec<(XNode, String)> = elements()
        .filter(|n| n.tag_name().name() == "style")
        .map(|n| (n, n.children().filter(XNode::is_text).filter_map(|t| t.text()).collect()))
        .collect();
    let plain: Vec<_> = sheets.iter().filter_map(|(n, css)| Some((*n, without_variables_in(css, strip_comments)?))).collect();
    if plain.is_empty() && !has_var(markers) && !elements().any(has_any) {
        return None;
    }
    // A name or a text may only look like one.
    let is_set = |a: roxmltree::Attribute| has_var(a.value()) && PROPERTIES.iter().any(|(name, _)| *name == a.name());
    let has_one = |n: XNode| css::style(n).and_then(without_variables).is_some() || n.attributes().any(is_set);
    if plain.is_empty() && !elements().any(has_one) {
        return None;
    }
    let mut warnings = vec![];
    let mut edits = Edits::default();
    for (n, css) in plain {
        if let Some(range) = content(svg, n) {
            edits.replace(range, crate::xml_escape(&css));
        }
    }
    // The text to write in, whose elements are those of `xml`.
    let (mut inlined, mut dropped, mut again) = (None, 0, 0);
    if sheets.iter().any(|(_, css)| select_written(css)) {
        match inline(svg, xml, edits.clone(), &mut warnings, room, &mut again) {
            Some((text, repeated)) => {
                (inlined, dropped) = (Some(text), again + repeated);
                edits = Edits::default();
            }
            None => {
                // The style sheets' declarations were written all the same. Those that take all the room
                // stop there, which says that already.
                dropped = again.saturating_add(if *room > 0 { given - *room } else { 0 });
                warnings.push("CSS rules that select by an attribute with a variable may not apply".into());
            }
        }
    }
    let read = inlined.as_deref().map(super::parse).transpose().ok()?;
    let (into, target) = (inlined.as_deref().unwrap_or(svg), read.as_ref().unwrap_or(xml));
    let css = Styles::with_unsplit_fonts(xml);
    let most_added = usize::try_from(chunks::writable(MAX_ADDED as u64)).unwrap_or(usize::MAX);
    let scope = Scope { room: most_added, ..Default::default() };
    let mut walk = Walk { scope, uses: Uses::new(xml), open: vec![], missing: vec![], colors: Given::new(xml), inherits_color: false };
    for (n, to) in elements().zip(target.descendants().filter(XNode::is_element)) {
        while walk.open.last().is_some_and(|o| Some(o.node) != n.parent_element()) {
            walk.leave();
        }
        let declared = css.declared(n);
        walk.enter(n, &declared);
        if matches!(n.tag_name().namespace(), None | Some(SVG_NS)) {
            walk.write(into, to, &declared, &css.over_important(n), &mut edits);
        }
    }
    if walk.scope.is_short {
        chunks::note_short(MAX_ADDED as u64, most_added as u64);
    }
    let (root, written) = (xml.root_element(), target.root_element());
    let is_unset = |v: &str| v.trim() == "inherit";
    if walk.inherits_color && css.declared(root).get("color").is_none_or(|v| is_unset(v)) && written.attribute("color").is_none_or(is_unset) {
        edits.set(into, written, "color", "black");
    }
    warnings.extend(left_out_warning(walk.missing.into_iter()));
    warnings.extend(unchanged_use_warning(walk.uses.changed()));
    if edits.conflict() {
        // The values were written all the same, some with the rest of the `style` they are in.
        let values = (most_added - walk.scope.room).max(edits.bytes());
        let dropped = again.saturating_add(given - *room).saturating_add(values);
        *room = room.saturating_sub(values);
        return Some(Resolved { svg: svg.to_string(), warnings: vec![UNRESOLVED.into()], unread: Unread::default(), dropped });
    }
    let unread = walk.colors.unread;
    let (text, again) = edits.apply_counting(into);
    dropped = dropped.saturating_add(again);
    match text {
        std::borrow::Cow::Owned(svg) => Some(Resolved { svg, warnings, unread, dropped }),
        std::borrow::Cow::Borrowed(_) => inlined.map(|svg| Resolved { svg, warnings, unread, dropped }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `svg` with its custom properties worked out, with no limit on what its style sheets take.
    fn resolve_all(svg: &str) -> Option<Resolved> {
        let mut room = usize::MAX;
        resolve(svg, svg, &roxmltree::Document::parse(svg).unwrap(), &mut room)
    }

    fn resolved(style: &str, body: &str) -> Resolved {
        resolve_all(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" style="{style}">{body}</svg>"#)).unwrap()
    }

    /// The style sheets go in `style` attributes within the room given, and take their bytes from it.
    #[test]
    fn style_sheets_written_in_attributes_take_from_the_room_given() {
        // usvg's reader of style sheets takes no `:not()`.
        for (selector, taken) in [("path", 2 * "opacity:1;".len()), ("path:not(.a)", 2 * "opacity:1".len())] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" style="--c:red"><style>path[style]{{stroke:red}}{selector}{{opacity:1}}</style><path fill="var(--c)"/><path/></svg>"#
            );
            let xml = roxmltree::Document::parse(&svg).unwrap();
            for (room, left, sheets) in [(100, 100 - taken, 0), (taken - 1, 0, 1)] {
                let mut room = room;
                let out = resolve(&svg, &svg, &xml, &mut room).unwrap();
                assert_eq!((room, out.svg.matches("path[style]").count()), (left, sheets), "{}", out.svg);
                assert!(out.svg.contains(r#"fill="red""#), "{}", out.svg);
                assert_eq!(out.warnings.len(), sheets, "{:?}", out.warnings);
            }
        }
    }

    /// Values worked out for an element an entity repeats, where they differ, take from the room given:
    /// the SVG stays as it is written.
    #[test]
    fn values_that_cannot_be_written_take_from_the_room_given() {
        let (a, b) = ("a".repeat(1000), "b".repeat(1000));
        let svg = format!(
            r#"<!DOCTYPE svg [<!ENTITY r "<path font-family='var(--f)'/>">]><svg xmlns="http://www.w3.org/2000/svg"><g style="--f:{a}">&r;</g><g style="--f:{b}">&r;</g></svg>"#
        );
        let xml = crate::import::parse(&svg).unwrap();
        let mut room = 5000;
        let out = resolve(&svg, &svg, &xml, &mut room).unwrap();
        assert_eq!((out.svg == svg, out.warnings, room, out.dropped), (true, vec![UNRESOLVED.to_string()], 3000, 2000));
        // In a `style`, with the rest of it: `opacity:1;font-family:…`.
        let svg = svg.replace("font-family='var(--f)'", "style='opacity:1;font-family:var(--f)'");
        let mut room = 5000;
        let out = resolve(&svg, &svg, &crate::import::parse(&svg).unwrap(), &mut room).unwrap();
        assert_eq!((out.svg == svg, out.warnings, room, out.dropped), (true, vec![UNRESOLVED.to_string()], 5000 - 2044, 2044));
    }

    /// What is written for an element an entity repeats counts as dropped past the first time. Nothing
    /// else does: not the values only other custom properties have, nor style sheets in a `style` that is
    /// written again with a value.
    #[test]
    fn what_is_written_again_for_repeated_entities_counts_as_dropped() {
        let long = "a".repeat(1000);
        let warned = |repeated: &str, sheet: &str, body: &str| {
            let svg = format!(
                r#"<!DOCTYPE svg [<!ENTITY r "<path {repeated}/>">]><svg xmlns="http://www.w3.org/2000/svg" style="--f:{long};--c:red"><style>{sheet}</style>{body}</svg>"#
            );
            let mut room = 5000;
            let out = resolve(&svg, &svg, &crate::import::parse(&svg).unwrap(), &mut room).unwrap();
            (out.dropped, out.warnings.len())
        };
        let dropped = |repeated: &str, sheet: &str, body: &str| {
            let (dropped, warnings) = warned(repeated, sheet, body);
            assert_eq!(warnings, 0);
            dropped
        };
        assert_eq!(dropped("font-family='var(--f)'", "", "&r;&r;&r;"), 2 * long.len());
        let sheet = format!("path[style]{{stroke:red}}path{{font-family:{long}}}");
        // `stroke:red;`, `font-family:…;` and `opacity:1;`.
        assert_eq!(dropped("style='opacity:1'", &sheet, "&r;&r;&r;"), 2 * (11 + 13 + long.len() + 10));
        // `opacity:1` without the variable, before the style sheet's `stroke:red;` and `opacity:1;` go in.
        let sheet = "path[style]{stroke:red}";
        assert_eq!(dropped("style='--g:0;opacity:1'", sheet, "&r;&r;&r;"), 2 * (9 + 11 + 10));
        // Each has its own `style` written in one place, which is no XML: the style sheet stays.
        assert_eq!(warned("", "path[style]{stroke:red}path{opacity:1}", "&r;&r;&r;"), (3 * 10, 1));
        assert_eq!(dropped("", "g{--g:var(--f)}", r#"<g/><g/><g fill="var(--c)"/>"#), 0);
        let sheet = format!("path[style]{{stroke:red}}path{{font-family:{long};fill:var(--c)}}");
        assert_eq!(dropped("", &sheet, "<path/><path/>"), 0);
    }

    /// Each property holds the one before twice: 2^60 bytes, never made.
    #[test]
    fn values_that_double_in_size_have_no_value_past_the_limit() {
        let chain: String = (1..=60).map(|i| format!("--v{i}:var(--v{0}) var(--v{0});", i - 1)).collect();
        let out = resolved(&format!("--v0:red;{chain}"), r#"<path fill="var(--v60)"/><path font-family="var(--v2)"/>"#);
        assert!(out.svg.contains(r#"font-family="red red red red""#), "{}", out.svg);
        assert!(out.svg.len() < 1000, "{}", out.svg.len());
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    }

    /// Many values just short enough stop at the limit they share.
    #[test]
    fn what_variables_add_to_a_document_is_limited() {
        let long = "x".repeat(MAX_VALUE);
        let paths = 2 * MAX_ADDED / MAX_VALUE;
        let out = resolved(&format!("--v:{long}"), &r#"<path font-family="var(--v)"/>"#.repeat(paths));
        assert_eq!(out.svg.matches(&long).count(), MAX_ADDED / MAX_VALUE);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    }

    /// An SVG of two chunks may get twice as much.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn what_variables_may_add_grows_with_the_chunks() {
        use vectorcraft_doc::source::with_free;

        let long = "x".repeat(MAX_VALUE);
        let paths = MAX_ADDED / MAX_VALUE + 1;
        let read = || resolved(&format!("--v:{long}"), &r#"<path font-family="var(--v)"/>"#.repeat(paths));
        let with = |free: u64| with_free(Some(free), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
        let out = with(u64::MAX);
        assert_eq!(out.svg.matches(&long).count(), paths);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        // Without the memory for more, one chunk's limit holds.
        let out = with(0);
        assert_eq!(out.svg.matches(&long).count(), paths - 1);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    }

    /// Values left out before a linked file makes room for them are there once that file is counted.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn what_variables_may_add_grows_with_the_linked_files() {
        use crate::SvgError;
        use vectorcraft_doc::source::with_free;

        let long = "x".repeat(MAX_VALUE);
        let paths = MAX_ADDED / MAX_VALUE + 1;
        let with = |linked: usize| {
            let read = || {
                let out = resolved(&format!("--v:{long}"), &r#"<path font-family="var(--v)"/>"#.repeat(paths));
                if let Some(credit) = chunks::add_file("a.svg".into(), &vec![b' '; linked]) {
                    credit.keep();
                }
                Ok::<_, SvgError>((out.svg.matches(&long).count(), out.warnings.len()))
            };
            let drawing = || chunks::reading("<svg/>", || chunks::with_room_of_files(read, |_, _| false));
            with_free(Some(u64::MAX), None, || chunks::with_chunks_of(10, u64::MAX, drawing)).unwrap()
        };
        assert_eq!(with(5), (paths, 0));
        assert_eq!(with(4), (paths - 1, 1), "one chunk");
    }

    /// Long chains, long cycles and deeply nested fallbacks are followed without recursion.
    #[test]
    fn long_chains_and_deep_fallbacks_are_followed() {
        let follow = || {
            const N: usize = 20_000;
            let chain: String = (0..N).map(|i| format!("--v{i}:var(--v{});", i + 1)).collect();
            let fill = r#"<path fill="var(--v0, lime)"/>"#;
            assert!(resolved(&format!("{chain}--v{N}:red"), fill).svg.contains(r#"fill="red""#));
            assert!(resolved(&format!("{chain}--v{N}:var(--v0)"), fill).svg.contains(r#"fill="lime""#));
            // As deep as the length of a value allows. Past it, the value isn't read.
            let nested = |n: usize| format!("{}red{}", "var(--no,".repeat(n), ")".repeat(n));
            assert!(!is_valid(&nested(MAX_VALUE / 10 + 1)));
            let nested = nested(MAX_VALUE / 10 - 1);
            assert!(resolved("", &format!(r#"<path fill="{nested}"/>"#)).svg.contains(r#"fill="red""#));
        };
        // On a small stack: a level of recursion for each would overflow it.
        std::thread::Builder::new().stack_size(256 << 10).spawn(follow).unwrap().join().unwrap();
    }

    /// The names around `<use>`s take up to their limit for each chunk, those past one chunk's only while there is
    /// free memory.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn long_names_around_uses_past_one_chunk_need_free_memory() {
        use vectorcraft_doc::source::with_free;

        let name = format!("--{}", "n".repeat(1 << 10));
        let each = name.len() + size_of::<(usize, String, Value)>();
        let body = r##"<use href="#s"/>"##.repeat(2 * MAX_AT_USES / each + 9);
        let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg"><path id="s"/><g style="{name}:blue">{body}</g></svg>"##);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let css = Styles::new(&xml);
        let copied = |chunks: u64, free: u64| {
            let read = || {
                let (scope, colors) = (Scope::default(), Given::default());
                let mut walk = Walk { scope, uses: Uses::new(&xml), open: vec![], missing: vec![], colors, inherits_color: false };
                for n in xml.descendants().filter(XNode::is_element) {
                    while walk.open.last().is_some_and(|o| Some(o.node) != n.parent_element()) {
                        walk.leave();
                    }
                    walk.enter(n, &css.declared(n));
                }
                walk.uses.at_use.len()
            };
            chunks::with_at_least(chunks, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        let one = MAX_AT_USES / each;
        assert_eq!([copied(1, 0), copied(2, 0), copied(2, u64::MAX)], [one, one, 2 * MAX_AT_USES / each]);
    }

    /// A long name around many `<use>`s isn't copied for each, nor named whole.
    #[test]
    fn long_names_around_uses_are_limited() {
        let name = format!("--{}", "n".repeat(MAX_VALUE - 100));
        let uses = r##"<use href="#s"/>"##.repeat(1000);
        let svg =
            format!(r##"<svg xmlns="http://www.w3.org/2000/svg"><path id="s" fill="var({name}, red)"/><g style="{name}:blue">{uses}</g></svg>"##);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let css = Styles::new(&xml);
        let mut walk =
            Walk { scope: Scope::default(), uses: Uses::new(&xml), open: vec![], missing: vec![], colors: Given::default(), inherits_color: false };
        for n in xml.descendants().filter(XNode::is_element) {
            while walk.open.last().is_some_and(|o| Some(o.node) != n.parent_element()) {
                walk.leave();
            }
            walk.enter(n, &css.declared(n));
        }
        let copied: usize = walk.uses.at_use.iter().map(|(_, name, _)| name.len()).sum();
        assert!(copied > 0 && copied <= MAX_AT_USES, "{copied}");
        let warnings = resolve_all(&svg).unwrap().warnings;
        assert!(warnings.len() == 1 && warnings[0].len() < 200, "{warnings:?}");
    }

    /// The initial value of `font-optical-sizing` is `auto`: CSS doesn't read `normal` there.
    #[test]
    fn an_initial_optical_sizing_is_auto() {
        for property in ["font-optical-sizing", "font"] {
            let out = resolved("font-optical-sizing:none", &format!(r#"<text style="{property}:var(--missing,initial)">H</text>"#));
            assert!(out.svg.contains("font-optical-sizing:auto") && !out.svg.contains("font-optical-sizing:normal"), "{property}: {}", out.svg);
        }
    }

    #[test]
    fn what_a_variable_gives_is_apart_from_the_text_beside_it() {
        let out = resolved("--n:9;--f:rgb", r#"<path stroke-width="var(--n)px"/><path font-family="var(--f)(1,2,3)"/>"#);
        assert!(out.svg.contains(r#""9 px""#) && out.svg.contains(r#""rgb (1,2,3)""#), "{}", out.svg);
    }

    #[test]
    fn an_svg_without_variables_is_left_as_it_is() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><!-- a:b --><style>.a--b{fill:red}</style><path class="a--b" style="font-family:'a--b'" d="M0 0h1"/></svg>"#;
        assert!(resolve_all(svg).is_none());
        // Nor when a selector would match what is written.
        let svg = svg.replace("<path", "<style>path[style]{stroke:red}</style><path");
        assert!(resolve_all(&svg).is_none());
    }
}
