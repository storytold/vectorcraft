//! Make Numbers Sequence (`addon.type.numbers`): numbers the selected type objects from a start
//! value by a step, replacing each object's whole text, the numbers in it, or a `{%n}` placeholder.
//! The objects are taken in stacking order, by rows or by columns. Leading and trailing zeros pad
//! the numbers to one width. Based on Sergey Osokin's MIT-licensed MakeNumbersSequence script
//! (<https://github.com/creold/illustrator-scripts/blob/master/md/Text.md#makenumberssequence>).

#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use vectorcraft_color::recolor::Rng;
use vectorcraft_doc::{CharStyle, NodeId, NodeKind, TextObject, TextRun};
use vectorcraft_geom::Rect;
use vectorcraft_render::effects;
use vectorcraft_text::edit;
use vectorcraft_text::retype::is_combining_mark;

use super::super::super::menucmds::whole_or;
use super::super::super::object::choice;
use super::super::super::textedit::text_mut;
use super::super::super::threads;
use super::super::super::typecmd::refresh_bounds;
use super::super::super::typemenu::text_ids;
use super::super::super::{bad, number_or, switch_or, targets};
use crate::{EngineError, Result, Session};

/// The command id.
pub const COMMAND: &str = "addon.type.numbers";
/// The orders the objects are numbered in.
pub const ORDERS: [&str; 3] = ["stacking", "rows", "columns"];
/// What each object's number replaces.
pub const REPLACES: [&str; 3] = ["all", "numbers", "placeholder"];
/// The placeholder `replace: "placeholder"` replaces, in any case.
pub const PLACEHOLDER: &str = "{%n}";
/// The largest start, end or step.
const MAX_VALUE: f64 = 1e12;
/// The most decimal places a number keeps.
const MAX_DECIMALS: usize = 6;
/// The largest fixed number of digits.
pub const MAX_DIGITS: u64 = 30;
/// The most type objects one run numbers.
const MAX_TEXTS: usize = 100_000;
/// The most numbers or placeholders one run replaces.
pub(crate) const MAX_MATCHES: usize = 10_000;

/// What one run does, read from its params.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Options {
    pub start: f64,
    /// None: the numbers run to the last type object.
    pub end: Option<f64>,
    pub step: f64,
    pub order: &'static str,
    pub replace: &'static str,
    /// Some(seed): the numbers go to the objects in random order.
    pub shuffle: Option<u64>,
    pub leading_zeros: bool,
    /// The least number of whole digits with leading zeros; None: as many as the widest number.
    pub digits: Option<usize>,
    pub trailing_zeros: bool,
    pub remove_unused: bool,
}

impl Options {
    pub(crate) fn parse(p: &Value) -> Result<Self> {
        const C: &str = COMMAND;
        let value = |key: &str, default: f64| -> Result<f64> {
            let v = number_or(p, key, default, C)?;
            if !v.is_finite() || v.abs() > MAX_VALUE {
                return Err(bad(C, format!("`{key}` must be from -{MAX_VALUE} to {MAX_VALUE}")));
            }
            Ok(v)
        };
        let start = value("start", 1.0)?;
        let step = value("step", 1.0)?;
        let end = match p.get("end") {
            None | Some(Value::Null) => None,
            Some(_) => Some(value("end", 0.0)?),
        };
        let order = pick(choice(p, C, "order", &ORDERS)?.unwrap_or("stacking"), &ORDERS);
        let replace = pick(choice(p, C, "replace", &REPLACES)?.unwrap_or("all"), &REPLACES);
        let seed = whole_or(p, "seed", 0, C)?;
        let shuffle = if switch_or(p, "shuffle", false, C)? { Some(seed) } else { None };
        let digits = match p.get("digits") {
            None | Some(Value::Null) => None,
            Some(_) => {
                let d = whole_or(p, "digits", 1, C)?;
                if !(1..=MAX_DIGITS).contains(&d) {
                    return Err(bad(C, format!("`digits` must be from 1 to {MAX_DIGITS}")));
                }
                Some(usize::try_from(d).unwrap_or(1))
            }
        };
        let remove_unused = switch_or(p, "removeUnused", false, C)?;
        if remove_unused && end.is_none() {
            return Err(bad(C, "`removeUnused` needs an `end`"));
        }
        Ok(Self {
            start,
            end,
            step,
            order,
            replace,
            shuffle,
            leading_zeros: switch_or(p, "leadingZeros", true, C)?,
            digits,
            trailing_zeros: switch_or(p, "trailingZeros", false, C)?,
            remove_unused,
        })
    }
}

