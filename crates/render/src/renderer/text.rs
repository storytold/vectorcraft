use super::{
    Affine, AppearanceItem, Arc, BezPath, FillRule, Frame, MAX_INLINE_DEPTH, MISSING_INLINE_LOGGED, Node, NodeKind, PlacedEntry, PlacedKey,
    PlacedSlice, Rect, RenderContext, Renderer, SUBSTITUTED, Shape, TextGeom, TextObject, blend_mode, blob_pixmap, depends_on_document, fx,
    holds_type, image_mip, ink, kurbo, lru, peniko, place, proof, stain_bits, text_geom, text_geom_snapped, vello_cpu,
};
use super::{AntiAlias, Pixmap, single_threaded_context};
use crate::frame::StainPaints;
use crate::paint;
use crate::text_geom::{GlyphPlacement, RunItems};
use crate::thin::Outline;
use crate::{MAX_RASTER_SIDE, TypeAntiAlias, TypeEdgeEntry};
use std::borrow::Cow;
use vectorcraft_color::Paint;
use vectorcraft_doc::overprint::{DiscardWhite, is_white};
use vectorcraft_doc::symbol_overrides::shared_art_in_images;

impl PlacedEntry {
    /// Whether the placement still has the same source art, font inputs and stain paints.
    fn matches_placement(&self, art: &Arc<Node>, stains: &StainPaints<&Paint>) -> bool {
        std::ptr::eq(self.art.as_ptr(), Arc::as_ptr(art))
            && self.fonts.is_none_or(|g| g == vectorcraft_text::layout_inputs())
            && self.stains.as_ref() == *stains
    }
}

impl Renderer {
    /// The type path of type `n` with its own fills and strokes ([`Node::type_path_shape`]), which
    /// paint behind the characters. One with effects that apply through its art, such as Crop Marks,
    /// draws that art, as any path does ([`Self::draw_object_fx`]).
    pub(super) fn draw_type_path(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        let Some(shape) = n.type_path_shape() else { return };
        if fx::has_object_fx(&shape) {
            return self.draw_object_fx(ctx, f, &Arc::new(shape), false);
        }
        if let NodeKind::Path { path, rule, .. } = &shape.kind {
            self.draw_shape(ctx, f, &shape, &path.to_bezpath(), *rule);
        }
    }

    pub(crate) fn draw_text(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, t: &TextObject) {
        self.draw_type_path(ctx, f, n);
        let t = &*f.doc.inline_resolved(t);
        // Type drawn as `fx_owner` (the node `draw_arc` is drawing, or type art that `fx_arts`
        // keeps, see `draw_fx_art`) takes its glyph geometry from `texts`, as on the fast path,
        // except in frames that snap type to pixels.
        let owner = self.fx_owner.as_ref().filter(|o| std::ptr::eq(&***o, n)).cloned();
        let (g, kept) = match (f.text_snap(t), owner) {
            (None, Some(a)) => self.text_geom_of(&a, t),
            (snap, _) => (Arc::new(text_geom_snapped(t, snap)), false),
        };
        self.draw_text_geom(ctx, f, n, t, &g, kept);
    }

    /// The highlights of `a` ([`draw_highlights`]), type drawn by its outlines where its glyphs are,
    /// for the raster effects on its own fills and strokes.
    pub(crate) fn draw_outlined_type_highlights(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        let NodeKind::Text(t) = &a.kind else { return };
        let t = &*f.doc.inline_resolved(t);
        let g = match f.text_snap(t) {
            Some(xf) => Arc::new(text_geom_snapped(t, Some(xf))),
            None => self.text_geom_of(a, t).0,
        };
        draw_highlights(ctx, f, t, &g);
    }

