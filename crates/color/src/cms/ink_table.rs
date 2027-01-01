//! The inks of RGB and Lab colors, separated through the active color settings.

use std::cell::{Cell, LazyCell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use super::no_black::mix;
use super::{Cms, CmykSpace, Intent, active};
use crate::Color;

/// Steps of the table along each of R, G and B.
const STEPS: usize = 32;
/// The most separated colors kept at once.
const KEPT: usize = 4096;

/// What a thread has separated with `cms`: a preview asks for the same colors again and again.
#[derive(Default)]
struct Separated {
    cms: Option<Arc<Cms>>,
    /// Inks by the bits of an RGB or Lab color's components.
    colors: HashMap<[u32; 3], [f32; 4]>,
    table: Vec<Option<[f32; 4]>>,
}

/// The colors a part of [`SEPARATED`] is for.
#[derive(Clone, Copy)]
enum Of {
    /// Numbers of the working RGB space, with the settings' intent ([`inks`]).
    Working,
    /// Display (sRGB) numbers ([`display_inks`]).
    Display,
    /// Lab numbers, with the settings' intent ([`inks`]).
    Lab,
}

thread_local! {
    /// One part for each [`Of`].
    // Not carried: a cache, which costs only time where it is empty.
    static SEPARATED: RefCell<[Separated; 3]> = RefCell::default();
    /// Whether [`inks`] and [`display_inks`] read the table ([`with_ink_table`]).
    // Not carried: one call sets it and reads it, on one thread.
    static READ_TABLE: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with [`Color::inks`] and [`Color::changed_to`] on this thread reading an RGB color from a
/// table that is solved only where it is read, mixing the entries around the color: a photo can hold
/// more colors than can be separated one by one.
pub fn with_ink_table<T>(f: impl FnOnce() -> T) -> T {
    reading_table(true, f)
}

/// Run `f` with [`Color::inks`] and [`Color::changed_to`] on this thread separating each color
/// itself, also inside [`with_ink_table`]: for a color that many pixels take, which matches the same
/// color in a fill.
pub fn without_ink_table<T>(f: impl FnOnce() -> T) -> T {
    reading_table(false, f)
}

fn reading_table<T>(on: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            READ_TABLE.set(self.0);
        }
    }
    let _restore = Restore(READ_TABLE.replace(on));
    f()
}

/// [`Color::inks`] of `c`.
pub(crate) fn inks(c: &Color) -> [f32; 4] {
    let cms = active();
    let intent = cms.settings().intent;
    match *c {
        Color::Rgb { r, g, b } => read(&cms, Of::Working, [r, g, b], |[r, g, b]| cms.to_cmyk(&Color::Rgb { r, g, b }, intent)),
        // The table's steps are for numbers from 0 to 1, which these are not.
        Color::Lab { l, a, b } => without_ink_table(|| read(&cms, Of::Lab, [l, a, b], |[l, a, b]| cms.to_cmyk(&Color::Lab { l, a, b }, intent))),
        Color::Cmyk { .. } | Color::Gray { .. } => cms.to_cmyk(c, intent),
    }
}

/// The inks of the display (sRGB) color `rgb`, also of one the working RGB space can't hold. A color
/// the inks print keeps its look whatever the settings' intent, which could compress it (relative
/// colorimetric).
pub(crate) fn display_inks(rgb: [f32; 3]) -> [f32; 4] {
    let cms = active();
    // The check converts a color, so it runs only when something has to be separated, and then once.
    let intent = LazyCell::new(|| {
        let relative = cms.can_separate(Intent::RelativeColorimetric);
        if relative { Intent::RelativeColorimetric } else { cms.settings().intent }
    });
    read(&cms, Of::Display, rgb, |rgb| cms.srgb_to_cmyk(rgb, *intent))
}

