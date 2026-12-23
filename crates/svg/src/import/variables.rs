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
//! A value usvg can't read once it is replaced has usvg's own default, as one written that way has.
//!
//! What a `<use>` shows inherits from the `<use>`. That isn't followed: it has the values of the
//! place it is written in, and a warning names the properties a `<use>` would change.

use std::collections::HashMap;
use std::rc::Rc;

use craft_svg::tree::usvg::roxmltree;

use super::css::{Styles, XNode, split_decls, strip_comments};
use super::{Edits, SVG_NS, href};

/// The most bytes a value may have once its `var()`s are replaced: properties that each hold the
/// one before twice double in size. Past it a value can't be used, as in browsers, which have
/// limits of their own.
const MAX_VALUE: usize = 64 << 10;

/// The most bytes `var()`s may put in the values of a document, all together.
const MAX_ADDED: usize = 16 << 20;

/// The most custom properties a warning names.
const NAMED: usize = 3;

/// The most custom properties around `<use>`s, each counted at each `<use>`, that are looked at for
/// a warning.
const MAX_AT_USES: usize = 100_000;

/// The properties import reads, each with its value when it counts as not set.
const PROPERTIES: [(&str, &str); 58] = [
    ("baseline-shift", "baseline"),
    ("clip-path", "none"),
    ("clip-rule", "inherit"),
    ("color", "inherit"),
    ("color-interpolation", "inherit"),
    ("color-interpolation-filters", "inherit"),
    ("direction", "inherit"),
    ("display", "inline"),
    ("fill", "inherit"),
    ("fill-opacity", "inherit"),
    ("fill-rule", "inherit"),
    ("filter", "none"),
    ("flood-color", "black"),
    ("flood-opacity", "1"),
    ("font", "inherit"),
    ("font-family", "inherit"),
    ("font-feature-settings", "inherit"),
    ("font-kerning", "inherit"),
    ("font-size", "inherit"),
    ("font-stretch", "inherit"),
    ("font-style", "inherit"),
    ("font-variant", "inherit"),
    ("font-variation-settings", "inherit"),
    ("font-weight", "inherit"),
    ("image-rendering", "inherit"),
    ("isolation", "auto"),
    ("letter-spacing", "inherit"),
    ("lighting-color", "white"),
    ("marker", "inherit"),
    ("marker-end", "inherit"),
    ("marker-mid", "inherit"),
    ("marker-start", "inherit"),
    ("mask", "none"),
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

fn is_name(c: char) -> bool {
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
/// doesn't.
pub(super) fn is_valid(value: &str) -> bool {
    !has_var(value)
        || tokens(value).iter().all(|t| !matches!(t, Token::Var(name, _) if !name.starts_with("--") || name.contains(char::is_whitespace)))
}

/// Does `css` have a `var(`, in any case?
pub(super) fn has_var(css: &str) -> bool {
    css.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"var("))
}

/// `css` (a style sheet, or a `style` attribute) without the declarations of custom properties and
/// those with a `var()`, and without comments. `None` when it has none.
fn without_variables(css: &str) -> Option<String> {
    if !css.contains("--") && !has_var(css) {
        return None;
    }
    let css = strip_comments(css);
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
}