    /// Draw the inline graphics of type `t` (laid out in `g`): each symbol's art through the
    /// normal node path, placed by the layout (inside the text's own transparency group, so its
    /// opacity and blend mode apply). The images that the art places count those around the type `n`
    /// ([`shared_art_in_images`]). A missing symbol draws nothing.
    fn draw_inlines(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, t: &TextObject, g: &TextGeom) {
        if g.inlines.is_empty() && !t.runs.iter().any(|r| r.inline.is_some()) {
            return;
        }
        if self.inline_depth >= MAX_INLINE_DEPTH {
            return;
        }
        for r in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
            if f.symbols.symbol(&r.symbol).is_none() && !MISSING_INLINE_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                log::warn!("inline graphic shows symbol {:?}, which the document doesn't have: it draws nothing", r.symbol);
            }
        }
        self.inline_depth += 1;
        for ig in &g.inlines {
            let Some(art) = t.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { continue };
            let Some(sym) = f.symbols.symbol(&art.symbol) else { continue };
            let placement = f.doc.inline_placement(&art.symbol, t.xf * ig.xf);
            let (node, kept) = match shared_art_in_images(&sym.art, n) {
                // The key of kept art does not tell the images around the type apart.
                Some(counted) => (place(&counted, placement.xf, Some(placement.stroke_scale), None), false),
                None => self.placed_art(&sym.art, placement.xf, Some(placement.stroke_scale), None),
            };
            let source = f.source_symbol(&art.symbol).map(|sym| crate::frame::SourceArt::inline(&sym.art, f.unseparated_art));
            let frame = Frame { unseparated_art: source.as_ref().map(|art| art as &dyn crate::frame::SourceNodes).or(f.unseparated_art), ..*f };
            // One with a blend mode of its own keeps that mode.
            if node.blend == vectorcraft_color::BlendMode::Normal {
                self.draw_type_picture(ctx, &frame, &mut |r, ctx, f| r.draw_placed_art(ctx, f, &node, kept));
            } else {
                self.draw_placed_art(ctx, &frame, &node, kept);
            }
        }
        self.inline_depth -= 1;
    }

    /// `draw` an inline graphic or a color glyph of type, which has paints of its own. In the art of a brush on an
    /// overprinting stroke it darkens what is below it as one picture, as a symbol instance in that art does.
    fn draw_type_picture(&mut self, ctx: &mut RenderContext, f: &Frame, draw: &mut crate::group::Content) {
        if self.brush_overprints {
            let darken = crate::group::Composite { blend: vectorcraft_color::BlendMode::Darken, ..Default::default() };
            self.group(ctx, f, darken, draw);
        } else {
            draw(self, ctx, f);
        }
    }

    /// Symbol art `art` as an instance or an inline graphic draws it ([`place`]), and whether it is
    /// kept. Art that is a group, a layer or a live object without an appearance of its own is kept
    /// between frames under the art's `Arc`, `xf`, `stroke_scale` and the stain of instance
    /// `inst`: it and its members keep their `Arc`s from frame to frame, and the caches keyed by a
    /// node's address (geometry, stroke outlines, glyphs, live-effect geometry, evaluated live
    /// objects) hit for them. Other art is placed again in every frame, and so is art that holds
    /// symbol instances, type with inline graphics, images, placed documents or raster effects
    /// ([`depends_on_document`]), and art that the cache has no room for. Art that holds type is
    /// placed again when the fonts or the hyphenation exceptions change.
    pub(super) fn placed_art(&mut self, art: &Arc<Node>, xf: Affine, stroke_scale: Option<f64>, inst: Option<&Node>) -> (Arc<Node>, bool) {
        let kept_kind = matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || vectorcraft_doc::live::is_live(art);
        // An instance with appearance changes of its own, that scales the strokes in its art, or whose
        // art counts the images around it, isn't kept: the key doesn't tell them apart.
        let overridden = inst.is_some_and(|i| {
            !i.extras().symbol_overrides.is_empty()
                || i.extras().repeater_color.is_some()
                || vectorcraft_doc::symbol_overrides::scales_art_strokes(i)
                || vectorcraft_doc::symbol_overrides::counts_images(art, i)
        });
        if !kept_kind || overridden || fx::has_object_fx(art) {
            return (place(art, xf, stroke_scale, inst), false);
        }
        let stain = stain_bits(inst.and_then(vectorcraft_brush::stain));
        let stains = StainPaints::of(inst);
        let key = (Arc::as_ptr(art) as usize, xf.as_coeffs().map(f64::to_bits), stroke_scale.map(f64::to_bits), stain);
        if let Some(e) = self.placed_arts.get(&key, self.stamp)
            && e.matches_placement(art, &stains)
            && e.slice.is_none()
        {
            return match &e.placed {
                Some(placed) => (placed.clone(), true),
                None => (place(art, xf, stroke_scale, inst), false),
            };
        }
        let placed = place(art, xf, stroke_scale, inst);
        let inserted = self.keep_placed(key, art, &placed, None, &stains);
        (placed, inserted)
    }

    /// Symbol art `art` placed for instance `inst` (placed by `xf`) through 9-slice map `map`
    /// ([`vectorcraft_doc::NineSliceMap::place`], stained by the instance), and whether it is kept,
    /// when the frame's symbol budget (`used`, see [`vectorcraft_doc::charge_symbol_art`]) has room
    /// for it. The art is kept between frames as [`Self::placed_art`] keeps it, under the same key
    /// and only with the same map and, for art that shows pattern, symbol or brush art, the same
    /// patterns ([`PlacedSlice`]); kept art is not placed again. Kept and new art both need room
    /// for the most objects placing can make ([`vectorcraft_doc::NineSliceMap::most_placed`]), so
    /// whether an instance fits does not depend on the art kept from earlier frames. Both are
    /// charged by the placed art's own object count, the art of its opacity masks included
    /// ([`Node::count_with_masks`]). `symbols` are the frame's quick boxes, which measure the
    /// instances in the art once for all instances that show it.
    pub(super) fn sliced_art(
        &mut self,
        symbols: &vectorcraft_doc::SymbolBoxes,
        art: &Arc<Node>,
        map: &vectorcraft_doc::NineSliceMap,
        xf: Affine,
        inst: &Node,
        used: &mut u64,
    ) -> Option<(Arc<Node>, bool)> {
        let doc = symbols.document();
        let kept_kind = matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || vectorcraft_doc::live::is_live(art);
        let stain = stain_bits(vectorcraft_brush::stain(inst));
        let stains = StainPaints::of(Some(inst));
        let key = (Arc::as_ptr(art) as usize, xf.as_coeffs().map(f64::to_bits), None, stain);
        // As in `placed_art`, an instance with appearance changes of its own isn't kept.
        let overridden = !inst.extras().symbol_overrides.is_empty()
            || inst.extras().repeater_color.is_some()
            || vectorcraft_doc::symbol_overrides::scales_art_strokes(inst)
            || vectorcraft_doc::symbol_overrides::counts_images(art, inst);
        let mut keeps = kept_kind && !overridden && !fx::has_object_fx(art);
        if keeps
            && let Some(e) = self.placed_arts.get(&key, self.stamp)
            && e.matches_placement(art, &stains)
            && let (Some(PlacedSlice { map: was, most, patterns }), placed) = (e.slice.clone(), e.placed.clone())
            && was == *map
            && patterns.is_none_or(|p| p.same_patterns(&self.doc_inputs(doc)))
        {
            match placed {
                Some(placed) => {
                    let placed = vectorcraft_doc::charge_symbol_art(used, most, || {
                        let count = placed.count_with_masks() as u64;
                        ((placed, true), count)
                    })?;
                    self.note_symbols_admitted(most);
                    return Some(placed);
                }
                None => keeps = false,
            }
        }
        let stained = crate::brush_fx::instance_art(art, inst);
        let most = map.most_placed_with(&stained, symbols);
        let placed = vectorcraft_doc::charge_symbol_art(used, most, || {
            let placed = Arc::new(map.place_with(&stained, symbols));
            let count = placed.count_with_masks() as u64;
            (placed, count)
        })?;
        self.note_symbols_admitted(most);
        let kept = keeps && {
            let patterns = fx::Reads::of(art).shows_definitions().then(|| self.doc_inputs(doc));
            self.keep_placed(key, art, &placed, Some(PlacedSlice { map: *map, most, patterns }), &stains)
        };
        Some((placed, kept))
    }

    /// Keep `placed`, symbol art `art` as placed under `key` (through 9-slice guides when `slice`
    /// is given, see [`PlacedEntry::slice`]), unless `art` depends on the document
    /// ([`depends_on_document`]): then the entry records that it is placed again in every frame.
    /// `stains` is [`PlacedEntry::stains`]. Whether `placed` is kept.
    fn keep_placed(&mut self, key: PlacedKey, art: &Arc<Node>, placed: &Arc<Node>, slice: Option<PlacedSlice>, stains: &StainPaints<&Paint>) -> bool {
        let kept = (!depends_on_document(art)).then(|| placed.clone());
        let keeps = kept.is_some();
        let fonts = (keeps && holds_type(art)).then(vectorcraft_text::layout_inputs);
        // The bytes count the key and the entry, the art's allocation that the weak reference
        // keeps, and the kept art.
        let bytes = size_of::<(PlacedKey, PlacedEntry, Node)>() + kept.as_deref().map_or(0, lru::node_bytes);
        let entry = PlacedEntry { art: Arc::downgrade(art), placed: kept, fonts, slice, stains: stains.cloned() };
        let inserted = self.placed_arts.insert(key, entry, bytes, self.stamp);
        keeps && inserted
    }

    /// Cached glyph geometry for a text node (keyed by Arc identity like paths).
    /// Text `t` that is not the node's own, such as the copy whose inline graphics
    /// `Document::inline_resolved` sized again, is laid out without the cache. Also returns
    /// whether the geometry is kept in the cache.
    pub(super) fn text_geom_of(&mut self, a: &Arc<Node>, t: &TextObject) -> (Arc<TextGeom>, bool) {
        if !matches!(&a.kind, NodeKind::Text(own) if std::ptr::eq(&**own, t)) {
            return (Arc::new(text_geom(t)), false);
        }
        let fonts = vectorcraft_text::layout_inputs();
        if fonts != self.text_fonts {
            self.texts.clear();
            self.text_ids.clear();
            self.char_strokes.clear();
            self.text_fonts = fonts;
        }
        let key = Arc::as_ptr(a) as usize;
        if let Some((_, g)) = self.texts.get_if(&key, self.stamp, |(node, _)| Arc::ptr_eq(node, a)) {
            return (g.clone(), true);
        }
        if let Some(&previous) = self.text_ids.get(&a.id)
            && let Some(g) = self
                .texts
                .get_if(&previous, self.stamp, |(node, _)| {
                    let NodeKind::Text(old) = &node.kind else { return false };
                    // Shrink Text to Fit searches document-point sizes, so a scale change can
                    // alter layout. Translation leaves the glyphs in text space unchanged.
                    if old.xf.as_coeffs()[..4] != t.xf.as_coeffs()[..4] {
                        return false;
                    }
                    let mut comparable = (**old).clone();
                    comparable.xf = t.xf;
                    comparable == *t
                })
                .map(|(_, g)| g.clone())
        {
            // Kept under this node from here on: the next frames find it without comparing.
            self.texts.remove(&previous);
            let kept = self.keep_text(a, t, g.clone());
            return (g, kept);
        }
        let g = Arc::new(text_geom(t));
        let kept = self.keep_text(a, t, g.clone());
        (g, kept)
    }

    /// Keep glyph geometry `g` of text node `a`, as the latest of its id. Whether it was kept.
    fn keep_text(&mut self, a: &Arc<Node>, t: &TextObject, g: Arc<TextGeom>) -> bool {
        let key = Arc::as_ptr(a) as usize;
        // An object stroke can be added while reusing the preceding fill-only glyph geometry.
        if has_object_stroke(a) || t.runs.iter().any(|run| run.style.has_stroke()) {
            g.stroke_outlines();
        }
        let bytes = g.bytes();
        let kept = self.texts.insert(key, (a.clone(), g), bytes, self.stamp);
        if kept {
            self.text_ids.insert(a.id, key);
        } else {
            self.text_ids.remove(&a.id);
        }
        kept
    }

    /// Draw type `n` (`t`, laid out in `g`). The outlines of its character strokes are cached
    /// when `g` is kept in `texts` (`kept`).
    pub(super) fn draw_text_geom(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, t: &TextObject, g: &Arc<TextGeom>, kept: bool) {
        let xf = f.view * t.xf;
        if f.opts.outline {
            // Area type's frame and type on a path's path draw as hairlines, as other paths do. A
            // frame or path with fills or strokes of its own is drawn by `draw_type_path`, and the
            // flat frame of type in perspective is left out, as is a path the rasterizer can't take.
            if t.type_path_appearance().is_none()
                && n.extras().perspective.is_none()
                && let Some(path) = t.type_path_outline()
            {
                let bp = path.to_bezpath();
                if crate::node_checks::device_bounds(f.view.transform_rect_bbox(bp.control_box())) {
                    self.outline_shape(ctx, f, &bp, FillRule::NonZero);
                }
            }
            // Live type draws its characters filled black, edged with the hairline so small type
            // still shows; type converted to outlines draws as hollow paths.
            let mut p = g.all.clone();
            p.apply_affine(xf);
            ctx.set_transform(Affine::IDENTITY);
            ctx.set_paint(if f.editor_marks.is_some() || f.neutral_editor_marks || f.editor_probe.is_some() {
                f.editor_paint([0, 0, 0, 255])
            } else {
                peniko::Color::BLACK
            });
            ctx.set_fill_rule(peniko::Fill::NonZero);
            ctx.fill_path(&Outline::Fill(FillRule::NonZero).turned(Cow::Borrowed(&p)));
            ctx.set_stroke(kurbo::Stroke::new(self.hairline));
            ctx.stroke_path(&p);
            // Colour bitmap glyphs: their boxes, as images show in outline mode.
            for (image, to_text) in g.images.iter() {
                let mut b = image.rect().to_path(0.1);
                b.apply_affine(t.xf * *to_text);
                self.hairline(ctx, f, &b, [0, 0, 0, 255]);
            }
            // COLR glyphs draw their layers filled black.
            for art in g.colours.iter() {
                self.draw_colour_glyph(ctx, f, art, t.xf);
            }
            self.draw_inlines(ctx, f, n, t, g);
            return;
        }
        let tb = t.xf.transform_rect_bbox(g.bounds);
        // Overprinting characters darken per draw, like overprinting fills and strokes
        // ([`proof`]); the object blend mode is Normal here or applied by an enclosing layer.
        let overprints = f.brush_plate.is_some() || self.brush_overprints || proof::overprints(f.opts);
        let source_doc = f.unseparated.map(crate::SymbolBoxes::document).unwrap_or(f.doc);
        let white = self.proof_art.as_ref().and_then(|prepared| prepared.discard_white_for(source_doc));
        // The type of a brush can have the id of the object it was made from, whose characters overprint or not on
        // their own.
        let id = if self.brush_overprints { crate::NodeId(0) } else { n.id };
        let overprints_for_run = character_overprints(f, id, white, overprints);
        if t.anti_alias != TypeAntiAlias::Sharp
            && !(overprints && t.runs.iter().enumerate().map(&overprints_for_run).any(|(fill, stroke)| fill || stroke))
            && self.draw_type_edges(ctx, f, n, t, g, kept)
        {
            return;
        }
        let darken = |on: bool| if on { vectorcraft_color::BlendMode::Darken } else { vectorcraft_color::BlendMode::Normal };
        let overprint = |ctx: &mut RenderContext, on: bool| {
            if overprints {
                ctx.set_blend_mode(blend_mode(darken(on)));
            }
        };
        // The object's own fills and strokes paint the whole outline: those below the Characters
        // row under the characters' own fill and stroke, the others over them.
        let (below, above) = n.appearance.split_contents();
        let all = (!n.appearance.items.is_empty()).then(|| {
            let mut all = g.all.clone();
            all.apply_affine(t.xf);
            all
        });
        let stroke_all = if has_object_stroke(n)
            && let std::borrow::Cow::Owned(mut stroke) = g.stroke(None)
        {
            stroke.apply_affine(t.xf);
            Some(stroke)
        } else {
            None
        };
        if let Some(all) = &all {
            self.draw_text_items(ctx, f, n, below, (all, stroke_all.as_ref().unwrap_or(all)), tb);
        }
        draw_highlights(ctx, f, t, g);
        let original = separation_glyph_colours(f, n, t, g);
        let colours = original.as_ref().map_or(&g.colours, |glyphs| &glyphs.colours);
        let images = original.as_ref().and_then(|glyphs| glyphs.images.as_ref()).unwrap_or(&g.images);
        for (i, run) in t.runs.iter().enumerate() {
            let (overprint_fill, overprint_stroke) = overprints_for_run((i, run));
            // Colour bitmap glyphs paint themselves: the run's fill and stroke don't.
            for (image, to_text) in images.of(i) {
                overprint(ctx, false);
                self.draw_type_picture(ctx, f, &mut |r, ctx, f| r.draw_glyph_image(ctx, f, image, t.xf * *to_text));
            }
            for art in colours.of(i) {
                overprint(ctx, false);
                self.draw_type_picture(ctx, f, &mut |r, ctx, f| r.draw_colour_glyph(ctx, f, art, t.xf));
            }
            let path = g.run(i);
            let path = path.as_ref();
            if path.elements().is_empty() {
                continue;
            }
            let fill_opacity = if f.opts.coverage_opacity {
                vectorcraft_doc::coverage::composite(run.style.fill_opacity, vectorcraft_color::BlendMode::Normal).0
            } else {
                run.style.fill_opacity
            };
            ctx.set_transform(xf);
            ctx.set_fill_rule(peniko::Fill::NonZero);
            let normalized = f.opts.coverage_opacity.then(|| {
                let mut fill = run.style.fill.clone();
                vectorcraft_doc::coverage::normalize_paint(&mut fill);
                fill
            });
            let fill = normalized.as_ref().unwrap_or(&run.style.fill);
            let blend = darken(overprint_fill);
            let probed = f.probes_paint(fill, blend);
            // For translucent overprinting type, darken the backdrop at the layer boundary,
            // not just the transparent pixels inside the layer. A probe owns its own layer.
            let layered = fill_opacity < 1.0 && !fill.is_none() && !probed;
            if layered {
                overprint(ctx, false);
                ctx.set_transform(Affine::IDENTITY);
                ctx.push_layer(None, Some(blend_mode(blend)), Some(fill_opacity), None, None);
                ctx.set_transform(xf);
            }
            overprint(ctx, overprint_fill && !probed && !layered);
            if let vectorcraft_color::Paint::Gradient(gradient) = fill
                && gradient.contour().is_some()
            {
                self.draw_contour(ctx, f, gradient, path, FillRule::NonZero, (true, false, false));
            } else {
                let mut draw = |r: &mut Self, ctx: &mut RenderContext, f: &Frame| {
                    ctx.set_transform(f.view * t.xf);
                    if paint::set_fill_paint(ctx, fill, g.bounds, f, r) {
                        r.fold_alpha(ctx, f.ink, fill);
                        r.fill_shown(ctx, f, Cow::Borrowed(path), Outline::Fill(FillRule::NonZero));
                    }
                };
                if probed {
                    self.paint_probe(ctx, f, (fill_opacity, blend), t.xf.transform_rect_bbox(path.bounding_box()), &mut draw);
                } else {
                    draw(self, ctx, &f.paint_frame(fill, blend));
                }
            }
            if layered {
                ctx.pop_layer();
            }
            if run.style.has_stroke() {
                // Character strokes are drawn in text space, with their cap, join and dashes.
                let blend = darken(overprint_stroke);
                let probed = f.probes_paint(&run.style.stroke, blend);
                let chars = kept.then_some((g, i));
                let stroke = g.stroke(Some(i));
                let mut layer = run.style.stroke_layer();
                if f.opts.coverage_opacity {
                    (layer.opacity, layer.blend) = vectorcraft_doc::coverage::composite(layer.opacity, layer.blend);
                    vectorcraft_doc::coverage::normalize_paint(&mut layer.paint);
                }
                let opacity = layer.opacity;
                if probed {
                    layer.opacity = 1.0;
                } else if opacity < 1.0 {
                    layer.blend = blend;
                }
                overprint(ctx, overprint_stroke && !probed && opacity >= 1.0);
                let mut draw = |r: &mut Self, ctx: &mut RenderContext, f: &Frame| {
                    r.draw_stroke(ctx, f, t.xf, &stroke, FillRule::NonZero, &layer, chars, g.bounds);
                };
                if probed {
                    let reach = super::paint::stroke_probe_reach(&layer, f.px, t.xf);
                    let area = t.xf.transform_rect_bbox(stroke.bounding_box().inflate(reach, reach));
                    self.paint_probe(ctx, f, (opacity, blend), area, &mut draw);
                } else {
                    draw(self, ctx, &f.paint_frame(&run.style.stroke, blend));
                }
            }
        }
        overprint(ctx, false);
        self.draw_inlines(ctx, f, n, t, g);
        if let Some(all) = &all {
            self.draw_text_items(ctx, f, n, above, (all, stroke_all.as_ref().unwrap_or(all)), tb);
        }
    }

    /// Draw type `t` of node `n` (laid out in `g`) with its anti-aliasing method, None, Crisp or
    /// Strong, on the pixels of the output ([`Frame::output`]): the type is drawn offscreen on those
    /// pixels and placed back pixel for pixel. With None it is drawn with hard edges, so a pixel
    /// takes the type's color where the type covers at least half of it. With Crisp and Strong each
    /// group of its paints ([`type_paints`]: the object's own fills and strokes one at a time, and
    /// the characters' fills and strokes) is drawn on its own as Sharp draws it, and again in
    /// opaque black, which gives the share `c` of each pixel the group covers; the pixel's color and
    /// opacity are then scaled by [`edge_coverage`] of `c` divided by `c`, so the opacity of the
    /// paints is kept, and the groups are composited in the order they are drawn. A pixel that
    /// every group covers wholly or not at all is the pixel Sharp draws. Where the output's pixels would number more than the frame's there
    /// and more than [`fx::PIXEL_BUDGET`], or be more than [`MAX_RASTER_SIDE`] a side (a frame
    /// drawn coarser than the output), the frame's own pixels are used.
    ///
    /// The pixels are kept (`type_edges`). In a later frame they are placed without drawing the
    /// type offscreen while the object, the output's zoom and rotation, the method and edge
    /// smoothing and what the type reads ([`Self::raster_inputs`]) are unchanged, the output has
    /// moved by whole pixels, and the kept pixels hold every pixel the frame needs. After a pan,
    /// the kept pixels are placed moved by it; after a pan that brings more of the type into view,
    /// the type is drawn offscreen again. The outlines of its character strokes are cached when
    /// `g` is kept in `texts` (`geom_kept`).
    ///
    /// Returns false, having drawn nothing, for type that is drawn as Sharp draws it: type with
    /// inline graphics, type with color glyphs (bitmap or COLR), type whose own fills or strokes
    /// include a brush stroke or a blend mode other than Normal, type that overprints while
    /// Overprint Preview is on, and type that shows a substitution highlight on screen. Drawn
    /// offscreen, those would blend with nothing or take the method on art that is not the
    /// characters'. It also returns false for type whose offscreen drawing would be more than
    /// [`MAX_RASTER_SIDE`] pixels a side or more than [`fx::PIXEL_BUDGET`] pixels in all.
    fn draw_type_edges(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, t: &TextObject, g: &Arc<TextGeom>, geom_kept: bool) -> bool {
        // A smaller frame can fit the offscreen type that a full frame draws as Sharp.
        if f.reject_patch() {
            return true;
        }
        let normal = vectorcraft_color::BlendMode::Normal;
        let brush = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some());
        if t.runs.iter().any(|r| r.inline.is_some()) || n.appearance.items.iter().any(|i| i.visible() && (i.blend() != normal || brush(i))) {
            return false;
        }
        // Color glyphs paint their own pixels and layers, whose opacity is not the characters' coverage.
        if !g.images.is_empty() || !g.colours.is_empty() {
            return false;
        }
        if f.opts.highlight_substitutions {
            let shows = |on: bool, path: &BezPath| on && !path.elements().is_empty();
            if shows(f.opts.highlight_substituted_fonts, &g.substituted_fonts)
                || shows(f.doc.setup.highlight_substituted_glyphs, &g.substituted_glyphs)
                // Measured only when shown: it lays the text out again.
                || (f.opts.highlight_alternate_glyphs && !g.alternate_glyphs(t).elements().is_empty())
            {
                return false;
            }
        }
        // Where the type draws: its glyphs, grown by the farthest its strokes reach, besides its
        // bounds (an area type frame's, or a point type estimate before it is laid out).
        let glyphs = type_reach(n, t, g);
        let reach = fx::cull_bounds(f.symbols, n).map_or(glyphs, |b| b.union(glyphs));
        // This frame's pixels to the output's: a scale and an offset (a supersampled export's
        // factor, an offscreen layer's crop).
        let grid = f.output * f.view.inverse();
        let [sx, _, _, sy, _, _] = grid.as_coeffs();
        let reach = reach.inflate(2.0 * f.px / sx.abs().min(1.0), 2.0 * f.px / sy.abs().min(1.0));
        let on = f.view.transform_rect_bbox(reach).intersect(Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height())));
        if !on.is_finite() {
            return false;
        }
        if on.width() <= 0.0 || on.height() <= 0.0 {
            return true;
        }
        let grid = edge_grid(on, grid);
        let output = grid * f.view;
        let [sx, _, _, sy, _, _] = grid.as_coeffs();
        let on = grid.transform_rect_bbox(on);
        // Whole pixels of the output.
        let (x0, y0) = (on.x0.floor(), on.y0.floor());
        let (Ok(w), Ok(h)) = (u16::try_from((on.x1 - x0).ceil() as u64), u16::try_from((on.y1 - y0).ceil() as u64)) else { return false };
        // (vello_cpu panics drawing near `u16::MAX` pixels a side.) Past the pixel budget the type
        // is drawn as Sharp draws it.
        if u32::from(w) > MAX_RASTER_SIDE || u32::from(h) > MAX_RASTER_SIDE || f64::from(w) * f64::from(h) > fx::PIXEL_BUDGET {
            return false;
        }
        let view = Affine::translate((-x0, -y0)) * output;
        let visible = view.inverse().transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        let px = 1.0 / view.determinant().abs().sqrt().max(1e-12);
        let frame = Frame { mt: false, view, visible, px, coarser: 1.0, output: view, ..*f };
        let threshold = match t.anti_alias {
            TypeAntiAlias::None => AntiAlias::None.threshold(),
            // The frame's pixels are smaller than the output's in a supersampled export, whose art
            // is smooth on the output's pixels (Art Optimized).
            _ if sx.abs() < 0.999 || sy.abs() < 0.999 => None,
            _ => f.opts.anti_alias.threshold(),
        };
        // Pixels kept from an earlier frame, for the type of the node itself (not a copy of its
        // text): drawn on output pixels of the same size, rotation and phase, holding those needed.
        let own = matches!(&n.kind, NodeKind::Text(o) if std::ptr::eq(&**o, t));
        let key = (std::ptr::from_ref(n) as usize, f.ink, f.raster_neutral_marks(n), f.opts.plans_coverage());
        let linear = fx::linear_key(output);
        let shift = output.translation();
        let settings = (t.anti_alias, threshold, f.opts.anti_alias, f.opts.precise, self.alpha.to_bits());
        // The pixels count as made art where they are drawn in it.
        let inputs = own.then(|| self.on_own_pixels(|r| r.raster_inputs(f, n, fx::Reads::of(n))).with(self.in_made_art));
        let whole = |v: f64| (v - v.round()).abs() < 1e-6;
        let kept = inputs.as_ref().and_then(|inputs| {
            let e = self.type_edges.get(&key, self.stamp)?;
            let d = shift - e.shift;
            let (ox, oy) = (e.origin.0 + d.x.round(), e.origin.1 + d.y.round());
            let (iw, ih) = (f64::from(e.image.width()), f64::from(e.image.height()));
            let holds = ox <= x0 && oy <= y0 && ox + iw >= x0 + f64::from(w) && oy + ih >= y0 + f64::from(h);
            let fits = e.linear == linear && e.settings == settings && whole(d.x) && whole(d.y) && holds && e.inputs == *inputs && e.node == *n;
            (fits && self.band_pixels.admits(&e.band_pixels)).then(|| {
                if e.lobe_fallback {
                    crate::effects::stroke::note_lobe_fallback();
                }
                e.nesting.note();
                e.warnings.replay();
                (e.image.clone(), ox, oy, (e.contours, e.made), e.band_pixels.clone())
            })
        });
        let (image, ox, oy) = match kept {
            Some((image, x, y, (contours, made), band_pixels)) => {
                self.stats.add_contours(contours);
                self.made_drawn = self.made_drawn.saturating_add(made);
                self.replay_band_pixels(&band_pixels);
                (image, x, y)
            }
            None => {
                let (before, made_before) = (self.stats.contours(), self.made_drawn);
                let sized = (self.stats.drafted, self.stats.view_sized);
                let (warnings, work_fallbacks) = (crate::paint::DrawMark::now(), fx::band_work_fallbacks());
                let (((pm, lobe_fallback), nesting), band_pixels) = self.record_band_pixels(|r| {
                    crate::pattern::with_nesting(|| {
                        crate::effects::stroke::with_lobe_fallback(|| r.draw_type_pixels(&frame, n, t, g, geom_kept, (w, h), threshold))
                    })
                });
                self.stats.type_edges += 1;
                let image = Arc::new(pm);
                // Type whose pattern tiles depend on the frame's remaining band work is not kept, nor is
                // type drawn with a draft of its contour gradient or with cells that depend on the
                // frame's size.
                let same_size = (self.stats.drafted, self.stats.view_sized) == sized;
                if let Some(inputs) = inputs.filter(|_| fx::band_work_fallbacks() == work_fallbacks && same_size) {
                    let bytes = usize::from(w) * usize::from(h) * 4 + lru::node_bytes(n);
                    let contours = self.stats.contours_since(before);
                    let e = TypeEdgeEntry {
                        node: n.clone(),
                        linear,
                        settings,
                        inputs,
                        shift,
                        origin: (x0, y0),
                        lobe_fallback,
                        nesting,
                        image: image.clone(),
                        made: self.made_drawn.saturating_sub(made_before),
                        contours,
                        warnings: warnings.warnings(),
                        band_pixels,
                    };
                    self.type_edges.insert(key, e, bytes, self.stamp);
                }
                (image, x0, y0)
            }
        };
        let place = grid.inverse() * Affine::translate((ox, oy));
        ctx.set_transform(place);
        // The pixmap maps onto the rect pixel for pixel, each one on a pixel of the output.
        ctx.reset_paint_transform();
        let sampler = peniko::ImageSampler { quality: peniko::ImageQuality::Low, ..Default::default() };
        let rect = Rect::new(0.0, 0.0, f64::from(image.width()), f64::from(image.height()));
        ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
        ctx.fill_rect(&rect);
        self.count_image(ctx, place, &rect);
        ctx.set_transform(Affine::IDENTITY);
        true
    }

    /// The pixels of type `t` of node `n` (laid out in `g`) with its anti-aliasing method, drawn
    /// offscreen in `frame` on `w` × `h` pixels with edge threshold `threshold`
    /// ([`Self::draw_type_edges`]). The outlines of its character strokes are cached when `g` is
    /// kept in `texts` (`kept`).
    #[allow(clippy::too_many_arguments)]
    fn draw_type_pixels(
        &mut self,
        frame: &Frame,
        n: &Node,
        t: &TextObject,
        g: &Arc<TextGeom>,
        kept: bool,
        (w, h): (u16, u16),
        threshold: Option<u8>,
    ) -> Pixmap {
        let anti_alias = match (threshold, frame.opts.anti_alias) {
            (Some(_), _) => AntiAlias::None,
            (None, AntiAlias::None) => AntiAlias::Art,
            (None, mode) => mode,
        };
        let opts = crate::RenderOptions { anti_alias, ..frame.opts.clone() };
        let frame = &Frame { opts: &opts, ..*frame };
        let draw = |r: &mut Self, frame: &Frame, n: &Node, t: &TextObject| {
            let mut off = single_threaded_context(w, h);
            off.set_aliasing_threshold(threshold);
            let settings = r.raster;
            r.on_own_pixels(|r| r.render_apart(&mut off, settings, |r, off| r.draw_text_geom(off, frame, n, t, g, kept)))
        };
        let mut sharp = TextObject { anti_alias: TypeAntiAlias::Sharp, ..t.clone() };
        // The edge method runs only for knockout paint. Coverage uses black as a proxy for it.
        for run in &mut sharp.runs {
            (run.style.overprint_fill, run.style.overprint_stroke) = (false, false);
        }
        if t.anti_alias == TypeAntiAlias::None {
            return draw(self, frame, n, &sharp);
        }
        let black = |p: &mut vectorcraft_color::Paint| match p {
            vectorcraft_color::Paint::Gradient(g) if g.contour().is_some() => {
                g.gradient.dither = false;
                for stop in &mut g.gradient.stops {
                    stop.opacity = 1.0;
                    stop.color = vectorcraft_color::Color::BLACK;
                    stop.swatch = None;
                }
            }
            p if !p.is_none() => *p = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
            _ => {}
        };
        // A group of paints drawn on its own, its pixels taking the method from its own coverage,
        // and that coverage.
        let reshaped = |r: &mut Self, group: Option<&[TypePaint]>| {
            let (pn, pt) = match group {
                Some(keep) => type_paint_only(n, &sharp, keep),
                None => (n.clone(), sharp.clone()),
            };
            let mut pm = draw(r, frame, &pn, &pt);
            let (mut inked, mut ink) = (pn, pt);
            for r in &mut ink.runs {
                black(&mut r.style.fill);
                black(&mut r.style.stroke);
                // Paint at 0% opacity covers nothing.
                for opacity in [&mut r.style.fill_opacity, &mut r.style.stroke_opacity] {
                    *opacity = if *opacity > 0.0 { 1.0 } else { 0.0 };
                }
            }
            for item in &mut inked.appearance.items {
                black(item.paint_mut());
                match item {
                    AppearanceItem::Fill(fl) => fl.opacity = 1.0,
                    // A brush would take its color from the kept paint.
                    AppearanceItem::Stroke(st) => (st.opacity, st.plate_source) = (1.0, None),
                }
            }
            // The coverage leaves out the opacity folded in from the object the type is drawn in
            // (a translucent brushed path), which the pixels already take.
            let folded = std::mem::replace(&mut r.alpha, 1.0);
            let contours = r.stats.contours();
            let covered = draw(r, frame, &inked, &ink);
            r.stats.restore_contours(contours);
            r.alpha = folded;
            for (p, c) in pm.data_mut().iter_mut().zip(covered.data()) {
                *p = edge_pixel(*p, c.a, t.anti_alias);
            }
            (pm, covered)
        };
        let groups: Vec<Option<Vec<TypePaint>>> = match type_paints(n, &sharp, g, self.alpha >= 1.0) {
            Some(groups) => groups.into_iter().map(Some).collect(),
            None => vec![None],
        };
        if groups.len() <= 1 {
            return groups.first().map_or_else(|| Pixmap::new(w, h), |group| reshaped(self, group.as_deref()).0);
        }
        // Where every group covers a pixel wholly or not at all, the pixel is the type's as Sharp
        // draws it. Elsewhere it is the groups composited in the order they are drawn, source over.
        let mut pm = draw(self, frame, n, &sharp);
        let mut sum = vec![[0.0f32; 4]; usize::from(w) * usize::from(h)];
        let mut edge = vec![false; sum.len()];
        for group in &groups {
            let (layer, covered) = reshaped(self, group.as_deref());
            for (((s, e), p), c) in sum.iter_mut().zip(&mut edge).zip(layer.data()).zip(covered.data()) {
                *e |= c.a != 0 && c.a != 255;
                let keep = 1.0 - f32::from(p.a) / 255.0;
                for (v, c) in s.iter_mut().zip([p.r, p.g, p.b, p.a]) {
                    *v = f32::from(c) + *v * keep;
                }
            }
        }
        for ((p, s), e) in pm.data_mut().iter_mut().zip(&sum).zip(&edge) {
            if *e {
                let [red, green, blue, a] = s.map(|v| v.round().clamp(0.0, 255.0) as u8);
                *p = vello_cpu::color::PremulRgba8 { r: red.min(a), g: green.min(a), b: blue.min(a), a };
            }
        }
        pm
    }

    /// Paint some of type `n`'s own fills and strokes (`items`) on its glyph outlines `all`
    /// (document space; `tb` their bounds). Fills composite with their own opacity and blend mode;
    /// strokes take every stroke option, as on paths.
    fn draw_text_items(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        items: &[AppearanceItem],
        (all, stroke): (&BezPath, &BezPath),
        tb: Rect,
    ) {
        for item in items.iter().filter(|i| i.visible() && !i.paint().is_none()) {
            match super::paint::coverage_item(f, item).as_ref() {
                AppearanceItem::Fill(fl) => {
                    if fl.opacity <= 0.0 {
                        continue;
                    }
                    self.paint_layer(ctx, f, &fl.paint, (fl.opacity, fl.blend), || all.bounding_box(), &mut |r, ctx, f| {
                        ctx.set_transform(f.view);
                        if let vectorcraft_color::Paint::Gradient(g) = &fl.paint
                            && g.contour().is_some()
                        {
                            r.draw_contour(ctx, f, g, all, FillRule::NonZero, (true, false, false));
                        } else if paint::set_fill_paint(ctx, &fl.paint, tb, f, r) {
                            r.fill_shown(ctx, f, Cow::Borrowed(all), Outline::Fill(FillRule::NonZero));
                        }
                    });
                }
                AppearanceItem::Stroke(st) if st.width > 0.0 => {
                    if st.brush.is_none() || !self.draw_brush(ctx, f, n, stroke, st, item) {
                        self.draw_stroke(ctx, f, Affine::IDENTITY, stroke, FillRule::NonZero, st, None, tb);
                    }
                }
                AppearanceItem::Stroke(_) => {}
            }
        }
    }

    /// Draw COLR glyph `art` (its layers in text space) through `xf` (text space → document), as
    /// art: kept between frames as symbol art is ([`Self::placed_art`]).
    fn draw_colour_glyph(&mut self, ctx: &mut RenderContext, f: &Frame, art: &Arc<Node>, xf: Affine) {
        let (node, kept) = self.placed_art(art, xf, Some(xf.determinant().abs().sqrt()), None);
        let node = if f.opts.outline { node } else { proof::generated_colors(f.doc, f.opts, &node) };
        let outer = std::mem::replace(&mut self.made_again, !kept);
        let type_outer = self.outline_type;
        self.outline_type |= f.opts.outline;
        self.draw_node(ctx, f, &node, true);
        self.outline_type = type_outer;
        self.made_again = outer;
    }

    /// Draw colour bitmap glyph `image` through `xf` (its pixels → document space), its pixels
    /// decoded once and kept with the images' pixels.
    fn draw_glyph_image(&mut self, ctx: &mut RenderContext, f: &Frame, image: &vectorcraft_text::GlyphImage, xf: Affine) {
        let Some((key, pm)) = blob_pixmap(&image.blob, true) else { return };
        // Shrunk before it is inked, as images are (`draw_image_in`).
        let unit = f.view * xf * Affine::scale_non_uniform(image.width as f64, image.height as f64);
        let (key, pm) = image_mip(key, pm, unit);
        let Some((key, pm)) = ink::ink_image(&key, &pm, f.ink, Some(&image.blob), true) else { return };
        let pm = match f.plates.map(|lut| proof::plate_image(lut, &key, &pm, Some(&image.blob), true)) {
            Some(Some((_, pm))) => pm,
            Some(None) => return,
            None => pm,
        };
        let sx = image.width as f64 / pm.width().max(1) as f64;
        let sy = image.height as f64 / pm.height().max(1) as f64;
        let quality = if f.opts.smooths_image(f.view * xf) { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
        ctx.set_paint(vello_cpu::Image {
            image: vello_cpu::ImageSource::Pixmap(pm),
            sampler: peniko::ImageSampler { quality, ..Default::default() },
        });
        ctx.set_transform(f.view * xf);
        ctx.set_paint_transform(Affine::scale_non_uniform(sx, sy));
        ctx.fill_rect(&image.rect());
        self.count_image(ctx, f.view * xf, &image.rect());
        ctx.reset_paint_transform();
    }
}

