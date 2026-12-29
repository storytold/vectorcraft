//! The style cascade for the `<text>` pre-pass: `<style>` rules, the `style` attribute and
//! presentation attributes.
//!
//! Selectors: type, `*`, `#id`, any number of `.class`es, `[attr]` / `[attr=value]`, `:root` and `:not()` of a
//! list of those, combined by descendant (space) and child (`>`) combinators. Rules with other
//! selectors (other pseudo-classes, sibling combinators, namespaces) never match, and at-rule blocks (`@media`, `@font-face`…) are
//! skipped. Precedence: `!important`, then the `style` attribute, then specificity, then source
//! order; a presentation attribute applies only when no rule sets the property.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_svg::tree::usvg::roxmltree;

use super::budget::value;
use super::colors::is_color;
use super::scan::find_any;
use super::{DEFAULT_FONT_SIZE, text, variables};

pub(super) type XNode<'a, 'i> = roxmltree::Node<'a, 'i>;

/// `name: value` declarations of a block or `style` attribute, with their `!important` flag. The
/// `font` and `marker` shorthands become their longhands, as usvg reads them for the rest of the
/// drawing (#1557).
pub(super) fn parse_decls(s: &str) -> Vec<(String, String, bool)> {
    let s = strip_comments_in_declarations(s);
    split_decls(&s)
        .into_iter()
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            let k = k.trim();
            let v = trim_value(k, v);
            let stem = v.len().checked_sub("important".len()).and_then(|i| v.get(..i).zip(v.get(i..)));
            let flagged = stem.filter(|(_, kw)| kw.eq_ignore_ascii_case("important"));
            let (v, important) = match flagged.map(|(h, _)| trim_value(k, h)).and_then(|v| v.strip_suffix('!')) {
                Some(v) => (trim_value(k, v), true),
                None => (v, false),
            };
            // The names of custom properties are case-sensitive.
            let k = if k.starts_with("--") { k.to_string() } else { k.to_ascii_lowercase() };
            Some((k, v.to_string(), important))
        })
        .filter(|(k, v, _)| variables::is_valid(v) && (k != "white-space" || variables::has_var(v) || is_white_space(v)))
        .flat_map(|(k, v, important)| match k.as_str() {
            // Its longhands are known once the variable is: each keeps the place of the shorthand.
            "font" if variables::has_var(&v) => FONT.map(|k| (k.to_string(), format!("{UNSPLIT_FONT}{v}"), important)).to_vec(),
            "marker" => ["marker-start", "marker-mid", "marker-end"].map(|k| (k.to_string(), v.clone(), important)).to_vec(),
            "font" if reverts_layer(&v) => FONT.map(|k| (k.to_string(), v.clone(), important)).to_vec(),
            "font" => font_longhands(&v).into_iter().map(|(k, v)| (k.to_string(), v, important)).collect(),
            _ => vec![(k, v, important)],
        })
        .collect()
}

/// `value` of property `name` without the spaces around it. Only those of CSS
/// (<https://www.w3.org/TR/css-syntax-3/#whitespace>) are left out of a `white-space` and of a custom property, which
/// can give it one: a no-break space is part of the value, which `white-space` then doesn't have.
pub(super) fn trim_value<'a>(name: &str, value: &'a str) -> &'a str {
    if name.eq_ignore_ascii_case("white-space") || name.starts_with("--") { value.trim_ascii() } else { value.trim() }
}

/// Is `value` one that `white-space` has? A declaration with another one counts as not written, so it doesn't
/// override the ones before it (<https://www.w3.org/TR/css-syntax-3/#error-handling>).
pub(super) fn is_white_space(value: &str) -> bool {
    let value = value.trim_ascii().to_ascii_lowercase();
    let alone = ["normal", "pre", "pre-wrap", "pre-line", "initial", "inherit", "unset", "revert", "revert-layer"];
    if alone.contains(&value.as_str()) {
        return true;
    }
    // Or a value of `white-space-collapse`, one of `text-wrap-mode`, or both in any order
    // (<https://www.w3.org/TR/css-text-4/#white-space-property>).
    let collapse = ["collapse", "preserve", "preserve-breaks", "preserve-spaces", "break-spaces"];
    let wrap = ["wrap", "nowrap"];
    match value.split_ascii_whitespace().collect::<Vec<_>>()[..] {
        [one] => collapse.contains(&one) || wrap.contains(&one),
        [a, b] => (collapse.contains(&a) && wrap.contains(&b)) || (wrap.contains(&a) && collapse.contains(&b)),
        _ => false,
    }
}

/// The `style` attribute of `n`, not one in another namespace.
pub(super) fn style<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "style" && a.namespace().is_none()).map(|a| a.value())
}

