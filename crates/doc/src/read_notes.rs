//! The warnings about a file's contents that reading it changed, as whole sentences. Each one is
//! written from a template. The interface shows a warning translated when its catalog has a row for
//! the template, else in English.

use crate::{BeyondCanvas, depth, lost::Lost};

/// A warning with a count: its English forms for one and for any other number. Both hold `{n}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CountedNote {
    /// The form for a count of 1.
    pub one: &'static str,
    /// The form for a count of 2 or more. A count of 0 gives no warning.
    pub other: &'static str,
}

impl CountedNote {
    /// The warning for `n`, or `None` when `n` is 0.
    pub fn fill(self, n: usize) -> Option<String> {
        let form = match n {
            0 => return None,
            1 => self.one,
            _ => self.other,
        };
        Some(form.replace("{n}", &n.to_string()))
    }

    /// Both forms as the source of a translation row with a count: `one|other`.
    pub fn template(self) -> String {
        format!("{}|{}", self.one, self.other)
    }
}

/// The templates of every warning of [`BeyondCanvas::notes`], [`Lost::notes`],
/// [`depth::merged_note`] and [`depth::symbols_note`]. One with a count is `one|other`.
pub fn templates() -> Vec<String> {
    let mut all = BeyondCanvas::templates();
    all.extend(Lost::templates());
    all.extend([depth::MERGED_NOTE, depth::SYMBOLS_NOTE].map(String::from));
    all
}