/// Fill the glyphs of type `t` (laid out in `g`) that the frame highlights: those drawn in a
/// substitute for a missing font or glyph, and alternate glyphs.
fn draw_highlights(ctx: &mut RenderContext, f: &Frame, t: &TextObject, g: &TextGeom) {
    if !f.opts.highlight_substitutions {
        return;
    }
    for (on, path) in [
        (f.opts.highlight_substituted_fonts, Some(&g.substituted_fonts)),
        (f.doc.setup.highlight_substituted_glyphs, Some(&g.substituted_glyphs)),
        // Measured only when shown: it lays the text out again.
        (f.opts.highlight_alternate_glyphs, f.opts.highlight_alternate_glyphs.then(|| g.alternate_glyphs(t))),
    ] {
        let Some(path) = path else { continue };
        if on && !path.elements().is_empty() {
            ctx.set_transform(f.view * t.xf);
            ctx.set_fill_rule(peniko::Fill::NonZero);
            ctx.set_paint(f.editor_paint(SUBSTITUTED));
            ctx.fill_path(&Outline::Fill(FillRule::NonZero).turned(Cow::Borrowed(path)));
        }
    }
}

/// How much of a pixel (out of 255) type that covers `c` of it shows with anti-aliasing method
/// `m`: `c` with Sharp; all of it from half coverage (127) up, else none, with None; `2c - 0.5`
/// with Crisp; and `2c` with Strong; each kept between 0 and all.
pub(crate) fn edge_coverage(m: TypeAntiAlias, c: u8) -> u8 {
    let c = i32::from(c);
    let shown = match m {
        TypeAntiAlias::None => {
            if c >= 127 {
                255
            } else {
                0
            }
        }
        TypeAntiAlias::Sharp => c,
        TypeAntiAlias::Crisp => 2 * c - 128,
        TypeAntiAlias::Strong => 2 * c,
    };
    shown.clamp(0, 255) as u8
}

