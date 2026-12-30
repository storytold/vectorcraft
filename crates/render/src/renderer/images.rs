use super::{
    Affine, Arc, BezPath, Document, FillRule, Frame, HashMap, Ink, Node, NodeKind, Pixmap, Rect, RenderContext, Renderer, Shape, blob_key,
    blob_key_with, blob_pixmap_with, fill_rule, image_mip, ink, lookup, mip_level, peniko, proof, vello_cpu,
};
use craft_geom::Point;
use vello_cpu::peniko::{BlendMode, Compose, Mix};

use crate::images;

/// Do the inks of an image object with `extras` show through the CMYK profile the image embeds
/// ([`vectorcraft_doc::NodeExtras::embedded_profile`])? A CMYK document shows every image's inks
/// through its own profile.
fn shows_embedded(doc: &Document, extras: &vectorcraft_doc::NodeExtras) -> bool {
    extras.embedded_profile && doc.color_mode != vectorcraft_doc::ColorMode::Cmyk
}

/// The color image node `n` of `doc` is colorized with ([`vectorcraft_doc::NodeExtras::colorize`]),
/// if it is and its pixels take it ([`vectorcraft_doc::ImageBlob::takes_colorize`]), as `ink`
/// paints it: the display color, or on an ink plane the color's own inks, as a fill of that color
/// paints them. An opaque colorized image ([`Node::colorize_opaque`]) also has paper white as `ink`
/// paints it.
pub(crate) fn image_tint(doc: &Document, n: &Node, ink: Ink, proof: Option<&proof::ProofSetup>) -> Option<images::Tint> {
    tint_of(doc, n, ink, proof, n.colorize_opaque())
}

/// [`image_tint`] for image node `n` as frame `f` draws it: an image that draws its white pixels
/// clear on screen ([`Node::colorize_clear_on_screen`]) is not opaque in a screen view (one that
/// keeps templates, unlike exports and thumbnails) while overprinting does not show
/// ([`proof::overprints`]).
pub(crate) fn frame_image_tint(f: &Frame, n: &Node) -> Option<images::Tint> {
    let screen = !f.opts.skip_templates && !proof::overprints(f.opts);
    let opaque = n.colorize_opaque() && !(screen && n.colorize_clear_on_screen());
    tint_of(f.doc, n, f.ink, f.opts.proof.as_ref(), opaque)
}

/// [`image_tint`], opaque (paper white under the color) when `opaque` is.
fn tint_of(doc: &Document, n: &Node, ink: Ink, proof: Option<&proof::ProofSetup>, opaque: bool) -> Option<images::Tint> {
    let c = n.extras().colorize.as_deref()?.color()?;
    if let NodeKind::Image(im) = &n.kind
        && doc.image_blob(&doc.shown_image(n, im)).is_some_and(|b| !b.takes_colorize())
    {
        return None;
    }
    let cms = vectorcraft_color::cms::active();
    vectorcraft_color::cms::with_active(cms.clone(), || {
        let rgb = |c: &vectorcraft_color::Color| ink.rgb(c).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        Some(images::Tint {
            rgb: rgb(&c),
            direct: false,
            conversion: opaque.then(|| images::TintConversion(cms, ink::conversion_identity())),
            plates: if opaque { proof.and_then(|p| proof::opaque_tint_table(doc, n.extras().colorize.as_deref()?, p, ink)) } else { None },
            paper: opaque.then(|| (c.into(), ink, ink::conversion_identity(), vectorcraft_color::cms::profiles_generation())),
        })
    })
}

impl Renderer {
    /// Document Setup → Show Images in Outline Mode for the art `f` draws: the setting of the
    /// document whose placed documents are being drawn, else of `f`'s document.
    pub(crate) fn shows_outline_images(&self, f: &Frame) -> bool {
        self.host_outline_images.unwrap_or(f.doc.setup.outline_images)
    }

    /// Cross image node `n` from corner to corner of its frame ([`Node::image_cross`]) as a
    /// hairline when it is linked and `f` draws in Outline mode without Show Images in Outline Mode
    /// ([`Self::shows_outline_images`]). An embedded image shows its frame alone, and so does a
    /// piece of a mesh-warped image's copy of the image ([`vectorcraft_doc::NodeExtras::warp_piece`]).
    pub(crate) fn cross_linked_image(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        if let NodeKind::Image(im) = &n.kind
            && im.link.is_some()
            && !self.in_warp_piece
            && !n.extras().warp_piece
            && f.opts.outline
            && !self.shows_outline_images(f)
            && let Some(cross) = n.image_cross()
        {
            self.hairline(ctx, f, &cross, [0, 0, 0, 255]);
        }
    }

    /// Draw the box with corners `q` (top left, top right, bottom right, bottom left) crossed from
    /// corner to corner, as a hairline: a placed document in Outline mode without Show Images in
    /// Outline Mode.
    pub(crate) fn draw_crossed_box(&mut self, ctx: &mut RenderContext, f: &Frame, q: [Point; 4]) {
        let mut bp = BezPath::new();
        bp.move_to(q[0]);
        for p in &q[1..] {
            bp.line_to(*p);
        }
        bp.close_path();
        bp.move_to(q[0]);
        bp.line_to(q[2]);
        bp.move_to(q[1]);
        bp.line_to(q[3]);
        self.hairline(ctx, f, &bp, [0, 0, 0, 255]);
    }

    /// Draw an image, colorized with `tint` when given ([`image_tint`]).
    pub(crate) fn draw_image(&mut self, ctx: &mut RenderContext, f: &Frame, im: &vectorcraft_doc::ImageObject, tint: Option<images::Tint>) {
        self.draw_image_in(ctx, f, im, None, tint, &vectorcraft_doc::NodeExtras::default());
    }

    /// Distorted image `n` in outline mode: with Document Setup's Show Images in Outline Mode its
    /// pixels, each piece of its mesh at the view's scale ([`Self::distorted_art`]) painted into
    /// its triangle inside its corners, then its frame through its corners as a hairline, crossed
    /// from corner to corner when it is linked and its pixels are not shown
    /// ([`Self::cross_linked_image`]). The
    /// pieces knock out as the mesh's knockout group does ([`Self::draw_knockout`]): each first
    /// erases the pieces below it inside its triangle, so a partly transparent image paints once
    /// where pieces overlap.
    pub(crate) fn draw_distorted_frame(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Arc<Node>, cache: bool) {
        let frame = n.image_frame();
        if self.shows_outline_images(f)
            && let Some(edge) = &frame
            && let Some(art) = self.distorted_art(n, f.view, cache)
        {
            // The pieces along the edges reach past the corners: the corners clip them.
            ctx.set_transform(f.view);
            ctx.push_layer(Some(edge), Some(BlendMode::new(Mix::Normal, Compose::SrcOver)), None, None, None);
            let viewport = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
            for piece in vectorcraft_doc::image_quad::distorted_pieces(&art) {
                let Some([clip, image]) = piece.children().map(Vec::as_slice) else { continue };
                let (NodeKind::Path { path, .. }, NodeKind::Image(im)) = (&clip.kind, &image.kind) else { continue };
                let region = (path.to_bezpath(), FillRule::NonZero);
                // Both passes fill the triangle. Pad its bounds by two pixels for antialiasing.
                // A filter layer can read pixels outside the context's viewport.
                if !self.held.filter_layer {
                    let bounds = f.view.transform_rect_bbox(region.0.bounding_box()).inflate(2.0, 2.0);
                    if bounds.is_finite() && !super::rects_overlap(bounds, viewport) {
                        continue;
                    }
                }
                let cover = self.pixels_over(ctx, f, &region.0);
                crate::group::push_piece_layer(ctx, cover.as_ref(), Compose::DestOut);
                ctx.set_transform(f.view);
                ctx.set_paint(f.ink.fixed([255, 255, 255, 255]));
                ctx.set_fill_rule(fill_rule(region.1));
                ctx.fill_path(&region.0);
                ctx.pop_layer();
                crate::group::push_piece_layer(ctx, cover.as_ref(), Compose::Plus);
                let shown = f.doc.shown_image(image.as_ref(), im.as_ref());
                self.draw_image_in(ctx, f, &shown, Some(&region), None, image.extras());
                ctx.pop_layer();
            }
            ctx.pop_layer();
        }
        if let Some(bp) = &frame {
            self.hairline(ctx, f, bp, [0, 0, 0, 255]);
        }
        self.cross_linked_image(ctx, f, n);
    }

