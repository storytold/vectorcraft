//! The items of an array as one text, for `XMPUtils.catenateArrayItems` and `separateArrayItems`.
//!
//! A separator is a run of semicolons, commas, tabs, carriage returns, line feeds and spaces that
//! holds one of the first five or two spaces in a row. Commas do not separate when they are allowed
//! in items. An item that would not read back as it is, such as one with a separator, is written in
//! quotes, in which a doubled quote stands for one.

/// The characters an item can be quoted with.
pub(crate) const QUOTES: [char; 2] = ['"', '\''];

/// Does `c` separate items wherever it stands? `commas` allows commas in items.
fn is_mark(c: char, commas: bool) -> bool {
    matches!(c, ';' | '\t' | '\r' | '\n') || (c == ',' && !commas)
}

/// Where the first separator in `s` starts. A space before it is part of it and is not counted.
fn separator_at(s: &str, commas: bool) -> Option<usize> {
    let mut chars = s.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if is_mark(c, commas) || (c == ' ' && chars.peek().is_some_and(|(_, next)| *next == ' ')) {
            return Some(at);
        }
    }
    None
}

/// Does a text of only `s` separate two items?
pub(crate) fn is_separator(s: &str, commas: bool) -> bool {
    s.chars().all(|c| c == ' ' || is_mark(c, commas)) && separator_at(s, commas).is_some()
}

/// Would `text` without quotes read back as something else?
fn needs_quotes(text: &str, commas: bool) -> bool {
    text.is_empty() || text.starts_with(' ') || text.ends_with(' ') || text.starts_with(QUOTES) || separator_at(text, commas).is_some()
}

/// How the items are put together.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Joint<'s> {
    pub(crate) separator: &'s str,
    /// One of [`QUOTES`].
    pub(crate) quote: char,
    pub(crate) commas: bool,
}

impl Joint<'_> {
    /// Gives the parts of the joined `items` to `push`, in order.
    fn parts<'t>(self, items: impl Iterator<Item = &'t str>, mut push: impl FnMut(&str)) {
        let mut mark = [0; 4];
        let quote = &*self.quote.encode_utf8(&mut mark);
        for (n, item) in items.enumerate() {
            if n > 0 {
                push(self.separator);
            }
            if !needs_quotes(item, self.commas) {
                push(item);
                continue;
            }
            push(quote);
            for (n, part) in item.split(self.quote).enumerate() {
                if n > 0 {
                    push(quote);
                    push(quote);
                }
                push(part);
            }
            push(quote);
        }
    }

    /// The bytes [`Joint::join`] gives for `items`.
    pub(crate) fn len<'t>(self, items: impl Iterator<Item = &'t str>) -> usize {
        let mut len = 0usize;
        self.parts(items, |part| len = len.saturating_add(part.len()));
        len
    }

    /// The text of `items`, which takes `len` bytes.
    pub(crate) fn join<'t>(self, items: impl Iterator<Item = &'t str>, len: usize) -> String {
        let mut out = String::with_capacity(len);
        self.parts(items, |part| out.push_str(part));
        out
    }
}

/// An item of a joined text, borrowed from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Piece<'s> {
    /// The text between the quotes of a quoted item.
    pub(crate) raw: &'s str,
    quote: Option<char>,
}

impl Piece<'_> {
    pub(crate) fn text(&self) -> String {
        match self.quote {
            Some(quote) => self.raw.replace(&format!("{quote}{quote}"), &quote.to_string()),
            None => self.raw.to_string(),
        }
    }
}

/// The items of a joined text. A run of separators counts as one, and an empty item is one in
/// quotes. A quote that no separator or end of the text follows is part of the item.
#[derive(Clone, Debug)]
pub(crate) struct Pieces<'s> {
    rest: &'s str,
    commas: bool,
}

pub(crate) fn separate(text: &str, commas: bool) -> Pieces<'_> {
    Pieces { rest: text, commas }
}

/// Does an item that ends before `rest` end there?
fn ends(rest: &str, commas: bool) -> bool {
    let after = rest.strip_prefix(' ').unwrap_or(rest);
    rest.is_empty() || after.is_empty() || separator_at(rest, commas) == Some(0) || separator_at(after, commas) == Some(0)
}

/// The text of the quoted item at the start of `s`, after its first quote, and what follows it.
fn quoted(s: &str, quote: char, commas: bool) -> Option<(&str, &str)> {
    let mut from = 0;
    loop {
        let at = from + s.get(from..)?.find(quote)?;
        let (raw, rest) = s.split_at_checked(at)?;
        let rest = rest.strip_prefix(quote)?;
        if rest.starts_with(quote) {
            from = at + 2 * quote.len_utf8();
        } else {
            return ends(rest, commas).then_some((raw, rest));
        }
    }
}

impl<'s> Iterator for Pieces<'s> {
    type Item = Piece<'s>;

    fn next(&mut self) -> Option<Piece<'s>> {
        let s = self.rest.trim_start_matches(|c| c == ' ' || is_mark(c, self.commas));
        let quote = s.chars().next()?;
        if QUOTES.contains(&quote)
            && let Some((raw, rest)) = s.strip_prefix(quote).and_then(|inner| quoted(inner, quote, self.commas))
        {
            self.rest = rest;
            return Some(Piece { raw, quote: Some(quote) });
        }
        let (raw, rest) = s.split_at(separator_at(s, self.commas).unwrap_or(s.len()));
        self.rest = rest;
        Some(Piece { raw: raw.trim_end_matches(' '), quote: None })
    }
}