fn has_object_stroke(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(st) if item.visible() && !item.paint().is_none() && st.width > 0.0))
}

/// Where (document space) type `t` of node `n`, laid out in `g`, paints: its glyphs grown by the
/// farthest the characters' strokes reach in text space, transformed as the type is, then grown by
/// the farthest the object's own strokes reach in document space. A stroke's reach takes in its
/// miter spikes and square caps ([`StrokeLayer::reach`]).
pub(crate) fn type_reach(n: &Node, t: &TextObject, g: &TextGeom) -> Rect {
    let chars = t.char_paint_reach_local();
    let own = n.appearance.outset();
    t.xf.transform_rect_bbox(g.bounds.inflate(chars, chars)).inflate(own, own)
}

/// Classify the placed inks for both edge selection and drawing. A missing separation ink also
/// looks white, so use the unfiltered instance paint when checking a plate.
fn character_overprints<'a>(
    f: &'a Frame,
    id: crate::NodeId,
    prepared_white: Option<Arc<DiscardWhite>>,
    enabled: bool,
) -> impl Fn((usize, &vectorcraft_doc::TextRun)) -> (bool, bool) + 'a {
    let doc = f.unseparated.map(crate::SymbolBoxes::document).unwrap_or(f.doc);
    let original = std::cell::OnceCell::new();
    let composite = f.opts.proof.as_ref().is_none_or(|p| p.separations.is_none());
    let white = std::cell::OnceCell::new();
    move |(i, run)| {
        // Paint at 0% opacity prints over nothing.
        let fill = !run.style.fill.is_none() && run.style.fill_opacity > 0.0;
        let stroke = run.style.has_stroke() && run.style.stroke_opacity > 0.0;
        if !(enabled && (fill || stroke)) {
            return (false, false);
        }
        let original = original
            .get_or_init(|| {
                // Generated text has no source node ID.
                if id.0 == 0 {
                    return None;
                }
                let node = f.unseparated.and_then(|_| f.unseparated_node(id))?;
                match &node.kind {
                    NodeKind::Text(text) => Some(text),
                    _ => None,
                }
            })
            .and_then(|text| text.runs.get(i));
        let style = &original.unwrap_or(run).style;
        let darkens = |flag, paint: &vectorcraft_color::Paint| {
            flag && !(doc.setup.discard_white_overprint
                && (composite || original.is_some())
                && is_white(paint)
                && match paint {
                    vectorcraft_color::Paint::Solid { swatch: Some(_), tint, .. } if *tint > 0.0 => {
                        prepared_white.as_deref().unwrap_or_else(|| white.get_or_init(|| DiscardWhite::of(doc))).discards(paint)
                    }
                    _ => true,
                })
        };
        let fill = fill && darkens(style.overprint_fill, &style.fill);
        let stroke = stroke && darkens(style.overprint_stroke, &style.stroke);
        (fill, stroke)
    }
}

