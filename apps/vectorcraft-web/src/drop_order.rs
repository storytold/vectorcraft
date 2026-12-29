//! Hands on the files of one drop in the order they were dropped, whichever read ends first.

use std::collections::BTreeMap;

/// The reads of one drop, each with a turn.
#[derive(Debug)]
pub(crate) struct DropOrder<T> {
    /// Turns given out.
    turns: usize,
    /// The first turn not handed on yet.
    next: usize,
    /// Reads that ended before an earlier one did: `None` for a file that couldn't be read.
    waiting: BTreeMap<usize, Option<T>>,
}

impl<T> Default for DropOrder<T> {
    fn default() -> Self {
        Self { turns: 0, next: 0, waiting: BTreeMap::new() }
    }
}

impl<T> DropOrder<T> {
    /// The turn of the next file of the drop, taken before its read starts.
    pub(crate) fn turn(&mut self) -> usize {
        let turn = self.turns;
        self.turns += 1;
        turn
    }

    /// The read of `turn` ended, with `None` when it failed. Returns the files whose turn has come, in drop order:
    /// none while an earlier file is still being read.
    pub(crate) fn finish(&mut self, turn: usize, file: Option<T>) -> Vec<T> {
        self.waiting.insert(turn, file);
        let mut ready = Vec::new();
        while let Some(file) = self.waiting.remove(&self.next) {
            self.next += 1;
            ready.extend(file);
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_keep_the_drop_order_when_a_later_read_ends_first() {
        let mut order = DropOrder::default();
        let (a, b, c) = (order.turn(), order.turn(), order.turn());
        assert_eq!(order.finish(c, Some("c")), Vec::<&str>::new());
        assert_eq!(order.finish(a, Some("a")), ["a"], "the first file waits for no other");
        assert_eq!(order.finish(b, Some("b")), ["b", "c"]);
    }

    #[test]
    fn a_failed_read_holds_up_no_later_file() {
        let mut order = DropOrder::default();
        let (a, b, c) = (order.turn(), order.turn(), order.turn());
        assert_eq!(order.finish(b, None), Vec::<&str>::new());
        assert_eq!(order.finish(c, Some("c")), Vec::<&str>::new());
        assert_eq!(order.finish(a, None), ["c"]);
    }
}
