//! Transfer functions: the procedures `settransfer` and `setcolortransfer` set, which change the
//! amount of each color component on its way to the device (PLRM 3rd ed., §7.3). Programs set them to
//! tint a gray image or to correct the tones of an image, and some pages have them for all of their art,
//! for one press or to print as a negative. An image's samples go through them. Other art has the
//! colors the file sets for it.

use std::cell::Cell;

use vectorcraft_color::cms::PROCESS_PLATES;

use super::{HashMap, Interp, Live, Obj, Op, Rc, Rect, Res, Shape, Space, ps_err};

/// The warning for an image whose transfer functions fail, or take too long.
pub(crate) const TRANSFER_UNREAD: &str = "images whose transfer functions couldn't be read came in without them";

/// The transfer functions a program set.
#[derive(Debug)]
pub(crate) struct Transfer {
    /// Those of red, green, blue and gray, which cyan, magenta, yellow and black share. Each takes and
    /// gives an amount of light from 0 to 1, for an ink too: 0 is all of the ink.
    functions: [Obj; 4],
    /// Whether the first art they painted is an image. `None` until they paint any art.
    image_first: Cell<Option<bool>>,
    _live: Live,
}

impl Transfer {
    /// `functions`, in the order of [`Self::functions`].
    fn new(functions: [Obj; 4]) -> Self {
        Self { functions, image_first: Cell::new(None), _live: Live::new(std::mem::size_of::<Self>()) }
    }

    /// Is one of them a procedure that does anything?
    fn has_work(&self) -> bool {
        self.functions.iter().any(|f| matches!(f, Obj::Array { items, .. } if items.len() > 0))
    }

    /// Are they for images: does one of them do anything, and did they paint no art yet, or an image first?
    /// Functions that painted other art first are those of the page, and an image keeps its colors under them
    /// as the art around it does.
    fn for_images(&self) -> bool {
        self.image_first.get().unwrap_or(true) && self.has_work()
    }
}

/// The transfer functions an image is painted with, and what they give for the values its samples have,
/// by the function and the value's bits.
pub(crate) struct Tones {
    transfer: Rc<Transfer>,
    given: HashMap<(usize, u64), f64>,
}

impl Tones {
    /// Are its functions for images still ([`Transfer::for_images`])? The procedures an image reads its data
    /// from can paint other art before the image paints.
    pub(crate) fn for_images(&self) -> bool {
        self.transfer.for_images()
    }
}

/// Which of [`Transfer::functions`] component `i` of a color in `space` goes through, and whether the
/// component is an amount of ink. `None` for a spot ink: only a halftone dictionary has functions for
/// those (PLRM 3rd ed., §7.3).
fn function_of(space: &Space, i: usize) -> Option<(usize, bool)> {
    match space {
        // On a device that prints in CMYK too, a gray goes through the function of black alone.
        Space::Gray => Some((3, false)),
        Space::Rgb => Some((i, false)),
        Space::Cmyk => Some((i, true)),
        Space::Inks { names, .. } => {
            let name = names.get(i)?;
            PROCESS_PLATES.iter().position(|plate| **plate == **name).map(|plate| (plate, true))
        }
        Space::Indexed { .. } | Space::Pattern(_) => None,
    }
}