/// The map from a frame's pixels to the pixels [`Renderer::draw_type_edges`] draws type on, for
/// the region `on` of the frame's pixels: `grid`, which maps them to the output's, unless the
/// output's pixels there would number more than the frame's and more than [`fx::PIXEL_BUDGET`],
/// or be more than [`MAX_RASTER_SIDE`] a side, and then the frame's own pixels (the identity).
pub(crate) fn edge_grid(on: Rect, grid: Affine) -> Affine {
    let area = |r: Rect| r.width() * r.height();
    let (out, side) = (grid.transform_rect_bbox(on), f64::from(MAX_RASTER_SIDE));
    if area(out) > area(on).max(fx::PIXEL_BUDGET) || out.width() > side || out.height() > side { Affine::IDENTITY } else { grid }
}

/// One paint of type: one of the object's own fills and strokes (its index), or the fill or the
/// stroke of a run (its index).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TypePaint {
    Item(usize),
    Fill(usize),
    Stroke(usize),
}

/// Most groups of paints [`Renderer::draw_type_pixels`] draws one at a time ([`type_paints`]).
const MAX_TYPE_PAINTS: usize = 8;

/// The paints of type `t` of node `n` (laid out in `g`) in groups that
/// [`Renderer::draw_type_pixels`] draws one at a time, in the order they are drawn: the object's
/// own fills and strokes below the characters, the runs' fills and strokes, then the object's own
/// fills and strokes above the characters. Each of the object's own fills and strokes is a group,
/// and so is each fill and stroke of a run, except that fills and strokes of runs one after
/// another in solid colors are one group when colors are drawn opaque (`opaque`). A run's stroke
/// starts a new group rather than join its own fill's, so the stroke's edges inside the characters
/// take the method too. Paints that draw nothing are left out. `None` for type with more than
/// [`MAX_TYPE_PAINTS`] groups, which is drawn as one.
fn type_paints(n: &Node, t: &TextObject, g: &TextGeom, opaque: bool) -> Option<Vec<Vec<TypePaint>>> {
    let shown = |i: &AppearanceItem| i.visible() && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(st) if st.width <= 0.0);
    let items = &n.appearance.items;
    let k = n.appearance.contents_at();
    let mut groups: Vec<Vec<TypePaint>> = (0..k).filter(|j| shown(&items[*j])).map(|j| vec![TypePaint::Item(j)]).collect();
    // Whether the last group holds run paints in opaque solid colors, which the next such paint joins.
    let mut joins = false;
    for (i, run) in t.runs.iter().enumerate() {
        if g.run(i).elements().is_empty() {
            continue;
        }
        let fill = (!run.style.fill.is_none()).then_some((TypePaint::Fill(i), &run.style.fill, run.style.fill_opacity));
        let stroke = run.style.has_stroke().then_some((TypePaint::Stroke(i), &run.style.stroke, run.style.stroke_opacity));
        for (p, paint, opacity) in [fill, stroke].into_iter().flatten().filter(|(_, _, opacity)| *opacity > 0.0) {
            let solid = opaque && opacity >= 1.0 && matches!(paint, vectorcraft_color::Paint::Solid { .. });
            // A run's fill and stroke overlap along every outline, so they never share a group. The
            // fill, when there is one, was added just before the stroke.
            let own_fill = matches!(p, TypePaint::Stroke(_)) && groups.last().is_some_and(|last| last.last() == Some(&TypePaint::Fill(i)));
            match groups.last_mut() {
                Some(last) if joins && solid && !own_fill => last.push(p),
                _ => groups.push(vec![p]),
            }
            joins = solid;
        }
    }
    groups.extend((k..items.len()).filter(|j| shown(&items[*j])).map(|j| vec![TypePaint::Item(j)]));
    (groups.len() <= MAX_TYPE_PAINTS).then_some(groups)
}