    /// Draw an image, or with `area` (a region in the document inside the image's frame, see
    /// [`plain_image`]) the image painted into that region; colorized with `tint` when given. The
    /// image object's `extras` say how its pixels show: with
    /// [`vectorcraft_doc::NodeExtras::pixelated`] without smoothing (a colorized one drawn
    /// magnified), with
    /// [`vectorcraft_doc::NodeExtras::embedded_profile`] a CMYK image's inks through the profile it
    /// embeds.
    pub(super) fn draw_image_in(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        im: &vectorcraft_doc::ImageObject,
        area: Option<&(BezPath, FillRule)>,
        tint: Option<images::Tint>,
        extras: &vectorcraft_doc::NodeExtras,
    ) {
        // A colorized image marked pixelated is smoothed where it is drawn reduced, as one that
        // isn't marked: a dithered image mask shows its tone, and a stack's images draw alike. The
        // pieces of a warped image, each at its own scale, keep hard pixels throughout.
        let magnified = images::magnified(f.view * im.xf);
        let hard_scale = magnified || tint.is_none() || self.in_warp_piece || extras.warp_piece;
        let (pixelated, embedded) = (extras.pixelated && f.opts.hard_image_masks && hard_scale, shows_embedded(f.doc, extras));
        // All that shows of the image, when it is known to be less than what is in view.
        let clip = self.piece_clip.clone();
        let spread = if self.in_warp_piece || extras.warp_piece { self.piece_spread(f) } else { 0.0 };
        let shows = area.map(|(path, _)| path).or(clip.as_ref()).map(|path| Area { path, spread });
        let rect = Rect::new(0.0, 0.0, im.width as f64, im.height as f64);
        // Outline mode draws the image's frame, and with Document Setup → Show Images in Outline
        // Mode ([`Self::shows_outline_images`]) its pixels in grayscale under the frame.
        let outline = f.opts.outline;
        // With mips the full pixels are only looked at (not marked used) until they're drawn, and
        // a mip the store holds is drawn without them: they may have been dropped (#2820). A
        // pixelated image is drawn from its full pixels: a mip averages them.
        let mips = f.opts.image_mips && !pixelated;
        let unit = f.view * im.xf * Affine::scale_non_uniform(im.width as f64, im.height as f64);
        // The outline view shows the image's own pixels.
        let tint = tint.filter(|_| !outline);
        // In a stack of colorized images on its pixel grid ([`Self::stack_of`]): shrunk to a mip
        // level, the pixels [`images::stacked`] makes; otherwise its own pixels, unsmoothed when
        // every image of the stack is black and white, so no pixel edge shows what is below.
        let stack = self.stacked.take().filter(|_| tint.is_some());
        let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let in_stack = stack.is_some();
        let deferred = self.stats.stacks_deferred;
        // A frame of made stacks only is of no use once it has left an image out: the stacks of the
        // images after it are not looked up.
        if in_stack && self.leaves_stacks_out() {
            self.stats.stacks_deferred += 1;
            return;
        }
        let (stacked, hard) = match (stack, tint.clone()) {
            (Some(stack), Some(_)) if mip_level(unit, side(im.width), side(im.height)) == 0 => (None, self.stack_bilevel(f, &stack)),
            (Some(stack), Some(t)) => (self.stacked_pixmap(f, &stack, t, unit), false),
            _ => (None, false),
        };
        if self.made_stacks_only && self.stats.stacks_deferred > deferred {
            return;
        }
        // With `kept_images_only`, an image still to be decoded: it draws as a light box, not as
        // an undecoded image.
        let mut pending = false;
        // A black-and-white colorized image (a 1-bit image mask) drawn magnified from its full
        // pixels is never smoothed, as a RIP prints it: smoothing invents grey edges a screen
        // print can't hold (and PDF export doesn't let viewers smooth it either). Drawn reduced
        // (a mip, or its full pixels below their size) it is smoothed as other images are, so a
        // fine dither shows its tone instead of aliasing. The key of the full pixels drawn, and
        // the pixels when this frame decoded them: a frame that draws only kept pixels uses the
        // answer an earlier frame found ([`Self::image_bilevel`]). In a stack, the stack decides.
        // An ordinary opaque colorized image is an image in one ink: it is smoothed. A stencil
        // made opaque by Flatten Transparency with Preserve Overprints keeps the original binary
        // coverage in the canvas's Overprint and Separations previews, if it is still a stencil.
        let preserved_stencil = !f.opts.skip_templates
            && proof::overprints(f.opts)
            && extras.colorize_opaque
            && extras.colorize_overprint
            && extras.colorize_clear_on_screen
            && tint.as_ref().is_some_and(|t| t.paper.is_some());
        let mask = tint.as_ref().is_some_and(|t| t.paper.is_none()) || preserved_stencil;
        let magnified = magnified && mask && !in_stack && f.opts.hard_image_masks;
        let mut full: Option<(images::ImageKey, Option<Arc<Pixmap>>)> = None;
        // Whether an image drawn from tiles of its file is black and white.
        let mut two_tones = false;
        let shown = if let Some(pm) = stacked {
            Some(pm)
        } else if outline && !self.shows_outline_images(f) {
            None
        } else if let Some(shown) = (!outline && !in_stack && !self.in_warp_piece && !extras.warp_piece)
            .then(|| file_tiles(f, (im, shows), embedded, tint.as_ref(), unit, mips, self.threads))
            .flatten()
        {
            two_tones = magnified && shown.is_some() && file_bilevel(f, im, embedded, preserved_stencil);
            shown
        } else if f.opts.kept_images_only {
            let kept = self.nearest_kept(f, (im, shows), embedded, outline, tint.clone(), unit);
            pending = kept.is_none() && !self.noted_undecodable(f.doc, &im.key, im.pixels.as_deref());
            // The full pixels drawn (whole or the tiles in view): nothing is scanned here.
            if magnified
                && let Some(Shown { level, .. }) = &kept
                && let Some((key, (w, h))) = self.image_key(f.doc, &im.key, im.pixels.as_deref(), embedded, outline)
                && level.size == (u32::from(w), u32::from(h))
            {
                full = Some((key, None));
            }
            if pending {
                // Not decoded: a light box where the image will be, as a placed document's
                // bitmap shows while it is made (`placed_document`).
                ctx.set_paint(f.editor_paint([128, 128, 128, 40]));
                match area {
                    Some((bp, rule)) => {
                        ctx.set_transform(f.view);
                        ctx.set_fill_rule(fill_rule(*rule));
                        ctx.fill_path(bp);
                    }
                    None => {
                        ctx.set_transform(f.view * im.xf);
                        ctx.fill_rect(&rect);
                    }
                }
            }
            kept
        } else if let Some(pm) = mips.then(|| self.kept_mip(f, (im, shows), embedded, outline, tint.clone(), unit)).flatten() {
            Some(pm)
        } else if let Some(reduced) = tint.as_ref().and_then(|t| reduced_opaque(f.doc, im, embedded, t)) {
            reduced.map(|(key, pm)| {
                let source = (pm.width(), pm.height());
                let (key, pm) = if mips { image_mip(key, pm, unit) } else { (key, pm) };
                Shown::mip(pm, source, key.mip)
            })
        } else {
            self.image_pixmap(f.doc, &im.key, im.pixels.as_deref(), embedded, outline, !mips).and_then(|(key, pm)| {
                let level = mip_level(unit, pm.width(), pm.height());
                if let Some(tint) = tint.clone().filter(|t| mips && level > 0 && t.paper.is_some()) {
                    // Opaque tint curves can be nonlinear: convert source samples before
                    // averaging, exactly as in a stack, without a full-size converted copy.
                    let grid = ImageLevel::new((pm.width(), pm.height()), level);
                    let window = in_view(f, im, shows, &key, grid, outline, Some(tint.clone()));
                    return opaque_mip(key, pm, tint, level, window);
                }
                let whole = magnified.then(|| (key.clone(), pm.clone()));
                // Shrunk first, so what is made of the pixels below is made of the ones drawn: a
                // 141-megapixel photo is separated at the size it shows, not at its own (#4155).
                let source = (pm.width(), pm.height());
                let (key, pm) = if mips { image_mip(key, pm, unit) } else { (key, pm) };
                if key.mip == 0 {
                    full = whole.map(|(key, pm)| (key, Some(pm)));
                }
                let level = ImageLevel::new(source, key.mip);
                let blob = f.doc.image_blob(im);
                // Zoomed in on it, only the tiles in view, and of those the pixels under `shows`.
                if let Some(window) = in_view(f, im, shows, &key, level, outline, tint.clone()) {
                    return Some(window_pixmap(f, &key, &pm, window, outline, tint.clone(), blob));
                }
                Some(Shown { pm: shown_pixmap(f, key, pm, outline, tint, blob)?, level, at: (0, 0) })
            })
        };
        let bilevel = two_tones || full.is_some_and(|(key, pm)| Self::image_bilevel(key, pm.as_deref(), preserved_stencil));
        if let Some(Shown { pm, level, at: (ax, ay) }) = shown {
            crate::effects::stroke::note_raster_lobe_fallback(|| f.doc.image_blob(im).map(|blob| &blob.bytes));
            crate::fx::note_band_fallback_image(|| f.doc.image_blob(im).map(|blob| &blob.bytes));
            // The pixels drawn are `pm`, from (`ax`, `ay`) on the original averaging grid.
            let sx = im.width as f64 * level.pixel.0;
            let sy = im.height as f64 * level.pixel.1;
            let drawn = Affine::scale_non_uniform(sx, sy) * Affine::translate((f64::from(ax), f64::from(ay)));
            let part = Rect::new(
                f64::from(ax) * sx,
                f64::from(ay) * sy,
                f64::from(ax + u32::from(pm.width())) * sx,
                f64::from(ay + u32::from(pm.height())) * sy,
            )
            .intersect(rect);
            let smooth = f.opts.smooths_image(f.view * im.xf) && !pixelated && !hard && !bilevel;
            let quality = if smooth { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
            let sampler = peniko::ImageSampler { quality, ..Default::default() };
            ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pm), sampler });
            match area {
                Some((bp, rule)) => {
                    ctx.set_transform(f.view);
                    ctx.set_paint_transform(im.xf * drawn);
                    ctx.set_fill_rule(fill_rule(*rule));
                    ctx.fill_path(bp);
                    self.count_image(ctx, f.view, bp);
                }
                None => {
                    ctx.set_transform(f.view * im.xf);
                    ctx.set_paint_transform(drawn);
                    ctx.fill_rect(&part);
                    self.count_image(ctx, f.view * im.xf, &part);
                }
            }
            ctx.reset_paint_transform();
            // A dimmed layer's images: white over them, so they show at that opacity on paper.
            if let Some(dim) = self.image_fade().filter(|_| !outline) {
                ctx.set_paint(f.ink.fixed([255, 255, 255, ((1.0 - dim) * 255.0).round() as u8]));
                match area {
                    Some((bp, rule)) => {
                        ctx.set_transform(f.view);
                        ctx.set_fill_rule(fill_rule(*rule));
                        ctx.fill_path(bp);
                    }
                    None => {
                        ctx.set_transform(f.view * im.xf);
                        ctx.fill_rect(&rect);
                    }
                }
            }
        } else if f.opts.mark_undecoded_images && !pending && (!outline || self.shows_outline_images(f)) {
            self.draw_undecoded_mark(ctx, f, im, area);
        } else if !pending && !outline {
            self.image_left_out = self.image_left_out.map(|_| true);
        }
        // An image painted into a region in outline mode is a piece of a distorted image, whose
        // frame its caller draws ([`Self::draw_distorted_frame`]).
        if outline && area.is_none() {
            let mut p = rect.to_path(0.1);
            p.apply_affine(im.xf);
            self.hairline(ctx, f, &p, [0, 0, 0, 255]);
        }
    }

    /// Draw the mark of image `im` whose pixels can't be had ([`RenderOptions::mark_undecoded_images`]):
    /// a light gray box over its frame, crossed from corner to corner with a gray hairline, and
    /// with `area` (see [`Self::draw_image_in`]) only inside that region.
    fn draw_undecoded_mark(&mut self, ctx: &mut RenderContext, f: &Frame, im: &vectorcraft_doc::ImageObject, area: Option<&(BezPath, FillRule)>) {
        let (w, h) = (im.width as f64, im.height as f64);
        if let Some((bp, rule)) = area {
            ctx.set_transform(f.view);
            ctx.set_fill_rule(fill_rule(*rule));
            ctx.push_clip_layer(bp);
        }
        let rect = Rect::new(0.0, 0.0, w, h);
        ctx.set_transform(f.view * im.xf);
        ctx.set_paint(f.editor_paint([128, 128, 128, 40]));
        ctx.fill_rect(&rect);
        let mut cross = rect.to_path(0.1);
        cross.move_to((0.0, 0.0));
        cross.line_to((w, h));
        cross.move_to((w, 0.0));
        cross.line_to((0.0, h));
        cross.apply_affine(im.xf);
        self.hairline(ctx, f, &cross, [128, 128, 128, 255]);
        if area.is_some() {
            ctx.pop_layer();
        }
    }

    /// The pixels the image of `stack` ([`Self::stack_of`]), colorized with `tint`, draws through
    /// `m` (unit square → device pixels) shrunk to a mip level, under the images above it on its
    /// pixel grid: [`images::stacked`] at the mip level [`image_mip`] would draw (at least 1),
    /// whether or not the frame draws mips (shrunk from the full pixels, each pixel would still
    /// show the art below between the images). Kept with the images and marked used there. With
    /// [`RenderOptions::kept_images_only`] the level kept nearest it, only looked at; `None` when
    /// none is kept, the pixels of an image of the stack can't be had, or making them is past the
    /// frame's budget ([`Self::charge_stack_work`]).
    ///
    /// A level kept is found by the stack's keys ([`Self::stack_keys`]), worked out once for all
    /// its images. One missing is made for every image of the stack at once, in one pass.
    fn stacked_pixmap(&mut self, f: &Frame, stack: &crate::stacked::Stack, tint: images::Tint, m: Affine) -> Option<Shown> {
        let key = |keys: &crate::stacked::StackKeys, at: usize, tint: images::Tint, level: u8| {
            let ((own, _), above) = (keys.own.get(at)?, keys.above.get(at)?);
            Some(images::ImageKey { tint: Some(tint), mip: level, stack: *above, ..own.clone() })
        };
        // Kept: found by the keys of the decoded pixels, without decoding or touching them.
        let mut charged = false;
        if let Some(keys) = self.stack_keys(f.doc, stack) {
            let &(_, (w, h)) = keys.own.get(stack.at)?;
            let level = mip_level(m, w, h).max(1);
            if f.opts.kept_images_only && !self.made_stacks_only {
                let s = images::store();
                return (1..=level)
                    .rev()
                    .chain(level + 1..=16)
                    .find_map(|l| s.peek(&key(&keys, stack.at, tint.clone(), l)?).map(|pm| Shown::mip(pm, (w, h), l)));
            }
            if let Some(pm) = lookup(&key(&keys, stack.at, tint.clone(), level)?, true) {
                return Some(Shown::mip(pm, (w, h), level));
            }
            // Past the budget, nothing is decoded either.
            if !self.charge_stack_work(u64::from(w) * u64::from(h) * keys.own.len() as u64) {
                self.stats.stacks_deferred += 1;
                return None;
            }
            charged = true;
        } else if self.made_stacks_only {
            // An image never decoded is in no stack made.
            self.stats.stacks_deferred += 1;
            return None;
        } else if f.opts.kept_images_only {
            return None;
        }
        let doc = f.doc;
        let (mut own, mut pixels, mut tints) = (Vec::new(), Vec::new(), Vec::new());
        for n in stack.members.iter() {
            let NodeKind::Image(im) = &n.kind else { return None };
            let shown = doc.shown_image(n, im);
            let mut tint = image_tint(doc, n, f.ink, f.opts.proof.as_ref())?;
            let embedded = shows_embedded(doc, n.extras());
            let (mut k, pm) = if let Some(reduced) = reduced_opaque(doc, &shown, embedded, &tint) {
                tint.direct = true;
                reduced?
            } else {
                self.image_pixmap(doc, &shown.key, shown.pixels.as_deref(), embedded, false, true)?
            };
            k.tint = n.colorize_opaque().then_some(images::Tint::OPAQUE);
            own.push((k, (pm.width(), pm.height())));
            pixels.push(pm);
            tints.push(tint);
        }
        let keys = crate::stacked::StackKeys::new(own);
        let &(_, (w, h)) = keys.own.get(stack.at)?;
        let level = mip_level(m, w, h).max(1);
        let wanted = key(&keys, stack.at, tint.clone(), level)?;
        if let Some(pm) = lookup(&wanted, true) {
            return Some(Shown::mip(pm, (w, h), level));
        }
        let work = u64::from(w) * u64::from(h) * pixels.len() as u64;
        if !charged && !self.charge_stack_work(work) {
            self.stats.stacks_deferred += 1;
            return None;
        }
        let mut made = None;
        for (at, pm) in images::stacked(&pixels, &tints, level)?.into_iter().enumerate() {
            let Some(mut tint) = tints.get(at).cloned() else { continue };
            tint.direct = false;
            let Some(k) = key(&keys, at, tint, level) else { continue };
            let pm = images::store().insert(k.clone(), Arc::new(pm));
            if k == wanted {
                made = Some(Shown::mip(pm, (w, h), level));
            }
        }
        made
    }

    /// Whether the full pixels kept as `key` (decoded, not colorized or shrunk) are black and white
    /// once colorized ([`images::bilevel`]), worked out once from `pm` and kept in the image
    /// store, where every renderer reads it. Without `pm` (a frame
    /// that draws only kept pixels, as the canvas's quick fill does on its own renderer) only a
    /// kept answer is given, else `false`. The pixels are scanned outside the store's lock.
    fn image_bilevel(mut key: images::ImageKey, pm: Option<&Pixmap>, preserved_stencil: bool) -> bool {
        if preserved_stencil {
            key.tint = Some(images::Tint::OPAQUE);
        }
        if let Some(b) = images::store().kept_bilevel(&key) {
            return b;
        }
        let Some(pm) = pm else { return false };
        let b = if preserved_stencil { images::opaque_stencil_bilevel(pm) } else { images::bilevel(pm, false) };
        images::store().keep_bilevel(key, b);
        b
    }

    /// Whether every image of `stack` has binary coverage, including opaque members' source alpha
    /// ([`images::bilevel`]), worked out once for
    /// the stack ([`Self::stack_memo`]) and once per image's decoded pixels. `false`, not kept,
    /// with [`RenderOptions::kept_images_only`] for pixels not yet worked out, for pixels that
    /// can't be decoded now (but may be later), and for pixels whose scan is past the frame's
    /// budget ([`Self::charge_stack_work`]): then for the rest of the frame without looking again.
    fn stack_bilevel(&mut self, f: &Frame, stack: &crate::stacked::Stack) -> bool {
        let stamp = self.stamp;
        match self.stack_memo(stack).map(|m| (m.bilevel, m.deferred)) {
            Some((Some(b), _)) => return b,
            // Past the budget earlier in this frame: not looked at again until the next.
            Some((None, at)) if at == stamp => {
                self.stats.stacks_deferred += 1;
                return false;
            }
            _ => {}
        }
        let keys = self.stack_keys(f.doc, stack);
        let mut known = true;
        let mut all = true;
        for (i, n) in stack.members.iter().enumerate() {
            let NodeKind::Image(im) = &n.kind else { return false };
            let shown = f.doc.shown_image(n, im);
            let embedded = shows_embedded(f.doc, n.extras());
            let mut key = match keys.as_ref().and_then(|k| k.own.get(i)) {
                Some((k, _)) => Some(k.clone()),
                None => self.image_key(f.doc, &shown.key, shown.pixels.as_deref(), embedded, false).map(|(k, _)| k),
            };
            if let Some(k) = &mut key {
                k.tint = n.colorize_opaque().then_some(images::Tint::OPAQUE);
            }
            #[cfg(test)]
            {
                self.stack_bilevel_lookups += 1;
            }
            let bilevel = match key.as_ref().and_then(|k| self.bilevel.get_mut(k)) {
                Some(entry) => {
                    entry.1 = stamp;
                    Some(entry.0)
                }
                None if self.made_stacks_only => {
                    let undecodable = self.noted_undecodable(f.doc, &shown.key, shown.pixels.as_deref());
                    self.stats.stacks_deferred += usize::from(!undecodable);
                    undecodable.then_some(false)
                }
                None if f.opts.kept_images_only => None,
                None => match self.image_pixmap(f.doc, &shown.key, shown.pixels.as_deref(), embedded, false, false) {
                    Some((mut k, pm)) if self.charge_stack_work(u64::from(pm.width()) * u64::from(pm.height())) => {
                        let b = images::bilevel(&pm, n.colorize_opaque());
                        k.tint = n.colorize_opaque().then_some(images::Tint::OPAQUE);
                        self.bilevel.insert(k, (b, stamp));
                        Some(b)
                    }
                    Some(_) => {
                        self.stats.stacks_deferred += 1;
                        if self.rasterize_band.is_none()
                            && let Some(memo) = self.stack_memo(stack)
                        {
                            memo.deferred = stamp;
                        }
                        None
                    }
                    // Pixels that can never be had are not black and white; pixels with no room to
                    // be decoded now may be later, so the answer is not kept.
                    None if self.noted_undecodable(f.doc, &shown.key, shown.pixels.as_deref()) => Some(false),
                    None => None,
                },
            };
            match bilevel {
                Some(true) => {}
                Some(false) => {
                    all = false;
                    break;
                }
                None => {
                    known = false;
                    all = false;
                    break;
                }
            }
        }
        if known && let Some(memo) = self.stack_memo(stack) {
            memo.bilevel = Some(all);
        }
        all
    }

    /// The key of the decoded pixels of `shown`, the image of stack member `n`, and their size
    /// ([`Self::image_key`]); counted in tests.
    pub(crate) fn stack_member_key(
        &mut self,
        doc: &Document,
        n: &Node,
        shown: &vectorcraft_doc::ImageObject,
    ) -> Option<(images::ImageKey, (u16, u16))> {
        #[cfg(test)]
        {
            self.stack_member_keys += 1;
        }
        self.image_key(doc, &shown.key, shown.pixels.as_deref(), shows_embedded(doc, n.extras()), false)
    }

    /// Spend `work` (pixels read) of the frame's budget for making stacks' pixels
    /// ([`Self::stack_budget`]): `false`, spending nothing, when it would pass the budget and some
    /// was spent already or a Rasterize band is being drawn. Other draws admit the first work. A
    /// frame that draws only the stacks made ([`Self::set_made_stacks_only`]) spends nothing.
    pub(crate) fn charge_stack_work(&mut self, work: u64) -> bool {
        let past = (self.stack_work > 0 || self.rasterize_band.is_some()) && self.stack_work.saturating_add(work) > self.stack_budget;
        if past || self.made_stacks_only {
            self.rasterize_band = self.rasterize_band.map(|_| crate::RasterizeBand::WorkDenied);
            return false;
        }
        self.stack_work = self.stack_work.saturating_add(work);
        true
    }

    /// Name image `key` recoloured by `map` (its hash `hash`) as `derived` (the key the adjusted
    /// art's image takes): drawing `derived` draws the recoloured pixels, made when first drawn and
    /// kept with the decoded images. Names past a limit drop the art made with them too, so it is
    /// made again.
    pub(crate) fn adjusted_image(&mut self, key: &str, derived: String, hash: u64, map: &vectorcraft_effects::ColorMap) {
        if self.adjusts.contains_key(&derived) {
            return;
        }
        if self.adjusts.len() >= 1024 {
            self.adjusts.clear();
            self.fx_arts.clear();
        }
        self.adjusts.insert(derived, (key.to_string(), hash, map.clone()));
    }

    /// The pixels of image `key` (`own`, the pixels an image holds itself, a blob of `doc`, or a
    /// recoloured one named by [`Self::adjusted_image`]), or a greyscale copy of them, with their
    /// key in the shared store. With `embedded` ([`vectorcraft_doc::NodeExtras::embedded_profile`])
    /// a CMYK blob's inks, or those of a recoloured image's source, show through the profile it
    /// embeds ([`blob_key_with`]). `touch` marks them used there. An image that can't be decoded, or
    /// whose pixels `doc` doesn't hold, gives `None` and is counted in [`crate::decode_failures`].
    pub(crate) fn image_pixmap(
        &mut self,
        doc: &Document,
        key: &str,
        own: Option<&vectorcraft_doc::ImageBlob>,
        embedded: bool,
        grey: bool,
        touch: bool,
    ) -> Option<(images::ImageKey, Arc<Pixmap>)> {
        let (key, colour) = match own.or_else(|| doc.images.get(key)) {
            Some(blob) => blob_pixmap_with(blob, embedded, touch, self.threads)?,
            None => {
                let Some((src, hash, map)) = self.adjusts.get(key).cloned() else {
                    crate::paint::add_decode_failures(1);
                    return None;
                };
                let (src_key, src) = self.image_pixmap(doc, &src, None, embedded, false, touch)?;
                let key = images::ImageKey { adjust: Some(hash), ..src_key };
                match lookup(&key, touch) {
                    Some(pm) => (key, pm),
                    None => {
                        if !vectorcraft_effects::render_allowance::take_image(u64::from(src.width()) * u64::from(src.height())) {
                            return None;
                        }
                        let mut pm = (*src).clone();
                        let mut memo: HashMap<[u8; 4], [u8; 3]> = HashMap::new();
                        for px in pm.data_mut().iter_mut().filter(|p| p.a > 0) {
                            let a = px.a as u32;
                            let [r, g, b] = *memo.entry([px.r, px.g, px.b, px.a]).or_insert_with(|| {
                                // Premultiplied to straight, adjusted, then premultiplied again.
                                let straight = [px.r, px.g, px.b].map(|v| ((v as u32 * 255 + a / 2) / a).min(255) as u8);
                                map.apply_rgb8(straight).map(|v| ((v as u32 * a + 127) / 255) as u8)
                            });
                            (px.r, px.g, px.b) = (r, g, b);
                        }
                        let pm = images::store().insert(key.clone(), Arc::new(pm));
                        (key, pm)
                    }
                }
            }
        };
        if !grey {
            return Some((key, colour));
        }
        let key = images::ImageKey { grey: true, ..key };
        if let Some(p) = lookup(&key, touch) {
            return Some((key, p));
        }
        let mut pm = (*colour).clone();
        for px in pm.data_mut() {
            // The luma of premultiplied components is the premultiplied luma.
            let l = (0.2126 * px.r as f32 + 0.7152 * px.g as f32 + 0.0722 * px.b as f32 + 0.5) as u8;
            (px.r, px.g, px.b) = (l, l, l);
        }
        let pm = images::store().insert(key.clone(), Arc::new(pm));
        Some((key, pm))
    }

    /// The key [`Self::image_pixmap`] gives the pixels of image `key` (or `own`, `embedded`) and
    /// their size, without making or looking at them: `None` until the image has been decoded.
    fn image_key(
        &self,
        doc: &Document,
        key: &str,
        own: Option<&vectorcraft_doc::ImageBlob>,
        embedded: bool,
        grey: bool,
    ) -> Option<(images::ImageKey, (u16, u16))> {
        let (key, size) = match own.or_else(|| doc.images.get(key)) {
            Some(blob) => {
                let (key, _, size) = blob_key_with(blob, embedded);
                (key, size?)
            }
            None => {
                let (src, hash, _) = self.adjusts.get(key)?;
                let (src_key, size) = self.image_key(doc, src, None, embedded, false)?;
                (images::ImageKey { adjust: Some(*hash), ..src_key }, size)
            }
        };
        Some((if grey { images::ImageKey { grey: true, ..key } } else { key }, size))
    }

    /// The mip [`image_mip`] draws image `im` with through `m` (its inks shown as `embedded` says,
    /// [`Self::image_pixmap`]), in greyscale with `grey` (the outline view's) or colorized with
    /// `tint`, when the store holds the whole level or its visible tiles, marked used there;
    /// `None` when it draws the full pixels or the visible mip pixels are yet to be made.
    fn kept_mip(
        &mut self,
        f: &Frame,
        (im, area): (&vectorcraft_doc::ImageObject, Option<Area>),
        embedded: bool,
        grey: bool,
        tint: Option<images::Tint>,
        m: Affine,
    ) -> Option<Shown> {
        let (key, (w, h)) = self.image_key(f.doc, &im.key, im.pixels.as_deref(), embedded, grey)?;
        let key = shown_key(f, key, grey, tint);
        let level = mip_level(m, w, h);
        if level == 0 {
            return None;
        }
        kept_level(f, (im, area), &key, (w, h), level, true, &mut self.kept_tiles)
    }

    /// The pixels of image `im` (its inks shown as `embedded` says, [`Self::image_pixmap`]) that
    /// [`RenderOptions::kept_images_only`] draws through `m`, in greyscale with `grey` (the outline
    /// view's) or colorized with `tint`: of the mips the store holds, the one [`image_mip`] would
    /// draw, else the nearest finer one (the full pixels last), else the nearest coarser one. `None`
    /// when the store holds none. Nothing is marked used.
    fn nearest_kept(
        &mut self,
        f: &Frame,
        (im, area): (&vectorcraft_doc::ImageObject, Option<Area>),
        embedded: bool,
        grey: bool,
        tint: Option<images::Tint>,
        m: Affine,
    ) -> Option<Shown> {
        let (key, (w, h)) = self.image_key(f.doc, &im.key, im.pixels.as_deref(), embedded, grey)?;
        let key = shown_key(f, key, grey, tint);
        let level = mip_level(m, w, h);
        let shared = &mut self.kept_tiles;
        let at = |l: u8| kept_level(f, (im, area), &key, (w, h), l, false, shared);
        (0..=level).rev().chain(level + 1..=16).find_map(at)
    }

    /// Whether the shared store notes image `key` (or `own`), or the image an adjusted image is
    /// made from, as one whose pixels can't be decoded. Nothing is decoded.
    fn noted_undecodable(&self, doc: &Document, key: &str, own: Option<&vectorcraft_doc::ImageBlob>) -> bool {
        match own.or_else(|| doc.images.get(key)) {
            Some(blob) => {
                let content = blob_key(blob).0.content;
                images::store().is_undecodable(&content)
            }
            None => self.adjusts.get(key).is_some_and(|(src, ..)| self.noted_undecodable(doc, src, None)),
        }
    }
}

