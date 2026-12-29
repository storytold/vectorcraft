//! Colors usvg can't read, taken out of the SVG text before anything reads its styles.
//!
//! CSS ignores a declaration whose value it doesn't understand, so the one before it stands
//! (<https://www.w3.org/TR/css-syntax-3/#error-handling>). That is how a file gives a Display P3
//! color: `fill:#f00;fill:color(display-p3 1 0 0)`. usvg and the cascade of [`css`] keep the last
//! declaration instead, and usvg then paints an unreadable fill black and leaves out an unreadable
//! stroke (#14048). Such declarations are removed from `style` attributes and style sheets here, and
//! such presentation attributes too when their property is inherited (usvg reads the others as the
//! initial color), so every cascade after this one picks a color it can read. The sRGB forms usvg
//! doesn't take (`rgba(255,0,0,50%)`, `currentcolor`, `unset`) are written in one it does.
//!
//! A value with a `var()` stays as it is: whether it can be read depends on the element, and
//! [`variables`](super::variables) reads the color it gives ([`Given`]). So does an attribute whose
//! change a style sheet would tell (`[fill="currentcolor"]`).
//!
//! `revert-layer` in a `style` attribute, for any property, is taken out here with the declarations it
//! rolls back ([`css::without_rolled_back`]), so that what the style sheets set applies.
//!
//! usvg passes over a `font` that is a keyword (`font:initial`) too. The font size it gives is written
//! after it: lengths in `em` depend on it. Of several important sizes usvg keeps the first, so the one
//! that wins is written before the others.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::str::FromStr;

use craft_svg::tree::usvg::roxmltree;

use super::css::{self, Styles, XNode, parse_decls, strip_comments, strip_comments_in_declarations};
use super::variables::content;
use super::{Edits, SVG_NS, budget, href};
use crate::chunks;

/// The properties that hold a color.
const COLORS: [&str; 6] = ["fill", "stroke", "color", "stop-color", "flood-color", "lighting-color"];

/// Does property `prop` hold a color?
pub(crate) fn is_color(prop: &str) -> bool {
    COLORS.contains(&prop)
}

/// The elements whose `fill` says what an animation leaves behind.
const ANIMATIONS: [&str; 5] = ["animate", "animateColor", "animateMotion", "animateTransform", "set"];

/// What the value of a [`declaration`] is.
#[derive(Debug, PartialEq)]
enum Reading {
    /// Read as it is written.
    Kept,
    /// Read when written this way.
    As(String),
    /// Read with this declaration after it, and whether that has its importance.
    With(String, bool),
    /// A font size, read without its importance.
    Unimportant,
    /// Not a color import can read, or no font size.
    Unread,
}

/// Is `prop` a paint: a color, a paint server or `none`?
fn is_paint(prop: &str) -> bool {
    matches!(prop, "fill" | "stroke")
}

/// Does an element without `prop` have its parent's?
fn is_inherited(prop: &str) -> bool {
    is_paint(prop) || prop == "color"
}

/// The initial value of color property `prop`.
fn initial(prop: &str) -> &'static str {
    match prop {
        "stroke" => "none",
        "lighting-color" => "white",
        _ => "black",
    }
}

/// The value an element has for `prop` when nothing sets it.
fn unset(prop: &str) -> &'static str {
    if is_inherited(prop) { "inherit" } else { initial(prop) }
}

/// Font size `v` as usvg reads it.
fn written_size(v: &str) -> &str {
    if v.eq_ignore_ascii_case("inherit") { css::INHERITED_FONT_SIZE } else { v }
}

/// The names of font sizes that usvg reads.
const NAMED_SIZES: [&str; 9] = ["xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large", "smaller", "larger"];

/// Font size `v` ([`written_size`]) when usvg reads it: a length of up to [`MAX_SIZE`] bytes or one of
/// [`NAMED_SIZES`].
fn read_size(v: &str) -> Option<String> {
    let size = Some(written_size(v)).filter(|size| size.len() <= MAX_SIZE)?;
    let is_length = || svgtypes::Length::from_str(size).is_ok_and(|l| l.number >= 0.0);
    (NAMED_SIZES.contains(&size) || is_length()).then(|| size.to_string())
}

/// `value` of property `prop`, one of [`COLORS`], `font-size` or the `font` of a [`declaration`].
fn read(prop: &str, value: &str) -> Reading {
    let v = value.trim();
    match prop {
        "font" => return Reading::With(format!("font-size:{}", written_size(v)), true),
        "font-size" if !css::may_be_value(prop, v) => return Reading::Unread,
        "font-size" => return Reading::Kept,
        _ => {}
    }
    let kept = match v {
        "inherit" => true,
        "currentColor" => prop != "color",
        _ if is_paint(prop) => svgtypes::Paint::from_str(v).is_ok(),
        _ => svgtypes::Color::from_str(v).is_ok(),
    };
    if kept {
        return Reading::Kept;
    }
    let lower = v.to_ascii_lowercase();
    if lower.contains("var(") {
        return Reading::Kept;
    }
    match lower.as_str() {
        "inherit" => return Reading::As("inherit".into()),
        "initial" => return Reading::As(initial(prop).into()),
        "unset" | "revert" | "revert-layer" => return Reading::As(unset(prop).into()),
        // The color of the element is its parent's.
        "currentcolor" if prop == "color" => return Reading::As("inherit".into()),
        "currentcolor" => return Reading::As("currentColor".into()),
        "none" | "context-fill" | "context-stroke" if is_paint(prop) => return Reading::As(lower),
        _ => {}
    }
    if is_paint(prop) && lower.starts_with("url(") {
        return read_url(v);
    }
    match color(v) {
        Some(c) => Reading::As(c),
        None => Reading::Unread,
    }
}

/// Where the first `c` of `text` outside quotes is.
fn unquoted(text: &str, c: char) -> Option<usize> {
    let (mut quote, mut escaped) = (None, false);
    let mut found = text.char_indices().filter(|(_, x)| match quote {
        _ if std::mem::take(&mut escaped) => false,
        _ if *x == '\\' => {
            escaped = true;
            false
        }
        Some(q) => {
            quote = quote.filter(|_| *x != q);
            false
        }
        None if matches!(x, '"' | '\'') => {
            quote = Some(*x);
            false
        }
        None => *x == c,
    });
    found.next().map(|(at, _)| at)
}

/// A paint server and what stands in for it, `v` starting with `url(` in any case: usvg reads it in
/// lowercase alone. A fallback that can't be read is left out, so that the paint server stays.
fn read_url(v: &str) -> Reading {
    let Some((link, fallback)) = unquoted(v, ')').and_then(|end| v.split_at_checked(end + 1)) else { return Reading::Unread };
    let link = format!("url({}", link.get(4..).unwrap_or_default());
    let paint = match read_fallback(fallback.trim()) {
        Some(fallback) => format!("{link} {fallback}"),
        None => link,
    };
    if paint == v { Reading::Kept } else { Reading::As(paint) }
}

/// What stands in for a paint server (`none` or a color) as usvg reads it. `None` when it can't be
/// read.
fn read_fallback(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    match lower.as_str() {
        "none" => Some(lower),
        "currentcolor" => Some("currentColor".into()),
        _ if lower.contains("var(") => Some(v.into()),
        _ => color(v),
    }
}

/// The id paint `v` links to when it is `url(#id)` with a fallback [`read_url`] leaves out (empty
/// when the link is to another file).
fn lost_fallback(v: &str) -> Option<&str> {
    let v = v.trim();
    let end = v.get(..4).filter(|s| s.eq_ignore_ascii_case("url(")).and_then(|_| unquoted(v, ')'))?;
    let id = v.get(4..end)?.trim().trim_matches(['"', '\'']).strip_prefix('#').unwrap_or_default();
    let fallback = v.get(end + 1..)?.trim();
    (!fallback.is_empty() && read_fallback(fallback).is_none()).then_some(id)
}

/// What a paint server needs to paint, its own or of one it links to.
#[derive(Clone, Copy, Default)]
struct Server {
    /// A gradient's stops, or what a pattern shows.
    content: bool,
    /// Is a pattern's width above 0, and its height? `None` where it isn't given.
    sides: [Option<bool>; 2],
}

impl Server {
    /// This one with what it lacks from `linked`, the one it links to.
    fn or(self, linked: Self) -> Self {
        let ([width, height], [linked_width, linked_height]) = (self.sides, linked.sides);
        Self { content: self.content || linked.content, sides: [width.or(linked_width), height.or(linked_height)] }
    }
}