/// `v` as the static entry of `list` it equals.
fn pick(v: &str, list: &[&'static str]) -> &'static str {
    list.iter().copied().find(|x| *x == v).unwrap_or(list[0])
}

/// The decimal places `v` is written with, at most [`MAX_DECIMALS`].
fn decimals(v: f64) -> usize {
    let s = format!("{v}");
    s.split_once('.').map_or(0, |(_, f)| f.len()).min(MAX_DECIMALS)
}

/// Round the shortest decimal representation of `v` to fixed point at `places`.
fn scaled(v: f64, places: usize) -> i128 {
    let s = format!("{v}");
    let magnitude = s.trim_start_matches('-');
    let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    let digits = whole.bytes().chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(places));
    let mut value = digits.fold(0_i128, |n, digit| n * 10 + i128::from(digit - b'0'));
    if fraction.as_bytes().get(places).is_some_and(|digit| *digit >= b'5') {
        value += 1;
    }
    if v < 0.0 { -value } else { value }
}

/// `v` scaled by `10^places`, without trailing zeros and with no minus sign on zero.
fn write(v: i128, places: usize) -> String {
    let scale = 10_u128.pow(places as u32);
    let magnitude = v.unsigned_abs();
    let sign = if v < 0 { "-" } else { "" };
    let whole = magnitude / scale;
    if places == 0 {
        return format!("{sign}{whole}");
    }
    let fraction = magnitude % scale;
    let s = format!("{sign}{whole}.{fraction:0places$}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The numbers for `count` objects as text: from `start` by `step` (its sign set to run toward
/// `end`), stopping past `end`, then padded with zeros as `o` says.
pub(crate) fn sequence(o: &Options, count: usize) -> Vec<String> {
    let places = [Some(o.start), Some(o.step), o.end].into_iter().flatten().map(decimals).max().unwrap_or(0);
    let step = match o.end {
        Some(end) if (o.start <= end) == (o.step < 0.0) => -o.step,
        _ => o.step,
    };
    // Count steps at the supported decimal precision so an inclusive end survives rounding.
    let scaled = |v: f64| scaled(v, places);
    let start_i = scaled(o.start);
    let step_i = scaled(step);
    let fit = match o.end {
        Some(end) if step_i != 0 => usize::try_from((scaled(end) - start_i) / step_i + 1).unwrap_or(usize::MAX),
        _ => count,
    };
    let values: Vec<i128> = (0..count.min(fit)).map(|i| start_i + i as i128 * step_i).collect();
    let mut out: Vec<String> = values.iter().map(|v| write(*v, places)).collect();
    if o.trailing_zeros {
        let most = out.iter().map(|s| s.split_once('.').map_or(0, |(_, f)| f.len())).max().unwrap_or(0);
        if most > 0 {
            for s in &mut out {
                let have = s.split_once('.').map_or(0, |(_, f)| f.len());
                if have == 0 {
                    s.push('.');
                }
                s.extend(std::iter::repeat_n('0', most - have));
            }
        }
    }
    if o.leading_zeros {
        let last = o.end.map(scaled).unwrap_or_else(|| values.last().copied().unwrap_or(start_i));
        // Whole digits as written, after rounding to `places`.
        let whole = |v: i128| {
            let s = write(v, places);
            let s = s.trim_start_matches('-');
            s.split_once('.').map_or(s.len(), |(w, _)| w.len())
        };
        let width = whole(start_i).max(whole(last)).max(o.digits.unwrap_or(1));
        for s in &mut out {
            if s.starts_with('-') {
                continue;
            }
            let have = s.split_once('.').map_or(s.len(), |(w, _)| w.len());
            if have < width {
                s.insert_str(0, &"0".repeat(width - have));
            }
        }
    }
    out
}

/// The byte ranges of `text` a number replaces: each run of ASCII digits, with any `.` or `,`
/// followed by more digits inside it, and a `-` before it that does not follow a letter or digit.
pub(crate) fn number_spans(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let signed = i > 0 && b[i - 1] == b'-' && !text[..i - 1].chars().rev().find(|c| !is_combining_mark(*c)).is_some_and(char::is_alphanumeric);
        let start = if signed { i - 1 } else { i };
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        while i + 1 < b.len() && matches!(b[i], b'.' | b',') && b[i + 1].is_ascii_digit() {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        out.push((start, i));
    }
    out
}

/// The byte ranges of `text` that hold the placeholder, in any case.
pub(crate) fn placeholder_spans(text: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    lower.match_indices(PLACEHOLDER).map(|(i, m)| (i, i + m.len())).collect()
}

/// `ids` in rows (top to bottom, each row left to right) or columns (left to right, each top to
/// bottom), by the centres of `bounds`. Objects whose centres are within half the median height
/// (width for columns) of a row's first object share its row.
fn by_position(ids: Vec<(NodeId, Rect)>, rows: bool) -> Vec<NodeId> {
    let along = |r: &Rect| if rows { r.center().y } else { r.center().x };
    let across = |r: &Rect| if rows { r.center().x } else { r.center().y };
    let mut sizes: Vec<f64> = ids.iter().map(|(_, r)| if rows { r.height() } else { r.width() }).collect();
    sizes.sort_by(f64::total_cmp);
    let n = sizes.len();
    let median = match n {
        0 | 1 => 0.0,
        _ if n.is_multiple_of(2) => (sizes[n / 2 - 1] + sizes[n / 2]) / 2.0,
        _ => sizes[n / 2],
    };
    let tolerance = median / 2.0;
    let mut ids = ids;
    ids.sort_by(|a, b| along(&a.1).total_cmp(&along(&b.1)));
    let mut out = Vec::with_capacity(ids.len());
    let mut row: Vec<(NodeId, Rect)> = vec![];
    for item in ids {
        if row.first().is_some_and(|first| along(&item.1) - along(&first.1) > tolerance) {
            row.sort_by(|a, b| across(&a.1).total_cmp(&across(&b.1)));
            out.extend(row.drain(..).map(|(id, _)| id));
        }
        row.push(item);
    }
    row.sort_by(|a, b| across(&a.1).total_cmp(&across(&b.1)));
    out.extend(row.into_iter().map(|(id, _)| id));
    out
}

/// One replacement in a text: its start and end bytes and the number that goes there.
type Edit = (usize, usize, String);

/// Each span of `spans` in `text` replaced by `number`, as edits from the last to the first. A
/// span that already reads `number` is left out, so its formatting stays.
pub(crate) fn edits(text: &str, spans: Vec<(usize, usize)>, number: &str) -> Vec<Edit> {
    spans.into_iter().rev().filter(|(a, b)| text.get(*a..*b) != Some(number)).map(|(a, b)| (a, b, number.to_string())).collect()
}

thread_local! {
    /// [`text_passes`] of this thread.
    static TEXT_PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times Make Numbers Sequence has gone over a type object's text or style runs on this
/// thread: once to build the text an object would read, and once for each part of the object it
/// changes, however many numbers the text holds.
#[cfg(test)]
pub(crate) fn text_passes() -> u64 {
    TEXT_PASSES.get()
}

/// Adds one to [`text_passes`].
fn note_text_pass() {
    TEXT_PASSES.set(TEXT_PASSES.get().saturating_add(1));
}

/// `text` with `changes` (from the last to the first, as [`edits`] gives them) made.
pub(crate) fn replaced(text: &str, changes: &[Edit]) -> String {
    note_text_pass();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (a, b, n) in changes.iter().rev() {
        out.push_str(text.get(at..*a).unwrap_or_default());
        out.push_str(n);
        at = *b;
    }
    out.push_str(text.get(at..).unwrap_or_default());
    out
}

/// Makes `changes` (from the last to the first, as [`edits`] gives them) in `t`, with the
/// paragraphs, style runs and ruby that replacing each range by itself with
/// [`edit::replace_range`] would give, in one pass over each.
pub(crate) fn apply(t: &mut TextObject, changes: &[Edit]) {
    if changes.len() < 2 || !t.ruby.is_empty() || t.runs.iter().any(|r| r.inline.is_some()) || {
        let text = t.plain_text();
        changes.iter().any(|(a, b, n)| n.contains('\n') || text.get(*a..*b).is_none_or(|s| s.contains('\n')))
    } {
        // One change (a whole text), one that adds or removes paragraphs, or text with ruby or
        // inline art, whose spans each replacement moves or drops in turn.
        for (a, b, n) in changes {
            note_text_pass();
            t.splice_paras(*a, *b, n);
            edit::replace_range(&mut t.runs, *a, *b, n);
            t.ruby_after_replace(*a, *b, n.len());
        }
        return;
    }
    // Changes inside paragraphs leave every paragraph's style where it is: one splice sets the
    // paragraph list as each of them would.
    if let Some((a, b, n)) = changes.first() {
        t.splice_paras(*a, *b, n);
    }
    replace_runs(&mut t.runs, changes);
}

/// The runs with each range of `changes` replaced by its number in the style of the range's first
/// character, without a glyph choice, as [`edit::replace_range`] gives it.
fn replace_runs(runs: &mut Vec<TextRun>, changes: &[Edit]) {
    note_text_pass();
    let old = std::mem::take(runs);
    let mut out: Vec<TextRun> = Vec::with_capacity(old.len());
    let mut pending = changes.iter().rev().peekable();
    // Where the run starts and where the last replaced range ends.
    let (mut off, mut cut) = (0, 0);
    for r in old {
        let (start, end) = (off, off + r.text.len());
        off = end;
        // The run's style without a glyph choice, for pieces that start inside it and numbers.
        let plain = CharStyle { glyph_alternate: None, ..r.style.clone() };
        // A piece of the run from `a` to `b`: one that starts inside it has no glyph choice.
        let piece = |out: &mut Vec<TextRun>, a: usize, b: usize| {
            let style = if a == start { &r.style } else { &plain };
            push(out, r.text.get(a - start..b - start).unwrap_or_default(), style);
        };
        let mut pos = start.max(cut).min(end);
        while let Some((a, b, n)) = pending.next_if(|(a, _, _)| *a < end) {
            if pos < *a {
                piece(&mut out, pos, *a);
            }
            push(&mut out, n, &plain);
            cut = *b;
            pos = cut.min(end);
        }
        if pos < end {
            piece(&mut out, pos, end);
        }
    }
    edit::normalize(&mut out);
    *runs = out;
}

/// Adds `text` in `style` to the end of `out`, onto the last run when it has the same style, so a
/// style is copied once for each change of style rather than once for each number.
fn push(out: &mut Vec<TextRun>, text: &str, style: &CharStyle) {
    match out.last_mut() {
        Some(last) if last.style == *style && last.inline.is_none() && style.glyph_alternate.is_none() => last.text.push_str(text),
        _ => out.push(TextRun { text: text.to_string(), style: style.clone(), inline: None }),
    }
}

pub(crate) fn make_numbers(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = COMMAND;
    let o = Options::parse(p)?;
    let named = targets(s, p)?;
    let d = &s.doc()?.doc;
    if let Some(id) = named.iter().find(|id| d.node(**id).is_none()) {
        return Err(EngineError::NoNode(*id));
    }
    // Type objects, groups' included, in stacking order from the back; locked or hidden ones stay.
    let mut texts = text_ids(d, &named);
    {
        let editable = d.editable();
        texts.retain(|id| editable(*id));
    }
    let paths = d.index_paths(texts.iter().copied());
    texts.sort_by(|a, b| paths.get(a).cmp(&paths.get(b)));
    if texts.len() > MAX_TEXTS {
        return Err(bad(C, format!("too many type objects: at most {MAX_TEXTS}")));
    }
    let plain = |id: NodeId| match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => t.plain_text(),
        _ => String::new(),
    };
    let threads = threads::ThreadIndex::of(d);
    let threaded = || bad(C, "threaded type can't be numbered: its frames share one story");
    if o.replace == "all" && texts.iter().any(|id| threads.threaded(*id)) {
        return Err(threaded());
    }
    let holds = |t: &str| match o.replace {
        "numbers" => t.bytes().any(|b| b.is_ascii_digit()),
        "placeholder" => !placeholder_spans(t).is_empty(),
        _ => true,
    };
    // Only objects that hold a number or the placeholder count, for the order too. Threaded type
    // is skipped like other type when its whole story holds none, so a placeholder split across
    // two frames is still refused.
    let mut kept: Vec<(NodeId, String)> = Vec::with_capacity(texts.len());
    let mut checked_threads = std::collections::HashSet::<usize>::new();
    for id in texts {
        if threads.threaded(id) {
            if threads.first_thread_index(id).is_some_and(|index| !checked_threads.insert(index)) {
                continue;
            }
            let frames = threads.story(id);
            let story: String = frames.iter().copied().map(plain).collect();
            if holds(&story) {
                return Err(threaded());
            }
            continue;
        }
        let t = plain(id);
        if holds(&t) {
            kept.push((id, t));
        }
    }
    let mut texts = kept;
    if o.order != "stacking" && o.shuffle.is_none() {
        let placed: Vec<(NodeId, Rect)> = texts
            .iter()
            .map(|(id, _)| (*id, effects::preview::bounds_of(d, &[*id], false).unwrap_or(Rect::new(f64::MAX, f64::MAX, f64::MAX, f64::MAX))))
            .collect();
        let mut by_id: std::collections::HashMap<NodeId, String> = texts.into_iter().collect();
        texts = by_position(placed, o.order == "rows").into_iter().filter_map(|id| by_id.remove(&id).map(|t| (id, t))).collect();
    }
    // The objects are shuffled, not the numbers, so an end limit can number any of them.
    if let Some(seed) = o.shuffle {
        let mut rng = Rng::new(seed);
        for i in (1..texts.len()).rev() {
            let j = usize::try_from(rng.next_u64() % (i as u64 + 1)).unwrap_or(0);
            texts.swap(i, j);
        }
    }
    let numbers = sequence(&o, texts.len());
    let mut plans: Vec<(NodeId, Vec<Edit>)> = vec![];
    let mut matches = 0;
    for ((id, text), number) in texts.iter().zip(&numbers) {
        let spans = match o.replace {
            "numbers" => number_spans(text),
            "placeholder" => placeholder_spans(text),
            _ => vec![],
        };
        // Checked before any replacement text is made.
        matches += spans.iter().filter(|(a, b)| text.get(*a..*b) != Some(number.as_str())).count();
        if matches > MAX_MATCHES {
            return Err(bad(C, format!("too many numbers or placeholders to replace: at most {MAX_MATCHES}")));
        }
        let changes = match o.replace {
            "numbers" | "placeholder" => edits(text, spans, number),
            _ => vec![(0, text.len(), number.clone())],
        };
        // The text it would have, to leave out objects that already read so.
        if replaced(text, &changes) != *text {
            plans.push((*id, changes));
        }
    }
    let numbered: Vec<u64> = texts.iter().take(numbers.len()).map(|(id, _)| id.0).collect();
    // A clipping group's or layer's mask is its first child; removing it would make the next child the mask.
    let mask = |id: NodeId| {
        d.parent_of(id).and_then(|g| d.node(g)).is_some_and(|g| g.clips() && g.children().and_then(|c| c.first()).is_some_and(|c| c.id == id))
    };
    let removed: Vec<NodeId> =
        if o.remove_unused { texts.iter().skip(numbers.len()).map(|(id, _)| *id).filter(|id| !mask(*id)).collect() } else { vec![] };
    if plans.is_empty() && removed.is_empty() {
        return Ok(json!({ "count": 0, "ids": numbered, "removed": [] }));
    }
    let count = plans.len();
    s.edit("Make Numbers Sequence", |d, sel| {
        for (id, changes) in &plans {
            let t = text_mut(d, *id).ok_or(EngineError::NoNode(*id))?;
            apply(t, changes);
            refresh_bounds(t);
        }
        d.remove_many(&removed)?;
        if !removed.is_empty() {
            sel.remove_all(removed.iter().copied());
        }
        Ok(())
    })?;
    Ok(json!({ "count": count, "ids": numbered, "removed": removed.iter().map(|id| id.0).collect::<Vec<_>>() }))
}