/// Node `n` and type `t` with every paint but those in `keep` taken away.
fn type_paint_only(n: &Node, t: &TextObject, keep: &[TypePaint]) -> (Node, TextObject) {
    let keep: std::collections::HashSet<TypePaint> = keep.iter().copied().collect();
    let (mut n, mut t) = (n.clone(), t.clone());
    for (j, item) in n.appearance.items.iter_mut().enumerate() {
        if !keep.contains(&TypePaint::Item(j)) {
            *item.paint_mut() = vectorcraft_color::Paint::None;
        }
    }
    for (i, run) in t.runs.iter_mut().enumerate() {
        if !keep.contains(&TypePaint::Fill(i)) {
            run.style.fill = vectorcraft_color::Paint::None;
        }
        if !keep.contains(&TypePaint::Stroke(i)) {
            run.style.stroke = vectorcraft_color::Paint::None;
        }
    }
    (n, t)
}

/// Pixel `p` of type the anti-aliasing method `m` draws, where the type covers `c` (out of 255) of
/// the pixel: its color and opacity scaled by [`edge_coverage`] of `c` divided by `c`. A pixel the
/// type covers wholly or not at all is kept.
fn edge_pixel(p: vello_cpu::color::PremulRgba8, c: u8, m: TypeAntiAlias) -> vello_cpu::color::PremulRgba8 {
    if c == 0 || c == 255 {
        return p;
    }
    let (to, c) = (u32::from(edge_coverage(m, c)), u32::from(c));
    let scale = |v: u8| ((u32::from(v) * to + c / 2) / c).min(255) as u8;
    let a = scale(p.a);
    vello_cpu::color::PremulRgba8 { r: scale(p.r).min(a), g: scale(p.g).min(a), b: scale(p.b).min(a), a }
}

