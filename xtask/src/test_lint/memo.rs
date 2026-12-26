//! What was read out of the last few texts, for rules that ask about one text many times.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// How many values one [`Recent`] keeps.
pub(super) const KEPT: usize = 8;

/// The last few values used, the latest first.
pub(super) struct Recent<T>(RefCell<VecDeque<Rc<T>>>);

impl<T> Recent<T> {
    pub(super) const fn new() -> Self {
        Self(RefCell::new(VecDeque::new()))
    }

    /// The kept value that `is_wanted` accepts, or the one `make` returns, which is kept from then
    /// on. `is_wanted` compares the whole text a value was read from.
    pub(super) fn get(&self, is_wanted: impl Fn(&T) -> bool, make: impl FnOnce() -> T) -> Rc<T> {
        let mut recent = self.0.borrow_mut();
        let value = match recent.iter().position(|known| is_wanted(known)).and_then(|at| recent.remove(at)) {
            Some(known) => known,
            None => Rc::new(make()),
        };
        recent.truncate(KEPT - 1);
        recent.push_front(Rc::clone(&value));
        value
    }
}
