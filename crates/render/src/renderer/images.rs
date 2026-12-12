use super::{
    Affine, Arc, BezPath, Document, FillRule, Frame, HashMap, Ink, Node, NodeKind, Pixmap, Rect, RenderContext, Renderer, Shape, blob_key,
    blob_key_with, blob_pixmap_with, fill_rule, image_mip, ink, lookup, mip_level, peniko, proof, vello_cpu,
};
use craft_geom::Point;
use vello_cpu::peniko::{BlendMode, Compose, Mix};

use crate::images;

/// The color image node `n` of `doc` is colorized with ([`vectorcraft_doc::NodeExtras::colorize`]),
/// if it is and its pixels take it ([`vectorcraft_doc::ImageBlob::takes_colorize`]), as `ink`
/// paints it: the display color, or on an ink plane the color's own inks, as a fill of that color
/// paints them. An opaque colorized image ([`Node::colorize_opaque`]) also has paper white as `ink`
/// paints it.
pub(crate) fn image_tint(doc: &Document, n: &Node, ink: Ink) -> Option<images::Tint> {
    let c = n.extras().colorize.as_deref()?.color()?;
    if let NodeKind::Image(im) = &n.kind
        && doc.image_blob(&doc.shown_image(n, im)).is_some_and(|b| !b.takes_colorize())
    {
        return None;
    }
    let rgb = |c: &vectorcraft_color::Color| ink.rgb(c).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Some(images::Tint {
        rgb: rgb(&c),
        paper: n.colorize_opaque().then(|| (c.into(), ink, ink::display_lut().1, vectorcraft_color::cms::profiles_generation())),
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
            let layer = |ctx: &mut RenderContext, compose: Compose| {
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, Some(BlendMode::new(Mix::Normal, compose)), None, None, None);
            };
            // The pieces along the edges reach past the corners: the corners clip them.
            ctx.set_transform(f.view);
            ctx.push_layer(Some(edge), Some(BlendMode::new(Mix::Normal, Compose::SrcOver)), None, None, None);
            for piece in vectorcraft_doc::image_quad::distorted_pieces(&art) {
                let Some([clip, image]) = piece.children().map(Vec::as_slice) else { continue };
                let (NodeKind::Path { path, .. }, NodeKind::Image(im)) = (&clip.kind, &image.kind) else { continue };
                let region = (path.to_bezpath(), FillRule::NonZero);
                layer(ctx, Compose::DestOut);
                ctx.set_transform(f.view);
                ctx.set_paint(f.ink.fixed([255, 255, 255, 255]));
                ctx.set_fill_rule(fill_rule(region.1));
                ctx.fill_path(&region.0);
                ctx.pop_layer();
                layer(ctx, Compose::Plus);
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
    /// [`vectorcraft_doc::NodeExtras::pixelated`] without smoothing, with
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
        let (pixelated, embedded) = (extras.pixelated, extras.embedded_profile);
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
        let (stacked, hard) = match (stack, tint) {
            (Some(stack), Some(_)) if mip_level(unit, side(im.width), side(im.height)) == 0 => (None, self.stack_bilevel(f, &stack)),
            (Some(stack), Some(t)) => (self.stacked_pixmap(f, &stack, t, unit), false),
            _ => (None, false),
        };
        // With `kept_images_only`, an image still to be decoded: it draws as a light box, not as
        // an undecoded image.
        let mut pending = false;
        let shown = if let Some(pm) = stacked {
            Some(Shown::whole(pm))
        } else if outline && !self.shows_outline_images(f) {
            None
        } else if f.opts.kept_images_only {
            let kept = self.nearest_kept(f, im, embedded, outline, tint, unit);
            pending = kept.is_none() && !self.noted_undecodable(f.doc, &im.key, im.pixels.as_deref());
            if pending {
                // Not decoded: a light box where the image will be, as a placed document's
                // bitmap shows while it is made (`placed_document`).
                ctx.set_paint(f.ink.fixed([128, 128, 128, 40]));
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
            kept.map(Shown::whole)
        } else if let Some(pm) = mips.then(|| self.kept_mip(f, im, embedded, outline, tint, unit)).flatten() {
            Some(Shown::whole(pm))
        } else {
            self.image_pixmap(f.doc, &im.key, im.pixels.as_deref(), embedded, outline, !mips).and_then(|(key, pm)| {
                let level = mip_level(unit, pm.width(), pm.height());
                if let Some(tint) = tint.filter(|t| mips && level > 0 && t.paper.is_some()) {
                    // Opaque tint curves can be nonlinear: convert source samples before
                    // averaging, exactly as in a stack, without a full-size converted copy.
                    let key = images::ImageKey { tint: Some(tint), mip: level, ..key };
                    let pm = lookup(&key, true).or_else(|| {
                        let pm = images::stacked(&[pm], &[tint], level)?.pop()?;
                        Some(images::store().insert(key, Arc::new(pm)))
                    })?;
                    return Some(Shown::whole(pm));
                }
                // Shrunk first, so what is made of the pixels below is made of the ones drawn: a
                // 141-megapixel photo is separated at the size it shows, not at its own (#4155).
                let (key, pm) = if mips { image_mip(key, pm, unit) } else { (key, pm) };
                let blob = f.doc.image_blob(im);
                // Zoomed in on it, only the tiles in view.
                if let Some(window) = in_view(f, im, &key, &pm, outline, tint) {
                    return Some(window_pixmap(f, &key, &pm, window, outline, tint, blob));
                }
                Some(Shown::whole(shown_pixmap(f, key, pm, outline, tint, blob)))
            })
        };
        if let Some(Shown { pm, level: (lw, lh), at: (ax, ay) }) = shown {
            // The pixels drawn are `pm`, from (`ax`, `ay`) of the `lw`×`lh` pixels of the level.
            let sx = im.width as f64 / f64::from(lw.max(1));
            let sy = im.height as f64 / f64::from(lh.max(1));
            let drawn = Affine::scale_non_uniform(sx, sy) * Affine::translate((f64::from(ax), f64::from(ay)));
            let part = Rect::new(
                f64::from(ax) * sx,
                f64::from(ay) * sy,
                f64::from(ax + u32::from(pm.width())) * sx,
                f64::from(ay + u32::from(pm.height())) * sy,
            )
            .intersect(rect);
            let quality = if f.opts.smooth_images && !pixelated && !hard { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
            let sampler = peniko::ImageSampler { quality, ..Default::default() };
            ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pm), sampler });
            match area {
                Some((bp, rule)) => {
                    ctx.set_transform(f.view);
                    ctx.set_paint_transform(im.xf * drawn);
                    ctx.set_fill_rule(fill_rule(*rule));
                    ctx.fill_path(bp);
                }
                None => {
                    ctx.set_transform(f.view * im.xf);
                    ctx.set_paint_transform(drawn);
                    ctx.fill_rect(&part);
                }
            }
            ctx.reset_paint_transform();
            // A dimmed layer's images: white over them, so they show at that opacity on paper.
            if let Some(dim) = self.dim_images.filter(|d| *d < 1.0 && !outline) {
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
        ctx.set_paint(f.ink.fixed([128, 128, 128, 40]));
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
    fn stacked_pixmap(&mut self, f: &Frame, stack: &crate::stacked::Stack, tint: images::Tint, m: Affine) -> Option<Arc<Pixmap>> {
        let key = |keys: &crate::stacked::StackKeys, at: usize, tint: images::Tint, level: u8| {
            let ((own, _), above) = (keys.own.get(at)?, keys.above.get(at)?);
            Some(images::ImageKey { tint: Some(tint), mip: level, stack: *above, ..own.clone() })
        };
        // Kept: found by the keys of the decoded pixels, without decoding or touching them.
        let mut charged = false;
        if let Some(keys) = self.stack_keys(f.doc, stack) {
            let &(_, (w, h)) = keys.own.get(stack.at)?;
            let level = mip_level(m, w, h).max(1);
            if f.opts.kept_images_only {
                let s = images::store();
                return (1..=level).rev().chain(level + 1..=16).find_map(|l| s.peek(&key(&keys, stack.at, tint, l)?));
            }
            if let Some(pm) = lookup(&key(&keys, stack.at, tint, level)?, true) {
                return Some(pm);
            }
            // Past the budget, nothing is decoded either.
            if !self.charge_stack_work(u64::from(w) * u64::from(h) * keys.own.len() as u64) {
                self.stats.stacks_deferred += 1;
                return None;
            }
            charged = true;
        } else if f.opts.kept_images_only {
            return None;
        }
        let doc = f.doc;
        let (mut own, mut pixels, mut tints) = (Vec::new(), Vec::new(), Vec::new());
        for n in stack.members.iter() {
            let NodeKind::Image(im) = &n.kind else { return None };
            let shown = doc.shown_image(n, im);
            let (mut k, pm) = self.image_pixmap(doc, &shown.key, shown.pixels.as_deref(), n.extras().embedded_profile, false, true)?;
            k.tint = n.colorize_opaque().then_some(images::Tint::OPAQUE);
            own.push((k, (pm.width(), pm.height())));
            pixels.push(pm);
            let tint = image_tint(doc, n, f.ink)?;
            tints.push(tint);
        }
        let keys = crate::stacked::StackKeys::new(own);
        let &(_, (w, h)) = keys.own.get(stack.at)?;
        let level = mip_level(m, w, h).max(1);
        let wanted = key(&keys, stack.at, tint, level)?;
        if let Some(pm) = lookup(&wanted, true) {
            return Some(pm);
        }
        let work = u64::from(w) * u64::from(h) * pixels.len() as u64;
        if !charged && !self.charge_stack_work(work) {
            self.stats.stacks_deferred += 1;
            return None;
        }
        let mut made = None;
        for (at, pm) in images::stacked(&pixels, &tints, level)?.into_iter().enumerate() {
            let Some(&tint) = tints.get(at) else { continue };
            let Some(k) = key(&keys, at, tint, level) else { continue };
            let pm = images::store().insert(k.clone(), Arc::new(pm));
            if k == wanted {
                made = Some(pm);
            }
        }
        made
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
            let embedded = n.extras().embedded_profile;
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
                        if let Some(memo) = self.stack_memo(stack) {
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
        self.image_key(doc, &shown.key, shown.pixels.as_deref(), n.extras().embedded_profile, false)
    }

    /// Spend `work` (pixels read) of the frame's budget for making stacks' pixels
    /// ([`Self::stack_budget`]): `false`, spending nothing, when it would pass the budget and some
    /// was spent already. The first work of a frame is always done, so every frame makes some.
    fn charge_stack_work(&mut self, work: u64) -> bool {
        if self.stack_work > 0 && self.stack_work.saturating_add(work) > self.stack_budget {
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
    /// embeds ([`blob_key_with`]). `touch` marks them used there.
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
            Some(blob) => blob_pixmap_with(blob, embedded, touch)?,
            None => {
                let (src, hash, map) = self.adjusts.get(key)?.clone();
                let (src_key, src) = self.image_pixmap(doc, &src, None, embedded, false, touch)?;
                let key = images::ImageKey { adjust: Some(hash), ..src_key };
                match lookup(&key, touch) {
                    Some(pm) => (key, pm),
                    None => {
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
    /// `tint`, when the store holds it, marked used there; `None` when it draws the full pixels or
    /// the mip is yet to be made.
    fn kept_mip(
        &self,
        f: &Frame,
        im: &vectorcraft_doc::ImageObject,
        embedded: bool,
        grey: bool,
        tint: Option<images::Tint>,
        m: Affine,
    ) -> Option<Arc<Pixmap>> {
        let (key, (w, h)) = self.image_key(f.doc, &im.key, im.pixels.as_deref(), embedded, grey)?;
        let key = shown_key(f, key, grey, tint);
        let level = mip_level(m, w, h);
        if level == 0 {
            return None;
        }
        images::store().get(&images::ImageKey { mip: level, ..key })
    }

    /// The pixels of image `im` (its inks shown as `embedded` says, [`Self::image_pixmap`]) that
    /// [`RenderOptions::kept_images_only`] draws through `m`, in greyscale with `grey` (the outline
    /// view's) or colorized with `tint`: of the mips the store holds, the one [`image_mip`] would
    /// draw, else the nearest finer one (the full pixels last), else the nearest coarser one. `None`
    /// when the store holds none. Nothing is marked used.
    fn nearest_kept(
        &self,
        f: &Frame,
        im: &vectorcraft_doc::ImageObject,
        embedded: bool,
        grey: bool,
        tint: Option<images::Tint>,
        m: Affine,
    ) -> Option<Arc<Pixmap>> {
        let (key, (w, h)) = self.image_key(f.doc, &im.key, im.pixels.as_deref(), embedded, grey)?;
        let key = shown_key(f, key, grey, tint);
        let level = mip_level(m, w, h);
        let s = images::store();
        let at = |l: u8| s.peek(&images::ImageKey { mip: l, ..key.clone() });
        (0..=level).rev().find_map(at).or_else(|| (level + 1..=16).find_map(at))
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

/// Image pixels [`Renderer::draw_image_in`] draws: `pm`, from (`at`) of the `level` pixels of the
/// mip drawn (all of them, or the tiles in view).
struct Shown {
    pm: Arc<Pixmap>,
    level: (u32, u32),
    at: (u32, u32),
}

impl Shown {
    /// All of the pixels of a level.
    fn whole(pm: Arc<Pixmap>) -> Self {
        let level = (u32::from(pm.width()), u32::from(pm.height()));
        Self { pm, level, at: (0, 0) }
    }
}

/// Image pixels `pm` (kept as `key`) as [`Renderer::draw_image_in`] draws them: in greyscale with
/// `grey` (the outline view's) or colorized with `tint` as they are, else painted with the frame's
/// ink and shown through its Separations Preview plates. Kept with the images under
/// [`shown_key`], and marked used there.
fn shown_pixmap(
    f: &Frame,
    key: images::ImageKey,
    pm: Arc<Pixmap>,
    grey: bool,
    tint: Option<images::Tint>,
    blob: Option<&vectorcraft_doc::ImageBlob>,
) -> Arc<Pixmap> {
    let (key, pm) = match tint {
        Some(tint) => colorized_pixmap(key, &pm, tint),
        None => (key, pm),
    };
    // A colorized image is already in the frame's ink ([`image_tint`]), and with Separations
    // Preview its color is already the visible plates' (`proof::prepare`).
    if grey || tint.is_some() {
        return pm;
    }
    let (key, pm) = ink::ink_image(&key, &pm, f.ink, blob, true);
    match f.plates {
        Some(lut) => proof::plate_image(lut, &key, &pm, blob, true).1,
        None => pm,
    }
}

/// The tiles of image pixels `pm` (kept as `key`, the level of image `im` drawn) in the frame's
/// view, as a range of columns and rows, when the pixels' colours are made again
/// ([`shown_pixmap`]: colorized, separated or proofed), more than one tile of them is made, and
/// some are out of view. `None` otherwise: all the pixels are made, as they are for a CMYK image's
/// own inks (made from the whole image's).
fn in_view(
    f: &Frame,
    im: &vectorcraft_doc::ImageObject,
    key: &images::ImageKey,
    pm: &Pixmap,
    grey: bool,
    tint: Option<images::Tint>,
) -> Option<([u32; 2], [u32; 2])> {
    let made = !grey && (tint.is_some() || ink::ink_key(key, f.ink) != *key || f.plates.is_some());
    let (w, h) = (u32::from(pm.width()), u32::from(pm.height()));
    if !made || (w <= images::TILE && h <= images::TILE) || ink::shows_own_inks(key) {
        return None;
    }
    // The view in the level's pixels, a couple wider for smoothing at its edge.
    let to_level = (im.xf * Affine::scale_non_uniform(im.width as f64 / f64::from(w), im.height as f64 / f64::from(h))).inverse();
    let v = f.visible;
    let corners = [(v.x0, v.y0), (v.x1, v.y0), (v.x1, v.y1), (v.x0, v.y1)].map(|c| to_level * craft_geom::Point::from(c));
    let (x0, x1) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)));
    let (y0, y1) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.y), b.max(p.y)));
    if ![x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let tiles = |lo: f64, hi: f64, n: u32| {
        let last = n.saturating_sub(1) / images::TILE;
        let at = |v: f64| ((v.clamp(0.0, f64::from(n.saturating_sub(1))) as u32) / images::TILE).min(last);
        ([at(lo - 2.0), at(hi + 2.0)], last)
    };
    let ((cols, last_col), (rows, last_row)) = (tiles(x0, x1, w), tiles(y0, y1, h));
    // All of them in view: made whole, as without tiles.
    (cols != [0, last_col] || rows != [0, last_row]).then_some((cols, rows))
}

/// The tiles `cols` × `rows` of image pixels `pm` (kept as `key`) as [`shown_pixmap`] makes them,
/// each made and kept on its own ([`images::ImageKey::tile`]), in one pixmap.
fn window_pixmap(
    f: &Frame,
    key: &images::ImageKey,
    pm: &Pixmap,
    (cols, rows): ([u32; 2], [u32; 2]),
    grey: bool,
    tint: Option<images::Tint>,
    blob: Option<&vectorcraft_doc::ImageBlob>,
) -> Shown {
    let (w, h) = (u32::from(pm.width()), u32::from(pm.height()));
    let t = images::TILE;
    let at = (cols[0] * t, rows[0] * t);
    let size = (((cols[1] + 1) * t).min(w) - at.0, ((rows[1] + 1) * t).min(h) - at.1);
    let mut window = Pixmap::new(size.0 as u16, size.1 as u16);
    for (col, row) in (rows[0]..=rows[1]).flat_map(|r| (cols[0]..=cols[1]).map(move |c| (c, r))) {
        let tile_key = images::ImageKey { tile: Some((col as u16, row as u16)), ..key.clone() };
        let (x, y) = (col * t, row * t);
        let made = lookup(&shown_key(f, tile_key.clone(), grey, tint), true).or_else(|| {
            let part = images::crop(pm, x, y, t.min(w - x), t.min(h - y))?;
            Some(shown_pixmap(f, tile_key, Arc::new(part), grey, tint, blob))
        });
        if let Some(made) = made {
            images::paste(&mut window, &made, (x - at.0) as usize, (y - at.1) as usize);
        }
    }
    Shown { pm: Arc::new(window), level: (w, h), at }
}

/// The key [`Renderer::draw_image_in`] gives the pixels it draws of image pixels `key`: in
/// greyscale with `grey` (the outline view's) or colorized with `tint` as they are, else painted
/// with the frame's ink and shown through its Separations Preview plates.
fn shown_key(f: &Frame, key: images::ImageKey, grey: bool, tint: Option<images::Tint>) -> images::ImageKey {
    let key = images::ImageKey { tint, ..key };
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
    let key = images::ImageKey { tint: Some(tint), ..key };
    if let Some(p) = lookup(&key, true) {
        return (key, p);
    }
    let pm = images::store().insert(key.clone(), Arc::new(images::colorized(pm, tint)));
    (key, pm)
}
