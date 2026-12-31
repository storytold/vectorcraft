//! The code blocks of a Markdown page, also those in a block quote or a list item.

use std::borrow::Cow;

/// From how many spaces on a line is code, when it does not go on with a paragraph.
const CODE_INDENT: usize = 4;

/// A block that holds other blocks.
#[derive(Clone, Copy)]
enum Container {
    Quote,
    /// A list item, with the column where its text starts.
    Item(usize),
}

/// The blocks that are open after the lines read so far.
#[derive(Default)]
pub(super) struct Blocks {
    containers: Vec<Container>,
    /// The fence of the code block that is open in the innermost container.
    fence: Option<String>,
    /// Whether the next line can go on with a paragraph.
    paragraph: bool,
}

impl Blocks {
    /// Whether `line`, the next one of the page, is a part of a code block. The fences count as parts of it.
    pub(super) fn is_code(&mut self, line: &str) -> bool {
        let line = with_spaces(line);
        let (mut rest, kept) = self.inside(&line);
        if let Some(open) = &self.fence
            && kept == self.containers.len()
        {
            // The end of the block has a fence as long as the start, and nothing after it.
            let mark = fence(rest);
            if mark.starts_with(open.as_str()) && rest.trim() == mark {
                self.fence = None;
            }
            return true;
        }
        self.fence = None;
        if rest.trim().is_empty() {
            self.containers.truncate(kept);
            self.paragraph = false;
            return false;
        }
        if kept < self.containers.len() {
            // The paragraph of a quote or an item can go on without the marks in front of it.
            if self.paragraph && !starts_block(rest) {
                return false;
            }
            self.containers.truncate(kept);
            self.paragraph = false;
        }
        while let Some((container, text)) = opened(rest) {
            // A mark alone goes on with a paragraph.
            if self.paragraph && text.is_empty() && matches!(container, Container::Item(_)) {
                break;
            }
            self.containers.push(container);
            self.paragraph = false;
            rest = text;
        }
        let mark = fence(rest);
        if !mark.is_empty() {
            self.fence = Some(mark.to_owned());
            self.paragraph = false;
            return true;
        }
        if indent(rest) >= CODE_INDENT {
            return !self.paragraph && !rest.trim().is_empty();
        }
        // The line under a heading is one only after a paragraph.
        let is_underline = self.paragraph && ['-', '='].iter().any(|&mark| rest.trim().chars().all(|c| c == mark));
        self.paragraph = !rest.trim().is_empty() && !is_underline && !is_whole_block(rest);
        false
    }

    /// What `line` has inside the open containers, and how many of them it is in.
    fn inside<'a>(&self, line: &'a str) -> (&'a str, usize) {
        let mut rest = line;
        for (kept, container) in self.containers.iter().enumerate() {
            let text = match *container {
                Container::Quote => quoted(rest),
                Container::Item(_) if rest.trim().is_empty() => Some(rest),
                Container::Item(column) => (indent(rest) >= column).then(|| &rest[column..]),
            };
            let Some(text) = text else { return (rest, kept) };
            rest = text;
        }
        (rest, self.containers.len())
    }
}

/// `line` with spaces in place of its tabs, which go to the next multiple of four columns.
fn with_spaces(line: &str) -> Cow<'_, str> {
    if !line.contains('\t') {
        return line.into();
    }
    let (mut text, mut column) = (String::new(), 0);
    for c in line.chars() {
        let width = if c == '\t' { 4 - column % 4 } else { 1 };
        text.extend(std::iter::repeat_n(if c == '\t' { ' ' } else { c }, width));
        column += width;
    }
    text.into()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The container that `line` starts, and the text after its mark.
fn opened(line: &str) -> Option<(Container, &str)> {
    quoted(line).map(|text| (Container::Quote, text)).or_else(|| item(line))
}

/// The text of `line` after the `>` of a block quote.
fn quoted(line: &str) -> Option<&str> {
    let text = line.trim_start_matches(' ').strip_prefix('>').filter(|_| indent(line) < CODE_INDENT)?;
    Some(text.strip_prefix(' ').unwrap_or(text))
}