/// Splits on the `;`s that are outside quoted strings and parentheses (`url(data:…;base64,…)`).
pub(super) fn split_decls(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote, mut escaped) = (0, 0usize, None::<char>, false);
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else {
            match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ';' if depth == 0 => {
                    parts.push(s.get(start..i).unwrap_or_default());
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    parts.push(s.get(start..).unwrap_or_default());
    parts
}

/// The properties [`font_longhands`] gives.
const FONT: [&str; 10] = [
    "font-style",
    "font-variant",
    "font-weight",
    "font-stretch",
    "font-kerning",
    "font-size",
    "font-family",
    "font-feature-settings",
    "font-optical-sizing",
    "font-variation-settings",
];

/// What the value of each of [`FONT`] starts with when it is a whole `font` shorthand with a `var()`: a
/// private use character.
pub(super) const UNSPLIT_FONT: char = '\u{F8FF}';

/// The initial `font-size` as a length: usvg takes `medium` for the size of the element around.
pub(super) fn initial_font_size() -> String {
    format!("{DEFAULT_FONT_SIZE}px")
}

/// The `font-size` of the element around, as usvg reads it: it takes `inherit` for that size as it is
/// written, so that one in `em` counts twice.
pub(super) const INHERITED_FONT_SIZE: &str = "1em";

/// Whether `v` is a keyword that sets every longhand of `font`
/// (<https://www.w3.org/TR/css-cascade-4/#defaulting-keywords>). `revert-layer` isn't one: in a `style`
/// attribute it brings back what the style sheets set.
pub(super) fn is_font_keyword(v: &str) -> bool {
    ["initial", "inherit", "unset", "revert"].iter().any(|k| v.trim().eq_ignore_ascii_case(k))
}

/// Whether `v` is the keyword `revert-layer`.
fn reverts_layer(v: &str) -> bool {
    v.trim().eq_ignore_ascii_case("revert-layer")
}

/// The properties that `decls`, the declarations of a `style` attribute, set to `revert-layer` in the
/// end: none of `decls` sets them then, important or not
/// (<https://www.w3.org/TR/css-cascade-5/#revert-layer>). `counts` says whether a value of a property
/// is one.
fn rolled_back(decls: &[(String, String, bool)], counts: impl Fn(&str, &str) -> bool) -> HashSet<&str> {
    let mut last: HashMap<&str, (bool, bool)> = HashMap::new();
    if decls.iter().any(|(_, v, _)| reverts_layer(v)) {
        for (k, v, important) in decls.iter().filter(|(k, v, _)| reverts_layer(v) || counts(k, v)) {
            if last.get(k.as_str()).is_none_or(|(was, _)| important >= was) {
                last.insert(k, (*important, reverts_layer(v)));
            }
        }
    }
    last.into_iter().filter(|(_, (_, reverts))| *reverts).map(|(k, _)| k).collect()
}

/// `style`, the text of a `style` attribute, without its `revert-layer`s and the declarations they roll
/// back ([`rolled_back`]): what is left means the same to a cascade that doesn't know the keyword. None
/// when it has none. A `font` with a `var()` stays whole unless each of its longhands is rolled back, and
/// a `revert-layer` that rolls back some of them stays beside it.
pub(super) fn without_rolled_back(style: &str, counts: impl Fn(&str, &str) -> bool) -> Option<String> {
    if !style.to_ascii_lowercase().contains("revert-layer") {
        return None;
    }
    let decls = parse_decls(style);
    if !decls.iter().any(|(_, v, _)| reverts_layer(v)) {
        return None;
    }
    let rolled = rolled_back(&decls, counts);
    let goes = |(k, v, _): &(String, String, bool)| reverts_layer(v) || rolled.contains(k.as_str());
    let unsplit = decls.iter().any(|d| d.1.starts_with(UNSPLIT_FONT) && !goes(d));
    let mut kept: Vec<String> = vec![];
    let text = strip_comments_in_declarations(style);
    for decl in split_decls(&text).into_iter().filter(|d| !d.trim().is_empty()) {
        let own = parse_decls(decl);
        if !own.is_empty() && own.iter().all(goes) {
            // The cascade that splits the `font` rolls back its part.
            if unsplit && own.iter().all(|(k, v, _)| reverts_layer(v) && FONT.contains(&k.as_str())) {
                kept.push(decl.to_string());
            }
            continue;
        }
        if !own.iter().any(goes) || own.iter().any(|(_, v, _)| v.starts_with(UNSPLIT_FONT)) {
            kept.push(decl.to_string());
            continue;
        }
        for (k, v, important) in own.iter().filter(|d| !goes(d)) {
            let v = if k == "font-size" && v == "inherit" { INHERITED_FONT_SIZE } else { v.as_str() };
            kept.push(format!("{k}:{v}{}", if *important { "!important" } else { "" }));
        }
    }
    Some(kept.join(";"))
}

/// Whether CSS may take `value` for a value of property `name`: whether one with a `var()` is one is
/// known once the variable is.
pub(super) fn may_be_value(name: &str, value: &str) -> bool {
    value.starts_with(UNSPLIT_FONT) || text::is_value(name, value) || variables::has_reference(value)
}

/// Whether a family of the list `families` is a keyword that CSS keeps for itself, without quotes: CSS then
/// ignores the declaration (<https://www.w3.org/TR/css-fonts-4/#family-name-syntax>).
fn names_css_wide_family(families: &str) -> bool {
    let (mut quote, mut escaped) = (None, false);
    let mut names = families.split(|c: char| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match quote {
            _ if c == '\\' => escaped = true,
            Some(q) if c == q => quote = None,
            None if matches!(c, '\'' | '"') => quote = Some(c),
            _ => {}
        }
        c == ',' && quote.is_none()
    });
    names.any(|name| crate::css::is_css_wide(name.trim()))
}