/// A mip's size and pixel spacing on the original unit image. Rounding the size up must
/// not stretch its averaging blocks; the image frame clips the last partial block.
#[derive(Clone, Copy)]
struct ImageLevel {
    size: (u32, u32),
    pixel: (f64, f64),
}

impl ImageLevel {
    fn new((w, h): (impl Into<u32>, impl Into<u32>), mip: u8) -> Self {
        let (w, h, side) = (w.into(), h.into(), 1u32 << mip);
        Self { size: (w.div_ceil(side), h.div_ceil(side)), pixel: (f64::from(side) / f64::from(w.max(1)), f64::from(side) / f64::from(h.max(1))) }
    }
}

/// Image pixels drawn from `at` of `level`, with the original averaging grid's spacing.
struct Shown {
    pm: Arc<Pixmap>,
    level: ImageLevel,
    at: (u32, u32),
}

impl Shown {
    fn mip(pm: Arc<Pixmap>, source: (u16, u16), mip: u8) -> Self {
        Self { pm, level: ImageLevel::new(source, mip), at: (0, 0) }
    }
}

/// All that shows of an image: `path`, in the coordinates of the image's object.
#[derive(Clone, Copy)]
struct Area<'a> {
    path: &'a BezPath,
    /// How far the path of a piece of a bent image reaches past the piece, along both axes each way
    /// ([`Renderer::piece_spread`]). 0 for any other image.
    spread: f64,
}