impl Scope {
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
        // Next to what a `var()` gave, a name or number is another one: `var(--n)px` isn't a length.
        let mut apart = false;
        for token in tokens(value) {
            let in_var = open.len() > 1;
            let Some((depth, used)) = open.last_mut() else { break };
            let text = match token {
                Token::Var(name, fallback) => {
                    let found = if *used { get(self, name) } else { None };
                    let needed = *used && found.is_none();
                    if needed && !fallback {
                        return Err(name);
                    }
                    open.push((0, needed));
                    apart = true;
                    if let Some(found) = found {
                        if found.len() > self.room.min(MAX_VALUE.saturating_sub(out.len())) {
                            return Err(name);
                        }
                        self.room -= found.len();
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
            let value = replaced.and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                "initial" => None,
                "inherit" | "unset" | "revert" | "revert-layer" => self.get(name),
                // Too long to be used.
                _ => Some(v.trim().into()).filter(|v: &Rc<str>| v.len() <= MAX_VALUE),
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
    /// The elements around the walk that `<use>`s show, by their place in `shown`.
    inside: Vec<usize>,
    /// What each `<use>` shows, with a custom property set around it and its value there.
    at_use: Vec<(usize, String, Value)>,
}

/// The id `<use>` `u` shows.
fn target<'a>(u: XNode<'a, '_>) -> Option<&'a str> {
    href(u)?.strip_prefix('#')
}

impl<'a> Uses<'a> {
    fn new(xml: &'a roxmltree::Document) -> Self {
        let mut ids = HashMap::new();
        for id in xml.descendants().filter(|n| n.tag_name().name() == "use").filter_map(target) {
            let next = ids.len();
            ids.entry(id).or_insert(next);
        }
        Uses { shown: vec![HashMap::new(); ids.len()], ids, ..Default::default() }
    }

    /// Note that what `<use>`s may show refers to custom property `name`.
    fn refers(&mut self, name: &str, scope: &Scope) {
        if scope.is_shown(name) {
            return;
        }
        let value = scope.get(name);
        for at in &self.inside {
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

/// The names `names`, each once, for a warning.
fn listed(names: impl Iterator<Item = String>) -> Option<String> {
    let mut each: Vec<String> = vec![];
    for name in names {
        if !each.contains(&name) {
            each.push(name);
        }
        if each.len() > NAMED {
            break;
        }
    }
    let more = if each.len() > NAMED { " and others" } else { "" };
    each.truncate(NAMED);
    (!each.is_empty()).then(|| format!("{}{more}", each.join(", ")))
}

/// An element the walk is in.
struct Open<'a, 'i> {
    node: XNode<'a, 'i>,
    /// The custom properties it sets, each with whether that changes the value it had.
    names: Vec<(String, bool)>,
    /// Does a `<use>` show it?
    shown: bool,
}

/// The walk through the document.
struct Walk<'a, 'i> {
    scope: Scope,
    uses: Uses<'a>,
    /// The elements it is in, the root first.
    open: Vec<Open<'a, 'i>>,
    /// The custom properties that have no value where one is needed.
    missing: Vec<String>,
}

impl<'a, 'i> Walk<'a, 'i> {
    /// Leave the last element entered.
    fn leave(&mut self) {
        let Some(left) = self.open.pop() else { return };
        for (name, _) in left.names {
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
        self.uses.inside.extend(shown);
        // A value that is the parent's too changes nothing for what a `<use>` shows.
        let names = own.iter().map(|(name, value)| (name.to_string(), !same(&self.scope.get(name), value))).collect();
        for (name, value) in own {
            self.scope.values.entry(name.to_string()).or_default().push((value, !self.uses.inside.is_empty()));
        }
        self.open.push(Open { node: n, names, shown: shown.is_some() });
        if let Some(at) = target(n).filter(|_| n.tag_name().name() == "use").and_then(|id| self.uses.ids.get(id)).copied() {
            let changed = self.open.iter().flat_map(|o| &o.names).filter(|(_, changed)| *changed);
            let room = MAX_AT_USES.saturating_sub(self.uses.at_use.len());
            self.uses.at_use.extend(changed.take(room).map(|(name, _)| (at, name.clone(), self.scope.get(name))));
        }
    }

    /// `value` of a property that is `unset` when it counts as not set. `counts`: nothing else sets
    /// the property.
    fn value(&mut self, value: &str, unset: &str, counts: bool) -> String {
        if !self.uses.inside.is_empty() {
            for token in tokens(value) {
                if let Token::Var(name, _) = token {
                    self.uses.refers(name, &self.scope);
                }
            }
        }
        match self.scope.replaced(value, Scope::get) {
            Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
                "" | "unset" | "revert" | "revert-layer" => unset.to_string(),
                // usvg doesn't read `initial`, and gives an inherited property its initial value then.
                "initial" if unset != "inherit" => unset.to_string(),
                _ => v.trim().to_string(),
            },
            Err(name) => {
                if counts && self.missing.len() <= NAMED && !self.missing.iter().any(|m| m == name) {
                    self.missing.push(name.chars().take(60).collect());
                }
                unset.to_string()
            }
        }
    }

    /// Set the properties of element `n` that `declared`, or its attributes, give with a `var()`.
    fn write(&mut self, svg: &str, n: XNode, declared: &HashMap<String, String>, edits: &mut Edits) {
        // A shorthand goes before the declarations kept, so the longhands beside it still apply.
        let (mut first, mut style) = (String::new(), vec![]);
        for (name, unset) in PROPERTIES {
            if let Some(value) = declared.get(name).filter(|v| has_var(v)) {
                let value = self.value(value, unset, true);
                if matches!(name, "font" | "marker") {
                    first.push_str(&format!("{name}:{value};"));
                } else {
                    style.push(format!("{name}:{value}"));
                }
            }
            // Browsers don't read a `var()` in a `transform` attribute.
            let attribute = n.attributes().find(|a| a.name() == name && a.namespace().is_none() && name != "transform");
            if let Some(a) = attribute.filter(|a| has_var(a.value())) {
                let value = strip_comments(a.value());
                let value = if is_valid(&value) { self.value(&value, unset, !declared.contains_key(name)) } else { unset.to_string() };
                edits.set_value(a, &crate::xml_escape(&value));
            }
        }
        let written = n.attribute("style").unwrap_or_default();
        let kept = without_variables(written);
        if kept.is_some() || !style.is_empty() || !first.is_empty() {
            let kept = kept.as_deref().unwrap_or(written);
            let between = if kept.trim().is_empty() || style.is_empty() { "" } else { ";" };
            edits.set(svg, n, "style", &crate::xml_escape(&format!("{first}{kept}{between}{}", style.join(";"))));
        }
    }
}

/// Where the content of element `n` is in `svg`; `None` when it has none.
fn content(svg: &str, n: XNode) -> Option<std::ops::Range<usize>> {
    n.first_child()?;
    // Past the attributes, whose values may hold a `>`.
    let from = n.attributes().map(|a| a.range().end).max().unwrap_or(n.range().start);
    let start = from + svg.get(from..)?.find('>')? + 1;
    let end = svg.get(..n.range().end)?.rfind("</")?;
    (start <= end).then_some(start..end)
}

/// The warning for an SVG that can't be read with its custom properties worked out: too large then,
/// or edited twice where an entity stands for the element. It is read as it is written.
pub(super) const UNRESOLVED: &str = "CSS variables couldn't be worked out";

/// An SVG without custom properties or `var()`s.
pub(super) struct Resolved {
    pub(super) svg: String,
    pub(super) warnings: Vec<String>,
}

/// `svg`, whose XML is `xml`, with its custom properties worked out (see the module); `None` when it
/// has none. `markers`: `svg`, or [`Prescan::markers`](super::depth::Prescan::markers) of it.
pub(super) fn resolve(svg: &str, markers: &str, xml: &roxmltree::Document) -> Option<Resolved> {
    let elements = || xml.descendants().filter(XNode::is_element);
    let sheet = |n: XNode| -> String { n.children().filter(XNode::is_text).filter_map(|t| t.text()).collect() };
    let sheets: Vec<(XNode, String)> =
        elements().filter(|n| n.tag_name().name() == "style").filter_map(|n| Some((n, without_variables(&sheet(n))?))).collect();
    if sheets.is_empty() && !has_var(markers) && !elements().any(|n| n.attribute("style").is_some_and(|css| css.contains("--"))) {
        return None;
    }
    let mut edits = Edits::default();
    for (n, css) in sheets {
        if let Some(range) = content(svg, n) {
            edits.replace(range, crate::xml_escape(&css));
        }
    }
    let css = Styles::new(xml);
    let mut walk = Walk { scope: Scope { room: MAX_ADDED, ..Default::default() }, uses: Uses::new(xml), open: vec![], missing: vec![] };
    for n in elements() {
        while walk.open.last().is_some_and(|o| Some(o.node) != n.parent_element()) {
            walk.leave();
        }
        let declared = css.declared(n);
        walk.enter(n, &declared);
        if matches!(n.tag_name().namespace(), None | Some(SVG_NS)) {
            walk.write(svg, n, &declared, &mut edits);
        }
    }
    let mut warnings = vec![];
    if let Some(names) = listed(walk.missing.into_iter()) {
        warnings.push(format!("CSS variables without a usable value were left out: {names}"));
    }
    if let Some(names) = listed(walk.uses.changed()) {
        warnings.push(format!("CSS variables set on or around a <use> don't change what it shows: {names}"));
    }
    match edits.apply(svg) {
        std::borrow::Cow::Owned(svg) => Some(Resolved { svg, warnings }),
        std::borrow::Cow::Borrowed(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(style: &str, body: &str) -> Resolved {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" style="{style}">{body}</svg>"#);
        resolve(&svg, &svg, &roxmltree::Document::parse(&svg).unwrap()).unwrap()
    }

    /// Each property holds the one before twice: 2^60 bytes, never made.
    #[test]
    fn values_that_double_in_size_have_no_value_past_the_limit() {
        let chain: String = (1..=60).map(|i| format!("--v{i}:var(--v{0}) var(--v{0});", i - 1)).collect();
        let out = resolved(&format!("--v0:red;{chain}"), r#"<path fill="var(--v60)"/><path stroke="var(--v2)"/>"#);
        assert!(out.svg.contains(r#"stroke="red red red red""#), "{}", out.svg);
        assert!(out.svg.len() < 1000, "{}", out.svg.len());
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    }

    /// Many values just short enough stop at the limit they share.
    #[test]
    fn what_variables_add_to_a_document_is_limited() {
        let long = "x".repeat(MAX_VALUE);
        let paths = 2 * MAX_ADDED / MAX_VALUE;
        let out = resolved(&format!("--v:{long}"), &r#"<path fill="var(--v)"/>"#.repeat(paths));
        assert_eq!(out.svg.matches(&long).count(), MAX_ADDED / MAX_VALUE);
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    }

    /// Long chains, long cycles and deeply nested fallbacks are followed without recursion.
    #[test]
    fn long_chains_and_deep_fallbacks_are_followed() {
        const N: usize = 20_000;
        let chain: String = (0..N).map(|i| format!("--v{i}:var(--v{});", i + 1)).collect();
        let fill = r#"<path fill="var(--v0, lime)"/>"#;
        assert!(resolved(&format!("{chain}--v{N}:red"), fill).svg.contains(r#"fill="red""#));
        assert!(resolved(&format!("{chain}--v{N}:var(--v0)"), fill).svg.contains(r#"fill="lime""#));
        let nested = format!("{}red{}", "var(--no,".repeat(N), ")".repeat(N));
        assert!(resolved("", &format!(r#"<path fill="{nested}"/>"#)).svg.contains(r#"fill="red""#));
    }

    #[test]
    fn what_a_variable_gives_is_apart_from_the_text_beside_it() {
        let out = resolved("--n:9;--f:rgb", r#"<path stroke-width="var(--n)px"/><path fill="var(--f)(1,2,3)"/>"#);
        assert!(out.svg.contains(r#""9 px""#) && out.svg.contains(r#""rgb (1,2,3)""#), "{}", out.svg);
    }

    #[test]
    fn an_svg_without_variables_is_left_as_it_is() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><!-- a:b --><style>.a--b{fill:red}</style><path class="a--b" style="font-family:'a--b'" d="M0 0h1"/></svg>"#;
        assert!(resolve(svg, svg, &roxmltree::Document::parse(svg).unwrap()).is_none());
    }
}