/// The longhands of a `font` shorthand: those it leaves out back to their initial values, among them
/// the settings it can't give (<https://www.w3.org/TR/css-fonts-4/#font-prop>). A keyword
/// ([`is_font_keyword`]) sets each of them, with `initial` the family to the one inherited, as its
/// initial value depends on the viewer. None when it doesn't parse or names such a keyword as a family
/// (`12px inherit`): it is then ignored, as in CSS.
pub(super) fn font_longhands(v: &str) -> Vec<(&'static str, String)> {
    if is_font_keyword(v) {
        let initial = v.trim().eq_ignore_ascii_case("initial");
        let value = |k: &str| match k {
            _ if !initial => "inherit".to_string(),
            "font-family" => "inherit".to_string(),
            "font-size" => initial_font_size(),
            "font-kerning" | "font-optical-sizing" => "auto".to_string(),
            _ => "normal".to_string(),
        };
        return FONT.map(|k| (k, value(k))).to_vec();
    }
    let Ok(f) = svgtypes::FontShorthand::from_str(v) else { return Vec::new() };
    if names_css_wide_family(f.font_family) {
        return Vec::new();
    }
    let or = |o: Option<&str>| o.unwrap_or("normal").to_string();
    vec![
        ("font-style", or(f.font_style)),
        ("font-variant", or(f.font_variant)),
        ("font-weight", or(f.font_weight)),
        ("font-stretch", or(f.font_stretch)),
        ("font-kerning", "auto".to_string()),
        ("font-size", f.font_size.to_string()),
        ("font-family", f.font_family.to_string()),
        ("font-feature-settings", or(None)),
        ("font-optical-sizing", "auto".to_string()),
        ("font-variation-settings", or(None)),
    ]
}

/// One compound selector (`text.a.b#c[x=y]`).
#[derive(Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
    /// How many `:root`s it has.
    root: u32,
    /// The compounds of `:not()`s: the element must match none of them.
    nots: Vec<Compound>,
}

impl Compound {
    fn matches(&self, n: XNode) -> bool {
        self.tag.as_deref().is_none_or(|t| n.tag_name().name() == t)
            && self.id.as_deref().is_none_or(|id| n.attribute("id") == Some(id))
            && (self.classes.is_empty() || n.attribute("class").is_some_and(|c| self.classes.iter().all(|k| c.split_whitespace().any(|x| x == k))))
            && self.attrs.iter().all(|(a, v)| n.attribute(a.as_str()).is_some_and(|x| v.as_deref().is_none_or(|v| x == v)))
            && (self.root == 0 || n.parent_element().is_none())
            && !self.nots.iter().any(|c| c.matches(n))
    }

    /// The tests [`Compound::matches`] makes of `n` at most, its `:not()`s' included: one for the
    /// compound, [`scan_tests`] of `n`'s attributes for each attribute it looks up, and for each
    /// of its classes, [`scan_tests`] of `n`'s class list.
    fn tests(&self, n: XNode) -> u64 {
        let lookups = u64::from(self.id.is_some()) + u64::from(!self.classes.is_empty()) + self.attrs.len() as u64;
        let mut tests = lookups.saturating_mul(scan_tests(n.attributes().len())).saturating_add(1);
        if !self.classes.is_empty() {
            let list = scan_tests(n.attribute("class").map_or(0, str::len));
            tests = tests.saturating_add((self.classes.len() as u64).saturating_mul(list));
        }
        self.nots.iter().map(|c| c.tests(n)).fold(tests, u64::saturating_add)
    }
}

/// The tests a scan of `len` attributes or bytes counts as: one, and one more for every 16.
pub(super) fn scan_tests(len: usize) -> u64 {
    1 + len as u64 / 16
}

/// A complex selector, rightmost compound first; each compound's flag says whether it must be the
/// child (true) or a descendant (false) of the next one.
#[derive(Debug)]
struct Selector {
    parts: Vec<(Compound, bool)>,
    /// (ids, classes and attributes, types).
    specificity: (u32, u32, u32),
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// How deep `:not()`s may nest (real style sheets nest one or two).
const MAX_NOT_NESTING: usize = 8;

#[cfg(test)]
thread_local! {
    /// How many times [`Selector::matches`] has tested a selector against an element on this thread.
    static SELECTOR_TESTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`SELECTOR_TESTS`] of this thread.
#[cfg(test)]
pub(super) fn selector_tests() -> u64 {
    SELECTOR_TESTS.get()
}

impl Selector {
    /// `None` for selectors this cascade doesn't support (they never match).
    fn parse(s: &str) -> Option<Self> {
        Self::parse_nested(s, 0)
    }

