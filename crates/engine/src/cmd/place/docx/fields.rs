//! The complex fields of a Word document (`w:fldChar`, ECMA-376 Part 1 §17.16.18): which of its text is
//! a field's codes, and is not placed.
//!
//! - A field's codes go from its `begin` to its `separate`, or to its `end` when it has no result. Fields
//!   nest in each other.
//! - A field that no `end` closes before its story ends is no field: §17.16.18 reads the story as if the
//!   field's characters did not exist, without the codes in `w:instrText`, which is never placed. A story is
//!   the main text, a text box, a note, a header or a footer.
//! - The field characters of a table cell that is left out ([`super::merged`]) count for the fields around
//!   it: a field can go from its codes to its result there, or end there. A field that begins in such a cell
//!   hides no text after it. Its other characters after the cell are still its own, unless a field that
//!   begins in no such cell would then have no end in the story. These are VectorCraft's own rules.
//! - Field characters in deleted text (`w:del`, `w:moveFrom`) and in what is nested too deep to be read do
//!   not count.
//!
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.fieldchar>

use super::merged::{Content, word_rows};
use super::{El, MAX_DEPTH, Reader, attr, child, items, local};

/// What a story has, as its fields see it.
enum Step<'a> {
    /// A field character.
    Char(&'a El),
    /// The start and the end of a row or a cell that is left out.
    Out,
    In,
}

/// Adds the field characters that [`Reader::block`] comes to in `n`, and those of the cells it leaves out.
fn blocks<'a>(n: &'a El, depth: usize, steps: &mut Vec<Step<'a>>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in n.elements() {
        match local(c) {
            Some("p") => inline(c, depth + 1, steps),
            Some("tbl") => {
                for content in word_rows(c, depth).into_iter().flatten() {
                    match content {
                        Content::Placed(cell) => blocks(cell, depth + 1, steps),
                        Content::Covered(n) | Content::LeftOut(n) => {
                            steps.push(Step::Out);
                            left_out(n, depth, steps);
                            steps.push(Step::In);
                        }
                    }
                }
            }
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    blocks(content, depth + 1, steps);
                }
            }
            Some("customXml" | "ins" | "moveTo") => blocks(c, depth + 1, steps),
            _ => {}
        }
    }
}

/// Adds the field characters of the row or the cell `n` of a table at `depth`, which is left out.
fn left_out<'a>(n: &'a El, depth: usize, steps: &mut Vec<Step<'a>>) {
    match local(n) {
        Some("tr") => {
            for cell in items(n, "tc", depth) {
                blocks(cell, depth + 1, steps);
            }
        }
        Some("tc") => blocks(n, depth + 1, steps),
        // DrawingML has no field characters.
        _ => {}
    }
}

/// Adds the field characters that [`Reader::inline`] comes to in `n`.
fn inline<'a>(n: &'a El, depth: usize, steps: &mut Vec<Step<'a>>) {
    if depth > MAX_DEPTH {
        return;
    }
    for c in n.elements() {
        match local(c) {
            Some("r") => steps.extend(c.elements().filter(|n| local(n) == Some("fldChar")).map(Step::Char)),
            Some("hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" | "dir" | "bdo") => inline(c, depth + 1, steps),
            Some("sdt") => {
                if let Some(content) = child(c, "sdtContent") {
                    inline(content, depth + 1, steps);
                }
            }
            _ => {}
        }
    }
}

/// The `begin` characters of the fields that `steps` don't end, each with whether it is left out. `forget`:
/// a field that begins in what is left out and doesn't end there is forgotten after it.
fn open_fields<'a>(steps: &[Step<'a>], forget: bool) -> Vec<(&'a El, bool)> {
    let mut open: Vec<(&'a El, bool)> = vec![];
    // How many rows and cells left out are around the step, and how many of the fields open before them
    // still are.
    let (mut out, mut before) = (0_usize, 0);
    for step in steps {
        match step {
            Step::Out => {
                if out == 0 {
                    before = open.len();
                }
                out += 1;
            }
            Step::In => {
                out = out.saturating_sub(1);
                if out == 0 && forget {
                    open.truncate(before);
                }
            }
            Step::Char(c) => match attr(c, "fldCharType") {
                Some("begin") => open.push((*c, out > 0)),
                Some("end") => {
                    open.pop();
                    before = before.min(open.len());
                }
                _ => {}
            },
        }
    }
    open
}

impl<'a> Reader<'a> {
    /// Reads the paragraphs and tables of the story `n`.
    pub(super) fn read_story(&mut self, n: &'a El) {
        let mut steps = vec![];
        blocks(n, 0, &mut steps);
        let mut open = open_fields(&steps, false);
        // A field that is not left out is short of an end, which one that is left out may have taken.
        self.forget_left_out = open.iter().any(|(_, left_out)| !left_out);
        if self.forget_left_out {
            open = open_fields(&steps, true);
        }
        self.unended = open.into_iter().rev().map(|(begin, _)| begin).collect();
        self.block(n, 0);
    }

    /// The field character `c`.
    pub(super) fn field_char(&mut self, c: &El) {
        match attr(c, "fldCharType") {
            Some("begin") => {
                // The fields without an end are met in the order of the text.
                if self.unended.pop_if(|begin| std::ptr::eq(*begin, c)).is_some() {
                    return;
                }
                if self.fields.len() < MAX_DEPTH {
                    self.fields.push(true);
                } else {
                    self.field_overflow += 1;
                }
            }
            Some("separate") if self.field_overflow == 0 => {
                if let Some(instructions) = self.fields.last_mut() {
                    *instructions = false;
                }
            }
            Some("end") if self.field_overflow > 0 => self.field_overflow -= 1,
            Some("end") => {
                self.fields.pop();
            }
            _ => {}
        }
    }

    /// The field characters of the row or the cell `n` of a table at `depth`, which is left out.
    pub(super) fn left_out(&mut self, n: &El, depth: usize) {
        let mut steps = vec![];
        left_out(n, depth, &mut steps);
        // How many of the fields open before it still are.
        let (mut before, mut overflow) = (self.fields.len(), self.field_overflow);
        for step in steps {
            if let Step::Char(c) = step {
                self.field_char(c);
                before = before.min(self.fields.len());
                overflow = overflow.min(self.field_overflow);
            }
        }
        if self.forget_left_out {
            self.fields.truncate(before);
        }
        for instructions in self.fields.iter_mut().skip(before) {
            *instructions = false;
        }
        self.field_overflow = overflow;
    }
}