/// The list item that `line` starts with `-`, `+`, `*` or a number, and its text.
fn item(line: &str) -> Option<(Container, &str)> {
    let before = indent(line);
    let text = &line[before..];
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let is_mark = match digits {
        0 => text.starts_with(['-', '+', '*']),
        1..=9 => text[digits..].starts_with(['.', ')']),
        _ => false,
    };
    if before >= CODE_INDENT || !is_mark || is_break(line) {
        return None;
    }
    let text = &text[digits + 1..];
    let gap = match indent(text) {
        _ if text.trim().is_empty() => return Some((Container::Item(before + digits + 2), "")),
        0 => return None,
        // The item starts with code.
        gap if gap > CODE_INDENT => 1,
        gap => gap,
    };
    Some((Container::Item(before + digits + 1 + gap), &text[gap..]))
}

/// Whether `line` ends the paragraph above it.
fn starts_block(line: &str) -> bool {
    opened(line).is_some() || !fence(line).is_empty() || (indent(line) < CODE_INDENT && is_whole_block(line))
}

/// Whether `line` is a line across the page: three or more of one of these marks, also with spaces in between.
fn is_break(line: &str) -> bool {
    let marks = line.bytes().filter(|&c| c != b' ').count();
    marks >= 3 && ['-', '*', '_'].iter().any(|&mark| line.chars().all(|c| c == mark || c == ' '))
}

/// Whether `line` is a heading or a line across the page.
fn is_whole_block(line: &str) -> bool {
    let text = line.trim();
    let after = text.trim_start_matches('#');
    let is_heading = (1..=6).contains(&(text.len() - after.len())) && (after.is_empty() || after.starts_with(' '));
    is_heading || is_break(text)
}

/// The three or more `` ` `` or `~` that `line` starts with, or an empty text.
fn fence(line: &str) -> &str {
    if indent(line) >= CODE_INDENT {
        return "";
    }
    let line = line.trim_start();
    let length = |mark: char| line.len() - line.trim_start_matches(mark).len();
    let length = length('`').max(length('~'));
    // A `` ``` `` with a `` ` `` after it is code in a line.
    if length < 3 || (line.starts_with('`') && line[length..].contains('`')) { "" } else { &line[..length] }
}

#[cfg(test)]
mod tests {
    use super::Blocks;

    /// The numbers of the lines of `page` that are code.
    fn code(page: &str) -> Vec<usize> {
        let mut blocks = Blocks::default();
        page.lines().enumerate().filter_map(|(n, line)| blocks.is_code(line).then_some(n + 1)).collect()
    }

    #[test]
    fn a_fence_in_a_quote_or_an_item_ends_with_it() {
        for (page, lines) in [
            ("```\na\n```\nb", vec![1, 2, 3]),
            ("> ```\n> a\n> ```\n> b", vec![1, 2, 3]),
            ("> ```\n> a\nb", vec![1, 2]),
            ("- ```\n  a\n\n  b\n  ```\n  c", vec![1, 2, 3, 4, 5]),
            ("- ```\n  a\nb", vec![1, 2]),
            ("10. a\n\n    ~~~\n    b\n    ~~~\n    c", vec![3, 4, 5]),
            ("> - ```\n>   a\n>   ```\n>   b", vec![1, 2, 3]),
            ("-\t```\n\ta\n\t```\n\tb", vec![1, 2, 3]),
        ] {
            assert_eq!(code(page), lines, "{page}");
        }
    }

    #[test]
    fn a_line_with_four_spaces_is_code_when_no_paragraph_goes_on() {
        for (page, lines) in [
            ("    a", vec![1]),
            ("a\n\n    b\n\n    c\nd", vec![3, 5]),
            ("# A\n    b", vec![2]),
            ("A\n===\n    b", vec![3]),
            (">     a\n> b", vec![1]),
            ("- a\n\n      b\n\n  c", vec![3]),
            ("-     a\n  b", vec![1]),
            ("A\n-\n    b", vec![3]),
            ("___\n    b", vec![2]),
            ("_ _ _\n    b", vec![2]),
            ("- - -\n    b", vec![2]),
            ("a\n    ---\n    b", vec![]),
            ("_\n    b", vec![]),
            ("__\n    b", vec![]),
            ("===\n    b", vec![]),
            ("a\n*\n    b", vec![]),
            ("a\n    b", vec![]),
            ("- a\n\n    b", vec![]),
            ("- a\n    - b\n\n        c", vec![]),
            ("1. a\nb\n\n    c", vec![]),
            ("> a\n    b", vec![]),
            ("- a\n\nb\n\n    c", vec![5]),
        ] {
            assert_eq!(code(page), lines, "{page}");
        }
    }
}