    /// [`Self::parse`] for a selector `nesting` `:not()`s deep: past [`MAX_NOT_NESTING`] it is not
    /// supported, so a style sheet of `:not(:not(:not(…` can't exhaust the stack.
    fn parse_nested(s: &str, nesting: usize) -> Option<Self> {
        fn ident(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
            let mut out = String::new();
            while let Some(&c) = chars.peek().filter(|c| is_ident(**c)) {
                out.push(c);
                chars.next();
            }
            (!out.is_empty()).then_some(out)
        }
        // Compounds left to right; `links[i]` joins compounds i and i + 1 (true = child).
        let mut comps: Vec<Compound> = vec![];
        let mut links: Vec<bool> = vec![];
        let mut cur: Option<Compound> = None;
        let mut link: Option<bool> = None;
        // What the `:not()`s add: the specificity of each one's most specific argument.
        let mut not_specificity = (0, 0, 0);
        let mut chars = s.trim().chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || c == '>' {
                chars.next();
                comps.extend(cur.take());
                if comps.is_empty() {
                    return None;
                }
                link = Some(c == '>' || link == Some(true));
                continue;
            }
            let comp = match &mut cur {
                Some(comp) => comp,
                None => {
                    if !comps.is_empty() {
                        links.push(link.take()?);
                    }
                    cur.insert(Compound::default())
                }
            };
            match c {
                '*' => {
                    chars.next();
                }
                '#' => {
                    chars.next();
                    comp.id = Some(ident(&mut chars)?);
                }
                '.' => {
                    chars.next();
                    comp.classes.push(ident(&mut chars)?);
                }
                '[' => {
                    chars.next();
                    let body: String = chars.by_ref().take_while(|c| *c != ']').collect();
                    let (name, value) = match body.split_once('=') {
                        Some((n, v)) => (n.trim(), Some(v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())),
                        None => (body.trim(), None),
                    };
                    if name.is_empty() || !name.chars().all(is_ident) {
                        return None;
                    }
                    comp.attrs.push((name.to_string(), value));
                }
                ':' => {
                    chars.next();
                    let class = ident(&mut chars)?;
                    if class.eq_ignore_ascii_case("root") {
                        comp.root += 1;
                        continue;
                    }
                    if nesting >= MAX_NOT_NESTING || !class.eq_ignore_ascii_case("not") || chars.next() != Some('(') {
                        return None;
                    }
                    let mut depth = 1;
                    let mut arg = String::new();
                    for c in chars.by_ref() {
                        match c {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                        if depth == 0 {
                            break;
                        }
                        arg.push(c);
                    }
                    if depth != 0 {
                        return None;
                    }
                    // A list of compound selectors (each may hold a `:not()` of its own).
                    let mut most = (0, 0, 0);
                    for a in top_level_commas(&arg) {
                        let s = Self::parse_nested(a, nesting + 1)?;
                        let [(c, _)]: [(Compound, bool); 1] = s.parts.try_into().ok()?;
                        most = most.max(s.specificity);
                        comp.nots.push(c);
                    }
                    not_specificity = (not_specificity.0 + most.0, not_specificity.1 + most.1, not_specificity.2 + most.2);
                }
                c if is_ident(c) => comp.tag = Some(ident(&mut chars)?),
                _ => return None,
            }
        }
        // A trailing `>` has nothing to apply to.
        if cur.is_none() && link == Some(true) {
            return None;
        }
        comps.extend(cur);
        if comps.is_empty() {
            return None;
        }
        let mut specificity = not_specificity;
        for c in &comps {
            specificity.0 += c.id.is_some() as u32;
            specificity.1 += (c.classes.len() + c.attrs.len()) as u32 + c.root;
            specificity.2 += c.tag.is_some() as u32;
        }
        // Rightmost first, each with its link to the compound on its left.
        let parts = comps.into_iter().enumerate().rev().map(|(i, c)| (c, i.checked_sub(1).and_then(|k| links.get(k)).is_some_and(|l| *l))).collect();
        Some(Self { parts, specificity })
    }

    /// Does it have a `:not()`, or a `:root`, which usvg drops too?
    fn has_not(&self) -> bool {
        self.parts.iter().any(|(c, _)| !c.nots.is_empty() || c.root > 0)
    }

    fn matches(&self, n: XNode) -> bool {
        #[cfg(test)]
        SELECTOR_TESTS.set(SELECTOR_TESTS.get().saturating_add(1));
        self.matches_counting(n, &mut 0, None)
    }

    /// [`Self::matches`], counting the tests of each compound tested against an element in
    /// `steps` ([`Compound::tests`]), those of its `:not()`s included. Once `steps` passes `most`,
    /// no compound matches any more.
    fn matches_within(&self, n: XNode, steps: &mut u64, most: u64) -> bool {
        self.matches_counting(n, steps, Some(most))
    }

