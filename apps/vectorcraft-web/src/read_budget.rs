//! The bytes the page holds for dropped and pasted files while their reads run, checked on each file's
//! reported size before any of its bytes are read.

use std::cell::Cell;
use std::rc::Rc;

use vectorcraft_ui_egui::i18n;

use crate::host::MAX_OPEN_BYTES;

/// Why a dropped or pasted file was not read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Unread {
    /// The browser reported no usable size for it.
    NoSize,
    /// Its `size` bytes are over [`MAX_OPEN_BYTES`].
    TooLarge { size: f64 },
    /// Its `size` bytes don't fit under [`MAX_OPEN_BYTES`] beside the `held` bytes of reads still running.
    Busy { size: f64, held: usize },
}

/// The status line for `name`, a dropped or pasted file that was not read.
pub(crate) fn unread_text(name: &str, why: Unread) -> String {
    unread_text_with(name, why, |template| i18n::t(template).to_owned())
}

/// Translate the stable template before inserting file data, which may itself contain placeholders.
fn unread_text_with(name: &str, why: Unread, translate: impl FnOnce(&str) -> String) -> String {
    let cap = (MAX_OPEN_BYTES >> 20).to_string();
    match why {
        Unread::NoSize => i18n::fmt(&translate("Couldn't read {name}: the browser didn't report its size"), &[("name", name)]),
        Unread::TooLarge { size } => i18n::fmt(
            &translate("Couldn't read {name}: its {size} bytes are over the {cap} MiB a dropped or pasted file can have"),
            &[("name", name), ("size", &size.to_string()), ("cap", &cap)],
        ),
        Unread::Busy { size, held } => i18n::fmt(
            &translate("Couldn't read {name}: its {size} bytes don't fit beside the {held} bytes of files still being read ({cap} MiB at once)"),
            &[("name", name), ("size", &size.to_string()), ("held", &held.to_string()), ("cap", &cap)],
        ),
    }
}

/// Rejections waiting for a visible frame, kept together instead of replacing the status per file.
#[derive(Default)]
pub(crate) struct UnreadFiles(Vec<String>);

impl UnreadFiles {
    pub(crate) fn push(&mut self, name: &str, why: Unread) {
        self.0.push(unread_text(name, why));
    }

    pub(crate) fn append(&mut self, mut batch: Self) {
        self.0.append(&mut batch.0);
    }

    /// Consume all pending rejections as one status, leaving a successful batch's status alone.
    pub(crate) fn take_text(&mut self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.0).join("; "))
    }
}

/// The bytes held by reads of dropped and pasted files still running, shared by every such read of the page. A dropped
/// file that is read but waits for an earlier one of its drop (`drop_order`) still counts.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadBudget(Rc<Cell<usize>>);

/// Bytes a read holds until it is dropped.
#[derive(Debug)]
pub(crate) struct Held {
    budget: ReadBudget,
    bytes: usize,
}

impl Drop for Held {
    fn drop(&mut self) {
        let left = self.budget.0.get().saturating_sub(self.bytes);
        self.budget.0.set(left);
    }
}

impl ReadBudget {
    /// The bytes held by reads still running.
    pub(crate) fn held(&self) -> usize {
        self.0.get()
    }