/// The ids of the paint servers of `xml` that paint. usvg uses the fallback for the others: gradients
/// without a stop, and patterns without content or a size, neither their own nor of one they link to.
fn servers<'a>(xml: &'a roxmltree::Document) -> HashSet<&'a str> {
    let is_pattern = |n: XNode| match n.tag_name().name() {
        "linearGradient" | "radialGradient" => Some(false),
        "pattern" => Some(true),
        _ => None,
    };
    let side = |v: &str| svgtypes::Length::from_str(v).is_ok_and(|l| l.number > 0.0);
    let all: HashMap<&str, (XNode, bool)> = xml.descendants().filter_map(|n| Some((n.attribute("id")?, (n, is_pattern(n)?)))).collect();
    let mut found: HashMap<&str, Server> = HashMap::new();
    for start in all.keys().copied() {
        // Each link leads to one of the same kind, and is followed once.
        let mut chain: Vec<(&str, Server)> = vec![];
        let mut at = Some(start);
        let mut linked = Server::default();
        while let Some((id, (n, pattern))) = at.and_then(|id| Some((id, all.get(id).copied()?))) {
            if let Some(known) = found.get(id) {
                // In a circle of links, each has what the others have, from the next one on.
                linked = match chain.iter().position(|(entered, _)| *entered == id) {
                    Some(at) => chain.iter().skip(at).rev().fold(Server::default(), |linked, (_, own)| own.or(linked)),
                    None => *known,
                };
                break;
            }
            // usvg doesn't read a `<title>` or an element it doesn't know.
            let content = n.children().filter_map(budget::svg_name).any(|name| if pattern { name != "style" } else { name == "stop" });
            let own = Server { content, sides: ["width", "height"].map(|name| n.attribute(name).map(side)) };
            // Entered: a circle of links ends here.
            found.insert(id, own);
            chain.push((id, own));
            at = href(n).and_then(|h| h.trim().strip_prefix('#')).filter(|id| all.get(id).is_some_and(|(_, p)| *p == pattern));
        }
        for (id, own) in chain.into_iter().rev() {
            linked = own.or(linked);
            found.insert(id, linked);
        }
    }
    let paints = |id: &str, server: &Server| server.content && (server.sides == [Some(true); 2] || all.get(id).is_some_and(|(_, pattern)| !pattern));
    found.iter().filter(|(id, server)| paints(id, server)).map(|(id, _)| *id).collect()
}

/// [`read`] in a document whose paint servers are `servers`: one that doesn't paint, with a fallback
/// that can't be read, can't be read either.
fn read_in(servers: &HashSet<&str>, prop: &str, value: &str) -> Reading {
    match lost_fallback(value).filter(|_| is_paint(prop)) {
        Some(id) if !servers.contains(id) => Reading::Unread,
        _ => read(prop, value),
    }
}

/// The color `v` as `#rrggbb` or `#rrggbbaa`: what usvg reads, `rgb()` with a percentage for its
/// alpha (<https://www.w3.org/TR/css-color-4/#rgb-functions>), and the sRGB color in front of an
/// `icc-color()` (<https://www.w3.org/TR/SVG11/types.html#DataTypeColor>).
fn color(v: &str) -> Option<String> {
    let v = match v.to_ascii_lowercase().find("icc-color(") {
        Some(at) => {
            let (srgb, icc) = v.split_at_checked(at)?;
            // A name of its own, and the end of the value.
            let apart = srgb.ends_with(|c: char| c.is_ascii_whitespace() || c == ')');
            let ends = unquoted(icc, ')').is_some_and(|end| end + 1 == icc.len());
            (apart && ends).then(|| srgb.trim_end())?
        }
        None => v,
    };
    let c = svgtypes::Color::from_str(v).ok().or_else(|| svgtypes::Color::from_str(&with_number_alpha(v)?).ok())?;
    let alpha = if c.alpha == 255 { String::new() } else { format!("{:02x}", c.alpha) };
    Some(format!("#{:02x}{:02x}{:02x}{alpha}", c.red, c.green, c.blue))
}

/// The `rgb()` or `rgba()` color `v` with the percentage that is its alpha as a number. `None` when
/// it has none.
fn with_number_alpha(v: &str) -> Option<String> {
    if !v.get(..3)?.eq_ignore_ascii_case("rgb") {
        return None;
    }
    let body = v.strip_suffix(')')?.trim_end().strip_suffix('%')?;
    let at = body.rfind(['/', ','])?;
    let (channels, alpha) = body.split_at_checked(at + 1)?;
    // After commas, the alpha is the fourth number.
    if channels.ends_with(',') && channels.matches(',').count() != 3 {
        return None;
    }
    let alpha: f64 = alpha.trim().parse().ok().filter(|a: &f64| a.is_finite())?;
    Some(format!("{channels}{})", (alpha / 100.0).clamp(0.0, 1.0)))
}

/// The ranges of `css` between its `;`s, `{`s and `}`s, each with the character that ends it (none
/// for the last). Those in quotes, comments and parentheses end none, save a brace in parentheses:
/// those were never closed.
fn segments(css: &str) -> Vec<(Range<usize>, Option<char>)> {
    let mut out = vec![];
    let (mut start, mut depth, mut quote, mut escaped) = (0, 0usize, None::<char>, false);
    let mut chars = css.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            // A string ends with its line.
            (Some(q), _) if c == q || c == '\n' => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '/') if chars.peek().is_some_and(|(_, c)| *c == '*') => {
                chars.next();
                let mut star = false;
                for (_, c) in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, '{' | '}' | ';') if c != ';' || depth == 0 => {
                out.push((start..i, Some(c)));
                start = i + 1;
                depth = 0;
            }
            _ => {}
        }
    }
    out.push((start..css.len(), None));
    out
}

/// The declaration of a color or a `font-size` in `text`: its property, value and importance. For a
/// `font` that is a keyword ([`css::is_font_keyword`]), the value is the font size it gives.
fn declaration(text: &str) -> Option<(String, String, bool)> {
    let css = if text.contains("/*") { Cow::Owned(strip_comments_in_declarations(text)) } else { Cow::Borrowed(text) };
    let (name, value) = css.split_once(':')?;
    let name = name.trim();
    if COLORS.iter().any(|c| c.eq_ignore_ascii_case(name)) || name.eq_ignore_ascii_case("font-size") {
        return parse_decls(&css).into_iter().next();
    }
    // `!important` may follow the keyword.
    let is_keyword = name.eq_ignore_ascii_case("font") && css::is_font_keyword(value.split('!').next().unwrap_or_default());
    let size = parse_decls(if is_keyword { &css } else { "" }).into_iter().find(|(k, ..)| k == "font-size")?;
    Some(("font".into(), size.1, size.2))
}

/// Is `text` the declaration of an important `font` that isn't a keyword?
fn is_important_font(text: &str) -> bool {
    let css = strip_comments_in_declarations(text);
    let is_font = css.split_once(':').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("font"));
    is_font && declaration(&css).is_none() && parse_decls(&css).iter().any(|(.., important)| *important)
}

/// `css` past the white space and comments it starts with.
fn past_comments(css: &str) -> &str {
    let mut rest = css.trim_start();
    while let Some((_, after)) = rest.strip_prefix("/*").and_then(|comment| comment.split_once("*/")) {
        rest = after.trim_start();
    }
    rest
}

/// `css` without the declarations that `reading` (given the property, the value and the importance of
/// each [`declaration`]) says can't be read, and with the others written as it says. For a style sheet,
/// `blocks` is how many blocks are open where `css` starts, and becomes how many are where it ends:
/// outside them are selectors, not declarations. It is `None` for a `style` attribute. `None` when `css`
/// has nothing to change.
fn readable_css(css: &str, mut blocks: Option<&mut usize>, reading: impl Fn(&str, &str, bool) -> Reading) -> Option<String> {
    // Each segment, and whether it is where declarations are.
    let mut parts = vec![];
    for (range, end) in segments(css) {
        parts.push((range, end, blocks.as_ref().is_none_or(|open| **open > 0)));
        if let Some(open) = blocks.as_deref_mut() {
            *open = match end {
                Some('{') => *open + 1,
                Some('}') => open.saturating_sub(1),
                _ => *open,
            };
        }
    }
    // What replaces each declaration, from the last back.
    let mut edits: Vec<(Range<usize>, String)> = vec![];
    // The properties a later declaration of the block sets.
    let mut later = HashSet::new();
    for (range, end, declares) in parts.into_iter().rev() {
        if end != Some(';') {
            later.clear();
        }
        let Some(text) = css.get(range.clone()).filter(|_| declares && end != Some('{')) else { continue };
        let Some((prop, value, important)) = declaration(text) else { continue };
        let new = match reading(&prop, &value, important) {
            Reading::Unread => String::new(),
            // One overridden goes too: usvg would take the importance of the parent's color with
            // `inherit`, over the later one.
            Reading::As(v) if v == "inherit" && !important && later.contains(&prop) => String::new(),
            Reading::As(v) => format!("{prop}:{v}{}", if important { "!important" } else { "" }),
            // `inherit` would take the importance of the parent's size.
            Reading::Unimportant => format!("{prop}:{}", written_size(&value)),
            Reading::With(after, as_important) => {
                edits.push((range.end..range.end, format!(";{after}{}", if important && as_important { "!important" } else { "" })));
                continue;
            }
            Reading::Kept => {
                later.insert(prop);
                continue;
            }
        };
        // The `;`s of a declaration removed go with it: usvg drops a block that starts with one.
        let mut past = range.end;
        while new.is_empty()
            && let Some(rest) = css.get(past..)
            && let Some(more) = past_comments(rest).strip_prefix(';')
        {
            past += rest.len() - more.len();
        }
        let lead = text.len() - text.trim_start().len();
        if !new.is_empty() {
            later.insert(prop);
        }
        edits.push((range.start + lead..past, new));
    }
    let mut out = String::new();
    let mut from = 0;
    for (range, new) in edits.into_iter().rev() {
        out.push_str(css.get(from..range.start)?);
        out.push_str(&new);
        from = range.end;
    }
    if from == 0 {
        return None;
    }
    out.push_str(css.get(from..)?);
    Some(out)
}

/// Does usvg read colors on element `n`?
fn is_colored(n: &XNode) -> bool {
    let tag = n.tag_name();
    n.is_element() && matches!(tag.namespace(), None | Some(SVG_NS)) && !ANIMATIONS.contains(&tag.name())
}

/// The `<style>` elements of `xml`.
fn sheets<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "style")
}