    /// [`Self::matches_within`] when `most` is given; [`Self::matches`], counting nothing, when not.
    fn matches_counting(&self, n: XNode, steps: &mut u64, most: Option<u64>) -> bool {
        // The result of matching a selector suffix from a node depends only on the suffix and
        // the node, so memoize it: without this, every descendant step retries every matching
        // ancestor and a selector whose leftmost compound never matches makes the search
        // enumerate ancestor combinations (#1703). A suffix of `parts` is identified by its
        // length, so (suffix length, node id) is a complete key and the visited states are
        // bounded by parts × ancestors.
        type Memo = HashMap<(usize, roxmltree::NodeId), bool>;
        fn go(parts: &[(Compound, bool)], n: XNode, memo: &mut Memo, steps: &mut u64, most: Option<u64>) -> bool {
            let Some(((c, child), rest)) = parts.split_first() else { return true };
            if let Some(most) = most {
                *steps = steps.saturating_add(c.tests(n));
                if *steps > most {
                    return false;
                }
            }
            if !c.matches(n) {
                return false;
            }
            if rest.is_empty() {
                return true;
            }
            let key = (rest.len(), n.id());
            if let Some(&hit) = memo.get(&key) {
                return hit;
            }
            let hit = if *child {
                n.parent_element().is_some_and(|p| go(rest, p, memo, steps, most))
            } else {
                n.ancestors().skip(1).filter(|a| a.is_element()).any(|a| go(rest, a, memo, steps, most))
            };
            memo.insert(key, hit);
            hit
        }
        go(&self.parts, n, &mut HashMap::new(), steps, most)
    }
}

struct Rule {
    selector: Selector,
    decls: Decls,
}

/// A rule whose selector [`Selector`] doesn't support.
struct Unsupported {
    /// The selector as it is written, without comments.
    selector: String,
    /// How many supported rules come before it.
    after: usize,
    decls: Decls,
}

/// The place of a rule in the cascade, past the importance of its declarations: its specificity, then its
/// place in the source.
pub(super) type Place = ((u32, u32, u32), (usize, usize));

/// The rules filed under the id of their selector's rightmost compound, else under its first
/// class, else under its type. Rules whose rightmost compound has none of these (`*`, `[x]`) are
/// in `any`. Each list holds positions in the rule list, in source order.
#[derive(Default)]
struct Index {
    ids: HashMap<String, Vec<usize>>,
    classes: HashMap<String, Vec<usize>>,
    tags: HashMap<String, Vec<usize>>,
    any: Vec<usize>,
}

impl Index {
    fn new(rules: &[Rule]) -> Self {
        let mut index = Self::default();
        for (i, r) in rules.iter().enumerate() {
            let list = match r.selector.parts.first() {
                Some((c, _)) => match (&c.id, c.classes.first(), &c.tag) {
                    (Some(id), _, _) => index.ids.entry(id.clone()).or_default(),
                    (None, Some(class), _) => index.classes.entry(class.clone()).or_default(),
                    (None, None, Some(tag)) => index.tags.entry(tag.clone()).or_default(),
                    (None, None, None) => &mut index.any,
                },
                None => &mut index.any,
            };
            list.push(i);
        }
        index
    }

    /// The positions of the rules to test against element `n`, each once, in source order: those
    /// filed under its id, its classes and its type, and those in `any`.
    fn candidates(&self, n: XNode) -> Vec<usize> {
        let mut out = self.any.clone();
        let mut add = |list: Option<&Vec<usize>>| out.extend(list.into_iter().flatten());
        add(n.attribute("id").and_then(|id| self.ids.get(id)));
        let mut seen = HashSet::new();
        for class in n.attribute("class").into_iter().flat_map(str::split_whitespace).filter(|c| seen.insert(*c)) {
            add(self.classes.get(class));
        }
        add(self.tags.get(n.tag_name().name()));
        out.sort();
        out
    }
}

/// `list` split at the commas outside parentheses (those in a `:not()` stay).
pub(super) fn top_level_commas(list: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    list.split(move |c| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == ',' && depth == 0
    })
}

/// The style sheet or selector `css` without its `/* … */` comments (those inside quoted strings stay).
/// A comment keeps the words of a declaration on its two sides apart, with a space
/// (<https://www.w3.org/TR/css-syntax-3/#serialization>); in a selector, a space would be a combinator.
pub(super) fn strip_comments(css: &str) -> String {
    without_comments(css, false)
}

/// [`strip_comments`] for `css` that is declarations or a value: a `style` attribute, say.
pub(super) fn strip_comments_in_declarations(css: &str) -> String {
    without_comments(css, true)
}

/// [`strip_comments`]; `declarations`: `css` is all declarations, not only what its braces hold.
fn without_comments(css: &str, declarations: bool) -> String {
    let mut in_block = declarations;
    let mut text = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let mut quote = None;
    let mut escaped = false;
    // A comment came right before.
    let mut apart = false;
    while let Some(c) = chars.next() {
        let is_comment = quote.is_none() && c == '/' && chars.peek() == Some(&'*');
        if !is_comment && std::mem::take(&mut apart) {
            let joins = variables::is_name(c) || matches!(c, '.' | '%' | '(');
            if in_block && joins && text.ends_with(variables::is_name) {
                text.push(' ');
            }
        }
        if let Some(q) = quote {
            text.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            text.push(c);
        } else if is_comment {
            chars.next();
            let mut prev_star = false;
            for c in chars.by_ref() {
                if prev_star && c == '/' {
                    break;
                }
                prev_star = c == '*';
            }
            apart = true;
        } else {
            match c {
                '{' => in_block = true,
                '}' => in_block = declarations,
                _ => {}
            }
            text.push(c);
        }
    }
    text
}

/// `name: value` declarations, as [`parse_decls`] gives them.
type Decls = Rc<Vec<(String, String, bool)>>;