    /// Holds `size` bytes, a file's size as the browser reports it, for its read. Refuses a size that is not a finite
    /// non-negative number, one over [`MAX_OPEN_BYTES`], and one that does not fit under it beside the bytes of reads
    /// still running.
    pub(crate) fn reserve(&self, size: f64) -> Result<Held, Unread> {
        if !size.is_finite() || size < 0.0 {
            return Err(Unread::NoSize);
        }
        if size > MAX_OPEN_BYTES as f64 {
            return Err(Unread::TooLarge { size });
        }
        let held = self.held();
        // Round up fractional reports so their reservation never understates the size.
        // At most MAX_OPEN_BYTES here, so the rounded conversion is exact.
        let bytes = size.ceil() as usize;
        if held.saturating_add(bytes) > MAX_OPEN_BYTES {
            return Err(Unread::Busy { size, held });
        }
        self.0.set(held + bytes);
        Ok(Held { budget: self.clone(), bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: f64 = MAX_OPEN_BYTES as f64;

    #[test]
    fn a_file_over_the_cap_is_refused_on_its_size() {
        let budget = ReadBudget::default();
        assert_eq!(budget.reserve(CAP + 1.0).err(), Some(Unread::TooLarge { size: CAP + 1.0 }));
        assert_eq!(budget.held(), 0);
        let whole = budget.reserve(CAP);
        assert!(whole.is_ok(), "a file of exactly the cap is read");
        assert_eq!(budget.held(), MAX_OPEN_BYTES);
    }

    #[test]
    fn reads_still_running_share_the_cap() {
        let budget = ReadBudget::default();
        let first = budget.reserve(CAP * 0.75);
        assert!(first.is_ok());
        let second = budget.reserve(CAP * 0.5);
        assert_eq!(second.err(), Some(Unread::Busy { size: CAP * 0.5, held: MAX_OPEN_BYTES / 4 * 3 }));
        drop(first);
        assert_eq!(budget.held(), 0, "a finished read gives its bytes back");
        let after = budget.reserve(CAP * 0.5);
        assert!(after.is_ok());
        assert_eq!(budget.held(), MAX_OPEN_BYTES / 2);
    }

    #[test]
    fn a_size_the_browser_cannot_state_is_not_read() {
        let budget = ReadBudget::default();
        for size in [f64::NAN, -1.0, f64::INFINITY] {
            assert_eq!(budget.reserve(size).err(), Some(Unread::NoSize), "{size}");
        }
        assert_eq!(budget.held(), 0);
    }

    #[test]
    fn a_file_not_read_is_named_with_the_reason() {
        let too_large = unread_text("big.pdf", Unread::TooLarge { size: 987_654_321.0 });
        assert!(too_large.starts_with("Couldn't read big.pdf: ") && too_large.contains("987654321"), "{too_large}");
        assert!(too_large.contains(&format!("{} MiB", MAX_OPEN_BYTES >> 20)), "{too_large}");
        let busy = unread_text("b.png", Unread::Busy { size: 40.0, held: 1234 });
        assert!(busy.contains("40 bytes") && busy.contains("1234 bytes"), "{busy}");
        assert!(unread_text("c.png", Unread::NoSize).contains("size"));
    }

    #[test]
    fn rejection_templates_are_translated_before_file_data_is_inserted() {
        let cases = [
            (Unread::NoSize, "Couldn't read {name}: the browser didn't report its size", "Sin tamaño: {name}", "Sin tamaño: {size}.png".to_owned()),
            (
                Unread::TooLarge { size: CAP + 1.0 },
                "Couldn't read {name}: its {size} bytes are over the {cap} MiB a dropped or pasted file can have",
                "Límite {cap} MiB: {size} bytes, {name}",
                format!("Límite {} MiB: {} bytes, {{size}}.png", MAX_OPEN_BYTES >> 20, CAP + 1.0),
            ),
            (
                Unread::Busy { size: 40.0, held: 1234 },
                "Couldn't read {name}: its {size} bytes don't fit beside the {held} bytes of files still being read ({cap} MiB at once)",
                "En uso {held} bytes: {name}, {size} bytes, límite {cap} MiB",
                format!("En uso 1234 bytes: {{size}}.png, 40 bytes, límite {} MiB", MAX_OPEN_BYTES >> 20),
            ),
        ];
        for (why, english, translated, expected) in cases {
            let shown = unread_text_with("{size}.png", why, |key| {
                assert_eq!(key, english, "the lookup must use a stable template without file data");
                translated.to_owned()
            });
            assert_eq!(shown, expected, "translated placeholders can be reordered without rewriting the filename");
            let fallback = unread_text_with("{size}.png", why, str::to_owned);
            assert_eq!(fallback, unread_text("{size}.png", why), "missing translations retain the English message");
            assert!(fallback.contains("{size}.png"), "filename placeholders stay literal");
        }
    }

    #[test]
    fn unread_files_keep_every_filename_and_reason() {
        let mut unread = UnreadFiles::default();
        unread.push("a.png", Unread::TooLarge { size: CAP + 1.0 });
        unread.push("b.png", Unread::TooLarge { size: CAP + 2.0 });
        let mut next = UnreadFiles::default();
        next.push("c.png", Unread::Busy { size: 40.0, held: 1234 });
        next.push("d.png", Unread::NoSize);
        unread.append(next);
        let text = unread.take_text().expect("rejections produce a status");
        for name in ["a.png", "b.png", "c.png", "d.png"] {
            assert!(text.contains(name), "missing {name}: {text}");
        }
        assert!(text.contains(&(CAP + 1.0).to_string()), "{text}");
        assert!(text.contains(&(CAP + 2.0).to_string()), "{text}");
        assert!(text.contains("40 bytes") && text.contains("1234 bytes"), "{text}");
        assert!(text.contains("didn't report its size"), "{text}");
        assert_eq!(unread.take_text(), None, "delivered rejections are not repeated");
    }

    #[test]
    fn unread_files_leave_a_successful_batch_status_alone() {
        let mut unread = UnreadFiles::default();
        assert_eq!(unread.take_text(), None);
        unread.push("bad.png", Unread::NoSize);
        let first = unread.take_text().expect("one rejected file produces a status");
        assert!(first.contains("bad.png"), "{first}");
        assert_eq!(unread.take_text(), None, "the next successful batch has no rejection status");
        unread.push("later.png", Unread::NoSize);
        let later = unread.take_text().expect("a later failure still produces a status");
        assert!(later.contains("later.png"), "{later}");
        assert!(!later.contains("bad.png"), "{later}");
    }

    #[test]
    fn a_failed_read_releases_only_its_own_reservation() {
        let budget = ReadBudget::default();
        let other = budget.reserve(CAP / 2.0).expect("a concurrent read fits");
        let read = || -> Result<(), &str> {
            let _held = budget.reserve(CAP / 2.0).expect("the remaining capacity fits");
            Err("read failed")
        };
        assert_eq!(read(), Err("read failed"));
        assert_eq!(budget.held(), MAX_OPEN_BYTES / 2, "only the concurrent read still holds bytes");
        let retry = budget.reserve(CAP / 2.0).expect("a failed read gives its capacity back");
        drop(other);
        assert_eq!(budget.held(), MAX_OPEN_BYTES / 2, "the retry keeps its own bytes");
        drop(retry);
        assert_eq!(budget.held(), 0);
    }
}
