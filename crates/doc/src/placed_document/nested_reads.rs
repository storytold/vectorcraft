//! The placed documents being read inside one another. Files can place one another, so what reads them stops
//! at a document that is being read already, or after [`MAX_NESTED_READS`] of them.
//!
//! The work that a read starts can move to another thread ([`crate::depth::with_deep_stack`]), where the
//! documents being read here still count ([`super::ReadScopes`]).

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::rc::Rc;

/// The most placed documents read inside one another: while their links are resolved ([`Resolving`]), and
/// while they are read to be drawn ([`Drawing`]).
pub const MAX_NESTED_READS: usize = 8;

thread_local! {
    /// The hashes of the documents whose links are being resolved, outermost first.
    static RESOLVING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// How many placed documents are being read to be drawn.
    static DRAWING: Cell<usize> = const { Cell::new(0) };
}

/// A document whose links are being resolved, as long as this lives.
#[must_use]
pub struct Resolving {
    hash: String,
    /// It counts on the thread that made it.
    _thread: PhantomData<Rc<()>>,
}

impl Resolving {
    /// `None` when the links of the document whose bytes have the hash `hash` are being resolved already, or
    /// those of [`MAX_NESTED_READS`] documents are.
    pub fn enter(hash: String) -> Option<Self> {
        let enters = RESOLVING.with_borrow_mut(|r| {
            let enters = r.len() < MAX_NESTED_READS && !r.contains(&hash);
            if enters {
                r.push(hash.clone());
            }
            enters
        });
        enters.then(|| Self { hash, _thread: PhantomData })
    }

    /// Whether the links of a document are being resolved.
    pub fn is_under_way() -> bool {
        RESOLVING.with_borrow(|r| !r.is_empty())
    }
}

impl Drop for Resolving {
    fn drop(&mut self) {
        RESOLVING.with_borrow_mut(|r| r.retain(|hash| *hash != self.hash));
    }
}

/// A placed document being read to be drawn, as long as this lives.
#[must_use]
pub struct Drawing(PhantomData<Rc<()>>);

impl Drawing {
    /// `None` when [`MAX_NESTED_READS`] documents are being read to be drawn.
    pub fn enter() -> Option<Self> {
        let inside = DRAWING.get();
        (inside < MAX_NESTED_READS).then(|| DRAWING.set(inside + 1)).map(|()| Self(PhantomData))
    }

    /// Whether a document is being read to be drawn.
    pub fn is_under_way() -> bool {
        DRAWING.get() > 0
    }
}

impl Drop for Drawing {
    fn drop(&mut self) {
        DRAWING.set(DRAWING.get().saturating_sub(1));
    }
}

/// The documents being read on a thread.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(super) struct NestedReads {
    resolving: Vec<String>,
    drawing: usize,
}

/// The documents being read on this thread.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn nested_reads() -> NestedReads {
    NestedReads { resolving: RESOLVING.with_borrow(Clone::clone), drawing: DRAWING.get() }
}

/// Counts the documents of `reads` as being read on this thread.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn set_nested_reads(reads: &NestedReads) {
    RESOLVING.with_borrow_mut(|r| r.clone_from(&reads.resolving));
    DRAWING.set(reads.drawing);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::with_deep_stack;

    /// Whether the document with the hash `hash` can be entered now. It is left again.
    fn enters(hash: &str) -> bool {
        Resolving::enter(hash.into()).is_some()
    }

    #[test]
    fn a_document_being_read_is_not_read_again_on_the_thread_its_work_moves_to() {
        let _outer = Resolving::enter("outer".into()).unwrap();
        assert_eq!(with_deep_stack(|| (Resolving::is_under_way(), enters("outer"), enters("other"))), (true, false, true));
        assert_eq!((enters("outer"), enters("other")), (false, true), "what the work entered has left");
    }

    #[test]
    fn a_document_is_left_when_its_own_guard_is_dropped() {
        let first = Resolving::enter("first".into()).unwrap();
        let second = Resolving::enter("second".into()).unwrap();
        drop(first);
        assert_eq!((enters("first"), enters("second")), (true, false));
        drop(second);
        assert!(!Resolving::is_under_way());
    }

    #[test]
    fn documents_read_inside_one_another_are_counted_across_threads() {
        /// Reads documents inside one another, each on a thread of its own, and tells how many were read.
        fn read(depth: usize) -> usize {
            assert!(depth <= MAX_NESTED_READS, "read without end");
            let Some(_drawing) = Drawing::enter() else { return depth };
            with_deep_stack(|| read(depth + 1))
        }
        assert_eq!(read(0), MAX_NESTED_READS);
        assert_eq!(read(0), MAX_NESTED_READS, "the count is back where it was");
    }
}