struct SeparationGlyphs {
    colours: RunItems<Arc<Node>>,
    images: Option<RunItems<GlyphPlacement>>,
}

/// The foreground of a COLR glyph comes from the original run, including when the layers are
/// rasterized into a bitmap from retained run paints. Its ink is
/// separated once along with the glyph's font palette. Type in art made while drawing is not in the
/// document, so its runs keep the paints they had ([`proof::separate_generated`]).
fn separation_glyph_colours(f: &Frame, node: &Node, t: &TextObject, g: &TextGeom) -> Option<SeparationGlyphs> {
    if (g.colours.is_empty() && g.images.is_empty()) || f.unseparated.is_none() {
        return None;
    }
    let mut source = t.clone();
    let mut kept = false;
    for style in source.runs.iter_mut().map(|r| &mut r.style) {
        for (paint, own) in [(&mut style.fill, style.fill_plate_source.take()), (&mut style.stroke, style.stroke_plate_source.take())] {
            if let Some(own) = own {
                *paint = *own;
                kept = true;
            }
        }
    }
    if !kept {
        if g.colours.is_empty() {
            return None;
        }
        let NodeKind::Text(original) = &f.unseparated_node(node.id)?.kind else { return None };
        restore_run_paints(&mut source, original)?;
    }
    let mut layout = vectorcraft_text::layout_for_proof(vectorcraft_text::FontDb::global(), &source);
    if let Some(xf) = f.text_snap(t) {
        layout.snap_to_pixels(xf);
    }
    let colours = layout.glyphs.iter().filter(|g| !g.off_path).filter_map(|g| Some((g.run, Arc::new(g.placed_colour(Affine::IDENTITY)?)))).collect();
    let images = kept.then(|| {
        let items = layout.glyphs.iter().filter(|g| !g.off_path).filter_map(|g| {
            let (image, xf) = g.placed_image()?;
            Some((g.run, (Arc::clone(image), xf)))
        });
        RunItems::new(items.collect())
    });
    Some(SeparationGlyphs { colours: RunItems::new(colours), images })
}

