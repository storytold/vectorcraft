//! Keep form XObjects in page space. Quartz resolves shading patterns inside a form against the
//! page's initial space, whereas other readers also apply the transform at the form's invocation.
//! Moving that transform inside the form makes both interpretations agree (including gradients
//! in opacity groups, masks, layers and overprinting art), without rasterizing the art.
//!
//! krilla's page surface has an implicit y flip which `ctm()` does not include. Remember that
//! root separately; a form's surface has an identity root. A group still counts as one push/pop
//! for the drawing code, even though moving its transform takes three krilla pushes.

use std::cell::Cell;
use std::ops::{Deref, DerefMut};

use craft::pdf::write::backend as krilla;
use craft_geom::Affine;
use krilla::blend::BlendMode;
use krilla::geom::{Path, Transform};
use krilla::mask::Mask;
use krilla::num::NormalizedF32;
use krilla::paint::FillRule;

pub(crate) fn xf(a: Affine) -> Transform {
    let c = a.as_coeffs();
    Transform::from_row(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32, c[4] as f32, c[5] as f32)
}

pub(crate) fn affine(t: Transform) -> Affine {
    Affine::new([t.sx(), t.ky(), t.kx(), t.sy(), t.tx(), t.ty()].map(f64::from))
}

struct Push {
    count: usize,
    root: Affine,
    compositing: Compositing,
    parent_resources: Option<usize>,
}

/// How what is painted on a [`Surface`] meets what is below it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Compositing {
    /// Whether each painting operation is painted with a blend mode other than Normal. A transparency
    /// group pushed inside takes the mode as a whole, and what is painted in it does not blend.
    pub blends: bool,
    /// Whether the mode that sets [`Self::blends`] acts as Normal on spot inks
    /// ([`vectorcraft_color::BlendMode::on_spot_ink`]). It says nothing when `blends` is false.
    pub normal_on_spot_inks: bool,
    /// Whether what is painted is in an element of a PDF knockout group. The element knocks out all
    /// that is painted for it, what a soft mask hides of it included.
    pub knocks_out: bool,
}

/// A drawing surface whose form groups keep gradients and masks in the same page space.
pub(crate) struct Surface<'a> {
    inner: krilla::surface::Surface<'a>,
    root: Affine,
    compositing: Compositing,
    pushes: Vec<Push>,
    /// The estimated entries in this stream's resources during the resource splitting retry.
    in_stream: Cell<Option<usize>>,
}

