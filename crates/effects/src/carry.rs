//! What the baking of an operation counts on a thread, carried to another thread that does part of the
//! operation's work ([`vectorcraft_doc::depth::with_deep_stack`]): the counts that an export compares
//! before and after it bakes, the scopes that say which of the art is being baked, what is told of each
//! image that is recolored, and the allowances of the objects and of the image work that are left.

use crate::{adjust, bake, geometry, live, render_allowance, reshape};

/// The counts and scopes of this thread that [`carried`] reads and [`Carried::set`] puts on another one.
#[derive(Clone)]
pub struct Carried {
    left_out: bake::LeftOutCounts,
    incomplete: geometry::IncompleteCounts,
    unbaked: u64,
    inlines: reshape::InlineCounts,
    scopes: bake::Scopes,
    objects: bake::Allowances,
    recolored: Option<adjust::RecoloredImage>,
    allowance: Option<render_allowance::Allowance>,
}

/// The counts and scopes of this thread.
pub fn carried() -> Carried {
    Carried {
        left_out: bake::left_out_counts(),
        incomplete: geometry::incomplete_counts(),
        unbaked: live::files_shown_unbaked(),
        inlines: reshape::inline_counts(),
        scopes: bake::scopes(),
        objects: bake::allowances(),
        recolored: adjust::recolored_images(),
        allowance: render_allowance::current(),
    }
}

impl Carried {
    /// Puts these counts and scopes on the calling thread.
    pub fn set(&self) {
        bake::set_left_out_counts(&self.left_out);
        geometry::set_incomplete_counts(self.incomplete);
        live::set_files_shown_unbaked(self.unbaked);
        reshape::set_inline_counts(self.inlines);
        bake::set_scopes(self.scopes);
        bake::set_allowances(self.objects);
        adjust::set_recolored_images(self.recolored);
        render_allowance::set_current(self.allowance);
    }
}

#[cfg(test)]
mod tests {
    /// A scope that a caller sets for the baking of a separation is in effect on the thread that does the
    /// baking for it, so the blends between spot colors stay live there too.
    #[test]
    fn keeping_spot_blends_is_in_effect_on_the_thread_the_work_moves_to() {
        let carried = crate::bake::keeping_spot_blends(super::carried);
        let kept = std::thread::spawn(move || {
            carried.set();
            crate::bake::keeps_spot_blends_in_scope()
        })
        .join()
        .unwrap();
        assert!(kept);
    }

    /// The objects that the distorted Repeaters of an operation may still generate limit the thread that does
    /// the work too. Outside a bake, nothing is limited there.
    #[test]
    fn the_allowance_of_repeaters_is_in_effect_on_the_thread_the_work_moves_to() {
        let there = |carried: super::Carried| {
            let work = move || {
                carried.set();
                crate::bake::allowances()
            };
            std::thread::spawn(work).join().unwrap()
        };
        let outside = crate::bake::allowances();
        for limit in [0, 7] {
            let (carried, here) = crate::with_repeater_allowance(limit, || (super::carried(), crate::bake::allowances()));
            assert_ne!(here, outside, "limit {limit}");
            assert_eq!(there(carried), here, "limit {limit}");
        }
        assert_eq!(there(super::carried()), outside);
    }

    /// The images that the work recolors on the other thread are told of there, as they are on this one.
    #[test]
    fn recolored_images_are_told_of_on_the_thread_the_work_moves_to() {
        let told = |carried: super::Carried| {
            let there = move || {
                carried.set();
                crate::adjust::recolored_images().is_some()
            };
            std::thread::spawn(there).join().unwrap()
        };
        assert!(told(crate::with_recolored_images(|_, _| (), super::carried)));
        assert!(!told(super::carried()));
    }
}