impl Interp<'_> {
    /// Are transfer functions in force that do anything and painted no art yet? On the null device they
    /// paint none.
    pub(crate) fn awaits_first_art(&self) -> bool {
        !self.g.null && self.g.transfer.as_ref().is_some_and(|transfer| transfer.image_first.get().is_none() && transfer.has_work())
    }

    /// Note that an image is painted within `area` (document space), for [`Transfer::for_images`].
    pub(crate) fn note_image(&mut self, area: Rect) -> Res {
        self.note_painted(true, area)
    }

    /// Note that art other than an image is painted within `area` (document space).
    pub(crate) fn note_art(&mut self, area: Rect) -> Res {
        self.note_painted(false, area)
    }

    /// Note that the whole page is painted, as `erasepage` does whatever the clip is.
    pub(super) fn note_erased_page(&self) {
        if self.awaits_first_art() {
            self.note_first(false);
        }
    }

    /// Note that an `image` or other art is painted within `area`, unless the bounds of the clips leave
    /// none of it.
    fn note_painted(&mut self, image: bool, mut area: Rect) -> Res {
        if !self.awaits_first_art() {
            return Ok(());
        }
        for clip in self.g.clips.clone() {
            let Some((path, _)) = &clip.region else { continue };
            self.spend_elements(path.elements().len())?;
            area = area.intersect(path.bounding_box());
        }
        if !area.is_zero_area() {
            self.note_first(image);
        }
        Ok(())
    }

    /// Note whether the first art that the functions in force paint is an `image`.
    fn note_first(&self, image: bool) {
        if let Some(transfer) = &self.g.transfer {
            transfer.image_first.set(Some(image));
        }
    }

    /// `settransfer`, or `setcolortransfer` when `op` is that.
    pub(super) fn set_transfer(&mut self, op: Op) -> Res {
        let functions = if op == Op::SetColorTransfer {
            let [gray, blue, green, red] = [self.pop()?, self.pop()?, self.pop()?, self.pop()?];
            [red, green, blue, gray]
        } else {
            let all = self.pop()?;
            [all.clone(), all.clone(), all.clone(), all]
        };
        if functions.iter().any(|f| !matches!(f, Obj::Array { exec: true, .. })) {
            return ps_err("typecheck", op.name());
        }
        self.g.transfer = Some(Rc::new(Transfer::new(functions)));
        Ok(())
    }

    /// `currentcolortransfer`, or `currenttransfer`, which gives the function of gray, when `op` is that.
    pub(super) fn push_transfer(&mut self, op: Op) -> Res {
        let functions = match &self.g.transfer {
            Some(transfer) => transfer.functions.clone(),
            None => std::array::from_fn(|_| Obj::proc(vec![])),
        };
        let first = if op == Op::CurrentTransfer { 3 } else { 0 };
        functions.into_iter().skip(first).try_for_each(|f| self.push(f))
    }

    /// The transfer functions for an image that is read now, when there are any for images. Its data isn't read
    /// yet: [`Tones::for_images`] says whether they still are once it is. [`Self::note_image`] notes the image
    /// once it paints.
    pub(crate) fn image_tones(&self) -> Option<Tones> {
        let transfer = self.g.transfer.as_ref().filter(|transfer| !self.g.null && transfer.for_images())?;
        Some(Tones { transfer: transfer.clone(), given: HashMap::new() })
    }

    /// Put the components `comps` of an image's color in `space` through the functions of `tones`.
    pub(crate) fn tone(&mut self, tones: &mut Tones, space: &Space, comps: &mut [f64]) {
        for (i, v) in comps.iter_mut().enumerate() {
            let Some((function, ink)) = function_of(space, i) else { continue };
            let light = |v: f64| if ink { 1.0 - v } else { v };
            *v = light(self.transferred(tones, function, light(v.clamp(0.0, 1.0))));
        }
    }

    /// What function number `function` of `tones` gives for `value`. One that fails leaves the value as it
    /// is, with a warning. A function can be called at any time and depends on nothing but its operand (PLRM
    /// 3rd ed., §7.3), so it runs once for each value, and what else it does isn't kept.
    fn transferred(&mut self, tones: &mut Tones, function: usize, value: f64) -> f64 {
        let key = (function, value.to_bits());
        if let Some(given) = tones.given.get(&key) {
            return *given;
        }
        let procedure = tones.transfer.functions.get(function).cloned();
        let mut spare = self.out.transfer_budget;
        let given = procedure.and_then(|procedure| {
            self.on_spare(&mut spare, |it| {
                it.stack.clear();
                it.push_num(value)?;
                it.call(procedure)?;
                it.pop_num()
            })
        });
        self.out.transfer_budget = spare;
        if given.is_none() {
            self.out.warn(TRANSFER_UNREAD);
        }
        let given = given.map_or(value, |v| v.clamp(0.0, 1.0));
        tones.given.insert(key, given);
        given
    }
}
