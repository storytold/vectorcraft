//! What the baking of an operation counts on a thread, carried to another thread that does part of the
//! operation's work ([`vectorcraft_doc::depth::with_deep_stack`]): the counts that an export compares
//! before and after it bakes, and the scopes that say which of the art is being baked.

use crate::{bake, geometry, live, reshape};

/// The counts and scopes of this thread that [`carried`] reads and [`Carried::set`] puts on another one.
#[derive(Clone)]
pub struct Carried {
    left_out: bake::LeftOutCounts,
    incomplete: geometry::IncompleteCounts,
    unbaked: u64,
    inlines: reshape::InlineCounts,
}

/// The counts and scopes of this thread.
pub fn carried() -> Carried {
    Carried {
        left_out: bake::left_out_counts(),
        incomplete: geometry::incomplete_counts(),
        unbaked: live::files_shown_unbaked(),
        inlines: reshape::inline_counts(),
    }
}

impl Carried {
    /// Puts these counts and scopes on the calling thread.
    pub fn set(&self) {
        bake::set_left_out_counts(&self.left_out);
        geometry::set_incomplete_counts(self.incomplete);
        live::set_files_shown_unbaked(self.unbaked);
        reshape::set_inline_counts(self.inlines);
    }
}