/// The part of one mip that is drawn: the tiles it lies in, and its own pixels.
struct Window {
    cols: [u32; 2],
    rows: [u32; 2],
    /// Its first pixel and its size, inside the tiles.
    at: (u32, u32),
    size: (u32, u32),
    /// It is for an area so small that each of an image's pieces would reach over many others: the
    /// pieces share pixels instead of each taking its own ([`visible_tiles`]).
    tiny: bool,
    level: ImageLevel,
}

impl Window {
    /// All the pixels of tiles `cols` × `rows` of `level`.
    fn of_tiles(cols: [u32; 2], rows: [u32; 2], level: ImageLevel) -> Self {
        let t = images::TILE;
        let side = |[first, last]: [u32; 2], n: u32| ((last + 1) * t).min(n) - first * t;
        let size = (side(cols, level.size.0), side(rows, level.size.1));
        Self { cols, rows, at: (cols[0] * t, rows[0] * t), size, tiny: false, level }
    }

    /// The tiles from its first or `other`'s to its last or `other`'s, a window of the same level.
    fn joined(&self, other: &Self) -> Self {
        let join = |a: [u32; 2], b: [u32; 2]| [a[0].min(b[0]), a[1].max(b[1])];
        Self::of_tiles(join(self.cols, other.cols), join(self.rows, other.rows), self.level)
    }