/// Where `text`, a text node in element `n` of `svg`, is written: up to the next node, as character
/// data in several pieces is one node with the range of the first. `None` for text that starts in
/// an entity's declaration.
fn text_range(svg: &str, n: XNode, text: XNode) -> Option<Range<usize>> {
    let start = text.range().start;
    let end = match text.next_sibling() {
        Some(next) => next.range().start,
        None => svg.get(..n.range().end)?.rfind("</")?,
    };
    (n.range().start < start && start <= end && end <= n.range().end).then_some(start..end)
}

/// Where the texts of `<style>` element `n` of `svg` change, and what is there then (not escaped):
/// `edit` gives the text for each, or `None` when it stays. When one that changes starts in an
/// entity's declaration, all the element holds is replaced.
pub(crate) fn sheet_edits(svg: &str, n: XNode, mut edit: impl FnMut(&str) -> Option<String>) -> Vec<(Range<usize>, String)> {
    let mut texts = vec![];
    for text in n.children().filter(XNode::is_text) {
        let css = text.text().unwrap_or_default();
        texts.push((text_range(svg, n, text), css, edit(css)));
    }
    if texts.iter().all(|(range, _, new)| range.is_some() || new.is_none()) {
        return texts.into_iter().filter_map(|(range, _, new)| range.zip(new)).collect();
    }
    let all: String = texts.into_iter().map(|(_, css, new)| new.unwrap_or_else(|| css.to_string())).collect();
    content(svg, n).map(|range| (range, all)).into_iter().collect()
}

/// Attribute `.0` of an element, with its value (`None` without the attribute), for the
/// [`selectors`] alone.
struct Attribute<'a>(&'a str, Option<&'a str>);

impl simplecss::Element for Attribute<'_> {
    fn parent_element(&self) -> Option<Self> {
        None
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        None
    }

    fn has_local_name(&self, _: &str) -> bool {
        false
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        name == self.0 && self.1.is_some_and(|v| operator.matches(v))
    }

    fn pseudo_class_matches(&self, _: simplecss::PseudoClass<'_>) -> bool {
        false
    }
}

/// The most different [`selectors`] edits are matched against.
const MAX_SELECTORS: usize = 100;

/// The attribute selectors (`[fill="red"]`) of the style sheets that are on a color or a `style`,
/// each once. `None` when there are more than [`MAX_SELECTORS`]. One that doesn't parse
/// (`[style*="red"]`) isn't here: neither usvg nor [`Styles`] matches it.
fn selectors(xml: &roxmltree::Document) -> Option<HashSet<String>> {
    let mut found = HashSet::new();
    for css in sheets(xml).flat_map(|n| n.children()).filter_map(|t| t.text()).filter(|css| css.contains('[')) {
        for (range, _) in segments(css).into_iter().filter(|(_, end)| *end == Some('{')) {
            let selector = strip_comments(css.get(range).unwrap_or_default());
            let mut rest = selector.as_str();
            while let Some(inside) = unquoted(rest, '[').and_then(|at| rest.get(at + 1..)) {
                let (part, after) = unquoted(inside, ']').and_then(|end| inside.split_at_checked(end)).unwrap_or((inside, ""));
                rest = after;
                // `Styles` allows spaces around the `=`, `simplecss` doesn't.
                let (name, value) = part.split_once('=').map_or((part, String::new()), |(name, v)| (name, format!("={}", v.trim())));
                let name = name.trim();
                let property = name.trim_end_matches(['~', '|']);
                if property == "style" || COLORS.contains(&property) {
                    found.insert(format!("*[{name}{value}]"));
                }
                if found.len() > MAX_SELECTORS {
                    return None;
                }
            }
        }
    }
    Some(found)
}

/// The edits [`readable`] makes.
struct Pass<'s> {
    svg: &'s str,
    edits: Edits,
    changed: bool,
    /// The document's [`selectors`].
    selectors: Option<Vec<simplecss::Selector<'s>>>,
    /// The document's cascade, made when it is asked for.
    cascade: OnceCell<Styles>,
    /// Which of [`COLORS`] each of the cascade's rules, and any of those it doesn't support, sets to a
    /// color that can be read, made when they are asked for.
    set_colors: OnceCell<(Vec<[bool; COLORS.len()]>, [bool; COLORS.len()])>,
    /// [`Pass::sizes_clash`], worked out when it is asked for.
    sizes_clash: OnceCell<bool>,
    /// [`Pass::ruled_sizes`].
    ruled_sizes: Option<HashMap<roxmltree::NodeId, String>>,
    /// The document's [`servers`].
    servers: HashSet<&'s str>,
    /// The document's [`important`] properties.
    important: HashSet<String>,
    /// Those of them a rule, or an important declaration of a `style`, sets to the parent's color, left
    /// as it is written ([`Pass::inherit`]).
    kept: RefCell<HashSet<String>>,
    /// Something was written `color:inherit`.
    inherits_color: bool,
    /// A color can't be read.
    unread: Cell<bool>,
}

/// The inherited properties ([`COLORS`]) that something in `xml` sets with `!important`, `font` when it is
/// set to a keyword so, and `font-size` when it is set to `inherit` so. usvg takes that along with
/// `inherit`, and no later declaration overrides it then.
fn important(xml: &roxmltree::Document) -> HashSet<String> {
    let in_sheets = sheets(xml).flat_map(|n| n.children()).filter_map(|t| t.text());
    let all = in_sheets.chain(xml.descendants().filter_map(css::style));
    let declared = |css: &str| segments(css).into_iter().filter_map(|(range, _)| declaration(css.get(range)?)).collect::<Vec<_>>();
    let found = all.filter(|css| css.to_ascii_lowercase().contains("important")).flat_map(declared);
    let counts = |prop: &str, value: &str| is_inherited(prop) || prop == "font" || (prop == "font-size" && value.eq_ignore_ascii_case("inherit"));
    found.filter(|(prop, value, important)| *important && counts(prop, value)).map(|(prop, ..)| prop).collect()
}

/// The declarations `css` after an important font size `size`, which usvg takes over any other of theirs.
fn with_size_first(size: &str, css: &str) -> String {
    format!("font-size:{size}!important;{css}")
}

/// The most bytes of a font size that [`Sizes`] compares.
const MAX_SIZE: usize = 64;

/// The important font sizes that some declarations set, those of a `font` among them.
#[derive(Clone)]
struct Sizes {
    /// The first of them, empty when it is longer than [`MAX_SIZE`].
    first: Rc<str>,
    /// The last of them, empty when it is longer than [`MAX_SIZE`].
    last: Rc<str>,
    /// They aren't all the same, or one is longer than [`MAX_SIZE`].
    differ: bool,
    /// One is as a `font` keyword gives it.
    keyword: bool,
    /// One is that of a `font` with a `var()` ([`css::UNSPLIT_FONT`]), not known yet.
    unsplit: bool,
}

impl Sizes {
    /// Those of declarations `block`, if it sets any. One that isn't a size sets none.
    fn of(block: &[(String, String, bool)]) -> Option<Self> {
        let is_size = |prop: &str, value: &str| prop == "font-size" && css::may_be_value(prop, value);
        let sizes = css::counted(block.iter()).filter(|(prop, value, important)| *important && is_size(prop, value));
        let each = sizes.map(|(_, size, _)| {
            let read = (size.len() <= MAX_SIZE).then_some(size.as_str());
            // The inherited size may be written as a length already ([`css::without_rolled_back`]).
            let keyword = read.is_some_and(|v| written_size(v) == css::INHERITED_FONT_SIZE || v == css::initial_font_size());
            let first: Rc<str> = read.unwrap_or_default().into();
            Self { last: first.clone(), first, differ: read.is_none(), keyword, unsplit: size.starts_with(css::UNSPLIT_FONT) }
        });
        each.reduce(Self::and)
    }

    /// These and `more`.
    fn and(self, more: Self) -> Self {
        Self {
            differ: self.differ || more.differ || self.first != more.first,
            keyword: self.keyword || more.keyword,
            unsplit: self.unsplit || more.unsplit,
            first: self.first,
            last: more.last,
        }
    }

    /// The one that wins where a single block sets them, the last ([`read_size`]).
    fn winner(&self) -> Option<String> {
        read_size(&self.last)
    }

    /// May an important size written after a `font` keyword take the place of the one that wins? usvg keeps
    /// the first important one.
    fn clash(&self) -> bool {
        self.keyword && self.differ
    }
}

/// The rules of `styles` with a selector it doesn't support and usvg does, that set important font sizes:
/// the selector, the place and the sizes of each. `unsupported` is what [`Styles::of_rules`] gives for them
/// with [`Sizes::of`]. usvg drops the rules with the other selectors.
fn usvg_sizes<'a>(styles: &'a Styles, unsupported: &'a [Option<Sizes>]) -> Vec<(simplecss::Selector<'a>, css::Place, &'a Sizes)> {
    let read = |((selector, source), sizes): ((&'a str, (usize, usize)), &'a Option<Sizes>)| {
        // One that starts with a combinator isn't a selector.
        let sizes = sizes.as_ref().filter(|_| !selector.starts_with(['>', '+', '~']))?;
        let selector = simplecss::Selector::parse(selector)?;
        let [ids, classes, types] = selector.specificity().map(u32::from);
        Some((selector, ((ids, classes, types), source), sizes))
    };
    styles.unsupported().zip(unsupported).filter_map(read).collect()
}