/// Rules from every `<style>` element, in source order; those with a selector this cascade doesn't
/// support go in `unsupported`.
fn parse_sheet(css: &str, out: &mut Vec<Rule>, unsupported: &mut Vec<Unsupported>) {
    let text = strip_comments(css);
    let mut s = text.as_str();
    loop {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        let at_rule = s.starts_with('@');
        // Statement at-rules end at `;` before any block. One search finds whichever comes first.
        let ends: &[char] = if at_rule { &['{', ';'] } else { &['{'] };
        let Some(open) = find_any(s, ends) else { break };
        if s[open..].starts_with(';') {
            s = &s[open + 1..];
            continue;
        }
        let head = s[..open].trim();
        if at_rule {
            // Skip the (possibly nested) block.
            let mut depth = 0usize;
            let mut end = s.len();
            for (i, c) in s[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            s = &s[end..];
            continue;
        }
        let close = find_any(&s[open..], &['}']).map_or(s.len(), |i| open + i);
        let decls = Rc::new(parse_decls(&s[open + 1..close]));
        for sel in top_level_commas(head) {
            match Selector::parse(sel) {
                Some(selector) => out.push(Rule { selector, decls: decls.clone() }),
                None => unsupported.push(Unsupported { selector: sel.trim().to_string(), after: out.len(), decls: decls.clone() }),
            }
        }
        s = s.get(close + 1..).unwrap_or("");
    }
}

#[cfg(test)]
thread_local! {
    /// How many declarations [`counted`] has given on this thread.
    static DECLARATIONS_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`DECLARATIONS_READ`] of this thread.
#[cfg(test)]
pub(super) fn declarations_read() -> u64 {
    DECLARATIONS_READ.get()
}

/// `declarations`, each counted in [`DECLARATIONS_READ`] in tests.
pub(super) fn counted<T>(declarations: impl Iterator<Item = T>) -> impl Iterator<Item = T> {
    #[cfg(test)]
    let declarations = declarations.inspect(|_| DECLARATIONS_READ.set(DECLARATIONS_READ.get().saturating_add(1)));
    declarations
}

/// What `of` makes of each of `blocks`. The selectors of a rule share one block and follow each other,
/// so a block is read once for all of them.
fn per_block<'a, T: Clone>(blocks: impl Iterator<Item = &'a Decls>, of: impl Fn(&[(String, String, bool)]) -> T) -> Vec<T> {
    let mut last: Option<(&Decls, T)> = None;
    let mut out = vec![];
    for block in blocks {
        let made = match last.take() {
            Some((before, made)) if Rc::ptr_eq(before, block) => made,
            _ => of(block),
        };
        out.push(made.clone());
        last = Some((block, made));
    }
    out
}

/// What the declarations of a rule come to.
#[derive(Clone, Copy)]
struct Size {
    declarations: u64,
    /// The bytes of their names and values.
    bytes: u64,
}

impl Size {
    fn of(block: &[(String, String, bool)]) -> Self {
        let bytes = counted(block.iter()).map(|(k, v, _)| (k.len() + v.len()) as u64).fold(0, u64::saturating_add);
        Size { declarations: block.len() as u64, bytes }
    }
}

/// The cascade over one parsed document. The default has no rules.
#[derive(Default)]
pub(super) struct Styles {
    rules: Vec<Rule>,
    /// The [`Size`] of each of `rules`.
    sizes: Vec<Size>,
    index: Index,
    /// The rules whose selectors aren't supported.
    unsupported: Vec<Unsupported>,
    /// Does [`Self::declared`] give the longhands of a `font` with a `var()` ([`UNSPLIT_FONT`])? When not,
    /// it leaves that declaration out, as one that can't be read.
    unsplit_fonts: bool,
    /// Declared properties of each element queried so far.
    cache: RefCell<HashMap<roxmltree::NodeId, Rc<HashMap<String, String>>>>,
    /// Those of them whose `!important` overrides another of a rule, for [`variables`], of the elements
    /// that have any.
    over_important: RefCell<HashMap<roxmltree::NodeId, HashSet<String>>>,
}