    /// The tiles, row by row.
    fn tiles(&self) -> impl Iterator<Item = (u32, u32)> {
        let ([c0, c1], [r0, r1]) = (self.cols, self.rows);
        (r0..=r1).flat_map(move |r| (c0..=c1).map(move |c| (c, r)))
    }

    /// An empty pixmap for its pixels.
    fn pixmap(&self) -> Pixmap {
        #[cfg(test)]
        images::WINDOW_PIXELS.with(|n| n.set(n.get() + self.size.0 as usize * self.size.1 as usize));
        Pixmap::new(self.size.0 as u16, self.size.1 as u16)
    }

    /// Copy what it shows of `tile`, the pixels of the tile at (`col`, `row`), into `out`
    /// ([`Self::pixmap`]).
    fn paste(&self, out: &mut Pixmap, tile: &Pixmap, (col, row): (u32, u32)) {
        let (x, y) = (col * images::TILE, row * images::TILE);
        let from = (self.at.0.saturating_sub(x) as usize, self.at.1.saturating_sub(y) as usize);
        let to = (x.saturating_sub(self.at.0) as usize, y.saturating_sub(self.at.1) as usize);
        images::paste(out, tile, from, to);
    }
}

/// The kept tiles in view of level `key`, put together for the tiny pieces of a bent image.
pub(crate) struct KeptTiles {
    key: images::ImageKey,
    /// The (column, row) of each tile in `pm`: the rest of `window` is clear.
    tiles: Vec<(u32, u32)>,
    window: Window,
    pm: Arc<Pixmap>,
}

