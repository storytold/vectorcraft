//! The bytes the page holds for dropped and pasted files while their reads run, checked on each file's
//! reported size before any of its bytes are read.

use std::cell::Cell;
use std::rc::Rc;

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
    let cap = MAX_OPEN_BYTES >> 20;
    match why {
        Unread::NoSize => format!("Couldn't read {name}: the browser didn't report its size"),
        Unread::TooLarge { size } => format!("Couldn't read {name}: its {size} bytes are over the {cap} MiB a dropped or pasted file can have"),
        Unread::Busy { size, held } => {
            format!("Couldn't read {name}: its {size} bytes don't fit beside the {held} bytes of files still being read ({cap} MiB at once)")
        }
    }
}

/// The bytes held by reads of dropped and pasted files still running, shared by every such read of the page.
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
        // At most MAX_OPEN_BYTES here, so the conversion is exact.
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
}
