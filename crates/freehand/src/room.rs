//! Asks for memory while a drawing is read, so that a large one stops with an error before the
//! memory is full.

use crate::{Error, Limits};

/// The least that is asked for at once, so that a large drawing asks once for many small objects.
const STEP: u64 = 256 << 20;

/// How many objects are charged between two questions for nothing, which let the app end the read.
const CALLS: u32 = 1024;

/// The memory that one step of the read may still take before it asks for more
/// ([`Limits::more_memory`]). Once the answer is no, every later charge is refused as well.
#[derive(Debug, Clone)]
pub struct Room {
    more_memory: fn(u64) -> bool,
    left: u64,
    calls: u32,
    refused: bool,
}

impl Room {
    /// Room for [`Limits::unasked`] bytes.
    pub fn new(limits: &Limits) -> Self {
        Self { more_memory: limits.more_memory, left: limits.unasked, calls: 0, refused: false }
    }

    /// Charges `bytes` that are about to be allocated.
    pub fn take(&mut self, bytes: u64) -> Result<(), Error> {
        self.charge(bytes, bytes)
    }

    /// Charges the `more` bytes by which a buffer of `held` bytes is about to grow. It can move, and then
    /// both sizes are in memory for a moment.
    pub(crate) fn grow(&mut self, held: usize, more: usize) -> Result<(), Error> {
        self.charge(more as u64, (held as u64).saturating_add(more as u64))
    }

    /// [`Self::take`] for `count` values of type `T`.
    pub(crate) fn take_all<T>(&mut self, count: usize) -> Result<(), Error> {
        self.take((count as u64).saturating_mul(size_of::<T>() as u64))
    }

    /// Takes back the charge of `bytes` that were freed.
    pub(crate) fn give(&mut self, bytes: u64) {
        self.left = self.left.saturating_add(bytes);
    }

    /// Whether every charge so far was allowed.
    pub fn check(&self) -> Result<(), Error> {
        if self.refused { Err(crate::no_memory()) } else { Ok(()) }
    }

    /// Takes `bytes` from what is left, after asking for at least `needed` when that is too little.
    fn charge(&mut self, bytes: u64, needed: u64) -> Result<(), Error> {
        self.check()?;
        self.calls = (self.calls + 1) % CALLS;
        if self.calls == 0 {
            self.refused = !(self.more_memory)(0);
        }
        if needed > self.left {
            self.refused = self.refused || !(self.more_memory)(needed.max(STEP));
        }
        if bytes > self.left {
            self.left = self.left.saturating_add(bytes.max(STEP));
        }
        self.left = self.left.saturating_sub(bytes);
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static ASKED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }

    /// Notes what is asked for, and has 1 GiB.
    fn one_gib(bytes: u64) -> bool {
        ASKED.with_borrow_mut(|asked| asked.push(bytes));
        bytes <= 1 << 30
    }

    #[test]
    fn memory_is_asked_for_in_steps_after_the_first_bytes() {
        let mut room = Room::new(&Limits { unasked: 100, more_memory: one_gib, ..Limits::default() });
        assert_eq!(room.take(100), Ok(()));
        assert!(ASKED.take().is_empty(), "the first bytes are not asked for");
        assert_eq!((room.take(1), room.take(STEP - 1)), (Ok(()), Ok(())));
        assert_eq!(ASKED.take(), [STEP], "one step holds both");
        assert_eq!(room.take(STEP + 1), Ok(()));
        assert_eq!(ASKED.take(), [STEP + 1], "more than a step is asked for whole");
        assert_eq!(room.grow(600 << 20, 300 << 20), Ok(()));
        assert_eq!(ASKED.take(), [900 << 20], "a buffer that grows can move");
        assert_eq!(room.take(2 << 30), Err(crate::no_memory()));
        assert_eq!((room.take(0), room.check()), (Err(crate::no_memory()), Err(crate::no_memory())), "a refusal stays");
        assert_eq!(ASKED.take(), [2 << 30]);

        let mut room = Room::new(&Limits { unasked: 800 << 20, more_memory: one_gib, ..Limits::default() });
        assert_eq!(room.grow(500 << 20, 100 << 20), Ok(()));
        assert!(ASKED.take().is_empty());
        assert_eq!(room.grow(600 << 20, 300 << 20), Ok(()));
        assert_eq!(ASKED.take(), [900 << 20], "the peak can exceed the remaining credit");
        assert_eq!(room.take(400 << 20), Ok(()));
        assert!(ASKED.take().is_empty(), "only net growth spends credit");
        assert_eq!(room.take(1), Ok(()));
        assert_eq!(ASKED.take(), [STEP]);
    }

    #[test]
    fn memory_that_was_freed_is_not_asked_for_again() {
        let mut room = Room::new(&Limits { unasked: 100, more_memory: |_| false, ..Limits::default() });
        assert_eq!(room.take(80), Ok(()));
        room.give(80);
        assert_eq!((room.take(100), room.take(1)), (Ok(()), Err(crate::no_memory())));
    }

    #[test]
    fn a_read_can_be_ended_while_it_takes_little_memory() {
        let mut room = Room::new(&Limits { more_memory: |_| false, ..Limits::default() });
        let taken = (0..CALLS * 2).take_while(|_| room.take(1).is_ok()).count();
        assert_eq!(taken, CALLS as usize - 1);
    }
}