/// The inks `solve` gives the numbers `rgb` (L, a and b for [`Of::Lab`]), kept in the part of
/// [`SEPARATED`] for `of`.
fn read(cms: &Arc<Cms>, of: Of, rgb: [f32; 3], solve: impl Fn([f32; 3]) -> [f32; 4]) -> [f32; 4] {
    // The profile-free formula is as fast as reading what was separated.
    if matches!(cms.cmyk, CmykSpace::Device) {
        return solve(rgb);
    }
    SEPARATED.with_borrow_mut(|both| {
        let own = &mut both[of as usize];
        if own.cms.as_ref().is_none_or(|used| !Arc::ptr_eq(used, cms)) {
            *own = Separated { cms: Some(cms.clone()), ..Separated::default() };
        }
        if READ_TABLE.get() {
            return mix(&mut own.table, STEPS, rgb, solve);
        }
        let key = rgb.map(f32::to_bits);
        if let Some(inks) = own.colors.get(&key) {
            return *inks;
        }
        if own.colors.len() >= KEPT {
            own.colors.clear();
        }
        let inks = solve(rgb);
        own.colors.insert(key, inks);
        inks
    })
}

#[cfg(test)]
mod tests {
    use super::super::{ColorSettings, DEVICE_CMYK, FOGRA51_CMYK, GENERIC_CMYK, delta_e2000, with_active};
    use super::*;

    fn settings(cmyk: &str) -> Arc<Cms> {
        Arc::new(Cms::new(&ColorSettings { cmyk: cmyk.into(), ..ColorSettings::default() }).unwrap())
    }

    /// The inks are those of the active settings, also after the settings change and when asked for
    /// again. The table's look as the separated colors do, and are the same at the ends of the
    /// scales. CMYK and gray colors keep their own inks.
    #[test]
    fn the_inks_follow_the_active_settings() {
        for space in [GENERIC_CMYK, FOGRA51_CMYK, DEVICE_CMYK, GENERIC_CMYK] {
            let cms = settings(space);
            let solved = |c: &Color| cms.to_cmyk(c, cms.settings().intent);
            with_active(cms.clone(), || {
                for [r, g, b] in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0], [255, 255, 255]] {
                    let c = Color::rgb8(r, g, b);
                    assert_eq!([c.inks(), c.inks()], [solved(&c); 2], "{space} {c:?}");
                    let (read, own) = (with_ink_table(|| c.inks()), solved(&c));
                    let off = [0, 1, 2, 3].map(|i| (read[i] - own[i]).abs()).into_iter().fold(0.0, f32::max);
                    assert!(off < 1e-6, "{space} {c:?}: {read:?} for {own:?}");
                }
                for [r, g, b] in [[83, 170, 223], [113, 98, 84], [201, 188, 170], [37, 61, 52]] {
                    let c = Color::rgb8(r, g, b);
                    let read = with_ink_table(|| c.inks());
                    assert_eq!([c.inks(), with_ink_table(|| without_ink_table(|| c.inks()))], [solved(&c); 2], "{space} {c:?}: not from the table");
                    let off = delta_e2000(cms.cmyk_to_lab(read), cms.cmyk_to_lab(solved(&c)));
                    assert!(off < 3.0, "{space} {c:?}: ΔE {off}, {read:?} for {:?}", solved(&c));
                }
                let lab = Color::lab(50.0, 70.0, -70.0);
                assert_eq!([lab.inks(), lab.inks(), with_ink_table(|| lab.inks())], [solved(&lab); 3], "{space}");
                // The profile-free formula keeps nothing.
                if space != DEVICE_CMYK {
                    assert_eq!(SEPARATED.with_borrow(|parts| parts[Of::Lab as usize].colors.len()), 1, "{space}: separated once");
                }
                with_ink_table(|| {
                    assert_eq!(Color::cmyk(0.123, 0.456, 0.789, 0.1).inks(), [0.123, 0.456, 0.789, 0.1], "{space}");
                    assert_eq!(Color::gray(0.4).inks(), [0.0, 0.0, 0.0, 0.4], "{space}");
                });
            });
        }
    }
}