/// A retained whole level or all its derived tiles that show ([`visible_tiles`]), without
/// decoding or conversion. Tiny areas ([`Window::tiny`]) are drawn only in a frame of kept
/// images (not `touch`), from `shared`, one for each level: made for the first of them and
/// again, larger, for one that needs other tiles.
fn kept_level(
    f: &Frame,
    (im, area): (&vectorcraft_doc::ImageObject, Option<Area>),
    key: &images::ImageKey,
    (w, h): (u16, u16),
    level: u8,
    touch: bool,
    shared: &mut Vec<KeptTiles>,
) -> Option<Shown> {
    let key = images::ImageKey { mip: level, ..key.clone() };
    if let Some(pm) = lookup(&key, touch) {
        return Some(Shown::mip(pm, (w, h), level));
    }
    let level = ImageLevel::new((w, h), level);
    let mut window = visible_tiles(f, im, area, level)?;
    let tiny = window.tiny;
    if tiny && touch {
        // A frame that makes pixels makes the whole level instead ([`in_view`]).
        return None;
    }
    let made = shared.iter().find(|made| tiny && made.key == key);
    if let Some(made) = made.filter(|made| window.tiles().all(|tile| made.tiles.contains(&tile))) {
        return Some(Shown { pm: made.pm.clone(), level, at: made.window.at });
    }
    // Retain every tile before allocating: nearest_kept probes finer levels on a miss,
    // whose windows can approach the source size. The Arcs also prevent eviction
    // between this availability check and assembly.
    let kept = |(col, row): (u32, u32)| {
        lookup(&images::ImageKey { tile: Some((col as u16, row as u16)), ..key.clone() }, touch).map(|tile| ((col, row), tile))
    };
    let mut tiles = window.tiles().map(kept).collect::<Option<Vec<_>>>()?;
    if tiny {
        // With its own tiles kept, those in view that are kept too: a full frame makes only the
        // tiles under the pieces it shows, and each piece places the view elsewhere in the image.
        window = visible_tiles(f, im, None, level)?;
        if let Some(made) = made {
            window = window.joined(&made.window);
        }
        let rest: Vec<_> = window.tiles().filter(|tile| tiles.iter().all(|(own, _)| own != tile)).filter_map(kept).collect();
        tiles.extend(rest);
    }
    let mut out = window.pixmap();
    #[cfg(test)]
    images::KEPT_WINDOW_PIXELS.with(|n| n.set(n.get() + out.data().len()));
    for (tile, pm) in &tiles {
        window.paste(&mut out, pm, *tile);
    }
    let (pm, at) = (Arc::new(out), window.at);
    if tiny {
        shared.retain(|made| made.key != key);
        shared.push(KeptTiles { key, tiles: tiles.into_iter().map(|(tile, _)| tile).collect(), window, pm: pm.clone() });
    }
    Some(Shown { pm, level, at })
}

/// Image pixels `pm` (kept as `key`) as [`Renderer::draw_image_in`] draws them: in greyscale with
/// `grey` (the outline view's) or colorized with `tint` as they are, else painted with the frame's
/// ink and shown through its Separations Preview plates. Kept with the images under
/// [`shown_key`], and marked used there. `None` when there isn't enough memory for the inks behind
/// them ([`ink::ink_image`], [`proof::plate_image`]).
fn shown_pixmap(
    f: &Frame,
    key: images::ImageKey,
    pm: Arc<Pixmap>,
    grey: bool,
    tint: Option<images::Tint>,
    blob: Option<&vectorcraft_doc::ImageBlob>,
) -> Option<Arc<Pixmap>> {
    let (key, pm) = match tint.clone() {
        Some(tint) => colorized_pixmap(key, &pm, tint),
        None => (key, pm),
    };
    // A colorized image is already in the frame's ink ([`image_tint`]), and with Separations
    // Preview each opaque sample has already been mapped to the visible plates.
    if grey || tint.is_some() {
        return Some(pm);
    }
    let (key, pm) = ink::ink_image(&key, &pm, f.ink, blob, true)?;
    match f.plates {
        Some(lut) => proof::plate_image(lut, &key, &pm, blob, true).map(|(_, pm)| pm),
        None => Some(pm),
    }
}

/// The tiles of the `w` × `h` image level (kept as `key`) in the frame's view, as a range
/// of columns and rows, when the pixels' colours are made again
/// ([`shown_pixmap`]: colorized, separated or proofed), more than one tile of them is made, and
/// some are out of view. `None` otherwise: all the pixels are made, as they are for a CMYK image's
/// own inks (made from the whole image's). With `area`, all that shows of the image,
/// the window is the part of those tiles under it. `None` too for a tiny area ([`Window::tiny`]):
/// the level is made whole, and its pieces share it.
fn in_view(
    f: &Frame,
    im: &vectorcraft_doc::ImageObject,
    area: Option<Area>,
    key: &images::ImageKey,
    level: ImageLevel,
    grey: bool,
    tint: Option<images::Tint>,
) -> Option<Window> {
    let (w, h) = level.size;
    let made = !grey && (tint.is_some() || ink::ink_key(key, f.ink) != *key || f.plates.is_some());
    if !made || (w <= images::TILE && h <= images::TILE) || ink::shows_own_inks(key) {
        return None;
    }
    let window = visible_tiles(f, im, None, level)?;
    let last_col = w.saturating_sub(1) / images::TILE;
    let last_row = h.saturating_sub(1) / images::TILE;
    // All of them in view: made whole, as without tiles.
    if window.cols == [0, last_col] && window.rows == [0, last_row] {
        return None;
    }
    if area.is_some() { visible_tiles(f, im, area, level).filter(|window| !window.tiny) } else { Some(window) }
}