impl Pass<'_> {
    /// Would a style sheet match attribute `name` differently with the value `new` in place of
    /// `old` (`None` without the attribute)? Yes when it has too many [`selectors`] to tell.
    fn tells(&self, name: &str, old: Option<&str>, new: Option<&str>) -> bool {
        let tells = |s: &simplecss::Selector| s.matches(&Attribute(name, old)) != s.matches(&Attribute(name, new));
        self.selectors.as_ref().is_none_or(|all| all.iter().any(tells))
    }

    /// [`read_in`] the document, noting a color that can't be.
    fn read(&self, prop: &str, value: &str) -> Reading {
        let reading = read_in(&self.servers, prop, value);
        if reading == Reading::Unread && is_color(prop) {
            self.unread.set(true);
        }
        reading
    }

    /// May a rule give element `n` a color for `prop` that can be read? One whose selector [`Styles`]
    /// doesn't support may match any element.
    fn in_sheets(&self, n: XNode, prop: &str) -> bool {
        let Some(at) = COLORS.iter().position(|c| *c == prop) else { return false };
        let sets = |block: &[(String, String, bool)]| {
            let mut set = [false; COLORS.len()];
            for (k, v, _) in css::counted(block.iter()) {
                if let Some((_, set)) = COLORS.iter().zip(&mut set).find(|(c, set)| **c == k && !**set) {
                    *set = read_in(&self.servers, k, v) != Reading::Unread;
                }
            }
            set
        };
        let (by_rule, others) = self.set_colors.get_or_init(|| {
            let (by_rule, unsupported) = self.cascade(n).of_rules(sets);
            let others = std::array::from_fn(|at| unsupported.iter().any(|set| set.get(at) == Some(&true)));
            (by_rule, others)
        });
        let has = |set: &[bool; COLORS.len()]| set.get(at) == Some(&true);
        has(others) || self.cascade(n).matches_any(n, |i| by_rule.get(i).is_some_and(has))
    }

    /// The cascade of the document of `n`.
    fn cascade(&self, n: XNode) -> &Styles {
        self.cascade.get_or_init(|| Styles::new(n.document()))
    }

    /// Do the important font sizes of an element of the document of `n` clash ([`Sizes::clash`]), one of them
    /// set by a rule? A rule whose selector [`Styles`] doesn't support may match any element. Yes when it
    /// takes too many tests to tell.
    fn sizes_clash(&self, n: XNode) -> bool {
        *self.sizes_clash.get_or_init(|| {
            let (by_rule, unsupported) = self.cascade(n).of_rules(Sizes::of);
            let anywhere = unsupported.into_iter().flatten().reduce(Sizes::and);
            let (mut tests, most) = (0, chunks::most(budget::MAX_SELECTOR_TESTS));
            n.document().descendants().filter(is_colored).any(|n| {
                let has_size = |i: usize| by_rule.get(i).is_some_and(Option::is_some);
                let Some(rules) = self.cascade(n).matching(n, has_size, &mut tests, most) else { return true };
                let ruled = rules.into_iter().filter_map(|i| by_rule.get(i)?.clone()).chain(anywhere.clone()).reduce(Sizes::and);
                let own = || css::style(n).and_then(|css| self.own_sizes(css));
                ruled.is_some_and(|ruled| ruled.clash() || own().is_some_and(|own| ruled.and(own).clash()))
            })
        })
    }

    /// Where the important font sizes of an element of `xml` clash ([`Pass::sizes_clash`]), the size that
    /// wins on each element a rule gives an important one. It goes first in the element's `style`, and the
    /// rules' own are written without `!important`: usvg would keep the first of them. `None` when none
    /// clash, or an element can't have its size written.
    fn ruled_sizes(&self, xml: &roxmltree::Document) -> Option<HashMap<roxmltree::NodeId, String>> {
        if !["font", "font-size"].iter().any(|prop| self.important.contains(*prop)) || !self.sizes_clash(xml.root_element()) {
            return None;
        }
        // The importance of the size a `font` gives can't be taken from it alone.
        let mut in_sheets = sheets(xml).flat_map(|n| n.children()).filter_map(|t| t.text());
        if in_sheets.any(|css| segments(css).into_iter().any(|(range, _)| css.get(range).is_some_and(is_important_font))) {
            return None;
        }
        let styles = self.cascade(xml.root_element());
        let (by_rule, unsupported) = styles.of_rules(Sizes::of);
        if by_rule.iter().chain(&unsupported).flatten().any(|sizes| sizes.unsplit) {
            return None;
        }
        let others = usvg_sizes(styles, &unsupported);
        let has_size = |i: usize| by_rule.get(i).is_some_and(Option::is_some);
        let (mut tests, mut sizes) = (0, HashMap::new());
        let most = chunks::most(budget::MAX_SELECTOR_TESTS);
        for n in xml.descendants().filter(is_colored) {
            let rules = styles.matching(n, has_size, &mut tests, most)?;
            let mut found: Vec<(css::Place, &Sizes)> =
                rules.into_iter().filter_map(|i| Some((styles.place(i)?, by_rule.get(i)?.as_ref()?))).collect();
            for (selector, place, sizes) in &others {
                if budget::selector_matches(selector, n, &mut tests, most)? {
                    found.push((*place, *sizes));
                }
            }
            let Some((_, ruled)) = found.into_iter().max_by_key(|(place, _)| *place) else { continue };
            // One in an entity's declaration, before the root, may stand for several.
            let in_entity = n.range().start < xml.root_element().range().start;
            // An important size of its own wins over those of the rules.
            let own = css::style(n).and_then(|css| self.own_sizes(css));
            if in_entity || own.as_ref().is_some_and(|own| own.unsplit) {
                return None;
            }
            sizes.insert(n.id(), own.as_ref().unwrap_or(ruled).winner()?);
        }
        Some(sizes)
    }

    /// Edit the style sheet `<style>` element `n` holds.
    fn sheet(&mut self, n: XNode) {
        let reading = |prop: &str, value: &str, important: bool| match self.read(prop, value) {
            // The `style` of each element it matches has the one that wins.
            Reading::Kept if prop == "font-size" && (important || value.eq_ignore_ascii_case("inherit")) && self.ruled_sizes.is_some() => {
                Reading::Unimportant
            }
            // Any important size overrides it then.
            Reading::With(after, _) if important && self.sizes_clash(n) => Reading::With(after, false),
            // `inherit` has the importance of the parent's color, not that of its declaration.
            Reading::As(v) if v == "inherit" && self.important.contains(prop) => {
                self.kept.borrow_mut().insert(prop.to_string());
                Reading::Kept
            }
            reading => reading,
        };
        // A block goes on past an XML comment.
        let mut blocks = 0;
        for (range, css) in sheet_edits(self.svg, n, |css| readable_css(css, Some(&mut blocks), reading)) {
            self.edits.replace(range, crate::xml_escape(&css));
            self.inherits_color |= css.contains("color:inherit");
            self.changed = true;
        }
    }

    /// `svg`, the document with the edits made, with `inherit` written in the `style` of each element
    /// that has its parent's color by a declaration left as it is written ([`Pass::kept`]), in place of
    /// those it overrides. The important ones are taken out of the style sheets. `None` when there is
    /// nothing to write, or it can't be. With it, the bytes written that it doesn't hold: those for an
    /// element an entity repeats, past the first time, and all of them when it can't be written.
    fn inherit(&self, svg: &str) -> (Option<String>, usize) {
        let kept = self.kept.borrow();
        let Ok(xml) = super::parse(svg) else { return (None, 0) };
        let styles = Styles::new(&xml);
        let mut edits = Edits::default();
        let mut changed = false;
        for n in xml.descendants().filter(is_colored) {
            let declared = styles.declared(n);
            let inherits = |prop: &str| declared.get(prop).is_some_and(|v| v != "inherit" && read(prop, v) == Reading::As("inherit".into()));
            let value = |prop| if n.parent_element().is_some() { "inherit" } else { initial(prop) };
            let left: Vec<&str> = COLORS.into_iter().filter(|prop| kept.contains(*prop) && inherits(prop)).collect();
            if left.is_empty() {
                continue;
            }
            let added: String = left.iter().map(|prop| format!("{prop}:{};", value(prop))).collect();
            let old = css::style(n);
            let overridden = |prop: &str, _: &str, _| if left.contains(&prop) { Reading::Unread } else { Reading::Kept };
            let others = old.and_then(|css| readable_css(css, None, overridden));
            let new = format!("{added}{}", others.as_deref().or(old).unwrap_or_default());
            if !self.tells("style", old, Some(&new)) {
                edits.set(svg, n, "style", &crate::xml_escape(&new));
                changed = true;
            }
        }
        // No `style` would override them.
        let written = |prop: &str, value: &str, important: bool| {
            let is_kept = important && kept.contains(prop) && read(prop, value) == Reading::As("inherit".into());
            if is_kept { Reading::Unread } else { Reading::Kept }
        };
        for n in sheets(&xml) {
            let mut blocks = 0;
            for (range, css) in sheet_edits(svg, n, |css| readable_css(css, Some(&mut blocks), written)) {
                edits.replace(range, crate::xml_escape(&css));
                changed = true;
            }
        }
        if !changed {
            return (None, 0);
        }
        // An element that an entity repeats can't be given one `style` here and another there.
        let all = edits.bytes();
        let made = (!edits.conflict()).then(|| edits.apply_counting(svg));
        match made.filter(|(svg, _)| super::parse(svg).is_ok()) {
            Some((svg, again)) => (Some(svg.into_owned()), again),
            None => (None, all),
        }
    }

    /// `style`, the text of a `style` attribute, with the values that `revert-layer` brings back left to
    /// the rules and the attributes ([`css::without_rolled_back`]), for every cascade after this one.
    /// `None` when it has no `revert-layer`.
    fn reverted(&self, style: &str) -> Option<String> {
        css::without_rolled_back(style, |prop, value| {
            css::may_be_value(prop, value) && (!is_color(prop) || read_in(&self.servers, prop, value) != Reading::Unread)
        })
    }

    /// The important font sizes of `style`, the text of a `style` attribute, without those it rolls back.
    fn own_sizes(&self, style: &str) -> Option<Sizes> {
        Sizes::of(&parse_decls(self.reverted(style).as_deref().unwrap_or(style)))
    }

    /// Edit the `style` attribute `a` of element `n`.
    fn style(&mut self, n: XNode, a: roxmltree::Attribute, is_root: bool) {
        let reverted = self.reverted(a.value());
        let text = reverted.as_deref().unwrap_or(a.value());
        // The properties that have a color that can be read here or in an attribute.
        let others = OnceCell::new();
        let has_other = |prop: &str| {
            let props: &HashSet<String> = others.get_or_init(|| {
                let decls = parse_decls(text).into_iter().map(|(k, v, _)| (k, v));
                let attributes = n.attributes().filter(|a| a.namespace().is_none()).map(|a| (a.name().to_string(), a.value().to_string()));
                decls.chain(attributes).filter(|(k, v)| COLORS.contains(&k.as_str()) && read(k, v) != Reading::Unread).map(|(k, _)| k).collect()
            });
            props.contains(prop)
        };
        // Whether a rule gives each property one, asked once however often the `style` sets it.
        let by_rule = RefCell::new(HashMap::new());
        let in_sheets = |prop: &str| *by_rule.borrow_mut().entry(prop.to_string()).or_insert_with(|| self.in_sheets(n, prop));
        // The size that wins over those of the rules too.
        let ruled = self.ruled_sizes.as_ref().and_then(|sizes| sizes.get(&n.id()));
        // Its own important font sizes, where they clash. The one that wins is written first then.
        let clashing = OnceCell::new();
        let own = || clashing.get_or_init(|| Sizes::of(&parse_decls(text)).filter(Sizes::clash)).as_ref();
        let reading = |prop: &str, value: &str, important: bool| match self.read(prop, value) {
            // Any important size overrides it when the one that wins isn't known.
            Reading::With(after, _) if important && ruled.is_none() && own().is_some_and(|sizes| sizes.winner().is_none()) => {
                Reading::With(after, false)
            }
            // Read as the initial color, and kept to be edited in an SVG filter's text.
            Reading::Unread if is_color(prop) && !is_inherited(prop) && !has_other(prop) && !in_sheets(prop) => Reading::Kept,
            // Whether another important size has to go before it.
            Reading::Kept if prop == "font-size" && important && value.eq_ignore_ascii_case("inherit") => {
                own();
                Reading::Kept
            }
            Reading::As(v) if is_root && v == "inherit" => Reading::As(initial(prop).into()),
            // As in a style sheet ([`Pass::sheet`]).
            Reading::As(v) if v == "inherit" && important && is_inherited(prop) => {
                self.kept.borrow_mut().insert(prop.to_string());
                Reading::Kept
            }
            reading => reading,
        };
        let css = readable_css(text, None, reading);
        // A `font` keyword that is rolled back in part is written as its longhands, and isn't read as one.
        if reverted.is_some() {
            own();
        }
        let first = ruled.cloned().or_else(|| clashing.get()?.as_ref()?.winner());
        let css = match first {
            Some(size) => with_size_first(&size, css.as_deref().unwrap_or(text)),
            None => {
                let Some(css) = css.or_else(|| reverted.clone()) else { return };
                css
            }
        };
        if !self.tells("style", Some(a.value()), Some(&css)) {
            self.edits.set_value(a, &crate::xml_escape(&css));
            self.inherits_color |= css.contains("color:inherit");
            self.changed = true;
        }
    }

    /// Does the `style` of element `n`, or a rule, give `prop` a color that can be read?
    fn is_overridden(&self, n: XNode, prop: &str) -> bool {
        let reads = |v: &str| read_in(&self.servers, prop, v) != Reading::Unread;
        let sets = |css: &str| parse_decls(css).iter().any(|(k, v, _)| k == prop && reads(v));
        let in_style = css::style(n).is_some_and(|css| sets(self.reverted(css).as_deref().unwrap_or(css)));
        in_style || self.in_sheets(n, prop)
    }

    /// Edit the presentation attribute `a` of element `n`, a color.
    fn attribute(&mut self, n: XNode, a: roxmltree::Attribute, is_root: bool) {
        let name = a.name();
        let new = match self.read(name, a.value()) {
            Reading::As(v) => v,
            Reading::Unread if is_inherited(name) => "inherit".into(),
            Reading::Kept | Reading::With(..) | Reading::Unimportant | Reading::Unread => return,
        };
        let new = if is_root && new == "inherit" { initial(name).into() } else { new };
        // `inherit` only where the attribute can't go: usvg takes the importance of the parent's
        // color with it. One that is overridden stays as it is then.
        let inherits = is_inherited(name) && new == "inherit";
        if inherits && !self.tells(name, Some(a.value()), None) {
            self.edits.replace(a.range(), String::new());
        } else if inherits && self.important.contains(name) && self.is_overridden(n, name) {
            return;
        } else if !self.tells(name, Some(a.value()), Some(&new)) {
            self.edits.set_value(a, &crate::xml_escape(&new));
        } else {
            return;
        }
        self.changed = true;
    }
}

