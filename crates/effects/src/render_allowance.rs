//! Limits image work during a scoped render.

use std::cell::Cell;

/// The remaining image work and whether an image was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowance {
    pub images: u32,
    pub pixels: u64,
    pub refused: bool,
}

thread_local! {
    static CURRENT: Cell<Option<Allowance>> = const { Cell::new(None) };
}

/// Runs `f` with the given allowance and returns the result and remaining allowance.
pub fn with_allowance<T>(allowance: Allowance, f: impl FnOnce() -> T) -> (T, Allowance) {
    struct Restore(Option<Allowance>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0);
        }
    }
    let _restore = Restore(CURRENT.replace(Some(allowance)));
    let result = f();
    (result, CURRENT.get().unwrap_or(allowance))
}

/// The allowance of this thread, `None` outside [`with_allowance`], for the work of an export carried to
/// another thread ([`crate::carry`]).
pub(crate) fn current() -> Option<Allowance> {
    CURRENT.get()
}

/// Sets the allowance of this thread ([`current`]).
pub(crate) fn set_current(allowance: Option<Allowance>) {
    CURRENT.set(allowance);
}

/// Runs `f` with what is left of the current allowance, and puts the allowance back as it was before: for
/// measurements, whose images are not part of what is rendered.
pub fn put_back_after<T>(f: impl FnOnce() -> T) -> T {
    match CURRENT.get() {
        Some(allowance) => with_allowance(allowance, f).0,
        None => f(),
    }
}

/// Whether image work is limited on this thread.
pub fn is_active() -> bool {
    CURRENT.get().is_some()
}

/// Whether the current allowance has refused an image.
pub fn refused() -> bool {
    CURRENT.get().is_some_and(|allowance| allowance.refused)
}

/// Charges one image before it is made. A refusal leaves the balances and blocks later images.
pub fn take_image(pixels: u64) -> bool {
    take(1, pixels)
}

/// Charges `pixels` more for an image that was charged before with fewer than it takes. Refuses as
/// [`take_image`] does.
pub fn take_pixels(pixels: u64) -> bool {
    take(0, pixels)
}

fn take(images: u32, pixels: u64) -> bool {
    let Some(mut allowance) = CURRENT.get() else { return true };
    if allowance.refused {
        return false;
    }
    if images > allowance.images || pixels > allowance.pixels {
        allowance.refused = true;
    } else {
        allowance.images -= images;
        allowance.pixels -= pixels;
    }
    CURRENT.set(Some(allowance));
    !allowance.refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_images_and_pixels_and_keeps_a_refusal() {
        let allowance = Allowance { images: 3, pixels: 10, refused: false };
        let (result, left) = with_allowance(allowance, || {
            assert!(take_image(6));
            assert!(take_image(0));
            assert!(!take_image(5));
            assert!(!take_image(4));
            7
        });
        assert_eq!(result, 7);
        assert_eq!(left, Allowance { images: 1, pixels: 4, refused: true });
        assert!(take_image(u64::MAX));
    }

    #[test]
    fn charges_more_pixels_without_an_image() {
        let allowance = Allowance { images: 0, pixels: 10, refused: false };
        let ((), left) = with_allowance(allowance, || {
            assert!(take_pixels(4));
            assert!(!take_pixels(7));
            assert!(!take_pixels(0));
        });
        assert_eq!(left, Allowance { images: 0, pixels: 6, refused: true });
        assert!(take_pixels(u64::MAX));
    }

    #[test]
    fn puts_back_what_a_measurement_takes_or_is_refused() {
        let allowance = Allowance { images: 2, pixels: 10, refused: false };
        let ((), left) = with_allowance(allowance, || {
            assert_eq!(put_back_after(|| (take_image(6), take_image(6), refused())), (true, false, true));
            assert!(!refused());
            assert!(take_image(10));
        });
        assert_eq!(left, Allowance { images: 1, pixels: 0, refused: false });
        assert!(put_back_after(|| take_image(u64::MAX)));
        assert!(!is_active());
    }

    #[test]
    fn restores_the_outer_allowance_after_a_nested_scope_unwinds() {
        let allowance = Allowance { images: 1, pixels: 2, refused: false };
        let (_, left) = with_allowance(allowance, || {
            let unwound = std::panic::catch_unwind(|| {
                with_allowance(Allowance { images: 0, ..allowance }, || {
                    assert!(!take_image(0));
                    std::panic::resume_unwind(Box::new(()));
                });
            });
            assert!(unwound.is_err());
            assert!(take_image(2));
            assert!(!take_image(0));
        });
        assert_eq!(left, Allowance { images: 0, pixels: 0, refused: true });
        assert!(!is_active());
    }
}