/// The tiles in view, whole, including those of a whole level when every tile is in view.
/// Retained lookup uses these even when conversion would make the level whole.
///
/// With `area`, all that shows of the image, only the pixels in view under it, and the tiles
/// they lie in. A bent image draws each of its pieces this way, and the frame holds the pixels of
/// every piece until it is painted: all that is in view for each would take gigabytes.
///
/// The window is [`Window::tiny`] for an area only a few device pixels across of a much larger image,
/// without what a piece of a bent image is spread by ([`Area::spread`]): that is up to a few device
/// pixels itself, however small the piece.
/// `None` when the view has no finite place on the image.
fn visible_tiles(f: &Frame, im: &vectorcraft_doc::ImageObject, area: Option<Area>, level: ImageLevel) -> Option<Window> {
    let (w, h) = level.size;
    let to_level = (im.xf * Affine::scale_non_uniform(im.width as f64 * level.pixel.0, im.height as f64 * level.pixel.1)).inverse();
    let v = f.visible;
    let corners = [(v.x0, v.y0), (v.x1, v.y0), (v.x1, v.y1), (v.x0, v.y1)].map(|c| to_level * craft_geom::Point::from(c));
    let (x0, x1) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)));
    let (y0, y1) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.y), b.max(p.y)));
    if ![x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    // The first and last pixel of a side of `n` from `lo` to `hi`, inside it.
    let pixels = |lo: f64, hi: f64, n: u32| [lo, hi].map(|v| v.clamp(0.0, f64::from(n.saturating_sub(1))) as u32);
    // The view in the level's pixels, a couple wider for smoothing at its edge.
    let (mut xs, mut ys) = (pixels(x0 - 2.0, x1 + 2.0, w), pixels(y0 - 2.0, y1 + 2.0, h));
    let mut tiny = false;
    if let Some(Area { path, spread }) = area {
        let mut under = (to_level * path).bounding_box();
        // A device pixel the area only touches is sampled at its center, outside the area.
        let [a, b, c, d, _, _] = (to_level * f.view.inverse()).as_coeffs();
        let (px, py) = (a.abs() + c.abs(), b.abs() + d.abs());
        let finite = px.is_finite() && py.is_finite() && under.is_finite();
        // With over 16 of the level's pixels to a device pixel, an area under 4 device pixels across.
        let small = |px: f64, side: f64| px > 16.0 && px * 4.0 > side;
        let [a, b, c, d, _, _] = to_level.as_coeffs();
        // Never past the middle of the area.
        let spread_by = |scale: f64, side: f64| (spread * scale).min(side / 2.0).max(0.0);
        let own = under.inflate(-spread_by(a.abs() + c.abs(), under.width()), -spread_by(b.abs() + d.abs(), under.height()));
        tiny = !finite || small(px, own.width()) || small(py, own.height());
        // The tiles under a tiny area alone: the ones a full frame made for it, zoomed in, where a
        // piece is spread by less of the image.
        let (px, py) = if tiny { (0.0, 0.0) } else { (px, py) };
        if tiny {
            under = own;
        }
        if finite {
            // An area out of view keeps a pixel at the view's edge.
            let within = |[lo, hi]: [u32; 2], [first, last]: [u32; 2]| [lo.clamp(first, last), hi.clamp(first, last)];
            xs = within(pixels(under.x0 - px - 2.0, under.x1 + px + 2.0, w), xs);
            ys = within(pixels(under.y0 - py - 2.0, under.y1 + py + 2.0, h), ys);
        }
    }
    let t = images::TILE;
    let (cols, rows) = (xs.map(|v| v / t), ys.map(|v| v / t));
    if area.is_none() {
        return Some(Window::of_tiles(cols, rows, level));
    }
    Some(Window { cols, rows, at: (xs[0], ys[0]), size: (xs[1] - xs[0] + 1, ys[1] - ys[0] + 1), tiny, level })
}

/// Convert opaque samples before averaging, only under the visible mip tiles. Tile boundaries
/// in mip coordinates align with source averaging blocks, including the last partial block.
fn opaque_mip(key: images::ImageKey, pm: Arc<Pixmap>, tint: images::Tint, level: u8, window: Option<Window>) -> Option<Shown> {
    let source = (pm.width(), pm.height());
    let key = images::ImageKey { tint: Some(tint.clone()), mip: level, ..key };
    if let Some(whole) = lookup(&key, true) {
        return Some(Shown::mip(whole, source, level));
    }
    let Some(window) = window else {
        let made = images::stacked(&[pm], &[tint], level)?.pop()?;
        return Some(Shown::mip(images::store().insert(key, Arc::new(made)), source, level));
    };
    let side = 1u32 << level;
    let (w, h) = (u32::from(pm.width()), u32::from(pm.height()));
    let t = images::TILE;
    let mut out = window.pixmap();
    for (col, row) in window.tiles() {
        let tile_key = images::ImageKey { tile: Some((col as u16, row as u16)), ..key.clone() };
        let tile = lookup(&tile_key, true).or_else(|| {
            let (x, y) = (col * t * side, row * t * side);
            let made = images::stacked_region(
                std::slice::from_ref(&pm),
                std::slice::from_ref(&tint),
                level,
                (x, y, (t * side).min(w - x), (t * side).min(h - y)),
            )?
            .pop()?;
            Some(images::store().insert(tile_key, Arc::new(made)))
        })?;
        window.paste(&mut out, &tile, (col, row));
    }
    Some(Shown { pm: Arc::new(out), level: window.level, at: window.at })
}

/// The pixels of `window` of image pixels `pm` (kept as `key`) as [`shown_pixmap`] makes them, in
/// one pixmap. Each tile they lie in is made and kept on its own ([`images::ImageKey::tile`]).
fn window_pixmap(
    f: &Frame,
    key: &images::ImageKey,
    pm: &Pixmap,
    window: Window,
    grey: bool,
    tint: Option<images::Tint>,
    blob: Option<&vectorcraft_doc::ImageBlob>,
) -> Shown {
    let (w, h) = (u32::from(pm.width()), u32::from(pm.height()));
    let t = images::TILE;
    let mut out = window.pixmap();
    for (col, row) in window.tiles() {
        let tile_key = images::ImageKey { tile: Some((col as u16, row as u16)), ..key.clone() };
        let (x, y) = (col * t, row * t);
        let made = lookup(&shown_key(f, tile_key.clone(), grey, tint.clone()), true).or_else(|| {
            let part = images::crop(pm, x, y, t.min(w - x), t.min(h - y))?;
            shown_pixmap(f, tile_key, Arc::new(part), grey, tint.clone(), blob)
        });
        if let Some(made) = made {
            window.paste(&mut out, &made, (col, row));
        }
    }
    Shown { pm: Arc::new(out), level: window.level, at: window.at }
}