/// `svg`, whose XML is `xml`, with only colors usvg reads and the font sizes of `font` keywords (see the
/// module), `None` when it has nothing to change; and whether it has a color that can't be read
/// ([`Unread::find`]).
pub(super) fn readable(svg: &str, xml: &roxmltree::Document) -> (Option<String>, bool) {
    let (text, unread, _) = readable_counting(svg, xml);
    (text, unread)
}

/// [`readable`], with the bytes written that the text doesn't hold: those for an element an entity
/// repeats, past the first time, and those of a step that is given up.
pub(super) fn readable_counting(svg: &str, xml: &roxmltree::Document) -> (Option<String>, bool, usize) {
    let selectors = selectors(xml);
    let mut pass = Pass {
        svg,
        edits: Edits::default(),
        changed: false,
        selectors: selectors.as_ref().map(|all| all.iter().filter_map(|s| simplecss::Selector::parse(s)).collect()),
        cascade: OnceCell::new(),
        set_colors: OnceCell::new(),
        sizes_clash: OnceCell::new(),
        ruled_sizes: None,
        servers: servers(xml),
        important: important(xml),
        kept: RefCell::default(),
        inherits_color: false,
        unread: Cell::new(false),
    };
    // A `style` is written only where no selector of the document may tell.
    if selectors.as_ref().is_some_and(|all| !all.iter().any(|s| s.starts_with("*[style"))) {
        pass.ruled_sizes = pass.ruled_sizes(xml);
    }
    let root = xml.root_element();
    sheets(xml).for_each(|n| pass.sheet(n));
    for n in xml.descendants().filter(is_colored) {
        let size = pass.ruled_sizes.as_ref().and_then(|sizes| sizes.get(&n.id())).filter(|_| css::style(n).is_none());
        if let Some(css) = size.map(|size| with_size_first(size, "")) {
            pass.edits.set(svg, n, "style", &crate::xml_escape(&css));
            pass.changed = true;
        }
        for a in n.attributes().filter(|a| a.namespace().is_none()) {
            if a.name() == "style" {
                pass.style(n, a, n == root);
            } else if COLORS.contains(&a.name()) {
                pass.attribute(n, a, n == root);
            }
        }
    }
    pass.inherits_color |= pass.kept.borrow().contains("color");
    let (text, dropped) = match std::mem::take(&mut pass.edits).apply_counting(svg) {
        (text, again) if pass.changed => (Some(text.into_owned()), again),
        _ => (None, 0),
    };
    // usvg passes over `color:inherit` where no element above has a `color`: the root has the
    // initial one when nothing sets it, or a style sheet takes it back.
    let with_initial = |svg: &str| {
        let xml = super::parse(svg).ok()?;
        let root = xml.root_element();
        let inherits = |v: String| v == "inherit" || read("color", &v) == Reading::As("inherit".into());
        let is_initial = Styles::new(&xml).own(root, "color").is_none_or(inherits);
        (is_initial && !pass.tells("color", root.attribute("color"), Some(initial("color")))).then(|| {
            let mut edits = Edits::default();
            edits.set(svg, root, "color", initial("color"));
            edits.apply(svg).into_owned()
        })
    };
    let text = if pass.inherits_color { with_initial(text.as_deref().unwrap_or(svg)).or(text) } else { text };
    let (inherited, again) = if pass.kept.borrow().is_empty() { (None, 0) } else { pass.inherit(text.as_deref().unwrap_or(svg)) };
    (inherited.or(text), pass.unread.get(), dropped + again)
}

/// Reads the colors `var()`s give, which can't be read before: one that can't be then counts as not
/// set (<https://www.w3.org/TR/css-variables-1/#invalid-at-computed-value-time>).
#[derive(Default)]
pub(super) struct Given<'a> {
    /// The document's [`servers`].
    servers: HashSet<&'a str>,
    /// [`paints_current`] of the document.
    current: bool,
    pub(super) unread: Unread,
}

impl<'a> Given<'a> {
    pub(super) fn new(xml: &'a roxmltree::Document) -> Self {
        Given { servers: servers(xml), current: paints_current(xml), unread: Unread::default() }
    }

    /// `value` of property `prop` as usvg reads it; `None` for a color that can't be read, noted for
    /// the warning when it `counts`.
    pub(super) fn read(&mut self, prop: &str, value: &str, counts: bool) -> Option<String> {
        if !is_color(prop) {
            return Some(value.to_string());
        }
        match read_in(&self.servers, prop, value) {
            Reading::Kept | Reading::With(..) | Reading::Unimportant => Some(value.to_string()),
            Reading::As(v) => Some(v),
            Reading::Unread => {
                if counts && (self.current || prop != "color") {
                    self.unread.add(value);
                }
                None
            }
        }
    }
}