impl<'a> Surface<'a> {
    /// Wrap a page while recording the writer's implicit Y flip outside its reported CTM.
    pub fn page(inner: krilla::surface::Surface<'a>, height: f32) -> Self {
        Self { root: Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, height.into()]), ..Self::stream(inner) }
    }

    /// Wrap a form or pattern stream, which starts without a page's implicit Y flip.
    pub fn stream(inner: krilla::surface::Surface<'a>) -> Self {
        Self { inner, root: Affine::IDENTITY, compositing: Compositing::default(), pushes: vec![], in_stream: Cell::new(None) }
    }

    /// The surface of a separate stream with its own resources.
    pub fn separate_stream(inner: krilla::surface::Surface<'a>, split: bool) -> Self {
        let mut stream = Self::stream(inner);
        stream.split_resources(split);
        stream
    }

    /// The surface of a plain form with its own resources and the caller's compositing.
    pub fn form(inner: krilla::surface::Surface<'a>, compositing: Compositing, split: bool) -> Self {
        Self { compositing, ..Self::separate_stream(inner, split) }
    }

    /// Whether resource counting is enabled.
    pub fn splits_resources(&self) -> bool {
        self.in_stream.get().is_some()
    }

    /// Starts counting entries in a stream for the resource splitting retry.
    pub fn split_resources(&mut self, split: bool) {
        self.in_stream.set(split.then_some(0));
    }

    /// Counts entries added to the current stream's resources.
    pub fn count_resources(&self, entries: usize) {
        self.in_stream.set(self.in_stream.get().map(|n| n.saturating_add(entries)));
    }

    /// Whether another sequence of objects should start in its own form.
    pub fn stream_is_full(&self) -> bool {
        // PDF 1.4 allows 4,095 entries per dictionary. Leave room for forms and objects with several paints.
        self.in_stream.get().is_some_and(|n| n >= 1000)
    }

    /// How what is painted now meets what is below it.
    pub fn compositing(&self) -> Compositing {
        self.compositing
    }

    /// Current drawing space → the space of the page (or the form) being written.
    pub fn page_transform(&self) -> Transform {
        xf(self.root * affine(self.inner.ctm()))
    }

    /// Current drawing space → page space, for both a form's art and its mask. A singular
    /// enclosing transform draws no area: keep that form local rather than trying to invert it.
    pub fn group_transform(&self) -> Transform {
        let t = self.page_transform();
        if t.invert().is_some() { t } else { Transform::identity() }
    }

    /// Move the enclosing transform inside a form and record its three pushes as one group.
    fn group(&mut self, push: impl FnOnce(&mut krilla::surface::Surface)) {
        let t = self.group_transform();
        self.inner.push_transform(&t.invert().unwrap_or_default());
        push(&mut self.inner);
        self.inner.push_transform(&t);
        self.count_resources(1);
        let parent_resources = self.in_stream.get();
        self.split_resources(parent_resources.is_some());
        self.pushes.push(Push { count: 3, root: self.root, compositing: self.compositing, parent_resources });
        self.root = Affine::IDENTITY;
        self.compositing.blends = false;
    }

    /// Apply opacity in page space when it creates a form; full opacity is a plain push.
    pub fn push_opacity(&mut self, opacity: NormalizedF32) {
        if opacity == NormalizedF32::ONE {
            // krilla does not create a form for full opacity.
            self.inner.push_opacity(opacity);
            self.plain_push();
        } else {
            self.group(|s| s.push_opacity(opacity));
        }
    }

    pub fn push_isolated(&mut self) {
        self.group(|s| s.push_isolated());
    }

    /// A transparency group with `options` (isolated, knockout), as [`Self::push_isolated`].
    pub fn push_group(&mut self, options: krilla::blend::GroupOptions) {
        self.group(|s| s.push_group(options));
        self.compositing.knocks_out |= options.knockout;
    }

    /// The mask's stream is already in [`Self::group_transform`]'s space, like the group's art.
    pub fn push_mask(&mut self, mask: Mask) {
        self.group(|s| s.push_mask(mask));
    }

    fn plain_push(&mut self) {
        self.pushes.push(Push { count: 1, root: self.root, compositing: self.compositing, parent_resources: None });
    }

    pub fn push_transform(&mut self, transform: &Transform) {
        self.inner.push_transform(transform);
        self.plain_push();
    }

    pub fn push_clip_path(&mut self, path: &Path, rule: &FillRule) {
        self.inner.push_clip_path(path, rule);
        self.plain_push();
    }

    pub fn push_blend_mode(&mut self, mode: BlendMode) {
        self.inner.push_blend_mode(mode);
        self.plain_push();
        self.compositing.blends = mode != BlendMode::Normal;
        // Modes that are not separable or do not leave white over white white (ISO 32000-1, 11.7.4.2).
        self.compositing.normal_on_spot_inks = matches!(
            mode,
            BlendMode::Difference | BlendMode::Exclusion | BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity
        );
    }

    /// Restore the enclosing coordinate space, undoing every writer push for the last group.
    /// An unmatched pop is logged rather than forwarded to the writer's stack.
    pub fn pop(&mut self) {
        let Some(push) = self.pushes.pop() else {
            log::error!("PDF surface pop without a matching push");
            return;
        };
        for _ in 0..push.count {
            self.inner.pop();
        }
        self.root = push.root;
        self.compositing = push.compositing;
        if push.parent_resources.is_some() {
            self.in_stream.set(push.parent_resources);
        }
    }

    pub fn finish(self) {
        self.inner.finish();
    }
}

// Drawing operations use krilla directly; every push/pop above keeps our coordinate state in
// step. Stream builders are wrapped with `Surface::stream` when their surfaces are created.
impl<'a> Deref for Surface<'a> {
    type Target = krilla::surface::Surface<'a>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Surface<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}
