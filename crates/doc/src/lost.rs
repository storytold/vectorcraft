//! What the objects of a file lost while they were read. An object whose saved settings can't be used
//! opens without them, and the reader of the file warns about it ([`Lost::notes`]).

use std::cell::Cell;

use crate::read_notes::CountedNote;

/// The templates of [`Lost::notes`], which [`is_note`] tells by their starts and ends.
const MOCKUPS: CountedNote = CountedNote {
    one: "the settings of {n} Mockup can't be used; its photo and artwork open as a plain group",
    other: "the settings of {n} Mockups can't be used; their photos and artwork open as plain groups",
};
const DISTORTIONS: CountedNote = CountedNote {
    one: "the distortion of {n} image can't be used; the image opens without it",
    other: "the distortion of {n} images can't be used; the images open without it",
};
const BLENDS: CountedNote = CountedNote {
    one: "some matched points of {n} blend can't be used; they are matched automatically",
    other: "some matched points of {n} blends can't be used; they are matched automatically",
};

std::thread_local! {
    /// What the objects read on this thread lost since [`counting`] began. `None` outside it.
    static LOST: Cell<Option<Lost>> = const { Cell::new(None) };
}

/// How many objects of a file opened without settings that could not be used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lost {
    /// Mockups whose surface could not be used, left as plain groups.
    pub mockups: usize,
    /// Images whose distortion could not be used, placed by their transform.
    pub distortions: usize,
    /// Blends with matched points that could not be used, which are worked out again.
    pub blends: usize,
}

impl Lost {
    /// The warnings for the file, one for each kind of setting lost.
    pub fn notes(self) -> Vec<String> {
        let Self { mockups, distortions, blends } = self;
        [MOCKUPS.fill(mockups), DISTORTIONS.fill(distortions), BLENDS.fill(blends)].into_iter().flatten().collect()
    }

    /// The templates of [`Self::notes`] (see [`crate::read_notes::templates`]).
    pub(crate) fn templates() -> Vec<String> {
        [MOCKUPS, DISTORTIONS, BLENDS].map(CountedNote::template).into()
    }
}

/// What two reads of one file lost together.
impl std::ops::Add for Lost {
    type Output = Lost;

    fn add(self, other: Lost) -> Lost {
        let Self { mockups, distortions, blends } = other;
        Lost { mockups: self.mockups + mockups, distortions: self.distortions + distortions, blends: self.blends + blends }
    }
}

/// Whether `note` is one of [`Lost::notes`].
pub fn is_note(note: &str) -> bool {
    let kinds = [
        ("the settings of ", " open as a plain group"),
        ("the settings of ", " open as plain groups"),
        ("the distortion of ", " without it"),
        ("some matched points of ", "; they are matched automatically"),
    ];
    note.contains(" can't be used; ") && kinds.iter().any(|(start, end)| note.starts_with(start) && note.ends_with(end))
}

/// Run `read`, which reads objects with serde, and count what they lose.
pub fn counting<T>(read: impl FnOnce() -> T) -> (T, Lost) {
    struct Restore(Option<Lost>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LOST.set(self.0);
        }
    }
    let _restore = Restore(LOST.replace(Some(Lost::default())));
    let out = read();
    (out, LOST.get().unwrap_or_default())
}

/// Run `read`, which reads an object with serde. What a read that fails lost is not counted, since nothing
/// of the object opens.
pub fn counting_if_read<T, E>(read: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = LOST.get();
    let out = read();
    if out.is_err() {
        LOST.set(before);
    }
    out
}

/// What [`counting`] has counted on this thread, `None` outside it ([`crate::depth::with_deep_stack`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn counted() -> Option<Lost> {
    LOST.get()
}

/// Sets what [`counted`] gives on this thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_counted(lost: Option<Lost>) {
    LOST.set(lost);
}

/// Count a setting that an object being read loses: `add` adds it. Nothing outside [`counting`].
pub(crate) fn count(add: impl FnOnce(&mut Lost)) {
    if let Some(mut lost) = LOST.get() {
        add(&mut lost);
        LOST.set(Some(lost));
    }
}

#[cfg(test)]
mod tests {
    use super::{Lost, count, counting, counting_if_read, is_note};

    #[test]
    fn the_losses_of_two_reads_add_up_by_kind() {
        let sum = Lost { mockups: 1, distortions: 2, blends: 3 } + Lost { mockups: 10, distortions: 20, blends: 30 };
        assert_eq!(sum, Lost { mockups: 11, distortions: 22, blends: 33 });
    }

    #[test]
    fn each_kind_of_setting_lost_has_one_note() {
        assert_eq!(Lost::default().notes(), Vec::<String>::new());
        let notes = Lost { mockups: 1, distortions: 2, blends: 1 }.notes();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("1 Mockup ") && notes[1].contains("2 images ") && notes[2].contains("1 blend "), "{notes:?}");
    }

    #[test]
    fn the_notes_are_told_from_other_warnings() {
        let notes = [1, 2].map(|n| Lost { mockups: n, distortions: n, blends: n }.notes()).concat();
        assert_eq!(notes.len(), 6);
        assert_eq!(notes.iter().find(|note| !is_note(note)), None);
        assert!(!is_note("the settings of this file can't be used; it opens with the default ones"));
    }

    #[test]
    fn a_read_counts_its_own_losses() {
        count(|lost| lost.blends += 1);
        let ((), outer) = counting(|| {
            count(|lost| lost.blends += 1);
            let ((), inner) = counting(|| count(|lost| lost.distortions += 1));
            assert_eq!(inner, Lost { distortions: 1, ..Lost::default() });
            count(|lost| lost.blends += 1);
        });
        assert_eq!(outer, Lost { blends: 2, ..Lost::default() });
        assert_eq!(counting(|| ()).1, Lost::default());
    }

    #[test]
    fn a_read_that_fails_counts_nothing() {
        let blend = || count(|lost| lost.blends += 1);
        let (results, lost) = counting(|| {
            blend();
            let failed = counting_if_read(|| {
                blend();
                Err::<(), _>("no object")
            });
            let read = counting_if_read(|| {
                blend();
                Ok::<_, &str>(7)
            });
            (failed, read)
        });
        assert_eq!((results, lost), ((Err("no object"), Ok(7)), Lost { blends: 2, ..Lost::default() }));
    }
}