/// May something in `xml` be painted with the `color` of its element? `color` paints where something is
/// `currentColor`, and a `drop-shadow()` that names none. Which elements those are isn't asked: a rule
/// usvg matches and [`Styles`] doesn't may say so.
fn paints_current(xml: &roxmltree::Document) -> bool {
    has_word(xml, &["currentcolor", "drop-shadow"])
}

/// Does the value of an attribute or a style sheet in `xml` hold one of `words` (in lowercase), in any
/// case? An SVG may write its characters as references (`current&#67;olor`), which its text doesn't
/// show.
pub(crate) fn has_word(xml: &roxmltree::Document, words: &[&str]) -> bool {
    let holds = |value: &str| {
        let value = value.to_ascii_lowercase();
        words.iter().any(|word| value.contains(word))
    };
    xml.descendants().any(|n| n.attributes().any(|a| holds(a.value())))
        || sheets(xml).flat_map(|n| n.children()).filter(XNode::is_text).filter_map(|t| t.text()).any(holds)
}

/// The warning for an SVG that can't be read with the colors [`readable`] writes: too large then. It is
/// read as it is written.
pub(super) const UNCHANGED: &str = "some colors may be wrong: with those usvg can't read changed, the SVG is too large";

/// The most colors a warning names.
const NAMED: usize = 3;

/// The longest a color is named, in characters.
const NAMED_LEN: usize = 60;

/// The colors that couldn't be read on elements that have no other, each once, for a warning: one
/// more than it names.
#[derive(Clone, Default)]
pub(super) struct Unread(Vec<String>);

impl Unread {
    fn is_full(&self) -> bool {
        self.0.len() > NAMED
    }

    fn add(&mut self, value: &str) {
        let mut name: String = value.chars().take(NAMED_LEN).collect();
        if name.len() < value.len() {
            name.push('…');
        }
        if !self.is_full() && !self.0.contains(&name) {
            self.0.push(name);
        }
    }

    /// Add the colors of `other`.
    pub(super) fn extend(&mut self, other: &Self) {
        other.0.iter().for_each(|v| self.add(v));
    }

    /// Add the colors that decide how elements of `before` look and can't be read, where the
    /// element has no other color in `after`, what [`readable`] made of `before`.
    pub(super) fn find(&mut self, before: &roxmltree::Document, after: &roxmltree::Document) {
        let (was, now) = (Styles::new(before), Styles::new(after));
        let current = paints_current(after);
        let servers = servers(before);
        // The elements of the two pair up.
        let elements = before.descendants().filter(XNode::is_element).zip(after.descendants().filter(XNode::is_element));
        for (b, a) in elements.filter(|(b, _)| is_colored(b)) {
            for prop in COLORS.into_iter().filter(|p| current || *p != "color") {
                if self.is_full() {
                    return;
                }
                let unread = |v: &str| read_in(&servers, prop, v) == Reading::Unread;
                if let Some(v) = was.own(b, prop).filter(|v| unread(v))
                    && now.declared(a).get(prop).is_none_or(|v| unread(v))
                    && b.attribute(prop).is_none_or(unread)
                {
                    self.add(&v);
                }
            }
        }
    }