/// What shows of image `im`, drawn through `m` (unit square → device pixels), when it is kept at
/// reduced size ([`crate::paint::drawn_in_tiles`]) and drawn larger than that: the tiles in view of its
/// file's own pixels, with `mips` halved as [`mip_level`] says, each kept on its own. Those that aren't
/// kept are read from the file in one pass. `None` to draw the copy of reduced size instead: for any
/// other image, where that copy is as fine as the device pixels, for a tiny area, when there is no room
/// for the tiles or they can't be read, and with [`RenderOptions::kept_images_only`] when one of them
/// isn't kept. `Some(None)` after a cancel or when the preview read finds an undecodable image.
///
/// [`RenderOptions::kept_images_only`]: crate::RenderOptions::kept_images_only
fn file_tiles(
    f: &Frame,
    (im, area): (&vectorcraft_doc::ImageObject, Option<Area>),
    embedded: bool,
    tint: Option<&images::Tint>,
    m: Affine,
    mips: bool,
    threads: u16,
) -> Option<Option<Shown>> {
    let blob = f.doc.image_blob(im)?;
    let (key, _, size) = blob_key_with(blob, embedded);
    // Decoded at its own size.
    if size.is_some_and(|(w, h)| (u32::from(w), u32::from(h)) == (im.width, im.height)) {
        return None;
    }
    let crate::paint::Tiled { size: (w, h), reduced: (rw, rh), copy_bytes } = crate::paint::tiled_sizes(&blob.bytes)?;
    let level = mip_level(m, w, h);
    if (u64::from(rw) << level) >= u64::from(w) && (u64::from(rh) << level) >= u64::from(h) {
        return None;
    }
    let mip = if mips { level } else { 0 };
    let window = visible_tiles(f, im, area, ImageLevel::new((w, h), mip)).filter(|window| !window.tiny)?;
    let most = u32::from(u16::MAX);
    if window.size.0 > most || window.size.1 > most || window.cols[1] > most || window.rows[1] > most {
        return None;
    }
    let tiles = Window::of_tiles(window.cols, window.rows, window.level);
    let bytes = |(w, h)| u64::from(w) * u64::from(h) * 4;
    let tile_bytes = bytes((tiles.size.0.min(images::TILE), tiles.size.1.min(images::TILE)));
    let window_bytes = bytes(tiles.size) + bytes(window.size);
    let room = crate::paint::decode_room();
    if window_bytes > room || images::store().is_undecodable(&key.content) {
        return None;
    }
    // An opaque tint is applied to the file's pixels before they are averaged, any other to the tiles.
    let early = tint.filter(|t| t.paper.is_some());
    let read_key =
        |(col, row): (u32, u32)| images::ImageKey { tint: early.cloned(), mip, tile: Some((col as u16, row as u16)), own_grid: true, ..key.clone() };
    let keep = !f.opts.kept_images_only;
    // Where there is room for it, beside the table of a tint; the tiles are drawn without it too.
    let previews = keep && f.opts.image_mips && size.is_none() && copy_bytes.saturating_add(256 * 3 * 4) <= crate::paint::decode_room();
    let preview_failures = previews.then(crate::paint::DecodeMark::now);
    if previews && preview_blocks_tiles(&key.content, || keep_preview(f, im, blob, embedded, tint, threads)) {
        return Some(None);
    }
    let mut tiles: Vec<_> = window.tiles().map(|tile| (tile, lookup(&shown_key(f, read_key(tile), false, tint.cloned()), keep))).collect();
    if tiles.iter().any(|(_, shown)| shown.is_none()) {
        if !keep || tile_bytes * tile_conversion_copies(f, tint) > room - window_bytes {
            return None;
        }
        // Held here until they are drawn, in case the store drops some for the others.
        let mut read: HashMap<(u32, u32), Arc<Pixmap>> = HashMap::new();
        let mut missing = Vec::new();
        for (tile, _) in tiles.iter().filter(|(_, shown)| shown.is_none()) {
            match lookup(&read_key(*tile), true) {
                Some(pm) => {
                    read.insert(*tile, pm);
                }
                None => missing.push(*tile),
            }
        }
        if !missing.is_empty() {
            let Some(made) = crate::paint::decode_tiles(&blob.bytes, mip, &missing, early) else {
                return vectorcraft_doc::cancel::is_cancelled().then_some(None);
            };
            for (tile, pm) in missing.into_iter().zip(made) {
                read.insert(tile, images::store().insert(read_key(tile), Arc::new(pm)));
            }
        }
        for (tile, shown) in tiles.iter_mut().filter(|(_, shown)| shown.is_none()) {
            let pm = read.remove(tile)?;
            *shown = if early.is_some() { Some(pm) } else { shown_pixmap(f, read_key(*tile), pm, false, tint.cloned(), Some(blob)) };
        }
    }
    let mut out = window.pixmap();
    for (tile, shown) in tiles {
        window.paste(&mut out, &*shown?, tile);
    }
    if let Some(failures) = preview_failures {
        failures.restore();
    }
    let pm = Arc::new(out);
    images::store().note_window(&pm);
    Some(Some(Shown { pm, level: window.level, at: window.at }))
}

/// The extra pixmaps held at once while one file tile is converted.
fn tile_conversion_copies(f: &Frame, tint: Option<&images::Tint>) -> u64 {
    if let Some(tint) = tint {
        return u64::from(tint.paper.is_none());
    }
    let ink = f.ink;
    let copies = match ink {
        Ink::Display | Ink::RichBlack | Ink::Proofed(_) => 0,
        Ink::Cmy | Ink::K => 2,
        _ => 1,
    };
    copies.max(u64::from(f.plates.is_some()) + u64::from(copies > 0))
}

/// A failed preview stops tile reads after a cancel or a permanent decode failure.
fn preview_blocks_tiles(content: &str, keep: impl FnOnce() -> bool) -> bool {
    !keep() && (vectorcraft_doc::cancel::is_cancelled() || images::store().is_undecodable(content))
}

/// Whether all pixels of image `im`, drawn from tiles of its file ([`file_tiles`]), are black and white
/// once colorized ([`crate::paint::rows_bilevel`]), worked out once and kept as
/// [`Renderer::image_bilevel`] keeps it. A frame that draws only kept pixels uses a kept answer, else
/// `false`.
fn file_bilevel(f: &Frame, im: &vectorcraft_doc::ImageObject, embedded: bool, preserved_stencil: bool) -> bool {
    let Some(blob) = f.doc.image_blob(im) else { return false };
    let (key, _, _) = blob_key_with(blob, embedded);
    let key = images::ImageKey { own_grid: true, tint: preserved_stencil.then_some(images::Tint::OPAQUE), ..key };
    let kept = images::store().kept_bilevel(&key);
    if kept.is_some() || f.opts.kept_images_only {
        return kept.unwrap_or(false);
    }
    let Some(bilevel) = crate::paint::rows_bilevel(&blob.bytes, preserved_stencil) else { return false };
    images::store().keep_bilevel(key, bilevel);
    bilevel
}

/// The most pixels of a side of the copy [`keep_preview`] keeps.
const PREVIEW: f64 = 2048.0;

/// Keep image `im` (`blob`) at reduced size, and a copy of that at most [`PREVIEW`] pixels a side as the
/// frame shows it, for the frames that draw only kept images ([`Renderer::nearest_kept`]) until the tiles
/// in their view are read. Whether the image could be decoded.
fn keep_preview(
    f: &Frame,
    im: &vectorcraft_doc::ImageObject,
    blob: &vectorcraft_doc::ImageBlob,
    embedded: bool,
    tint: Option<&images::Tint>,
    threads: u16,
) -> bool {
    let opaque = tint.and_then(|t| reduced_opaque(f.doc, im, embedded, t));
    let late = tint.filter(|_| opaque.is_none());
    let Some((key, pm)) = opaque.unwrap_or_else(|| blob_pixmap_with(blob, embedded, true, threads)) else { return false };
    let (w, h) = (f64::from(pm.width()), f64::from(pm.height()));
    let scale = PREVIEW / w.max(h);
    let drawn = key.tint.is_some();
    let (key, pm) = image_mip(key, pm, Affine::scale_non_uniform(w * scale, h * scale));
    if !drawn {
        let _kept = shown_pixmap(f, key, pm, false, late.cloned(), Some(blob));
    }
    true
}

/// The key [`Renderer::draw_image_in`] gives the pixels it draws of image pixels `key`: in
/// greyscale with `grey` (the outline view's) or colorized with `tint` as they are, else painted
/// with the frame's ink and shown through its Separations Preview plates.
fn shown_key(f: &Frame, key: images::ImageKey, grey: bool, tint: Option<images::Tint>) -> images::ImageKey {
    let key = images::ImageKey { tint: tint.clone(), ..key };
    if grey || tint.is_some() {
        return key;
    }
    let key = ink::ink_key(&key, f.ink);
    match f.plates {
        Some(lut) => images::ImageKey { plates: lut.generation, ..key },
        None => key,
    }
}

/// Image pixels `pm` (kept as `key`) colorized with `tint` ([`images::colorized`]), kept with the
/// images and marked used there, and their key.
fn colorized_pixmap(key: images::ImageKey, pm: &Pixmap, tint: images::Tint) -> (images::ImageKey, Arc<Pixmap>) {
    let key = images::ImageKey { tint: Some(tint.clone()), ..key };
    if let Some(p) = lookup(&key, true) {
        return (key, p);
    }
    let pm = images::store().insert(key.clone(), Arc::new(images::colorized(pm, tint)));
    (key, pm)
}

type DecodedTint = (images::ImageKey, Arc<Pixmap>);

/// A large opaque image must convert source samples while the decoder still has them.
/// `None` leaves ordinary decoding in charge; an inner failure is never retried as grayscale.
fn reduced_opaque(doc: &Document, im: &vectorcraft_doc::ImageObject, embedded: bool, tint: &images::Tint) -> Option<Option<DecodedTint>> {
    let blob = doc.image_blob(im)?;
    if tint.paper.is_none() || crate::paint::reduced_size(&blob.bytes).is_none() {
        return None;
    }
    let (key, _, _) = blob_key_with(blob, embedded);
    let key = images::ImageKey { tint: Some(tint.clone()), ..key };
    Some((|| {
        if let Some(pm) = lookup(&key, true) {
            images::remember_size(blob, (pm.width(), pm.height()));
            return Some((key, pm));
        }
        if images::store().is_undecodable(&key.content) {
            crate::paint::add_decode_failures(1);
            return None;
        }
        let pm = match crate::paint::decode_reduced_tinted(&blob.bytes, tint) {
            Ok(pm) => pm,
            Err(why) => {
                crate::paint::note_undecoded(&key, why);
                return None;
            }
        };
        images::remember_size(blob, (pm.width(), pm.height()));
        Some((key.clone(), images::store().insert(key, Arc::new(pm))))
    })())
}
