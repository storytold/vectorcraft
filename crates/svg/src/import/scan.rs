//! Searches of an SVG's text, their bytes counted in tests. A scan that searches the rest of a text
//! once for each thing it finds there is only linear when each search ends near where it starts, or
//! when the scan goes on from where it ends.

#[cfg(test)]
thread_local! {
    /// The bytes the counted searches read on this thread.
    static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts `bytes` as read by a search.
pub(super) fn count(bytes: usize) {
    #[cfg(test)]
    READ.set(READ.get().saturating_add(bytes));
    #[cfg(not(test))]
    let _ = bytes;
}

/// Where the first of the characters `any` is in `text`.
pub(super) fn find_any(text: &str, any: &[char]) -> Option<usize> {
    let found = text.find(any);
    count(found.map_or(text.len(), |at| at + 1));
    found
}

/// The bytes the counted searches of `scan` read on this thread.
#[cfg(test)]
pub(super) fn bytes_read(scan: impl FnOnce()) -> usize {
    READ.set(0);
    scan();
    READ.get()
}