fn restore_run_paints(placed: &mut TextObject, source: &TextObject) -> Option<()> {
    if placed.runs.len() != source.runs.len() {
        return None;
    }
    for (run, raw) in placed.runs.iter_mut().zip(&source.runs) {
        run.style.fill.clone_from(&raw.style.fill);
        run.style.stroke.clone_from(&raw.style.stroke);
    }
    Some(())
}

/// Restore the source inks on the type as it is placed, keeping its layout and row settings.
pub(crate) fn type_with_source_paints(placed: &Node, source: &Node) -> Option<Node> {
    let mut n = placed.clone();
    let (NodeKind::Text(t), NodeKind::Text(raw)) = (&mut n.kind, &source.kind) else { return None };
    restore_run_paints(t, raw)?;
    let mut source = source.clone();
    let relative = t.xf * raw.xf.inverse();
    if raw.xf != t.xf && relative.is_finite() {
        source.transform(relative, false);
    }
    restore_row_paints(&mut n.appearance.items, &source.appearance.items);
    if let NodeKind::Text(raw) = &source.kind
        && let (Some(frame), Some(raw_frame)) = (t.type_path_paint.as_deref_mut(), raw.type_path_paint.as_deref())
    {
        restore_row_paints(&mut frame.items, &raw_frame.items);
    }
    Some(n)
}

fn restore_row_paints(placed: &mut [AppearanceItem], source: &[AppearanceItem]) {
    if placed.len() == source.len() && placed.iter().zip(source).all(|(a, b)| a.is_fill() == b.is_fill()) {
        for (row, raw) in placed.iter_mut().zip(source) {
            row.paint_mut().clone_from(raw.paint());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};

    use crate::Renderer;

    /// Placed symbol art is used again for the same stain, and not for a stain of the same color in
    /// another swatch.
    #[test]
    fn placed_symbol_art_is_kept_for_each_swatch_of_a_stain() {
        let mut r = Renderer::new();
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), black);
        let art = Arc::new(Node::group(NodeId(2), vec![Arc::new(square)]));
        let [first, again, other] = ["Ink", "Ink", "Varnish"].map(|swatch| {
            let stain = Paint::Solid { color: Color::rgb(0.0, 0.0, 1.0), swatch: Some(swatch.into()), tint: 1.0 };
            let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            instance.appearance = Appearance::basic(stain, Paint::None, 0.0).into();
            r.placed_art(&art, Affine::IDENTITY, None, Some(&instance)).0
        });
        assert!(Arc::ptr_eq(&first, &again), "the same stain");
        let shown = [&first, &other].map(|art| match art.children().unwrap()[0].appearance.fill_paint() {
            Paint::Solid { swatch, .. } => swatch,
            paint => panic!("{paint:?}"),
        });
        assert_eq!(shown, [Some("Ink".to_owned()), Some("Varnish".to_owned())]);
    }
}