    /// The warning that names the colors; `None` when there are none.
    pub(super) fn warning(&self) -> Option<String> {
        let named = self.0.get(..NAMED).unwrap_or(&self.0).join(", ");
        if named.is_empty() {
            None
        } else if self.is_full() {
            Some(format!("colors that can't be read were left out: {named} and others"))
        } else {
            Some(format!("colors that can't be read were left out: {named}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(prop: &str, value: &str) -> Option<String> {
        match read(prop, value) {
            Reading::Kept | Reading::With(..) | Reading::Unimportant => Some(value.to_string()),
            Reading::As(v) => Some(v),
            Reading::Unread => None,
        }
    }

    #[test]
    fn srgb_colors_are_written_for_usvg() {
        let fill = |v: &str| written("fill", v);
        // A percentage alpha, after a slash or as the fourth number.
        assert_eq!(fill("rgba(255,0,0,50%)").as_deref(), Some("#ff000080"));
        assert_eq!(fill("RGB(255 0 0 / 50%)").as_deref(), Some("#ff000080"));
        assert_eq!(fill("rgb(0 0 255 / 250%)").as_deref(), Some("#0000ff"));
        assert_eq!(fill("#cd853f icc-color(acmecmyk, 0.11, 0.48, 0.83, 0.00)").as_deref(), Some("#cd853f"));
        assert_eq!(fill("rgb(255,0,0)ICC-Color(a, 1)").as_deref(), Some("#ff0000"));
        // An `icc-color()` is a word of its own and the last one.
        for v in ["redicc-color(x)", "#cd853ficc-color(x)", "red icc-color(x", "red icc-color(x) blue", "red icc-color(x))", "icc-color(x)"] {
            assert_eq!(fill(v), None, "{v}");
        }
        // The third number of three is a channel, not an alpha.
        assert_eq!(fill("rgb(1,2,50%)"), None);
        assert_eq!(fill("rgb(1 2 / 50%)"), None);
        assert_eq!(fill("oklch(70% 0.1 200)"), None);
        assert_eq!(fill("50%"), None);
        assert_eq!(fill(""), None);
    }

    #[test]
    fn keywords_are_read_in_any_case() {
        assert_eq!(written("fill", "currentcolor").as_deref(), Some("currentColor"));
        assert_eq!(written("stroke", "NONE").as_deref(), Some("none"));
        assert_eq!(written("stop-color", "none"), None, "a stop has a color");
        assert_eq!(written("color", "currentColor").as_deref(), Some("inherit"));
        assert_eq!(written("fill", "unset").as_deref(), Some("inherit"));
        assert_eq!(written("stroke", "initial").as_deref(), Some("none"));
        assert_eq!(written("lighting-color", "unset").as_deref(), Some("white"));
        assert_eq!(written("fill", "var(--ink, lab(50% 0 0))").as_deref(), Some("var(--ink, lab(50% 0 0))"));
    }

    #[test]
    fn a_paint_server_keeps_its_readable_fallback() {
        let fill = |v: &str| written("fill", v);
        assert_eq!(fill("url(#g) rgb(255 0 0 / 50%)").as_deref(), Some("url(#g) #ff000080"));
        assert_eq!(fill("url(#g) currentcolor").as_deref(), Some("url(#g) currentColor"));
        assert_eq!(fill("url(#g) None").as_deref(), Some("url(#g) none"));
        assert_eq!(fill("url(#g) lab(50% 0 0)").as_deref(), Some("url(#g)"));
        assert_eq!(fill("url(other.svg#g)").as_deref(), Some("url(other.svg#g)"));
        assert_eq!(fill("url(#g"), None);
        // The link is written in lowercase.
        assert_eq!(fill("URL(#G)").as_deref(), Some("url(#G)"));
        assert_eq!(fill("Url(#g) red").as_deref(), Some("url(#g) #ff0000"));
        assert_eq!(fill("URL(#g) lab(50% 0 0)").as_deref(), Some("url(#g)"));
        assert_eq!(fill("URL(#g"), None);
        // A fallback is `none` or a color, not another keyword.
        assert_eq!(fill("url(#g) inherit").as_deref(), Some("url(#g)"));
        assert_eq!(lost_fallback("URL(#g) inherit"), Some("g"));
        assert_eq!(lost_fallback("url(#g) currentcolor"), None);
        // A `)` in quotes is the id's.
        assert_eq!(fill("url('#a)b') lab(50% 0 0)").as_deref(), Some("url('#a)b')"));
        assert_eq!(lost_fallback("url('#a)b') lab(50% 0 0)"), Some("a)b"));
    }

    #[test]
    fn a_selector_ends_at_a_bracket_outside_quotes() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>[data-k="]\"["][fill="x]"], [style='[']{stroke:red}</style></svg>"#;
        let found = selectors(&roxmltree::Document::parse(svg).unwrap()).unwrap();
        assert_eq!(found, HashSet::from([r#"*[fill="x]"]"#.to_string(), "*[style='[']".to_string()]));
    }

    #[test]
    fn unreadable_declarations_are_taken_out_of_css() {
        let css = |s: &str| readable_css(s, None, |prop, v, _| read(prop, v));
        let sheet = |s: &str| readable_css(s, Some(&mut 0), |prop, v, _| read(prop, v));
        assert_eq!(css("fill:#f00;fill:color(display-p3 1 0 0);opacity:.5").as_deref(), Some("fill:#f00;opacity:.5"));
        assert_eq!(css("fill:red; FILL : lab(1 2 3) !important").as_deref(), Some("fill:red; "));
        assert_eq!(css("stroke:rgba(0,0,0,50%)!important").as_deref(), Some("stroke:#00000080!important"));
        // No `;` is left at the start.
        assert_eq!(css("fill:lab(1 2 3); ;;stroke:red").as_deref(), Some("stroke:red"));
        assert_eq!(css("fill:lab(1 2 3);;fill:oklch(1 2 3) ;; ").as_deref(), Some(" "));
        assert_eq!(css("fill:lab(1 2 3);/* a */ /* b */;stroke:red").as_deref(), Some("stroke:red"));
        assert_eq!(css("fill:lab(1 2 3);/* a */stroke:red").as_deref(), Some("/* a */stroke:red"));
        // An `inherit` a later declaration of the block overrides goes too.
        assert_eq!(css("fill:unset;stroke:unset;fill:#00f").as_deref(), Some("stroke:inherit;fill:#00f"));
        assert_eq!(css("fill:unset!important;fill:#00f").as_deref(), Some("fill:inherit!important;fill:#00f"));
        assert_eq!(css("fill:unset;fill:lab(1 2 3)").as_deref(), Some("fill:inherit;"));
        assert_eq!(sheet(".a{fill:unset}.b{fill:#00f}").as_deref(), Some(".a{fill:inherit}.b{fill:#00f}"));
        // Comments, strings, parentheses and selectors are no declarations.
        assert_eq!(css("/* ; */fill/**/:/*}*/lab(1 2 3);x:y").as_deref(), Some("x:y"));
        assert_eq!(css("fill:url(\"a;fill:lab()\");font-family:';fill:lab()'"), None);
        assert_eq!(sheet(".a{fill:red}.color:hover{stroke:#00f}"), None);
        assert_eq!(sheet("@media print{.a{fill:lab(1 2 3);stroke:red}}.b{fill:lab(").as_deref(), Some("@media print{.a{stroke:red}}.b{"));
        // Braces end a declaration whose parentheses are never closed.
        assert_eq!(sheet(".a{fill:lab(1}.b{fill:red}").as_deref(), Some(".a{}.b{fill:red}"));
        // Outside a block of a style sheet it is part of a selector.
        assert_eq!(css("fill:lab(1 2 3);stroke:red").as_deref(), Some("stroke:red"));
        assert_eq!(sheet("fill:lab(1 2 3);path{stroke:red}"), None);
        assert_eq!(sheet(".a{fill:lab(1 2 3)}}fill:unset;path{stroke:red}").as_deref(), Some(".a{}}fill:unset;path{stroke:red}"));
    }

    /// The font size a `font` keyword gives goes after it, with its importance.
    #[test]
    fn the_size_a_font_keyword_gives_is_written() {
        let css = |s: &str| readable_css(s, None, |prop, v, _| read(prop, v));
        let sheet = |s: &str| readable_css(s, Some(&mut 0), |prop, v, _| read(prop, v));
        assert_eq!(css("font: Initial !important").as_deref(), Some("font: Initial !important;font-size:12px!important"));
        assert_eq!(css("font-size:3px;font:inherit;fill:unset").as_deref(), Some("font-size:3px;font:inherit;font-size:1em;fill:inherit"));
        assert_eq!(sheet("a{FONT/**/:unset}b{font:revert;x:y}").as_deref(), Some("a{FONT/**/:unset;font-size:1em}b{font:revert;font-size:1em;x:y}"));
        for other in ["font:12px Inter;font-size:inherit", "font-family:initial", "/* font:initial */x:y", "font:revert-layer", "x:'font:initial'"] {
            assert_eq!(css(other), None, "{other}");
        }
        assert_eq!(sheet("font:initial{x:y}"), None);
        // One that isn't a size goes. One that usvg can't read stays.
        assert_eq!(css("font-size:3px;font-size:1bogus;x:y").as_deref(), Some("font-size:3px;x:y"));
        assert_eq!(sheet("a{font-size:bogus!important}b{font-size:2REM}").as_deref(), Some("a{}b{font-size:2REM}"));
        assert_eq!(css("font-size:var(--s,1bogus)"), None);
    }

    /// Of important font sizes that clash, the one that wins goes first in a `style`. One of a rule goes in
    /// the `style` of each element the rule matches, unless one of them is in an entity, a selector may tell
    /// or a rule has an important `font`.
    #[test]
    fn the_important_font_size_that_wins_is_written_first() {
        let written = |doctype: &str, sheet: &str, body: &str| {
            let svg = format!(r#"{doctype}<svg xmlns="http://www.w3.org/2000/svg"><style>{sheet}</style>{body}</svg>"#);
            let text = readable(&svg, &super::super::parse(&svg).unwrap()).0.unwrap();
            assert!(super::super::parse(&text).is_ok(), "{text}");
            text.rsplit_once("<style>").unwrap().1.strip_suffix("</svg>").unwrap().replace("</style>", " ")
        };
        let rules = "rect{font-size:5px!important}rect{font:inherit!important}";
        let edited = r#"rect{font-size:5px}rect{font:inherit!important;font-size:1em} <rect style="font-size:1em!important;"/><g/>"#;
        assert_eq!(written("", rules, "<rect/><g/>"), edited);
        let named = written("", &format!("{rules}g{{font-size:larger!important}}"), "<rect/><g/>");
        assert!(named.contains("g{font-size:larger} ") && named.ends_with(r#"<g style="font-size:larger!important;"/>"#), "{named}");
        let inherits = "rect{font-size:inherit!important;font-size:inherit}";
        let inherited = written("", inherits, r#"<g><rect style="font:initial!important"/></g>"#);
        assert!(inherited.starts_with("rect{font-size:1em;font-size:1em} "), "{inherited}");
        // As the rules are written where no `style` can be.
        let kept = "rect{font-size:5px!important}rect{font:inherit!important;font-size:1em}";
        let entity = r#"<!DOCTYPE svg [<!ENTITY r "<rect/>">]>"#;
        assert_eq!(written(entity, rules, "&r;&r;"), format!("{kept} &r;&r;"));
        for other in ["[style]{fill:red}", "g{font:5px serif!important}"] {
            assert_eq!(written("", &format!("{rules}{other}"), "<rect/>"), format!("{kept}{other} <rect/>"));
        }
        // usvg can't read the last one.
        let unread = r#"<rect style="font:inherit!important;font-size:5px!important;font-size:5rem!important"/>"#;
        assert_eq!(written("", "", unread), format!(" {}", unread.replacen(';', ";font-size:1em;", 1)));
        // One that isn't a size is left out.
        let invalid = r#"<rect style="font:inherit!important;font-size:5px!important;font-size:1bogus!important"/>"#;
        let first = r#" <rect style="font-size:5px!important;font:inherit!important;font-size:1em!important;font-size:5px!important;"/>"#;
        assert_eq!(written("", "", invalid), first);
        // Each element has the size of the rules that match it, by the selectors that usvg alone reads too.
        let first_child = "rect{font:initial!important}rect:first-child{font:inherit!important}";
        let each = written("", first_child, r#"<g><rect/><rect style="font-size:5px"/></g>"#);
        let expected = r#"<g><rect style="font-size:1em!important;"/><rect style="font-size:12px!important;font-size:5px"/></g>"#;
        assert_eq!(each.split_once("} ").unwrap().1, expected);
    }

    #[test]
    fn style_sheets_are_changed_where_they_are_written() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><style>/*<![CDATA[*/ g > .a { fill: lab(1 2 3) } /*]]>*/<!-- note -->.b{stroke:rgb(0 0 0/50%);<!-- on -->color:lab(1 2 3)}</style><path fill="lab(1 2 3)"/><animate fill="freeze"/><x:p xmlns:x="urn:x" fill="solid"/></svg>"#;
        let xml = roxmltree::Document::parse(svg).unwrap();
        let (text, unread) = readable(svg, &xml);
        assert!(unread);
        let text = text.unwrap();
        let xml = roxmltree::Document::parse(&text).unwrap();
        let sheet: Vec<_> = xml.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
        assert_eq!(sheet, ["/**/ g > .a { } /**/", ".b{stroke:#00000080;", "}"]);
        assert!(text.contains("<!-- note -->"), "{text}");
        let fill = |tag: &str| xml.descendants().find(|n| n.tag_name().name() == tag).and_then(|n| n.attribute("fill"));
        assert_eq!((fill("path"), fill("animate"), fill("p")), (None, Some("freeze"), Some("solid")));
        assert_eq!(readable(&text, &xml), (None, false), "nothing is left to change");
    }

    #[test]
    fn a_style_sheet_an_entity_supplies_is_changed_too() {
        let svg = r#"<!DOCTYPE svg [<!ENTITY sheet ".a{fill:red;fill:lab(1 2 3)}">]><svg xmlns="http://www.w3.org/2000/svg"><style type="text/css">&sheet;<!-- note -->.b{stroke:red}</style></svg>"#;
        let (text, unread) = readable(svg, &super::super::parse(svg).unwrap());
        assert!(unread);
        let text = text.unwrap();
        let xml = super::super::parse(&text).unwrap();
        let sheet: Vec<_> = sheets(&xml).flat_map(|n| n.children()).filter_map(|n| n.text()).collect();
        assert_eq!(sheet, [".a{fill:red;}.b{stroke:red}"], "{text}");
    }

    #[test]
    fn an_edit_a_style_sheet_would_tell_is_not_made() {
        let read = |sheet: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{sheet}{{stroke:red}}</style><path fill="NONE" stroke="lab(1 2 3)" style="fill:red;fill:lab(1 2 3)"/></svg>"#
            );
            let (text, _) = readable(&svg, &roxmltree::Document::parse(&svg).unwrap());
            let text = text.unwrap_or(svg);
            let xml = roxmltree::Document::parse(&text).unwrap();
            let path = xml.descendants().find(|n| n.tag_name().name() == "path").unwrap();
            ["fill", "stroke", "style"].map(|name| path.attribute(name).unwrap_or("-").to_string())
        };
        let all = ["none", "-", "fill:red;"];
        assert_eq!(read("path[data-fill][d], [fill='red']"), all);
        assert_eq!(read("/* [rgb/p3] */ path"), all, "a comment selects nothing");
        assert_eq!(read("path[fill='NONE']"), ["NONE", "-", "fill:red;"]);
        assert_eq!(read("path[ fill = 'NONE' ]"), ["NONE", "-", "fill:red;"], "spaces around the parts");
        assert_eq!(read("path[style]"), all, "there is still a style");
        assert_eq!(read("path[stroke]"), ["none", "inherit", "fill:red;"], "there is still a stroke");
        assert_eq!(read("path[style='fill:red;fill:lab(1 2 3)']"), ["none", "-", "fill:red;fill:lab(1 2 3)"]);
        assert_eq!(read("path[style$='3)'], [class*='fill-']"), all, "selectors nothing here matches");
        let many: Vec<String> = (0..=MAX_SELECTORS).map(|i| format!("[fill='{i}']")).collect();
        assert_eq!(read(&many.join(",")), ["NONE", "lab(1 2 3)", "fill:red;fill:lab(1 2 3)"], "too many to tell");
        assert_eq!(read(&many.join(",").replace("fill", "data-k")), all, "other attributes don't count");
    }

    /// What is written for an element an entity repeats counts each time, and a step that is given up
    /// counts whole.
    #[test]
    fn what_the_text_does_not_hold_is_counted() {
        let dropped = |repeated: &str, sheet: &str, body: &str| {
            let svg = format!(
                r#"<!DOCTYPE svg [<!ENTITY r "<path {repeated}/>">]><svg xmlns="http://www.w3.org/2000/svg"><style>{sheet}</style>{body}</svg>"#
            );
            let (text, _, dropped) = readable_counting(&svg, &super::super::parse(&svg).unwrap());
            (text.is_some(), dropped)
        };
        assert_eq!(dropped("style='fill:unset'", "", "&r;"), (true, 0));
        assert_eq!(dropped("style='fill:unset'", "", "&r;&r;&r;"), (true, 2 * "fill:inherit".len()));
        assert_eq!(dropped("style='fill:unset!important'", "", "&r;&r;&r;"), (true, 2 * "fill:inherit;".len()));
        // The second needs another `style` than the first, and both are in one place.
        let given_up = ["fill:inherit;", "fill:inherit;stroke:inherit;", ".b path{}"].concat();
        let sheet = ".b path{stroke:unset!important}";
        assert_eq!(dropped("style='fill:unset!important'", sheet, r#"<g>&r;</g><g class="b">&r;</g>"#), (false, given_up.len()));
    }

    #[test]
    fn a_color_with_no_other_in_a_filter_stays_in_its_text() {
        let flood = |attributes: &str| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.a{{fill:red}}</style><feFlood {attributes}/></svg>"#);
            readable(&svg, &roxmltree::Document::parse(&svg).unwrap())
        };
        assert_eq!(flood(r#"flood-color="lab(1 2 3)""#), (None, true));
        assert_eq!(flood(r#"style="flood-color:lab(1 2 3)""#), (None, true));
        for other in [r#"flood-color="red" style="flood-color:lab(1 2 3)""#, r#"style="flood-color:red;flood-color:lab(1 2 3)""#] {
            assert!(flood(other).0.is_some_and(|text| !text.contains("lab(")), "{other}");
        }
        // A rule counts when it applies, or may: `Styles` doesn't match `:first-child`, usvg does.
        let by_rule = |rule: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{rule}</style><feFlood class="used" style="flood-color:lab(1 2 3)"/></svg>"#
            );
            readable(&svg, &roxmltree::Document::parse(&svg).unwrap()).0
        };
        assert_eq!(by_rule(".unused{flood-color:red}"), None);
        assert_eq!(by_rule(".used{flood-color:lab(4 5 6)}").map(|text| text.contains("lab(1 2 3)")), Some(true));
        for rule in [".used{flood-color:red}", ":first-child{flood-color:red}"] {
            assert_eq!(by_rule(rule).map(|text| text.contains("lab(")), Some(false), "{rule}");
        }
    }

    #[test]
    fn a_fallback_for_a_paint_server_that_is_missing_is_named() {
        let named = |link: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg"><linearGradient id="g"><stop/></linearGradient><radialGradient id="linked" href="#g"/><linearGradient id="empty"/><pattern id="p"/><pattern id="round" href="#p"/><linearGradient id="self" href="#self"/><pattern id="mixed" href="#g"/><pattern id="tile" width="5" height="5"><path/></pattern><pattern id="tiled" href="#tile"/><pattern id="flat" width="0" href="#tile"/><pattern id="sizeless"><path/></pattern><pattern id="titled" width="5" height="5"><title/></pattern><pattern id="wide" width="5" href="#high"/><pattern id="high" height="5" href="#full"/><pattern id="full" href="#wide"><path/></pattern><pattern id="round-full" href="#full"/><pattern id="round-flat" width="5" href="#flat-2"/><pattern id="flat-2" href="#round-flat"><path/></pattern><style>.a{{fill:lab(9 9 9)}}</style><path fill="url({link}) lab(1 2 3)"/></svg>"##
            );
            let before = roxmltree::Document::parse(&svg).unwrap();
            let text = readable(&svg, &before).0.unwrap();
            let mut unread = Unread::default();
            unread.find(&before, &roxmltree::Document::parse(&text).unwrap());
            unread.0
        };
        assert_eq!(named("#missing"), ["url(#missing) lab(1 2 3)"]);
        assert_eq!(named("other.svg#g"), ["url(other.svg#g) lab(1 2 3)"]);
        assert!(named("#g").is_empty());
        assert!(named("#linked").is_empty(), "it has the stops of the one it links to");
        assert!(named("#tile").is_empty());
        assert!(named("#tiled").is_empty(), "it has the content and size of the one it links to");
        for id in ["wide", "high", "full", "round-full"] {
            assert!(named(&format!("#{id}")).is_empty(), "#{id} has what the others of its circle of links have");
        }
        // One without stops, content or a size has the fallback's color.
        for id in ["empty", "p", "round", "self", "mixed", "flat", "sizeless", "titled", "round-flat", "flat-2"] {
            assert_eq!(named(&format!("#{id}")), [format!("url(#{id}) lab(1 2 3)")]);
        }
    }

    /// Whether a rule gives an element a color is found with each block of the style sheets read once,
    /// however many selectors share it and elements ask, and is still found for a selector that matches
    /// and for one the cascade doesn't support.
    #[test]
    fn the_rules_for_a_color_are_read_once() {
        let list = |n: usize, selector: &str| (0..n).map(|i| format!("{selector}{i}")).collect::<Vec<_>>().join(",");
        // Selectors `[a0]`, `[a1]`… that match no stop unless `stops` has the attribute, and others.
        let changed = |n: usize, stops: &str, other: &str| {
            let (block, others) = ("stop-color:red;".repeat(50), format!("{other}:red;").repeat(50));
            let sheet = format!("{}{{{block}}}{}{{{others}}}", list(n, "stop[a").replace(',', "],") + "]", list(n, "stop:x"));
            let stops = format!(r#"<stop {stops} style="stop-color:lab(1 2 3)"/>"#).repeat(n);
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><style>{sheet}</style><linearGradient>{stops}</linearGradient></svg>"#);
            let xml = super::super::parse(&svg).unwrap();
            let before = css::declarations_read();
            let (text, unread) = readable(&svg, &xml);
            assert!(unread);
            (text.is_some(), css::declarations_read() - before)
        };
        let (kept, read) = changed(20, "", "flood-color");
        assert!(!kept, "no rule gives the stops a color");
        assert_eq!(changed(40, "", "flood-color"), (false, read));
        assert!(changed(2, r#"a1="""#, "flood-color").0, "a rule that matches does");
        assert!(changed(2, "", "stop-color").0, "a rule that may match does");
    }

    /// The SVG as it is written is within the limit on styles, and with an `inherit` in each `style` past
    /// it.
    #[test]
    fn an_svg_too_large_with_its_colors_changed_is_read_as_it_is_written() {
        const PATHS: u64 = 64;
        let svg = |pad: usize| {
            let paths = r#"<path class="a"/>"#.repeat(PATHS as usize);
            let long = "x".repeat(pad);
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg"><style>.a{{fill:unset;font-family:{long}}}.b{{fill:red!important}}</style>{paths}</svg>"#
            )
        };
        let mut refused = super::super::budget::Cost::default();
        let mut bytes = |pad: usize| super::super::Source::of(&svg(pad), &mut refused).unwrap().spent.bytes;
        let each = (bytes(1001) - bytes(1)) / 1000;
        let svg = svg(1 + ((super::super::budget::MAX_COPIED_STYLES - bytes(1)) / each) as usize);
        let changed = readable(&svg, &super::super::parse(&svg).unwrap()).0.unwrap();
        assert!(super::super::Source::of(&changed, &mut refused).is_err());
        let mut texts = super::super::Texts::default();
        let read = super::super::Source::read(&svg, &mut texts).unwrap();
        assert_eq!((read.svg.len(), read.warnings.as_slice()), (svg.len(), [UNCHANGED.to_string()].as_slice()));
    }

    #[test]
    fn a_warning_names_a_few_short_colors() {
        let mut unread = Unread::default();
        assert_eq!(unread.warning(), None);
        unread.add("lab(1 2 3)");
        unread.add("lab(1 2 3)");
        assert_eq!(unread.warning().as_deref(), Some("colors that can't be read were left out: lab(1 2 3)"));
        unread.add(&"é".repeat(NAMED_LEN + 1));
        unread.add("c");
        assert!(!unread.is_full());
        unread.add("d");
        unread.add("e");
        let long = format!("{}…", "é".repeat(NAMED_LEN));
        assert_eq!(unread.warning(), Some(format!("colors that can't be read were left out: lab(1 2 3), {long}, c and others")));
    }
}