impl Styles {
    pub(super) fn new(doc: &roxmltree::Document) -> Self {
        let (mut rules, mut unsupported) = (vec![], vec![]);
        for st in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "style") {
            if st.attribute("type").is_some_and(|t| !t.trim().is_empty() && t.trim() != "text/css") {
                continue;
            }
            // Not that of XML comments.
            let css: String = st.children().filter(XNode::is_text).filter_map(|c| c.text()).collect();
            parse_sheet(&css, &mut rules, &mut unsupported);
        }
        let index = Index::new(&rules);
        let sizes = per_block(rules.iter().map(|r| &r.decls), Size::of);
        Self { rules, sizes, index, unsupported, unsplit_fonts: false, cache: RefCell::default(), over_important: RefCell::default() }
    }

    /// The cascade with [`UNSPLIT_FONT`] values, for [`variables`] to work out.
    pub(super) fn with_unsplit_fonts(doc: &roxmltree::Document) -> Self {
        Self { unsplit_fonts: true, ..Self::new(doc) }
    }

    /// Do the document's style sheets have any rules?
    pub(super) fn has_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    /// Properties set on `n` by rules and its `style` attribute, after the cascade. A value that CSS
    /// ignores ([`text::is_value`]) overrides none. `revert-layer` ([`rolled_back`]) in the `style`
    /// leaves what the rules set, and in a rule what the presentation attribute does, as cascade layers
    /// aren't read. A color that a rule reverts keeps the keyword, which [`super::colors`] reads as `unset`.
    pub(super) fn declared(&self, n: XNode) -> Rc<HashMap<String, String>> {
        if let Some(m) = self.cache.borrow().get(&n.id()) {
            return m.clone();
        }
        // (important, inline, specificity, order) → highest wins.
        type Key = (bool, bool, (u32, u32, u32), usize);
        let mut best: HashMap<String, (Key, String)> = HashMap::new();
        let counts = |name: &str, value: &str| (self.unsplit_fonts || !value.starts_with(UNSPLIT_FONT)) && may_be_value(name, value);
        let mut put = |name: &str, value: &str, key: Key| {
            if !counts(name, value) {
                return;
            }
            if best.get(name).is_none_or(|(k, _)| key >= *k) {
                best.insert(name.to_string(), (key, value.to_string()));
            }
        };
        // A block counts with the most specific of its selectors that match.
        let (mut order, mut important) = (0, HashSet::new());
        for (block, specificity) in self.matching_blocks(n, Ord::max) {
            for (k, v, imp) in counted(block.iter()) {
                // One with a `var()` is taken out of its rule.
                if self.unsplit_fonts && *imp && !variables::has_reference(v) && !v.starts_with(UNSPLIT_FONT) {
                    important.insert(k.clone());
                }
                order += 1;
                put(k, v, (*imp, false, specificity, order));
            }
        }
        if let Some(st) = style(n) {
            let decls = parse_decls(st);
            let rolled = rolled_back(&decls, counts);
            for (k, v, imp) in decls.iter().filter(|(k, ..)| !rolled.contains(k.as_str())) {
                order += 1;
                put(k, v, (*imp, true, (0, 0, 0), order));
            }
        }
        important.retain(|k| best.get(k).is_some_and(|(key, _)| key.0));
        if !important.is_empty() {
            self.over_important.borrow_mut().insert(n.id(), important);
        }
        let set = best.into_iter().filter(|(k, (_, v))| !reverts_layer(v) || is_color(k));
        let m: Rc<HashMap<String, String>> = Rc::new(set.map(|(k, (_, v))| (k, v)).collect());
        self.cache.borrow_mut().insert(n.id(), m.clone());
        m
    }

    /// The properties [`Self::declared`] gives for `n` that a rule also gives with `!important` and without
    /// a `var()`, so that they only win with it. Only the cascade of [`Self::with_unsplit_fonts`] keeps them.
    pub(super) fn over_important(&self, n: XNode) -> HashSet<String> {
        self.declared(n);
        self.over_important.borrow().get(&n.id()).cloned().unwrap_or_default()
    }

    /// The blocks of the rules that match `n`, in source order. The selectors of a rule share one block,
    /// whose specificity is what `of` picks of those of the ones that match.
    fn matching_blocks(&self, n: XNode, of: impl Fn((u32, u32, u32), (u32, u32, u32)) -> (u32, u32, u32)) -> Vec<(&Decls, (u32, u32, u32))> {
        let mut blocks: Vec<(&Decls, (u32, u32, u32))> = vec![];
        for r in self.index.candidates(n).into_iter().filter_map(|i| self.rules.get(i)).filter(|r| r.selector.matches(n)) {
            match blocks.last_mut() {
                Some((block, specificity)) if Rc::ptr_eq(block, &r.decls) => *specificity = of(r.selector.specificity, *specificity),
                _ => blocks.push((&r.decls, r.selector.specificity)),
            }
        }
        blocks
    }

    /// The value usvg takes for property `name` of `n`, other than from a shorthand, from rules and its
    /// `style` attribute. Where CSS has the last of the `!important` declarations win, usvg keeps the first
    /// it reads: it reads the rules from the least specific on, and the `style` after them. A name in
    /// capitals in the `style` is another property to it.
    pub(super) fn declared_in_usvg(&self, n: XNode, name: &str) -> Option<String> {
        if !self.declared(n).contains_key(name) {
            return None;
        }
        let find = |block: &Decls, flag: bool| {
            let mut named = block.iter().filter(|(k, _, important)| *important == flag && k == name).map(|(_, v, _)| v.clone());
            if flag { named.next() } else { named.next_back() }
        };
        let in_rules = |blocks: Vec<(&Decls, (u32, u32, u32))>, flag: bool| -> Vec<_> {
            blocks.into_iter().filter_map(|(block, specificity)| Some((specificity, find(block, flag)?))).collect()
        };
        if let Some((_, first)) = in_rules(self.matching_blocks(n, Ord::min), true).into_iter().min_by_key(|(specificity, _)| *specificity) {
            return Some(first);
        }
        let mut last = None;
        for d in simplecss::DeclarationTokenizer::from(style(n).unwrap_or_default()).filter(|d| d.name == name) {
            last = Some(d.value.to_string());
            if d.important {
                return last;
            }
        }
        last.or_else(|| in_rules(self.matching_blocks(n, Ord::max), false).into_iter().max_by_key(|(specificity, _)| *specificity).map(|(_, v)| v))
    }

    /// The `display` usvg reads for `n`: `none`, `inherit` or, for any other, `inline`. White space around
    /// the value of the attribute makes it another.
    pub(super) fn display_in_usvg(&self, n: XNode) -> &'static str {
        match self.declared_in_usvg(n, "display").as_deref().or_else(|| value(n, "display")) {
            Some("none") => "none",
            Some("inherit") => "inherit",
            _ => "inline",
        }
    }

    /// What `of` makes of the declarations of each rule, in the order [`Styles::matches_any`] numbers the
    /// rules, and of those of each rule whose selector isn't supported, which may match any element.
    pub(super) fn of_rules<T: Clone>(&self, of: impl Fn(&[(String, String, bool)]) -> T) -> (Vec<T>, Vec<T>) {
        (per_block(self.rules.iter().map(|r| &r.decls), &of), per_block(self.unsupported.iter().map(|r| &r.decls), &of))
    }

    /// The [`Place`] of rule number `i`.
    pub(super) fn place(&self, i: usize) -> Option<Place> {
        // After the unsupported rules between it and the one before.
        self.rules.get(i).map(|r| (r.selector.specificity, (i, usize::MAX)))
    }

    /// The selectors of the rules that aren't supported, in the order of [`Styles::of_rules`], each with its
    /// rule's place in the source as [`Place`] has it.
    pub(super) fn unsupported(&self) -> impl Iterator<Item = (&str, (usize, usize))> {
        self.unsupported.iter().enumerate().map(|(i, r)| (r.selector.as_str(), (r.after, i)))
    }

    /// Does one of the rules that `picked` picks by number match `n`, whether or not another wins?
    pub(super) fn matches_any(&self, n: XNode, picked: impl Fn(usize) -> bool) -> bool {
        self.index.candidates(n).into_iter().filter(|i| picked(*i)).filter_map(|i| self.rules.get(i)).any(|r| r.selector.matches(n))
    }

    /// The numbers of the rules that `picked` picks by number and that match `n`. `steps` counts as in
    /// [`Styles::matched_bytes`]; `None` once it passes `most`.
    pub(super) fn matching(&self, n: XNode, picked: impl Fn(usize) -> bool, steps: &mut u64, most: u64) -> Option<Vec<usize>> {
        let mut found = vec![];
        for (i, r) in self.index.candidates(n).into_iter().filter_map(|i| Some((i, self.rules.get(i)?))) {
            *steps = steps.saturating_add(1);
            if picked(i) && r.selector.matches_within(n, steps, most) {
                found.push(i);
            }
            if *steps > most {
                return None;
            }
        }
        Some(found)
    }

    /// The bytes the declarations of the rules that match `n` take, names and values, each with
    /// `per_declaration` more: at least what [`Styles::declared`] keeps of them for `n`. Nothing
    /// is kept. `steps` counts the rules and compounds tested; `None` once it passes `most`.
    pub(super) fn matched_bytes(&self, n: XNode, per_declaration: u64, steps: &mut u64, most: u64) -> Option<u64> {
        let mut bytes = 0u64;
        for (r, size) in self.index.candidates(n).into_iter().filter_map(|i| self.rules.get(i).zip(self.sizes.get(i))) {
            *steps = steps.saturating_add(1);
            if r.selector.matches_within(n, steps, most) {
                bytes = bytes.saturating_add(size.declarations.saturating_mul(per_declaration)).saturating_add(size.bytes);
            }
            if *steps > most {
                return None;
            }
        }
        Some(bytes)
    }

    /// Are there rules with a `:not()` or a `:root` (which usvg's style sheets drop)?
    pub(super) fn has_not_rules(&self) -> bool {
        self.rules.iter().any(|r| r.selector.has_not())
    }

    /// The properties rules with a `:not()` or a `:root` set on `n`, each with its value after the cascade.
    /// Only the rules [`Index::candidates`] gives for `n` are tested, as in [`Styles::matched_bytes`].
    pub(super) fn set_by_not_rules(&self, n: XNode) -> Vec<(String, String)> {
        let declared = self.declared(n);
        let mut out: Vec<(String, String)> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut last: Option<&Decls> = None;
        let rules = self.index.candidates(n).into_iter().filter_map(|i| self.rules.get(i));
        for r in rules.filter(|r| r.selector.has_not() && r.selector.matches(n)) {
            // The selectors of a rule share one block.
            if last.replace(&r.decls).is_some_and(|last| Rc::ptr_eq(last, &r.decls)) {
                continue;
            }
            for (k, ..) in counted(r.decls.iter()) {
                if seen.insert(k)
                    && let Some(v) = declared.get(k)
                {
                    out.push((k.clone(), v.clone()));
                }
            }
        }
        out
    }

    /// A property specified on this element (rules and `style` beat the presentation attribute, which is
    /// none in a namespace usvg doesn't read).
    pub(super) fn own(&self, n: XNode, name: &str) -> Option<String> {
        self.declared(n).get(name).cloned().or_else(|| value(n, name).map(|v| trim_value(name, v).to_string()))
    }

    /// What `read` makes of a property specified on this element ([`Self::own`]). The value is not
    /// copied, as a long one that `read` turns down would be for each element that inherits it.
    pub(super) fn own_as<T>(&self, n: XNode, name: &str, read: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        match self.declared(n).get(name) {
            Some(v) => read(v),
            None => read(n.attribute(name)?),
        }
    }

    /// An inherited property: the nearest specified value other than `inherit`.
    pub(super) fn prop(&self, n: XNode, name: &str) -> Option<String> {
        n.ancestors().filter(|a| a.is_element()).find_map(|a| self.own(a, name).filter(|v| v != "inherit"))
    }
}

#[cfg(test)]
mod tests;
